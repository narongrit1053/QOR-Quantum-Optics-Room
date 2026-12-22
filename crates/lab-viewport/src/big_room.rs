//! Made-up rooms with thousands of parts, for speed and correctness tests (not used by the app).
//!
//! Each table holds cells of about 100 parts: a laser, a folded beam path through real stacks
//! (base, holder, post, mount, optic) to a detector, and spare stacks beside it. Every second cell
//! has two stacks that run into each other, every third a stack that stands in its beam.

use bevy::math::{DQuat, DVec2, DVec3};
use lab_catalog::Catalog;
use lab_core::model::{Constraint, ConstraintKind};
use lab_core::part::{Feature, Geometry};
use lab_core::presets::{platform_from_preset, preset};
use lab_core::{Attach, Document, Finish, HoleSet, Node, NodeId, Parent, PlatformId, Shape, compute_holes};

use crate::{StackSpec, stack_chain};

/// Beam height above the table, as the generic laser head has it.
const BEAM: f64 = 75.0;
const CELL: DVec2 = DVec2::new(1200.0, 480.0);
/// Cells per table along X and Y.
const PER_TABLE: (usize, usize) = (3, 3);
const BASE: &str = "thorlabs:BA1/M";

struct Builder<'a> {
    doc: Document,
    catalog: &'a Catalog,
    parts: usize,
    table: PlatformId,
    holes: Option<HoleSet>,
    stacks: usize,
}

