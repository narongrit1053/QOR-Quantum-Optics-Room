//! Beam paths for the Beam profile dock: every way a beam can go from its source (one leaf per
//! splitter choice), the tree menu that lists them, and the caustic of one path along its optical
//! length (beam radius, waists, the optics it meets, power and polarization, pins).

use std::collections::HashSet;

use lab_core::glam::DVec3;
use lab_core::{Document, NodeId};
use lab_optics::{PROBE_TOL_MM, Port, PortKind, Segment, Trace};

/// Samples per segment (plus the ends and the waist).
const SAMPLES: usize = 32;
/// Segments meet here, mm.
const JOIN_TOL: f64 = 1e-6;
/// No more paths than this are listed (a cavity can split without end).
pub const MAX_PATHS: usize = 64;

fn len(s: &Segment) -> f64 {
    s.start.distance(s.end)
}

fn dir(s: &Segment) -> DVec3 {
    (s.end - s.start).normalize_or_zero()
}

/// Segments that continue segment `j` (more than one at a splitter).
pub fn next(trace: &Trace, j: usize) -> Vec<usize> {
    let a = &trace.segments[j];
    if a.hit.is_none() {
        return Vec::new();
    }
    (j + 1..trace.segments.len())
        .filter(|&m| {
            let b = &trace.segments[m];
            a.source == b.source && a.end.distance(b.start) < JOIN_TOL && (a.path_start + len(a) - b.path_start).abs() < JOIN_TOL
        })
        .collect()
}

/// Every full path, source to end, as segment indices.
pub fn paths(trace: &Trace) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let roots = (0..trace.segments.len()).filter(|&i| trace.chain_to(i).len() == 1);
    for r in roots {
        let mut stack = vec![vec![r]];
        while let Some(p) = stack.pop() {
            if out.len() >= MAX_PATHS {
                return out;
            }
            let kids = next(trace, *p.last().unwrap());
            if kids.is_empty() {
                out.push(p);
                continue;
            }
            // Reversed, so the first branch comes out first.
            for k in kids.into_iter().rev() {
                let mut q = p.clone();
                q.push(k);
                stack.push(q);
            }
        }
    }
    out
}

/// A path's identity across edits: its source and the parts each segment ends on.
pub fn key(trace: &Trace, segs: &[usize]) -> String {
    let Some(&first) = segs.first() else { return String::new() };
    let hits: Vec<String> = segs
        .iter()
        .map(|&i| trace.segments[i].hit.as_ref().map_or("x".to_string(), |(n, p)| format!("{}{p}", n.0)))
        .collect();
    format!("{}:{}", trace.segments[first].source.0, hits.join(","))
}

/// The strongest path through segment `i`.
pub fn strongest_through(trace: &Trace, i: usize) -> Vec<usize> {
    let mut segs = trace.chain_to(i);
    segs.pop();
    segs.extend(trace.chain_from(i));
    segs
}

fn port<'a>(ports: &'a [Port], hit: &Option<(NodeId, String)>) -> Option<&'a Port> {
    let (n, name) = hit.as_ref()?;
    ports.iter().find(|p| p.node == *n && p.port == *name)
}

fn name(doc: &Document, id: NodeId) -> String {
    doc.node(id).map_or_else(|| "optic".into(), |n| n.name.clone())
}

/// "lin 45°", "circ R", "ell 30°".
pub fn pol_short(s: &Segment) -> String {
    let p = s.polarization();
    let psi = p.azimuth_deg.round().rem_euclid(180.0);
    if p.ellipticity_deg.abs() > 44.5 {
        format!("circ {}", if p.ellipticity_deg > 0.0 { "R" } else { "L" })
    } else if p.ellipticity_deg.abs() < 0.5 {
        format!("lin {psi:.0}°")
    } else {
        format!("ell {psi:.0}°")
    }
}

/// "25 %", or "< 1 %" for a trace of light.
pub fn percent(share: f64) -> String {
    if share > 0.0 && share < 0.005 { "< 1 %".into() } else { format!("{:.0} %", share * 100.0) }
}

/// Which output of the splitter at the end of `parent` the beam takes into `child`: "T" (straight
/// on) or "R" (turned), "p"/"s" at a PBS and "0th"/"1st" order at an AOM.
pub fn output(trace: &Trace, ports: &[Port], parent: usize, child: usize) -> (&'static str, Option<&'static str>) {
    let (a, b) = (&trace.segments[parent], &trace.segments[child]);
    let straight = dir(a).dot(dir(b)) > 0.999;
    match port(ports, &a.hit).map(|p| p.kind) {
        Some(PortKind::Pbs) => (if straight { "T" } else { "R" }, Some(if straight { "p" } else { "s" })),
        Some(PortKind::Aom) => (if straight { "0th" } else { "1st" }, None),
        _ => (if straight { "T" } else { "R" }, None),
    }
}

