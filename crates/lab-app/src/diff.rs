//! Compare two versions of a project: parts, platforms, beam sources and constraints, matched by id.
//! Pure, shared by `labsetup-cli diff` and File > Compare with….

use std::collections::{BTreeMap, BTreeSet};

use lab_core::glam::DQuat;
use lab_core::model::{Attach, Constraint, Document, Node, NodeId, Platform};
use lab_core::part::{ParamValue, PartDef};
use serde_json::{Value, json};

/// A move under this many mm or degrees is not reported (float noise from a save and reload).
const MOVE_EPS_MM: f64 = 0.01;
const MOVE_EPS_DEG: f64 = 0.01;

#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    pub position: [f64; 3],
    /// Z, Y, X Euler angles in degrees, as `labsetup-cli list`.
    pub rotation: [f64; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Moved {
    pub id: NodeId,
    pub name: String,
    pub from: Pose,
    pub to: Pose,
    pub distance_mm: f64,
    pub turn_deg: f64,
}

/// One changed value, shown as text: a parameter (`focal_length_mm`), `name`, `part`, `finish` or `note`.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub key: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    pub id: NodeId,
    pub name: String,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: NodeId,
    pub name: String,
    pub part: String,
}

/// A platform that was added, removed, moved, resized or changed (`kind`: "added", "removed",
/// "moved", "resized", "changed"); a platform that moved and resized has one entry for each.
#[derive(Clone, Debug, PartialEq)]
pub struct PlatformChange {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    pub detail: String,
}

/// A beam source (laser) that was added or removed, or whose wavelength, waist, M², polarization or
/// pose changed (`kind`: "added", "removed", "changed"). The model has no source power to compare.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceChange {
    pub id: NodeId,
    pub name: String,
    pub kind: &'static str,
    pub detail: String,
}

/// A constraint that a part gained or lost (`kind`: "added", "removed").
#[derive(Clone, Debug, PartialEq)]
pub struct ConstraintChange {
    pub id: NodeId,
    pub name: String,
    pub kind: &'static str,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub added: Vec<Entry>,
    pub removed: Vec<Entry>,
    pub moved: Vec<Moved>,
    pub changed: Vec<Changed>,
    pub platforms: Vec<PlatformChange>,
    pub sources: Vec<SourceChange>,
    pub constraints: Vec<ConstraintChange>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.moved.is_empty()
            && self.changed.is_empty()
            && self.platforms.is_empty()
            && self.sources.is_empty()
            && self.constraints.is_empty()
    }

    /// The parts of the newer project that were added, moved or changed (what the app highlights).
    pub fn touched(&self) -> Vec<NodeId> {
        let ids: BTreeSet<NodeId> = self
            .added
            .iter()
            .map(|e| e.id)
            .chain(self.moved.iter().map(|m| m.id))
            .chain(self.changed.iter().map(|c| c.id))
            .chain(self.sources.iter().filter(|c| c.kind != "removed").map(|c| c.id))
            .chain(self.constraints.iter().filter(|c| c.kind == "added").map(|c| c.id))
            .collect();
        ids.into_iter().collect()
    }
}

fn pose(doc: &Document, id: NodeId) -> Option<(lab_core::glam::DVec3, DQuat)> {
    lab_optics::world_pose(doc, id).map(|a| {
        let (_, rotation, translation) = a.to_scale_rotation_translation();
        (translation, rotation)
    })
}

fn euler(q: DQuat) -> [f64; 3] {
    let (z, y, x) = q.to_euler(lab_core::glam::EulerRot::ZYX);
    [z.to_degrees(), y.to_degrees(), x.to_degrees()]
}

fn text(v: &ParamValue) -> String {
    match v {
        ParamValue::Number(n) => n.to_string(),
        ParamValue::Text(s) => s.clone(),
        ParamValue::Flag(b) => b.to_string(),
    }
}

