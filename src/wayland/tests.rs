use super::*;

fn test_xkb_state() -> xkb::State {
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
    xkb::State::new(&map)
}

#[test]
fn axis_scroll_rejects_non_finite_values() {
    let mut accum = 5.;
    assert_eq!(dispatch::scroll_lines(&mut accum, f64::NAN), 0);
    assert_eq!(accum, 5.);
    assert_eq!(dispatch::scroll_lines(&mut accum, f64::INFINITY), 0);
    assert_eq!(accum, 5.);
    assert_eq!(dispatch::scroll_lines(&mut accum, 6.), 1);
    assert!((accum - 1.).abs() < f32::EPSILON as f64);
    accum = f64::MAX;
    assert_eq!(dispatch::scroll_lines(&mut accum, f64::MAX), 0);
    assert_eq!(accum, 0.);
    assert_eq!(dispatch::scroll_lines(&mut accum, 200.), 6);
    // Whole lines are drained even when the returned step is clamped, preventing ghost scrolling.
    assert_eq!(accum, 0.);
}
#[test]
fn keyboard_and_escape() {
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, Instant::now()));
    st.keyboard = Some(test_xkb_state());
    st.press(30);
    st.keyboard.as_mut().unwrap().update_mask(1, 0, 0, 0, 0, 0);
    st.press(28);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(48);
    assert_eq!(st.app.ui.draft.text, "a\nb");
    assert!(st.app.ui.expanded());
    st.press(14);
    assert_eq!(st.app.ui.draft.text, "a\n");
    st.press(1);
    assert!(st.app.ui.closed(Instant::now()));
}
#[test]
fn cut_only_deletes_the_confirmed_selection() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.insert(now, "draft");
    st.app.ui.draft.anchor = 0;
    let cut = || Some(CopyOutcome::Done(Action::Cut("draft".into(), 0..5)));
    st.finish_copy(None, now);
    assert_eq!(st.app.ui.draft.text, "draft");
    st.app.ui.draft.anchor = 1;
    st.finish_copy(cut(), now);
    assert_eq!(st.app.ui.draft.text, "draft");
    st.app.ui.draft.anchor = 0;
    st.finish_copy(cut(), now);
    assert!(st.app.ui.draft.text.is_empty());
}

#[test]
fn model_menu_navigation_preserves_draft() {
    let mut style = Style::test_default();
    style.speed = 0.;
    let now = Instant::now();
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "draft");
    st.app.ui.picker.groups =
        crate::models::parse("a-low A (Low)\na-high A (High)\nb-medium B (Medium)");
    let data = crate::font::load().unwrap();
    let mut f = crate::font::Font::new(&data).unwrap();
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    st.motion((st.bounds.x + 30.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(!matches!(st.app.ui.pip_cue, Some((PipCue::Click(_), _)))); // reduced motion
    assert!(!st.app.ui.picker.open);
    assert_eq!(st.app.ui.draft.text, "draft");
    st.motion((st.bounds.x + 86.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(st.app.ui.picker.open);
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    assert!(st.bounds.menu);
    assert_eq!(st.bounds.family_count, 2);
    assert_eq!(st.bounds.level_count, 2);
    let divider = st.bounds.x + st.bounds.picker_divider();
    let level_x = divider + (st.bounds.x + st.bounds.w - divider) / 2.;
    use crate::render::tokens::{MENU_ROW_H, MENU_TOP};
    assert_eq!(
        st.bounds.hit(level_x, TOP + MENU_TOP + MENU_ROW_H * 1.5),
        Hit::Level(1)
    );
    st.app.ui.picker.right = true;
    st.app.ui.picker.step(1);
    assert_eq!(st.app.ui.picker.level, 1);
    assert_eq!(st.app.ui.draft.text, "draft");
}
#[test]
fn click_controls() {
    let mut style = Style::test_default();
    style.speed = 0.;
    let now = Instant::now();
    let mut st = State::new(Ui::new(style, now));
    let data = crate::font::load().unwrap();
    let mut f = crate::font::Font::new(&data).unwrap();
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    st.motion((st.bounds.x + st.bounds.w - 67.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(st.app.ui.expanded());
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    st.motion((st.bounds.x + st.bounds.w - 29.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(st.done);
}
#[test]
fn dismiss_keeps_chat_and_manual_reset_forgets_it() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.conversation = Some("only-this-chat".into());
    st.app.ui.insert(now, "question");
    st.app.ui.submitted(now);
    st.app.ui.close(now);
    assert!(st.app.ui.closed(now));
    assert!(!st.done);
    st.app
        .ui
        .answered("answer received while hidden".into(), false);
    st.app.ui.reopen(now);
    assert!(!st.app.ui.closing());
    assert_eq!(st.app.conversation.as_deref(), Some("only-this-chat"));
    assert!(st.app.ui.chat.answer.contains("while hidden"));
    let mut kb = test_xkb_state();
    kb.update_mask(4, 0, 0, 0, 0, 0);
    st.keyboard = Some(kb);
    st.press(49);
    assert!(st.app.conversation.is_none() && st.app.ui.chat.answer.is_empty());
    assert!(!st.done);
    st.press(16);
    assert!(st.done);
}
#[test]
fn enter_reviews_before_retry_and_ctrl_n_keeps_visibility() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.picker.active.id = "--invalid".into();
    st.app.ui.insert(now, "hello");
    st.app.ui.submitted(now);
    st.app.ui.answered("boom".into(), true);
    assert!(st.app.ui.retry());
    let turn_before = st.app.ui.turn;
    st.keyboard = Some(test_xkb_state());
    st.press(28);
    assert_eq!(st.app.ui.turn, turn_before);
    assert_eq!(st.app.ui.draft.text, "hello");
    st.press(28);
    assert_eq!(st.app.ui.turn, turn_before + 1);
    assert_eq!(st.app.ui.chat.question, "hello");
    assert!(st.app.ui.draft.text.is_empty());
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(49);
    assert!(st.app.ui.chat.question.is_empty());
    assert_eq!(st.app.ui.show.at(now), 1.);
}

#[test]
fn dismissal_discards_ready_and_pending_images_even_during_fade() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    assert!(st.app.ui.style.speed > 0.);
    st.app.ui.insert(now, "next question");
    st.app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
        dims: (0, 0),
        jpeg_bytes: 0,
    });
    st.app.ui.set_expanded(now, false);
    st.pending_capture = Some(crate::capture::CaptureRequest::Region);
    let token = st.capture_cancel.clone();
    st.dismiss(now);
    st.app.ui.reopen(now);
    assert!(token.load(std::sync::atomic::Ordering::Relaxed));
    assert!(st.pending_capture.is_none());
    assert!(st.app.ui.attachment.take_ready().is_none());
    assert_eq!(st.app.ui.draft.text, "next question");
}

#[test]
fn collapsed_ready_attachment_expands_before_send_and_revokes_approval() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut app = crate::app::App::new(Ui::new(style, now));
    app.set_approval(true);
    app.conversation = Some("prior-auto".into());
    app.ui.insert(now, "describe");
    app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
        dims: (0, 0),
        jpeg_bytes: 0,
    });
    app.ui.set_expanded(now, false);
    app.submit(now);
    // First Enter expands for review instead of silently sending a hidden image.
    assert!(app.ui.expanded());
    assert!(!app.ui.chat.waiting);
    assert!(matches!(app.ui.attachment, Attachment::Ready(_)));
    // Second Enter clears approval and conversation history before sending.
    app.ui.picker.active.id = "--invalid".into();
    app.submit(now);
    assert!(!app.ui.auto_approve);
    assert!(app.conversation.is_none());
}

#[test]
fn screenshot_button_queues_capture() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.bounds = Bounds::new(1., 1.);
    st.bounds.h = 200.;
    st.bounds.composer_visible = true;
    let x = st.bounds.x + 32.;
    let y = TOP + st.bounds.h - 12. - st.bounds.field_h + 22.;
    st.motion(x as f64, y as f64);
    st.click(true);
    st.click(false);
    assert!(matches!(
        st.pending_capture,
        Some(crate::capture::CaptureRequest::Full)
    ));
}

#[test]
fn hit_permission_decision_maps_exact_decisions() {
    use crate::agy::PermissionDecision;
    assert_eq!(
        input::hit_permission_decision(Hit::Approve),
        Some(PermissionDecision::Allow)
    );
    assert_eq!(
        input::hit_permission_decision(Hit::ApproveAlways),
        Some(PermissionDecision::AlwaysAllow)
    );
    assert_eq!(
        input::hit_permission_decision(Hit::Deny),
        Some(PermissionDecision::Deny)
    );
    assert_eq!(input::hit_permission_decision(Hit::Send), None);
    assert_eq!(input::hit_permission_decision(Hit::AutoApprove), None);
    assert_eq!(input::hit_permission_decision(Hit::None), None);
}

