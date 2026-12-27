// Copyright 2026 Till0196
// SPDX-License-Identifier: Apache-2.0

//! 番組名に付く記号（🈑 🈔 🈞 …）を、番組名の中の同じ位置にバッジとして表示する。
//! 「無」の足し引きはせず、局が書いた記号をそのまま出す。

use std::sync::Arc;

use egui::epaint::text::PlacedRow;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, FontId, Galley, Pos2, Rect, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attr {
    pub label: &'static str,
    /// バッジにポインターを重ねたときに出す説明。
    pub means: &'static str,
    pub colour: Color32,
}

/// 番組名のどこにどの記号があるか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// [`Titled::name`] の中のバイト位置。
    pub at: usize,
    pub attr: Attr,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Titled {
    /// 記号を除いた番組名。
    pub name: String,
    /// 書かれた順。
    pub marks: Vec<Mark>,
}

impl Titled {
    pub fn plain(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// 番組名の前、途中、後ろの記号。
    pub fn split(&self) -> (&[Mark], &[Mark], &[Mark]) {
        let (lead, rest) = self
            .marks
            .split_at(self.marks.partition_point(|mark| mark.at == 0));
        let (inner, tail) = rest.split_at(rest.partition_point(|mark| mark.at < self.name.len()));
        (lead, inner, tail)
    }
}

// 記号ごとの色。
const FOREST3: Color32 = Color32::from_rgb(0x29, 0xa6, 0x34);
const CERULEAN3: Color32 = Color32::from_rgb(0x14, 0x7e, 0xb3);
const VERMILION3: Color32 = Color32::from_rgb(0xd3, 0x3d, 0x17);
const ROSE4: Color32 = Color32::from_rgb(0xf5, 0x49, 0x8b);
const ROSE3: Color32 = Color32::from_rgb(0xdb, 0x2c, 0x6f);
const SEPIA4: Color32 = Color32::from_rgb(0xaf, 0x85, 0x5a);
const SEPIA3: Color32 = Color32::from_rgb(0x94, 0x66, 0x38);
const LIME3: Color32 = Color32::from_rgb(0x8e, 0xb1, 0x25);
const GRAY3: Color32 = Color32::from_rgb(0x8f, 0x99, 0xa8);
const GRAY2: Color32 = Color32::from_rgb(0x73, 0x80, 0x91);
const VIOLET3: Color32 = Color32::from_rgb(0x9d, 0x3f, 0x9d);
const GOLD3: Color32 = Color32::from_rgb(0xd1, 0x98, 0x0b);
const TURQUOISE3: Color32 = Color32::from_rgb(0x00, 0xa3, 0x96);

/// 記号のテーブル。
const ATTRIBUTES: &[(&[&str], Attr)] = &[
    (
        &["🈟", "新"],
        Attr {
            label: "新",
            means: "新番組",
            colour: FOREST3,
        },
    ),
    (
        &["🈞", "再"],
        Attr {
            label: "再",
            means: "再放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🈡", "終"],
        Attr {
            label: "終",
            means: "最終回",
            colour: VERMILION3,
        },
    ),
    (
        &["🈢", "生"],
        Attr {
            label: "生",
            means: "生放送",
            colour: ROSE4,
        },
    ),
    (
        &["🈕", "多"],
        Attr {
            label: "多",
            means: "音声多重放送",
            colour: ROSE3,
        },
    ),
    (
        &["🈖", "解"],
        Attr {
            label: "解",
            means: "音声解説",
            colour: SEPIA4,
        },
    ),
    (
        &["🈠", "初"],
        Attr {
            label: "初",
            means: "初回放送",
            colour: LIME3,
        },
    ),
    (
        &["🈐", "手"],
        Attr {
            label: "手",
            means: "手話通訳放送",
            colour: SEPIA3,
        },
    ),
    (
        &["🈑", "字"],
        Attr {
            label: "字",
            means: "字幕放送",
            colour: GRAY3,
        },
    ),
    (
        &["🈓", "デ"],
        Attr {
            label: "デ",
            means: "番組連動データ放送",
            colour: VIOLET3,
        },
    ),
    (
        &["🈒", "双"],
        Attr {
            label: "双",
            means: "双方向放送",
            colour: VIOLET3,
        },
    ),
    (
        &["🈔", "二"],
        Attr {
            label: "二",
            means: "二ヶ国語放送",
            colour: GOLD3,
        },
    ),
    (
        &["🈚", "無"],
        Attr {
            label: "無",
            means: "無料放送",
            colour: TURQUOISE3,
        },
    ),
    (
        &["🈜", "前"],
        Attr {
            label: "前",
            means: "前編",
            colour: GRAY2,
        },
    ),
    (
        &["🈝", "後"],
        Attr {
            label: "後",
            means: "後編",
            colour: GRAY2,
        },
    ),
    (
        &["🈻", "配"],
        Attr {
            label: "配",
            means: "インターネット同時配信",
            colour: TURQUOISE3,
        },
    ),
    (
        &["🅍", "SS"],
        Attr {
            label: "SS",
            means: "サラウンドステレオ",
            colour: GRAY2,
        },
    ),
    (
        &["🅎", "PPV"],
        Attr {
            label: "PPV",
            means: "PPV",
            colour: GRAY2,
        },
    ),
    (
        &["🆛", "[3D]", "3D"],
        Attr {
            label: "3D",
            means: "3Dテレビ放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆜", "[2ndScr]"],
        Attr {
            label: "2nd Screen",
            means: "セカンドスクリーン",
            colour: TURQUOISE3,
        },
    ),
    (
        &["🆝", "[2K]", "2K"],
        Attr {
            label: "2K",
            means: "2K放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆞", "[4K]", "4K"],
        Attr {
            label: "4K",
            means: "4K放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆟", "[8K]", "8K"],
        Attr {
            label: "8K",
            means: "8K放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆠", "[5.1]"],
        Attr {
            label: "5.1ch",
            means: "5.1chサラウンド音声",
            colour: VIOLET3,
        },
    ),
    (
        &["🆡", "[7.1]"],
        Attr {
            label: "7.1ch",
            means: "7.1chサラウンド音声",
            colour: VIOLET3,
        },
    ),
    (
        &["🆢", "[22.2]"],
        Attr {
            label: "22.2ch",
            means: "22.2chサラウンド音声",
            colour: VIOLET3,
        },
    ),
    (
        &["🆣", "[60P]"],
        Attr {
            label: "60P",
            means: "60Hzプログレッシブスキャン放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆤", "[120P]"],
        Attr {
            label: "120P",
            means: "120Hzプログレッシブスキャン放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆥", "[d]"],
        Attr {
            label: "d",
            means: "データ放送",
            colour: TURQUOISE3,
        },
    ),
    (
        &["🆦", "[HC]"],
        Attr {
            label: "HC",
            means: "Hybridcast",
            colour: TURQUOISE3,
        },
    ),
    (
        &["🆧", "[HDR]"],
        Attr {
            label: "HDR",
            means: "HDR",
            colour: GOLD3,
        },
    ),
    (
        &["🆨", "[Hi-Res]"],
        Attr {
            label: "Hi-Res",
            means: "ハイレゾ音声",
            colour: VIOLET3,
        },
    ),
    (
        &["🆩", "[Lossless]"],
        Attr {
            label: "Lossless",
            means: "ロスレス音声",
            colour: VIOLET3,
        },
    ),
    (
        &["🆪", "[SHV]"],
        Attr {
            label: "SHV",
            means: "SHV放送",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆫", "[UHD]"],
        Attr {
            label: "UHD",
            means: "UHDTV",
            colour: CERULEAN3,
        },
    ),
    (
        &["🆬", "[VOD]"],
        Attr {
            label: "VOD",
            means: "VOD",
            colour: TURQUOISE3,
        },
    ),
];

/// 番組名から取り除く四角囲みの文字。
fn is_squared(letter: char) -> bool {
    matches!(
        letter,
        '\u{1F130}'..='\u{1F14E}' | '\u{1F19B}'..='\u{1F1AC}' | '\u{1F201}'..='\u{1F23B}'
    )
}

/// 記号として読む文字。
fn is_attribute_letter(letter: char) -> bool {
    matches!(
        letter,
        '\u{1F14D}'..='\u{1F14E}'
            | '\u{1F19B}'..='\u{1F1AC}'
            | '\u{1F210}'..='\u{1F222}'
            | '\u{1F23B}'
    )
}

/// 括弧書きの記号（`[新]` `【字】` `(二)` など）。記号でないものが混じった括弧は触らない。
fn legacy_at(text: &str) -> Option<(&'static str, usize)> {
    const BRACKETS: &[(char, char)] = &[
        ('[', ']'),
        ('［', '］'),
        ('【', '】'),
        ('(', ')'),
        ('（', '）'),
    ];
    let open = text.chars().next()?;
    let (_, close) = BRACKETS.iter().find(|(o, _)| *o == open)?;
    let after_open = open.len_utf8();
    let end = text[after_open..].find(*close)?;
    let inner = &text[after_open..after_open + end];
    if inner.is_empty() || inner.chars().count() > 2 {
        return None;
    }
    let attr = match inner {
        "無料" => "無",
        other => other,
    };
    let known = ATTRIBUTES
        .iter()
        .any(|(_, known)| known.label == attr && !attr.is_ascii());
    known.then_some((
        ATTRIBUTES
            .iter()
            .find(|(_, known)| known.label == attr)
            .map(|(_, known)| known.label)?,
        after_open + end + close.len_utf8(),
    ))
}

/// `arib::substitute` が書く文字列のうち、テーブルにあるものだけ（`[COOL]` などは触らない）。
fn substituted_at(text: &str) -> Option<(&'static Attr, usize)> {
    if !text.starts_with('[') {
        return None;
    }
    ATTRIBUTES.iter().find_map(|(spellings, attr)| {
        spellings
            .iter()
            .filter(|spelling| spelling.starts_with('['))
            .find(|spelling| text.starts_with(*spelling))
            .map(|spelling| (attr, spelling.len()))
    })
}

fn attribute_of(spelling: &str) -> Option<&'static Attr> {
    ATTRIBUTES
        .iter()
        .find(|(spellings, _)| spellings.contains(&spelling))
        .map(|(_, attr)| attr)
}

/// 記号を除いた文字列と、記号のあった位置。
fn read(text: &str) -> Titled {
    let mut out = Titled::default();
    let mut rest = text;
    while !rest.is_empty() {
        let (attr, len) = if let Some((label, len)) = legacy_at(rest) {
            (attribute_of(label), len)
        } else if let Some((attr, len)) = substituted_at(rest) {
            (Some(attr), len)
        } else {
            let letter = rest.chars().next().unwrap_or('\0');
            let mut spelled = [0u8; 4];
            let attr = is_attribute_letter(letter)
                .then(|| attribute_of(letter.encode_utf8(&mut spelled)))
                .flatten();
            if !is_squared(letter) {
                // タブは記号の場所取りに使う。
                out.name.push(if letter == SLOT { ' ' } else { letter });
            }
            (attr, letter.len_utf8())
        };
        if let Some(attr) = attr {
            out.marks.push(Mark {
                at: out.name.len(),
                attr: *attr,
            });
        }
        rest = &rest[len..];
    }
    out
}

/// 囲み文字の中の文字。知らないものは `None`。
fn inside(letter: char) -> Option<&'static str> {
    let mut spelled = [0u8; 4];
    if let Some(attr) = attribute_of(letter.encode_utf8(&mut spelled)) {
        return Some(attr.label);
    }
    Some(match letter {
        '🈗' => "天",
        '🈘' => "交",
        '🈙' => "映",
        '🈛' => "料",
        '🈁' => "ココ",
        '🈂' => "サ",
        _ => return None,
    })
}