fn source_power(trace: &Trace, segs: &[usize]) -> f64 {
    segs.first().map_or(1.0, |&i| trace.segments[i].power).max(1e-12)
}

/// "T · p · 50 %": the output of a splitter and the share of the source's power it carries.
fn output_text(trace: &Trace, ports: &[Port], parent: usize, child: usize, source: f64) -> String {
    let (side, pol) = output(trace, ports, parent, child);
    let share = percent(trace.segments[child].power / source);
    match pol {
        Some(p) => format!("{side} · {p} · {share}"),
        None => format!("{side} · {share}"),
    }
}

/// An optic the path meets.
#[derive(Clone, Debug, PartialEq)]
pub struct Optic {
    pub z: f64,
    pub node: NodeId,
    /// "PBS A1 (T)" at a splitter, the plain name elsewhere.
    pub label: String,
    pub kind: Option<PortKind>,
    /// Clear aperture diameter, mm (0: unknown).
    pub aperture: f64,
    /// 1/e² beam diameter there, mm.
    pub diameter: f64,
}

impl Optic {
    /// Beam diameter over clear aperture; 0 for sources and stops, which do not clip.
    pub fn fill(&self) -> f64 {
        if self.aperture <= 0.0 || matches!(self.kind, Some(PortKind::Source | PortKind::Stop)) { 0.0 } else { self.diameter / self.aperture }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Waist {
    pub z: f64,
    pub w0: f64,
    /// Rayleigh range, mm.
    pub zr: f64,
}

/// The other output of a splitter on the path: where it goes and the path to switch to.
#[derive(Clone, Debug, PartialEq)]
pub struct Stub {
    pub z: f64,
    pub text: String,
    pub key: String,
}

/// A stretch of constant power and polarization.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerRun {
    pub z0: f64,
    pub z1: f64,
    pub share: f64,
    pub pol: String,
}

/// One path drawn as a caustic.
#[derive(Clone, Debug, PartialEq)]
pub struct PathView {
    pub key: String,
    pub source: NodeId,
    pub segs: Vec<usize>,
    /// (optical path from the source, 1/e² radius), mm.
    pub points: Vec<(f64, f64)>,
    pub optics: Vec<Optic>,
    pub waists: Vec<Waist>,
    pub stubs: Vec<Stub>,
    pub power: Vec<PowerRun>,
    /// Where the beam turns back on itself (a retro mirror): pass 2 starts there.
    pub passes: Vec<f64>,
    pub length: f64,
    /// "Laser A → PBS A1 (T) → M1 · 722 mm".
    pub title: String,
    pub wavelength_nm: f64,
}

impl PathView {
    pub fn max_radius(&self) -> f64 {
        self.points.iter().map(|p| p.1).fold(0.0, f64::max)
    }