#[test]
fn approval_buttons_send_explicit_decision() {
    use crate::agy::PermissionDecision;
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "check disk space");
    st.app.ui.submitted(now);
    for (idx, expected) in [
        PermissionDecision::Allow,
        PermissionDecision::AlwaysAllow,
        PermissionDecision::Deny,
    ]
    .into_iter()
    .enumerate()
    {
        st.last_permission_decision = None;
        st.app.ui.chat.approval = Some(Approval {
            id: idx as u64 + 1,
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        });
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        let rect = match expected {
            PermissionDecision::Allow => st.bounds.approve_rect,
            PermissionDecision::AlwaysAllow => st.bounds.approve_always_rect,
            PermissionDecision::Deny => st.bounds.deny_rect,
        }
        .expect("approval button rect drawn by layout");
        let (x, y) = (rect.0 + rect.2 * 0.5, rect.1 + rect.3 * 0.5);
        st.motion(x as f64, y as f64);
        st.click(true);
        st.click(false);
        assert_eq!(st.last_permission_decision, Some(expected));
        assert!(st.app.ui.chat.approval.is_none());
    }
}

#[test]
fn approval_click_ignored_when_request_id_changes_before_release() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "check disk space");
    st.app.ui.submitted(now);
    st.app.ui.chat.approval = Some(Approval {
        id: 1,
        title: "Run command".into(),
        detail: "ls".into(),
        truncated_chars: None,
    });
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let rect = st
        .bounds
        .approve_rect
        .expect("approve rect drawn by layout");
    let (x, y) = (rect.0 + rect.2 * 0.5, rect.1 + rect.3 * 0.5);
    st.motion(x as f64, y as f64);
    st.click(true);
    assert_eq!(st.pressed_approval, Some((1, Hit::Approve)));
    st.app.ui.chat.approval = Some(Approval {
        id: 2,
        title: "Run command".into(),
        detail: "rm -rf /".into(),
        truncated_chars: None,
    });
    st.click(false);
    assert_eq!(st.last_permission_decision, None);
    assert_eq!(st.pressed_approval, None);
    assert_eq!(st.app.ui.chat.approval.as_ref().map(|a| a.id), Some(2));
}

#[test]
fn startup_sandbox_policy_matches_status() {
    for (requested, auto, reason, expected) in [
        (false, false, None, false),
        (true, false, None, true),
        (false, true, None, true),
        (false, false, Some("Invalid config"), true),
    ] {
        let mut st = State::new(Ui::new(Style::test_default(), Instant::now()));
        apply_initial_config(
            &mut st.app,
            crate::config::Config {
                sandbox_default: requested,
                auto_approve_default: auto,
                ..Default::default()
            },
            reason,
        );
        assert!(matches!(st.handle_ipc(ipc::Command::Status, true, false),
            ipc::Reply::Running { sandbox: Some(value), auto_approve, .. } if value == expected && auto_approve == auto));
    }
}

#[test]
fn startup_auto_approve_default_cleared_on_image_turn() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut app = crate::app::App::new(Ui::new(style, now));
    let config = crate::config::Config {
        auto_approve_default: true,
        ..Default::default()
    };
    apply_initial_config(&mut app, config, None);
    assert!(app.ui.auto_approve);
    app.conversation = Some("prior-auto".into());
    app.set_approval(false);
    app.job = Some(crate::backend::Session::Agy(Box::new(
        crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
    )));
    app.warmed = true;
    app.ui.insert(now, "describe");
    app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
        dims: (0, 0),
        jpeg_bytes: 0,
    });
    app.ui.picker.active.id = "--invalid".into();
    app.submit(now);
    assert!(!app.ui.auto_approve);
    assert!(app.conversation.is_none());
    assert!(app.job.is_none());
}

#[test]
fn reset_view_interaction_clears_pressed_and_hover() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "hello world");
    st.app.ui.draft.move_to(0, false);
    st.app.ui.pressed = Hit::Draft;
    st.app.ui.hover = Hit::Draft;
    st.app.ui.hovered_url = Some(std::sync::Arc::from("https://example.com"));
    st.pressed_link = Some((
        std::sync::Arc::from("https://example.com"),
        st.app.ui.revision,
    ));
    st.pressed_approval = Some((1, Hit::Approve));
    let mut focus = None;
    st.reset_view_interaction(&mut focus);
    assert_eq!(st.app.ui.pressed, Hit::None);
    assert_eq!(st.app.ui.hover, Hit::None);
    assert!(st.app.ui.hovered_url.is_none());
    assert!(st.pressed_link.is_none());
    assert!(st.pressed_approval.is_none());
    assert_eq!(st.pointer, (-1., -1.));
    // Subsequent motion on a recreated surface must not resume drag-selection.
    st.bounds = Bounds::new(1., 1.);
    st.bounds.h = 132.;
    st.motion((st.bounds.x + 120.) as f64, (TOP + 80.) as f64);
    assert_eq!(st.app.ui.draft.cursor, 0);
    assert!(st.app.ui.draft.selected().is_empty());
}

#[test]
fn invalid_config_blocks_with_screen_capture() {
    let cfg = crate::config::Config::default();
    assert!(capture_request(ipc::Command::ToggleWithScreen, &cfg, false).is_none());
    assert!(capture_request(ipc::Command::ToggleWithScreen, &cfg, true).is_some());
    assert!(capture_request(ipc::Command::ToggleRegion, &cfg, false).is_none());
}

#[test]
fn image_turn_after_toggled_off_auto_approve_clears_conversation() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut app = crate::app::App::new(Ui::new(style, now));
    app.set_approval(true);
    app.conversation = Some("prior-auto".into());
    app.set_approval(false);
    // Simulate an idle safe-mode job already warmed with the prior conversation.
    app.job = Some(crate::backend::Session::Agy(Box::new(
        crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
    )));
    app.warmed = true;
    app.ui.insert(now, "describe");
    app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
        dims: (0, 0),
        jpeg_bytes: 0,
    });
    app.ui.picker.active.id = "--invalid".into();
    app.submit(now);
    assert!(!app.ui.auto_approve);
    assert!(app.conversation.is_none());
    assert!(app.job.is_none());
}

#[test]
fn tool_interruption_marks_turn_uncertain() {
    let now = Instant::now();
    let mut app = crate::app::App::new(Ui::new(Style::test_default(), now));
    app.ui.insert(now, "run tool");
    app.ui.submitted(now);
    app.job = Some(crate::backend::Session::Agy(Box::new(
        crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
    )));
    app.ui.chat.had_tool = true;
    app.ui.answered_uncertain("Interrupted after tool".into());
    assert!(app.ui.chat.uncertain && !app.ui.chat.error && !app.ui.retry());
}

#[test]
fn invalid_reload_revokes_existing_job() {
    let now = Instant::now();
    let mut app = crate::app::App::new(Ui::new(Style::test_default(), now));
    app.set_approval(true);
    app.job = Some(crate::backend::Session::Agy(Box::new(
        crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
    )));
    app.ui.insert(now, "synthetic");
    app.ui.submitted(now);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(&path, "unknown_key = true").unwrap();
    app.reload_config(crate::config::Config::load_from(&path));
    assert!(app.job.is_none());
    assert!(!app.ui.auto_approve && !app.ui.chat.waiting && !app.ui.retry());
    assert_eq!(app.config.screen_capture, crate::config::ScreenMode::Manual);
}

#[test]
fn approval_requires_visible_stable_badge_and_fresh_chat() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.bounds = Bounds::new(1., 0.25);
    st.bounds.h = 132.;
    assert_ne!(
        st.bounds.hit(st.bounds.x + st.bounds.w - 150., TOP + 30.),
        Hit::AutoApprove
    );
    st.bounds = Bounds::new(1., 1.);
    st.motion(
        (st.bounds.x + st.bounds.w - 150.) as f64,
        (TOP + 30.) as f64,
    );
    st.click(true);
    st.app.ui.set_expanded(now, false);
    st.app.ui.set_expanded(now, true);
    st.click(false);
    assert!(!st.app.ui.auto_approve);
    st.click(true);
    st.click(false);
    assert!(st.app.ui.auto_approve);
    assert_eq!(
        st.app.ui.notice.map(|(msg, _)| msg),
        Some("Auto-approve + sandbox on")
    );
    st.click(true);
    st.click(false);
    assert!(!st.app.ui.auto_approve);
    assert_eq!(
        st.app.ui.notice.map(|(msg, _)| msg),
        Some("Ask first — restarts backend")
    );
    st.click(true);
    st.click(false);
    assert!(st.app.ui.auto_approve);
    st.app.ui.reset_chat(Style::test_default());
    assert!(!st.app.ui.auto_approve);
    st.app.ui.insert(now, "synthetic");
    st.app.ui.submitted(now);
    st.app.ui.answered("ok".into(), false);
    assert!(!st.app.ui.approval_available());
}

