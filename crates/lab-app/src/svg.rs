//! Vector top-view export: platform outlines, the hole grid, part footprints and names, the beams
//! coloured by wavelength, a scale bar and a legend, as one SVG string. Pure: no GPU, no window.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use lab_catalog::Catalog;
use lab_core::glam::{DVec2, DVec3};
use lab_core::model::{Document, NodeId, PartExport, Shape, SvgExport};
use lab_core::part::{Geometry, PartDef};
use lab_optics::Trace;

use crate::svg_symbols::{Symbol, lens_shape, symbol_for};

/// What the SVG shows besides outlines and beams, and the per-part adjustments of the export.
#[derive(Clone, Debug)]
pub struct SvgOptions {
    pub holes: bool,
    pub labels: bool,
    /// Draw parts with their schematic symbol instead of their real outline.
    pub symbols: bool,
    /// Page margin, percent of the drawing size.
    pub margin_pct: f64,
    pub parts: Vec<PartExport>,
    /// Preview only: frame this part with a dashed line.
    pub selected: Option<NodeId>,
    /// Preview only: keep this page rectangle `[x, y, w, h]`, so the picture does not rescale mid-drag.
    pub page: Option<[f64; 4]>,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self { holes: false, labels: true, symbols: false, margin_pct: 4.0, parts: Vec::new(), selected: None, page: None }
    }
}

impl From<&SvgExport> for SvgOptions {
    fn from(e: &SvgExport) -> Self {
        Self { holes: e.holes, labels: e.labels, symbols: e.symbols, margin_pct: e.margin_pct, parts: e.parts.clone(), selected: None, page: None }
    }
}

/// Mesh vertices kept per part for its footprint; the hull of a spread-out sample is close enough.
const MAX_POINTS: usize = 600;

