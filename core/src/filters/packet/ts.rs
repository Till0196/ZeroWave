// Copyright 2026 Till0196
// SPDX-License-Identifier: Apache-2.0

//! TS：同期バイトで 188 バイトに切り、`mpegts::Demuxer` に通す。セクションは読まずに
//! [`PacketSink::on_section`] へ、PES は [`PacketSink::on_unit`] へ。

use isdb::tstables;
use mpegts::PACKET;
use mpegts::demux::{
    Carries, Demuxer, Handler, Pat, Pcr, Pes, Section as TsSection, carries_sections,
};

use super::{Clock, Origin, PacketSink, Section};
use crate::filters::{Counted, Counts, PARTIAL_MAPS, Unit};

const TSMF_PID: u16 = 0x002f;

/// パケットの間隔。188 の後に 4 バイト（タイムコードなど）や 16 バイト（リードソロモン）を挟む録画がある。
const STRIDES: [usize; 3] = [PACKET, PACKET + 4, PACKET + 16];

/// 前の塊の終わりのパケットを読むために、次の塊から借りる長さ（間隔の余りの先の、二つ先の同期バイトまで）。
const LOOK: usize = 16 + 2 * (PACKET + 16) + 1;

#[derive(Debug, Default)]
pub struct Parser {
    demuxer: Demuxer,
    held: Vec<u8>,
    /// 同期が取れている間のパケットの間隔。次のパケットの位置では同期バイトだけを確かめる。
    stride: Option<usize>,
    /// 前の塊の終わりのパケットの後に挟まる物の、次の塊にかかる分。
    skip: usize,
    frame_header: Option<isdb::tsmf::Info>,
    mixing: Detector,
    /// `None` はまだ PAT が来ていない（空の PAT も一度は通知する。放送休止の判定に要る）。
    numbers: Option<Vec<u16>>,
    kept: Vec<u16>,
    /// PAT が来ないまま届いた部分受信の PMT の PID と番組。
    unlisted_maps: Vec<(u16, u16)>,
    /// PAT が無いので、部分受信の PMT から立てた番組。
    unlisted: Vec<u16>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// これを含まない番組の PES は数えるだけで組み立てない（次に PMT が届いたときから）。
    pub fn keep(&mut self, pids: &[u16]) {
        if self.kept != pids {
            self.kept = pids.to_vec();
        }
    }

    pub fn push<S: PacketSink + ?Sized>(&mut self, bytes: &[u8], sink: &mut S) {
        let skipped = self.skip.min(bytes.len());
        self.skip -= skipped;
        let mut bytes = &bytes[skipped..];
        if !self.held.is_empty() {
            let held = self.held.len();
            let borrowed = LOOK.min(bytes.len());
            let mut joined = std::mem::take(&mut self.held);
            joined.extend_from_slice(&bytes[..borrowed]);
            let at = self.scan(&joined, held, sink);
            if at < held {
                // 借りた分で全部なので、次の塊を待つ。
                self.held = joined.split_off(at);
                return;
            }
            let from = at - held;
            if from > bytes.len() {
                self.skip = from - bytes.len();
                return;
            }
            bytes = &bytes[from..];
        }
        let at = self.scan(bytes, bytes.len(), sink);
        if at > bytes.len() {
            self.skip = at - bytes.len();
        } else {
            self.held.extend_from_slice(&bytes[at..]);
        }
    }

    /// `until` より前で始まるパケットを読み、続きの位置を返す。先を見られない所で止まる。
    fn scan<S: PacketSink + ?Sized>(&mut self, bytes: &[u8], until: usize, sink: &mut S) -> usize {
        let mut at = 0;
        while at < until {
            if bytes[at] != mpegts::SYNC {
                // 録画の先頭はパケットの途中から始まることがある。
                self.stride = None;
                at += 1;
                continue;
            }
            if at + PACKET > bytes.len() {
                break;
            }
            let stride = match self.stride {
                Some(stride) => {
                    // 途中で切れたパケットは、中で始まる次のパケットから読む。
                    if let Some(cut) = cut_at(bytes, at, stride) {
                        at = cut;
                        continue;
                    }
                    stride
                }
                None => match stride_at(bytes, at) {
                    Spacing::Ending => {
                        let packet: &[u8; PACKET] =
                            bytes[at..at + PACKET].try_into().expect("a whole packet");
                        self.packet(packet, sink);
                        at += PACKET;
                        continue;
                    }
                    Spacing::Found(stride) => {
                        // パケットの後ろに付いた物（受信時刻など）が 0x47 のことがある。本当の頭はその後ろ。
                        if at + stride - PACKET + 2 * stride >= bytes.len() {
                            break;
                        }
                        if let Some(later) = later_start(bytes, at, stride) {
                            at = later;
                        }
                        stride
                    }
                    Spacing::Unseen => break,
                    Spacing::None => {
                        at += 1;
                        continue;
                    }
                },
            };
            let packet: &[u8; PACKET] = bytes[at..at + PACKET].try_into().expect("a whole packet");
            self.packet(packet, sink);
            self.stride = Some(stride);
            at += stride;
        }
        at
    }

