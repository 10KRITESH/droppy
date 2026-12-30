# Task — Phase 3 of Dropy: Visual direction and redesign proposal

Act as the lead product designer and native UI engineer for Dropy. Work in `/home/kriteshgoud/personal_apps/dropy`. Produce a reviewable visual proposal for the tiny-skia overlay and GPUI settings app. The owner should be able to see how each direction handles the same real tasks, choose one, request a specific hybrid, or reject all three. Complete the design work through that decision point. Leave production implementation to Phase 4.

## 1. Establish the baseline

Phase 1 addressed rendering. Phase 2 centralized the design system and documented current behavior. The working tree may contain substantial uncommitted work. Check Git status first, preserve that work, and use the current working tree as the baseline. Record any relevant divergence from the reports.

Read these files under `ui-audit/` before proposing designs:

- `PHASE-01-RENDERING-REPORT.md` and relevant examples in `phase1_after/`.
- `phase2/DESIGN-SYSTEM.md`, `DESIGN-TOKENS.md`, `COMPONENT-SPECIFICATIONS.md`, `INTERACTION-STATES.md`, and `MOTION-SPECIFICATION.md` in the same Phase 2 directory.
- `phase2/IMPLEMENTATION-REPORT.md`, `phase2/VISUAL-REFERENCE.md`, and `phase2/REFERENCE.html`. Inspect the actual screenshots, especially narrow layouts, combined states, and settings. Reuse these as the “Current” column.

Inspect `src/render/tokens.rs`, `src/ui.rs`, `src/render/reference.rs`, `settings/src/theme.rs`, `settings/src/components.rs`, and specific layout or input code as needed. Verify what the controls actually do. Avoid repeating the engineering audit. Identify the five most consequential visual problems with screenshot evidence, the user impact, and the change each concept will test.

**No style has been approved.** Previous AI-generated dark and light examples are exploratory only. Do not inherit their oversized controls, glow, layout, model labels, or focus behavior as requirements. The earlier suggestion to combine glass and minimal typography is a hypothesis. Give every direction a fair chance.

## 2. Explore three genuinely different directions

Preserve the recognizable compact capsule, Pip mascot, native desktop character, quick keyboard access, adaptive appearance options, and lightweight feel. Make each concept identifiable in grayscale from its layout, hierarchy, spacing, and surface treatment alone.

- **A — Precision Minimalism.** Explore quiet matte surfaces, typography-led hierarchy, exact alignment, minimal dividers, and restrained accents. Show how the UI stays discoverable when chrome is reduced.
- **B — Refined Adaptive Glass.** Explore where translucency contributes depth and where content needs a stable backing. Keep edges subtle. Demonstrate readability over difficult wallpapers without relying on dramatic shadows or an ideal backdrop.
- **C — Keyboard-first Utility.** Explore compact grouping, clear focus order, contextual shortcut cues, and efficient model switching and review. Preserve comfortable pointer targets and avoid permanent shortcut clutter.

For each, explain the defining idea, what visibly changes from today, what stays familiar, the primary trade-off, and the scenario where it performs worst. Vary composition and interaction hierarchy, not just palette or opacity. Keep the same content, viewport, theme, and wallpaper across comparable frames. Do not give one direction a more flattering demo.

## 3. Build the visual comparison

Produce eight high-fidelity views per direction, 24 concept views total. Pair each row with the closest existing Phase 2 screenshot. Use actual fixture text, model names, icons, and Pip artwork wherever available. Identify any substitutions. Match the current logical dimensions and show the UI at 1:1 with an optional zoom. Show compact and expanded states as separate moments.

| View | What the owner must be able to judge |
|---|---|
| 1. Compact idle | Pip, placeholder, baseline alignment, silhouette, expand and dismiss affordances, shadow footprint |
| 2. Focused composer | Multiline draft, caret, attachment or capture, send/stop placement, growth and overflow |
| 3. Expanded conversation | User and assistant hierarchy, Markdown, inline code, a fenced block with Copy, link, table and scroll treatment |
| 4. Model and reasoning picker | Current model and effort, selected versus keyboard-focused row, long names, menu anchoring and background isolation |
| 5. Permission review | Pending state, readable command and scope, extra details, action separation, keyboard focus, attachment and draft coexistence |
| 6. Failure and recovery | Useful failure reason, expandable details, copy feedback, and accurate draft-restoration wording |
| 7. Light and translucent material | Repeat the same expanded content on a contrasting backdrop so text and surface separation can be judged |
| 8. GPUI Appearance settings | Navigation, sections, labels, descriptions, toggles, slider, accent and material controls, and clear relationship to the overlay |

Prefer a self-contained local HTML/CSS prototype or equivalent editable design source for precise geometry, real text, and repeatable comparisons. Use image generation selectively for exploration. Keep text-heavy and safety-critical layouts inspectable. Deliver the visuals themselves, not a gallery of prompts, empty frames, or written descriptions. Reuse shared fixtures and components across concepts. Do not change the production renderer to produce mockups.

Build `PREVIEW.html` with a clear Current / A / B / C switch, scenario navigation, side-by-side comparison, and a true-size view. Make it work offline with relative paths. Allow horizontal scrolling or switching when the screen is too narrow for multiple true-size panels. Clearly label current captures, simulated states, and proposed designs outside the app frames. Do not imply that prototype interactions execute real actions.

