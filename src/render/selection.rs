//! Transcript selection uses byte boundaries relative to the painted row.
//! Keep hit stops only for visible rows. Extraction walks existing blocks,
//! including scrolled-out rows, only when copying or quoting.
use super::{
    Clip, FaceKind, Font, Kind, Layout, Pixmap, Ui, paint, rect_clipped, tokens::ALPHA_SELECTION,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelectionPoint {
    block: usize,
    row: usize,
    byte: usize,
}

struct Row {
    block: usize,
    index: usize,
    top: f32,
    bottom: f32,
    start: usize,
}

#[derive(Default)]
pub(super) struct Geometry {
    rows: Vec<Row>,
    stops: Vec<(f32, usize)>,
}

impl Geometry {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.stops.clear();
    }

    pub fn start_row(&mut self, block: usize, index: usize, top: f32, height: f32, clip: Clip) {
        self.rows.push(Row {
            block,
            index,
            top: top.max(clip.y0 as f32),
            bottom: (top + height).min(clip.y1 as f32),
            start: self.stops.len(),
        });
    }

    pub fn span(&mut self, f: &mut Font, mut x: f32, text: &str, face: FaceKind, size: f32) {
        let row = self.rows.last().unwrap();
        let mut byte = if row.start == self.stops.len() {
            self.stops.push((x, 0));
            0
        } else {
            let last = *self.stops.last().unwrap();
            if x > last.0 + 0.5 {
                self.stops.push((x, last.1));
            }
            last.1
        };
        let scale = size / f.em;
        // Common Latin text requires no Unicode boundary scan. Newlines
        // have already been split into rows by the block formatter.
        if text.is_ascii() {
            for c in text.bytes() {
                x += f.advance_kind(char::from(c), face) * scale;
                byte += 1;
                self.stops.push((x, byte));
            }
            return;
        }
        for g in text.graphemes(true) {
            for c in g.chars() {
                x += f.advance_kind(c, face) * scale;
            }
            byte += g.len();
            self.stops.push((x, byte));
        }
    }

    fn lines(&self) -> impl Iterator<Item = (&Row, &[(f32, usize)])> {
        self.rows.iter().enumerate().filter_map(|(i, r)| {
            let end = self
                .rows
                .get(i + 1)
                .map_or(self.stops.len(), |next| next.start);
            (end > r.start + 1 && r.top < r.bottom).then(|| (r, &self.stops[r.start..end]))
        })
    }

    pub fn highlight(&self, p: &mut Pixmap, ui: &Ui, a: f32, clip: Clip) {
        let Some((u, v)) = ui.selection else { return };
        if u == v {
            return;
        }
        let (lo, hi) = (u.min(v), u.max(v));
        let tint = paint(ui.style.blue, a * ALPHA_SELECTION);
        for (row, stops) in self.lines() {
            let point = |byte| SelectionPoint {
                block: row.block,
                row: row.index,
                byte,
            };
            let left = stops.partition_point(|&(_, byte)| point(byte) < lo);
            let right = stops.partition_point(|&(_, byte)| point(byte) <= hi);
            if left < right {
                let x = stops[left].0;
                rect_clipped(
                    p,
                    x,
                    row.top,
                    stops[right - 1].0 - x,
                    row.bottom - row.top,
                    &tint,
                    clip,
                );
            }
        }
    }
}

impl Layout {
    pub fn selection_point(&self, x: f32, y: f32, dragging: bool) -> Option<SelectionPoint> {
        if !self.transcript_visible || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let geometry = &self.transcript_cache.as_ref()?.geometry;
        let (row, stops) = geometry
            .lines()
            .filter(|(row, stops)| {
                dragging
                    || (y >= row.top
                        && y < row.bottom
                        && x >= stops[0].0 - 4.
                        && x <= stops.last().unwrap().0 + 4.)
            })
            .min_by(|(a, _), (b, _)| {
                (y - (a.top + a.bottom) * 0.5)
                    .abs()
                    .total_cmp(&(y - (b.top + b.bottom) * 0.5).abs())
            })?;
        let index = stops
            .windows(2)
            .position(|w| x < (w[0].0 + w[1].0) * 0.5)
            .unwrap_or(stops.len() - 1);
        Some(SelectionPoint {
            block: row.block,
            row: row.index,
            byte: stops[index].1,
        })
    }

