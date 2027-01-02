use super::{Damage, Rgb, mix, tokens};
use crate::config::Material;
use crate::ui::{Bounds, HEIGHT, Style, TOP, WIDTH};
use tiny_skia::{Pixmap, PremultipliedColorU8};

// Shadow extent is in logical pixels. Keep these within Damage::from_bounds.
const SHADOW_EXTENT: usize = 14;
const SHADOW_OFFSET_Y: usize = 4;
const SHADOW_ALPHA: f32 = 0.39;
const EXPANDED_RADIUS_REDUCTION: f32 = tokens::SPACE_SM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShellKey {
    w: u32,
    h: u32,
    x: u32,
    show: u32,
    expand: u32,
    well_height: u32,
    surface: Rgb,
    ink: Rgb,
    blue: Rgb,
    contrast: bool,
    material: Option<Material>,
    opacity: u8,
    corner_radius: u32,
    shadow: u32,
    border_opacity: u32,
    inner_border_opacity: u32,
    border_width: u32,
    sheen: u32,
    optical_intensity: u32,
    composer_fill: u32,
}

pub struct ShellCache {
    key: ShellKey,
    rect: Damage,
    pixels: Vec<PremultipliedColorU8>,
}

impl ShellCache {
    pub(super) fn includes_well(&self) -> bool {
        self.key.well_height != 0
    }
}

