# Phase 3 — Component Design Specifications (Recommended Direction)

**30 December 2026** · Specification for **Adaptive Precision Glass** prior to Phase 4 implementation. Values are logical pixels unless marked `rem`.

## Overlay Components (`tiny-skia`)

| Component | Anatomy & Dimensions | Surface & Tokens | States & Overflow |
|---|---|---|---|
| **Compact capsule** | `374 × 58`, outer radius `29` (full pill), Pip `28×28` at `+14`, text lane starts `+53`, chevron + close on right (`26×26` visual, `34×34` hit) | Smoked/Frost glass + `1px` top specular white rim (`0.16` dark / `0.94` light) + soft elevation shadow | Single-line pixel-clipped horizontal scroll following caret; `\n` advances one space; pending approval shows amber halo dot instead of Pip |
| **Expanded panel shell** | `420–580` wide (default `520`), `22px` default radius (configurable 16–32), `12px` inset | Material gradient + top specular rim + hairline border (`0.13` dark / `0.12` light) | Header fixed; draft/attachment/review reserve height before transcript; pickers replace content + composer together |
| **Expanded header** | `52px` high (`-8px` vs Phase 2 to free transcript height); Pip `28`, model `15` semibold, effort `13.5` muted, safety controls, chevron/close | `1px` bottom divider (`0.08` dark / `0.09` light) | Priority: notice → approval → safety hint → hovered URL → model; `420px` uses short safety consequence hint; busy header blocks model switching |
| **Safety controls** | Lock `24×24` + `4px` gap + pill (`Safe mode` / `Auto-approve`, `24px` h, `99px` radius) | Neutral border at rest; warning amber tint (`#ffc271` / `#873700`) for elevated state | Shield = approvals active; open lock = sandbox off; bolt = auto-approve; disabled state preserves legibility without losing warning hue |
| **Composer well** | `14px` radius (concentric inside `22px` shell), `42–44px` initial height, `+23px` per row up to 3 rows, `12px` margin | Recessed fill (`rgba(10,12,17,0.45)` dark / `rgba(255,255,255,0.72)` light) + `1px` inner hairline | Word-aware grapheme-safe wrap; trailing spaces stay anchored; merged seamless `28%` selection fill; `2px` vertical scrollbar at `b.w - 60` when >3 lines |
| **Send / Stop / Retry** | `30px` visual circle (`38×38` hit), contracts to `28px` on press | Steel-blue accent fill (`#6ab3d6` / `#1d6fa3`) with AA-checked foreground; muted `8%` fill when blank | Blank dims send; waiting shows Stop square; failed empty draft shows Retry downward-arrow-bar |
| **Conversation & Markdown** | Transcript `left +23`, `right -22`, reading cap `456` (prose) / `434` (code) / `360` (question) | Accent-tinted prompt bubble (`12px` radius, `18%` dark / `12%` light); body `15/21`, true *italic*, bold headings | Phase 1 CJK/emoji/combining marks preserved; closing punctuation stays attached; `2px` vertical blockquote rail; hanging indent for nested & numbered lists |
| **Code block** | `10px` radius, `26px` opaque header band (`#181c24` / `#dde6f0`), `19px` mono rows | Opaque code fill (`#101319` / `#eaf0f7`) + `1px` border; `Copy` pill `18px` high (`Copied` swaps green check) | Delimiter-aware wrapping; sticky opaque header stays clear of scrolled code; optional mono language tag left-aligned |
| **Markdown table** | `10px` radius, `8%` header tint, `1px` rules | Columnar grid when `cols × 100 <= prose_w`; stacked key-value cards with record dividers for wider tables | Headers remain visible while streaming before row 1; long endpoints wrap cleanly inside their column lane |
| **Model & reasoning picker** | 2 columns split by `1px` divider, `34px` rows (`10px` radius), `10px` uppercase tracked headings (`MODEL`, `REASONING`) + `Refresh` | Solid/near-opaque rows on clean shell (no composer bleed) | Active value uses accent fill + check (`✓`); keyboard candidate uses `1.5px` focus outline; quiet contextual footer (`↑↓ Move · Tab Switch · ⏎ Apply`) |
| **Quick prompts picker** | Single column, bold title + muted 1-line preview + `Full`/`Region` badge (`4px` radius) | Same opaque row backing as model picker; `2px` scrollbar on overflow | Up to 6 visible; preserves full original prompt text on activation; quiet footer (`↑↓ Select · ⏎ Insert · Esc Close`) |
| **Attachment chip** | `26px` high in `42px` slot, `10px` radius, thumbnail `26×16` (`3px` radius), remove `×` (`24×26` hit) | `rgba(255,255,255,0.06)` fill + `1px` hairline | Private-window & failed chips omit thumbnail and fit explanation cleanly without clipping |
| **Approval bar & review** | Opaque amber-rimmed card (`10px` radius, `1px` `rgba(255,194,113,0.34)`), `Deny [n]`, `Always [a]`, `Allow [y]` | `rgba(255,194,113,0.07)` over solid panel backing; command preview in `rgba(0,0,0,0.22)` mono box | Keyboard focus hides draft caret; `Deny` outlined when focused; `<300px` inner width hides `Always` safely; expanded review pages cleanly |
| **Thinking / Streaming / Error** | Thinking: orb + dots + elapsed `s`; Streaming: live Markdown/fence + Stop; Error: danger summary + copy + `Details`/`Hide` + Retry | Error `#ff8a80` dark / `#b42a22` light; technical detail in `11px` mono | Meaningful in single static frame & reduced motion; >64 KiB steps back to word boundary |

## Native GPUI Settings (`droppy-settings`)

| Component | Layout & Tokens | Phase 4 Polish |
|---|---|---|
| **Window & sidebar** | `1000×660` default (`760×540` min), `13.5 rem` matte `#121316` sidebar, `1px` hairline divider | Keep native GPUI chrome, zero overlay glass blur |
| **Appearance preview stage** | Framed dusk wallpaper backdrop showing live overlay binary | Switch `ObjectFit::Cover` → **`ObjectFit::Contain`** so expanded `760×540` / `1000×660` previews never crop any side |
| **Material cards & choices** | 5 cards (`Frost`, `Clear`, `Smoke`, `Opal`, `Solid`) with selection dot + `1.5px` accent ring | Keep selected dot independent from keyboard `focus_visible` ring |
| **Segmented controls & forms** | Dark muted `#1e2025` vs selected `#2a2e36` (raises contrast well above Phase 2's flat `1.02:1`), consistent control widths | Align `Providers` input widths (`14rem`/`19rem`) and keep `form_row` labels from crushing on narrow windows |
| **Dirty footer & dialogs** | Sticky `40px` bar (`Unsaved changes · Undo · Redo · Discard · Apply`); native `AlertDialog` for dirty close | Keep destructive confirmation explicit, never tooltip-only |
