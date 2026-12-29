#[cfg(any(feature = "devtools", debug_assertions))]
use crate::capture;
use crate::{font, render, ui::*};
#[cfg(any(feature = "devtools", debug_assertions))]
use crate::{models, render::bgra_rect};
use anyhow::{Context, Result};
#[cfg(any(feature = "devtools", debug_assertions))]
use std::time::Duration;
use std::time::Instant;
use tiny_skia::Pixmap;
#[cfg(any(feature = "devtools", debug_assertions))]
use tiny_skia::PremultipliedColorU8;
#[cfg(any(feature = "devtools", debug_assertions))]
fn composite_wallpaper(p: &mut Pixmap) {
    // Neutral wallpaper sample for the preview only.
    for (n, pixel) in p.pixels_mut().iter_mut().enumerate() {
        let x = (n % WIDTH as usize) as f32 / WIDTH as f32;
        let y = (n / WIDTH as usize) as f32 / HEIGHT as f32;
        let light = (x * 3.5 - y * 1.4).sin() * 16.;
        let bg = [42. + 42. * x + light, 68. + light, 94. + 24. * x + light];
        let channel =
            |v: u8, i: usize| v.saturating_add((bg[i] * (1. - pixel.alpha() as f32 / 255.)) as u8);
        *pixel = PremultipliedColorU8::from_rgba(
            channel(pixel.red(), 0),
            channel(pixel.green(), 1),
            channel(pixel.blue(), 2),
            255,
        )
        .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
}

#[cfg(any(feature = "devtools", debug_assertions))]
pub fn preview(dir: Option<&std::path::Path>) -> Result<()> {
    let out_dir = dir.context("--preview requires an output directory")?;
    std::fs::create_dir_all(out_dir)?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut p = Pixmap::new(WIDTH, HEIGHT).context("Allocate preview canvas")?;
    let mut layout = render::Layout::default();
    let start = Instant::now();
    let mut style = Style::load();
    style.speed = 1.;
    let mut ui = Ui::new(style, start);
    // Sample variants for an offline preview. Live lists come only from AGY.
    ui.picker.groups = models::parse(
        "gemini-helium-low  Gemini Helium (Low)\ngemini-helium-medium  Gemini Helium (Medium)\ngemini-helium-high  Gemini Helium (High)\ngemini-flash-low  Gemini Flash (Low)\nclaude-sonnet  Claude Sonnet\nclaude-opus  Claude Opus",
    );
    for i in 0..=165 {
        let now = start + Duration::from_millis(i * 32);
        match i {
            33 => {
                ui.set_expanded(now, true);
                ui.picker.open = true;
            }
            68 => {
                ui.picker.open = false;
                ui.insert(now, "What’s going on?");
            }
            89 => ui.submitted(now),
            102 => {
                ui.chat.answer = "We’re chatting in droppy.".into();
                ui.revision += 1;
            }
            113 => ui.answered(
                "We’re chatting in droppy. What’s on your mind?".into(),
                false,
            ),
            140 => ui.set_expanded(now, false),
            154 => ui.close(now),
            _ => {}
        }
        layout.draw(&mut p, &mut face, &ui, now);
        composite_wallpaper(&mut p);
        if i == 28 {
            p.save_png(out_dir.join("compact.png"))?
        }
        if i == 53 {
            p.save_png(out_dir.join("models.png"))?;
        }
        if i == 83 {
            p.save_png(out_dir.join("composer.png"))?;
        }
        if i == 129 {
            p.save_png(out_dir.join("expanded.png"))?
        }
        if std::env::var_os("DROPPY_PREVIEW_FRAMES").is_some_and(|v| v == "1") {
            p.save_png(out_dir.join(format!("frame{i}.png")))?
        }
    }
    let now = start + Duration::from_secs(6);
    let mut style = Style::load();
    style.speed = 0.;
    let mut ui = Ui::new(style, now);
    ui.insert(now, "hello");
    ui.submitted(now);
    ui.answered("Connection refused by the local service.".into(), true);
    p.fill(tiny_skia::Color::TRANSPARENT);
    layout = render::Layout::default();
    layout.draw(&mut p, &mut face, &ui, now);
    composite_wallpaper(&mut p);
    p.save_png(out_dir.join("retry.png"))?;
    let mut style = Style::load();
    style.speed = 0.;
    let mut ui = Ui::new(style, now);
    ui.insert(now, "Explain this screen");
    ui.submitted(now);
    ui.answered(
        "Here is a **summary** with `inline_code` and [docs](https://example.com):\n\n```rs\nfn main() {\n    println!(\"hello\");\n}\n```"
            .into(),
        false,
    );
    let mut thumb = vec![0u8; capture::THUMB_W * capture::THUMB_H * 4];
    for y in 0..capture::THUMB_H {
        for x in 0..capture::THUMB_W {
            let i = (y * capture::THUMB_W + x) * 4;
            thumb[i] = (40 + x * 5) as u8;
            thumb[i + 1] = (80 + y * 6) as u8;
            thumb[i + 2] = 190;
            thumb[i + 3] = 255;
        }
    }
    ui.attachment = Attachment::Ready(capture::Screenshot {
        jpeg_b64: String::new(),
        window_label: Some("kitty — ~/projects/droppy".into()),
        thumb: thumb.into_boxed_slice(),
        dims: (1280, 720),
        jpeg_bytes: 86_016,
    });
    p.fill(tiny_skia::Color::TRANSPARENT);
    layout = render::Layout::default();
    layout.draw(&mut p, &mut face, &ui, now);
    composite_wallpaper(&mut p);
    p.save_png(out_dir.join("rich.png"))?;
    let mut style = Style::load();
    style.speed = 0.;
    let mut ui = Ui::new(style, now);
    ui.insert(now, "How much disk space is free on this machine?");
    ui.submitted(now);
    ui.set_approval_prompt("Run command".into(), "df -h".into(), None);
    p.fill(tiny_skia::Color::TRANSPARENT);
    layout = render::Layout::default();
    layout.draw(&mut p, &mut face, &ui, now);
    composite_wallpaper(&mut p);
    p.save_png(out_dir.join("approval.png"))?;
    Ok(())
}
#[cfg(any(feature = "devtools", debug_assertions))]
pub fn benchmark() -> Result<()> {
    let begin = Instant::now();
    let data = font::load()?;
    let mut font = font::Font::new(&data)?;
    let mut p = Pixmap::new(WIDTH, HEIGHT).context("Allocate preview canvas")?;
    let mut layout = render::Layout::default();
    let mut style = Style::load();
    style.speed = 1.;
    let mut ui = Ui::new(style, begin);
    let base = begin + Duration::from_secs(1);
    layout.draw(&mut p, &mut font, &ui, base);
    println!("Load style, font and draw compact: {:?}", begin.elapsed());
    ui.insert(base, "How could I simplify this layout?");
    let mut samples = Vec::new();
    let mut dst = vec![0u8; p.data().len()];
    for i in 0..600 {
        let now = base + Duration::from_millis(i % 60 * 7);
        let clock = Instant::now();
        layout.draw(&mut p, &mut font, &ui, now);
        bgra_rect(p.data(), &mut dst, layout.last_damage);
        std::hint::black_box(&dst);
        samples.push(clock.elapsed())
    }
    samples.sort_unstable();
    println!(
        "600 expansion frames incl. dirty BGRA copy: median {:?}, p95 {:?}",
        samples[300], samples[570]
    );
    let mut static_samples = Vec::new();
    let settled = base + Duration::from_secs(2);
    for _ in 0..200 {
        let clock = Instant::now();
        layout.draw(&mut p, &mut font, &ui, settled);
        bgra_rect(p.data(), &mut dst, layout.last_damage);
        std::hint::black_box(&dst);
        static_samples.push(clock.elapsed());
    }
    static_samples.sort_unstable();
    println!(
        "200 settled frames (cached shell+icon): median {:?}, p95 {:?}",
        static_samples[100], static_samples[190]
    );
    let mut blinks = Vec::with_capacity(200);
    for i in 0..200 {
        let clock = Instant::now();
        anyhow::ensure!(layout.blink(&mut p, i % 2 != 0), "missing composer caret");
        bgra_rect(p.data(), &mut dst, layout.last_damage);
        std::hint::black_box(&dst);
        blinks.push(clock.elapsed());
    }
    blinks.sort_unstable();
    println!(
        "200 caret-only frames: median {:?}, p95 {:?}",
        blinks[100], blinks[190]
    );
    let mut chat_style = Style::load();
    chat_style.speed = 0.;
    let mut chat_ui = Ui::new(chat_style, settled);
    for n in 0..12 {
        chat_ui.insert(settled, &format!("Question {n}?"));
        chat_ui.submitted(settled);
        chat_ui.answered(
            "Here is a sample **reply** with `code` and a [link](https://example.com). ".repeat(4),
            false,
        );
    }
    let mut chat_layout = render::Layout::default();
    let mut chat_samples = Vec::new();
    for s in 0..200 {
        chat_ui.chat.scroll = -((s % 10) as isize);
        let clock = Instant::now();
        chat_layout.draw(&mut p, &mut font, &chat_ui, settled);
        bgra_rect(p.data(), &mut dst, chat_layout.last_damage);
        std::hint::black_box(&dst);
        chat_samples.push(clock.elapsed());
    }
    chat_samples.sort_unstable();
    println!(
        "200 12-turn transcript scroll frames: median {:?}, p95 {:?}",
        chat_samples[100], chat_samples[190]
    );
    let mut hover_samples = Vec::new();
    for h in 0..200 {
        chat_ui.hover = if h % 2 == 0 { Hit::Close } else { Hit::None };
        let clock = Instant::now();
        chat_layout.draw(&mut p, &mut font, &chat_ui, settled);
        bgra_rect(p.data(), &mut dst, chat_layout.last_damage);
        std::hint::black_box(&dst);
        hover_samples.push(clock.elapsed());
    }
    hover_samples.sort_unstable();
    println!(
        "200 12-turn hover frames (cached transcript): median {:?}, p95 {:?}",
        hover_samples[100], hover_samples[190]
    );
    let mut stream_style = Style::load();
    stream_style.speed = 0.;
    let mut stream_ui = Ui::new(stream_style, settled);
    stream_ui.insert(settled, "Write a long markdown doc");
    stream_ui.submitted(settled);
    let chunk = "Here is **formatted** output with `code` and a [doc](https://example.com).\n";
    let mut stream_layout = render::Layout::default();
    let mut stream_samples = Vec::new();
    for s in 0..100 {
        stream_ui.chat.answer.push_str(chunk);
        stream_ui.revision += 1;
        let t = settled + Duration::from_millis(s * 16);
        let clock = Instant::now();
        stream_layout.draw(&mut p, &mut font, &stream_ui, t);
        bgra_rect(p.data(), &mut dst, stream_layout.last_damage);
        std::hint::black_box(&dst);
        stream_samples.push(clock.elapsed());
    }
    stream_samples.sort_unstable();
    println!(
        "100 streaming markdown frames (throttled): median {:?}, p95 {:?}",
        stream_samples[50], stream_samples[95]
    );
    Ok(())
}

/// Render only sample content. Neither a Wayland connection nor live chat data
/// is needed to preview a candidate appearance in the settings process.
pub fn settings_preview(mut style: Style, expanded: bool) -> Result<(u32, u32, Vec<u8>)> {
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate settings preview")?;
    let now = Instant::now();
    style.speed = 0.;
    let mut ui = Ui::new(style, now);
    if expanded {
        ui.insert(now, "Hey Pip");
        ui.submitted(now);
        ui.answered("How can I help?".into(), false);
    }
    let bounds = render::Layout::default().draw(&mut canvas, &mut face, &ui, now);
    let crop = render::Damage::from_bounds(bounds);
    // PNG takes straight alpha, while tiny-skia paints premultiplied pixels.
    let mut rgba = Vec::with_capacity((crop.w * crop.h * 4) as usize);
    for y in crop.y..crop.y + crop.h {
        let start = (y * WIDTH + crop.x) as usize;
        for pixel in &canvas.pixels()[start..start + crop.w as usize] {
            let c = pixel.demultiply();
            rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
    }
    Ok((crop.w, crop.h, rgba))
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_previews_crop_the_transparent_canvas() {
        let (cw, ch, compact) = super::settings_preview(super::Style::load(), false).unwrap();
        let (w, h, expanded) = super::settings_preview(super::Style::load(), true).unwrap();
        assert!(cw < w && ch < h && w <= super::WIDTH && h < super::HEIGHT);
        for (width, height, bytes) in [(cw, ch, compact), (w, h, expanded)] {
            assert_eq!(bytes.len(), (width * height * 4) as usize);
            assert_eq!(bytes[3], 0);
            assert!(bytes.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        }
    }

    #[cfg(any(feature = "devtools", debug_assertions))]
    #[test]
    fn preview_requires_explicit_directory() {
        assert!(super::preview(None).is_err());
    }
    #[cfg(any(feature = "devtools", debug_assertions))]
    #[test]
    fn composite_wallpaper_makes_preview_opaque() {
        let mut p = tiny_skia::Pixmap::new(super::WIDTH, super::HEIGHT).unwrap();
        p.fill(tiny_skia::Color::TRANSPARENT);
        super::composite_wallpaper(&mut p);
        assert!(p.pixels().iter().all(|px| px.alpha() == 255));
    }
}
