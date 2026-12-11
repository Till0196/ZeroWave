// Copyright 2026 Till0196
// SPDX-License-Identifier: Apache-2.0

//! 番組表を sqlite に保存・読み込みする。差分は最後に読み書きしたハッシュ（[`Known`]）と比べる
//! （同時に動く別の deck の番組を古い内容で上書きしないため）。読み込んだ物は放送から受信した物として入れる。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, params};

pub use super::listing::fold;
use super::{Component, Genre, Guide, Key, Moment, Picture, Programme, Service, Told};

pub const BUSY_WAIT: Duration = Duration::from_secs(10);

/// 番組の位置（サービスと開始時刻）。
pub type At = (u16, u16, Moment);

/// 保存済みの番組：位置ごとの内容のダイジェストと終了時刻。
pub type Known = HashMap<At, (i64, Option<Moment>)>;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS services (
    network INTEGER NOT NULL,
    service INTEGER NOT NULL,
    transport INTEGER NOT NULL,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    kind INTEGER NOT NULL,
    scrambled INTEGER NOT NULL,
    remote_key INTEGER,
    transport_confirmed INTEGER NOT NULL,
    PRIMARY KEY (network, service)
);
CREATE TABLE IF NOT EXISTS programmes (
    id INTEGER PRIMARY KEY,
    network INTEGER NOT NULL,
    service INTEGER NOT NULL,
    event INTEGER NOT NULL,
    start INTEGER NOT NULL,
    seconds INTEGER,
    ends INTEGER,
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    free INTEGER NOT NULL,
    caption INTEGER NOT NULL,
    rating INTEGER,
    rest BLOB NOT NULL,
    digest INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS programmes_at ON programmes (network, service, start);
CREATE INDEX IF NOT EXISTS programmes_by_start ON programmes (start);
CREATE INDEX IF NOT EXISTS programmes_by_end ON programmes (ends);
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5 (
    title, body, tokenize = 'trigram', content = '', contentless_delete = 1
);
CREATE TABLE IF NOT EXISTS extended (
    programme INTEGER NOT NULL,
    position INTEGER NOT NULL,
    head TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (programme, position)
);
CREATE TABLE IF NOT EXISTS genres (
    programme INTEGER NOT NULL,
    large INTEGER NOT NULL,
    middle INTEGER NOT NULL,
    user INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS genres_by_programme ON genres (programme);
";

/// 番組表を開く（無ければ作る）。開けないファイルは退避して作り直すが、別の deck が開いているなら退避しない。
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    match open_as_is(path) {
        Err(error) if !busy(&error) && path.exists() => {
            let aside = path.with_extension("sqlite.unreadable");
            tracing::warn!(
                "番組表 {} を開けない（{error}）。{} に退避して作り直す",
                path.display(),
                aside.display()
            );
            let _ = std::fs::remove_file(&aside);
            if let Err(why) = std::fs::rename(path, &aside) {
                tracing::warn!("番組表を退避できない: {why}");
                return Err(error);
            }
            for suffix in ["-wal", "-shm"] {
                let mut side = path.as_os_str().to_owned();
                side.push(suffix);
                let _ = std::fs::remove_file(std::path::PathBuf::from(side));
            }
            open_as_is(path)
        }
        other => other,
    }
}

fn busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// 拡張説明を読む、番組表のファイルへの読み取り専用の接続と、読んだ物の控え（画面は毎フレーム読む）。
struct ExtendedReader {
    path: std::path::PathBuf,
    connection: Option<Connection>,
    /// 番組と内容のハッシュごと（内容が変われば別の物）。
    kept: std::collections::VecDeque<(ReadAt, Extended)>,
}

/// 番組（局・開始時刻）と拡張説明のハッシュ。
type ReadAt = (Key, Moment, u64);

type Extended = Arc<[(String, String)]>;

/// 控えておく番組の数（画面に並ぶ詳細は数件）。
const READ_KEPT: usize = 64;

/// 書いているあいだ読みで待つ長さ。画面のスレッドから読むので短く（読めなければ次のフレームで読み直す）。
const READ_WAIT: std::time::Duration = std::time::Duration::from_millis(30);

/// 拡張説明の一行（見出しと本文）。
fn pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

/// 複製しても同じ接続と控えを使う [`ExtendedReader`]。
#[derive(Clone)]
pub struct ExtendedFile(Arc<std::sync::Mutex<ExtendedReader>>);

impl std::fmt::Debug for ExtendedFile {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("ExtendedFile")
    }
}

impl ExtendedFile {
    pub fn new(path: std::path::PathBuf) -> Self {
        Self(Arc::new(std::sync::Mutex::new(ExtendedReader {
            path,
            connection: None,
            kept: std::collections::VecDeque::new(),
        })))
    }

    /// 読めなければ空（控えないので、次に頼まれたときに読み直す）。
    pub fn read(&self, key: Key, start: Moment, digest: u64) -> Extended {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read(key, start, digest)
    }
}

impl ExtendedReader {
    fn read(&mut self, key: Key, start: Moment, digest: u64) -> Extended {
        if let Some((_, pairs)) = self.kept.iter().find(|(at, _)| *at == (key, start, digest)) {
            return Arc::clone(pairs);
        }
        if self.connection.is_none() {
            self.connection = Connection::open_with_flags(
                &self.path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .and_then(|connection| {
                connection.busy_timeout(READ_WAIT)?;
                Ok(connection)
            })
            .ok();
        }
        let Some(connection) = self.connection.as_ref() else {
            return Arc::from([]);
        };
        let read: rusqlite::Result<Vec<(String, String)>> = connection
            .prepare_cached(
                "SELECT extended.head, extended.body FROM extended
                 JOIN programmes ON programmes.id = extended.programme
                 WHERE programmes.network = ?1 AND programmes.service = ?2 AND programmes.start = ?3
                 ORDER BY extended.position",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![key.network, key.service, start], pair)?
                    .collect()
            });
        match read {
            Ok(pairs) => {
                let pairs: Extended = Arc::from(pairs);
                if self.kept.len() >= READ_KEPT {
                    self.kept.pop_front();
                }
                self.kept
                    .push_back(((key, start, digest), Arc::clone(&pairs)));
                pairs
            }
            Err(_) => Arc::from([]),
        }
    }
}

pub fn open_in_memory() -> rusqlite::Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn open_as_is(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    prepare(Connection::open(path)?)
}

