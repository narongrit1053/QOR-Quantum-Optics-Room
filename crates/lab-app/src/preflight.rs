//! Setup Preflight: one list of everything that is wrong with the current setup (blocked or
//! clipped beams, colliding or unattached parts, beams leaving the table, back-reflections, height
//! changes). Pure: the app panel and `labsetup-cli validate --physics` print the same list.
//!
//! Mesh collisions and mesh-blocked beams only exist in the 3D viewport, so the caller passes them in.

use std::collections::HashMap;

use lab_core::glam::{DVec2, DVec3};
use lab_core::part::PartDef;
use lab_core::{Attach, Document, NodeId, Parent, Shape};
use lab_optics::{PortKind, Segment, Trace};

/// A beam may rise or sink this much (mm) along its path before it is reported.
pub const HEIGHT_TOLERANCE_MM: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Blocked,
    Clipped,
    Collision,
    Unattached,
    OffTable,
    BackReflection,
    HeightChange,
}

impl Kind {
    pub const ALL: [Kind; 7] =
        [Kind::Blocked, Kind::Clipped, Kind::Collision, Kind::Unattached, Kind::OffTable, Kind::BackReflection, Kind::HeightChange];

    /// Stable snake_case name for the live `problems` reply and its `kind` filter.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Blocked => "blocked",
            Kind::Clipped => "clipped",
            Kind::Collision => "collision",
            Kind::Unattached => "unattached",
            Kind::OffTable => "off_table",
            Kind::BackReflection => "back_reflection",
            Kind::HeightChange => "height_change",
        }
    }

    /// A note, not a fault: it never fails `validate --physics`. Hand-placed parts are normal.
    pub fn is_note(self) -> bool {
        self == Kind::Unattached
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Blocked => "Blocked beam",
            Kind::Clipped => "Clipped beam",
            Kind::Collision => "Collision",
            Kind::Unattached => "Not attached (note)",
            Kind::OffTable => "Beam leaves table",
            Kind::BackReflection => "Back-reflection",
            Kind::HeightChange => "Beam height",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub kind: Kind,
    /// The parts involved; the first one is what a click selects.
    pub nodes: Vec<NodeId>,
    /// Room-space spot of the problem, where it has one.
    pub point: Option<DVec3>,
    pub message: String,
}

impl Issue {
    pub fn line(&self) -> String {
        format!("{}: {}", self.kind.label(), self.message)
    }
}

/// [`check`] with the viewport's cached trace when there is a usable one; with `None` or an empty
/// trace (beams hidden, not calculated yet) the trace is worked out from the document, so the list
/// is never judged against an old or missing trace.
pub fn check_cached(
    doc: &Document,
    part: &dyn Fn(&str) -> Option<PartDef>,
    cached: Option<&Trace>,
    collisions: &[(NodeId, NodeId)],
) -> Vec<Issue> {
    match cached.filter(|t| !t.segments.is_empty()) {
        Some(trace) => check(doc, part, trace, collisions),
        None => check(doc, part, &lab_optics::trace_document(doc, part), collisions),
    }
}

