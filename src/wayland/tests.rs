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
    let cut = || Some(Action::Cut("draft".into(), 0..5));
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
fn enter_retries_and_ctrl_n_keeps_visibility() {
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
    assert_eq!(st.app.ui.turn, turn_before + 1);
    assert_eq!(st.app.ui.chat.question, "hello");
    assert!(st.app.ui.draft.text.is_empty());
    st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
    st.press(49);
    assert!(st.app.ui.chat.question.is_empty());
    assert_eq!(st.app.ui.show.at(now), 1.);
}
