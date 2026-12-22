//! Laser beams (M6-PLAN B): the viewport traces its own snapshot with `lab_optics` when the app asks
//! (`RecalculateBeams`, the only thing that traces) and draws the beams the app hands it (`ShowBeams`):
//! each segment as an unlit truncated cone of the 1/e² radius. An edit never changes the drawn beams;
//! those of an out-of-date laser are dimmed. Beams carry no `PickId`, so picking skips them.

use std::collections::HashMap;
use std::time::Instant;

use bevy::{
    camera::visibility::VisibilitySystems,
    light::NotShadowCaster,
    math::DVec3,
    mesh::{ConicalFrustumMeshBuilder, MeshBuilder},
    prelude::*,
};
use lab_core::{Document, NodeId};
use lab_optics::{Segment, Trace};

use crate::collide::{Nearby, is_ancestor};
use crate::glb::GlbLoading;
use crate::host::{EventSender, PendingRequests, SettleFrames};
use crate::isolate::{Isolated, apply_isolation, kept_platforms};
use crate::scene::{MM, SceneIndex, normal_to_render, to_render};
use crate::{BeamKey, CatalogRes, FrameRequest, ViewportEvent};

/// Thinnest drawn radius, so a focused beam stays visible.
const MIN_RADIUS_MM: f64 = 0.3;
/// Opacity of the beams of an out-of-date laser.
const STALE_ALPHA: f32 = 0.35;

#[derive(Resource)]
pub(crate) struct Beams {
    show: bool,
    inspecting: bool,
    root: Option<Entity>,
    /// One per wavelength, and one more for its out-of-date beams.
    materials: HashMap<(u64, bool), Handle<StandardMaterial>>,
    /// The app's beams and its out-of-date lasers (`ShowBeams`).
    given: (Trace, Vec<NodeId>),
    /// The beams drawn (empty while beams are hidden), for the probe's screen-space snap.
    pub(crate) trace: Trace,
}

impl Default for Beams {
    fn default() -> Self {
        Beams { show: true, inspecting: false, root: None, materials: HashMap::new(), given: Default::default(), trace: Trace::default() }
    }
}

pub(crate) struct BeamsPlugin;

impl Plugin for BeamsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Beams>()
            .add_systems(
                PostUpdate,
                (trace_beams, draw_beams)
                    .chain()
                    .after(apply_isolation)
                    .after(crate::collide::detect_collisions)
                    .after(VisibilitySystems::CalculateBounds)
                    .after(TransformSystems::Propagate)
                    .before(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(PostUpdate, fade_beams.after(draw_beams));
    }
}

/// Out-of-date beams are see-through; zone edit fades the beams like the parts.
fn fade_beams(beams: Res<Beams>, dim: Res<crate::zone::ZoneDim>, mut materials: ResMut<Assets<StandardMaterial>>) {
    if !beams.is_changed() && !dim.is_changed() {
        return;
    }
    let zone = if dim.0.is_some() { crate::picking::DIM_ALPHA } else { 1.0 };
    for (&(_, stale), handle) in &beams.materials {
        let alpha = if stale { zone.min(STALE_ALPHA) } else { zone };
        let mode = if alpha < 1.0 { AlphaMode::Blend } else { AlphaMode::Opaque };
        if let Some(m) = materials.get(handle)
            && (m.base_color.alpha() != alpha || m.alpha_mode != mode)
            && let Some(mut m) = materials.get_mut(handle)
        {
            m.base_color.set_alpha(alpha);
            m.alpha_mode = mode;
        }
    }
}

/// A calculation the app asked for: the lasers (`None`: all) and the newest key.
type Asked = Option<(Option<Vec<NodeId>>, BeamKey)>;

/// Two requests that wait together run as one.
fn merge(asked: &mut Asked, lasers: &Option<Vec<NodeId>>, key: BeamKey) {
    let before = asked.take().map(|a| a.0);
    let lasers = match (before, lasers) {
        (None, l) => l.clone(),
        (Some(Some(mut a)), Some(b)) => {
            a.extend(b);
            Some(a)
        }
        _ => None,
    };
    *asked = Some((lasers, key));
}

