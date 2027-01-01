use super::*;
use crate::config::MAX_PRESETS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AppearanceTab {
    #[default]
    Glass,
    Borders,
    Layout,
    TypeChrome,
    Looks,
}

const APPEARANCE_TABS: [(AppearanceTab, &str); 5] = [
    (AppearanceTab::Glass, "Glass"),
    (AppearanceTab::Borders, "Borders"),
    (AppearanceTab::Layout, "Layout"),
    (AppearanceTab::TypeChrome, "Type & Chrome"),
    (AppearanceTab::Looks, "Looks"),
];

pub(super) const MATERIALS: [(Material, &str); 3] = [
    (Material::Smoke, "Smoke"),
    (Material::Liquid, "Liquid"),
    (Material::Solid, "Solid"),
];

fn starter_looks() -> [(&'static str, &'static str, Appearance); 2] {
    [
        (
            "Liquid Glass",
            "Liquid · 55%",
            Appearance {
                material: Material::Liquid,
                opacity: 55,
                blur: 20,
                border_opacity: 40,
                tint: 20,
                follow_ryoku_colors: false,
                ..Appearance::default()
            },
        ),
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
    match material {
        Material::Frost => "Frost",
        Material::Clear => "Clear",
        Material::Smoke => "Smoke",
        Material::Opal => "Opal",
        Material::Liquid => "Liquid",
        Material::Solid => "Solid",
    }
}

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
        let mut preview_stage = div()
            .relative()
            .w_full()
            .h(px(wallpaper::PREVIEW_HEIGHT as f32))
            .rounded_xl()
            .overflow_hidden()
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border);

        if let Some(image) = &self.preview.preview {
            preview_stage = preview_stage.child(
                img(image.clone())
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if let Some(err) = &self.preview.preview_error {
            preview_stage = preview_stage
                .flex()
                .items_center()
                .justify_center()
                .child(hint(cx, format!("Preview unavailable · {err}")));
        } else {
            preview_stage = preview_stage
                .flex()
                .items_center()
                .justify_center()
                .child(hint(cx, "Rendering…"));
        }

        // Option A compact toolbar right below the panoramic live preview:
        // circular wallpaper swatches · Compact/Expanded · inline blur · Reset.
        let mut swatch_row = h_flex().gap_2().items_center();
        for idx in 0..3usize {
            let active = self.preview.wallpaper == idx;
            swatch_row = swatch_row.child(
                div()
                    .id(("wallpaper-swatch", idx))
                    .size(px(26.))
                    .rounded_full()
                    .overflow_hidden()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if active {
                        theme.foreground
                    } else {
                        theme.border
                    })
                    .when_some(self.swatches.get(idx), |d, swatch| {
                        d.child(img(swatch.clone()).size_full().object_fit(ObjectFit::Cover))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.preview.wallpaper != idx {
                            s.preview.wallpaper = idx;
                            s.refresh_cards(cx);
                            s.refresh(cx);
                        }
                    })),
            );
        }

        let blur_slider = &self.inputs.sliders[SliderId::Blur as usize];
        let preview_toolbar = h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_3()
            .px_1()
            .py_1()
            .child(swatch_row)
            .child(
                h_flex()
                    .gap_4()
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
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Sample blur"),
                            )
                            .child(div().w(px(108.)).child(Slider::new(blur_slider))),
                    ),
            )
            .child(
                Button::new("reset-appearance")
                    .ghost()
                    .xsmall()
                    .label("Reset")
                    .disabled(self.draft.appearance.is_none())
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.push_undo();
                        s.draft.appearance = None;
                        s.sync_controls(window, cx);
                    })),
            );

        // Option A clean 5-tab segmented bar right below the preview toolbar.
        let mut tab_bar = h_flex()
            .w_full()
            .p_1()
            .gap_1()
            .rounded_lg()
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border);
        for (idx, (tab, label)) in APPEARANCE_TABS.into_iter().enumerate() {
            let active = self.appearance_tab == tab;
            tab_bar = tab_bar.child(
                div()
                    .id(("appearance-tab", idx))
                    .flex_1()
                    .h_7()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .bg(if active {
                        theme.secondary
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .border_1()
                    .border_color(if active {
                        theme.secondary_active
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .text_color(if active {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.appearance_tab != tab {
                            s.appearance_tab = tab;
                            cx.notify();
                        }
                    })),
            );
        }

        let mut material_row = h_flex().gap_2();
        for (idx, (material, name)) in MATERIALS.into_iter().enumerate() {
            let active = a.material == material;
            material_row = material_row.child(
                choice(v_flex(), ("material", idx), name, active, cx)
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .p_1p5()
                    .child(
                        div()
                            .w_full()
                            .h(rems(3.25))
                            .rounded_md()
                            .overflow_hidden()
                            .border_1()
                            .border_color(if active { theme.primary } else { theme.border })
                            .when_some(self.preview.cards.get(idx), |d, card| {
                                d.child(
                                    img(card.clone())
                                        .w_full()
                                        .h_full()
                                        .object_fit(ObjectFit::Cover),
                                )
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
                choice(h_flex(), ("starter-look", idx), name, active, cx)
                    .gap_1p5()
                    .h_7()
                    .px_3()
                    .rounded_full()
                    .text_xs()
                    .text_color(theme.foreground)
                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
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
                            if s.draft.appearance.as_ref() != Some(&look_key) {
                                s.push_undo();
                                s.draft.appearance = Some(look_key.clone());
                                s.sync_controls(window, cx);
                            }
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        if s.draft.appearance.as_ref() != Some(&look) {
                            s.push_undo();
                            s.draft.appearance = Some(look.clone());
                            s.sync_controls(window, cx);
                        }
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

        let material_card = SurfaceGroup::new().child(div().p_3().child(material_row));

        let surface_card = SurfaceGroup::new()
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
                SliderId::Tint,
                "Glass tint",
                Some(if a.material == Material::Liquid {
                    "0% clear light glass · 100% dark smoked glass"
                } else {
                    "Only applies to Liquid Glass."
                }),
                None,
                a.material != Material::Liquid,
                cx,
            ))
            .child(pages::divider(cx))
            .child(pages::row_item(
                cx,
                "Glass tone",
                Some("Subtle color temperature"),
                self.segmented(
                    "glass-tone",
                    &[
                        ("Neutral", GlassTone::Neutral),
                        ("Cool", GlassTone::Cool),
                        ("Warm", GlassTone::Warm),
                    ],
                    a.glass_tone,
                    |s, tone, cx| {
                        if s.appearance_ref().glass_tone != tone {
                            s.push_undo();
                            s.appearance().glass_tone = tone;
                            s.refresh(cx);
                        }
                    },
                    cx,
                ),
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::Sheen,
                "Diagonal sheen",
                Some("Top-left specular reflection"),
                None,
                a.material != Material::Liquid,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::ComposerFill,
                "Composer fill",
                Some("Input pill background strength"),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(pages::row_item(
                cx,
                "Real blur rule",
                Some("Add to ~/.config/hypr/hyprland.conf for live compositor blur"),
                div()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(theme.group_box)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child("layerrule = blur, droppy"),
            ));

        let borders_card = SurfaceGroup::new()
            .child(self.slider_row_opts(
                SliderId::BorderOpacity,
                "Outer border",
                Some("Strength of the panel outer hairline rim (0% hides it)"),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::InnerBorderOpacity,
                "Inner outlines",
                Some("Composer, bubble, capsule and code chip outlines"),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::BorderWidth,
                "Border width",
                Some("Outer rim and inner outline thickness (0.5–2.0 px)"),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::CornerRadius, "Corner radius", cx))
            .child(pages::divider(cx))
            .child(self.slider_row(SliderId::Shadow, "Shadow", cx));

        let (margin_label, margin_desc, margin_disabled) = match a.anchor {
            Anchor::Top => ("Edge margin", "Distance below the top screen edge.", false),
            Anchor::Bottom => (
                "Edge margin",
                "Distance above the bottom screen edge.",
                false,
            ),
            Anchor::Center => ("Edge margin", "Unused when anchored to Center.", true),
        };

        let layout_card = SurfaceGroup::new()
            .child(self.slider_row(SliderId::PanelWidth, "Panel width", cx))
            .child(pages::divider(cx))
            .child(self.slider_row_opts(
                SliderId::MaxHeight,
                "Max height",
                Some("Maximum expanded transcript height before scrolling."),
                None,
                false,
                cx,
            ))
            .child(pages::divider(cx))
            .child(pages::row_item(
                cx,
                "Vertical anchor",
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
            .child(pages::row_item(
                cx,
                "Horizontal anchor",
                Some("Horizontal position of the overlay on the active monitor."),
                self.segmented(
                    "panel-h-anchor",
                    &[
                        ("Left", HorizontalAnchor::Left),
                        ("Center", HorizontalAnchor::Center),
                        ("Right", HorizontalAnchor::Right),
                    ],
                    a.horizontal_anchor,
                    |s, h_anchor, cx| {
                        if s.appearance_ref().horizontal_anchor != h_anchor {
                            s.push_undo();
                            s.appearance().horizontal_anchor = h_anchor;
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
            .child(pages::row_item(
                cx,
                "Density",
                Some("Overall breathing room inside the overlay."),
                self.segmented(
                    "panel-density",
                    &[
                        ("Compact", Density::Compact),
                        ("Balanced", Density::Balanced),
                        ("Airy", Density::Airy),
                    ],
                    a.density,
                    |s, density, cx| {
                        if s.appearance_ref().density != density {
                            s.push_undo();
                            s.appearance().density = density;
                            s.refresh(cx);
                        }
                    },
                    cx,
                ),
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

        let type_card = SurfaceGroup::new().child(self.slider_row_opts(
            SliderId::FontScale,
            "Font scale",
            Some("Scales composer, chat, and code text (90%–125%)."),
            None,
            false,
            cx,
        ));

        let chrome_card = SurfaceGroup::new()
            .child(self.toggle_row(
                "show-header-divider",
                "Header divider",
                "Show the subtle hairline separating the header and chat.",
                a.show_header_divider,
                |s, v| s.appearance().show_header_divider = v,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.toggle_row(
                "show-mascot-glow",
                "Mascot glow",
                "Show the soft halo behind the Droppy icon on Liquid Glass.",
                a.show_mascot_glow,
                |s, v| s.appearance().show_mascot_glow = v,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.toggle_row(
                "compact-safety-pill",
                "Compact safety capsule",
                "Icon-only padlock and shield without the text label.",
                a.compact_safety_pill,
                |s, v| s.appearance().compact_safety_pill = v,
                cx,
            ))
            .child(pages::divider(cx))
            .child(pages::row_item(
                cx,
                "× button action",
                Some("Whether clicking × quits Droppy or hides it in the background."),
                self.segmented(
                    "close-button-action",
                    &[("Quit", false), ("Hide", true)],
                    self.draft.close_hides,
                    |s, hides, cx| {
                        if s.draft.close_hides != hides {
                            s.push_undo();
                            s.draft.close_hides = hides;
                            cx.notify();
                        }
                    },
                    cx,
                ),
            ))
            .child(pages::divider(cx))
            .child(self.toggle_row(
                "close-on-focus-loss",
                "Close on focus loss",
                "Turn off to keep Droppy visible during screenshots (e.g. Super+Shift+S).",
                self.draft.close_on_focus_loss,
                |s, v| s.draft.close_on_focus_loss = v,
                cx,
            ))
            .child(pages::divider(cx))
            .child(self.toggle_row(
                "follow-ryoku-colors",
                "Follow Ryoku colors",
                "Uses the active Ryoku wallpaper palette for UI highlights.",
                a.follow_ryoku_colors,
                |s, v| s.appearance().follow_ryoku_colors = v,
                cx,
            ));

        let tab_body = match self.appearance_tab {
            AppearanceTab::Glass => v_flex()
                .gap_4()
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Material"))
                        .child(material_card),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Surface"))
                        .child(surface_card),
                ),
            AppearanceTab::Borders => v_flex().gap_4().child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Rims & outlines"))
                    .child(borders_card),
            ),
            AppearanceTab::Layout => v_flex().gap_4().child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Layout & motion"))
                    .child(layout_card),
            ),
            AppearanceTab::TypeChrome => v_flex()
                .gap_4()
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Typography"))
                        .child(type_card),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(SectionHeader::new("Header, window & colors"))
                        .child(chrome_card),
                ),
            AppearanceTab::Looks => v_flex().gap_4().child(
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
            ),
        };

        v_flex()
            .gap_4()
            .child(v_flex().gap_2().child(preview_stage).child(preview_toolbar))
            .child(tab_bar)
            .child(tab_body)
    }
}
