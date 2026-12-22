//! Collision detection between placed part nodes (broad-phase OBB + narrow-phase mesh SAT).
//! Runs only when the scene or catalog changes, or when async GLB meshes finish loading, and then
//! only for the parts that changed (see [`Nearby`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use bevy::{
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    math::Affine3A,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    picking::mesh_picking::ray_cast::{Backfaces, ray_aabb_intersection_3d, ray_mesh_intersection},
    prelude::*,
    shape::Aabb3d,
};
use lab_core::{Document, NodeId, Parent, Shape};

use crate::glb::GlbLoading;
use crate::host::{EventSender, PendingRequests, SettleFrames};
use crate::nearby::{Bounds, Grid, world_bounds};
use crate::scene::{MM, SceneIndex, SceneNode};
use crate::{CatalogRes, FrameRequest, ViewportEvent};

/// Half-millimetre penetration tolerance (render metres) so parts that merely touch do not collide.
const COLLIDE_TOL: f32 = 0.5 * MM;

/// Pairs of colliding part node ids, sorted and deduped with `a < b`.
#[derive(Resource, Default, PartialEq)]
pub(crate) struct Collisions(pub Vec<(NodeId, NodeId)>);

pub(crate) struct CollidePlugin;

impl Plugin for CollidePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Collisions>().init_resource::<Nearby>().add_systems(
            PostUpdate,
            detect_collisions
                .after(VisibilitySystems::CalculateBounds)
                .after(TransformSystems::Propagate)
                .before(crate::picking::apply_highlight),
        );
    }
}

/// Oriented bounding box in render space (metres, Y up).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Obb {
    pub center: Vec3,
    pub axes: [Vec3; 3],
    pub half: Vec3,
}

fn obb_from_aabb(aabb: &Aabb, global: &GlobalTransform) -> (Obb, Vec3, Vec3) {
    let affine = global.affine();
    let center = global.transform_point(Vec3::from(aabb.center));
    let m = affine.matrix3;
    let raw = [m.x_axis, m.y_axis, m.z_axis];
    let mut axes = [Vec3::X, Vec3::Y, Vec3::Z];
    let mut lens = [0.0f32; 3];
    for i in 0..3 {
        let len = raw[i].length();
        lens[i] = len;
        if len > 1e-8 {
            axes[i] = (raw[i] / len).into();
        }
    }
    // Shrink by 0.5 mm in render units so parts that merely touch do not collide.
    let half = (Vec3::from(aabb.half_extents) * Vec3::from_array(lens) - Vec3::splat(COLLIDE_TOL)).max(Vec3::ZERO);
    let world_half = Vec3::new(
        half.x * axes[0].x.abs() + half.y * axes[1].x.abs() + half.z * axes[2].x.abs(),
        half.x * axes[0].y.abs() + half.y * axes[1].y.abs() + half.z * axes[2].y.abs(),
        half.x * axes[0].z.abs() + half.y * axes[1].z.abs() + half.z * axes[2].z.abs(),
    );
    (Obb { center, axes, half }, center - world_half, center + world_half)
}

fn aabb_overlap(min_a: Vec3, max_a: Vec3, min_b: Vec3, max_b: Vec3) -> bool {
    !(max_a.x < min_b.x
        || max_b.x < min_a.x
        || max_a.y < min_b.y
        || max_b.y < min_a.y
        || max_a.z < min_b.z
        || max_b.z < min_a.z)
}

/// 15-axis separating-axis test between two oriented bounding boxes.
pub(crate) fn obb_overlap(a: &Obb, b: &Obb) -> bool {
    let t = b.center - a.center;
    let separated = |axis: Vec3| -> bool {
        if axis.length_squared() < 1e-10 {
            return false;
        }
        let dist = t.dot(axis).abs();
        let ra = a.half.x * a.axes[0].dot(axis).abs()
            + a.half.y * a.axes[1].dot(axis).abs()
            + a.half.z * a.axes[2].dot(axis).abs();
        let rb = b.half.x * b.axes[0].dot(axis).abs()
            + b.half.y * b.axes[1].dot(axis).abs()
            + b.half.z * b.axes[2].dot(axis).abs();
        dist >= ra + rb
    };
    for i in 0..3 {
        if separated(a.axes[i]) || separated(b.axes[i]) {
            return false;
        }
    }
    for i in 0..3 {
        for j in 0..3 {
            if separated(a.axes[i].cross(b.axes[j])) {
                return false;
            }
        }
    }
    true
}

