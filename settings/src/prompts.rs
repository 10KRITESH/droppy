use super::*;
use crate::{config::MAX_QUICK_PROMPTS, pages::divider};

impl Settings {
    pub(super) fn add_quick_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.inputs.prompt_name.read(cx).value().trim().to_owned();
        let prompt = self.inputs.prompt_body.read(cx).value().trim().to_owned();
        let item = QuickPrompt {
            name,
            prompt,
            attach: self.inputs.prompt_attach,
        };
        if !item.valid() {
            return;
        }
        if let Some(idx) = self.editing_prompt {
            let duplicate = self
                .draft
                .quick_prompts
                .iter()
                .enumerate()
                .any(|(i, p)| i != idx && p.name.trim().eq_ignore_ascii_case(&item.name));
            if duplicate || idx >= self.draft.quick_prompts.len() {
                return;
            }
            self.push_undo();
            self.draft.quick_prompts[idx] = item;
            self.editing_prompt = None;
        } else {
            if self.draft.quick_prompts.len() >= MAX_QUICK_PROMPTS
                || self
                    .draft
                    .quick_prompts
                    .iter()
                    .any(|p| p.name.trim().eq_ignore_ascii_case(&item.name))
            {
                return;
            }
            self.push_undo();
            self.draft.quick_prompts.push(item);
        }
        self.inputs.prompt_attach = PromptAttach::None;
        self.inputs
            .prompt_name
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.inputs
            .prompt_body
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn prompts_page(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let theme = cx.theme();
        let count = cfg.quick_prompts.len();

        let name_val = self.inputs.prompt_name.read(cx).value();
        let body_val = self.inputs.prompt_body.read(cx).value();
        let name_trim = name_val.trim();
        let body_trim = body_val.trim();

        let candidate = QuickPrompt {
            name: name_trim.to_owned(),
            prompt: body_trim.to_owned(),
            attach: self.inputs.prompt_attach,
        };
        let duplicate = !name_trim.is_empty()
            && cfg.quick_prompts.iter().enumerate().any(|(i, p)| {
                self.editing_prompt != Some(i) && p.name.trim().eq_ignore_ascii_case(name_trim)
            });
        let full = self.editing_prompt.is_none() && count >= MAX_QUICK_PROMPTS;
        let can_add = !full && !duplicate && candidate.valid();

        let attach_bar = self.segmented(
            "prompt-attach",
            &[
                ("None", PromptAttach::None),
                ("Full", PromptAttach::Full),
                ("Region", PromptAttach::Region),
            ],
            self.inputs.prompt_attach,
            |s, mode, cx| {
                if s.inputs.prompt_attach != mode {
                    s.inputs.prompt_attach = mode;
                    cx.notify();
                }
            },
            cx,
        );

        let composer = SurfaceGroup::new()
            .child(
                v_flex()
                    .gap_2p5()
                    .p_4()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .w(rems(4.5))
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child("Name"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.inputs.prompt_name).cleanable(true)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .w(rems(4.5))
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child("Prompt"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.inputs.prompt_body).cleanable(true)),
                            ),
                    ),
            )
            .child(divider(cx))
            .child(
                h_flex()
                    .justify_between()
                    .px_4()
                    .py_2p5()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child("Attach"),
                            )
                            .child(attach_bar),
                    )
                    .when(self.editing_prompt.is_some(), |d| {
                        d.child(
                            Button::new("cancel-edit-prompt")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .accessibility_label("Cancel editing quick prompt")
                                .on_click(cx.listener(|s, _, window, cx| {
                                    s.editing_prompt = None;
                                    s.inputs.prompt_attach = PromptAttach::None;
                                    s.inputs
                                        .prompt_name
                                        .update(cx, |i, cx| i.set_value("", window, cx));
                                    s.inputs
                                        .prompt_body
                                        .update(cx, |i, cx| i.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("add-quick-prompt")
                            .outline()
                            .small()
                            .label(if self.editing_prompt.is_some() {
                                "Update prompt"
                            } else {
                                "Add prompt"
                            })
                            .disabled(!can_add)
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.add_quick_prompt(window, cx);
                            })),
                    ),
            );

        let validation_note = if full {
            Some("Maximum of 12 quick prompts reached. Remove one to add another.")
        } else if duplicate {
            Some("A quick prompt with this name already exists.")
        } else {
            None
        };

        let mut list = SurfaceGroup::new();
        if cfg.quick_prompts.is_empty() {
            list = list.child(
                div()
                    .px_4()
                    .py_5()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No quick prompts saved yet."),
            );
        } else {
            for (idx, qp) in cfg.quick_prompts.iter().enumerate() {
                if idx > 0 {
                    list = list.child(divider(cx));
                }
                let attach_tag = match qp.attach {
                    PromptAttach::None => Tag::secondary().outline().small().child("No attach"),
                    PromptAttach::Full => Tag::info().outline().small().child("Full screen"),
                    PromptAttach::Region => Tag::warning().outline().small().child("Region"),
                };
                let preview_text: String = qp.prompt.replace('\n', " ");
                let expected = qp.clone();
                let occurrence = cfg.quick_prompts[..idx]
                    .iter()
                    .filter(|item| item.name == qp.name)
                    .count();
                let name_owned = qp.name.clone();
                let remove_id: ElementId = row_id("remove-prompt", &name_owned, occurrence);
                list = list.child(
                    h_flex()
                        .min_h_12()
                        .px_4()
                        .py_2p5()
                        .gap_3()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(name_owned.clone()),
                                        )
                                        .child(attach_tag),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(preview_text),
                                ),
                        )
                        .child(
                            Button::new(row_id("up-prompt", &name_owned, occurrence))
                                .ghost()
                                .xsmall()
                                .label("↑")
                                .accessibility_label(format!("Move quick prompt {name_owned} up"))
                                .disabled(idx == 0)
                                .on_click({
                                    let expected_up = expected.clone();
                                    cx.listener(move |s, _, _, cx| {
                                        if idx > 0
                                            && s.draft
                                                .quick_prompts
                                                .get(idx)
                                                .is_some_and(|p| p == &expected_up)
                                        {
                                            s.push_undo();
                                            s.draft.quick_prompts.swap(idx - 1, idx);
                                            s.editing_prompt = None;
                                            cx.notify();
                                        }
                                    })
                                }),
                        )
                        .child(
                            Button::new(row_id("down-prompt", &name_owned, occurrence))
                                .ghost()
                                .xsmall()
                                .label("↓")
                                .accessibility_label(format!("Move quick prompt {name_owned} down"))
                                .disabled(idx + 1 >= count)
                                .on_click({
                                    let expected_down = expected.clone();
                                    cx.listener(move |s, _, _, cx| {
                                        if idx + 1 < s.draft.quick_prompts.len()
                                            && s.draft
                                                .quick_prompts
                                                .get(idx)
                                                .is_some_and(|p| p == &expected_down)
                                        {
                                            s.push_undo();
                                            s.draft.quick_prompts.swap(idx, idx + 1);
                                            s.editing_prompt = None;
                                            cx.notify();
                                        }
                                    })
                                }),
                        )
                        .child(
                            Button::new(row_id("edit-prompt", &name_owned, occurrence))
                                .ghost()
                                .xsmall()
                                .label("Edit")
                                .accessibility_label(format!("Edit quick prompt {name_owned}"))
                                .on_click({
                                    let expected_edit = expected.clone();
                                    cx.listener(move |s, _, window, cx| {
                                        if s.draft
                                            .quick_prompts
                                            .get(idx)
                                            .is_some_and(|p| p == &expected_edit)
                                        {
                                            let n = expected_edit.name.clone();
                                            let body = expected_edit.prompt.clone();
                                            s.editing_prompt = Some(idx);
                                            s.inputs.prompt_attach = expected_edit.attach;
                                            s.inputs
                                                .prompt_name
                                                .update(cx, |i, cx| i.set_value(n, window, cx));
                                            s.inputs
                                                .prompt_body
                                                .update(cx, |i, cx| i.set_value(body, window, cx));
                                            cx.notify();
                                        }
                                    })
                                }),
                        )
                        .child(
                            Button::new(remove_id)
                                .ghost()
                                .xsmall()
                                .label("Remove")
                                .accessibility_label(format!("Remove quick prompt {name_owned}"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.draft
                                        .quick_prompts
                                        .get(idx)
                                        .is_some_and(|p| p == &expected)
                                    {
                                        s.push_undo();
                                        s.draft.quick_prompts.remove(idx);
                                        s.editing_prompt = None;
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
        }

        v_flex()
            .gap_5()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("New quick prompt"))
                            .child(hint(cx, format!("{count} / {MAX_QUICK_PROMPTS} saved"))),
                    )
                    .child(composer)
                    .when_some(validation_note, |d, msg| d.child(hint(cx, msg))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Saved prompts"))
                    .child(list)
                    .child(hint(
                        cx,
                        "Press Ctrl + P in droppy to pick a saved prompt. Prompts insert into your draft for review and never auto-send.",
                    )),
            )
    }
}
