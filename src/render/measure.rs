use super::blocks::metrics::{BLOCK_GAP, TURN_GAP};
use super::*;

fn append_reply_footer(
    f: &mut Font,
    blocks: &mut Vec<Block>,
    total: &mut f32,
    chat: &Chat,
    prose_w: f32,
) {
    Block::append_copy(blocks, total, &chat.answer);
    // Keep local status outside the Markdown and clipboard, even if a
    // cancelled reply ended inside an unfinished code fence.
    if chat.stopped {
        let message = if chat.had_tool {
            "Stopped locally. Actions may have run. Next message starts a new session."
        } else {
            "Stopped"
        };
        if !chat.answer.is_empty() {
            *total += BLOCK_GAP;
        }
        let status = build_plain_block_with_width(f, Kind::Details, message, *total, prose_w);
        *total += status.height();
        blocks.push(status);
    }
}

fn build_steps_meta(chat: &Chat, turn_index: usize, now: Instant) -> blocks::StepsMeta {
    let rows = chat
        .steps
        .iter()
        .map(|s| blocks::StepRow {
            verb: s.verb.clone(),
            target: s.target.clone(),
            raw_command: s.raw_command.clone(),
            args_preview: s.args_preview.clone(),
            output_preview: s.output_preview.clone(),
            exit_status: s.exit_status.clone(),
            expanded: s.expanded,
            running: s.status == crate::ui::ToolStatus::Running,
            failed: s.status == crate::ui::ToolStatus::Failed,
            cancelled: s.status == crate::ui::ToolStatus::Cancelled,
            elapsed_ms: s
                .elapsed_ms
                .unwrap_or_else(|| now.duration_since(s.started_at).as_millis() as u64),
            completed_at: s.completed_at,
            failed_at: s.failed_at,
        })
        .collect::<Vec<_>>();
    let has_failed = rows.iter().any(|r| r.failed);
    let has_cancelled = rows.iter().any(|r| r.cancelled);
    let awaiting_approval = chat.approval.is_some();
    blocks::StepsMeta {
        turn_index,
        expanded: chat.steps_expanded || has_failed || awaiting_approval,
        running: chat.waiting,
        awaiting_approval,
        total_ms: chat.total_step_ms(now),
        has_failed,
        has_cancelled,
        arrived_at: chat.steps_arrived_at,
        collapsed_at: chat.steps_collapsed_at,
        rows,
    }
}

impl Layout {
    pub fn stream_deadline(&self, ui: &Ui) -> Option<Instant> {
        if !ui.chat.waiting
            || ui.chat.answer.len() <= 2048
            || self.measured_panel_width != tokens::panel_width(ui.style.panel_width) as u16
            || self.history_revision != Some(ui.turn)
        {
            return None;
        }
        self.last_stream_format
            .map(|t| t + super::tokens::STREAM_THROTTLE)
    }

