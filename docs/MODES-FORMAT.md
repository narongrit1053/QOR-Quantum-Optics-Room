# LabSetup Quantum Modes Format (`labsetup-modes` v1)

Exported by **File → Export Quantum Modes (JSON)…** or:

```sh
labsetup-cli export-modes <project> -o modes.json
```

The JSON describes the optical modes (each beam path split into H and V polarization modes), the optical elements in the order beams reach them, and—when the network is linear and lossless—the overall complex transfer matrix $U$.

## Top-level object

| Field | Type | Description |
|---|---|---|
| `format` | string | Always `"labsetup-modes"`. |
| `version` | integer | Always `1`. |
| `title` | string | Project title. |
| `conventions` | object | Axis, phase, and matrix layout conventions. |
| `paths` | array | Optical beam segments grouped by `(from, to, direction, wavelength)`. |
| `modes` | array | Two orthogonal polarization modes (`H`, `V`) per path. |
| `elements` | array | Sources and reached optics in beam-traversal order. |
| `inputs` | array\<string\> | Mode IDs leaving each laser/source. |
| `outputs` | array\<string\> | Mode IDs on terminal paths that no later beam continues from. |
| `linear` | boolean | `true` (all exported elements are linear optics). |
| `lossless` | boolean | `true` when `U` has orthonormal columns and all detectors have efficiency `1`. |
| `lossless_note` | string \| null | Explanation when `lossless` is `false` and `unitary` is `null`. |
| `unitary` | object \| null | Overall complex mode-transformation matrix $U$, or `null` if lossy. |

## `paths`

Each entry merges segments between the same element ports moving in the same direction at the same wavelength (so interfering arms share one path ID):

```json
{
  "id": "p0",
  "source": "Laser",
  "from": "Laser",
  "to": "BS1",
  "wavelength_nm": 780.0,
  "direction": [0.0, 1.0, 0.0],
  "start_mm": [0.0, 0.0, 100.0],
  "length_mm": 100.0,
  "path_length_before_mm": 0.0,
  "phase_rad": 5.1836,
  "modes": ["p0:H", "p0:V"]
}
```

- `phase_rad` is $(2\pi \cdot \text{length\_mm} \cdot 10^6 / \lambda_{\text{nm}}) \bmod 2\pi$ under the $\exp(-i\omega t)$ convention.

## `modes`

Every path `p<n>` produces two orthonormal polarization modes:

```json
{ "id": "p0:H", "path": "p0", "polarization": "H" }
{ "id": "p0:V", "path": "p0", "polarization": "V" }
```

- `H` is horizontal in the lab plane orthogonal to the beam `direction`.
- `V = direction × H`.

## `elements`

Listed starting with sources, followed by each encountered node in beam order:

```json
{
  "node": 2,
  "name": "BS1",
  "part": "generic:beamsplitter-1in",
  "kind": "beam_splitter",
  "params": { "reflectance": 0.5, "transmittance": 0.5 },
  "inputs": ["p0:H", "p0:V"],
  "outputs": ["p1:H", "p1:V", "p2:H", "p2:V"]
}
```

Supported `kind` values and their `params`:

| `kind` | Key `params` fields |
|---|---|
| `source` | `{}` |
| `mirror` | `{}` (reflection applies out-of-plane mirror inversion) |
| `lens` | `{ "focal_length_mm": ... }` |
| `beam_splitter` | `{ "reflectance": R, "transmittance": T }` (symmetric dielectric π/2 reflection phase $i$) |
| `polarizing_beam_splitter` | `{ "transmits": "...", "reflects": "..." }` |
| `half_wave_plate` | `{ "angle_deg": ..., "retardance_deg": 180.0 }` |
| `quarter_wave_plate` | `{ "angle_deg": ..., "retardance_deg": 90.0 }` |
| `polarizer` | `{ "angle_deg": ... }` |
| `isolator` | `{ "angle_deg": ... }` |
| `dichroic_mirror` | `{ "cutoff_nm": ..., "reflects": "above the cutoff" \| "below the cutoff" }` |
| `aom` | `{ "efficiency": ..., "deflection_deg": ... }` (the AOM's frequency shift is not part of the export: only the direction and the efficiency of the first order are) |
| `detector` | `{ "efficiency": ... }` (optional `detector_efficiency` parameter, 0 to 1, default 1) |

## `unitary`

Present when `lossless` is `true`:

```json
{
  "rows": ["p4:H", "p4:V", "p5:H", "p5:V"],
  "columns": ["p0:H", "p0:V"],
  "real": [[...]],
  "imag": [[...]],
  "square": false
}
```

- Element `(r, c)` equals `real[r][c] + i * imag[r][c]` and maps input mode `columns[c]` to output mode `rows[r]`: $\mathbf{a}_{\text{out}} = U \mathbf{a}_{\text{in}}$.
- Both `columns` and `rows` belong to orthonormal mode bases (`U†U = I`). When every source port pairs with a matched open input port (such as the two input arms of an interferometer), `square` is `true` and `U` is square unitary (`UU† = U†U = I`).
- Note: Like `validate --physics`, `export-modes` uses optical ports only and does not consider non-optical mesh blockers.
