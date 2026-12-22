//! Beam trace and Gaussian beam size (docs/M6-PLAN.md section A, DESIGN.md §10 "Beam paths").
//!
//! Sequential ray trace of the beam axis through the optical ports of the placed parts, with a
//! Gaussian q-parameter carried per segment (ABCD, 1/e² radius `w`). Units: mm, radians, room
//! frame (+Z up). Pure and deterministic: the viewport and the app call the same functions.

pub mod coupling;
pub mod pol;

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};

use glam::{DAffine3, DQuat, DVec3};
use lab_core::part::{ParamValue, PartDef};
use lab_core::{Document, NodeId, Shape};
pub use pol::{field_from, horizontal, isolator, mirror, pbs, plate_axis, polarizer, polarization_of, waveplate, Field, Polarization};

/// Port radius when a part gives no clear aperture.
pub const DEFAULT_RADIUS: f64 = 12.7;
/// Fraction of power a beam splitter reflects when the node gives no `bs_reflect`.
pub const DEFAULT_REFLECT: f64 = 0.5;
/// First-order power fraction of an AOM when the node gives no `aom_efficiency`.
pub const DEFAULT_AOM_EFFICIENCY: f64 = 0.8;
/// AOM first-order deflection when the node gives no `aom_deflection_deg`.
pub const DEFAULT_AOM_DEFLECTION_DEG: f64 = 2.0;
/// Dichroic cutoff when the node gives no `dichroic_cutoff_nm`.
pub const DEFAULT_CUTOFF_NM: f64 = 650.0;
/// Collimated beam diameter an output fiber collimator emits when the coupler gives no `fiber_mfd_mm`.
pub const DEFAULT_FIBER_MFD: f64 = 1.0;
/// Lens focal length when a lens gives no `focal_length_mm`.
pub const DEFAULT_FOCAL_LENGTH: f64 = 100.0;
/// Most segments traced per source; then the trace stops.
pub const MAX_SEGMENTS: usize = 64;
/// Longest segment: a beam that hits nothing ends here.
pub const MAX_SEGMENT_LENGTH: f64 = 5000.0;
/// Rays weaker than this (fraction of source power) are dropped.
pub const MIN_POWER: f64 = 1e-4;
/// A beam wider than this fraction of an optic's clear aperture counts as clipped.
pub const CLIP_FRACTION: f64 = 0.7;
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    Source,
    Mirror,
    Lens,
    /// Non-polarizing beam splitter: reflects `ratio` of the power (default 50/50).
    Bs,
    /// Polarizing beam splitter: p transmits, s reflects.
    Pbs,
    Hwp,
    Qwp,
    /// Faraday isolator: polarizer at `angle_deg`, 45° Faraday rotation, analyzer at `angle_deg + 45°`; the return pass is blocked.
    Isolator,
    /// Ideal linear polarizer: passes the component along `angle_deg`.
    Polarizer,
    /// Ideal dichroic mirror: reflects below `cutoff_nm` (above it when `reflect_above`), transmits the rest.
    Dichroic,
    /// AOM: first order (`ratio` of the power) turns by `angle_deg` about the lab vertical; the rest continues.
    Aom,
    /// Iris, legacy waveplate, anything unknown: the beam passes unchanged.
    Pass,
    /// Dump, detector, fiber: the beam ends here.
    Stop,
}

impl PortKind {
    pub fn from_kind(kind: &str) -> Self {
        match kind {
            "source" => PortKind::Source,
            "mirror" => PortKind::Mirror,
            "lens" => PortKind::Lens,
            "splitter" | "bs" => PortKind::Bs,
            "pbs" => PortKind::Pbs,
            "hwp" => PortKind::Hwp,
            "qwp" => PortKind::Qwp,
            "isolator" => PortKind::Isolator,
            "polarizer" => PortKind::Polarizer,
            "dichroic" => PortKind::Dichroic,
            "aom" => PortKind::Aom,
            "dump" | "detector" | "fiber" => PortKind::Stop,
            _ => PortKind::Pass,
        }
    }

    /// [`from_kind`](Self::from_kind), but the generic legacy kinds that catalog imports wrote
    /// ("splitter", "waveplate") are read from the part's name and category: a polarizing
    /// splitter is a PBS, a half-/quarter-wave plate an HWP/QWP.
    pub fn of(kind: &str, def: &PartDef) -> Self {
        let text = format!("{} {} {}", def.name, def.category, def.tags.join(" ")).to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
        match kind {
            "splitter" if has(&["polariz", "polaris", "pbs"]) => PortKind::Pbs,
            "waveplate" if has(&["half-wave", "half wave", "λ/2"]) => PortKind::Hwp,
            "waveplate" if has(&["quarter-wave", "quarter wave", "λ/4"]) => PortKind::Qwp,
            _ => Self::from_kind(kind),
        }
    }
}

/// An optical surface in world space: a disc of `radius` around `origin`, normal `normal`.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub node: NodeId,
    pub port: String,
    pub kind: PortKind,
    pub origin: DVec3,
    pub normal: DVec3,
    pub radius: f64,
    pub focal_length: Option<f64>,
    /// Plate, polarizer or isolator axis angle from the lab horizontal, or the AOM deflection, degrees.
    pub angle_deg: f64,
    /// Beam splitter reflectance or AOM first-order efficiency, 0 to 1.
    pub ratio: f64,
    /// Dichroic cutoff wavelength, nm, and which side reflects.
    pub cutoff_nm: f64,
    pub reflect_above: bool,
    /// Fiber coupler linked to an output collimator: the node, and the radius (mm) of the beam it emits.
    pub link: Option<(NodeId, f64)>,
    /// Horizontal fallback where the port normal is vertical.
    pub frame_x: DVec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub node: NodeId,
    pub origin: DVec3,
    pub dir: DVec3,
    pub wavelength_nm: f64,
    /// 1/e² radius at the exit, where the beam has its waist.
    pub waist_mm: f64,
    pub m2: f64,
    pub pol: Polarization,
    /// Horizontal for a vertical beam, where `Z x dir` is undefined.
    pub frame_x: DVec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub source: NodeId,
    pub start: DVec3,
    pub end: DVec3,
    /// 1/e² radius at `start` and `end`.
    pub w_start: f64,
    pub w_end: f64,
    /// Waist position and radius when the waist lies inside the segment.
    pub waist: Option<(DVec3, f64)>,
    /// The port the segment ends on; `None` when it runs out into free space or is blocked.
    pub hit: Option<(NodeId, String)>,
    /// The unregistered part that stopped the beam.
    pub blocked: Option<NodeId>,
    /// 0 for the main beam, +1 per splitter reflection or transmission.
    pub depth: u32,
    pub field: Field,
    /// `field.power()`.
    pub power: f64,
    /// Gaussian q at `start` as (Re, Im), and lam*M2 (mm).
    pub q_start: (f64, f64),
    pub lm2: f64,
    /// Horizontal fallback for this ray, carried from the source.
    pub frame_x: DVec3,
    /// Optical path from the source to `start`.
    pub path_start: f64,
    /// The laser's wavelength when this was traced.
    pub wavelength_nm: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    pub segments: Vec<Segment>,
}

impl Trace {
    /// Takes the beams of `lasers` from `new`, each in the place its old ones had (a laser without
    /// old beams goes last). The segments of every other laser stay as they are, and each laser's
    /// segments stay together in trace order, which `chain_to` relies on.
    pub fn replace(&mut self, lasers: &[NodeId], new: &Trace) {
        for &laser in lasers {
            let at = self.segments.iter().position(|s| s.source == laser).unwrap_or(self.segments.len());
            self.segments.retain(|s| s.source != laser);
            self.segments.splice(at..at, new.segments.iter().filter(|s| s.source == laser).cloned());
        }
    }

    /// 1/e² radius where the beam first hits `node`.
    pub fn radius_at(&self, node: NodeId) -> Option<f64> {
        self.segments.iter().find(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == node)).map(|s| s.w_end)
    }
}

/// A beam that is too wide for the optic it hits.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub node: NodeId,
    pub port: String,
    /// Beam diameter 2w and clear aperture 2r at the hit, mm.
    pub beam_diameter: f64,
    pub aperture: f64,
}

