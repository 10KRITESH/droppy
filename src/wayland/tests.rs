use super::*;
#[test]
fn keyboard_and_escape() {
    let mut style = Style::load();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, Instant::now()));
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
    st.keyboard = Some(xkb::State::new(&map));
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
    let mut st = State::new(Ui::new(Style::load(), now));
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
    let mut style = Style::load();
    style.speed = 0.;
    let now = Instant::now();
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "draft");
    st.app.ui.picker.groups =
        crate::models::parse("a-low A (Low)\na-high A (High)\nb-medium B (Medium)");
    st.bounds = Bounds::new(1., 1.);
    st.motion((st.bounds.x + 86.) as f64, (TOP + 30.) as f64);
    st.click(true);
    st.click(false);
    assert!(st.app.ui.picker.open);
    st.bounds.menu = true;
    st.bounds.h = 180.;
    st.bounds.family_count = 2;
    st.bounds.level_count = 2;
    assert_eq!(st.bounds.hit(st.bounds.x + 400., TOP + 130.), Hit::Level(1));
    st.app.ui.picker.right = true;
    st.app.ui.picker.step(1);
    assert_eq!(st.app.ui.picker.level, 1);
    assert_eq!(st.app.ui.draft.text, "draft");
}
#[test]
fn click_controls() {
    let mut style = Style::load();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, Instant::now()));
    st.bounds = Bounds::new(1., 0.);
    for offset in [67., 29.] {
        st.motion(
            (st.bounds.x + st.bounds.w - offset) as f64,
            (TOP + 30.) as f64,
        );
        st.click(true);
        st.click(false);
    }
    assert!(st.app.ui.expanded());
    assert!(st.done);
}
#[test]
fn dismiss_keeps_chat_and_manual_reset_forgets_it() {
    let now = Instant::now();
    let mut style = Style::load();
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
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
    let mut kb = xkb::State::new(&map);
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
    let mut style = Style::load();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.picker.active.id = "--invalid".into();
    st.app.ui.insert(now, "hello");
    st.app.ui.submitted(now);
    st.app.ui.answered("boom".into(), true);
    assert!(st.app.ui.retry());
    let turn_before = st.app.ui.turn;
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
    st.keyboard = Some(xkb::State::new(&map));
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
    let mut st = State::new(Ui::new(Style::load(), now));
    st.app.ui.insert(now, "next question");
    st.app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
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
    let mut style = Style::load();
    style.speed = 0.;
    let mut app = crate::app::App::new(Ui::new(style, now));
    app.set_approval(true);
    app.conversation = Some("prior-auto".into());
    app.ui.insert(now, "describe");
    app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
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
    let mut style = Style::load();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.set_expanded(now, true);
    st.bounds = Bounds::new(1., 1.);
    st.bounds.h = 200.;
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
fn approval_buttons_send_explicit_decision() {
    let now = Instant::now();
    let mut style = Style::load();
    style.speed = 0.;
    let mut st = State::new(Ui::new(style, now));
    st.app.ui.insert(now, "check disk space");
    st.app.ui.submitted(now);
    for allow in [true, false] {
        st.app.ui.chat.approval = Some(Approval {
            title: "Run command".into(),
            detail: "df -h".into(),
        });
        st.bounds = Bounds::new(1., 1.);
        st.bounds.approve_rect = Some((300., 60., 58., 24.));
        st.bounds.deny_rect = Some((240., 60., 54., 24.));
        let (x, y) = if allow { (320., 72.) } else { (260., 72.) };
        st.motion(x, y);
        st.click(true);
        st.click(false);
        assert!(st.app.ui.chat.approval.is_none());
    }
}

#[test]
fn invalid_config_blocks_with_screen_capture() {
    let cfg = crate::config::Config::default();
    assert!(capture_request(ipc::Command::ToggleWithScreen, &cfg, false).is_none());
    assert!(capture_request(ipc::Command::ToggleWithScreen, &cfg, true).is_some());
    assert!(capture_request(ipc::Command::ToggleRegion, &cfg, false).is_some());
}

#[test]
fn image_turn_after_toggled_off_auto_approve_clears_conversation() {
    let now = Instant::now();
    let mut style = Style::load();
    style.speed = 0.;
    let mut app = crate::app::App::new(Ui::new(style, now));
    app.set_approval(true);
    app.conversation = Some("prior-auto".into());
    app.set_approval(false);
    // Simulate an idle safe-mode job already warmed with the prior conversation.
    app.job = Some(crate::agy::Job::launch(std::process::Command::new("cat")).unwrap());
    app.warmed = true;
    app.ui.insert(now, "describe");
    app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        jpeg_b64: "synthetic".into(),
        window_label: None,
        thumb: Box::new([1; 4]),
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
    let mut app = crate::app::App::new(Ui::new(Style::load(), now));
    app.ui.insert(now, "run tool");
    app.ui.submitted(now);
    app.job = Some(crate::agy::Job::launch(std::process::Command::new("cat")).unwrap());
    app.ui.chat.had_tool = true;
    app.ui.answered_uncertain("Interrupted after tool".into());
    assert!(app.ui.chat.uncertain && !app.ui.chat.error && !app.ui.retry());
}

#[test]
fn invalid_reload_revokes_existing_job() {
    let now = Instant::now();
    let mut app = crate::app::App::new(Ui::new(Style::load(), now));
    app.set_approval(true);
    app.job = Some(crate::agy::Job::launch(std::process::Command::new("cat")).unwrap());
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
    let mut style = Style::load();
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
    st.app.ui.reset_chat(Style::load());
    assert!(!st.app.ui.auto_approve);
    st.app.ui.insert(now, "synthetic");
    st.app.ui.submitted(now);
    st.app.ui.answered("ok".into(), false);
    assert!(!st.app.ui.approval_available());
}
