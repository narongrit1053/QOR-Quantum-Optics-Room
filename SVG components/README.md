# SVG components

Schematic symbols for LabSetup's **Export SVG** (top view). The drawings are original
artwork in a flat, optics-paper style. They are not copied from ComponentLibrary, Thorlabs
or any other vendor catalogue or CAD model.

The first 32 symbols are the 29 approved in Phase 1 (two-block iris, CCD camera, blue fibre
coupler, three-box isolator, simple top-view photodiode, 0.5 roundness) plus three stretching
cavity drawings: `cavity-open` (the default), `cavity` (spacer body) and `cavity-open-pzt`.

A further 48 **2D-only symbols** (see below) stand for things that have no 3D part, so a diagram
can be drawn without placing any 3D model.

## Export modes

| Mode | What you get |
| --- | --- |
| **Real outline** | The part's real footprint seen from above (hull of its geometry), one outline per part. Parts are drawn lowest first with an opaque fill, so a post or mount hidden under an optic shows no lines; only the top item of a stack is outlined, so a part whose centre (or whole footprint) lies under a higher part (its post, mount or plate) is not drawn. |
| **Symbols** | Each optical part is drawn with the symbol that matches it in `manifest.json`: origin on the part's optical port, turned to the beam direction, at its real size in mm. Parts with no symbol fall back to the outline. |

Beams, platforms, legend and scale bar are drawn in both modes.

**2D symbol per part.** The Item Properties panel of a part has a **2D symbol** list: `Auto`
(the matching described below), `None` (the part, its label and the mount it stands in are not
drawn; beams stay) or any symbol of this folder. The choice is saved with the part
in the project (`symbol_2d`, the symbol id or `none`), is one undo step, wins over `Auto` in the
export (GUI and CLI), and an id no symbol has is ignored.

Also in both modes (settings of the **Export SVG** dialog, saved in the project as `svg_export`;
they never change the 3D scene):

- **Theme**: light, dark, or black-and-white (white fills, black lines, beams told apart by
  dash pattern).
- **Crop**: fit the page to the optics (default) or keep the whole platform.
- **Arrows**: beam direction arrowheads, off by default.
- **Tags**: a short tag per optical part (`Laser`, `M1`, `L1`, `PBS1`, ...), placed
  automatically clear of parts, beams and other tags. A name that already is a short tag
  (`M1`) is kept. Dragging a tag in the preview moves it away from its automatic place.
- The preview can be zoomed (buttons or scroll wheel) and panned (drag empty paper).

The same options exist in the CLI: `labsetup-cli export-svg ... --symbols --theme dark|light|bw
[--no-crop] [--arrows]`.

## Files

- `symbols/<id>.svg`: one symbol per file.
- `manifest.json`: which LabSetup parts use which symbol, and each symbol's size.
- `Inter-OFL.txt`: licence of the Inter typeface the words inside symbols were outlined from.

The symbols are compiled into the app (`include_str!`), so export works with no files next to
the exe. Rebuild LabSetup after changing anything here.

## Symbol rules

- Units are millimetres, real size. A 1-inch optic is 25.4 across. Symbols are never
  stretched to the part's footprint.
- **Origin = the optical port** (where the beam enters or leaves); **+x = the beam
  direction**. `bbox` in the manifest is `[x0, y0, x1, y1]` in that frame.
- Lines use `currentColor` (the export sets one line weight per page, so do not set
  `stroke-width` on inner elements). Bodies use fixed `#rrggbb` fills with `fill-opacity`,
  one tint per family (tokens, hex and contrast in `PALETTE.md` / `palette.json`). The black-and-white
  theme whitens them.
- **No live text.** Words inside a symbol (for example `PBS`) are Inter Bold outlined to
  `<path>` (`class="solid label"`). No `<text>`, `href`, `<script>`, `<image>`, `<defs>` or
  `rgb()`.
- One root `<g id="<id>">` that wraps all the drawing; the id equals the file name.

## Manifest

`manifest.json` (version 2), one entry per symbol:

- `id`, `name`, `family`; names are unique, because the app looks symbols up by name
- `group`: palette heading, one of `Optics`, `Sources`, `Fibre`, `Detectors`, `Electronics`,
  `Experiment`, `Generic`
