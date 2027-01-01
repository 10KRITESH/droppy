use gpui_kit::{
    App, Hsla, Window,
    component::{Theme, ThemeMode},
    px, rgb,
};

// Root resolves rem-based typography, spacing and control sizes from FONT_PX.
// Keep physical boundaries and application window constraints in logical px.
pub(crate) const FONT_PX: f32 = 14.;
pub(crate) const RADIUS_PX: f32 = 8.;
pub(crate) const HAIRLINE_PX: f32 = 1.;
pub(crate) const SIDEBAR_REM: f32 = 15.5;
pub(crate) const CONTENT_REM: f32 = 60.;
pub(crate) const CHROME_REM: f32 = 3.75;
pub(crate) const MIN_WINDOW: (f32, f32) = (940., 660.);
pub(crate) const DEFAULT_WINDOW: (f32, f32) = (1280., 860.);

const TEXT_CONTRAST: f32 = 4.5;
const CONTROL_CONTRAST: f32 = 3.;

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Restrained neutral obsidian-graphite palette applied through `Theme::update`
/// so `colors`, `tokens`, and `gpui-base` projections stay in sync everywhere.
fn sync(window: &mut Window, cx: &mut App, prefs: Preferences) {
    let mode = ThemeMode::from(window.appearance());
    apply(mode, cx, prefs);
}

fn apply(mode: ThemeMode, cx: &mut App, prefs: Preferences) {
    Theme::change(mode, None, cx);
    cx.set_reduce_motion(prefs.reduced_motion);
    Theme::update(cx, |theme| {
        theme.font_size = px(FONT_PX);
        theme.radius = px(RADIUS_PX);
        let c = &mut theme.colors;
        if mode.is_dark() {
            // Sculptural monochrome elevation ladder matching Direction 1:
            // sidebar #0f1013 -> canvas #141518 -> card #1a1b20 -> raised #2a2c34.
            c.background = hex(0x141518);
            c.foreground = hex(0xf0f1f5);
            c.sidebar = hex(0x0f1013);
            c.sidebar_foreground = hex(0x9ca1ad);
            c.sidebar_accent = hex(0x23252c);
            c.sidebar_accent_foreground = hex(0xf5f6f8);
            c.sidebar_border = hex(0x22242a);
            c.sidebar_primary = hex(0xe8eaef);
            c.sidebar_primary_foreground = hex(0x101114);
            c.group_box = hex(0x1a1b20);
            c.group_box_foreground = hex(0xf0f1f5);
            c.muted = hex(0x1e2026);
            c.muted_foreground = hex(0xa6acb8);
            c.border = hex(0x262830);
            // Unified calm silver/off-white accent for sliders, active dots & Apply.
            c.primary = hex(0xe4e6ec);
            c.ring = hex(0xcfd3dc);
            c.primary_foreground = hex(0x111216);
            c.primary_hover = hex(0xf4f5f8);
            c.primary_active = hex(0xd0d3db);
            c.accent = hex(0x252830);
            c.accent_foreground = hex(0xf0f1f5);
            c.secondary = hex(0x2a2c34);
            c.secondary_foreground = hex(0xe4e6ec);
            c.secondary_hover = hex(0x32353f);
            c.secondary_active = hex(0x3a3d47);
            c.warning = hex(0xdca95a);
            c.warning_foreground = hex(0x1a1409);
            c.warning_hover = hex(0xe6ba76);
            c.warning_active = hex(0xc79344);
            c.danger = hex(0xd96b6b);
            c.danger_foreground = hex(0x160a0a);
            c.danger_hover = hex(0xe38484);
            c.danger_active = hex(0xc65a5a);
            c.success = hex(0x62b58b);
            c.success_foreground = hex(0x08160f);
            c.success_hover = hex(0x7cc4a0);
            c.success_active = hex(0x4e9f76);
            c.info = hex(0xd0d4de);
            c.info_foreground = hex(0x111216);
            c.info_hover = c.primary_hover;
            c.info_active = c.primary_active;
        } else {
            // Native light-muted and warning colors fall below 4.5:1 on cards.
            c.muted_foreground = hex(0x5c5c5c);
            c.ring = c.primary;
            c.warning = hex(0x98600b);
            c.warning_foreground = hex(0xffffff);
            c.danger = hex(0xb83838);
            c.danger_foreground = hex(0xffffff);
            c.success = hex(0x1f7a4d);
            c.success_foreground = hex(0xffffff);
            c.info = hex(0x1a6b94);
            c.info_foreground = hex(0xffffff);
            // Derive every light action state from its semantic base. GPUI's
            // default bright hover colors lose contrast with our white ink.
            (c.warning_hover, c.warning_active) = action_states(c.warning, hex(0));
            (c.danger_hover, c.danger_active) = action_states(c.danger, hex(0));
            (c.success_hover, c.success_active) = action_states(c.success, hex(0));
            (c.info_hover, c.info_active) = action_states(c.info, hex(0));
        }
        if let Some(accent) = prefs.accent {
            // Keep text and control outlines legible even for extreme desktop accents.
            let mut color = accent;
            let ink = if mode.is_dark() {
                hex(0)
            } else {
                hex(0xffffff)
            };
            let highlight = if mode.is_dark() {
                hex(0xffffff)
            } else {
                hex(0)
            };
            for _ in 0..20 {
                if contrast(color, ink) >= TEXT_CONTRAST
                    && contrast(color, c.group_box) >= CONTROL_CONTRAST
                    && contrast(color, c.secondary_active) >= CONTROL_CONTRAST
                {
                    break;
                }
                color.l = (color.l + if mode.is_dark() { 0.05 } else { -0.05 }).clamp(0., 1.);
            }
            c.primary = color;
            c.primary_foreground = ink;
            // Black-on-black and white-on-white blends otherwise give no
            // pointer feedback. Near the limit, tint toward the label instead.
            let tint = if contrast(color, highlight) < 1.5 {
                ink
            } else {
                highlight
            };
            (c.primary_hover, c.primary_active) = action_states(color, tint);
            c.ring = color;
        }
        if prefs.high_contrast {
            let ink = if mode.is_dark() {
                hex(0xffffff)
            } else {
                hex(0)
            };
            c.foreground = ink;
            c.group_box_foreground = ink;
            c.sidebar_foreground = ink;
            c.muted_foreground = ink;
            c.border = ink;
            c.input = ink;
            c.ring = ink;
        }
        // Kit resolves role fallbacks only when loading a theme file. Keep
        // native button and slider tokens in step after portal overrides.
        c.slider_bar = c.primary;
        c.button_primary = c.primary;
        c.button_primary_foreground = c.primary_foreground;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_secondary = c.secondary;
        c.button_secondary_foreground = c.secondary_foreground;
        c.button_secondary_hover = c.secondary_hover;
        c.button_secondary_active = c.secondary_active;
        c.button_success = c.success;
        c.button_success_foreground = c.success_foreground;
        c.button_success_hover = c.success_hover;
        c.button_success_active = c.success_active;
        c.button_danger = c.danger;
        c.button_danger_foreground = c.danger_foreground;
        c.button_danger_hover = c.danger_hover;
        c.button_danger_active = c.danger_active;
        c.button_warning = c.warning;
        c.button_warning_foreground = c.warning_foreground;
        c.button_warning_hover = c.warning_hover;
        c.button_warning_active = c.warning_active;
        c.button_info = c.info;
        c.button_info_foreground = c.info_foreground;
        c.button_info_hover = c.info_hover;
        c.button_info_active = c.info_active;
    });
}

