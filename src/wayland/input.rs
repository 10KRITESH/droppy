use super::*;

fn compose_or_utf8(
    compose: &mut xkb::compose::State,
    state: &xkb::State,
    code: xkb::Keycode,
    sym: xkb::Keysym,
) -> String {
    use xkb::compose::{FeedResult, Status};
    match compose.feed(sym) {
        FeedResult::Accepted => match compose.status() {
            Status::Composing => String::new(),
            Status::Composed => {
                let s = compose.utf8().unwrap_or_default();
                compose.reset();
                s
            }
            Status::Cancelled => {
                compose.reset();
                state.key_get_utf8(code)
            }
            Status::Nothing => state.key_get_utf8(code),
        },
        FeedResult::Ignored => state.key_get_utf8(code),
    }
}

pub(super) fn copy_shortcut_text(ui: &Ui, shift: bool) -> Option<&str> {
    if shift {
        (!ui.chat.answer.is_empty()).then_some(ui.chat.answer.as_str())
    } else if let Some(text) = ui.selected_text.as_deref() {
        Some(text)
    } else {
        let sel = ui.draft.selected();
        if !sel.is_empty() {
            Some(sel)
        } else if !ui.chat.answer.is_empty() && !ui.chat.error {
            Some(ui.chat.answer.as_str())
        } else {
            None
        }
    }
}

pub(super) fn hit_permission_decision(hit: Hit) -> Option<crate::agy::PermissionDecision> {
    match hit {
        Hit::Approve => Some(crate::agy::PermissionDecision::Allow),
        Hit::ApproveAlways => Some(crate::agy::PermissionDecision::AlwaysAllow),
        Hit::Deny => Some(crate::agy::PermissionDecision::Deny),
        _ => None,
    }
}

fn approval_button_rect(bounds: &Bounds, hit: Hit) -> Option<(f32, f32, f32, f32)> {
    match hit {
        Hit::ApprovalDetail if bounds.approval_pages > 0 => bounds.approval_text_rect,
        Hit::Deny => bounds.deny_rect,
        Hit::ApproveAlways => bounds.approve_always_rect,
        Hit::Approve => bounds.approve_rect,
        _ => None,
    }
}

fn step_approval_focus(bounds: &Bounds, current: Hit, forward: bool) -> Option<Hit> {
    let mut buttons = [Hit::None; 4];
    let mut len = 0;
    for candidate in [
        Hit::ApprovalDetail,
        Hit::Deny,
        Hit::ApproveAlways,
        Hit::Approve,
    ] {
        if approval_button_rect(bounds, candidate).is_some() {
            buttons[len] = candidate;
            len += 1;
        }
    }
    if len == 0 {
        return None;
    }
    let slice = &buttons[..len];
    match slice.iter().position(|&hit| hit == current) {
        Some(idx) if forward => Some(slice[(idx + 1) % len]),
        Some(idx) => Some(slice[(idx + len - 1) % len]),
        None if forward => Some(slice[0]),
        None => Some(slice[len - 1]),
    }
}

impl State {
    fn ask_selection(&mut self) {
        let now = Instant::now();
        let ui = &mut self.app.ui;
        let Some(text) = ui.selected_text.as_ref() else {
            return;
        };
        if text.len() > 16 * 1024 {
            ui.notify("Select up to 16 KiB to ask");
            return;
        }
        let quote = ui.selected_text.take();
        ui.set_quote(quote, now);
        ui.clear_selection();
        ui.approval_focus = Hit::None;
        ui.draft.anchor = ui.draft.cursor;
        ui.set_expanded(now, true);
    }

    fn copy_selection(&mut self) {
        if let Some(text) = self.app.ui.selected_text.as_deref()
            && let Err(msg) = CopyJob::start(&mut self.app.copy, text, Action::Selection)
        {
            self.app.ui.notify(msg);
        }
    }

    pub(super) fn middle_click_paste(&mut self) {
        if self.app.ui.closing() || self.app.ui.picker.open || self.app.ui.quick_picker_open {
            return;
        }
        self.app.ui.clear_selection();
        let d = &self.app.ui.draft;
        if self.app.paste.is_some() {
            self.app.ui.notify("Paste already in progress");
        } else if self.app.copy.is_some() {
            self.app.ui.notify("Wait for copy to finish");
        } else {
            match PasteJob::start(d) {
                Ok(job) => self.app.paste = Some(job),
                Err(msg) => self.app.ui.notify(msg),
            }
        }
        self.app.dirty = true;
    }

