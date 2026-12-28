use super::*;
use crate::wallpaper::{material_card, wallpaper_thumb};

const MATERIALS: [(Material, &str); 5] = [
    (Material::Frost, "Frost"),
    (Material::Clear, "Clear"),
    (Material::Smoke, "Smoke"),
    (Material::Opal, "Opal"),
    (Material::Solid, "Solid"),
];

const MAX_PRESETS: usize = 12;

fn starter_looks() -> [(&'static str, &'static str, Appearance); 3] {
    [
        (
            "Quiet Graphite",
            "Smoke · 82%",
            Appearance {
                material: Material::Smoke,
                opacity: 82,
                blur: 18,
                border_opacity: 75,
                ..Appearance::default()
            },
        ),
        (
            "Airy Clear",
            "Clear · 40%",
            Appearance {
                material: Material::Clear,
                opacity: 40,
                blur: 14,
                border_opacity: 85,
                ..Appearance::default()
            },
        ),
        (
            "Daylight Frost",
            "Frost · 76%",
            Appearance {
                material: Material::Frost,
                opacity: 76,
                blur: 20,
                border_opacity: 90,
                ..Appearance::default()
            },
        ),
    ]
}

fn anchor_label(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::Top => "Top",
        Anchor::Center => "Center",
        Anchor::Bottom => "Bottom",
    }
}

