use super::*;

fn init_compose_state() -> Option<xkb::compose::State> {
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let user_locale = std::env::var_os("LC_ALL")
        .or_else(|| std::env::var_os("LC_CTYPE"))
        .or_else(|| std::env::var_os("LANG"));
    let mut table = None;
    for loc in [
        user_locale.as_deref(),
        Some(std::ffi::OsStr::new("en_US.UTF-8")),
        Some(std::ffi::OsStr::new("C")),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(t) =
            xkb::compose::Table::new_from_locale(&ctx, loc, xkb::compose::COMPILE_NO_FLAGS)
        {
            table = Some(t);
            break;
        }
    }
    Some(xkb::compose::State::new(
        &table?,
        xkb::compose::STATE_NO_FLAGS,
    ))
}

fn read_keymap(file: File, size: u32) -> Option<xkb::State> {
    if !(2..16 * 1024 * 1024).contains(&size) {
        return None;
    }
    let mut bytes = vec![0; size as usize - 1];
    file.read_exact_at(&mut bytes, 0).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_string(
        &ctx,
        String::from_utf8(bytes).ok()?,
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    Some(xkb::State::new(&map))
}
pub(super) fn scroll_lines(accum: &mut f64, value: f64) -> isize {
    if !value.is_finite() || value == 0. {
        return 0;
    }
    *accum += value;
    if !accum.is_finite() {
        *accum = 0.;
        return 0;
    }
    // Accumulate fractional touchpad/smooth-wheel deltas (~10 units per line).
    let lines = (*accum / 10.).trunc() as isize;
    // Drain all whole lines and clamp the emitted step to avoid delayed ghost scrolling.
    if lines != 0 {
        *accum -= lines as f64 * 10.;
    }
    lines.clamp(-6, 6)
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        ev: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_keyboard::Event::*;
        match ev {
            Keymap {
                fd,
                size,
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            } => {
                st.repeat = None;
                st.keyboard = read_keymap(File::from(fd), size);
                st.compose = st.keyboard.as_ref().and_then(|_| init_compose_state());
            }
            Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                st.repeat = None;
                if let Some(k) = &mut st.keyboard {
                    k.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            RepeatInfo { rate, delay } => {
                st.period = (rate > 0).then(|| Duration::from_secs_f64(1. / rate.min(100) as f64));
                st.repeat_delay = Duration::from_millis(delay.max(0) as u64);
            }
            Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                let repeat = st.period.is_some() && st.can_repeat(key);
                st.press(key);
                st.repeat = repeat.then(|| (key, Instant::now() + st.repeat_delay));
            }
            Key { key, .. } if st.repeat.is_some_and(|v| v.0 == key) => st.repeat = None,
            Enter { .. } => {
                st.app.ui.sync_focus_glow(true, Instant::now());
                st.app.dirty = true;
            }
            Leave { .. } => {
                st.app.ui.keyboard_focus = Hit::None;
                st.app.ui.approval_focus = Hit::None;
                st.repeat = None;
                if let Some(c) = &mut st.compose {
                    c.reset();
                }
                st.app.ui.sync_focus_glow(false, Instant::now());
                st.app.dirty = true;
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_pointer::WlPointer,
        ev: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::Event::*;
        match ev {
            Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                st.devices.serial = Some(serial);
                st.motion(surface_x, surface_y);
                st.refresh_cursor();
            }
            Motion {
                surface_x,
                surface_y,
                ..
            } => st.motion(surface_x, surface_y),
            Leave { .. } => {
                st.reset_pointer_interaction();
            }
            AxisValue120 {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value120,
            } => {
                st.saw_value120 = true;
                st.pending_axis = None;
                // 120 units = 1 wheel detent (~30 legacy scroll units = 3 lines).
                let lines = scroll_lines(&mut st.scroll_accum, value120 as f64 / 4.);
                if lines != 0 {
                    st.scroll(lines);
                }
            }
            Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } if !st.saw_value120 => {
                // Defer legacy Axis until Frame so an AxisValue120 arriving later
                // in the same pointer frame supersedes it without double-scrolling.
                st.pending_axis = Some(st.pending_axis.unwrap_or(0.) + value);
            }
            AxisStop {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                ..
            } => {
                st.scroll_accum = 0.;
                st.pending_axis = None;
            }
            Frame => {
                if !st.saw_value120
                    && let Some(value) = st.pending_axis.take()
                {
                    let lines = scroll_lines(&mut st.scroll_accum, value);
                    if lines != 0 {
                        st.scroll(lines);
                    }
                }
                st.saw_value120 = false;
                st.pending_axis = None;
            }
            Button {
                button: 0x110,
                state: WEnum::Value(state),
                ..
            } => st.click(state == wl_pointer::ButtonState::Pressed),
            Button {
                button: 0x112,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => st.middle_click_paste(),
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        st: &mut Self,
        seat: &wl_seat::WlSeat,
        ev: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = ev
        {
            let pointer_removed = {
                let d = &mut st.devices;
                if c.contains(wl_seat::Capability::Keyboard) {
                    d.keys.get_or_insert_with(|| seat.get_keyboard(q, ()));
                } else if let Some(keys) = d.keys.take() {
                    keys.release();
                    st.repeat = None;
                    st.keyboard = None;
                }
                if c.contains(wl_seat::Capability::Pointer) {
                    if d.pointer.is_none() {
                        let pointer = seat.get_pointer(q, ());
                        d.cursor = d.manager.as_ref().map(|m| m.get_pointer(&pointer, q, ()));
                        d.pointer = Some(pointer);
                    }
                    false
                } else if let Some(pointer) = d.pointer.take() {
                    if let Some(cursor) = d.cursor.take() {
                        cursor.destroy()
                    }
                    pointer.release();
                    true
                } else {
                    false
                }
            };
            if pointer_removed {
                st.reset_pointer_interaction();
            }
        }
    }
}
impl Dispatch<layer::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        st: &mut Self,
        p: &layer::ZwlrLayerSurfaceV1,
        ev: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            layer::Event::Configure { serial, .. } => {
                p.ack_configure(serial);
                st.configured = true;
                st.unconfigured_closes = 0;
                st.app.dirty = true;
            }
            layer::Event::Closed => st.view_closed = true,
            _ => {}
        }
    }
}
impl Dispatch<wl_callback::WlCallback, u64> for State {
    fn event(
        st: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        cb_gen: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if *cb_gen == st.frame_gen {
            st.frame = false;
            st.app.dirty = true;
        }
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore cm::WpCursorShapeManagerV1);
delegate_noop!(State: ignore cursor::WpCursorShapeDeviceV1);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);

delegate_noop!(State:ignore GrabManager);
impl Dispatch<grab::HyprlandFocusGrabV1, u64> for State {
    fn event(
        st: &mut Self,
        _: &grab::HyprlandFocusGrabV1,
        _: grab::Event,
        grab_gen: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        st.on_focus_grab_cleared(*grab_gen, Instant::now());
    }
}
