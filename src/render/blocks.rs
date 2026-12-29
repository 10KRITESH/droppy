use super::{
    tokens::{CODE_PAD, CODE_ROW_H, COPY_ICON_SIZE, FONT_BODY, FONT_CODE, TRANSCRIPT_ROW_H},
    wrap_bounded,
};
use crate::{
    font::{FaceKind, Font},
    format::{DocBlock, SpanStyle, StyledSpan},
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Question,
    Answer,
    CodeBlock,
    Waiting,
    Error,
    Details,
    CopyButton,
}

#[derive(Clone)]
pub struct SpanPiece {
    pub text: String,
    pub style: SpanStyle,
    pub url: Option<Arc<str>>,
    pub x: f32,
    pub w: f32,
}

pub struct Block {
    pub kind: Kind,
    pub rows: Vec<Vec<SpanPiece>>,
    pub(super) code_lines: Vec<std::ops::Range<usize>>,
    pub raw_text: Option<Arc<str>>,
    pub width: f32,
    pub top: f32,
}

impl Block {
    pub const COPY_GAP: f32 = 2.;
    pub const COPY_SIZE: f32 = COPY_ICON_SIZE;
    pub fn history_gap(&self, index: usize) -> f32 {
        if self.kind == Kind::CopyButton {
            Self::COPY_GAP
        } else if index <= 1 {
            14.
        } else {
            10.
        }
    }

    pub fn append_copy(blocks: &mut Vec<Self>, top: &mut f32, text: &str) {
        if text.is_empty() {
            return;
        }
        *top += Self::COPY_GAP;
        let button = Block {
            kind: Kind::CopyButton,
            rows: Vec::new(),
            code_lines: Vec::new(),
            raw_text: Some(Arc::from(text)),
            width: Self::COPY_SIZE,
            top: *top,
        };
        *top += button.height();
        blocks.push(button);
    }
    pub fn height(&self) -> f32 {
        match self.kind {
            Kind::CopyButton => Self::COPY_SIZE,
            Kind::Question => self.rows.len() as f32 * TRANSCRIPT_ROW_H + 12.,
            Kind::CodeBlock => self.code_lines.len() as f32 * CODE_ROW_H + 30.,
            _ => self.rows.len() as f32 * TRANSCRIPT_ROW_H,
        }
    }
    #[cfg(test)]
    pub fn row_texts(&self) -> impl Iterator<Item = String> + '_ {
        self.rows
            .iter()
            .map(|pieces| pieces.iter().map(|p| p.text.as_str()).collect())
    }
}

fn plain_rows(
    f: &mut Font,
    text: &str,
    max_w: f32,
    max_rows: usize,
) -> (Vec<Vec<SpanPiece>>, f32, bool) {
    let (lines, width, truncated) = wrap_bounded(f, text, max_w, max_rows);
    let rows = lines
        .into_iter()
        .map(|s| {
            vec![SpanPiece {
                text: s,
                style: SpanStyle::Normal,
                url: None,
                x: 0.,
                w: 0.,
            }]
        })
        .collect();
    (rows, width, truncated)
}

// Keep one shared code string. Only visible byte ranges need painting.
fn code_rows(
    f: &mut Font,
    code: &str,
    max_w: f32,
    max_rows: usize,
) -> (Vec<std::ops::Range<usize>>, bool) {
    if max_rows == 0 {
        return (Vec::new(), true);
    }
    let scale = FONT_CODE / f.em;
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = 0.;
    for (i, ch) in code.char_indices() {
        if ch == '\n' {
            rows.push(start..i);
            if rows.len() >= max_rows {
                return (rows, i + 1 < code.len());
            }
            start = i + 1;
            used = 0.;
            continue;
        }
        let w = f.advance_kind(ch, FaceKind::Mono) * scale;
        if used + w > max_w && start < i {
            rows.push(start..i);
            if rows.len() >= max_rows {
                return (rows, true);
            }
            start = i;
            used = 0.;
        }
        used += w;
    }
    if start < code.len() || rows.is_empty() {
        rows.push(start..code.len());
    }
    (rows, false)
}

fn span_face(style: SpanStyle) -> (FaceKind, f32) {
    match style {
        SpanStyle::Bold => (FaceKind::Bold, FONT_BODY),
        SpanStyle::Code => (FaceKind::Mono, FONT_CODE),
        SpanStyle::Normal | SpanStyle::Link => (FaceKind::Regular, FONT_BODY),
    }
}

