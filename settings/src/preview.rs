//! Only the sibling overlay knows how to render chat. It receives appearance
//! data on stdin and returns a single synthetic PNG, never a screen capture.
use crate::{config::Appearance, wallpaper::preview_bg};
use anyhow::{Context, Result, bail, ensure};
use gpui_kit::RenderImage;
use image::{Frame, RgbaImage, imageops};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 4096;
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_TIMEOUT: Duration = Duration::from_secs(1);

pub fn overlay() -> Result<Command> {
    let path = std::env::current_exe()?.with_file_name("toggle");
    Ok(Command::new(path))
}

pub fn overlay_running() -> bool {
    let Ok(mut cmd) = overlay() else {
        return false;
    };
    let Ok(mut child) = cmd
        .arg("--status")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        stdout
            .take((MAX_STATUS_BYTES + 1) as u64)
            .read_to_end(&mut buf)?;
        Ok::<_, std::io::Error>(buf)
    });
    let deadline = Instant::now() + STATUS_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return false;
            }
        }
    };
    if !status.success() {
        let _ = reader.join();
        return false;
    }
    let Ok(Ok(bytes)) = reader.join() else {
        return false;
    };
    if bytes.len() > MAX_STATUS_BYTES {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| {
            v.get("status")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .as_deref()
        == Some("running")
}

pub fn open_overlay() -> Result<()> {
    overlay()?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Install toggle beside dropy-settings")?;
    Ok(())
}

pub fn texture(mut rgba: RgbaImage) -> Arc<RenderImage> {
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(rgba)]))
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub appearance: Option<Appearance>,
    pub expanded: bool,
    pub wallpaper: usize,
}

impl Request {
    pub fn render(&self) -> Result<Arc<RenderImage>> {
        let input = serde_json::to_vec(&(&self.appearance, self.expanded))?;
        let mut child = overlay()?
            .arg("--settings-preview")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Install toggle beside dropy-settings")?;
        let sent = child
            .stdin
            .take()
            .context("Preview input")?
            .write_all(&input);
        if let Err(err) = sent {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err.into());
        }
        let stdout = child.stdout.take().context("Preview output")?;
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            stdout
                .take((MAX_PREVIEW_BYTES + 1) as u64)
                .read_to_end(&mut buf)?;
            Ok::<_, std::io::Error>(buf)
        });
        let deadline = Instant::now() + PREVIEW_TIMEOUT;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                bail!("Preview timed out");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let bytes = reader
            .join()
            .map_err(|_| anyhow::anyhow!("Preview reader panicked"))??;
        ensure!(bytes.len() <= MAX_PREVIEW_BYTES, "Preview image too large");
        ensure!(
            status.success(),
            "Update the local Dropy launcher to enable previews"
        );
        let layer =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.into_rgba8();
        let bg = preview_bg(self.wallpaper);
        let blur = self.appearance.as_ref().map_or(0, |a| a.blur);
        Ok(texture(composite(bg, &layer, blur)))
    }
}

fn composite(bg: &RgbaImage, layer: &RgbaImage, blur: u8) -> RgbaImage {
    let mut result = bg.clone();
    let x = (i64::from(bg.width()) - i64::from(layer.width())) / 2;
    let y = (i64::from(bg.height()) - i64::from(layer.height())) / 2;
    if blur > 0 {
        let blurred = imageops::fast_blur(bg, blur as f32);
        for (i, j, pixel) in layer.enumerate_pixels() {
            // Exclude the soft shadow from the simulated compositor blur.
            if pixel[3] > 80
                && let (Ok(u), Ok(v)) = (u32::try_from(i as i64 + x), u32::try_from(j as i64 + y))
                && let Some(dst) = result.get_pixel_mut_checked(u, v)
            {
                *dst = blurred[(u, v)];
            }
        }
    }
    imageops::overlay(&mut result, layer, x, y);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallpaper::wallpaper;

    #[test]
    fn blur_stays_inside_overlay() {
        let bg = wallpaper(2, 120, 80);
        let layer = RgbaImage::from_pixel(48, 36, image::Rgba([0, 0, 0, 128]));
        let sharp = composite(&bg, &layer, 0);
        let soft = composite(&bg, &layer, 10);
        assert_ne!(sharp, soft);
        for (x, y, pixel) in soft.enumerate_pixels() {
            if !(36..84).contains(&x) || !(22..58).contains(&y) {
                assert_eq!(pixel, &bg[(x, y)]);
            }
        }
    }
}
