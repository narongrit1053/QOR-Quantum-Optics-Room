//! Beams drawn at their width in the 2D diagram: the outline of each beam, joined to the one it
//! continues. Page millimetres, y down.

use lab_core::glam::DVec2;

/// A beam from `a` to `b` with its half width at some points on the way.
#[derive(Clone, Debug)]
pub struct Strip {
    pub a: DVec2,
    pub b: DVec2,
    /// (fraction of the way, half width), from 0 to 1.
    pub half: Vec<(f64, f64)>,
    /// The strip this one goes on from.
    pub from: Option<usize>,
}

/// 1/e² radius of a Gaussian beam at `z` after the point where its q is `q` (Re, Im).
pub fn radius(q: (f64, f64), lm2: f64, z: f64) -> f64 {
    (lm2 * q.1 / std::f64::consts::PI).sqrt() * (1.0 + ((q.0 + z) / q.1).powi(2)).sqrt()
}

/// Samples of a Gaussian beam from `z0` to `z1`: (fraction, radius). Dense where the curve bends,
/// around the waist, which is always one of them when it lies in between.
pub fn gaussian(q: (f64, f64), lm2: f64, z0: f64, z1: f64) -> Vec<(f64, f64)> {
    let (len, tiny) = (z1 - z0, (z1 - z0) * 1e-6);
    // Three Rayleigh ranges and more away the curve is straight: sinh(3) = 10.
    let bend = (-12..=12).map(|k| q.1 * (f64::from(k) * 0.25).sinh() - q.0).filter(|z| *z > z0 + tiny && *z < z1 - tiny);
    std::iter::once(z0).chain(bend).chain([z1]).map(|z| (if len > 0.0 { (z - z0) / len } else { 0.0 }, radius(q, lm2, z))).collect()
}

/// Samples of a beam drawn by hand: straight from `h1` to `h2`, or through a focus `(where, half width)`.
pub fn by_hand(h1: f64, h2: f64, focus: Option<(f64, f64)>) -> Vec<(f64, f64)> {
    let Some((at, hf)) = focus else { return vec![(0.0, h1), (1.0, h2)] };
    const STEPS: i32 = 12;
    let at = at.clamp(0.0, 1.0);
    // `far` of the way from the focus to an end; closer together near the focus.
    let side = |h: f64, far: f64| (hf * hf + (h * h - hf * hf) * far * far).max(0.0).sqrt();
    let steps = |from: i32| (from..=STEPS).map(|k| (f64::from(k) / f64::from(STEPS)).powi(2));
    let mut out = Vec::new();
    if at > 0.0 {
        out.extend(steps(0).rev().map(|far| (at * (1.0 - far), side(h1, far))));
    } else {
        out.push((0.0, hf));
    }
    if at < 1.0 {
        out.extend(steps(1).map(|far| (at + (1.0 - at) * far, side(h2, far))));
    }
    out
}

/// Turns smaller than this (cosine of 30°) go through a part, larger ones are reflections.
const THROUGH: f64 = 0.866;
/// A slanted end reaches at most this far along the shorter of the two beams: a mirror hit at a
/// grazing angle would otherwise give a spike.
const REACH: f64 = 0.45;