    pub(super) fn scroll(&mut self, delta: isize) {
        if self.app.ui.picker.open {
            self.app.ui.picker.right =
                self.pointer.0 >= self.bounds.x + self.bounds.picker_divider();
            self.app.ui.picker.step(delta.signum());
            self.app.dirty = true;
            return;
        }
        if self.app.ui.quick_picker_open {
            let len = self.app.ui.menu_rows().len();
            if len == 0 {
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.ui.quick_picker_idx = 0;
            } else {
                let cur = self.app.ui.quick_picker_idx.min(len - 1) as isize;
                self.app.ui.quick_picker_idx =
                    (cur + delta.signum()).rem_euclid(len as isize) as usize;
            }
            self.app.dirty = true;
            return;
        }
        if self.app.ui.selection_menu.take().is_some() {
            self.app.dirty = true;
        }
        let c = &mut self.app.ui.chat;
        let base = if self.app.ui.auto_scroll && !c.manual_scroll && (c.waiting || c.follow_tail) {
            self.layout.max_scroll
        } else {
            c.scroll
        };
        let next = base
            .saturating_add(delta)
            .clamp(self.layout.min_scroll, self.layout.max_scroll);
        let prev_manual = c.manual_scroll;
        let prev_follow = c.follow_tail;
        if delta < 0 && next < self.layout.max_scroll {
            c.manual_scroll = true;
            c.follow_tail = false;
        } else if next == self.layout.max_scroll && self.app.ui.selection.is_none() {
            c.manual_scroll = false;
            c.follow_tail = self.app.ui.auto_scroll;
        }
        if c.scroll != next || c.manual_scroll != prev_manual || c.follow_tail != prev_follow {
            self.pressed_link = None;
            self.app.ui.hovered_url = None;
            c.scroll = next;
            self.app.dirty = true
        }
    }
    fn queue_capture(&mut self, req: crate::capture::CaptureRequest) {
        if !self.app.config.provider.active.supports_images() {
            self.app.ui.notify(crate::app::unsupported_image_notice(
                self.app.config.provider.active,
                false,
            ));
            self.app.dirty = true;
            return;
        }
        self.pending_capture = Some(req);
    }
    fn insert_quick_prompt(&mut self, index: usize, now: Instant) {
        if !self.app.ui.quick_picker_open || self.app.ui.chat.approval.is_some() {
            return;
        }
        if self.app.ui.tools_menu.is_some() {
            self.bounds.quick_rows.fill(None);
            self.app.tool_action(index, now);
            self.repeat = None;
            return;
        }
        let Some(qp) = self.app.ui.quick_prompts.get(index).cloned() else {
            return;
        };
        if !self.app.ui.draft.fits(&qp.prompt) {
            self.app.ui.notify("Draft exceeds 8192-byte limit");
            self.app.dirty = true;
            return;
        }
        self.app.ui.quick_picker_idx = index;
        self.app.ui.quick_picker_open = false;
        self.app.ui.draft.insert(&qp.prompt);
        self.app.ui.sync_send_fill(now);
        match qp.attach {
            crate::config::PromptAttach::None => {}
            crate::config::PromptAttach::Full => {
                self.queue_capture(crate::capture::CaptureRequest::Full);
            }
            crate::config::PromptAttach::Region => {
                self.queue_capture(crate::capture::CaptureRequest::Region);
            }
        }
        self.app.ui.set_expanded(now, true);
    }
    pub(super) fn press(&mut self, key: u32) {
        use xkb::keysyms as k;
        let Some(state) = self.keyboard.as_ref() else {
            return;
        };
        let Some(raw_code) = key.checked_add(8) else {
            return;
        };
        let code = xkb::Keycode::new(raw_code);
        let sym = state.key_get_one_sym(code).raw();
        let active = |name: &str| state.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
        let shift = active(xkb::MOD_NAME_SHIFT);
        let now = Instant::now();
        self.app.dirty = true;
        self.app.ui.caret_on = true;
        self.caret_timer = now;
        if self.app.ui.closing() {
            return;
        }
        let ctrl = active(xkb::MOD_NAME_CTRL);
        let alt = active(xkb::MOD_NAME_ALT);
        let logo = active(xkb::MOD_NAME_LOGO);
        if ctrl || alt || logo {
            self.app.ui.keyboard_focus = Hit::None;
            self.app.ui.approval_focus = Hit::None;
        }
        if self.app.ui.selection.is_some() {
            if ctrl && !alt && !logo && !shift && matches!(sym, k::KEY_c | k::KEY_C) {
                self.copy_selection();
                return;
            }
            if sym == k::KEY_Escape {
                self.app.ui.clear_selection();
                return;
            }
            if !matches!(
                sym,
                k::KEY_Control_L
                    | k::KEY_Control_R
                    | k::KEY_Shift_L
                    | k::KEY_Shift_R
                    | k::KEY_Page_Up
                    | k::KEY_Page_Down
            ) {
                self.app.ui.clear_selection();
            }
        }
        if ctrl && !alt && !logo && matches!(sym, k::KEY_q | k::KEY_Q) {
            self.request_quit(now);
            return;
        }
        if ctrl && !alt && !logo && sym == k::KEY_comma {
            self.open_settings(now);
            return;
        }
        if ctrl && !alt && !logo && matches!(sym, k::KEY_n | k::KEY_N) {
            self.app.reset_chat(configured_style(&self.app.config));
            self.layout = Layout::default();
            self.pressed_send = None;
            self.pressed_link = None;
            self.repeat = None;
            return;
        }
        if ctrl
            && !alt
            && !logo
            && matches!(sym, k::KEY_t | k::KEY_T)
            && self.app.ui.provider_kind == crate::config::ProviderKind::Pi
        {
            self.app.toggle_tools(now);
            self.repeat = None;
            return;
        }
        if ctrl && !alt && !logo && matches!(sym, k::KEY_m | k::KEY_M) {
            if self.app.ui.chat.approval.is_some() {
                self.app.ui.picker.open = false;
                return;
            }
            self.app.close_tools();
            self.app.ui.quick_picker_open = false;
            self.app.ui.quick_picker_idx = 0;
            if self.app.ui.picker.open {
                self.app.ui.picker.open = false
            } else {
                self.app.open_picker()
            }
            return;
        }
        if ctrl && !alt && !logo && matches!(sym, k::KEY_p | k::KEY_P) {
            if self.app.ui.chat.approval.is_some() {
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.ui.quick_picker_idx = 0;
                return;
            }
            self.app.ui.picker.open = false;
            self.app.close_tools();
            self.sync_quick_prompts();
            if self.app.ui.menu_rows().is_empty() {
                self.app.ui.notify("No quick prompts saved in Settings");
                return;
            }
            if self.app.ui.quick_picker_open {
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
            } else {
                self.app.ui.quick_picker_open = true;
                self.app.ui.set_expanded(now, true);
            }
            self.app.dirty = true;
            return;
        }
        if self.app.ui.quick_picker_open && !ctrl && !alt && !logo {
            let len = self.app.ui.menu_rows().len();
            if len == 0 {
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.ui.quick_picker_idx = 0;
                return;
            }
            let idx = self.app.ui.quick_picker_idx.min(len - 1);
            match sym {
                k::KEY_Escape => {
                    self.app.close_tools();
                    self.app.ui.quick_picker_open = false;
                }
                k::KEY_Up => {
                    self.app.ui.quick_picker_idx = if idx == 0 { len - 1 } else { idx - 1 };
                }
                k::KEY_Down => {
                    self.app.ui.quick_picker_idx = if idx + 1 >= len { 0 } else { idx + 1 };
                }
                k::KEY_Return | k::KEY_KP_Enter => self.insert_quick_prompt(idx, now),
                _ => {}
            }
            return;
        }
        if self.app.ui.picker.open && !ctrl && !alt && !logo {
            let p = &mut self.app.ui.picker;
            match sym {
                k::KEY_Escape => p.open = false,
                k::KEY_Left => p.right = false,
                k::KEY_Right => {
                    if p.groups.get(p.family).is_some_and(|g| g.len() > 1) {
                        p.right = true;
                    }
                }
                k::KEY_Tab => {
                    if p.groups.get(p.family).is_some_and(|g| g.len() > 1) {
                        p.right = !p.right;
                    }
                }
                k::KEY_Up => p.step(-1),
                k::KEY_Down => p.step(1),
                k::KEY_Return | k::KEY_KP_Enter | k::KEY_space => {
                    let level = p.level;
                    self.app.choose(level);
                }
                _ => {}
            }
            return;
        }
        if self.app.ui.chat.approval.is_some() && !logo {
            let approval_id = self.app.ui.chat.approval.as_ref().map(|r| r.id);
            let bounds_fresh = approval_id.is_some() && self.bounds.approval_id == approval_id;
            if !ctrl && !alt {
                match sym {
                    k::KEY_Tab | k::KEY_ISO_Left_Tab => {
                        let forward = sym == k::KEY_Tab && !shift;
                        if bounds_fresh
                            && let Some(next) = step_approval_focus(
                                &self.bounds,
                                self.app.ui.approval_focus,
                                forward,
                            )
                        {
                            self.app.ui.approval_focus = next;
                            self.app.dirty = true;
                        }
                        return;
                    }
                    k::KEY_Page_Up | k::KEY_Page_Down
                        if bounds_fresh && self.bounds.approval_pages > 0 =>
                    {
                        if !self.app.ui.approval_expanded {
                            self.app.ui.approval_expanded = true;
                            self.app.ui.approval_page = 0;
                        } else if sym == k::KEY_Page_Down {
                            self.app.ui.approval_page = self
                                .app
                                .ui
                                .approval_page
                                .saturating_add(1)
                                .min(self.bounds.approval_pages - 1);
                        } else {
                            self.app.ui.approval_page = self
                                .app
                                .ui
                                .approval_page
                                .saturating_sub(1)
                                .min(self.bounds.approval_pages - 1);
                        }
                        self.app.dirty = true;
                        return;
                    }
                    _ => {}
                }
            }
            if self.app.ui.approval_focus != Hit::None && !ctrl && !alt {
                match sym {
                    k::KEY_Escape => {
                        self.app.ui.approval_focus = Hit::None;
                        self.app.dirty = true;
                    }
                    k::KEY_Left | k::KEY_Right => {
                        if bounds_fresh
                            && let Some(next) = step_approval_focus(
                                &self.bounds,
                                self.app.ui.approval_focus,
                                sym == k::KEY_Right,
                            )
                        {
                            self.app.ui.approval_focus = next;
                            self.app.dirty = true;
                        }
                    }
                    k::KEY_Return | k::KEY_KP_Enter | k::KEY_space => {
                        let focused = self.app.ui.approval_focus;
                        if focused == Hit::ApprovalDetail {
                            if bounds_fresh && approval_button_rect(&self.bounds, focused).is_some()
                            {
                                self.app.ui.approval_expanded = !self.app.ui.approval_expanded;
                            } else {
                                self.app.ui.approval_focus = Hit::None;
                            }
                        } else {
                            self.app.ui.approval_focus = Hit::None;
                            if bounds_fresh
                                && approval_button_rect(&self.bounds, focused).is_some()
                                && let Some(decision) = hit_permission_decision(focused)
                            {
                                #[cfg(test)]
                                {
                                    self.last_permission_decision = Some(decision);
                                }
                                self.app.respond_permission(decision);
                            }
                        }
                        self.app.dirty = true;
                    }
                    _ => {}
                }
                return;
            }
        }
        if !ctrl && !alt && !logo && self.app.ui.chat.approval.is_none() {
            let focus = self.app.ui.keyboard_focus;
            if matches!(sym, k::KEY_Tab | k::KEY_ISO_Left_Tab)
                || (focus != Hit::None && matches!(sym, k::KEY_Left | k::KEY_Right))
            {
                let forward = sym == k::KEY_Right || (sym == k::KEY_Tab && !shift);
                self.app.ui.keyboard_focus = self.bounds.step_control(&self.app.ui, forward);
                return;
            }
            if focus != Hit::None && !matches!(sym, k::KEY_Shift_L | k::KEY_Shift_R) {
                self.app.ui.keyboard_focus = Hit::None;
                if sym == k::KEY_Escape {
                    return;
                }
                if matches!(sym, k::KEY_Return | k::KEY_KP_Enter | k::KEY_space) {
                    if self.bounds.control_visible(&self.app.ui, focus) {
                        self.activate_hit(focus, now)
                    }
                    return;
                }
            }
        }
        let d = &mut self.app.ui.draft;
        if sym == k::KEY_Escape
            || (active(xkb::MOD_NAME_LOGO) && matches!(sym, k::KEY_i | k::KEY_I))
        {
            if sym == k::KEY_Escape
                && self.app.ui.chat.waiting
                && self.app.config.escape_mode == crate::config::EscapeMode::Cancel
            {
                self.app.cancel_turn();
                return;
            }
            self.dismiss(now);
        } else if ctrl && !alt && !logo {
            match sym {
                k::KEY_a | k::KEY_A => {
                    d.anchor = 0;
                    d.cursor = d.text.len();
                }
                k::KEY_c | k::KEY_C => {
                    if let Some(text) = copy_shortcut_text(&self.app.ui, shift)
                        && let Err(msg) = CopyJob::start(&mut self.app.copy, text, Action::Copy)
                    {
                        self.app.ui.notify(msg);
                    }
                }
                k::KEY_s | k::KEY_S if shift => {
                    self.queue_capture(crate::capture::CaptureRequest::Full);
                }
                k::KEY_r | k::KEY_R if shift => {
                    self.queue_capture(crate::capture::CaptureRequest::Region);
                }
                k::KEY_x | k::KEY_X if shift => {
                    self.app.ui.set_attachment(Attachment::None, now);
                }
                k::KEY_x | k::KEY_X => {
                    let sel = d.selected();
                    if !sel.is_empty()
                        && let Err(msg) = CopyJob::start(
                            &mut self.app.copy,
                            sel,
                            Action::Cut(d.text.clone(), d.range()),
                        )
                    {
                        self.app.ui.notify(msg);
                    }
                }
                k::KEY_v | k::KEY_V => {
                    if self.app.paste.is_some() {
                        self.app.ui.notify("Paste already in progress");
                    } else if self.app.copy.is_some() {
                        self.app.ui.notify("Wait for copy to finish");
                    } else {
                        match PasteJob::start(d) {
                            Ok(job) => self.app.paste = Some(job),
                            Err(msg) => self.app.ui.notify(msg),
                        }
                    }
                }
                k::KEY_z | k::KEY_Z if shift => {
                    if d.redo() {
                        self.app.ui.sync_send_fill(now);
                    }
                }
                k::KEY_z | k::KEY_Z => {
                    if d.undo() {
                        self.app.ui.sync_send_fill(now);
                    }
                }
                k::KEY_Left => d.step_word(false, shift),
                k::KEY_Right => d.step_word(true, shift),
                k::KEY_BackSpace | k::KEY_w | k::KEY_W => {
                    d.erase_word(false);
                    self.app.ui.sync_send_fill(now);
                }
                k::KEY_Delete => {
                    d.erase_word(true);
                    self.app.ui.sync_send_fill(now);
                }
                _ => {}
            }
        } else if !active(xkb::MOD_NAME_ALT) && !active(xkb::MOD_NAME_LOGO) {
            match sym {
                k::KEY_Return | k::KEY_KP_Enter if shift => self.app.ui.insert(now, "\n"),
                k::KEY_Return | k::KEY_KP_Enter => {
                    self.app.submit(now);
                }
                k::KEY_Page_Up => self.scroll(-7),
                k::KEY_Page_Down => self.scroll(7),
                k::KEY_Left => d.step(false, shift),
                k::KEY_Right => d.step(true, shift),
                k::KEY_Up | k::KEY_Down => {
                    let older = sym == k::KEY_Up;
                    let next = self.layout.vertical(d, if older { -1. } else { 1. });
                    if !shift && next == d.cursor && self.layout.at_draft_edge(d, older) {
                        self.app.ui.browse_prompt(older, now);
                    } else {
                        d.move_to(next, shift);
                    }
                }
                k::KEY_Home => d.move_to(0, shift),
                k::KEY_End => d.move_to(d.text.len(), shift),
                k::KEY_BackSpace if d.text.is_empty() && self.app.ui.quote.is_some() => {
                    self.app.ui.set_quote(None, now);
                }
                k::KEY_BackSpace if d.text.is_empty() && self.app.ui.attachment.visible() => {
                    self.app.ui.set_attachment(Attachment::None, now);
                }
                k::KEY_BackSpace | k::KEY_Delete => {
                    d.erase(sym == k::KEY_Delete);
                    self.app.ui.sync_send_fill(now);
                    self.app.ui.pip_cue = Some((crate::ui::PipCue::Typing, now));
                }
                _ => {
                    let sym = state.key_get_one_sym(code);
                    let text = if let Some(compose) = self.compose.as_mut() {
                        compose_or_utf8(compose, state, code, sym)
                    } else {
                        state.key_get_utf8(code)
                    };
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        self.app.ui.insert(now, &text)
                    }
                }
            }
        }
    }
    fn ui_moving(&self, now: Instant) -> bool {
        self.app.ui.moving(now) || self.layout.animating(now)
    }
    pub(super) fn hit_at(&self, x: f32, y: f32) -> Hit {
        let hit = self.bounds.hit(x, y);
        let transcript = self.app.ui.expanded()
            && !self.app.ui.closing()
            && !self.bounds.menu
            && !self.bounds.quick_menu;
        if matches!(hit, Hit::AskSelection | Hit::CopySelection) {
            return if transcript && self.app.ui.selection_menu.is_some() {
                hit
            } else {
                Hit::Transcript
            };
        }
        if transcript && hit == Hit::Transcript {
            for (i, t) in self.layout.copy_targets.iter().enumerate() {
                if x >= t.x && x <= t.x + t.w && y >= t.y && y <= t.y + t.h {
                    return Hit::CopyBlock(i);
                }
            }
            for (i, l) in self.layout.link_targets.iter().enumerate() {
                if x >= l.x && x <= l.x + l.w && y >= l.y && y <= l.y + l.h {
                    return Hit::Link(i);
                }
            }
            for (i, st) in self.layout.steps_targets.iter().enumerate() {
                if x >= st.x && x <= st.x + st.w && y >= st.y && y <= st.y + st.h {
                    return Hit::ToggleSteps(i);
                }
            }
        }
        if hit == Hit::Transcript
            && transcript
            && self.layout.selection_point(x, y, false).is_some()
        {
            return Hit::Text;
        }
        let now = Instant::now();
        let moving = self.ui_moving(now);
        if matches!(hit, Hit::AutoApprove | Hit::ApprovalDetail) && moving {
            return Hit::None;
        }
        if hit == Hit::Sandbox && (!self.app.ui.sandbox_available() || moving) {
            return Hit::None;
        }
        hit
    }
    pub(super) fn refresh_cursor(&mut self) {
        let shape = match self.app.ui.hover {
            Hit::Draft | Hit::Text => cursor::Shape::Text,
            Hit::Send if !self.app.ui.send_enabled() => cursor::Shape::Default,
            Hit::AutoApprove if !self.app.ui.approval_available() => cursor::Shape::Default,
            Hit::Sandbox if self.app.ui.auto_approve => cursor::Shape::Default,
            Hit::Pip
            | Hit::PiTools
            | Hit::Model
            | Hit::AutoApprove
            | Hit::Sandbox
            | Hit::Approve
            | Hit::ApproveAlways
            | Hit::Deny
            | Hit::ApprovalDetail
            | Hit::Capture
            | Hit::AskSelection
            | Hit::CopySelection
            | Hit::ClearQuote
            | Hit::ClearAttachment
            | Hit::QuickPrompt(_)
            | Hit::Family(_)
            | Hit::Level(_)
            | Hit::Refresh
            | Hit::Expand
            | Hit::Close
            | Hit::Send
            | Hit::CopyBlock(_)
            | Hit::Link(_)
            | Hit::ToggleSteps(_)
            | Hit::Details => cursor::Shape::Pointer,
            Hit::Transcript | Hit::None => cursor::Shape::Default,
        };
        if let (Some(cursor), Some(serial)) = (&self.devices.cursor, self.devices.serial) {
            cursor.set_shape(serial, shape);
        }
    }
    pub(super) fn sync_hover(&mut self) -> bool {
        let hit = self.hit_at(self.pointer.0, self.pointer.1);
        let next_url = match hit {
            Hit::Link(idx) => self.layout.link_targets.get(idx).map(|t| t.url.clone()),
            _ => None,
        };
        if self.app.ui.hover != hit || self.app.ui.hovered_url != next_url {
            self.app.ui.hover = hit;
            self.app.ui.hovered_url = next_url;
            self.app.dirty = true;
            self.refresh_cursor();
            true
        } else {
            false
        }
    }
    pub(super) fn extend_selection(&mut self) {
        let ui = &mut self.app.ui;
        if matches!(ui.pressed, Hit::Text | Hit::Link(_))
            && let Some((anchor, previous)) = ui.selection
            && let Some(end) = self
                .layout
                .selection_point(self.pointer.0, self.pointer.1, true)
            && end != previous
        {
            self.pressed_link = None;
            ui.selection = Some((anchor, end));
            if ui.auto_scroll && (ui.chat.waiting || ui.chat.follow_tail) {
                ui.chat.manual_scroll = true;
                ui.chat.follow_tail = false;
            }
            self.app.dirty = true;
        }
    }

    pub(super) fn motion(&mut self, x: f64, y: f64) {
        self.pointer = (x as f32, y as f32 - self.panel_offset as f32);
        if self.app.ui.style.speed > 0. && !self.app.ui.chat.waiting {
            self.layout.request_gaze_frame();
        }
        self.sync_hover();
        self.extend_selection();
        if self.app.ui.pressed == Hit::Draft {
            let at = self
                .layout
                .nearest(&self.app.ui.draft, self.pointer.0, self.pointer.1);
            if self.app.ui.draft.cursor != at {
                self.app.ui.draft.move_to(at, true);
                self.app.dirty = true;
            }
        }
    }
    pub(super) fn click(&mut self, down: bool) {
        let hit = self.hit_at(self.pointer.0, self.pointer.1);
        let now = Instant::now();
        self.app.ui.caret_on = true;
        self.caret_timer = now;
        if down {
            self.app.ui.keyboard_focus = Hit::None;
            if !matches!(hit, Hit::Pip | Hit::AskSelection | Hit::CopySelection) {
                self.app.ui.clear_selection();
            }
            if matches!(hit, Hit::Text | Hit::Link(_))
                && let Some(point) =
                    self.layout
                        .selection_point(self.pointer.0, self.pointer.1, false)
            {
                let ui = &mut self.app.ui;
                ui.draft.anchor = ui.draft.cursor;
                ui.selection = Some((point, point));
                if hit == Hit::Text && ui.auto_scroll && (ui.chat.waiting || ui.chat.follow_tail) {
                    ui.chat.manual_scroll = true;
                    ui.chat.follow_tail = false;
                }
            }
            self.pressed_link = match hit {
                Hit::Link(idx) => self
                    .layout
                    .link_targets
                    .get(idx)
                    .map(|t| (t.url.clone(), self.app.ui.revision)),
                _ => None,
            };
            self.pressed_approval = match hit {
                Hit::Approve | Hit::ApproveAlways | Hit::Deny => {
                    self.app.ui.chat.approval.as_ref().map(|a| (a.id, hit))
                }
                _ => None,
            };
            self.pressed_send = (hit == Hit::Send).then(|| {
                if self.app.ui.send_enabled() {
                    self.app.ui.pulse_send_press(now);
                }
                (
                    self.app.ui.chat.waiting,
                    self.app.ui.turn,
                    self.app.ui.draft.text.clone(),
                )
            });
            self.app.ui.pressed = hit;
            if hit == Hit::Draft {
                if !self.app.ui.expanded() {
                    self.app.ui.set_expanded(now, true);
                }
                let pos = self
                    .layout
                    .nearest(&self.app.ui.draft, self.pointer.0, self.pointer.1);
                self.app.ui.draft.move_to(pos, false)
            }
        } else {
            if matches!(self.app.ui.pressed, Hit::Text | Hit::Link(_))
                && let Some(selection) = self.app.ui.selection
            {
                let text = self.layout.selected_text(selection);
                if text.is_empty() {
                    self.app.ui.clear_selection();
                } else {
                    self.pressed_link = None;
                    self.app.ui.selected_text = Some(text);
                    self.app.ui.selection_menu = Some(self.pointer);
                }
            }
            let same_action = self
                .pressed_send
                .take()
                .is_some_and(|(waiting, turn, draft)| {
                    waiting == self.app.ui.chat.waiting
                        && turn == self.app.ui.turn
                        && draft == self.app.ui.draft.text
                });
            if hit == self.app.ui.pressed && (hit != Hit::Send || same_action) {
                self.activate_hit(hit, now);
            }
            self.pressed_link = None;
            self.pressed_approval = None;
            self.app.ui.pressed = Hit::None;
        }
        self.app.dirty = true;
    }
    pub(super) fn activate_hit(&mut self, hit: Hit, now: Instant) {
        match hit {
            Hit::Transcript if self.app.ui.picker.open || self.app.ui.quick_picker_open => {
                self.app.ui.picker.open = false;
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.dirty = true;
            }
            Hit::Expand => {
                self.app.ui.picker.open = false;
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.ui.set_expanded(now, !self.app.ui.expanded());
            }
            Hit::PiTools => self.app.toggle_auto_allow(),
            Hit::AutoApprove if self.app.ui.approval_available() && !self.ui_moving(now) => {
                let prev = self.app.ui.auto_approve;
                self.app.set_approval(!prev);
                if self.app.ui.auto_approve != prev {
                    self.app.ui.notify(if self.app.ui.auto_approve {
                        "Auto-approve + sandbox on"
                    } else {
                        "Ask first — restarts backend"
                    });
                }
                crate::log::line(if self.app.ui.auto_approve {
                    "approval: automatic"
                } else {
                    "approval: safe"
                });
            }
            Hit::Sandbox if !self.app.ui.chat.waiting => {
                self.app.set_sandbox(!self.app.ui.sandbox());
                crate::log::line(if self.app.ui.sandbox() {
                    "sandbox: enabled"
                } else {
                    "sandbox: disabled"
                });
            }
            Hit::Approve | Hit::ApproveAlways | Hit::Deny => {
                if !self.ui_moving(now)
                    && self.pressed_approval
                        == self.app.ui.chat.approval.as_ref().map(|a| (a.id, hit))
                    && let Some(decision) = hit_permission_decision(hit)
                {
                    #[cfg(test)]
                    {
                        self.last_permission_decision = Some(decision);
                    }
                    self.app.ui.approval_focus = Hit::None;
                    self.app.respond_permission(decision);
                }
            }
            Hit::ApprovalDetail if !self.ui_moving(now) => {
                self.app.ui.approval_expanded = !self.app.ui.approval_expanded;
                self.app.dirty = true;
            }
            Hit::Capture => {
                if !self.app.config.provider.active.supports_images() {
                    self.app.ui.notify(crate::app::unsupported_image_notice(
                        self.app.config.provider.active,
                        false,
                    ));
                } else {
                    self.app.ui.pulse_shutter(now);
                    self.pending_capture = Some(match self.app.config.camera_mode {
                        crate::config::CameraMode::Full => crate::capture::CaptureRequest::Full,
                        crate::config::CameraMode::Window => crate::capture::CaptureRequest::Window,
                        crate::config::CameraMode::Region => crate::capture::CaptureRequest::Region,
                    });
                }
            }
            Hit::AskSelection => self.ask_selection(),
            Hit::CopySelection => self.copy_selection(),
            Hit::ClearQuote => self.app.ui.set_quote(None, now),
            Hit::ClearAttachment => {
                self.app.ui.set_attachment(Attachment::None, now);
            }
            Hit::CopyBlock(idx) => {
                if let Some(target) = self.layout.copy_targets.get(idx)
                    && let Err(msg) = CopyJob::start(
                        &mut self.app.copy,
                        &target.text,
                        Action::Block(idx, target.text.clone()),
                    )
                {
                    self.app.ui.notify(msg);
                }
            }
            Hit::ToggleSteps(idx) => {
                if let Some(target) = self.layout.steps_targets.get(idx) {
                    let ti = target.turn_index;
                    let chat = if ti < self.app.ui.history.len() {
                        &mut self.app.ui.history[ti]
                    } else {
                        &mut self.app.ui.chat
                    };
                    if let Some(si) = target.step_index {
                        if let Some(step) = chat.steps.get_mut(si) {
                            step.expanded = !step.expanded;
                        }
                    } else {
                        chat.steps_expanded = !chat.steps_expanded;
                        chat.steps_user_expanded = chat.steps_expanded;
                        if !chat.steps_expanded {
                            chat.steps_collapsed_at = Some(now);
                        }
                    }
                    self.app.ui.revision += 1;
                    self.app.dirty = true;
                }
            }
            Hit::Link(idx) => {
                if let Some(target) = self.layout.link_targets.get(idx)
                    && self
                        .pressed_link
                        .as_ref()
                        .is_some_and(|(url, _)| *url == target.url)
                    && let Err(msg) = self.app.opener.open(&target.url)
                {
                    self.app.ui.notify(msg);
                }
            }
            Hit::Pip => self.app.ui.click_pip(now),
            Hit::Model => {
                self.app.close_tools();
                self.app.ui.quick_picker_open = false;
                self.app.ui.quick_picker_idx = 0;
                if self.app.ui.picker.open {
                    self.app.ui.picker.open = false
                } else {
                    self.app.open_picker()
                }
            }
            Hit::Refresh if !self.app.ui.refreshing => self.app.discover(),
            Hit::QuickPrompt(index) => self.insert_quick_prompt(index, now),
            Hit::Family(row) => {
                let p = &mut self.app.ui.picker;
                let index = p.first + row;
                if index < p.groups.len() {
                    p.select(index);
                    p.right = true;
                    if p.groups[index].len() == 1 {
                        self.app.choose(0)
                    }
                }
            }
            Hit::Level(i) => self.app.choose(self.app.ui.picker.first_level() + i),
            Hit::Close => {
                if self.app.config.close_hides {
                    self.dismiss(now);
                } else {
                    self.request_quit(now);
                }
            }
            Hit::Details => self.app.ui.toggle_details(),
            Hit::Send if self.app.ui.chat.waiting => {
                self.app.cancel_turn();
            }
            Hit::Send => {
                self.app.submit(now);
            }
            _ => {}
        }
    }
}
