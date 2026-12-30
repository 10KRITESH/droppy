# Phase 3 — Recommended Direction: Adaptive Precision Glass

**30 December 2026** · Synthesizes **Direction B** (vessel & adaptive glass) + **Direction A** (editorial discipline & opaque backing) + **Direction C** (selective contextual keycaps).

## Visual Showcase

- [Hero — Compact, 420px Narrow, Dark Smoke & Light Frost](concepts/recommended/overview-hero.png)
- [Workflows — Model Picker, Quick Prompts, Attachment & Approval Review](concepts/recommended/workflows-approval.png)
- [States & Native GPUI Settings](concepts/recommended/states-settings.png)
- [Side-by-Side A vs B vs C Comparison](concepts/recommended/side-by-side-a-b-c.png)
- *Bonus AI visual mood explorations (generated earlier via Nano Banana):* [Hero mood](concepts/recommended/ai-mood-hero.jpg) · [Workflows mood](concepts/recommended/ai-mood-workflows.jpg)

![Adaptive Precision Glass Hero](concepts/recommended/overview-hero.png)

## 1. Visual Language & Key Decisions

| Layer | Decision | Rationale |
|---|---|---|
| **Outer shell** | `22px` default radius (configurable 16–32), `1px` top specular white rim (`16%` dark / `94%` light) fading to `8–12%` edge | Keeps Dropy's iconic capsule feel while eliminating the flat/muddy outer rim from Phase 2 |
| **Composer well** | `14px` radius (concentric inside `22px` with `8–12px` inset), subtle recessed fill (`rgba(10,12,17,0.45)` dark / `rgba(255,255,255,0.72)` light) | Clearly signals "type here" without harsh nested borders |
| **Content backing plates** | Opaque/near-opaque fills behind code (`#101319` / `#eaf0f7`), code header (`#181c24` / `#dde6f0`), selected picker rows, and amber-rimmed approval bar | Guarantees ≥4.5:1 text contrast in the highest-priority zones even when `Clear` glass is at low opacity |
| **Typography** | Inter Variable + JetBrains Mono (Phase 1 CJK + color emoji + true italic preserved); add `10px` uppercase tracked micro-labels **only** for picker column headers (`MODEL`, `REASONING`) | Crisp hierarchy without cluttering the conversation header |
| **Keyboard keycaps** | Selective only: subtle `10px` monospace keycaps inside **picker footers**, **approval actions** (`Deny [n]`, `Always [a]`, `Allow [y]`), and empty/hint slots | Instant keyboard discoverability with **zero** noise in compact capsule, resting header, or prose |
| **Safety & permissions** | Preserve distinct Shield (`Safe mode`), Lock (`sandbox`), and Bolt (`Auto-approve`) symbols + warm amber halo dot during approval; keep explicit consequence hints at `420px` | Unambiguous security state at a glance |
| **GPUI Settings** | Matte native desktop window (`#141517` dark / native light), **no glass blur**; fix Appearance preview framing to scale cleanly with zero clipping (`ObjectFit::Contain` instead of `Cover`), unify control widths and segmented contrast | Respects native desktop conventions while feeling unmistakably paired with the overlay |

## 2. Token Adjustments vs. Phase 2 Baseline

| Token | Phase 2 | Phase 3 Proposed | Impact |
|---|---:|---:|---|
| Default outer shell radius | `26 px` | **`22 px`** | Tighter concentric harmony with `14px` well and `10px` cards (still user-configurable 16–32) |
| `FIELD_RADIUS` | `22 px` | **`14 px`** (multiline) / `22 px` (compact capsule) | Stops the 3-line draft well from looking like a bloated pill |
| `RADIUS_MD` / `RADIUS_LG` | `8 / 10 px` | **`8 / 10 px`** (kept) | Preserves clean button/card pairing |
| Header height | `60 px` | **`52 px`** (expanded) / `58 px` (compact) | Recovers `8px` of vertical breathing room for transcript at `420–520px` |
| Code header tint | `0.125` ink mix | **Opaque `#181c24` / `#dde6f0`** | Eliminates wallpaper bleed under sticky `Copy` + language tag |
| Specular top rim | None | **`1 px` linear top edge (`0.16` dark / `0.92` light)** | Quiet optical glass depth without extra shadows or blur |
| `FONT_MICRO` (new) | — | **`10 px` mono uppercase, `+0.08em`** | Picker column headers (`MODEL`, `REASONING`) only |
| `KEYCAP_H` / `KEYCAP_R` (new) | — | **`15 px` h / `4 px` radius / `10 px` mono** | Contextual shortcut badges on pickers & approval actions |

## 3. Preserve vs. Redesign

- **Preserve unchanged:** Phase 1 `font.rs` (CJK/emoji/italic/combining marks), word-aware grapheme-safe `draft.rs`, pixel clipping, `DocBlock::Table` columnar/stacked strategy, Pip mascot (`assets/droppy.svg` / `droppy-44.png`), `tiny-skia` + `GPUI` engines, all 5 material names & config schema, all security/sandbox/approval logic, and `50ms` streaming throttle.
- **Redesign in Phase 4:** Outer shell specular top rim, concentric `22/14/10/8` radii, compact `52px` expanded header, matte opaque content backing plates for code/approval/active picker rows, selective keycap badges on pickers & approval buttons, `Appearance` preview framing (`Contain`), and GPUI dark segmented-control contrast (`#1e2025` vs `#2a2e36` instead of `#202227`).
