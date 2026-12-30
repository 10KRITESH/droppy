# Phase 3 — Implementation Roadmap (Phase 4 Preview)

**30 December 2026** · Do **not** begin until the user approves the recommended direction (**Adaptive Precision Glass**).

## 1. Dependency-Ordered Batches

| Batch | Goal | Files | Acceptance Criteria |
|---|---|---|---|
| **4.1 — Tokens & Shell Glass** | Update concentric radii (`22/14/10/8`), `52px` expanded header, `FONT_MICRO`, `KEYCAP_H/R`, and `1px` top specular rim | `src/render/tokens.rs`, `src/render/shell.rs`, `src/ui.rs` | Outer rim crisp over dark & light test wallpapers; `>=4.5:1` contrast preserved in `Smoke`/`Frost`/`Solid`/high-contrast; zero regression in `--bench` |
| **4.2 — Opaque Content Backing & Code Polish** | Upgrade code fill/header, active picker rows, and approval bar to solid/near-opaque backing plates; keep `Copy` clear of `lang` | `src/render/transcript.rs`, `src/render/widgets.rs`, `src/render/widgets/approval.rs` | `Clear 40%` keeps code, approvals, and active picker rows readable over bright wallpaper; zero composer bleed |
| **4.3 — Selective Keycaps & Header Polish** | Add quiet `10px` monospace keycaps to picker footers and approval actions (`Deny [n]`, `Always [a]`, `Allow [y]`); add uppercase tracked `MODEL` / `REASONING` headers | `src/render/widgets.rs`, `src/render/widgets/approval.rs` | No keycap clutter in resting compact capsule, header, or prose; `420px` width fits cleanly with zero truncation |
| **4.4 — Expand Handoff Micro-Fix** | Adjust camera button slide/handoff (`e = 0.55..0.88`) to eliminate the soft `t=100ms` orb proximity noted in Phase 1 | `src/render/draft.rs`, `src/render/mod.rs` | Frame sequence (`t=0, 60, 100, 160, 240, 360ms`) shows clean separation between Pip and camera icon |
| **4.5 — GPUI Settings Alignment** | Fix Appearance preview `ObjectFit::Contain`, improve dark segmented-control contrast (`#1e2025` vs `#2a2e36`), align `Providers` input widths, ensure `General` long path labels never crush | `settings/src/theme.rs`, `settings/src/appearance.rs`, `settings/src/pages.rs`, `settings/src/providers.rs` | Live `droppy-settings` captures at `1000×660` and `760×540` show unclipped preview, readable segments, and clean narrow forms |

## 2. Verification Plan for Phase 4

1. Reuse Phase 2's `design_reference` harness (53 PNGs) to compare before/after pixel output directly.
2. Run `cargo fmt --check`, strict `clippy -D warnings` on both manifests, all overlay + GPUI driver tests, and matched release `--bench` runs.
3. Update both `~/.local/bin/droppy` AND `/home/kriteshgoud/personal_apps/dropy/toggle` (plus `droppy-settings`) after verification so `Super+I` launches the finished build immediately.

## 3. Approval Checklist

Please confirm:
- [ ] Approve **Adaptive Precision Glass** (Recommended), OR pick Direction A / B / C (or a specific tweak).
- [ ] Confirm `22px` default shell radius & `14px` multiline composer well radius.
- [ ] Confirm selective keycaps only on picker footers & approval buttons (no permanent footer bar on main chat).
