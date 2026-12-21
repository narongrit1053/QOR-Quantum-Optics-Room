//! Beam Camera: what a CCD camera would see where a probe meets a beam. The spot comes from the
//! traced Gaussian beam (1/e² radius `w(z)` from the segment's q parameter); the image is a small
//! false-colour RGBA frame drawn on the CPU.
//!
//! The tracer models a round beam on the optical axis, so `wx == wy` and the spot is centred;
//! `render` already takes separate x and y radii for when it models astigmatism.

use lab_core::glam::DVec3;
use lab_core::{BeamPin, Document, NodeId};
use lab_optics::{PROBE_TOL_MM, Trace};

/// Camera frame size in px (16:10, shown at 224 × 140 logical px).
pub const FRAME_W: u32 = 160;
pub const FRAME_H: u32 = 100;

/// The beam where a probe meets it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub source: NodeId,
    /// Optical path from the source, mm.
    pub distance: f64,
    /// 1/e² radii across the beam, mm.
    pub wx: f64,
    pub wy: f64,
    /// Peak intensity relative to the peak at the source's exit.
    pub peak: f64,
    /// Fraction of the source's power.
    pub power: f64,
    pub wavelength_nm: f64,
    /// How many passes of a beam go through this point (the spot is the first).
    pub passes: usize,
}

/// The spot at world point `at`, or `None` off the beams.
pub fn spot_at(doc: &Document, trace: &Trace, at: DVec3) -> Option<Spot> {
    let readings = trace.probe(at, PROBE_TOL_MM);
    let r = readings.first()?;
    // The source emits its waist: the first segment of its chain starts there.
    let w0 = trace.segments.iter().find(|s| s.source == r.source && s.path_start == 0.0).map_or(r.w, |s| s.w_start);
    Some(Spot {
        source: r.source,
        distance: r.distance,
        wx: r.w,
        wy: r.w,
        peak: if r.w > 0.0 { r.power * w0 * w0 / (r.w * r.w) } else { 0.0 },
        power: r.power,
        wavelength_nm: crate::profile::wavelength_nm(doc, trace, r.segment),
        passes: readings.len(),
    })
}

/// The name a new pin gets: "Pin n" with the lowest n not in use.
pub fn next_pin_name(pins: &[BeamPin]) -> String {
    (1..).map(|n| format!("Pin {n}")).find(|name| pins.iter().all(|p| p.name != *name)).unwrap_or_default()
}

/// More pins than this do not fit the Beam Camera panel.
pub const MAX_PINS: usize = 8;

/// The pins with a new one at `at` (named `name`, or the next "Pin n"). `Ok(None)`: a pin is
/// already there; `Err`: the list is full.
pub fn pin_added(pins: &[BeamPin], at: DVec3, name: Option<&str>) -> Result<Option<Vec<BeamPin>>, String> {
    if pins.len() >= MAX_PINS {
        return Err(format!("Up to {MAX_PINS} pins. Delete one to pin another."));
    }
    if pins.iter().any(|p| p.at.distance(at) < 1e-6) {
        return Ok(None);
    }
    let mut out = pins.to_vec();
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| next_pin_name(pins), str::to_owned);
    out.push(BeamPin { name, at });
    Ok(Some(out))
}

/// The pins without pin `i`; `None` when there is no pin `i`.
pub fn pin_removed(pins: &[BeamPin], i: usize) -> Option<Vec<BeamPin>> {
    let mut out = pins.to_vec();
    (i < out.len()).then(|| {
        out.remove(i);
        out
    })
}

/// The pins with pin `i` renamed. `Ok(None)`: the name is unchanged; `Err`: no pin `i` or an empty name.
pub fn pin_renamed(pins: &[BeamPin], i: usize, text: &str) -> Result<Option<Vec<BeamPin>>, String> {
    let name = text.trim();
    let mut out = pins.to_vec();
    let pin = out.get_mut(i).ok_or_else(|| format!("no pin {}", i + 1))?;
    if name.is_empty() {
        return Err("a pin needs a name".into());
    }
    if pin.name == name {
        return Ok(None);
    }
    pin.name = name.into();
    Ok(Some(out))
}

/// The 1-2-5 step at or above `x` (> 0).
fn nice_up(x: f64) -> f64 {
    let base = 10f64.powf(x.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * base).find(|v| *v >= x * (1.0 - 1e-9)).unwrap_or(10.0 * base)
}

