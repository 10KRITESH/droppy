use super::{
    tokens::{self, CODE_PAD, COPY_ICON_SIZE, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS},
    wrap_bounded,
};
use crate::{
    font::{FaceKind, Font},
    format::{DocBlock, SpanStyle, StyledSpan},
};
use std::{sync::Arc, time::Instant};
use unicode_segmentation::UnicodeSegmentation;

// Shared by fresh layout, history reflow and painting. Keep the optical insets
// independent of the shape radii and the type's baseline independent of size.
pub(super) mod metrics {
    use super::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
    pub const TURN_GAP: f32 = SPACE_LG + SPACE_XS;
    pub const BLOCK_GAP: f32 = SPACE_MD + SPACE_XS;
    pub const QUESTION_PAD_X: f32 = 13.;
    pub const QUESTION_PAD_Y: f32 = SPACE_LG / 2.;
    pub const QUESTION_QUOTE_INDENT: f32 = 10.;
    pub const QUESTION_QUOTE_GAP: f32 = 6.;
    pub const CODE_OUTSET: f32 = SPACE_LG / 2.;
    pub const CODE_BOTTOM_PAD: f32 = SPACE_MD + SPACE_XS;
    pub const CODE_HEADER_BASE: f32 = 16.5;
    pub const CODE_COPY_WIDTH: f32 = 48.;
    pub const CODE_COPIED_WIDTH: f32 = CODE_COPY_WIDTH + SPACE_LG;
    pub const CODE_BASE: f32 = 13.;
    pub const INLINE_ASCENT: f32 = 12.2;
    pub const INLINE_HEIGHT: f32 = 16.5;
    // One threshold for choosing a presentation and sizing the actual grid.
    pub const TABLE_COL_MIN: f32 = 100.;
    pub const TABLE_CELL_INSET: f32 = SPACE_SM;
    pub const TABLE_GUTTER: f32 = 2. * TABLE_CELL_INSET + SPACE_XS;
    pub const TABLE_RULE_Y: f32 = 3.;
}
use metrics::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Question,
    Answer,
    CodeBlock,
    Waiting,
    Steps,
    Error,
    Details,
    CopyButton,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StepRow {
    pub verb: String,
    pub target: String,
    pub raw_command: String,
    pub args_preview: String,
    pub output_preview: String,
    pub exit_status: Option<String>,
    pub expanded: bool,
    pub running: bool,
    pub failed: bool,
    pub cancelled: bool,
    pub elapsed_ms: u64,
    pub completed_at: Option<Instant>,
    pub failed_at: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StepsMeta {
    pub turn_index: usize,
    pub expanded: bool,
    pub running: bool,
    pub awaiting_approval: bool,
    pub total_ms: u64,
    pub has_failed: bool,
    pub has_cancelled: bool,
    pub arrived_at: Option<Instant>,
    pub collapsed_at: Option<Instant>,
    pub rows: Vec<StepRow>,
}

#[derive(Clone)]
pub struct SpanPiece {
    pub text: String,
    // On the final piece of a row, None means a real newline. A soft
    // break restores only the spaces removed by the wrapping algorithm.
    pub(super) wrap_spaces: Option<u32>,
    pub(super) col: Option<usize>,
    pub style: SpanStyle,
    pub url: Option<Arc<str>>,
    pub x: f32,
    pub w: f32,
}

pub(super) struct TableMeta {
    pub header_rows: usize,
    pub row_seps: Vec<usize>,
    pub stacked: bool,
}

pub struct Block {
    pub kind: Kind,
    pub rows: Vec<Vec<SpanPiece>>,
    pub(super) row_quotes: Vec<bool>,
    pub(super) table: Option<TableMeta>,
    pub(super) steps: Option<StepsMeta>,
    pub(super) code_lines: Vec<std::ops::Range<usize>>,
    pub(super) code_lang: Option<Arc<str>>,
    pub raw_text: Option<Arc<str>>,
    pub(super) submitted_at: Option<Instant>,
    pub width: f32,
    pub top: f32,
}

impl Block {
    pub const COPY_GAP: f32 = SPACE_XS;
    pub const COPY_SIZE: f32 = COPY_ICON_SIZE;
    pub const CODE_HEADER_H: f32 = Self::COPY_SIZE + SPACE_XS;
    pub const STEPS_HEADER_H: f32 = 30.;
    pub const STEPS_ROW_H: f32 = 31.;
    pub const STEPS_DETAIL_H: f32 = 52.;
    pub const STEPS_COMPACT_H: f32 = 44.;
    pub const STEPS_PILL_H: f32 = 28.;
    pub fn history_gap(&self, index: usize) -> f32 {
        if self.kind == Kind::CopyButton {
            Self::COPY_GAP
        } else if index <= 1 {
            TURN_GAP
        } else {
            BLOCK_GAP
        }
    }

    pub(super) fn from_steps(meta: StepsMeta, top: f32, width: f32) -> Self {
        Self {
            kind: Kind::Steps,
            rows: Vec::new(),
            row_quotes: Vec::new(),
            table: None,
            steps: Some(meta),
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: None,
            submitted_at: None,
            width,
            top,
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
            row_quotes: Vec::new(),
            table: None,
            steps: None,
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: Some(Arc::from(text)),
            submitted_at: None,
            width: Self::COPY_SIZE,
            top: *top,
        };
        *top += button.height();
        blocks.push(button);
    }
    pub fn height(&self) -> f32 {
        match self.kind {
            Kind::CopyButton => Self::COPY_SIZE,
            Kind::Steps => match &self.steps {
                Some(meta) if meta.expanded => {
                    let rows_h: f32 = meta
                        .rows
                        .iter()
                        .map(|r| {
                            Self::STEPS_ROW_H + if r.expanded { Self::STEPS_DETAIL_H } else { 0. }
                        })
                        .sum();
                    Self::STEPS_HEADER_H + rows_h + 10.
                }
                Some(meta) if meta.running => Self::STEPS_COMPACT_H,
                Some(_) => Self::STEPS_PILL_H,
                None => 0.,
            },
            Kind::Question => {
                let quote_gap =
                    if self.row_quotes.first().copied().unwrap_or(false) && self.rows.len() > 1 {
                        QUESTION_QUOTE_GAP
                    } else {
                        0.
                    };
                self.rows.len() as f32 * super::scaled_row_h() + 2. * QUESTION_PAD_Y + quote_gap
            }
            Kind::CodeBlock => {
                self.code_lines.len() as f32 * super::scaled_code_row_h()
                    + Self::CODE_HEADER_H
                    + CODE_BOTTOM_PAD
            }
            _ => {
                let extra = if self.table.is_some() { SPACE_MD } else { 0. };
                self.rows.len() as f32 * super::scaled_row_h() + extra
            }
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
        .map(|(s, wrap_spaces)| {
            vec![SpanPiece {
                text: s,
                wrap_spaces,
                col: None,
                style: SpanStyle::Normal,
                url: None,
                x: 0.,
                w: 0.,
            }]
        })
        .collect();
    (rows, width, truncated)
}

fn is_code_break_char(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '/' | '_' | ',' | '(' | ')' | '.' | ':' | ';' | '-' | '=' | '|' | '&'
    )
}

// Keep one shared code string. Only visible byte ranges need painting.
// Prefer delimiter/token breaks in the last 40% of the line before hard grapheme wrap.
fn code_rows(
    f: &mut Font,
    code: &str,
    max_w: f32,
    max_rows: usize,
) -> (Vec<std::ops::Range<usize>>, bool) {
    if max_rows == 0 {
        return (Vec::new(), true);
    }
    let scale = super::scaled_code() / f.em;
    let mut rows = Vec::new();
    let mut line_start = 0usize;
    let mut used = 0_f32;
    let mut last_break: Option<(usize, f32)> = None; // (byte_end_after_break, width_at_break)
    let iter = code.grapheme_indices(true);

    for (i, g) in iter {
        if g == "\n" || g == "\r\n" {
            rows.push(line_start..i);
            if rows.len() >= max_rows {
                return (rows, i + g.len() < code.len());
            }
            line_start = i + g.len();
            used = 0.;
            last_break = None;
            continue;
        }
        let w: f32 = g
            .chars()
            .map(|ch| f.advance_kind(ch, FaceKind::Mono) * scale)
            .sum();
        if used + w > max_w && line_start < i {
            let cut = if let Some((bp, bw)) = last_break
                && bp > line_start
                && bp <= i
                && bw >= max_w * 0.58
            {
                bp
            } else {
                i
            };
            rows.push(line_start..cut);
            if rows.len() >= max_rows {
                return (rows, true);
            }
            line_start = cut;
            // Measure remaining slice from `cut` through current grapheme `g`.
            used = code[cut..i + g.len()]
                .chars()
                .map(|ch| f.advance_kind(ch, FaceKind::Mono) * scale)
                .sum();
            last_break = None;
            if g.chars().all(is_code_break_char) {
                last_break = Some((i + g.len(), used));
            }
            continue;
        }
        used += w;
        if g.chars().all(is_code_break_char) {
            last_break = Some((i + g.len(), used));
        }
    }
    if line_start < code.len() || rows.is_empty() {
        rows.push(line_start..code.len());
    }
    (rows, false)
}

pub(super) fn span_face(style: SpanStyle) -> (FaceKind, f32) {
    match style {
        SpanStyle::Bold => (FaceKind::Bold, super::scaled_body()),
        SpanStyle::Italic => (FaceKind::Italic, super::scaled_body()),
        SpanStyle::Code => (FaceKind::Mono, super::scaled_code()),
        SpanStyle::Normal | SpanStyle::Link => (FaceKind::Regular, super::scaled_body()),
    }
}

fn is_closing_punct(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(
        chars.next(),
        Some('.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '…')
    )
}

/// Detect list or blockquote prefix on the first plain span of a paragraph line,
/// returning `(hanging_indent_px, is_blockquote)`.
fn detect_line_prefix(f: &mut Font, text: &str, max_w: f32) -> (f32, bool) {
    let scale = super::scaled_body() / f.em;
    let measure = |f: &mut Font, s: &str| -> f32 {
        s.chars()
            .map(|c| f.advance_kind(c, FaceKind::Regular) * scale)
            .sum()
    };
    if text.starts_with("› ") {
        let mut len = 0;
        while text[len..].starts_with("› ") {
            len += "› ".len();
        }
        return (measure(f, &text[..len]).min(max_w * 0.45), true);
    }
    let spaces = text.bytes().take_while(|&b| b == b' ').count();
    let after = &text[spaces..];
    if after.starts_with("• ") {
        let prefix = &text[..spaces + "• ".len()];
        return (measure(f, prefix).min(max_w * 0.45), false);
    }
    let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && after[digits..].starts_with(". ") {
        let prefix = &text[..spaces + digits + 2];
        return (measure(f, prefix).min(max_w * 0.45), false);
    }
    (0., false)
}

fn measure_span_text(f: &mut Font, text: &str, style: SpanStyle) -> f32 {
    let (kind, size) = span_face(style);
    let scale = size / f.em;
    text.chars().map(|c| f.advance_kind(c, kind) * scale).sum()
}

/// Compute trailing closing punctuation width attached immediately after `span_idx`
/// so punctuation like `.` after `[docs](...)` never wraps orphaned onto a new line.
fn attached_punct_width(
    f: &mut Font,
    spans: &[StyledSpan],
    span_idx: usize,
    para_is_last: bool,
) -> f32 {
    if !para_is_last {
        return 0.;
    }
    let Some(next) = spans.get(span_idx + 1) else {
        return 0.;
    };
    let head = next.text.split([' ', '\n']).next().unwrap_or("");
    if !head.is_empty() && is_closing_punct(head) {
        measure_span_text(f, head, next.style)
    } else {
        0.
    }
}

pub(super) fn styled_rows(
    f: &mut Font,
    spans: &[StyledSpan],
    max_w: f32,
    budget: usize,
) -> (Vec<Vec<SpanPiece>>, Vec<bool>, f32, usize, bool) {
    let mut rows: Vec<Vec<SpanPiece>> = Vec::new();
    let mut row_quotes: Vec<bool> = Vec::new();
    let mut current: Vec<SpanPiece> = Vec::new();
    let mut x = 0_f32;
    let mut longest = 0_f32;
    let mut used_cost = 0usize;
    let mut truncated = false;
    let mut line_indent = 0_f32;
    let mut line_quote = false;
    let mut at_para_start = true;

    let flush_row = |f: &mut Font,
                     rows: &mut Vec<Vec<SpanPiece>>,
                     row_quotes: &mut Vec<bool>,
                     current: &mut Vec<SpanPiece>,
                     x: &mut f32,
                     longest: &mut f32,
                     used_cost: &mut usize,
                     next_indent: f32,
                     quote: bool,
                     soft: Option<u32>| {
        if let Some(last) = current.last_mut() {
            let trimmed = last.text.trim_end_matches(' ');
            last.wrap_spaces = soft.map(|extra| extra + (last.text.len() - trimmed.len()) as u32);
            if trimmed.len() < last.text.len() {
                let (kind, size) = span_face(last.style);
                let spaces = (last.text.len() - trimmed.len()) as f32;
                last.w = (last.w - spaces * f.advance_kind(' ', kind) * size / f.em).max(0.);
                last.text.truncate(trimmed.len());
            }
            if last.text.is_empty() {
                let ws = current.pop().and_then(|p| p.wrap_spaces);
                if let Some(prev) = current.last_mut() {
                    prev.wrap_spaces = ws;
                }
            }
        }
        let end_x = current.last().map_or(0., |p| p.x + p.w);
        *longest = (*longest).max(end_x);
        *used_cost += current.len().max(1);
        rows.push(std::mem::take(current));
        row_quotes.push(quote);
        *x = next_indent;
    };

    'outer: for (span_idx, span) in spans.iter().enumerate() {
        let (kind, size) = span_face(span.style);
        let scale = size / f.em;
        let pad = if span.style == SpanStyle::Code {
            CODE_PAD
        } else {
            0.
        };
        let paras: Vec<&str> = span.text.split('\n').collect();
        let para_count = paras.len();
        for (line_idx, para) in paras.into_iter().enumerate() {
            if line_idx > 0 {
                flush_row(
                    f,
                    &mut rows,
                    &mut row_quotes,
                    &mut current,
                    &mut x,
                    &mut longest,
                    &mut used_cost,
                    0.,
                    line_quote,
                    None,
                );
                if used_cost >= budget {
                    truncated = true;
                    break 'outer;
                }
                line_indent = 0.;
                line_quote = false;
                at_para_start = true;
            }
            let mut stripped_quote = false;
            if at_para_start && !para.is_empty() {
                let (ind, qt) = detect_line_prefix(f, para, max_w);
                line_indent = ind;
                line_quote = qt;
                stripped_quote = qt;
                at_para_start = false;
                if qt {
                    x = ind;
                }
            }
            let para = if stripped_quote {
                para.trim_start_matches("› ")
            } else {
                para
            };
            let is_last_para = line_idx + 1 == para_count;
            let words: Vec<&str> = para.split_inclusive(' ').collect();
            let word_count = words.len();
            for (word_idx, word) in words.into_iter().enumerate() {
                let is_last_word = is_last_para && word_idx + 1 == word_count;
                let punct_extra = if is_last_word && !word.ends_with(' ') {
                    attached_punct_width(f, spans, span_idx, is_last_para)
                } else {
                    0.
                };
                let mut word_w = if word.trim().is_empty() {
                    0.
                } else {
                    pad * 2. + punct_extra
                };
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
                        &mut row_quotes,
                        &mut current,
                        &mut x,
                        &mut longest,
                        &mut used_cost,
                        line_indent,
                        line_quote,
                        Some(0),
                    );
                    if used_cost >= budget {
                        truncated = true;
                        break 'outer;
                    }
                }
                let is_code = span.style == SpanStyle::Code;
                let trailing_pad = if is_code { pad } else { 0. };
                let start_x = x + trailing_pad;
                let mut piece_text = String::new();
                let mut piece_w = 0_f32;
                let mut cur_x = start_x;
                for grapheme in word.graphemes(true) {
                    let w: f32 = grapheme
                        .chars()
                        .map(|ch| f.advance_kind(ch, kind) * scale)
                        .sum();
                    if cur_x + w + trailing_pad > max_w
                        && (!current.is_empty() || !piece_text.is_empty())
                    {
                        if !piece_text.is_empty() {
                            current.push(SpanPiece {
                                wrap_spaces: None,
                                col: None,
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
                            &mut row_quotes,
                            &mut current,
                            &mut x,
                            &mut longest,
                            &mut used_cost,
                            line_indent,
                            line_quote,
                            Some(u32::from(grapheme == " ")),
                        );
                        if used_cost >= budget {
                            truncated = true;
                            break 'outer;
                        }
                        cur_x = line_indent + trailing_pad;
                        piece_w = 0.;
                        if grapheme == " " {
                            continue;
                        }
                    }
                    cur_x += w;
                    piece_w += w;
                    piece_text.push_str(grapheme);
                }
                if !piece_text.is_empty() {
                    let px = cur_x - piece_w;
                    let can_merge = current
                        .last()
                        .is_some_and(|last| last.style == span.style && last.url == span.url);
                    if can_merge && let Some(last) = current.last_mut() {
                        last.text.push_str(&piece_text);
                        last.w += piece_w;
                        x = last.x + last.w + trailing_pad;
                    } else {
                        current.push(SpanPiece {
                            wrap_spaces: None,
                            col: None,
                            text: piece_text,
                            style: span.style,
                            url: span.url.clone(),
                            x: px,
                            w: piece_w,
                        });
                        x = cur_x + trailing_pad;
                    }
                }
            }
        }
    }
    if !truncated && (!current.is_empty() || rows.is_empty()) {
        flush_row(
            f,
            &mut rows,
            &mut row_quotes,
            &mut current,
            &mut x,
            &mut longest,
            &mut used_cost,
            0.,
            line_quote,
            None,
        );
    }
    (rows, row_quotes, longest.ceil(), used_cost, truncated)
}

fn with_default_style(spans: &[StyledSpan], default: SpanStyle) -> Vec<StyledSpan> {
    spans
        .iter()
        .map(|s| StyledSpan {
            text: s.text.clone(),
            style: if s.style == SpanStyle::Normal {
                default
            } else {
                s.style
            },
            url: s.url.clone(),
        })
        .collect()
}

fn build_table_block(
    f: &mut Font,
    headers: &[Vec<StyledSpan>],
    body_rows: &[Vec<Vec<StyledSpan>>],
    top: f32,
    max_w: f32,
    budget: usize,
) -> (Block, usize, bool) {
    let cols = headers
        .len()
        .max(body_rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return (
            Block {
                kind: Kind::Answer,
                rows: Vec::new(),
                row_quotes: Vec::new(),
                table: None,
                steps: None,
                code_lines: Vec::new(),
                code_lang: None,
                raw_text: None,
                submitted_at: None,
                width: 0.,
                top,
            },
            0,
            false,
        );
    }
    let minimum = cols as f32 * TABLE_COL_MIN;
    let stacked = minimum > max_w;
    let mut out_rows: Vec<Vec<SpanPiece>> = Vec::new();
    let mut row_seps: Vec<usize> = Vec::new();
    let mut truncated = false;
    let mut header_rows = 0usize;

    if stacked {
        // A streaming table may have a delimiter row but no data yet. Keep
        // its headings visible in the same order as the first stacked record.
        for ri in 0..body_rows.len().max(1) {
            let record = body_rows.get(ri);
            for ci in 0..cols {
                if out_rows.len() >= budget {
                    truncated = true;
                    break;
                }
                let mut spans = Vec::new();
                if let Some(key) = headers.get(ci).filter(|k| !k.is_empty()) {
                    spans.extend(with_default_style(key, SpanStyle::Bold));
                    if record.is_some() {
                        spans.push(StyledSpan {
                            text: ": ".to_owned(),
                            style: SpanStyle::Bold,
                            url: None,
                        });
                    }
                }
                if let Some(val) = record.and_then(|r| r.get(ci)) {
                    spans.extend(val.iter().cloned());
                }
                let (wrapped, _, _, _, cut) =
                    styled_rows(f, &spans, max_w - SPACE_MD, budget - out_rows.len());
                out_rows.extend(wrapped);
                if cut {
                    truncated = true;
                    break;
                }
            }
            if truncated {
                break;
            }
            if ri + 1 < body_rows.len() && !out_rows.is_empty() {
                row_seps.push(out_rows.len());
            }
        }
    } else {
        // Reserve each column's minimum *before* fitting large cells. Sharing
        // only the spare width keeps a long URL from collapsing its neighbours.
        let mut col_w = vec![TABLE_COL_MIN; cols];
        let measure_cell = |f: &mut Font, spans: &[StyledSpan], default: SpanStyle| {
            let text_w: f32 = spans
                .iter()
                .map(|s| {
                    let style = if s.style == SpanStyle::Normal {
                        default
                    } else {
                        s.style
                    };
                    let pad = if style == SpanStyle::Code {
                        2. * CODE_PAD
                    } else {
                        0.
                    };
                    measure_span_text(f, &s.text, style) + pad
                })
                .sum();
            text_w + TABLE_GUTTER + SPACE_XS
        };
        for (ci, h) in headers.iter().enumerate() {
            col_w[ci] = col_w[ci].max(measure_cell(f, h, SpanStyle::Bold));
        }
        for r in body_rows {
            for (ci, c) in r.iter().enumerate() {
                col_w[ci] = col_w[ci].max(measure_cell(f, c, SpanStyle::Normal));
            }
        }
        let requested: f32 = col_w.iter().sum();
        if requested > max_w {
            let scale = (max_w - minimum) / (requested - minimum);
            for width in &mut col_w {
                *width = TABLE_COL_MIN + (*width - TABLE_COL_MIN) * scale;
            }
        }
        let mut col_x = Vec::with_capacity(cols);
        let mut acc = 0_f32;
        for &w in &col_w {
            col_x.push(acc);
            acc += w;
        }

        let push_grid_row = |f: &mut Font,
                             cells: &[Vec<StyledSpan>],
                             style: SpanStyle,
                             out_rows: &mut Vec<Vec<SpanPiece>>|
         -> bool {
            let mut per_col: Vec<Vec<Vec<SpanPiece>>> = Vec::with_capacity(cols);
            let mut max_lines = 1usize;
            let mut cell_cut = false;
            for (ci, &cw) in col_w.iter().enumerate() {
                let empty = [];
                let cell_spans = cells.get(ci).map(Vec::as_slice).unwrap_or(&empty);
                let styled = if style == SpanStyle::Normal {
                    std::borrow::Cow::Borrowed(cell_spans)
                } else {
                    std::borrow::Cow::Owned(with_default_style(cell_spans, style))
                };
                let (wrapped, _, _, _, cut) = styled_rows(
                    f,
                    &styled,
                    cw - TABLE_GUTTER,
                    budget.saturating_sub(out_rows.len()).max(1),
                );
                cell_cut |= cut;
                max_lines = max_lines.max(wrapped.len());
                per_col.push(wrapped);
            }
            if out_rows.len() + max_lines > budget {
                return true;
            }
            for li in 0..max_lines {
                let mut row_pieces = Vec::new();
                for (ci, col_lines) in per_col.iter().enumerate() {
                    if let Some(pieces) = col_lines.get(li) {
                        for piece in pieces {
                            let mut shifted = piece.clone();
                            shifted.col = Some(ci);
                            shifted.x += col_x[ci] + TABLE_CELL_INSET;
                            row_pieces.push(shifted);
                        }
                    }
                }
                out_rows.push(row_pieces);
            }
            cell_cut
        };

        if !headers.is_empty() {
            truncated = push_grid_row(f, headers, SpanStyle::Bold, &mut out_rows);
            header_rows = out_rows.len();
        }
        if !truncated {
            for (ri, r) in body_rows.iter().enumerate() {
                if push_grid_row(f, r, SpanStyle::Normal, &mut out_rows) {
                    truncated = true;
                    break;
                }
                if ri + 1 < body_rows.len() {
                    row_seps.push(out_rows.len());
                }
            }
        }
    }

    let cost = out_rows.len().max(1);
    (
        Block {
            kind: Kind::Answer,
            rows: out_rows,
            row_quotes: Vec::new(),
            table: Some(TableMeta {
                header_rows,
                row_seps,
                stacked,
            }),
            steps: None,
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: None,
            submitted_at: None,
            width: max_w,
            top,
        },
        cost,
        truncated,
    )
}

// Bound work before Markdown parsing, including inputs made mostly of newlines.
// On 64 KiB byte truncation, step back slightly to a word/line boundary when possible.
fn display_prefix(text: &str) -> &str {
    let raw_limit = 64 * 1024;
    let mut prefix = &text[..text.floor_char_boundary(text.len().min(raw_limit))];
    if prefix.len() < text.len() {
        let search_from = prefix.floor_char_boundary(prefix.len().saturating_sub(128));
        if let Some(rel) = prefix[search_from..].rfind(['\n', ' ']) {
            let candidate = search_from + rel;
            if candidate > 0 {
                prefix = prefix[..candidate].trim_end_matches([' ', '\n']);
            }
        }
    }
    let end = match prefix.match_indices('\n').nth(1023) {
        Some((i, _)) if i + 1 == prefix.len() && prefix.len() == text.len() => prefix.len(),
        Some((i, _)) => i,
        None => prefix.len(),
    };
    &prefix[..end]
}

pub fn block_cost(block: &Block) -> usize {
    block.rows.iter().map(|row| row.len().max(1)).sum::<usize>() + block.code_lines.len()
}

pub fn wrap_widths(panel_width: f32) -> (f32, f32, f32) {
    let panel_w = tokens::panel_width(panel_width);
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
            top += BLOCK_GAP;
        }
        let (block, cost, cut) = match doc {
            DocBlock::Prose(spans) => {
                let (rows, row_quotes, width, cost, cut) = styled_rows(f, &spans, prose_w, budget);
                (
                    Block {
                        kind: Kind::Answer,
                        rows,
                        row_quotes,
                        table: None,
                        steps: None,
                        code_lines: Vec::new(),
                        code_lang: None,
                        raw_text: None,
                        submitted_at: None,
                        width,
                        top,
                    },
                    cost,
                    cut,
                )
            }
            DocBlock::CodeBlock { code, lang } => {
                let (lines, cut) = code_rows(f, &code, code_w, budget);
                let cost = lines.len();
                (
                    Block {
                        kind: Kind::CodeBlock,
                        rows: Vec::new(),
                        row_quotes: Vec::new(),
                        table: None,
                        steps: None,
                        code_lines: lines,
                        code_lang: lang,
                        raw_text: Some(code),
                        submitted_at: None,
                        width: code_w,
                        top,
                    },
                    cost,
                    cut,
                )
            }
            DocBlock::Table { headers, rows } => {
                build_table_block(f, &headers, &rows, top, prose_w, budget)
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
        top += BLOCK_GAP;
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
            row_quotes: Vec::new(),
            table: None,
            steps: None,
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: None,
            submitted_at: None,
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

pub fn build_question_block_with_width(
    f: &mut Font,
    quote: Option<&str>,
    question: &str,
    top: f32,
    max_w: f32,
) -> Block {
    let Some(quote) = quote.filter(|q| !q.is_empty()) else {
        return build_plain_block_inner(f, Kind::Question, question, top, max_w, true);
    };
    let mut block = build_plain_block_inner(f, Kind::Question, question, top, max_w, true);
    let q_budget = (max_w - QUESTION_QUOTE_INDENT).max(40.);
    let (fitted_q, fitted_w) =
        super::fitted_kind(f, quote, super::scaled_code(), FaceKind::Mono, q_budget);
    let quote_row = vec![SpanPiece {
        text: fitted_q,
        wrap_spaces: None,
        col: None,
        style: SpanStyle::Normal,
        url: None,
        x: QUESTION_QUOTE_INDENT,
        w: fitted_w,
    }];
    let body_len = block.rows.len();
    block.rows.insert(0, quote_row);
    block.row_quotes = Vec::with_capacity(body_len + 1);
    block.row_quotes.push(true);
    block.row_quotes.resize(body_len + 1, false);
    block.width = block.width.max((QUESTION_QUOTE_INDENT + fitted_w).ceil());
    block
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
            * super::scaled_body()
            / f.em;
        width = width.max(marker_w.ceil());
        let note = vec![SpanPiece {
            wrap_spaces: None,
            col: None,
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
        row_quotes: Vec::new(),
        table: None,
        steps: None,
        code_lines: Vec::new(),
        code_lang: None,
        raw_text: None,
        submitted_at: None,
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
    fn link_trailing_punctuation_stays_attached_instead_of_orphaning() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let md =
            "Here is **bold**, *italic*, `inline_code_token`, and [docs](https://example.com).";
        let (blocks, _) = build_doc_blocks_with_width(&mut f, md, 0., 356., 334.);
        let texts: Vec<String> = blocks[0].row_texts().collect();
        assert!(
            texts.iter().all(|row| row.trim() != "."),
            "period orphaned on its own row: {texts:?}"
        );
    }
    #[test]
    fn nested_list_and_blockquote_carry_indent_and_quote_flags() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let md = "    • Level 6 with enough words to wrap across multiple lines cleanly inside the overlay";
        let (blocks, _) = build_doc_blocks_with_width(&mut f, md, 0., 320., 300.);
        assert!(blocks[0].rows.len() >= 2);
        assert!(
            blocks[0].rows[1][0].x > 10.,
            "wrapped nested list line lost hanging indent: {}",
            blocks[0].rows[1][0].x
        );

        let bq = "> This is a long quoted passage that wraps across multiple lines inside the overlay viewport.";
        let (bq_blocks, _) = build_doc_blocks_with_width(&mut f, bq, 0., 320., 300.);
        assert!(bq_blocks[0].rows.len() >= 2);
        assert!(bq_blocks[0].row_quotes.iter().all(|&q| q));
    }
    #[test]
    fn over_64k_truncation_steps_back_to_word_boundary() {
        let long = "Long streaming output line with some words. ".repeat(1600);
        let p = display_prefix(&long);
        assert!(p.len() <= 64 * 1024);
        assert!(
            p.ends_with("streaming"),
            "expected clean word boundary, got tail: {:?}",
            &p[p.len() - 20..]
        );
        assert!(long.as_bytes()[p.len()].is_ascii_whitespace());
    }
    #[test]
    fn markdown_table_produces_structured_table_block() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let md = "| Name | Role |\n|---|---|\n| Alice | Admin |\n| Bob | User |";
        let (blocks, _) = build_doc_blocks_with_width(&mut f, md, 0., 456., 434.);
        assert!(blocks[0].table.is_some());
        assert!(!blocks[0].table.as_ref().unwrap().stacked);
        let (narrow, _) = build_doc_blocks_with_width(
            &mut f,
            "| A | B | C | D | E | F |\n|---|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 | 6 |",
            0.,
            356.,
            334.,
        );
        assert!(narrow[0].table.as_ref().unwrap().stacked);
    }
    #[test]
    fn table_breakpoint_reserves_each_column_even_with_a_long_endpoint() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let md = format!(
            "| Provider | Endpoint | Auth | Status |\n|---|---|---|---|\n| Local | https://example.org/{} | Keyring | Ready |",
            "long".repeat(32)
        );
        for panel in [420., 463., 464., 520., 580.] {
            let (prose, code, _) = wrap_widths(panel);
            let (blocks, _) = build_doc_blocks_with_width(&mut f, &md, 0., prose, code);
            let block = &blocks[0];
            let table = block.table.as_ref().unwrap();
            assert_eq!(table.stacked, panel < 464.);
            assert!(
                block
                    .rows
                    .iter()
                    .flatten()
                    .all(|p| p.x + p.w <= prose + 0.01)
            );
            if table.stacked {
                assert!(block.row_texts().any(|line| line.starts_with("Endpoint:")));
            } else {
                assert_eq!(table.header_rows, 1);
                let header = &block.rows[0];
                assert_eq!(header.len(), 4);
                for pair in header.windows(2) {
                    assert!(pair[1].x - pair[0].x >= 99.99);
                }
                assert!(prose - header.last().unwrap().x + header[0].x >= 99.99);
            }
        }
    }

    #[test]
    fn stacked_table_shows_headers_while_waiting_for_the_first_record() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let md = "| Provider | Endpoint | Model | Auth | Status |\n|---|---|---|---|---|";
        let (blocks, _) = build_doc_blocks_with_width(&mut f, md, 0., 456., 434.);
        assert!(blocks[0].table.as_ref().unwrap().stacked);
        assert_eq!(
            blocks[0].row_texts().collect::<Vec<_>>(),
            ["Provider", "Endpoint", "Model", "Auth", "Status"]
        );
    }

    #[test]
    fn grid_reports_truncation_when_the_last_cell_exhausts_the_budget() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let cell = |s: &str| {
            vec![StyledSpan {
                text: s.into(),
                style: SpanStyle::Normal,
                url: None,
            }]
        };
        let headers = [cell("Name"), cell("Description")];
        let rows = [vec![cell("Local"), cell(&"long description ".repeat(8))]];
        let (table, cost, truncated) = build_table_block(&mut f, &headers, &rows, 0., 356., 2);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(cost, 2);
        assert!(truncated);
    }

    #[test]
    fn flush_row_pops_empty_trailing_span_piece() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let spans = [
            StyledSpan {
                text: "hello".into(),
                style: SpanStyle::Bold,
                url: None,
            },
            StyledSpan {
                text: " ".into(),
                style: SpanStyle::Normal,
                url: None,
            },
        ];
        let (rows, _, _, _, _) = styled_rows(&mut f, &spans, 400., 16);
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].iter().all(|p| !p.text.is_empty()),
            "expected no empty SpanPiece after trimming trailing spaces"
        );
    }

    #[test]
    fn nested_blockquote_strips_repeated_prefixes_and_indents() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let (single, _) = build_doc_blocks_with_width(&mut f, "> single quote", 0., 320., 300.);
        let (nested, _) = build_doc_blocks_with_width(&mut f, "> > nested quote", 0., 320., 300.);
        assert_eq!(nested[0].row_texts().collect::<Vec<_>>(), ["nested quote"]);
        assert!(nested[0].row_quotes.iter().all(|&q| q));
        assert!(
            nested[0].rows[0][0].x > single[0].rows[0][0].x,
            "nested blockquote should indent further than single blockquote"
        );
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
