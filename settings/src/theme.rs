use gpui_kit::{
    App, Hsla,
    component::{Theme, ThemeMode},
    px, rgb,
};

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Restrained neutral obsidian-graphite palette applied through `Theme::update`
/// so `colors`, `tokens`, and `gpui-base` projections stay in sync everywhere.
pub fn apply_graphite(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.font_size = px(14.);
        theme.radius = px(8.);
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
}