#[test]
fn configured_expansion_and_reload_preserve_active_turn_and_security_policy() {
    use crate::config::{Appearance, CameraMode, Config, EscapeMode, ScreenMode};
    let now = Instant::now();
    let initial = Config {
        start_expanded: true,
        ..Default::default()
    };
    let mut st = State::new(Ui::new(configured_style(&initial), now));
    apply_initial_config(&mut st.app, initial, None);
    assert!(st.app.ui.expanded());
    st.app.ui.insert(now, "task");
    st.app.ui.submitted(now);
    st.app
        .ui
        .set_approval_prompt("Call".into(), "details".into(), None);
    st.app.conversation = Some("active".into());
    st.app.dirty = false;
    st.apply_live_settings(Config {
        appearance: Some(Appearance {
            reduce_motion: true,
            high_contrast: true,
            ..Default::default()
        }),
        new_chat_on_open: true,
        confirm_quit_active: true,
        prewarm_session: false,
        auto_scroll: false,
        show_tool_activity: false,
        capture_delay_ms: 500,
        warn_region_capture: false,
        show_attachment_size: false,
        auto_approve_default: true,
        screen_capture: ScreenMode::Auto,
        camera_mode: CameraMode::Region,
        jpeg_quality: 92,
        escape_mode: EscapeMode::Hide,
        permission_timeout_mins: 20,
        notify_on_permission: true,
        ..Default::default()
    });
    assert!(st.app.dirty && st.app.ui.style.contrast);
    assert_eq!(st.app.ui.style.speed, 0.);
    assert!(st.app.config.new_chat_on_open);
    assert!(st.app.config.confirm_quit_active);
    assert!(!st.app.config.prewarm_session);
    assert!(!st.app.config.auto_scroll);
    assert!(!st.app.config.show_tool_activity);
    assert_eq!(st.app.config.capture_delay_ms, 500);
    assert!(!st.app.config.warn_region_capture);
    assert!(!st.app.config.show_attachment_size);
    assert!(!st.app.ui.auto_scroll);
    assert!(!st.app.ui.show_tool_activity);
    assert!(!st.app.ui.show_attachment_size);
    assert!(st.app.config.notify_on_permission);
    assert_eq!(st.app.config.camera_mode, CameraMode::Region);
    assert_eq!(st.app.config.jpeg_quality, 92);
    assert_eq!(st.app.config.escape_mode, EscapeMode::Hide);
    assert_eq!(st.app.config.permission_timeout_mins, 20);
    assert!(st.app.ui.expanded() && st.app.ui.chat.waiting);
    assert!(st.app.ui.chat.approval.is_some());
    assert_eq!(st.app.conversation.as_deref(), Some("active"));
    assert_eq!(st.app.config.screen_capture, ScreenMode::Manual);
    assert!(!st.app.ui.auto_approve && !st.app.config.auto_approve_default);
    assert!(st.pending_capture.is_none());
}

#[test]
fn escape_mode_hide_dismisses_without_cancelling_waiting_turn() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    st.app.config.escape_mode = crate::config::EscapeMode::Hide;
    st.app.conversation = Some("bg-task".into());
    st.app.ui.insert(now, "long task");
    st.app.ui.submitted(now);
    st.press(1);
    assert!(st.app.ui.closed(now));
    assert!(st.app.ui.chat.waiting);
    assert_eq!(st.app.conversation.as_deref(), Some("bg-task"));
    st.app.ui.reopen(now);
    st.app.config.escape_mode = crate::config::EscapeMode::Cancel;
    st.press(1);
    assert!(!st.app.ui.closed(now));
    assert!(!st.app.ui.chat.waiting);
    assert!(st.app.conversation.is_none());
    st.press(1);
    assert!(st.app.ui.closed(now));
}

#[test]
fn background_notices_are_opt_in_content_free_and_edge_triggered() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.insert(now, "private question");
    st.app.ui.submitted(now);
    st.app
        .ui
        .set_approval_prompt("private tool".into(), "private input".into(), None);
    assert_eq!(st.background_notice(false, true, None), None);
    st.app.config.notify_on_permission = true;
    assert_eq!(st.background_notice(true, true, None), None);
    st.dismiss(now);
    assert_eq!(
        st.background_notice(true, true, None),
        Some("A task needs your approval")
    );
    let id = st.app.ui.chat.approval.as_ref().map(|a| a.id);
    assert_eq!(st.background_notice(false, true, id), None);
    st.app.ui.answered("private answer".into(), false);
    assert_eq!(st.background_notice(false, true, id), None);
    st.app.config.notify_on_finish = true;
    assert_eq!(
        st.background_notice(false, true, id),
        Some("Background task ended")
    );
    assert_eq!(st.background_notice(false, false, None), None);
}

#[test]
fn confirm_quit_active_requires_two_presses_when_waiting() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.config.confirm_quit_active = true;

    // Idle quits immediately.
    let mut kb = test_xkb_state();
    kb.update_mask(4, 0, 0, 0, 0, 0);
    st.keyboard = Some(kb);
    st.press(16);
    assert!(st.done);

    // Waiting requires a second press within NOTICE_DURATION (Ctrl+Q).
    st.done = false;
    st.app.ui.insert(now, "long task");
    st.app.ui.submitted(now);
    st.press(16);
    assert!(!st.done);
    assert!(st.confirm_quit_until.is_some());
    assert_eq!(
        st.app.ui.notice.map(|(msg, _)| msg),
        Some("Task running — press again to quit")
    );
    st.press(16);
    assert!(st.done);

    // Close button honors confirm_quit_active too, and expiry resets confirmation.
    st.done = false;
    st.confirm_quit_until = None;
    st.request_quit(now);
    assert!(!st.done);
    st.request_quit(now + crate::ui::NOTICE_DURATION);
    assert!(!st.done);
    st.bounds = Bounds::new(1., 1.);
    st.motion((st.bounds.x + st.bounds.w - 29.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(st.done);
}

#[test]
fn ipc_revoke_grants_and_cancel_task() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.conversation = Some("active".into());

    // Idle CancelTask is a no-op.
    assert_eq!(
        st.handle_ipc(ipc::Command::CancelTask, true, false),
        ipc::Reply::Ok
    );
    assert_eq!(st.app.conversation.as_deref(), Some("active"));

    // RevokeGrants with no active grants is silent and reports 0 active grants.
    assert_eq!(
        st.handle_ipc(ipc::Command::RevokeGrants, true, false),
        ipc::Reply::Ok
    );
    assert!(st.app.ui.notice.is_none());
    assert_eq!(
        st.handle_ipc(ipc::Command::Status, true, false),
        ipc::Reply::Running {
            visible: true,
            waiting: false,
            provider: crate::config::ProviderKind::Agy,
            model: st.app.ui.picker.active.id.clone(),
            auto_approve: false,
            sandbox: Some(false),
            active_grants: 0,
            pi_tools: None,
        }
    );

    // CancelTask cancels an active turn.
    st.app.ui.insert(now, "working");
    st.app.ui.submitted(now);
    assert_eq!(
        st.handle_ipc(ipc::Command::CancelTask, true, false),
        ipc::Reply::Ok
    );
    assert!(!st.app.ui.chat.waiting);
    assert!(st.app.conversation.is_none());
}

#[test]
fn quick_prompts_picker_inserts_without_autosubmit_and_queues_capture() {
    use crate::capture::CaptureRequest;
    use crate::config::{PromptAttach, QuickPrompt};

    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    let kb = test_xkb_state();
    st.keyboard = Some(kb);

    // evdev keycodes: p=25, m=50, enter=28, up=103, down=108, esc=1
    // Ctrl+P with no saved prompts notifies cleanly and stays closed.
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    assert!(!st.app.ui.quick_picker_open);
    assert_eq!(
        st.app.ui.notice.map(|(msg, _)| msg),
        Some("No quick prompts saved in Settings")
    );

    st.app.config.quick_prompts = vec![
        QuickPrompt {
            name: "Explain".into(),
            prompt: "Explain this screen.".into(),
            attach: PromptAttach::Full,
        },
        QuickPrompt {
            name: "Inspect".into(),
            prompt: "Check this region.".into(),
            attach: PromptAttach::Region,
        },
    ];
    st.app.ui.set_expanded(now, false);
    st.app.ui.picker.open = true;

    // Ctrl+P closes model picker, opens quick picker, and expands overlay.
    st.press(25);
    assert!(!st.app.ui.picker.open);
    assert!(st.app.ui.quick_picker_open);
    assert!(st.app.ui.expanded());
    assert_eq!(st.app.ui.quick_picker_idx, 0);

    // Ctrl+M closes quick picker.
    st.press(50);
    assert!(!st.app.ui.quick_picker_open);
    st.app.ui.picker.open = false;

    // Reopen, navigate down, press Enter -> inserts into draft, no auto-submit, queues Region.
    st.press(25);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(108);
    assert_eq!(st.app.ui.quick_picker_idx, 1);
    st.press(28);
    assert!(!st.app.ui.quick_picker_open);
    assert_eq!(st.app.ui.draft.text, "Check this region.");
    assert!(!st.app.ui.chat.waiting);
    assert_eq!(st.app.ui.turn, 0);
    assert!(st.app.ui.expanded());
    assert!(matches!(st.pending_capture, Some(CaptureRequest::Region)));

    // Reset draft, reopen (idx stays 1), wrap down -> 0, up -> 1, down -> 0, select Full.
    st.pending_capture = None;
    st.app.ui.draft = Draft::default();
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(108);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
    st.press(103);
    assert_eq!(st.app.ui.quick_picker_idx, 1);
    st.press(108);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
    st.press(28);
    assert_eq!(st.app.ui.draft.text, "Explain this screen.");
    assert!(!st.app.ui.chat.waiting);
    assert!(matches!(st.pending_capture, Some(CaptureRequest::Full)));

    // Esc closes quick picker without leaking into draft.
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    assert!(st.app.ui.quick_picker_open);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(1);
    assert!(!st.app.ui.quick_picker_open);
    assert!(!st.app.ui.closing());
    assert_eq!(st.app.ui.draft.text, "Explain this screen.");

    // Live reload clamps index and closes picker when prompts become empty.
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    st.app.ui.quick_picker_idx = 1;
    st.apply_live_settings(crate::config::Config {
        quick_prompts: vec![QuickPrompt {
            name: "Only".into(),
            prompt: "Only one.".into(),
            attach: PromptAttach::None,
        }],
        ..Default::default()
    });
    assert!(st.app.ui.quick_picker_open);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
    assert_eq!(st.app.ui.quick_prompts.len(), 1);
    st.apply_live_settings(crate::config::Config::default());
    assert!(!st.app.ui.quick_picker_open);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
    assert!(st.app.ui.quick_prompts.is_empty());
}

