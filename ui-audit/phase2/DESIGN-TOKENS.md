# Design tokens

[System index](DESIGN-SYSTEM.md) · [Renderer specimens](VISUAL-REFERENCE.md)

All overlay dimensions are logical pixels on the 608 × 402 drawing surface. Identifiers reference [render tokens](../../src/render/tokens.rs), [block metrics](../../src/render/blocks.rs), [Style and Bounds](../../src/ui.rs) or [GPUI theme](../../settings/src/theme.rs). Configuration values enter through the existing appearance schema.

## Typography

| Role | Overlay size / line or control | Weight and alignment | GPUI equivalent |
|---|---|---|---|
| Header | FONT_HEADER 15.5 / 60 | Bold, baseline center +5. Effort uses FONT_LABEL 14 on the same baseline. | Page title text_lg semibold, brand text_base semibold |
| Composer | FONT_COMPOSER 16 / 23 | Regular, first baseline center +6. Initial well 44. | Native single or multiline input |
| Heading / strong | FONT_BODY 15 / 21 | Bold on a fresh line for headings. Separate blocks and preserve list indents. | SectionHeader text_xs semibold, subordinate to page title |
| Prose / link | FONT_BODY 15 / 21 | Regular, true italic for emphasis. Link also has a 1 px underline. | Body at 1 rem, secondary controls text_sm |
| Menu option | FONT_MENU 14.5 / 36 | Regular, baseline row +22. Quick name 13.5 bold, preview 12.5 regular. | Button and option labels inherit native size |
| Code | FONT_CODE 13.5 / 19 | Mono. Baseline row +13. Inline code uses the prose baseline. | Native monospace for literal technical values where specified |
| Status | FONT_NOTICE 13 / header | Regular, center +4 for notices. Also used for the seconds counter. | Native status text and footer text_xs |
| Approval / supporting | FONT_SMALL 12.5 / 18 | Regular body, bold picker headings. Button baseline +16.5 in a 24 px target. | Form label and supporting description |
| Caption / safety | FONT_META and FONT_PILL 12 / 26 | Metadata regular, language mono. Header pills use center +4.2. | Caption text_xs, muted foreground |
| Badge | FONT_BADGE 11.5 / 18 | Regular, baseline +13 in quick rows | Native label or badge |

Overlay regular face order is Inter Variable, Noto Sans, Open Sans and system sans. Bold requests weight 600, then a real semibold or bold face. Italic uses an installed italic face. Mono prefers JetBrains Mono, then other installed monospace faces. Noto symbols, Noto Sans CJK and Noto Color Emoji depend on local availability. [Font](../../src/font.rs) resolves faces at setup and caches glyphs. GPUI keeps its native font family, line boxes and metrics at a 14 px root.

Use the same advance and em for fitting and rasterization. Place the baseline on a whole pixel and use quarter-pixel horizontal glyph positions. Use fitted_kind for a bounded single line and span_face for rich text. Preserve complete extended graphemes before an ellipsis. A tab advances four spaces. Keep real draft bytes and response copy data independent of the painted viewport.

## Geometry and optical corrections

| Token or rule | Value | Consumers |
|---|---|---|
| SPACE_XS / SM / MD / LG / XL | 2 / 4 / 8 / 12 / 16 | Optical gap, cell inset, card padding, panel inset, menu edge |
| MIN_TARGET | 24 | Smallest standalone action. The inline-link exception follows the text. |
| RADIUS_SM / MD / LG / BAR / PILL | 4 / 8 / 10 / 12 / 13 | Inline code, buttons and chips, menus and code, decision bar, safety pill |
| FIELD_RADIUS | 22 | Half of 44 px well height, retained for multiline |
| Outer shell | Configured 16–32, default 26 | Subtract 4 × expansion, cap at half height and keep the 10 px animation floor |
| RULE / FOCUS_STROKE | 1 / 1.5 | Separators and rims / keyboard outline. Approval focus is offset 2. |
| ICON_FINE / ICON_ACTION | 1.4 / 2 | Camera and clear / send. Keep round caps and joins. |
| Optical stroke exceptions | 1.2–1.35 safety details, 1.5 menu chevron, 1.6 close, 1.7 expand, 1.85 check, 1.9 restore | Compensate for different silhouettes. Center on the hit box, independent of ink bounds. |
| SCROLLBAR_W | 2 | Draft, transcript and both picker tracks |
| Block rhythm | 14 between turns, 10 between blocks, 2 before reply copy | Same decisions for fresh and cached history |
| GPUI | Radius 8, hairline 1, focus spread 1, root 14 | Standard row ≥3 rem with 1 rem horizontal inset/gap and 0.625 rem vertical padding. Use native sizing for switches, fields and buttons. |