    /// The optic the beam fills most (sources and stops left out).
    pub fn tightest(&self) -> Option<&Optic> {
        self.optics.iter().filter(|o| o.fill() > 0.0).max_by(|a, b| a.fill().total_cmp(&b.fill()))
    }
}

pub fn view(doc: &Document, trace: &Trace, ports: &[Port], segs: &[usize]) -> Option<PathView> {
    let &first = segs.first()?;
    let src = trace.segments[first].source;
    let source = source_power(trace, segs);
    let (mut points, mut optics, mut waists, mut stubs, mut power, mut passes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::<PowerRun>::new(), Vec::new());
    let source_port = ports.iter().find(|p| p.node == src && p.kind == PortKind::Source);
    optics.push(Optic {
        z: 0.0,
        node: src,
        label: name(doc, src),
        kind: Some(PortKind::Source),
        aperture: source_port.map_or(0.0, |p| 2.0 * p.radius),
        diameter: 2.0 * trace.segments[first].w_start,
    });
    for (n, &i) in segs.iter().enumerate() {
        let s = &trace.segments[i];
        let l = len(s);
        let mut at: Vec<f64> = (0..=SAMPLES).map(|k| l * k as f64 / SAMPLES as f64).collect();
        if let Some((w, w0)) = s.waist {
            let t = (w - s.start).dot(dir(s)).clamp(0.0, l);
            at.push(t);
            let z = s.path_start + t;
            if waists.iter().all(|x: &Waist| (x.z - z).abs() > 1e-3) {
                waists.push(Waist { z, w0, zr: s.q_start.1 });
            }
        }
        at.sort_by(f64::total_cmp);
        for t in at {
            points.push((s.path_start + t, s.w_at(s.start + dir(s) * t)));
        }
        let end = s.path_start + l;
        let share = s.power / source;
        let pol = pol_short(s);
        match power.last_mut() {
            Some(r) if (r.share - share).abs() < 0.005 && r.pol == pol => r.z1 = end,
            _ => power.push(PowerRun { z0: s.path_start, z1: end, share, pol }),
        }
        let following = segs.get(n + 1).copied();
        if let Some(m) = following
            && dir(s).dot(dir(&trace.segments[m])) < -0.95
        {
            passes.push(end);
        }
        let kids = next(trace, i);
        let p = port(ports, &s.hit);
        let label = match (&s.hit, s.blocked) {
            (Some((node, _)), _) => {
                let mut label = name(doc, *node);
                if kids.len() > 1
                    && let Some(m) = following
                {
                    label = format!("{label} ({})", output(trace, ports, i, m).0);
                }
                Some((*node, label))
            }
            (None, Some(b)) => Some((b, format!("end · {}", name(doc, b)))),
            (None, None) => None,
        };
        if let Some((node, label)) = label {
            optics.push(Optic { z: end, node, label, kind: p.map(|p| p.kind), aperture: p.map_or(0.0, |p| 2.0 * p.radius), diameter: 2.0 * s.w_end });
        }
        for k in kids.into_iter().filter(|&k| Some(k) != following) {
            let mut other: Vec<usize> = segs[..=n].to_vec();
            other.extend(trace.chain_from(k));
            let goes = trace.segments[k].hit.as_ref().map_or_else(|| "open end".into(), |(h, _)| name(doc, *h));
            stubs.push(Stub { z: end, text: format!("{} → {goes}", output_text(trace, ports, i, k, source)), key: key(trace, &other) });
        }
    }
    let length = trace.path_length(*segs.last()?);
    let title = std::iter::once(name(doc, src))
        .chain(optics.iter().skip(1).map(|o| o.label.clone()))
        .collect::<Vec<_>>()
        .join(" → ");
    Some(PathView {
        key: key(trace, segs),
        source: src,
        segs: segs.to_vec(),
        points,
        optics,
        waists,
        stubs,
        power,
        passes,
        length,
        title: format!("{title} · {length:.0} mm"),
        wavelength_nm: trace.segments[first].wavelength_nm,
    })
}

/// What the beam is like at optical path `z` of a path.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub at: DVec3,
    pub w: f64,
    /// Wavefront radius of curvature, mm (infinite at a waist).
    pub r: f64,
    pub share: f64,
    pub pass: usize,
}

pub fn reading(trace: &Trace, v: &PathView, z: f64) -> Option<Reading> {
    let source = source_power(trace, &v.segs);
    let &i = v.segs.iter().find(|&&i| {
        let s = &trace.segments[i];
        z >= s.path_start - 1e-9 && z <= s.path_start + len(s) + 1e-9
    })?;
    let s = &trace.segments[i];
    let t = (z - s.path_start).clamp(0.0, len(s));
    let at = s.start + dir(s) * t;
    let (re, zr) = (s.q_start.0 + t, s.q_start.1);
    let r = if re.abs() < 1e-9 { f64::INFINITY } else { re + zr * zr / re };
    Some(Reading { at, w: s.w_at(at), r, share: s.power / source, pass: 1 + v.passes.iter().filter(|&&p| p < z - 1e-9).count() })
}

/// Where world point `at` lies along the path (within the probe tolerance of its axis).
pub fn z_of(trace: &Trace, v: &PathView, at: DVec3) -> Option<f64> {
    v.segs
        .iter()
        .filter_map(|&i| {
            let s = &trace.segments[i];
            let l = len(s);
            let t = (at - s.start).dot(dir(s)).clamp(0.0, l);
            let d = at.distance(s.start + dir(s) * t);
            (d <= PROBE_TOL_MM).then_some((d, s.path_start + t))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, z)| z)
}

/// The world-space pieces of a path, for its outline in the setup view.
pub fn lines(trace: &Trace, segs: &[usize]) -> Vec<(DVec3, DVec3)> {
    segs.iter().map(|&i| (trace.segments[i].start, trace.segments[i].end)).collect()
}

/// One line of the path menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub level: u32,
    pub kind: RowKind,
    pub text: String,
    pub detail: String,
    /// A path key (leaf) or a fold key (source and branch).
    pub key: String,
    pub source: NodeId,
    /// Folded: its children are hidden.
    pub folded: bool,
    /// Almost no power reaches it.
    pub weak: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Source,
    /// A stretch that ends at a splitter; its outputs follow one level down.
    Branch,
    /// A path end: picking it shows that path.
    Leaf,
}

