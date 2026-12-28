use super::*;
use crate::wallpaper::{material_card, wallpaper_thumb};

const MATERIALS: [(Material, &str); 4] = [
    (Material::Frost, "Frost"),
    (Material::Clear, "Clear"),
    (Material::Smoke, "Smoke"),
    (Material::Opal, "Opal"),
];

const WALLPAPERS: [(usize, &str); 3] = [(0, "Silk"), (1, "Sunrise"), (2, "Graphite")];

// Audited swatch data: literal colors depict the selectable accent presets.
const ACCENTS: [(&str, &str, u32); 6] = [
    ("Cyan", "#6ab3d6", 0x6ab3d6),
    ("Blue", "#7aa2f7", 0x7aa2f7),
    ("Violet", "#a78bfa", 0xa78bfa),
    ("Teal", "#5fb8a8", 0x5fb8a8),
    ("Rose", "#e07fa4", 0xe07fa4),
    ("Amber", "#dca95a", 0xdca95a),
];

impl Settings {
    pub(super) fn appearance_page(&self, a: Appearance, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let active_material = MATERIALS
            .iter()
            .find(|(m, _)| *m == a.material)
            .map_or("Clear", |(_, name)| *name);
        let mode_label = if self.expanded { "Expanded" } else { "Compact" };

        let mut preview_stage = div()
            .relative()
            .w_full()
            .h(px(216.)) // Matches the 760x216 synthetic preview wallpaper raster.
            .rounded(theme.radius)
            .overflow_hidden()
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .justify_center();

        if let Some(image) = &self.preview {
            preview_stage =
                preview_stage.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
        } else if let Some(err) = &self.preview_error {
            preview_stage = preview_stage.child(hint(cx, format!("Preview unavailable · {err}")));
        } else {
            preview_stage = preview_stage.child(hint(cx, "Rendering…"));
        }

        preview_stage = preview_stage.child(
            div().absolute().top_2p5().right_2p5().child(
                Tag::secondary()
                    .outline()
                    .small()
                    .child(format!("{active_material} · {mode_label}")),
            ),
        );

        let mut wallpaper_row = h_flex().gap_1p5();
        for (idx, name) in WALLPAPERS {
            let active = self.wallpaper == idx;
            wallpaper_row = wallpaper_row.child(
                h_flex()
                    .id(("wallpaper", idx))
                    .gap_2()
                    .h_7()
                    .px_2()
                    .rounded(theme.radius)
                    .border_1()
                    .text_xs()
                    .when(active, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.foreground.opacity(0.35))
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, |d| {
                        d.bg(theme.group_box)
                            .border_color(theme.border)
                            .text_color(theme.muted_foreground)
                            .hover(|d| d.bg(theme.muted).text_color(theme.foreground))
                    })
                    .child(
                        div()
                            .w(px(24.))
                            .h(px(15.))
                            .rounded_sm()
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                img(wallpaper_thumb(idx))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(name)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.wallpaper != idx {
                            s.wallpaper = idx;
                            s.refresh(cx);
                        }
                    })),
            );
        }

        let mode_row = self.segmented(
            "preview-mode",
            &[("Compact", false), ("Expanded", true)],
            self.expanded,
            |s, val, cx| {
                if s.expanded != val {
                    s.expanded = val;
                    s.refresh(cx);
                }
            },
            cx,
        );

        let mut material_row = h_flex().gap_2p5();
        for (idx, (material, name)) in MATERIALS.into_iter().enumerate() {
            let active = a.material == material;
            material_row = material_row.child(
                v_flex()
                    .id(("material", idx))
                    .flex_1()
                    .gap_2()
                    .p_2()
                    .rounded(theme.radius)
                    .border_1()
                    .when(active, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.foreground.opacity(0.45))
                    })
                    .when(!active, |d| {
                        d.bg(theme.group_box)
                            .border_color(theme.border)
                            .hover(|d| d.bg(theme.muted))
                    })
                    .child(
                        div()
                            .w_full()
                            .h(px(56.))
                            .rounded_md()
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                img(material_card(self.wallpaper, material))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .px_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if active {
                                        theme.foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(name),
                            )
                            .when(active, |d| {
                                d.child(div().size_1p5().rounded_full().bg(theme.primary))
                            }),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.appearance_ref().material != material {
                            s.push_undo();
                            s.appearance().material = material;
                            s.refresh(cx);
                        }
                    })),
            );
        }

        let mut accent_row = h_flex().gap_2().child(
            Button::new("accent-system")
                .xsmall()
                .label("System")
                .when(a.accent.is_none(), |b| b.primary())
                .when(a.accent.is_some(), |b| b.ghost())
                .on_click(cx.listener(|s, _, _, cx| {
                    if s.appearance_ref().accent.is_some() {
                        s.push_undo();
                        s.appearance().accent = None;
                        s.refresh(cx);
                    }
                })),
        );
        for (idx, (name, hex, color)) in ACCENTS.into_iter().enumerate() {
            let active = a
                .accent
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(hex));
            accent_row = accent_row.child(
                div()
                    .id(("accent", idx))
                    .size_6()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_2()
                    .when(active, |d| d.border_color(theme.foreground))
                    .when(!active, |d| {
                        d.border_color(theme.group_box)
                            .hover(|d| d.border_color(theme.muted_foreground))
                    })
                    .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                    .child(div().size_4().rounded_full().bg(rgb(color)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.appearance_ref().accent.as_deref() != Some(hex) {
                            s.push_undo();
                            s.appearance().accent = Some(hex.to_owned());
                            s.refresh(cx);
                        }
                    })),
            );
        }

        let readable_badge = if a.high_contrast || a.opacity >= 35 {
            Tag::success().outline().small().child("Good")
        } else {
            Tag::warning().outline().small().child("Low")
        };

        let glass = surface_group(cx)
            .child(
                self.slider_row_opts(
                    SliderId::Opacity,
                    "Opacity",
                    a.high_contrast
                        .then_some("Overridden to 100% by High contrast."),
                    Some(readable_badge),
                    a.high_contrast,
                    cx,
                ),
            )
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::Blur,
                "Preview blur",
                Some("Simulated here only; Hyprland controls live blur."),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::CornerRadius, "Corner radius", cx))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::Shadow, "Shadow", cx));

        let motion = surface_group(cx)
            .child(self.slider_row_opts(
                SliderId::TopMargin,
                "Top margin",
                Some("Adds space below the top edge above 16 px."),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(
                self.slider_row_opts(
                    SliderId::AnimationSpeed,
                    "Animation speed",
                    a.reduce_motion
                        .then_some("Overridden to 0% by Reduce motion."),
                    None,
                    a.reduce_motion,
                    cx,
                ),
            );

        v_flex()
            .gap_4()
            .child(preview_stage)
            .child(
                h_flex()
                    .justify_between()
                    .child(wallpaper_row)
                    .child(mode_row),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(section_title(cx, "Material"))
                            .when(self.draft.appearance.is_some(), |d| {
                                d.child(
                                    Button::new("reset-appearance")
                                        .ghost()
                                        .xsmall()
                                        .label("Use system theme")
                                        .on_click(cx.listener(|s, _, window, cx| {
                                            s.push_undo();
                                            s.draft.appearance = None;
                                            s.sync_controls(window, cx);
                                        })),
                                )
                            }),
                    )
                    .child(material_row),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Surface"))
                    .child(glass),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Placement and motion"))
                    .child(motion),
            )
            .child(
                v_flex().gap_2().child(section_title(cx, "Accent")).child(
                    surface_group(cx).child(
                        h_flex()
                            .justify_between()
                            .min_h_12()
                            .px_4()
                            .py_2p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child("Accent color"),
                            )
                            .child(accent_row),
                    ),
                ),
            )
    }
}
