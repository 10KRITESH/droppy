//! Pure in-memory image validation, resampling, thumbnailing, and JPEG encoding.
use super::{Screenshot, THUMB_H, THUMB_W};
use anyhow::{Context, Result, bail};
use base64::Engine;
use std::io;
use zeroize::Zeroizing;

pub(super) fn validate_dimensions(w: u32, h: u32) -> Result<()> {
    if w == 0
        || h == 0
        || w > u16::MAX as u32
        || h > u16::MAX as u32
        || u64::from(w) * u64::from(h) > 16 * 1024 * 1024
    {
        bail!("Invalid image dimensions");
    }
    Ok(())
}

pub(super) fn validate_shm(w: u32, h: u32, stride: u32) -> Result<()> {
    validate_dimensions(w, h)?;
    if stride < w * 4 || stride > i32::MAX as u32 {
        bail!("Invalid screencopy stride");
    }
    Ok(())
}

fn span_table(src_len: usize, dst_len: usize) -> Vec<(usize, usize)> {
    (0..dst_len)
        .map(|d| {
            let s0 = d * src_len / dst_len;
            let s1 = ((d + 1) * src_len / dst_len).max(s0 + 1).min(src_len);
            (s0, s1)
        })
        .collect()
}

pub(super) fn shm_to_rgb_scaled(
    map: &[u8],
    sw: usize,
    sh: usize,
    stride: usize,
    bgr: bool,
    y_invert: bool,
    max_w: usize,
) -> (Zeroizing<Vec<u8>>, u32, u32) {
    let (dw, dh) = if sw > max_w && sw > 0 && sh > 0 {
        (
            max_w,
            ((sh as u64 * max_w as u64) / sw as u64).max(1) as usize,
        )
    } else {
        (sw, sh)
    };
    let (ri, gi, bi) = if bgr { (2, 1, 0) } else { (0, 1, 2) };
    if dw == sw && dh == sh {
        let mut rgb = Zeroizing::new(Vec::with_capacity(sw * sh * 3));
        for dy in 0..sh {
            let sy = if y_invert { sh - 1 - dy } else { dy };
            let row = &map[sy * stride..sy * stride + sw * 4];
            for px in row.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[ri], px[gi], px[bi]]);
            }
        }
        return (rgb, dw as u32, dh as u32);
    }

    let dst = box_filter(sw, sh, dw, dh, |x, y| {
        let sy = if y_invert { sh - 1 - y } else { y };
        let i = sy * stride + x * 4;
        [map[i + ri], map[i + gi], map[i + bi]]
    });
    (dst, dw as u32, dh as u32)
}

fn resample_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Zeroizing<Vec<u8>> {
    box_filter(sw, sh, dw, dh, |x, y| {
        let i = (y * sw + x) * 3;
        [src[i], src[i + 1], src[i + 2]]
    })
}

fn box_filter(
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    pixel: impl Fn(usize, usize) -> [u8; 3],
) -> Zeroizing<Vec<u8>> {
    let x_spans = span_table(sw, dw);
    let y_spans = span_table(sh, dh);
    let mut dst = Zeroizing::new(Vec::with_capacity(dw * dh * 3));
    for &(y0, y1) in &y_spans {
        let rows_n = (y1 - y0) as u32;
        for &(x0, x1) in &x_spans {
            let count = rows_n * (x1 - x0) as u32;
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let [red, green, blue] = pixel(sx, sy);
                    r += u32::from(red);
                    g += u32::from(green);
                    b += u32::from(blue);
                }
            }
            dst.push((r / count) as u8);
            dst.push((g / count) as u8);
            dst.push((b / count) as u8);
        }
    }
    dst
}

fn make_thumbnail(rgb: &[u8], sw: u32, sh: u32) -> Box<[u8]> {
    let small = resample_rgb(rgb, sw as usize, sh as usize, THUMB_W, THUMB_H);
    let mut rgba = Vec::with_capacity(THUMB_W * THUMB_H * 4);
    for p in small.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    rgba.into_boxed_slice()
}

