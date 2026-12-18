//! The zone tool (Room ribbon > Rect zone / Round zone): a drag on the table top draws a hole-free
//! zone; a drag on a zone moves it and a drag on its handles resizes it (rect: 4 corners and 4
//! edges, round: one radius handle). Rect edges snap to the gaps between holes and round centres
//! to holes; Alt drags free (1 mm). Every change is a [`ViewportEvent::ZoneChanged`]; the app
//! turns a whole drag into one undo step. While the tool is on, everything but the table is
//! faded (`ZoneDim`, read by picking and beams) and clicks do not select.

use bevy::{
    math::{DQuat, DVec2, DVec3},
    prelude::*,
    transform::TransformSystems,
};
use lab_core::holes::HoleSet;
use lab_core::{Document, PlatformId, ZoneShape, compute_holes};

use crate::camera::{Clicks, OrbitCamera, PointerState, camera_at, handle_input, to_camera_space};
use crate::gizmo::GizmoCapture;
use crate::host::{EventSender, PendingRequests, ViewportSize};
use crate::scene::{SceneIndex, from_render, to_render};
use crate::{FrameRequest, PointerButton, Tool, ViewportEvent, ViewportInput, ZoneKind};

/// Handle grab radius in physical px.
const HANDLE_PX: f32 = 10.0;
const ACCENT: Color = Color::srgb(10.0 / 255.0, 132.0 / 255.0, 1.0);
const OTHER: Color = Color::srgb(0.55, 0.58, 0.62);

/// The table being zoned while the zone tool is on (`None` otherwise). Changes only with the
/// tool, so systems can react to `is_changed`.
#[derive(Resource, Default, PartialEq)]
pub(crate) struct ZoneDim(pub Option<PlatformId>);

/// What a drag grabbed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    /// Draws a new zone from this (snapped) point.
    Draw(DVec2),
    /// Moves the zone; the pointer started here.
    Move(DVec2),
    /// Rect corner, as `ZoneShape::rect_corners` orders them.
    Corner(usize),
    /// Rect edge: 0 bottom (−y), 1 right (+x), 2 top (+y), 3 left (−x).
    Edge(usize),
    /// The round zone's radius handle.
    Radius,
}

#[derive(Clone, Copy, Debug)]
struct ZoneDrag {
    grip: Grip,
    index: usize,
    /// The zone at the press (`None` while drawing).
    start: Option<ZoneShape>,
    last: Option<ZoneShape>,
}

#[derive(Resource, Default)]
struct ZoneTool {
    on: Option<(PlatformId, ZoneKind)>,
    selected: Option<usize>,
    drag: Option<ZoneDrag>,
}

/// Snapping to a table's hole lattice (platform frame, mm); `None` drags free in 1 mm steps.
#[derive(Clone, Copy, Debug)]
struct Lattice {
    /// Any hole centre.
    origin: DVec2,
    pitch: DVec2,
}

impl Lattice {
    fn of(holes: &HoleSet) -> Lattice {
        Lattice { origin: holes.position(holes.first), pitch: holes.pitch }
    }
}

/// The nearest gap between holes (half a pitch off the hole rows): rect edges land there, so a
/// hole is either fully in or fully out.
fn gap(lattice: Option<Lattice>, v: DVec2) -> DVec2 {
    match lattice {
        Some(l) => {
            let o = l.origin + l.pitch / 2.0;
            o + ((v - o) / l.pitch).round() * l.pitch
        }
        None => v.round(),
    }
}

/// The nearest hole centre (round zone centres).
fn hole(lattice: Option<Lattice>, v: DVec2) -> DVec2 {
    match lattice {
        Some(l) => l.origin + ((v - l.origin) / l.pitch).round() * l.pitch,
        None => v.round(),
    }
}

/// Radius in half-pitch steps (at least one), or whole mm.
fn radius(lattice: Option<Lattice>, r: f64) -> f64 {
    match lattice {
        Some(l) => {
            let step = l.pitch.min_element() / 2.0;
            (r / step).round().max(1.0) * step
        }
        None => r.round().max(1.0),
    }
}

fn rect(a: DVec2, b: DVec2) -> Option<ZoneShape> {
    let (lo, hi) = (a.min(b), a.max(b));
    let size = hi - lo;
    (size.x > 0.0 && size.y > 0.0).then(|| ZoneShape::Rect { center: (lo + hi) / 2.0, size })
}