fn prepare(connection: Connection) -> rusqlite::Result<Connection> {
    connection.busy_timeout(BUSY_WAIT)?;
    connection.pragma_update(None, "journal_mode", "DELETE")?;
    // 確定ごとに同期しない（HDD では一回に秒単位かかる）。番組表は放送から取り直せ、
    // 電源が落ちて壊れても開けなければ退避して作り直す（[`open`]）。
    connection.pragma_update(None, "synchronous", "OFF")?;
    // 二文字以下の語は trigram インデックスで検索できないので、番組の文字列を正規化して比べる。
    connection.create_scalar_function(
        "zw_fold",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |context| Ok(context.get::<Option<String>>(0)?.map(|text| fold(&text))),
    )?;
    connection.execute_batch(SCHEMA)?;
    Ok(connection)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Saved {
    pub written: usize,
    pub dropped: usize,
}

/// 一度の確定までに書く長さ。確定ごとの同期書き込みは HDD では秒単位なので、細かく分けすぎない。
const SAVE_BATCH: Duration = Duration::from_secs(5);

/// 局と、このプロセスが変えた番組だけを書く。範囲から無くなった番組は、内容が最後に読み書きした時のままなら消す。
/// `keep_since` より前に終わった番組は、どのプロセスが書いた物でも消す。
/// [`SAVE_BATCH`] ごとに確定する（一度にまとめると、終了の期限で打ち切られたときに全部戻り、次はもっと大きくなる）。
pub fn save(
    connection: &mut Connection,
    guide: &Guide,
    known: &mut Known,
    kept_from: Moment,
    keep_since: Moment,
) -> rusqlite::Result<Saved> {
    let mut saved = Saved::default();
    // 全文検索の索引は書く・消すたびには併合しない（そのたびに併合すると保存が十倍遅い）。併合は [`merge`] で。
    connection.execute(
        "INSERT INTO search (search, rank) SELECT 'automerge', 0
         WHERE NOT EXISTS (SELECT 1 FROM search_config WHERE k = 'automerge' AND v = 0)",
        [],
    )?;
    {
        let tx = connection.transaction()?;
        {
            // 変わっていない局は書かない（同じ値でも書けばページが変わり、毎回ファイルに書くことになる）。
            let mut service_row = tx.prepare(
                "INSERT INTO services (network, service, transport, name, provider, kind, scrambled,
                    remote_key, transport_confirmed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (network, service) DO UPDATE SET transport = excluded.transport,
                    name = excluded.name, provider = excluded.provider, kind = excluded.kind,
                    scrambled = excluded.scrambled, remote_key = excluded.remote_key,
                    transport_confirmed = excluded.transport_confirmed
                 WHERE (transport, name, provider, kind, scrambled, remote_key, transport_confirmed)
                    IS NOT (excluded.transport, excluded.name, excluded.provider, excluded.kind,
                    excluded.scrambled, excluded.remote_key, excluded.transport_confirmed)",
            )?;
            for service in guide.services.values() {
                service_row.execute(params![
                    service.network,
                    service.service,
                    service.transport,
                    service.name,
                    service.provider,
                    service.kind,
                    service.scrambled,
                    service.remote_key,
                    service.transport_confirmed,
                ])?;
            }
        }
        tx.commit()?;
    }
    let mut present: std::collections::HashSet<At> = std::collections::HashSet::new();
    let mut changed: Vec<(&Programme, Moment, Option<u8>, Vec<u8>, i64)> = Vec::new();
    for programme in guide
        .programmes
        .values()
        .flat_map(|by_time| by_time.values())
    {
        let Some(start) = programme.start else {
            continue;
        };
        let at = (programme.network, programme.service, start);
        present.insert(at);
        let rest = rest_of(programme);
        let rating = programme.details.rating().map(|rating| rating.rating);
        let digest = digest_of(programme, rating, &rest);
        if known.get(&at).is_some_and(|(had, _)| *had == digest) {
            continue;
        }
        changed.push((programme, start, rating, rest, digest));
    }
    let mut next = 0;
    while next < changed.len() {
        // 確定できたときだけ記録済みの状態を進める（ロールバックしたのに進めると二度と書かれない）。
        let mut written = Vec::new();
        let began = std::time::Instant::now();
        let tx = connection.transaction()?;
        {
            let mut write = tx.prepare(
                "INSERT INTO programmes (network, service, event, start, seconds, ends, title, detail,
                    free, caption, rating, rest, digest)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT (network, service, start) DO UPDATE SET event = excluded.event,
                    seconds = excluded.seconds, ends = excluded.ends, title = excluded.title,
                    detail = excluded.detail, free = excluded.free, caption = excluded.caption,
                    rating = excluded.rating, rest = excluded.rest, digest = excluded.digest
                 RETURNING id",
            )?;
            let mut children = Children::prepare(&tx)?;
            for (programme, start, rating, rest, digest) in &changed[next..] {
                let ends = programme.ends();
                let id: i64 = write.query_row(
                    params![
                        programme.network,
                        programme.service,
                        programme.event,
                        start,
                        programme.seconds,
                        ends,
                        programme.title,
                        programme.detail,
                        programme.free,
                        programme.caption,
                        rating,
                        rest,
                        digest,
                    ],
                    |row| row.get(0),
                )?;
                children.write(id, programme)?;
                written.push((
                    (programme.network, programme.service, *start),
                    (*digest, ends),
                ));
                if began.elapsed() >= SAVE_BATCH {
                    break;
                }
            }
        }
        tx.commit()?;
        next += written.len();
        saved.written += written.len();
        known.extend(written);
    }
    let gone: Vec<(At, (i64, Option<Moment>))> = known
        .iter()
        .filter(|(at, _)| !present.contains(*at))
        .map(|(at, had)| (*at, *had))
        .collect();
    let mut next = 0;
    while next < gone.len() {
        let began = std::time::Instant::now();
        let from = next;
        let tx = connection.transaction()?;
        {
            let mut find = tx.prepare(
                "SELECT id FROM programmes
                 WHERE network = ?1 AND service = ?2 AND start = ?3 AND digest = ?4",
            )?;
            let mut children = Children::prepare(&tx)?;
            for ((network, service, start), (digest, ends)) in &gone[from..] {
                next += 1;
                if ends.is_some_and(|ends| ends <= kept_from) {
                    continue;
                }
                let ids: Vec<i64> = find
                    .query_map(params![network, service, start, digest], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for id in ids {
                    children.clear(id)?;
                    tx.execute("DELETE FROM programmes WHERE id = ?1", [id])?;
                    saved.dropped += 1;
                }
                if began.elapsed() >= SAVE_BATCH {
                    break;
                }
            }
        }
        tx.commit()?;
        for (at, _) in &gone[from..next] {
            known.remove(at);
        }
    }
    // 長さの分からない番組は一日で終わったと見なす（[`Guide::forget_before`] と同じ）。
    let old: Vec<i64> = connection
        .prepare(
            "SELECT id FROM programmes WHERE ends <= ?1 OR (ends IS NULL AND start + 86400 <= ?1)",
        )?
        .query_map([keep_since], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut next = 0;
    while next < old.len() {
        let began = std::time::Instant::now();
        let from = next;
        let tx = connection.transaction()?;
        {
            let mut children = Children::prepare(&tx)?;
            for &id in &old[from..] {
                next += 1;
                children.clear(id)?;
                tx.execute("DELETE FROM programmes WHERE id = ?1", [id])?;
                if began.elapsed() >= SAVE_BATCH {
                    break;
                }
            }
        }
        tx.commit()?;
        saved.dropped += next - from;
    }
    Ok(saved)
}

/// 一度の併合の長さ。その間は画面のスレッドが拡張説明を読めない。
const MERGE_SLICE: Duration = Duration::from_millis(100);

/// 全文検索の索引を [`MERGE_SLICE`] の間だけ併合する。残りがあれば真。
pub fn merge(connection: &mut Connection) -> rusqlite::Result<bool> {
    let began = std::time::Instant::now();
    let tx = connection.transaction()?;
    let mut left = true;
    while left && began.elapsed() < MERGE_SLICE {
        let before = tx.total_changes();
        tx.execute(
            "INSERT INTO search (search, rank) VALUES ('merge', 256)",
            [],
        )?;
        // 併合する物が無ければ変わるのは 1 行以下。
        left = tx.total_changes() - before >= 2;
    }
    tx.commit()?;
    Ok(left)
}

struct Children<'c> {
    extended: rusqlite::Statement<'c>,
    genres: rusqlite::Statement<'c>,
    search: rusqlite::Statement<'c>,
    clear_extended: rusqlite::Statement<'c>,
    read_extended: rusqlite::Statement<'c>,
    clear_genres: rusqlite::Statement<'c>,
    clear_search: rusqlite::Statement<'c>,
}

impl<'c> Children<'c> {
    fn prepare(tx: &'c rusqlite::Transaction<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            extended: tx.prepare(
                "INSERT INTO extended (programme, position, head, body) VALUES (?1, ?2, ?3, ?4)",
            )?,
            genres: tx.prepare(
                "INSERT INTO genres (programme, large, middle, user) VALUES (?1, ?2, ?3, ?4)",
            )?,
            search: tx.prepare("INSERT INTO search (rowid, title, body) VALUES (?1, ?2, ?3)")?,
            clear_extended: tx.prepare("DELETE FROM extended WHERE programme = ?1")?,
            read_extended: tx.prepare(
                "SELECT head, body FROM extended WHERE programme = ?1 ORDER BY position",
            )?,
            clear_genres: tx.prepare("DELETE FROM genres WHERE programme = ?1")?,
            clear_search: tx.prepare("DELETE FROM search WHERE rowid = ?1")?,
        })
    }

    fn clear(&mut self, id: i64) -> rusqlite::Result<()> {
        self.clear_extended.execute([id])?;
        self.clear_genres.execute([id])?;
        self.clear_search.execute([id])?;
        Ok(())
    }

    fn write(&mut self, id: i64, programme: &Programme) -> rusqlite::Result<()> {
        // メモリーから外した拡張説明はファイルのまま残し、検索の本文にはファイルの物を使う。
        let kept: Vec<(String, String)> =
            if programme.extended.is_empty() && programme.stored_extended.is_some() {
                self.read_extended
                    .query_map([id], pair)?
                    .collect::<rusqlite::Result<_>>()?
            } else {
                Vec::new()
            };
        let extended: &[(String, String)] = if kept.is_empty() {
            self.clear_extended.execute([id])?;
            for (position, (head, body)) in programme.extended.iter().enumerate() {
                self.extended
                    .execute(params![id, position as i64, head, body])?;
            }
            &programme.extended
        } else {
            &kept
        };
        self.clear_genres.execute([id])?;
        self.clear_search.execute([id])?;
        for genre in &programme.genres {
            self.genres
                .execute(params![id, genre.large, genre.middle, genre.user])?;
        }
        let mut body = programme.detail.clone();
        for (head, text) in extended {
            body.push('\n');
            body.push_str(head);
            body.push('\n');
            body.push_str(text);
        }
        self.search
            .execute(params![id, fold(&programme.title), fold(&body)])?;
        Ok(())
    }
}