    fn packet<S: PacketSink + ?Sized>(&mut self, packet: &[u8; PACKET], sink: &mut S) {
        let pid = pid_of(packet);
        // デマルチプレクサーは PAT が名指しした PID しかセクションを組み立てないので、部分受信の PID はこちらから頼む。
        let starts = packet[1] & 0x40 != 0;
        if starts && self.numbers.is_none() && PARTIAL_MAPS.contains(&pid) {
            self.demuxer.expect(pid, Carries::Sections);
        }
        if pid == TSMF_PID
            && let Some(header) = isdb::tsmf::info(packet)
            && self.frame_header.as_ref() != Some(&header)
        {
            sink.on_frame_header(&header);
            if let Some(mixing) = self.mixing.header(&header) {
                sink.on_mixing(mixing);
            }
            self.frame_header = Some(header);
        }
        let mut out = Output {
            sink,
            numbers: &mut self.numbers,
            mixing: &mut self.mixing,
            kept: &self.kept,
            unlisted_maps: &mut self.unlisted_maps,
            unlisted: &mut self.unlisted,
            named: Vec::new(),
        };
        self.demuxer.push(packet, &mut out);
        for (pid, carries) in out.named {
            self.demuxer.expect(pid, carries);
        }
    }

    pub fn scrambled(&self, pid: u16) -> u64 {
        self.demuxer.scrambled_on(pid)
    }

    pub fn identifiers(&self) -> Vec<u16> {
        self.demuxer.identifiers()
    }

    pub fn counted(&self, pid: u16) -> Option<Counted> {
        self.demuxer.counted_on(pid)
    }

    pub fn counts(&self) -> Counts {
        Counts {
            packets: self.demuxer.packets(),
            dropped: self.demuxer.lost(),
            errors: self.demuxer.errors(),
            scrambled: self.demuxer.scrambled(),
        }
    }
}

/// 一つのストリームに TS がいくつ載っているか。TSMF の多重フレームを分けずに受けると、複数の TS が混ざる。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mixing {
    #[default]
    One,
    /// 多重フレームのヘッダが複数の TS を示していて、PAT でまだ確かめていない。
    Undecided,
    Mixed,
}

/// PAT の `transport_stream_id` の移り変わりから [`Mixing`] を決める。
/// ヘッダがあれば別の TS の PAT が一度来れば混ざっている。無ければ A・B・A と戻ってきたら混ざっている。
#[derive(Debug, Default)]
struct Detector {
    state: Mixing,
    framed: bool,
    last: Option<u16>,
    before: Option<u16>,
    /// 同じ TS の PAT が続いた数。
    same: u32,
}

/// ヘッダが複数の TS を示すのに一つの TS の PAT だけが続いたとき、一つと決めるまでの数（PAT は 0.1 秒ごと）。
const ALONE_AFTER: u32 = 5;
/// 混ざっていたのが一つに戻ったと決めるまでの数。スロットの少ない TS の PAT はまばらに届く。
const SETTLED_AFTER: u32 = 100;

impl Detector {
    /// 多重フレームのヘッダが届いた。状態が変わったら新しい状態を返す。
    fn header(&mut self, header: &isdb::tsmf::Info) -> Option<Mixing> {
        if self.framed || header.streams.len() < 2 {
            return None;
        }
        self.framed = true;
        self.same = 0;
        self.set(if self.state == Mixing::One {
            Mixing::Undecided
        } else {
            self.state
        })
    }

    /// PAT が届いた。状態が変わったら新しい状態を返す。
    fn pat(&mut self, stream_id: u16) -> Option<Mixing> {
        if self.last == Some(stream_id) {
            self.same += 1;
            return match self.state {
                Mixing::Undecided if self.same >= ALONE_AFTER => self.set(Mixing::One),
                Mixing::Mixed if self.same >= SETTLED_AFTER => self.set(Mixing::One),
                _ => None,
            };
        }
        let returned = self.before == Some(stream_id);
        let switched = self.last.is_some();
        self.before = self.last.replace(stream_id);
        self.same = 0;
        if switched && (self.framed || returned) {
            return self.set(Mixing::Mixed);
        }
        None
    }