/// Visible-spectrum colour of a wavelength (nm) as `#rrggbb`. Infrared is a dark red, ultraviolet a violet.
pub fn wavelength_color(nm: f64) -> String {
    let (r, g, b) = match nm {
        n if n < 380.0 => (0.55, 0.0, 1.0),
        n if n < 440.0 => ((440.0 - n) / 60.0, 0.0, 1.0),
        n if n < 490.0 => (0.0, (n - 440.0) / 50.0, 1.0),
        n if n < 510.0 => (0.0, 1.0, (510.0 - n) / 20.0),
        n if n < 580.0 => ((n - 510.0) / 70.0, 1.0, 0.0),
        n if n < 645.0 => (1.0, (645.0 - n) / 65.0, 0.0),
        n if n < 700.0 => (1.0, 0.0, 0.0),
        n => (0.55 + 0.25 * (1.0 - ((n - 700.0) / 400.0).clamp(0.0, 1.0)), 0.0, 0.0),
    };
    // Dim the green/yellow so lines stay readable on white.
    let k = 0.85;
    let c = |v: f64| (v * k * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", c(r), c(g), c(b))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Convex hull (counter-clockwise) of `points`, Andrew's monotone chain.
fn hull(mut p: Vec<DVec2>) -> Vec<DVec2> {
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: DVec2, a: DVec2, b: DVec2| (a - o).perp_dot(b - o);
    let mut h: Vec<DVec2> = Vec::new();
    for pass in 0..2 {
        let start = h.len();
        for &q in &p {
            while h.len() >= start + 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        if pass == 0 {
            p.reverse();
        }
    }
    h
}

/// The node's points in its own frame: the box or cylinder corners, or a sample of the part's mesh.
fn local_points(def: Option<&PartDef>, node: &lab_core::Node, cache: &mut HashMap<String, Vec<DVec3>>) -> Vec<DVec3> {
    let corners = |h: DVec3| {
        (0..8).map(move |i| DVec3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z }))
    };
    match &node.shape {
        Shape::Box { size } => corners(*size / 2.0).collect(),
        Shape::Cylinder { radius, length } => corners(DVec3::new(*radius, *radius, *length / 2.0)).collect(),
        Shape::Part => {
            let Some(def) = def else { return Vec::new() };
            let key = format!("{}|{:?}", node.part, node.params);
            cache.entry(key).or_insert_with(|| part_points(def, node)).clone()
        }
    }
}

fn part_points(def: &PartDef, node: &lab_core::Node) -> Vec<DVec3> {
    let mut all = Vec::new();
    match &def.geometry {
        Geometry::Parametric { generator, params } => {
            let mut params = params.clone();
            params.extend(node.params.clone());
            if let Ok(mesh) = lab_parts::generate(generator, &params) {
                all.extend(mesh.pieces.iter().flat_map(|(_, m)| m.positions.iter().copied()));
            }
        }
        Geometry::Mesh { asset } => {
            if let Some((_, path)) = lab_catalog::mesh_path(asset)
                && let Ok(pieces) = lab_import::read_glb(&path, usize::MAX)
            {
                all.extend(pieces.iter().flat_map(|(_, m)| m.positions.iter().copied()));
            }
        }
    }
    let step = all.len().div_ceil(MAX_POINTS).max(1);
    all.into_iter().step_by(step).collect()
}

/// A round length near `target` (1, 2 or 5 times a power of ten).
fn nice_length(target: f64) -> f64 {
    let pow = 10f64.powf(target.log10().floor());
    [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * pow).rev().find(|v| *v <= target).unwrap_or(pow)
}

/// The part of segment `a`-`b` inside the box `lo`-`hi` (Liang-Barsky), or `None` when it misses it.
fn clip_line(a: DVec2, b: DVec2, lo: DVec2, hi: DVec2) -> Option<(DVec2, DVec2)> {
    let (d, mut t0, mut t1) = (b - a, 0.0f64, 1.0f64);
    for (p, q) in [(-d.x, a.x - lo.x), (d.x, hi.x - a.x), (-d.y, a.y - lo.y), (d.y, hi.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 { t0 = t0.max(t) } else { t1 = t1.min(t) }
        }
    }
    (t0 <= t1).then(|| (a + d * t0, a + d * t1))
}

/// A part as the export sees it: footprint, symbol and placement, in page space (mm, y down).
struct ScenePart {
    id: NodeId,
    name: String,
    /// Convex footprint seen from above.
    hull: Vec<DVec2>,
    /// Where the label goes by default (centroid of the footprint).
    centre: DVec2,
    /// Centre of the footprint's box along and across the beam: pivot of every adjustment.
    pivot: DVec2,
    /// Direction the symbol's +x takes on the page, radians.
    angle: f64,
    /// Footprint extent across the beam, mm.
    across: f64,
    optical: bool,
    symbol: Option<&'static Symbol>,
}

/// Everything the export needs from the document, computed once (the mesh hulls are the slow
/// part). [`SvgScene::render`] then draws it for any options, so the export panel can redraw
/// while the user drags.
pub struct SvgScene {
    name: String,
    outlines: Vec<Vec<DVec2>>,
    holes: Vec<DVec2>,
    hole_r: f64,
    parts: Vec<ScenePart>,
    /// (start, end, wavelength nm, ends in free space)
    beams: Vec<(DVec2, DVec2, f64, bool)>,
}

/// A drawn part, for hit-testing in the preview. Page coordinates, y down.
#[derive(Clone, Debug)]
pub struct PartHit {
    pub id: NodeId,
    pub outline: Vec<DVec2>,
    /// Box (min, max) of the label, when one is drawn.
    pub label: Option<(DVec2, DVec2)>,
}

pub struct Rendered {
    pub svg: String,
    /// `[x, y, width, height]` of the page, mm.
    pub view_box: [f64; 4],
    /// Visible parts in drawing order (hit-test from the back).
    pub hits: Vec<PartHit>,
}

fn adjust(p: DVec2, pivot: DVec2, a: &PartExport) -> DVec2 {
    pivot + DVec2::from_angle(a.rotation.to_radians()).rotate((p - pivot) * a.scale) + DVec2::new(a.dx, a.dy)
}

impl SvgScene {
    pub fn new(doc: &Document, catalog: &Catalog, trace: &Trace) -> Self {
        let flip = |p: DVec2| DVec2::new(p.x, -p.y);
        let mut outlines: Vec<Vec<DVec2>> = Vec::new();
        let mut holes: Vec<DVec2> = Vec::new();
        let mut parts: Vec<ScenePart> = Vec::new();
        let mut hole_r = 3.0;
        for platform in &doc.platforms {
            let Some((origin, rot)) = doc.platform_pose(platform.id) else { continue };
            let to_world = |p: DVec2| DVec2::from_angle(rot).rotate(p) + origin.truncate();
            if let Ok(path) = platform.outline_path() {
                outlines.push(path.points.iter().map(|p| flip(to_world(*p))).collect());
            }
            if let Ok(set) = lab_core::compute_holes(platform) {
                hole_r = set.thread_radius;
                holes.extend(set.iter().map(|i| flip(to_world(set.position(i)))));
            }
        }
        let mut cache = HashMap::new();
        for node in &doc.nodes {
            let def = catalog.get(&node.part);
            let Some(pose) = lab_optics::world_pose(doc, node.id) else { continue };
            let world = |p: DVec3| flip(pose.transform_point3(p).truncate());
            let points: Vec<DVec2> = local_points(def, node, &mut cache).into_iter().map(world).collect();
            let shape = hull(points);
            if shape.len() < 3 {
                continue;
            }
            let symbol = def.filter(|_| matches!(node.shape, Shape::Part)).and_then(|d| {
                let generator = match &d.geometry {
                    Geometry::Parametric { generator, .. } => Some(generator.as_str()),
                    Geometry::Mesh { .. } => None,
                };
                let focal = node
                    .params
                    .get("focal_length_mm")
                    .and_then(|v| v.as_f64())
                    .or_else(|| d.meta.get("focal_length_mm").and_then(|f| f.trim().parse::<f64>().ok()));
                let lens = Some(lens_shape(&d.name, d.meta.get("lens_shape").map(String::as_str), focal));
                symbol_for(&node.part, d.optical_ports.first().map(|p| p.kind.as_str()), generator, lens)
            });
            // The beam runs along the part's +Y (-Y for reflective parts); on the page y is flipped.
            let beam = pose.transform_vector3(DVec3::new(0.0, if symbol.is_some_and(|s| s.reversed) { -1.0 } else { 1.0 }, 0.0));
            let axis = flip(beam.truncate()).try_normalize().unwrap_or(DVec2::X);
            let side = axis.perp();
            let (mut u, mut v) = ((f64::MAX, f64::MIN), (f64::MAX, f64::MIN));
            for p in &shape {
                let (pu, pv) = (p.dot(axis), p.dot(side));
                u = (u.0.min(pu), u.1.max(pu));
                v = (v.0.min(pv), v.1.max(pv));
            }
            parts.push(ScenePart {
                id: node.id,
                name: node.name.clone(),
                centre: shape.iter().sum::<DVec2>() / shape.len() as f64,
                pivot: axis * ((u.0 + u.1) / 2.0) + side * ((v.0 + v.1) / 2.0),
                angle: axis.y.atan2(axis.x),
                across: v.1 - v.0,
                optical: def.is_some_and(|d| !d.optical_ports.is_empty()),
                symbol,
                hull: shape,
            });
        }
        let (sources, _) = lab_optics::scene(doc, &|p| catalog.get(p).cloned());
        let wavelength: HashMap<_, _> = sources.iter().map(|s| (s.node, s.wavelength_nm)).collect();
        let beams = trace
            .segments
            .iter()
            .map(|s| {
                let open = s.hit.is_none() && s.blocked.is_none();
                (flip(s.start.truncate()), flip(s.end.truncate()), wavelength.get(&s.source).copied().unwrap_or(780.0), open)
            })
            .collect();
        Self { name: doc.name.clone(), outlines, holes, hole_r, parts, beams }
    }

    /// The parts the panel lists: those on the optical path.
    pub fn optical_parts(&self) -> impl Iterator<Item = (NodeId, &str, bool)> {
        self.parts.iter().filter(|p| p.optical).map(|p| (p.id, p.name.as_str(), p.symbol.is_some()))
    }

    pub fn part_name(&self, id: NodeId) -> Option<&str> {
        self.parts.iter().find(|p| p.id == id).map(|p| p.name.as_str())
    }

    pub fn has_part(&self, id: NodeId) -> bool {
        self.parts.iter().any(|p| p.id == id)
    }

    /// Where the part's drawing is, ignoring its adjustment: centre of its footprint (page mm).
    pub fn part_pivot(&self, id: NodeId) -> Option<DVec2> {
        self.parts.iter().find(|p| p.id == id).map(|p| p.pivot)
    }

    pub fn render(&self, options: &SvgOptions) -> Rendered {
        let neutral = |id| PartExport::new(id);
        let adj_of = |id: NodeId| options.parts.iter().find(|a| a.id == id).cloned().unwrap_or_else(|| neutral(id));
        // Symbol placement of a part: scale so it spans the footprint across the beam.
        let symbol_scale = |p: &ScenePart, sym: &Symbol| if p.across > 1e-3 { p.across / sym.size[1] } else { 1.0 };
        // The polygon each visible part covers on the page, after its adjustment.
        let mut shown: Vec<(&ScenePart, PartExport, Vec<DVec2>)> = Vec::new();
        for p in &self.parts {
            let a = adj_of(p.id);
            if a.hidden {
                continue;
            }
            let poly: Vec<DVec2> = match p.symbol.filter(|_| options.symbols) {
                Some(sym) => {
                    let s = symbol_scale(p, sym) * a.scale;
                    let (hw, hh) = (sym.size[0] / 2.0 * s, sym.size[1] / 2.0 * s);
                    let turn = DVec2::from_angle(p.angle + a.rotation.to_radians());
                    [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
                        .iter()
                        .map(|(x, y)| p.pivot + DVec2::new(a.dx, a.dy) + turn.rotate(DVec2::new(*x, *y)))
                        .collect()
                }
                None => p.hull.iter().map(|q| adjust(*q, p.pivot, &a)).collect(),
            };
            shown.push((p, a, poly));
        }
        let font_label_pos = |p: &ScenePart, a: &PartExport| p.centre + DVec2::new(a.dx + a.label_dx, a.dy + a.label_dy);

        // Bounds of the platforms, parts and beams that end on something; an open beam end (up to
        // thousands of mm) must not set the page size, so it is clipped to this box plus a margin.
        let bounds = |pts: &mut dyn Iterator<Item = DVec2>| pts.fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let label_pts: Vec<DVec2> = if options.labels { shown.iter().filter(|(p, ..)| p.optical).map(|(p, a, _)| font_label_pos(p, a)).collect() } else { Vec::new() };
        let drawn = self.outlines.iter().flatten().copied().chain(shown.iter().flat_map(|(_, _, poly)| poly.iter().copied())).chain(label_pts.iter().copied());
        let beam_pts = self.beams.iter().flat_map(|b| if b.3 { vec![b.0] } else { vec![b.0, b.1] });
        let (mut min, mut max) = bounds(&mut drawn.clone().chain(beam_pts));
        if min.x > max.x {
            (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
        }
        if drawn.clone().next().is_none() {
            // Nothing but beams: they are the drawing.
            (min, max) = bounds(&mut self.beams.iter().flat_map(|b| [b.0, b.1]));
            if min.x > max.x {
                (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
            }
        }
        let extent = (max - min).max_element().max(1.0);
        let margin = extent * options.margin_pct.clamp(0.0, 40.0) / 100.0;
        let (clip_lo, clip_hi) = (min - DVec2::splat(margin), max + DVec2::splat(margin));
        let beam: Vec<(DVec2, DVec2, f64, bool)> = self
            .beams
            .iter()
            .filter_map(|&(a, b, nm, open)| if open { clip_line(a, b, clip_lo, clip_hi).map(|(a, b)| (a, b, nm, open)) } else { Some((a, b, nm, open)) })
            .collect();
        let (font, stroke) = (extent / 70.0, extent / 900.0);
        let legend: BTreeMap<u64, f64> = beam.iter().map(|b| (b.2.round() as u64, b.2)).collect();
        let header = font * (3.5 + legend.len() as f64 * 1.6);
        let footer = font * 4.0;
        let (x0, y0) = (min.x - margin, min.y - margin - header);
        let (w, h) = (max.x - min.x + 2.0 * margin, max.y - min.y + 2.0 * margin + header + footer);
        let [x0, y0, w, h] = options.page.unwrap_or([x0, y0, w, h]);

        let mut svg = String::new();
        let _ = writeln!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0:.1} {y0:.1} {w:.1} {h:.1}\" width=\"{:.0}mm\" height=\"{:.0}mm\" font-family=\"sans-serif\">",
            w, h
        );
        let _ = writeln!(svg, "<rect x=\"{x0:.1}\" y=\"{y0:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"#ffffff\"/>");
        let poly = |pts: &[DVec2]| {
            let mut d = String::new();
            for (i, p) in pts.iter().enumerate() {
                let _ = write!(d, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, p.x, p.y);
            }
            d + "Z"
        };
        let using = |p: &ScenePart| p.symbol.filter(|_| options.symbols);
        // Symbols used by at least one visible part, each defined once.
        let mut used: Vec<&Symbol> = Vec::new();
        for (p, ..) in &shown {
            if let Some(sym) = using(p)
                && !used.iter().any(|u| u.id == sym.id)
            {
                used.push(sym);
            }
        }
        if !used.is_empty() {
            let _ = writeln!(svg, "<defs>");
            for sym in &used {
                let _ = writeln!(svg, "<g id=\"sym-{}\" fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</g>", sym.id, sym.inner);
            }
            let _ = writeln!(svg, "</defs>");
        }
        let _ = writeln!(svg, "<g id=\"platforms\" fill=\"#f3f3f3\" stroke=\"#333333\" stroke-width=\"{:.2}\">", stroke * 2.0);
        for o in &self.outlines {
            let _ = writeln!(svg, "<path d=\"{}\"/>", poly(o));
        }
        let _ = writeln!(svg, "</g>");
        if options.holes && !self.holes.is_empty() {
            let hole_r = self.hole_r;
            let mut d = String::new();
            for p in &self.holes {
                let _ = write!(d, "M {:.1} {:.1} a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 ", p.x - hole_r, p.y, 2.0 * hole_r, -2.0 * hole_r);
            }
            let _ = writeln!(svg, "<path id=\"holes\" d=\"{d}\" fill=\"none\" stroke=\"#bbbbbb\" stroke-width=\"{stroke:.2}\"/>");
        }
        let _ = writeln!(svg, "<g id=\"parts\" fill=\"#d8dde6\" fill-opacity=\"0.8\" stroke=\"#555555\" stroke-width=\"{stroke:.2}\">");
        for (p, _, shape) in &shown {
            if using(p).is_none() {
                let _ = writeln!(svg, "<path d=\"{}\"/>", poly(shape));
            }
        }
        let _ = writeln!(svg, "</g>");
        if !used.is_empty() {
            let _ = writeln!(svg, "<g id=\"symbols\" color=\"#333333\">");
            for (p, a, _) in &shown {
                let Some(sym) = using(p) else { continue };
                let s = symbol_scale(p, sym) * a.scale;
                let _ = writeln!(
                    svg,
                    "<use href=\"#sym-{}\" transform=\"translate({:.2} {:.2}) rotate({:.2}) scale({s:.4})\" stroke-width=\"{:.3}\"/>",
                    sym.id,
                    p.pivot.x + a.dx,
                    p.pivot.y + a.dy,
                    p.angle.to_degrees() + a.rotation,
                    stroke * 2.0 / s
                );
            }
            let _ = writeln!(svg, "</g>");
        }
        let _ = writeln!(svg, "<g id=\"beams\" fill=\"none\" stroke-width=\"{:.2}\" stroke-linecap=\"round\">", stroke * 2.5);
        for (a, b, nm, _) in &beam {
            let _ = writeln!(svg, "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\"/>", a.x, a.y, b.x, b.y, wavelength_color(*nm));
        }
        let _ = writeln!(svg, "</g>");
        let mut labels: Vec<(NodeId, DVec2, &str)> = Vec::new();
        if options.labels {
            labels.extend(shown.iter().filter(|(p, ..)| p.optical).map(|(p, a, _)| (p.id, font_label_pos(p, a), p.name.as_str())));
        }
        if !labels.is_empty() {
            let _ = writeln!(svg, "<g id=\"labels\" font-size=\"{font:.1}\" fill=\"#111111\" text-anchor=\"middle\">");
            for (_, at, name) in &labels {
                let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\">{}</text>", at.x, at.y - font * 0.8, escape(name));
            }
            let _ = writeln!(svg, "</g>");
        }
        // Title and legend above the drawing; scale bar below it.
        let _ = writeln!(svg, "<g id=\"legend\" font-size=\"{font:.1}\" fill=\"#111111\">");
        let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{:.1}\" font-weight=\"bold\">{}</text>", min.x, y0 + font * 2.0, font * 1.4, escape(&self.name));
        for (k, nm) in legend.values().enumerate() {
            let y = y0 + font * (3.8 + 1.6 * k as f64);
            let _ = writeln!(svg, "<line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"{}\" stroke-width=\"{:.2}\"/>", min.x, min.x + font * 3.0, wavelength_color(*nm), stroke * 5.0);
            let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\">{nm:.0} nm</text>", min.x + font * 4.0, y + font * 0.35);
        }
        let _ = writeln!(svg, "</g>");
        let bar = nice_length((max.x - min.x).max(extent * 0.2) * 0.25);
        let y = max.y + margin + footer * 0.5;
        let _ = writeln!(
            svg,
            "<g id=\"scale\" stroke=\"#111111\" stroke-width=\"{:.2}\"><line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\"/><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{font:.1}\" stroke=\"none\" fill=\"#111111\">{bar:.0} mm</text></g>",
            stroke * 3.0,
            min.x, min.x + bar,
            min.x, y - font * 0.6, min.x, y + font * 0.6,
            min.x + bar, y - font * 0.6, min.x + bar, y + font * 0.6,
            min.x + bar + font, y + font * 0.35,
        );
        // Preview only: frame the selected part.
        if let Some((_, _, shape)) = options.selected.and_then(|id| shown.iter().find(|(p, ..)| p.id == id)) {
            let _ = writeln!(svg, "<path id=\"selection\" d=\"{}\" fill=\"none\" stroke=\"#0a84ff\" stroke-width=\"{:.2}\" stroke-dasharray=\"{:.1} {:.1}\"/>", poly(shape), stroke * 3.0, font * 0.5, font * 0.4);
        }
        svg.push_str("</svg>\n");

        let hits = shown
            .iter()
            .map(|(p, a, shape)| {
                let label = (options.labels && p.optical).then(|| {
                    let at = font_label_pos(p, a);
                    let half = font * 0.3 * p.name.chars().count() as f64;
                    (DVec2::new(at.x - half, at.y - font * 0.9), DVec2::new(at.x + half, at.y + font * 0.2))
                });
                PartHit { id: p.id, outline: shape.clone(), label }
            })
            .collect();
        Rendered { svg, view_box: [x0, y0, w, h], hits }
    }
}

