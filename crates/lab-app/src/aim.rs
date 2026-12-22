//! Aim Mirror: turn a mirror (with the mount set it sits in) about the vertical so the beam it
//! reflects hits a target. A mirror locked to its mount turns with the nearest part under it that
//! its constraints let turn, as in the lab: the mount on its post, or the post in its holder. One
//! command on that part, so one undo step.

use lab_core::glam::{DQuat, DVec3};
use lab_core::part::PartDef;
use lab_core::{Attach, Command, Document, Node, NodeId, Parent};
use lab_optics::PortKind;

/// A turned mirror: the command that does it and a one-line summary for the toast.
#[derive(Debug)]
pub struct Aim {
    pub command: Command,
    pub label: String,
    pub message: String,
}

/// Where the reflected beam should go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// An optic (its first optical port) or any other part (its origin).
    Node(NodeId),
    /// A world point, mm: a hole centre or anywhere else.
    Point(DVec3),
}

/// Turns are repeated because the mirror pivots about its mount origin, which moves the spot the
/// beam hits; each pass lands closer. Done when the reflected beam passes within [`TOLERANCE_MM`].
const MAX_ROUNDS: usize = 30;
const TOLERANCE_MM: f64 = 0.01;
/// An axis this near to upright (its sideways part, about 0.06°) counts as vertical.
const UPRIGHT: f64 = 1e-3;
/// A vertical miss over this is mentioned: a mirror that only turns flat cannot fix it.
const HEIGHT_NOTE_MM: f64 = 1.0;

fn point_of(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>, target: Target) -> Option<DVec3> {
    match target {
        Target::Point(p) => Some(p),
        Target::Node(id) => {
            let (_, ports) = lab_optics::scene(doc, part);
            ports
                .iter()
                .find(|p| p.node == id)
                .map(|p| p.origin)
                .or_else(|| lab_optics::world_pose(doc, id).map(|pose| pose.translation))
        }
    }
}

/// Wraps an angle to (-π/2, π/2]: a mirror reflects the same from either side.
fn half_turn(a: f64) -> f64 {
    let a = a.rem_euclid(std::f64::consts::PI);
    if a > std::f64::consts::FRAC_PI_2 { a - std::f64::consts::PI } else { a }
}

/// The part to turn, and how: its parent's rotation in the room, and the vertical axis it turns
/// about in the parent's frame (`None`: about its own origin, which stays where it is).
struct Turn<'a> {
    node: &'a Node,
    parent: DQuat,
    about: Option<DVec3>,
}

/// The part nearest to `mirror` in its stack that can turn about the vertical.
fn turning_part<'a>(doc: &'a Document, mirror: &Node) -> Result<Turn<'a>, String> {
    let gone = || "That mirror is not in the project.".to_string();
    let mut id = mirror.id;
    loop {
        let node = doc.node(crate::views::set_root(doc, id)).ok_or_else(gone)?;
        let parent = lab_mates::constraints::world_pose(doc, node.parent).ok_or_else(gone)?.1;
        let about = match &node.attach {
            Attach::Joint(_) => return Err("This mirror is moved through a joint; use the joint to aim it.".into()),
            Attach::Constrained { constraints } => {
                let turn = lab_mates::constraints::free_motion((node.position, node.rotation), constraints).turn;
                match (turn, node.parent) {
                    (Some((point, axis)), _) if (parent * axis).truncate().length() < UPRIGHT => Some(point),
                    (_, Parent::Node(under)) => {
                        id = under;
                        continue;
                    }
                    _ => {
                        return Err(format!("{} cannot turn: constraints hold it and everything it stands on. Free the turn of its mount or post, then aim again.", mirror.name));
                    }
                }
            }
            _ => None,
        };
        if node.locked {
            return Err(format!("{} is locked; unlock it to turn it.", node.name));
        }
        return Ok(Turn { node, parent, about });
    }
}