fn param_same(a: Option<&ParamValue>, b: Option<&ParamValue>) -> bool {
    match (a, b) {
        (Some(ParamValue::Number(x)), Some(ParamValue::Number(y))) => x.to_bits() == y.to_bits() || (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

fn changes(a: &Node, b: &Node) -> Vec<Change> {
    let mut out = Vec::new();
    let mut field = |key: &str, from: &str, to: &str| {
        if from != to {
            out.push(Change { key: key.into(), from: from.into(), to: to.into() });
        }
    };
    field("name", &a.name, &b.name);
    field("part", &a.part, &b.part);
    field("finish", &format!("{:?}", a.finish), &format!("{:?}", b.finish));
    field("note", &a.note, &b.note);
    let keys: BTreeMap<&String, ()> = a.params.keys().chain(b.params.keys()).map(|k| (k, ())).collect();
    for key in keys.keys() {
        let (x, y) = (a.params.get(*key), b.params.get(*key));
        if !param_same(x, y) {
            out.push(Change { key: (*key).clone(), from: x.map_or("(default)".into(), text), to: y.map_or("(default)".into(), text) });
        }
    }
    out
}

fn describe_constraint(c: &Constraint) -> String {
    format!("{:?} (offset {:.2} mm, angle {:.2}°)", c.kind, c.offset, c.angle.to_degrees())
}

fn constraints_of(n: &Node) -> &[Constraint] {
    match &n.attach {
        Attach::Constrained { constraints } => constraints,
        _ => &[],
    }
}

fn constraint_changes(old: &Document, new: &Document, out: &mut Vec<ConstraintChange>) {
    for b in &new.nodes {
        let Some(a) = old.node(b.id) else { continue };
        let (ca, cb) = (constraints_of(a), constraints_of(b));
        let mut push = |kind, c: &Constraint| {
            out.push(ConstraintChange { id: b.id, name: b.name.clone(), kind, detail: describe_constraint(c) })
        };
        ca.iter().filter(|c| !cb.contains(c)).for_each(|c| push("removed", c));
        cb.iter().filter(|c| !ca.contains(c)).for_each(|c| push("added", c));
    }
}

fn platform_changes(old: &Document, new: &Document, out: &mut Vec<PlatformChange>) {
    let mut add = |p: &Platform, kind, detail: String| out.push(PlatformChange { id: p.id.0, name: p.name.clone(), kind, detail });
    for a in &old.platforms {
        if new.platform(a.id).is_none() {
            add(a, "removed", String::new());
        }
    }
    for b in &new.platforms {
        let Some(a) = old.platform(b.id) else {
            add(b, "added", String::new());
            continue;
        };
        let (dp, dh) = (a.position.distance(b.position), (a.top_height - b.top_height).abs());
        let dr = (a.rotation_z - b.rotation_z).abs().to_degrees();
        if dp > MOVE_EPS_MM || dh > MOVE_EPS_MM || dr > MOVE_EPS_DEG {
            add(b, "moved", format!("moved {dp:.2} mm, height {:+.2} mm, turned {dr:.2}°", b.top_height - a.top_height));
        }
        if a.outline != b.outline || (a.thickness - b.thickness).abs() > MOVE_EPS_MM {
            add(b, "resized", format!("outline {:?} → {:?}, thickness {} → {} mm", a.outline, b.outline, a.thickness, b.thickness));
        }
        let other = |p: &Platform| format!("{} {:?} {:?} {:?} {:?}", p.name, p.kind, p.surface, p.hole_grid, p.support);
        if other(a) != other(b) {
            add(b, "changed", format!("{} → {}", other(a), other(b)));
        }
    }
}

fn source_changes(old: &Document, new: &Document, part: &dyn Fn(&str) -> Option<PartDef>, out: &mut Vec<SourceChange>) {
    let (sa, sb) = (lab_optics::scene(old, part).0, lab_optics::scene(new, part).0);
    let name = |doc: &Document, id: NodeId| doc.node(id).map(|n| n.name.clone()).unwrap_or_default();
    for a in sa.iter().filter(|a| !sb.iter().any(|b| b.node == a.node)) {
        out.push(SourceChange { id: a.node, name: name(old, a.node), kind: "removed", detail: format!("{} nm", a.wavelength_nm) });
    }
    for b in &sb {
        let Some(a) = sa.iter().find(|a| a.node == b.node) else {
            out.push(SourceChange { id: b.node, name: name(new, b.node), kind: "added", detail: format!("{} nm", b.wavelength_nm) });
            continue;
        };
        let mut what = Vec::new();
        let mut num = |label: &str, x: f64, y: f64| {
            if (x - y).abs() > 1e-9 {
                what.push(format!("{label} {x} → {y}"));
            }
        };
        num("wavelength_nm", a.wavelength_nm, b.wavelength_nm);
        num("waist_mm", a.waist_mm, b.waist_mm);
        num("m2", a.m2, b.m2);
        num("polarization_deg", a.pol.azimuth_deg, b.pol.azimuth_deg);
        num("ellipticity_deg", a.pol.ellipticity_deg, b.pol.ellipticity_deg);
        let (moved, turned) = (a.origin.distance(b.origin), a.dir.angle_between(b.dir).to_degrees());
        if moved > MOVE_EPS_MM {
            what.push(format!("moved {moved:.2} mm"));
        }
        if turned > MOVE_EPS_DEG {
            what.push(format!("turned {turned:.2}°"));
        }
        if !what.is_empty() {
            out.push(SourceChange { id: b.node, name: name(new, b.node), kind: "changed", detail: what.join("; ") });
        }
    }
}

/// What changed from `old` to `new`, nodes matched by id and listed in id order. Beam sources are
/// not compared here (that needs the catalog): see [`diff_with`].
pub fn diff(old: &Document, new: &Document) -> Diff {
    diff_with(old, new, &|_| None)
}

/// [`diff`] plus the beam sources of both documents, found through `part` (a catalog lookup).
pub fn diff_with(old: &Document, new: &Document, part: &dyn Fn(&str) -> Option<PartDef>) -> Diff {
    let mut d = Diff::default();
    platform_changes(old, new, &mut d.platforms);
    constraint_changes(old, new, &mut d.constraints);
    source_changes(old, new, part, &mut d.sources);
    let entry = |n: &Node| Entry { id: n.id, name: n.name.clone(), part: n.part.clone() };
    for n in &old.nodes {
        if new.node(n.id).is_none() {
            d.removed.push(entry(n));
        }
    }
    for b in &new.nodes {
        let Some(a) = old.node(b.id) else {
            d.added.push(entry(b));
            continue;
        };
        if let (Some((pa, ra)), Some((pb, rb))) = (pose(old, a.id), pose(new, b.id)) {
            let (distance_mm, turn_deg) = (pa.distance(pb), ra.angle_between(rb).to_degrees());
            if distance_mm > MOVE_EPS_MM || turn_deg > MOVE_EPS_DEG {
                let at = |p: lab_core::glam::DVec3, r| Pose { position: [p.x, p.y, p.z], rotation: euler(r) };
                d.moved.push(Moved { id: b.id, name: b.name.clone(), from: at(pa, ra), to: at(pb, rb), distance_mm, turn_deg });
            }
        }
        let c = changes(a, b);
        if !c.is_empty() {
            d.changed.push(Changed { id: b.id, name: b.name.clone(), changes: c });
        }
    }
    d.added.sort_by_key(|e| e.id);
    d.removed.sort_by_key(|e| e.id);
    d.moved.sort_by_key(|m| m.id);
    d.changed.sort_by_key(|c| c.id);
    d.platforms.sort_by_key(|p| p.id);
    d.sources.sort_by_key(|c| c.id);
    d.constraints.sort_by_key(|c| c.id);
    d
}

fn p3(p: &[f64; 3]) -> String {
    format!("({:.2}, {:.2}, {:.2})", p[0], p[1], p[2])
}

impl Moved {
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.distance_mm > MOVE_EPS_MM {
            parts.push(format!("moved {:.2} mm, {} → {}", self.distance_mm, p3(&self.from.position), p3(&self.to.position)));
        }
        if self.turn_deg > MOVE_EPS_DEG {
            parts.push(format!("turned {:.2}°", self.turn_deg));
        }
        parts.join("; ")
    }
}

impl Changed {
    pub fn describe(&self) -> String {
        self.changes.iter().map(|c| format!("{} {} → {}", c.key, c.from, c.to)).collect::<Vec<_>>().join("; ")
    }
}

/// The plain-text report: a line per part under Added, Removed, Moved and Changed.
pub fn to_text(d: &Diff) -> String {
    if d.is_empty() {
        return "No differences.\n".into();
    }
    let mut out = String::new();
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            out += &format!("{title} ({}):\n", lines.len());
            for l in lines {
                out += &format!("  {l}\n");
            }
        }
    };
    let entry = |e: &Entry| format!("{} {} ({})", e.id.0, e.name, e.part);
    section("Added", d.added.iter().map(entry).collect());
    section("Removed", d.removed.iter().map(entry).collect());
    section("Moved", d.moved.iter().map(|m| format!("{} {}: {}", m.id.0, m.name, m.describe())).collect());
    section("Changed", d.changed.iter().map(|c| format!("{} {}: {}", c.id.0, c.name, c.describe())).collect());
    section("Platforms", d.platforms.iter().map(|p| format!("{} {} {}: {}", p.id, p.name, p.kind, p.detail)).collect());
    section("Beam sources", d.sources.iter().map(|c| format!("{} {} {}: {}", c.id.0, c.name, c.kind, c.detail)).collect());
    section("Constraints", d.constraints.iter().map(|c| format!("{} {} {}: {}", c.id.0, c.name, c.kind, c.detail)).collect());
    out
}