impl Builder<'_> {
    fn add(&mut self, name: String, part: &str, parent: Parent, attach: Attach, position: DVec3, rotation: DQuat) -> NodeId {
        let def = self.catalog.get(part).expect("a built-in part");
        let finish = match &def.geometry {
            Geometry::Parametric { generator, params } => lab_parts::generate(generator, params).ok().and_then(|m| m.pieces.first().map(|(f, _)| f.clone())),
            Geometry::Mesh { .. } => None,
        };
        let id = NodeId(self.doc.allocate_id());
        self.doc.nodes.push(Node {
            id,
            name,
            part: part.into(),
            parent,
            attach,
            position,
            rotation,
            shape: Shape::Part,
            finish: finish.unwrap_or(Finish::AnodizedBlack),
            params: Default::default(),
            pickable: true,
            locked: false,
            select_lock: false,
            note: String::new(),
            symbol_2d: None,
        });
        id
    }

    /// A stack whose optic (or detector) is centred on `at` at beam height and faces `yaw` (0: +Y).
    /// `bolted`: in the nearest hole instead, so the optic is up to half a pitch off.
    fn stack(&mut self, at: DVec2, yaw: f64, mount: &str, optic: Option<&str>, bolted: bool) {
        let size = 4 + usize::from(optic.is_some());
        if self.doc.nodes.len() + size > self.parts {
            return;
        }
        self.stacks += 1;
        let spec = |slide| StackSpec {
            optic: optic.map(Into::into),
            mount: mount.into(),
            base: Some(BASE.into()),
            holder: "thorlabs:PH30/M".into(),
            post: "thorlabs:TR30/M".into(),
            slide,
        };
        // Where the optical port of the top part is, above the base's own origin.
        let top = optic.unwrap_or(mount);
        let port = self.catalog.get(top).and_then(|d| d.optical_ports.first()).map_or(DVec3::ZERO, |p| p.frame.origin);
        let port_at = |chain: &[(String, Attach, DVec3, DQuat)]| {
            let (p, q) = chain.iter().fold((DVec3::ZERO, DQuat::IDENTITY), |(p, q), (_, _, dp, dq)| (p + q * *dp, q * *dq));
            p + q * port
        };
        let slide = BEAM - port_at(&stack_chain(self.catalog, &spec(0.0)).expect("the parts fit")).z;
        let chain = stack_chain(self.catalog, &spec(slide)).expect("the parts fit");
        let turn = DQuat::from_rotation_z(yaw);
        let mut position = at.extend(0.0) - (turn * port_at(&chain)).with_z(0.0);
        let mut attach = Attach::Free;
        if bolted
            && let Some(holes) = &self.holes
            && let Some(hit) = lab_mates::snap(holes, at, holes.pitch.max_element())
        {
            (position, attach) = (hit.position.extend(0.0), Attach::Hole { hole: hit.hole });
        }
        let n = self.stacks;
        let mut below = self.add(format!("S{n} base"), BASE, Parent::Platform(self.table), attach, position, turn);
        for (k, (part, attach, position, rotation)) in chain.into_iter().enumerate() {
            // Every fourth holder is held by constraints, not by its thread.
            let attach = if k == 0 && n.is_multiple_of(4) { on_base() } else { attach };
            let name = format!("S{n} {}", ["holder", "post", "mount", "optic"][k]);
            below = self.add(name, &part, Parent::Node(below), attach, position, rotation);
        }
    }

    fn cell(&mut self, number: usize, o: DVec2) {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
        let at = |x: f64, y: f64| o + DVec2::new(x, y);
        let (east, west) = (-FRAC_PI_2, FRAC_PI_2);
        if self.doc.nodes.len() < self.parts {
            let name = format!("Laser {}", number + 1);
            self.add(name, "generic:laser-head", Parent::Platform(self.table), Attach::Free, at(110.0, 60.0).extend(0.0), DQuat::from_rotation_z(east));
        }
        let (km, mirror, lens, plate) = ("thorlabs:KM100/M", "generic:mirror-1in", "generic:lens-1in", "generic:hwp-1in");
        for (k, x) in [300.0, 450.0, 600.0, 750.0, 900.0].into_iter().enumerate() {
            self.stack(at(x, 60.0), east, km, Some(if k % 2 == 0 { plate } else { lens }), false);
        }
        // +X to +Y, then to -X.
        self.stack(at(1100.0, 60.0), FRAC_PI_4, km, Some(mirror), false);
        self.stack(at(1100.0, 300.0), 3.0 * FRAC_PI_4, km, Some(mirror), false);
        for (k, x) in [900.0, 750.0, 600.0, 450.0].into_iter().enumerate() {
            self.stack(at(x, 300.0), west, km, Some(if k % 2 == 0 { plate } else { lens }), false);
        }
        // The detector looks along its own +Y at the beam that arrives from +X.
        self.stack(at(300.0, 300.0), east, "thorlabs:PDA36A/M", None, false);
        for x in [300.0, 450.0, 600.0] {
            self.stack(at(x, 180.0), 0.0, km, Some(mirror), true);
            self.stack(at(x, 420.0), 0.0, km, Some(lens), true);
        }
        let hits = if number.is_multiple_of(2) { at(330.0, 420.0) } else { at(750.0, 420.0) };
        self.stack(hits, 0.4, km, Some(mirror), false);
        let blocks = if number.is_multiple_of(3) { at(1000.0, 300.0) } else { at(900.0, 420.0) };
        self.stack(blocks, 0.0, km, Some(plate), false);
    }
}

/// A holder standing on a base: on its top face, its axis on the base's stud.
fn on_base() -> Attach {
    let z = DVec3::Z;
    let one = |kind, child, parent| Constraint { kind, child, parent, offset: 0.0, angle: 0.0, flip: false, lock_rotation: false };
    Attach::Constrained {
        constraints: vec![
            one(ConstraintKind::Concentric, Feature::Axis { origin: DVec3::ZERO, dir: z, radius: 3.0, hole: true }, Feature::Axis { origin: 10.0 * z, dir: z, radius: 3.0, hole: false }),
            one(ConstraintKind::Mate, Feature::Plane { origin: DVec3::ZERO, normal: -z }, Feature::Plane { origin: 10.0 * z, normal: z }),
        ],
    }
}