    pub(super) fn measure(&mut self, f: &mut Font, ui: &Ui, now: Instant) {
        let panel_w = tokens::panel_width(ui.style.panel_width);
        let panel_w_key = panel_w as u16;
        let font_scale_key = (ui.style.font_scale.clamp(0.9, 1.25) * 100.).round() as u16;
        if self.revision == ui.revision
            && self.measured_panel_width == panel_w_key
            && self.measured_font_scale == font_scale_key
        {
            return;
        }
        let c = &ui.chat;
        if let Some(due) = self.stream_deadline(ui)
            && now < due
        {
            self.measure_due = Some(due);
            return;
        }
        let (prose_w, code_w, question_w) = blocks::wrap_widths(panel_w);
        if self.measured_panel_width != panel_w_key || self.measured_font_scale != font_scale_key {
            self.measured_panel_width = panel_w_key;
            self.measured_font_scale = font_scale_key;
            self.history_revision = None;
            self.history_seqs.clear();
            self.history_blocks.clear();
        }
        self.measure_due = None;
        self.revision = ui.revision;
        self.last_stream_format = Some(now);
        let hist_steps_sig: u64 =
            ui.history
                .iter()
                .enumerate()
                .fold(u64::from(ui.show_tool_activity), |acc, (i, t)| {
                    let detail_bits: u64 = t.steps.iter().enumerate().fold(0u64, |sa, (j, s)| {
                        let st = match s.status {
                            crate::ui::ToolStatus::Running => 1u64,
                            crate::ui::ToolStatus::Done => 2u64,
                            crate::ui::ToolStatus::Failed => 3u64,
                            crate::ui::ToolStatus::Cancelled => 4u64,
                        };
                        sa ^ ((u64::from(s.expanded) | (st << 1)).rotate_left((j % 16) as u32 * 4))
                    });
                    acc ^ (((t.steps.len() as u64) << 1)
                        | u64::from(t.steps_expanded)
                        | detail_bits.rotate_left(17))
                    .rotate_left((i as u32) * 3)
                });
        if self.history_revision != Some(ui.turn) || self.history_steps_sig != hist_steps_sig {
            self.history_steps_sig = hist_steps_sig;
            if ui.history.is_empty() {
                self.history_seqs.clear();
                self.history_blocks.clear();
            }
            let min_retained = self.history_seqs.first().copied();
            let mut new_seqs = Vec::with_capacity(ui.history.len());
            let mut new_groups = Vec::with_capacity(ui.history.len());
            let mut prev_groups: Vec<Option<Vec<Block>>> = std::mem::take(&mut self.history_blocks)
                .into_iter()
                .map(Some)
                .collect();
            let mut prev_seqs = std::mem::take(&mut self.history_seqs);
            let mut total = 0_f32;
            for past in &ui.history {
                // Skip turns already evicted on an earlier measure so they are never re-parsed.
                if min_retained.is_some_and(|min| past.seq < min) {
                    continue;
                }
                new_seqs.push(past.seq);
                if let Some(idx) = prev_seqs.iter().position(|&s| s == past.seq)
                    && let Some(mut group) = prev_groups[idx].take()
                    && (!ui.show_tool_activity
                        || past.steps.is_empty()
                        || group.iter().any(|blk| blk.kind == Kind::Steps))
                {
                    prev_seqs[idx] = u64::MAX;
                    let turn_idx = new_groups.len();
                    if !ui.show_tool_activity || past.steps.is_empty() {
                        group.retain(|blk| blk.kind != Kind::Steps);
                    }
                    for (index, blk) in group.iter_mut().enumerate() {
                        if !new_groups.is_empty() || blk.kind != Kind::Question {
                            total += blk.history_gap(index);
                        }
                        if blk.kind == Kind::Steps
                            && ui.show_tool_activity
                            && !past.steps.is_empty()
                        {
                            blk.steps = Some(build_steps_meta(past, turn_idx, now));
                        }
                        blk.top = total;
                        total += blk.height();
                    }
                    new_groups.push(group);
                } else {
                    let mut group = Vec::new();
                    if !new_groups.is_empty() {
                        total += TURN_GAP;
                    }
                    let q = blocks::build_question_block_with_width(
                        f,
                        past.quote_text().as_deref(),
                        &past.question,
                        total,
                        question_w,
                    );
                    total += q.height();
                    group.push(q);
                    if !past.steps.is_empty() && ui.show_tool_activity {
                        total += TURN_GAP;
                        let meta = build_steps_meta(past, new_groups.len(), now);
                        let sb = Block::from_steps(meta, total, prose_w);
                        total += sb.height();
                        group.push(sb);
                    }
                    total += TURN_GAP;
                    if !past.answer.is_empty() {
                        let (ans_blocks, next_top) =
                            build_doc_blocks_with_width(f, &past.answer, total, prose_w, code_w);
                        total = next_top;
                        group.extend(ans_blocks);
                    }
                    append_reply_footer(f, &mut group, &mut total, past, prose_w);
                    new_groups.push(group);
                }
            }
            // Enforce an aggregate row/span budget across cached history groups.
            const MAX_HISTORY_COST: usize = 16_384;
            let mut total_cost: usize = new_groups
                .iter()
                .map(|g| g.iter().map(blocks::block_cost).sum::<usize>())
                .sum();
            while new_groups.len() > 1 && total_cost > MAX_HISTORY_COST {
                let dropped: usize = new_groups.remove(0).iter().map(blocks::block_cost).sum();
                new_seqs.remove(0);
                total_cost = total_cost.saturating_sub(dropped);
            }
            if new_groups.len() < ui.history.len() {
                total = 0.;
                for (gi, group) in new_groups.iter_mut().enumerate() {
                    for (index, blk) in group.iter_mut().enumerate() {
                        if gi > 0 || blk.kind != Kind::Question {
                            total += blk.history_gap(index);
                        }
                        blk.top = total;
                        total += blk.height();
                    }
                }
            }
            self.history_seqs = new_seqs;
            self.history_blocks = new_groups;
            self.blocks.clear();
            self.latest = if self.history_blocks.is_empty() {
                0.
            } else {
                total + TURN_GAP
            };
            if !c.question.is_empty() {
                let mut q = blocks::build_question_block_with_width(
                    f,
                    c.quote_text().as_deref(),
                    &c.question,
                    self.latest,
                    question_w,
                );
                q.submitted_at = c.submitted_at;
                self.blocks.push(q);
            }
            self.history_revision = Some(ui.turn);
        }

        // Only a submitted question persists between streamed updates. A new
        // draft has no transcript, and an error can exist without a question.
        self.total = self.latest;
        if let Some(question) = self.blocks.first().filter(|b| b.kind == Kind::Question) {
            self.total += question.height();
            self.blocks.truncate(1);
        } else {
            self.blocks.clear();
        }
        if !c.waiting && !c.error && !c.stopped && c.answer.is_empty() {
            return;
        }
        if !self.blocks.is_empty() {
            self.total += TURN_GAP;
        }
        if c.waiting && c.answer.is_empty() {
            if !c.steps.is_empty() && ui.show_tool_activity {
                let meta = build_steps_meta(c, ui.history.len(), now);
                let sb = Block::from_steps(meta, self.total, prose_w);
                self.total += sb.height();
                self.blocks.push(sb);
            } else {
                let blk = build_plain_block_with_width(
                    f,
                    Kind::Waiting,
                    if ui.tool { "Using tools" } else { "Thinking" },
                    self.total,
                    prose_w,
                );
                self.total += blk.height();
                self.blocks.push(blk);
            }
        } else if c.error {
            let mut err_blk = build_plain_block_with_width(
                f,
                Kind::Error,
                explanation(&c.answer),
                self.total,
                prose_w - 90.,
            );
            err_blk.raw_text = Some(c.answer.as_str().into());
            self.total += err_blk.height();
            self.blocks.push(err_blk);
            if ui.details {
                self.total += TURN_GAP;
                let det =
                    build_plain_block_with_width(f, Kind::Details, &c.answer, self.total, prose_w);
                self.total += det.height();
                self.blocks.push(det);
            }
        } else {
            if !c.steps.is_empty() && ui.show_tool_activity {
                let meta = build_steps_meta(c, ui.history.len(), now);
                let sb = Block::from_steps(meta, self.total, prose_w);
                self.total += sb.height() + BLOCK_GAP;
                self.blocks.push(sb);
            }
            if !c.answer.is_empty() {
                let (ans_blocks, next_top) =
                    build_doc_blocks_with_width(f, &c.answer, self.total, prose_w, code_w);
                self.total = next_top;
                self.blocks.extend(ans_blocks);
            }
        }
        if !c.waiting && !c.error {
            append_reply_footer(f, &mut self.blocks, &mut self.total, c, prose_w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_before_first_token_has_only_question_and_status() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut layout = Layout::default();
        let mut ui = Ui::new(Style::test_default(), now);
        ui.insert(now, "hello");
        ui.submitted(now);
        ui.answered(String::new(), false);
        ui.chat.stopped = true;
        let verify = |blocks: &[Block]| {
            assert_eq!(blocks.len(), 2);
            assert!(blocks[0].kind == Kind::Question && blocks[1].kind == Kind::Details);
            assert_eq!(blocks[1].row_texts().collect::<String>(), "Stopped");
        };
        layout.measure(&mut f, &ui, now);
        verify(&layout.blocks);
        ui.insert(now, "follow up");
        ui.submitted(now);
        layout.measure(&mut f, &ui, now);
        verify(&layout.history_blocks[0]);
    }

    #[test]
    fn stopped_reply_keeps_status_out_of_markdown_and_copy_in_history() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut layout = Layout::default();
        let mut ui = Ui::new(Style::load(), now);
        let partial = "Partial **reply**\n\n```sh\necho hel";
        let verify = |blocks: &[Block], had_tool| {
            let status = blocks.last().unwrap();
            assert!(status.kind == Kind::Details);
            let message = status.row_texts().collect::<Vec<_>>().join(" ");
            assert!(message.starts_with("Stopped"));
            assert_eq!(message.contains("Actions may have run."), had_tool);
            assert_eq!(
                message.contains("Next message starts a new session."),
                had_tool
            );
            let copy = &blocks[blocks.len() - 2];
            assert!(copy.kind == Kind::CopyButton);
            assert_eq!(copy.raw_text.as_deref(), Some(partial));
        };
        for had_tool in [false, true] {
            ui.insert(now, "Show a command");
            ui.submitted(now);
            ui.answered(partial.into(), false);
            ui.chat.had_tool = had_tool;
            ui.chat.stopped = true;
            layout.measure(&mut f, &ui, now);
            verify(&layout.blocks, had_tool);
        }
        ui.insert(now, "Next");
        ui.submitted(now);
        layout.measure(&mut f, &ui, now);
        verify(&layout.history_blocks[0], false);
        verify(&layout.history_blocks[1], true);
    }

    #[test]
    fn fresh_composer_reserves_no_transcript_and_handles_standalone_errors() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "Unsent");
        for width in [420., 520., 580.] {
            ui.style.panel_width = width;
            let bounds = layout.draw(&mut p, &mut f, &ui, now);
            assert_eq!(bounds.h, Bounds::with_panel_width(1., 1., width).h);
            assert!(layout.blocks.is_empty());
            assert_eq!(layout.total, 0.);
            assert!(!layout.needs_measure(&ui));
        }