/// The zone for pointer point `p` (platform frame) during a drag with `grip`.
fn reshape(grip: Grip, start: Option<ZoneShape>, kind: ZoneKind, p: DVec2, lattice: Option<Lattice>) -> Option<ZoneShape> {
    match (grip, start) {
        (Grip::Draw(a), _) => match kind {
            ZoneKind::Rect => rect(a, gap(lattice, p)),
            ZoneKind::Round => Some(ZoneShape::Circle { center: a, radius: radius(lattice, p.distance(a)) }),
        },
        (Grip::Move(grab), Some(ZoneShape::Rect { center, size })) => {
            let lo = gap(lattice, center - size / 2.0 + (p - grab));
            Some(ZoneShape::Rect { center: lo + size / 2.0, size })
        }
        (Grip::Move(grab), Some(ZoneShape::Circle { center, radius })) => {
            Some(ZoneShape::Circle { center: hole(lattice, center + (p - grab)), radius })
        }
        (Grip::Corner(i), Some(shape @ ZoneShape::Rect { .. })) => {
            let opposite = shape.rect_corners()[(i + 2) % 4];
            rect(opposite, gap(lattice, p))
        }
        (Grip::Edge(i), Some(ZoneShape::Rect { center, size })) => {
            let (mut lo, mut hi) = (center - size / 2.0, center + size / 2.0);
            let q = gap(lattice, p);
            match i {
                0 => lo.y = q.y,
                1 => hi.x = q.x,
                2 => hi.y = q.y,
                _ => lo.x = q.x,
            }
            rect(lo, hi)
        }
        (Grip::Radius, Some(ZoneShape::Circle { center, .. })) => {
            Some(ZoneShape::Circle { center, radius: radius(lattice, p.distance(center)) })
        }
        _ => None,
    }
}

/// Handle points of a zone (platform frame) with their grips.
fn handles(shape: &ZoneShape) -> Vec<(DVec2, Grip)> {
    match *shape {
        ZoneShape::Rect { .. } => {
            let c = shape.rect_corners();
            let corners = (0..4).map(|i| (c[i], Grip::Corner(i)));
            let edges = (0..4).map(|i| ((c[i] + c[(i + 1) % 4]) / 2.0, Grip::Edge(i)));
            corners.chain(edges).collect()
        }
        ZoneShape::Circle { center, radius } => vec![(center + DVec2::X * radius, Grip::Radius)],
    }
}

/// What a press at `p` grabs: a handle of the selected zone within `tol` mm, else a zone under
/// the pointer (topmost first), else nothing (`None`: draw a new zone).
fn grab(zones: &[ZoneShape], selected: Option<usize>, p: DVec2, tol: f64) -> Option<(usize, Grip)> {
    if let Some(i) = selected
        && let Some(shape) = zones.get(i)
        && let Some((_, g)) = handles(shape).into_iter().find(|(h, _)| h.distance(p) <= tol)
    {
        return Some((i, g));
    }
    zones.iter().enumerate().rev().find(|(_, z)| z.distance(p) <= 0.0).map(|(i, _)| (i, Grip::Move(p)))
}

fn shapes(doc: &Document, pid: PlatformId) -> Vec<ZoneShape> {
    doc.platform(pid)
        .and_then(|p| p.hole_grid.as_ref())
        .map(|g| g.exclusions.iter().map(|z| z.shape).collect())
        .unwrap_or_default()
}

/// Platform frame ↔ room frame on the top surface.
#[derive(Clone, Copy)]
struct Top {
    origin: DVec3,
    angle: f64,
}

impl Top {
    fn of(doc: &Document, pid: PlatformId) -> Option<Top> {
        doc.platform_pose(pid).map(|(origin, angle)| Top { origin, angle })
    }

    fn room(self, p: DVec2) -> DVec3 {
        self.origin + DQuat::from_rotation_z(self.angle) * p.extend(0.0)
    }

    /// Where a render-space ray meets the top surface, in the platform frame.
    fn local(self, ray: Ray3d) -> Option<DVec2> {
        let (o, d) = (from_render(ray.origin), from_render(ray.origin + *ray.direction) - from_render(ray.origin));
        if d.z.abs() < 1e-12 {
            return None;
        }
        let t = (self.origin.z - o.z) / d.z;
        (t > 0.0).then(|| (DQuat::from_rotation_z(-self.angle) * (o + d * t - self.origin)).truncate())
    }
}