// The middle of each scanline has one colour. Compute the signed distance
// only in the rounded ends, mirroring the result for the other side.
pub fn draw(
    p: &mut Pixmap,
    b: Bounds,
    s: &Style,
    show: f32,
    expand: f32,
    cache: &mut Option<ShellCache>,
) {
    let show_c = show.clamp(0., 1.);
    let expand_c = expand.clamp(0., 1.);
    let settled_open = (show - 1.).abs() < 0.002 && (expand - 1.).abs() < 0.002;
    let rect = Damage::from_bounds(b);
    let key = ShellKey {
        // At rest the composer background never overlaps the header or
        // transcript. Cache it with the shell, leaving controls and text live.
        well_height: if settled_open && !b.menu && !b.quick_menu {
            b.field_h as u32
        } else {
            0
        },
        w: b.w as u32,
        h: b.h as u32,
        x: b.x as u32,
        show: (show_c * 1000.).round() as u32,
        expand: (expand_c * 1000.).round() as u32,
        surface: s.surface,
        ink: s.ink,
        blue: s.blue,
        contrast: s.contrast,
        material: s.material,
        opacity: if s.material == Some(Material::Solid) {
            100
        } else if b.menu || b.quick_menu {
            s.opacity.max(72)
        } else {
            s.opacity
        },
        corner_radius: (s.corner_radius * 10.).round() as u32,
        shadow: (s.shadow * 1000.).round() as u32,
        border_opacity: (s.border_opacity.clamp(0., 1.) * 1000.).round() as u32,
        inner_border_opacity: (s.inner_border_opacity.clamp(0., 1.) * 1000.).round() as u32,
        border_width: (s.border_width * 10.).round() as u32,
        optical_intensity: (s.optical_intensity * 100.).round() as u32,
        sheen: (s.sheen.clamp(0., 1.) * 1000.).round() as u32,
        composer_fill: (s.composer_fill.clamp(0., 1.) * 1000.).round() as u32,
    };
    let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
    if let Some(c) = cache.as_ref()
        && c.key == key
    {
        let w = c.rect.w as usize;
        let x0 = c.rect.x as usize;
        for dy in 0..c.rect.h as usize {
            let src = &c.pixels[dy * w..(dy + 1) * w];
            rows[c.rect.y as usize + dy][x0..x0 + w].copy_from_slice(src);
        }
        return;
    }

    // A miss also has to overwrite the transparent padding around the shadow.
    for row in &mut rows[rect.y as usize..(rect.y + rect.h) as usize] {
        row[rect.x as usize..(rect.x + rect.w) as usize].fill(PremultipliedColorU8::TRANSPARENT);
    }
    let pill_r = b.h / 2.;
    let panel_r = pill_r
        .min(s.corner_radius - expand_c * EXPANDED_RADIUS_REDUCTION)
        .max(tokens::RADIUS_LG);
    let morph_t = crate::motion::Ease::OutCubic.apply(expand_c * show_c);
    let r = crate::motion::lerp(pill_r, panel_r, morph_t)
        .min(pill_r)
        .max(tokens::RADIUS_LG.min(pill_r));
    let a = (show_c * 2.2).clamp(0., 1.);
    let emerge_lift = if show_c > 0. && show_c < 1. {
        (1. - crate::motion::Ease::OutCubic.apply(show_c)) * 0.14
    } else {
        0.
    };
    let alpha_scale = key.opacity as f32 / 100.;
    let first = (b.x as usize).saturating_sub(SHADOW_EXTENT);
    let end = ((b.x + b.w) as usize + SHADOW_EXTENT).min(WIDTH as usize);
    let edge = r.ceil() as usize + SHADOW_EXTENT;
    let hy = b.h / 2. - r;
    let h_end = ((TOP + b.h) as usize + SHADOW_EXTENT + SHADOW_OFFSET_Y + 1).min(HEIGHT as usize);
    let is_liquid = matches!(s.material, Some(Material::Liquid));
    if is_liquid && !s.contrast {
        // Refined neutral Liquid Glass: clean subtle vertical sheen, soft
        // full-perimeter inner edge fade (no harsh top white bar), and a
        // delicate hairline rim controlled smoothly by `border_opacity`.
        let border_scale = s.border_opacity.clamp(0., 1.);
        let optical = s.optical_intensity;
        let edge_light = optical * (border_scale / 0.34).min(1.);

        let half_w = b.w / 2.;
        let half_h = b.h / 2.;
        let hx = (half_w - r).max(0.);
        let x_start = first;
        let x_end = end;
        for (y, row) in rows.iter_mut().enumerate().take(h_end) {
            let v = y as f32 + 0.5 - TOP;
            let t = (v / b.h).clamp(0., 1.);
            let base = s.material_fill(t);
            let dy = ((v - half_h).abs() - hy).max(0.);
            let sy = ((v - half_h - SHADOW_OFFSET_Y as f32).abs() - hy).max(0.);
            for (x, dst) in row.iter_mut().enumerate().take(x_end).skip(x_start) {
                let u_px = x as f32 + 0.5 - b.x;
                let u = (u_px / b.w).clamp(0., 1.);
                let dx = ((u_px - half_w).abs() - hx).max(0.);
                let d = (dx * dx + dy * dy).sqrt() - r;
                let cover = (0.5 - d).clamp(0., 1.);
                let sd = (dx * dx + sy * sy).sqrt() - r;
                let shade = (1. - sd / SHADOW_EXTENT as f32).clamp(0., 1.);

                // Subtle neutral diagonal light falloff controlled by `sheen`,
                // with a gentle lift while emerging on summon (#01).
                let tl = ((1. - u) * (1. - t)).clamp(0., 1.).powi(2);
                let sheen_w = (tl * 0.12 * s.sheen.clamp(0., 1.) + emerge_lift * (1. - t).powi(2))
                    .clamp(0., 1.);
                let mut rgb = mix(base, [255, 255, 255], sheen_w);

                // Soft full-perimeter inner edge glow (no abrupt top strip).
                let bevel = if d < -0.5 && d > -7.5 {
                    (1. - (-d - 0.5) / 7.0).clamp(0., 1.).powf(3.2)
                } else {
                    0.
                };
                if bevel > 0. && border_scale > 0. {
                    let bevel_w = bevel * border_scale * (0.045 + 0.035 * (1. - t).powi(2));
                    rgb = mix(rgb, [255, 255, 255], bevel_w);
                }

                // Clean single hairline perimeter rim scaled by `border_width` and `border_opacity`.
                let rim_w = s.border_width.clamp(0.5, 2.0);
                let border = (rim_w - 0.35 + d).clamp(0., 1.) * border_scale;
                let border_strength = (0.20 + 0.14 * (1. - t).powi(2)).clamp(0., 0.36);
                let rim = mix(rgb, [255, 255, 255], border_strength);
                let mut fill = cover * (alpha_scale + (1. - alpha_scale) * (border * 0.55));
                let mut out_rgb = mix(rgb, rim, border);
                // Keep highlights static and confined to the curved perimeter.
                // Composite above the translucent base so highlights remain
                // visible even when the glass itself is almost clear.
                if edge_light > 0. && cover > 0. && d > -7. {
                    let diagonal = (0.56 * u + 0.44 * t).clamp(0., 1.);
                    let corner = (1. - diagonal * 5.).max(0.).powi(2) * 0.52
                        + ((diagonal - 0.74) / 0.26).max(0.).powi(2) * 0.78;
                    let lip = (d + rim_w + 0.45).clamp(0., 1.);
                    let soft = (1. + d / 7.).clamp(0., 1.).powi(3);
                    let light = edge_light
                        * cover
                        * (lip * (corner + 0.19 * (1. - t).powi(4))
                            + soft * (0.07 * (1. - t) + 0.05 * corner));
                    fill += (1. - fill) * light;
                    out_rgb = mix(out_rgb, [255; 3], light / fill.max(0.001));
                }
                // Separate contact and diffuse shadows within the damage margin.
                let shade_alpha = (SHADOW_ALPHA + 0.04) * s.shadow * shade * shade
                    + optical * s.shadow * (0.36 * shade + 0.20 * shade.powi(4));
                let opacity = (a * (fill + (1. - cover) * shade_alpha)).clamp(0., 1.);
                let alpha = (opacity * 255.) as u8;
                let ch = |k: usize| ((out_rgb[k] as f32 * fill * a) as u8).min(alpha);
                *dst = PremultipliedColorU8::from_rgba(ch(0), ch(1), ch(2), alpha)
                    .unwrap_or(PremultipliedColorU8::TRANSPARENT);
            }
        }
    } else {
        for (y, row) in rows.iter_mut().enumerate().take(h_end) {
            let v = y as f32 + 0.5 - TOP;
            let t = (v / b.h).clamp(0., 1.);
            let base = s.material_fill(t);
            let rim = mix(
                base,
                if matches!(s.material, Some(Material::Clear)) {
                    [255, 255, 255]
                } else {
                    mix(s.ink, s.blue, t)
                },
                if s.contrast {
                    0.6
                } else if matches!(s.material, Some(Material::Clear)) {
                    0.18 + 0.24 * (1. - t).powi(5)
                } else if matches!(s.material, Some(Material::Solid)) {
                    0.12
                } else if s.material.is_some() {
                    0.23 + 0.25 * (1. - t).powi(5)
                } else {
                    0.14 + 0.19 * (1. - t).powi(5)
                },
            );
            let dy = ((v - b.h / 2.).abs() - hy).max(0.);
            let sy = ((v - b.h / 2. - SHADOW_OFFSET_Y as f32).abs() - hy).max(0.);
            let border_scale = s.border_opacity.clamp(0., 1.);
            let rim_w = s.border_width.clamp(0.5, 2.0);

            let pixel = |dx: f32| {
                let d = (dx * dx + dy * dy).sqrt() - r;
                let cover = (0.5 - d).clamp(0., 1.);
                let shade =
                    (1. - ((dx * dx + sy * sy).sqrt() - r) / SHADOW_EXTENT as f32).clamp(0., 1.);
                let border = (rim_w + 0.5 + d).clamp(0., 1.) * border_scale;
                let fill = cover * (alpha_scale + (1. - alpha_scale) * border);
                let opacity = (a * (fill + (1. - cover) * SHADOW_ALPHA * s.shadow * shade * shade))
                    .clamp(0., 1.);
                let alpha = (opacity * 255.) as u8;
                let rgb = mix(base, rim, border);
                let ch = |k: usize| ((rgb[k] as f32 * fill * a) as u8).min(alpha);
                PremultipliedColorU8::from_rgba(ch(0), ch(1), ch(2), alpha)
                    .unwrap_or(PremultipliedColorU8::TRANSPARENT)
            };
            if first + edge < end.saturating_sub(edge) {
                row[first + edge..end - edge].fill(pixel(0.));
            }
            for i in 0..edge {
                if first + i < WIDTH as usize && end > i {
                    let c = pixel((r + SHADOW_EXTENT as f32 - 0.5 - i as f32).max(0.));
                    row[first + i] = c;
                    row[end - 1 - i] = c;
                }
            }
        }
    }

    if key.well_height != 0 {
        super::draft::draw_well(p, b, s, 1.);
    }
    let rows = p.pixels().as_chunks::<{ WIDTH as usize }>().0;
    let rw = rect.w as usize;
    let rh = rect.h as usize;
    let rx = rect.x as usize;
    let mut pixels = cache.take().map_or_else(Vec::new, |c| c.pixels);
    pixels.clear();
    pixels.reserve(rw * rh);
    for dy in 0..rh {
        pixels.extend_from_slice(&rows[rect.y as usize + dy][rx..rx + rw]);
    }
    *cache = Some(ShellCache { key, rect, pixels });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Appearance;
    use crate::ui::{GLASS_TEXT_OPACITY, contrast_ratio};

    // Source-over in the renderer’s premultiplied sRGB byte space. Measure
    // actual shell pixels, including the composer fill, before drawing text.
    fn over(pixel: PremultipliedColorU8, wallpaper: Rgb) -> Rgb {
        let inv = 255 - u32::from(pixel.alpha());
        let rgb = [pixel.red(), pixel.green(), pixel.blue()];
        std::array::from_fn(|i| rgb[i] + ((u32::from(wallpaper[i]) * inv + 127) / 255) as u8)
    }

    #[test]
    fn semantic_inks_on_composited_materials() {
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        let mut bounds = Bounds::new(1., 1.);
        bounds.h = 314.;
        for material in [
            Material::Clear,
            Material::Smoke,
            Material::Opal,
            Material::Frost,
            Material::Liquid,
            Material::Solid,
        ] {
            for (opacity, high_contrast) in [
                (65, false),
                (GLASS_TEXT_OPACITY, false),
                (100, false),
                (0, true),
            ] {
                let mut primary = f32::INFINITY;
                let mut secondary = f32::INFINITY;
                let mut composer = f32::INFINITY;
                let mut selected = f32::INFINITY;
                {
                    let s = Style::test_default().with_appearance(&Appearance {
                        material,
                        opacity,
                        high_contrast,
                        ..Default::default()
                    });
                    draw(&mut canvas, bounds, &s, 1., 1., &mut cache);
                    let roles = [s.info(), s.muted(), s.danger(), s.success(), s.warning()];
                    for fg in [s.info(), s.ink] {
                        selected = selected.min(contrast_ratio(fg, s.selected_surface()));
                    }
                    // Code Copy confirmation is drawn over two opaque tints.
                    let header = mix(s.surface, s.ink, tokens::CODE_HEADER_TINT);
                    let copied = mix(header, s.success(), tokens::ALPHA_COPIED);
                    assert!(contrast_ratio(s.success(), copied) >= 4.5);
                    for row in [2, 30, 157, 248, 280] {
                        let px = canvas.pixel(WIDTH / 2, TOP as u32 + row).unwrap();
                        for wall in [[0; 3], [255; 3], [47, 74, 101], [255, 210, 10]] {
                            let bg = over(px, wall);
                            if row == 280 {
                                composer = composer.min(contrast_ratio(s.ink, bg));
                                continue;
                            }
                            primary = primary.min(contrast_ratio(s.ink, bg));
                            for fg in roles {
                                secondary = secondary.min(contrast_ratio(fg, bg));
                            }
                        }
                    }
                }
                eprintln!(
                    "{material:?} {opacity}% hc={high_contrast}: primary {primary:.3}, roles {secondary:.3}, composer {composer:.3}, selected {selected:.3}"
                );
                assert!(primary >= 4.5 && composer >= 4.5 && selected >= 4.5);
                if opacity >= GLASS_TEXT_OPACITY || high_contrast || material == Material::Solid {
                    assert!(secondary >= 4.5);
                } else {
                    assert!(secondary >= 3.);
                }
            }
        }
    }

    #[test]
    fn airy_clear_keeps_requested_alpha_and_high_contrast_offers_opaque_fallback() {
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        for (opacity, high_contrast, expected) in [(0, false, 0), (40, false, 102), (40, true, 255)]
        {
            let s = Style::test_default().with_appearance(&Appearance {
                material: Material::Clear,
                opacity,
                high_contrast,
                ..Default::default()
            });
            draw(&mut canvas, Bounds::new(1., 1.), &s, 1., 1., &mut cache);
            let px = canvas.pixel(WIDTH / 2, TOP as u32 + 30).unwrap();
            assert_eq!(px.alpha(), expected);
            assert!(contrast_ratio(s.ink, over(px, [0; 3])) >= 4.5);
            let on_white = contrast_ratio(s.ink, over(px, [255; 3]));
            eprintln!("Clear {opacity}% hc={high_contrast} white wallpaper: {on_white:.3}");
            if high_contrast {
                assert!(on_white >= 4.5);
            }
        }
    }

    #[test]
    fn optical_edges_invalidate_cache_and_preserve_the_center() {
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        let mut b = Bounds::new(1., 1.);
        b.h = 235.;
        let mut render = |material, high_contrast, optical_intensity| {
            let s = Style::test_default().with_appearance(&Appearance {
                material,
                high_contrast,
                optical_intensity,
                opacity: 24,
                border_opacity: 34,
                ..Default::default()
            });
            draw(&mut canvas, b, &s, 1., 1., &mut cache);
            canvas.clone()
        };
        let plain = render(Material::Liquid, false, 0);
        let optical = render(Material::Liquid, false, 100);
        let center = |p: &Pixmap| p.pixel(WIDTH / 2, TOP as u32 + 75).unwrap();
        assert_eq!(center(&plain).alpha(), 61);
        assert_eq!(center(&optical), center(&plain));
        assert_eq!(center(&render(Material::Liquid, false, 50)), center(&plain));
        let rim = |p: &Pixmap| p.pixel(b.x as u32 + 40, TOP as u32).unwrap().alpha();
        assert!(rim(&optical) > rim(&plain));
        assert_eq!(plain.data(), render(Material::Liquid, false, 0).data());
        for (material, hc) in [
            (Material::Liquid, true),
            (Material::Smoke, false),
            (Material::Solid, false),
        ] {
            assert_eq!(
                render(material, hc, 0).data(),
                render(material, hc, 100).data()
            );
        }
    }

    #[test]
    fn cached_shell_keeps_configured_opacity_during_approvals() {
        let mut style = Style::load();
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        let mut bounds = Bounds::new(1., 1.);
        for (opacity, approval_h, expected) in [(100, 0., 255), (50, 0., 127), (50, 42., 127)] {
            style.opacity = opacity;
            bounds.approval_h = approval_h;
            draw(&mut canvas, bounds, &style, 1., 1., &mut cache);
            let c = canvas.pixel(WIDTH / 2, TOP as u32 + 32).unwrap();
            assert_eq!(c.alpha(), expected);
            assert!(c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha());
        }
    }

    #[test]
    fn shadow_and_corner_radius_control_shell_shape_and_cache() {
        let bounds = Bounds::new(1., 1.);
        let mut style = Style::load();
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;

        style.shadow = 1.;
        draw(&mut canvas, bounds, &style, 1., 1., &mut cache);
        let below = TOP as u32 + bounds.h as u32 + 4;
        assert!(canvas.pixel(WIDTH / 2, below).unwrap().alpha() > 0);
        let full_shadow_key = cache.as_ref().unwrap().key;

        style.shadow = 0.;
        draw(&mut canvas, bounds, &style, 1., 1., &mut cache);
        assert_eq!(canvas.pixel(WIDTH / 2, below).unwrap().alpha(), 0);
        let no_shadow_key = cache.as_ref().unwrap().key;
        assert_ne!(full_shadow_key, no_shadow_key);
        assert_eq!(no_shadow_key.shadow, 0);

        let corner_x = bounds.x as u32 + 6;
        let corner_y = TOP as u32 + 6;
        style.corner_radius = 16.;
        draw(&mut canvas, bounds, &style, 1., 1., &mut cache);
        let sharp_key = cache.as_ref().unwrap().key;
        assert!(canvas.pixel(corner_x, corner_y).unwrap().alpha() > 0);

        style.corner_radius = 32.;
        draw(&mut canvas, bounds, &style, 1., 1., &mut cache);
        let round_key = cache.as_ref().unwrap().key;
        assert_eq!(canvas.pixel(corner_x, corner_y).unwrap().alpha(), 0);
        assert_ne!(sharp_key, round_key);
        assert_eq!(sharp_key.corner_radius, 160);
        assert_eq!(round_key.corner_radius, 320);
    }

    #[test]
    fn clear_material_is_neutral_without_blue_cast() {
        let style = Style::load().with_appearance(&crate::config::Appearance {
            material: Material::Clear,
            opacity: 45,
            ..Default::default()
        });
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        draw(&mut canvas, Bounds::new(1., 1.), &style, 1., 1., &mut cache);
        let c = canvas
            .pixel(WIDTH / 2, TOP as u32 + 120)
            .unwrap()
            .demultiply();
        assert!(
            c.blue().abs_diff(c.red()) <= 10,
            "blue cast in clear fill: {c:?}"
        );
        assert!(
            c.green().abs_diff(c.red()) <= 6,
            "color cast in clear fill: {c:?}"
        );
    }

    #[test]
    fn solid_material_is_opaque_and_border_opacity_controls_rim() {
        let bounds = Bounds::new(1., 1.);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;

        let mut solid = Style::load().with_appearance(&crate::config::Appearance {
            material: Material::Solid,
            opacity: 30,
            border_opacity: 100,
            ..Default::default()
        });
        assert_eq!(solid.opacity, 100);
        // Force low opacity to confirm shell::draw also enforces opacity for Material::Solid.
        solid.opacity = 30;
        draw(&mut canvas, bounds, &solid, 1., 1., &mut cache);
        let center = canvas.pixel(WIDTH / 2, TOP as u32 + 32).unwrap();
        assert_eq!(center.alpha(), 255);
        assert_eq!([center.red(), center.green(), center.blue()], solid.surface);
        let top_edge_with = canvas.pixel(WIDTH / 2, TOP as u32).unwrap();
        assert_ne!(
            [
                top_edge_with.red(),
                top_edge_with.green(),
                top_edge_with.blue()
            ],
            solid.surface
        );
        let with_key = cache.as_ref().unwrap().key;

        solid.border_opacity = 0.;
        draw(&mut canvas, bounds, &solid, 1., 1., &mut cache);
        let top_edge_none = canvas.pixel(WIDTH / 2, TOP as u32).unwrap();
        assert_eq!(
            [
                top_edge_none.red(),
                top_edge_none.green(),
                top_edge_none.blue()
            ],
            solid.surface
        );
        let none_key = cache.as_ref().unwrap().key;
        assert_ne!(with_key, none_key);
        assert_eq!(none_key.border_opacity, 0);
    }

    #[test]
    fn border_width_updates_outer_rim_for_non_liquid_and_high_contrast() {
        let bounds = Bounds::new(1., 1.);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;

        for (material, high_contrast) in [
            (Material::Frost, false),
            (Material::Solid, false),
            (Material::Liquid, true),
        ] {
            let mut render = |border_width| {
                let s = Style::test_default().with_appearance(&Appearance {
                    material,
                    high_contrast,
                    border_opacity: 100,
                    border_width,
                    ..Default::default()
                });
                draw(&mut canvas, bounds, &s, 1., 1., &mut cache);
                canvas.pixel(WIDTH / 2, TOP as u32 + 1).unwrap()
            };
            let thin = render(crate::config::MIN_BORDER_WIDTH);
            let thick = render(crate::config::MAX_BORDER_WIDTH);
            assert_ne!(
                thin, thick,
                "expected border_width to change outer rim for {material:?} hc={high_contrast}"
            );
        }
    }
}
