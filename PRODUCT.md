# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Quantum-optics labs: physicists, graduate students, researchers, and lab managers planning optical-table experiments before ordering parts or bolting hardware onto a table.

## Product Purpose

LabSetup (v0.0.18) is a free, MIT-licensed, offline Windows 10/11 64-bit desktop app (built with Rust, Slint, and Bevy on DirectX 12) for laying out quantum-optics setups in 3D and top view. Visitors come to judge whether LabSetup fits their bench planning workflow and to download the installer, portable ZIP, or sample scenes.

## Positioning

A dedicated native Windows optical-table planner that runs 100% offline with plain `.labsetup` files on disk, traces laser beams through placed optics, runs 6 physics preflight checks before ordering, and integrates with 13 local AI coding agents via `labsetup-cli`.

## Operating Context

- **System:** Windows 10 or 11 (64-bit), GPU with DirectX 12, runs offline.
- **Downloads:** MSI installer (`LabSetup-0.0.18.msi`, 57.0 MiB) and Portable ZIP (`LabSetup-v0.0.18-windows-x64.zip`, 68.2 MiB) on GitHub Releases (`narongrit1053/QOR-Quantum-Optics-Room`).
- **Files:** Plain `.labsetup` scenes on disk (`samples/`), user catalog JSONs (`docs/CATALOG-FORMAT.md`), `stock.json` inventory tracking, vector top-view SVG export (`img/top-view.svg`), DXF platform outlines, and quantum-mode JSON (`docs/MODES-FORMAT.md`, `examples/modes_to_qutip.py`).

## Capabilities and Constraints

- **v0.0.18 capabilities:** 3D / Top / Split views; Setup Preflight (`labsetup-cli validate --physics`) checking blocked beams, >70% aperture fill, overlapping parts, beams leaving table, back-reflections into a laser, and >1 mm beam-height shifts; Aim Mirror to 0.01 mm, Beam Profile chart, fiber coupling readout, lens focal length & beamsplitter ratio controls; Parts List drawer (`stock.json` + CSV export); `File > Compare with`; 13-agent `labsetup-cli` integration; top-view SVG export; searchable part library (`OR` via `,`, `AND` via `+`); DXF custom platform import with exclusion zones; QuTiP quantum modes JSON export.
- **License:** Free and open source under the MIT License (`https://github.com/narongrit1053/QOR-Quantum-Optics-Room`).
- **Early preview:** v0.0.18 is an early preview build (released 15 December 2026); state plainly to expect rough edges and changes between versions.
- **Generic parts rule:** Use generic optical part names across copy and omit Thorlabs part numbers and `parts-list.csv` links from the public website. On `img/parts-list.webp`, the 7 vendor/SKU tokens are softly blurred while generic descriptions and counts stay sharp.

## Brand Commitments

- **Name:** LabSetup.
- **Logo:** Exact unchanged `img/favicon.svg` (`app-icon.svg` from LabSetup) paired with live `LabSetup` text.
- **Typeface:** Self-hosted `Geist` (`fonts/geist-latin.woff2`, SIL OFL 1.1 in `fonts/OFL.txt`).
- **Attribution & Trademark:** "Built with Rust, Slint & Bevy" and "Thorlabs is a trademark of Thorlabs, Inc.; LabSetup is not affiliated with Thorlabs."

## Evidence on Hand

- Real v0.0.18 Windows dark-theme WebP captures in `img/`: `hero.webp`, `hero-narrow.webp`, `preflight.webp`, `beam-tools.webp`, `parts-list.webp`, `compare.webp`, `connect-agents.webp`, `top-view-render.webp`, and `library.webp`, plus `img/top-view.svg` and `img/og.jpg`.
- Four `.labsetup` sample scenes in `samples/`.
- No testimonials, user counts, publications, or institutional endorsements exist. Do not invent any.

## Product Principles

1. **Offline and local:** Projects and calculations stay on the user's machine.
2. **Real product proof:** Real v0.0.18 screenshots and real `.labsetup` samples lead every claim.
3. **Honest preview:** State early-preview status, MIT license, and Windows/DirectX 12 requirements plainly.
4. **Optical-bench vocabulary:** Speak clearly in beam height, hole grid, aperture fill, fiber coupling, and back-reflection.