        ui.answered("timeout".into(), true);
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.details.is_some());
        assert_eq!(layout.blocks.len(), 1);
        assert!(layout.blocks[0].kind == Kind::Error);
        assert_eq!(layout.blocks[0].top, 0.);
        ui.toggle_details();
        layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(layout.blocks.len(), 2);
        assert!(layout.blocks[1].kind == Kind::Details);
    }

    #[test]
    fn measure_rounds_fractional_panel_width_consistently() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let scale = 15. / f.em;
        let mut text = String::new();
        let mut w = 0_f32;
        while w < 380. || w.fract() < 0.05 || (w.fract() - 0.5).abs() < 0.05 {
            text.push('a');
            w += f.advance('a') * scale;
        }
        assert!(w < 450.);
        let (int_w, frac_w) = if w.fract() < 0.49 {
            let base = w.floor() + 64.;
            (base, base + 0.49)
        } else {
            let base = w.ceil() + 64.;
            (base, base - 0.49)
        };
        let mut measure_at = |width: f32| {
            let mut layout = Layout::default();
            let mut ui = Ui::new(Style::load(), now);
            ui.style.panel_width = width;
            ui.answered(text.clone(), false);
            layout.measure(&mut f, &ui, now);
            (
                layout.measured_panel_width,
                layout.blocks[0].rows.len(),
                layout.total,
            )
        };
        assert_eq!(measure_at(frac_w), measure_at(int_w));
    }
}