    pub fn selected_text(&self, (u, v): (SelectionPoint, SelectionPoint)) -> String {
        let (lo, hi) = (u.min(v), u.max(v));
        let mut out = String::new();
        if lo == hi {
            return out;
        }
        for (idx, block) in self
            .history_blocks
            .iter()
            .flatten()
            .chain(&self.blocks)
            .enumerate()
            .skip(lo.block)
            .take_while(|(i, _)| *i <= hi.block)
        {
            if matches!(block.kind, Kind::CopyButton | Kind::Waiting | Kind::Steps) {
                continue;
            }
            let start = if idx == lo.block { lo.row } else { 0 };
            let n = block.code_lines.len().max(block.rows.len());
            let end = if idx == hi.block {
                hi.row
            } else {
                n.saturating_sub(1)
            };
            if end >= n || start > end {
                return String::new();
            }
            if !out.is_empty() {
                out.push('\n')
            }
            if block.kind == Kind::CodeBlock {
                let Some(code) = &block.raw_text else {
                    continue;
                };
                let first = &block.code_lines[start];
                let last = &block.code_lines[end];
                let from = if idx == lo.block {
                    lo.byte.min(first.len())
                } else {
                    0
                };
                let to = if idx == hi.block {
                    hi.byte.min(last.len())
                } else {
                    last.len()
                };
                if let Some(slice) = code.get(first.start + from..last.start + to) {
                    out.push_str(slice);
                }
                continue;
            }
            for i in start..=end {
                let row = &block.rows[i];
                let from = if idx == lo.block && i == start {
                    lo.byte
                } else {
                    0
                };
                let to = if idx == hi.block && i == end {
                    hi.byte
                } else {
                    usize::MAX
                };
                let mut offset = 0;
                let mut last_col: Option<usize> = None;
                let is_grid_table = block.table.as_ref().is_some_and(|t| !t.stacked);
                for (k, piece) in row.iter().enumerate() {
                    let a = from.saturating_sub(offset).min(piece.text.len());
                    let b = to.saturating_sub(offset).min(piece.text.len());
                    if a < b
                        && let Some(text) = piece.text.get(a..b)
                    {
                        if is_grid_table {
                            if let Some(col) = piece.col {
                                if let Some(prev) = last_col
                                    && col > prev
                                {
                                    out.extend(std::iter::repeat_n('\t', col - prev));
                                }
                                last_col = Some(col);
                            } else if k > 0 && from < offset {
                                out.push('\t');
                            }
                        }
                        out.push_str(text);
                    }
                    offset += piece.text.len();
                }
                if i < end {
                    if block.table.as_ref().is_none_or(|t| t.stacked)
                        && let Some(spaces) = row.last().and_then(|p| p.wrap_spaces)
                    {
                        out.extend(std::iter::repeat_n(' ', spaces as usize));
                    } else {
                        out.push('\n');
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{HEIGHT, Style, WIDTH};
    use std::time::Instant;

    fn ends(layout: &Layout, block_idx: usize) -> (SelectionPoint, SelectionPoint) {
        let mut rows = layout
            .transcript_cache
            .as_ref()
            .unwrap()
            .geometry
            .lines()
            .filter(|(row, _)| row.block == block_idx)
            .map(|(row, stops)| {
                let y = (row.top + row.bottom) / 2.;
                let hit = |x| layout.selection_point(x, y, false).unwrap();
                (hit(stops[0].0), hit(stops.last().unwrap().0))
            });
        let first = rows.next().expect("no visible rows for block");
        (first.0, rows.last().unwrap_or(first).1)
    }

    #[test]
    fn markdown_selection_uses_rendered_graphemes_and_survives_cached_frames() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        style.panel_width = 420.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "Explain");
        ui.submitted(now);
        let token = "x".repeat(63);
        ui.answered(
            format!("e\u{301} **bold** [docs](https://example.org) `sample` {token} done"),
            false,
        );
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        let plain = canvas.data().to_vec();
        let (a, b) = ends(&layout, 1);
        assert!(b.row > a.row);
        assert_eq!(
            layout.selected_text((b, a)),
            format!("e\u{301} bold docs sample {token} done")
        );
        let (row, stops) = layout
            .transcript_cache
            .as_ref()
            .unwrap()
            .geometry
            .lines()
            .find(|(r, _)| r.block == 1)
            .unwrap();
        let e = layout
            .selection_point(stops[1].0, row.top + 8., false)
            .unwrap();
        assert_eq!(layout.selected_text((a, e)), "e\u{301}");
        ui.selection = Some((a, b));
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert_ne!(plain, canvas.data());
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert_eq!(ends(&layout, 1), (a, b));
        ui.selection = None;
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert_eq!(plain, canvas.data());
        ui.set_expanded(now, false);
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert!(layout.selection_point(0., 0., true).is_none());
    }

    #[test]
    fn code_selection_across_scroll_copies_source_without_wrap_or_sticky_header() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.auto_scroll = false;
        ui.insert(now, "Code");
        ui.submitted(now);
        let code = format!(
            "{}\n\n    last",
            "let x = some_long_identifier + another_long_identifier + 123;\n".repeat(20)
        );
        ui.answered(format!("```rs\n{code}\n```"), false);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        let (a, _) = ends(&layout, 1);
        ui.chat.scroll = layout.max_scroll;
        layout.draw(&mut canvas, &mut f, &ui, now);
        let (_, b) = ends(&layout, 1);
        assert_eq!(layout.selected_text((a, b)), code);
        let copy = &layout.copy_targets[0];
        assert!(
            layout
                .selection_point(copy.x + 5., copy.y + 8., false)
                .is_none()
        );
    }

    #[test]
    fn selecting_across_turns_excludes_copy_controls() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        for (question, answer) in [("first", "answer"), ("next", "second")] {
            ui.insert(now, question);
            ui.submitted(now);
            ui.answered(answer.into(), false);
        }
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        ui.chat.scroll = layout.min_scroll;
        layout.draw(&mut canvas, &mut f, &ui, now);
        let (a, _) = ends(&layout, 1);
        let (_, b) = ends(&layout, 4);
        assert_eq!(layout.selected_text((a, b)), "answer\nnext\nsecond");
    }
    #[test]
    fn wrapped_questions_and_table_cells_keep_their_separators() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        style.panel_width = 420.;
        let mut ui = Ui::new(style, now);
        let question = "Please help me understand what this sample means.\n  Thanks!";
        ui.insert(now, question);
        ui.submitted(now);
        ui.answered(
            "| City | Region |\n|---|---|\n| Oslo | Europe |".into(),
            false,
        );
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert_eq!(layout.selected_text(ends(&layout, 0)), question);
        assert_eq!(
            layout.selected_text(ends(&layout, 1)),
            "City\tRegion\nOslo\tEurope"
        );
    }

