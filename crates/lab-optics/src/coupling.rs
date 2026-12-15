//! Beam chains, the Gaussian overlap with a fiber mode and the lens that would match best.

use std::f64::consts::PI;

use crate::{EPS, Port, PortKind, Trace};

/// Where the next segment of a chain starts, mm.
const JOIN_TOL: f64 = 1e-6;

/// Result of [`Trace::best_lens`].
#[derive(Clone, Debug, PartialEq)]
pub struct LensMatch {
    pub node: lab_core::NodeId,
    pub focal_mm: f64,
    /// Coupling (0 to 1) when the lens has that focal length.
    pub coupling: f64,
}

/// `1/q` as (Re, Im) for q = re + i·im.
fn inv(q: (f64, f64)) -> (f64, f64) {
    let n = q.0 * q.0 + q.1 * q.1;
    (q.0 / n, -q.1 / n)
}

/// Power overlap (0 to 1) of the beam with q = (re, im) mm at the face of a fiber collimator whose
/// mode has a flat wavefront and a 1/e² diameter `mfd_mm` there: `4·Im u1·Im u2 / |u1 - conj(u2)|²`
/// with u = 1/q. The beam's own `lm2` (λ·M²) is in `q`; `wavelength_nm` is the true wavelength.
pub fn fiber_overlap(q: (f64, f64), wavelength_nm: f64, mfd_mm: f64) -> f64 {
    if !(mfd_mm > 0.0 && mfd_mm.is_finite() && wavelength_nm > 0.0 && wavelength_nm.is_finite() && q.1 > 0.0 && q.0.is_finite() && q.1.is_finite()) {
        return 0.0;
    }
    let w0 = mfd_mm / 2.0;
    let c = wavelength_nm * 1e-6 / (PI * w0 * w0);
    let (re, im) = inv(q);
    let d = re * re + (im - c) * (im - c);
    if !(d > 0.0 && d.is_finite()) { 0.0 } else { (4.0 * im * -c / d).clamp(0.0, 1.0) }
}

impl Trace {
    fn len(&self, i: usize) -> f64 {
        self.segments[i].start.distance(self.segments[i].end)
    }

    /// Segment indices from the source to `i`: each one ends where the next starts, with the path continuing.
    pub fn chain_to(&self, i: usize) -> Vec<usize> {
        let mut chain = vec![i];
        let mut j = i;
        while let Some(k) = (0..j).rev().find(|&k| {
            let (a, b) = (&self.segments[k], &self.segments[j]);
            a.source == b.source
                && a.hit.is_some()
                && a.end.distance(b.start) < JOIN_TOL
                && (a.path_start + self.len(k) - b.path_start).abs() < JOIN_TOL
        }) {
            chain.push(k);
            j = k;
        }
        chain.reverse();
        chain
    }

    /// `i` and the segments after it, taking the stronger branch at every split.
    pub fn chain_from(&self, i: usize) -> Vec<usize> {
        let mut chain = vec![i];
        let mut j = i;
        while let Some(m) = (j + 1..self.segments.len())
            .filter(|&m| {
                let (a, b) = (&self.segments[j], &self.segments[m]);
                a.source == b.source
                    && a.hit.is_some()
                    && a.end.distance(b.start) < JOIN_TOL
                    && (a.path_start + self.len(j) - b.path_start).abs() < JOIN_TOL
            })
            .max_by(|&x, &y| self.segments[x].power.total_cmp(&self.segments[y].power))
        {
            chain.push(m);
            j = m;
        }
        chain
    }

    /// q at the end of segment `i`.
    fn q_end(&self, i: usize) -> (f64, f64) {
        (self.segments[i].q_start.0 + self.len(i), self.segments[i].q_start.1)
    }

    /// Coupling (0 to 1) of the beam ending segment `i` into a fiber mode of diameter `mfd_mm`.
    pub fn coupling(&self, i: usize, wavelength_nm: f64, mfd_mm: f64) -> f64 {
        fiber_overlap(self.q_end(i), wavelength_nm, mfd_mm)
    }

