mod agy;
mod capture;
mod clipboard;
mod config;
mod context;
mod focus;
mod font;
mod format;
mod ipc;
mod log;
mod models;
mod render;
mod ui;
mod wayland;
use anyhow::Result;
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use ui::*;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    match args.get(1).and_then(|s| s.to_str()) {
        None | Some("--toggle") => wayland::run(ipc::Command::Toggle),
        Some("--with-screen") => wayland::run(ipc::Command::ToggleWithScreen),
        Some("--region") => wayland::run(ipc::Command::ToggleRegion),
        Some("--quit") => wayland::run(ipc::Command::Quit),
        Some("--status") => wayland::run(ipc::Command::Status),
        Some("--preview") => preview(args.get(2).map(std::path::Path::new)),
        Some("--bench") => benchmark(),
        _ => anyhow::bail!(
            "Usage: dropy [--toggle | --with-screen | --region | --status | --quit | --preview [frames-directory] | --bench]"
        ),
    }
}

fn preview(dir: Option<&std::path::Path>) -> Result<()> {
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
    let mut layout = render::Layout::default();
    let start = Instant::now();
    let mut style = Style::load();
    style.speed = 1.;
    let mut ui = Ui::new(style, start);
    let out_dir = dir.unwrap_or_else(|| std::path::Path::new("."));
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir)?
    }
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
                ui.chat.answer = "We’re chatting in Dropy.".into();
                ui.revision += 1;
            }
            113 => ui.answered(
                "We’re chatting in Dropy. What’s on your mind?".into(),
                false,
            ),
            140 => ui.set_expanded(now, false),
            154 => ui.close(now),
            _ => {}
        }
        layout.draw(&mut p, &mut face, &ui, now);
        if dir.is_none() && !matches!(i, 28 | 53 | 83 | 129) {
            continue;
        }
        // Neutral wallpaper sample for the preview only.
        for (n, pixel) in p.pixels_mut().iter_mut().enumerate() {
            let x = (n % WIDTH as usize) as f32 / WIDTH as f32;
            let y = (n / WIDTH as usize) as f32 / HEIGHT as f32;
            let light = (x * 3.5 - y * 1.4).sin() * 16.;
            let bg = [42. + 42. * x + light, 68. + light, 94. + 24. * x + light];
            let channel = |v: u8, i: usize| {
                v.saturating_add((bg[i] * (1. - pixel.alpha() as f32 / 255.)) as u8)
            };
            *pixel = PremultipliedColorU8::from_rgba(
                channel(pixel.red(), 0),
                channel(pixel.green(), 1),
                channel(pixel.blue(), 2),
                255,
            )
            .unwrap()
        }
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
        if let Some(dir) = dir {
            p.save_png(dir.join(format!("frame{i}.png")))?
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
        window_label: Some("kitty — ~/personal_apps/dropy".into()),
        thumb: thumb.into_boxed_slice(),
    });
    p.fill(tiny_skia::Color::TRANSPARENT);
    layout = render::Layout::default();
    layout.draw(&mut p, &mut face, &ui, now);
    p.save_png(out_dir.join("rich.png"))?;
    Ok(())
}
fn benchmark() -> Result<()> {
    let begin = Instant::now();
    let data = font::load()?;
    let mut font = font::Font::new(&data)?;
    let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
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
        "200 settled frames (cached shell+orb): median {:?}, p95 {:?}",
        static_samples[100], static_samples[190]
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

fn bgra_rect(src: &[u8], dst: &mut [u8], rect: render::Damage) {
    if rect.is_empty() {
        return;
    }
    let stride = WIDTH as usize * 4;
    let x0 = rect.x as usize * 4;
    let x1 = (rect.x + rect.w) as usize * 4;
    for y in rect.y as usize..(rect.y + rect.h) as usize {
        let row = y * stride;
        for (s, d) in src[row + x0..row + x1]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst[row + x0..row + x1].as_chunks_mut::<4>().0)
        {
            let px = u32::from_ne_bytes(*s);
            *d = ((px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16))
                .to_ne_bytes();
        }
    }
}
