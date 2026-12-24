# Symbol colour palette (v3, vibrant)

Body fills of the 2D symbols. Each family has one token: a hex fill plus a `fill-opacity`, written
straight into the symbol SVGs (`fill="#hex" fill-opacity="a"`). The same file is used on the white
export page and the dark editor, so the opacity is what makes one hex work on both.
Machine-readable copy: `palette.json`.

## What does not change
- **Lines**: `currentColor`, set by the app (`svg.rs` `palette()`: light `#333333`, dark `#e6e6e6`, B&W `#000000`).
  Line vs page: **7.86:1** light, **9.87:1** dark (AA).
- **Beams**: `wavelength_color()` and the dark lift, untouched.
- **B&W export**: `whiten_fills()` turns every hex fill white; outlines and labels are unchanged.
- **Mechanics** keep the neutral grey `#AAB4C3` (only its opacity drops so dark-theme labels pass AA).

## Tokens
Contrast columns: light / dark. "Line" = symbol outline (85 % ink) over the composited fill, target 3:1
(WCAG 1.4.11 non-text). "Label" = outlined words (95 % ink) over the fill, target 4.5:1 where a family carries
a label (glass, mod, pol, det, laser, metal).

| Token | Old | New | Line on fill | Label on fill | Used by |
|---|---|---|---|---|---|
| `tint-metal` | #AAB4C3 @0.6 | **#AAB4C3 @0.45** | 6.26 / 4.06 | 8.17 / 4.62 | mechanics and housings: block, aperture-free bodies, laser/detector/coupler housings, AOM/EOM end caps, crystal oven, cavity spacer |
| `tint-mirror` | #AAB4C3 @0.6 | **#7394BB @0.6** | 4.88 / 3.96 | 6.05 / 4.5 | mirror, mirror-concave, mirrors of cavity / cavity-open / cavity-open-pzt |
| `tint-glass` | #4FA3E8 @0.49 | **#1490F2 @0.55** | 4.84 / 4.48 | 5.96 / 5.16 | lenses (6), cube-bs, cube-pbs, plate-split, prism, grating, box-cell, coupler window |
| `tint-fiber` | #4FA3E8 @0.49 | **#2764F4 @0.65** | 3.67 / 5.0 | 4.3 / 5.82 | coupler fibre boot + fibre line (stroke) |
| `tint-laser` | #E5484D @0.52 | **#F5142E @0.5** | 4.22 / 5.77 | 5.04 / 6.89 | laser |
| `tint-laser-mode` | #E5484D @0.3 | **#F5142E @0.3** | 5.45 / 7.66 | 6.89 / 9.22 | beam mode inside cavity-open, cavity-open-pzt |
| `tint-wave` | #F5B942 @0.6 | **#F2A003 @0.6** | 5.6 / 3.09 | 7.11 / 3.46 | plate-wave |
| `tint-pol` | #7E8CA8 @0.6 | **#FA5005 @0.6** | 4.43 / 4.23 | 5.34 / 4.9 | plate-pol, box-iso |
| `tint-dich` | #2DD4A8 @0.57 | **#05B590 @0.65** | 4.9 / 3.23 | 6.03 / 3.65 | plate-dichroic |
| `tint-filter` | #9ACD4A @0.57 | **#79BC1F @0.55** | 5.63 / 3.58 | 7.16 / 4.04 | plate-filter |
| `tint-mod` | #7C83FF @0.52 | **#7F65F9 @0.65** | 4.08 / 4.39 | 4.87 / 5.04 | box-aom, box-eom |
| `tint-det` | #3DBE8B @0.57 | **#15BD65 @0.5** | 5.58 / 4.1 | 7.08 / 4.69 | detector-pd, detector-cam, detector-spcm |
| `tint-crystal` | #C084FC @0.55 | **#F442E9 @0.55** | 4.79 / 4.34 | 5.87 / 5.03 | box-crystal (crystal bar) |
| `tint-pzt` | #E3A21A @0.6 | **#E3A21A @0.6** | 5.55 / 3.16 | 7.03 / 3.54 | PZT on cavity-open-pzt (unchanged, user-picked turmeric) |

New tokens: `tint-mirror` (was metal) and `tint-fiber` (was glass), so reflective optics and fibre
stand apart from mechanics and lenses.

## 2D-only symbols
They add no colours. The 48 symbols reuse the tokens above:

| Token | 2D-only symbols |
|---|---|
| `tint-metal` | all electronics and generic symbols, instrument cases, housings, stages, vacuum chamber, cryostat, ion trap |
| `tint-mirror` | mirror-flip, mirror-piezo, mirror-d, galvo, faces of slm and dmd |
| `tint-glass` | lens-cylindrical, axicon, retroreflector, lenses of beam-expander, windows, south pole of magnet |
| `tint-fiber` | fibre-splitter, fibre lines, output of laser-fibre |
| `tint-laser`, `tint-laser-mode` | optical-amplifier, laser-fibre, spot of beam-profiler, atom-cloud, ions, north pole of magnet |
| `tint-wave` | lamp (warm light, not a laser) |
| `tint-pol` | faraday-rotator, coil-pair (copper) |
| `tint-mod` | slm, dmd |
| `tint-det` | power-meter, wavemeter, spectrometer, beam-profiler, instrument and computer screens |
| `tint-crystal` | crystal-poled, sample |
| `tint-pzt` | mirror-piezo |

## Checks
- All lines ≥ 3:1 on both themes (old palette failed: wave 2.70, filter 2.98 on dark).
- All labels ≥ 4.5:1 on both themes (old failed: metal 3.37, det 3.92 on dark).
- Deuteranopia (Machado 2009, full severity), CIE ΔE between composited fills: closest pair **8.6**
  (metal vs dich, dark). Old palette: **4.7** (glass vs crystal) and 5.3 (dich vs det). PZT excluded: it
  is the user's chosen turmeric and only sits on the cavity.
- Fibre line vs page: 4.98 light, 3.31 dark (old 2.71 light, failed).
- Saturation (Lab chroma of the composited fill) up 15 to 500 %, e.g. glass 22 → 34, pol 9 → 53, mod 34 → 53.

Previews: `previews/colors-before-after-light.png`, `-dark.png`, `-bw.png`.
