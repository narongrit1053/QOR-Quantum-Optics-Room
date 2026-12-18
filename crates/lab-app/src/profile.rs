//! Beam profile (beam diameter along the optical path), the coupling into a fiber coupler and the
//! beam height above the table: pure readouts of a [`Trace`] for the inspector, the Beam Profile
//! sheet and the viewport hover.

use lab_core::part::PartDef;
use lab_core::{Document, NodeId};
use lab_optics::{PROBE_TOL_MM, Trace};

/// Samples per segment (plus the ends and the waist).
const SAMPLES: usize = 24;

/// An optic the beam meets: its distance along the path, the beam diameter there and its clear aperture.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub distance: f64,
    pub name: String,
    pub diameter: f64,
    pub aperture: f64,
}

/// Beam diameter `2w` (mm) against optical path distance (mm) from the source, with the optics along it.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub source: String,
    pub points: Vec<(f64, f64)>,
    pub markers: Vec<Marker>,
}

impl Profile {
    pub fn max_distance(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.0)
    }

    pub fn max_diameter(&self) -> f64 {
        self.points.iter().map(|p| p.1).chain(self.markers.iter().map(|m| m.aperture)).fold(0.0, f64::max)
    }
}

/// The index of the first pass of a beam that ends on `node`, or of its first segment when `node` is a source.
fn first_segment(trace: &Trace, node: NodeId) -> Option<usize> {
    trace
        .segments
        .iter()
        .position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == node))
        .or_else(|| trace.segments.iter().position(|s| s.source == node))
}

/// The profile of the beam through `node`: from its source along the stronger branch to the end.
pub fn profile(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>, trace: &Trace, node: NodeId) -> Option<Profile> {
    let i = first_segment(trace, node)?;
    let mut chain = trace.chain_to(i);
    chain.pop();
    chain.extend(trace.chain_from(i));
    let (_, ports) = lab_optics::scene(doc, part);
    let (mut points, mut markers) = (Vec::new(), Vec::new());
    for &k in &chain {
        let s = &trace.segments[k];
        let len = s.start.distance(s.end);
        let mut at: Vec<f64> = (0..=SAMPLES).map(|n| len * n as f64 / SAMPLES as f64).collect();
        if let Some((w, _)) = s.waist {
            at.push((w - s.start).dot((s.end - s.start).normalize_or_zero()).clamp(0.0, len));
        }
        at.sort_by(f64::total_cmp);
        for t in at {
            let p = s.start + (s.end - s.start).normalize_or_zero() * t;
            points.push((s.path_start + t, 2.0 * s.w_at(p)));
        }
        if let Some((n, port)) = &s.hit {
            let aperture = ports.iter().find(|p| p.node == *n && p.port == *port).map_or(0.0, |p| 2.0 * p.radius);
            let name = doc.node(*n).map_or_else(|| "optic".into(), |n| n.name.clone());
            markers.push(Marker { distance: s.path_start + len, name, diameter: 2.0 * s.w_end, aperture });
        }
    }
    let source = doc.node(trace.segments[i].source).map_or_else(String::new, |n| n.name.clone());
    (!points.is_empty()).then_some(Profile { source, points, markers })
}

pub(crate) fn wavelength_nm(doc: &Document, trace: &Trace, i: usize) -> f64 {
    doc.node(trace.segments[i].source)
        .and_then(|n| n.params.get("beam_wavelength_nm"))
        .and_then(lab_core::part::ParamValue::as_f64)
        .unwrap_or(780.0)
}

/// One line per pass that ends on a fiber port of `node`: the coupling into the fiber mode and the
/// focal length of the lens upstream that would match best. Empty for any other node.
pub fn coupling_lines(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>, trace: &Trace, node: NodeId) -> Vec<String> {
    let Some(n) = doc.node(node) else { return Vec::new() };
    let Some(def) = part(&n.part).filter(|d| d.optical_ports.iter().any(|p| p.kind == "fiber")) else { return Vec::new() };
    let mfd = lab_optics::fiber_mfd_mm(n, &def);
    let (_, ports) = lab_optics::scene(doc, part);
    trace
        .segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.hit.as_ref().is_some_and(|(h, _)| *h == node))
        .map(|(i, _)| {
            let lambda = wavelength_nm(doc, trace, i);
            let now = trace.coupling(i, lambda, mfd);
            let mut line = format!("Coupling {:.0} % into a {mfd:.2} mm fiber mode", now * 100.0);
            if let Some(m) = trace.best_lens(i, &ports, lambda, mfd) {
                let lens = doc.node(m.node).map_or("the lens", |n| n.name.as_str());
                line += &format!(" · best focal length for {lens}: {:.0} mm ({:.0} %)", m.focal_mm, m.coupling * 100.0);
            }
            line
        })
        .collect()
}

/// The best fiber coupling of any pass that ends on a fiber port; `None` when no beam reaches one.
pub fn best_coupling(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>, trace: &Trace) -> Option<f64> {
    let mut best: Option<f64> = None;
    for (i, s) in trace.segments.iter().enumerate() {
        let Some((node, _)) = &s.hit else { continue };
        let Some(n) = doc.node(*node) else { continue };
        let Some(def) = part(&n.part).filter(|d| d.optical_ports.iter().any(|p| p.kind == "fiber")) else { continue };
        let c = trace.coupling(i, wavelength_nm(doc, trace, i), lab_optics::fiber_mfd_mm(n, &def));
        best = Some(best.map_or(c, |b| b.max(c)));
    }
    best
}

