//! Aim Mirror: turn a mirror (with the mount set it sits in) about the vertical so the beam it
//! reflects hits a target. One `SetPlacement` of the set root, so one undo step.

use lab_core::glam::{DQuat, DVec3};
use lab_core::part::PartDef;
use lab_core::{Attach, Command, Document, NodeId};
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

/// Turns `mirror`'s set about the vertical through its own origin until its reflection (of the first
/// beam that hits it) passes within [`TOLERANCE_MM`] of `target`. If that is not reached in
/// [`MAX_ROUNDS`] passes, nothing is changed and the error says so.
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
    let root = crate::views::set_root(doc, mirror);
    let root_node = doc.node(root).ok_or("That mirror is not in the project.")?;
    if root_node.locked {
        return Err(format!("{} is locked; unlock it to turn it.", root_node.name));
    }
    if matches!(root_node.attach, Attach::Joint(_)) {
        return Err("This mirror is moved through a joint; use the joint to aim it.".into());
    }
    let mut d = doc.clone();
    let mut rotation = root_node.rotation;
    let (mut miss, mut total, mut converged) = (0.0, 0.0, false);
    for round in 0..=max_rounds {
        let (_, ports) = lab_optics::scene(&d, part);
        let trace = lab_optics::trace_document(&d, part);
        let Some(i) = trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == mirror)) else {
            return Err(format!("No beam reaches {name}."));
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
        rotation = DQuat::from_rotation_z(delta) * rotation;
        Command::SetPlacement { id: root, position: root_node.position, rotation }
            .apply(&mut d)
            .map_err(|e| format!("Could not turn {name}: {e:?}"))?;
    }
    if !converged {
        return Err(format!(
            "Could not aim {name} within {TOLERANCE_MM} mm in {max_rounds} turns; the target is too close to the beam's line or the mirror pivots too far off the beam. Nothing was changed."
        ));
    }
    let turned = total.to_degrees();
    let command = match &root_node.attach {
        Attach::Constrained { constraints } => {
            let (position, rotation) = lab_mates::constraints::solve((root_node.position, rotation), constraints);
            Command::SetAttach { id: root, parent: root_node.parent, attach: root_node.attach.clone(), position, rotation }
        }
        _ => Command::SetPlacement { id: root, position: root_node.position, rotation },
    };
    let mut message = format!("Turned {name} by {turned:.2}° to aim at the target.");
    if matches!(target, Target::Node(_)) && miss.abs() > HEIGHT_NOTE_MM {
        let side = if miss > 0.0 { "above" } else { "below" };
        message += &format!(" The beam still passes {:.1} mm {side} it; the mirror only turns flat.", miss.abs());
    }
    Ok(Aim { command, label: format!("Aim {name}"), message })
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