impl Turn<'_> {
    /// The command that puts the part at `pose`; a constrained part keeps its constraints.
    fn command(&self, (position, rotation): (DVec3, DQuat)) -> Command {
        let Node { id, parent, attach, .. } = self.node;
        match attach {
            Attach::Constrained { .. } => Command::SetAttach { id: *id, parent: *parent, attach: attach.clone(), position, rotation },
            _ => Command::SetPlacement { id: *id, position, rotation },
        }
    }

    /// `pose` turned by `angle` (seen from above), as its constraints allow it.
    fn turned(&self, (position, rotation): (DVec3, DQuat), angle: f64) -> (DVec3, DQuat) {
        let turn = DQuat::from_axis_angle((self.parent.inverse() * DVec3::Z).normalize(), angle);
        let pose = (self.about.map_or(position, |c| c + turn * (position - c)), turn * rotation);
        match &self.node.attach {
            Attach::Constrained { constraints } => lab_mates::constraints::solve(pose, constraints),
            _ => pose,
        }
    }
}

/// Turns `mirror`'s set (or, when constraints hold it, what it stands on) about the vertical until
/// its reflection (of the first beam that hits it) passes within [`TOLERANCE_MM`] of `target`. If
/// that is not reached in [`MAX_ROUNDS`] passes, nothing is changed and the error says so.
pub fn aim_mirror(
    doc: &Document,
    part: &dyn Fn(&str) -> Option<PartDef>,
    mirror: NodeId,
    target: Target,
) -> Result<Aim, String> {
    aim_within(doc, part, mirror, target, MAX_ROUNDS)
}

fn aim_within(
    doc: &Document,
    part: &dyn Fn(&str) -> Option<PartDef>,
    mirror: NodeId,
    target: Target,
    max_rounds: usize,
) -> Result<Aim, String> {
    let mirror_node = doc.node(mirror).ok_or("That mirror is not in the project.")?;
    let name = mirror_node.name.clone();
    if matches!(target, Target::Node(t) if t == mirror) {
        return Err("Pick a target other than the mirror itself.".into());
    }
    if mirror_node.locked {
        return Err(format!("{name} is locked; unlock it to turn it."));
    }
    let turn = turning_part(doc, mirror_node)?;
    let mut d = doc.clone();
    let mut pose = (turn.node.position, turn.node.rotation);
    let (mut miss, mut total, mut converged) = (0.0, 0.0, false);
    for round in 0..=max_rounds {
        let (_, ports) = lab_optics::scene(&d, part);
        let trace = lab_optics::trace_document(&d, part);
        let Some(i) = trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == mirror)) else {
            return Err(match round {
                0 => format!("No beam reaches {name}."),
                _ => format!("Turning {name} takes it out of the beam before it points at the target. Nothing was changed."),
            });
        };
        let port = ports
            .iter()
            .find(|p| p.node == mirror && matches!(p.kind, PortKind::Mirror | PortKind::Dichroic))
            .ok_or_else(|| format!("{name} is not a mirror."))?;
        let s = &trace.segments[i];
        let (din, p) = ((s.end - s.start).normalize(), s.end);
        let to = point_of(&d, part, target).ok_or("The target is not in the project.")? - p;
        let flat = |v: DVec3| v.truncate().try_normalize();
        let (Some(i_h), Some(o_h)) = (flat(din), flat(to)) else {
            return Err("The beam or the target is straight above the mirror; there is no turn to make.".into());
        };
        let Some(n_h) = (i_h - o_h).try_normalize() else {
            return Err("The target is straight ahead of the mirror; the beam would not turn.".into());
        };
        let current = port.normal.truncate().try_normalize().ok_or(format!("{name} faces up or down; it cannot be turned flat."))?;
        let delta = half_turn(n_h.y.atan2(n_h.x) - current.y.atan2(current.x));
        // The vertical miss with the mirror as it is now.
        miss = {
            let ref_out = reflect(din, port.normal);
            let run = to.truncate().length();
            let h = ref_out.truncate().length();
            if h > 1e-9 { p.z + ref_out.z / h * run - (p.z + to.z) } else { f64::INFINITY }
        };
        // How far the beam as reflected now passes from the target, seen from above.
        let out_h = flat(reflect(din, port.normal));
        let miss_h = match out_h {
            Some(o) if o.dot(to.truncate()) > 0.0 => o.perp_dot(to.truncate()).abs(),
            _ => to.truncate().length().max(TOLERANCE_MM * 2.0),
        };
        if miss_h < TOLERANCE_MM {
            converged = true;
            break;
        }
        if round == max_rounds {
            break;
        }
        total += delta;
        // What the constraints leave of the turn is what the next pass measures.
        pose = turn.turned(pose, delta);
        turn.command(pose).apply(&mut d).map_err(|e| format!("Could not turn {name}: {e:?}"))?;
    }
    if !converged {
        return Err(format!(
            "Could not aim {name} within {TOLERANCE_MM} mm in {max_rounds} turns; the target is too close to the beam's line or the mirror pivots too far off the beam. Nothing was changed."
        ));
    }
    let turned = total.to_degrees();
    let mut message = format!("Turned {name} by {turned:.2}° to aim at the target.");
    if turn.node.id != crate::views::set_root(doc, mirror) {
        message += &format!(" It is locked to its mount, so {} turned with it.", turn.node.name);
    }
    if matches!(target, Target::Node(_)) && miss.abs() > HEIGHT_NOTE_MM {
        let side = if miss > 0.0 { "above" } else { "below" };
        message += &format!(" The beam still passes {:.1} mm {side} it; the mirror only turns flat.", miss.abs());
    }
    Ok(Aim { command: turn.command(pose), label: format!("Aim {name}"), message })
}