/// 記号の囲み文字を `[字]` のような括弧書きに（バッジを置けない一行の欄に）。
pub fn bracketed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        if !is_squared(letter) {
            out.push(letter);
        } else if let Some(plain) = inside(letter) {
            out.push_str(&format!("[{plain}]"));
        }
    }
    out
}

/// 番組説明の囲み文字を括弧書きに。知らない囲み文字はそのまま残す。
pub fn described(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match inside(letter).filter(|_| is_squared(letter)) {
            Some(plain) => out.push_str(&format!("[{plain}]")),
            None => out.push(letter),
        }
    }
    out
}

/// 記号は番組名に書かれた位置に。
pub fn titled(title: &str) -> Titled {
    let mut out = read(title);
    let lead = out.name.len() - out.name.trim_start().len();
    out.name = out.name.trim().to_owned();
    for mark in &mut out.marks {
        mark.at = mark.at.saturating_sub(lead).min(out.name.len());
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    /// 記号ごとの色の背景に白い文字。番組表と番組説明。
    Coloured,
    /// 色を付けず細い枠で小さく。OSD（映像の上で目を引かないように）。
    Outlined,
}

struct Metrics {
    font: FontId,
    pad_x: f32,
    height: f32,
    gap: f32,
    radius: f32,
    lift: f32,
}

impl Metrics {
    fn of(size: f32, look: Look) -> Self {
        let small = size
            * match look {
                Look::Coloured => 0.8,
                Look::Outlined => 0.6,
            };
        Self {
            font: FontId::proportional(small),
            pad_x: (small * 0.15).max(1.0),
            height: small * 1.2,
            gap: (size * 0.15).max(2.0),
            radius: (small * 0.1).max(1.0),
            lift: 0.0,
        }
    }
}

pub fn width(painter: &egui::Painter, marks: &[Mark], size: f32, look: Look) -> f32 {
    let metrics = Metrics::of(size, look);
    marks
        .iter()
        .map(|Mark { attr, .. }| {
            let galley =
                painter.layout_no_wrap(attr.label.to_owned(), metrics.font.clone(), Color32::WHITE);
            galley.size().x + metrics.pad_x * 2.0 + metrics.gap
        })
        .sum()
}

/// `at` は左端と並べる文字の枠の縦の中心。右端を返す。
pub fn draw(
    painter: &egui::Painter,
    at: Pos2,
    marks: &[Mark],
    size: f32,
    look: Look,
    ink: Color32,
    opacity: f32,
) -> f32 {
    let metrics = Metrics::of(size, look);
    let mut x = at.x;
    for Mark { attr, .. } in marks {
        let text = match look {
            Look::Coloured => Color32::WHITE,
            Look::Outlined => ink,
        }
        .gamma_multiply(opacity);
        let galley = painter.layout_no_wrap(attr.label.to_owned(), metrics.font.clone(), text);
        let rect = Rect::from_min_size(
            pos2(x, at.y - metrics.lift - metrics.height / 2.0),
            vec2(galley.size().x + metrics.pad_x * 2.0, metrics.height),
        );
        match look {
            Look::Coloured => {
                painter.rect_filled(rect, metrics.radius, attr.colour.gamma_multiply(opacity));
            }
            Look::Outlined => {
                painter.rect_stroke(
                    rect,
                    metrics.radius,
                    egui::Stroke::new(1.0, ink.gamma_multiply(opacity * 0.8)),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // 文字のインク部分を上下の中央に。文字の枠で揃えると文字ごとに位置がずれる。
        let ink = if galley.mesh_bounds.is_positive() {
            galley.mesh_bounds.center().y
        } else {
            galley.size().y / 2.0
        };
        let y = rect.center().y - ink;
        painter.galley(pos2(rect.left() + metrics.pad_x, y), galley, text);
        x = rect.right() + metrics.gap;
    }
    x
}

/// 番組名の途中で、記号の場所を空けておく文字。どのフォントでも幅があり、何も描かれない。
const SLOT: char = '\t';

/// 文字のすぐ後ろの記号か。
fn follows_text(marks: &[Mark], index: usize) -> bool {
    let at = marks[index].at;
    at > 0 && (index == 0 || marks[index - 1].at != at)
}

/// `job`（文字列は番組名そのまま）の `marks` の位置に、記号の幅の [`SLOT`] を入れて並べる。
pub fn lay(
    painter: &egui::Painter,
    job: LayoutJob,
    marks: &[Mark],
    size: f32,
    look: Look,
) -> Arc<Galley> {
    if marks.is_empty() {
        return painter.layout_job(job);
    }
    const SAMPLE: f32 = 100.0;
    let gap = Metrics::of(size, look).gap;
    let mut laid = LayoutJob {
        text: String::new(),
        sections: Vec::new(),
        ..job.clone()
    };
    let slot = |laid: &mut LayoutJob, index: usize, format: &TextFormat| {
        let mut room = width(painter, &marks[index..=index], size, look);
        if follows_text(marks, index) {
            room += gap;
        }
        let family = format.font_id.family.clone();
        let sample = painter
            .layout_no_wrap(
                SLOT.to_string(),
                FontId::new(SAMPLE, family.clone()),
                Color32::TRANSPARENT,
            )
            .size()
            .x
            .max(1.0);
        laid.append(
            SLOT.encode_utf8(&mut [0u8; 4]),
            0.0,
            TextFormat {
                font_id: FontId::new(room * SAMPLE / sample, family),
                // 幅に合わせた文字の大きさで行を高くしない。
                line_height: format.line_height.or(Some(1.0)),
                ..Default::default()
            },
        );
    };
    let mut next = 0;
    for section in &job.sections {
        let range = section.byte_range.start.0..section.byte_range.end.0;
        let mut from = range.start;
        while next < marks.len() && marks[next].at < range.end {
            let at = marks[next].at;
            if at > from {
                laid.append(&job.text[from..at], 0.0, section.format.clone());
                from = at;
            }
            slot(&mut laid, next, &section.format);
            next += 1;
        }
        if from < range.end {
            laid.append(&job.text[from..range.end], 0.0, section.format.clone());
        }
    }
    if let Some(last) = job.sections.last() {
        for index in next..marks.len() {
            slot(&mut laid, index, &last.format);
        }
    }
    painter.layout_job(laid)
}

/// [`lay`] が空けた場所に記号を描く。省略された所の記号は描かない。`middle` は行の縦の中心。
#[allow(clippy::too_many_arguments)]
pub fn draw_laid(
    painter: &egui::Painter,
    at: Pos2,
    galley: &Galley,
    marks: &[Mark],
    size: f32,
    look: Look,
    ink: Color32,
    opacity: f32,
    middle: impl Fn(&PlacedRow) -> f32,
) {
    let gap = Metrics::of(size, look).gap;
    let slots = galley.rows.iter().flat_map(|row| {
        row.glyphs
            .iter()
            .filter(|glyph| glyph.chr == SLOT)
            .map(move |glyph| (row, glyph.pos.x))
    });
    for (index, (row, x)) in slots.enumerate().take(marks.len()) {
        // 行の先頭に来た記号は左端に揃える。
        let lead = if x > 0.0 && follows_text(marks, index) {
            gap
        } else {
            0.0
        };
        draw(
            painter,
            pos2(at.x + row.pos.x + x + lead, middle(row)),
            &marks[index..=index],
            size,
            look,
            ink,
            opacity,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_line(
    painter: &egui::Painter,
    at: Pos2,
    width_room: f32,
    titled: &Titled,
    font: FontId,
    colour: Color32,
    look: Look,
    opacity: f32,
) -> f32 {
    let size = font.size;
    let (lead, inner, tail) = titled.split();
    // 番組名を省略しても、前と後ろの記号は残す。
    let ends = width(painter, lead, size, look) + width(painter, tail, size, look);
    let mut job = LayoutJob::single_section(
        titled.name.clone(),
        TextFormat {
            font_id: font,
            color: colour,
            ..Default::default()
        },
    );
    job.wrap = TextWrapping::truncate_at_width((width_room - ends).max(0.0));
    let name = lay(painter, job, inner, size, look);
    let y = crate::ui::seat_em(&name, at.y - size / 2.0, size);
    // 名前のインク部分の中央に揃える（文字の枠だとフォントによって浮いて見える）。
    let middle = if name.mesh_bounds.is_positive() {
        y + name.mesh_bounds.center().y
    } else {
        at.y
    };
    let mut x = draw(
        painter,
        pos2(at.x, middle),
        lead,
        size,
        look,
        colour,
        opacity,
    );
    painter.galley(pos2(x, y), name.clone(), colour);
    draw_laid(
        painter,
        pos2(x, y),
        &name,
        inner,
        size,
        look,
        colour,
        opacity,
        |_| middle,
    );
    x += name.size().x;
    if !tail.is_empty() {
        x += Metrics::of(size, look).gap;
        x = draw(painter, pos2(x, middle), tail, size, look, colour, opacity);
    }
    x
}

/// 記号も文字と一緒に折り返す。使った高さを返す。
pub fn draw_wrapped(
    painter: &egui::Painter,
    at: Pos2,
    width_room: f32,
    titled: &Titled,
    font: FontId,
    colour: Color32,
    leading: f32,
) -> f32 {
    let size = font.size;
    let look = Look::Coloured;
    let mut job = LayoutJob::single_section(
        titled.name.clone(),
        TextFormat {
            font_id: font,
            color: colour,
            line_height: Some(leading),
            ..Default::default()
        },
    );
    job.wrap.max_width = width_room;
    let galley = lay(painter, job, &titled.marks, size, look);
    painter.galley(at, galley.clone(), colour);
    draw_laid(
        painter,
        at,
        &galley,
        &titled.marks,
        size,
        look,
        colour,
        1.0,
        |row| {
            let bounds = row.visuals.mesh_bounds;
            let middle = if bounds.is_positive() {
                bounds.center().y
            } else {
                leading / 2.0
            };
            at.y + row.pos.y + middle
        },
    );
    galley.size().y.max(leading)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(marks: &[Mark]) -> Vec<&'static str> {
        marks.iter().map(|mark| mark.attr.label).collect()
    }

    /// 記号を書かれた位置に戻した番組名。
    fn spelled(title: &str) -> String {
        let titled = titled(title);
        let mut out = String::new();
        let mut from = 0;
        for mark in &titled.marks {
            out.push_str(&titled.name[from..mark.at]);
            out.push_str(&format!("<{}>", mark.attr.label));
            from = mark.at;
        }
        out + &titled.name[from..]
    }

    #[test]
    fn marks_stay_where_they_are_written() {
        assert_eq!(
            spelled("🈟連続テレビ小説　架空の朝🈑🈔"),
            "<新>連続テレビ小説　架空の朝<字><二>"
        );
        assert_eq!(spelled("🈑🈞ニュース"), "<字><再>ニュース");
        assert_eq!(spelled("ドラマ🈞🈟"), "ドラマ<再><新>");
        assert_eq!(spelled("架空劇場🈑　第3話"), "架空劇場<字>　第3話");
        assert_eq!(spelled("[字] ニュース [再] "), "<字>ニュース<再>");
        assert_eq!(spelled("🈑"), "<字>");
        assert_eq!(spelled("番組"), "番組");
    }

    #[test]
    fn a_title_splits_into_its_ends_and_its_middle() {
        let got = titled("🈟架空🈑劇場🈔🈞");
        let (lead, inner, tail) = got.split();
        assert_eq!(labels(lead), vec!["新"]);
        assert_eq!(labels(inner), vec!["字"]);
        assert_eq!(labels(tail), vec!["二", "再"]);
    }

    #[test]
    fn legacy_and_substituted_forms_are_read() {
        assert_eq!(
            spelled("[新]ドラマ(字)【無料】 [4K]"),
            "<新>ドラマ<字><無><4K>"
        );
        assert_eq!(
            spelled("【字】[二]（解）ニュース ［生］"),
            "<字><二><解>ニュース<生>"
        );
        for plain in ["[COOL]な番組", "[字/日英]映画", "(A)組"] {
            assert_eq!(spelled(plain), plain);
        }
    }

    #[test]
    fn a_repeated_letter_repeats() {
        assert_eq!(spelled("🈑番組🈑"), "<字>番組<字>");
    }

    #[test]
    fn a_description_keeps_its_letters() {
        assert_eq!(described("🈖音声解説あり🈑"), "[解]音声解説あり[字]");
        assert_eq!(described("第一部(前)【解】"), "第一部(前)【解】");
        assert_eq!(described("🄰🈗"), "🄰[天]");
    }

    #[test]
    fn the_name_keeps_room_for_the_marks_inside_it() {
        let context = egui::Context::default();
        let mut seen = false;
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            seen = true;
            let painter = ui.painter();
            let got = titled("🈟AAA🈑🈔 BBB BBB🈞");
            let room = |wide: f32| {
                let mut job = LayoutJob::simple(
                    got.name.clone(),
                    FontId::proportional(20.0),
                    Color32::WHITE,
                    wide,
                );
                job.sections[0].format.line_height = Some(24.0);
                lay(painter, job, &got.marks, 20.0, Look::Coloured)
            };
            let slots = |galley: &Galley| -> Vec<(f32, f32)> {
                galley
                    .rows
                    .iter()
                    .flat_map(|row| &row.glyphs)
                    .filter(|glyph| glyph.chr == SLOT)
                    .map(|glyph| (glyph.pos.x, glyph.advance_width))
                    .collect()
            };
            let one = room(f32::INFINITY);
            let found = slots(&one);
            assert_eq!(found.len(), 4);
            assert_eq!(found[0].0, 0.0);
            let gap = Metrics::of(20.0, Look::Coloured).gap;
            for (index, (_, wide)) in found.iter().enumerate() {
                let badge = width(painter, &got.marks[index..=index], 20.0, Look::Coloured);
                let lead = if follows_text(&got.marks, index) {
                    gap
                } else {
                    0.0
                };
                assert!((wide - badge - lead).abs() < 1.0, "{index}: {wide}");
            }
            assert_eq!(one.size().y, 24.0);
            let folded = room(one.size().x * 0.6);
            assert!(folded.rows.len() > 1);
            assert_eq!(slots(&folded).len(), 4);
            assert_eq!(folded.size().y, 24.0 * folded.rows.len() as f32);
        });
        assert!(seen);
    }

    #[test]
    fn bracketed_spells_the_letters_out() {
        assert_eq!(bracketed("🈟架空の朝🈑🈔"), "[新]架空の朝[字][二]");
        assert_eq!(bracketed("🈗天気"), "[天]天気");
        assert_eq!(bracketed("🆞映画"), "[4K]映画");
    }

    #[test]
    fn unknown_enclosed_letters_are_only_removed() {
        assert_eq!(spelled("🈗天気🈙映画"), "天気映画");
    }
}
