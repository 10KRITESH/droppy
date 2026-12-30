# Phase 3 — Concept Comparison & Self-Critique

**30 December 2026** · Visual evidence: [Side-by-side A vs B vs C](concepts/recommended/side-by-side-a-b-c.png)

## 1. Comparative Matrix (1–5 scale, 5 = strongest)

| Criterion | Dir. A: Precision Minimalism | Dir. B: Refined Adaptive Glass | Dir. C: Keyboard-First Utility | Recommended: Adaptive Precision Glass |
|---|---:|---:|---:|---:|
| **Visual identity (uniquely Dropy)** | 3.5 | **5.0** | 3.0 | **5.0** |
| **Aesthetic polish & restraint** | **4.8** | 4.6 | 3.8 | **4.9** |
| **Everyday usability** | 4.4 | 4.5 | **4.7** | **4.8** |
| **Typography & readability** | **4.9** | 4.3 | 4.2 | **4.8** |
| **Information hierarchy** | **4.8** | 4.3 | 4.5 | **4.8** |
| **Compactness (no clutter)** | 4.5 | 4.4 | 3.9 | **4.6** |
| **Component consistency** | **4.8** | 4.5 | 4.4 | **4.8** |
| **Interaction & shortcut clarity** | 3.9 | 3.8 | **5.0** | **4.7** |
| **Accessibility / contrast over wallpaper** | **4.9** | 3.8 | **4.9** | **4.6** |
| **Theme & material adaptability** | 3.6 | **5.0** | 3.4 | **4.8** |
| **tiny-skia / GPUI feasibility** | **5.0** | 4.6 | **5.0** | **4.8** |
| **Expected CPU perf (no extra blur)** | **5.0** | 4.6 | **5.0** | **4.8** |
| **Long-term maintainability** | **4.8** | 4.4 | 4.2 | **4.7** |
| **Total (max 65)** | **58.9** | **57.8** | **56.0** | **62.1** |

*Note on glass perf:* Dropy's compositor (`Hyprland`) performs actual background blur at zero CPU cost inside `tiny-skia`; Dropy only paints premultiplied fills, a 1px specular rim, and opaque backing plates.

## 2. Critical Self-Critique

### Direction A — Precision Minimalism
- **What wins:** Effortless typography, unmistakable left-ruled hierarchy, calmest reading experience for long answers and tables, highest contrast at rest.
- **What fails:** Drops Dropy's signature translucent capsule identity — looks too close to a generic matte modal. Ignoring the user's `Clear`/`Smoke`/`Frost`/`Opal` glass preferences wastes Dropy's strongest visual differentiator on Wayland.

### Direction B — Refined Adaptive Glass
- **What wins:** Feels unmistakably native to Hyprland/Wayland, showcases Pip gracefully, concentric radii (`24/16/12/10`) feel cohesive and organic, honors every existing material setting.
- **What fails:** At low opacity (`Clear 40%`), thin `1px` white rims and muted body text still risk fading against bright wallpaper patches unless paired with stronger opaque backing plates. Also gives minimal shortcut discoverability for first-time keyboard users.

### Direction C — Keyboard-First Utility
- **What wins:** Fastest daily repeat workflow — inline keycaps (`Tab`, `^P`, `y/n/a`, `1–6`, `c`, `r`) make pickers and approvals zero-guesswork.
- **What fails:** **Visual noise & density fatigue.** Putting keycap badges on *every* header pill, button, prompt, and copy control plus a permanent `24px` footer bar fights the calm capsule aesthetic, steals vertical height from transcripts (especially at `420px` and when attachment + approval + 3-line draft are stacked!), and makes Dropy resemble a generic `rofi`/`dmenu` script rather than a crafted assistant.

## 3. Why a Hybrid Wins ("Adaptive Precision Glass")

Neither extreme alone beats the synthesis:
- **Keep Direction B's vessel:** Dropy's capsule form, Pip droplet mascot, adaptive Wayland glass, and concentric curvature (`22/14/10/8`).
- **Import Direction A's discipline:** Crisp editorial weight contrast, uppercase tracked `10px` picker section labels, tight `1px` hairlines, and **opaque backing plates** behind code blocks, approvals, selected picker rows, and low-opacity readability protection (preserving `Clear` while protecting real text contrast!).
- **Import Direction C's clarity *selectively*:** Show tiny monochrome keycaps **only where keyboard discovery actually pays off** — picker footer (`↑↓ Move · Tab Switch · ⏎ Apply`), approval buttons (`Deny [n]`, `Always [a]`, `Allow [y]`), and empty quick-prompt hints. Keep the main header, transcript, and resting composer completely quiet and badge-free!