pub(crate) struct ZonePlugin;

impl Plugin for ZonePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ZoneTool>()
            .init_resource::<ZoneDim>()
            .add_systems(
                Update,
                (
                    zone_input.before(handle_input),
                    eat_clicks.after(handle_input).before(crate::picking::pick),
                    draw_zones.after(zone_input),
                ),
            )
            .add_systems(PostUpdate, send_anchor.after(TransformSystems::Propagate));
    }
}

#[allow(clippy::too_many_arguments)]
fn zone_input(
    pending: Res<PendingRequests>,
    pointer: Res<PointerState>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    mut tool: ResMut<ZoneTool>,
    mut dim: ResMut<ZoneDim>,
    mut capture: ResMut<GizmoCapture>,
    (index, events, full): (Res<SceneIndex>, Res<EventSender>, Res<ViewportSize>),
) {
    for request in &pending.0 {
        match request {
            FrameRequest::SetTool(t) => {
                *tool = ZoneTool { on: match *t { Tool::Zone { platform, kind } => Some((platform, kind)), _ => None }, ..default() };
                dim.set_if_neq(ZoneDim(tool.on.map(|(p, _)| p)));
            }
            FrameRequest::LoadDocument(_) => {
                tool.drag = None;
                tool.selected = None;
            }
            FrameRequest::Input(input) => {
                let Some((pid, kind)) = tool.on else { continue };
                let Some(doc) = &index.snapshot else { continue };
                let Some(top) = Top::of(doc, pid) else { continue };
                let anchor = match *input {
                    ViewportInput::PointerDown { pos, .. } => pos,
                    _ => pointer.press_start().unwrap_or_default(),
                };
                let Some(((), camera, camera_transform, _)) = camera_at(cameras.iter().map(|(c, t)| ((), c, t)), &full, anchor) else {
                    continue;
                };
                let at = |pos: Vec2| {
                    let ray = camera.viewport_to_world(camera_transform, to_camera_space(camera, &full, pos)).ok()?;
                    top.local(ray)
                };
                let lattice = doc.platform(pid).and_then(|p| compute_holes(p).ok()).map(|h| Lattice::of(&h));
                match *input {
                    ViewportInput::PointerDown { button: PointerButton::Left, pos, mods } => {
                        let Some(p) = at(pos) else { continue };
                        let Some(platform) = doc.platform(pid) else { continue };
                        let (lo, hi) = platform.outline.bounds();
                        if p.cmplt(lo).any() || p.cmpgt(hi).any() {
                            continue; // off the table: the camera gets the press
                        }
                        // Handle tolerance: HANDLE_PX at this zoom, in mm.
                        let px_per_mm = (|| {
                            let s = |q: DVec2| camera.world_to_viewport(camera_transform, to_render(top.room(q))).ok();
                            Some(s(p + DVec2::X)?.distance(s(p)?) * full.0.x.max(1.0) / camera.logical_target_size()?.x.max(1.0))
                        })()
                        .unwrap_or(1.0)
                        .max(1e-3);
                        let tol = f64::from(HANDLE_PX / px_per_mm);
                        let zones = shapes(doc, pid);
                        let lat = (!mods.alt).then_some(lattice).flatten();
                        let (i, grip) = match grab(&zones, tool.selected, p, tol) {
                            Some(hit) => hit,
                            None if zones.len() >= lab_core::limits::MAX_ZONES => {
                                events.send(ViewportEvent::SceneError(format!(
                                    "A table can have at most {} zones.",
                                    lab_core::limits::MAX_ZONES
                                )));
                                continue;
                            }
                            None => {
                                let a = match kind {
                                    ZoneKind::Rect => gap(lat, p),
                                    ZoneKind::Round => hole(lat, p),
                                };
                                (zones.len(), Grip::Draw(a))
                            }
                        };
                        let selected = (!matches!(grip, Grip::Draw(_))).then_some(i);
                        if tool.selected != selected {
                            tool.selected = selected;
                            events.send(ViewportEvent::ZoneSelected(selected));
                        }
                        tool.drag = Some(ZoneDrag { grip, index: i, start: zones.get(i).copied(), last: None });
                        *capture = GizmoCapture(true, false);
                    }
                    ViewportInput::PointerMove { pos, mods } => {
                        let Some(drag) = tool.drag else { continue };
                        let Some(p) = at(pos) else { continue };
                        let lat = (!mods.alt).then_some(lattice).flatten();
                        let Some(shape) = reshape(drag.grip, drag.start, kind, p, lat) else { continue };
                        if drag.last != Some(shape) && !(drag.last.is_none() && drag.start == Some(shape)) {
                            events.send(ViewportEvent::ZoneChanged { platform: pid, index: drag.index, shape, done: false });
                            if let Some(d) = tool.drag.as_mut() {
                                d.last = Some(shape);
                            }
                        }
                    }
                    ViewportInput::PointerUp { button: PointerButton::Left, .. } => {
                        let Some(drag) = tool.drag.take() else { continue };
                        let Some(shape) = drag.last else { continue };
                        events.send(ViewportEvent::ZoneChanged { platform: pid, index: drag.index, shape, done: true });
                        if tool.selected != Some(drag.index) {
                            tool.selected = Some(drag.index);
                            events.send(ViewportEvent::ZoneSelected(tool.selected));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Clicks do not select while zoning (the zone tool used the press).
fn eat_clicks(tool: Res<ZoneTool>, mut clicks: ResMut<Clicks>) {
    if tool.on.is_some() {
        clicks.0.clear();
    }
}

fn draw_zones(
    tool: Res<ZoneTool>,
    index: Res<SceneIndex>,
    mut gizmos: Gizmos<crate::gizmo::OnTop>,
    capturing: Res<crate::export::Capturing>,
    camera: Query<&Projection, (With<OrbitCamera>, Without<crate::camera::TopPane>)>,
) {
    let (Some((pid, _)), Some(doc), false) = (tool.on, &index.snapshot, capturing.0) else { return };
    let Some(top) = Top::of(doc, pid) else { return };
    let at = |p: DVec2| to_render(top.room(p));
    // Handle size: about 0.5 % of the view height in Top, else a few mm.
    let dot = match camera.single() {
        Ok(Projection::Orthographic(o)) => o.area.height() * 0.005,
        _ => 3.0 * crate::scene::MM,
    };
    let flat = |c: Vec3| Isometry3d::new(c, Quat::from_rotation_arc(Vec3::Z, Vec3::Y));
    for (i, shape) in shapes(doc, pid).iter().enumerate() {
        let color = if tool.selected == Some(i) { ACCENT } else { OTHER };
        match *shape {
            ZoneShape::Rect { .. } => {
                let c = shape.rect_corners();
                for k in 0..4 {
                    gizmos.line(at(c[k]), at(c[(k + 1) % 4]), color);
                }
            }
            ZoneShape::Circle { center, radius } => {
                gizmos.circle(flat(at(center)), radius as f32 * crate::scene::MM, color);
            }
        }
        if tool.selected == Some(i) {
            for (h, _) in handles(shape) {
                gizmos.rect(flat(at(h)), Vec2::splat(dot * 2.0), ACCENT);
            }
        }
    }
}

/// Projects the middle below the selected zone for the size readout.
fn send_anchor(
    tool: Res<ZoneTool>,
    index: Res<SceneIndex>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    full: Res<ViewportSize>,
    events: Res<EventSender>,
    mut last: Local<Option<Vec2>>,
) {
    let point = (|| {
        let (pid, _) = tool.on?;
        let doc = index.snapshot.as_ref()?;
        let shape = *shapes(doc, pid).get(tool.selected?)?;
        let below = match shape {
            ZoneShape::Rect { center, size } => center - DVec2::Y * size.y / 2.0,
            ZoneShape::Circle { center, radius } => center - DVec2::Y * radius,
        };
        Some(Top::of(doc, pid)?.room(below))
    })();
    let anchor = point.and_then(|p| {
        cameras.iter().filter(|(c, _)| c.is_active).find_map(|(camera, transform)| {
            let size = camera.logical_target_size()?;
            let scale = if full.0.x > 0.0 && full.0.y > 0.0 { full.0 / size } else { Vec2::ONE };
            Some(camera.world_to_viewport(transform, to_render(p)).ok()? * scale)
        })
    });
    let moved = match (anchor, *last) {
        (Some(a), Some(b)) => a.distance(b) > 0.5,
        (a, b) => a.is_some() != b.is_some(),
    };
    if moved {
        *last = anchor;
        events.send(ViewportEvent::ZoneAnchor(anchor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Option<Lattice> = Some(Lattice { origin: DVec2::new(12.5, 12.5), pitch: DVec2::new(25.0, 25.0) });

    fn v(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    /// A rect drawn corner to corner lands its edges in the gaps between holes; Alt is free.
    #[test]
    fn drawing_a_rect_snaps_edges_between_holes() {
        let a = gap(L, v(3.0, -4.0));
        assert_eq!(a, v(0.0, 0.0));
        let z = reshape(Grip::Draw(a), None, ZoneKind::Rect, v(96.0, 52.0), L).unwrap();
        assert_eq!(z, ZoneShape::Rect { center: v(50.0, 25.0), size: v(100.0, 50.0) });
        let free = reshape(Grip::Draw(gap(None, v(0.4, 0.0))), None, ZoneKind::Rect, v(96.2, 52.0), None).unwrap();
        assert_eq!(free, ZoneShape::Rect { center: v(48.0, 26.0), size: v(96.0, 52.0) });
        // A drag that has not left the start gap draws nothing yet.
        assert_eq!(reshape(Grip::Draw(a), None, ZoneKind::Rect, v(5.0, 5.0), L), None);
    }

    /// A round zone is centred on a hole, its radius in half-pitch steps.
    #[test]
    fn drawing_a_round_zone_centres_on_a_hole() {
        let c = hole(L, v(14.0, 10.0));
        assert_eq!(c, v(12.5, 12.5));
        let z = reshape(Grip::Draw(c), None, ZoneKind::Round, c + v(40.0, 0.0), L).unwrap();
        assert_eq!(z, ZoneShape::Circle { center: c, radius: 37.5 });
        let z = reshape(Grip::Radius, Some(z), ZoneKind::Round, c + v(0.0, 2.0), L).unwrap();
        assert_eq!(z, ZoneShape::Circle { center: c, radius: 12.5 }, "never below one step");
    }

    /// Corners keep the opposite corner, edges move one side, a move keeps the size.
    #[test]
    fn handles_resize_and_the_body_moves() {
        let z = ZoneShape::Rect { center: v(50.0, 25.0), size: v(100.0, 50.0) };
        // Corner 2 is (+x, +y); dragged to (150, 75).
        assert_eq!(reshape(Grip::Corner(2), Some(z), ZoneKind::Rect, v(148.0, 77.0), L), Some(ZoneShape::Rect { center: v(75.0, 37.5), size: v(150.0, 75.0) }));
        // Left edge to x = −25.
        assert_eq!(reshape(Grip::Edge(3), Some(z), ZoneKind::Rect, v(-27.0, 999.0), L), Some(ZoneShape::Rect { center: v(37.5, 25.0), size: v(125.0, 50.0) }));
        // Moved by about one pitch right: one gap over.
        assert_eq!(reshape(Grip::Move(v(10.0, 10.0)), Some(z), ZoneKind::Rect, v(33.0, 12.0), L), Some(ZoneShape::Rect { center: v(75.0, 25.0), size: v(100.0, 50.0) }));
        // An edge dragged past its opposite edge flips instead of going negative.
        assert_eq!(reshape(Grip::Edge(1), Some(z), ZoneKind::Rect, v(-50.0, 0.0), L), Some(ZoneShape::Rect { center: v(-25.0, 25.0), size: v(50.0, 50.0) }));
    }

    /// A press grabs the selected zone's handles first, then any zone under the pointer.
    #[test]
    fn presses_grab_handles_then_zones() {
        let zones = [ZoneShape::Rect { center: v(50.0, 25.0), size: v(100.0, 50.0) }, ZoneShape::Circle { center: v(300.0, 0.0), radius: 40.0 }];
        assert_eq!(grab(&zones, Some(0), v(101.0, 51.0), 3.0), Some((0, Grip::Corner(2))));
        assert_eq!(grab(&zones, Some(0), v(50.0, -1.0), 3.0), Some((0, Grip::Edge(0))));
        assert_eq!(grab(&zones, None, v(101.0, 51.0), 3.0), None, "handles only on the selected zone");
        assert_eq!(grab(&zones, None, v(310.0, 5.0), 3.0), Some((1, Grip::Move(v(310.0, 5.0)))));
        assert_eq!(grab(&zones, Some(1), v(340.0, 0.0), 3.0), Some((1, Grip::Radius)));
        assert_eq!(grab(&zones, None, v(200.0, 200.0), 3.0), None);
    }
}
