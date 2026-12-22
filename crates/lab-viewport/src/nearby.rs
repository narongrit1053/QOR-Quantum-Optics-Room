//! Which part pieces are near a box or a ray, kept up to date from one collision check to the next.
//! A room-wide check would otherwise compare every pair of parts, and every ray every part.

use std::collections::{HashMap, HashSet};

use bevy::{camera::primitives::Aabb, prelude::*};

/// Edge of a grid cell (render metres), about the size of a small part.
const CELL: f32 = 0.1;
/// A box over more cells than this (a rail, a large mount) is kept in its own list.
const MAX_CELLS: i64 = 64;
/// Boxes are entered this much larger, so rounding never puts a touching ray in the next cell.
const PAD: f32 = 1e-4;

/// An axis-aligned box in render space: lower and upper corner.
pub(crate) type Bounds = (Vec3, Vec3);

/// The world box of a mesh piece.
pub(crate) fn world_bounds(aabb: &Aabb, global: &GlobalTransform) -> Bounds {
    let m = global.affine().matrix3;
    let h = Vec3::from(aabb.half_extents);
    let half = Vec3::from(m.x_axis).abs() * h.x + Vec3::from(m.y_axis).abs() * h.y + Vec3::from(m.z_axis).abs() * h.z;
    let center = global.transform_point(Vec3::from(aabb.center));
    (center - half - PAD, center + half + PAD)
}

fn cell(p: Vec3) -> IVec3 {
    (p / CELL).floor().as_ivec3()
}

fn cells((lo, hi): Bounds) -> impl Iterator<Item = IVec3> {
    let (a, b) = (cell(lo), cell(hi));
    (a.x..=b.x).flat_map(move |x| (a.y..=b.y).flat_map(move |y| (a.z..=b.z).map(move |z| IVec3::new(x, y, z))))
}

fn cell_count((lo, hi): Bounds) -> i64 {
    let (a, b) = (cell(lo).as_i64vec3(), cell(hi).as_i64vec3());
    let n = (b - a + 1).max(bevy::math::I64Vec3::ZERO);
    n.x.saturating_mul(n.y).saturating_mul(n.z)
}

/// Boxes by the grid cells they reach into.
#[derive(Default)]
pub(crate) struct Grid {
    cells: HashMap<IVec3, Vec<(Entity, Bounds)>>,
    large: Vec<(Entity, Bounds)>,
}

impl Grid {
    pub fn insert(&mut self, e: Entity, b: Bounds) {
        if cell_count(b) > MAX_CELLS {
            self.large.push((e, b));
            return;
        }
        for c in cells(b) {
            self.cells.entry(c).or_default().push((e, b));
        }
    }

    /// Takes out what `insert(e, b)` put in.
    pub fn remove(&mut self, e: Entity, b: Bounds) {
        if cell_count(b) > MAX_CELLS {
            self.large.retain(|(o, _)| *o != e);
            return;
        }
        for c in cells(b) {
            if let Some(list) = self.cells.get_mut(&c) {
                list.retain(|(o, _)| *o != e);
                if list.is_empty() {
                    self.cells.remove(&c);
                }
            }
        }
    }

    /// Every box that overlaps `b`, once each. Returns how many boxes it looked at.
    pub fn overlapping(&self, b: Bounds, mut found: impl FnMut(Entity)) -> usize {
        let hit = |o: &Bounds| !(o.1.cmplt(b.0).any() || b.1.cmplt(o.0).any());
        let mut looked = self.large.len();
        self.large.iter().filter(|(_, o)| hit(o)).for_each(|(e, _)| found(*e));
        // Two boxes that share several cells are reported in the one holding the lower corner of
        // their overlap.
        let mut visit = |c: IVec3, list: &[(Entity, Bounds)]| {
            looked += list.len();
            list.iter().filter(|(_, o)| hit(o) && cell(o.0.max(b.0)) == c).for_each(|(e, _)| found(*e));
        };
        if cell_count(b) > self.cells.len() as i64 {
            self.cells.iter().for_each(|(c, list)| visit(*c, list));
        } else {
            cells(b).for_each(|c| self.cells.get(&c).into_iter().for_each(|list| visit(c, list)));
        }
        looked
    }

