# DESIGN.md: aleph-margin Instrument Interface Spec

This file locks the visual, structural, and editorial constraints for the `web/` WASM auditor, native Elodin Editor schematics, plots, docs, and demo film captures so nothing drifts into generic AI-generated UI slop.

## 1. Visual Materiality (Elodin Native `colors.rs` + Foundry Hybrid UI)

Every surface matches Elodin's native matte warm-graphite and ivory-bone hardware aesthetic:

- `--bg-void: #10100f` (canvas void)
- `--bg-stage: #161615` (oscilloscope / telemetry stage)
- `--bg-surface: #1b1b1a` (panel surface)
- `--bg-elevated: #21211f` (hover / active control)
- `--border-hairline: rgba(255, 251, 240, 0.08)` (strict `1px` rules, no fuzzy drop shadows)
- `--border-strong: rgba(255, 251, 240, 0.18)`
- `--ink-primary: #f7f4ec`
- `--ink-secondary: #9f9a90`
- `--ink-muted: #6e6a63`

Semantic aerospace signal colors (used only to encode physical states, never decoration):

- `--sig-nominal: #69b3bf` (turquoise: nominal trace / reference)
- `--sig-pass: #88de9f` (mint: verified pass / safe recovery)
- `--sig-warn: #ff6f1e` (pumpkin: timing overrun / stale backlog warning)
- `--sig-fault: #e94b14` (signal red: wall breach / actuator plant fault / alarm)

## 2. Typography & Geometry

- Primary sans: `-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", sans-serif`
- Telemetry mono: `"IBM Plex Mono", "SF Mono", ui-monospace, Menlo, monospace` with `font-variant-numeric: tabular-nums` on every live number so digits never shift width during scrubbing or live streaming.
- Tight industrial corner radii: `3px` controls, `5px` panels.
- Asymmetric instrument layout: compact `260px` left ledger/control rail + primary synchronized multi-channel waveform stage + crisp monospace diagnostic strip.
- Keyboard-first interaction: `Space` play/pause, `[` and `]` step frame, `1`/`2`/`3` switch views, visible `:focus-visible` ring (`1.5px solid #69b3bf`).

## 3. Hard Anti-Slop Bans

Never introduce any of the following:
- Purple, violet, or pink gradients, neon glow borders, or `backdrop-filter: blur(...)` glassmorphism.
- Centered marketing hero banners, symmetrical 3-card feature bento grids, or fake shimmer placeholders.
- Decorative emojis, sparkle icons, rocket icons, or icon badges next to every heading.
- Missing edge states: the `.bbl` drop-in view must explicitly handle empty state, invalid binary header errors, corrupted frames, and zero-flight logs cleanly.

## 4. Editorial & Copy Discipline

- Plain, direct first-person engineering voice (`I`, never `we` or `our`).
- Zero em-dashes (`—`) and zero parenthetical en-dash crutches.
- Zero AI marketing filler (`delve`, `tapestry`, `leverage`, `seamless`, `supercharge`, `unlock`, `testament`, `cutting-edge`, `revolutionize`, `game-changer`, `holistic`, `in today's`, or `"not just X, it's Y"` constructions).
- Every metric carries an explicit provenance tag (`sitl_lockstep_measured`, `real_blackbox_measured`, `elodin_db_replay_measured`, `cortex_m7_static_verified`, `aleph_aarch64_target_ready`).
