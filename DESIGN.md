---
name: LabSetup (Direction A — Workbench, refreshed)
description: Production design tokens and rules for the LabSetup v0.0.18 GitHub Pages site.
---

# Design System: LabSetup

## Palette (from `theme.slint` dark theme + accessible button & link contrast)
- Ground (`--bg`): `#0B0C0E`
- Top bar (`--panel`): `rgba(24, 25, 28, 0.90)`
- Studio radial (`hero-stage`, `shot-stage`): `radial-gradient(68% 72% at 50% 42%, #2A2D33 0%, #16181C 55%, #0B0C0E 100%)`
- Sheet / inline code (`--sheet`): `#232428`
- Chip (`--chip`): `#2C2D31`
- Borders (`--line` / `--line-strong`): `rgba(255, 255, 255, 0.07)` / `rgba(255, 255, 255, 0.12)`
- Text primary / secondary / muted (`--text` / `--text-2` / `--text-3`): `#F5F5F7` / `#A1A1A6` / `#8E8E93`
- Download button fill (`--btn` / `--btn-hover`): `#0062CC` / `#0052AD` with `#FFFFFF` text (~5.8:1 WCAG AA; used exclusively on Download buttons)
- Inline links & focus ring (`--link`): `#5EB0FF`
- Bullet markers (`--dot-blue`): `#0A84FF` (6 px circular dots in What's new)
- Semantic OK / preview warning (`--ok` / `--warn`): `#30D158` / `#FFD60A`

## Typography & Geometry
- **Font:** Self-hosted `Geist` (`fonts/geist-latin.woff2`), tabular numerals on specifications and package sizes, monospace (`"Cascadia Code", Consolas, monospace`) for CLI commands and filenames.
- **Container:** `min(1160px, 100% - 32px)` (`1240px` for `.hero-shot`).
- **Logo:** Exact unchanged `img/icon.svg` (`28x28`, the small atom-array icon) paired with live `LabSetup` text.
- **Radii & Elevation:** `10px` window frames and mobile drawer, `6px` controls and code blocks, `999px` pill Download buttons and preview badge; frame shadow `0 10px 28px rgba(0, 0, 0, 0.50)`.
- **Motion:** Single `260ms` hero rise-in (`cubic-bezier(0.16, 1, 0.3, 1)`), disabled under `@media (prefers-reduced-motion: reduce)`.
- **Engineering:** Zero JS (`<details>/<summary>` mobile drawer), strict `<meta http-equiv="Content-Security-Policy">` with no inline styles or executable scripts, `44px` minimum mobile tap targets.