    /// The boxes in the cells the ray passes within `length`, once each (a few of them missed by the
    /// ray), and every large one.
    pub fn along(&self, ray: Ray3d, length: f32) -> Vec<Entity> {
        let mut out: Vec<Entity> = self.large.iter().map(|(e, _)| *e).collect();
        let mut seen = HashSet::new();
        let (o, d) = (ray.origin, *ray.direction);
        let (mut at, end) = (cell(o), cell(o + d * length));
        let step = d.signum().as_ivec3();
        // Distance along the ray to the next cell border, per axis, from the ray's start each time.
        let next = |at: IVec3, k: usize| {
            if d[k] == 0.0 {
                return f32::INFINITY;
            }
            ((at[k] + i32::from(step[k] > 0)) as f32 * CELL - o[k]) / d[k]
        };
        for _ in 0..=(end - at).abs().element_sum() + 3 {
            for (e, _) in self.cells.get(&at).into_iter().flatten() {
                if seen.insert(*e) {
                    out.push(*e);
                }
            }
            let t = [next(at, 0), next(at, 1), next(at, 2)];
            let k = if t[0] <= t[1] && t[0] <= t[2] { 0 } else if t[1] <= t[2] { 1 } else { 2 };
            if t[k] > length {
                break;
            }
            at[k] += step[k];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use bevy::picking::mesh_picking::ray_cast::ray_aabb_intersection_3d;
    use bevy::shape::Aabb3d;

    use super::*;

    fn rng(seed: u64) -> impl FnMut(f32, f32) -> f32 {
        let mut s = seed;
        move |lo, hi| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            lo + (hi - lo) * ((s >> 40) as f32 / (1u64 << 24) as f32)
        }
    }

    /// Random boxes, some large, some touching cell borders, some taken out again: the grid finds
    /// what a look at every box finds.
    #[test]
    fn the_grid_finds_every_box_a_full_look_finds() {
        let mut r = rng(7);
        let mut grid = Grid::default();
        let mut all: Vec<(Entity, Bounds)> = Vec::new();
        for i in 0..600u32 {
            let snap = |v: f32| if i % 5 == 0 { (v / CELL).round() * CELL } else { v };
            let lo = Vec3::new(snap(r(-1.5, 1.5)), snap(r(-0.3, 0.3)), snap(r(-1.5, 1.5)));
            let top = if i % 40 == 0 { 2.0 } else { 0.15 };
            let b = (lo, lo + Vec3::new(snap(r(0.0, top)), snap(r(0.0, 0.1)), snap(r(0.0, top))));
            let e = Entity::from_raw_u32(i).unwrap();
            grid.insert(e, b);
            all.push((e, b));
        }
        for (e, b) in all.split_off(500) {
            grid.remove(e, b);
        }
        assert!(!grid.large.is_empty());
        for (_, b) in all.iter().chain(&[(Entity::PLACEHOLDER, (Vec3::splat(-9.0), Vec3::splat(9.0)))]) {
            let mut got = Vec::new();
            grid.overlapping(*b, |e| got.push(e));
            got.sort();
            let mut want: Vec<Entity> = all.iter().filter(|(_, o)| o.0.cmple(b.1).all() && b.0.cmple(o.1).all()).map(|(e, _)| *e).collect();
            want.sort();
            assert_eq!(got, want);
        }
        for k in 0..400 {
            let from = Vec3::new(r(-2.0, 2.0), r(-0.3, 0.3), r(-2.0, 2.0));
            // Every third ray runs along an axis, as most beams do.
            let to = if k % 3 == 0 { from + [Vec3::X, -Vec3::X, Vec3::Z][k % 9 / 3] } else { Vec3::new(r(-2.0, 2.0), r(-0.3, 0.3), r(-2.0, 2.0)) };
            let ray = Ray3d::new(from, Dir3::new(to - from).unwrap());
            let length = r(0.0, 3.0);
            let got = grid.along(ray, length);
            assert_eq!(got.iter().collect::<HashSet<_>>().len(), got.len());
            for (e, b) in &all {
                // Entered 0.05 mm inside the box, so rounding at its faces does not matter.
                let shape = Aabb3d::new((b.0 + b.1) / 2.0, ((b.1 - b.0 - PAD) / 2.0).max(Vec3::ZERO));
                if ray_aabb_intersection_3d(ray, &shape, &bevy::math::Affine3A::IDENTITY).is_some_and(|t| t <= length) {
                    assert!(got.contains(e), "ray {ray:?} to {length} misses {b:?}");
                }
            }
        }
    }
}