/// The path menu: each source, then a branch per stretch between splitters, down to the ends.
pub fn rows(doc: &Document, trace: &Trace, ports: &[Port], folded: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    let roots: Vec<usize> = (0..trace.segments.len()).filter(|&i| trace.chain_to(i).len() == 1).collect();
    let mut budget = MAX_PATHS * 4;
    for r in roots {
        let src = trace.segments[r].source;
        let fold = format!("src:{}", src.0);
        let is_folded = folded.contains(&fold);
        out.push(Row {
            level: 0,
            kind: RowKind::Source,
            text: name(doc, src),
            detail: format!("{:.0} nm", trace.segments[r].wavelength_nm),
            key: fold,
            source: src,
            folded: is_folded,
            weak: false,
        });
        if !is_folded {
            branch(doc, trace, ports, folded, &mut out, &mut budget, vec![r], 1);
        }
    }
    out
}

/// The stretch that starts with the last segment of `path`, down to its end or next splitter.
#[allow(clippy::too_many_arguments)]
fn branch(doc: &Document, trace: &Trace, ports: &[Port], folded: &HashSet<String>, out: &mut Vec<Row>, budget: &mut usize, mut path: Vec<usize>, level: u32) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let source = source_power(trace, &path);
    let start = path.len() - 1;
    let prefix = (start > 0).then(|| output_text(trace, ports, path[start - 1], path[start], source));
    let mut kids = next(trace, *path.last().unwrap());
    while kids.len() == 1 {
        path.push(kids[0]);
        kids = next(trace, kids[0]);
    }
    let last = &trace.segments[*path.last().unwrap()];
    let mut names: Vec<String> = path[start..].iter().filter_map(|&i| trace.segments[i].hit.as_ref().map(|(n, _)| name(doc, *n))).collect();
    names.dedup();
    if kids.is_empty() && last.hit.is_none() {
        names.push(last.blocked.map_or_else(|| "open end".into(), |b| format!("end · {}", name(doc, b))));
    }
    let text = prefix.into_iter().chain([names.join(" → ")]).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" → ");
    let k = key(trace, &path);
    let src = trace.segments[path[0]].source;
    let weak = last.power / source < 0.005;
    if kids.is_empty() {
        out.push(Row { level, kind: RowKind::Leaf, text, detail: format!("{:.0} mm", trace.path_length(*path.last().unwrap())), key: k, source: src, folded: false, weak });
        return;
    }
    let fold = format!("b:{k}");
    let is_folded = folded.contains(&fold);
    out.push(Row { level, kind: RowKind::Branch, text, detail: format!("{} paths", count_leaves(trace, *path.last().unwrap())), key: fold, source: src, folded: is_folded, weak });
    if is_folded {
        return;
    }
    for c in kids {
        let mut p = path.clone();
        p.push(c);
        branch(doc, trace, ports, folded, out, budget, p, level + 1);
    }
}

fn count_leaves(trace: &Trace, i: usize) -> usize {
    let mut stack = vec![i];
    let mut n = 0;
    while let Some(j) = stack.pop() {
        if n >= MAX_PATHS {
            break;
        }
        let kids = next(trace, j);
        if kids.is_empty() {
            n += 1;
        }
        stack.extend(kids);
    }
    n
}

#[cfg(test)]
mod tests {
    use lab_catalog::Catalog;

    use super::*;

    fn demo() -> (Document, Trace, Vec<Port>) {
        let doc = lab_core::sample::demo_document();
        let catalog = Catalog::load_builtin().0;
        let part = |p: &str| catalog.get(p).cloned();
        let trace = lab_optics::trace_document(&doc, &part);
        let (_, ports) = lab_optics::scene(&doc, &part);
        (doc, trace, ports)
    }

