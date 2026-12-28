use super::*;

pub(crate) fn divider(cx: &App) -> Div {
    div().h(px(1.)).bg(cx.theme().border)
}

fn label_block(cx: &App, label: impl Into<SharedString>, desc: Option<&'static str>) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_0p5()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(label.into()),
        )
        .when_some(desc, |d, text| {
            d.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text),
            )
        })
}

fn row_item(
    cx: &App,
    label: impl Into<SharedString>,
    desc: Option<&'static str>,
    control: impl IntoElement,
) -> Div {
    h_flex()
        .justify_between()
        .min_h_12()
        .px_4()
        .py_2p5()
        .gap_4()
        .child(label_block(cx, label, desc))
        .child(control)
}

impl Settings {
    pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: &[(&'static str, T)],
        current: T,
        on_pick: fn(&mut Self, T, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let mut bar = h_flex()
            .gap_0p5()
            .p_0p5()
            .rounded(theme.radius)
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border);
        for (idx, &(label, value)) in options.iter().enumerate() {
            let active = current == value;
            bar = bar.child(
                Button::new((id, idx))
                    .xsmall()
                    .label(label)
                    .when(active, |b| b.primary())
                    .when(!active, |b| b.ghost())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        on_pick(s, value, cx);
                    })),
            );
        }
        bar
    }

    fn toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        desc: &'static str,
        value: bool,
        change: fn(&mut Self, bool),
        cx: &Context<Self>,
    ) -> Div {
        row_item(
            cx,
            label,
            Some(desc),
            Switch::new(id)
                .accessibility_label(label)
                .checked(value)
                .on_change(cx.listener(move |s, v: &bool, _, cx| {
                    s.push_undo();
                    change(s, *v);
                    if s.page == Page::Accessibility {
                        s.refresh(cx);
                    }
                    cx.notify();
                })),
        )
    }

    pub(crate) fn slider_row(&self, id: SliderId, label: &'static str, cx: &Context<Self>) -> Div {
        self.slider_row_opts(id, label, None, None, false, cx)
    }

    pub(crate) fn slider_row_opts(
        &self,
        id: SliderId,
        label: &'static str,
        desc: Option<&'static str>,
        badge: Option<Tag>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let state = &self.sliders[id as usize];
        let value = state.read(cx).value().start();
        let default_val = id.default_value();
        let unit = id.unit();
        let can_reset = !disabled && (value - default_val).abs() >= 0.5;
        let theme = cx.theme();

        let mut left = h_flex().gap_2().child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if disabled {
                    theme.muted_foreground
                } else {
                    theme.foreground
                })
                .child(label),
        );
        if let Some(tag) = badge {
            left = left.child(tag);
        }

        let left_col =
            v_flex()
                .gap_0p5()
                .flex_1()
                .min_w_0()
                .child(left)
                .when_some(desc, |d, text| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(text),
                    )
                });

        let mut right = h_flex()
            .w(relative(0.54))
            .flex_none()
            .gap_2p5()
            .child(
                div().flex_1().child(
                    Slider::new(state)
                        .accessibility_label(label)
                        .disabled(disabled),
                ),
            )
            .child(
                div()
                    .w(rems(3.75))
                    .text_right()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(if disabled {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    })
                    .child(format!("{value:.0} {unit}")),
            );
        if can_reset {
            right = right.child(
                Button::new(("reset-slider", id as usize))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::RotateCcw).small())
                    .accessibility_label(format!("Reset {label}"))
                    .tooltip(format!("Reset to {default_val:.0} {unit}"))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.reset_slider(id, window, cx);
                    })),
            );
        } else {
            right = right.child(div().w_6());
        }

        h_flex()
            .justify_between()
            .min_h_12()
            .px_4()
            .py_2()
            .gap_4()
            .child(left_col)
            .child(right)
    }

    pub(super) fn page_content(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let a = self.appearance_ref();
        let theme = cx.theme();
        match self.page {
            Page::Appearance => self.appearance_page(a, cx),
            Page::General => v_flex()
                .gap_5()
                .child(
                    v_flex()
                        .gap_2()
                        .child(section_title(cx, "Window and task behavior"))
                        .child(
                            surface_group(cx)
                                .child(self.toggle_row(
                                    "start-expanded",
                                    "Always expand on open",
                                    "When off, Dropy restores the previous compact or expanded state.",
                                    cfg.start_expanded,
                                    |s, v| s.draft.start_expanded = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(row_item(
                                    cx,
                                    "Escape during a task",
                                    Some(match cfg.escape_mode {
                                        EscapeMode::Cancel => {
                                            "Cancels the active reply and hides the overlay."
                                        }
                                        EscapeMode::Hide => {
                                            "Hides the overlay while the task finishes in the background."
                                        }
                                    }),
                                    self.segmented(
                                        "escape-mode",
                                        &[
                                            ("Cancel and hide", EscapeMode::Cancel),
                                            ("Keep running", EscapeMode::Hide),
                                        ],
                                        cfg.escape_mode,
                                        |s, mode, cx| {
                                            if s.draft.escape_mode != mode {
                                                s.push_undo();
                                                s.draft.escape_mode = mode;
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    ),
                                )),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(section_title(cx, "Configuration files"))
                        .child(
                            surface_group(cx)
                                .child(row_item(
                                    cx,
                                    "Config",
                                    None,
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(
                                            config::config_path()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_default(),
                                        ),
                                ))
                                .child(divider(cx))
                                .child(row_item(
                                    cx,
                                    "State",
                                    None,
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(
                                            config::state_dir()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_default(),
                                        ),
                                )),
                        )
                        .child(
                            h_flex().pt_1().child(
                                Button::new("reload-config")
                                    .outline()
                                    .small()
                                    .label("Reload from disk")
                                    .disabled(self.draft != self.saved || self.saving)
                                    .on_click(cx.listener(|s, _, window, cx| {
                                        let (cfg, error) = Config::load_with_reason();
                                        s.load_error = error;
                                        if let Some(cfg) = cfg {
                                            s.saved = cfg.clone();
                                            s.draft = cfg;
                                            s.history.clear();
                                            s.message = "Reloaded from disk".into();
                                            s.sync_controls(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                        ),
                ),
            Page::Accessibility => v_flex()
                .gap_5()
                .child(
                    surface_group(cx)
                        .child(self.toggle_row(
                            "reduce-motion",
                            "Reduce motion",
                            "Disables overlay transitions and forces animation speed to 0%.",
                            a.reduce_motion,
                            |s, v| s.appearance().reduce_motion = v,
                            cx,
                        ))
                        .child(divider(cx))
                        .child(self.toggle_row(
                            "high-contrast",
                            "High contrast",
                            "Forces a fully opaque panel with stronger text and border contrast.",
                            a.high_contrast,
                            |s, v| s.appearance().high_contrast = v,
                            cx,
                        )),
                )
                .child(hint(
                    cx,
                    "System accessibility preferences always take precedence when enabled.",
                )),
            Page::Notifications => v_flex()
                .gap_5()
                .child(
                    surface_group(cx)
                        .child(self.toggle_row(
                            "notify-finish",
                            "Background task ended",
                            "Send a desktop alert when a hidden task finishes.",
                            cfg.notify_on_finish,
                            |s, v| s.draft.notify_on_finish = v,
                            cx,
                        ))
                        .child(divider(cx))
                        .child(self.toggle_row(
                            "notify-permission",
                            "Approval needed",
                            "Alert when a hidden task waits for Allow or Deny.",
                            cfg.notify_on_permission,
                            |s, v| s.draft.notify_on_permission = v,
                            cx,
                        )),
                )
                .child(hint(
                    cx,
                    "Uses notify-send. Alerts never include prompts, replies, screenshots, or command details.",
                )),
            Page::Capture => v_flex()
                .gap_5()
                .child(
                    v_flex()
                        .gap_2()
                        .child(section_title(cx, "Capture mode"))
                        .child(
                            surface_group(cx)
                                .child(row_item(
                                    cx,
                                    "On open",
                                    Some(match cfg.screen_capture {
                                        ScreenMode::Manual => "Only capture when requested.",
                                        ScreenMode::Window => {
                                            "Captures the focused window rectangle on open."
                                        }
                                        ScreenMode::Auto => "Captures the active monitor on open.",
                                    }),
                                    self.segmented(
                                        "screen-mode",
                                        &[
                                            ("Manual", ScreenMode::Manual),
                                            ("Window", ScreenMode::Window),
                                            ("Monitor", ScreenMode::Auto),
                                        ],
                                        cfg.screen_capture,
                                        |s, mode, cx| {
                                            if s.draft.screen_capture != mode {
                                                s.push_undo();
                                                s.draft.screen_capture = mode;
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    ),
                                ))
                                .child(divider(cx))
                                .child(row_item(
                                    cx,
                                    "Camera button",
                                    Some(match cfg.camera_mode {
                                        CameraMode::Full => "Captures the full active monitor.",
                                        CameraMode::Window => {
                                            "Captures the focused window rectangle."
                                        }
                                        CameraMode::Region => {
                                            "Interactive drag selection (bypasses ignore rules)."
                                        }
                                    }),
                                    self.segmented(
                                        "camera-mode",
                                        &[
                                            ("Full", CameraMode::Full),
                                            ("Window", CameraMode::Window),
                                            ("Region", CameraMode::Region),
                                        ],
                                        cfg.camera_mode,
                                        |s, mode, cx| {
                                            if s.draft.camera_mode != mode {
                                                s.push_undo();
                                                s.draft.camera_mode = mode;
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    ),
                                )),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(section_title(cx, "Encoding"))
                        .child(
                            surface_group(cx)
                                .child(self.slider_row_opts(
                                    SliderId::JpegQuality,
                                    "JPEG quality",
                                    Some("Higher values keep small code text sharper."),
                                    None,
                                    false,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.slider_row(
                                    SliderId::MaxImageWidth,
                                    "Maximum width",
                                    cx,
                                )),
                        )
                        .child(hint(
                            cx,
                            "On-open mode takes effect next launch. Images are kept in memory only and sent to AGY on submit.",
                        )),
                ),
            Page::Privacy => self.privacy(cx),
            Page::Keys => {
                let mut overlay_keys = surface_group(cx);
                let escape_label = match cfg.escape_mode {
                    EscapeMode::Cancel => "Stop task and hide",
                    EscapeMode::Hide => "Hide and keep running",
                };
                for (i, (label, chord)) in [
                    ("Toggle overlay", "Super + I"),
                    ("Open settings", "Ctrl + ,"),
                    ("New chat", "Ctrl + N"),
                    ("Choose model", "Ctrl + M"),
                    ("Capture monitor", "Ctrl + Shift + S"),
                    ("Select region", "Ctrl + Shift + R"),
                    ("Remove attachment", "Ctrl + Shift + X"),
                    ("Copy last answer", "Ctrl + Shift + C"),
                    (escape_label, "Esc"),
                    ("Quit Dropy", "Ctrl + Q"),
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        overlay_keys = overlay_keys.child(divider(cx));
                    }
                    overlay_keys =
                        overlay_keys.child(row_item(cx, label, None, Kbd::label(chord).outline()));
                }

                let settings_keys = surface_group(cx)
                    .child(row_item(
                        cx,
                        "Search settings",
                        None,
                        Kbd::label("Ctrl + K").outline(),
                    ))
                    .child(divider(cx))
                    .child(row_item(
                        cx,
                        "Apply changes",
                        None,
                        Kbd::label("Ctrl + S").outline(),
                    ))
                    .child(divider(cx))
                    .child(row_item(
                        cx,
                        "Undo last change",
                        None,
                        Kbd::label("Ctrl + Z").outline(),
                    ))
                    .child(divider(cx))
                    .child(row_item(
                        cx,
                        "Clear search",
                        None,
                        Kbd::label("Esc").outline(),
                    ));

                v_flex()
                    .gap_5()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(section_title(cx, "Overlay"))
                            .child(overlay_keys)
                            .child(hint(cx, "Super + I is configured in Hyprland.")),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(section_title(cx, "This window"))
                            .child(settings_keys),
                    )
            }
        }
    }

    fn privacy(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let theme = cx.theme();
        let mut rules = surface_group(cx);
        for (i, pattern) in cfg.ignore_windows.iter().enumerate() {
            if i > 0 {
                rules = rules.child(divider(cx));
            }
            let mandatory = config::is_protected(pattern);
            let pattern_owned = pattern.clone();
            let id_key: ElementId = ElementId::Name(format!("remove-rule:{pattern_owned}").into());
            rules = rules.child(
                h_flex()
                    .min_h_10()
                    .px_4()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(pattern_owned.clone()),
                    )
                    .when(mandatory, |d| {
                        d.child(Tag::secondary().outline().small().child("Built in"))
                    })
                    .when(!mandatory, |d| {
                        d.child(
                            Button::new(id_key)
                                .ghost()
                                .xsmall()
                                .label("Remove")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(pos) = s
                                        .draft
                                        .ignore_windows
                                        .iter()
                                        .position(|p| p == &pattern_owned)
                                    {
                                        s.push_undo();
                                        s.draft.ignore_windows.remove(pos);
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            );
        }

        let input = self.rule.read(cx).value();
        let pattern = input.trim();
        let custom_count = cfg
            .ignore_windows
            .iter()
            .filter(|p| !config::is_protected(p))
            .count();
        let invalid = pattern.is_empty()
            || pattern.len() > 128
            || pattern.chars().any(char::is_control)
            || custom_count >= 64
            || cfg
                .ignore_windows
                .iter()
                .any(|p| p.trim().eq_ignore_ascii_case(pattern));

        let test_input = self.rule_test.read(cx).value();
        let test_text = test_input.trim();
        let test_result = (!test_text.is_empty()).then(|| match cfg.matching_rule("", test_text) {
            Some(matched) => Tag::warning()
                .outline()
                .small()
                .child(format!("Blocked · {matched}")),
            None => Tag::success().outline().small().child("Allowed"),
        });

        let mut approvals = surface_group(cx)
            .child(self.toggle_row(
                "auto-approve-default",
                "Auto-approve on startup",
                "Safe mode prompts before commands. Changes apply on restart.",
                cfg.auto_approve_default,
                |s, v| s.draft.auto_approve_default = v,
                cx,
            ))
            .child(divider(cx))
            .child(self.slider_row_opts(
                SliderId::PermissionTimeout,
                "Prompt timeout",
                Some("Unanswered prompts auto-cancel after this limit."),
                None,
                false,
                cx,
            ));

        if cfg.auto_approve_default {
            approvals = approvals.child(
                div().p_3().border_t_1().border_color(theme.border).child(
                    Alert::warning(
                        "auto-approve-warning",
                        "AGY can run commands without asking. Image turns always reset approvals.",
                    )
                    .title("Auto-approve enabled")
                    .visible(true),
                ),
            );
        }

        v_flex()
            .gap_5()
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Command approvals"))
                    .child(approvals),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(section_title(cx, "Protected windows"))
                            .child(hint(cx, format!("{custom_count} / 64 custom"))),
                    )
                    .child(
                        surface_group(cx).child(
                            h_flex()
                                .gap_3()
                                .px_4()
                                .py_2p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.muted_foreground)
                                        .child("Test title"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.rule_test).cleanable(true)),
                                )
                                .when_some(test_result, |d, tag| d.child(tag)),
                        ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.rule).cleanable(true)))
                            .child(
                                Button::new("add-rule")
                                    .outline()
                                    .label("Add rule")
                                    .disabled(invalid)
                                    .on_click(cx.listener(|s, _, window, cx| {
                                        let value = s.rule.read(cx).value().trim().to_string();
                                        s.push_undo();
                                        s.draft.ignore_windows.insert(0, value);
                                        s.rule.update(cx, |r, cx| r.set_value("", window, cx));
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(
                        !pattern.is_empty() && cfg.is_ignored_window("", pattern),
                        |d| d.child(hint(cx, "This phrase already matches an existing rule.")),
                    )
                    .child(rules),
            )
    }
}