## 4. Stress-test the designs

In addition to the eight core views, use reusable prototype controls or supplemental frames for the following checks. Concentrate on differences that could change the recommendation.

- **Responsive layout.** Check the expanded overlay at 420, 520, and 580 logical pixels. At 420 show a long model name, safety label, multiline draft, attachment, and approval together. Document what wraps, scrolls, collapses, or stays pinned. Preserve access to every action. Exercise a wide table and a long code line. Respect the Phase 2 table fallback and streaming behavior.
- **Safety and focus.** Clearly distinguish waiting for approval from actively working. Keep the full available command reviewable. Distinguish expandable content from upstream truncation. Preserve actual permission scope and action semantics. Show keyboard focus separately from selection and primary emphasis. Never show an active composer caret while an approval action owns focus.
- **Interaction states.** Provide a compact state sheet for hover, press, focus, selected, disabled, loading, streaming, copied, success, and error. Include model discovery failure, quick prompts, attachment removal, private-window capture feedback, tool progress, and recovery where relevant. Use text or icon cues alongside color.
- **Materials and contrast.** Check dark, light, custom accent, and high contrast. Compare 40%, 65%, 75%, and opaque backgrounds over white, black, and a busy wallpaper using representative text samples. Investigate a stronger local content backing versus a low-opacity readability warning. Preserve user control. Target 4.5:1 for normal text and 3:1 for large text and essential controls. Report measured composited values separately from estimates, identify failures, and explain fallback behavior. Never claim real compositor blur was verified from a mockup.
- **Continuity.** Show a short static sequence from compact through focused to expanded. Track Pip, camera, text origin, header controls, and composer. Note reduced-motion behavior and any overlap risk. Leave animation tuning and scroll-edge motion to Phase 5.
- **Settings.** Check a narrow settings window, keyboard focus, a confirmation dialog, and dark/light compatibility. Carry semantic roles into native GPUI conventions without duplicating overlay geometry everywhere.

## 5. Recommend one direction and specify it

Evaluate all three against the same criteria: usability, readability, information density, accessibility, visual identity, consistency across apps, theme compatibility, and native implementation cost. Link each material judgment to a view or check. Explain the strongest reason to reject your own recommendation. If a hybrid wins, render the combined result in at least the compact, conversation, and approval views so the owner can judge it directly.

Write a **proposed** specification for the recommendation. Include:

- Shell silhouette, header hierarchy, surface layers, composer growth, message treatment, icons, buttons, menus, focus, and state semantics.
- Exact proposed typography, spacing, radii, border widths, hit areas, material roles, and responsive rules. Provide a current → proposed token table with rationale, renderer ownership, and affected components. Mark genuinely new tokens and optical exceptions.
- A mapping to existing tiny-skia and GPUI code. Flag effects that require compositor support or expensive redraws, and give practical fallbacks. Separate known implementation facts from cost estimates.
- A keep/change/defer list and an ordered Phase 4 plan with per-component acceptance checks, dependencies, regression fixtures, and Phase 5 motion notes. Preserve Phase 1 fixes and Phase 2 behavior. Propose centralized changes wherever the selected design would conflict with existing tokens.

## 6. Working method and verification

Use relevant skills selectively. Use subagents where beneficial for independent concept exploration, accessibility and contrast, native feasibility, or visual QA. Give each a shared brief and separate output ownership. The primary agent owns common fixtures, the comparison page, final recommendation, and consistency across deliverables. Avoid repeated scans and conflicting edits.

Open and visually inspect the complete preview and exported frames. Check missing assets, broken switches, mislabeled states, clipped text, overlap, focus conflicts, inconsistent scale, and unintended page overflow. Fix issues and recheck. Verify all local links and count the completed views. Record what was actually inspected, what was simulated, and what remains unverified. A design-only phase does not require rebuilding both applications or rerunning unrelated benchmarks.

## 7. Deliverables and stop condition

Keep new work under `ui-audit/phase3/`. Preserve any existing artifacts. Create:

- `PREVIEW.html` — the reviewable offline comparison, with editable local assets and prototype sources.
- `concepts/precision-minimalism/`, `concepts/refined-adaptive-glass/`, and `concepts/keyboard-first-utility/` — eight clearly named exported views each, plus relevant stress cases.
- `VISUAL-DIRECTION.md` — baseline findings, principles, three concepts, and recommendation.
- `CONCEPT-COMPARISON.md` — evidence-linked evaluation, limitations, and trade-offs.
- `REDESIGN-SPECIFICATION.md` — proposed component rules, token changes, native mapping, and exclusions.
- `PHASE-4-PLAN.md` — implementation order and acceptance criteria.
- `VERIFICATION.md` — coverage matrix, contrast results, reproduction steps, remaining risks, and any missing evidence.

Do not edit production source, live settings, installed binaries, safety policy, historical evidence, or dependency manifests. Do not commit, push, tag, or install anything. Do not start Phase 4 or mark a design approved without explicit owner approval.

Finish by showing the comparison and linking the preview first. Summarize the most important visible differences, your recommendation and its main drawback, and any incomplete checks. Ask the owner to choose A, B, C, a demonstrated hybrid, or a revision. Stop there.