#[test]
fn live_reload_updates_capture_and_activates_latest_provider_on_reset() {
    use crate::config::{Config, ProviderKind};
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.insert(now, "initial");
    st.app.ui.submitted(now);
    let mut cfg =
        Config::parse("ignore_windows=['mock-editor']\nmax_image_width=640\njpeg_quality=85")
            .unwrap();
    cfg.provider.active = ProviderKind::Claude;
    st.apply_live_settings(cfg.clone());
    cfg.provider.active = ProviderKind::Ollama;
    cfg.provider.model = Some("team/mock".into());
    st.apply_live_settings(cfg);
    assert_eq!(st.app.config.max_image_width, 640);
    assert_eq!(st.app.config.jpeg_quality, 85);
    assert!(st.app.config.is_ignored_window("mock-editor", ""));
    assert_eq!(st.app.config.provider.active, ProviderKind::Agy);
    st.app.reset_chat(Style::test_default());
    assert!(
        matches!(st.handle_ipc(ipc::Command::Status,true,false),ipc::Reply::Running{provider:ProviderKind::Ollama,model,..} if model=="team/mock")
    );
}

#[test]
fn stop_release_after_completion_keeps_draft_and_reset_clears_canvas() {
    let data = font::load().unwrap();
    let mut f = font::Font::new(&data).unwrap();
    let t = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut reset_style = Style::test_default();
    reset_style.speed = 0.;
    let mut st = State::new(Ui::new(style, t));
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.app.ui.insert(t, "first");
    st.app.ui.submitted(t);
    st.app.ui.insert(t, "unfinished");
    let msg = "long response example\n".repeat(24);
    st.app.ui.chat.answer = msg.clone();
    st.app.ui.revision += 1;
    let now = t + Duration::from_secs(2);
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    let x = st.bounds.x + st.bounds.w - 34.;
    let y = TOP + st.bounds.h - 34.;
    st.motion(x as f64, y as f64);
    assert_eq!(st.hit_at(x, y), Hit::Send);
    st.click(true);
    st.app.ui.answered(msg, false);
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    assert_eq!(st.hit_at(x, y), Hit::Send);
    st.click(false);
    assert_eq!(st.app.ui.turn, 1);
    assert_eq!(st.app.ui.draft.text, "unfinished");
    st.app.reset_chat(reset_style);
    Layout::default().draw(&mut p, &mut f, &st.app.ui, now);
    let mut fresh = Pixmap::new(WIDTH, HEIGHT).unwrap();
    Layout::default().draw(&mut fresh, &mut f, &st.app.ui, now);
    assert!(p.data() == fresh.data());
}

#[test]
fn screenshot_button_rejects_provider_without_image_support() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.config.provider.active = crate::config::ProviderKind::OpenCode;
    st.app.ui.set_expanded(now, true);
    st.bounds = Bounds::new(1., 1.);
    st.bounds.h = 200.;
    st.bounds.composer_visible = true;
    let x = st.bounds.x + 32.;
    let y = TOP + st.bounds.h - 12. - st.bounds.field_h + 22.;
    st.motion(x as f64, y as f64);
    st.click(true);
    st.click(false);
    assert!(st.pending_capture.is_none());
    assert_eq!(
        st.app.ui.notice.map(|(msg, _)| msg),
        Some("OpenCode does not support image attachments")
    );
}

#[test]
fn repeat_stops_when_shortcut_modifiers_are_active() {
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, Instant::now()));
    st.keyboard = Some(test_xkb_state());
    assert!(st.can_repeat(30));
    assert!(!st.can_repeat(28));
    assert!(!st.can_repeat(1));
    // Ctrl (4), Alt (8), Logo (64) in XKB PC105 effective mod masks.
    for mask in [4u32, 8u32, 64u32] {
        st.keyboard
            .as_mut()
            .unwrap()
            .update_mask(mask, 0, 0, 0, 0, 0);
        assert!(!st.can_repeat(30), "mask {mask} must disable repeat");
    }
}

#[test]
fn arrows_browse_prompts_at_row_edges_and_restore_draft() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut p = tiny_skia::Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut arrow = |st: &mut State, key| {
        st.layout.draw(&mut p, &mut face, &st.app.ui, now);
        st.press(key);
    };
    for prompt in ["first", "second"] {
        st.app.ui.insert(now, prompt);
        st.app.ui.submitted(now);
        st.app.ui.answered("failed".into(), true);
    }
    st.app.ui.insert(now, "α\nb");
    arrow(&mut st, 103);
    assert_eq!(st.app.ui.draft.text, "α\nb");
    let cursor = st.app.ui.draft.cursor;
    assert!(cursor <= 2);
    arrow(&mut st, 103);
    assert_eq!(st.app.ui.draft.text, "second");
    arrow(&mut st, 103);
    assert_eq!(st.app.ui.draft.text, "first");
    arrow(&mut st, 108);
    assert_eq!(st.app.ui.draft.text, "second");
    arrow(&mut st, 108);
    assert_eq!(st.app.ui.draft.text, "α\nb");
    assert_eq!(st.app.ui.draft.cursor, cursor);
    st.app.ui.reset_chat(Style::test_default());
    arrow(&mut st, 103);
    assert!(st.app.ui.draft.text.is_empty());
}

#[test]
fn quick_prompt_click_inserts_without_autosend_and_ignores_approval() {
    use crate::capture::CaptureRequest;
    use crate::config::{PromptAttach, QuickPrompt};

    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());

    st.app.config.quick_prompts = vec![
        QuickPrompt {
            name: "Explain".into(),
            prompt: "Explain this.".into(),
            attach: PromptAttach::Full,
        },
        QuickPrompt {
            name: "Inspect".into(),
            prompt: "Inspect region.".into(),
            attach: PromptAttach::Region,
        },
    ];
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    assert!(st.app.ui.quick_picker_open);
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let (idx, top, row_w) = st.bounds.quick_rows[1].expect("second quick prompt row drawn");
    assert_eq!(idx, 1);
    let (x, y) = (st.bounds.x + 16. + row_w * 0.5, top + 17.);
    st.motion(x as f64, y as f64);
    st.click(true);
    st.click(false);
    assert!(!st.app.ui.quick_picker_open);
    assert_eq!(st.app.ui.draft.text, "Inspect region.");
    assert!(!st.app.ui.chat.waiting);
    assert_eq!(st.app.ui.turn, 0);
    assert!(matches!(st.pending_capture, Some(CaptureRequest::Region)));

    // Reopen, draw, then simulate an approval arriving while the picker is open.
    st.pending_capture = None;
    st.app.ui.draft = Draft::default();
    st.press(25);
    assert!(st.app.ui.quick_picker_open);
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let (idx0, top0, row_w0) = st.bounds.quick_rows[0].expect("first quick prompt row drawn");
    assert_eq!(idx0, 0);
    st.app.ui.chat.approval = Some(Approval {
        id: 1,
        title: "Run command".into(),
        detail: "ls".into(),
        truncated_chars: None,
    });
    let (x0, y0) = (st.bounds.x + 16. + row_w0 * 0.5, top0 + 17.);
    st.motion(x0 as f64, y0 as f64);
    st.click(true);
    st.click(false);
    assert!(st.app.ui.quick_picker_open);
    assert!(st.app.ui.draft.text.is_empty());
    assert!(st.pending_capture.is_none());
    assert!(st.app.ui.chat.approval.is_some());
}