fn styled_rows(
    f: &mut Font,
    spans: &[StyledSpan],
    max_w: f32,
    budget: usize,
) -> (Vec<Vec<SpanPiece>>, f32, usize, bool) {
    let mut rows: Vec<Vec<SpanPiece>> = Vec::new();
    let mut current: Vec<SpanPiece> = Vec::new();
    let mut x = 0_f32;
    let mut longest = 0_f32;
    let mut used_cost = 0usize;
    let mut truncated = false;

    let flush_row = |f: &mut Font,
                     rows: &mut Vec<Vec<SpanPiece>>,
                     current: &mut Vec<SpanPiece>,
                     x: &mut f32,
                     longest: &mut f32,
                     used_cost: &mut usize| {
        if let Some(last) = current.last_mut() {
            let trimmed = last.text.trim_end_matches(' ');
            if trimmed.len() < last.text.len() {
                let (kind, size) = span_face(last.style);
                let spaces = (last.text.len() - trimmed.len()) as f32;
                last.w = (last.w - spaces * f.advance_kind(' ', kind) * size / f.em).max(0.);
                last.text.truncate(trimmed.len());
            }
        }
        let end_x = current.last().map_or(0., |p| p.x + p.w);
        *longest = (*longest).max(end_x);
        *used_cost += current.len().max(1);
        rows.push(std::mem::take(current));
        *x = 0.;
    };

    'outer: for span in spans {
        let (kind, size) = span_face(span.style);
        let scale = size / f.em;
        let pad = if span.style == SpanStyle::Code {
            CODE_PAD
        } else {
            0.
        };
        for (line_idx, para) in span.text.split('\n').enumerate() {
            if line_idx > 0 {
                flush_row(
                    f,
                    &mut rows,
                    &mut current,
                    &mut x,
                    &mut longest,
                    &mut used_cost,
                );
                if used_cost >= budget {
                    truncated = true;
                    break 'outer;
                }
            }
            for word in para.split_inclusive(' ') {
                let mut word_w = if word.trim().is_empty() { 0. } else { pad * 2. };
                for c in word.chars() {
                    word_w += f.advance_kind(c, kind) * scale;
                    if x + word_w > max_w {
                        break;
                    }
                }
                if x + word_w > max_w && !current.is_empty() {
                    flush_row(
                        f,
                        &mut rows,
                        &mut current,
                        &mut x,
                        &mut longest,
                        &mut used_cost,
                    );
                    if used_cost >= budget {
                        truncated = true;
                        break 'outer;
                    }
                }
                let start_x = x + if span.style == SpanStyle::Code {
                    pad
                } else {
                    0.
                };
                let mut piece_text = String::new();
                let mut piece_w = 0_f32;
                let mut cur_x = start_x;
                for ch in word.chars() {
                    let w = f.advance_kind(ch, kind) * scale;
                    if cur_x + w > max_w && (!current.is_empty() || !piece_text.is_empty()) {
                        if !piece_text.is_empty() {
                            current.push(SpanPiece {
                                text: std::mem::take(&mut piece_text),
                                style: span.style,
                                url: span.url.clone(),
                                x: cur_x - piece_w,
                                w: piece_w,
                            });
                        }
                        flush_row(
                            f,
                            &mut rows,
                            &mut current,
                            &mut x,
                            &mut longest,
                            &mut used_cost,
                        );
                        if used_cost >= budget {
                            truncated = true;
                            break 'outer;
                        }
                        cur_x = if span.style == SpanStyle::Code {
                            pad
                        } else {
                            0.
                        };
                        piece_w = 0.;
                    }
                    cur_x += w;
                    piece_w += w;
                    piece_text.push(ch);
                }
                if !piece_text.is_empty() {
                    let px = cur_x - piece_w;
                    if span.style != SpanStyle::Code
                        && let Some(last) = current
                            .last_mut()
                            .filter(|last| last.style == span.style && last.url == span.url)
                    {
                        last.text.push_str(&piece_text);
                        last.w += piece_w;
                    } else {
                        current.push(SpanPiece {
                            text: piece_text,
                            style: span.style,
                            url: span.url.clone(),
                            x: px,
                            w: piece_w,
                        });
                    }
                    x = cur_x
                        + if span.style == SpanStyle::Code {
                            pad
                        } else {
                            0.
                        };
                }
            }
        }
    }
    if !truncated && (!current.is_empty() || rows.is_empty()) {
        flush_row(
            f,
            &mut rows,
            &mut current,
            &mut x,
            &mut longest,
            &mut used_cost,
        );
    }
    (rows, longest.ceil(), used_cost, truncated)
}

