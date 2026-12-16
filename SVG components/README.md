# SVG components

Schematic symbols for LabSetup's **Export SVG** (top view). The drawings are original
artwork in the flat style of optics papers. They are not copied from ComponentLibrary,
vendor catalogues or any CAD model.

## Export modes

| Mode | What you get |
| --- | --- |
| **Real outline** | The part's real footprint seen from above (hull of its geometry). This is the original export and is unchanged. |
| **Symbols** | Each part is drawn with the symbol that matches it in `manifest.json`, placed at the part's top-view position and rotation and scaled to its size. Parts with no symbol (posts, mounts, bases) fall back to the outline. |

Beams, platforms, labels, legend and scale bar are drawn in both modes.

The **Export SVG** dialog shows a preview where you can pick a part and move, rotate,
scale or hide its 2D drawing, and drag its label. Those adjustments, and the mode, hole
grid, labels and margin, are saved in the project (`svg_export`) and only affect the
exported SVG, never the 3D scene.

## Files

- `symbols/<id>.svg`: one symbol per file.
- `manifest.json`: which LabSetup parts use which symbol.
- `preview.html`: contact sheet of all symbols. Rebuild with `python make_preview.py`.

The symbols are compiled into the app (`include_str!`), so export works with no files
next to the exe. Rebuild LabSetup after changing anything here.

## Symbol rules

- `viewBox` centred on the optical axis: `-w/2 -h/2 w h`. 1 unit = 1 mm at nominal size
  (a 1-inch optic is 25.4 across).
- The beam enters from the left, travelling along +x (y=0).
- Colour with `currentColor` (`stroke="currentColor"`, `fill="currentColor"` plus
  `fill-opacity` for glass). Do not set `stroke-width` on inner elements: the export sets
  one line weight for the whole page.
- No text, no external references, no scripts, no `<defs>`.
- One root `<g id="<id>">` that wraps all the drawing; the id equals the file name.

## Adding a symbol

1. Draw `symbols/<id>.svg` following the rules above (copy a similar file).
2. Add an entry to `manifest.json`:
   - `id`, `name`
   - `kinds`: LabSetup part kinds it matches (for example `"lens"`, `"bs"`)
   - `generators`: parametric generator ids it matches (for example `"cube"`)
   - `parts`: exact catalog part ids (for example `"generic:lens-1in"`), checked first
   - `size`: nominal `[width along the beam, height across the beam]` in mm
   - `anchor`: always `[0, 0]` (the optical centre)
   - `beam_axis`: `"+y"` when the beam runs along the part's +Y axis, `"-y"` for
     reflective parts whose face looks along +Y (mirrors, gratings)
   - `ports`: `{name, dir}` with `dir` a unit vector in symbol space (informative)
3. Run `python make_preview.py` and open `preview.html`.
4. Run `cargo test -p lab-app` (the tests check that every manifest entry has a valid file).

Matching order: exact part id, then kind and generator together, then kind, then
generator. The first symbol in the manifest wins a tie.

## How the SVGs were made

VectorCraft was not available for this task, so the 33 symbols were written by hand
with a small throwaway script and checked visually in `preview.html`.

## Licence

MIT. Original artwork, free to use, change and redistribute with the LabSetup licence.