    /// The demo's PBS splits the beam: two paths, both from the source, each segment continuing
    /// the one before, and the menu lists the source, the branch to the PBS and both ends.
    #[test]
    fn paths_branch_at_the_splitter() {
        let (doc, trace, ports) = demo();
        let all = paths(&trace);
        assert!(all.len() >= 2, "{all:?}");
        for p in &all {
            assert!(p.windows(2).all(|w| next(&trace, w[0]).contains(&w[1])));
        }
        let keys: HashSet<String> = all.iter().map(|p| key(&trace, p)).collect();
        assert_eq!(keys.len(), all.len(), "keys are unique");
        let rows = rows(&doc, &trace, &ports, &HashSet::new());
        assert_eq!(rows[0].kind, RowKind::Source);
        assert!(rows.iter().any(|r| r.kind == RowKind::Branch && r.text.contains("PBS")), "{rows:#?}");
        let leaves: Vec<_> = rows.iter().filter(|r| r.kind == RowKind::Leaf).collect();
        assert_eq!(leaves.len(), all.len());
        assert!(leaves.iter().any(|r| r.text.starts_with("T · p")) && leaves.iter().any(|r| r.text.starts_with("R · s")), "{leaves:#?}");
        // Folding the source hides everything under it.
        let src = rows[0].key.clone();
        assert_eq!(super::rows(&doc, &trace, &ports, &HashSet::from([src])).len(), rows.iter().filter(|r| r.level == 0).count());
    }

    /// The caustic follows w(z) of each segment, the split shows as "(T)" or "(R)" with a stub to
    /// the other output, and the power steps down after the PBS.
    #[test]
    fn view_of_a_split_path() {
        let (doc, trace, ports) = demo();
        let all = paths(&trace);
        let v = view(&doc, &trace, &ports, &all[0]).unwrap();
        assert!(v.points.windows(2).all(|w| w[0].0 <= w[1].0 + 1e-9));
        assert!((v.points.last().unwrap().0 - v.length).abs() < 1e-6);
        for &(z, w) in v.points.iter().step_by(7) {
            let r = reading(&trace, &v, z).unwrap();
            assert!((r.w - w).abs() < 1e-9, "w at {z}: {} vs {w}", r.w);
        }
        let pbs = v.optics.iter().find(|o| o.label.starts_with("PBS")).unwrap();
        assert!(pbs.label.ends_with("(T)") || pbs.label.ends_with("(R)"), "{}", pbs.label);
        assert_eq!(v.stubs.len(), 1);
        assert!((v.stubs[0].z - pbs.z).abs() < 1e-9);
        assert!(all.iter().any(|p| key(&trace, p) == v.stubs[0].key), "the stub switches to a real path");
        assert!(v.power.len() >= 2 && v.power[0].share > v.power.last().unwrap().share, "{:?}", v.power);
        assert!(v.title.starts_with(&doc.node(v.source).unwrap().name) && v.title.ends_with(" mm"));
        assert!(v.tightest().is_some());
    }

    /// A point on the path maps back to its distance; off the path there is none.
    #[test]
    fn z_of_finds_points_on_the_path() {
        let (doc, trace, ports) = demo();
        let v = view(&doc, &trace, &ports, &paths(&trace)[0]).unwrap();
        let r = reading(&trace, &v, v.length * 0.4).unwrap();
        assert!((z_of(&trace, &v, r.at).unwrap() - v.length * 0.4).abs() < 1e-6);
        assert!(z_of(&trace, &v, r.at + DVec3::new(0.0, 0.0, 50.0)).is_none());
    }

    /// Two segments back to back (a retro mirror) start pass 2; the curvature is infinite at the
    /// waist and has the right sign around it.
    #[test]
    fn passes_and_curvature() {
        use lab_optics::Field;
        let seg = |start: DVec3, end: DVec3, path_start: f64, q0: f64, hit: Option<(NodeId, String)>| Segment {
            source: NodeId(1),
            start,
            end,
            w_start: 0.5,
            w_end: 0.5,
            waist: None,
            hit,
            blocked: None,
            depth: 0,
            field: Field { re: DVec3::X, im: DVec3::ZERO },
            power: 1.0,
            q_start: (q0, 100.0),
            lm2: 0.000_78,
            frame_x: DVec3::X,
            wavelength_nm: 780.0,
            path_start,
        };
        let trace = Trace {
            segments: vec![
                seg(DVec3::ZERO, DVec3::new(0.0, 200.0, 0.0), 0.0, -100.0, Some((NodeId(2), "m".into()))),
                seg(DVec3::new(0.0, 200.0, 0.0), DVec3::new(0.0, 50.0, 0.0), 200.0, 100.0, None),
            ],
        };
        let doc = Document::new("t");
        let v = view(&doc, &trace, &[], &paths(&trace)[0]).unwrap();
        assert_eq!(v.passes, vec![200.0]);
        assert_eq!(reading(&trace, &v, 150.0).unwrap().pass, 1);
        assert_eq!(reading(&trace, &v, 250.0).unwrap().pass, 2);
        assert!(reading(&trace, &v, 100.0).unwrap().r.is_infinite());
        assert!(reading(&trace, &v, 150.0).unwrap().r > 0.0 && reading(&trace, &v, 50.0).unwrap().r < 0.0);
    }
}