    #[test]
    fn grid_table_selection_preserves_tab_separators_for_empty_cells() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        style.panel_width = 420.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "Table");
        ui.submitted(now);
        ui.answered("| A | B | C |\n|---|---|---|\n| 1 | | 3 |".into(), false);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert_eq!(layout.selected_text(ends(&layout, 1)), "A\tB\tC\n1\t\t3");
    }

    #[test]
    fn selecting_across_steps_block_preserves_surrounding_text() {
        use super::super::blocks::{Block, SpanPiece, StepsMeta};
        use crate::format::SpanStyle;

        let text_block = |text: &str| Block {
            kind: Kind::Answer,
            rows: vec![vec![SpanPiece {
                text: text.into(),
                wrap_spaces: None,
                col: None,
                style: SpanStyle::Normal,
                url: None,
                x: 0.,
                w: 0.,
            }]],
            row_quotes: Vec::new(),
            table: None,
            steps: None,
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: None,
            submitted_at: None,
            width: 100.,
            top: 0.,
        };
        let steps_block = Block::from_steps(
            StepsMeta {
                turn_index: 0,
                expanded: false,
                running: false,
                awaiting_approval: false,
                total_ms: 10,
                has_failed: false,
                has_cancelled: false,
                arrived_at: None,
                collapsed_at: None,
                rows: Vec::new(),
            },
            0.,
            100.,
        );
        let layout = Layout {
            blocks: vec![text_block("before"), steps_block, text_block("after")],
            ..Default::default()
        };
        let start = SelectionPoint {
            block: 0,
            row: 0,
            byte: 0,
        };
        let end = SelectionPoint {
            block: 2,
            row: 0,
            byte: "after".len(),
        };
        assert_eq!(layout.selected_text((start, end)), "before\nafter");
    }
}