/// The same report as JSON.
pub fn to_json(d: &Diff) -> Value {
    let entry = |e: &Entry| json!({"id": e.id.0, "name": e.name, "part": e.part});
    let pose = |p: &Pose| json!({"position_mm": p.position, "rotation_zyx_deg": p.rotation});
    json!({
        "added": d.added.iter().map(entry).collect::<Vec<_>>(),
        "removed": d.removed.iter().map(entry).collect::<Vec<_>>(),
        "moved": d.moved.iter().map(|m| json!({
            "id": m.id.0, "name": m.name, "from": pose(&m.from), "to": pose(&m.to),
            "distance_mm": m.distance_mm, "turn_deg": m.turn_deg,
        })).collect::<Vec<_>>(),
        "changed": d.changed.iter().map(|c| json!({
            "id": c.id.0, "name": c.name,
            "changes": c.changes.iter().map(|x| json!({"key": x.key, "from": x.from, "to": x.to})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "platforms": d.platforms.iter().map(|p| json!({"id": p.id, "name": p.name, "kind": p.kind, "detail": p.detail})).collect::<Vec<_>>(),
        "sources": d.sources.iter().map(|c| json!({"id": c.id.0, "name": c.name, "kind": c.kind, "detail": c.detail})).collect::<Vec<_>>(),
        "constraints": d.constraints.iter().map(|c| json!({"id": c.id.0, "name": c.name, "kind": c.kind, "detail": c.detail})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Document {
        lab_core::sample::demo_document()
    }

    #[test]
    fn identical_projects_have_no_differences() {
        let d = diff(&demo(), &demo());
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(to_text(&d), "No differences.\n");
    }

    #[test]
    fn finds_added_removed_moved_and_changed_parts() {
        let old = demo();
        let mut new = demo();
        let removed = new.nodes.remove(0);
        let mut added = new.nodes[0].clone();
        added.id = NodeId(9000);
        added.name = "Extra".into();
        new.nodes.push(added);
        let moved = new.nodes[1].id;
        new.nodes[1].position.x += 5.0;
        let changed = new.nodes[2].id;
        new.nodes[2].params.insert("focal_length_mm".into(), ParamValue::Number(150.0));

        let d = diff(&old, &new);
        assert_eq!(d.removed.iter().map(|e| e.id).collect::<Vec<_>>(), vec![removed.id]);
        assert_eq!(d.added.iter().map(|e| e.id).collect::<Vec<_>>(), vec![NodeId(9000)]);
        let m = d.moved.iter().find(|m| m.id == moved).expect("moved part listed");
        assert!((m.distance_mm - 5.0).abs() < 1e-6 && m.turn_deg < 1e-6, "{m:?}");
        let c = d.changed.iter().find(|c| c.id == changed).expect("changed part listed");
        assert_eq!(c.changes, vec![Change { key: "focal_length_mm".into(), from: "(default)".into(), to: "150".into() }]);
        let text = to_text(&d);
        assert!(text.contains("Added (1)") && text.contains("Removed (1)") && text.contains("Moved") && text.contains("Changed"), "{text}");
        let json = to_json(&d);
        assert_eq!(json["added"][0]["id"], 9000);
        assert!(d.touched().contains(&moved) && !d.touched().contains(&removed.id));
    }

    #[test]
    fn a_turn_is_reported_in_degrees() {
        let old = demo();
        let mut new = demo();
        let id = new.nodes[0].id;
        new.nodes[0].rotation = DQuat::from_rotation_z(0.1) * new.nodes[0].rotation;
        let d = diff(&old, &new);
        let m = d.moved.iter().find(|m| m.id == id).unwrap();
        assert!((m.turn_deg - 0.1f64.to_degrees()).abs() < 1e-6, "{m:?}");
    }

    #[test]
    fn float_param_noise_is_ignored_and_touched_is_deduplicated() {
        let mut old = demo();
        let id = old.nodes[0].id;
        old.nodes[0].params.insert("focal_length_mm".into(), ParamValue::Number(100.0));
        let mut new = old.clone();
        // Tiny save/load float rounding stays silent.
        new.nodes[0].params.insert("focal_length_mm".into(), ParamValue::Number(100.0 + 1e-12));
        assert!(diff(&old, &new).is_empty());

        // When one node both moves and changes a parameter, touched() lists its id once.
        new.nodes[0].position.x += 5.0;
        new.nodes[0].params.insert("focal_length_mm".into(), ParamValue::Number(125.0));
        let d = diff(&old, &new);
        assert_eq!(d.moved.len(), 1);
        assert_eq!(d.changed.len(), 1);
        assert_eq!(d.touched(), vec![id]);
    }

    #[test]
    fn reports_platform_source_and_constraint_changes() {
        use lab_core::glam::{DVec2, DVec3};
        use lab_core::model::{ConstraintKind, Platform, PlatformId};
        use lab_core::outline::Outline;
        use lab_core::part::Feature;

        let (catalog, _) = lab_catalog::Catalog::load_builtin();
        let part = |id: &str| catalog.get(id).cloned();
        let old = demo();
        let mut new = demo();

        // Platforms: moved, resized, and a new one.
        let pid = new.platforms[0].id;
        new.platforms[0].position += DVec2::new(30.0, 0.0);
        new.platforms[0].outline = Outline::Rectangle { size: DVec2::new(1500.0, 900.0) };
        let extra = Platform { id: PlatformId(77), name: "Second table".into(), ..new.platforms[0].clone() };
        new.platforms.push(extra);

        // Beam source: wavelength and polarization of the laser.
        let laser = new.nodes.iter().find(|n| n.part == "generic:laser-head").map(|n| n.id).expect("demo has a laser");
        new.node_mut(laser).unwrap().params.insert("beam_wavelength_nm".into(), ParamValue::Number(532.0));

        // Constraint added to a part.
        let c = Constraint {
            kind: ConstraintKind::Mate,
            child: Feature::Plane { origin: DVec3::ZERO, normal: DVec3::Z },
            parent: Feature::Plane { origin: DVec3::ZERO, normal: DVec3::Z },
            offset: 0.0,
            angle: 0.0,
            flip: false,
            lock_rotation: false,
        };
        let target = new.nodes.iter().find(|n| n.id != laser).map(|n| n.id).unwrap();
        new.node_mut(target).unwrap().attach = Attach::Constrained { constraints: vec![c] };

        let d = diff_with(&old, &new, &part);
        let kinds: Vec<(u64, &str)> = d.platforms.iter().map(|p| (p.id, p.kind)).collect();
        assert!(kinds.contains(&(pid.0, "moved")) && kinds.contains(&(pid.0, "resized")) && kinds.contains(&(77, "added")), "{kinds:?}");
        let s = d.sources.iter().find(|s| s.id == laser).expect("source change");
        assert_eq!(s.kind, "changed");
        assert!(s.detail.contains("wavelength_nm"), "{}", s.detail);
        assert!(d.constraints.iter().any(|c| c.id == target && c.kind == "added"), "{:?}", d.constraints);
        assert!(d.touched().contains(&target) && d.touched().contains(&laser));
        let (text, json) = (to_text(&d), to_json(&d));
        assert!(text.contains("Platforms") && text.contains("Beam sources") && text.contains("Constraints"), "{text}");
        assert_eq!(json["platforms"].as_array().unwrap().len(), d.platforms.len());
        assert_eq!(json["constraints"][0]["kind"], "added");

        // Without a catalog only the sources are skipped; removed platforms are reported.
        assert!(diff(&old, &new).sources.is_empty());
        assert!(diff(&new, &old).platforms.iter().any(|p| p.id == 77 && p.kind == "removed"));
    }
}