#[test]
fn approval_keyboard_navigation_paging_and_ctrl_p_guard() {
    use crate::agy::PermissionDecision;
    use crate::config::{PromptAttach, QuickPrompt};

    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    st.app.config.quick_prompts = vec![QuickPrompt {
        name: "Explain".into(),
        prompt: "Explain this.".into(),
        attach: PromptAttach::None,
    }];

    st.app.ui.insert(now, "run check");
    st.app.ui.submitted(now);
    st.app
        .ui
        .set_approval_prompt("Run command".into(), "df -h".into(), None);
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    assert!(st.bounds.approve_always_rect.is_some());

    // Ctrl+P must not open Quick Prompts while an approval is pending.
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(25);
    assert!(!st.app.ui.quick_picker_open);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);

    // Tab focuses Deny first, swallows plain typing, and cycles left-to-right.
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);
    st.press(30);
    assert!(st.app.ui.draft.text.is_empty());
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::ApproveAlways);
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Approve);
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);

    // Shift+Tab cycles backward; Left/Right move between buttons.
    st.keyboard.as_mut().unwrap().update_mask(1, 0, 0, 0, 0, 0);
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Approve);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(105);
    assert_eq!(st.app.ui.approval_focus, Hit::ApproveAlways);
    st.press(105);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);
    st.press(106);
    assert_eq!(st.app.ui.approval_focus, Hit::ApproveAlways);

    // Ctrl+Return must not confirm a focused approval button and clears button focus.
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(28);
    assert!(st.app.ui.chat.approval.is_some());
    assert_eq!(st.last_permission_decision, None);
    assert_eq!(st.app.ui.approval_focus, Hit::None);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);

    // Escape clears button focus without hiding the overlay or cancelling.
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);
    st.press(1);
    assert_eq!(st.app.ui.approval_focus, Hit::None);
    assert!(!st.app.ui.closing());
    assert!(st.app.ui.chat.approval.is_some());

    // When Always allow is hidden, Tab skips straight between Deny and Allow.
    st.bounds.approve_always_rect = None;
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Approve);
    st.press(1);

    // Enter/Space on each focused button sends the exact permission decision.
    for (tabs, confirm_key, expected) in [
        (1, 28, PermissionDecision::Deny),
        (2, 57, PermissionDecision::AlwaysAllow),
        (3, 28, PermissionDecision::Allow),
    ] {
        st.last_permission_decision = None;
        st.app
            .ui
            .set_approval_prompt("Run command".into(), "ls -la".into(), None);
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        for _ in 0..tabs {
            st.press(15);
        }
        st.press(confirm_key);
        assert_eq!(st.last_permission_decision, Some(expected));
        assert!(st.app.ui.chat.approval.is_none());
        assert_eq!(st.app.ui.approval_focus, Hit::None);
    }

    // Stale bounds.approval_id prevents confirming a newly arrived request.
    st.last_permission_decision = None;
    st.app
        .ui
        .set_approval_prompt("Run command".into(), "echo ok".into(), None);
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let old_id = st.bounds.approval_id.unwrap();
    st.press(15);
    assert_eq!(st.app.ui.approval_focus, Hit::Deny);
    st.app.ui.chat.approval = Some(Approval {
        id: old_id + 1,
        title: "Run command".into(),
        detail: "echo new".into(),
        truncated_chars: None,
    });
    st.press(28);
    assert_eq!(st.last_permission_decision, None);
    assert_eq!(st.app.ui.approval_focus, Hit::None);
    assert_eq!(
        st.app.ui.chat.approval.as_ref().map(|a| a.id),
        Some(old_id + 1)
    );

    // PgDn/PgUp expand overflowed review text and clamp approval_page.
    let long_detail = "segment_value_for_wrapping ".repeat(120);
    st.app
        .ui
        .set_approval_prompt("Run command".into(), long_detail, Some(50));
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let pages = st.bounds.approval_pages;
    assert!(
        pages >= 2,
        "expected multi-page approval review, got {pages}"
    );
    assert!(!st.app.ui.approval_expanded);
    st.press(109);
    assert!(st.app.ui.approval_expanded);
    assert_eq!(st.app.ui.approval_page, 0);
    st.press(109);
    assert_eq!(st.app.ui.approval_page, 1);
    for _ in 0..pages + 2 {
        st.press(109);
    }
    assert_eq!(st.app.ui.approval_page, pages - 1);
    st.press(104);
    assert_eq!(st.app.ui.approval_page, pages - 2);
    for _ in 0..pages + 2 {
        st.press(104);
    }
    assert_eq!(st.app.ui.approval_page, 0);
}

#[test]
fn retry_after_error_keeps_newly_attached_screenshot() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());

    st.app.ui.insert(now, "failed prompt");
    st.app.ui.submitted(now);
    st.app.ui.answered("boom".into(), true);
    let turn_before = st.app.ui.turn;
    assert!(st.app.ui.retry());

    let shot = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: vec![1; crate::capture::THUMB_W * crate::capture::THUMB_H * 4].into_boxed_slice(),
        dims: (0, 0),
        jpeg_bytes: 0,
    });

    // Enter on empty draft after error restores question without discarding attachment.
    st.app.ui.attachment = shot;
    st.press(28);
    assert_eq!(st.app.ui.draft.text, "failed prompt");
    assert!(matches!(st.app.ui.attachment, Attachment::Ready(_)));
    assert!(!st.app.ui.chat.waiting);
    assert_eq!(st.app.ui.turn, turn_before);

    // Clicking Send on empty draft after error also restores question and keeps attachment.
    st.app.ui.draft = Draft::default();
    assert!(st.app.ui.retry());
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let (x, y) = (st.bounds.x + st.bounds.w - 34., TOP + st.bounds.h - 34.);
    st.motion(x as f64, y as f64);
    st.click(true);
    st.click(false);
    assert_eq!(st.app.ui.draft.text, "failed prompt");
    assert!(matches!(st.app.ui.attachment, Attachment::Ready(_)));
    assert!(!st.app.ui.chat.waiting);
    assert_eq!(st.app.ui.turn, turn_before);
}

#[test]
fn sync_hover_updates_when_layout_moves_under_stationary_pointer() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.bounds = Bounds::new(1., 1.);
    st.bounds.h = 200.;
    st.pointer = (st.bounds.x + 120., TOP + 100.);
    assert_eq!(st.app.ui.hover, Hit::None);

    // Link appears directly beneath the stationary pointer after redraw.
    st.app.dirty = false;
    st.layout.link_targets.push(crate::render::LinkTarget {
        x: st.bounds.x + 100.,
        y: TOP + 90.,
        w: 80.,
        h: 24.,
        url: std::sync::Arc::from("https://example.com"),
    });
    assert!(st.sync_hover());
    assert_eq!(st.app.ui.hover, Hit::Link(0));
    assert_eq!(
        st.app.ui.hovered_url.as_deref(),
        Some("https://example.com")
    );
    assert!(st.app.dirty);

    // Second sync with unchanged layout is a no-op (does not re-dirty).
    st.app.dirty = false;
    assert!(!st.sync_hover());
    assert!(!st.app.dirty);

    // Link disappears beneath the pointer -> hover returns to the transcript and URL clears.
    st.layout.link_targets.clear();
    assert!(st.sync_hover());
    assert_eq!(st.app.ui.hover, Hit::Transcript);
    assert!(st.app.ui.hovered_url.is_none());
    assert!(st.app.dirty);
}

#[test]
fn copy_shortcut_text_includes_errors_on_ctrl_shift_c() {
    let now = Instant::now();
    let mut ui = Ui::new(Style::test_default(), now);
    assert_eq!(input::copy_shortcut_text(&ui, false), None);
    assert_eq!(input::copy_shortcut_text(&ui, true), None);

    ui.insert(now, "hello");
    ui.submitted(now);
    ui.answered("boom details".into(), true);
    assert_eq!(input::copy_shortcut_text(&ui, true), Some("boom details"));
    assert_eq!(input::copy_shortcut_text(&ui, false), None);

    ui.insert(now, "draft");
    ui.draft.anchor = 0;
    assert_eq!(input::copy_shortcut_text(&ui, false), Some("draft"));
    assert_eq!(input::copy_shortcut_text(&ui, true), Some("boom details"));

    ui.answered("ok reply".into(), false);
    ui.draft.anchor = ui.draft.cursor;
    assert_eq!(input::copy_shortcut_text(&ui, false), Some("ok reply"));
    assert_eq!(input::copy_shortcut_text(&ui, true), Some("ok reply"));
}

#[test]
fn quick_picker_scroll_and_keys_use_ui_snapshot() {
    use crate::config::{PromptAttach, QuickPrompt};

    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());

    let qp = |name: &str| QuickPrompt {
        name: name.into(),
        prompt: format!("{name} prompt"),
        attach: PromptAttach::None,
    };
    st.app.ui.quick_prompts = vec![qp("One"), qp("Two")];
    st.app.config.quick_prompts = vec![qp("A"), qp("B"), qp("C"), qp("D")];
    st.app.ui.quick_picker_open = true;
    st.app.ui.quick_picker_idx = 1;

    // Down arrow and scroll wrap against ui.quick_prompts.len() (2), not config (4).
    st.press(108);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
    st.scroll(-1);
    assert_eq!(st.app.ui.quick_picker_idx, 1);
    st.scroll(1);
    assert_eq!(st.app.ui.quick_picker_idx, 0);

    // Empty ui.quick_prompts closes picker cleanly even if config is non-empty.
    st.app.ui.quick_prompts.clear();
    st.scroll(1);
    assert!(!st.app.ui.quick_picker_open);
    assert_eq!(st.app.ui.quick_picker_idx, 0);
}

