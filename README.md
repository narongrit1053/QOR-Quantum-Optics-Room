<div align="center">

<h1>
<picture>
<source media="(prefers-color-scheme: dark)" srcset="docs/images/labsetup-logo-dark.svg">
<img src="docs/images/labsetup-logo-light.svg" width="420" alt="LabSetup">
</picture>
</h1>

**Design quantum-optics lab setups on your own PC: tables, mounts, lasers and beams, in 3D and as a clean 2D diagram.**

Made at the [**qSIM Laboratory**](https://qsim.science.cmu.ac.th/index.html) (Quantum Simulation Research Laboratory), Chiang Mai University.

[![Latest release](https://img.shields.io/github/v/release/narongrit1053/QOR-Quantum-Optics-Room?label=release&color=2ea44f)](https://github.com/narongrit1053/QOR-Quantum-Optics-Room/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/narongrit1053/QOR-Quantum-Optics-Room/total?color=blue)](https://github.com/narongrit1053/QOR-Quantum-Optics-Room/releases)
![Windows x64](https://img.shields.io/badge/Windows-x64-0078D6?logo=windows&logoColor=white)
![Works offline](https://img.shields.io/badge/works-offline-555)
![Rust](https://img.shields.io/badge/Rust-Slint%20%2B%20Bevy-B7410E?logo=rust&logoColor=white)

[**⬇ Download**](https://github.com/narongrit1053/QOR-Quantum-Optics-Room/releases/latest) ·
[**Website**](https://narongrit1053.github.io/QOR-Quantum-Optics-Room/) ·
[**What's new**](CHANGELOG.md) ·
[**qSIM lab**](https://qsim.science.cmu.ac.th/index.html) ·
[**Design notes**](docs/DESIGN.md)

<img src="docs/images/app-3d-1200.webp" width="900" alt="LabSetup's 3D Layout view of the built-in demo project: a laser, mirrors and lenses on an optical table, with the scene list on the left.">

</div>

## At a glance

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/step-place.webp" alt="Close-up of the 3D Layout: a demo optical table with a laser, mirrors, lenses and a beam splitter on mounts."><br>
<b>Build it in 3D.</b> Drop mounts, posts, optics and lasers onto the hole grid of a table or platform, and tie each part down with constraints.
</td>
<td width="50%" valign="top">
<img src="docs/images/step-trace.webp" alt="The demo beam path in 2D Diagram: laser, mirrors, lens, half-wave plate, polarizing beam splitter and two detectors joined by a red 780 nm beam."><br>
<b>Trace the beam.</b> See the path through every optic, measure waists and apertures, and get a warning when a beam is blocked.
</td>
</tr>
</table>

<p align="center">
<img src="docs/images/app-2d-1200.webp" width="900" alt="LabSetup's 2D Diagram of the demo setup with Symbols, Real outline, Colour and B&amp;W modes, a page title and a scale bar.">
<br><i>The 2D Diagram: schematic symbols or real outlines, ready to export as SVG for papers and theses.</i>
</p>

### Highlights

- 🧭 **3D layout and top view** of tables, platforms, room walls and zones.
- 🔦 **Beam tracing** with a Beam profile dock, Beam Camera pins and a Problems list. Beams stay as they were while you edit, dimmed and marked *Beams out of date*, until you click *Recalculate* (or *Recalc. path* for one laser).
- 🧩 **Thorlabs catalog** download and import, plus your own parts as JSON.
- 📐 **2D Diagram and SVG export** with schematic symbols, colour or black and white.
- 🤖 **AI agents** (Claude Code, Codex, Cursor and more) can read and edit the open project through MCP, recalculate the beams, choose 2D symbols, and ask you before any file action.
- 🔒 **Offline by design:** nothing network-capable is linked in; it goes online only when you ask it to download.

## Install

1. Open the [latest release](https://github.com/narongrit1053/QOR-Quantum-Optics-Room/releases/latest).
2. Download the **`.msi`** for a normal install (Start-menu shortcut, `.labsetup` files open in LabSetup), or the **`-windows-x64.zip`**, unzip it anywhere and run `labsetup.exe`.
3. Windows 10 or 11, 64-bit, with a DirectX 12 graphics card.

## For developers

Rust, with a [Slint](https://slint.dev) UI and a [Bevy](https://bevy.org) 3D viewport that share one GPU device. No web view, no networking code linked in, and no rendering while nothing changes. The app goes online only through Windows' `curl.exe`, when you download STEP files or thumbnails or press **Update catalog**.

The design, decisions and measurements are in [docs/DESIGN.md](docs/DESIGN.md).

## Status

Milestones M1-M3 (core, platforms, library and placement, views) are built; M4 vendor import is in progress (see [docs/DESIGN.md](docs/DESIGN.md) §11).
LabSetup ships no vendor catalog: bring your own as a JSON file, written by hand, with an AI assistant, or for Thorlabs with [scripts/catalog/fetch-thorlabs.py](scripts/catalog/fetch-thorlabs.py), in the format in [docs/CATALOG-FORMAT.md](docs/CATALOG-FORMAT.md).
The Catalog window's **Update catalog** button fetches the Thorlabs parts in the background (one request per 30 s, about 20 min); see [catalog/README.md](catalog/README.md).

## Build and run

Needs the Rust toolchain (MSVC) and Visual Studio 2022 Build Tools with the C++ workload. The first build downloads prebuilt Skia binaries and takes a long time (about an hour on a laptop); later builds take seconds.

```bash
cargo run -p lab-app
```

```bash
cargo test --workspace
```

The build copies `third_party/dxc/dxcompiler.dll` next to the executable. Ship it, with its `LICENSE.txt`, beside `labsetup.exe`: without it shaders compile with the slow FXC and the viewport stays empty for 10 s or more at startup (see [third_party/dxc](third_party/dxc/README.md)).

Check that nothing network-capable is linked into the app:

```bash
powershell -ExecutionPolicy Bypass -File scripts/check-offline.ps1
```

## Controls

| Input | Action |
|---|---|
| Left-drag | Orbit (pans in the top view) |
| Right/middle-drag, Shift+left-drag | Pan |
| Wheel | Zoom toward the cursor |
| View cube | Drag the view cube to orbit |
| Click | Select a part, platform or wall (Esc clears) |
| `T` / `P` | Top view / 3D view |
| `F` / `Shift+F` | Frame everything / frame the selection |
| `Delete` | Delete the selection (a platform takes the parts on it) |
| `Ctrl+Z` | Undo |
| `Ctrl+Shift+Z` / `Ctrl+Y` | Redo |
| `Ctrl+N` / `Ctrl+O` | New / Open… |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As… (Save as Folder… is in the project menu) |
| `Enter` / `Esc` in a field | Apply / revert the value; lengths accept `mm`, `cm`, `m`, `in`, `"`, `ft`, `'` |
| `Ctrl+Enter` in the paste sheet | Apply the pasted corners |

The project menu (click the project name) has New, Open…, Open Demo, Save, Save As… and Save as Folder…. The `+` next to SCENE adds a platform from a preset.

## Environment variables

| Variable | Effect |
|---|---|
| `LABSETUP_QUALITY=high\|balanced\|low` | Override the automatic rendering quality (default: High on discrete GPUs, Balanced on integrated ones) |
| `LABSETUP_TRACE=1` | Print frame-pacing timestamps to stderr |
| `RUST_LOG=lab_viewport=debug` | Log every rendered viewport frame with its resolution |
| `WGPU_POWER_PREF=low` | Use the integrated GPU (the default prefers a discrete one) |
| `LABSETUP_AUTOSAVE_DIR` | Autosave folder (default `%LOCALAPPDATA%\LabSetup\autosave`) |
| `LABSETUP_SETTINGS` | Settings file (default `%APPDATA%\LabSetup\settings.json`): display units, wall display, last folder |

## Command line

`labsetup-cli.exe` (built next to `labsetup.exe`) reads the same project files and part library without a window or GPU. It never edits a project file and has no PNG export; `live` and `mcp` drive the app that is open.

```
labsetup-cli --help | --version
labsetup-cli info     <project> [--json]   title, format version, counts (platforms, parts, constraints), load-report warnings
labsetup-cli list     <project> [--json]   one line per part: id, name, vendor/part number, parent, position mm, rotation deg (Z-Y-X)
labsetup-cli bom      <project> [-o out.csv]   same CSV the app's BOM export writes; stdout when no -o
labsetup-cli validate <project> [--physics]  load and report problems (`--physics` checks beams & placement); exit 0 ok, 1 problems, 2 usage/IO error
labsetup-cli export-svg <project> -o out.svg [--holes] [--no-labels] [--symbols] [--theme light|dark|bw] [--no-crop] [--arrows]  vector top-view SVG with beams, scale bar and legend (no GPU); --symbols draws parts as real-size schematic symbols with short tags; the page is cropped to the optics unless --no-crop
labsetup-cli export-modes <project> -o modes.json  optical modes, elements in beam order and unitary matrix as JSON
labsetup-cli diff     <old> <new> [--json]   parts added, removed, moved and changed, matched by node id
labsetup-cli catalog  [--search <text>]    built-in + user catalog parts (vendor, part number, name)
labsetup-cli live     <command> ...         drive the running app (see `labsetup-cli live --help`)
labsetup-cli mcp                            MCP server on stdin/stdout: the live commands as tools for AI agents
labsetup-cli agents   install|uninstall|status   register `labsetup-cli mcp` with the coding-agent CLIs on this PC
```

Errors go to stderr with a non-zero exit code. The installer puts the LabSetup folder on `PATH`.

### Connecting an AI agent

Turn on *Allow AI agents to control LabSetup* in Settings and click *Connect AI agents…* (or run `labsetup-cli agents install`). This adds a `labsetup` MCP server to the user config of each agent CLI it finds: Claude Code, the Claude desktop app, Codex CLI, Gemini CLI, Antigravity, Cursor, GitHub Copilot CLI, Windsurf, Devin CLI, VS Code, Trae, opencode and Hermes Agent. Only that entry is touched, and each file is backed up once to `<file>.labsetup-bak`. For other MCP-capable agents, `labsetup-cli agents install` prints a JSON snippet to paste into their config. Then any agent, opened in any folder, can see and edit the project open in LabSetup; each step is one undo entry. When it connects, every agent gets the same working rules (`INSTRUCTIONS` in `crates/lab-app/src/live/mcp.rs`): do only what you asked, use only catalog and library parts (importing a real part rather than building a look-alike), attach every part with constraints, recalculate the beams after edits before reading them, build setups as they are in a real experiment, ask before removing parts or downloading catalog parts, never undo your own edits, look ids up instead of guessing, and report what changed. File actions (new, open, save, save as, export SVG) only happen after you press *Allow* in LabSetup.

## Packaging

```powershell
powershell -ExecutionPolicy Bypass -File installer/build.ps1
```

Builds the release app (long on a cold target dir) and writes `target/package/LabSetup/` and `target/package/LabSetup-<version>-portable.zip` (exe, `dxcompiler.dll`, `library/`, `step2glb/`). Unzip anywhere and run `labsetup.exe`; it needs no network. The sidecar is taken from `tools/step2glb/build/Release` (override with `LABSETUP_STEP2GLB_DIR`). If WiX 4+ (`wix.exe`) is on `PATH` or named by `LABSETUP_WIX`, it also builds `LabSetup-<version>.msi` from `installer/labsetup.wxs` (per-machine, Start-menu shortcut, `.labsetup` association); otherwise it prints "MSI skipped: WiX not found". `LABSETUP_SKIP_BUILD=1` reuses an existing `target/release/labsetup.exe`.

Releasing: bump `version` in `Cargo.toml`, rename `## Unreleased` in `CHANGELOG.md` to the new version (the app shows that file as *What's new*), build, then attach the `.msi` to the GitHub release. The in-app update check (`crates/lab-app/src/update.rs`) only offers releases that have an `.msi` asset.

## Layout

| Crate | Purpose |
|---|---|
| `crates/lab-geom` | Pure geometry: polygons, fillets, triangulation, extrusion, mitred walls with openings. |
| `crates/lab-core` | Document model (schema 2), outlines, holes, room, validation, commands with undo/redo, presets, migration, demo setup. No GPU or UI dependencies. |
| `crates/lab-file` | `.labsetup` archives and folders, atomic saves, autosave and recovery, settings, the I/O worker thread. |
| `crates/lab-viewport` | Bevy viewport: on-demand rendering host, incremental scene sync, hole shader, room walls and fade, orbit camera, picking. |
| `crates/lab-ui` | Slint UI: design tokens, components, main window. |
| `crates/lab-app` | The executable: session and edit pipeline, view models, file dialogs and flows, wiring the document, UI and viewport together. |
| `scripts/dev` | Helpers for checking the running app (screenshots, posted input, idle measurement, the M1 end-to-end run). |