/// 番組の内容のハッシュ（FNV-1a）。ファイルに保存されるので `std` のハッシュは使わない。
fn digest_of(programme: &Programme, rating: Option<u8>, rest: &[u8]) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for byte in (bytes.len() as u32).to_le_bytes().iter().chain(bytes) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    eat(&programme.event.to_le_bytes());
    eat(&programme.seconds.unwrap_or(u32::MAX).to_le_bytes());
    eat(programme.title.as_bytes());
    eat(programme.detail.as_bytes());
    eat(&[
        u8::from(programme.free),
        u8::from(programme.caption),
        rating.unwrap_or(0xff),
    ]);
    eat(rest);
    // ファイルにだけ置いた拡張説明も同じ値になるよう、内容ではなくハッシュを入れる。
    eat(&programme.extended_digest().to_le_bytes());
    for genre in &programme.genres {
        eat(&[genre.large, genre.middle, genre.user]);
    }
    hash as i64
}

/// `lazy` なら拡張説明はメモリーに読まない（番組がその読み手でファイルから読む）。
pub fn load_after(
    connection: &Connection,
    after: Moment,
    lazy: Option<&ExtendedFile>,
) -> rusqlite::Result<(Guide, Known)> {
    let mut guide = Guide::new();
    let mut services = connection.prepare(
        "SELECT network, service, transport, name, provider, kind, scrambled, remote_key,
            transport_confirmed FROM services",
    )?;
    let rows = services.query_map([], |row| {
        Ok(Service {
            network: row.get(0)?,
            service: row.get(1)?,
            transport: row.get(2)?,
            name: row.get(3)?,
            provider: row.get(4)?,
            kind: row.get(5)?,
            scrambled: row.get(6)?,
            remote_key: row.get(7)?,
            transport_confirmed: row.get(8)?,
            logo_id: None,
            simple_logo: None,
        })
    })?;
    for row in rows {
        guide.tell_service(row?);
    }
    let mut known = Known::new();
    // 前の版が書いた digest（拡張説明を内容のまま入れていた）は、ここで今の作り方に直す。直さないと
    // 次の保存で全番組を書き直すことになる（検索の本文ごとで、数万番組では数十秒ファイルを塞ぐ）。
    let mut restamp: Vec<(i64, i64)> = Vec::new();
    for (programme, written, id) in read_programmes(
        connection,
        "WHERE ends IS NULL OR ends > ?1 ORDER BY network, service, start",
        params![after],
        lazy,
    )? {
        let rating = programme.details.rating().map(|rating| rating.rating);
        let digest = digest_of(&programme, rating, &rest_of(&programme));
        if digest != written {
            restamp.push((id, digest));
        }
        if let Some(start) = programme.start {
            known.insert(
                (programme.network, programme.service, start),
                (digest, programme.ends()),
            );
        }
        guide.tell(programme);
    }
    if !restamp.is_empty()
        && let Err(error) = write_digests(connection, &restamp)
    {
        tracing::warn!("番組表の digest を直せない（次に読むときにまた直す）: {error}");
    }
    guide.forget_before(after);
    Ok((guide, known))
}