/// Exact separating-axis test between two triangles in render space; touching counts as separated.
/// The contact tolerance lives in `eroded`, not here.
pub(crate) fn tri_tri_intersect(a: [Vec3; 3], b: [Vec3; 3]) -> bool {
    let ua = [a[1] - a[0], a[2] - a[1], a[0] - a[2]].map(Vec3::normalize_or_zero);
    let ub = [b[1] - b[0], b[2] - b[1], b[0] - b[2]].map(Vec3::normalize_or_zero);
    let na = ua[0].cross(ua[1]);
    let nb = ub[0].cross(ub[1]);
    if na.length_squared() < 1e-10 || nb.length_squared() < 1e-10 {
        return false;
    }

    let separated = |axis: Vec3| -> bool {
        let len_sq = axis.length_squared();
        if len_sq < 1e-10 {
            return false;
        }
        let u = axis / len_sq.sqrt();
        let (mut min_a, mut max_a) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in a {
            let p = v.dot(u);
            min_a = min_a.min(p);
            max_a = max_a.max(p);
        }
        let (mut min_b, mut max_b) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in b {
            let p = v.dot(u);
            min_b = min_b.min(p);
            max_b = max_b.max(p);
        }
        (min_b - max_a).max(min_a - max_b) >= 0.0
    };

    if separated(na) || separated(nb) {
        return false;
    }
    for i in 0..3 {
        for j in 0..3 {
            if separated(ua[i].cross(ub[j])) {
                return false;
            }
        }
    }
    let una = na.normalize();
    let unb = nb.normalize();
    for i in 0..3 {
        if separated(una.cross(ua[i])) || separated(unb.cross(ub[i])) {
            return false;
        }
    }
    true
}

type WorldTri = ([Vec3; 3], Vec3, Vec3);

/// A world triangle moved inward by half `COLLIDE_TOL` along its face normal (glTF CCW = outward),
/// with its box. Two eroded surfaces only cross when the parts overlap by more than about the
/// tolerance, whatever the facet size; a flipped winding only errs toward reporting.
fn eroded(v: [Vec3; 3]) -> WorldTri {
    let inward = (v[1] - v[0]).cross(v[2] - v[0]).normalize_or_zero() * (COLLIDE_TOL / 2.0);
    let v = v.map(|p| p - inward);
    (v, v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
}

fn piece_triangles(mesh: &Mesh, global: &GlobalTransform) -> Option<Vec<WorldTri>> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let Some(VertexAttributeValues::Float32x3(raw)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
        return None;
    };
    let verts: Vec<Vec3> = raw.iter().map(|&p| global.transform_point(Vec3::from(p))).collect();
    let push_tri = |out: &mut Vec<WorldTri>, i0: usize, i1: usize, i2: usize| {
        if let (Some(&v0), Some(&v1), Some(&v2)) = (verts.get(i0), verts.get(i1), verts.get(i2)) {
            out.push(eroded([v0, v1, v2]));
        }
    };
    let mut tris = Vec::new();
    match mesh.indices() {
        Some(Indices::U16(idx)) => {
            tris.reserve(idx.len() / 3);
            for c in idx.chunks_exact(3) {
                push_tri(&mut tris, c[0] as usize, c[1] as usize, c[2] as usize);
            }
        }
        Some(Indices::U32(idx)) => {
            tris.reserve(idx.len() / 3);
            for c in idx.chunks_exact(3) {
                push_tri(&mut tris, c[0] as usize, c[1] as usize, c[2] as usize);
            }
        }
        None => {
            tris.reserve(verts.len() / 3);
            for k in 0..(verts.len() / 3) {
                let i = k * 3;
                push_tri(&mut tris, i, i + 1, i + 2);
            }
        }
    }
    Some(tris)
}

/// Narrow phase: only triangles inside the overlap of the two pieces' boxes, paired by
/// sweep-and-prune along that region's longest axis, each pair then box-checked and SAT-tested.
/// High-poly CAD meshes are tested in full; nothing is assumed to collide.
fn meshes_collide(
    tris_a: &[WorldTri],
    wmin_a: Vec3,
    wmax_a: Vec3,
    tris_b: &[WorldTri],
    wmin_b: Vec3,
    wmax_b: Vec3,
) -> bool {
    // Padded by the erosion, so a triangle moved out of its piece box (flipped winding) is kept.
    let pad = Vec3::splat(COLLIDE_TOL / 2.0);
    let (lo, hi) = (wmin_a.max(wmin_b) - pad, wmax_a.min(wmax_b) + pad);
    if lo.cmpgt(hi).any() {
        return false;
    }
    let ext = hi - lo;
    let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
    fn near(tris: &[WorldTri], lo: Vec3, hi: Vec3, axis: usize) -> Vec<&WorldTri> {
        let mut v: Vec<_> = tris.iter().filter(|(_, tmin, tmax)| aabb_overlap(*tmin, *tmax, lo, hi)).collect();
        v.sort_by(|p, q| p.1[axis].total_cmp(&q.1[axis]));
        v
    }
    let (cand_a, cand_b) = (near(tris_a, lo, hi, axis), near(tris_b, lo, hi, axis));
    // A B triangle can only reach back `longest` below its own min along the axis.
    let longest = cand_b.iter().map(|(_, tmin, tmax)| tmax[axis] - tmin[axis]).fold(0.0f32, f32::max);
    for &(ta, min_ta, max_ta) in &cand_a {
        let start = cand_b.partition_point(|(_, tmin, _)| tmin[axis] < min_ta[axis] - longest);
        let end = cand_b.partition_point(|(_, tmin, _)| tmin[axis] <= max_ta[axis]);
        for &(tb, min_tb, max_tb) in &cand_b[start..end.max(start)] {
            if aabb_overlap(*min_ta, *max_ta, *min_tb, *max_tb) && tri_tri_intersect(*ta, *tb) {
                return true;
            }
        }
    }
    false
}

