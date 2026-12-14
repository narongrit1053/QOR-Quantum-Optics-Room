//! Compare two versions of a project: parts added, removed, moved and changed, matched by node id.
//! Pure, shared by `labsetup-cli diff` and File > Compare with….

use std::collections::{BTreeMap, BTreeSet};

use lab_core::glam::DQuat;
use lab_core::model::{Document, Node, NodeId};
use lab_core::part::ParamValue;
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub added: Vec<Entry>,
    pub removed: Vec<Entry>,
    pub moved: Vec<Moved>,
    pub changed: Vec<Changed>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.moved.is_empty() && self.changed.is_empty()
    }

    /// The parts of the newer project that were added, moved or changed (what the app highlights).
    pub fn touched(&self) -> Vec<NodeId> {
        let ids: BTreeSet<NodeId> = self
            .added
            .iter()
            .map(|e| e.id)
            .chain(self.moved.iter().map(|m| m.id))
            .chain(self.changed.iter().map(|c| c.id))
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

/// What changed from `old` to `new`, nodes matched by id and listed in id order.
pub fn diff(old: &Document, new: &Document) -> Diff {
    let mut d = Diff::default();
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
}
