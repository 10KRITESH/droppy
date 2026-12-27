mod agy;
mod context;
mod focus;
mod font;
mod format;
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
        None => wayland::run(false),
        Some("--quit") => wayland::run(true),
        Some("--preview") => preview(args.get(2).map(std::path::Path::new)),
        Some("--bench") => benchmark(),
        _ => anyhow::bail!("Usage: handy [--quit | --preview [frames-directory] | --bench]"),
    }
}

fn preview(dir: Option<&std::path::Path>) -> Result<()> {
    let data = font::load()?;
    let bold = font::load_bold_fallback();
    let fallback = font::load_fallback();
    let mut face = font::Font::with_fallbacks(&data, bold.as_deref(), fallback.as_deref())?;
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
                ui.chat.answer = "We’re chatting in Handy.".into();
                ui.revision += 1;
            }
            113 => ui.answered(
                "We’re chatting in Handy. What’s on your mind?".into(),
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
    layout = render::Layout::default();
    layout.draw(&mut p, &mut face, &ui, now);
    p.save_png(out_dir.join("retry.png"))?;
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
        bgra(p.data(), &mut dst);
        std::hint::black_box(&dst);
        samples.push(clock.elapsed())
    }
    samples.sort_unstable();
    println!(
        "600 expansion frames incl. BGRA copy: median {:?}, p95 {:?}",
        samples[300], samples[570]
    );
    Ok(())
}

fn bgra(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0)
    {
        d.copy_from_slice(&[s[2], s[1], s[0], s[3]])
    }
}