/// `d` reflected in a plane with normal `n`.
fn reflect(d: DVec3, n: DVec3) -> DVec3 {
    d - 2.0 * d.dot(n) * n
}

#[cfg(test)]
mod tests {
    use lab_catalog::Catalog;
    use lab_core::History;
    use lab_core::glam::DQuat;

    use super::*;

    fn id(doc: &Document, name: &str) -> NodeId {
        doc.nodes.iter().find(|n| n.name.starts_with(name) && !n.name.contains('·')).unwrap().id
    }

    /// The demo's M1 turned off its mark sends the beam astray; aiming it at M2 brings it back.
    #[test]
    fn aiming_a_turned_mirror_hits_the_target_again() {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let mut doc = lab_core::sample::demo_document();
        let (m1, m2) = (id(&doc, "M1"), id(&doc, "M2"));
        let root = crate::views::set_root(&doc, m1);
        let n = doc.node(root).unwrap().clone();
        let turned = Command::SetPlacement { id: root, position: n.position, rotation: DQuat::from_rotation_z(0.05) * n.rotation };
        History::default().execute(&mut doc, turned).unwrap();
        let aim = aim_mirror(&doc, &part, m1, Target::Node(m2)).unwrap();
        History::default().execute(&mut doc, aim.command).unwrap();
        let trace = lab_optics::trace_document(&doc, &part);
        assert!(trace.radius_at(m2).is_some(), "M2 not hit after aiming: {}", aim.message);
    }