/// The top view of `doc` and its beam `trace` as an SVG (mm, +X right, +Y up the page).
pub fn top_view_svg(doc: &Document, catalog: &Catalog, trace: &Trace, options: SvgOptions) -> String {
    SvgScene::new(doc, catalog, trace).render(&options).svg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_svg(options: SvgOptions) -> String {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        top_view_svg(&doc, &catalog, &trace, options)
    }

    #[test]
    fn demo_exports_outlines_parts_beams_scale_and_legend() {
        let svg = demo_svg(SvgOptions::default());
        assert!(svg.starts_with("<svg ") && svg.trim_end().ends_with("</svg>"));
        for id in ["platforms", "parts", "beams", "labels", "legend", "scale"] {
            assert!(svg.contains(&format!("id=\"{id}\"")), "missing {id}");
        }
        assert!(svg.matches("<line").count() >= 6, "beam segments missing");
        assert!(svg.contains(" nm</text>") && svg.contains(" mm</text>"));
        assert!(!svg.contains("id=\"holes\""), "holes are off by default");
        assert!(svg.contains(">M1<"), "the mirror is labelled");
    }

    fn view_box(svg: &str) -> Vec<f64> {
        let at = svg.find("viewBox=\"").unwrap() + 9;
        svg[at..].split('"').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect()
    }

    #[test]
    fn open_beam_ends_do_not_set_the_page_size() {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let mut trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let before = view_box(&top_view_svg(&doc, &catalog, &trace, SvgOptions::default()));
        let mut far = trace.segments[0].clone();
        far.end = far.start + lab_core::glam::DVec3::new(5000.0, 4000.0, 0.0);
        far.hit = None;
        far.blocked = None;
        trace.segments.push(far);
        let after = view_box(&top_view_svg(&doc, &catalog, &trace, SvgOptions::default()));
        assert_eq!(before, after, "an open beam of 5000 mm changed the page");
        assert!(after[2] < 3000.0, "page is {} mm wide", after[2]);
    }

    #[test]
    fn clip_line_keeps_the_inside_and_drops_a_miss() {
        let (lo, hi) = (DVec2::ZERO, DVec2::new(10.0, 10.0));
        let (a, b) = clip_line(DVec2::new(5.0, 5.0), DVec2::new(5000.0, 5.0), lo, hi).unwrap();
        assert_eq!((a, b), (DVec2::new(5.0, 5.0), DVec2::new(10.0, 5.0)));
        assert!(clip_line(DVec2::new(20.0, 0.0), DVec2::new(20.0, 10.0), lo, hi).is_none());
    }

    #[test]
    fn hole_grid_is_optional() {
        assert!(demo_svg(SvgOptions { holes: true, labels: false, ..Default::default() }).contains("id=\"holes\""));
        assert!(!demo_svg(SvgOptions { holes: false, labels: false, ..Default::default() }).contains("id=\"labels\""));
    }

    #[test]
    fn colours_follow_the_wavelength() {
        assert_eq!(wavelength_color(650.0), "#d90000");
        assert!(wavelength_color(532.0).starts_with("#") && wavelength_color(532.0) != wavelength_color(780.0));
        assert_eq!(nice_length(130.0), 100.0);
        assert_eq!(nice_length(260.0), 200.0);
        assert_eq!(nice_length(700.0), 500.0);
    }

    #[test]
    fn hull_drops_interior_points() {
        let square = [DVec2::new(0.0, 0.0), DVec2::new(2.0, 0.0), DVec2::new(2.0, 2.0), DVec2::new(0.0, 2.0), DVec2::new(1.0, 1.0)];
        assert_eq!(hull(square.to_vec()).len(), 4);
    }

    #[test]
    fn names_are_escaped() {
        assert_eq!(escape("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
    }

    fn demo_scene() -> (Document, SvgScene) {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let scene = SvgScene::new(&doc, &catalog, &trace);
        (doc, scene)
    }

    fn id_of(doc: &Document, name: &str) -> NodeId {
        doc.nodes.iter().find(|n| n.name == name).unwrap().id
    }

    #[test]
    fn symbols_mode_draws_the_symbol_groups_and_outline_mode_does_not() {
        let outline = demo_svg(SvgOptions::default());
        assert!(!outline.contains("id=\"sym-") && !outline.contains("<use "), "real outline mode has no symbols");
        let svg = demo_svg(SvgOptions { symbols: true, ..Default::default() });
        assert!(svg.contains("<defs>") && svg.contains("id=\"sym-") && svg.contains("<use href=\"#sym-") && svg.contains("id=\"symbols\""));
        // Every part keeps beams, labels, legend and scale bar.
        for id in ["platforms", "parts", "beams", "labels", "legend", "scale"] {
            assert!(svg.contains(&format!("id=\"{id}\"")), "missing {id}");
        }
        // The mirror gets the mirror symbol; the parts without one keep their outline path.
        assert!(svg.contains("href=\"#sym-mirror\""));
        // The demo lens is a "Plano-Convex Lens" in the library, so it gets that variant, in colour.
        assert!(svg.contains("href=\"#sym-lens-plano-convex\"") && !svg.contains("sym-lens-convex"));
        assert!(svg.contains("fill=\"#"), "symbols carry their own fill colours");
        let parts = &svg[svg.find("<g id=\"parts\"").unwrap()..svg.find("<g id=\"symbols\"").unwrap()];
        assert!(parts.contains("<path"), "posts and mounts fall back to outlines");
    }

    #[test]
    fn neutral_adjustments_leave_the_drawing_alone() {
        let (doc, scene) = demo_scene();
        let base = scene.render(&SvgOptions::default()).svg;
        let options = SvgOptions { parts: vec![PartExport::new(id_of(&doc, "M1"))], ..Default::default() };
        assert_eq!(scene.render(&options).svg, base);
        // Same as the one-call export.
        let catalog = Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        assert_eq!(top_view_svg(&doc, &catalog, &trace, SvgOptions::default()), base);
    }

    #[test]
    fn adjustments_change_only_the_export() {
        let (doc, scene) = demo_scene();
        let before = doc.clone();
        let m1 = id_of(&doc, "M1");
        let base = scene.render(&SvgOptions { symbols: true, ..Default::default() });
        let adj = |f: &dyn Fn(&mut PartExport)| {
            let mut a = PartExport::new(m1);
            f(&mut a);
            scene.render(&SvgOptions { symbols: true, parts: vec![a], ..Default::default() })
        };
        assert_ne!(adj(&|a| a.dx = 30.0).svg, base.svg, "moving changes the drawing");
        assert_ne!(adj(&|a| a.rotation = 45.0).svg, base.svg, "turning changes it");
        assert_ne!(adj(&|a| a.scale = 2.0).svg, base.svg, "scaling changes it");
        let moved_label = adj(&|a| (a.label_dx, a.label_dy) = (15.0, 15.0));
        assert_ne!(moved_label.svg, base.svg, "dragging the label changes it");
        let hidden = adj(&|a| a.hidden = true);
        assert!(!hidden.svg.contains(">M1<") && base.svg.contains(">M1<"), "a hidden part loses its label too");
        assert_eq!(hidden.hits.len() + 1, base.hits.len());
        assert!(doc.content_eq(&before), "the document never changes");
        // The same adjustments work on the real outline.
        let mut a = PartExport::new(m1);
        a.dx = 30.0;
        assert_ne!(scene.render(&SvgOptions { parts: vec![a], ..Default::default() }).svg, scene.render(&SvgOptions::default()).svg);
    }

    #[test]
    fn page_options_apply_and_the_preview_frame_is_not_exported() {
        let (doc, scene) = demo_scene();
        let wide = scene.render(&SvgOptions { margin_pct: 12.0, ..Default::default() });
        let tight = scene.render(&SvgOptions { margin_pct: 0.0, ..Default::default() });
        assert!(wide.view_box[2] > tight.view_box[2]);
        let m1 = id_of(&doc, "M1");
        let picked = scene.render(&SvgOptions { selected: Some(m1), ..Default::default() });
        assert!(picked.svg.contains("id=\"selection\"") && !tight.svg.contains("id=\"selection\""));
        let held = scene.render(&SvgOptions { page: Some([0.0, 0.0, 100.0, 50.0]), ..Default::default() });
        assert_eq!(held.view_box, [0.0, 0.0, 100.0, 50.0]);
        let hit = picked.hits.iter().find(|h| h.id == m1).unwrap();
        assert!(hit.outline.len() >= 3 && hit.label.is_some());
    }

    #[test]
    fn saved_settings_become_options() {
        let mut e = SvgExport { symbols: true, holes: true, labels: false, margin_pct: 9.0, parts: Vec::new() };
        e.part_mut(NodeId(5)).hidden = true;
        let o = SvgOptions::from(&e);
        assert!(o.symbols && o.holes && !o.labels && o.margin_pct == 9.0 && o.parts.len() == 1 && o.selected.is_none());
    }
}