/// Distance (render metres) to the first face of `mesh` that looks towards the ray, as Bevy's
/// `MeshRayCast` finds it.
fn mesh_hit(mesh: &Mesh, affine: &Affine3A, ray: Ray3d) -> Option<f32> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let Some(VertexAttributeValues::Float32x3(at)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
        return None;
    };
    let hit = match mesh.indices() {
        Some(Indices::U16(i)) => ray_mesh_intersection(ray, affine, at, None, Some(i), None, Backfaces::Cull),
        Some(Indices::U32(i)) => ray_mesh_intersection(ray, affine, at, None, Some(i), None, Backfaces::Cull),
        None => ray_mesh_intersection::<u32>(ray, affine, at, None, None, None, Backfaces::Cull),
    };
    hit.map(|h| h.distance)
}

pub(crate) fn is_ancestor(doc: &Document, ancestor: NodeId, mut id: NodeId) -> bool {
    for _ in 0..doc.nodes.len() {
        let Some(node) = doc.node(id) else { return false };
        match node.parent {
            Parent::Node(p) if p == ancestor => return true,
            Parent::Node(p) => id = p,
            Parent::Platform(_) | Parent::Room => return false,
        }
    }
    false
}

/// One mesh piece of a part, as the last check saw it.
struct Piece {
    id: NodeId,
    mesh: AssetId<Mesh>,
    aabb: Aabb,
    global: GlobalTransform,
    obb: Obb,
    /// World box of `obb` (shrunk by the tolerance).
    wmin: Vec3,
    wmax: Vec3,
    /// World box of the whole piece, as entered in the grid.
    bounds: Bounds,
}

/// The parts' mesh pieces and where they are, and the pairs that collide. The next check only looks
/// at the parts whose pieces changed. A moved part, everything on it, and all parts of a loaded
/// project come as new pieces, so nobody has to say what an edit did.
#[derive(Resource, Default)]
pub(crate) struct Nearby {
    pieces: HashMap<Entity, Piece>,
    of_node: HashMap<NodeId, Vec<Entity>>,
    pub grid: Grid,
    pairs: BTreeSet<(NodeId, NodeId)>,
    /// Boxes the last check compared, for the tests that keep it from growing with the room.
    looked: usize,
}

/// A piece in the world: its entity, part, mesh, box and place.
type PieceRef<'a> = (Entity, NodeId, &'a Mesh3d, &'a Aabb, &'a GlobalTransform);

/// Most triangles kept for the rest of a check (about 60 bytes each).
const KEEP_TRIANGLES: usize = 2_000_000;

impl Nearby {
    fn take_out(&mut self, e: Entity) -> Option<NodeId> {
        let old = self.pieces.remove(&e)?;
        self.grid.remove(e, old.bounds);
        if let Some(list) = self.of_node.get_mut(&old.id) {
            list.retain(|o| *o != e);
            if list.is_empty() {
                self.of_node.remove(&old.id);
            }
        }
        Some(old.id)
    }

    /// The nearest part that `blocks` on the ray, closer than `max_mm`: the part and its distance (mm).
    /// Each piece counts with the first of its faces towards the ray; one the ray starts on does not.
    pub fn first_hit(&self, meshes: &Assets<Mesh>, ray: Ray3d, max_mm: f64, blocks: impl Fn(NodeId) -> bool) -> Option<(NodeId, f64)> {
        let mut best: Option<(NodeId, f64)> = None;
        for e in self.grid.along(ray, max_mm as f32 * MM) {
            let p = &self.pieces[&e];
            let reach = best.map_or(max_mm, |b| b.1);
            let affine = p.global.affine();
            let entry = ray_aabb_intersection_3d(ray, &Aabb3d::new(p.aabb.center, p.aabb.half_extents), &affine);
            // A little slack: the exact hit below decides.
            if !entry.is_some_and(|t| t as f64 / MM as f64 <= reach + 0.01) || !blocks(p.id) {
                continue;
            }
            if let Some(d) = meshes.get(p.mesh).and_then(|m| mesh_hit(m, &affine, ray)) {
                let d = d as f64 / MM as f64;
                // The lower id wins a tie, so the answer never depends on the order of the pieces.
                if d >= 0.01 && (d < reach || best.is_some_and(|(id, at)| d == at && p.id < id)) {
                    best = Some((p.id, d));
                }
            }
        }
        best
    }