fn material_label(material: Material) -> &'static str {
    MATERIALS
        .iter()
        .find(|(m, _)| *m == material)
        .map_or("Clear", |(_, name)| *name)
}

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
        let ring = theme.ring;
        let mut preview_stage = div()
            .relative()
            .w_full()
            .h(px(232.)) // Matches the 760x232 synthetic preview wallpaper raster.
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

        let mut wallpaper_row = h_flex().gap_1p5();
        for (idx, name) in WALLPAPERS {
            let active = self.wallpaper == idx;
            wallpaper_row = wallpaper_row.child(
                h_flex()
                    .id(("wallpaper", idx))
                    .tab_index(0)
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
                    .focus_visible(move |s| s.border_color(ring))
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
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            if s.wallpaper != idx {
                                s.wallpaper = idx;
                                s.refresh(cx);
                            }
                        }
                    }))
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

        let mut material_row = h_flex().gap_2();
        for (idx, (material, name)) in MATERIALS.into_iter().enumerate() {
            let active = a.material == material;
            material_row = material_row.child(
                v_flex()
                    .id(("material", idx))
                    .tab_index(0)
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .p_1p5()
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
                    .focus_visible(move |s| s.border_color(ring))
                    .child(
                        div()
                            .w_full()
                            .h(px(48.))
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
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            if s.appearance_ref().material != material {
                                s.push_undo();
                                s.appearance().material = material;
                                s.refresh(cx);
                            }
                        }
                    }))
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
                    .tab_index(0)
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
                    .focus_visible(move |s| s.border_color(ring))
                    .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                    .child(div().size_4().rounded_full().bg(rgb(color)))
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            if s.appearance_ref().accent.as_deref() != Some(hex) {
                                s.push_undo();
                                s.appearance().accent = Some(hex.to_owned());
                                s.refresh(cx);
                            }
                        }
                    }))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.appearance_ref().accent.as_deref() != Some(hex) {
                            s.push_undo();
                            s.appearance().accent = Some(hex.to_owned());
                            s.refresh(cx);
                        }
                    })),
            );
        }

        let opacity_badge = if a.high_contrast || a.material == Material::Solid || a.opacity >= 70 {
            Tag::secondary().outline().small().child("High opacity")
        } else if a.opacity >= 35 {
            Tag::secondary().outline().small().child("Standard")
        } else {
            Tag::warning().outline().small().child("Low opacity")
        };

        let mut starter_row = h_flex().gap_2().flex_wrap().px_3p5().py_2p5();
        for (idx, (name, meta, look)) in starter_looks().into_iter().enumerate() {
            let active = self.draft.appearance.as_ref() == Some(&look);
            let look_key = look.clone();
            starter_row = starter_row.child(
                h_flex()
                    .id(("starter-look", idx))
                    .tab_index(0)
                    .gap_1p5()
                    .h_7()
                    .px_3()
                    .rounded_full()
                    .border_1()
                    .text_xs()
                    .when(active, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.foreground.opacity(0.4))
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, |d| {
                        d.bg(theme.muted.opacity(0.45))
                            .border_color(theme.border)
                            .text_color(theme.foreground)
                            .hover(|d| d.bg(theme.muted))
                    })
                    .focus_visible(move |s| s.border_color(ring))
                    .child(name)
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .font_weight(FontWeight::NORMAL)
                            .child(meta),
                    )
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            s.push_undo();
                            s.draft.appearance = Some(look_key.clone());
                            s.sync_controls(window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.push_undo();
                        s.draft.appearance = Some(look.clone());
                        s.sync_controls(window, cx);
                    })),
            );
        }

        let preset_input = self.preset_name.read(cx).value();
        let preset_trimmed = preset_input.trim();
        let preset_candidate = AppearancePreset {
            name: preset_trimmed.to_owned(),
            appearance: a.clone(),
        };
        let preset_duplicate = !preset_trimmed.is_empty()
            && self
                .draft
                .presets
                .iter()
                .any(|p| p.name.trim().eq_ignore_ascii_case(preset_trimmed));
        let presets_full = self.draft.presets.len() >= MAX_PRESETS;
        let can_save_preset = !presets_full && !preset_duplicate && preset_candidate.valid();

        let mut presets_group = surface_group(cx)
            .child(starter_row)
            .child(pages::divider(cx))
            .child(
                h_flex()
                    .gap_2()
                    .px_3p5()
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.preset_name).cleanable(true)),
                    )
                    .child(
                        Button::new("save-preset")
                            .primary()
                            .small()
                            .label("Save current")
                            .disabled(!can_save_preset)
                            .on_click(cx.listener(|s, _, window, cx| {
                                let name = s.preset_name.read(cx).value().trim().to_owned();
                                let candidate = AppearancePreset {
                                    name,
                                    appearance: s.appearance_ref(),
                                };
                                if s.draft.presets.len() >= MAX_PRESETS
                                    || !candidate.valid()
                                    || s.draft.presets.iter().any(|p| {
                                        p.name.trim().eq_ignore_ascii_case(&candidate.name)
                                    })
                                {
                                    return;
                                }
                                s.push_undo();
                                s.draft.presets.push(candidate);
                                s.preset_name
                                    .update(cx, |i, cx| i.set_value("", window, cx));
                                cx.notify();
                            })),
                    ),
            );
        for (idx, preset) in self.draft.presets.iter().enumerate() {
            presets_group = presets_group.child(pages::divider(cx));
            let name_owned = preset.name.clone();
            let look_owned = preset.appearance.clone();
            let meta = format!(
                "{} · {}% · {}",
                material_label(preset.appearance.material),
                preset.appearance.opacity,
                anchor_label(preset.appearance.anchor),
            );
            let apply_id: ElementId =
                ElementId::Name(format!("apply-preset:{idx}:{name_owned}").into());
            let remove_id: ElementId =
                ElementId::Name(format!("remove-preset:{idx}:{name_owned}").into());
            presets_group = presets_group.child(
                h_flex()
                    .min_h_10()
                    .px_3p5()
                    .py_1p5()
                    .gap_2p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .truncate()
                                    .child(name_owned.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .flex_none()
                                    .child(meta),
                            ),
                    )
                    .child(
                        Button::new(apply_id)
                            .outline()
                            .xsmall()
                            .label("Apply")
                            .on_click(cx.listener(move |s, _, window, cx| {
                                s.push_undo();
                                s.draft.appearance = Some(look_owned.clone());
                                s.sync_controls(window, cx);
                            })),
                    )
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .xsmall()
                            .label("Remove")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if s.draft
                                    .presets
                                    .get(idx)
                                    .is_some_and(|p| p.name == name_owned)
                                {
                                    s.push_undo();
                                    s.draft.presets.remove(idx);
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }

        let preset_note = if presets_full {
            Some("Maximum of 12 presets saved. Remove one to add another.")
        } else if preset_duplicate {
            Some("A preset with this name already exists.")
        } else {
            None
        };

        let opacity_disabled = a.high_contrast || a.material == Material::Solid;
        let opacity_desc = if a.high_contrast {
            Some("Overridden to 100% by High contrast.")
        } else if a.material == Material::Solid {
            Some("Overridden to 100% by Solid material.")
        } else {
            Some("Readability depends on the background behind blur.")
        };

        let glass = surface_group(cx)
            .child(self.slider_row_opts(
                SliderId::Opacity,
                "Opacity",
                opacity_desc,
                Some(opacity_badge),
                opacity_disabled,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::Blur,
                "Sample blur",
                Some("Blurs the synthetic preview only — Hyprland controls real overlay blur."),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::CornerRadius, "Corner radius", cx))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::Shadow, "Shadow", cx))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::BorderOpacity,
                "Border opacity",
                Some("Strength of the outer hairline rim."),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::PanelWidth, "Panel width", cx));

        let (margin_label, margin_desc, margin_disabled) = match a.anchor {
            Anchor::Top => ("Top margin", "Distance below the top screen edge.", false),
            Anchor::Bottom => (
                "Bottom margin",
                "Distance above the bottom screen edge.",
                false,
            ),
            Anchor::Center => ("Edge margin", "Unused when anchored to Center.", true),
        };

        let motion = surface_group(cx)
            .child(pages::row_item(
                cx,
                "Anchor",
                Some("Vertical position of the overlay on the active monitor."),
                self.segmented(
                    "panel-anchor",
                    &[
                        ("Top", Anchor::Top),
                        ("Center", Anchor::Center),
                        ("Bottom", Anchor::Bottom),
                    ],
                    a.anchor,
                    |s, anchor, cx| {
                        if s.appearance_ref().anchor != anchor {
                            s.push_undo();
                            s.appearance().anchor = anchor;
                            s.refresh(cx);
                        }
                    },
                    cx,
                ),
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::TopMargin,
                margin_label,
                Some(margin_desc),
                None,
                margin_disabled,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::AnimationSpeed,
                "Animation duration",
                Some(if a.reduce_motion {
                    "Overridden to 0% by Reduce motion."
                } else {
                    "Duration multiplier — lower is faster; 0% disables transitions."
                }),
                None,
                a.reduce_motion,
                cx,
            ));

        let accent_group = surface_group(cx)
            .child(self.toggle_row(
                "follow-ryoku-colors",
                "Follow Ryoku colors",
                "Uses the active Ryoku palette when no custom accent is picked.",
                a.follow_ryoku_colors,
                |s, v| s.appearance().follow_ryoku_colors = v,
                cx,
            ))
            .child(pages::divider(cx))
            .child(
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
                                        .label("Reset appearance")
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
                    .child(
                        h_flex()
                            .justify_between()
                            .child(section_title(cx, "Presets"))
                            .child(hint(
                                cx,
                                format!("{} / {} saved", self.draft.presets.len(), MAX_PRESETS),
                            )),
                    )
                    .child(presets_group)
                    .when_some(preset_note, |d, msg| d.child(hint(cx, msg))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Placement and motion"))
                    .child(motion),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section_title(cx, "Accent"))
                    .child(accent_group),
            )
    }
}