/// Runs the asked calculation on the current snapshot, once every shape is loaded.
#[allow(clippy::too_many_arguments)]
fn trace_beams(
    pending: Res<PendingRequests>,
    index: Res<SceneIndex>,
    catalog: Res<CatalogRes>,
    loading: Res<GlbLoading>,
    nearby: Res<Nearby>,
    meshes: Res<Assets<Mesh>>,
    events: Res<EventSender>,
    mut asked: Local<Asked>,
) {
    for request in &pending.0 {
        if let FrameRequest::RecalculateBeams(lasers, key) = request {
            merge(&mut asked, lasers, *key);
        }
    }
    if loading.0 {
        return;
    }
    let Some(doc) = index.snapshot.as_ref() else { return };
    let Some((only, key)) = asked.take() else { return };
    let block = |origin: DVec3, unit_dir: DVec3, max_dist: f64, own: &[Option<NodeId>]| -> Option<(NodeId, f64)> {
        let ray = Ray3d::new(to_render(origin), Dir3::new(normal_to_render(unit_dir)).ok()?);
        // Unregistered parts (empty optical_ports) block beams with their actual mesh geometry. The
        // mount/post/base of the optic a segment starts from or ends on never blocks it.
        let blocks = |id: NodeId| {
            doc.node(id).is_some_and(|n| catalog.0.get(&n.part).is_some_and(|d| d.optical_ports.is_empty())) && !is_own_mount(doc, own, id)
        };
        nearby.first_hit(&meshes, ray, max_dist, blocks)
    };
    let t0 = Instant::now();
    let (lasers, trace) = lab_optics::trace_lasers(doc, &|id| catalog.0.get(id).cloned(), only.as_deref(), &block);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    events.send(ViewportEvent::BeamsTraced { key, asked: only, lasers, trace, ms });
}

/// Draws the app's beams again when they, their visibility or the isolation changed.
#[allow(clippy::too_many_arguments)]
fn draw_beams(
    mut commands: Commands,
    pending: Res<PendingRequests>,
    index: Res<SceneIndex>,
    isolated: Res<Isolated>,
    mut beams: ResMut<Beams>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut settle: ResMut<SettleFrames>,
) {
    let mut redraw = isolated.is_changed();
    for request in &pending.0 {
        match request {
            FrameRequest::SetBeams(on) => {
                beams.show = *on;
                redraw = true;
            }
            FrameRequest::InspectPart(part) => {
                beams.inspecting = part.is_some();
                redraw = true;
            }
            FrameRequest::ShowBeams(trace, stale) => {
                beams.given = (trace.clone(), stale.clone());
                redraw = true;
            }
            // A laser may have joined or left the isolated platform.
            FrameRequest::ApplyChanges(..) if isolated.0.is_some() => redraw = true,
            _ => {}
        }
    }
    if !redraw {
        return;
    }
    if let Some(root) = beams.root.take() {
        commands.entity(root).try_despawn();
    }
    settle.0 = settle.0.max(2);
    beams.trace = Trace::default();
    let Some(doc) = index.snapshot.as_ref() else { return };
    if !beams.show || beams.inspecting || beams.given.0.segments.is_empty() {
        return;
    }
    let kept = isolated.0.map(|p| kept_platforms(doc, p));
    let root = commands.spawn((Transform::default(), Visibility::Inherited)).id();
    let (given, stale) = beams.given.clone();
    for segment in given.segments {
        if let Some(kept) = &kept
            && !doc.root_platform(segment.source).is_some_and(|p| kept.contains(&p))
        {
            continue;
        }
        let material = beams
            .materials
            .entry((segment.wavelength_nm.to_bits(), stale.contains(&segment.source)))
            .or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: beam_color(segment.wavelength_nm),
                    unlit: true,
                    ..default()
                })
            })
            .clone();
        for (a, wa, b, wb) in pieces(&segment) {
            let (ra, rb) = (to_render(a), to_render(b));
            let height = ra.distance(rb);
            if height < 1e-6 {
                continue;
            }
            let r = |w: f64| (w.max(MIN_RADIUS_MM) as f32) * MM;
            let mesh = ConicalFrustumMeshBuilder::new(r(wb), r(wa), height, 12).build();
            let transform = Transform::from_translation((ra + rb) * 0.5)
                .with_rotation(Quat::from_rotation_arc(Vec3::Y, (rb - ra) / height));
            commands.spawn((
                ChildOf(root),
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material.clone()),
                NotShadowCaster,
                transform,
            ));
        }
        beams.trace.segments.push(segment);
    }
    beams.root = Some(root);
}