/// Height of the beam above the top of the table its source stands on (or the table below `at`),
/// at world point `at`, and that table's name; `None` when no beam passes there.
pub fn beam_height(doc: &Document, trace: &Trace, at: lab_core::glam::DVec3) -> Option<(f64, String)> {
    let r = trace.probe(at, PROBE_TOL_MM).into_iter().next()?;
    let platform = doc
        .root_platform(r.source)
        .and_then(|p| doc.platform(p))
        .or_else(|| {
            doc.platforms
                .iter()
                .filter_map(|p| {
                    let (lo, hi) = doc.platform_room_aabb(p.id)?;
                    let (origin, _) = doc.platform_pose(p.id)?;
                    (at.x >= lo.x && at.x <= hi.x && at.y >= lo.y && at.y <= hi.y && origin.z <= at.z + 1e-6)
                        .then_some((origin.z, p))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, p)| p)
                .or_else(|| doc.platforms.first())
        })?;
    let (origin, _) = doc.platform_pose(platform.id)?;
    Some((at.z - origin.z, platform.name.clone()))
}

#[cfg(test)]
mod tests {
    use lab_catalog::Catalog;

    use super::*;

    fn demo() -> (Document, Catalog) {
        (lab_core::sample::demo_document(), Catalog::load_builtin().0)
    }

    fn id(doc: &Document, name: &str) -> NodeId {
        doc.nodes.iter().find(|n| n.name.starts_with(name) && !n.name.contains('·')).unwrap().id
    }

    #[test]
    fn profile_follows_the_beam_through_the_optics() {
        let (doc, catalog) = demo();
        let part = |p: &str| catalog.get(p).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        let p = profile(&doc, &part, &trace, id(&doc, "D1")).unwrap();
        assert!(p.points.windows(2).all(|w| w[0].0 <= w[1].0 + 1e-9), "distances must not go back");
        assert!(p.points.iter().all(|(_, d)| *d > 0.0));
        let names: Vec<_> = p.markers.iter().map(|m| m.name.as_str()).collect();
        assert!(
            names.contains(&"M1")
                && names.iter().any(|n| n.starts_with("L1"))
                && names.iter().any(|n| n.starts_with("D1")),
            "{names:?}"
        );
        assert!(p.markers.iter().all(|m| m.aperture > 0.0));
        assert!(p.markers.windows(2).all(|w| w[0].distance < w[1].distance));
    }

    #[test]
    fn beam_height_is_measured_from_the_table_top() {
        let (doc, catalog) = demo();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let s = &trace.segments[0];
        let mid = (s.start + s.end) / 2.0;
        let (h, table) = beam_height(&doc, &trace, mid).unwrap();
        let top = doc.platform_pose(doc.root_platform(s.source).unwrap()).unwrap().0.z;
        assert!((h - (mid.z - top)).abs() < 1e-9 && h > 0.0 && h < 400.0, "{h}");
        assert!(!table.is_empty());
        assert!(beam_height(&doc, &trace, mid + lab_core::glam::DVec3::new(0.0, 0.0, 500.0)).is_none());
    }

    #[test]
    fn coupling_lines_are_only_for_fiber_couplers() {
        let (doc, catalog) = demo();
        let part = |p: &str| catalog.get(p).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        assert!(coupling_lines(&doc, &part, &trace, id(&doc, "D1")).is_empty());
    }

    #[test]
    fn coupling_lines_report_overlap_and_best_lens_for_fiber_coupler() {
        use lab_core::glam::{DQuat, DVec2, DVec3};
        use lab_core::holes::HoleGrid;
        use lab_core::model::{Attach, Node, Parent, Platform, PlatformId, PlatformKind, Shape, Finish, Support, Surface};
        use lab_core::outline::Outline;
        use lab_core::part::ParamValue;

        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let mut doc = Document::new("Coupling");
        doc.platforms.push(Platform {
            select_lock: false,
            id: PlatformId(1),
            name: "Table 1".into(),
            kind: PlatformKind::OpticalTable,
            surface: Surface::Stainless,
            outline: Outline::Rectangle { size: DVec2::new(1200.0, 900.0) },
            thickness: 100.0,
            top_height: 800.0,
            position: DVec2::ZERO,
            rotation_z: 0.0,
            hole_grid: Some(HoleGrid::metric()),
            support: Support::Fixed,
        });
        let node = |id, name: &str, part_id: &str, y: f64, z: f64| Node {
            select_lock: false,
            note: String::new(),
            symbol_2d: None,
            id: NodeId(id),
            name: name.into(),
            part: part_id.into(),
            parent: Parent::Platform(PlatformId(1)),
            attach: Attach::Free,
            position: DVec3::new(0.0, y, z),
            rotation: DQuat::IDENTITY,
            shape: Shape::Part,
            finish: Finish::AnodizedBlack,
            params: Default::default(),
            pickable: true,
            locked: false,
        };
        doc.nodes.push(node(10, "Laser", "generic:laser-head", 0.0, 0.0));
        doc.nodes.push(node(11, "L1", "generic:lens-1in", 200.0, 75.0));
        doc.nodes.push(node(12, "FC1", "thorlabs:PAF2/M", 350.0, 50.0));
        let trace = lab_optics::trace_document(&doc, &part);
        let lines = coupling_lines(&doc, &part, &trace, NodeId(12));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("%") && lines[0].contains("1.30 mm fiber mode"), "{}", lines[0]);
        assert!(lines[0].contains("best focal length for L1:"), "{}", lines[0]);
        // Node param overrides the part default MFD.
        doc.nodes[2].params.insert("fiber_mfd_mm".into(), ParamValue::Number(0.5));
        let overridden = coupling_lines(&doc, &part, &trace, NodeId(12));
        assert!(overridden[0].contains("0.50 mm fiber mode"), "{}", overridden[0]);
    }
}
