use super::*;
impl Layout {
    pub(super) fn measure(&mut self, f: &mut Font, ui: &Ui, now: Instant) {
        if self.revision == ui.revision {
            return;
        }
        let c = &ui.chat;
        if c.waiting
            && c.answer.len() > 2048
            && self.history_revision == Some(ui.turn)
            && self
                .last_stream_format
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(50))
        {
            return;
        }
        self.revision = ui.revision;
        self.last_stream_format = Some(now);
        if self.history_revision != Some(ui.turn) {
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
                {
                    prev_seqs[idx] = u64::MAX;
                    for (index, blk) in group.iter_mut().enumerate() {
                        if !new_groups.is_empty() || blk.kind != Kind::Question {
                            total += if index <= 1 { 14. } else { 10. };
                        }
                        blk.top = total;
                        total += blk.height();
                    }
                    new_groups.push(group);
                } else {
                    let mut group = Vec::new();
                    if !new_groups.is_empty() {
                        total += 14.;
                    }
                    let q = build_plain_block(f, Kind::Question, &past.question, total);
                    total += q.height();
                    group.push(q);
                    total += 14.;
                    let (ans_blocks, next_top) = build_doc_blocks(f, &past.answer, total);
                    total = next_top;
                    group.extend(ans_blocks);
                    new_groups.push(group);
                }
            }
            // Enforce an aggregate row/span budget across cached history groups.
            const MAX_HISTORY_COST: usize = 16_384;
            let mut total_cost: usize = new_groups
                .iter()
                .map(|g| g.iter().map(transcript::block_cost).sum::<usize>())
                .sum();
            while new_groups.len() > 1 && total_cost > MAX_HISTORY_COST {
                let dropped: usize = new_groups
                    .remove(0)
                    .iter()
                    .map(transcript::block_cost)
                    .sum();
                new_seqs.remove(0);
                total_cost = total_cost.saturating_sub(dropped);
            }
            if new_groups.len() < ui.history.len() {
                total = 0.;
                for (gi, group) in new_groups.iter_mut().enumerate() {
                    for (index, blk) in group.iter_mut().enumerate() {
                        if gi > 0 || blk.kind != Kind::Question {
                            total += if index <= 1 { 14. } else { 10. };
                        }
                        blk.top = total;
                        total += blk.height();
                    }
                }
            }
            self.history_seqs = new_seqs;
            self.history_blocks = new_groups;
            self.blocks.clear();
            self.total = total;
            self.latest = if self.history_blocks.is_empty() {
                0.
            } else {
                total + 14.
            };
            if !self.history_blocks.is_empty() {
                self.total += 14.;
            }
            let q = build_plain_block(f, Kind::Question, &c.question, self.total);
            self.total += q.height();
            self.blocks.push(q);
            self.history_revision = Some(ui.turn);
        }

        self.blocks.truncate(1);
        self.total = self.blocks[0].top + self.blocks[0].height();
        if c.waiting && c.answer.is_empty() {
            self.total += 14.;
            let blk = build_plain_block(
                f,
                Kind::Waiting,
                if ui.tool { "Using tools" } else { "Thinking" },
                self.total,
            );
            self.total += blk.height();
            self.blocks.push(blk);
        } else if c.error {
            self.total += 14.;
            let err_blk = build_plain_block(f, Kind::Error, explanation(&c.answer), self.total);
            self.total += err_blk.height();
            self.blocks.push(err_blk);
            if ui.details {
                self.total += 14.;
                let det = build_plain_block(f, Kind::Details, &c.answer, self.total);
                self.total += det.height();
                self.blocks.push(det);
            }
        } else {
            self.total += 14.;
            let (ans_blocks, next_top) = build_doc_blocks(f, &c.answer, self.total);
            self.total = next_top;
            self.blocks.extend(ans_blocks);
        }
    }
}