/// The 1-2-5 step at or below `x` (> 0).
fn nice_down(x: f64) -> f64 {
    let base = 10f64.powf(x.log10().floor());
    [5.0, 2.0, 1.0].into_iter().map(|k| k * base).find(|v| *v <= x * (1.0 + 1e-9)).unwrap_or(base)
}

/// Width (mm) of a frame that shows a spot of 1/e² radius `w`: a 1-2-5 step of at least 6 w, so
/// the spot fills a third of it or more.
pub fn frame_width_mm(w: f64) -> f64 {
    if w > 0.0 && w.is_finite() { nice_up(6.0 * w) } else { 1.0 }
}

/// The scale bar for a frame `width` mm wide: a 1-2-5 length of at most a quarter of it.
pub fn scale_bar_mm(width: f64) -> f64 {
    nice_down(width / 4.0)
}

/// False colour for intensity `v` (0 to 1): black, violet, blue, cyan, green, yellow, red, white,
/// as beam profiler software shows it.
pub fn colormap(v: f64) -> [u8; 3] {
    const STOPS: [(f64, [f64; 3]); 8] = [
        (0.0, [0.0, 0.0, 0.0]),
        (0.12, [40.0, 0.0, 110.0]),
        (0.28, [0.0, 50.0, 255.0]),
        (0.45, [0.0, 210.0, 230.0]),
        (0.6, [40.0, 220.0, 40.0]),
        (0.76, [255.0, 230.0, 0.0]),
        (0.9, [255.0, 50.0, 0.0]),
        (1.0, [255.0, 255.0, 255.0]),
    ];
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let k = STOPS.iter().rposition(|(at, _)| *at <= v).unwrap_or(0).min(STOPS.len() - 2);
    let ((a, ca), (b, cb)) = (STOPS[k], STOPS[k + 1]);
    let t = (v - a) / (b - a);
    std::array::from_fn(|i| (ca[i] + (cb[i] - ca[i]) * t).round() as u8)
}