/// The drawn pieces of a segment `(start, w, end, w)`: split at the waist so a focus narrows.
/// Radii between known points are linear.
fn pieces(s: &Segment) -> Vec<(DVec3, f64, DVec3, f64)> {
    let mut spans = vec![(s.start, s.w_start)];
    if let Some(waist) = s.waist {
        spans.push(waist);
    }
    spans.push((s.end, s.w_end));
    spans.windows(2).map(|pair| (pair[0].0, pair[0].1, pair[1].0, pair[1].1)).collect()
}

/// Visible light: its hue. IR and UV: the false-colour accent.
fn beam_color(nm: f64) -> Color {
    if !(400.0..=700.0).contains(&nm) {
        return Color::srgb(1.0, 0.25, 0.8);
    }
    let (r, g, b) = match nm {
        n if n < 440.0 => ((440.0 - n) / 40.0, 0.0, 1.0),
        n if n < 490.0 => (0.0, (n - 440.0) / 50.0, 1.0),
        n if n < 510.0 => (0.0, 1.0, (510.0 - n) / 20.0),
        n if n < 580.0 => ((n - 510.0) / 70.0, 1.0, 0.0),
        n if n < 645.0 => (1.0, (645.0 - n) / 65.0, 0.0),
        _ => (1.0, 0.0, 0.0),
    };
    Color::srgb(r as f32, g as f32, b as f32)
}