fn write_digests(connection: &Connection, digests: &[(i64, i64)]) -> rusqlite::Result<()> {
    let tx = connection.unchecked_transaction()?;
    {
        let mut write = tx.prepare("UPDATE programmes SET digest = ?1 WHERE id = ?2")?;
        for (id, digest) in digests {
            write.execute(params![digest, id])?;
        }
    }
    tx.commit()
}

pub fn load_range(
    connection: &Connection,
    from: Moment,
    until: Moment,
    before: Moment,
) -> rusqlite::Result<Vec<Programme>> {
    Ok(read_programmes(
        connection,
        "WHERE start < ?2 AND ends > ?1 AND ends <= ?3 ORDER BY network, service, start",
        params![from, until, before],
        None,
    )?
    .into_iter()
    .map(|(programme, _, _)| programme)
    .collect())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub query: String,
    pub titles_only: bool,
    pub genre: Option<(u8, Option<u8>)>,
    pub ends_after: Option<Moment>,
    pub within: Option<Vec<(u16, u16)>>,
    pub without: Vec<(u16, u16)>,
}

/// 語が無ければ `None`。三文字以上は trigram インデックス、二文字以下は番組の文字列を正規化して順に比べる。
fn conditions(filter: &Filter) -> Option<(String, Vec<rusqlite::types::Value>)> {
    let words: Vec<String> = fold(&filter.query)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if words.is_empty() {
        return None;
    }
    let (long, short): (Vec<&String>, Vec<&String>) =
        words.iter().partition(|word| word.chars().count() >= 3);
    let mut terms: Vec<String> = Vec::new();
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    if !long.is_empty() {
        let column = if filter.titles_only { "title : " } else { "" };
        let matched = long
            .iter()
            .map(|word| format!("{column}\"{}\"", word.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        values.push(matched.into());
        terms.push(format!(
            "id IN (SELECT rowid FROM search WHERE search MATCH ?{})",
            values.len()
        ));
    }
    for word in short {
        values.push(word.clone().into());
        let n = values.len();
        terms.push(if filter.titles_only {
            format!("instr(zw_fold(title), ?{n}) > 0")
        } else {
            format!(
                "(instr(zw_fold(title), ?{n}) > 0 OR instr(zw_fold(detail), ?{n}) > 0
                  OR EXISTS (SELECT 1 FROM extended WHERE extended.programme = programmes.id
                      AND (instr(zw_fold(head), ?{n}) > 0 OR instr(zw_fold(body), ?{n}) > 0)))"
            )
        });
    }
    if let Some((large, middle)) = filter.genre {
        let middle = middle.map_or_else(String::new, |middle| {
            format!(" AND genres.middle = {middle}")
        });
        terms.push(format!(
            "EXISTS (SELECT 1 FROM genres WHERE genres.programme = programmes.id
                AND genres.large = {large}{middle})"
        ));
    }
    if let Some(after) = filter.ends_after {
        values.push(after.into());
        terms.push(format!("coalesce(ends, start) > ?{}", values.len()));
    }
    let ranges = |ranges: &[(u16, u16)]| {
        ranges
            .iter()
            .map(|(from, to)| format!("network BETWEEN {from} AND {to}"))
            .collect::<Vec<_>>()
            .join(" OR ")
    };
    if let Some(within) = &filter.within {
        if within.is_empty() {
            terms.push(String::from("0"));
        } else {
            terms.push(format!("({})", ranges(within)));
        }
    }
    if !filter.without.is_empty() {
        terms.push(format!("NOT ({})", ranges(&filter.without)));
    }
    Some((terms.join(" AND "), values))
}

pub fn search(
    connection: &Connection,
    filter: &Filter,
    most: usize,
) -> rusqlite::Result<Vec<Programme>> {
    let Some((terms, values)) = conditions(filter) else {
        return Ok(Vec::new());
    };
    let filter = format!("WHERE {terms} ORDER BY start LIMIT {most}");
    Ok(read_programmes(
        connection,
        &filter,
        rusqlite::params_from_iter(values.iter()),
        None,
    )?
    .into_iter()
    .map(|(programme, _, _)| programme)
    .collect())
}

pub fn count_by_network(
    connection: &Connection,
    filter: &Filter,
) -> rusqlite::Result<Vec<(u16, usize)>> {
    let Some((terms, values)) = conditions(filter) else {
        return Ok(Vec::new());
    };
    let mut statement = connection.prepare(&format!(
        "SELECT network, count(*) FROM programmes WHERE {terms} GROUP BY network ORDER BY network"
    ))?;
    let rows = statement.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        Ok((row.get::<_, u16>(0)?, row.get::<_, i64>(1)? as usize))
    })?;
    rows.collect()
}

