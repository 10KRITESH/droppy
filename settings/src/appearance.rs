use super::*;
use crate::config::MAX_PRESETS;

pub(super) const MATERIALS: [(Material, &str); 5] = [
    (Material::Frost, "Frost"),
    (Material::Clear, "Clear"),
    (Material::Smoke, "Smoke"),
    (Material::Opal, "Opal"),
    (Material::Solid, "Solid"),
];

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
    pub(super) fn save_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.inputs.preset_name.read(cx).value().trim().to_owned();
        let candidate = AppearancePreset {
            name,
            appearance: self.appearance_ref(),
        };
        if !candidate.valid() {
            return;
        }
        if let Some(idx) = self.editing_preset {
            let duplicate = self
                .draft
                .presets
                .iter()
                .enumerate()
                .any(|(i, p)| i != idx && p.name.trim().eq_ignore_ascii_case(&candidate.name));
            if duplicate || idx >= self.draft.presets.len() {
                return;
            }
            self.push_undo();
            self.draft.presets[idx] = candidate;
            self.editing_preset = None;
        } else {
            if self.draft.presets.len() >= MAX_PRESETS
                || self
                    .draft
                    .presets
                    .iter()
                    .any(|p| p.name.trim().eq_ignore_ascii_case(&candidate.name))
            {
                return;
            }
            self.push_undo();
            self.draft.presets.push(candidate);
        }
        self.inputs
            .preset_name
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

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

        if let Some(image) = &self.preview.preview {
            preview_stage =
                preview_stage.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
        } else if let Some(err) = &self.preview.preview_error {
            preview_stage = preview_stage.child(hint(cx, format!("Preview unavailable · {err}")));
        } else {
            preview_stage = preview_stage.child(hint(cx, "Rendering…"));
        }

        let mode_row = h_flex()
            .gap_3()
            .items_center()
            .child(self.segmented(
                "preview-mode",
                &[("Compact", false), ("Expanded", true)],
                self.preview.expanded,
                |s, val, cx| {
                    if s.preview.expanded != val {
                        s.preview.expanded = val;
                        s.refresh(cx);
                    }
                },
                cx,
            ))
            .child(self.segmented(
                "preview-wallpaper",
                &[("Dusk", 0usize), ("Ocean", 1usize), ("Warm", 2usize)],
                self.preview.wallpaper,
                |s, val, cx| {
                    if s.preview.wallpaper != val {
                        s.preview.wallpaper = val;
                        s.refresh(cx);
                    }
                },
                cx,
            ));

        let mut material_row = h_flex().gap_2();
        for (idx, (material, name)) in MATERIALS.into_iter().enumerate() {
            let active = a.material == material;
            material_row = material_row.child(
                v_flex()
                    .id(("material", idx))
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(name)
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
                            .h(rems(3.))
                            .rounded_md()
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.border)
                            .when_some(self.preview.cards.get(idx), |d, card| {
                                d.child(img(card.clone()).size_full().object_fit(ObjectFit::Cover))
                            }),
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
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if group_key(event, idx, MATERIALS.len(), window, cx) {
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
                    .role(Role::Button)
                    .aria_label(name)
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
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if group_key(event, idx, ACCENTS.len(), window, cx) {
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

        let starter_row = h_flex()
            .gap_2()
            .flex_wrap()
            .px_3p5()
            .py_2p5()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .flex_none()
                    .child("Quick start"),
            );
        let mut starter_row = starter_row;
        for (idx, (name, meta, look)) in starter_looks().into_iter().enumerate() {
            let active = self.draft.appearance.as_ref() == Some(&look);
            let look_key = look.clone();
            starter_row = starter_row.child(
                h_flex()
                    .id(("starter-look", idx))
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(name)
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
                        if group_key(event, idx, 3, window, cx) {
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

        let preset_input = self.inputs.preset_name.read(cx).value();
        let preset_trimmed = preset_input.trim();
        let preset_candidate = AppearancePreset {
            name: preset_trimmed.to_owned(),
            appearance: a.clone(),
        };
        let preset_duplicate = !preset_trimmed.is_empty()
            && self.draft.presets.iter().enumerate().any(|(i, p)| {
                self.editing_preset != Some(i) && p.name.trim().eq_ignore_ascii_case(preset_trimmed)
            });
        let presets_full = self.editing_preset.is_none() && self.draft.presets.len() >= MAX_PRESETS;
        let can_save_preset = !presets_full && !preset_duplicate && preset_candidate.valid();

        let mut presets_group = SurfaceGroup::new()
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
                            .child(Input::new(&self.inputs.preset_name).cleanable(true)),
                    )
                    .when(self.editing_preset.is_some(), |d| {
                        d.child(
                            Button::new("cancel-edit-preset")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .accessibility_label("Cancel editing preset")
                                .on_click(cx.listener(|s, _, window, cx| {
                                    s.editing_preset = None;
                                    s.inputs
                                        .preset_name
                                        .update(cx, |i, cx| i.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("save-preset")
                            .outline()
                            .small()
                            .label(if self.editing_preset.is_some() {
                                "Update preset"
                            } else {
                                "Save current"
                            })
                            .disabled(!can_save_preset)
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.save_preset(window, cx);
                            })),
                    ),
            );
        for (idx, preset) in self.draft.presets.iter().enumerate() {
            presets_group = presets_group.child(pages::divider(cx));
            let expected = preset.clone();
            let occurrence = self.draft.presets[..idx]
                .iter()
                .filter(|item| item.name == preset.name)
                .count();
            let name_owned = preset.name.clone();
            let look_owned = preset.appearance.clone();
            let meta = format!(
                "{} · {}% · {}",
                material_label(preset.appearance.material),
                preset.appearance.opacity,
                anchor_label(preset.appearance.anchor),
            );
            let apply_id: ElementId = row_id("apply-preset", &name_owned, occurrence);
            let up_id: ElementId = row_id("up-preset", &name_owned, occurrence);
            let down_id: ElementId = row_id("down-preset", &name_owned, occurrence);
            let edit_id: ElementId = row_id("edit-preset", &name_owned, occurrence);
            let remove_id: ElementId = row_id("remove-preset", &name_owned, occurrence);
            let preset_count = self.draft.presets.len();
            let expected_up = expected.clone();
            let expected_down = expected.clone();
            let expected_edit = expected.clone();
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
                            .accessibility_label(format!("Apply preset {name_owned}"))
                            .on_click(cx.listener(move |s, _, window, cx| {
                                s.push_undo();
                                s.draft.appearance = Some(look_owned.clone());
                                s.sync_controls(window, cx);
                            })),
                    )
                    .child(
                        Button::new(up_id)
                            .ghost()
                            .xsmall()
                            .label("↑")
                            .accessibility_label(format!("Move preset {name_owned} up"))
                            .disabled(idx == 0)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if idx > 0
                                    && s.draft.presets.get(idx).is_some_and(|p| p == &expected_up)
                                {
                                    s.push_undo();
                                    s.draft.presets.swap(idx - 1, idx);
                                    s.editing_preset = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(down_id)
                            .ghost()
                            .xsmall()
                            .label("↓")
                            .accessibility_label(format!("Move preset {name_owned} down"))
                            .disabled(idx + 1 >= preset_count)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if idx + 1 < s.draft.presets.len()
                                    && s.draft
                                        .presets
                                        .get(idx)
                                        .is_some_and(|p| p == &expected_down)
                                {
                                    s.push_undo();
                                    s.draft.presets.swap(idx, idx + 1);
                                    s.editing_preset = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(edit_id)
                            .ghost()
                            .xsmall()
                            .label("Edit")
                            .accessibility_label(format!("Edit preset {name_owned}"))
                            .on_click(cx.listener(move |s, _, window, cx| {
                                if s.draft
                                    .presets
                                    .get(idx)
                                    .is_some_and(|p| p == &expected_edit)
                                {
                                    let val = expected_edit.name.clone();
                                    s.editing_preset = Some(idx);
                                    s.inputs
                                        .preset_name
                                        .update(cx, |i, cx| i.set_value(val, window, cx));
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .xsmall()
                            .label("Remove")
                            .accessibility_label(format!("Remove preset {name_owned}"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if s.draft.presets.get(idx).is_some_and(|p| p == &expected) {
                                    s.push_undo();
                                    s.draft.presets.remove(idx);
                                    s.editing_preset = None;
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

        let preview_controls = SurfaceGroup::new()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .px_3p5()
                    .py_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Preview size"),
                    )
                    .child(mode_row),
            )
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::Blur,
                "Sample blur",
                Some("Preview only — Hyprland controls real overlay blur."),
                None,
                false,
                cx,
            ));

        let bar_controls = SurfaceGroup::new()
            .child(self.slider_row_opts(
                SliderId::Opacity,
                "Opacity",
                opacity_desc,
                Some(opacity_badge),
                opacity_disabled,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::CornerRadius, "Corner radius", cx))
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
            .child(self.slider_row(SliderId::Shadow, "Shadow", cx));

        let (margin_label, margin_desc, margin_disabled) = match a.anchor {
            Anchor::Top => ("Top margin", "Distance below the top screen edge.", false),
            Anchor::Bottom => (
                "Bottom margin",
                "Distance above the bottom screen edge.",
                false,
            ),
            Anchor::Center => ("Edge margin", "Unused when anchored to Center.", true),
        };

        let motion = SurfaceGroup::new()
            .child(self.slider_row(SliderId::PanelWidth, "Panel width", cx))
            .child(pages::divider(cx))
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

        let accent_group = SurfaceGroup::new()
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
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Preview"))
                    .child(preview_stage)
                    .child(preview_controls),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Bar"))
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
                    .child(material_row)
                    .child(bar_controls),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Layout and motion"))
                    .child(motion),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Colors"))
                    .child(accent_group),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Saved looks"))
                            .child(hint(
                                cx,
                                format!("{} / {} saved", self.draft.presets.len(), MAX_PRESETS),
                            )),
                    )
                    .child(presets_group)
                    .when_some(preset_note, |d, msg| d.child(hint(cx, msg))),
            )
    }
}