/// The two long sides of every strip, from start to end; empty for a strip without a length.
/// A strip and the one that goes on from it end on the same line: on a reflection the mirror's
/// surface, which halves the angle between them, else straight across.
pub fn sides(strips: &[Strip]) -> Vec<[Vec<DVec2>; 2]> {
    let dirs: Vec<DVec2> = strips.iter().map(|s| (s.b - s.a).normalize_or_zero()).collect();
    let length = |i: usize| strips[i].a.distance(strips[i].b);
    // How far along the beam its end moves for each mm beside its middle; whether that is a beam going through.
    let mut starts = vec![0.0; strips.len()];
    let mut ends: Vec<Option<(bool, f64)>> = vec![None; strips.len()];
    for (i, s) in strips.iter().enumerate() {
        let Some(p) = s.from.filter(|&p| p != i && strips[p].b.distance(s.a) < 1e-3) else { continue };
        let (d0, d1) = (dirs[p], dirs[i]);
        if d0 == DVec2::ZERO || d1 == DVec2::ZERO {
            continue;
        }
        let through = d0.dot(d1) > THROUGH;
        let line = if through { (d0 + d1).perp() } else { d0 + d1 };
        let half = strips[p].half.last().map_or(0.0, |h| h.1).max(s.half.first().map_or(0.0, |h| h.1));
        let most = REACH * length(p).min(length(i)) / half.max(1e-9);
        let slant = |d: DVec2| if line.length() < 1e-6 { 0.0 } else { (line.dot(d) / line.dot(d.perp())).clamp(-most, most) };
        starts[i] = slant(d1);
        // The part of a split beam that goes through decides how the beam before it ends.
        if ends[p].is_none_or(|(straight, _)| through && !straight) {
            ends[p] = Some((through, slant(d0)));
        }
    }
    strips
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (len, d) = (length(i), dirs[i]);
            let (Some(first), Some(last)) = (s.half.first(), s.half.last()) else { return Default::default() };
            if len < 1e-6 {
                return Default::default();
            }
            [1.0, -1.0].map(|side| {
                let (h0, h1) = (first.1, last.1);
                let (z0, z1) = (side * h0 * starts[i], len + side * h1 * ends[i].map_or(0.0, |e| e.1));
                let at = |z: f64, h: f64| s.a + d * z + d.perp() * side * h;
                let mut out = vec![at(z0, h0)];
                out.extend(s.half.iter().map(|(t, h)| (t * len, *h)).filter(|(z, _)| *z > z0.max(0.0) + 1e-9 && *z < z1.min(len) - 1e-9).map(|(z, h)| at(z, h)));
                out.push(at(z1, h1));
                out
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gaussian_beam_is_widest_away_from_its_waist() {
        // λ 780 nm, w0 0.1 mm; the waist is 50 mm after the start.
        let (lm2, w0) = (780e-6, 0.1);
        let zr = std::f64::consts::PI * w0 * w0 / lm2;
        let s = gaussian((-50.0, zr), lm2, 0.0, 50.0 + zr);
        assert!(s.windows(2).all(|p| p[0].0 < p[1].0) && s[0].0 == 0.0 && s.last().unwrap().0 == 1.0);
        let waist = s.iter().find(|p| (p.0 * (50.0 + zr) - 50.0).abs() < 1e-9).expect("the waist is a sample");
        assert!((waist.1 - w0).abs() < 1e-12);
        assert!((s.last().unwrap().1 - w0 * 2f64.sqrt()).abs() < 1e-12, "one Rayleigh range away");
        // A collimated beam needs only its two ends.
        assert_eq!(gaussian((10.0, 1e5), lm2, 0.0, 300.0).len(), 2);
    }

    #[test]
    fn a_beam_by_hand_goes_through_its_focus() {
        assert_eq!(by_hand(4.0, 2.0, None), [(0.0, 4.0), (1.0, 2.0)]);
        for at in [0.0, 0.3, 1.0] {
            let s = by_hand(4.0, 3.0, Some((at, 0.5)));
            assert!(s.windows(2).all(|p| p[0].0 < p[1].0) && s[0].0 == 0.0 && s.last().unwrap().0 == 1.0, "{at}: {s:?}");
            assert!(s.iter().any(|p| (p.0 - at).abs() < 1e-12 && p.1 == 0.5));
        }
        let s = by_hand(4.0, 3.0, Some((0.3, 0.5)));
        assert!((s[0].1 - 4.0).abs() < 1e-12 && (s.last().unwrap().1 - 3.0).abs() < 1e-12);
    }

    fn chain(points: &[DVec2], half: f64) -> Vec<Strip> {
        points.windows(2).enumerate().map(|(i, p)| Strip { a: p[0], b: p[1], half: vec![(0.0, half), (1.0, half)], from: i.checked_sub(1) }).collect()
    }

    #[test]
    fn beams_join_on_the_mirror_without_a_gap_or_a_spike() {
        let end = |deg: f64| DVec2::new(100.0, 0.0) + DVec2::from_angle(deg.to_radians()) * 100.0;
        for deg in [2.0, 25.0, 45.0, 90.0, 135.0, 170.0, 180.0, -90.0] {
            let s = sides(&chain(&[DVec2::ZERO, DVec2::new(100.0, 0.0), end(deg)], 5.0));
            // Each corner of the first beam's end is a corner of the second one's start.
            for corner in s[0].iter().map(|side| *side.last().unwrap()) {
                let gap = s[1].iter().map(|side| side[0].distance(corner)).fold(f64::MAX, f64::min);
                assert!(gap < 1e-9, "{deg}°: a gap of {gap} mm");
                assert!(corner.distance(DVec2::new(100.0, 0.0)) <= 0.45 * 100.0 + 5.0, "{deg}°: a spike to {corner}");
            }
            // The sides keep their distance: 5 mm beside the middle of the beam.
            assert!(s[0].iter().flatten().all(|p| (p.y.abs() - 5.0).abs() < 1e-9));
        }
        // At 90° both beams end on the 45° mirror.
        let s = sides(&chain(&[DVec2::ZERO, DVec2::new(100.0, 0.0), end(90.0)], 5.0));
        for corner in s[0].iter().map(|side| *side.last().unwrap()) {
            assert!((corner.x - 100.0 - corner.y).abs() < 1e-9, "{corner} is not on the mirror");
        }
        // A wide beam on two mirrors close together: no spike either.
        let s = sides(&chain(&[DVec2::ZERO, DVec2::new(100.0, 0.0), DVec2::new(100.0, 4.0), DVec2::new(0.0, 4.0)], 30.0));
        assert!(s.iter().flatten().flatten().all(|p| p.x < 100.0 + 0.45 * 4.0 + 30.0 + 1e-9));
    }

    #[test]
    fn the_part_that_goes_through_a_splitter_is_not_cut() {
        let (a, m) = (DVec2::ZERO, DVec2::new(100.0, 0.0));
        let half = vec![(0.0, 5.0), (1.0, 5.0)];
        let strip = |a, b, from| Strip { a, b, half: half.clone(), from };
        for order in [[(100.0, 100.0), (200.0, 0.0)], [(200.0, 0.0), (100.0, 100.0)]] {
            let mut strips = vec![strip(a, m, None)];
            strips.extend(order.map(|(x, y)| strip(m, DVec2::new(x, y), Some(0))));
            let s = sides(&strips);
            assert!(s[0].iter().all(|side| (side.last().unwrap().x - 100.0).abs() < 1e-9));
        }
        assert!(sides(&[strip(a, a, None)])[0][0].is_empty(), "no length, no outline");
    }
}