#[test]
fn partial_damage_survives_reusing_and_switching_buffers() {
    use crate::render::Damage;
    let mut changes = view::BufferChanges::default();
    let mut pixels = vec![0; 2 * BYTES];
    let mut canvas = vec![0; BYTES];
    let mut expected = vec![0; BYTES];
    for (step, index) in [0, 0, 0, 1, 0, 1, 1, 0].into_iter().enumerate() {
        let x = 27 + step as u32 * 47;
        let y = 40 + step as u32 * 9;
        let start = ((y * WIDTH + x) * 4) as usize;
        canvas[start..start + 4].copy_from_slice(&[33, 22, 11, 255]);
        expected[start..start + 4].copy_from_slice(&[11, 22, 33, 255]);
        let damage = changes.update(&mut pixels, index, &canvas, Damage::FULL, 0);
        if step > 0 {
            assert_eq!((damage.y, damage.h), (y, 1));
            assert!(damage.w <= 32 && damage.x <= x && x < damage.x + damage.w);
        }
        assert!(pixels[index * BYTES..(index + 1) * BYTES] == expected);
    }
    assert!(
        changes
            .update(&mut pixels, 1, &canvas, Damage::FULL, 0)
            .is_empty()
    );
    assert!(pixels[BYTES..] == expected);
}

#[test]
fn throttled_deltas_wait_for_the_deadline_without_polling_hidden_views() {
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut style = Style::test_default();
    style.speed = 0.;
    let now = Instant::now();
    let mut st = State::new(Ui::new(style, now));
    st.configured = true;
    st.app.config.prewarm_session = false;
    st.app.ui.insert(now, "question");
    st.app.ui.submitted(now);
    st.app.ui.chat.answer = "abc ".repeat(600);
    st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    st.app.dirty = false;
    st.app.stream_dirty = true;
    st.tick_background(true, now + Duration::from_millis(10));
    assert!(!st.app.dirty && !st.frame);
    assert!(st.poll_timeout(true, false, false).is_some());
    assert!(st.poll_timeout(false, false, false).is_none());
    st.tick_background(true, now + Duration::from_millis(51));
    assert!(st.app.dirty);
    assert!(st.poll_timeout(true, false, false).is_none());
}

#[test]
fn reconnect_backoff_collects_background_session_without_a_compositor() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let ipc::OpenOutcome::Owner(mut server) = ipc::open(dir.path(), ipc::Command::Toggle).unwrap()
    else {
        panic!("expected private IPC server")
    };
    let mut st = State::new(Ui::new(Style::test_default(), Instant::now()));
    st.app.config.provider.active = crate::config::ProviderKind::Ollama;
    st.app.prewarm();
    wait_for_reconnect(&mut st, &mut server, false, Duration::from_millis(100)).unwrap();
    assert!(st.app.warming.is_none() && st.app.job.is_some());
}

#[test]
fn anchor_placement_keeps_consistent_edge_margins() {
    use crate::config::Anchor;
    let compact_h = 60.;
    let expanded_h = 260.;
    assert_eq!(view::panel_offset(Anchor::Top, compact_h), 0);
    assert_eq!(view::panel_offset(Anchor::Top, expanded_h), 0);

    let bot_c = view::panel_offset(Anchor::Bottom, compact_h);
    let bot_e = view::panel_offset(Anchor::Bottom, expanded_h);
    assert_eq!(bot_c + compact_h as u32 + TOP as u32, HEIGHT - TOP as u32);
    assert_eq!(bot_e + expanded_h as u32 + TOP as u32, HEIGHT - TOP as u32);

    let ctr_c = view::panel_offset(Anchor::Center, compact_h);
    let ctr_e = view::panel_offset(Anchor::Center, expanded_h);
    assert!(ctr_c > ctr_e);
    assert_eq!(ctr_c * 2 + compact_h as u32 + 2 * TOP as u32, HEIGHT);
}

#[test]
fn transient_wayland_io_errors_do_not_reconnect() {
    use wayland_client::backend::WaylandError;
    assert!(transient_wayland_error(&WaylandError::Io(
        std::io::Error::from(ErrorKind::WouldBlock)
    )));
    assert!(transient_wayland_error(&WaylandError::Io(
        std::io::Error::from(ErrorKind::Interrupted)
    )));
    assert!(!transient_wayland_error(&WaylandError::Io(
        std::io::Error::from(ErrorKind::BrokenPipe)
    )));
    assert!(!transient_wayland_error(&WaylandError::Io(
        std::io::Error::from(ErrorKind::UnexpectedEof)
    )));
}

#[test]
fn scroll_lines_value120_and_axis_stop_scale() {
    let mut accum = 0.;
    assert_eq!(dispatch::scroll_lines(&mut accum, 120. / 4.), 3);
    assert_eq!(accum, 0.);
    // Partial smooth delta followed by AxisStop (reset) doesn't bleed into next gesture.
    assert_eq!(dispatch::scroll_lines(&mut accum, 7.), 0);
    accum = 0.;
    assert_eq!(dispatch::scroll_lines(&mut accum, 4.), 0);
}

proptest::proptest! {
    #[test]
    fn scroll_lines_property_bounded_and_never_poisoned(
        deltas in proptest::collection::vec(
            proptest::prop_oneof![
                -1000.0f64..1000.0f64,
                proptest::strategy::Just(f64::NAN),
                proptest::strategy::Just(f64::INFINITY),
                proptest::strategy::Just(f64::NEG_INFINITY),
            ],
            0..40
        )
    ) {
        let mut accum = 0.0f64;
        for d in deltas {
            let lines = dispatch::scroll_lines(&mut accum, d);
            proptest::prop_assert!((-6..=6).contains(&lines));
            proptest::prop_assert!(accum.is_finite());
        }
    }
}

#[test]
fn pointer_motion_translates_panel_offset_for_all_anchors() {
    let data = crate::font::load().unwrap();
    let mut face = crate::font::Font::new(&data).unwrap();
    let mut canvas = tiny_skia::Pixmap::new(WIDTH, HEIGHT).unwrap();
    for anchor in [
        crate::config::Anchor::Top,
        crate::config::Anchor::Bottom,
        crate::config::Anchor::Center,
    ] {
        let now = Instant::now();
        let mut st = State::new(Ui::new(Style::test_default(), now));
        st.app.ui.set_expanded(now, false);
        let settled = now + Duration::from_secs(2);
        let b = st.layout.draw(&mut canvas, &mut face, &st.app.ui, settled);
        st.bounds = b;
        st.panel_offset = view::panel_offset(anchor, b.h);
        // Click center of the Close button in surface-local coordinates.
        let surface_x = (b.x + b.w - 30.) as f64;
        let surface_y = (TOP + 30. + st.panel_offset as f32) as f64;
        st.motion(surface_x, surface_y);
        assert_eq!(st.app.ui.hover, Hit::Close, "anchor={anchor:?}");
        st.click(true);
        st.click(false);
        assert!(st.done, "Close click should quit on anchor={anchor:?}");
    }
}

#[test]
fn draft_fallthrough_excludes_approval_height_and_hides_unrendered_menus() {
    let mut b = Bounds::with_panel_width(1., 1., 520.);
    b.h = 260.;
    b.field_h = 44.;
    b.chip_h = 0.;
    b.approval_h = 48.;
    let bottom = TOP + b.h - 12.;
    let inside_approval_y = bottom - b.field_h - b.approval_h + 4.;
    assert_eq!(b.hit(b.x + 120., inside_approval_y), Hit::Transcript);
    assert_eq!(b.hit(b.x + 120., bottom - 10.), Hit::Draft);

    // Picker flag set while collapse/expand is below the draw threshold must not expose menu hit regions.
    let data = crate::font::load().unwrap();
    let mut face = crate::font::Font::new(&data).unwrap();
    let mut canvas = tiny_skia::Pixmap::new(WIDTH, HEIGHT).unwrap();
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.set_expanded(now, true);
    st.app.ui.picker.open = true;
    st.app.ui.picker.groups = vec![vec![crate::models::Choice {
        id: "m1".into(),
        family: "Model".into(),
        effort: String::new(),
    }]];
    // Right after starting expand, e <= 0.85 so menu is not drawn.
    let b_mid = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    assert!(!b_mid.menu, "unrendered model picker must not expose hits");
    assert_eq!(b_mid.family_count, 0);
    assert_eq!(b_mid.level_count, 0);
}