- `glass`: `true` on a see-through 2D-only symbol, where the beam stays visible through it.
  Closed symbols leave it out; their `class="body"` shapes hide the beam
- `kinds`: LabSetup part kinds it matches (`"lens"`, `"bs"`, ...)
- `generators`: parametric generator ids it matches (`"cube"`, `"iris"`, ...)
- `parts`: exact catalog part ids (`"generic:mirror-1in"`), checked first
- `beam_axis`: `"+y"` when the symbol's +x follows the port normal, `"-y"` for reflective
  parts whose symbol +x is the opposite (mirrors, dichroic plate, grating)
- `bbox`, `size`: extent in mm
- `length`, `stretch`: only for a symbol that stretches (the cavities): its drawn port-to-port
  length in mm (100) and the stretched axis

Matching order: exact part id, then kind and generator together, then kind, then generator.
The first symbol in the manifest wins a tie. A `mirror` whose `shape` is `concave` uses
`mirror-concave`.

## Adding a symbol

1. Draw `symbols/<id>.svg` following the rules above (copy a similar file).
2. Add an entry to `manifest.json`.
3. Run `cargo test -p lab-app`: the tests check that every entry has a valid file, that
   `bbox` and `size` agree, and that every symbol is reachable from some part.

### 2D-only symbols

Their `kinds`, `generators` and `parts` are empty, so a 3D part never gets one automatically.

- **Origin:** the entrance or exit face for parts where the beam starts or ends (sources,
  mirrors, SLM, DMD, detectors), the back face for the objective, the middle for parts the beam
  passes through, and the box centre for electronics.
- **Cables** join electronics at the middle of a side. `rf-splitter` also has two outputs on its
  right side at y = -6 and y = 6.
- **Fibre ends:** `fibre-splitter` at (-26, 0), (26, -9) and (26, 9); `fibre-coil` at (-28, 0) and
  (28, 0).
- **`retroreflector` and `delay-stage`:** the origin is the middle of the entrance face; the beam goes in
  and comes back at equal distances either side of it.
- **`mirror-d`:** the origin is 3 mm from the sharp edge, so a second beam can pass beside it.
- **`shutter`** is drawn open. **`chopper`** has its beam through the top slot.
- A beam dump is the existing `block` symbol.

### Cavity (stretching symbol)

A part is a cavity, not a mirror, when it has two or more optical ports and either its
category contains `cavit`, or all its ports are `mirror`, they are more than 20 mm apart (in
the table plane) and the category is not a mount or periscope. So `generic:cavity-62` is a
cavity, while a periscope such as `thorlabs:RS99` (category `mounts/periscopes`, two mirror
ports) is drawn as an ordinary part.

A cavity gets `cavity-open` by default (two mirrors with the beam mode between them). `cavity`
(spacer body) and `cavity-open-pzt` (adds a PZT) are picked from the **2D symbol** list. The
symbol starts at the first port (its origin), points from there to the farthest port, and is
stretched to that distance measured in the table plane, so both drawn mirrors land on the
part's real ports. Stretching rewrites numbers (body width, bore lines, far-mirror and label
offset) instead of scaling, so strokes and corners keep their size. The one exception is the
fill-only `cavity-mode` group (the beam mode), which is scaled along the beam.

### Lens variants

A lens part gets one of six drawings. The part's `lens_shape` meta wins; otherwise its name
is read ("Plano-Convex Lens", "Biconcave", "Meniscus", "Negative", ...); otherwise the sign of
its focal length decides (negative is concave).

| Symbol id | Drawing |
| --- | --- |
| `lens-convex` | biconvex (also the default) |
| `lens-concave` | biconcave |
| `lens-plano-convex` | flat on one side |
| `lens-plano-concave` | flat on one side |
| `lens-meniscus-convex` | positive meniscus |
| `lens-meniscus-concave` | negative meniscus |

## Licence

Symbols: MIT, with the LabSetup licence. Words in symbols are outlines of Inter (SIL Open
Font License 1.1, see `Inter-OFL.txt`).