impl Trace {
    /// Optics whose clear aperture is narrower than `beam diameter / CLIP_FRACTION`: the worst pass per
    /// port. Sources and stops (dumps, detectors, fibers) do not clip.
    pub fn clipped(&self, ports: &[Port]) -> Vec<Clip> {
        let mut out: Vec<Clip> = Vec::new();
        for s in &self.segments {
            let Some((node, name)) = &s.hit else { continue };
            let Some(p) = find_port(ports, *node, name) else { continue };
            let (d, a) = (2.0 * s.w_end, 2.0 * p.radius);
            if matches!(p.kind, PortKind::Source | PortKind::Stop) || d <= CLIP_FRACTION * a {
                continue;
            }
            match out.iter_mut().find(|c| c.node == *node && c.port == *name) {
                Some(c) if c.beam_diameter >= d => {}
                Some(c) => c.beam_diameter = d,
                None => out.push(Clip { node: *node, port: name.clone(), beam_diameter: d, aperture: a }),
            }
        }
        out
    }
}

/// Probe radius: how close to a segment's axis a point counts as on the beam.
pub const PROBE_TOL_MM: f64 = 2.0;

/// What a probe reads where it meets one pass of a beam.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeReading {
    pub source: NodeId,
    pub segment: usize,
    pub w: f64,
    pub pol: Polarization,
    pub power: f64,
    /// Optical path from the source to the probed point.
    pub distance: f64,
}

impl Segment {
    /// Exact 1/e² radius at point `p` of the segment (projected onto its axis).
    pub fn w_at(&self, p: DVec3) -> f64 {
        gauss_w(self.q_start.0 + self.start.distance(p), self.q_start.1, self.lm2)
    }

    /// Polarization state of the beam along this segment.
    pub fn polarization(&self) -> Polarization {
        let dir = (self.end - self.start).normalize_or_zero();
        polarization_of(&self.field, dir, horizontal(dir, self.frame_x))
    }
}

impl Trace {
    /// Optical path from the source to the end of segment `i`.
    pub fn path_length(&self, i: usize) -> f64 {
        let s = &self.segments[i];
        s.path_start + s.start.distance(s.end)
    }

    /// Every pass of a beam within `tol` of `at`. Segments span `[0, len)`, so a joint counts once.
    pub fn probe(&self, at: DVec3, tol: f64) -> Vec<ProbeReading> {
        let mut out = Vec::new();
        if !at.is_finite() {
            return out;
        }
        for (i, s) in self.segments.iter().enumerate() {
            let len = s.start.distance(s.end);
            if len < EPS {
                continue;
            }
            let dir = (s.end - s.start) / len;
            let t = (at - s.start).dot(dir);
            // A joint belongs to the outgoing segment; only a chain's first segment has a start cap.
            let continues = s.path_start > 0.0;
            if t >= len - EPS || (continues && t < -EPS) {
                continue;
            }
            let t = t.max(0.0);
            let closest = s.start + dir * t;
            if closest.distance(at) > tol {
                continue;
            }
            out.push(ProbeReading {
                source: s.source,
                segment: i,
                w: s.w_at(closest),
                pol: s.polarization(),
                power: s.power,
                distance: s.path_start + t,
            });
        }
        out
    }
}

/// 1/e² radius from q = re + i·im (mm) and λ·M² (mm).
fn gauss_w(re: f64, im: f64, lm2: f64) -> f64 {
    // w = sqrt(-λM² / (π Im(1/q))), Im(1/q) = -im / |q|².
    (lm2 * (re * re + im * im) / (PI * im)).sqrt()
}

/// Gaussian q-parameter `q = z + i·zR` (mm) with the beam's λ·M² (mm).
#[derive(Clone, Copy, Debug)]
struct Beam {
    re: f64,
    im: f64,
    lm2: f64,
}

impl Beam {
    fn w(&self) -> f64 {
        gauss_w(self.re, self.im, self.lm2)
    }

    fn propagate(self, d: f64) -> Self {
        Beam { re: self.re + d, ..self }
    }

    /// Thin lens: 1/q' = 1/q - 1/f.
    fn lens(self, f: f64) -> Self {
        let n = self.re * self.re + self.im * self.im;
        let (a, b) = (self.re / n - 1.0 / f, -self.im / n);
        let m = a * a + b * b;
        Beam { re: a / m, im: -b / m, ..self }
    }
}

struct Ray {
    wavelength_nm: f64,
    origin: DVec3,
    dir: DVec3,
    beam: Beam,
    field: Field,
    frame_x: DVec3,
    /// Index of the port the ray left from.
    from: Option<usize>,
    depth: u32,
    path_start: f64,
}

/// Traces every source through `ports`.
pub fn trace(sources: &[Source], ports: &[Port]) -> Trace {
    trace_with(sources, ports, &|_, _, _, _| None)
}

/// `block(origin, unit_dir, max_dist, own)`: see [`trace_with`].
type BlockFn<'a> = dyn Fn(DVec3, DVec3, f64, &[Option<NodeId>]) -> Option<(NodeId, f64)> + 'a;