fn read_programmes(
    connection: &Connection,
    filter: &str,
    values: impl rusqlite::Params,
    lazy: Option<&ExtendedFile>,
) -> rusqlite::Result<Vec<(Programme, i64, i64)>> {
    let mut extended = connection
        .prepare_cached("SELECT head, body FROM extended WHERE programme = ?1 ORDER BY position")?;
    let mut genres =
        connection.prepare_cached("SELECT large, middle, user FROM genres WHERE programme = ?1")?;
    let mut programmes = connection.prepare(&format!(
        "SELECT id, network, service, event, start, seconds, title, detail, free, caption, rating,
            rest, digest FROM programmes {filter}"
    ))?;
    let rows = programmes.query_map(values, |row| {
        let key = Key {
            network: row.get(1)?,
            service: row.get(2)?,
        };
        Ok((
            row.get::<_, i64>(0)?,
            Programme {
                title: row.get(6)?,
                detail: row.get(7)?,
                free: row.get(8)?,
                caption: row.get(9)?,
                told: Told::Broadcast,
                ..Programme::scheduled(key, row.get(3)?, row.get(4)?, row.get(5)?)
            },
            row.get::<_, Option<u8>>(10)?,
            row.get::<_, Vec<u8>>(11)?,
            row.get::<_, i64>(12)?,
        ))
    })?;
    let mut read = Vec::new();
    for row in rows {
        let (id, mut programme, rating, rest, digest) = row?;
        let pairs: Vec<(String, String)> = extended
            .query_map([id], pair)?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(reader) = lazy
            && !pairs.is_empty()
        {
            programme.stored_extended = Some(super::Stored::new(&pairs, reader));
        } else {
            programme.extended = pairs;
        }
        programme.genres = genres
            .query_map([id], |row| {
                Ok(Genre {
                    large: row.get(0)?,
                    middle: row.get(1)?,
                    user: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(rating) = rating.filter(|rating| *rating != 0) {
            programme
                .details
                .ratings
                .push(isdb::descriptors::ParentalRating {
                    country: "JPN".to_owned(),
                    rating,
                });
        }
        let _ = read_rest(&rest, &mut programme);
        read.push((programme, digest, id));
    }
    Ok(read)
}

fn rest_of(programme: &Programme) -> Vec<u8> {
    let mut out = Vec::new();
    match &programme.video {
        Some(picture) => out.extend_from_slice(&[
            picture.component_type.unwrap_or(0xff),
            picture.resolution,
            picture.aspect,
            u8::from(picture.progressive),
            picture.frame_rate,
            picture.transfer,
        ]),
        None => out.extend_from_slice(&[0xff; 6]),
    }
    out.push(programme.audios.len().min(15) as u8);
    for sound in programme.audios.iter().take(15) {
        out.push(sound.kind);
        out.extend_from_slice(&sound.tag.unwrap_or(0xffff).to_le_bytes());
        out.push(u8::from(sound.main) | (sound.quality << 1) | (sound.sampling << 3));
        out.push(sound.simulcast.unwrap_or(0xff));
        put_str(&mut out, &sound.language);
        put_str(&mut out, sound.second.as_deref().unwrap_or(""));
        put_str(&mut out, sound.name.as_deref().unwrap_or(""));
    }
    out.push(programme.shared.len().min(15) as u8);
    for (service, event) in programme.shared.iter().take(15) {
        out.extend_from_slice(&service.to_le_bytes());
        out.extend_from_slice(&event.to_le_bytes());
    }
    match &programme.details.series {
        Some(series) => {
            out.push(1);
            out.extend_from_slice(&series.id.to_le_bytes());
            out.push((series.repeat_label << 4) | (series.pattern & 0x07));
            out.extend_from_slice(&series.expire_mjd.unwrap_or(0xffff).to_le_bytes());
            out.extend_from_slice(&series.episode.to_le_bytes());
            out.extend_from_slice(&series.last_episode.to_le_bytes());
            put_str(&mut out, &series.name);
        }
        None => out.push(0),
    }
    out
}

fn put_str(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn read_rest(bytes: &[u8], programme: &mut Programme) -> Option<()> {
    let mut r = Reader { bytes, at: 0 };
    let picture = r.take(6)?;
    programme.video = (picture != [0xff; 6]).then(|| Picture {
        component_type: Some(picture[0]).filter(|kind| *kind != 0xff),
        resolution: picture[1],
        aspect: picture[2],
        progressive: picture[3] != 0,
        frame_rate: picture[4],
        transfer: picture[5],
    });
    for _ in 0..r.u8()? {
        let kind = r.u8()?;
        let tag = Some(r.u16()?).filter(|tag| *tag != 0xffff);
        let flags = r.u8()?;
        let simulcast = Some(r.u8()?).filter(|group| *group != 0xff);
        let language = r.str()?;
        let second = Some(r.str()?).filter(|second| !second.is_empty());
        let name = Some(r.str()?).filter(|name| !name.is_empty());
        programme.audios.push(Component {
            kind,
            tag,
            language,
            second,
            main: flags & 1 != 0,
            name,
            quality: (flags >> 1) & 0x03,
            sampling: (flags >> 3) & 0x07,
            simulcast,
        });
    }
    for _ in 0..r.u8()? {
        programme.shared.push((r.u16()?, r.u16()?));
    }
    if r.u8()? == 1 {
        let id = r.u16()?;
        let packed = r.u8()?;
        programme.details.series = Some(isdb::descriptors::Series {
            id,
            repeat_label: packed >> 4,
            pattern: packed & 0x07,
            expire_mjd: Some(r.u16()?).filter(|mjd| *mjd != 0xffff),
            episode: r.u16()?,
            last_episode: r.u16()?,
            name: r.str()?,
        });
    }
    Some(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(slice)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn str(&mut self) -> Option<String> {
        let n = u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programme(key: Key, event: u16, start: Moment, title: &str) -> Programme {
        Programme {
            title: title.to_owned(),
            detail: "中身".to_owned(),
            extended: vec![
                ("出演".to_owned(), "誰か".to_owned()),
                ("音楽".to_owned(), "誰か二".to_owned()),
            ],
            genres: vec![Genre::new(1, 3)],
            video: Some(Picture {
                component_type: None,
                resolution: 6,
                aspect: 3,
                progressive: true,
                frame_rate: 8,
                transfer: 5,
            }),
            audios: vec![Component {
                kind: 0x09,
                tag: Some(0x10),
                language: "jpn".to_owned(),
                second: None,
                main: true,
                name: Some("日本語".to_owned()),
                quality: 1,
                sampling: 7,
                simulcast: None,
            }],
            caption: true,
            shared: vec![(key.service + 1, event)],
            ..Programme::scheduled(key, event, Some(start), Some(1800))
        }
    }

    fn scratch() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zw-guide-db-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn a_guide(key: Key) -> Guide {
        let mut guide = Guide::new();
        guide.tell_service(Service {
            network: key.network,
            transport: 0x7880,
            transport_confirmed: true,
            service: key.service,
            name: "ゼロウェーブ総合".to_owned(),
            provider: String::new(),
            kind: 1,
            scrambled: false,
            remote_key: Some(1),
            logo_id: Some(0x123),
            simple_logo: Some("総合".to_owned()),
        });
        guide.tell(programme(key, 1, 1000, "はじめ"));
        guide.tell(programme(key, 2, 2800, "つぎ"));
        guide
    }

    const KEY: Key = Key {
        network: 0x7880,
        service: 0x0400,
    };

    fn titles(guide: &Guide) -> Vec<String> {
        guide.programmes(KEY).map(|p| p.title.clone()).collect()
    }

    #[test]
    fn a_guide_survives_a_round_trip() {
        let dir = scratch();
        let guide = a_guide(KEY);
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        save(&mut connection, &guide, &mut Known::new(), 0, 0).unwrap();
        drop(connection);

        let connection = open(&dir.join("epg.sqlite")).unwrap();
        let (back, known) = load_after(&connection, 0, None).unwrap();
        assert_eq!(known.len(), 2);
        assert_eq!(back.service(KEY).unwrap().name, "ゼロウェーブ総合");
        assert_eq!(back.service(KEY).unwrap().remote_key, Some(1));
        assert_eq!(back.service(KEY).unwrap().logo_id, None);
        let programmes: Vec<&Programme> = back.programmes(KEY).collect();
        assert_eq!(programmes.len(), 2);
        assert_eq!(programmes[0].title, "はじめ");
        assert_eq!(
            programmes[0].extended,
            vec![
                ("出演".to_owned(), "誰か".to_owned()),
                ("音楽".to_owned(), "誰か二".to_owned())
            ]
        );
        assert_eq!(programmes[0].genres[0].large, 1);
        assert!(programmes[0].caption);
        assert_eq!(programmes[0].audios[0].name.as_deref(), Some("日本語"));
        assert_eq!(programmes[0].video.as_ref().unwrap().frame_rate, 8);
        assert_eq!(programmes[0].shared, vec![(KEY.service + 1, 1)]);
        assert_eq!(programmes[0].told, Told::Broadcast);
        assert_eq!(programmes[1].title, "つぎ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_index_is_merged_until_nothing_is_left() {
        let mut connection = open_in_memory().unwrap();
        let mut known = Known::new();
        let mut guide = a_guide(KEY);
        for event in 10..30 {
            guide.tell(programme(KEY, event, i64::from(event) * 1800, "番組"));
            save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        }
        assert!((0..100).any(|_| !merge(&mut connection).unwrap()));
        assert!(!merge(&mut connection).unwrap());
    }

    #[test]
    fn a_programme_gone_from_memory_is_removed() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let mut known = Known::new();
        save(&mut connection, &a_guide(KEY), &mut known, 0, 0).unwrap();
        let mut fewer = Guide::new();
        fewer.tell(programme(KEY, 3, 5000, "あと"));
        let saved = save(&mut connection, &fewer, &mut known, 0, 0).unwrap();
        assert_eq!(
            saved,
            Saved {
                written: 1,
                dropped: 2
            }
        );
        let (back, _) = load_after(&connection, 0, None).unwrap();
        assert_eq!(titles(&back), vec!["あと".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 多くても全部書けて消せ、変わっていなければ次の保存は何も書かない。
    #[test]
    fn a_large_save_is_committed_in_batches() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let mut guide = a_guide(KEY);
        let many = 2000;
        for n in 0..many {
            guide.tell(programme(
                KEY,
                10 + n as u16,
                10_000 + n as i64 * 1800,
                "続き",
            ));
        }
        let mut known = Known::new();
        let saved = save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(saved.written, many + 2);
        assert_eq!(known.len(), many + 2);
        let changes = connection.total_changes();
        let again = save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(again, Saved::default());
        assert_eq!(connection.total_changes(), changes);
        let ended = save(
            &mut connection,
            &Guide::new(),
            &mut Known::new(),
            0,
            i64::MAX / 2,
        )
        .unwrap();
        assert_eq!(ended.dropped, many + 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_programmes_are_dropped_on_load() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        save(&mut connection, &a_guide(KEY), &mut Known::new(), 0, 0).unwrap();
        let (back, known) = load_after(&connection, 3000, None).unwrap();
        assert_eq!(titles(&back), vec!["つぎ".to_owned()]);
        assert_eq!(known.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_changed_programmes_are_written() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let mut guide = a_guide(KEY);
        let mut known = Known::new();
        let first = save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(
            first,
            Saved {
                written: 2,
                dropped: 0
            }
        );
        let again = save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(again, Saved::default());
        guide.tell(programme(KEY, 2, 2800, "つぎ（改）"));
        let changed = save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(
            changed,
            Saved {
                written: 1,
                dropped: 0
            }
        );
        let (back, _) = load_after(&connection, 0, None).unwrap();
        assert_eq!(
            titles(&back),
            vec!["はじめ".to_owned(), "つぎ（改）".to_owned()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_past_stays_in_the_file() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let mut known = Known::new();
        save(&mut connection, &a_guide(KEY), &mut known, 0, 0).unwrap();
        let mut later = Guide::new();
        later.tell(programme(KEY, 3, 5000, "あと"));
        let saved = save(&mut connection, &later, &mut known, 3000, 0).unwrap();
        assert_eq!(
            saved,
            Saved {
                written: 1,
                dropped: 1
            }
        );
        let past = load_range(&connection, 0, 10_000, 3000).unwrap();
        let past_titles: Vec<String> = past.iter().map(|p| p.title.clone()).collect();
        assert_eq!(past_titles, vec!["はじめ".to_owned()]);
        assert_eq!(past[0].extended.len(), 2);
        let (now, _) = load_after(&connection, 3000, None).unwrap();
        assert_eq!(titles(&now), vec!["あと".to_owned()]);
        let pruned = save(&mut connection, &later, &mut known, 3000, 2800).unwrap();
        assert_eq!(
            pruned,
            Saved {
                written: 0,
                dropped: 1
            }
        );
        assert!(load_range(&connection, 0, 10_000, 3000).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_decks_do_not_undo_each_other() {
        let dir = scratch();
        let path = dir.join("epg.sqlite");
        let mut first = open(&path).unwrap();
        save(&mut first, &a_guide(KEY), &mut Known::new(), 0, 0).unwrap();
        drop(first);
        let mut a = open(&path).unwrap();
        let mut b = open(&path).unwrap();
        let (mut guide_a, mut known_a) = load_after(&a, 0, None).unwrap();
        let (mut guide_b, mut known_b) = load_after(&b, 0, None).unwrap();
        guide_b.tell(programme(KEY, 2, 2800, "つぎ（延長）"));
        let other = Key {
            network: 4,
            service: 101,
        };
        guide_b.tell(programme(other, 9, 1000, "BS の番組"));
        save(&mut b, &guide_b, &mut known_b, 0, 0).unwrap();
        guide_a.tell(programme(KEY, 1, 1000, "はじめ（改）"));
        let saved = save(&mut a, &guide_a, &mut known_a, 0, 0).unwrap();
        assert_eq!(
            saved,
            Saved {
                written: 1,
                dropped: 0
            }
        );
        let (back, _) = load_after(&a, 0, None).unwrap();
        assert_eq!(
            titles(&back),
            vec!["はじめ（改）".to_owned(), "つぎ（延長）".to_owned()]
        );
        let bs: Vec<String> = back.programmes(other).map(|p| p.title.clone()).collect();
        assert_eq!(bs, vec!["BS の番組".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn digests_written_the_old_way_are_fixed_on_load_without_rewriting() {
        let dir = scratch();
        let path = dir.join("epg.sqlite");
        let mut connection = open(&path).unwrap();
        let mut guide = Guide::new();
        for event in 0..20u16 {
            let mut drama = programme(KEY, event, 1000 + i64::from(event) * 1800, "ドラマ");
            drama.extended = vec![("出演".to_owned(), format!("出演者{event}"))];
            guide.tell(drama);
        }
        let mut known = Known::new();
        save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        // 前の版の digest（作り方が違う）の代わり。
        connection
            .execute("UPDATE programmes SET digest = digest + 1", [])
            .unwrap();
        let reader = ExtendedFile::new(path.clone());
        let (mut loaded, mut known) = load_after(&connection, 0, Some(&reader)).unwrap();
        let written: Vec<(At, i64)> = {
            let mut read = connection
                .prepare("SELECT network, service, start, digest FROM programmes")
                .unwrap();
            read.query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        assert_eq!(written.len(), 20);
        for (at, digest) in &written {
            assert_eq!(
                known[at].0, *digest,
                "読み込んだときにファイルの digest を直す"
            );
        }
        assert_eq!(
            save(&mut connection, &loaded, &mut known, 0, 0)
                .unwrap()
                .written,
            0,
            "直したので保存で書き直さない"
        );
        loaded.strip_extended(&reader);
        let (again, _) = load_after(&connection, 0, None).unwrap();
        assert_eq!(again.programme_count(), 20);
        assert!(
            again
                .programmes(KEY)
                .all(|p| p.extended.len() == 1 && p.extended[0].1.starts_with("出演者")),
            "拡張説明はそのまま"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extended_text_left_in_the_file_is_kept_searched_and_read_back() {
        let dir = scratch();
        let path = dir.join("epg.sqlite");
        let mut connection = open(&path).unwrap();
        let reader = ExtendedFile::new(path.clone());
        let pairs = vec![("出演".to_owned(), "山田太郎".to_owned())];
        let mut drama = programme(KEY, 2, 2800, "連続ドラマ");
        drama.extended = pairs.clone();
        let mut guide = Guide::new();
        guide.tell(drama.clone());
        let mut known = Known::new();
        save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert_eq!(guide.strip_extended(&reader), 1);
        let held = |guide: &Guide| guide.programmes(KEY).next().unwrap().clone();
        assert!(
            held(&guide).extended.is_empty(),
            "保存した物はメモリーから外す"
        );
        assert_eq!(
            held(&guide).stored_extended.map(|stored| stored.digest),
            Some(super::super::extended_hash(&pairs))
        );
        assert_eq!(
            save(&mut connection, &guide, &mut known, 0, 0)
                .unwrap()
                .written,
            0,
            "外しても内容は同じなので書き直さない"
        );
        guide.tell(drama.clone());
        assert!(
            guide.programmes(KEY).next().unwrap().extended.is_empty(),
            "同じ内容がまた届いてもメモリーへ戻さない"
        );
        // ほかの項目が変わって書き直しても、ファイルの拡張説明と検索の本文は残る。
        let mut renamed = drama.clone();
        renamed.extended.clear();
        renamed.title = "連続ドラマ（再）".to_owned();
        guide.tell(renamed);
        assert_eq!(
            save(&mut connection, &guide, &mut known, 0, 0)
                .unwrap()
                .written,
            1
        );
        let filter = Filter {
            query: "山田".to_owned(),
            ..Filter::default()
        };
        let found: Vec<String> = search(&connection, &filter, 10)
            .unwrap()
            .into_iter()
            .map(|p| p.title)
            .collect();
        assert_eq!(found, vec!["連続ドラマ（再）".to_owned()]);
        let (full, _) = load_after(&connection, 0, None).unwrap();
        assert_eq!(full.programmes(KEY).next().unwrap().extended, pairs);
        let (lazy, _) = load_after(&connection, 0, Some(&reader)).unwrap();
        let lazy = lazy.programmes(KEY).next().unwrap().clone();
        assert!(lazy.extended.is_empty());
        assert_eq!(&*super::super::extended_of(&lazy), pairs.as_slice());
        // 違う内容が届けば、メモリーに置いて書き直す。
        let mut rewritten = drama;
        rewritten.title = "連続ドラマ（再）".to_owned();
        rewritten.extended = vec![("出演".to_owned(), "鈴木花子".to_owned())];
        guide.tell(rewritten.clone());
        assert_eq!(held(&guide).extended, rewritten.extended);
        save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        guide.strip_extended(&reader);
        assert_eq!(
            &*super::super::extended_of(&held(&guide)),
            rewritten.extended.as_slice(),
            "書き直した内容を読む（前の内容の控えは使わない）"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn programmes_are_found_by_their_words() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let mut guide = Guide::new();
        let mut news = programme(KEY, 1, 1000, "ＺＷニュース７");
        news.detail = "今日の出来事を伝えます".to_owned();
        guide.tell(news);
        let mut drama = programme(KEY, 2, 2800, "連続ドラマ");
        drama.extended = vec![("出演".to_owned(), "山田太郎".to_owned())];
        guide.tell(drama);
        let mut known = Known::new();
        save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        let found = |connection: &Connection, query: &str| -> Vec<String> {
            let filter = Filter {
                query: query.to_owned(),
                ..Filter::default()
            };
            search(connection, &filter, 10)
                .unwrap()
                .into_iter()
                .map(|p| p.title)
                .collect()
        };
        assert_eq!(found(&connection, "zw"), vec!["ＺＷニュース７".to_owned()]);
        assert_eq!(
            found(&connection, "ニュース 7"),
            vec!["ＺＷニュース７".to_owned()]
        );
        assert_eq!(
            found(&connection, "出来事"),
            vec!["ＺＷニュース７".to_owned()]
        );
        assert_eq!(found(&connection, "山田"), vec!["連続ドラマ".to_owned()]);
        assert_eq!(
            found(&connection, "山田太郎"),
            vec!["連続ドラマ".to_owned()]
        );
        assert!(found(&connection, "山田 ニュース").is_empty());
        assert!(found(&connection, "  ").is_empty());
        guide.tell(programme(KEY, 2, 2800, "単発ドラマ"));
        save(&mut connection, &guide, &mut known, 0, 0).unwrap();
        assert!(found(&connection, "連続").is_empty());
        assert_eq!(found(&connection, "単発"), vec!["単発ドラマ".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_search_narrows_by_band_genre_time_and_where_it_looks() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let bs = Key {
            network: 4,
            service: 101,
        };
        let mut guide = Guide::new();
        let mut drama = programme(KEY, 1, 10_000, "灯台守の娘");
        drama.genres = vec![Genre::new(0x3, 0x0)];
        guide.tell(drama);
        let mut news = programme(KEY, 2, 1000, "ニュース");
        news.detail = "岬の灯台守を訪ねる".to_owned();
        news.genres = vec![Genre::new(0x0, 0x0)];
        guide.tell(news);
        let mut film = programme(bs, 3, 20_000, "映画「灯台の光」");
        film.genres = vec![Genre::new(0x6, 0x1)];
        guide.tell(film);
        save(&mut connection, &guide, &mut Known::new(), 0, 0).unwrap();
        let found = |filter: Filter| -> Vec<String> {
            search(&connection, &filter, 10)
                .unwrap()
                .into_iter()
                .map(|p| p.title)
                .collect()
        };
        let asked = |query: &str| Filter {
            query: query.to_owned(),
            ..Filter::default()
        };
        assert_eq!(
            found(asked("灯台")),
            vec!["ニュース", "灯台守の娘", "映画「灯台の光」"]
        );
        assert_eq!(
            found(Filter {
                ends_after: Some(5000),
                ..asked("灯台")
            }),
            vec!["灯台守の娘", "映画「灯台の光」"]
        );
        assert_eq!(
            found(Filter {
                titles_only: true,
                ..asked("灯台")
            }),
            vec!["灯台守の娘", "映画「灯台の光」"]
        );
        assert_eq!(
            found(Filter {
                titles_only: true,
                ..asked("灯台守")
            }),
            vec!["灯台守の娘"]
        );
        assert_eq!(found(asked("灯台守")), vec!["ニュース", "灯台守の娘"]);
        assert_eq!(
            found(Filter {
                genre: Some((0x3, None)),
                ..asked("灯台")
            }),
            vec!["灯台守の娘"]
        );
        assert_eq!(
            found(Filter {
                genre: Some((0x6, Some(0x1))),
                ..asked("灯台")
            }),
            vec!["映画「灯台の光」"]
        );
        assert!(
            found(Filter {
                genre: Some((0x6, Some(0x0))),
                ..asked("灯台")
            })
            .is_empty()
        );
        assert_eq!(
            found(Filter {
                within: Some(vec![(4, 4)]),
                ..asked("灯台")
            }),
            vec!["映画「灯台の光」"]
        );
        assert_eq!(
            found(Filter {
                without: vec![(4, 4)],
                ..asked("灯台")
            }),
            vec!["ニュース", "灯台守の娘"]
        );
        assert!(
            found(Filter {
                within: Some(Vec::new()),
                ..asked("灯台")
            })
            .is_empty()
        );
        assert_eq!(
            count_by_network(&connection, &asked("灯台")).unwrap(),
            vec![(4, 1), (0x7880, 2)]
        );
        assert_eq!(
            count_by_network(
                &connection,
                &Filter {
                    ends_after: Some(5000),
                    ..asked("灯台")
                }
            )
            .unwrap(),
            vec![(4, 1), (0x7880, 1)]
        );
        assert!(
            count_by_network(&connection, &asked(" "))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn past_programmes_in_memory_are_written_once() {
        let dir = scratch();
        let mut connection = open(&dir.join("epg.sqlite")).unwrap();
        let guide = a_guide(KEY);
        let mut known = Known::new();
        let first = save(&mut connection, &guide, &mut known, 10_000, 0).unwrap();
        assert_eq!(
            first,
            Saved {
                written: 2,
                dropped: 0
            }
        );
        let again = save(&mut connection, &guide, &mut known, 10_000, 0).unwrap();
        assert_eq!(again, Saved::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let dir = scratch();
        let path = dir.join("epg.sqlite");
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE programmes (id INTEGER PRIMARY KEY, network INTEGER, start INTEGER);",
            )
            .unwrap();
        }
        let mut connection = open(&path).unwrap();
        assert!(dir.join("epg.sqlite.unreadable").exists());
        save(&mut connection, &a_guide(KEY), &mut Known::new(), 0, 0).unwrap();
        let (back, _) = load_after(&connection, 0, None).unwrap();
        assert_eq!(titles(&back).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
