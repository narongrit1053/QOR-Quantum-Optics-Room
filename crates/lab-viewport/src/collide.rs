//! Collision detection between placed part nodes (broad-phase OBB + narrow-phase mesh SAT).
//! Runs only when the scene or catalog changes, or when async GLB meshes finish loading.

use bevy::{
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use lab_core::{Document, NodeId, Parent, Shape};

use crate::glb::GlbLoading;
use crate::host::{EventSender, PendingRequests, SettleFrames};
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
        app.init_resource::<Collisions>().add_systems(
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

/// Separating-axis test between two triangles in render space. Each must pierce the other's plane
/// by more than `COLLIDE_TOL`, so touching or skimming triangles do not collide; the edge axes only
/// need a real crossing (a depth there would rule out every facet thinner than the tolerance, so
/// fine CAD meshes could never collide).
pub(crate) fn tri_tri_intersect(a: [Vec3; 3], b: [Vec3; 3]) -> bool {
    let ua = [a[1] - a[0], a[2] - a[1], a[0] - a[2]].map(Vec3::normalize_or_zero);
    let ub = [b[1] - b[0], b[2] - b[1], b[0] - b[2]].map(Vec3::normalize_or_zero);
    let na = ua[0].cross(ua[1]);
    let nb = ub[0].cross(ub[1]);
    if na.length_squared() < 1e-10 || nb.length_squared() < 1e-10 {
        return false;
    }

    let separated_by = |axis: Vec3, tol: f32| -> bool {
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
        (min_b - max_a).max(min_a - max_b) >= -tol
    };
    let separated = |axis: Vec3| separated_by(axis, 0.0);

    if separated_by(na, COLLIDE_TOL) || separated_by(nb, COLLIDE_TOL) {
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
            out.push(([v0, v1, v2], v0.min(v1).min(v2), v0.max(v1).max(v2)));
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
    let (lo, hi) = (wmin_a.max(wmin_b), wmax_a.min(wmax_b));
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

struct PieceBox<'a> {
    id: NodeId,
    obb: Obb,
    wmin: Vec3,
    wmax: Vec3,
    mesh: &'a Mesh3d,
    global: GlobalTransform,
}

#[allow(clippy::too_many_arguments)]
fn detect_collisions(
    pending: Res<PendingRequests>,
    index: Res<SceneIndex>,
    catalog: Res<CatalogRes>,
    loading: Res<GlbLoading>,
    added: Query<(), (With<SceneNode>, Or<(Added<SceneNode>, Added<Mesh3d>, Changed<Mesh3d>, Added<Aabb>)>)>,
    pieces: Query<(&SceneNode, &Mesh3d, &Aabb, &GlobalTransform)>,
    meshes: Res<Assets<Mesh>>,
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

    let mut pairs = Vec::new();
    if let Some(doc) = index.snapshot.as_ref() {
        let boxes: Vec<PieceBox<'_>> = pieces
            .iter()
            .filter_map(|(scene_node, mesh, aabb, global)| {
                let node = doc.node(scene_node.0)?;
                if !matches!(node.shape, Shape::Part) {
                    return None;
                }
                let (obb, wmin, wmax) = obb_from_aabb(aabb, global);
                Some(PieceBox { id: scene_node.0, obb, wmin, wmax, mesh, global: *global })
            })
            .collect();
        let mut piece_tris: Vec<Option<Option<Vec<WorldTri>>>> = vec![None; boxes.len()];

        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (a, b) = (&boxes[i], &boxes[j]);
                if a.id == b.id || is_ancestor(doc, a.id, b.id) || is_ancestor(doc, b.id, a.id) {
                    continue;
                }
                let pair = (a.id.min(b.id), a.id.max(b.id));
                if pairs.contains(&pair) {
                    continue;
                }
                if !aabb_overlap(a.wmin, a.wmax, b.wmin, b.wmax) || !obb_overlap(&a.obb, &b.obb) {
                    continue;
                }
                for idx in [i, j] {
                    if piece_tris[idx].is_none() {
                        piece_tris[idx] = Some(meshes.get(&boxes[idx].mesh.0).and_then(|m| piece_triangles(m, &boxes[idx].global)));
                    }
                }
                let (Some(ta), Some(tb)) = (
                    piece_tris[i].as_ref().and_then(|o| o.as_deref()),
                    piece_tris[j].as_ref().and_then(|o| o.as_deref()),
                ) else {
                    continue;
                };
                if meshes_collide(ta, a.wmin, a.wmax, tb, b.wmin, b.wmax) {
                    pairs.push(pair);
                }
            }
        }
        pairs.sort();
        pairs.dedup();
    }

    if collisions.0 != pairs {
        collisions.0 = pairs.clone();
        events.send(ViewportEvent::Collisions(pairs));
        settle.0 = settle.0.max(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_4;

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
        // Overlapping by 0.1 mm across the edge (below the 0.5 mm penetration threshold).
        let skim = [
            Vec3::new(0.0, 0.1 * MM, -0.01),
            Vec3::new(0.02, 0.1 * MM, -0.01),
            Vec3::new(0.0, -0.02, 0.01),
        ];
        assert!(!tri_tri_intersect(a, skim));
    }

    fn tri(v: [Vec3; 3]) -> WorldTri {
        (v, v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
    }

    /// A point at radius `r` mm, angle `k / n` turns, height `z` mm (render metres, axis Z).
    fn at(r: f32, k: usize, n: usize, z: f32) -> Vec3 {
        let a = std::f32::consts::TAU * k as f32 / n as f32;
        Vec3::new(r * a.cos(), r * a.sin(), z) * MM
    }

    /// A clamp lip: a tube from `r_in` to `r_out` between z0 and z1, `n` segments, all four faces.
    fn tube(r_in: f32, r_out: f32, z0: f32, z1: f32, n: usize) -> Vec<WorldTri> {
        let mut out = Vec::new();
        for k in 0..n {
            for (ra, rb, za, zb) in [(r_in, r_in, z0, z1), (r_out, r_out, z0, z1), (r_in, r_out, z1, z1), (r_in, r_out, z0, z0)] {
                let (p0, p1) = (at(ra, k, n, za), at(ra, k + 1, n, za));
                let (p2, p3) = (at(rb, k + 1, n, zb), at(rb, k, n, zb));
                out.push(tri([p0, p1, p2]));
                out.push(tri([p0, p2, p3]));
            }
        }
        out
    }

    /// A post body: the side of a cylinder from z 0 to 50 mm in 10 mm rings, `n` segments.
    fn cylinder(r: f32, n: usize) -> Vec<WorldTri> {
        let mut out = Vec::new();
        for ring in 0..5 {
            let (z0, z1) = (ring as f32 * 10.0, ring as f32 * 10.0 + 10.0);
            for k in 0..n {
                let (p0, p1, p2, p3) = (at(r, k, n, z0), at(r, k + 1, n, z0), at(r, k + 1, n, z1), at(r, k, n, z1));
                out.push(tri([p0, p1, p2]));
                out.push(tri([p0, p2, p3]));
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
}
