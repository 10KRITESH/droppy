use super::*;

pub(crate) fn divider(cx: &App) -> Div {
    div().h(px(theme::HAIRLINE_PX)).bg(cx.theme().border)
}

fn label_block(cx: &App, label: impl Into<SharedString>, desc: Option<&str>) -> Div {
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
                    .child(text.to_owned()),
            )
        })
}

pub(crate) fn row_item(
    cx: &App,
    label: impl Into<SharedString>,
    desc: Option<&str>,
    control: impl IntoElement,
) -> Div {
    form_row()
        .child(label_block(cx, label, desc))
        .child(control)
}

impl Settings {
    pub(super) fn add_ignore_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.inputs.rule.read(cx).value().trim().to_string();
        let custom_count = self
            .draft
            .ignore_windows
            .iter()
            .filter(|p| !config::is_protected(p))
            .count();
        if !config::is_valid_ignore_rule(&value)
            || custom_count >= config::MAX_IGNORE_RULES
            || self
                .draft
                .ignore_windows
                .iter()
                .any(|p| p.trim().eq_ignore_ascii_case(&value))
        {
            return;
        }
        self.push_undo();
        self.draft.ignore_windows.insert(0, value);
        self.inputs
            .rule
            .update(cx, |r, cx| r.set_value("", window, cx));
        cx.notify();
    }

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
                    .ghost()
                    .selected(active)
                    .aria_selected(active)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        on_pick(s, value, cx);
                    })),
            );
        }
        bar
    }

    pub(crate) fn toggle_row(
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
                    if matches!(s.page, Page::Accessibility | Page::Appearance) {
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
        let state = &self.inputs.sliders[id as usize];
        let value = state.read(cx).value().start();
        let default_val = id.default_value();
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
                    .w(rems(4.5))
                    .text_right()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(if disabled {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    })
                    .child(id.format_value(value)),
            );
        if can_reset {
            right = right.child(
                Button::new(("reset-slider", id as usize))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::RotateCcw).small())
                    .accessibility_label(format!("Reset {label}"))
                    .tooltip(format!("Reset to {}", id.format_value(default_val)))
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

    pub(super) fn reload_button(&self, cx: &Context<Self>) -> Button {
        Button::new("reload-config")
            .outline()
            .small()
            .label("Reload from disk")
            .disabled((self.load_error.is_none() && self.draft != self.saved) || self.saving)
            .on_click(cx.listener(|s, _, window, cx| {
                let (cfg, error) = Config::load_with_reason();
                s.load_error = error;
                if let Some(cfg) = cfg {
                    s.saved = cfg.clone();
                    s.clear_history();
                    s.message = "Reloaded from disk".into();
                    s.replace_draft(cfg, window, cx);
                }
                cx.notify();
            }))
    }

    pub(super) fn page_content(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let a = self.appearance_ref();
        let theme = cx.theme();
        match self.page {
            Page::Appearance => self.appearance_page(a, cx),
            Page::Providers => self.providers_page(width < px(crate::theme::MIN_WINDOW.0), cx),
            Page::General => v_flex()
                .gap_5()
                .child(self.profiles_section(cx))
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Window and task behavior"))
                        .child(
                            SurfaceGroup::new()
                                .child(self.toggle_row(
                                    "start-expanded",
                                    "Always expand on open",
                                    "When off, droppy restores the previous compact or expanded state.",
                                    cfg.start_expanded,
                                    |s, v| s.draft.start_expanded = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "new-chat-on-open",
                                    "New chat on open",
                                    "Starts a fresh conversation each time you open droppy.",
                                    cfg.new_chat_on_open,
                                    |s, v| s.draft.new_chat_on_open = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "confirm-quit-active",
                                    "Confirm quit during task",
                                    "Asks for a second quit press if a reply is still running.",
                                    cfg.confirm_quit_active,
                                    |s, v| s.draft.confirm_quit_active = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "prewarm-session",
                                    "Prewarm session",
                                    "Keeps the assistant ready in the background for faster first replies.",
                                    cfg.prewarm_session,
                                    |s, v| s.draft.prewarm_session = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "auto-scroll",
                                    "Auto-scroll while streaming",
                                    "Off keeps your reading position. Turn on to follow the latest line.",
                                    cfg.auto_scroll,
                                    |s, v| s.draft.auto_scroll = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "show-tool-activity",
                                    "Show tool activity",
                                    "Displays live tool status lines inside assistant replies.",
                                    cfg.show_tool_activity,
                                    |s, v| s.draft.show_tool_activity = v,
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
                        .child(SectionHeader::new("Configuration files"))
                        .child(
                            SurfaceGroup::new()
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
                                self.reload_button(cx),
                            ),
                        ),
                ),
            Page::Accessibility => v_flex()
                .gap_5()
                .child(
                    SurfaceGroup::new()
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
                    SurfaceGroup::new()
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
                        .child(SectionHeader::new("Capture mode"))
                        .child(
                            SurfaceGroup::new()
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
                        .child(SectionHeader::new("Capture behavior"))
                        .child(
                            SurfaceGroup::new()
                                .child(self.slider_row_opts(
                                    SliderId::CaptureDelay,
                                    "Capture delay",
                                    Some("Wait before snapping so menus or focus settle."),
                                    None,
                                    false,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "warn-region-capture",
                                    "Warn on Region capture",
                                    "Reminds you that drag-selected regions bypass ignore rules.",
                                    cfg.warn_region_capture,
                                    |s, v| s.draft.warn_region_capture = v,
                                    cx,
                                ))
                                .child(divider(cx))
                                .child(self.toggle_row(
                                    "show-attachment-size",
                                    "Show size on chip",
                                    "Shows image dimensions and encoded size on the attachment chip.",
                                    cfg.show_attachment_size,
                                    |s, v| s.draft.show_attachment_size = v,
                                    cx,
                                )),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Encoding"))
                        .child(
                            SurfaceGroup::new()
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
                            "On-open mode takes effect next launch. Images are kept in memory only and sent to the selected provider on submit.",
                        )),
                ),
            Page::Prompts => self.prompts_page(cx),
            Page::Privacy => self.privacy(cx),
            Page::Diagnostics => self.diagnostics_page(cx),
            Page::Keys => {
                let mut overlay_keys = SurfaceGroup::new();
                let escape_label = match cfg.escape_mode {
                    EscapeMode::Cancel => "Stop task and hide",
                    EscapeMode::Hide => "Hide and keep running",
                };
                for (i, (label, chord)) in [
                    ("Toggle overlay", "Super + I"),
                    ("Open settings", "Ctrl + ,"),
                    ("New chat", "Ctrl + N"),
                    ("Choose model (AGY or local Pi)", "Ctrl + M"),
                    ("Quick prompts", "Ctrl + P"),
                    ("Capture monitor", "Ctrl + Shift + S"),
                    ("Select region", "Ctrl + Shift + R"),
                    ("Remove attachment", "Ctrl + Shift + X"),
                    ("Copy last answer", "Ctrl + Shift + C"),
                    (escape_label, "Esc"),
                    ("Quit droppy", "Ctrl + Q"),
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

                let settings_keys = SurfaceGroup::new()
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
                        "Redo last change",
                        None,
                        Kbd::label("Ctrl + Shift + Z").outline(),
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
                            .child(SectionHeader::new("Overlay"))
                            .child(overlay_keys)
                            .child(hint(cx, "Super + I is configured in Hyprland.")),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(SectionHeader::new("This window"))
                            .child(settings_keys),
                    )
            }
        }
    }

    fn active_profile(&self) -> Option<u8> {
        let c = &self.draft;
        if c.auto_approve_default
            || c.start_expanded
            || c.screen_capture != ScreenMode::Manual
            || c.capture_delay_ms != 0
            || !c.warn_region_capture
            || c.notify_on_finish
            || c.notify_on_permission
            || c.auto_scroll
        {
            return None;
        }
        if !c.new_chat_on_open
            && c.confirm_quit_active
            && c.prewarm_session
            && c.show_tool_activity
            && c.show_attachment_size
        {
            Some(0)
        } else if c.new_chat_on_open
            && !c.confirm_quit_active
            && c.prewarm_session
            && !c.show_tool_activity
            && !c.show_attachment_size
        {
            Some(1)
        } else if c.new_chat_on_open
            && c.confirm_quit_active
            && !c.prewarm_session
            && c.show_tool_activity
            && c.show_attachment_size
            && c.camera_mode == CameraMode::Region
            && c.escape_mode == EscapeMode::Cancel
        {
            Some(2)
        } else {
            None
        }
    }

    fn apply_profile(&mut self, kind: u8, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_profile() == Some(kind) {
            return;
        }
        self.push_undo();
        self.draft.auto_approve_default = false;
        match kind {
            0 => {
                self.draft.start_expanded = false;
                self.draft.new_chat_on_open = false;
                self.draft.confirm_quit_active = true;
                self.draft.prewarm_session = true;
                self.draft.auto_scroll = false;
                self.draft.show_tool_activity = true;
                self.draft.screen_capture = ScreenMode::Manual;
                self.draft.capture_delay_ms = 0;
                self.draft.warn_region_capture = true;
                self.draft.show_attachment_size = true;
                self.draft.notify_on_finish = false;
                self.draft.notify_on_permission = false;
                self.message = "Applied Balanced profile — click Apply to save".into();
            }
            1 => {
                self.draft.start_expanded = false;
                self.draft.new_chat_on_open = true;
                self.draft.confirm_quit_active = false;
                self.draft.prewarm_session = true;
                self.draft.auto_scroll = false;
                self.draft.show_tool_activity = false;
                self.draft.screen_capture = ScreenMode::Manual;
                self.draft.capture_delay_ms = 0;
                self.draft.warn_region_capture = true;
                self.draft.show_attachment_size = false;
                self.draft.notify_on_finish = false;
                self.draft.notify_on_permission = false;
                self.message = "Applied Minimal profile — click Apply to save".into();
            }
            _ => {
                self.draft.start_expanded = false;
                self.draft.new_chat_on_open = true;
                self.draft.confirm_quit_active = true;
                self.draft.prewarm_session = false;
                self.draft.auto_scroll = false;
                self.draft.show_tool_activity = true;
                self.draft.screen_capture = ScreenMode::Manual;
                self.draft.camera_mode = CameraMode::Region;
                self.draft.escape_mode = EscapeMode::Cancel;
                self.draft.capture_delay_ms = 0;
                self.draft.warn_region_capture = true;
                self.draft.show_attachment_size = true;
                self.draft.notify_on_finish = false;
                self.draft.notify_on_permission = false;
                self.message = "Applied Private profile — click Apply to save".into();
            }
        }
        self.sync_controls(window, cx);
    }
    fn profiles_section(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let profiles = [
            (
                "Balanced",
                "Prewarmed, confirms quit on task, safe approvals.",
                0u8,
            ),
            (
                "Minimal",
                "Fresh chat each open, hides tool noise and sizes.",
                1u8,
            ),
            (
                "Private",
                "No prewarm, fresh chat, region-only camera, safe.",
                2u8,
            ),
        ];

        let selected = self.active_profile();
        let mut bar = h_flex().gap_2p5();
        for (name, desc, kind) in profiles {
            let is_active = selected == Some(kind);
            bar = bar.child(
                choice(v_flex(), ("profile", kind as usize), name, is_active, cx)
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if group_key(event, kind as usize, profiles.len(), window, cx) {
                            cx.stop_propagation();
                            s.apply_profile(kind, window, cx);
                        }
                    }))
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .p_3()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_active, |d| {
                                d.child(div().size_1p5().rounded_full().bg(theme.primary))
                            })
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(if is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(theme.foreground)
                                    .child(name),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(desc),
                    )
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.apply_profile(kind, window, cx);
                    })),
            );
        }

        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(SectionHeader::new("Profiles"))
                    .child(hint(cx, "Never enables auto-approve")),
            )
            .child(bar)
    }

    fn privacy(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft;
        let theme = cx.theme();
        let status = self.overlay.status.as_ref();
        let state = status.map(|s| s.state);
        let running = state == Some(preview::OverlayState::Running);
        let active_grants = status.map_or(0, |s| s.active_grants);
        let waiting = status.is_some_and(|s| s.waiting);

        let grants_tag = match state {
            None => Tag::secondary().outline().small().child("Checking…"),
            Some(preview::OverlayState::Unknown) => {
                Tag::warning().outline().small().child("Status unavailable")
            }
            Some(preview::OverlayState::Stopped) => {
                Tag::secondary().outline().small().child("Stopped")
            }
            Some(preview::OverlayState::Running) if active_grants > 0 => Tag::warning()
                .outline()
                .small()
                .child(format!("Active grants: {active_grants}")),
            Some(preview::OverlayState::Running) => {
                Tag::success().outline().small().child("Active grants: 0")
            }
        };

        let task_tag = match state {
            None => Tag::secondary().outline().small().child("Checking…"),
            Some(preview::OverlayState::Unknown) => {
                Tag::warning().outline().small().child("Status unavailable")
            }
            Some(preview::OverlayState::Stopped) => {
                Tag::secondary().outline().small().child("Stopped")
            }
            Some(preview::OverlayState::Running) if waiting => {
                Tag::warning().outline().small().child("Task: Running")
            }
            Some(preview::OverlayState::Running) => {
                Tag::success().outline().small().child("Task: Idle")
            }
        };

        let session_group =
            SurfaceGroup::new()
                .when_some(
                    status.filter(|_| running).and_then(|s| s.sandbox),
                    |group, enabled| {
                        group
                            .child(form_row().child("AGY sandbox").child(if enabled {
                                "On"
                            } else {
                                "Off"
                            }))
                            .child(divider(cx))
                    },
                )
                .child(
                    form_row()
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
                                                .child("Active grants"),
                                        )
                                        .child(grants_tag),
                                )
                                .child(
                                    div().text_xs().text_color(theme.muted_foreground).child(
                                        "Clears session-scoped command approvals immediately.",
                                    ),
                                ),
                        )
                        .child(
                            Button::new("revoke-grants")
                                .outline()
                                .small()
                                .label("Revoke grants")
                                .disabled(!running || active_grants == 0)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move { preview::revoke_grants() })
                                            .await;
                                        let _ = this.update(cx, |s, cx| {
                                            s.message = match res {
                                                Ok(IpcOutcome::Applied) => {
                                                    "Revoked active grants".into()
                                                }
                                                Ok(IpcOutcome::NotRunning) => {
                                                    "Overlay is not running".into()
                                                }
                                                Err(err) => {
                                                    format!("Couldn’t revoke grants · {err}")
                                                }
                                            };
                                            s.check_overlay(cx);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                )
                .child(divider(cx))
                .child(
                    form_row()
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
                                                .child("Current task"),
                                        )
                                        .child(task_tag),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    "Stops any running reply or pending approval in droppy.",
                                )),
                        )
                        .child(
                            Button::new("cancel-task")
                                .outline()
                                .small()
                                .label("Cancel task")
                                .disabled(!running || !waiting)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move { preview::cancel_task() })
                                            .await;
                                        let _ = this.update(cx, |s, cx| {
                                            s.message = match res {
                                                Ok(IpcOutcome::Applied) => {
                                                    "Cancelled active task".into()
                                                }
                                                Ok(IpcOutcome::NotRunning) => {
                                                    "Overlay is not running".into()
                                                }
                                                Err(err) => {
                                                    format!("Couldn’t cancel task · {err}")
                                                }
                                            };
                                            s.check_overlay(cx);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                );

        let mut rules = SurfaceGroup::new();
        for (i, pattern) in cfg.ignore_windows.iter().enumerate() {
            if i > 0 {
                rules = rules.child(divider(cx));
            }
            let mandatory = config::is_protected(pattern);
            let pattern_owned = pattern.clone();
            let occurrence = cfg.ignore_windows[..i]
                .iter()
                .filter(|p| *p == pattern)
                .count();
            let id_key = row_id("remove-rule", pattern, occurrence);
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
                                .accessibility_label(format!("Remove ignore rule {pattern_owned}"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(pos) = s
                                        .draft
                                        .ignore_windows
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, p)| *p == &pattern_owned)
                                        .nth(occurrence)
                                        .map(|(i, _)| i)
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

        let input = self.inputs.rule.read(cx).value();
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

        let test_input = self.inputs.rule_test.read(cx).value();
        let test_text = test_input.trim();
        let test_result = (!test_text.is_empty()).then(|| match cfg.matching_rule("", test_text) {
            Some(matched) => Tag::warning()
                .outline()
                .small()
                .child(format!("Blocked · {matched}")),
            None => Tag::success().outline().small().child("Allowed"),
        });

        let mut approvals = SurfaceGroup::new()
            .child(self.toggle_row(
                "sandbox-default",
                "Sandbox new AGY chats",
                "Off by default. Auto-approval and screenshot turns require sandboxing.",
                cfg.sandbox_default,
                |s, v| s.draft.sandbox_default = v,
                cx,
            ))
            .child(divider(cx))
            .child(self.toggle_row(
                "auto-approve-default",
                "Auto-approve on startup",
                "AGY only. Skips command prompts and enables sandboxing on restart.",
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
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Session"))
                            .child(
                                Button::new("refresh-session-status")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::RefreshCw).small())
                                    .label("Refresh")
                                    .disabled(self.overlay.checking)
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.check_overlay(cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(session_group),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Command approvals"))
                    .child(approvals),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Protected windows"))
                            .child(hint(cx, format!("{custom_count} / 64 custom"))),
                    )
                    .child(
                        SurfaceGroup::new().child(
                            h_flex()
                                .gap_3()
                                .px_4()
                                .py_2p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.muted_foreground)
                                        .child("Test class/title"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.inputs.rule_test).cleanable(true)),
                                )
                                .when_some(test_result, |d, tag| d.child(tag)),
                        ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.inputs.rule).cleanable(true)),
                            )
                            .child(
                                Button::new("add-rule")
                                    .outline()
                                    .label("Add rule")
                                    .disabled(invalid)
                                    .on_click(cx.listener(|s, _, window, cx| {
                                        s.add_ignore_rule(window, cx);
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