    /// The horizontal distance from `target` to the beam leaving `m1`, after applying the aim.
    fn miss_after(target: lab_core::glam::DVec2, rounds: usize) -> Result<f64, String> {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let mut doc = lab_core::sample::demo_document();
        let m1 = id(&doc, "M1");
        let aim = aim_within(&doc, &part, m1, Target::Point(DVec3::new(target.x, target.y, 800.0)), rounds)?;
        History::default().execute(&mut doc, aim.command).unwrap();
        let trace = lab_optics::trace_document(&doc, &part);
        let i = trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == m1)).unwrap();
        let out = &trace.segments[i + 1];
        let d = (out.end - out.start).truncate().normalize();
        Ok(d.perp_dot(target - out.start.truncate()).abs())
    }

    #[test]
    fn large_offsets_still_land_within_the_tolerance() {
        // Targets far from where the mirror points now, so the pivot drift is large.
        for (x, y) in [(-400.0, 300.0), (300.0, -250.0), (-500.0, -100.0), (120.0, 900.0), (-60.0, 450.0)] {
            let miss = miss_after(lab_core::glam::DVec2::new(x, y), MAX_ROUNDS).unwrap_or_else(|e| panic!("({x}, {y}): {e}"));
            assert!(miss < TOLERANCE_MM * 1.5, "({x}, {y}) missed by {miss} mm");
        }
    }

    #[test]
    fn an_aim_that_does_not_converge_is_an_error_and_changes_nothing() {
        let err = miss_after(lab_core::glam::DVec2::new(-400.0, 300.0), 0).unwrap_err();
        assert!(err.contains("Could not aim") && err.contains("Nothing was changed"), "{err}");
    }

    #[test]
    fn refuses_a_non_mirror_and_the_mirror_as_its_own_target() {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let doc = lab_core::sample::demo_document();
        let (m1, l1) = (id(&doc, "M1"), id(&doc, "L1"));
        assert!(aim_mirror(&doc, &part, m1, Target::Node(m1)).is_err());
        assert!(aim_mirror(&doc, &part, l1, Target::Node(m1)).is_err());
    }

    /// Holds `id` on its parent, where it is, by an axis along `dir` (part frame) through `at` and a face across it.
    fn constrain(doc: &mut Document, id: NodeId, at: DVec3, dir: DVec3, lock_rotation: bool) {
        use lab_core::part::Feature;
        use lab_core::{Constraint, ConstraintKind};
        let n = doc.node_mut(id).unwrap();
        let (p, q) = (n.position + n.rotation * at, n.rotation * dir);
        let hold = |kind, child, parent| Constraint { kind, child, parent, offset: 0.0, angle: 0.0, flip: false, lock_rotation: false };
        let axis = |origin, dir| Feature::Axis { origin, dir, radius: 3.0, hole: false };
        let round = Constraint { lock_rotation, ..hold(ConstraintKind::Concentric, axis(at, dir), axis(p, q)) };
        let face = hold(ConstraintKind::Flush, Feature::Plane { origin: at, normal: dir }, Feature::Plane { origin: p, normal: q });
        n.attach = Attach::Constrained { constraints: vec![round, face] };
    }

    /// The demo with M1 bolted into its mount (it can only spin in it), the mount free to turn about
    /// the post unless `tight`: (project, mirror, mount).
    fn demo_with_a_locked_mirror(tight: bool) -> (Document, NodeId, NodeId) {
        let mut doc = lab_core::sample::demo_document();
        let m1 = id(&doc, "M1");
        let mirror = doc.node(m1).unwrap().clone();
        let offset = DVec3::new(0.0, 3.0, 0.0);
        let (post, mount) = (NodeId(doc.next_free_id()), NodeId(doc.next_free_id() + 1));
        let hardware = |id, name: &str, parent, position, rotation| lab_core::Node {
            id,
            name: name.into(),
            part: String::new(),
            shape: lab_core::Shape::Box { size: DVec3::ONE },
            params: Default::default(),
            parent,
            attach: Attach::Free,
            position,
            rotation,
            ..mirror.clone()
        };
        doc.nodes.push(hardware(post, "Post", mirror.parent, mirror.position - mirror.rotation * offset, mirror.rotation));
        doc.nodes.push(hardware(mount, "Mount", lab_core::Parent::Node(post), DVec3::ZERO, DQuat::IDENTITY));
        let n = doc.node_mut(m1).unwrap();
        (n.parent, n.position, n.rotation) = (lab_core::Parent::Node(mount), offset, DQuat::IDENTITY);
        constrain(&mut doc, m1, DVec3::ZERO, DVec3::Y, false);
        // The pivot is off the mount's own origin.
        constrain(&mut doc, mount, DVec3::new(2.0, -1.0, 0.0), DVec3::Z, tight);
        if tight {
            constrain(&mut doc, post, DVec3::ZERO, DVec3::Z, true);
        }
        (doc, m1, mount)
    }

    /// A mirror locked to its mount cannot turn in it, so the mount turns on its post: the beam
    /// lands on the target, every lock still holds, and nothing else moves.
    #[test]
    fn a_mirror_locked_to_its_mount_turns_with_the_mount() {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let (original, m1, mount) = demo_with_a_locked_mirror(false);
        for (x, y) in [(150.0, 220.0), (-400.0, 300.0), (-500.0, -100.0)] {
            let mut doc = original.clone();
            let target = lab_core::glam::DVec2::new(x, y);
            let aim = aim_mirror(&doc, &part, m1, Target::Point(target.extend(800.0))).unwrap_or_else(|e| panic!("({x}, {y}): {e}"));
            assert!(aim.message.contains("Mount turned with it"), "{}", aim.message);
            let mut history = History::default();
            history.execute(&mut doc, aim.command).unwrap();
            let trace = lab_optics::trace_document(&doc, &part);
            let i = trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == m1)).unwrap();
            let out = &trace.segments[i + 1];
            let miss = (out.end - out.start).truncate().normalize().perp_dot(target - out.start.truncate()).abs();
            assert!(miss < TOLERANCE_MM * 1.5, "({x}, {y}) missed by {miss} mm: {}", aim.message);
            let changed: Vec<NodeId> = doc.nodes.iter().filter(|n| original.node(n.id) != Some(*n)).map(|n| n.id).collect();
            assert_eq!(changed, [mount]);
            let n = doc.node(mount).unwrap();
            assert_eq!(n.attach, original.node(mount).unwrap().attach);
            let Attach::Constrained { constraints } = &n.attach else { panic!() };
            let held = lab_mates::constraints::solve((n.position, n.rotation), constraints);
            assert!(held.0.distance(n.position) < 1e-5 && held.1.angle_between(n.rotation) < 1e-5);
            assert!(history.undo(&mut doc).unwrap().is_ok() && doc.content_eq(&original));
        }
        // A target almost straight on would turn the mirror edge-on, beside the beam: said as such.
        let error = aim_mirror(&original, &part, m1, Target::Point(DVec3::new(300.0, -250.0, 800.0))).unwrap_err();
        assert!(error.contains("out of the beam"), "{error}");
    }

    /// Nothing in the stack can turn: that is said, instead of a turn that did not happen.
    #[test]
    fn a_stack_locked_all_the_way_down_is_an_error() {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let (doc, m1, mount) = demo_with_a_locked_mirror(true);
        let target = Target::Point(DVec3::new(150.0, 220.0, 800.0));
        let error = aim_mirror(&doc, &part, m1, target).unwrap_err();
        assert!(error.contains("cannot turn"), "{error}");
        // A mount that could turn but is locked by the user is named.
        let (mut doc, ..) = demo_with_a_locked_mirror(false);
        doc.node_mut(mount).unwrap().locked = true;
        let error = aim_mirror(&doc, &part, m1, target).unwrap_err();
        assert!(error.contains(&doc.node(mount).unwrap().name) && error.contains("unlock"), "{error}");
    }

    #[test]
    fn half_turn_wraps_to_a_quarter_either_side() {
        assert!((half_turn(3.0 * std::f64::consts::FRAC_PI_4) + std::f64::consts::FRAC_PI_4).abs() < 1e-12);
        assert!(half_turn(0.1) - 0.1 < 1e-12);
    }

    #[test]
    fn aiming_at_a_hole_point_aims_and_undoes_in_one_step() {
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let original = lab_core::sample::demo_document();
        let mut doc = original.clone();
        let m1 = id(&doc, "M1");
        let target_xy = lab_core::glam::DVec2::new(150.0, 220.0);
        let hole = Target::Point(DVec3::new(target_xy.x, target_xy.y, 800.0));
        let aim = aim_mirror(&doc, &part, m1, hole).unwrap();
        assert!(!aim.message.contains("only turns flat"), "{}", aim.message);
        let mut history = History::default();
        history.execute(&mut doc, aim.command).unwrap();
        let trace = lab_optics::trace_document(&doc, &part);
        let i = trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == m1)).unwrap();
        let out = &trace.segments[i + 1];
        let d = (out.end - out.start).truncate().normalize();
        let t = (target_xy - out.start.truncate()).dot(d);
        let closest = out.start.truncate() + d * t;
        assert!(closest.distance(target_xy) < 0.01, "beam missed hole XY: {closest} vs {target_xy}");
        assert!(history.undo(&mut doc).unwrap().is_ok());
        assert!(doc.content_eq(&original), "aim undo did not restore original document in one step");
    }
}