/// A `w_px` × `h_px` RGBA frame of a Gaussian spot with 1/e² radii `wx`, `wy` (mm) centred in a
/// field `width_mm` wide, scaled to its own peak (auto exposure).
pub fn render(wx: f64, wy: f64, width_mm: f64, w_px: u32, h_px: u32) -> Vec<u8> {
    let height_mm = width_mm * h_px as f64 / w_px as f64;
    let mut out = Vec::with_capacity((w_px * h_px * 4) as usize);
    for j in 0..h_px {
        let y = ((j as f64 + 0.5) / h_px as f64 - 0.5) * height_mm;
        for i in 0..w_px {
            let x = ((i as f64 + 0.5) / w_px as f64 - 0.5) * width_mm;
            let v = if wx > 0.0 && wy > 0.0 { (-2.0 * (x * x / (wx * wx) + y * y / (wy * wy))).exp() } else { 0.0 };
            let [r, g, b] = colormap(v);
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use lab_catalog::Catalog;

    use super::*;

    fn demo() -> (Document, Catalog) {
        (lab_core::sample::demo_document(), Catalog::load_builtin().0)
    }

    /// At a pin on the first segment, w equals the free-space Gaussian w(z) = w0·√(1 + (z/zR)²),
    /// zR = π·w0² / (λ·M²), from the source's own waist, wavelength and M².
    #[test]
    fn spot_at_a_pin_matches_the_gaussian_beam() {
        let (doc, catalog) = demo();
        let part = |p: &str| catalog.get(p).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        let (sources, _) = lab_optics::scene(&doc, &part);
        let s = &trace.segments[0];
        let src = sources.iter().find(|x| x.node == s.source).unwrap();
        for f in [0.1, 0.5, 0.9] {
            let pin = BeamPin { name: "Pin 1".into(), at: s.start.lerp(s.end, f) };
            let spot = spot_at(&doc, &trace, pin.at).unwrap();
            let z = s.start.distance(pin.at);
            let lambda_mm = src.wavelength_nm * 1e-6;
            let zr = std::f64::consts::PI * src.waist_mm.powi(2) / (lambda_mm * src.m2);
            let w = src.waist_mm * (1.0 + (z / zr).powi(2)).sqrt();
            assert!((spot.wx - w).abs() < 1e-9 * w.max(1.0), "z {z}: {} vs {w}", spot.wx);
            assert_eq!(spot.wx, spot.wy);
            assert!((spot.distance - z).abs() < 1e-9);
            assert!((spot.wavelength_nm - src.wavelength_nm).abs() < 1e-9);
            assert!((spot.peak - spot.power * (src.waist_mm / w).powi(2)).abs() < 1e-12);
            assert_eq!(spot.source, s.source);
        }
        // Off the beams there is no spot.
        assert!(spot_at(&doc, &trace, s.start + DVec3::new(0.0, 0.0, 500.0)).is_none());
    }

    #[test]
    fn frame_and_scale_bar_use_1_2_5_steps() {
        assert_eq!(frame_width_mm(0.5), 5.0);
        assert_eq!(frame_width_mm(0.34), 5.0);
        assert_eq!(frame_width_mm(0.3), 2.0);
        assert_eq!(frame_width_mm(1.0), 10.0);
        assert_eq!(scale_bar_mm(5.0), 1.0);
        assert_eq!(scale_bar_mm(2.0), 0.5);
        assert_eq!(scale_bar_mm(10.0), 2.0);
        assert_eq!(frame_width_mm(0.0), 1.0);
    }

    /// The centre is the peak (white); one radius out the intensity is 1/e² of it.
    #[test]
    fn render_draws_the_spot_at_its_1_over_e2_radius() {
        let (w, h) = (101, 51);
        // 0.1 mm per px, pixel 50 on the axis.
        let px = render(1.0, 1.0, 10.1, w, h);
        assert_eq!(px.len(), (w * h * 4) as usize);
        let at = |i: u32, j: u32| {
            let k = ((j * w + i) * 4) as usize;
            [px[k], px[k + 1], px[k + 2]]
        };
        assert_eq!(at(50, 25), [255, 255, 255]);
        // 10 px = 1 mm = w: e^-2 ≈ 0.135.
        assert_eq!(at(60, 25), colormap((-2.0f64).exp()));
        assert_eq!(at(0, 0), [0, 0, 0]);
        // A wide x radius stretches the spot sideways.
        let wide = render(2.0, 1.0, 10.1, w, h);
        let k = ((25 * w + 60) * 4) as usize;
        assert_eq!([wide[k], wide[k + 1], wide[k + 2]], colormap((-0.5f64).exp()));
    }

    #[test]
    fn colormap_runs_black_to_white() {
        assert_eq!(colormap(0.0), [0, 0, 0]);
        assert_eq!(colormap(1.0), [255, 255, 255]);
        assert_eq!(colormap(f64::NAN), [0, 0, 0]);
        assert_eq!(colormap(0.6), [40, 220, 40]);
    }

    #[test]
    fn new_pins_get_the_lowest_free_number() {
        let pin = |n: &str| BeamPin { name: n.into(), at: DVec3::ZERO };
        assert_eq!(next_pin_name(&[]), "Pin 1");
        assert_eq!(next_pin_name(&[pin("Pin 1"), pin("Pin 3")]), "Pin 2");
        assert_eq!(next_pin_name(&[pin("After L1")]), "Pin 1");
    }

    #[test]
    fn pin_list_edits() {
        let at = |x: f64| DVec3::new(x, 0.0, 0.0);
        let one = pin_added(&[], at(1.0), None).unwrap().unwrap();
        assert_eq!(one[0].name, "Pin 1");
        assert_eq!(pin_added(&one, at(1.0), None), Ok(None), "a pin is already there");
        let two = pin_added(&one, at(2.0), Some(" After L1 ")).unwrap().unwrap();
        assert_eq!(two[1].name, "After L1");
        let full: Vec<BeamPin> = (0..MAX_PINS).map(|i| BeamPin { name: format!("P{i}"), at: at(i as f64) }).collect();
        assert!(pin_added(&full, at(99.0), None).is_err());
        assert_eq!(pin_removed(&two, 0).unwrap(), two[1..].to_vec());
        assert!(pin_removed(&two, 2).is_none());
        assert_eq!(pin_renamed(&two, 0, "Pin 1"), Ok(None));
        assert_eq!(pin_renamed(&two, 0, "Waist").unwrap().unwrap()[0].name, "Waist");
        assert!(pin_renamed(&two, 0, "  ").is_err() && pin_renamed(&two, 5, "x").is_err());
    }
}