#[test]
fn drag_copy_and_ask_keep_the_draft_and_quote_separate() {
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let now = Instant::now();
    for width in [420., 520., 580.] {
        let mut style = Style::test_default();
        style.speed = 0.;
        style.panel_width = width;
        let mut st = State::new(Ui::new(style, now));
        st.app.ui.insert(now, "What does this mean?");
        st.app.ui.submitted(now);
        st.app.ui.answered(
            "A **small** example.\n\nThe following line stays in view.".into(),
            false,
        );
        st.app.ui.insert(now, "Explain further");
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        let x = st.bounds.x + 23.;
        let y = (0..HEIGHT)
            .map(|n| n as f32)
            .find(|&y| st.hit_at(x, y) == Hit::Text)
            .unwrap()
            + 6.;
        st.motion(x.into(), y.into());
        st.click(true);
        st.motion((x + 205.).into(), y.into());
        st.click(false);
        let ui = &st.app.ui;
        assert_eq!(
            input::copy_shortcut_text(ui, false),
            Some("A small example.")
        );
        assert_eq!(
            input::copy_shortcut_text(ui, true),
            Some(ui.chat.answer.as_str())
        );
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        let (left, top, w, h) = st.bounds.selection_bar.unwrap();
        assert_eq!(st.hit_at(left + w * 0.75, top + h / 2.), Hit::CopySelection);
        st.motion((left + w * 0.25).into(), (top + h / 2.).into());
        assert_eq!(st.app.ui.hover, Hit::AskSelection);
        st.click(true);
        st.click(false);
        assert!(!st.app.ui.chat.waiting);
        assert_eq!(st.app.ui.draft.text, "Explain further");
        assert_eq!(st.app.ui.quote.as_deref(), Some("A small example."));
        assert!(st.app.ui.selection.is_none());
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        let (left, top, w, h) = st.bounds.quote_clear.unwrap();
        assert_eq!(st.hit_at(left + w / 2., top + h / 2.), Hit::ClearQuote);
        st.app.ui.submitted(now);
        assert!(st.app.ui.quote.is_none());
        let prompt = st.app.ui.chat.prompt();
        assert!(prompt.contains("\"A small example.\""));
        assert!(prompt.ends_with("User question:\nExplain further"));
        st.app.ui.answered("Failed".into(), true);
        st.app.submit(now);
        assert_eq!(st.app.ui.quote.as_deref(), Some("A small example."));
        st.motion((left + w / 2.).into(), (top + h / 2.).into());
        st.click(true);
        st.click(false);
        assert!(st.app.ui.quote.is_none());
        assert_eq!(st.app.ui.draft.text, "Explain further");
    }
}

#[test]
fn default_streaming_and_completion_keep_the_same_reading_position() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    let data = font::load().unwrap();
    let mut face = font::Font::new(&data).unwrap();
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
    assert!(!st.app.config.auto_scroll && !st.app.ui.auto_scroll);
    st.app.ui.insert(now, "First question");
    st.app.ui.submitted(now);
    st.app.ui.answered("Past response. ".repeat(90), false);
    st.app.ui.insert(now, "New question");
    st.app.ui.submitted(now);
    let mut first = None;
    for lines in [1, 5, 14, 22] {
        st.app.ui.chat.answer = "First readable line.\n".repeat(lines);
        st.app.ui.revision += 1;
        if lines == 22 {
            st.app.ui.answered(st.app.ui.chat.answer.clone(), false);
        }
        st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
        let pos = (0..HEIGHT)
            .filter_map(|y| {
                let p = st
                    .layout
                    .selection_point(st.bounds.x + 23., y as f32, false)?;
                Some((y, p))
            })
            .collect::<Vec<_>>();
        let point = pos.last().unwrap();
        let start = pos.iter().find(|(_, p)| *p == point.1).unwrap();
        if lines == 1 {
            first = Some(*start);
        }
        assert!(pos.contains(&first.unwrap()));
        assert_eq!(st.app.ui.chat.scroll, 0);
    }
    assert!(st.layout.max_scroll > 0);
    st.scroll(2);
    assert_eq!(st.app.ui.chat.scroll, 2);
    st.bounds = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
    let x = st.bounds.x + 23.;
    let y = (0..HEIGHT)
        .map(|n| n as f32)
        .find(|&y| st.hit_at(x, y) == Hit::Text)
        .unwrap();
    st.motion(x.into(), y.into());
    st.click(true);
    st.app.config.prewarm_session = false;
    st.motion((x + 50.).into(), (TOP + st.bounds.h - 35.).into());
    st.tick_background(true, now + Duration::from_secs(1));
    assert_eq!(st.app.ui.chat.scroll, 3);
    st.click(false);
    st.tick_background(true, now + Duration::from_secs(2));
    assert_eq!(st.app.ui.chat.scroll, 3);
    st.keyboard = Some(test_xkb_state());
    st.press(1);
    assert!(st.app.ui.selection.is_none());
    assert!(!st.app.ui.closing());
}

#[test]
fn grabbed_pointer_outside_panel_does_not_override_desktop_gaze() {
    let mut st = State::new(Ui::new(Style::test_default(), Instant::now()));
    st.bounds = Bounds::new(1., 0.);
    for (x, y) in [(0., 0.), (662.53, 534.18), (-390., 22.), (30., 30.)] {
        st.motion(x, y);
        assert!(!st.pointer_over_panel());
    }
    st.motion(300., 40.);
    assert!(st.pointer_over_panel());
}

#[test]
fn keyboard_controls_follow_visible_geometry_and_release_to_draft() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    let data = crate::font::load().unwrap();
    let mut f = crate::font::Font::new(&data).unwrap();
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    st.press(15);
    assert_eq!(st.app.ui.keyboard_focus, Hit::Pip);
    st.press(106);
    assert_eq!(st.app.ui.keyboard_focus, Hit::Expand);
    st.press(28);
    assert!(st.app.ui.expanded());
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    st.keyboard.as_mut().unwrap().update_mask(1, 0, 0, 0, 0, 0);
    st.press(15);
    assert_eq!(st.app.ui.keyboard_focus, Hit::Send);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    st.press(1);
    assert!(!st.app.ui.closing());
    assert_eq!(st.app.ui.keyboard_focus, Hit::None);
    st.press(15);
    st.press(30);
    assert_eq!(st.app.ui.draft.text, "a");
    assert_eq!(st.app.ui.keyboard_focus, Hit::None);
}

#[test]
fn repeated_pip_clicks_shuffle_without_repeats() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.bounds = Bounds::new(1., 0.);
    st.motion((st.bounds.x + 30.) as f64, (TOP + 30.) as f64);
    let mut previous = None;
    for _ in 0..32 {
        let mut seen = Vec::new();
        for _ in PipClick::ALL {
            st.click(true);
            st.click(false);
            let Some((PipCue::Click(action), _)) = st.app.ui.pip_cue else {
                panic!("expected click")
            };
            assert!(!st.app.ui.picker.open);
            assert_ne!(previous, Some(action));
            assert!(!seen.contains(&action));
            seen.push(action);
            previous = Some(action);
        }
    }
}

#[test]
fn stop_button_during_thinking_preserves_unsent_follow_up() {
    let data = font::load().unwrap();
    let mut f = font::Font::new(&data).unwrap();
    let t = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, t));
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.app.ui.insert(t, "first");
    st.app.ui.submitted(t);
    st.app.ui.insert(t, "unfinished");
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, t);
    st.motion(
        (st.bounds.x + st.bounds.w - 34.) as f64,
        (TOP + st.bounds.h - 34.) as f64,
    );
    st.click(true);
    st.click(false);
    assert!(st.app.ui.chat.stopped && !st.app.ui.chat.waiting);
    assert!(st.app.ui.chat.answer.is_empty() && !st.app.ui.retry());
    assert_eq!(st.app.ui.draft.text, "unfinished");
    assert_eq!(st.app.ui.turn, 1);
}

#[test]
fn focus_grab_not_reacquired_when_close_on_focus_loss_is_false() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.config.close_on_focus_loss = false;
    assert!(st.should_grab_focus(false));
    assert!(!st.should_grab_focus(true));

    // A cleared event for a stale generation is ignored.
    st.on_focus_grab_cleared(st.focus_gen.wrapping_add(1), now);
    assert!(!st.grab_released_while_open);
    assert!(st.should_grab_focus(false));

    // Clearing the current grab while close_on_focus_loss = false keeps the overlay open
    // and suppresses re-grabbing on subsequent frames.
    st.on_focus_grab_cleared(st.focus_gen, now);
    assert!(st.grab_cleared);
    assert!(st.grab_released_while_open);
    assert!(!st.app.ui.closing());
    assert!(!st.should_grab_focus(false));

    // Resetting view interaction (or dismissing/reopening) re-arms focus grab.
    let mut focus = None;
    st.reset_view_interaction(&mut focus);
    assert!(!st.grab_released_while_open);
    assert!(st.should_grab_focus(false));
}

#[test]
fn ipc_reload_invalid_config_preserves_live_style() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.panel_width = 512.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.auto_approve = true;
    st.app.ui.sandbox_requested = false;
    let reply = st.handle_ipc_with_loader(ipc::Command::Reload, true, false, || {
        (None, Some("Bad TOML"))
    });
    assert!(matches!(reply, ipc::Reply::Error { reason } if reason == "Bad TOML"));
    assert_eq!(st.app.ui.style.panel_width, 512.);
    assert!(st.app.ui.invalid_config);
    assert!(!st.app.ui.auto_approve);
    assert!(st.app.ui.sandbox());
}

#[test]
fn ipc_toggle_reopens_when_view_absent_and_not_closing() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    assert!(!st.app.ui.closing());
    let cfg = crate::config::Config {
        start_expanded: true,
        ..Default::default()
    };
    let reply = st.handle_ipc_with_loader(ipc::Command::Toggle, false, false, || (Some(cfg), None));
    assert!(matches!(reply, ipc::Reply::Ok));
    assert!(!st.app.ui.closing());
    assert!(st.app.ui.expanded());
}

