//! Reproducible design specimens. No desktop, profile, IPC, capture or provider access.
use super::{tokens::*, *};
use crate::config::{Appearance, Material, PromptAttach, QuickPrompt};
use std::{path::Path as Dir, time::Instant};

fn style(material: Material, width: u16, opacity: u8, high: bool) -> Style {
    Style::test_default().with_appearance(&Appearance {
        material,
        panel_width: width,
        opacity,
        high_contrast: high,
        follow_ryoku_colors: false,
        reduce_motion: true,
        ..Default::default()
    })
}

fn canvas() -> Pixmap {
    Pixmap::new(WIDTH, HEIGHT).unwrap()
}

fn specimens(p: &mut Pixmap, f: &mut Font, s: &Style) {
    p.fill(col(s.surface, 1.));
    let ink = paint(s.ink, 1.);
    let muted = paint(s.muted(), 1.);
    let accent = paint(s.info(), 1.);
    let heading = |p: &mut Pixmap, f: &mut Font, txt, x, y| {
        label_weight(p, f, txt, (x, y), FONT_SMALL, Weight::Bold, &accent)
    };
    heading(p, f, "TYPE   /   SIZE  ·  ROW", 24., 30.);
    let regular = FaceKind::Regular;
    let bold = FaceKind::Bold;
    for (i, (name, size, row, face, sample)) in [
        (
            "Composer",
            FONT_COMPOSER,
            FIELD_H,
            regular,
            "Ask Pip  ·  日本語",
        ),
        ("Header", FONT_HEADER, COMPACT_H, bold, "Helium"),
        (
            "Body",
            FONT_BODY,
            TRANSCRIPT_ROW_H,
            regular,
            "A short reply.",
        ),
        (
            "Emphasis",
            FONT_BODY,
            TRANSCRIPT_ROW_H,
            FaceKind::Italic,
            "Café, élan",
        ),
        ("Picker", FONT_MENU, MENU_ROW_H, regular, "Reasoning"),
        ("Code", FONT_CODE, CODE_ROW_H, FaceKind::Mono, "let x = 42;"),
        (
            "Approval",
            FONT_SMALL,
            APPROVAL_ROW_H,
            regular,
            "Run command",
        ),
        ("Caption", FONT_META, CHIP_H, regular, "1280×720"),
        ("Badge", FONT_BADGE, 18., regular, "Region"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 61. + 24. * i as f32;
        label(p, f, name, 24., y, FONT_SMALL, &muted);
        label(
            p,
            f,
            &format!("{size}  ·  {row}"),
            108.,
            y,
            FONT_META,
            &muted,
        );
        label_kind(p, f, sample, (177., y), size, face, &ink);
    }
    heading(p, f, "SPACE   /   PX", 352., 30.);
    for (i, size) in [SPACE_XS, SPACE_SM, SPACE_MD, SPACE_LG, SPACE_XL, MIN_TARGET]
        .into_iter()
        .enumerate()
    {
        let x = 352. + i as f32 * 39.;
        rect(p, x, 75. - size, size, size, &accent);
        label(p, f, &format!("{size}"), x, 94., FONT_META, &muted);
    }
    heading(p, f, "RADIUS   /   PX", 352., 126.);
    for (i, r) in [
        RADIUS_SM,
        RADIUS_MD,
        RADIUS_LG,
        RADIUS_BAR,
        RADIUS_PILL,
        FIELD_RADIUS,
    ]
    .into_iter()
    .enumerate()
    {
        let x = 352. + i as f32 * 39.;
        let path = round(x, 145., if i == 5 { 44. } else { 32. }, 44., r);
        fill(p, &path, &paint(s.selected_surface(), 1.));
        stroke(p, &path, &accent, RULE);
        label(p, f, &format!("{r}"), x, 209., FONT_META, &muted);
    }
    heading(p, f, "STROKE   /   PX", 352., 244.);
    for (i, w) in [RULE, ICON_FINE, FOCUS_STROKE, ICON_ACTION]
        .into_iter()
        .enumerate()
    {
        let x = 352. + i as f32 * 59.;
        line(p, &[(x, 264.), (x + 38., 264.)], w, &ink);
        label(p, f, &format!("{w}"), x, 284., FONT_META, &muted);
    }
    for (i, (role, c)) in [
        ("Primary", s.ink),
        ("Muted", s.muted()),
        ("Accent", s.blue),
        ("Info", s.info()),
        ("Success", s.success()),
        ("Warning", s.warning()),
        ("Danger", s.danger()),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 24. + i as f32 * 81.;
        fill(p, &round(x, 310., 72., 28., RADIUS_MD), &paint(c, 1.));
        label(p, f, role, x, 358., FONT_SMALL, &ink);
        label_kind(
            p,
            f,
            &format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
            (x, 377.),
            FONT_META,
            FaceKind::Mono,
            &muted,
        );
    }
}

// The wallpaper is a deterministic fixture. The overlay is always Layout::draw.
fn shot(dir: &Dir, name: &str, f: &mut Font, ui: &Ui, now: Instant) -> Layout {
    let mut p = canvas();
    let mut layout = Layout::default();
    let b = layout.draw(&mut p, f, ui, now);
    assert!(b.x >= 0. && b.x + b.w <= WIDTH as f32 && b.h + TOP <= HEIGHT as f32);
    for target in &layout.copy_targets {
        assert!(target.w >= MIN_TARGET && target.h >= MIN_TARGET);
        assert!(target.x >= b.x && target.x + target.w <= b.x + b.w);
    }
    let mut bg = canvas();
    for (i, pixel) in bg.pixels_mut().iter_mut().enumerate() {
        let x = (i % WIDTH as usize) as f32 / WIDTH as f32;
        let y = (i / WIDTH as usize) as f32 / HEIGHT as f32;
        let color = if name.starts_with("glass-") {
            if x < 0.5 {
                [12, 17, 28]
            } else {
                [248, 249, 251]
            }
        } else {
            mix([32, 52, 77], [104, 76, 121], x * 0.74 + y * 0.20)
        };
        *pixel = PremultipliedColorU8::from_rgba(color[0], color[1], color[2], 255).unwrap();
    }
    bg.draw_pixmap(
        0,
        0,
        p.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    let h = (TOP + b.h + 26.).ceil() as u32;
    bg.clone_rect(IntRect::from_xywh(0, 0, WIDTH, h.min(HEIGHT)).unwrap())
        .unwrap()
        .save_png(dir.join(format!("{name}.png")))
        .unwrap();
    layout
}

fn ask(ui: &mut Ui, now: Instant, prompt: &str) {
    ui.insert(now, prompt);
    ui.submitted(now);
}

#[test]
#[ignore = "explicit output directory required for reference PNGs"]
fn design_reference() {
    use Material::*;
    let out = std::env::var_os("DROPPY_REFERENCE_DIR")
        .expect("Set DROPPY_REFERENCE_DIR to a new directory");
    let dir = Dir::new(&out);
    std::fs::create_dir_all(dir).unwrap();
    let now = Instant::now();
    let data = crate::font::load().unwrap();
    let mut f = Font::new(&data).unwrap();
    let base = |w| Ui::new(style(Smoke, w, 88, false), now);
    for (name, mat) in [("tokens-dark", Smoke), ("tokens-light", Frost)] {
        let mut p = canvas();
        specimens(&mut p, &mut f, &style(mat, 520, 100, false));
        p.save_png(dir.join(format!("{name}.png"))).unwrap();
    }
    let mut save = |name: &str, ui: &Ui| shot(dir, name, &mut f, ui, now);
    let mut ui = base(520);
    save("compact", &ui);
    ui.set_expanded(now, true);
    save("empty", &ui);
    ui.insert(now, "Explain the selected text.");
    for (name, hover, pressed) in [
        ("rest", Hit::None, Hit::None),
        ("hover", Hit::Send, Hit::None),
        ("pressed", Hit::Send, Hit::Send),
    ] {
        ui.hover = hover;
        ui.pressed = pressed;
        save(name, &ui);
    }
    ui.pressed = Hit::None;
    ui.hover = Hit::None;
    ui.auto_approve = true;
    save("elevated", &ui);
    ui.auto_approve = false;
    ui.sandbox_requested = false;
    ui.hover = Hit::Sandbox;
    save("unlocked", &ui);
    ui.sandbox_requested = true;
    ui.hover = Hit::Sandbox;
    save("hint", &ui);
    ui.style.panel_width = 420.;
    save("hint-narrow", &ui);
    ui.style.panel_width = 520.;
    ui.hover = Hit::None;
    ui.draft.anchor = 12;
    save("selection", &ui);
    for (name, mat, alpha, hc) in [
        ("smoke", Smoke, 85, false),
        ("frost", Frost, 90, false),
        ("opal", Opal, 85, false),
        ("solid", Solid, 40, false),
        ("glass-clear-65", Clear, 65, false),
        ("glass-clear-40", Clear, 40, false),
        ("glass-contrast", Clear, 40, true),
    ] {
        let mut ui = Ui::new(style(mat, 520, alpha, hc), now);
        ask(&mut ui, now, "Explain this change.");
        ui.answered("**Summary** · *One* fix for `inline code` and [docs](https://example.org).\n\n> Keep the line readable.\n\n```rust\nlet message = \"Café 日本語 🚀\";\n```".into(),false);
        save(name, &ui);
    }
    let four = "| Provider | Endpoint | Auth | Status |\n|---|---|---|---|\n| Atlas | https://example.org/v1/very-long-route/stream | Keyring | Ready |";
    for width in [420, 520, 580] {
        let mut ui = base(width);
        ask(&mut ui, now, "Which service is ready?");
        ui.answered(four.into(), false);
        ui.chat.follow_tail = false;
        save(&format!("table-{width}"), &ui);
        let mut ui = base(width);
        ui.insert(now,"A short note\nReview these changes in the editor.\nThen check the next line.\nCafe\u{301} 日本語 🚀");
        save(&format!("draft-{width}"), &ui);
    }
    let mut ui = base(520);
    ask(&mut ui, now, "Compare providers.");
    let header = "| Provider | Endpoint | Model ID | Auth | Status |\n|---|---|---|---|---|\n";
    ui.chat.answer = header.into();
    ui.revision += 1;
    save("table-streaming", &ui);
    ui.answered(format!("{header}| Atlas | https://example.org/v1 | text-mini | keyring | Ready |\n| Ollama | http://127.0.0.1:11434 | local | none | Local |"),false);
    save("table-tail", &ui);
    ui.chat.follow_tail = false;
    save("table-top", &ui);
    let mut ui = base(420);
    ui.set_expanded(now, true);
    ui.picker.groups = crate::models::parse(
        "gemini-helium-low  Gemini Helium (Low)\ngemini-helium-medium  Gemini Helium (Medium)\ngemini-helium-high  Gemini Helium (High)\ngemini-flash-low  Gemini Flash (Low)\nclaude-sonnet  Claude Sonnet",
    );
    ui.picker.open = true;
    ui.picker.right = true;
    ui.picker.level = 1;
    save("picker", &ui);
    ui.picker.groups.clear();
    ui.picker.failed = true;
    save("picker-failed", &ui);
    ui.picker.open = false;
    ui.quick_picker_open = true;
    ui.quick_prompts = (0..8)
        .map(|i| QuickPrompt {
            name: format!("Review {}", i + 1),
            prompt: "Summarize changes in the selected section".into(),
            attach: [PromptAttach::Region, PromptAttach::Full, PromptAttach::None][i % 3],
        })
        .collect();
    ui.quick_picker_idx = 3;
    save("prompts", &ui);
    let mut ui = base(520);
    ask(&mut ui, now, "Review the open file.");
    save("thinking", &ui);
    ui.tool = true;
    save("tools", &ui);
    ui.set_approval_prompt("Run command".into(), "cargo test --locked".into(), None);
    ui.attachment = Attachment::Ready(crate::capture::Screenshot {
        thumb: [68, 148, 181, 255]
            .repeat(crate::capture::THUMB_W * crate::capture::THUMB_H)
            .into_boxed_slice(),
        jpeg_b64: String::new(),
        window_label: Some("Editor · main.rs".into()),
        dims: (1280, 720),
        jpeg_bytes: 86016,
    });
    ui.insert(
        now,
        "One more detail\nKeep the original formatting.\nCheck the result.",
    );
    save("combined", &ui);
    ui.hover = Hit::Approve;
    ui.pressed = Hit::Approve;
    save("approval-pressed", &ui);
    ui.hover = Hit::None;
    ui.pressed = Hit::None;
    ui.approval_focus = Hit::Deny;
    save("approval-focus", &ui);
    ui.attachment = Attachment::None;
    ui.draft = Default::default();
    ui.set_approval_prompt(
        "Read file".into(),
        "head -n 20 docs/notes.md\n".repeat(8),
        None,
    );
    ui.approval_expanded = true;
    ui.approval_focus = Hit::ApprovalDetail;
    save("review", &ui);
    ui.answered("Connection refused by the local service.".into(), true);
    save("recovery", &ui);
    ui.toggle_details();
    save("error-details", &ui);
    let mut ui = base(520);
    ui.set_expanded(now, true);
    ui.attachment = Attachment::SkippedPrivate;
    ui.notice = Some(("Capture skipped", now + NOTICE_DURATION));
    save("notice", &ui);
    ui.attachment = Attachment::Failed;
    ui.notice = None;
    save("capture-failed", &ui);
    let mut ui = base(580);
    ask(&mut ui, now, "Show a small example.");
    ui.chat.answer = format!(
        "```rust\n{}",
        "let value = items.iter().next();\n".repeat(18)
    );
    ui.revision += 1;
    let l = save("streaming", &ui);
    ui.answered(format!("{}```", ui.chat.answer), false);
    ui.chat.manual_scroll = true;
    ui.chat.scroll = l.max_scroll / 2;
    let l = save("code", &ui);
    let target = &l.copy_targets[0];
    ui.copied_block = Some(target.text.clone());
    ui.copied_block_idx = target.block_idx;
    save("copied", &ui);
    let mut ui = base(420);
    ui.insert(now, &"abcd ef ".repeat(1024));
    assert_eq!(ui.draft.text.len(), 8192);
    save("maximum", &ui);
    ui.set_expanded(now, false);
    save("compact-overflow", &ui);
}

#[test]
fn hidden_layers_have_no_targets_or_cached_composer() {
    let now = Instant::now();
    let data = crate::font::load().unwrap();
    let mut font = Font::new(&data).unwrap();
    let mut p = canvas();
    let mut layout = Layout::default();
    let hidden = Ui::new(Style::test_default(), now);
    let b = layout.draw(&mut p, &mut font, &hidden, now);
    assert_eq!(b.hit(b.x + b.w - CLOSE_RIGHT, TOP + HEADER_CY), Hit::None);
    for w in [420, 520, 580] {
        let mut ui = Ui::new(style(Material::Smoke, w, 85, false), now);
        ui.set_expanded(now, true);
        ui.quick_prompts.push(QuickPrompt {
            name: "Review".into(),
            prompt: "Read".into(),
            attach: PromptAttach::None,
        });
        for (picker, quick) in [(false, false), (true, false), (false, true), (false, false)] {
            ui.picker.open = picker;
            ui.quick_picker_open = quick;
            let b = layout.draw(&mut p, &mut font, &ui, now);
            let composer = !picker && !quick;
            assert_eq!(
                layout.shell_cache.as_ref().unwrap().includes_well(),
                composer
            );
            assert_eq!(b.composer_visible, composer);
            let at_send = b.hit(b.x + b.w - SEND_INSET, TOP + b.h - SEND_INSET);
            assert_eq!(at_send == Hit::Send, composer);
            assert_eq!(layout.caret.is_some(), composer);
        }
        ask(&mut ui, now, "Review this file.");
        ui.set_approval_prompt("Run command".into(), "cargo test".into(), None);
        ui.approval_focus = Hit::Deny;
        let b = layout.draw(&mut p, &mut font, &ui, now);
        assert!(layout.caret.is_none());
        let (x, y, w, h) = b.deny_rect.unwrap();
        assert!(h >= MIN_TARGET && w >= MIN_TARGET);
        assert_eq!(b.hit(x + w / 2., y + h / 2.), Hit::Deny);
        ui.approval_focus = Hit::None;
        layout.draw(&mut p, &mut font, &ui, now);
        assert!(layout.caret.is_some());
    }
}

#[test]
fn fitted_labels_preserve_whole_graphemes_and_face_widths() {
    use unicode_segmentation::UnicodeSegmentation;
    let data = crate::font::load().unwrap();
    let mut f = Font::new(&data).unwrap();
    let src = "Hi e\u{301} 🚀\u{200d}🚀 example label";
    for face in FaceKind::ALL {
        for width in 0..180 {
            let (text, used) = fitted_kind(&mut f, src, FONT_LABEL, face, width as f32);
            let prefix = text.trim_end_matches('…');
            assert!(src.starts_with(prefix));
            assert!(
                src.grapheme_indices(true)
                    .any(|(idx, _)| idx == prefix.len())
                    || prefix == src
            );
            let em = f.em;
            let actual: f32 = text
                .chars()
                .map(|ch| f.advance_kind(ch, face) * FONT_LABEL / em)
                .sum();
            assert!((used - actual).abs() < 0.001 && used <= width as f32);
        }
    }
}

#[test]
#[ignore = "explicit output directory required for reference PNGs"]
fn selection_reference() {
    let out = std::env::var_os("DROPPY_REFERENCE_DIR").unwrap();
    let dir = Dir::new(&out);
    std::fs::create_dir_all(dir).unwrap();
    let now = Instant::now();
    let data = crate::font::load().unwrap();
    let mut f = Font::new(&data).unwrap();
    for (width, mat) in [
        (420, Material::Smoke),
        (520, Material::Frost),
        (580, Material::Smoke),
    ] {
        let mut ui = Ui::new(style(mat, width, 95, false), now);
        ask(&mut ui, now, "What is a cache?");
        ui.answered("A **cache** keeps frequently used data close by so the next request can skip a slower lookup.".into(),false);
        let layout = shot(dir, &format!("answer-{width}"), &mut f, &ui, now);
        let x = (WIDTH - width as u32) as f32 / 2. + 23.;
        let y = (0..HEIGHT)
            .map(|i| i as f32)
            .find(|&y| layout.selection_point(x, y, false).is_some())
            .unwrap()
            + 8.;
        let range = (
            layout.selection_point(x, y, false).unwrap(),
            layout.selection_point(x + 250., y, true).unwrap(),
        );
        ui.selection = Some(range);
        ui.selection_menu = Some((x + 250., y));
        ui.selected_text = Some(layout.selected_text(range));
        shot(dir, &format!("selection-{width}"), &mut f, &ui, now);
        ui.quote = ui.selected_text.take();
        ui.clear_selection();
        shot(dir, &format!("ask-{width}"), &mut f, &ui, now);
        ask(&mut ui, now, "Can you give an example?");
        ui.answered(
            "Your browser saves a copy of a website’s logo so it can reuse it on the next visit."
                .into(),
            false,
        );
        shot(dir, &format!("followup-{width}"), &mut f, &ui, now);
    }
}

#[test]
#[ignore = "explicit output directory required for reference PNGs"]
fn liquid_reference() {
    let out = std::env::var_os("DROPPY_REFERENCE_DIR").unwrap();
    let dir = Dir::new(&out);
    std::fs::create_dir_all(dir).unwrap();
    let now = Instant::now();
    let data = crate::font::load().unwrap();
    let mut f = Font::new(&data).unwrap();
    let mut ui = Ui::new(style(Material::Liquid, 520, 62, false), now);
    ui.sandbox_requested = true;
    ui.picker.active.family = "Helium".into();
    ui.picker.active.effort = "Low".into();
    ui.quote = Some("xs[1::2]".into());
    ask(
        &mut ui,
        now,
        "What would it return if I changed only the step to 3? No tools.",
    );
    ui.answered(
        "`xs[1::3]` returns `[8]`. It starts at index `1` (`8`), and the next index (`1 + 3 = 4`) is past the end of the list.".into(),
        false,
    );
    let mut p = canvas();
    let mut layout = Layout::default();
    layout.draw(&mut p, &mut f, &ui, now);
    // Composite over a dark blue abstract wave wallpaper matching the concept render.
    let mut out_img = p.clone();
    for (n, px) in out_img.pixels_mut().iter_mut().enumerate() {
        let u = (n % WIDTH as usize) as f32 / WIDTH as f32;
        let v = (n / WIDTH as usize) as f32 / HEIGHT as f32;
        let wave1 = ((u * 3.2 - v * 2.2 + 0.3).sin() * 0.5 + 0.5).powi(4);
        let wave2 = ((u * 2.5 + v * 3.1 - 1.1).sin() * 0.5 + 0.5).powi(5);
        let bg = [
            (28. + 32. * wave1 + 52. * wave2).min(255.),
            (40. + 58. * wave1 + 44. * wave2).min(255.),
            (74. + 82. * wave1 + 96. * wave2).min(255.),
        ];
        let a = px.alpha() as f32 / 255.;
        let ch = |fg: u8, bg_c: f32| (fg as f32 + bg_c * (1. - a)).clamp(0., 255.) as u8;
        *px = PremultipliedColorU8::from_rgba(
            ch(px.red(), bg[0]),
            ch(px.green(), bg[1]),
            ch(px.blue(), bg[2]),
            255,
        )
        .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    out_img.save_png(dir.join("liquid-wave.png")).unwrap();
    p.save_png(dir.join("liquid-transparent.png")).unwrap();
    // Also render active send button + hover state + auto-approve check.
    let mut ui_active = Ui::new(style(Material::Liquid, 520, 62, false), now);
    ui_active.picker.active.family = "Helium".into();
    ui_active.picker.active.effort = "Low".into();
    ui_active.quote = Some("xs[1::2]".into());
    ask(
        &mut ui_active,
        now,
        "What would it return if I changed only the step to 3? No tools.",
    );
    ui_active.answered(
        "`xs[1::3]` returns `[8]`. It starts at index `1` (`8`), and the next index (`1 + 3 = 4`) is past the end of the list.".into(),
        false,
    );
    ui_active.insert(now, "Explain slicing syntax");
    let mut p2 = canvas();
    Layout::default().draw(&mut p2, &mut f, &ui_active, now);
    for (n, px) in p2.pixels_mut().iter_mut().enumerate() {
        let u = (n % WIDTH as usize) as f32 / WIDTH as f32;
        let v = (n / WIDTH as usize) as f32 / HEIGHT as f32;
        let wave1 = ((u * 3.2 - v * 2.2 + 0.3).sin() * 0.5 + 0.5).powi(4);
        let wave2 = ((u * 2.5 + v * 3.1 - 1.1).sin() * 0.5 + 0.5).powi(5);
        let bg = [
            (28. + 32. * wave1 + 52. * wave2).min(255.),
            (40. + 58. * wave1 + 44. * wave2).min(255.),
            (74. + 82. * wave1 + 96. * wave2).min(255.),
        ];
        let a = px.alpha() as f32 / 255.;
        let ch = |fg: u8, bg_c: f32| (fg as f32 + bg_c * (1. - a)).clamp(0., 255.) as u8;
        *px = PremultipliedColorU8::from_rgba(
            ch(px.red(), bg[0]),
            ch(px.green(), bg[1]),
            ch(px.blue(), bg[2]),
            255,
        )
        .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    p2.save_png(dir.join("liquid-active.png")).unwrap();
    // Light clear tint (no black tint) with subtle border.
    for (name, tint, border_opacity, opacity) in [
        ("liquid-clear-light", 0, 35, 52),
        ("liquid-soft-dark", 100, 35, 58),
        ("liquid-borderless", 100, 0, 58),
    ] {
        let mut s = Style::test_default().with_appearance(&Appearance {
            material: Material::Liquid,
            panel_width: 520,
            opacity,
            tint,
            border_opacity,
            follow_ryoku_colors: false,
            reduce_motion: true,
            ..Default::default()
        });
        s.speed = 0.;
        let mut ui_v = Ui::new(s, now);
        ui_v.sandbox_requested = true;
        ui_v.picker.active.family = "Helium".into();
        ui_v.picker.active.effort = "Low".into();
        ui_v.quote = Some("xs[1::2]".into());
        ask(
            &mut ui_v,
            now,
            "What would it return if I changed only the step to 3? No tools.",
        );
        ui_v.answered(
            "`xs[1::3]` returns `[8]`. It starts at index `1` (`8`), and the next index (`1 + 3 = 4`) is past the end of the list.".into(),
            false,
        );
        let mut pv = canvas();
        Layout::default().draw(&mut pv, &mut f, &ui_v, now);
        for (n, px) in pv.pixels_mut().iter_mut().enumerate() {
            let u = (n % WIDTH as usize) as f32 / WIDTH as f32;
            let v = (n / WIDTH as usize) as f32 / HEIGHT as f32;
            let wave1 = ((u * 3.2 - v * 2.2 + 0.3).sin() * 0.5 + 0.5).powi(4);
            let wave2 = ((u * 2.5 + v * 3.1 - 1.1).sin() * 0.5 + 0.5).powi(5);
            let bg = [
                (28. + 32. * wave1 + 52. * wave2).min(255.),
                (40. + 58. * wave1 + 44. * wave2).min(255.),
                (74. + 82. * wave1 + 96. * wave2).min(255.),
            ];
            let a = px.alpha() as f32 / 255.;
            let ch = |fg: u8, bg_c: f32| (fg as f32 + bg_c * (1. - a)).clamp(0., 255.) as u8;
            *px = PremultipliedColorU8::from_rgba(
                ch(px.red(), bg[0]),
                ch(px.green(), bg[1]),
                ch(px.blue(), bg[2]),
                255,
            )
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
        pv.save_png(dir.join(format!("{name}.png"))).unwrap();
    }
}

#[test]
#[ignore = "explicit output directory required for reference PNGs"]
fn tool_activity_reference() {
    use crate::ui::{ToolStatus, ToolStep};
    use std::time::Duration;
    let out = std::env::var_os("DROPPY_REFERENCE_DIR").unwrap();
    let dir = Dir::new(&out);
    std::fs::create_dir_all(dir).unwrap();
    let now = Instant::now();
    let data = crate::font::load().unwrap();
    let mut f = Font::new(&data).unwrap();
    let mut render_silk = |ui: &Ui, path: std::path::PathBuf| {
        let mut p = canvas();
        Layout::default().draw(&mut p, &mut f, ui, now);
        for (n, px) in p.pixels_mut().iter_mut().enumerate() {
            let x = (n % WIDTH as usize) as f32 / WIDTH as f32;
            let y = (n / WIDTH as usize) as f32 / HEIGHT as f32;
            let folds = [
                0.34 + 0.18 * (x * 3.1 - 0.3).sin() - 0.12 * x,
                0.56 - 0.22 * (x * 2.8 + 0.7).cos() + 0.08 * (1. - x),
                0.78 + 0.19 * (x * 3.6 - 1.1).sin() - 0.16 * x,
            ];
            let mut bg = [20.0_f32, 24., 30.];
            for edge in folds {
                let d = y - edge;
                let glow = (1. - d.abs() * 4.).max(0.).powi(2);
                let rim = (1. - d.abs() * 32.).max(0.).powi(2);
                for i in 0..3 {
                    let lift =
                        [64., 72., 88.][i] * glow * 0.42 + [130., 142., 162.][i] * rim * 0.35;
                    bg[i] = (bg[i] + lift).min(255.);
                }
            }
            let a = px.alpha() as f32 / 255.;
            let ch = |fg: u8, bg_c: f32| (fg as f32 + bg_c * (1. - a)).clamp(0., 255.) as u8;
            *px = PremultipliedColorU8::from_rgba(
                ch(px.red(), bg[0]),
                ch(px.green(), bg[1]),
                ch(px.blue(), bg[2]),
                255,
            )
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
        p.save_png(path).unwrap();
    };
    let make_steps = |running: bool, with_fail: bool, expand_first: bool| {
        vec![
            ToolStep {
                verb: "Searched".into(),
                target: "Documents for resumes".into(),
                raw_command: "find ~/Documents -type f -iname '*resume*'".into(),
                args_preview: "dir=~/Documents".into(),
                output_preview: String::new(),
                exit_status: Some("exit 0".into()),
                expanded: expand_first,
                status: ToolStatus::Done,
                started_at: now - Duration::from_secs(10),
                elapsed_ms: Some(1400),
                completed_at: None,
                failed_at: None,
            },
            ToolStep {
                verb: "Updated".into(),
                target: "task list".into(),
                raw_command: "manage_task".into(),
                args_preview: "action=list".into(),
                output_preview: String::new(),
                exit_status: Some("exit 0".into()),
                expanded: false,
                status: ToolStatus::Done,
                started_at: now - Duration::from_secs(9),
                elapsed_ms: Some(100),
                completed_at: None,
                failed_at: None,
            },
            ToolStep {
                verb: if running { "Running" } else { "Ran" }.into(),
                target: "tests".into(),
                raw_command: "cargo test --locked".into(),
                args_preview: String::new(),
                output_preview: if with_fail {
                    "1 test failed in theme.rs".into()
                } else {
                    String::new()
                },
                exit_status: if running {
                    None
                } else if with_fail {
                    Some("failed".into())
                } else {
                    Some("exit 0".into())
                },
                expanded: false,
                status: if running {
                    ToolStatus::Running
                } else if with_fail {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Done
                },
                started_at: now - Duration::from_secs(8),
                elapsed_ms: (!running).then_some(4500),
                completed_at: None,
                failed_at: None,
            },
        ]
    };
    let base_style = || {
        let mut s = Style::test_default().with_appearance(&Appearance {
            material: Material::Liquid,
            panel_width: 520,
            opacity: 20,
            tint: 100,
            border_opacity: 40,
            inner_border_opacity: 75,
            follow_ryoku_colors: false,
            reduce_motion: true,
            ..Default::default()
        });
        s.speed = 0.;
        s
    };
    for (name, running, expanded, fail) in [
        ("steps-running-compact", true, false, false),
        ("steps-running-expanded", true, true, false),
        ("steps-done-collapsed", false, false, false),
        ("steps-done-failed", false, true, true),
    ] {
        let mut ui = Ui::new(base_style(), now);
        ui.sandbox_requested = true;
        ui.picker.active.family = "Helium".into();
        ui.picker.active.effort = "Low".into();
        ask(
            &mut ui,
            now,
            "Run the theme tests and check why the sidebar dot is off",
        );
        ui.chat.steps = make_steps(running, fail, expanded && !fail);
        ui.chat.steps_expanded = expanded;
        ui.tool = true;
        ui.chat.had_tool = true;
        if !running {
            ui.answered(
                if fail {
                    "Build failed. Want me to inspect the path?".into()
                } else {
                    "All contrast checks pass. The muted text uses `#a6acb8` (4.6:1).".into()
                },
                false,
            );
        }
        render_silk(&ui, dir.join(format!("{name}.png")));
    }
}