fn action_states(base: Hsla, tint: Hsla) -> (Hsla, Hsla) {
    (
        base.blend(tint.opacity(0.05)),
        base.blend(tint.opacity(0.10)),
    )
}

fn contrast(a: Hsla, b: Hsla) -> f32 {
    fn luminance(color: Hsla) -> f32 {
        let rgb = color.to_rgb();
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    }
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[derive(Clone, Copy, Default)]
struct Preferences {
    accent: Option<Hsla>,
    high_contrast: bool,
    reduced_motion: bool,
}

// GPUI delivers the window mode. The other Linux preferences are optional
// portal keys and can change independently of light/dark mode.
pub fn follow_desktop(window: &mut Window, cx: &mut App) {
    use ashpd::desktop::settings::{APPEARANCE_NAMESPACE, Contrast, ReducedMotion, Settings};
    use futures_lite::StreamExt;
    use std::{cell::Cell, rc::Rc};

    let current = Rc::new(Cell::new(Preferences::default()));
    sync(window, cx, current.get());
    let cached = current.clone();
    window
        .observe_window_appearance(move |window, cx| sync(window, cx, cached.get()))
        .detach();
    window
        .spawn(cx, async move |cx| {
            let Ok(portal) = Settings::new().await else {
                return;
            };
            let mut events = portal.receive_setting_changed().await.ok();
            loop {
                let accent = portal.accent_color().await.ok().and_then(|color| {
                    let [r, g, b] = [color.red(), color.green(), color.blue()];
                    [r, g, b].iter().all(|v| (0.0..=1.0).contains(v)).then(|| {
                        gpui_kit::Rgba {
                            r: r as f32,
                            g: g as f32,
                            b: b as f32,
                            a: 1.,
                        }
                        .into()
                    })
                });
                let prefs = Preferences {
                    accent,
                    high_contrast: matches!(portal.contrast().await, Ok(Contrast::High)),
                    reduced_motion: matches!(
                        portal.reduced_motion().await,
                        Ok(ReducedMotion::ReducedMotion)
                    ),
                };
                current.set(prefs);
                if cx.update(|window, cx| sync(window, cx, prefs)).is_err() {
                    break;
                }
                let Some(events) = events.as_mut() else { break };
                if events
                    .find(|event| event.namespace() == APPEARANCE_NAMESPACE)
                    .await
                    .is_none()
                {
                    break;
                }
            }
        })
        .detach();
}

#[cfg(all(test, feature = "driver"))]
#[gpui_kit::test]
fn desktop_preferences_apply_and_reset(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::component::ActiveTheme;
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            for accent in [0, 0xffffff, 0xff0000, 0x0088ff] {
                apply(
                    mode,
                    cx,
                    Preferences {
                        accent: Some(hex(accent)),
                        high_contrast: true,
                        reduced_motion: true,
                    },
                );
                let c = &cx.theme().colors;
                assert!(cx.reduce_motion());
                assert_eq!(cx.theme().is_dark(), mode.is_dark());
                assert_eq!(c.border, c.foreground);
                for bg in [c.primary, c.primary_hover, c.primary_active] {
                    assert!(contrast(bg, c.primary_foreground) >= 4.5);
                }
            }
            apply(mode, cx, Preferences::default());
            assert!(!cx.reduce_motion());
            assert_ne!(cx.theme().border, cx.theme().foreground);
        }
    });
}