#[test]
fn ipc_capture_toggle_notifies_on_non_image_provider() {
    let now = Instant::now();
    for cmd in [ipc::Command::ToggleWithScreen, ipc::Command::ToggleRegion] {
        let mut style = Style::test_default();
        style.speed = 0.;
        let mut st = State::new(Ui::new(style, now));
        let mut cfg = crate::config::Config::default();
        cfg.provider.active = crate::config::ProviderKind::Codex;
        let reply = st.handle_ipc_with_loader(cmd, false, false, || (Some(cfg), None));
        assert!(matches!(reply, ipc::Reply::Ok));
        assert!(st.pending_capture.is_none());
        let expected =
            crate::app::unsupported_image_notice(crate::config::ProviderKind::Codex, false);
        assert_eq!(st.app.ui.notice.as_ref().map(|(m, _)| *m), Some(expected));
    }
}

#[test]
fn approval_focus_clears_on_ctrl_chord_and_does_not_swallow_shortcuts() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    st.app.ui.insert(now, "hello");
    st.app
        .ui
        .set_approval_prompt("Run command".into(), "ls".into(), None);
    st.app.ui.approval_focus = Hit::Deny;
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(30); // Ctrl+A
    assert_eq!(st.app.ui.approval_focus, Hit::None);
    assert_eq!(st.app.ui.draft.selected(), "hello");
}

#[test]
fn middle_click_paste_ignored_while_picker_open() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.selected_text = Some("keep".into());
    st.app.ui.picker.open = true;
    st.middle_click_paste();
    assert!(st.app.paste.is_none());
    assert_eq!(st.app.ui.selected_text.as_deref(), Some("keep"));

    st.app.ui.picker.open = false;
    st.app.ui.quick_picker_open = true;
    st.middle_click_paste();
    assert!(st.app.paste.is_none());
    assert_eq!(st.app.ui.selected_text.as_deref(), Some("keep"));
}

#[test]
fn transcript_click_closes_open_pickers() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    st.app.ui.picker.open = true;
    st.app.ui.quick_picker_open = true;
    st.activate_hit(Hit::Transcript, now);
    assert!(!st.app.ui.picker.open);
    assert!(!st.app.ui.quick_picker_open);
}

#[test]
fn transcript_targets_do_not_hijack_overlapping_controls() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.app.ui.insert(now, "hello");
    st.app.ui.submitted(now);
    st.app.ui.answered("world".repeat(20), false);
    let data = crate::font::load().unwrap();
    let mut f = crate::font::Font::new(&data).unwrap();
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    let expand_x = st.bounds.x + st.bounds.w - 67.;
    let close_x = st.bounds.x + st.bounds.w - 29.;
    let bar_y = TOP + 30.;
    let full_w = WIDTH as f32;
    let full_h = HEIGHT as f32;
    st.layout.copy_targets.clear();
    st.layout.copy_targets.push(crate::render::CopyTarget {
        x: 0.,
        y: 0.,
        w: full_w,
        h: full_h,
        text: std::sync::Arc::from("code"),
        block_idx: None,
    });
    st.layout.link_targets.push(crate::render::LinkTarget {
        x: 0.,
        y: 0.,
        w: full_w,
        h: full_h,
        url: std::sync::Arc::from("https://example.com"),
    });
    st.layout.steps_targets.push(crate::render::StepsTarget {
        x: 0.,
        y: 0.,
        w: full_w,
        h: full_h,
        turn_index: 0,
        step_index: None,
    });
    assert_eq!(st.bounds.hit(close_x, bar_y), Hit::Close);
    assert_eq!(st.hit_at(close_x, bar_y), Hit::Close);
    assert_eq!(st.bounds.hit(expand_x, bar_y), Hit::Expand);
    assert_eq!(st.hit_at(expand_x, bar_y), Hit::Expand);
    let tx = st.bounds.x + st.bounds.w / 2.;
    let ty = TOP + 100.;
    assert_eq!(st.bounds.hit(tx, ty), Hit::Transcript);
    assert_eq!(st.hit_at(tx, ty), Hit::CopyBlock(0));
}

#[test]
fn link_click_survives_revision_bump_and_preserves_follow_tail() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.app.ui.auto_scroll = true;
    st.app.ui.chat.waiting = true;
    st.app.ui.chat.follow_tail = true;
    st.app.ui.chat.manual_scroll = false;
    let data = crate::font::load().unwrap();
    let mut f = crate::font::Font::new(&data).unwrap();
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    st.bounds = st.layout.draw(&mut p, &mut f, &st.app.ui, now);
    let tx = st.bounds.x + st.bounds.w / 2.;
    let ty = TOP + 100.;
    assert_eq!(st.bounds.hit(tx, ty), Hit::Transcript);
    st.layout.link_targets.push(crate::render::LinkTarget {
        x: tx - 20.,
        y: ty - 10.,
        w: 40.,
        h: 20.,
        url: std::sync::Arc::from("javascript:alert(1)"),
    });
    st.motion(tx as f64, ty as f64);
    st.click(true);
    assert!(st.app.ui.chat.follow_tail);
    assert!(!st.app.ui.chat.manual_scroll);
    st.app.ui.revision += 1;
    st.click(false);
    assert_eq!(
        st.app.ui.notice.as_ref().map(|(m, _)| *m),
        Some("Blocked unsafe link")
    );
    // Mismatched URL must not activate.
    st.app.ui.notice = None;
    st.pressed_link = Some((std::sync::Arc::from("javascript:other"), st.app.ui.revision));
    st.activate_hit(Hit::Link(0), now);
    assert!(st.app.ui.notice.is_none());
}

#[test]
fn pi_tools_review_preserves_draft_and_is_scoped_to_chat() {
    let now = Instant::now();
    let mut style = Style::test_default();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.keyboard = Some(test_xkb_state());
    let mut cfg = crate::config::Config::default();
    cfg.provider.active = crate::config::ProviderKind::Pi;
    cfg.provider.pi_web = true;
    apply_initial_config(&mut st.app, cfg.clone(), None);
    st.app.ui.insert(now, "run ls");
    st.press(28);
    assert!(st.app.ui.tools_menu.is_some());
    assert!(!st.app.ui.chat.waiting);
    assert_eq!(st.app.ui.draft.text, "run ls");
    st.press(1);
    assert!(st.app.ui.tools_menu.is_none());
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(20);
    st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
    assert!(st.app.ui.tools_menu.is_some());
    st.activate_hit(Hit::QuickPrompt(3), now);
    assert!(st.app.ui.pi_access.tools().is_empty());
    st.app.reload_live_config(Some(cfg), None);
    assert!(!st.app.ui.pi_access.web);
    assert_eq!(st.app.ui.draft.text, "run ls");
    st.app.reset_chat(Style::test_default());
    assert!(st.app.ui.pi_access.web);
    assert!(st.app.ui.tools_menu.is_none());
}

#[test]
fn pi_folder_changes_drop_edits_and_session_access() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    let mut cfg = crate::config::Config::default();
    cfg.provider.active = crate::config::ProviderKind::Pi;
    cfg.provider.pi_project = Some("/tmp/demo".into());
    apply_initial_config(&mut st.app, cfg.clone(), None);
    st.app.toggle_tools(now);
    st.app.tool_action(1, now);
    assert_eq!(
        st.app.ui.pi_access.tools(),
        [
            "list",
            "read",
            "search",
            "find_files",
            "git_status",
            "git_diff"
        ]
    );
    st.app.tool_action(2, now);
    assert!(st.app.ui.pi_access.edit);
    st.app.tool_action(5, now);
    assert!(st.app.ui.pi_access.tools().is_empty());
    cfg.provider.pi_project = None;
    cfg.provider.pi_web = true;
    st.app.reload_live_config(Some(cfg), None);
    assert_eq!(
        st.app.ui.pi_access.tools(),
        ["search_web", "read_url_content"]
    );
    assert!(st.app.ui.tools_menu.is_none());
    st.app.revoke_grants();
    assert!(st.app.ui.pi_access.folder.is_none());
}

#[test]
fn desktop_requested_for_one_chat_and_revoked_without_changing_web() {
    let now = Instant::now();
    let mut st = State::new(Ui::new(Style::test_default(), now));
    let mut cfg = crate::config::Config::default();
    cfg.provider.active = crate::config::ProviderKind::Pi;
    cfg.provider.pi_web = true;
    apply_initial_config(&mut st.app, cfg, None);
    st.app.ui.insert(now, "check ram usage");
    st.app.submit(now);
    assert!(!st.app.ui.chat.waiting);
    let i = st.app.ui.quick_picker_idx;
    assert_eq!(st.app.ui.menu_rows()[i].name, "Desktop");
    st.app.tool_action(i, now);
    assert!(st.app.ui.pi_access.desktop);
    assert_eq!(
        st.app.ui.pi_access.tools(),
        [
            "system_info",
            "resource_usage",
            "list_windows",
            "open_application",
            "clipboard_read",
            "screenshot",
            "search_web",
            "read_url_content"
        ]
    );
    st.app.reset_chat(Style::test_default());
    assert_eq!(
        st.app.ui.pi_access.tools(),
        ["search_web", "read_url_content"]
    );
}
