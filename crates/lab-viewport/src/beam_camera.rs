//! The Beam Camera probe: with `Tool::BeamCamera` the pointer snaps to the nearest point on the
//! nearest drawn beam (3D and Top view) and the app shows that beam's cross-section; a click pins
//! the point. Pins live in the document (`Document::beam_pins`); this module only draws them and
//! reports where their numbers go. Also the beam-height tip: [`ViewportEvent::BeamHover`].

use bevy::{math::DVec3, prelude::*, transform::TransformSystems};

use crate::beams::Beams;
use crate::camera::{Clicks, OrbitCamera, PointerState, camera_at, handle_input};
use crate::host::{EventSender, PendingRequests, ViewportSize};
use crate::picking::pick;
use crate::scene::{SceneIndex, to_render};
use crate::{FrameRequest, Tool, ViewportEvent, ViewportInput};

/// How near (physical px) the pointer must be to a beam for the probe to snap to it.
const SNAP_PX: f32 = 24.0;
/// How close the pointer must be to a beam to read its height.
const HOVER_PX: f32 = 6.0;
const PROBE_COLOR: Color = Color::srgb(10.0 / 255.0, 132.0 / 255.0, 1.0);
const PIN_COLOR: Color = Color::srgb(1.0, 159.0 / 255.0, 10.0 / 255.0);

#[derive(Resource, Default)]
pub(crate) struct BeamCamera {
    active: bool,
    /// The connector wizard inspects a part: its clicks go to the wizard.
    inspecting: bool,
    /// The probe point on a beam; kept when the pointer leaves the view, so the panel's Pin
    /// button can pin it.
    hover: Option<DVec3>,
}

/// The Beam profile dock's path in the setup view and its plot's hover point.
#[derive(Resource, Default)]
struct PathOutline {
    selected: Vec<(DVec3, DVec3)>,
    preview: Vec<(DVec3, DVec3)>,
    probe: Option<DVec3>,
}

/// The shown path: a wide yellow line on top of the beam.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct PathSelected;

/// The path under the pointer in the path menu: the same, dashed.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct PathPreview;

const OUTLINE_COLOR: Color = Color::srgba(1.0, 0.84, 0.04, 0.55);

pub(crate) struct BeamCameraPlugin;

impl Plugin for BeamCameraPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BeamCamera>()
            .init_resource::<PathOutline>()
            .init_gizmo_group::<PathSelected>()
            .init_gizmo_group::<PathPreview>()
            .add_systems(Startup, |mut store: ResMut<GizmoConfigStore>| {
                let selected = store.config_mut::<PathSelected>().0;
                selected.depth_bias = -1.0;
                selected.line.width = 7.0;
                let preview = store.config_mut::<PathPreview>().0;
                preview.depth_bias = -1.0;
                preview.line.width = 5.0;
                preview.line.style = GizmoLineStyle::Dashed { gap_scale: 2.0, line_scale: 3.0 };
            })
            .add_systems(
                Update,
                (
                    camera_input.after(handle_input).before(pick),
                    beam_hover.after(handle_input),
                    draw_beam_camera.after(camera_input),
                    draw_path_outline,
                ),
            )
            .add_systems(PostUpdate, send_pin_marks.after(TransformSystems::Propagate));
    }
}

fn draw_path_outline(
    pending: Res<PendingRequests>,
    mut outline: ResMut<PathOutline>,
    mut selected: Gizmos<PathSelected>,
    mut preview: Gizmos<PathPreview>,
    mut probe: Gizmos<crate::gizmo::OnTop>,
    capturing: Res<crate::export::Capturing>,
    camera: Query<(&GlobalTransform, &Projection), (With<OrbitCamera>, Without<crate::camera::TopPane>)>,
) {
    for request in &pending.0 {
        match request {
            FrameRequest::BeamPathOutline(s, p) => {
                outline.selected = s.clone();
                outline.preview = p.clone();
            }
            FrameRequest::ProfileProbe(p) => outline.probe = *p,
            _ => {}
        }
    }
    if capturing.0 {
        return;
    }
    for &(a, b) in &outline.selected {
        selected.line(to_render(a), to_render(b), OUTLINE_COLOR);
    }
    for &(a, b) in &outline.preview {
        preview.line(to_render(a), to_render(b), OUTLINE_COLOR);
    }
    if let Some(h) = outline.probe {
        let p = to_render(h);
        let k = match camera.single().ok() {
            Some((t, Projection::Perspective(pp))) => t.translation().distance(p) * (pp.fov / 2.0).tan() * 2.0,
            Some((_, Projection::Orthographic(o))) => o.area.height(),
            _ => 0.3,
        };
        probe.sphere(Isometry3d::from_translation(p), k * 0.005, PROBE_COLOR);
        probe.sphere(Isometry3d::from_translation(p), k * 0.012, PROBE_COLOR);
    }
}