#[cfg(all(test, feature = "driver"))]
#[gpui_kit::test]
fn choice_and_status_contrast_in_both_modes(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::component::ActiveTheme;
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            for accent in [
                None,
                Some(hex(0)),
                Some(hex(0xffffff)),
                Some(hex(0x00ffff)),
                Some(hex(0x773355)),
            ] {
                apply(
                    mode,
                    cx,
                    Preferences {
                        accent,
                        ..Preferences::default()
                    },
                );
                let theme = cx.theme();
                assert_eq!(theme.font_size, px(FONT_PX));
                assert_eq!(theme.radius, px(RADIUS_PX));
                let c = &theme.colors;
                let check = |name: &str, ink, bg, min| {
                    let ratio = contrast(ink, bg);
                    assert!(
                        ratio >= min,
                        "{mode:?} {name} {ink:?} on {bg:?} measured {ratio:.2}:1"
                    );
                };
                assert_eq!(theme.tokens.button_primary.color, c.primary);
                assert_eq!(theme.tokens.button_primary_hover.color, c.primary_hover);
                assert_eq!(theme.tokens.button_primary_active.color, c.primary_active);
                assert_eq!(theme.tokens.slider_bar.color, c.primary);
                assert_eq!(theme.tokens.button_warning_hover.color, c.warning_hover);
                assert_eq!(theme.tokens.button_danger_active.color, c.danger_active);
                assert_ne!(c.primary, c.primary_hover);
                assert_ne!(c.primary_hover, c.primary_active);
                for fill in [c.primary, c.primary_hover, c.primary_active] {
                    check("commit", c.primary_foreground, fill, TEXT_CONTRAST);
                }
                for surface in [
                    c.background,
                    c.group_box,
                    c.accent,
                    c.secondary_hover,
                    c.secondary_active,
                ] {
                    check("muted", c.muted_foreground, surface, TEXT_CONTRAST);
                    check("label", c.foreground, surface, TEXT_CONTRAST);
                    check("focus", c.ring, surface, CONTROL_CONTRAST);
                    check("selection", c.primary, surface, CONTROL_CONTRAST);
                }
                for (role, ink, fills) in [
                    (
                        "warning",
                        c.warning_foreground,
                        [c.warning, c.warning_hover, c.warning_active],
                    ),
                    (
                        "danger",
                        c.danger_foreground,
                        [c.danger, c.danger_hover, c.danger_active],
                    ),
                    (
                        "success",
                        c.success_foreground,
                        [c.success, c.success_hover, c.success_active],
                    ),
                    (
                        "info",
                        c.info_foreground,
                        [c.info, c.info_hover, c.info_active],
                    ),
                ] {
                    for surface in [c.background, c.group_box] {
                        check(role, fills[0], surface, TEXT_CONTRAST);
                    }
                    for fill in fills {
                        check(role, ink, fill, TEXT_CONTRAST);
                    }
                }
            }
        }
    });
}
