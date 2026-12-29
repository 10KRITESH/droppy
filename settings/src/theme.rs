use gpui_kit::{
    App, Hsla, Window,
    component::{Theme, ThemeMode},
    px, rgb,
};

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
    Theme::update(cx, |theme| {
        theme.font_size = px(14.);
        theme.radius = px(8.);
        if !mode.is_dark() {
            return;
        }
        let c = &mut theme.colors;
        // Neutral cool-charcoal layers (no saturated navy cast).
        c.background = hex(0x141517);
        c.foreground = hex(0xedeff2);
        c.sidebar = hex(0x101113);
        c.sidebar_foreground = hex(0xa8aeb8);
        c.sidebar_accent = hex(0x23262b);
        c.sidebar_accent_foreground = hex(0xf5f6f8);
        c.sidebar_border = hex(0x222429);
        c.sidebar_primary = hex(0xedeff2);
        c.sidebar_primary_foreground = hex(0x111214);
        c.group_box = hex(0x1a1c20);
        c.group_box_foreground = hex(0xedeff2);
        c.muted = hex(0x1e2025);
        c.muted_foreground = hex(0x8a909b);
        c.border = hex(0x272a30);
        // One restrained Pip-derived accent reserved for primary commits and state.
        c.primary = hex(0x6ab3d6);
        c.ring = c.primary;
        c.primary_foreground = hex(0x0d1216);
        c.primary_hover = hex(0x82c3e2);
        c.primary_active = hex(0x55a0c4);
        c.accent = hex(0x25282e);
        c.accent_foreground = hex(0xedeff2);
        c.secondary = hex(0x202227);
        c.secondary_foreground = hex(0xd8dce3);
        c.secondary_hover = hex(0x282b31);
        c.secondary_active = hex(0x31353d);
        c.warning = hex(0xdca95a);
        c.warning_foreground = hex(0x1a1409);
        c.warning_hover = hex(0xe6ba76);
        c.warning_active = hex(0xc79344);
        c.danger = hex(0xd96b6b);
        c.success = hex(0x62b58b);
    });

    cx.set_reduce_motion(prefs.reduced_motion);
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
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
                if contrast(color, ink) >= 4.5 && contrast(color, c.group_box) >= 3.0 {
                    break;
                }
                color.l = (color.l + if mode.is_dark() { 0.05 } else { -0.05 }).clamp(0., 1.);
            }
            c.primary = color;
            c.primary_foreground = ink;
            c.primary_hover = color.blend(highlight.opacity(0.05));
            c.primary_active = color.blend(highlight.opacity(0.1));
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
    });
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