    /// Brings the pieces and the colliding pairs up to date with the world.
    fn update<'a>(&mut self, doc: &Document, meshes: &Assets<Mesh>, world: impl Iterator<Item = PieceRef<'a>>) {
        let mut changed = BTreeSet::new();
        let mut seen = HashSet::with_capacity(self.pieces.len());
        for (e, id, mesh, aabb, global) in world {
            seen.insert(e);
            let mesh = mesh.0.id();
            let same = |p: &Piece| {
                p.id == id && p.mesh == mesh && p.global == *global && p.aabb.center == aabb.center && p.aabb.half_extents == aabb.half_extents
            };
            if self.pieces.get(&e).is_some_and(same) {
                continue;
            }
            changed.extend(self.take_out(e));
            changed.insert(id);
            let (obb, wmin, wmax) = obb_from_aabb(aabb, global);
            let bounds = world_bounds(aabb, global);
            self.grid.insert(e, bounds);
            self.of_node.entry(id).or_default().push(e);
            self.pieces.insert(e, Piece { id, mesh, aabb: *aabb, global: *global, obb, wmin, wmax, bounds });
        }
        let gone: Vec<Entity> = self.pieces.keys().filter(|e| !seen.contains(*e)).copied().collect();
        changed.extend(gone.into_iter().filter_map(|e| self.take_out(e)));

        self.looked = 0;
        self.pairs.retain(|(a, b)| !changed.contains(a) && !changed.contains(b));
        let mut triangles: HashMap<Entity, Option<Vec<WorldTri>>> = HashMap::new();
        let mut kept = 0;
        for id in &changed {
            for e in self.of_node.get(id).into_iter().flatten() {
                let a = &self.pieces[e];
                let mut near = Vec::new();
                self.looked += self.grid.overlapping(a.bounds, |o| near.push(o));
                for o in near {
                    let b = &self.pieces[&o];
                    // Two changed parts are compared once, from the one with the lower id.
                    if b.id == *id || (b.id < *id && changed.contains(&b.id)) || !aabb_overlap(a.wmin, a.wmax, b.wmin, b.wmax) {
                        continue;
                    }
                    let pair = (a.id.min(b.id), a.id.max(b.id));
                    if self.pairs.contains(&pair)
                        || is_ancestor(doc, a.id, b.id)
                        || is_ancestor(doc, b.id, a.id)
                        || !obb_overlap(&a.obb, &b.obb)
                    {
                        continue;
                    }
                    for (e, p) in [(*e, a), (o, b)] {
                        triangles.entry(e).or_insert_with(|| {
                            let t = meshes.get(p.mesh).and_then(|m| piece_triangles(m, &p.global));
                            kept += t.as_ref().map_or(0, Vec::len);
                            t
                        });
                    }
                    if let (Some(ta), Some(tb)) = (&triangles[e], &triangles[&o])
                        && meshes_collide(ta, a.wmin, a.wmax, tb, b.wmin, b.wmax)
                    {
                        self.pairs.insert(pair);
                    }
                    if kept > KEEP_TRIANGLES {
                        triangles.clear();
                        kept = 0;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn detect_collisions(
    pending: Res<PendingRequests>,
    index: Res<SceneIndex>,
    catalog: Res<CatalogRes>,
    loading: Res<GlbLoading>,
    // Not `Changed<Mesh3d>`: Bevy also sets it when a material changes, so every hover tint would
    // check all parts again. Meshes are never swapped in place; edits arrive as `ApplyChanges`.
    added: Query<(), (With<SceneNode>, Or<(Added<SceneNode>, Added<Mesh3d>, Added<Aabb>)>)>,
    pieces: Query<(Entity, &SceneNode, &Mesh3d, &Aabb, &GlobalTransform)>,
    meshes: Res<Assets<Mesh>>,
    mut nearby: ResMut<Nearby>,
    mut collisions: ResMut<Collisions>,
    events: Res<EventSender>,
    mut settle: ResMut<SettleFrames>,
    mut dirty: Local<bool>,
) {
    if catalog.is_changed() || !added.is_empty() {
        *dirty = true;
    }
    for request in &pending.0 {
        if matches!(request, FrameRequest::LoadDocument(_) | FrameRequest::ApplyChanges(..)) {
            *dirty = true;
        }
    }
    if !*dirty || loading.0 {
        return;
    }
    *dirty = false;

    match index.snapshot.as_ref() {
        Some(doc) => {
            let parts = pieces.iter().filter(|(_, n, ..)| doc.node(n.0).is_some_and(|n| matches!(n.shape, Shape::Part)));
            nearby.update(doc, &meshes, parts.map(|(e, n, mesh, aabb, global)| (e, n.0, mesh, aabb, global)));
        }
        None => *nearby = Nearby::default(),
    }

    if !collisions.0.iter().eq(&nearby.pairs) {
        collisions.0 = nearby.pairs.iter().copied().collect();
        events.send(ViewportEvent::Collisions(collisions.0.clone()));
        settle.0 = settle.0.max(2);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_4;

    /// Regression: a hover tints a part's material, and Bevy then marks the part's `Mesh3d` as
    /// changed. That must not check every part again (it froze the view for a quarter second).
    #[test]
    fn material_change_does_not_rerun_the_check() {
        let (tx, _rx) = async_channel::unbounded();
        let mut app = App::new();
        app.init_resource::<PendingRequests>()
            .init_resource::<SceneIndex>()
            .init_resource::<CatalogRes>()
            .init_resource::<GlbLoading>()
            .init_resource::<SettleFrames>()
            .init_resource::<Collisions>()
            .init_resource::<Nearby>()
            .insert_resource(Assets::<Mesh>::default())
            .insert_resource(EventSender::new(tx, || {}))
            .add_systems(Update, detect_collisions);
        let part = app.world_mut().spawn((SceneNode(NodeId(1)), Mesh3d::default(), Aabb::default())).id();
        app.update();

        // A finished check replaces this marker with the real (empty) result.
        let marker = vec![(NodeId(1), NodeId(2))];
        app.world_mut().resource_mut::<Collisions>().0 = marker.clone();
        app.world_mut().get_mut::<Mesh3d>(part).unwrap().set_changed();
        app.update();
        assert_eq!(app.world().resource::<Collisions>().0, marker, "a tint must not rerun the check");

        app.world_mut().spawn((SceneNode(NodeId(3)), Mesh3d::default(), Aabb::default()));
        app.update();
        assert!(app.world().resource::<Collisions>().0.is_empty(), "a new part must rerun the check");
    }

    fn obb(center: Vec3, yaw: f32, half: Vec3) -> Obb {
        let q = Quat::from_rotation_y(yaw);
        Obb { center, axes: [q * Vec3::X, q * Vec3::Y, q * Vec3::Z], half }
    }

    #[test]
    fn obb_overlap_detects_overlapping_boxes() {
        let a = obb(Vec3::ZERO, 0.0, Vec3::splat(0.02));
        let b = obb(Vec3::new(0.025, 0.0, 0.01), 0.4, Vec3::splat(0.02));
        assert!(obb_overlap(&a, &b));
    }

    #[test]
    fn obb_overlap_separates_rotated_boxes() {
        // Two 45°-rotated thin bars whose world AABBs overlap, yet the OBBs are clearly separated.
        let a = obb(Vec3::ZERO, FRAC_PI_4, Vec3::new(0.10, 0.01, 0.01));
        let b = obb(Vec3::new(0.03, 0.0, 0.03), FRAC_PI_4, Vec3::new(0.10, 0.01, 0.01));
        assert!(!obb_overlap(&a, &b));
    }

    #[test]
    fn tri_tri_intersect_crossing_triangles() {
        let a = [Vec3::new(-0.01, 0.0, -0.01), Vec3::new(0.01, 0.0, -0.01), Vec3::new(0.0, 0.0, 0.01)];
        let b = [Vec3::new(0.0, -0.01, -0.005), Vec3::new(0.0, 0.01, -0.005), Vec3::new(0.0, 0.0, 0.005)];
        assert!(tri_tri_intersect(a, b));
    }

    #[test]
    fn tri_tri_intersect_parallel_separated() {
        let a = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.02, 0.0, 0.0), Vec3::new(0.0, 0.02, 0.0)];
        let b = [Vec3::new(0.0, 0.0, 0.005), Vec3::new(0.02, 0.0, 0.005), Vec3::new(0.0, 0.02, 0.005)];
        assert!(!tri_tri_intersect(a, b));
    }

    #[test]
    fn tri_tri_intersect_touching_or_within_tenth_mm_is_false() {
        let a = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.02, 0.0, 0.0), Vec3::new(0.0, 0.02, 0.0)];
        // Touching along the X edge.
        let touch = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.02, 0.0, 0.0), Vec3::new(0.0, 0.0, 0.02)];
        assert!(!tri_tri_intersect(a, touch));
        // Reaching 0.1 mm past the edge, but below the plane: no crossing.
        let skim = [
            Vec3::new(0.0, 0.1 * MM, -0.01),
            Vec3::new(0.02, 0.1 * MM, -0.01),
            Vec3::new(0.0, -0.02, 0.01),
        ];
        assert!(!tri_tri_intersect(a, skim));
    }

    /// A fixture triangle, eroded like a loaded mesh (CCW seen from outside).
    fn tri(v: [Vec3; 3]) -> WorldTri {
        eroded(v)
    }

    /// A quad p0 p1 p2 p3 as two triangles, flipped when `out` is false.
    fn quad(out_tris: &mut Vec<WorldTri>, [p0, p1, p2, p3]: [Vec3; 4], out: bool) {
        if out {
            out_tris.extend([tri([p0, p1, p2]), tri([p0, p2, p3])]);
        } else {
            out_tris.extend([tri([p0, p2, p1]), tri([p0, p3, p2])]);
        }
    }

    /// A point at radius `r` mm, angle `k / n` turns, height `z` mm (render metres, axis Z).
    fn at(r: f32, k: usize, n: usize, z: f32) -> Vec3 {
        let a = std::f32::consts::TAU * k as f32 / n as f32;
        Vec3::new(r * a.cos(), r * a.sin(), z) * MM
    }

    /// A clamp lip: a tube from `r_in` to `r_out` between z0 and z1, `n` segments, all four faces
    /// wound outward (inner wall faces the axis, top cap +Z, bottom cap -Z).
    fn tube(r_in: f32, r_out: f32, z0: f32, z1: f32, n: usize) -> Vec<WorldTri> {
        let mut out = Vec::new();
        for k in 0..n {
            for (ra, rb, za, zb, outward) in
                [(r_in, r_in, z0, z1, false), (r_out, r_out, z0, z1, true), (r_in, r_out, z1, z1, false), (r_in, r_out, z0, z0, true)]
            {
                quad(&mut out, [at(ra, k, n, za), at(ra, k + 1, n, za), at(rb, k + 1, n, zb), at(rb, k, n, zb)], outward);
            }
        }
        out
    }

    /// A closed disc (BE1/M base): radius `r` mm, z 0 to 10 mm, `n` segments, centre `cx` mm on X.
    fn disc(cx: f32, r: f32, n: usize) -> Vec<WorldTri> {
        let shift = Vec3::new(cx, 0.0, 0.0) * MM;
        let p = |k: usize, z: f32| at(r, k, n, z) + shift;
        let (bottom, top) = (shift, shift + Vec3::new(0.0, 0.0, 10.0) * MM);
        let mut out = Vec::new();
        for k in 0..n {
            quad(&mut out, [p(k, 0.0), p(k + 1, 0.0), p(k + 1, 10.0), p(k, 10.0)], true);
            out.push(tri([top, p(k, 10.0), p(k + 1, 10.0)]));
            out.push(tri([bottom, p(k + 1, 0.0), p(k, 0.0)]));
        }
        out
    }

    /// Two same-height Ø31.8 discs `apart` mm apart (centre to centre), checked against all pairs.
    fn discs_collide(apart: f32) -> bool {
        let (a, b) = (disc(0.0, 15.9, 126), disc(apart, 15.9, 126));
        let ((la, ha), (lb, hb)) = (bounds(&a), bounds(&b));
        let hit = meshes_collide(&a, la, ha, &b, lb, hb);
        let brute = a.iter().any(|(p, pmin, pmax)| b.iter().any(|(q, qmin, qmax)| aabb_overlap(*pmin, *pmax, *qmin, *qmax) && tri_tri_intersect(*p, *q)));
        assert_eq!(hit, brute, "sweep and all-pairs disagree at {apart} mm apart");
        hit
    }

    #[test]
    fn overlapping_same_height_bases_collide() {
        assert!(discs_collide(25.0));
        assert!(discs_collide(10.0));
    }

    #[test]
    fn touching_or_apart_same_height_bases_are_clear() {
        assert!(!discs_collide(31.8));
        assert!(!discs_collide(32.5));
    }

    /// A post body: the side of a cylinder from z 0 to 50 mm in 10 mm rings, `n` segments.
    fn cylinder(r: f32, n: usize) -> Vec<WorldTri> {
        let mut out = Vec::new();
        for ring in 0..5 {
            let (z0, z1) = (ring as f32 * 10.0, ring as f32 * 10.0 + 10.0);
            for k in 0..n {
                quad(&mut out, [at(r, k, n, z0), at(r, k + 1, n, z0), at(r, k + 1, n, z1), at(r, k, n, z1)], true);
            }
        }
        out
    }

    fn bounds(t: &[WorldTri]) -> (Vec3, Vec3) {
        t.iter().fold((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(lo, hi), (_, a, b)| (lo.min(*a), hi.max(*b)))
    }

    /// The CF125C/M lip (inner r 12.953, ~1° facets) around a 126-facet body: `body_r` 12.946 is a
    /// 0.007 mm snug fit (no collision), 13.5 a 0.55 mm overlap (collision). Both are far past the
    /// old 200k pair budget that called every such pair a collision without testing it.
    fn clamp_fit(body_r: f32) -> bool {
        let lip = tube(12.953, 16.13, 8.1, 15.75, 360);
        let body = cylinder(body_r, 126);
        let ((la, ha), (lb, hb)) = (bounds(&lip), bounds(&body));
        let started = std::time::Instant::now();
        let old_a = lip.iter().filter(|(_, a, b)| aabb_overlap(*a, *b, lb, hb)).count();
        let old_b = body.iter().filter(|(_, a, b)| aabb_overlap(*a, *b, la, ha)).count();
        let old = started.elapsed();
        assert!(old_a * old_b > 200_000, "fixture too small: {old_a} x {old_b}");
        let started = std::time::Instant::now();
        let hit = meshes_collide(&lip, la, ha, &body, lb, hb);
        eprintln!("body r {body_r}: {old_a} x {old_b} candidate pairs; old fallback {old:?}, sweep {:?}", started.elapsed());
        // The sweep prunes pairs only; every pair is what a test of all pairs would say.
        let brute = lip.iter().any(|(a, amin, amax)| body.iter().any(|(b, bmin, bmax)| aabb_overlap(*amin, *amax, *bmin, *bmax) && tri_tri_intersect(*a, *b)));
        assert_eq!(hit, brute, "sweep and all-pairs disagree at body r {body_r}");
        hit
    }

    #[test]
    fn snug_clamp_fit_is_not_a_collision() {
        assert!(!clamp_fit(12.946));
    }

    #[test]
    fn clamp_with_half_millimetre_overlap_is_a_collision() {
        assert!(clamp_fit(13.5));
    }

    #[test]
    fn clamp_with_one_millimetre_overlap_is_a_collision() {
        assert!(clamp_fit(14.0));
    }

    #[test]
    fn meshes_collide_rejects_non_intersecting_meshes_with_overlapping_aabbs() {
        // Two L-shaped / disjoint meshes (u16 and unindexed) whose bounding boxes overlap,
        // like two neighbouring post holders whose thumbscrews overlap in OBB space.
        let m_a = Mesh::new(PrimitiveTopology::TriangleList, default())
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.0, 0.0, 0.0], [0.02, 0.0, 0.0], [0.0, 0.02, 0.0]],
            )
            .with_inserted_indices(Indices::U16(vec![0, 1, 2]));
        let m_b = Mesh::new(PrimitiveTopology::TriangleList, default()).with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0.015, 0.015, 0.0], [0.03, 0.015, 0.0], [0.015, 0.03, 0.0]],
        );
        let ta = piece_triangles(&m_a, &GlobalTransform::IDENTITY).unwrap();
        let tb = piece_triangles(&m_b, &GlobalTransform::IDENTITY).unwrap();
        // Broad-phase AABBs overlap ([0..0.02] vs [0.015..0.03]), yet triangles are disjoint.
        assert!(!meshes_collide(&ta, Vec3::ZERO, Vec3::splat(0.02), &tb, Vec3::splat(0.015), Vec3::splat(0.03)));

        // Shifting mesh B onto mesh A across the Z plane produces a real collision.
        let m_c = Mesh::new(PrimitiveTopology::TriangleList, default())
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.004, 0.004, -0.005], [0.004, 0.012, -0.005], [0.004, 0.004, 0.005]],
            )
            .with_inserted_indices(Indices::U32(vec![0, 1, 2]));
        let tc = piece_triangles(&m_c, &GlobalTransform::IDENTITY).unwrap();
        assert!(meshes_collide(
            &ta,
            Vec3::ZERO,
            Vec3::splat(0.02),
            &tc,
            Vec3::new(0.0, 0.0, -0.005),
            Vec3::new(0.02, 0.02, 0.005),
        ));
    }

    /// The check as it was before [`Nearby`]: every pair of pieces, from nothing.
    fn all_pairs(world: &mut World) -> Vec<(NodeId, NodeId)> {
        let doc = world.resource::<SceneIndex>().snapshot.clone().unwrap();
        let mut query = world.query::<(&SceneNode, &Mesh3d, &Aabb, &GlobalTransform)>();
        let pieces: Vec<_> = query
            .iter(world)
            .filter(|(n, ..)| doc.node(n.0).is_some_and(|n| matches!(n.shape, Shape::Part)))
            .map(|(n, mesh, aabb, global)| (n.0, mesh, obb_from_aabb(aabb, global), global))
            .collect();
        let meshes = world.resource::<Assets<Mesh>>();
        let triangles: Vec<_> = pieces.iter().map(|(_, mesh, _, global)| piece_triangles(meshes.get(&mesh.0).unwrap(), global).unwrap()).collect();
        let mut pairs = BTreeSet::new();
        for (i, (a, _, (obb_a, min_a, max_a), _)) in pieces.iter().enumerate() {
            for (j, (b, _, (obb_b, min_b, max_b), _)) in pieces.iter().enumerate().skip(i + 1) {
                if a != b
                    && aabb_overlap(*min_a, *max_a, *min_b, *max_b)
                    && !is_ancestor(&doc, *a, *b)
                    && !is_ancestor(&doc, *b, *a)
                    && obb_overlap(obb_a, obb_b)
                    && meshes_collide(&triangles[i], *min_a, *max_a, &triangles[j], *min_b, *max_b)
                {
                    pairs.insert((*a.min(b), *a.max(b)));
                }
            }
        }
        pairs.into_iter().collect()
    }

    /// The scene of `doc` with everything the check needs, without a renderer.
    pub(crate) fn scene_app(doc: &Document, catalog: std::sync::Arc<lab_catalog::Catalog>) -> App {
        let (tx, _rx) = async_channel::unbounded();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::mesh::MeshPlugin, bevy::transform::TransformPlugin))
            .init_asset::<StandardMaterial>()
            .init_asset::<crate::hole_material::HoleTopMaterial>()
            .init_asset::<Image>()
            .init_resource::<PendingRequests>()
            .init_resource::<GlbLoading>()
            .init_resource::<SettleFrames>()
            .init_resource::<crate::picking::Selection>()
            .insert_resource(crate::host::Shadows(false, false))
            .insert_resource(EventSender::new(tx, || {}))
            .add_plugins((crate::scene::ScenePlugin { document: doc.clone() }, CollidePlugin))
            .insert_resource(CatalogRes(catalog))
            .add_systems(PostUpdate, bevy::camera::visibility::calculate_bounds.in_set(VisibilitySystems::CalculateBounds));
        // As Bevy's visibility plugin does; its ray cast only sees pieces that have one.
        app.world_mut().register_required_components::<Mesh3d, Visibility>();
        app.update();
        app.world_mut().resource_mut::<PendingRequests>().0.clear();
        app
    }

    pub(crate) fn send(app: &mut App, request: FrameRequest) {
        app.world_mut().resource_mut::<PendingRequests>().0 = vec![request];
        app.update();
        app.world_mut().resource_mut::<PendingRequests>().0.clear();
    }

    /// Random edits of a test room: after each one the pairs are those of a check from nothing, and
    /// the check looked at few parts.
    #[test]
    fn checking_only_what_changed_finds_the_same_collisions() {
        use lab_core::glam::{DQuat, DVec3};
        use lab_core::{Attach, Command, History, Parent};
        let catalog = std::sync::Arc::new(lab_catalog::Catalog::load_builtin().0);
        let mut doc = crate::big_room::big_room(&catalog, 160);
        let mut app = scene_app(&doc, catalog.clone());
        let first = all_pairs(app.world_mut());
        assert!(!first.is_empty(), "the room has collisions");
        assert_eq!(app.world().resource::<Collisions>().0, first);

        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let mut history = History::default();
        let (mut done, mut results) = ([0; 9], BTreeSet::new());
        for step in 0..400 {
            let node = doc.nodes[next(doc.nodes.len())].clone();
            let shift = DVec3::new(next(160) as f64 - 80.0, next(160) as f64 - 80.0, next(20) as f64 - 5.0);
            let turn = DQuat::from_rotation_z(next(628) as f64 / 100.0);
            let set = |parent, attach, position, rotation| Command::SetAttach { id: node.id, parent, attach, position, rotation };
            let kind = next(9);
            let changes = match kind {
                0 | 1 => history.execute(&mut doc, set(node.parent, Attach::Free, node.position + shift, node.rotation)),
                2 => history.execute(&mut doc, set(node.parent, Attach::Free, node.position, turn * node.rotation)),
                3 => {
                    let mut copy = node.clone();
                    (copy.id, copy.attach) = (NodeId(doc.next_free_id()), Attach::Free);
                    copy.position += shift;
                    history.execute(&mut doc, Command::PlaceAssembly { nodes: vec![copy] })
                }
                4 if doc.nodes.len() > 120 => history.execute(&mut doc, Command::RemoveNodes(vec![node.id])),
                5 | 6 => match if kind == 5 { history.undo(&mut doc) } else { history.redo(&mut doc) } {
                    Some(result) => result,
                    None => continue,
                },
                // Off its mount, where it is; then onto another part, where it is or beside it.
                7 => {
                    let (Some((p, q)), Some(table)) = (doc.node_pose(node.id), doc.root_platform(node.id)) else { continue };
                    history.execute(&mut doc, set(Parent::Platform(table), Attach::Free, p, q))
                }
                8 => {
                    let on = doc.nodes[next(doc.nodes.len())].id;
                    history.execute(&mut doc, set(Parent::Node(on), Attach::Free, shift / 4.0, node.rotation))
                }
                _ => continue,
            };
            // Onto itself or a part it carries: refused.
            let Ok(changes) = changes else { continue };
            done[kind] += 1;
            send(&mut app, FrameRequest::ApplyChanges(Box::new(doc.clone()), changes));
            let want = all_pairs(app.world_mut());
            assert_eq!(app.world().resource::<Collisions>().0, want, "step {step}, edit {kind}");
            results.insert(want);
            if step % 60 == 59 {
                send(&mut app, FrameRequest::LoadDocument(Box::new(doc.clone())));
                assert_eq!(all_pairs(app.world_mut()), app.world().resource::<Collisions>().0, "loaded again");
            }
        }
        assert!(done.iter().all(|&n| n >= 5) && results.len() > 60, "too few kinds of edit: {done:?}, {} results", results.len());

        // A new catalog draws every part again.
        app.insert_resource(CatalogRes(catalog));
        app.update();
        assert_eq!(all_pairs(app.world_mut()), app.world().resource::<Collisions>().0);
    }

    /// Work counted, not timed: a check from nothing grows with the room, not with its square, and
    /// moving one stack looks at its neighbours only.
    #[test]
    fn the_work_does_not_grow_with_the_square_of_the_room() {
        use lab_core::{Command, History};
        let catalog = std::sync::Arc::new(lab_catalog::Catalog::load_builtin().0);
        let work: Vec<(usize, usize)> = [900, 3600]
            .into_iter()
            .map(|parts| {
                let mut doc = crate::big_room::big_room(&catalog, parts);
                let mut app = scene_app(&doc, catalog.clone());
                let full = app.world().resource::<Nearby>().looked;
                let base = doc.nodes.iter().find(|n| n.name == "S5 base").unwrap().clone();
                let command = Command::SetPlacement { id: base.id, position: base.position + lab_core::glam::DVec3::X, rotation: base.rotation };
                let changes = History::default().execute(&mut doc, command).unwrap();
                send(&mut app, FrameRequest::ApplyChanges(Box::new(doc), changes));
                (full, app.world().resource::<Nearby>().looked)
            })
            .collect();
        println!("boxes looked at (whole room, one stack moved): {work:?}");
        assert!(work[1].0 < 5 * work[0].0, "{work:?}");
        assert!(work[1].1 < 3 * work[0].1 && work[1].1 * 100 < work[1].0, "{work:?}");
    }
}