/// Traces every source through `ports`, stopping early when `block(origin, unit_dir, max_dist, own)`
/// returns a closer blocking part `(node, distance_mm)`. `own` holds the optic nodes the segment
/// starts from and ends on; their mounts (ancestor chains) must not count as blockers.
pub fn trace_with(
    sources: &[Source],
    ports: &[Port],
    block: &BlockFn,
) -> Trace {
    let mut segments = Vec::new();
    for s in sources {
        let dir = s.dir.normalize_or_zero();
        if dir == DVec3::ZERO || s.waist_mm <= 0.0 || s.wavelength_nm <= 0.0 {
            continue;
        }
        let lm2 = s.wavelength_nm * 1e-6 * s.m2.max(1.0);
        let zr = std::f64::consts::PI * s.waist_mm * s.waist_mm / lm2;
        let from = ports.iter().position(|p| p.node == s.node && p.kind == PortKind::Source);
        let field = field_from(s.pol, dir, horizontal(dir, s.frame_x));
        let beam = Beam { re: 0.0, im: zr, lm2 };
        let mut stack = vec![Ray { wavelength_nm: s.wavelength_nm, origin: s.origin, dir, beam, field, frame_x: s.frame_x, from, depth: 0, path_start: 0.0 }];
        let mut count = 0;
        while let Some(ray) = stack.pop() {
            if count == MAX_SEGMENTS {
                break;
            }
            count += 1;
            let mut hit = nearest_hit(&ray, ports);
            let mut d = hit.map_or(MAX_SEGMENT_LENGTH, |(_, t)| t);
            let mut blocked = None;
            let own = [hit.map(|(i, _)| ports[i].node), ray.from.map(|i| ports[i].node)];
            if let Some((node, t)) = block(ray.origin, ray.dir, d, &own)
                && t < d
            {
                d = t;
                hit = None;
                blocked = Some(node);
            }
            let end = ray.origin + ray.dir * d;
            let out = ray.beam.propagate(d);
            let waist = (ray.beam.re < 0.0 && -ray.beam.re < d).then(|| {
                let z = -ray.beam.re;
                (ray.origin + ray.dir * z, Beam { re: 0.0, ..ray.beam }.w())
            });
            segments.push(Segment {
                source: s.node,
                start: ray.origin,
                end,
                w_start: ray.beam.w(),
                w_end: out.w(),
                waist,
                hit: hit.map(|(i, _)| (ports[i].node, ports[i].port.clone())),
                blocked,
                depth: ray.depth,
                field: ray.field,
                power: ray.field.power(),
                q_start: (ray.beam.re, ray.beam.im),
                lm2: ray.beam.lm2,
                frame_x: ray.frame_x,
                path_start: ray.path_start,
                wavelength_nm: ray.wavelength_nm,
            });
            let Some((i, _)) = hit else { continue };
            let p = &ports[i];
            let next = |dir: DVec3, beam: Beam, depth: u32| Ray {
                wavelength_nm: ray.wavelength_nm,
                origin: end,
                dir,
                beam,
                field: ray.field,
                frame_x: ray.frame_x,
                from: Some(i),
                depth,
                path_start: ray.path_start + d,
            };
            let reflected = ray.dir - 2.0 * ray.dir.dot(p.normal) * p.normal;
            let mut push = |r: Ray| {
                if r.field.power() >= MIN_POWER {
                    stack.push(r);
                }
            };
            match p.kind {
                PortKind::Source => {}
                // A fiber coupler linked to an output collimator relaunches the beam there.
                PortKind::Stop => {
                    let Some((target, radius)) = p.link else { continue };
                    let Some(j) = ports.iter().position(|q| q.node == target && q.kind == PortKind::Stop && q.node != p.node) else {
                        continue;
                    };
                    let q = &ports[j];
                    let state = polarization_of(&ray.field, ray.dir, horizontal(ray.dir, ray.frame_x));
                    let field = field_from(state, q.normal, horizontal(q.normal, q.frame_x)).scale(ray.field.power().sqrt());
                    let beam = Beam { re: 0.0, im: PI * radius * radius / ray.beam.lm2, lm2: ray.beam.lm2 };
                    push(Ray {
                        wavelength_nm: ray.wavelength_nm,
                        origin: q.origin,
                        dir: q.normal,
                        beam,
                        field,
                        frame_x: q.frame_x,
                        from: Some(j),
                        depth: ray.depth,
                        path_start: ray.path_start + d,
                    });
                }
                PortKind::Pass => push(next(ray.dir, out, ray.depth)),
                PortKind::Isolator => {
                    let field = isolator(ray.field, ray.dir, p.normal, p.frame_x, p.angle_deg);
                    push(Ray { field, ..next(ray.dir, out, ray.depth) });
                }
                PortKind::Mirror => push(Ray { field: mirror(ray.field, p.normal), ..next(reflected, out, ray.depth) }),
                PortKind::Polarizer => {
                    let field = polarizer(ray.field, ray.dir, p.normal, p.frame_x, p.angle_deg);
                    push(Ray { field, ..next(ray.dir, out, ray.depth) });
                }
                PortKind::Dichroic if (ray.wavelength_nm < p.cutoff_nm) != p.reflect_above => {
                    push(Ray { field: mirror(ray.field, p.normal), ..next(reflected, out, ray.depth) });
                }
                PortKind::Dichroic => push(next(ray.dir, out, ray.depth)),
                // Pushed last = traced first: the undiffracted beam before the first order.
                PortKind::Aom => {
                    let turn = DQuat::from_rotation_z(p.angle_deg.to_radians());
                    let first = Ray {
                        field: ray.field.scale(p.ratio.sqrt()).map(|v| turn * v),
                        frame_x: turn * ray.frame_x,
                        ..next(turn * ray.dir, out, ray.depth + 1)
                    };
                    push(first);
                    push(Ray { field: ray.field.scale((1.0 - p.ratio).sqrt()), ..next(ray.dir, out, ray.depth) });
                }
                PortKind::Lens => {
                    let f = p.focal_length.unwrap_or(DEFAULT_FOCAL_LENGTH);
                    push(next(ray.dir, out.lens(f), ray.depth));
                }
                PortKind::Hwp | PortKind::Qwp => {
                    let gamma = if p.kind == PortKind::Hwp { PI } else { FRAC_PI_2 };
                    let fast = plate_axis(p.normal, p.frame_x, p.angle_deg, ray.dir);
                    push(Ray { field: waveplate(ray.field, ray.dir, fast, gamma), ..next(ray.dir, out, ray.depth) });
                }
                // Pushed last = traced first: the transmitted beam before the reflected one.
                PortKind::Bs => {
                    let (r, t) = (ray.field.scale(p.ratio.sqrt()), ray.field.scale((1.0 - p.ratio).sqrt()));
                    push(Ray { field: mirror(r, p.normal).phase_i(), ..next(reflected, out, ray.depth + 1) });
                    push(Ray { field: t, ..next(ray.dir, out, ray.depth + 1) });
                }
                PortKind::Pbs => {
                    let (t, r) = pbs(ray.field, ray.dir, p.normal);
                    push(Ray { field: mirror(r, p.normal), ..next(reflected, out, ray.depth + 1) });
                    push(Ray { field: t, ..next(ray.dir, out, ray.depth + 1) });
                }
            }
        }
    }
    Trace { segments }
}

/// The port `name` of part `node`. The ports come from [`scene`] in the order of the parts, which is
/// that of their ids, so halving the list finds it; in another order every port is looked at.
pub fn find_port<'a>(ports: &'a [Port], node: NodeId, name: &str) -> Option<&'a Port> {
    let from = ports.partition_point(|p| p.node < node);
    let own = ports[from..].iter().take_while(|p| p.node == node).find(|p| p.port == name);
    own.or_else(|| ports.iter().find(|p| p.node == node && p.port == name))
}

/// Nearest port plane the ray crosses inside the port's radius: (port index, distance).
fn nearest_hit(ray: &Ray, ports: &[Port]) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    for (i, p) in ports.iter().enumerate() {
        if Some(i) == ray.from {
            continue;
        }
        let denom = ray.dir.dot(p.normal);
        if denom.abs() < 1e-12 {
            continue;
        }
        let t = (p.origin - ray.origin).dot(p.normal) / denom;
        if t <= EPS || t > MAX_SEGMENT_LENGTH || best.is_some_and(|(_, b)| b <= t) {
            continue;
        }
        if (ray.origin + ray.dir * t).distance(p.origin) <= p.radius {
            best = Some((i, t));
        }
    }
    best
}

/// World pose of a node: compose node position/rotation up the parent chain, then the platform
/// frame (position, rotation_z, top_height) or the room. Same convention as lab-viewport/src/sync.rs.
pub fn world_pose(doc: &Document, id: NodeId) -> Option<DAffine3> {
    let (position, rotation) = doc.node_pose(id)?;
    let local = DAffine3::from_rotation_translation(rotation, position);
    match doc.root_platform(id) {
        Some(p) => {
            let (origin, rot_z) = doc.platform_pose(p)?;
            Some(DAffine3::from_rotation_translation(DQuat::from_rotation_z(rot_z), origin) * local)
        }
        None => Some(local),
    }
}

fn param(doc_node: &lab_core::Node, key: &str) -> Option<f64> {
    doc_node.params.get(key).and_then(ParamValue::as_f64)
}

/// Diameter (mm) of the fiber mode of a coupler or output collimator: the node's `fiber_mfd_mm`, the
/// part's `fiber_mfd_mm` meta, else [`DEFAULT_FIBER_MFD`].
pub fn fiber_mfd_mm(node: &lab_core::Node, def: &PartDef) -> f64 {
    let usable = |m: &f64| m.is_finite() && *m > 0.0;
    param(node, "fiber_mfd_mm")
        .filter(usable)
        .or_else(|| def.meta.get("fiber_mfd_mm").and_then(|m| m.trim().parse().ok()).filter(usable))
        .unwrap_or(DEFAULT_FIBER_MFD)
}

/// Sources and ports of every node, in world space. `part` looks a catalog def up by id.
pub fn scene(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>) -> (Vec<Source>, Vec<Port>) {
    let (mut sources, mut ports) = (Vec::new(), Vec::new());
    // A room has many copies of few parts: each is looked up (and copied) once.
    let mut defs: HashMap<&str, Option<PartDef>> = HashMap::new();
    for node in &doc.nodes {
        if !matches!(node.shape, Shape::Part) {
            continue;
        }
        let def = defs.entry(&node.part).or_insert_with(|| part(&node.part).filter(|d| !d.optical_ports.is_empty()));
        let Some(def) = def else { continue };
        let Some(pose) = world_pose(doc, node.id) else { continue };
        // A node's own `focal_length_mm` (negative allowed, never 0) wins over the part's.
        let usable = |f: &f64| f.is_finite() && *f != 0.0;
        let focal_length = param(node, "focal_length_mm")
            .filter(usable)
            .or_else(|| def.meta.get("focal_length_mm").and_then(|f| f.trim().parse::<f64>().ok()).filter(usable));
        let beam_on = !matches!(node.params.get("beam_on"), Some(ParamValue::Flag(false)));
        for op in &def.optical_ports {
            let kind = PortKind::of(&op.kind, def);
            let origin = pose.transform_point3(op.frame.origin);
            let normal = pose.transform_vector3(op.frame.z).normalize_or_zero();
            if kind == PortKind::Source && beam_on {
                sources.push(Source {
                    node: node.id,
                    origin,
                    dir: normal,
                    wavelength_nm: param(node, "beam_wavelength_nm").unwrap_or(780.0),
                    waist_mm: param(node, "beam_waist_mm").unwrap_or(0.5),
                    m2: param(node, "beam_m2").unwrap_or(1.0),
                    pol: Polarization {
                        azimuth_deg: param(node, "beam_pol_angle_deg").unwrap_or(0.0),
                        ellipticity_deg: param(node, "beam_pol_ellipticity_deg").unwrap_or(0.0),
                    },
                    frame_x: pose.transform_vector3(op.frame.x),
                });
            }
            ports.push(Port {
                node: node.id,
                port: op.name.clone(),
                kind,
                origin,
                normal,
                radius: op.clear_aperture.map_or(DEFAULT_RADIUS, |a| a / 2.0),
                focal_length: (kind == PortKind::Lens).then_some(focal_length.unwrap_or(DEFAULT_FOCAL_LENGTH)),
                angle_deg: match kind {
                    PortKind::Hwp | PortKind::Qwp => param(node, "wp_angle_deg").unwrap_or(0.0),
                    PortKind::Isolator => param(node, "iso_angle_deg").unwrap_or(0.0),
                    PortKind::Polarizer => param(node, "pol_angle_deg").unwrap_or(0.0),
                    PortKind::Aom => param(node, "aom_deflection_deg").unwrap_or(DEFAULT_AOM_DEFLECTION_DEG),
                    _ => 0.0,
                },
                ratio: match kind {
                    PortKind::Aom => param(node, "aom_efficiency").unwrap_or(DEFAULT_AOM_EFFICIENCY),
                    _ => param(node, "bs_reflect").unwrap_or(DEFAULT_REFLECT),
                }
                .clamp(0.0, 1.0),
                cutoff_nm: param(node, "dichroic_cutoff_nm").unwrap_or(DEFAULT_CUTOFF_NM),
                reflect_above: matches!(node.params.get("dichroic_reflect_above"), Some(ParamValue::Flag(true))),
                link: (op.kind == "fiber")
                    .then(|| param(node, "linked_to"))
                    .flatten()
                    .map(|id| (NodeId(id as u64), fiber_mfd_mm(node, def) / 2.0)),
                frame_x: pose.transform_vector3(op.frame.x),
            });
        }
    }
    (sources, ports)
}

