use super::*;
use crate::pages::divider;

const MAX_QUICK_PROMPTS: usize = 12;

impl Settings {
    pub(super) fn prompts_page(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let theme = cx.theme();
        let count = cfg.quick_prompts.len();

        let name_val = self.prompt_name.read(cx).value();
        let body_val = self.prompt_body.read(cx).value();
        let name_trim = name_val.trim();
        let body_trim = body_val.trim();

        let candidate = QuickPrompt {
            name: name_trim.to_owned(),
            prompt: body_trim.to_owned(),
            attach: self.prompt_attach,
        };
        let duplicate = !name_trim.is_empty()
            && cfg
                .quick_prompts
                .iter()
                .any(|p| p.name.trim().eq_ignore_ascii_case(name_trim));
        let full = count >= MAX_QUICK_PROMPTS;
        let can_add = !full && !duplicate && candidate.valid();

        let attach_bar = self.segmented(
            "prompt-attach",
            &[
                ("None", PromptAttach::None),
                ("Full", PromptAttach::Full),
                ("Region", PromptAttach::Region),
            ],
            self.prompt_attach,
            |s, mode, cx| {
                if s.prompt_attach != mode {
                    s.prompt_attach = mode;
                    cx.notify();
                }
            },
            cx,
        );

        let composer = surface_group(cx)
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
                                    .child(Input::new(&self.prompt_name).cleanable(true)),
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
                                    .child(Input::new(&self.prompt_body).cleanable(true)),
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
                    .child(
                        Button::new("add-quick-prompt")
                            .primary()
                            .small()
                            .label("Add prompt")
                            .disabled(!can_add)
                            .on_click(cx.listener(|s, _, window, cx| {
                                let name = s.prompt_name.read(cx).value().trim().to_owned();
                                let prompt = s.prompt_body.read(cx).value().trim().to_owned();
                                let item = QuickPrompt {
                                    name,
                                    prompt,
                                    attach: s.prompt_attach,
                                };
                                if s.draft.quick_prompts.len() >= MAX_QUICK_PROMPTS
                                    || !item.valid()
                                    || s.draft
                                        .quick_prompts
                                        .iter()
                                        .any(|p| p.name.trim().eq_ignore_ascii_case(&item.name))
                                {
                                    return;
                                }
                                s.push_undo();
                                s.draft.quick_prompts.push(item);
                                s.prompt_attach = PromptAttach::None;
                                s.prompt_name
                                    .update(cx, |i, cx| i.set_value("", window, cx));
                                s.prompt_body
                                    .update(cx, |i, cx| i.set_value("", window, cx));
                                cx.notify();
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

        let mut list = surface_group(cx);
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
                let name_owned = qp.name.clone();
                let remove_id: ElementId =
                    ElementId::Name(format!("remove-prompt:{idx}:{name_owned}").into());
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
                            Button::new(remove_id)
                                .ghost()
                                .xsmall()
                                .label("Remove")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(pos) = s
                                        .draft
                                        .quick_prompts
                                        .iter()
                                        .position(|p| p.name == name_owned)
                                    {
                                        s.push_undo();
                                        s.draft.quick_prompts.remove(pos);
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
                            .child(section_title(cx, "New quick prompt"))
                            .child(hint(cx, format!("{count} / {MAX_QUICK_PROMPTS} saved"))),
                    )
                    .child(composer)
                    .when_some(validation_note, |d, msg| d.child(hint(cx, msg))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Saved prompts"))
                    .child(list)
                    .child(hint(
                        cx,
                        "Press Ctrl + P in Dropy to pick a saved prompt. Prompts insert into your draft for review and never auto-send.",
                    )),
            )
    }
}