pub(super) fn encode_jpeg_with_thumb(
    scaled: &[u8],
    dw: u32,
    dh: u32,
    jpeg_quality: u8,
    window_label: Option<String>,
) -> Result<Screenshot> {
    validate_dimensions(dw, dh)?;
    if !(60..=95).contains(&jpeg_quality) {
        bail!("Invalid JPEG quality");
    }
    if scaled.len() != dw as usize * dh as usize * 3 {
        bail!("Invalid JPEG input");
    }
    let thumb = make_thumbnail(scaled, dw, dh);
    struct ZeroizingWriter(Zeroizing<Vec<u8>>);
    impl io::Write for ZeroizingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let needed = self.0.len().saturating_add(bytes.len());
            if !crate::agy::grow_zeroized(&mut self.0, needed, 64 * 1024 * 1024) {
                return Err(io::Error::other("Encoded JPEG too large"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = ZeroizingWriter(Zeroizing::new(Vec::with_capacity(128 * 1024)));
    let encoder = jpeg_encoder::Encoder::new(&mut writer, jpeg_quality);
    encoder
        .encode(
            scaled,
            dw.try_into()?,
            dh.try_into()?,
            jpeg_encoder::ColorType::Rgb,
        )
        .context("Encode screenshot JPEG")?;
    let jpeg_bytes = writer.0.len();
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(writer.0.as_slice());
    Ok(Screenshot {
        jpeg_b64,
        window_label,
        thumb,
        dims: (dw, dh),
        jpeg_bytes,
    })
}

pub(super) fn encode_from_rgb(
    rgb: &[u8],
    sw: u32,
    sh: u32,
    max_w: u32,
    jpeg_quality: u8,
    window_label: Option<String>,
) -> Result<(Screenshot, u32, u32)> {
    validate_dimensions(sw, sh)?;
    if !(60..=95).contains(&jpeg_quality) {
        bail!("Invalid JPEG quality");
    }
    if max_w == 0 || rgb.len() != sw as usize * sh as usize * 3 {
        bail!("Invalid RGB input");
    }
    let (scaled, dw, dh) = if sw > max_w {
        let dw = max_w;
        let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
        (
            resample_rgb(rgb, sw as usize, sh as usize, dw as usize, dh as usize),
            dw,
            dh,
        )
    } else {
        return encode_jpeg_with_thumb(rgb, sw, sh, jpeg_quality, window_label)
            .map(|shot| (shot, sw, sh));
    };
    encode_jpeg_with_thumb(&scaled, dw, dh, jpeg_quality, window_label).map(|shot| (shot, sw, sh))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_invalid_buffers() {
        assert!(validate_shm(10, 10, 39).is_err());
        assert!(validate_shm(0, 1, 4).is_err());
        assert!(validate_shm(1, 65536, 4).is_err());
        assert!(encode_from_rgb(&[], 0, 0, 320, 80, None).is_err());
        assert!(encode_from_rgb(&[], 10, 10, 320, 80, None).is_err());
        let rgb = vec![120u8; 4 * 4 * 3];
        assert!(encode_from_rgb(&rgb, 4, 4, 320, 59, None).is_err());
        assert!(encode_from_rgb(&rgb, 4, 4, 320, 96, None).is_err());
    }

    #[test]
    fn downscales_and_encodes_jpeg_with_thumbnail() {
        let sw = 640u32;
        let sh = 360u32;
        let rgb = vec![120u8; (sw * sh * 3) as usize];
        let (shot, orig_w, orig_h) =
            encode_from_rgb(&rgb, sw, sh, 320, 80, Some("kitty — bash".into())).unwrap();
        assert_eq!((orig_w, orig_h), (640, 360));
        assert!(!shot.jpeg_b64.is_empty());
        assert_eq!(shot.thumb.len(), THUMB_W * THUMB_H * 4);
        assert_eq!(shot.window_label.as_deref(), Some("kitty — bash"));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&shot.jpeg_b64)
            .unwrap();
        assert_eq!(&decoded[..2], &[0xFF, 0xD8]);
        assert_eq!(shot.dims, (320, 180));
        assert_eq!(shot.jpeg_bytes, decoded.len());

        let textured: Vec<u8> = (0..(128 * 128 * 3))
            .map(|i| ((i * 37) ^ (i >> 3)) as u8)
            .collect();
        let (low, _, _) = encode_from_rgb(&textured, 128, 128, 128, 60, None).unwrap();
        let (high, _, _) = encode_from_rgb(&textured, 128, 128, 128, 95, None).unwrap();
        assert!(high.jpeg_b64.len() >= low.jpeg_b64.len());
    }

    #[test]
    fn shm_direct_downscale_handles_bgr_and_y_invert() {
        let (sw, sh) = (4usize, 4usize);
        let stride = sw * 4;
        let mut shm = vec![0u8; stride * sh];
        for y in 0..sh {
            for x in 0..sw {
                let i = y * stride + x * 4;
                let red = if y == 0 { 200 } else { 10 };
                shm[i] = 30;
                shm[i + 1] = 20;
                shm[i + 2] = red;
                shm[i + 3] = 255;
            }
        }
        let (rgb, dw, dh) = shm_to_rgb_scaled(&shm, sw, sh, stride, true, true, 2);
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(rgb[0], 10);
        assert_eq!(rgb[6], 105);
        assert_eq!(rgb[7], 20);
        assert_eq!(rgb[8], 30);
    }
}