The reference images show the size and containing row for each sample. A 44 px composer well has 23 px line spacing. The 24 px square in the spacing sample denotes the target minimum.

| Settled panel | 420 | 520 | 580 |
|---|---:|---:|---:|
| Left edge on 608 canvas | 94 | 44 | 14 |
| Composer lane / wrap budget | 298 / 296 | 398 / 396 | 458 / 456 |
| Prose / code / question maximum | 356 / 334 / 260 | 456 / 434 / 360 | 456 / 434 / 360 |
| Picker divider from panel left | 230 | 325 | 363 |
| Full grid columns at 100 minimum | 3 | 4 | 4 |
| Approval text budget with three buttons | 146 | 246 | 306 |

Clamp to the supported width, then round once. The expanded composer reserves 56 left and 66 right with 2 for the caret. Prose, code and question lanes subtract 64, 86 and 160 and cap at 456, 434 and 360. The extra width at 580 gives the controls room without stretching reading lines. The picker divider is the lesser of rounded 62.5% width and width minus 190. Settings uses its own 760 × 540 minimum and 1000 × 660 default.

## Semantic colors

| Role | tiny-skia | GPUI dark / light |
|---|---|---|
| Canvas / card | Material gradient / local opaque or translucent layer | background / group_box. Dark #141517 / #1a1c20. Light uses native surfaces. |
| Primary ink | ink from material and contrast solver | foreground and group_box_foreground, dark #edeff2 |
| Secondary | muted() from 72% ink mixed onto the base, corrected against glass | muted_foreground #999fab / #5c5c5c |
| Action / selection | blue from palette, optional #6ab3d6 fallback or explicit accent. selected_surface() mixes 16% accent into base. | primary and ring, dark #6ab3d6, light native. Desktop accent can override both. |
| Information / link | info() from corrected accent, checked against selected row | info #6ab3d6 / #1a6b94 |
| Success | success() seeds #7ee0ac / #0c442a | success #62b58b / #1f7a4d |
| Caution / permission | warning() seeds #ffc271 / #873700 | warning #dca95a / #98600b |
| Error | danger() seeds #ff8a80 / #b42a22 | danger #d96b6b / #b83838 |
| Disabled | Suppress active tint and press. Neutral safety ink 42%, disabled send ink 55%. Retain warning shapes. | Native disabled state with action unavailable |
| Focus | Ink outline on approval, info outline on reasoning | ring, strengthened by high contrast, plus outer pixel on custom choices |

### Shell, depth and glass

| Material | Base / gradient | Behavior |
|---|---|---|
| Desktop | Ryoku palette or #0a0c0f, up to 5.2% foreground at top | Unconfigured appearance, desktop motion and color present when available |
| Smoke | #0e1118 with the same top lift | Dark glass |
| Clear | #0e1014 with white contribution falling from 10% to 2% | Default configured opacity 65%, preserves the wallpaper |
| Solid | #14161a | Always opaque |
| Frost | #f9fcff to #deeafa | Light glass, dark ink |
| Opal | #caf8fc to #dbcff9 | Light tinted glass, dark ink |

Shell shadow falls 4 px below the surface with 14 px extent and maximum 0.39 alpha multiplied by the user's shadow setting. Rim intensity follows the border setting. The header divider uses 0.065 ink. Composer well uses 0.055 ink. Code background and header mix 9% and 12.5% ink into the base. The opaque decision bar uses 8.5%, attachment and table header 8%. Highlighted text uses 28% accent. Do not stack multiple selection washes on the same row. Settings uses native elevation for dialogs and flat bordered groups elsewhere.

Resolve semantic inks on appearance changes. Bound the material gradient against the opposing wallpaper extreme in premultiplied sRGB. Aim for 4.5:1 text and 3:1 meaningful non-text. Preserve transparency, and limit secondary-color compensation to the 75% reference below that opacity to keep status hues distinct. The primary solver still uses the requested opacity. High contrast forces opaque surfaces for configured appearances. Solid and high contrast are the dependable choices over unknown wallpaper. The [measured matrix](IMPLEMENTATION-REPORT.md) describes coverage and exceptions.

Use [interaction states](INTERACTION-STATES.md) for layered feedback and [motion](MOTION-SPECIFICATION.md) for timings. Never use arbitrary alpha on top of an already corrected small-text role.