// Bound work before Markdown parsing, including inputs made mostly of newlines.
fn display_prefix(text: &str) -> &str {
    let prefix = &text[..text.floor_char_boundary(text.len().min(64 * 1024))];
    let end = prefix
        .match_indices('\n')
        .nth(1023)
        .map_or(prefix.len(), |(i, _)| i);
    &prefix[..end]
}

pub fn block_cost(block: &Block) -> usize {
    block.rows.iter().map(|row| row.len().max(1)).sum::<usize>() + block.code_lines.len()
}

pub fn wrap_widths(panel_width: f32) -> (f32, f32, f32) {
    let panel_w = panel_width.clamp(420., 580.);
    let prose = (panel_w - 64.).clamp(240., 456.);
    let code = (panel_w - 86.).clamp(220., 434.);
    let question = (panel_w - 160.).clamp(200., 360.);
    (prose, code, question)
}

#[cfg(test)]
pub fn build_doc_blocks(f: &mut Font, text: &str, top: f32) -> (Vec<Block>, f32) {
    build_doc_blocks_with_width(f, text, top, 456., 434.)
}

pub fn build_doc_blocks_with_width(
    f: &mut Font,
    text: &str,
    mut top: f32,
    prose_w: f32,
    code_w: f32,
) -> (Vec<Block>, f32) {
    let mut out = Vec::new();
    let prefix = display_prefix(text);
    let mut truncated = prefix.len() != text.len();
    let mut budget = 4096usize;
    // A partial fence must never acquire a full-block Copy button.
    let docs = if truncated {
        let preview = build_plain_block_inner(f, Kind::Answer, prefix, top, prose_w, false);
        top += preview.height();
        out.push(preview);
        Vec::new()
    } else {
        crate::format::parse(prefix)
    };
    for doc in docs {
        if budget == 0 {
            truncated = true;
            break;
        }
        if !out.is_empty() {
            top += 10.;
        }
        let (block, cost, cut) = match doc {
            DocBlock::Prose(spans) => {
                let (rows, width, cost, cut) = styled_rows(f, &spans, prose_w, budget);
                (
                    Block {
                        kind: Kind::Answer,
                        rows,
                        code_lines: Vec::new(),
                        raw_text: None,
                        width,
                        top,
                    },
                    cost,
                    cut,
                )
            }
            DocBlock::CodeBlock { code, .. } => {
                let (lines, cut) = code_rows(f, &code, code_w, budget);
                let cost = lines.len();
                (
                    Block {
                        kind: Kind::CodeBlock,
                        rows: Vec::new(),
                        code_lines: lines,
                        raw_text: Some(code),
                        width: code_w,
                        top,
                    },
                    cost,
                    cut,
                )
            }
        };
        budget = budget.saturating_sub(cost);
        top += block.height();
        out.push(block);
        if cut {
            truncated = true;
            break;
        }
    }
    if truncated {
        top += 10.;
        let note = build_plain_block_with_width(
            f,
            Kind::Details,
            "Preview limited. Copy the latest reply for the full text.",
            top,
            prose_w,
        );
        top += note.height();
        out.push(note);
    }
    if out.is_empty() {
        let (rows, width, _) = plain_rows(f, "", prose_w, 1);
        let b = Block {
            kind: Kind::Answer,
            rows,
            code_lines: Vec::new(),
            raw_text: None,
            width,
            top,
        };
        top += b.height();
        out.push(b);
    }
    (out, top)
}

#[cfg(test)]
pub fn build_plain_block(f: &mut Font, kind: Kind, text: &str, top: f32) -> Block {
    let max_w = if kind == Kind::Question { 360. } else { 456. };
    build_plain_block_with_width(f, kind, text, top, max_w)
}

pub fn build_plain_block_with_width(
    f: &mut Font,
    kind: Kind,
    text: &str,
    top: f32,
    max_w: f32,
) -> Block {
    build_plain_block_inner(f, kind, text, top, max_w, true)
}