/// Every issue of `doc`. `trace` is the beam trace to judge (mesh-blocked when the viewport made it),
/// `collisions` the overlapping part pairs the viewport found.
pub fn check(
    doc: &Document,
    part: &dyn Fn(&str) -> Option<PartDef>,
    trace: &Trace,
    collisions: &[(NodeId, NodeId)],
) -> Vec<Issue> {
    let (_, ports) = lab_optics::scene(doc, part);
    let name = |id: NodeId| match doc.node(id) {
        Some(n) if !n.name.is_empty() => n.name.clone(),
        Some(n) => n.part.clone(),
        None => format!("#{}", id.0),
    };
    let tables = table_outlines(doc);
    let mut out: Vec<Issue> = Vec::new();
    // Where in `out` the issues of a kind and its parts are: a large room has thousands.
    let mut listed: HashMap<(Kind, Vec<NodeId>), Vec<usize>> = HashMap::new();
    let mut add = |kind, nodes: Vec<NodeId>, point, message: String| {
        let same = listed.entry((kind, nodes.clone())).or_default();
        if !same.iter().any(|&i| out[i].message == message) {
            same.push(out.len());
            out.push(Issue { kind, nodes, point, message });
        }
    };

    for s in &trace.segments {
        if let Some(by) = s.blocked {
            add(Kind::Blocked, vec![s.source, by], Some(s.end), format!("beam from {} is blocked by {}", name(s.source), name(by)));
        }
        if let Some((node, port)) = &s.hit
            && lab_optics::find_port(&ports, *node, port).is_some_and(|p| p.kind == PortKind::Source)
        {
            add(Kind::BackReflection, vec![*node], Some(s.end), format!("beam returns into the output of {}", name(*node)));
        }
        if let Some(at) = leaves_table(&tables, s) {
            add(Kind::OffTable, vec![s.source], Some(at), format!("beam from {} runs off the edge of its table", name(s.source)));
        }
    }
    for c in trace.clipped(&ports) {
        let at = lab_optics::find_port(&ports, c.node, &c.port).map(|p| p.origin);
        add(
            Kind::Clipped,
            vec![c.node],
            at,
            format!(
                "beam Ø{:.1} mm is {:.0}% of the {:.1} mm clear aperture of {}",
                c.beam_diameter,
                100.0 * c.beam_diameter / c.aperture,
                c.aperture,
                name(c.node)
            ),
        );
    }
    for &(a, b) in collisions {
        add(Kind::Collision, vec![a, b], None, format!("{} collides with {}", name(a), name(b)));
    }
    for n in &doc.nodes {
        if matches!(n.shape, Shape::Part) && n.attach == Attach::Free && n.parent != Parent::Room {
            add(Kind::Unattached, vec![n.id], None, format!("{} is not attached to anything", name(n.id)));
        }
    }
    height_changes(trace, &name, &mut add);
    out
}

/// Every platform as (outline, origin, rotation about Z).
type Table = (Vec<DVec2>, DVec2, f64);

fn table_outlines(doc: &Document) -> Vec<Table> {
    doc.platforms
        .iter()
        .filter_map(|p| {
            let outline = p.outline_path().ok()?.points;
            let (origin, rotation) = doc.platform_pose(p.id)?;
            Some((outline, origin.truncate(), rotation))
        })
        .collect()
}