type Cameras<'w, 's> = Query<'w, 's, (&'static OrbitCamera, &'static Camera, &'static GlobalTransform)>;

/// The point on the nearest beam within `max_px` of `pos`, in whichever pane `pos` is.
fn snap_at(pos: Vec2, cameras: &Cameras, full: &ViewportSize, beams: &Beams, max_px: f32) -> Option<DVec3> {
    if beams.trace.segments.is_empty() {
        return None;
    }
    let (_, camera, transform, _) = camera_at(cameras.iter(), full, pos)?;
    let to_full = |v: Vec2| match camera.logical_target_size() {
        Some(size) if full.0.x > 0.0 && full.0.y > 0.0 => v * full.0 / size,
        _ => v,
    };
    let project = |p: DVec3| camera.world_to_viewport(transform, to_render(p)).ok().map(to_full);
    let segments: Vec<_> = beams
        .trace
        .segments
        .iter()
        .filter_map(|s| Some((project(s.start)?, project(s.end)?, s.start, s.end)))
        .collect();
    snap_to_beam(pos, &segments, max_px)
}

#[allow(clippy::too_many_arguments)]
fn camera_input(
    pending: Res<PendingRequests>,
    pointer: Res<PointerState>,
    mut clicks: ResMut<Clicks>,
    cameras: Cameras,
    full: Res<ViewportSize>,
    beams: Res<Beams>,
    events: Res<EventSender>,
    mut cam: ResMut<BeamCamera>,
) {
    let mut moved = false;
    for request in &pending.0 {
        match request {
            FrameRequest::SetTool(tool) => {
                cam.active = *tool == Tool::BeamCamera;
                cam.hover = None;
            }
            FrameRequest::InspectPart(part) => cam.inspecting = part.is_some(),
            FrameRequest::Input(ViewportInput::PointerMove { .. }) => moved = true,
            _ => {}
        }
    }
    if !cam.active || cam.inspecting {
        return;
    }
    // At most one probe update per frame, and only when the snapped point moved.
    if moved && let Some(pos) = pointer.position.filter(|_| !pointer.is_dragging()) {
        let p = snap_at(pos, &cameras, &full, &beams, SNAP_PX);
        if p != cam.hover {
            cam.hover = p;
            events.send(ViewportEvent::BeamProbe(p));
        }
    }
    // Clicks pin instead of selecting.
    for click in std::mem::take(&mut clicks.0) {
        if let Some(p) = snap_at(click, &cameras, &full, &beams, SNAP_PX) {
            if cam.hover != Some(p) {
                cam.hover = Some(p);
                events.send(ViewportEvent::BeamProbe(Some(p)));
            }
            events.send(ViewportEvent::BeamPinned(p));
        }
    }
}

/// The probe marker and the pins, on top of the scene.
fn draw_beam_camera(
    cam: Res<BeamCamera>,
    index: Res<SceneIndex>,
    mut gizmos: Gizmos<crate::gizmo::OnTop>,
    capturing: Res<crate::export::Capturing>,
    camera: Query<(&GlobalTransform, &Projection), (With<OrbitCamera>, Without<crate::camera::TopPane>)>,
) {
    if capturing.0 || !cam.active {
        return;
    }
    let view = camera.single().ok();
    // About `k` of the view height, whatever the zoom.
    let size = |p: Vec3, k: f32| match view {
        Some((t, Projection::Perspective(pp))) => t.translation().distance(p) * (pp.fov / 2.0).tan() * 2.0 * k,
        Some((_, Projection::Orthographic(o))) => o.area.height() * k,
        _ => 0.003,
    };
    for pin in index.snapshot.iter().flat_map(|d| &d.beam_pins) {
        let p = to_render(pin.at);
        gizmos.sphere(Isometry3d::from_translation(p), size(p, 0.007), PIN_COLOR);
    }
    if let Some(h) = cam.hover {
        let p = to_render(h);
        gizmos.sphere(Isometry3d::from_translation(p), size(p, 0.005), PROBE_COLOR);
        gizmos.sphere(Isometry3d::from_translation(p), size(p, 0.012), PROBE_COLOR);
    }
}

/// Where each pin's number goes (physical px), in every pane that shows it.
fn send_pin_marks(
    cam: Res<BeamCamera>,
    index: Res<SceneIndex>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    full: Res<ViewportSize>,
    events: Res<EventSender>,
    mut last: Local<Vec<(usize, Vec2)>>,
) {
    let mut marks = Vec::new();
    if cam.active && !cam.inspecting {
        for (i, pin) in index.snapshot.iter().flat_map(|d| &d.beam_pins).enumerate() {
            for (camera, transform) in cameras.iter().filter(|(c, _)| c.is_active) {
                let Some(size) = camera.logical_target_size() else { continue };
                let scale = if full.0.x > 0.0 && full.0.y > 0.0 { full.0 / size } else { Vec2::ONE };
                let Ok(v) = camera.world_to_viewport(transform, to_render(pin.at)) else { continue };
                let v = v * scale;
                let pane = camera.logical_viewport_rect().map(|r| Rect::from_corners(r.min * scale, r.max * scale));
                if pane.is_none_or(|r| r.contains(v)) {
                    marks.push((i, v));
                }
            }
        }
    }
    if marks != *last {
        events.send(ViewportEvent::BeamPinMarks(marks.clone()));
        *last = marks;
    }
}

/// Tells the app when the pointer rests on a drawn beam (any camera), and when it leaves it.
fn beam_hover(
    pending: Res<PendingRequests>,
    pointer: Res<PointerState>,
    cameras: Cameras,
    full: Res<ViewportSize>,
    beams: Res<Beams>,
    events: Res<EventSender>,
    mut last: Local<Option<(DVec3, Vec2)>>,
) {
    let moved = pending.0.iter().any(|r| {
        matches!(r, FrameRequest::Input(ViewportInput::PointerMove { .. } | ViewportInput::PointerLeave))
    });
    if !moved {
        return;
    }
    let found = match pointer.position {
        Some(pos) if !pointer.is_dragging() => snap_at(pos, &cameras, &full, &beams, HOVER_PX).map(|p| (p, pos)),
        _ => None,
    };
    // Re-send only when the point moved a pixel or more, or the beam was left.
    let same = match (*last, found) {
        (None, None) => true,
        (Some((_, a)), Some((_, b))) => a.distance(b) < 1.0,
        _ => false,
    };
    if !same {
        *last = found;
        events.send(ViewportEvent::BeamHover(found));
    }
}

/// The nearest point on the projected segments `(a, b, world a, world b)` within `max_px` of
/// `cursor`, as the world point at the same fraction along the segment.
pub(crate) fn snap_to_beam(cursor: Vec2, segments: &[(Vec2, Vec2, DVec3, DVec3)], max_px: f32) -> Option<DVec3> {
    segments
        .iter()
        .filter_map(|&(a, b, wa, wb)| {
            let d = b - a;
            let t = if d.length_squared() > 0.0 { ((cursor - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            let dist = cursor.distance(a + d * t);
            (dist <= max_px).then(|| (dist, wa.lerp(wb, t as f64)))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe lands on the nearest point of the nearest segment, at the same fraction along
    /// it in the world; off the beam there is no probe.
    #[test]
    fn probe_snaps_to_the_nearest_segment() {
        let seg = (Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0), DVec3::ZERO, DVec3::new(200.0, 0.0, 75.0));
        let p = snap_to_beam(Vec2::new(25.0, 5.0), &[seg], SNAP_PX).unwrap();
        assert!(p.distance(DVec3::new(50.0, 0.0, 18.75)) < 1e-4, "{p}");
        assert_eq!(snap_to_beam(Vec2::new(25.0, 30.0), &[seg], SNAP_PX), None);
        // Past the end it clamps to the end point.
        let p = snap_to_beam(Vec2::new(110.0, 3.0), &[seg], SNAP_PX).unwrap();
        assert!(p.distance(DVec3::new(200.0, 0.0, 75.0)) < 1e-9, "{p}");
        // Of two beams in reach, the nearer wins.
        let near = (Vec2::new(0.0, 8.0), Vec2::new(100.0, 8.0), DVec3::Y, DVec3::new(200.0, 1.0, 0.0));
        let p = snap_to_beam(Vec2::new(25.0, 5.0), &[seg, near], SNAP_PX).unwrap();
        assert!((p.y - 1.0).abs() < 1e-9, "picked the farther segment: {p}");
    }
}