fn build_plain_block_inner(
    f: &mut Font,
    kind: Kind,
    text: &str,
    top: f32,
    max_w: f32,
    mark_truncated: bool,
) -> Block {
    let prefix = display_prefix(text);
    let prefix_truncated = prefix.len() != text.len();
    let (mut rows, mut width, layout_truncated) = plain_rows(f, prefix, max_w, 2048);
    if mark_truncated && (layout_truncated || prefix_truncated) {
        let marker = "… (preview limited)";
        let marker_w: f32 = marker
            .chars()
            .map(|c| f.advance_kind(c, FaceKind::Regular))
            .sum::<f32>()
            * FONT_BODY
            / f.em;
        width = width.max(marker_w.ceil());
        let note = vec![SpanPiece {
            text: marker.into(),
            style: SpanStyle::Normal,
            url: None,
            x: 0.,
            w: 0.,
        }];
        if layout_truncated || rows.len() >= 2048 {
            if let Some(last) = rows.last_mut() {
                *last = note;
            } else {
                rows.push(note);
            }
        } else {
            rows.push(note);
        }
    }
    Block {
        kind,
        rows,
        code_lines: Vec::new(),
        raw_text: None,
        width,
        top,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pathological_blank_lines_stay_bounded() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let fenced = format!("```\n{}end\n```", "\n".repeat(100_000));
        let (blocks, _) = build_doc_blocks(&mut f, &fenced, 0.);
        let total_cost: usize = blocks.iter().map(block_cost).sum();
        assert!(total_cost <= 2048);
        assert!(blocks.iter().all(|b| b.raw_text.is_none()));
        let plain = build_plain_block(&mut f, Kind::Details, &"a".repeat(80_000), 0.);
        assert!(plain.rows.len() <= 2048);
        assert_eq!(
            plain.row_texts().last().as_deref(),
            Some("… (preview limited)")
        );
    }
    #[test]
    fn plain_block_marks_display_prefix_truncation_under_row_cap() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let many_lines = "x\n".repeat(1100);
        let blk = build_plain_block(&mut f, Kind::Details, &many_lines, 0.);
        assert!(blk.rows.len() < 2048);
        assert_eq!(
            blk.row_texts().last().as_deref(),
            Some("… (preview limited)")
        );

        let over_64k = "a".repeat(70_000);
        let blk_bytes = build_plain_block(&mut f, Kind::Details, &over_64k, 0.);
        assert!(blk_bytes.rows.len() < 2048);
        assert_eq!(
            blk_bytes.row_texts().last().as_deref(),
            Some("… (preview limited)")
        );
    }
    #[test]
    fn code_rows_does_not_append_phantom_row_on_trailing_newline() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let (rows, truncated) = code_rows(&mut f, "a\nb\n", 434., 10);
        assert!(!truncated);
        assert_eq!(rows.len(), 2);
        assert_eq!(&"a\nb\n"[rows[0].clone()], "a");
        assert_eq!(&"a\nb\n"[rows[1].clone()], "b");

        let (empty, _) = code_rows(&mut f, "", 434., 10);
        assert_eq!(empty.len(), 1);
        assert_eq!(&""[empty[0].clone()], "");

        let (single_nl, _) = code_rows(&mut f, "\n", 434., 10);
        assert_eq!(single_nl.len(), 1);
        assert_eq!(&"\n"[single_nl[0].clone()], "");
    }
    #[test]
    fn wrap_widths_scale_for_narrow_panel() {
        assert_eq!(wrap_widths(520.), (456., 434., 360.));
        let (prose, code, question) = wrap_widths(420.);
        assert_eq!((prose, code, question), (356., 334., 260.));

        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let long_prose = "word ".repeat(80);
        let (blocks, _) = build_doc_blocks_with_width(&mut f, &long_prose, 0., prose, code);
        assert!(blocks[0].width <= prose + 1.);
        assert!(blocks[0].rows.len() > 1);

        let long_code = format!("```\n{}\n```", "x".repeat(120));
        let (code_blocks, _) = build_doc_blocks_with_width(&mut f, &long_code, 0., prose, code);
        assert_eq!(code_blocks[0].width, code);
        assert!(code_blocks[0].code_lines.len() > 1);

        let q = build_plain_block_with_width(&mut f, Kind::Question, &long_prose, 0., question);
        assert!(q.width <= question + 1.);
    }

    proptest::proptest! {
        #[test]
        fn display_prefix_bounded_char_aligned_and_idempotent(
            text in "[a-zA-Z0-9é🐧\n ]{0,2000}"
        ) {
            let p1 = display_prefix(&text);
            let p2 = display_prefix(p1);
            proptest::prop_assert_eq!(p1, p2);
            proptest::prop_assert!(p1.len() <= 64 * 1024);
            proptest::prop_assert!(p1.lines().count() <= 1024);
            proptest::prop_assert!(text.is_char_boundary(p1.len()));
        }
    }
}