/// Where the segment leaves every table going out, if it starts over one and ends over none.
fn leaves_table(tables: &[Table], s: &Segment) -> Option<DVec3> {
    let inside = |p: DVec3| {
        tables.iter().any(|(outline, origin, rotation)| {
            lab_geom::point_in_polygon(outline, DVec2::from_angle(-rotation).rotate(p.truncate() - *origin))
        })
    };
    if !inside(s.start) || inside(s.end) {
        return None;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if inside(s.start.lerp(s.end, mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(s.start.lerp(s.end, hi))
}

/// One issue per laser whose beam strays more than [`HEIGHT_TOLERANCE_MM`] from its starting height.
/// The open end of a beam that hits nothing is ignored: it only shows where the beam points.
fn height_changes(trace: &Trace, name: &dyn Fn(NodeId) -> String, add: &mut dyn FnMut(Kind, Vec<NodeId>, Option<DVec3>, String)) {
    let mut done: Vec<NodeId> = Vec::new();
    for first in &trace.segments {
        if done.contains(&first.source) {
            continue;
        }
        done.push(first.source);
        let z0 = first.start.z;
        let mut worst: Option<(f64, DVec3)> = None;
        for s in trace.segments.iter().filter(|s| s.source == first.source) {
            let open = s.hit.is_none() && s.blocked.is_none();
            for p in [Some(s.start), (!open).then_some(s.end)].into_iter().flatten() {
                let d = (p.z - z0).abs();
                if d > HEIGHT_TOLERANCE_MM && worst.is_none_or(|(w, _)| d > w) {
                    worst = Some((d, p));
                }
            }
        }
        if let Some((d, at)) = worst {
            add(
                Kind::HeightChange,
                vec![first.source],
                Some(at),
                format!("beam from {} changes height by {d:.1} mm (limit {HEIGHT_TOLERANCE_MM} mm)", name(first.source)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use lab_catalog::Catalog;
    use lab_core::glam::DQuat;
    use lab_core::{Command, History, HoleGrid, Outline, Platform, PlatformId, PlatformKind, Support, Surface};
    use lab_optics::Field;

    use super::*;

    /// A table with one free-standing laser head at (0,-300) firing along +Y.
    fn laser_table(catalog: &Catalog) -> Document {
        let mut doc = Document::new("Pass");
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
            support: Support::Legs { size: 120.0, inset: 150.0 },
        });
        let laser = crate::live::resolve::new_part_node(
            catalog,
            "generic:laser-head",
            100,
            Parent::Platform(PlatformId(1)),
            Attach::Free,
            DVec3::new(0.0, -300.0, 0.0),
            DQuat::IDENTITY,
        )
        .unwrap();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes: vec![laser] }).unwrap();
        doc
    }

    fn seg(source: u64, start: DVec3, end: DVec3, hit: Option<(u64, &str)>, blocked: Option<u64>) -> Segment {
        Segment {
            source: NodeId(source),
            start,
            end,
            w_start: 0.5,
            w_end: 0.5,
            waist: None,
            hit: hit.map(|(n, p)| (NodeId(n), p.into())),
            blocked: blocked.map(NodeId),
            depth: 0,
            field: Field { re: DVec3::Y, im: DVec3::ZERO },
            power: 1.0,
            q_start: (0.0, 1.0),
            lm2: 1e-3,
            frame_x: DVec3::X,
            wavelength_nm: 780.0,
            path_start: 0.0,
        }
    }

    fn kinds(issues: &[Issue]) -> Vec<Kind> {
        issues.iter().map(|i| i.kind).collect()
    }

    #[test]
    fn free_laser_pointing_off_the_table_is_reported() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = laser_table(&catalog);
        let part = |id: &str| catalog.get(id).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        let issues = check(&doc, &part, &trace, &[]);
        assert_eq!(kinds(&issues), [Kind::OffTable, Kind::Unattached], "{issues:?}");
        let edge = issues[0].point.unwrap();
        assert!((edge.y - 450.0).abs() < 1e-3, "{edge}");
        assert_eq!(issues[1].nodes, [NodeId(100)]);
    }

    #[test]
    fn a_beam_crossing_to_a_second_table_is_not_off_table() {
        let (catalog, _) = Catalog::load_builtin();
        let mut doc = laser_table(&catalog);
        let part = |id: &str| catalog.get(id).cloned();
        let a = DVec3::new(0.0, 0.0, 825.0);
        let across = Trace { segments: vec![seg(100, a, a + DVec3::Y * 800.0, Some((9, "p")), None)] };
        // One table only: the beam runs off its edge at y = 450.
        assert!(kinds(&check(&doc, &part, &across, &[])).contains(&Kind::OffTable));
        // A second table right behind the first catches it.
        let mut second = doc.platforms[0].clone();
        second.id = PlatformId(2);
        second.position = DVec2::new(0.0, 900.0);
        doc.platforms.push(second);
        assert!(!kinds(&check(&doc, &part, &across, &[])).contains(&Kind::OffTable));
        // A beam that ends in the gap beyond both still leaves.
        let past = Trace { segments: vec![seg(100, a, a + DVec3::Y * 2000.0, Some((9, "p")), None)] };
        assert!(kinds(&check(&doc, &part, &past, &[])).contains(&Kind::OffTable));
    }

    #[test]
    fn an_empty_or_missing_cached_trace_is_recomputed() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = laser_table(&catalog);
        let part = |id: &str| catalog.get(id).cloned();
        let fresh = check(&doc, &part, &lab_optics::trace_document(&doc, &part), &[]);
        assert!(kinds(&fresh).contains(&Kind::OffTable));
        let empty = Trace::default();
        assert_eq!(check_cached(&doc, &part, Some(&empty), &[]), fresh);
        assert_eq!(check_cached(&doc, &part, None, &[]), fresh);
        // A usable cached trace is judged as given.
        let a = DVec3::new(0.0, 0.0, 825.0);
        let cached = Trace { segments: vec![seg(100, a, a + DVec3::Y * 50.0, Some((9, "p")), None)] };
        assert!(!kinds(&check_cached(&doc, &part, Some(&cached), &[])).contains(&Kind::OffTable));
    }

    #[test]
    fn unattached_is_only_a_note() {
        assert!(Kind::Unattached.is_note());
        assert!(![Kind::Blocked, Kind::Clipped, Kind::Collision, Kind::OffTable, Kind::BackReflection, Kind::HeightChange].iter().any(|k| k.is_note()));
    }

    #[test]
    fn demo_parts_are_placed_free_but_its_beams_stay_on_the_table() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = lab_core::sample::demo_document();
        let part = |id: &str| catalog.get(id).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        let issues = check(&doc, &part, &trace, &[]);
        assert!(!trace.segments.is_empty());
        // The demo positions every part by hand (Attach::Free); its beams all end on optics or detectors.
        assert!(issues.iter().any(|i| i.kind == Kind::Unattached));
        assert!(issues.iter().all(|i| i.kind == Kind::Unattached), "{issues:?}");
    }

    #[test]
    fn blocked_colliding_and_back_reflected_beams_are_listed() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = laser_table(&catalog);
        let part = |id: &str| catalog.get(id).cloned();
        let (_, ports) = lab_optics::scene(&doc, &part);
        let output = ports.iter().find(|p| p.kind == PortKind::Source).unwrap();
        let a = DVec3::new(0.0, 0.0, 825.0);
        let trace = Trace {
            segments: vec![
                seg(100, a, a + DVec3::Y * 50.0, None, Some(7)),
                seg(100, a, a + DVec3::Y * 50.0, Some((100, &output.port)), None),
            ],
        };
        let issues = check(&doc, &part, &trace, &[(NodeId(3), NodeId(4)), (NodeId(3), NodeId(5))]);
        let found = kinds(&issues);
        assert_eq!(found.iter().filter(|k| **k == Kind::Collision).count(), 2, "every pair, not just the first");
        assert!(found.contains(&Kind::Blocked) && found.contains(&Kind::BackReflection), "{issues:?}");
        let blocked = issues.iter().find(|i| i.kind == Kind::Blocked).unwrap();
        assert_eq!(blocked.nodes, [NodeId(100), NodeId(7)]);
    }

    #[test]
    fn height_change_over_a_millimetre_is_reported_once_per_laser() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = laser_table(&catalog);
        let part = |id: &str| catalog.get(id).cloned();
        let a = DVec3::new(0.0, 0.0, 825.0);
        let level = Trace { segments: vec![seg(100, a, a + DVec3::Y * 100.0 + DVec3::Z, Some((9, "p")), None)] };
        assert!(!kinds(&check(&doc, &part, &level, &[])).contains(&Kind::HeightChange));
        let tilted = Trace {
            segments: vec![
                seg(100, a, a + DVec3::new(0.0, 100.0, 1.5), Some((9, "p")), None),
                seg(100, a + DVec3::new(0.0, 100.0, 1.5), a + DVec3::new(0.0, 200.0, 4.0), Some((9, "p")), None),
                // An open end is only a direction, not a height change.
                seg(100, a, a + DVec3::new(0.0, 5000.0, 90.0), None, None),
            ],
        };
        let issues = check(&doc, &part, &tilted, &[]);
        let height: Vec<_> = issues.iter().filter(|i| i.kind == Kind::HeightChange).collect();
        assert_eq!(height.len(), 1, "{issues:?}");
        assert!(height[0].message.contains("4.0 mm"), "{}", height[0].message);
    }

    #[test]
    fn clipped_optic_is_reported_at_its_port() {
        let (catalog, _) = Catalog::load_builtin();
        let mut doc = laser_table(&catalog);
        let mirror = crate::live::resolve::new_part_node(
            &catalog, "generic:mirror-1in", 101, Parent::Platform(PlatformId(1)), Attach::Free, DVec3::new(0.0, 100.0, 0.0), DQuat::IDENTITY,
        )
        .unwrap();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes: vec![mirror] }).unwrap();
        let part = |id: &str| catalog.get(id).cloned();
        let (_, ports) = lab_optics::scene(&doc, &part);
        let port = ports.iter().find(|p| p.node == NodeId(101)).unwrap();
        let mut s = seg(100, DVec3::ZERO, port.origin, Some((101, &port.port)), None);
        s.w_end = 9.0; // Ø18 mm on a Ø22.9 mm mirror
        let issues = check(&doc, &part, &Trace { segments: vec![s] }, &[]);
        let clip = issues.iter().find(|i| i.kind == Kind::Clipped).expect("clipped");
        assert_eq!((clip.nodes.clone(), clip.point), (vec![NodeId(101)], Some(port.origin)));
        assert!(clip.message.contains("79%"), "{}", clip.message);
    }
}