/// [`scene`] + [`trace`].
pub fn trace_document(doc: &Document, part: &dyn Fn(&str) -> Option<PartDef>) -> Trace {
    let (sources, ports) = scene(doc, part);
    trace(&sources, &ports)
}

/// [`scene`] + [`trace_with`], for every laser or `only` some: the lasers traced (those that are
/// on) and their beams.
pub fn trace_lasers(
    doc: &Document,
    part: &dyn Fn(&str) -> Option<PartDef>,
    only: Option<&[NodeId]>,
    block: &BlockFn,
) -> (Vec<NodeId>, Trace) {
    let (mut sources, ports) = scene(doc, part);
    sources.retain(|s| only.is_none_or(|ids| ids.contains(&s.node)));
    let mut lasers: Vec<NodeId> = sources.iter().map(|s| s.node).collect();
    lasers.dedup();
    (lasers, trace_with(&sources, &ports, block))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, PI};

    use glam::DVec2;
    use lab_core::part::{Frame, Geometry, OpticalPort};
    use lab_core::{Attach, Finish, Node, Outline, Parent, Platform, PlatformId, PlatformKind, Support, Surface};

    use super::*;

    fn source() -> Source {
        Source { node: NodeId(1), origin: DVec3::ZERO, dir: DVec3::Y, wavelength_nm: 780.0, waist_mm: 0.5, m2: 1.0, pol: Polarization::default(), frame_x: DVec3::X }
    }

    fn port(node: u64, kind: PortKind, origin: DVec3, normal: DVec3) -> Port {
        Port {
            node: NodeId(node),
            port: "p".into(),
            kind,
            origin,
            normal: normal.normalize(),
            radius: 12.7,
            focal_length: (kind == PortKind::Lens).then_some(100.0),
            angle_deg: 0.0,
            ratio: DEFAULT_REFLECT,
            cutoff_nm: DEFAULT_CUTOFF_NM,
            reflect_above: false,
            link: None,
            frame_x: DVec3::X,
        }
    }

    fn plate(node: u64, kind: PortKind, y: f64, angle_deg: f64) -> Port {
        Port { angle_deg, ..port(node, kind, DVec3::new(0.0, y, 0.0), DVec3::Y) }
    }

    fn pbs_port(node: u64, y: f64) -> Port {
        port(node, PortKind::Pbs, DVec3::new(0.0, y, 0.0), DVec3::new(FRAC_1_SQRT_2, FRAC_1_SQRT_2, 0.0))
    }

    fn src_pol(azimuth_deg: f64) -> Source {
        Source { pol: Polarization { azimuth_deg, ellipticity_deg: 0.0 }, ..source() }
    }

    #[test]
    fn mirror_at_45_degrees_turns_the_beam_by_90() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[m]);
        assert_eq!(t.segments.len(), 2);
        let (a, b) = (&t.segments[0], &t.segments[1]);
        assert_eq!(a.hit, Some((NodeId(2), "p".into())));
        assert!(a.end.distance(DVec3::new(0.0, 200.0, 0.0)) < 1e-9);
        let (da, db) = ((a.end - a.start).normalize(), (b.end - b.start).normalize());
        assert!(da.dot(db).abs() < 1e-9, "{da} {db}");
        assert!(db.distance(DVec3::X) < 1e-9, "{db}");
        assert_eq!(b.hit, None);
        assert!((b.end - b.start).length() - MAX_SEGMENT_LENGTH < 1e-9);
        assert_eq!(t.radius_at(NodeId(2)), Some(a.w_end));
    }

    /// Two lasers side by side: tracing one again takes only its beams, in its place and order.
    #[test]
    fn replacing_one_laser_leaves_the_others_and_the_order() {
        let other = Source { node: NodeId(9), origin: DVec3::new(500.0, 0.0, 0.0), ..source() };
        let m = |y: f64| port(2, PortKind::Mirror, DVec3::new(0.0, y, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let mut t = trace(&[source(), other.clone()], &[m(200.0)]);
        let before = t.clone();
        t.replace(&[NodeId(1)], &trace(&[source()], &[m(300.0)]));
        assert_eq!(t.segments.iter().map(|s| s.source.0).collect::<Vec<_>>(), [1, 1, 9]);
        assert_eq!(t.segments[2], before.segments[2]);
        assert_eq!(t.segments[0].end.y, 300.0);
        assert_eq!(t.chain_to(1), [0, 1]);
        // A new laser goes last; one that no longer emits anything loses its beams.
        t.replace(&[NodeId(5), NodeId(1)], &trace(&[Source { node: NodeId(5), ..other }], &[]));
        assert_eq!(t.segments.iter().map(|s| s.source.0).collect::<Vec<_>>(), [9, 5]);
    }

    #[test]
    fn lens_focuses_at_its_focal_length() {
        let lens = port(2, PortKind::Lens, DVec3::new(0.0, 10.0, 0.0), DVec3::Y);
        let t = trace(&[source()], &[lens]);
        assert_eq!(t.segments.len(), 2);
        let (waist, w0) = t.segments[1].waist.expect("waist after the lens");
        let z = waist.y - 10.0;
        assert!((z - 100.0).abs() < 2.0, "waist {z} mm after the lens");
        let expected = 780e-6 * 100.0 / (PI * 0.5);
        assert!((w0 / expected - 1.0).abs() < 0.05, "w0 {w0}, expected {expected}");
        assert!(t.segments[0].waist.is_none());
        assert!((t.segments[0].w_start - 0.5).abs() < 1e-12);
    }

    #[test]
    fn mirror_outside_its_aperture_is_missed() {
        let m = port(2, PortKind::Mirror, DVec3::new(20.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[m]);
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.segments[0].hit, None);
        assert_eq!(t.radius_at(NodeId(2)), None);
    }

    #[test]
    fn a_beam_wider_than_70_percent_of_the_aperture_is_clipped() {
        // Beam Ø1 mm: fine on a 12.7 mm radius mirror, clipped by a 1.2 mm aperture.
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], std::slice::from_ref(&m));
        assert!(t.clipped(std::slice::from_ref(&m)).is_empty());
        let small = Port { radius: 0.6, ..m };
        let c = t.clipped(std::slice::from_ref(&small));
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].node, c[0].aperture), (NodeId(2), 1.2));
        assert!((c[0].beam_diameter - 2.0 * t.segments[0].w_end).abs() < 1e-12);
        // Just inside the limit is not clipped; a detector never clips.
        let w = t.segments[0].w_end;
        assert!(t.clipped(&[Port { radius: 1.001 * w / CLIP_FRACTION, ..small.clone() }]).is_empty());
        assert!(t.clipped(&[Port { kind: PortKind::Stop, ..small }]).is_empty());
    }

    #[test]
    fn splitter_emits_two_beams_and_bounces_are_capped() {
        let bs = port(2, PortKind::Bs, DVec3::new(0.0, 100.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[bs]);
        assert_eq!(t.segments.len(), 3);
        assert_eq!(t.segments.iter().filter(|s| s.depth == 1).count(), 2);
        // Two facing mirrors trap the beam: the trace stops at MAX_SEGMENTS.
        let a = port(2, PortKind::Mirror, DVec3::new(0.0, 100.0, 0.0), DVec3::Y);
        let b = port(3, PortKind::Mirror, DVec3::new(0.0, -100.0, 0.0), DVec3::Y);
        assert_eq!(trace(&[source()], &[a, b]).segments.len(), MAX_SEGMENTS);
    }

    fn powers_after(t: &Trace, from: usize) -> Vec<f64> {
        t.segments[from..].iter().map(|s| s.power).collect()
    }

    #[test]
    fn pbs_sorts_h_and_v() {
        let t = trace(&[source()], &[pbs_port(2, 100.0)]);
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].power - 1.0).abs() < 1e-9);
        assert!((t.segments[1].end - t.segments[1].start).normalize().distance(DVec3::Y) < 1e-9);
        let t = trace(&[src_pol(90.0)], &[pbs_port(2, 100.0)]);
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].power - 1.0).abs() < 1e-9);
        let d = (t.segments[1].end - t.segments[1].start).normalize();
        assert!(d.distance(-DVec3::X) < 1e-3, "{d}");
    }

    #[test]
    fn hwp_22_5_gives_50_50() {
        let t = trace(&[source()], &[plate(2, PortKind::Hwp, 50.0, 22.5), pbs_port(3, 100.0)]);
        assert_eq!(t.segments.len(), 4);
        assert_eq!(powers_after(&t, 2).iter().filter(|p| (*p - 0.5).abs() < 1e-9).count(), 2);
        assert!((state(&t.segments[1]).azimuth_deg - 45.0).abs() < 1e-9);
        let t = trace(&[source()], &[plate(2, PortKind::Hwp, 50.0, -22.5)]);
        assert!((state(&t.segments[1]).azimuth_deg - 135.0).abs() < 1e-9);
    }

    #[test]
    fn qwp_45_anchor_is_right_circular() {
        let t = trace(&[source()], &[plate(2, PortKind::Qwp, 50.0, 45.0), pbs_port(3, 100.0)]);
        let p = state(&t.segments[1]);
        assert!((p.ellipticity_deg - 45.0).abs() < 1e-9, "{p:?}");
        assert_eq!(p.label(), "Circular R");
        assert_eq!(t.segments.len(), 4);
        assert!(powers_after(&t, 2).iter().all(|p| (p - 0.5).abs() < 1e-9));
    }

    #[test]
    fn two_qwp_make_a_hwp() {
        let t = trace(&[source()], &[plate(2, PortKind::Qwp, 50.0, 45.0), plate(3, PortKind::Qwp, 100.0, 45.0)]);
        let p = state(&t.segments[2]);
        assert!((p.azimuth_deg - 90.0).abs() < 1e-6 && p.ellipticity_deg.abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn bs_splits_50_50_and_conserves_power() {
        let bs = port(2, PortKind::Bs, DVec3::new(0.0, 100.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[src_pol(30.0)], &[bs]);
        assert_eq!(t.segments.len(), 3);
        assert!(powers_after(&t, 1).iter().all(|p| (p - 0.5).abs() < 1e-12));
        assert!((t.segments[1].power + t.segments[2].power - t.segments[0].power).abs() < 1e-12);
    }

    #[test]
    fn mirror_flips_circular_handedness() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let s = Source { pol: Polarization { azimuth_deg: 0.0, ellipticity_deg: 45.0 }, ..source() };
        let t = trace(&[s], &[m]);
        assert!((state(&t.segments[0]).ellipticity_deg - 45.0).abs() < 1e-9);
        assert!((state(&t.segments[1]).ellipticity_deg + 45.0).abs() < 1e-9);
    }

    #[test]
    fn double_pass_isolates() {
        let t = trace(
            &[source()],
            &[plate(2, PortKind::Qwp, 50.0, 45.0), plate(3, PortKind::Mirror, 100.0, 0.0), pbs_port(4, -50.0)],
        );
        assert_eq!(t.segments.len(), 5);
        let last = t.segments.last().unwrap();
        let d = (last.end - last.start).normalize();
        assert!(d.distance(DVec3::X) < 1e-3, "{d}");
        assert!((last.power - 1.0).abs() < 1e-9);
        assert!((state(last).azimuth_deg - 90.0).abs() < 1e-6);
    }

    #[test]
    fn legacy_kinds_trace_as_before() {
        let bs = port(2, PortKind::from_kind("splitter"), DVec3::new(0.0, 100.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[bs]);
        assert_eq!((t.segments.len(), t.segments.iter().filter(|s| s.depth == 1).count()), (3, 2));
        let wp = port(2, PortKind::from_kind("waveplate"), DVec3::new(0.0, 100.0, 0.0), DVec3::Y);
        let t = trace(&[source()], &[wp]);
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.segments[0].field, t.segments[1].field);
    }

    #[test]
    fn waveplate_back_side_and_oblique_conserve_power() {
        let s = src_pol(30.0);
        for normal in [-DVec3::Y, DVec3::new(0.5, 0.866, 0.0)] {
            let q = Port { angle_deg: 20.0, ..port(2, PortKind::Qwp, DVec3::new(0.0, 100.0, 0.0), normal) };
            let t = trace(&[s.clone()], &[q]);
            assert_eq!(t.segments.len(), 2);
            let f = t.segments[1].field;
            assert!(f.re.is_finite() && f.im.is_finite());
            assert!((t.segments[1].power - 1.0).abs() < 1e-12, "{}", t.segments[1].power);
        }
    }

    fn part_node(id: u64, parent: Parent, position: DVec3, rotation: DQuat) -> Node {
        Node { select_lock: false,
            note: String::new(),
            symbol_2d: None,
            id: NodeId(id),
            name: format!("n{id}"),
            part: "test:laser".into(),
            parent,
            attach: Attach::Free,
            position,
            rotation,
            shape: Shape::Part,
            finish: Finish::AnodizedBlack,
            params: Default::default(),
            pickable: true,
            locked: false,
        }
    }

    #[test]
    fn world_pose_of_a_mated_child_on_a_rotated_platform() {
        let mut doc = Document::new("t");
        doc.platforms.push(Platform { select_lock: false,
            id: PlatformId(1),
            name: "Table".into(),
            kind: PlatformKind::OpticalTable,
            surface: Surface::Stainless,
            outline: Outline::Rectangle { size: DVec2::new(1200.0, 900.0) },
            thickness: 210.0,
            top_height: 800.0,
            position: DVec2::new(1000.0, 500.0),
            rotation_z: FRAC_PI_2,
            hole_grid: None,
            support: Support::Fixed,
        });
        doc.nodes.push(part_node(2, Parent::Platform(PlatformId(1)), DVec3::new(100.0, 0.0, 0.0), DQuat::IDENTITY));
        let mut child = part_node(3, Parent::Node(NodeId(2)), DVec3::new(0.0, 0.0, 50.0), DQuat::from_rotation_z(FRAC_PI_4));
        child.attach = Attach::Mate { self_conn: "a".into(), parent_conn: "b".into(), slide: 0.0, twist: FRAC_PI_4 };
        doc.nodes.push(child);
        // Platform +X points to room +Y: the base sits at (1000, 600, 800), the child 50 mm above.
        let pose = world_pose(&doc, NodeId(3)).unwrap();
        assert!(pose.translation.distance(DVec3::new(1000.0, 600.0, 850.0)) < 1e-9, "{}", pose.translation);
        // Child +X: rotated 45° in the platform frame, then 90° by the platform: 135° in the room.
        let x = pose.transform_vector3(DVec3::X);
        assert!(x.distance(DVec3::new((3.0 * FRAC_PI_4).cos(), (3.0 * FRAC_PI_4).sin(), 0.0)) < 1e-9, "{x}");

        // scene(): the laser's output port follows the same pose and honours beam_on.
        let def = PartDef {
            id: "test:laser".into(),
            version: 1,
            vendor: String::new(),
            part_number: String::new(),
            name: "Laser".into(),
            category: "lasers/heads".into(),
            tags: vec![],
            geometry: Geometry::Parametric { generator: "laser_head".into(), params: Default::default() },
            connectors: vec![],
            optical_ports: vec![OpticalPort {
                name: "output".into(),
                kind: "source".into(),
                clear_aperture: Some(3.0),
                frame: Frame { origin: DVec3::new(0.0, 100.0, 40.0), z: DVec3::Y, x: DVec3::X },
            }],
            meta: Default::default(),
            features: Vec::new(),
        };
        doc.nodes.truncate(1);
        let lookup = |id: &str| (id == "test:laser").then(|| def.clone());
        let (sources, ports) = scene(&doc, &lookup);
        assert_eq!((sources.len(), ports.len()), (1, 1));
        assert!(sources[0].origin.distance(DVec3::new(900.0, 600.0, 840.0)) < 1e-9, "{}", sources[0].origin);
        assert!(sources[0].dir.distance(-DVec3::X) < 1e-9);
        assert_eq!(trace_document(&doc, &lookup).segments.len(), 1);
        doc.nodes[0].params.insert("beam_on".into(), ParamValue::Flag(false));
        assert!(trace_document(&doc, &lookup).segments.is_empty());
    }

    fn iso(node: u64, y: f64, normal: DVec3) -> Port {
        port(node, PortKind::Isolator, DVec3::new(0.0, y, 0.0), normal)
    }

    #[test]
    fn isolator_forward_passes_and_rotates() {
        let t = trace(&[source()], &[iso(2, 50.0, DVec3::Y)]);
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].power - 1.0).abs() < 1e-9);
        let p = state(&t.segments[1]);
        assert!((p.azimuth_deg - 45.0).abs() < 1e-6 && p.ellipticity_deg.abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn isolator_forward_malus() {
        let t = trace(&[src_pol(45.0)], &[iso(2, 50.0, DVec3::Y)]);
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].power - 0.5).abs() < 1e-9, "{}", t.segments[1].power);
    }

    #[test]
    fn isolator_blocks_the_return() {
        let t = trace(&[source()], &[iso(2, 50.0, DVec3::Y), port(3, PortKind::Mirror, DVec3::new(0.0, 100.0, 0.0), DVec3::Y)]);
        // source -> isolator -> mirror -> isolator (blocked): nothing leaves the input side.
        assert_eq!(t.segments.len(), 3);
        assert_eq!(t.segments[2].hit, Some((NodeId(2), "p".into())));
    }

    #[test]
    fn isolator_blocks_any_backward_input() {
        let h = horizontal(-DVec3::Y, DVec3::X);
        for (a, e) in [(0.0, 0.0), (90.0, 0.0), (45.0, 0.0), (0.0, 45.0)] {
            let f = field_from(Polarization { azimuth_deg: a, ellipticity_deg: e }, -DVec3::Y, h);
            let out = isolator(f, -DVec3::Y, DVec3::Y, DVec3::X, 0.0);
            assert!(out.power() < MIN_POWER, "{a} {e}: {}", out.power());
        }
        let s = Source { origin: DVec3::new(0.0, 100.0, 0.0), dir: -DVec3::Y, ..source() };
        assert_eq!(trace(&[s], &[iso(2, 50.0, DVec3::Y)]).segments.len(), 1);
    }

    #[test]
    fn reversed_isolator_blocks_forward() {
        assert_eq!(trace(&[source()], &[iso(2, 50.0, -DVec3::Y)]).segments.len(), 1);
    }

    #[test]
    fn legacy_kinds_are_read_from_the_part_name() {
        let def = |name: &str, category: &str| PartDef {
            id: "t:x".into(),
            version: 1,
            vendor: String::new(),
            part_number: String::new(),
            name: name.into(),
            category: category.into(),
            tags: vec![],
            geometry: Geometry::Parametric { generator: "x".into(), params: Default::default() },
            connectors: vec![],
            optical_ports: vec![],
            meta: Default::default(),
            features: Vec::new(),
        };
        // As Thorlabs catalog imports name them.
        let pbs = def("1/2\" Polarizing Beamsplitter Cube, 620 - 1000 nm", "Polarizers/Polarizing Beamsplitters");
        let hwp = def("Ø1\" Zero-Order Half-Wave Plate, SM1-Threaded Mount, 850 nm", "Wave Plates");
        let qwp = def("Ø1\" Zero-Order Quarter-Wave Plate, SM1-Threaded Mount, 850 nm", "Wave Plates");
        assert_eq!(PortKind::of("splitter", &pbs), PortKind::Pbs);
        assert_eq!(PortKind::of("waveplate", &hwp), PortKind::Hwp);
        assert_eq!(PortKind::of("waveplate", &qwp), PortKind::Qwp);
        // Nothing to go on: legacy behaviour.
        let plain = def("Beamsplitter Cube 50:50", "Beamsplitters");
        assert_eq!(PortKind::of("splitter", &plain), PortKind::Bs);
        assert_eq!(PortKind::of("waveplate", &plain), PortKind::Pass);
        // Explicit kinds win over the name.
        assert_eq!(PortKind::of("bs", &pbs), PortKind::Bs);
        assert_eq!(PortKind::of("mirror", &hwp), PortKind::Mirror);
    }

    #[test]
    fn scene_reads_waveplate_and_isolator_angles() {
        let def = |id: &str, kind: &str| PartDef {
            id: id.into(),
            version: 1,
            vendor: String::new(),
            part_number: String::new(),
            name: id.into(),
            category: "optics".into(),
            tags: vec![],
            geometry: Geometry::Parametric { generator: "x".into(), params: Default::default() },
            connectors: vec![],
            optical_ports: vec![OpticalPort {
                name: "p".into(),
                kind: kind.into(),
                clear_aperture: None,
                frame: Frame { origin: DVec3::ZERO, z: DVec3::Y, x: DVec3::X },
            }],
            meta: Default::default(),
            features: Vec::new(),
        };
        let mut doc = Document::new("t");
        for (id, part, key, v) in [(1, "t:hwp", "wp_angle_deg", 22.5), (2, "t:iso", "iso_angle_deg", 30.0)] {
            let mut n = part_node(id, Parent::Room, DVec3::ZERO, DQuat::IDENTITY);
            n.part = part.into();
            n.params.insert(key.into(), ParamValue::Number(v));
            doc.nodes.push(n);
        }
        let lookup = |id: &str| match id {
            "t:hwp" => Some(def(id, "hwp")),
            "t:iso" => Some(def(id, "isolator")),
            _ => None,
        };
        let (_, ports) = scene(&doc, &lookup);
        assert_eq!(ports.iter().map(|p| (p.kind, p.angle_deg)).collect::<Vec<_>>(), [(PortKind::Hwp, 22.5), (PortKind::Isolator, 30.0)]);
    }

    #[test]
    fn negative_focal_length_diverges() {
        let lens = Port { focal_length: Some(-100.0), ..port(2, PortKind::Lens, DVec3::new(0.0, 10.0, 0.0), DVec3::Y) };
        let t = trace(&[source()], &[lens]);
        assert_eq!(t.segments.len(), 2);
        assert!(t.segments[1].waist.is_none(), "a diverging lens makes no real waist");
        assert!(t.segments[1].w_end > 2.0 * t.segments[1].w_start, "{} {}", t.segments[1].w_start, t.segments[1].w_end);
    }

    #[test]
    fn splitter_reflects_the_given_ratio() {
        let bs = Port { ratio: 0.2, ..port(2, PortKind::Bs, DVec3::new(0.0, 100.0, 0.0), DVec3::new(1.0, -1.0, 0.0)) };
        let t = trace(&[source()], &[bs]);
        assert_eq!(t.segments.len(), 3);
        let dir = |s: &Segment| (s.end - s.start).normalize();
        let reflected = t.segments.iter().find(|s| dir(s).distance(DVec3::X) < 1e-9).unwrap();
        let transmitted = t.segments.iter().find(|s| s.depth == 1 && dir(s).distance(DVec3::Y) < 1e-9).unwrap();
        assert!((reflected.power - 0.2).abs() < 1e-12 && (transmitted.power - 0.8).abs() < 1e-12);
    }

    #[test]
    fn polarizer_passes_the_component_along_its_axis() {
        let t = trace(&[src_pol(45.0)], &[plate(2, PortKind::Polarizer, 50.0, 0.0)]);
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].power - 0.5).abs() < 1e-9);
        let p = state(&t.segments[1]);
        assert!(p.azimuth_deg.abs() < 1e-6 && p.ellipticity_deg.abs() < 1e-6, "{p:?}");
        // Crossed with the input: nothing gets through.
        let t = trace(&[src_pol(0.0)], &[plate(2, PortKind::Polarizer, 50.0, 90.0)]);
        assert_eq!(t.segments.len(), 1);
        // Circular light loses half its power and comes out linear along the axis.
        let circular = Source { pol: Polarization { azimuth_deg: 0.0, ellipticity_deg: 45.0 }, ..source() };
        let t = trace(&[circular], &[plate(2, PortKind::Polarizer, 50.0, 30.0)]);
        assert!((t.segments[1].power - 0.5).abs() < 1e-9);
        assert!((state(&t.segments[1]).azimuth_deg - 30.0).abs() < 1e-6);
    }

    #[test]
    fn dichroic_reflects_one_side_of_its_cutoff() {
        let at = |wavelength_nm: f64, reflect_above: bool| {
            let d = Port { cutoff_nm: 650.0, reflect_above, ..port(2, PortKind::Dichroic, DVec3::new(0.0, 100.0, 0.0), DVec3::new(1.0, -1.0, 0.0)) };
            let t = trace(&[Source { wavelength_nm, ..source() }], &[d]);
            assert_eq!(t.segments.len(), 2);
            assert!((t.segments[1].power - 1.0).abs() < 1e-12, "ideal: all or nothing");
            (t.segments[1].end - t.segments[1].start).normalize()
        };
        assert!(at(500.0, false).distance(DVec3::X) < 1e-9, "short wavelength reflects");
        assert!(at(780.0, false).distance(DVec3::Y) < 1e-9, "long wavelength passes");
        assert!(at(500.0, true).distance(DVec3::Y) < 1e-9);
        assert!(at(780.0, true).distance(DVec3::X) < 1e-9);
    }

    #[test]
    fn aom_sends_the_first_order_off_by_its_deflection() {
        let aom = Port { ratio: 0.8, angle_deg: 2.0, ..port(2, PortKind::Aom, DVec3::new(0.0, 50.0, 0.0), DVec3::Y) };
        let t = trace(&[src_pol(90.0)], &[aom]);
        assert_eq!(t.segments.len(), 3);
        let dir = |s: &Segment| (s.end - s.start).normalize();
        let zeroth = &t.segments[1];
        let first = &t.segments[2];
        assert!(dir(zeroth).distance(DVec3::Y) < 1e-9 && zeroth.depth == 0 && (zeroth.power - 0.2).abs() < 1e-12);
        let expect = DVec3::new(-(2f64.to_radians().sin()), 2f64.to_radians().cos(), 0.0);
        assert!(dir(first).distance(expect) < 1e-9, "{}", dir(first));
        assert!(first.depth == 1 && (first.power - 0.8).abs() < 1e-12);
        assert!(first.field.re.dot(dir(first)).abs() < 1e-9 && first.field.im.dot(dir(first)).abs() < 1e-9, "field stays transverse");
        assert!((state(first).azimuth_deg - 90.0).abs() < 1e-6);
    }

    #[test]
    fn fiber_link_relaunches_the_beam_from_the_output_collimator() {
        let coupler = Port { link: Some((NodeId(3), 0.4)), ..port(2, PortKind::Stop, DVec3::new(0.0, 100.0, 0.0), DVec3::Y) };
        let output = port(3, PortKind::Stop, DVec3::new(500.0, 0.0, 0.0), DVec3::X);
        let t = trace(&[src_pol(30.0)], &[coupler.clone(), output.clone()]);
        assert_eq!(t.segments.len(), 2);
        let out = &t.segments[1];
        assert_eq!((out.start, out.hit.clone()), (DVec3::new(500.0, 0.0, 0.0), None));
        assert!(out.start.distance(output.origin) < 1e-12 && (out.end - out.start).normalize().distance(DVec3::X) < 1e-9);
        assert!((out.w_start - 0.4).abs() < 1e-9, "mode field radius {}", out.w_start);
        assert!((out.power - 1.0).abs() < 1e-12);
        assert!((state(out).azimuth_deg - 30.0).abs() < 1e-6, "polarization carries over");
        assert!((out.path_start - 100.0).abs() < 1e-9);
        // Not linked (or linked to nothing): the coupler is just a stop.
        assert_eq!(trace(&[source()], &[Port { link: None, ..coupler.clone() }, output.clone()]).segments.len(), 1);
        assert_eq!(trace(&[source()], &[Port { link: Some((NodeId(9), 0.4)), ..coupler }, output]).segments.len(), 1);
    }

    #[test]
    fn scene_reads_the_optic_overrides() {
        let def = |id: &str, kind: &str, meta: &[(&str, &str)]| PartDef {
            id: id.into(),
            version: 1,
            vendor: String::new(),
            part_number: String::new(),
            name: id.into(),
            category: "optics".into(),
            tags: vec![],
            geometry: Geometry::Parametric { generator: "x".into(), params: Default::default() },
            connectors: vec![],
            optical_ports: vec![OpticalPort {
                name: "p".into(),
                kind: kind.into(),
                clear_aperture: None,
                frame: Frame { origin: DVec3::ZERO, z: DVec3::Y, x: DVec3::X },
            }],
            meta: meta.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            features: Vec::new(),
        };
        let mut doc = Document::new("t");
        type Row<'a> = (u64, &'a str, &'a [(&'a str, ParamValue)]);
        let nodes: [Row; 8] = [
            (1, "t:lens", &[]),
            (2, "t:lens", &[("focal_length_mm", ParamValue::Number(-80.0))]),
            (3, "t:lens", &[("focal_length_mm", ParamValue::Number(0.0))]),
            (4, "t:bs", &[("bs_reflect", ParamValue::Number(1.5))]),
            (5, "t:pol", &[("pol_angle_deg", ParamValue::Number(33.0))]),
            (6, "t:dichroic", &[("dichroic_cutoff_nm", ParamValue::Number(532.0)), ("dichroic_reflect_above", ParamValue::Flag(true))]),
            (7, "t:aom", &[("aom_efficiency", ParamValue::Number(0.5)), ("aom_deflection_deg", ParamValue::Number(-1.5))]),
            (8, "t:fiber", &[("linked_to", ParamValue::Number(9.0)), ("fiber_mfd_mm", ParamValue::Number(2.0))]),
        ];
        for (id, part, params) in nodes {
            let mut n = part_node(id, Parent::Room, DVec3::ZERO, DQuat::IDENTITY);
            n.part = part.into();
            n.params = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            doc.nodes.push(n);
        }
        let lookup = |id: &str| match id {
            "t:lens" => Some(def(id, "lens", &[("focal_length_mm", "50")])),
            "t:bs" => Some(def(id, "bs", &[])),
            "t:pol" => Some(def(id, "polarizer", &[])),
            "t:dichroic" => Some(def(id, "dichroic", &[])),
            "t:aom" => Some(def(id, "aom", &[])),
            "t:fiber" => Some(def(id, "fiber", &[])),
            _ => None,
        };
        let (_, ports) = scene(&doc, &lookup);
        let p = |i: usize| &ports[i];
        assert_eq!([p(0).focal_length, p(1).focal_length, p(2).focal_length], [Some(50.0), Some(-80.0), Some(50.0)]);
        assert_eq!(p(3).ratio, 1.0);
        assert_eq!(p(4).angle_deg, 33.0);
        assert_eq!((p(5).cutoff_nm, p(5).reflect_above), (532.0, true));
        assert_eq!((p(6).ratio, p(6).angle_deg), (0.5, -1.5));
        assert_eq!(p(7).link, Some((NodeId(9), 1.0)));
        assert_eq!(p(0).link, None);
        assert_eq!(p(0).ratio, DEFAULT_REFLECT);
    }

    #[test]
    fn w_at_matches_analytic() {
        let lens = port(2, PortKind::Lens, DVec3::new(0.0, 10.0, 0.0), DVec3::Y);
        let t = trace(&[source()], &[lens]);
        let seg = &t.segments[1];
        let (wp, w0) = seg.waist.unwrap();
        assert!((seg.w_at(wp) - w0).abs() < 1e-9);
        let zr = PI * w0 * w0 / seg.lm2;
        assert!((seg.w_at(wp + DVec3::Y * zr) - w0 * 2f64.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn probe_reads_power_and_state() {
        let t = trace(&[source()], &[plate(2, PortKind::Hwp, 50.0, 22.5), pbs_port(3, 100.0)]);
        let r = t.probe(DVec3::new(0.0, 150.0, 0.0), PROBE_TOL_MM);
        assert_eq!(r.len(), 1);
        assert!((r[0].power - 0.5).abs() < 1e-9, "{}", r[0].power);
        assert_eq!(r[0].pol.label(), "Linear 0\u{b0}");
        assert!((r[0].distance - 150.0).abs() < 1e-9, "{}", r[0].distance);
    }

    #[test]
    fn probe_at_a_joint_is_one_pass() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[m]);
        let r = t.probe(DVec3::new(0.0, 200.0, 0.0), 0.5);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].segment, 1);
    }

    #[test]
    fn probe_near_a_joint_reports_one_pass() {
        // Oblique mirror: the hit point is off-grid.
        let n = DVec3::new(1.0, -0.8, 0.0);
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), n);
        let t = trace(&[source()], &[m]);
        assert_eq!(t.segments.len(), 2);
        let hit = t.segments[0].end;
        let out = (t.segments[1].end - t.segments[1].start).normalize();
        for (at, seg) in [(hit - DVec3::Y, 0), (hit, 1), (hit + out, 1)] {
            let r = t.probe(at, PROBE_TOL_MM);
            assert_eq!(r.iter().map(|r| r.segment).collect::<Vec<_>>(), [seg], "{at}");
        }
        assert!(t.probe(DVec3::NAN, PROBE_TOL_MM).is_empty());
    }

    #[test]
    fn probe_lists_a_double_pass() {
        let t = trace(
            &[source()],
            &[plate(2, PortKind::Qwp, 50.0, 45.0), plate(3, PortKind::Mirror, 100.0, 0.0), pbs_port(4, -50.0)],
        );
        let r = t.probe(DVec3::new(0.0, 75.0, 0.0), PROBE_TOL_MM);
        assert_eq!(r.len(), 2);
        assert!(r[0].segment < r[1].segment && r[0].distance < r[1].distance);
    }

    #[test]
    fn michelson_arm_path_counts_from_the_source() {
        let bs = port(2, PortKind::Bs, DVec3::new(0.0, 100.0, 0.0), DVec3::new(-1.0, 1.0, 0.0));
        let m1 = port(3, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::Y);
        let m2 = port(4, PortKind::Mirror, DVec3::new(50.0, 100.0, 0.0), DVec3::X);
        let t = trace(&[source()], &[bs, m1, m2]);
        let i = t.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == NodeId(4))).unwrap();
        assert!((t.path_length(i) - 150.0).abs() < 1e-9, "{}", t.path_length(i));
        let r = t.probe(DVec3::new(25.0, 100.0, 0.0), PROBE_TOL_MM);
        let d: Vec<f64> = r.iter().map(|r| r.distance).collect();
        assert!(d.len() == 2 && (d[0] - 125.0).abs() < 1e-9 && (d[1] - 175.0).abs() < 1e-9, "{d:?}");
    }

    #[test]
    fn probe_off_beam_and_on_empty_trace_is_empty() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[m]);
        assert_eq!(t.probe(DVec3::new(1.0, 100.0, 0.0), PROBE_TOL_MM).len(), 1);
        assert_eq!(t.probe(DVec3::new(50.0, 100.0, 0.0), PROBE_TOL_MM).len(), 0);
        assert_eq!(Trace::default().probe(DVec3::ZERO, PROBE_TOL_MM).len(), 0);
    }

    #[test]
    fn isolator_at_30_degrees_rotates_to_75_and_blocks_the_return() {
        let i = Port { angle_deg: 30.0, ..iso(2, 50.0, DVec3::Y) };
        let m = port(3, PortKind::Mirror, DVec3::new(0.0, 100.0, 0.0), DVec3::Y);
        let t = trace(&[src_pol(30.0)], &[i, m]);
        assert_eq!(t.segments.len(), 3, "return must be blocked");
        assert!((t.segments[1].power - 1.0).abs() < 1e-9);
        assert!((state(&t.segments[1]).azimuth_deg - 75.0).abs() < 1e-6);
    }

    fn state(s: &Segment) -> Polarization {
        let d = (s.end - s.start).normalize();
        polarization_of(&s.field, d, horizontal(d, s.frame_x))
    }

    #[test]
    fn source_state_round_trips() {
        for (a, e) in [(0.0, 0.0), (90.0, 0.0), (45.0, 0.0), (30.0, 20.0), (0.0, 45.0), (0.0, -45.0)] {
            let h = horizontal(DVec3::Y, DVec3::X);
            let p = polarization_of(&field_from(Polarization { azimuth_deg: a, ellipticity_deg: e }, DVec3::Y, h), DVec3::Y, h);
            assert!((p.ellipticity_deg - e).abs() < 1e-9);
            if e.abs() < 44.9 {
                assert!((p.azimuth_deg - a).abs() < 1e-9, "{a} {e} -> {p:?}");
            }
        }
    }

    #[test]
    fn labels() {
        assert_eq!(Polarization { azimuth_deg: 45.0, ellipticity_deg: 0.0 }.label(), "Linear 45°");
        assert_eq!(Polarization { azimuth_deg: 0.0, ellipticity_deg: 45.0 }.label(), "Circular R");
        assert_eq!(Polarization { azimuth_deg: 0.0, ellipticity_deg: -44.8 }.label(), "Circular L");
        assert_eq!(Polarization { azimuth_deg: 30.0, ellipticity_deg: 12.0 }.label(), "Elliptical 30°, 12°");
        assert_eq!(Polarization { azimuth_deg: 179.7, ellipticity_deg: 0.0 }.label(), "Linear 0°");
        assert_eq!(Polarization { azimuth_deg: 179.7, ellipticity_deg: 12.0 }.label(), "Elliptical 0°, 12°");
    }

    #[test]
    fn fold_mirror_keeps_horizontal() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace(&[source()], &[m]);
        let p = state(&t.segments[1]);
        assert!(p.azimuth_deg < 1e-6 || p.azimuth_deg > 180.0 - 1e-6, "{p:?}");
        assert!(p.ellipticity_deg.abs() < 1e-6);
        assert!((t.segments[1].power - 1.0).abs() < 1e-12);
    }

    fn periscope() -> Trace {
        let lower = port(2, PortKind::Mirror, DVec3::new(0.0, 100.0, 0.0), DVec3::new(0.0, -FRAC_1_SQRT_2, FRAC_1_SQRT_2));
        let upper = port(3, PortKind::Mirror, DVec3::new(0.0, 100.0, 90.0), DVec3::new(-1.0, 0.0, 1.0));
        trace(&[source()], &[lower, upper])
    }

    #[test]
    fn periscope_rotates_horizontal_to_vertical() {
        let t = periscope();
        assert_eq!(t.segments.len(), 3);
        let p = state(&t.segments[2]);
        assert!((p.azimuth_deg - 90.0).abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn vertical_beam_has_finite_field() {
        let s = &periscope().segments[1];
        assert!((s.end - s.start).normalize().distance(DVec3::Z) < 1e-9);
        let p = state(s);
        assert!(s.field.re.is_finite() && s.field.im.is_finite());
        assert!(p.azimuth_deg.is_finite() && p.ellipticity_deg.is_finite());
    }

    #[test]
    fn unregistered_part_blocks_beam_before_mirror() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let t = trace_with(&[source()], &[m], &|_, _, _, _| Some((NodeId(99), 50.0)));
        assert_eq!(t.segments.len(), 1);
        let s = &t.segments[0];
        assert!(s.end.distance(DVec3::new(0.0, 50.0, 0.0)) < 1e-9, "{}", s.end);
        assert_eq!(s.hit, None);
        assert_eq!(s.blocked, Some(NodeId(99)));
    }

    #[test]
    fn block_callback_gets_the_optics_the_segment_touches() {
        let m = port(2, PortKind::Mirror, DVec3::new(0.0, 200.0, 0.0), DVec3::new(1.0, -1.0, 0.0));
        let seen = std::cell::RefCell::new(Vec::new());
        trace_with(&[source()], &[m], &|_, _, _, own| {
            seen.borrow_mut().push(own.to_vec());
            None
        });
        let seen = seen.into_inner();
        assert_eq!(seen[0], vec![Some(NodeId(2)), None]);
        assert!(seen[1].contains(&Some(NodeId(2))), "{seen:?}");
    }
}