    /// The focal length of the nearest lens upstream of segment `i` (a fiber coupler hit) that would
    /// couple best, with the coupling it reaches; the lens stays where it is. `None` without a lens.
    pub fn best_lens(&self, i: usize, ports: &[Port], wavelength_nm: f64, mfd_mm: f64) -> Option<LensMatch> {
        let chain = self.chain_to(i);
        let k = *chain.iter().rev().skip(1).find(|&&k| {
            self.segments[k].hit.as_ref().is_some_and(|(n, p)| {
                ports.iter().any(|port| port.node == *n && port.port == *p && port.kind == PortKind::Lens)
            })
        })?;
        let node = self.segments[k].hit.as_ref()?.0;
        let (q, d) = (self.q_end(k), self.path_length(i) - self.path_length(k));
        let at = |f: f64| {
            let (re, im) = inv(q);
            let (ure, uim) = (re - 1.0 / f, im);
            let (qr, qi) = inv((ure, uim));
            fiber_overlap((qr + d, qi), wavelength_nm, mfd_mm)
        };
        // A coarse log scan, then a golden-section search inside the best cell (both +f and -f).
        let search = |sign: f64| -> Option<(f64, f64)> {
            let steps = 200;
            let (lo, hi) = (2.0_f64, 20000.0_f64);
            let grid = |n: usize| sign * lo * (hi / lo).powf(n as f64 / steps as f64);
            let best = (0..=steps).max_by(|&a, &b| at(grid(a)).total_cmp(&at(grid(b))))?;
            let (mut a, mut b) = (grid(best.saturating_sub(1)), grid((best + 1).min(steps)));
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            let g = (5f64.sqrt() - 1.0) / 2.0;
            for _ in 0..60 {
                let (c, e) = (b - g * (b - a), a + g * (b - a));
                if at(c) > at(e) { b = e } else { a = c }
            }
            let f = (a + b) / 2.0;
            (f.is_finite() && f.abs() > EPS).then(|| (f, at(f)))
        };
        let (f, coupling) = match (search(1.0), search(-1.0)) {
            (Some(p), Some(n)) => if p.1 >= n.1 { p } else { n },
            (Some(p), None) => p,
            (None, Some(n)) => n,
            (None, None) => return None,
        };
        Some(LensMatch { node, focal_mm: f, coupling })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matched_mode_couples_fully_and_mismatch_follows_the_width_ratio() {
        // 1 mm mode, beam waist of the same size at the face.
        let zr = PI * 0.5 * 0.5 / (780e-6);
        assert!((fiber_overlap((0.0, zr), 780.0, 1.0) - 1.0).abs() < 1e-12);
        // Twice as wide: 4 w1²w2² / (w1²+w2²)² = 4*0.25²*... with w = 0.5 and 1.0 -> 0.64.
        let zr2 = PI * 1.0 * 1.0 / 780e-6;
        assert!((fiber_overlap((0.0, zr2), 780.0, 1.0) - 0.64).abs() < 1e-9);
        // Same waist width but 2 zR past the waist: 1 / (1 + (z / 2 zR)^2) = 0.5; 3 zR -> 1 / 3.25 < 0.35.
        assert!((fiber_overlap((2.0 * zr, zr), 780.0, 1.0) - 0.5).abs() < 1e-12);
        assert!(fiber_overlap((3.0 * zr, zr), 780.0, 1.0) < 0.35);
        assert_eq!(fiber_overlap((0.0, zr), 780.0, 0.0), 0.0);
        assert_eq!(fiber_overlap((0.0, 0.0), 780.0, 1.0), 0.0);
        assert_eq!(fiber_overlap((f64::NAN, zr), 780.0, 1.0), 0.0);
    }

    fn port(node: u64, kind: PortKind, y: f64) -> Port {
        Port {
            node: lab_core::NodeId(node),
            port: "p".into(),
            kind,
            origin: glam::DVec3::new(0.0, y, 0.0),
            normal: glam::DVec3::Y,
            radius: 12.7,
            focal_length: (kind == PortKind::Lens).then_some(100.0),
            angle_deg: 0.0,
            ratio: 0.5,
            cutoff_nm: 650.0,
            reflect_above: false,
            link: None,
            frame_x: glam::DVec3::X,
        }
    }

    #[test]
    fn best_lens_beats_the_lens_in_place_and_chains_follow_the_beam() {
        let source = crate::Source {
            node: lab_core::NodeId(1),
            origin: glam::DVec3::ZERO,
            dir: glam::DVec3::Y,
            wavelength_nm: 780.0,
            waist_mm: 0.5,
            m2: 1.0,
            pol: crate::Polarization::default(),
            frame_x: glam::DVec3::X,
        };
        let ports = [port(2, PortKind::Lens, 100.0), port(3, PortKind::Stop, 400.0)];
        let t = crate::trace(&[source], &ports);
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.chain_to(1), [0, 1]);
        assert_eq!(t.chain_from(0), [0, 1]);
        let (mfd, now) = (1.0, t.coupling(1, 780.0, 1.0));
        let m = t.best_lens(1, &ports, 780.0, mfd).unwrap();
        assert_eq!(m.node, lab_core::NodeId(2));
        assert!(m.coupling >= now && m.coupling > 0.5, "{} vs {now}", m.coupling);
        assert!(m.focal_mm > 5.0 && m.focal_mm < 20000.0);
        // No lens upstream: nothing to suggest.
        assert!(t.best_lens(0, &ports, 780.0, mfd).is_none());
    }
}