    fn set(&mut self, state: Mixing) -> Option<Mixing> {
        (self.state != state).then(|| {
            self.state = state;
            state
        })
    }
}

enum Spacing {
    Found(usize),
    /// 塊がちょうどパケットの終わりで切れていて、188 の間隔と決めきれない。このパケットだけ受ける。
    Ending,
    /// 中身の 0x47。
    None,
    /// 塊の終わりで先が見えず、まだ決められない。
    Unseen,
}

/// 次とその次の同期バイトが同じ間隔で並ぶ間隔。
fn stride_at(bytes: &[u8], at: usize) -> Spacing {
    if at + PACKET == bytes.len() {
        return Spacing::Ending;
    }
    let mut unseen = false;
    for stride in STRIDES {
        let next = at + stride;
        let after = next + stride;
        match (bytes.get(next), bytes.get(after)) {
            (Some(&mpegts::SYNC), Some(&mpegts::SYNC)) => return Spacing::Found(stride),
            (Some(&mpegts::SYNC), None) if stride == PACKET && after == bytes.len() => {
                return Spacing::Ending;
            }
            (Some(&mpegts::SYNC), None) | (None, _) => unseen = true,
            _ => {}
        }
    }
    if unseen {
        Spacing::Unseen
    } else {
        Spacing::None
    }
}

/// `at` から間隔の余りの中で、同じ間隔で並ぶ同期バイトの一番後ろ。
fn later_start(bytes: &[u8], at: usize, stride: usize) -> Option<usize> {
    (at + 1..=at + stride - PACKET).rev().find(|&later| {
        bytes.get(later) == Some(&mpegts::SYNC)
            && matches!(stride_at(bytes, later), Spacing::Found(found) if found == stride)
    })
}

/// 次の位置に同期バイトが無く、パケットの中に同じ間隔で並ぶ同期バイトがあれば、その位置。
fn cut_at(bytes: &[u8], at: usize, stride: usize) -> Option<usize> {
    if bytes
        .get(at + stride)
        .is_none_or(|byte| *byte == mpegts::SYNC)
    {
        return None;
    }
    (at + 1..at + PACKET).find(|&next| {
        bytes[next] == mpegts::SYNC && bytes.get(next + stride) == Some(&mpegts::SYNC)
    })
}

pub fn pid_of(packet: &[u8; PACKET]) -> u16 {
    (u16::from(packet[1] & 0x1f) << 8) | u16::from(packet[2])
}

struct Output<'a, S: PacketSink + ?Sized> {
    sink: &'a mut S,
    numbers: &'a mut Option<Vec<u16>>,
    mixing: &'a mut Detector,
    kept: &'a [u16],
    unlisted_maps: &'a mut Vec<(u16, u16)>,
    unlisted: &'a mut Vec<u16>,
    /// デマルチプレクサーを借りている間は通知できないので、パケットのあとで通知する。
    named: Vec<(u16, Carries)>,
}

impl<S: PacketSink + ?Sized> Output<'_, S> {
    /// PAT が無いまま部分受信の PMT が届いたら、どれかの PMT が二度目に届いたときに PMT から番組を立てる。
    /// 部分受信の階層だけを出すチューナーの TS には PAT が無い。
    /// PAT は 100 ms、部分受信の PMT は 200 ms ごとに送られる（ARIB TR-B14 第四分冊 12.4.1）ので、
    /// 全部の階層を出す TS ならその間に PAT が届く。一巡の間に見えた番組はまとめて立てる。
    fn unlist(&mut self, pid: u16, number: u16) {
        if !self.unlisted.is_empty() {
            if !self.unlisted.contains(&number) {
                self.unlisted.push(number);
                self.sink.on_programs(self.unlisted);
            }
            return;
        }
        if !self.unlisted_maps.iter().any(|(seen, _)| *seen == pid) {
            self.unlisted_maps.push((pid, number));
            return;
        }
        // 部分受信の PMT の PID はサービス番号の順。
        self.unlisted_maps.sort_unstable();
        *self.unlisted = self
            .unlisted_maps
            .iter()
            .map(|(_, number)| *number)
            .collect();
        self.sink.on_programs(self.unlisted);
    }
}