/// True when `blocker` is the optic `own` itself or one of its ancestors (mount, post, holder, base).
fn is_own_mount(doc: &Document, own: &[Option<NodeId>], blocker: NodeId) -> bool {
    own.iter().flatten().any(|&o| o == blocker || is_ancestor(doc, blocker, o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
    use crate::scene::SceneNode;
    use lab_core::{Attach, Finish, Node, NodeId, Parent, Shape};

    fn node(doc: &mut Document, parent: Parent) -> NodeId {
        let id = NodeId(doc.allocate_id());
        doc.nodes.push(Node {
            id,
            name: String::new(),
            part: String::new(),
            parent,
            attach: Attach::Free,
            position: DVec3::ZERO,
            rotation: Default::default(),
            shape: Shape::Part,
            finish: Finish::AnodizedBlack,
            params: Default::default(),
            pickable: true,
            locked: false,
            select_lock: false,
            note: String::new(),
            symbol_2d: None,
        });
        id
    }

    #[test]
    fn own_mount_chain_never_blocks_its_optic() {
        let mut doc = Document::new("t");
        let base = node(&mut doc, Parent::Room);
        let post = node(&mut doc, Parent::Node(base));
        let mount = node(&mut doc, Parent::Node(post));
        let mirror = node(&mut doc, Parent::Node(mount));
        let other = node(&mut doc, Parent::Room);
        let own = [Some(mirror), None];
        assert!(is_own_mount(&doc, &own, mount));
        assert!(is_own_mount(&doc, &own, base));
        assert!(!is_own_mount(&doc, &own, other));
        assert!(!is_own_mount(&doc, &[None, None], mount));
    }

    /// Asked for one of two lasers, the viewport traces only that one and still stops at a shape.
    #[test]
    fn one_laser_is_traced_alone_and_blocked_by_a_part() {
        use bevy::ecs::system::RunSystemOnce;
        let (catalog, _) = lab_catalog::Catalog::load_builtin();
        let post = catalog.all().into_iter().find(|d| d.optical_ports.is_empty()).unwrap().id.clone();
        let mut doc = Document::new("t");
        let mut place = |part: &str, position: DVec3| {
            let id = node(&mut doc, Parent::Room);
            let n = doc.nodes.last_mut().unwrap();
            (n.part, n.position) = (part.into(), position);
            id
        };
        let (laser, _other) = (place("generic:laser-head", DVec3::ZERO), place("generic:laser-head", DVec3::X * 500.0));
        let wall = place(&post, DVec3::ZERO);
        let free = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let beam = free.segments.iter().find(|s| s.source == laser).unwrap();
        let at = beam.start + (beam.end - beam.start).normalize() * 200.0;

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::mesh::MeshPlugin));
        let (tx, rx) = async_channel::unbounded();
        app.insert_resource(EventSender::new(tx, || {}))
            .insert_resource(CatalogRes(std::sync::Arc::new(catalog)))
            .insert_resource(SceneIndex { snapshot: Some(doc), ..Default::default() })
            .insert_resource(PendingRequests(vec![FrameRequest::RecalculateBeams(Some(vec![laser]), (3, 4))]))
            .init_resource::<GlbLoading>();
        let half = Vec3::splat(10.0 * MM);
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::from_size(2.0 * half));
        let transform = Transform::from_translation(to_render(at));
        app.world_mut().spawn((
            SceneNode(wall),
            Mesh3d(mesh),
            transform,
            GlobalTransform::from(transform),
            bevy::camera::primitives::Aabb { center: Vec3::ZERO.into(), half_extents: half.into() },
            Visibility::Visible,
        ));
        app.init_resource::<Nearby>().init_resource::<crate::collide::Collisions>().init_resource::<SettleFrames>();
        app.world_mut().run_system_once(crate::collide::detect_collisions).unwrap();
        app.world_mut().run_system_once(trace_beams).unwrap();
        let Ok(ViewportEvent::BeamsTraced { key, lasers, trace, .. }) = rx.try_recv() else { panic!("no result") };
        assert_eq!((key, lasers), ((3, 4), vec![laser]));
        assert_eq!(trace.segments.len(), 1);
        assert_eq!(trace.segments[0].blocked, Some(wall));
        assert!((trace.segments[0].end.distance(trace.segments[0].start) - 190.0).abs() < 0.1);
    }

    /// The calculation as it was before [`Nearby`]: Bevy's ray cast, which tries every part's box.
    fn slow_trace(
        In(only): In<Option<Vec<NodeId>>>,
        index: Res<SceneIndex>,
        catalog: Res<CatalogRes>,
        scene_meshes: Query<(Entity, &SceneNode), With<Mesh3d>>,
        ray_cast: MeshRayCast,
    ) -> (Vec<NodeId>, Trace) {
        let doc = index.snapshot.as_ref().unwrap();
        let blockers: HashMap<Entity, NodeId> = scene_meshes
            .iter()
            .filter(|(_, n)| {
                let node = doc.node(n.0).unwrap();
                matches!(node.shape, Shape::Part) && catalog.0.get(&node.part).is_some_and(|d| d.optical_ports.is_empty())
            })
            .map(|(e, n)| (e, n.0))
            .collect();
        let ray_cast = std::cell::RefCell::new(ray_cast);
        let block = |origin: DVec3, unit_dir: DVec3, max_dist: f64, own: &[Option<NodeId>]| -> Option<(NodeId, f64)> {
            let ray = Ray3d::new(to_render(origin), Dir3::new(normal_to_render(unit_dir)).ok()?);
            let filter = |e: Entity| blockers.get(&e).is_some_and(|&id| !is_own_mount(doc, own, id));
            let settings = MeshRayCastSettings::default().with_filter(&filter).with_visibility(RayCastVisibility::Any).never_early_exit();
            let mut rc = ray_cast.borrow_mut();
            let hits = rc.cast_ray(ray, &settings).iter().map(|(e, hit)| (blockers[e], hit.distance as f64 / MM as f64));
            hits.filter(|(_, d)| *d >= 0.01).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).filter(|(_, d)| *d < max_dist)
        };
        lab_optics::trace_lasers(doc, &|id| catalog.0.get(id).cloned(), only.as_deref(), &block)
    }

    /// Random edits and hidden parts in a test room: the beams are those the slow way finds.
    #[test]
    fn beams_found_through_the_grid_are_those_of_a_full_look() {
        use crate::collide::tests::{scene_app, send};
        use bevy::ecs::system::RunSystemOnce;
        use lab_core::{Command, History};
        let catalog = std::sync::Arc::new(lab_catalog::Catalog::load_builtin().0);
        let mut doc = crate::big_room::big_room(&catalog, 600);
        let mut app = scene_app(&doc, catalog);
        let (tx, rx) = async_channel::unbounded();
        app.insert_resource(EventSender::new(tx, || {}));
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let mut history = History::default();
        let (mut blocked, mut different) = (0, Vec::new());
        for step in 0..150 {
            // Stacks slide along and into the beams; now and then a part is hidden.
            let bases: Vec<NodeId> = doc.nodes.iter().filter(|n| !matches!(n.parent, Parent::Node(_))).map(|n| n.id).collect();
            let node = doc.node(bases[next(bases.len())]).unwrap().clone();
            let changes = if step % 5 == 4 {
                history.undo(&mut doc).unwrap().unwrap()
            } else {
                let position = node.position + DVec3::new(next(300) as f64 - 150.0, next(120) as f64 - 60.0, next(40) as f64 - 20.0);
                let rotation = lab_core::glam::DQuat::from_rotation_z(next(40) as f64 / 100.0 - 0.2) * node.rotation;
                history.execute(&mut doc, Command::SetPlacement { id: node.id, position, rotation }).unwrap()
            };
            send(&mut app, FrameRequest::ApplyChanges(Box::new(doc.clone()), changes));
            if step % 7 == 0 {
                let hide = app.world().resource::<SceneIndex>().nodes[&node.id];
                *app.world_mut().get_mut::<Visibility>(hide).unwrap() = Visibility::Hidden;
            }
            let only = (step % 3 == 0).then(|| vec![doc.nodes.iter().find(|n| n.part == "generic:laser-head").unwrap().id]);
            let want = app.world_mut().run_system_once_with(slow_trace, only.clone()).unwrap();
            app.world_mut().resource_mut::<PendingRequests>().0 = vec![FrameRequest::RecalculateBeams(only, (1, step))];
            app.world_mut().run_system_once(trace_beams).unwrap();
            app.world_mut().resource_mut::<PendingRequests>().0.clear();
            let got = std::iter::from_fn(|| rx.try_recv().ok()).find_map(|e| match e {
                ViewportEvent::BeamsTraced { lasers, trace, .. } => Some((lasers, trace)),
                _ => None,
            });
            let got = got.expect("a result");
            assert_eq!(got.0, want.0);
            assert!(got.1 == want.1, "step {step}: another trace");
            blocked += got.1.segments.iter().filter(|s| s.blocked.is_some()).count();
            if !different.contains(&got.1) {
                different.push(got.1);
            }
        }
        assert!(blocked > 150 && different.len() > 30, "too little happens: {blocked} blocked, {} results", different.len());
    }

    #[test]
    fn waiting_requests_run_as_one_with_the_newest_key() {
        let mut asked = None;
        merge(&mut asked, &Some(vec![NodeId(1)]), (1, 1));
        merge(&mut asked, &Some(vec![NodeId(2)]), (1, 2));
        assert_eq!(asked, Some((Some(vec![NodeId(1), NodeId(2)]), (1, 2))));
        merge(&mut asked, &None, (1, 3));
        merge(&mut asked, &Some(vec![NodeId(1)]), (1, 4));
        assert_eq!(asked, Some((None, (1, 4))), "all lasers include any one");
    }

    #[test]
    fn focus_splits_at_the_waist() {
        let s = Segment {
            source: NodeId(1),
            start: DVec3::ZERO,
            end: DVec3::new(0.0, 200.0, 0.0),
            w_start: 0.5,
            w_end: 0.5,
            waist: Some((DVec3::new(0.0, 100.0, 0.0), 0.05)),
            hit: None,
            blocked: None,
            depth: 0,
            field: lab_optics::Field { re: DVec3::X, im: DVec3::ZERO },
            power: 1.0,
            q_start: (0.0, 1.0),
            lm2: 1e-3,
            frame_x: DVec3::X,
            wavelength_nm: 780.0,
            path_start: 0.0,
        };
        let solid = pieces(&s);
        assert_eq!(solid.len(), 2);
        assert!((solid[0].3 - 0.05).abs() < 1e-12);
    }
}
