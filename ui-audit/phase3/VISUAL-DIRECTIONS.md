# Phase 3 — Visual Directions

**30 December 2026** · Built on [Phase 1 Rendering Foundation](../PHASE-01-RENDERING-REPORT.md) and [Phase 2 Design System](../phase2/DESIGN-SYSTEM.md).  
*All images in `concepts/` are **concept mockups** rendered for visual exploration — not live tiny-skia/GPUI screenshots. Actual Phase 2 baseline screenshots remain untouched in [phase2/screenshots/](../phase2/screenshots/).*

## Domain Grounding & Defaults Rejected

| Element | Dropy's actual world |
|---|---|
| **Domain** | Wayland layer-shell capsule · instant hotkey interrupt (`Super+I`) · desktop developer overlay · Pip droplet mascot · sandbox/permission guardrails · quick prompts · zero-daemon lightweight binary |
| **Color world** | Smoked quartz · frosted morning glass · dusk indigo/plum wallpaper bleed · steel-blue focus accent (`#6ab3d6`) · warm amber permission signal (`#ffc271`) · deep charcoal slate (`#14161a`) |
| **Signature** | **The Pip Capsule** — a single droplet-anchored pill that unfolds downward without stealing the desktop, pairing an adaptive rim with unified safety semantics |
| **Defaults rejected** | 1. Full-screen chat sidebar clone → floating contextual capsule · 2. Rainbow glow / neon gradients → restrained single steel-blue accent + semantic amber/green/red · 3. Translucent text with no backing → explicit matte backing plates behind code, approvals, and active rows |

---

## Direction A — Precision Minimalism

**Philosophy:** Calm architectural instrument (Linear × Dieter Rams × GNOME HIG). Flat matte surfaces, zero glass blur, crisp 1px hairline structure, generous whitespace, and editorial left-ruled prompts instead of chat bubbles.

- **Shell & Radii:** `16px` outer shell, `8px` composer well, `6px` cards/buttons/code, `5px` safety badges.
- **Surfaces:** Solid-leaning dark `#14161a` / light `#f6f7f9`, recessed composer `#0f1115` / `#eceff3`, flat elevation (single crisp `1px` border + subtle drop shadow).
- **Typography:** Strong weight/opacity hierarchy + uppercase `10px` tracked micro-labels (`MODEL`, `REASONING`) above pickers and headers; `24px` Pip icon.
- **Signature move:** User prompts drop rounded bubbles for a crisp `2px` accent left rail — turning Dropy into a quiet technical notebook.
- **Concepts:**
  - [Overview (Compact, Composer, Dark & Light)](concepts/direction-a/overview-dark-light.png)
  - [Pickers & Approval](concepts/direction-a/pickers-approval.png)
  - [States & GPUI Settings](concepts/direction-a/states-settings.png)

---

## Direction B — Refined Adaptive Glass

**Philosophy:** Hardware-honest Wayland optical glass — evolves Dropy's current glass identity with concentric curvature, a subtle `1px` top inner specular rim, diffused shadow, and **opaque inner backing plates** behind code blocks, approvals, and selected picker rows so readability holds up over dusk and daylight wallpapers.

- **Shell & Radii:** `24px` outer shell, `16px` composer well, `12px` cards/code/menus, `10px` buttons, `99px` safety pills.
- **Surfaces:** Translucent gradient dark (`rgba(22,27,39,0.76→0.82)`) and Frost light (`rgba(249,252,255,0.88)→rgba(226,238,252,0.84)`) with `1px` top specular white rim; opaque recessed code (`0.92–0.96` alpha).
- **Typography:** Inter Variable `15/21`, bright glass ink (`#f2f5fa` dark / `#141d2b` light), dedicated `26px` code header band.
- **Signature move:** Single luminous floating vessel with whisper-quiet tonal wells and rounded `28px` Pip avatar anchoring the left spine.
- **Concepts:**
  - [Overview (Compact, Composer, Dark & Light)](concepts/direction-b/overview-dark-light.png)
  - [Pickers & Approval](concepts/direction-b/pickers-approval.png)
  - [States & GPUI Settings](concepts/direction-b/states-settings.png)

---

## Direction C — Keyboard-First Utility

**Philosophy:** High-speed Arch/Hyprland launcher (rofi × Raycast × Neovim command bar). Compact utilitarian proportions, opaque high-contrast slate/paper, numbered candidates, `3px` left accent selection bar, inline monospace keycaps on every control, and an explicit `24px` shortcut footer bar.

- **Shell & Radii:** `12px` outer shell, `6px` composer/buttons, `4px` keycaps/badges/rows.
- **Surfaces:** Opaque `#13161b` dark / `#f5f6f8` light, razor `1px` borders (`14–18%`), zero blur/glow.
- **Typography:** Tighter `13–13.5px` body / `19px` line pitch, `10px` JetBrains Mono keycaps (`Tab`, `^P`, `^A`, `^S`, `y/n/a`, `1–6`, `c`, `r`, `Esc`).
- **Signature move:** Persistent `24px` bottom command bar + inline keycap affordances turn every action into a single glanceable muscle-memory chord.
- **Concepts:**
  - [Overview (Compact, Composer, Dark & Light)](concepts/direction-c/overview-dark-light.png)
  - [Pickers & Approval](concepts/direction-c/pickers-approval.png)
  - [States & GPUI Settings](concepts/direction-c/states-settings.png)
  - [Bonus AI mood exploration (pickers)](concepts/direction-c/ai-mood-pickers.jpg)

---

## Side-by-Side Comparison

![Side-by-side comparison of Directions A, B, and C](concepts/recommended/side-by-side-a-b-c.png)

See [CONCEPT-COMPARISON.md](CONCEPT-COMPARISON.md) for the weighted evaluation and self-critique, and [RECOMMENDED-DIRECTION.md](RECOMMENDED-DIRECTION.md) for the synthesis (**Adaptive Precision Glass**).