/// A room with exactly `parts` parts of the built-in catalog, the same every time.
pub fn big_room(catalog: &Catalog, parts: usize) -> Document {
    let cells = parts.div_ceil(100);
    let tables = cells.div_ceil(PER_TABLE.0 * PER_TABLE.1).max(1);
    let columns = (1..).find(|c| c * c * 2 >= tables).unwrap_or(1);
    let rows = tables.div_ceil(columns);
    let step = DVec2::new(4400.0, 2300.0);
    let size = step * DVec2::new(columns as f64, rows as f64);
    let mut doc = Document::new(format!("Test room, {parts} parts"));
    doc.room = doc.room.with_rectangle(size).expect("a valid room").0;
    let preset = preset("table-m-3600x1500").expect("a built-in table");
    let mut b = Builder { doc, catalog, parts, table: PlatformId(0), holes: None, stacks: 0 };
    for number in 0..cells {
        let (table, place) = (number / (PER_TABLE.0 * PER_TABLE.1), number % (PER_TABLE.0 * PER_TABLE.1));
        if place == 0 {
            let id = PlatformId(b.doc.allocate_id());
            let mut p = platform_from_preset(&b.doc, preset, id, None);
            p.position = (DVec2::new((table % columns) as f64, (table / columns) as f64) + 0.5) * step - size / 2.0;
            b.holes = compute_holes(&p).ok();
            b.table = id;
            b.doc.platforms.push(p);
        }
        let cell = DVec2::new((place % PER_TABLE.0) as f64, (place / PER_TABLE.0) as f64);
        b.cell(number, cell * CELL - DVec2::new(1800.0, 720.0));
    }
    // What a last stack was too big for: bases along the table's edge.
    while b.doc.nodes.len() < parts {
        let k = b.doc.nodes.len();
        let at = DVec3::new(-1700.0 + (parts - k) as f64 * 100.0, 735.0, 0.0);
        b.add(format!("Base {k}"), BASE, Parent::Platform(b.table), Attach::Free, at, DQuat::IDENTITY);
    }
    b.doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_room_is_a_valid_project_with_working_beams() {
        let (catalog, _) = Catalog::load_builtin();
        for parts in [1, 57, 1000] {
            let doc = big_room(&catalog, parts);
            assert_eq!(doc.nodes.len(), parts);
            assert_eq!(doc.validate(), Ok(()));
            assert_eq!(doc, big_room(&catalog, parts));
        }
        let doc = big_room(&catalog, 1000);
        let trace = lab_optics::trace_document(&doc, &|id| catalog.get(id).cloned());
        let hit = |s: &lab_optics::Segment| s.hit.as_ref().and_then(|(n, _)| doc.node(*n)).map(|n| n.part.clone());
        let ends = trace.segments.iter().filter(|s| hit(s).as_deref() == Some("thorlabs:PDA36A/M")).count();
        assert_eq!(ends, 10, "every laser reaches its detector when nothing blocks it");
        // The constrained holders stand where their constraints put them.
        for n in &doc.nodes {
            if let Attach::Constrained { constraints } = &n.attach {
                let (p, q) = lab_mates::constraints::solve((n.position, n.rotation), constraints);
                assert!((p - n.position).length() < 1e-6 && q.angle_between(n.rotation) < 1e-6);
            }
        }
    }

    /// Writes the rooms as project folders, to open in the app and time it by hand:
    /// `LABSETUP_ROOMS_DIR=<folder> cargo test -p lab-viewport --lib write_test_rooms -- --ignored`
    #[test]
    #[ignore = "writes files to LABSETUP_ROOMS_DIR"]
    fn write_test_rooms() {
        let dir = std::path::PathBuf::from(std::env::var_os("LABSETUP_ROOMS_DIR").expect("LABSETUP_ROOMS_DIR is set"));
        let (catalog, _) = Catalog::load_builtin();
        for parts in [1000, 5000, 10_000] {
            let room = dir.join(format!("room-{parts}"));
            std::fs::create_dir_all(&room).unwrap();
            std::fs::write(room.join("project.json"), big_room(&catalog, parts).to_json().unwrap()).unwrap();
        }
    }
}