impl<S: PacketSink + ?Sized> Handler for Output<'_, S> {
    fn on_pat(&mut self, pat: &Pat) {
        if let Some(mixing) = self.mixing.pat(pat.stream_id) {
            self.sink.on_mixing(mixing);
        }
        let numbers: Vec<u16> = pat.programs.iter().map(|program| program.number).collect();
        if self.numbers.as_ref() == Some(&numbers) {
            return;
        }
        self.sink.on_programs(&numbers);
        *self.numbers = Some(numbers);
    }

    fn on_section(&mut self, section: &TsSection<'_>) {
        let unlisted = !section.is_program_map
            && self.numbers.is_none()
            && PARTIAL_MAPS.contains(&section.pid)
            && section.data.first() == Some(&tstables::TABLE_PMT);
        let map = (section.is_program_map || unlisted)
            .then(|| tstables::program_map(section.data))
            .flatten();
        if unlisted && let Some(map) = &map {
            self.unlist(section.pid, map.program_number);
        }
        let program_map = section.is_program_map || (unlisted && !self.unlisted.is_empty());
        if program_map && let Some(map) = map {
            // どの識別子がセクションを伝送するかはストリームの型で決まる。テーブルを読むフィルターを待たない。
            let watched = self.kept.is_empty()
                || map
                    .streams
                    .iter()
                    .any(|stream| self.kept.contains(&stream.pid));
            for stream in &map.streams {
                self.named.push((
                    stream.pid,
                    if carries_sections(stream.stream_type) {
                        Carries::Sections
                    } else if watched {
                        Carries::Pes
                    } else {
                        Carries::Count
                    },
                ));
            }
        }
        self.sink.on_section(&Section {
            origin: Origin::Ts,
            pid: section.pid,
            program_map,
            data: section.data,
        });
    }

    fn on_pes(&mut self, pes: &Pes<'_>) {
        self.sink.on_unit(&Unit {
            stream: pes.pid,
            dts: pes.header.dts.map(|dts| dts as i64),
            pts: pes.header.pts.map(|pts| pts as i64),
            rap: pes.random_access,
            after_loss: pes.lost > 0,
            data: pes.payload,
        });
    }

    fn on_pcr(&mut self, pid: u16, pcr: Pcr) {
        self.sink.on_clock(Clock::Pcr {
            pid,
            ticks: pcr.to_90khz(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Counting {
        units: usize,
        sections: usize,
        maps: usize,
        programs: Vec<u16>,
        clocks: usize,
    }

    impl PacketSink for Counting {
        fn on_programs(&mut self, numbers: &[u16]) {
            self.programs = numbers.to_vec();
        }
        fn on_section(&mut self, section: &Section<'_>) {
            self.sections += 1;
            if section.program_map {
                self.maps += 1;
            }
        }
        fn on_unit(&mut self, _: &Unit<'_>) {
            self.units += 1;
        }
        fn on_clock(&mut self, _: Clock) {
            self.clocks += 1;
        }
    }

    fn plain_packet() -> [u8; PACKET] {
        let mut packet = [0xffu8; PACKET];
        packet[0] = mpegts::SYNC;
        packet[1] = 0x01;
        packet[2] = 0x00;
        packet[3] = 0x10;
        packet
    }

    #[test]
    fn packets_are_found_wherever_the_recording_began() {
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        let packet = plain_packet();
        let mut bytes = vec![0x47, 0x11, 0x22];
        bytes.extend_from_slice(&packet);
        bytes.extend_from_slice(&packet[..100]);
        parser.push(&bytes, &mut sink);
        parser.push(&packet[100..], &mut sink);
        assert_eq!(parser.counts().packets, 2);
        assert!(parser.held.is_empty());
    }

    /// 192 バイトのパケット 16 個ごとに 768 バイトのゼロを挟む録画。
    fn spaced(groups: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for group in 0..groups {
            for nth in 0..16u8 {
                bytes.extend_from_slice(&plain_packet());
                bytes.extend_from_slice(&[group as u8, nth, 0x02, 0x01]);
            }
            bytes.extend_from_slice(&[0; 768]);
        }
        bytes
    }

    #[test]
    fn packets_spaced_apart_are_all_found() {
        let bytes = spaced(5);
        for chunk in [bytes.len(), 7896, 1000, 191, 7] {
            let mut parser = Parser::new();
            let mut sink = Counting::default();
            for piece in bytes.chunks(chunk) {
                parser.push(piece, &mut sink);
            }
            assert_eq!(parser.counts().packets, 5 * 16, "{chunk} バイトずつ");
        }
    }

    #[test]
    fn a_packet_cut_short_is_not_joined_to_the_next() {
        let mut bytes = Vec::new();
        for _ in 0..3 {
            bytes.extend_from_slice(&plain_packet());
        }
        bytes.extend_from_slice(&plain_packet()[..100]);
        for _ in 0..3 {
            bytes.extend_from_slice(&plain_packet());
        }
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        parser.push(&bytes, &mut sink);
        assert_eq!(parser.counts().packets, 6);
    }

    #[test]
    fn a_trailer_that_reads_as_a_sync_byte_is_passed_over() {
        let mut bytes = Vec::new();
        for _ in 0..8 {
            bytes.extend_from_slice(&plain_packet());
            bytes.extend_from_slice(&[0x12, 0x34, 0x47, 0x01]);
        }
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        parser.push(&bytes[190..], &mut sink);
        assert_eq!(parser.counts().packets, 7);
        assert_eq!(parser.counts().dropped, 0);
    }

    #[test]
    fn packets_with_parity_are_found() {
        let mut bytes = vec![0x12; 50];
        for _ in 0..10 {
            bytes.extend_from_slice(&plain_packet());
            bytes.extend_from_slice(&[0x47; 16]);
        }
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        for piece in bytes.chunks(500) {
            parser.push(piece, &mut sink);
        }
        assert_eq!(parser.counts().packets, 10);
    }

    fn table(id: u8, extension: u16, body: &[u8]) -> Vec<u8> {
        let length = 5 + body.len() + 4;
        let mut section = vec![id, 0xb0 | (length >> 8) as u8, length as u8];
        section.extend_from_slice(&extension.to_be_bytes());
        section.extend_from_slice(&[0xc1, 0, 0]);
        section.extend_from_slice(body);
        let check = mpegts::crc32(&section);
        section.extend_from_slice(&check.to_be_bytes());
        section
    }

    fn section_packet(pid: u16, counter: u8, section: &[u8]) -> [u8; PACKET] {
        let mut packet = [0xffu8; PACKET];
        packet[0] = mpegts::SYNC;
        packet[1] = 0x40 | (pid >> 8) as u8;
        packet[2] = pid as u8;
        packet[3] = 0x10 | (counter & 0x0f);
        packet[4] = 0;
        packet[5..5 + section.len()].copy_from_slice(section);
        packet
    }

    /// 部分受信の番組 0x0588 の PMT（映像 0x0581、音声 0x0583）。
    fn partial_map() -> Vec<u8> {
        partial_map_of(0x0588)
    }

    fn partial_map_of(number: u16) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(0xe000u16 | 0x0581).to_be_bytes());
        body.extend_from_slice(&0xf000u16.to_be_bytes());
        for (kind, pid) in [(0x1bu8, 0x0581u16), (0x0f, 0x0583)] {
            body.push(kind);
            body.extend_from_slice(&(0xe000 | pid).to_be_bytes());
            body.extend_from_slice(&0xf000u16.to_be_bytes());
        }
        table(0x02, number, &body)
    }

    fn partial_maps(times: u8) -> Vec<u8> {
        let map = partial_map();
        (0..times)
            .flat_map(|nth| section_packet(0x1fc8, nth, &map))
            .collect()
    }

    #[test]
    fn without_a_pat_the_partial_reception_map_names_the_programme() {
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        parser.push(&partial_maps(5), &mut sink);
        assert_eq!(sink.programs, vec![0x0588]);
        assert_eq!(sink.maps, 4);
    }

    #[test]
    fn the_map_waits_a_little_for_a_pat() {
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        parser.push(&partial_maps(1), &mut sink);
        assert!(sink.programs.is_empty());
        assert_eq!(sink.maps, 0);
    }

    #[test]
    fn every_partial_reception_programme_seen_in_a_round_is_named_together() {
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        let second = partial_map_of(0x0589);
        parser.push(&section_packet(0x1fc9, 0, &second), &mut sink);
        parser.push(&section_packet(0x1fc8, 0, &partial_map()), &mut sink);
        assert!(sink.programs.is_empty());
        parser.push(&section_packet(0x1fc9, 1, &second), &mut sink);
        assert_eq!(sink.programs, vec![0x0588, 0x0589]);
    }

    #[test]
    fn with_a_pat_the_programmes_come_from_it() {
        let mut parser = Parser::new();
        let mut sink = Counting::default();
        let mut body = Vec::new();
        for (number, pid) in [(0u16, 0x0010u16), (0x0408, 0x0101), (0x0588, 0x1fc8)] {
            body.extend_from_slice(&number.to_be_bytes());
            body.extend_from_slice(&(0xe000 | pid).to_be_bytes());
        }
        let pat = section_packet(0x0000, 0, &table(0x00, 0x7fe1, &body));
        parser.push(&pat, &mut sink);
        parser.push(&partial_maps(5), &mut sink);
        assert_eq!(sink.programs, vec![0x0408, 0x0588]);
        assert_eq!(sink.maps, 5);
    }
}
