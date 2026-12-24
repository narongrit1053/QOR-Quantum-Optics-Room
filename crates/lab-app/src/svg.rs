//! Vector top-view export: platform outlines, the hole grid, part footprints (or schematic symbols
//! at real size, placed at each part's optical port) and short tags, the beams coloured by
//! wavelength, a scale bar and a legend, as one SVG string. Pure: no GPU, no window.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use lab_catalog::Catalog;
use lab_core::glam::{DAffine3, DVec2, DVec3};
use lab_core::model::{BeamStyle, DiagramNote, Document, LabelPos, NodeId, NoteFill, NoteKind, NoteShape, PartExport, Shape, SvgExport, SvgTheme};
use lab_core::part::{Geometry, Params, PartDef};
use lab_optics::Trace;

use crate::svg_beams::{Strip, by_hand, gaussian, radius, sides};
use crate::svg_symbols::{NONE_ID, Symbol, lens_shape, symbol as symbol_by_id, symbol_for};

/// What the SVG shows besides outlines and beams, and the per-part adjustments of the export.
#[derive(Clone, Debug)]
pub struct SvgOptions {
    pub holes: bool,
    pub labels: bool,
    /// Draw parts with their schematic symbol instead of their real outline.
    pub symbols: bool,
    /// Page margin, percent of the drawing size.
    pub margin_pct: f64,
    pub theme: SvgTheme,
    /// Fit the page to the optics, not the whole platform.
    pub crop: bool,
    /// Arrowheads on the beams.
    pub arrows: bool,
    pub beam_style: BeamStyle,
    /// How many times wider than real [`BeamStyle::Width`] draws the beams.
    pub beam_ratio: f64,
    pub parts: Vec<PartExport>,
    /// Preview only: frame these parts with a dashed line.
    pub selected: Vec<NodeId>,
    /// Preview only: keep this page rectangle `[x, y, w, h]`, so the picture does not rescale mid-drag.
    pub page: Option<[f64; 4]>,
    /// Preview only: width / height of the canvas. The page grows around its centre to this
    /// shape, so the drawing fills the canvas; the saved file keeps its own page.
    pub aspect: Option<f64>,
    /// On screen only: beams of out-of-date lasers are faint. The saved file is never dimmed.
    pub dim_stale: bool,
    /// Free text, arrows and dimensions drawn on top.
    pub notes: Vec<DiagramNote>,
    /// Preview only: frame these notes. One that is selected alone gets its handles too.
    pub selected_notes: Vec<usize>,
    /// The diagram page's area `[x, y, w, h]` (mm); `None` fits the drawing.
    pub area: Option<[f64; 4]>,
    /// Print scale 1 : `scale` of the page; 0 prints the drawing at 1 : 1.
    pub scale: f64,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            holes: false,
            labels: true,
            symbols: false,
            margin_pct: 4.0,
            theme: SvgTheme::Light,
            crop: true,
            arrows: false,
            beam_style: BeamStyle::Line,
            beam_ratio: 10.0,
            parts: Vec::new(),
            selected: Vec::new(),
            page: None,
            aspect: None,
            dim_stale: false,
            notes: Vec::new(),
            selected_notes: Vec::new(),
            area: None,
            scale: 0.0,
        }
    }
}

impl From<&SvgExport> for SvgOptions {
    fn from(e: &SvgExport) -> Self {
        let page = e.pages.get(e.page);
        Self {
            holes: e.holes,
            labels: e.labels,
            symbols: e.symbols,
            margin_pct: e.margin_pct,
            theme: e.theme,
            crop: e.crop,
            arrows: e.arrows,
            beam_style: e.beam_style,
            beam_ratio: e.beam_ratio,
            parts: e.parts.clone(),
            notes: e.notes.clone(),
            area: page.and_then(|p| p.area),
            scale: page.map_or(0.0, |p| p.scale),
            ..Self::default()
        }
    }
}

/// `rect` grown around its centre to the shape `aspect` (width / height); never smaller.
pub fn grow_to([x, y, w, h]: [f64; 4], aspect: Option<f64>) -> [f64; 4] {
    let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0) else { return [x, y, w, h] };
    let (gw, gh) = (w.max(h * aspect), h.max(w / aspect));
    [x - (gw - w) / 2.0, y - (gh - h) / 2.0, gw, gh]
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
/// Mesh points by part, geometry and params, kept for the whole session: the diagram rebuilds its
/// scene after every edit, and generating meshes or reading GLB files each time cost ~45 ms.
static POINTS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Vec<DVec3>>>> = std::sync::LazyLock::new(Default::default);

fn local_points(def: Option<&PartDef>, node: &lab_core::Node) -> Vec<DVec3> {
    let corners = |h: DVec3| {
        (0..8).map(move |i| DVec3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z }))
    };
    match &node.shape {
        Shape::Box { size } => corners(*size / 2.0).collect(),
        Shape::Cylinder { radius, length } => corners(DVec3::new(*radius, *radius, *length / 2.0)).collect(),
        Shape::Part => {
            let Some(def) = def else { return Vec::new() };
            let key = format!("{}|{:?}|{:?}", node.part, def.geometry, node.params);
            if let Some(points) = POINTS.lock().unwrap().get(&key) {
                return points.clone();
            }
            let points = part_points(def, node);
            POINTS.lock().unwrap().insert(key, points.clone());
            points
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

/// The usual size (mm) of a page without 3D parts: what an empty one shows, and what sets its text size.
const OWN_PAGE: DVec2 = DVec2::new(800.0, 400.0);

/// Two mirror ports closer than this on the table (mm) are one stack, like a periscope, not a cavity.
const MIN_CAVITY_SPREAD: f64 = 20.0;

/// Whether `p` lies inside the convex polygon `outer` (either winding, 0.05 mm tolerance).
fn point_in_convex(p: DVec2, outer: &[DVec2]) -> bool {
    const TOL: f64 = 0.05;
    if outer.len() < 3 {
        return false;
    }
    let area: f64 = (0..outer.len()).map(|i| outer[i].perp_dot(outer[(i + 1) % outer.len()])).sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    (0..outer.len()).all(|i| {
        let (a, b) = (outer[i], outer[(i + 1) % outer.len()]);
        let edge = b - a;
        let len = edge.length();
        len < 1e-9 || sign * edge.perp_dot(p - a) / len >= -TOL
    })
}

/// The part of the line `a` → `b` (as fractions 0..1) inside the convex polygon, either winding.
fn clip_convex(a: DVec2, b: DVec2, poly: &[DVec2]) -> Option<(f64, f64)> {
    let area: f64 = (0..poly.len()).map(|i| poly[i].perp_dot(poly[(i + 1) % poly.len()])).sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (i, p) in poly.iter().enumerate() {
        let edge = poly[(i + 1) % poly.len()] - *p;
        // Distance to the edge's inner side at both ends; inside is positive.
        let (da, db) = (sign * edge.perp_dot(a - *p), sign * edge.perp_dot(b - *p));
        if da < 0.0 && db < 0.0 {
            return None;
        } else if da < 0.0 {
            t0 = t0.max(da / (da - db));
        } else if db < 0.0 {
            t1 = t1.min(da / (da - db));
        }
    }
    (t0 < t1).then_some((t0, t1))
}

/// Whether the convex polygon `inner` lies inside the convex polygon `outer` (either winding).
fn inside_convex(inner: &[DVec2], outer: &[DVec2]) -> bool {
    inner.len() >= 3 && inner.iter().all(|p| point_in_convex(*p, outer))
}

/// Whether two convex polygons share some area (touching edges do not count).
fn convex_overlap(a: &[DVec2], b: &[DVec2]) -> bool {
    let apart = |a: &[DVec2], b: &[DVec2]| {
        (0..a.len()).any(|i| {
            let side = (a[(i + 1) % a.len()] - a[i]).perp();
            let span = |poly: &[DVec2]| poly.iter().map(|p| p.dot(side)).fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let (a, b) = (span(a), span(b));
            side != DVec2::ZERO && (a.1 <= b.0 || b.1 <= a.0)
        })
    };
    !apart(a, b) && !apart(b, a)
}

/// A post, holder, base or table clamp, by its category in the library or a supplier's catalog.
fn is_support(category: &str) -> bool {
    let c = category.to_lowercase();
    c.starts_with("posts") || c.starts_with("bases") || c.contains("post assemblies")
}

/// Centre of area of a polygon (mean of the corners when it has no area).
fn centroid(poly: &[DVec2]) -> DVec2 {
    let n = poly.len();
    let area2: f64 = (0..n).map(|i| poly[i].perp_dot(poly[(i + 1) % n])).sum();
    if area2.abs() < 1e-9 {
        return poly.iter().copied().sum::<DVec2>() / n.max(1) as f64;
    }
    let c: DVec2 = (0..n).map(|i| (poly[i] + poly[(i + 1) % n]) * poly[i].perp_dot(poly[(i + 1) % n])).sum();
    c / (3.0 * area2)
}

/// Page boxes by the square of the page they reach into, so a part is compared with what is around
/// it and not with the whole room.
struct Near {
    size: f64,
    squares: HashMap<(i64, i64), Vec<usize>>,
    /// Boxes over too many squares, and those with no limits: near everything.
    always: Vec<usize>,
}

impl Near {
    /// `size`: the edge of a square, mm, about the size of what is put in.
    fn new(size: f64) -> Self {
        Self { size, squares: HashMap::new(), always: Vec::new() }
    }

    fn of(size: f64, boxes: impl Iterator<Item = (DVec2, DVec2)>) -> Self {
        let mut near = Self::new(size);
        boxes.enumerate().for_each(|(i, b)| near.insert(i, b));
        near
    }

    fn squares((lo, hi): (DVec2, DVec2), size: f64) -> Option<impl Iterator<Item = (i64, i64)>> {
        let (a, b) = ((lo / size).floor(), (hi / size).floor());
        let n = (b - a + 1.0).max(DVec2::ZERO);
        // Also refuses boxes that are not numbers.
        (n.x * n.y <= 256.0 && a.is_finite() && b.is_finite())
            .then(|| (a.x as i64..=b.x as i64).flat_map(move |x| (a.y as i64..=b.y as i64).map(move |y| (x, y))))
    }

    fn insert(&mut self, i: usize, b: (DVec2, DVec2)) {
        match Self::squares(b, self.size) {
            Some(squares) => squares.for_each(|s| self.squares.entry(s).or_default().push(i)),
            None => self.always.push(i),
        }
    }

    /// Everything that may touch the box, in the order of its number.
    fn near(&self, b: (DVec2, DVec2)) -> Vec<usize> {
        let mut out = self.always.clone();
        #[cfg(test)]
        let b = if tests::COMPARE_ALL.get() { (DVec2::MIN, DVec2::MAX) } else { b };
        match Self::squares(b, self.size) {
            Some(squares) => squares.filter_map(|s| self.squares.get(&s)).for_each(|v| out.extend(v)),
            None => self.squares.values().for_each(|v| out.extend(v)),
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The box outside which no point counts as inside the convex polygon ([`point_in_convex`] has a
/// tolerance, which reaches far beyond a very sharp corner: such a polygon has no limits).
fn limits(poly: &[DVec2]) -> (DVec2, DVec2) {
    let edges: Vec<DVec2> = (0..poly.len()).map(|i| poly[(i + 1) % poly.len()] - poly[i]).filter(|e| e.length() >= 1e-9).collect();
    let sharp = (0..edges.len()).any(|i| {
        let (a, b) = (edges[i], edges[(i + 1) % edges.len()]);
        a.dot(b) < 0.0 && a.perp_dot(b).abs() < 0.04 * a.length() * b.length()
    });
    if sharp || edges.len() < 3 {
        return (DVec2::MIN, DVec2::MAX);
    }
    let (lo, hi) = box_of(poly);
    (lo - DVec2::splat(5.0), hi + DVec2::splat(5.0))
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
    /// What the footprint was made from: with the same again, it is the same.
    made_from: (String, Params, Shape, DAffine3),
    name: String,
    /// Convex footprint seen from above.
    hull: Vec<DVec2>,
    /// Highest point of the part (world z, mm): what is lower is drawn under it.
    top: f64,
    bottom: f64,
    /// Centre of the footprint's box along and across the beam: pivot of an outline's adjustments.
    pivot: DVec2,
    /// The part's optical port (mean of its ports): where a symbol's origin goes.
    origin: DVec2,
    /// Direction the symbol's +x takes on the page, radians.
    angle: f64,
    optical: bool,
    /// Light starts at the part or passes through it, whether or not the library knows its
    /// optical ports (an imported iris or fibre coupler has none).
    in_light: bool,
    /// A beam passes over it, and none through it: drawn under the beams.
    below_beams: bool,
    /// A post, holder, base or clamp ([`is_support`]).
    support: bool,
    /// For a base, post or mount: the optic in its stack, whose move and hide it follows.
    holds: Option<NodeId>,
    symbol: Option<&'static Symbol>,
    /// The user chose the symbol "None": the part is not in the diagram.
    none: bool,
    /// The user chose the symbol (or "None"), so the part does not follow its optic's "None".
    picked: bool,
    /// Port-to-port length (mm) a stretching symbol (the cavity) is drawn at.
    length: Option<f64>,
    /// Short label drawn next to the part.
    tag: String,
}

/// Everything the export needs from the document, computed once (the mesh hulls are the slow
/// part). [`SvgScene::render`] then draws it for any options, so the export panel can redraw
/// while the user drags.
pub struct SvgScene {
    name: String,
    /// The library the parts were drawn from, when the next drawing may reuse their footprints.
    catalog: Option<Arc<Catalog>>,
    outlines: Vec<Vec<DVec2>>,
    holes: Vec<DVec2>,
    hole_r: f64,
    parts: Vec<ScenePart>,
    /// Where each part is in `parts`.
    index: HashMap<NodeId, usize>,
    /// (start, end, wavelength nm, ends in free space)
    beams: Vec<(DVec2, DVec2, f64, bool)>,
    /// The laser of each beam, and the lasers whose beams are out of date.
    beam_lasers: Vec<NodeId>,
    stale: Vec<NodeId>,
    /// The parts each beam starts and ends on: a moved part takes its beam ends along.
    beam_parts: Vec<[Option<NodeId>; 2]>,
    beam_widths: Vec<BeamWidth>,
}

/// What the width of a calculated beam follows from.
struct BeamWidth {
    /// Gaussian q at the start (Re, Im) and λ·M² (mm).
    q: (f64, f64),
    lm2: f64,
    /// Real length, mm: longer than on the page for a beam that climbs.
    length: f64,
    /// The beam it goes on from.
    from: Option<usize>,
}

/// A drawn part, for hit-testing in the preview. Page coordinates, y down.
#[derive(Clone, Debug)]
pub struct PartHit {
    pub id: NodeId,
    pub outline: Vec<DVec2>,
    /// Box (min, max) of the tag, when one is drawn.
    pub label: Option<(DVec2, DVec2)>,
}

#[derive(Default)]
pub struct Rendered {
    pub svg: String,
    /// `[x, y, width, height]` of the page, mm.
    pub view_box: [f64; 4],
    /// The page the options alone give (no `page` override): what "fit" shows.
    pub fit: [f64; 4],
    /// Visible parts in drawing order (hit-test from the back).
    pub hits: Vec<PartHit>,
    /// Box (min, max) of each note, in `options.notes` order.
    pub notes: Vec<(DVec2, DVec2)>,
    /// Box of each note's text, when it shows one.
    pub note_labels: Vec<Option<(DVec2, DVec2)>>,
    /// The width ratio at which the widest calculated beam is easy to see; `None` without beams.
    pub auto_ratio: Option<f64>,
}

/// A point of a part's outline after its adjustment: mirrored across the part's own axis
/// (`axis`, radians) when flipped, then turned and scaled about `pivot`, then moved.
fn adjust(p: DVec2, pivot: DVec2, axis: f64, a: &PartExport) -> DVec2 {
    let mut d = p - pivot;
    if a.flip {
        let along = DVec2::from_angle(axis);
        d = 2.0 * d.dot(along) * along - d;
    }
    pivot + DVec2::from_angle(a.rotation.to_radians()).rotate(d * a.scale) + DVec2::new(a.dx, a.dy)
}

/// Tag text height, mm at unit scale `u`.
const TAG_FONT: f64 = 12.0;

fn tag_size(text: &str, font: f64) -> DVec2 {
    DVec2::new(0.58 * font * text.chars().count() as f64, font)
}

/// The author's own short name: the first word of the node name when it is a tag already
/// (`M1`, `L2`, `PBS`: up to five characters, with a digit or all capitals).
fn own_tag(name: &str) -> Option<String> {
    let word = name.split_whitespace().next()?;
    let short = word.chars().count() <= 5 && word.chars().any(|c| c.is_alphanumeric());
    let tag_like = word.chars().any(|c| c.is_ascii_digit()) || word.chars().all(|c| !c.is_lowercase());
    (short && tag_like).then(|| word.to_string())
}

/// The tag a part gets without a short name of its own, from its symbol and port kind:
/// `(text, numbered)`. Mirrors are always numbered, other parts only when several share a tag.
fn auto_tag(symbol: Option<&Symbol>, kind: &str, name: &str) -> (String, bool) {
    let id = symbol.map(|s| s.id.as_str()).unwrap_or("");
    let text = match (id, kind) {
        ("laser", _) => "Laser",
        ("cavity", _) => "Cavity",
        ("mirror" | "mirror-concave", _) => return ("M".into(), true),
        ("plate-dichroic", _) => "DM",
        ("plate-split" | "cube-bs", _) => "BS",
        ("cube-pbs", _) => "PBS",
        ("plate-wave", "qwp") => "λ/4",
        ("plate-wave", _) => "λ/2",
        ("plate-pol", _) => "LP",
        ("plate-filter", _) => "F",
        ("aperture", _) => "Iris",
        ("block", _) => "BD",
        ("prism", _) => "Prism",
        ("grating", _) => "G",
        ("box-aom", _) => "AOM",
        ("box-eom", _) => "EOM",
        ("box-crystal", _) => "Crystal",
        ("box-iso", _) => "ISO",
        ("box-cell", _) => "Cell",
        ("coupler", _) => "FC",
        ("detector-pd", _) => "PD",
        ("detector-spcm", _) => "SPCM",
        ("detector-cam", _) => "CCD",
        (s, _) if s.starts_with("lens-") => "L",
        _ => return (name.split_whitespace().next().unwrap_or("?").chars().take(8).collect(), false),
    };
    (text.into(), false)
}

/// Axis-aligned box (min, max) of a polygon.
fn box_of(pts: &[DVec2]) -> (DVec2, DVec2) {
    pts.iter().fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
}

fn overlap(a: (DVec2, DVec2), b: (DVec2, DVec2), pad: f64) -> bool {
    a.0.x < b.1.x + pad && b.0.x < a.1.x + pad && a.0.y < b.1.y + pad && b.0.y < a.1.y + pad
}

/// Automatic tag centres, one per `(beam axis, tag text, footprint)` item. Each tag goes on the
/// side of its part that is clear: first across the beam (page-up side first), then the other
/// compass directions, then further out, avoiding the parts, the beams and the tags already
/// placed. When nothing is clear the least crowded spot wins.
/// `more`: other boxes to keep clear of. A beam comes with its half width (0 for a line).
fn place_tags(items: &[(DVec2, &str, &[DVec2])], more: &[(DVec2, DVec2)], beams: &[(DVec2, DVec2, f64)], u: f64) -> Vec<DVec2> {
    const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const DIRS: [(f64, f64); 8] = [(0.0, -1.0), (H, -H), (1.0, 0.0), (H, H), (0.0, 1.0), (-H, H), (-1.0, 0.0), (-H, -H)];
    // Beside a wide beam a tag goes further out.
    let wide = beams.iter().map(|b| b.2).fold(0.0, f64::max) / (3.0 * u);
    let rings: Vec<f64> = [0.0, 1.2, 2.4, 3.6].into_iter().chain([0.5, 1.0, 1.5].map(|k| 3.6 + k * wide).into_iter().filter(|_| wide > 0.0)).collect();
    let font = TAG_FONT * u;
    let solids: Vec<_> = items.iter().map(|(.., poly)| box_of(poly)).chain(more.iter().copied()).collect();
    let mut placed: Vec<(DVec2, DVec2)> = Vec::new();
    let size = 100.0 * u;
    let near_solids = Near::of(size, solids.iter().copied());
    let near_beams = Near::of(size, beams.iter().map(|(a, b, half)| (a.min(*b) - DVec2::splat(*half), a.max(*b) + DVec2::splat(*half))));
    let mut near_placed = Near::new(size);
    let mut out = Vec::new();
    for (i, (axis, text, poly)) in items.iter().enumerate() {
        let c = poly.iter().sum::<DVec2>() / poly.len().max(1) as f64;
        let size = tag_size(text, font);
        let side = axis.perp();
        let pref = if side.y < -1e-9 || (side.y.abs() <= 1e-9 && side.x > 0.0) { side } else { -side };
        let mut dirs: Vec<DVec2> = DIRS.iter().map(|d| DVec2::new(d.0, d.1)).collect();
        dirs.sort_by(|a, b| b.dot(pref).total_cmp(&a.dot(pref)));
        let mut best: Option<(usize, DVec2)> = None;
        'search: for &ring in &rings {
            for dir in &dirs {
                let reach = poly.iter().map(|v| (*v - c).dot(*dir)).fold(0.0, f64::max);
                let half = dir.x.abs() * size.x / 2.0 + dir.y.abs() * size.y / 2.0;
                let at = c + *dir * (reach + half + 3.0 * u * (1.0 + ring));
                let tag = (at - size / 2.0, at + size / 2.0);
                // What is further than this from the tag cannot touch it, with any of the gaps below.
                let around = (tag.0 - DVec2::splat(2.0 * u), tag.1 + DVec2::splat(2.0 * u));
                let mut crowd = near_solids.near(around).into_iter().filter(|&j| j != i && overlap(tag, solids[j], 1.5 * u)).count();
                // Already no better than a place found before.
                if best.is_some_and(|(n, _)| crowd >= n) {
                    continue;
                }
                crowd += near_beams.near(around).into_iter().filter(|&j| {
                        let gap = DVec2::splat(1.6 * u + beams[j].2);
                        clip_line(beams[j].0, beams[j].1, tag.0 - gap, tag.1 + gap).is_some()
                    }).count()
                    + near_placed.near(around).into_iter().filter(|&j| overlap(tag, placed[j], u)).count();
                if crowd == 0 {
                    best = Some((0, at));
                    break 'search;
                }
                if best.is_none_or(|(n, _)| crowd < n) {
                    best = Some((crowd, at));
                }
            }
        }
        let at = best.map_or(c, |(_, at)| at);
        near_placed.insert(placed.len(), (at - size / 2.0, at + size / 2.0));
        placed.push((at - size / 2.0, at + size / 2.0));
        out.push(at);
    }
    out
}

/// Black-and-white print: every body fill of a symbol becomes white and
/// every coloured line (the coupler's fibre) takes the ink colour.
fn black_and_white(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(i) = rest.find("=\"#") {
        let (head, tail) = rest.split_at(i);
        if head.ends_with("stroke") {
            out.push_str(head);
            out.push_str("=\"currentColor");
        } else {
            out.push_str(&rest[..i + 3]);
            out.push_str(if head.ends_with("fill") { "ffffff" } else { tail.get(3..9).unwrap_or("") });
        }
        rest = tail.get(9..).unwrap_or("");
    }
    out + rest
}

/// The solid shape of a symbol: its bodies without a colour of their own.
fn silhouette(drawing: &str) -> String {
    let mut out = String::new();
    for tag in drawing.split('<').filter(|t| t.contains("class=\"body\"")) {
        out.push('<');
        let mut rest = tag.split('>').next().unwrap_or("");
        while let Some(i) = [" fill=\"", " fill-opacity=\""].iter().filter_map(|a| rest.find(a)).min() {
            out.push_str(&rest[..i]);
            rest = rest[i..].splitn(3, '"').nth(2).unwrap_or("");
        }
        out.push_str(rest);
        out.push('>');
    }
    out
}

/// The words of a symbol, as outlines.
const WORDS: &str = "<path class=\"solid label\"";

/// The drawing of a symbol that is mirrored across its axis and then turned by `turn` degrees, with
/// its words mirrored once more about their middle: they read as usual, and are not upside down.
fn readable(drawing: &str, turn: f64) -> String {
    let mirror = if turn.to_radians().cos() < -1e-6 { DVec2::new(-1.0, 1.0) } else { DVec2::new(1.0, -1.0) };
    let mut parts = drawing.split(WORDS);
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        // "M1 2 L3 4 Q5 6 7 8 Z": pairs of numbers.
        let d = part.split(" d=\"").nth(1).and_then(|d| d.split('"').next()).unwrap_or("");
        let numbers: Vec<f64> = d.split(|c: char| c.is_ascii_alphabetic() || c.is_whitespace()).filter_map(|n| n.parse().ok()).collect();
        let (lo, hi) = box_of(&numbers.chunks_exact(2).map(|p| DVec2::new(p[0], p[1])).collect::<Vec<_>>());
        let by = (lo + hi) / 2.0 * (DVec2::ONE - mirror);
        let _ = write!(out, "{WORDS} transform=\"translate({:.3} {:.3}) scale({} {})\"{part}", by.x, by.y, mirror.x, mirror.y);
    }
    out
}

/// Colours of one export theme.
struct Palette {
    bg: &'static str,
    ink: &'static str,
    platform_fill: &'static str,
    platform_stroke: &'static str,
    part_fill: &'static str,
    part_stroke: &'static str,
    hole: &'static str,
    /// Line colour of the symbols (their `currentColor`).
    symbol: &'static str,
    /// Outline behind the tags, so they stay readable over beams.
    halo: &'static str,
}

fn palette(theme: SvgTheme) -> Palette {
    match theme {
        SvgTheme::Light => Palette { bg: "#ffffff", ink: "#111111", platform_fill: "#f3f3f3", platform_stroke: "#333333", part_fill: "#d8dde6", part_stroke: "#555555", hole: "#bbbbbb", symbol: "#333333", halo: "#ffffff" },
        SvgTheme::Dark => Palette { bg: "#1e1f22", ink: "#e8e8e8", platform_fill: "#2a2c30", platform_stroke: "#8a8f98", part_fill: "#3a3f48", part_stroke: "#9aa0aa", hole: "#4a4d54", symbol: "#e6e6e6", halo: "#1e1f22" },
        SvgTheme::BlackWhite => Palette { bg: "#ffffff", ink: "#000000", platform_fill: "#ffffff", platform_stroke: "#000000", part_fill: "#ffffff", part_stroke: "#000000", hole: "#999999", symbol: "#000000", halo: "#ffffff" },
    }
}

/// Colour and dash pattern (in units of `u`) of a beam. Black and white has no colour, so the
/// wavelengths are told apart by dashes.
fn beam_look(nm: f64, rank: usize, theme: SvgTheme) -> (String, &'static [f64]) {
    const DASHES: [&[f64]; 4] = [&[], &[6.0, 3.0], &[1.5, 2.5], &[8.0, 3.0, 1.5, 3.0]];
    match theme {
        SvgTheme::Light => (wavelength_color(nm), &[]),
        SvgTheme::Dark => {
            let c = wavelength_color(nm);
            let lift = |i: usize| {
                let v = u8::from_str_radix(&c[i..i + 2], 16).unwrap_or(0) as f64;
                (v + (255.0 - v) * 0.35).round() as u8
            };
            (format!("#{:02x}{:02x}{:02x}", lift(1), lift(3), lift(5)), &[])
        }
        SvgTheme::BlackWhite => ("#000000".into(), DASHES[rank % DASHES.len()]),
    }
}

/// The text a note shows: a dimension without its own shows its length.
fn note_text(n: &DiagramNote) -> String {
    if n.kind == NoteKind::Dimension && n.text.is_empty() {
        return format!("{:.0} mm", DVec2::new(n.x, n.y).distance(DVec2::new(n.x2, n.y2)));
    }
    if n.is_symbol() && n.text.is_empty() && symbol_by_id(&n.symbol).is_none() {
        return if n.symbol.is_empty() { "?".into() } else { n.symbol.clone() };
    }
    n.text.clone()
}

/// The middle of a note's text: in a box, behind an arrow's start, beside a line.
fn note_label_at(n: &DiagramNote, tag_font: f64) -> DVec2 {
    let (a, b) = (DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2));
    let (d, mid) = ((b - a).normalize_or_zero(), (a + b) / 2.0);
    match (n.shape, n.kind) {
        (NoteShape::Symbol, _) => {
            let (lo, hi) = box_of(&symbol_corners(n));
            if !labelled_inside(n) { DVec2::new((lo.x + hi.x) / 2.0, hi.y + tag_font * 0.9) } else { (lo + hi) / 2.0 }
        }
        (NoteShape::Rect | NoteShape::Ellipse, _) => mid,
        (NoteShape::None, NoteKind::Text) => a,
        (NoteShape::None, NoteKind::Arrow) => {
            // Far enough that a long text does not cover the start of the arrow.
            let half = tag_size(&n.text, tag_font * n.size) / 2.0;
            a - d * (d.x.abs() * half.x + d.y.abs() * half.y + tag_font * 0.4)
        }
        // Above the line, whichever way it was drawn.
        _ => {
            let half = if n.is_beam() { n.d1.max(n.d2).max(n.focus.map_or(0.0, |_| n.focus_d)) / 2.0 } else { 0.0 };
            mid + if d.x < 0.0 { d.perp() } else { -d.perp() } * (tag_font * 0.8 * n.size + half)
        }
    }
}

/// The text of a symbol goes under it, but into an empty box or circle: it says what the box is.
/// So does the one of a symbol that does not exist.
fn labelled_inside(n: &DiagramNote) -> bool {
    n.is_symbol() && (matches!(n.symbol.as_str(), "blank-box" | "circle-node") || symbol_by_id(&n.symbol).is_none())
}

/// Text height of a note. The size of a symbol is its scale, not its text's.
fn note_font(n: &DiagramNote, tag_font: f64) -> f64 {
    if !n.is_symbol() {
        return tag_font * n.size;
    }
    if !labelled_inside(n) {
        return tag_font;
    }
    // Small enough for the box where the text is, which stays level however the box is turned.
    let corners = symbol_corners(n);
    let mid = (corners[0] + corners[2]) / 2.0;
    let inner = |dir: DVec2| clip_convex(mid - dir * 1e4, mid + dir * 1e4, &corners).map_or(0.0, |(a, b)| (b - a) * 2e4);
    let letters = tag_size(&note_text(n), 1.0).x.max(1e-9);
    tag_font.min(0.88 * inner(DVec2::X) / letters).min(0.7 * inner(DVec2::Y)).max(tag_font * 0.35)
}

/// The corners of a free symbol's box on the page.
fn symbol_corners(n: &DiagramNote) -> [DVec2; 4] {
    let [x0, y0, x1, y1] = symbol_by_id(&n.symbol).map_or([-20.0, -12.0, 20.0, 12.0], |s| s.bbox);
    let (turn, mirror) = (DVec2::from_angle(n.rotation.to_radians()), if n.flip { -1.0 } else { 1.0 });
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| DVec2::new(n.x, n.y) + turn.rotate(DVec2::new(x, y * mirror) * n.size))
}

/// A beam drawn by hand as a strip, joined to nothing.
fn hand_strip(n: &DiagramNote) -> Strip {
    let wide = |d: f64| if d.is_finite() { d.clamp(0.0, 1e4) / 2.0 } else { 0.0 };
    let focus = n.focus.filter(|f| f.is_finite()).map(|f| (f, wide(n.focus_d)));
    Strip { a: DVec2::new(n.x, n.y), b: DVec2::new(n.x2, n.y2), half: by_hand(wide(n.d1), wide(n.d2), focus), from: None }
}

/// One closed line around both sides of a strip.
fn around([left, right]: &[Vec<DVec2>; 2]) -> Vec<DVec2> {
    left.iter().chain(right.iter().rev()).copied().collect()
}

/// The area a free symbol or a beam drawn by hand covers; `None` for other notes.
pub fn note_area(n: &DiagramNote) -> Option<Vec<DVec2>> {
    match n.shape {
        NoteShape::Symbol => Some(symbol_corners(n).to_vec()),
        NoteShape::Beam => Some(around(&sides(&[hand_strip(n)])[0])),
        _ => None,
    }
}

/// The points a selected note is changed by: where, and whether each moves `x2` (not `x`) and
/// `y2` (not `y`).
pub fn note_handles(n: &DiagramNote) -> Vec<(DVec2, bool, bool)> {
    let ends: &[(bool, bool)] = match n {
        _ if n.is_text() || n.is_symbol() => &[],
        _ if n.is_box() => &[(false, false), (true, false), (true, true), (false, true)],
        _ => &[(false, false), (true, true)],
    };
    ends.iter().map(|&(x2, y2)| (DVec2::new(if x2 { n.x2 } else { n.x }, if y2 { n.y2 } else { n.y }), x2, y2)).collect()
}

/// "#rrggbb", and nothing else: the colour comes from the project file and goes into the drawing.
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// One note or shape as SVG.
fn draw_note(n: &DiagramNote, tag_font: f64, u: f64, pal: &Palette, theme: SvgTheme) -> String {
    let (a, b) = (DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2));
    let color = if theme != SvgTheme::BlackWhite && is_hex_color(&n.color) { n.color.as_str() } else { pal.ink };
    let d = (b - a).normalize_or_zero();
    let thick = 0.8 * u * n.width;
    let line = |p: DVec2, q: DVec2| format!("<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/>", p.x, p.y, q.x, q.y);
    // The ticks and the head stay whole lines when the rest is dashed.
    let dash = if n.dash { format!(" stroke-dasharray=\"{:.1} {:.1}\"", 4.0 * u * n.width.sqrt(), 3.0 * u * n.width.sqrt()) } else { String::new() };
    let fill = match n.fill {
        NoteFill::None => "fill=\"none\"".to_string(),
        NoteFill::Light => format!("fill=\"{color}\" fill-opacity=\"0.15\""),
        NoteFill::Solid => format!("fill=\"{color}\""),
    };
    let (lo, size) = (a.min(b), (a - b).abs());
    let drawing = match (n.shape, n.kind) {
        (NoteShape::Rect, _) => format!("<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" {fill}{dash}/>", lo.x, lo.y, size.x, size.y),
        (NoteShape::Ellipse, _) => format!("<ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" {fill}{dash}/>", lo.x + size.x / 2.0, lo.y + size.y / 2.0, size.x / 2.0, size.y / 2.0),
        (NoteShape::Line, _) => format!("<g{dash}>{}</g>", line(a, b)),
        // A symbol and a beam are drawn with those of the 3D parts: here is only their text.
        (NoteShape::None, NoteKind::Text) | (NoteShape::Symbol | NoteShape::Beam, _) => String::new(),
        (NoteShape::None, NoteKind::Arrow) => {
            let grow = n.width.max(1.0).sqrt();
            let (back, wing) = (b - d * 4.0 * u * grow, d.perp() * 2.0 * u * grow);
            let (p, q) = (back + wing, back - wing);
            format!("<g{dash}>{}</g><path d=\"M {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} Z\" fill=\"{color}\" stroke=\"none\"/>", line(a, back), b.x, b.y, p.x, p.y, q.x, q.y)
        }
        (NoteShape::None, NoteKind::Dimension) => {
            let tick = d.perp() * 3.0 * u;
            format!("<g{dash}>{}</g>{}{}", line(a, b), line(a - tick, a + tick), line(b - tick, b + tick))
        }
    };
    let text = note_text(n);
    let label = if text.is_empty() {
        String::new()
    } else {
        let (at, font) = (note_label_at(n, tag_font), note_font(n, tag_font));
        // On a solid box the text needs the other end of the grey scale.
        let on_fill = n.is_box() && n.fill == NoteFill::Solid;
        let ink = if on_fill { contrast(color) } else { color };
        format!("<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{font:.1}\" fill=\"{ink}\" stroke=\"none\">{}</text>", at.x, at.y + font * 0.35, escape(&text))
    };
    if drawing.is_empty() && label.is_empty() {
        return String::new();
    }
    format!("<g stroke=\"{color}\" stroke-width=\"{thick:.2}\">{drawing}{label}</g>")
}

/// Black or white, whichever reads better on `color` ("#rrggbb").
fn contrast(color: &str) -> &'static str {
    let part = |i: usize| u8::from_str_radix(&color[i..i + 2], 16).unwrap_or(0) as f64;
    if 0.299 * part(1) + 0.587 * part(3) + 0.114 * part(5) > 150.0 { "#111111" } else { "#ffffff" }
}

impl SvgScene {
    pub fn new(doc: &Document, catalog: &Catalog, trace: &Trace) -> Self {
        Self::build(doc, catalog, trace, None)
    }

    /// The same as [`SvgScene::new`], sooner: takes the footprints of the parts that are as they
    /// were (part, parameters and place) from the drawing `before` this one.
    pub fn after(before: Option<&SvgScene>, doc: &Document, catalog: &Arc<Catalog>, trace: &Trace) -> Self {
        let before = before.filter(|b| b.catalog.as_ref().is_some_and(|c| Arc::ptr_eq(c, catalog)));
        Self { catalog: Some(catalog.clone()), ..Self::build(doc, catalog, trace, before) }
    }

    fn build(doc: &Document, catalog: &Catalog, trace: &Trace, before: Option<&SvgScene>) -> Self {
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
        let sources: HashSet<NodeId> = trace.segments.iter().map(|s| s.source).collect();
        let near_beams = Near::of(200.0, trace.segments.iter().map(|s| (flip(s.start.truncate()), flip(s.end.truncate()))).map(|(a, b)| (a.min(b), a.max(b))));
        // The heights at which beams cross a footprint.
        let beam_heights = |shape: &[DVec2]| -> Vec<f64> {
            let (lo, hi) = box_of(shape);
            let near = near_beams.near((lo - DVec2::ONE, hi + DVec2::ONE)).into_iter().map(|i| &trace.segments[i]);
            near.filter_map(|s| {
                let (t0, t1) = clip_convex(flip(s.start.truncate()), flip(s.end.truncate()), shape)?;
                Some(s.start.z + (s.end.z - s.start.z) * (t0 + t1) / 2.0)
            })
            .collect()
        };
        let mut kinds: Vec<String> = Vec::new();
        for node in &doc.nodes {
            let def = catalog.get(&node.part);
            let Some(pose) = lab_optics::world_pose(doc, node.id) else { continue };
            let world = |p: DVec3| flip(pose.transform_point3(p).truncate());
            let old = before.and_then(|b| b.part(node.id)).filter(|p| {
                let (part, params, shape, at) = &p.made_from;
                *at == pose && *part == node.part && *params == node.params && *shape == node.shape
            });
            let (shape, top, bottom) = match old {
                Some(p) => (p.hull.clone(), p.top, p.bottom),
                None => {
                    let local = local_points(def, node);
                    let top = local.iter().map(|p| pose.transform_point3(*p).z).fold(f64::MIN, f64::max);
                    let bottom = local.iter().map(|p| pose.transform_point3(*p).z).fold(f64::MAX, f64::min);
                    (hull(local.into_iter().map(world).collect()), top, bottom)
                }
            };
            if shape.len() < 3 {
                continue;
            }
            let ports = def.map(|d| d.optical_ports.as_slice()).unwrap_or(&[]);
            // A compound part is one object, not the first port's kind: a cavity is a part in a
            // cavity category, or one whose mirror ports are spread apart along the table. A
            // periscope (two mirrors one above the other) or a mount is not.
            let port_at = |p: &lab_core::part::OpticalPort| pose.transform_point3(p.frame.origin);
            let spread = ports.first().map_or(0.0, |f| ports.iter().map(|p| port_at(p).truncate().distance(port_at(f).truncate())).fold(0.0, f64::max));
            let category = def.map_or("", |d| d.category.as_str());
            let compound = ports.len() > 1
                && (category.contains("cavit")
                    || (ports.iter().all(|p| p.kind == "mirror") && spread > MIN_CAVITY_SPREAD && !category.contains("periscope") && !category.starts_with("mounts")));
            let kind = if compound { Some("cavity") } else { ports.first().map(|p| p.kind.as_str()) };
            let auto = def.filter(|_| matches!(node.shape, Shape::Part)).and_then(|d| {
                let generator = match &d.geometry {
                    Geometry::Parametric { generator, .. } => Some(generator.as_str()),
                    Geometry::Mesh { .. } => None,
                };
                // A lens gets its shape from the focal length too; a mirror only from its name.
                let focal = node
                    .params
                    .get("focal_length_mm")
                    .and_then(|v| v.as_f64())
                    .or_else(|| d.meta.get("focal_length_mm").and_then(|f| f.trim().parse::<f64>().ok()))
                    .filter(|_| kind == Some("lens"));
                let lens = Some(lens_shape(&d.name, d.meta.get("lens_shape").map(String::as_str), focal));
                symbol_for(&node.part, kind, generator, lens)
            });
            // The symbol the user picked wins over the automatic one (an unknown id is ignored).
            let symbol = node.symbol_2d.as_deref().and_then(symbol_by_id).or(auto);
            // Footprint box along and across the part's +Y, the pivot of an outline's adjustments.
            let axis = flip(pose.transform_vector3(DVec3::Y).truncate()).try_normalize().unwrap_or(DVec2::X);
            let side = axis.perp();
            let (mut u, mut v) = ((f64::MAX, f64::MIN), (f64::MAX, f64::MIN));
            for p in &shape {
                let (pu, pv) = (p.dot(axis), p.dot(side));
                u = (u.0.min(pu), u.1.max(pu));
                v = (v.0.min(pv), v.1.max(pv));
            }
            let pivot = axis * ((u.0 + u.1) / 2.0) + side * ((v.0 + v.1) / 2.0);
            // A symbol sits at the part's optical port and looks along the port's normal.
            // A splitter cube's normal is that of its splitting face, the diagonal of the symbol,
            // 45 degrees from the symbol's +x: the faces stay square to the beam. Reflective symbols
            // and a fibre output look the other way: into the mirror, back to the fibre.
            let mut length = None;
            let (origin, angle) = match (symbol, ports.first()) {
                (Some(sym), Some(port)) if sym.length.is_some() && ports.len() > 1 => {
                    // A stretching symbol starts at the first port and ends at the farthest one,
                    // measured on the table (x and y), and looks from the first towards it.
                    let first = port_at(port).truncate();
                    let (far, reach) = ports[1..].iter().map(|p| port_at(p).truncate()).map(|p| (p, p.distance(first))).fold((first, 0.0), |a, b| if b.1 > a.1 { b } else { a });
                    length = Some(reach).filter(|l| *l > 1.0).map(|l| (l * 10.0).round() / 10.0);
                    let dir = flip(far - first).try_normalize().or_else(|| flip(pose.transform_vector3(port.frame.z).truncate()).try_normalize()).unwrap_or(axis);
                    (flip(first), dir.y.atan2(dir.x))
                }
                (Some(sym), Some(port)) => {
                    let mean = ports.iter().map(|p| pose.transform_point3(p.frame.origin)).sum::<DVec3>() / ports.len() as f64;
                    let normal = flip(pose.transform_vector3(port.frame.z).truncate()).try_normalize();
                    let dir = match normal {
                        Some(n) if sym.id.starts_with("cube-") => DVec2::from_angle(-std::f64::consts::FRAC_PI_4).rotate(n),
                        n => n.unwrap_or(axis),
                    };
                    let back = sym.reversed || (sym.id == "coupler" && port.name == "output");
                    let dir = if back { -dir } else { dir };
                    (flip(mean.truncate()), dir.y.atan2(dir.x))
                }
                _ => (pivot, axis.y.atan2(axis.x)),
            };
            kinds.push(kind.unwrap_or("").to_string());
            let heights = beam_heights(&shape);
            let lit = sources.contains(&node.id) || heights.iter().any(|z| (bottom..=top).contains(z));
            parts.push(ScenePart {
                id: node.id,
                made_from: (node.part.clone(), node.params.clone(), node.shape.clone(), pose),
                name: node.name.clone(),
                pivot,
                origin,
                angle,
                optical: !ports.is_empty(),
                // Mounting hardware is not part of the light path, even where a beam crosses it.
                in_light: !category.starts_with("posts") && !category.starts_with("mounts") && lit,
                below_beams: !lit && heights.iter().any(|z| *z > top),
                support: is_support(category),
                holds: None,
                symbol,
                none: node.symbol_2d.as_deref() == Some(NONE_ID),
                picked: node.symbol_2d.is_some(),
                length,
                tag: String::new(),
                hull: shape,
                top,
                bottom,
            });
        }
        let index: HashMap<NodeId, usize> = parts.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        // What an optic stands in or on is its mount, not one more optic in the beam.
        let optics: Vec<NodeId> = parts.iter().filter(|p| p.optical).map(|p| p.id).collect();
        for optic in optics {
            let mut at = doc.node(optic);
            // At most one step per node, so a broken file with a loop ends too.
            for _ in 0..doc.nodes.len() {
                let Some(lab_core::model::Parent::Node(holder)) = at.map(|n| n.parent) else { break };
                if let Some(&i) = index.get(&holder) {
                    parts[i].in_light = false;
                }
                at = doc.node(holder);
            }
        }
        // Tags: a short name the author gave wins; the rest are numbered when they repeat.
        let mut taken: HashSet<String> = parts.iter().filter(|p| p.optical).filter_map(|p| own_tag(&p.name)).collect();
        let autos: Vec<Option<(String, bool)>> =
            parts.iter().zip(&kinds).map(|(p, k)| (p.optical && own_tag(&p.name).is_none()).then(|| auto_tag(p.symbol, k, &p.name))).collect();
        let mut shared: HashMap<&str, usize> = HashMap::new();
        for (base, _) in autos.iter().flatten() {
            *shared.entry(base).or_default() += 1;
        }
        // The numbers below this are taken for a tag, and stay so.
        let mut from: HashMap<&str, usize> = HashMap::new();
        for (i, p) in parts.iter_mut().enumerate() {
            p.tag = match &autos[i] {
                None => own_tag(&p.name).unwrap_or_default(),
                Some((base, numbered)) => {
                    let repeats = shared[base.as_str()] > 1;
                    if (*numbered || repeats) && !base.starts_with('λ') {
                        let from = from.entry(base).or_insert(1);
                        let n = (*from..).find(|n| !taken.contains(&format!("{base}{n}"))).unwrap_or(1);
                        *from = n;
                        taken.insert(format!("{base}{n}"));
                        format!("{base}{n}")
                    } else {
                        base.clone()
                    }
                }
            };
        }
        let beams = trace
            .segments
            .iter()
            .map(|s| {
                let open = s.hit.is_none() && s.blocked.is_none();
                (flip(s.start.truncate()), flip(s.end.truncate()), s.wavelength_nm, open)
            })
            .collect();
        // A beam starts where the one before it hit a part (else at its source) and ends on what it hits.
        let beam_parts = trace
            .segments
            .iter()
            .map(|s| {
                let from = trace.segments.iter().find(|o| o.hit.is_some() && o.end.distance(s.start) < 1e-6).and_then(|o| o.hit.as_ref().map(|h| h.0));
                [from.or(Some(s.source)), s.hit.as_ref().map(|h| h.0).or(s.blocked)]
            })
            .collect();
        // Unlike `beam_parts`, the parent is of the same laser: a beam goes on exactly where it ended.
        let mut ended: HashMap<(NodeId, [u64; 3]), usize> = HashMap::new();
        let place = |p: DVec3| p.to_array().map(f64::to_bits);
        let mut beam_widths = Vec::with_capacity(trace.segments.len());
        for (i, s) in trace.segments.iter().enumerate() {
            beam_widths.push(BeamWidth { q: s.q_start, lm2: s.lm2, length: s.start.distance(s.end), from: ended.get(&(s.source, place(s.start))).copied() });
            if s.hit.is_some() {
                ended.insert((s.source, place(s.end)), i);
            }
        }
        // A stack (base, post, mount, optic) follows its optic: linked by node parents, else by a
        // group, else by name ("M1 · mount" holds "M1").
        let mut groups = HashMap::new();
        for g in &doc.groups {
            for m in &g.members {
                groups.entry(*m).or_insert(g.id);
            }
        }
        // The first optic of each stack, group and name.
        let (mut of_stack, mut of_group, mut of_name) = (HashMap::new(), HashMap::new(), HashMap::new());
        for p in parts.iter().filter(|p| p.optical) {
            of_stack.entry(doc.chain_root(p.id)).or_insert(p.id);
            if let Some(g) = groups.get(&p.id) {
                of_group.entry(*g).or_insert(p.id);
            }
            of_name.entry(p.name.clone()).or_insert(p.id);
        }
        for p in parts.iter_mut().filter(|p| !p.optical) {
            let owner = p.name.split_once(" · ").map(|(o, _)| o);
            p.holds = of_stack
                .get(&doc.chain_root(p.id))
                .or_else(|| of_group.get(groups.get(&p.id)?))
                .or_else(|| of_name.get(owner?))
                .copied();
        }
        Self { name: doc.name.clone(), catalog: None, outlines, holes, hole_r, parts, index, beams, beam_lasers: trace.segments.iter().map(|s| s.source).collect(), stale: Vec::new(), beam_parts, beam_widths }
    }

    /// Marks the beams of these lasers as out of date: [`SvgOptions::dim_stale`] draws them faint.
    pub fn stale(mut self, lasers: &[NodeId]) -> Self {
        self.stale = lasers.to_vec();
        self
    }

    fn part(&self, id: NodeId) -> Option<&ScenePart> {
        self.index.get(&id).map(|&i| &self.parts[i])
    }

    /// The part a click on `id` moves: the optic a holder carries, else the part itself.
    pub fn optic_for(&self, id: NodeId) -> NodeId {
        self.part(id).and_then(|p| p.holds).unwrap_or(id)
    }

    /// The parts the panel lists: those on the optical path.
    pub fn optical_parts(&self) -> impl Iterator<Item = (NodeId, &str, bool)> {
        self.parts.iter().filter(|p| p.optical).map(|p| (p.id, p.name.as_str(), p.symbol.is_some()))
    }

    pub fn part_name(&self, id: NodeId) -> Option<&str> {
        self.part(id).map(|p| p.name.as_str())
    }

    /// The part has the symbol "None": it is not drawn.
    pub fn is_none(&self, id: NodeId) -> bool {
        self.part(id).is_some_and(|p| p.none)
    }

    /// Some beam starts or ends on the part.
    pub fn beam_touches(&self, id: NodeId) -> bool {
        self.beam_parts.iter().any(|ends| ends.contains(&Some(id)))
    }

    pub fn part_count(&self) -> usize {
        self.parts.len()
    }

    pub fn has_part(&self, id: NodeId) -> bool {
        self.index.contains_key(&id)
    }

    /// The tag a part gets (`M1`, `PBS`, ...), empty for parts that are not on the optical path.
    pub fn part_tag(&self, id: NodeId) -> Option<&str> {
        self.part(id).map(|p| p.tag.as_str())
    }

    /// The point a part turns about in the drawing, and the direction (radians) of the axis it is
    /// mirrored across, both without its adjustment.
    pub fn part_pivot(&self, id: NodeId, symbols: bool) -> Option<(DVec2, f64)> {
        self.part(id).map(|p| (if symbols && p.symbol.is_some() { p.origin } else { p.pivot }, p.angle))
    }

    /// Where the part's symbol is anchored, ignoring its adjustment: its optical port (page mm).
    pub fn part_origin(&self, id: NodeId) -> Option<DVec2> {
        self.part(id).map(|p| p.origin)
    }

    pub fn render(&self, options: &SvgOptions) -> Rendered {
        let pal = palette(options.theme);
        let neutral = |id| PartExport::new(id);
        // The first adjustment of a part counts.
        let mut adjusted: HashMap<NodeId, &PartExport> = HashMap::new();
        for a in &options.parts {
            adjusted.entry(a.id).or_insert(a);
        }
        let own = |id: NodeId| adjusted.get(&id).map(|a| PartExport::clone(a));
        // A holder without its own adjustment moves and hides with its optic (no turn: it has no symbol).
        let adj_of = |p: &ScenePart| {
            own(p.id).unwrap_or_else(|| {
                let mut a = neutral(p.id);
                if let Some(o) = p.holds.and_then(own) {
                    (a.dx, a.dy, a.hidden) = (o.dx, o.dy, o.hidden);
                }
                a
            })
        };
        // The polygon each visible part covers on the page, after its adjustment. A symbol keeps
        // its real size (times the part's own scale) around its port.
        let mut shown: Vec<(&ScenePart, PartExport, Vec<DVec2>)> = Vec::new();
        for p in &self.parts {
            let a = adj_of(p);
            // Like a hidden part: what an optic stands on goes with it, the beams stay.
            if a.hidden || p.none || (!p.picked && p.holds.is_some_and(|o| self.is_none(o))) {
                continue;
            }
            let poly: Vec<DVec2> = match p.symbol.filter(|_| options.symbols) {
                Some(sym) => {
                    let turn = DVec2::from_angle(p.angle + a.rotation.to_radians());
                    let [x0, y0, x1, y1] = sym.bbox_for(p.length);
                    let mirror = if a.flip { -1.0 } else { 1.0 };
                    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                        .iter()
                        .map(|(x, y)| p.origin + DVec2::new(a.dx, a.dy) + turn.rotate(DVec2::new(*x, *y * mirror) * a.scale))
                        .collect()
                }
                None => p.hull.iter().map(|q| adjust(*q, p.pivot, p.angle, &a)).collect(),
            };
            shown.push((p, a, poly));
        }
        // Top view: what is lower is drawn first, so a higher part covers it.
        shown.sort_by(|x, y| x.0.top.total_cmp(&y.0.top));
        // Only the top item of a stack is outlined: a part under a higher one (its centre, or all
        // of it, is below that part) is the post, mount or plate it stands on, so it is not drawn.
        let boxes = Near::of(100.0, shown.iter().map(|(.., poly)| limits(poly)));
        let ports: Vec<DVec2> = shown.iter().filter(|(q, ..)| q.symbol.is_some()).map(|(q, qa, _)| q.origin + DVec2::new(qa.dx, qa.dy)).collect();
        let near_ports = Near::of(100.0, ports.iter().map(|p| (*p, *p)));
        let covered: Vec<bool> = (0..shown.len())
            .map(|i| {
                shown[i].0.symbol.filter(|_| options.symbols).is_none() && {
                    let mid = centroid(&shown[i].2);
                    // A polygon with the centre or the corners of this one in it reaches into its box.
                    let (lo, hi) = box_of(&shown[i].2);
                    let over = boxes.near((lo.min(mid), hi.max(mid)));
                    over.into_iter().filter(|&j| j > i).map(|j| &shown[j].2).any(|over| point_in_convex(mid, over) || inside_convex(&shown[i].2, over))
                        // In symbols mode a part around a symbol's port is that optic's mount,
                        // post or holder: the symbol alone stands for the stack.
                        || (options.symbols
                            && near_ports.near(limits(&shown[i].2)).into_iter().any(|j| point_in_convex(ports[j], &shown[i].2)))
                }
            })
            .collect();
        // A symbol diagram shows the light path: a clamp, base or other hardware beside or below
        // the beam is left out, unless it has a symbol. The real outline shows the top of each
        // stack: a post, base or clamp that sticks out from under a higher part is left out.
        let left_out = |i: usize| {
            let (p, _, poly) = &shown[i];
            if options.symbols {
                p.symbol.is_none() && !p.optical && !p.in_light
            } else {
                p.support && !p.optical && !p.in_light && boxes.near(box_of(poly)).into_iter().any(|j| j > i && convex_overlap(poly, &shown[j].2))
            }
        };
        let drawn_parts: Vec<bool> = (0..shown.len()).map(|i| (options.symbols && shown[i].0.symbol.is_some()) || !(covered[i] || left_out(i))).collect();

        // Bounds of what the page is fitted to: the optics (parts on the optical path and the
        // beams) when cropping, else also the platforms and every part. An open beam end (up to
        // thousands of mm) must not set the page size, so it is clipped to this box plus a margin.
        let crop = options.crop && shown.iter().any(|(p, ..)| p.optical);
        let bounds = |pts: &mut dyn Iterator<Item = DVec2>| pts.fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
        // A page of its own: no optics of the 3D layout, only what was drawn here (or nothing yet).
        // The table is not part of that drawing.
        let own_page = options.crop && !crop && self.beams.is_empty() && (!options.notes.is_empty() || (self.outlines.is_empty() && shown.is_empty()));
        let outlines: &[Vec<DVec2>] = if own_page { &[] } else { &self.outlines };
        let outline_pts = outlines.iter().flatten().copied().filter(|_| !crop);
        let drawn = outline_pts.chain(shown.iter().filter(|(p, ..)| p.optical || !crop).flat_map(|(_, _, poly)| poly.iter().copied()));
        // Beams follow the parts they start and end on.
        let shift = |id: Option<NodeId>| id.and_then(|id| adjusted.get(&id)).map_or(DVec2::ZERO, |a| DVec2::new(a.dx, a.dy));
        let moved: Vec<(DVec2, DVec2, f64, bool)> = self.beams.iter().zip(&self.beam_parts).map(|(&(a, b, nm, open), [from, to])| (a + shift(*from), b + shift(*to), nm, open)).collect();
        let faint = |laser: &NodeId| options.dim_stale && self.stale.contains(laser);
        let beam_pts = moved.iter().flat_map(|b| if b.3 { vec![b.0] } else { vec![b.0, b.1] });
        let (mut min, mut max) = bounds(&mut drawn.clone().chain(beam_pts));
        if min.x > max.x {
            (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
        }
        if drawn.clone().next().is_none() {
            // Nothing but beams: they are the drawing.
            (min, max) = bounds(&mut moved.iter().flat_map(|b| [b.0, b.1]));
            if min.x > max.x {
                (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
            }
        }
        if own_page {
            // Text without its size, which depends on the size of the drawing.
            let area = |n: &DiagramNote| note_area(n).unwrap_or_else(|| if n.is_text() { vec![DVec2::new(n.x, n.y)] } else { vec![DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2)] });
            (min, max) = bounds(&mut drawn.clone().chain(options.notes.iter().flat_map(area)));
            // On screen there is always room to draw, and the page does not jump with every new object.
            if options.aspect.is_some() || min.x > max.x {
                (min, max) = (min.min(-OWN_PAGE / 2.0), max.max(OWN_PAGE / 2.0));
            }
        }
        let extent = (max - min).max_element().max(if own_page { OWN_PAGE.x } else { 1.0 });
        let margin = extent * options.margin_pct.clamp(0.0, 40.0) / 100.0;
        let (clip_lo, clip_hi) = (min - DVec2::splat(margin), max + DVec2::splat(margin));
        // (start, end, wavelength nm, faint), and the number of each beam in `self.beams`.
        let (beam, beam_of): (Vec<(DVec2, DVec2, f64, bool)>, Vec<usize>) = moved
            .iter()
            .zip(&self.beam_lasers)
            .enumerate()
            .filter_map(|(i, (&(a, b, nm, open), laser))| {
                let (a, b) = if open { clip_line(a, b, clip_lo, clip_hi)? } else { (a, b) };
                Some(((a, b, nm, faint(laser)), i))
            })
            .unzip();
        // `u` is 1 up to a 1.2 m layout and grows with it: tags, lines and arrows keep a fixed
        // real size (mm) on small layouts and stay legible on big ones.
        let u = (extent / 1200.0).max(1.0);
        let tag_font = TAG_FONT * u;
        let (font, stroke) = (extent / 70.0, extent / 900.0);

        // Beams as wide as they are. What is left of a beam after the clipping, as real mm from its start.
        let span = |k: usize| {
            let (i, whole) = (beam_of[k], moved[beam_of[k]]);
            let (page, real) = (whole.0.distance(whole.1).max(1e-9), self.beam_widths[i].length);
            (whole.0.distance(beam[k].0) / page * real, whole.0.distance(beam[k].1) / page * real)
        };
        let widest = (0..beam.len())
            .flat_map(|k| {
                let (w, (z0, z1)) = (&self.beam_widths[beam_of[k]], span(k));
                [z0, z1].map(|z| 2.0 * radius(w.q, w.lm2, z))
            })
            .filter(|w| w.is_finite())
            .fold(0.0, f64::max);
        let auto_ratio = (widest > 0.0).then(|| nice_length(extent * 0.03 / widest).clamp(1.0, 200.0));
        let ratio = if options.beam_ratio.is_finite() { options.beam_ratio.clamp(1.0, 200.0) } else { 10.0 };
        // Never thinner than a beam drawn as a line.
        let least = |half: Vec<(f64, f64)>| half.into_iter().map(|(t, h)| (t, h.max(0.8 * u))).collect::<Vec<_>>();
        let strips: Vec<Strip> = if options.beam_style == BeamStyle::Width {
            let place: HashMap<usize, usize> = beam_of.iter().enumerate().map(|(k, i)| (*i, k)).collect();
            (0..beam.len())
                .map(|k| {
                    let (w, (z0, z1)) = (&self.beam_widths[beam_of[k]], span(k));
                    let half = gaussian(w.q, w.lm2, z0, z1).into_iter().map(|(t, r)| (t, r * ratio)).collect();
                    Strip { a: beam[k].0, b: beam[k].1, half: least(half), from: w.from.and_then(|i| place.get(&i).copied()) }
                })
                .collect()
        } else {
            Vec::new()
        };
        let strip_sides = sides(&strips);
        // Beams drawn by hand: one that starts where another ends goes on from it.
        let by_hand: Vec<usize> = (0..options.notes.len()).filter(|&i| options.notes[i].is_beam()).collect();
        let mut hand: Vec<Strip> = by_hand.iter().map(|&i| hand_strip(&options.notes[i])).map(|s| Strip { half: least(s.half), ..s }).collect();
        for i in 0..hand.len() {
            hand[i].from = (0..hand.len()).find(|&j| j != i && hand[j].b.distance(hand[i].a) < 1e-3);
        }
        let hand_sides = sides(&hand);

        // Tags: the part's own label text or its automatic tag, placed automatically or on the
        // side the user chose, then moved by the part's manual offset.
        let text_of = |p: &ScenePart, a: &PartExport| if a.label.is_empty() { p.tag.clone() } else { a.label.clone() };
        let tagged: Vec<(&ScenePart, &PartExport, &[DVec2], String)> = if options.labels {
            shown.iter().filter(|(p, a, _)| p.optical && a.label_pos != LabelPos::Hidden).map(|(p, a, poly)| (*p, a, poly.as_slice(), text_of(p, a))).filter(|t| !t.3.is_empty()).collect()
        } else {
            Vec::new()
        };
        let items: Vec<(DVec2, &str, &[DVec2])> = tagged.iter().map(|(p, _, poly, text)| (DVec2::from_angle(p.angle), text.as_str(), *poly)).collect();
        let pieces = |s: &Strip| s.half.windows(2).map(|p| (s.a.lerp(s.b, p[0].0), s.a.lerp(s.b, p[1].0), p[0].1.max(p[1].1))).collect::<Vec<_>>();
        let lines = beam.iter().filter(|_| strips.is_empty()).map(|b| (b.0, b.1, 0.0));
        let segments: Vec<(DVec2, DVec2, f64)> = lines.chain(strips.iter().chain(&hand).flat_map(pieces)).collect();
        let free_symbols: Vec<(DVec2, DVec2)> = options.notes.iter().filter(|n| n.is_symbol()).map(|n| box_of(&symbol_corners(n))).collect();
        let tags: Vec<(NodeId, &str, DVec2)> = tagged
            .iter()
            .zip(place_tags(&items, &free_symbols, &segments, u))
            .map(|((p, a, poly, text), auto)| {
                let (lo, hi) = box_of(poly);
                let (mid, half) = ((lo + hi) / 2.0, tag_size(text, tag_font) / 2.0 + DVec2::splat(2.0 * u));
                let at = match a.label_pos {
                    LabelPos::Above => DVec2::new(mid.x, lo.y - half.y),
                    LabelPos::Below => DVec2::new(mid.x, hi.y + half.y),
                    LabelPos::Left => DVec2::new(lo.x - half.x, mid.y),
                    LabelPos::Right => DVec2::new(hi.x + half.x, mid.y),
                    LabelPos::Auto | LabelPos::Hidden => auto,
                };
                (p.id, text.as_str(), at + DVec2::new(a.label_dx, a.label_dy))
            })
            .collect();
        let tag_box = |text: &str, at: DVec2| {
            let half = tag_size(text, tag_font) / 2.0;
            (at - half, at + half)
        };
        for (_, text, at) in &tags {
            let (lo, hi) = tag_box(text, *at);
            (min, max) = (min.min(lo), max.max(hi));
        }
        // Wide beams reach further than their middle. Of one that ends in free space, what is
        // beside the drawing does not make the page larger.
        let (inner_lo, inner_hi) = (clip_lo + DVec2::splat(margin), clip_hi - DVec2::splat(margin));
        for (s, i) in strips.iter().zip(&beam_of) {
            let n = (s.b - s.a).normalize_or_zero().perp().abs();
            for (t, h) in &s.half {
                let at = s.a.lerp(s.b, *t);
                if !moved[*i].3 || (at.cmpge(inner_lo).all() && at.cmple(inner_hi).all()) {
                    (min, max) = (min.min(at - n * *h), max.max(at + n * *h));
                }
            }
        }
        // Notes: the box of each one's text, and the box around it all.
        let note_labels: Vec<Option<(DVec2, DVec2)>> = options
            .notes
            .iter()
            .map(|n| {
                let text = note_text(n);
                let half = tag_size(&text, note_font(n, tag_font)) / 2.0;
                let at = note_label_at(n, tag_font);
                (!text.is_empty()).then_some((at - half, at + half))
            })
            .collect();
        let note_boxes: Vec<(DVec2, DVec2)> = options
            .notes
            .iter()
            .zip(&note_labels)
            .map(|(n, label)| {
                let (a, b) = (DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2));
                let b = if n.is_text() { a } else { b };
                let pad = DVec2::splat(if n.is_box() || n.is_text() { u * n.width } else { tag_font * 0.5 });
                let (lo, hi) = match note_area(n).filter(|area| !area.is_empty()) {
                    Some(area) => box_of(&area),
                    None => (a.min(b) - pad, a.max(b) + pad),
                };
                label.map_or((lo, hi), |l| (lo.min(l.0), hi.max(l.1)))
            })
            .collect();
        for (lo, hi) in &note_boxes {
            (min, max) = (min.min(*lo), max.max(*hi));
        }

        let nm_by_hand = by_hand.iter().map(|&i| options.notes[i].wavelength);
        let legend: BTreeMap<u64, f64> = beam.iter().map(|b| b.2).chain(nm_by_hand).map(|nm| (nm.round() as u64, nm)).collect();
        let look = |nm: f64| beam_look(nm, legend.keys().position(|k| *k == nm.round() as u64).unwrap_or(0), options.theme);
        let dash = |d: &[f64]| if d.is_empty() { String::new() } else { format!(" stroke-dasharray=\"{}\"", d.iter().map(|v| format!("{:.1}", v * u)).collect::<Vec<_>>().join(" ")) };
        // So nobody takes the drawing for true to scale.
        let width_note = (!strips.is_empty() && ratio != 1.0).then(|| format!("Beam width ×{}", (ratio * 100.0).round() / 100.0));
        // While drawing without 3D parts, room for a first wavelength is there from the start.
        let rows = (legend.len() + usize::from(width_note.is_some())).max(usize::from(own_page && options.aspect.is_some()));
        let header = font * (3.5 + rows as f64 * 1.6);
        let footer = font * 4.0;
        let (x0, y0) = (min.x - margin, min.y - margin - header);
        let (w, h) = (max.x - min.x + 2.0 * margin, max.y - min.y + 2.0 * margin + header + footer);
        let fit = options.area.unwrap_or([x0, y0, w, h]);
        // The title and legend stay with the drawing when the preview page is larger or zoomed.
        let top = fit[1];
        let preview = options.page.is_some() || options.aspect.is_some();
        let [x0, y0, w, h] = options.page.unwrap_or_else(|| grow_to(fit, options.aspect));
        // A page that lies on one table is table all over. The canvas around it is drawn the same,
        // so the table's edges do not split it into empty bands.
        let [fx, fy, fw, fh] = fit;
        let corners = [DVec2::new(fx, fy), DVec2::new(fx + fw, fy), DVec2::new(fx + fw, fy + fh), DVec2::new(fx, fy + fh)];
        let on_table = options.aspect.is_some() && outlines.iter().any(|o| inside_convex(&corners, o));
        let print = if options.scale > 0.0 { options.scale } else { 1.0 };

        let mut svg = String::new();
        let _ = writeln!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0:.1} {y0:.1} {w:.1} {h:.1}\" width=\"{:.digits$}mm\" height=\"{:.digits$}mm\" font-family=\"Inter, 'Helvetica Neue', Arial, sans-serif\">",
            w / print,
            h / print,
            // Whole mm on paper; a zoomed preview must keep the exact shape of the canvas.
            digits = if preview { 3 } else { 0 },
        );
        let _ = writeln!(svg, "<rect x=\"{x0:.1}\" y=\"{y0:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{}\"/>", if on_table { pal.platform_fill } else { pal.bg });
        let poly = |pts: &[DVec2]| {
            let mut d = String::new();
            for (i, p) in pts.iter().enumerate() {
                let _ = write!(d, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, p.x, p.y);
            }
            d + "Z"
        };
        let using = |p: &ScenePart| p.symbol.filter(|_| options.symbols);
        // Symbols used by at least one visible part, each defined once (a stretched one once
        // per length).
        let def_id = |p: &ScenePart, sym: &Symbol| match p.length.filter(|_| sym.length.is_some()) {
            Some(l) => format!("{}-{:.1}", sym.id, l),
            None => sym.id.clone(),
        };
        let mut used: Vec<(String, &Symbol, Option<f64>)> = Vec::new();
        for (p, ..) in &shown {
            if let Some(sym) = using(p) {
                let id = def_id(p, sym);
                if !used.iter().any(|(u, ..)| *u == id) {
                    used.push((id, sym, p.length));
                }
            }
        }
        for n in options.notes.iter().filter(|n| n.is_symbol()) {
            if let Some(sym) = symbol_by_id(&n.symbol).filter(|s| !used.iter().any(|(u, ..)| *u == s.id)) {
                used.push((sym.id.clone(), sym, None));
            }
        }
        // The drawings with words, which a mirrored symbol does not mirror.
        let mut worded: HashMap<String, String> = HashMap::new();
        if !used.is_empty() {
            let _ = writeln!(svg, "<defs>");
            for (id, sym, length) in &used {
                let drawing = match length.filter(|_| sym.length.is_some()) {
                    Some(l) => sym.stretched(l),
                    None => sym.inner.to_string(),
                };
                let inner = if options.theme == SvgTheme::BlackWhite { black_and_white(&drawing) } else { drawing.clone() };
                if !sym.glass {
                    let _ = writeln!(svg, "<g id=\"back-{id}\" stroke=\"none\">{}</g>", silhouette(&drawing));
                }
                let _ = writeln!(svg, "<g id=\"sym-{id}\" fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{inner}</g>");
                if inner.contains(WORDS) {
                    worded.insert(id.clone(), inner);
                }
            }
            let _ = writeln!(svg, "</defs>");
        }
        let _ = writeln!(svg, "<g id=\"platforms\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{:.2}\">", pal.platform_fill, pal.platform_stroke, stroke * 2.0);
        for o in outlines.iter().filter(|_| !on_table) {
            let _ = writeln!(svg, "<path d=\"{}\"/>", poly(o));
        }
        let _ = writeln!(svg, "</g>");
        if options.holes && !own_page && !self.holes.is_empty() {
            let hole_r = self.hole_r;
            let mut d = String::new();
            let (lo, hi) = if preview { (DVec2::new(x0, y0), DVec2::new(x0 + w, y0 + h)) } else { (clip_lo, clip_hi) };
            for p in self.holes.iter().filter(|p| p.cmpge(lo).all() && p.cmple(hi).all()) {
                let _ = write!(d, "M {:.1} {:.1} a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 ", p.x - hole_r, p.y, 2.0 * hole_r, -2.0 * hole_r);
            }
            let _ = writeln!(svg, "<path id=\"holes\" d=\"{d}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{stroke:.2}\"/>", pal.hole);
        }
        let part_group = |id: &str, below: bool| {
            let mut g = format!("<g id=\"{id}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{stroke:.2}\">\n", pal.part_fill, pal.part_stroke);
            for (i, (p, _, shape)) in shown.iter().enumerate() {
                if using(p).is_none() && drawn_parts[i] && p.below_beams == below {
                    let _ = writeln!(g, "<path d=\"{}\"/>", poly(shape));
                }
            }
            g + "</g>\n"
        };
        // Symbol colours are see-through: a housing gets the page behind it, not the beam.
        let page_at = |at: DVec2| if outlines.iter().any(|o| point_in_convex(at, o)) { pal.platform_fill } else { pal.bg };
        let use_symbol = |id: &str, sym: &Symbol, at: DVec2, turn: f64, s: f64, flip: bool| {
            let sy = if flip { -s } else { s };
            let place = format!("transform=\"translate({:.2} {:.2}) rotate({turn:.2}) scale({s:.4} {sy:.4})\"", at.x, at.y);
            let back = if sym.glass { String::new() } else { format!("<use href=\"#back-{id}\" {place} fill=\"{}\"/>\n", page_at(at)) };
            let thick = 0.8 * u / s;
            match worded.get(id).filter(|_| flip) {
                Some(inner) => format!("{back}<g {place} fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"{thick:.3}\">{}</g>\n", readable(inner, turn)),
                None => format!("{back}<use href=\"#sym-{id}\" {place} stroke-width=\"{thick:.3}\"/>\n"),
            }
        };
        let free_symbol = |n: &DiagramNote| match symbol_by_id(&n.symbol) {
            Some(sym) => use_symbol(&sym.id, sym, DVec2::new(n.x, n.y), n.rotation, n.size.max(1e-3), n.flip),
            // From a newer version, or a file of someone else.
            None => format!("<path class=\"unknown\" d=\"{}\" fill=\"{}\" stroke=\"currentColor\" stroke-width=\"{:.2}\"/>\n", poly(&symbol_corners(n)), page_at(DVec2::new(n.x, n.y)), 0.8 * u),
        };
        let wide_beam = |edges: &[Vec<DVec2>; 2], nm: f64, faint: &str| {
            let (colour, pattern) = look(nm);
            let path = |pts: &mut dyn Iterator<Item = &DVec2>| pts.enumerate().map(|(i, p)| format!("{}{:.2} {:.2}", if i == 0 { "M" } else { "L" }, p.x, p.y)).collect::<Vec<_>>().join(" ");
            let tint = if options.theme == SvgTheme::BlackWhite { 0.08 } else { 0.28 };
            format!(
                "<g{faint}><path d=\"{}Z\" fill=\"{colour}\" fill-opacity=\"{tint}\" stroke=\"none\"/><path d=\"{} {}\" stroke=\"{colour}\" stroke-width=\"{:.2}\"{}/></g>\n",
                path(&mut around(edges).iter()), path(&mut edges[0].iter()), path(&mut edges[1].iter()), 0.6 * u, dash(pattern)
            )
        };
        let hand_beam = |i: usize| by_hand.iter().position(|&n| n == i).filter(|&k| !hand_sides[k][0].is_empty()).map_or(String::new(), |k| wide_beam(&hand_sides[k], options.notes[i].wavelength, ""));
        let note_group = |id: &str, behind: bool| {
            let mut g = String::new();
            for (i, n) in options.notes.iter().enumerate().filter(|(_, n)| n.behind == behind) {
                if behind && n.is_symbol() {
                    let _ = writeln!(g, "<g color=\"{}\">{}</g>", pal.symbol, free_symbol(n));
                } else if behind && n.is_beam() {
                    let _ = writeln!(g, "<g fill=\"none\" stroke-linecap=\"round\">{}</g>", hand_beam(i));
                }
                let note = draw_note(n, tag_font, u, &pal, options.theme);
                if !note.is_empty() {
                    let _ = writeln!(g, "{note}");
                }
            }
            if g.is_empty() { g } else { format!("<g id=\"{id}\" text-anchor=\"middle\">\n{g}</g>\n") }
        };
        svg += &note_group("notes-behind", true);
        // Beams pass behind the parts, but over what lies lower than they do.
        svg += &part_group("low-parts", true);
        let _ = writeln!(svg, "<g id=\"beams\" fill=\"none\" stroke-width=\"{:.2}\" stroke-linecap=\"round\">", 1.6 * u);
        for (k, (a, b, nm, faint)) in beam.iter().enumerate() {
            let (colour, pattern) = look(*nm);
            let faint = if *faint { " opacity=\"0.35\"" } else { "" };
            // A beam straight up or down has no length on the page: it stays a dot.
            if let Some(edges) = strip_sides.get(k).filter(|e| !e[0].is_empty()) {
                svg += &wide_beam(edges, *nm, faint);
                continue;
            }
            let _ = writeln!(svg, "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{colour}\"{}{faint}/>", a.x, a.y, b.x, b.y, dash(pattern));
        }
        for &i in by_hand.iter().filter(|&&i| !options.notes[i].behind) {
            svg += &hand_beam(i);
        }
        let _ = writeln!(svg, "</g>");
        if options.arrows {
            let _ = writeln!(svg, "<g id=\"arrows\" stroke=\"none\">");
            let drawn = by_hand.iter().zip(&hand).map(|(&i, s)| (s.a, s.b, options.notes[i].wavelength, false));
            for (a, b, nm, _) in &beam.iter().copied().chain(drawn).filter(|b| b.0.distance(b.1) > 15.0 * u).collect::<Vec<_>>() {
                let (mid, d) = ((*a + *b) / 2.0, (*b - *a).normalize());
                let (tip, back, wing) = (mid + d * 3.0 * u, mid - d * 3.0 * u, d.perp() * 2.4 * u);
                let _ = writeln!(svg, "<path d=\"{}\" fill=\"{}\"/>", poly(&[tip, back + wing, back - wing]), look(*nm).0);
            }
            let _ = writeln!(svg, "</g>");
        }
        svg += &part_group("parts", false);
        if !used.is_empty() || options.notes.iter().any(|n| n.is_symbol()) {
            let _ = writeln!(svg, "<g id=\"symbols\" color=\"{}\">", pal.symbol);
            for (p, a, _) in &shown {
                let Some(sym) = using(p) else { continue };
                svg += &use_symbol(&def_id(p, sym), sym, p.origin + DVec2::new(a.dx, a.dy), p.angle.to_degrees() + a.rotation, a.scale, a.flip);
            }
            for n in options.notes.iter().filter(|n| n.is_symbol() && !n.behind) {
                svg += &free_symbol(n);
            }
            let _ = writeln!(svg, "</g>");
        }
        if !tags.is_empty() {
            let _ = writeln!(
                svg,
                "<g id=\"labels\" font-size=\"{tag_font:.1}\" font-weight=\"600\" fill=\"{}\" text-anchor=\"middle\" stroke=\"{}\" stroke-width=\"{:.2}\" stroke-linejoin=\"round\" paint-order=\"stroke\">",
                pal.ink,
                pal.halo,
                2.4 * u
            );
            for (_, text, at) in &tags {
                let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\">{}</text>", at.x, at.y + tag_font * 0.35, escape(text));
            }
            let _ = writeln!(svg, "</g>");
        }
        svg += &note_group("notes", false);
        // Title and legend above the drawing; scale bar below it.
        let _ = writeln!(svg, "<g id=\"legend\" font-size=\"{font:.1}\" fill=\"{}\">", pal.ink);
        let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{:.1}\" font-weight=\"bold\">{}</text>", min.x, top + font * 2.0, font * 1.4, escape(&self.name));
        for (k, nm) in legend.values().enumerate() {
            let y = top + font * (3.8 + 1.6 * k as f64);
            let (colour, pattern) = look(*nm);
            let _ = writeln!(svg, "<line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"{colour}\" stroke-width=\"{:.2}\"{}/>", min.x, min.x + font * 3.0, stroke * 5.0, dash(pattern));
            let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\">{nm:.0} nm</text>", min.x + font * 4.0, y + font * 0.35);
        }
        if let Some(note) = width_note {
            let y = top + font * (3.8 + 1.6 * legend.len() as f64);
            let _ = writeln!(svg, "<text id=\"beam-width\" x=\"{:.1}\" y=\"{:.1}\">{note}</text>", min.x, y + font * 0.35);
        }
        let _ = writeln!(svg, "</g>");
        let bar = nice_length((max.x - min.x).max(extent * 0.2) * 0.25);
        let y = max.y + margin + footer * 0.5;
        let _ = writeln!(
            svg,
            "<g id=\"scale\" stroke=\"{ink}\" stroke-width=\"{:.2}\"><line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\"/><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{font:.1}\" stroke=\"none\" fill=\"{ink}\">{bar:.0} mm</text></g>",
            stroke * 3.0,
            min.x, min.x + bar,
            min.x, y - font * 0.6, min.x, y + font * 0.6,
            min.x + bar, y - font * 0.6, min.x + bar, y + font * 0.6,
            min.x + bar + font, y + font * 0.35,
            ink = pal.ink,
        );
        // Preview only: what of a wider canvas is on the page.
        if let ([ax, ay, aw, ah], true) = (fit, options.area.is_some() && options.aspect.is_some()) {
            let _ = writeln!(svg, "<rect id=\"page-area\" x=\"{ax:.1}\" y=\"{ay:.1}\" width=\"{aw:.1}\" height=\"{ah:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{stroke:.2}\" stroke-dasharray=\"{:.1} {:.1}\"/>", pal.part_stroke, font * 0.5, font * 0.4);
        }
        // What is not drawn cannot be clicked or framed. An optic can, by its label, also under its mount.
        let clickable = || shown.iter().zip(&drawn_parts).filter(|((p, ..), drawn)| **drawn || p.optical).map(|(part, _)| part);
        // Preview only: frame the selected parts.
        let frames: String = if options.selected.is_empty() { String::new() } else { clickable().filter(|(p, ..)| options.selected.contains(&p.id)).map(|(_, _, shape)| poly(shape)).collect() };
        if !frames.is_empty() {
            let _ = writeln!(svg, "<path id=\"selection\" d=\"{frames}\" fill=\"none\" stroke=\"#0a84ff\" stroke-width=\"{:.2}\" stroke-dasharray=\"{:.1} {:.1}\"/>", stroke * 3.0, font * 0.5, font * 0.4);
        }
        let framed: Vec<usize> = options.selected_notes.iter().copied().filter(|i| *i < note_boxes.len()).collect();
        if !framed.is_empty() {
            let boxes: String = framed.iter().map(|&i| note_boxes[i]).map(|(lo, hi)| poly(&[lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)])).collect();
            // As thin on a zoomed page as on the whole one.
            let px = w / 1600.0;
            let _ = writeln!(svg, "<path id=\"selected-notes\" d=\"{boxes}\" fill=\"none\" stroke=\"#0a84ff\" stroke-width=\"{:.3}\" stroke-dasharray=\"{:.2} {:.2}\"/>", 1.5 * px, 6.0 * px, 4.0 * px);
            let alone = framed.len() == 1 && options.selected.is_empty();
            for (at, ..) in framed.iter().filter(|_| alone).flat_map(|&i| note_handles(&options.notes[i])) {
                let (lo, side) = (at - DVec2::splat(4.0 * px), 8.0 * px);
                let _ = writeln!(svg, "<rect class=\"handle\" x=\"{:.2}\" y=\"{:.2}\" width=\"{side:.2}\" height=\"{side:.2}\" fill=\"#ffffff\" stroke=\"#0a84ff\" stroke-width=\"{:.3}\"/>", lo.x, lo.y, 1.5 * px);
            }
        }
        svg.push_str("</svg>\n");

        let labels: HashMap<NodeId, (DVec2, DVec2)> = tags.iter().map(|(id, text, at)| (*id, tag_box(text, *at))).collect();
        let hits = clickable().map(|(p, _, shape)| PartHit { id: p.id, outline: shape.clone(), label: labels.get(&p.id).copied() }).collect();
        Rendered { svg, view_box: [x0, y0, w, h], fit, hits, notes: note_boxes, note_labels, auto_ratio }
    }
}

/// The top view of `doc` and its beam `trace` as an SVG (mm, +X right, +Y up the page).
pub fn top_view_svg(doc: &Document, catalog: &Catalog, trace: &Trace, options: SvgOptions) -> String {
    SvgScene::new(doc, catalog, trace).render(&options).svg
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// [`Near`] answers with everything: each part is compared with all others, as it was before.
        pub(super) static COMPARE_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Looking only at what is near gives the drawing that a look at everything gives: in both
    /// styles, whole or cropped, with moved, turned, resized and hidden parts.
    #[test]
    fn a_large_room_is_drawn_as_if_every_part_was_compared_with_all() {
        let (catalog, _) = Catalog::load_builtin();
        let mut doc = lab_viewport::big_room::big_room(&catalog, 700);
        // Some parts without a name of their own, some named after their optic, some in a group.
        for (i, n) in doc.nodes.iter_mut().enumerate() {
            match i % 11 {
                3 => n.name = String::new(),
                5 => n.name = format!("Optic number {}", i % 4),
                7 => n.name = "S9 optic · mount".into(),
                _ => {}
            }
        }
        let trace = lab_optics::trace_document(&doc, &|id| catalog.get(id).cloned());
        let edits: Vec<PartExport> = doc
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 6 == 0)
            .map(|(i, n)| {
                let k = i as f64;
                PartExport { dx: k % 90.0 - 45.0, dy: k % 50.0 - 25.0, rotation: k % 360.0, scale: 1.0 + k % 3.0, flip: i % 4 == 0, hidden: i % 5 == 0, ..PartExport::new(n.id) }
            })
            .collect();
        for case in 0..8 {
            let draw = |all| {
                COMPARE_ALL.set(all);
                let options = SvgOptions { symbols: case & 1 == 0, crop: case & 2 == 0, parts: if case & 4 == 0 { Vec::new() } else { edits.clone() }, ..Default::default() };
                let r = SvgScene::new(&doc, &catalog, &trace).render(&options);
                COMPARE_ALL.set(false);
                (r.svg, r.hits.iter().map(|h| (h.id, h.label)).collect::<Vec<_>>())
            };
            assert!(draw(false) == draw(true), "case {case}: another drawing");
        }
    }

    /// Footprints taken from the drawing before an edit give the drawing made from nothing.
    #[test]
    fn a_drawing_that_reuses_the_one_before_is_the_same() {
        use lab_core::{Command, History, Parent};
        let catalog = Arc::new(Catalog::load_builtin().0);
        let mut doc = lab_viewport::big_room::big_room(&catalog, 150);
        let trace = lab_optics::trace_document(&doc, &|id| catalog.get(id).cloned());
        let mut history = History::default();
        let mut last = SvgScene::after(None, &doc, &catalog, &trace);
        let draw = |s: &SvgScene| s.render(&SvgOptions { symbols: false, ..Default::default() }).svg;
        let mut drawings = std::collections::HashSet::new();
        for i in 0..40 {
            let n = doc.nodes[i * 37 % doc.nodes.len()].clone();
            let command = match i % 6 {
                0 => Command::SetPlacement { id: n.id, position: n.position + DVec3::X * 40.0, rotation: n.rotation },
                1 => Command::SetPlacement { id: n.id, position: n.position, rotation: lab_core::glam::DQuat::from_rotation_z(0.6) * n.rotation },
                2 => Command::RemoveNodes(vec![n.id]),
                3 => {
                    let params = Params::from([("length".to_string(), lab_core::part::ParamValue::Number(40.0 + i as f64)), ("diameter".to_string(), lab_core::part::ParamValue::Number(50.0))]);
                    Command::SetParams { id: n.id, params }
                }
                4 => {
                    let mut p = doc.platforms[0].clone();
                    p.position.y += 25.0;
                    Command::UpdatePlatform { platform: Box::new(p) }
                }
                _ => {
                    let mut copy = n.clone();
                    (copy.id, copy.parent, copy.attach) = (NodeId(doc.next_free_id()), Parent::Room, lab_core::Attach::Free);
                    Command::PlaceAssembly { nodes: vec![copy] }
                }
            };
            history.execute(&mut doc, command).unwrap();
            if i % 5 == 4 {
                history.undo(&mut doc).unwrap().unwrap();
            }
            last = SvgScene::after(Some(&last), &doc, &catalog, &trace);
            let svg = draw(&last);
            assert!(svg == draw(&SvgScene::new(&doc, &catalog, &trace)), "edit {i}: another drawing");
            drawings.insert(svg);
        }
        assert!(drawings.len() > 20);
        // Another library: nothing is taken over.
        let other = Arc::new(Catalog::load_builtin().0);
        assert!(draw(&SvgScene::after(Some(&last), &doc, &other, &trace)) == draw(&last));
    }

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

    /// The polygons of `<g id="parts">`, in drawing order.
    fn part_paths(svg: &str) -> Vec<Vec<DVec2>> {
        let from = svg.find("<g id=\"parts\"").unwrap();
        let body = &svg[from..from + svg[from..].find("</g>").unwrap()];
        body.split("<path d=\"")
            .skip(1)
            .map(|p| {
                let d = p.split('"').next().unwrap();
                d.trim_end_matches('Z')
                    .split(['M', 'L'])
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| {
                        let v: Vec<f64> = s.split_whitespace().map(|n| n.parse().unwrap()).collect();
                        DVec2::new(v[0], v[1])
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_wide_base_under_a_smaller_part_is_hidden_but_a_neighbour_is_not() {
        let rect = |x0: f64, x1: f64, y: f64| vec![DVec2::new(x0, -y), DVec2::new(x1, -y), DVec2::new(x1, y), DVec2::new(x0, y)];
        let (base, post, next) = (rect(-45.0, 45.0, 15.0), rect(-10.0, 10.0, 10.0), rect(40.0, 80.0, 10.0));
        assert!((centroid(&base) - DVec2::ZERO).length() < 1e-9);
        assert!((centroid(&[base[3], base[2], base[1], base[0]]) - DVec2::ZERO).length() < 1e-9, "either winding");
        assert!(point_in_convex(centroid(&base), &post), "the base is centred under the post");
        assert!(!inside_convex(&base, &post), "yet it is wider than the post");
        assert!(!point_in_convex(centroid(&next), &base), "a part beside it stays");
    }

    #[test]
    fn inside_convex_accepts_either_winding_and_rejects_overhang() {
        let square = |h: f64| vec![DVec2::new(-h, -h), DVec2::new(h, -h), DVec2::new(h, h), DVec2::new(-h, h)];
        let mut big = square(10.0);
        assert!(inside_convex(&square(5.0), &big));
        big.reverse();
        assert!(inside_convex(&square(5.0), &big));
        assert!(!inside_convex(&square(12.0), &big));
        let shifted: Vec<DVec2> = square(5.0).iter().map(|p| *p + DVec2::new(8.0, 0.0)).collect();
        assert!(!inside_convex(&shifted, &big));
    }

    #[test]
    fn real_outline_draws_only_what_is_seen_from_above() {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let scene = SvgScene::new(&doc, &catalog, &trace);
        let svg = scene.render(&SvgOptions::default()).svg;
        let paths = part_paths(&svg);
        assert!(!paths.is_empty());
        assert!(paths.len() < scene.parts.len(), "posts and mounts hidden under an optic are not drawn ({} of {})", paths.len(), scene.parts.len());
        for (i, lower) in paths.iter().enumerate() {
            for upper in &paths[i + 1..] {
                assert!(!inside_convex(lower, upper), "path {i} is hidden under a later one");
                assert!(!point_in_convex(centroid(lower), upper), "path {i} is the base of a later one, only the top item is drawn");
            }
        }
        assert!(!svg.contains("fill-opacity=\"0.8\""), "parts are opaque, so nothing shows through");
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
        assert!(!parts.contains("<path"), "posts, mounts and clamps are not part of a symbol diagram");
    }

    /// The `<path>` polygons of the `parts` group (the grey outlines).
    fn part_outlines(svg: &str) -> Vec<Vec<DVec2>> {
        let start = svg.find("<g id=\"parts\"").unwrap();
        let group = &svg[start..start + svg[start..].find("</g>").unwrap()];
        group
            .split("<path d=\"")
            .skip(1)
            .map(|d| {
                let n: Vec<f64> = d[..d.find('"').unwrap()].split(|c: char| c == ' ' || c.is_ascii_alphabetic()).filter_map(|t| t.parse().ok()).collect();
                n.chunks(2).map(|c| DVec2::new(c[0], c[1])).collect()
            })
            .collect()
    }

    #[test]
    fn symbols_mode_hides_the_outline_under_a_symbol() {
        let (doc, scene) = demo_scene();
        // A mount under the mirror's port (lower than the mirror, bigger than its symbol).
        let mut doc = doc;
        let mirror = scene.parts.iter().find(|p| p.symbol.is_some_and(|s| s.id == "mirror")).unwrap();
        let mut mount = doc.node(mirror.id).unwrap().clone();
        mount.id = NodeId(9_999);
        mount.name = "Mount".into();
        mount.part = String::new();
        mount.shape = Shape::Box { size: DVec3::new(40.0, 40.0, 5.0) };
        doc.nodes.push(mount);
        let catalog = Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let scene = SvgScene::new(&doc, &catalog, &trace);
        let ports: Vec<DVec2> = scene.parts.iter().filter(|p| p.symbol.is_some()).map(|p| p.origin).collect();
        let symbols = scene.render(&SvgOptions { symbols: true, ..Default::default() }).svg;
        for outline in part_outlines(&symbols) {
            assert!(!ports.iter().any(|o| point_in_convex(*o, &outline)), "an outline is drawn under a symbol");
        }
        // Real outline mode still draws every top-of-stack outline.
        let real = scene.render(&SvgOptions::default()).svg;
        assert!(part_outlines(&real).len() > part_outlines(&symbols).len());
    }

    #[test]
    fn symbols_mode_leaves_out_clamps_beside_an_optic() {
        let (mut doc, scene) = demo_scene();
        let mirror = scene.parts.iter().find(|p| p.symbol.is_some_and(|s| s.id == "mirror")).unwrap();
        // A clamp that reaches out of the mirror's stack, attached to nothing.
        let mut clamp = doc.node(mirror.id).unwrap().clone();
        clamp.id = NodeId(9_999);
        clamp.name = "Clamping fork".into();
        clamp.part = String::new();
        clamp.shape = Shape::Box { size: DVec3::new(20.0, 20.0, 5.0) };
        clamp.position += DVec3::new(45.0, 45.0, 0.0);
        doc.nodes.push(clamp);
        let catalog = Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let drawn = |doc: &Document, symbols| {
            let r = SvgScene::new(doc, &catalog, &trace).render(&SvgOptions { symbols, ..Default::default() });
            (part_outlines(&r.svg).len(), r.hits.iter().any(|h| h.id == NodeId(9_999)))
        };
        assert_eq!(drawn(&doc, true), (0, false), "no outline, and nothing invisible to click");
        assert!(drawn(&doc, false).1, "the real outline still shows it");
        // At beam height in the path it is an optic the library knows no ports of (an iris).
        let seg = trace.segments.iter().find(|s| s.start.distance(s.end) > 50.0 && (s.start.z - s.end.z).abs() < 1e-6).unwrap();
        let mut iris = doc.clone();
        let n = iris.nodes.last_mut().unwrap();
        n.parent = lab_core::model::Parent::Room;
        n.attach = lab_core::model::Attach::Free;
        n.position = (seg.start + seg.end) / 2.0;
        n.shape = Shape::Box { size: DVec3::splat(6.0) };
        assert_eq!(drawn(&iris, true), (1, true), "a part in the beam stays");
        // The same part with the mirror fixed to it is that mirror's mount.
        let mut mount = iris.clone();
        mount.nodes.iter_mut().find(|n| n.id == mirror.id).unwrap().parent = lab_core::model::Parent::Node(NodeId(9_999));
        assert_eq!(drawn(&mount, true).0, 0);
        iris.nodes.last_mut().unwrap().position.z -= 30.0;
        assert_eq!(drawn(&iris, true), (0, false), "below the beam it does not");
        // A symbol the user picked for it is drawn.
        doc.nodes.last_mut().unwrap().symbol_2d = Some("block".into());
        assert!(drawn(&doc, true).1);
    }

    /// The faces of a splitter cube stay square to the beam; its diagonal is the splitting face.
    #[test]
    fn a_splitter_cube_is_drawn_square_to_its_beam_from_any_port_normal() {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let pbs = doc.node(id_of(&doc, "PBS")).unwrap().part.clone();
        let angle = |catalog: &Catalog| {
            let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
            use_transform(&SvgScene::new(&doc, catalog, &trace).render(&SvgOptions { symbols: true, ..Default::default() }).svg, "cube-pbs").1
        };
        let library = angle(&catalog);
        assert!((library / 90.0 - (library / 90.0).round()).abs() < 1e-3, "square to the beam: {library}");
        // The same cube as a CAD model, not made by the cube generator.
        let mut def = catalog.get(&pbs).unwrap().clone();
        def.geometry = Geometry::Mesh { asset: "none".into() };
        def.optical_ports[0].kind = "pbs".into();
        let normal = def.optical_ports[0].frame.z;
        assert!((normal.x - normal.y).abs() < 1e-3, "the library's splitting face is diagonal");
        let catalog = Catalog::from_defs(vec![def]);
        let mut boxed = doc.clone();
        boxed.nodes.iter_mut().find(|n| n.part == pbs).unwrap().shape = Shape::Box { size: DVec3::splat(25.4) };
        let trace = lab_optics::trace_document(&boxed, &|p| catalog.get(p).cloned());
        boxed.nodes.iter_mut().find(|n| n.part == pbs).unwrap().symbol_2d = Some("cube-pbs".into());
        let svg = SvgScene::new(&boxed, &catalog, &trace).render(&SvgOptions { symbols: true, ..Default::default() }).svg;
        assert!((use_transform(&svg, "cube-pbs").1 - library).abs() < 0.1, "a CAD cube is drawn like the library cube");
    }

    /// Real outline: a clamp that sticks out from under its stack is not drawn and not clickable,
    /// a loose one is drawn.
    #[test]
    fn real_outline_leaves_out_clamps_under_a_stack() {
        let catalog = Catalog::load_builtin().0;
        let mut doc = lab_core::sample::demo_document();
        let base = catalog.in_category("posts/bases")[0].id.clone();
        let mirror = doc.node(id_of(&doc, "M1")).unwrap().clone();
        let at = lab_optics::world_pose(&doc, mirror.id).unwrap().translation;
        let mut clamp = mirror.clone();
        clamp.id = NodeId(9_999);
        clamp.name = "Fork".into();
        clamp.part = base;
        clamp.shape = Shape::Box { size: DVec3::new(30.0, 120.0, 5.0) };
        clamp.parent = lab_core::model::Parent::Room;
        clamp.attach = lab_core::model::Attach::Free;
        clamp.rotation = lab_core::glam::DQuat::IDENTITY;
        clamp.position = DVec3::new(at.x, at.y + 50.0, at.z - 60.0);
        doc.nodes.push(clamp);
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let seen = |doc: &Document| {
            let r = SvgScene::new(doc, &catalog, &trace).render(&SvgOptions { selected: vec![NodeId(9_999)], ..Default::default() });
            (r.hits.iter().any(|h| h.id == NodeId(9_999)), r.svg.contains("id=\"selection\""))
        };
        assert_eq!(seen(&doc), (false, false), "under the mirror's stack: no outline, no click, no frame");
        doc.nodes.last_mut().unwrap().position += DVec3::new(0.0, 5000.0, 0.0);
        assert_eq!(seen(&doc), (true, true), "a loose clamp is the top");
    }

    /// Beams pass behind the components: a housing hides them, glass lets them show through, and
    /// what lies lower than the beam stays under it.
    #[test]
    fn beams_are_drawn_behind_the_components() {
        let (mut doc, _) = demo_scene();
        let catalog = Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let seg = trace.segments.iter().find(|s| s.start.distance(s.end) > 50.0 && (s.start.z - s.end.z).abs() < 1e-6).unwrap();
        // A plate on the table, far below the middle of a beam.
        let mut plate = doc.nodes[0].clone();
        plate.id = NodeId(9_999);
        plate.part = String::new();
        plate.parent = lab_core::model::Parent::Room;
        plate.attach = lab_core::model::Attach::Free;
        plate.rotation = lab_core::glam::DQuat::IDENTITY;
        plate.position = (seg.start + seg.end) / 2.0 - DVec3::Z * 40.0;
        plate.shape = Shape::Box { size: DVec3::splat(6.0) };
        doc.nodes.push(plate);
        let scene = SvgScene::new(&doc, &catalog, &trace);
        let at = |svg: &str, what: &str| svg.find(what).unwrap_or_else(|| panic!("no {what}"));
        let real = scene.render(&SvgOptions::default()).svg;
        assert!(at(&real, "id=\"beams\"") < at(&real, "id=\"parts\""));
        let low = &real[at(&real, "id=\"low-parts\"")..at(&real, "id=\"beams\"")];
        assert_eq!(low.matches("<path").count(), 1, "only the plate is under the beams");
        for theme in [SvgTheme::Light, SvgTheme::Dark, SvgTheme::BlackWhite] {
            let svg = scene.render(&SvgOptions { symbols: true, theme, ..Default::default() }).svg;
            assert!(at(&svg, "id=\"beams\"") < at(&svg, "id=\"symbols\"") && at(&svg, "id=\"symbols\"") < at(&svg, "id=\"labels\""));
            // The opaque back of a housing comes right before its symbol.
            assert!(at(&svg, "href=\"#back-laser\"") < at(&svg, "href=\"#sym-laser\""));
            let back = &svg[at(&svg, "id=\"back-laser\"")..];
            let back = &back[..at(back, "</g>")];
            assert!(back.contains("<rect") && !back.contains("fill-opacity") && !back.contains("fill=\"#"), "{back}");
            assert!(!svg.contains("#back-cube") && !svg.contains("#back-lens"), "light is seen in glass");
        }
    }

    #[test]
    fn polygons_overlap_only_when_they_share_area() {
        let square = |x: f64| vec![DVec2::new(x, 0.0), DVec2::new(x + 10.0, 0.0), DVec2::new(x + 10.0, 10.0), DVec2::new(x, 10.0)];
        assert!(convex_overlap(&square(0.0), &square(5.0)));
        assert!(!convex_overlap(&square(0.0), &square(10.0)) && !convex_overlap(&square(0.0), &square(12.0)));
    }

    #[test]
    fn the_preview_page_takes_the_shape_of_the_canvas() {
        assert_eq!(grow_to([0.0, 0.0, 100.0, 100.0], Some(2.0)), [-50.0, 0.0, 200.0, 100.0]);
        assert_eq!(grow_to([0.0, 0.0, 100.0, 100.0], Some(0.5)), [0.0, -50.0, 100.0, 200.0]);
        assert_eq!(grow_to([1.0, 2.0, 3.0, 4.0], None), [1.0, 2.0, 3.0, 4.0]);
        let (_, scene) = demo_scene();
        let file = scene.render(&SvgOptions::default());
        let wide = scene.render(&SvgOptions { aspect: Some(3.0), ..Default::default() });
        assert!((wide.view_box[2] / wide.view_box[3] - 3.0).abs() < 1e-9);
        assert_eq!(wide.fit, file.view_box, "the page itself is the same");
        // The drawing did not move: title, tags and scale bar are where the file has them.
        let from = |svg: &str| svg[svg.find("<g id=\"labels\"").unwrap()..].to_string();
        assert_eq!(from(&wide.svg), from(&file.svg));
        // A page inside the table: one even canvas, no table edges across it. The file keeps them.
        let [x, y, w, h] = file.view_box;
        let (mid, small) = (DVec2::new(x + w / 2.0, y + h / 2.0), 20.0);
        let inner = Some([mid.x - small, mid.y - small, 2.0 * small, 2.0 * small]);
        let platforms = |o: SvgOptions| {
            let svg = scene.render(&o).svg;
            let at = svg.find("<g id=\"platforms\"").unwrap();
            svg[at..at + svg[at..].find("</g>").unwrap()].matches("<path").count()
        };
        assert_eq!(platforms(SvgOptions { area: inner, aspect: Some(30.0), ..Default::default() }), 0);
        assert!(platforms(SvgOptions { area: inner, ..Default::default() }) > 0);
        assert!(platforms(SvgOptions { crop: false, aspect: Some(3.0), ..Default::default() }) > 0, "the whole table keeps its edges");
        // A page with its own area shows where it ends.
        let area = Some([0.0, 0.0, 200.0, 100.0]);
        assert!(scene.render(&SvgOptions { area, aspect: Some(3.0), ..Default::default() }).svg.contains("id=\"page-area\""));
        assert!(!scene.render(&SvgOptions { area, ..Default::default() }).svg.contains("id=\"page-area\""));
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
        let stack = |r: &Rendered| r.hits.iter().filter(|h| scene.optic_for(h.id) == m1).count();
        assert_eq!((stack(&base), stack(&hidden)), (1, 0), "only the symbol can be clicked, not the mount and post it stands for");
        assert!(doc.content_eq(&before), "the document never changes");
        // The same adjustments work on the real outline.
        let mut a = PartExport::new(m1);
        a.dx = 30.0;
        assert_ne!(scene.render(&SvgOptions { parts: vec![a], ..Default::default() }).svg, scene.render(&SvgOptions::default()).svg);
    }

    #[test]
    fn holders_follow_their_optic() {
        let (doc, scene) = demo_scene();
        let m1 = id_of(&doc, "M1");
        let holders: Vec<_> = scene.parts.iter().filter(|p| p.holds == Some(m1)).collect();
        assert!(holders.iter().any(|h| h.name == "M1 · mount"), "the mount holds M1");
        let mut moved = 0;
        for holder in holders {
            assert_eq!(scene.optic_for(holder.id), m1);
            let at = |o: &SvgOptions| scene.render(o).hits.into_iter().find(|h| h.id == holder.id).map(|h| h.outline[0]);
            let mut a = PartExport::new(m1);
            a.dx = 40.0;
            let (before, after) = (at(&SvgOptions::default()), at(&SvgOptions { parts: vec![a], ..Default::default() }));
            // What is under the stack is not drawn.
            let Some((b, m)) = before.zip(after) else { continue };
            assert!((m.x - b.x - 40.0).abs() < 1e-6, "{} moves with M1", holder.name);
            moved += 1;
        }
        assert!(moved > 0, "a holder of M1 is seen from above");
    }

    #[test]
    fn page_options_apply_and_the_preview_frame_is_not_exported() {
        let (doc, scene) = demo_scene();
        let wide = scene.render(&SvgOptions { margin_pct: 12.0, ..Default::default() });
        let tight = scene.render(&SvgOptions { margin_pct: 0.0, ..Default::default() });
        assert!(wide.view_box[2] > tight.view_box[2]);
        let m1 = id_of(&doc, "M1");
        let picked = scene.render(&SvgOptions { selected: vec![m1], ..Default::default() });
        assert!(picked.svg.contains("id=\"selection\"") && !tight.svg.contains("id=\"selection\""));
        let held = scene.render(&SvgOptions { page: Some([0.0, 0.0, 100.0, 50.0]), ..Default::default() });
        assert_eq!(held.view_box, [0.0, 0.0, 100.0, 50.0]);
        let hit = picked.hits.iter().find(|h| h.id == m1).unwrap();
        assert!(hit.outline.len() >= 3 && hit.label.is_some());
    }

    #[test]
    fn saved_settings_become_options() {
        let mut e = SvgExport { symbols: true, holes: true, labels: false, margin_pct: 9.0, theme: SvgTheme::Dark, crop: false, arrows: true, ..Default::default() };
        e.part_mut(NodeId(5)).hidden = true;
        let o = SvgOptions::from(&e);
        assert!(o.symbols && o.holes && !o.labels && o.margin_pct == 9.0 && o.parts.len() == 1 && o.selected.is_empty());
        assert!(o.theme == SvgTheme::Dark && !o.crop && o.arrows);
        let d = SvgOptions::default();
        assert!(d.theme == SvgTheme::Light && d.crop && !d.arrows, "light, cropped, no arrows by default");
    }

    fn symbols_svg(f: impl Fn(&mut SvgOptions)) -> String {
        let mut o = SvgOptions { symbols: true, ..Default::default() };
        f(&mut o);
        demo_svg(o)
    }

    /// The `transform` of the `<use>` of symbol `id`.
    fn use_transform(svg: &str, id: &str) -> (DVec2, f64, f64) {
        let at = svg.find(&format!("<use href=\"#sym-{id}\" transform=\"")).unwrap_or_else(|| panic!("no use of {id}"));
        let t = &svg[at..];
        let num = |after: &str| -> Vec<f64> {
            let i = t.find(after).unwrap() + after.len();
            t[i..].split(')').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect()
        };
        let (tr, rot, sc) = (num("translate("), num("rotate("), num("scale("));
        (DVec2::new(tr[0], tr[1]), rot[0], sc[0])
    }

    /// The demo layout with a cavity (two mirror ports 150 mm apart) turned 0.4 rad on the table.
    fn demo_with_cavity() -> (Document, NodeId, Catalog) {
        let catalog = Catalog::load_builtin().0;
        let mut doc = lab_core::sample::demo_document();
        let mut node = doc.nodes.iter().find(|n| n.name == "M1").unwrap().clone();
        node.id = NodeId(doc.allocate_id());
        node.name = "Cavity".into();
        node.part = "generic:cavity-62".into();
        node.position = lab_core::glam::DVec3::new(-100.0, -200.0, 0.0);
        node.rotation = lab_core::glam::DQuat::from_rotation_z(0.4);
        let id = node.id;
        doc.nodes.push(node);
        (doc, id, catalog)
    }

    fn render_symbols(doc: &Document, catalog: &Catalog) -> String {
        let trace = lab_optics::trace_document(doc, &|p| catalog.get(p).cloned());
        SvgScene::new(doc, catalog, &trace).render(&SvgOptions { symbols: true, crop: false, ..Default::default() }).svg
    }

    #[test]
    fn a_cavity_is_drawn_as_the_open_cavity_stretched_between_its_two_ports() {
        let (doc, id, catalog) = demo_with_cavity();
        let svg = render_symbols(&doc, &catalog);
        assert_geometry_on_the_ports(&doc, id, &svg, "cavity-open");
        let def = svg.find("id=\"sym-cavity-open-150.0\"").expect("a cavity symbol stretched to the 150 mm port distance");
        let drawing = &svg[def..def + svg[def..].find("</g></defs>").unwrap_or(4000).min(4000)];
        assert!(drawing.contains("id=\"cavity-mode\" transform=\"scale(1.5 1)\""), "the beam mode spans 150 mm");
        assert!(drawing.contains("id=\"cavity-out\" transform=\"translate(50 0)\""), "the far mirror moves by the growth");
        // The spacer and the PZT looks are picked by hand and stretch to the same ports.
        let mut doc = doc;
        for (pick, body) in [("cavity", "width=\"150\""), ("cavity-open-pzt", "scale(1.5 1)")] {
            doc.node_mut(id).unwrap().symbol_2d = Some(pick.into());
            let svg = render_symbols(&doc, &catalog);
            assert_geometry_on_the_ports(&doc, id, &svg, pick);
            let def = svg.find(&format!("id=\"sym-{pick}-150.0\"")).unwrap();
            assert!(svg[def..].contains(body), "{pick} is stretched");
        }
    }

    /// The `symbol` drawn for the cavity `id` starts at its `in` port and its far end is on `out`.
    fn assert_geometry_on_the_ports(doc: &Document, id: NodeId, svg: &str, symbol: &str) {
        // Both mirrors land on the part's own ports: the symbol starts at `in` and its +x reaches `out`.
        let pose = lab_optics::world_pose(doc, id).unwrap();
        let flip = |p: lab_core::glam::DVec3| DVec2::new(p.x, -p.y);
        let (at, rot, scale) = {
            let i = svg.find(&format!("<use href=\"#sym-{symbol}-150.0\" transform=\"")).expect("the cavity is drawn");
            let t = &svg[i..];
            let num = |after: &str| -> Vec<f64> {
                let k = t.find(after).unwrap() + after.len();
                t[k..].split(')').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect()
            };
            let (tr, rot, sc) = (num("translate("), num("rotate("), num("scale("));
            (DVec2::new(tr[0], tr[1]), rot[0], sc[0])
        };
        assert_eq!(scale, 1.0);
        let (p_in, p_out) = (flip(pose.transform_point3(lab_core::glam::DVec3::new(0.0, -75.0, 62.0))), flip(pose.transform_point3(lab_core::glam::DVec3::new(0.0, 75.0, 62.0))));
        assert!(at.distance(p_in) < 0.01, "the symbol starts at the input port: {at} vs {p_in}");
        let far = at + DVec2::from_angle(rot.to_radians()) * 150.0;
        assert!(far.distance(p_out) < 0.1, "the far mirror lands on the output port: {far} vs {p_out}");
        // Not a mirror (the demo has M1 and M2 only).
        assert_eq!(svg.matches("<use href=\"#sym-mirror\"").count(), 2);
    }

    #[test]
    fn the_cavity_is_tagged_and_a_periscope_is_not_a_cavity() {
        let (mut doc, id, catalog) = demo_with_cavity();
        let tag = |doc: &Document, id| {
            let trace = lab_optics::trace_document(doc, &|p| catalog.get(p).cloned());
            SvgScene::new(doc, &catalog, &trace).part_tag(id).map(str::to_string)
        };
        assert_eq!(tag(&doc, id).as_deref(), Some("Cavity"));
        // A periscope has two mirror ports too, one above the other: still a mirror stack.
        let rs99 = catalog.get("thorlabs:RS99").expect("the periscope is in the catalog");
        assert_eq!(rs99.optical_ports.len(), 2);
        let mut node = doc.nodes.iter().find(|n| n.name == "M1").unwrap().clone();
        node.id = NodeId(doc.allocate_id());
        node.name = "Periscope".into();
        node.part = "thorlabs:RS99".into();
        node.position = lab_core::glam::DVec3::new(100.0, -200.0, 0.0);
        let pid = node.id;
        doc.nodes.push(node);
        assert_ne!(tag(&doc, pid).as_deref(), Some("Cavity"), "a periscope is not a cavity");
        let svg = render_symbols(&doc, &catalog);
        assert_eq!(svg.matches("id=\"sym-cavity-open-150.0\"").count(), 1, "only the real cavity is drawn as one");
        assert!(!svg.contains("sym-cavity-open-90"), "no 90 mm cavity from the periscope's height");
    }

    #[test]
    fn the_2d_symbol_a_part_is_given_wins_over_the_automatic_one_and_survives_saving() {
        let (mut doc, _, catalog) = demo_with_cavity();
        let m1 = id_of(&doc, "M1");
        let count = |svg: &str, id: &str| svg.matches(&format!("<use href=\"#sym-{id}\"")).count();
        let auto = render_symbols(&doc, &catalog);
        let (mirrors, blocks) = (count(&auto, "mirror"), count(&auto, "block"));
        doc.node_mut(m1).unwrap().symbol_2d = Some("block".into());
        let picked = render_symbols(&doc, &catalog);
        assert_eq!((count(&picked, "mirror"), count(&picked, "block")), (mirrors - 1, blocks + 1), "M1 now draws as a block");
        // The choice is saved in the project and read back.
        let (loaded, _) = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(render_symbols(&loaded, &catalog), picked);
        // Automatic again, or a symbol id that does not exist: the automatic one.
        doc.node_mut(m1).unwrap().symbol_2d = Some("no-such-symbol".into());
        assert_eq!(render_symbols(&doc, &catalog), auto);
        doc.node_mut(m1).unwrap().symbol_2d = None;
        assert_eq!(render_symbols(&doc, &catalog), auto);
    }

    #[test]
    fn a_part_with_the_symbol_none_is_not_in_the_diagram() {
        let (mut doc, scene) = demo_scene();
        let m1 = id_of(&doc, "M1");
        let catalog = Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let draw = |doc: &Document, symbols| SvgScene::new(doc, &catalog, &trace).render(&SvgOptions { symbols, ..Default::default() });
        let lines = |r: &Rendered| r.svg.matches("<line ").count();
        let before = [true, false].map(|s| draw(&doc, s));
        doc.node_mut(m1).unwrap().symbol_2d = Some("none".into());
        let (loaded, _) = Document::from_json(&doc.to_json().unwrap()).unwrap();
        for (symbols, before) in [true, false].into_iter().zip(&before) {
            let r = draw(&loaded, symbols);
            assert!(before.svg.contains(">M1<") && !r.svg.contains(">M1<"), "no label");
            assert!(before.hits.iter().any(|h| h.id == m1));
            assert!(!r.hits.iter().any(|h| scene.optic_for(h.id) == m1), "neither the part nor what it stands on");
            assert_eq!(lines(&r), lines(before), "the beams stay");
            assert!(r.svg.contains(">M2<"), "the other tags keep their numbers");
        }
        // It is still listed, so its symbol can be put back.
        let hidden = SvgScene::new(&loaded, &catalog, &trace);
        assert!(hidden.is_none(m1) && hidden.optical_parts().any(|(id, ..)| id == m1));
        // A mount with a symbol of its own stays.
        let mount = scene.parts.iter().find(|p| p.holds == Some(m1)).unwrap().id;
        doc.node_mut(mount).unwrap().symbol_2d = Some("block".into());
        assert!(draw(&doc, true).hits.iter().any(|h| h.id == mount));
    }

    #[test]
    fn every_optical_library_part_gets_a_symbol() {
        let catalog = Catalog::load_builtin().0;
        let mut missing = Vec::new();
        for def in catalog.all().into_iter().filter(|d| !d.optical_ports.is_empty()) {
            let generator = match &def.geometry {
                Geometry::Parametric { generator, .. } => Some(generator.as_str()),
                Geometry::Mesh { .. } => None,
            };
            let kind = def.optical_ports.first().map(|p| p.kind.as_str());
            if symbol_for(&def.id, kind, generator, Some("convex")).is_none() {
                missing.push(format!("{} ({kind:?}, {generator:?})", def.id));
            }
        }
        assert!(missing.is_empty(), "optical parts without a symbol: {missing:?}");
    }

    #[test]
    fn symbols_keep_their_real_size_and_sit_at_the_port() {
        let (doc, scene) = demo_scene();
        let svg = symbols_svg(|_| {});
        // Real mm: every symbol is drawn at scale 1, whatever the footprint.
        for id in ["mirror", "lens-plano-convex", "plate-wave", "cube-pbs", "laser"] {
            assert_eq!(use_transform(&svg, id).2, 1.0, "{id} is not at real size");
        }
        // The origin is the port, so the beam passes through it: the mirror's beam ends on it.
        let m1 = id_of(&doc, "M1");
        let origin = scene.part_origin(m1).unwrap();
        let near = scene.beams.iter().flat_map(|b| [b.0, b.1]).map(|p| p.distance(origin)).fold(f64::MAX, f64::min);
        assert!(near < 3.0, "the beam is {near} mm from M1's port");
        assert!((use_transform(&svg, "mirror").0 - origin).length() < 0.01);
        // The part's own scale still works, from the port.
        let mut a = PartExport::new(m1);
        a.scale = 2.0;
        let big = scene.render(&SvgOptions { symbols: true, parts: vec![a], ..Default::default() }).svg;
        assert_eq!(use_transform(&big, "mirror").2, 2.0);
    }

    #[test]
    fn symbols_turn_with_the_part_not_with_the_y_axis() {
        let catalog = Catalog::load_builtin().0;
        let mut doc = lab_core::sample::demo_document();
        let render = |doc: &Document| {
            let trace = lab_optics::trace_document(doc, &|p| catalog.get(p).cloned());
            SvgScene::new(doc, &catalog, &trace).render(&SvgOptions { symbols: true, ..Default::default() }).svg
        };
        let before = use_transform(&render(&doc), "lens-plano-convex").1;
        let l1 = doc.nodes.iter_mut().find(|n| n.name == "L1 (f = 100 mm)").unwrap();
        l1.rotation = lab_core::glam::DQuat::from_rotation_z(0.5) * l1.rotation;
        let after = use_transform(&render(&doc), "lens-plano-convex").1;
        // A turn of +0.5 rad about +Z is a turn of -28.65 degrees on the y-down page.
        let turn = (after - before + 540.0).rem_euclid(360.0) - 180.0;
        assert!((turn + 28.648).abs() < 0.1, "the lens turned {turn} degrees");
    }

    #[test]
    fn tags_are_short_numbered_and_clear_of_each_other_and_the_beams() {
        let (doc, scene) = demo_scene();
        for (name, tag) in [("M1", "M1"), ("M2", "M2"), ("L1 (f = 100 mm)", "L1"), ("HWP", "HWP"), ("PBS", "PBS"), ("Laser (ECDL, 780 nm)", "Laser")] {
            assert_eq!(scene.part_tag(id_of(&doc, name)), Some(tag), "tag of {name}");
        }
        let r = scene.render(&SvgOptions { symbols: true, ..Default::default() });
        let boxes: Vec<(NodeId, (DVec2, DVec2))> = r.hits.iter().filter_map(|h| h.label.map(|l| (h.id, l))).collect();
        assert!(boxes.len() >= 7);
        for (i, (_, a)) in boxes.iter().enumerate() {
            for (_, b) in &boxes[i + 1..] {
                assert!(!overlap(*a, *b, 0.0), "two tags overlap");
            }
            for beam in &scene.beams {
                assert!(clip_line(beam.0, beam.1, a.0, a.1).is_none(), "a tag sits on a beam");
            }
        }
        // Outline mode places them too, and a dragged tag is an offset on top of the automatic spot.
        let m1 = id_of(&doc, "M1");
        let auto = r.hits.iter().find(|h| h.id == m1).unwrap().label.unwrap().0;
        let mut a = PartExport::new(m1);
        a.label_dx = 20.0;
        let dragged = scene.render(&SvgOptions { symbols: true, parts: vec![a], ..Default::default() });
        assert_eq!(dragged.hits.iter().find(|h| h.id == m1).unwrap().label.unwrap().0, auto + DVec2::new(20.0, 0.0));
    }

    #[test]
    fn unnamed_parts_get_numbered_tags() {
        assert_eq!(own_tag("M1"), Some("M1".into()));
        assert_eq!(own_tag("PBS"), Some("PBS".into()));
        assert_eq!(own_tag("L2 (f = 50 mm)"), Some("L2".into()));
        assert_eq!(own_tag("Laser (ECDL)"), None);
        assert_eq!(own_tag("Fibre coupler"), None);
        let sym = |id| crate::svg_symbols::symbol(id);
        assert_eq!(auto_tag(sym("mirror"), "mirror", "x"), ("M".into(), true));
        assert_eq!(auto_tag(sym("plate-wave"), "qwp", "x").0, "λ/4");
        assert_eq!(auto_tag(sym("detector-cam"), "detector", "x").0, "CCD");
        assert_eq!(auto_tag(None, "odd", "Strange part").0, "Strange");
    }

    #[test]
    fn themes_recolour_the_page_and_black_and_white_has_no_colour() {
        let light = symbols_svg(|_| {});
        let dark = symbols_svg(|o| o.theme = SvgTheme::Dark);
        let bw = symbols_svg(|o| o.theme = SvgTheme::BlackWhite);
        assert!(light.contains("fill=\"#ffffff\"/>") && !light.contains("#1e1f22"));
        assert!(dark.contains("<rect") && dark.contains("fill=\"#1e1f22\"") && dark.contains("color=\"#e6e6e6\""));
        assert_ne!(light.split("id=\"beams\"").nth(1), dark.split("id=\"beams\"").nth(1), "beams are lifted on dark");
        // Black and white: no tint, no colour beam, only ink and white.
        assert!(bw.match_indices("fill=\"#").all(|(i, _)| ["#ffffff", "#000000"].contains(&&bw[i + 6..i + 13])), "a colour fill is left in black and white");
        let beams = &bw[bw.find("id=\"beams\"").unwrap()..];
        assert!(beams.contains("stroke=\"#000000\"") && !beams.contains("#a30000"));
        assert!(bw.contains("color=\"#000000\"") && !bw.contains("#1e1f22"));
        assert!(light.contains("fill=\"#AAB4C3\"") && !bw.contains("#AAB4C3"), "light symbols carry their tints");
        assert!(light.contains("fill=\"#7394BB\"") && light.contains("fill=\"#1490F2\""), "mirrors and glass use the vivid palette");
    }

    #[test]
    fn black_and_white_tells_wavelengths_apart_by_dashes() {
        let (look_a, dash_a) = beam_look(780.0, 0, SvgTheme::BlackWhite);
        let (look_b, dash_b) = beam_look(532.0, 1, SvgTheme::BlackWhite);
        assert_eq!(look_a, look_b);
        assert!(dash_a.is_empty() && !dash_b.is_empty());
        assert_eq!(
            black_and_white("<rect fill=\"#1490F2\" fill-opacity=\"0.6\"/><g fill=\"none\"/><path stroke=\"#2764F4\" d=\"M0 0\"/>"),
            "<rect fill=\"#ffffff\" fill-opacity=\"0.6\"/><g fill=\"none\"/><path stroke=\"currentColor\" d=\"M0 0\"/>"
        );
    }

    #[test]
    fn crop_fits_the_page_to_the_optics() {
        let cropped = demo_scene().1.render(&SvgOptions { crop: true, ..Default::default() });
        let whole = demo_scene().1.render(&SvgOptions { crop: false, ..Default::default() });
        assert!(cropped.view_box[2] < whole.view_box[2] && cropped.view_box[3] < whole.view_box[3], "{:?} vs {:?}", cropped.view_box, whole.view_box);
        // Every optical part and every tag lies inside the cropped page.
        let [x, y, w, h] = cropped.view_box;
        for hit in &cropped.hits {
            for p in hit.outline.iter().chain(hit.label.iter().flat_map(|l| [&l.0, &l.1])) {
                assert!(p.x >= x && p.x <= x + w && p.y >= y && p.y <= y + h, "{p:?} is off the page");
            }
        }
        assert_eq!(cropped.fit, cropped.view_box);
    }

    #[test]
    fn arrows_are_off_by_default_and_beams_follow_moved_parts() {
        let (doc, scene) = demo_scene();
        let plain = scene.render(&SvgOptions { symbols: true, ..Default::default() }).svg;
        assert!(!plain.contains("id=\"arrows\""));
        let arrows = scene.render(&SvgOptions { symbols: true, arrows: true, ..Default::default() }).svg;
        assert!(arrows.contains("id=\"arrows\"") && arrows.matches("<path d=").count() > plain.matches("<path d=").count());
        let beams = |svg: &str| {
            let at = svg.find("id=\"beams\"").unwrap();
            svg[at..svg[at..].find("</g>").unwrap() + at].to_string()
        };
        let mut a = PartExport::new(id_of(&doc, "M1"));
        a.dx = 4.0;
        a.dy = -3.0;
        let moved = scene.render(&SvgOptions { symbols: true, parts: vec![a], ..Default::default() }).svg;
        // The 2D diagram keeps the beams on the parts: the ends on M1 move with it, nothing else.
        let (was, now) = (beams(&plain), beams(&moved));
        assert_ne!(was, now, "the beams follow M1");
        let changed = was.lines().zip(now.lines()).filter(|(a, b)| a != b).count();
        assert!(changed >= 1 && changed <= 3, "only the beams touching M1 move ({changed})");
        assert_eq!(was.lines().count(), now.lines().count());
    }

    #[test]
    fn diagram_labels_flip_notes_and_pages() {
        let (doc, scene) = demo_scene();
        let m1 = id_of(&doc, "M1");
        let base = scene.render(&SvgOptions { symbols: true, ..Default::default() });
        let with = |f: &dyn Fn(&mut PartExport)| {
            let mut a = PartExport::new(m1);
            f(&mut a);
            scene.render(&SvgOptions { symbols: true, parts: vec![a], ..Default::default() })
        };
        // A label override replaces the tag; Hidden drops it; a side puts it next to the part.
        let named = with(&|a| a.label = "Pump <1>".into());
        assert!(named.svg.contains(">Pump &lt;1&gt;<") && !named.svg.contains(">M1<"));
        assert!(!with(&|a| a.label_pos = LabelPos::Hidden).svg.contains(">M1<"));
        let hit = |r: &Rendered| r.hits.iter().find(|h| h.id == m1).unwrap().clone();
        let below = hit(&with(&|a| a.label_pos = LabelPos::Below));
        let (lo, hi) = box_of(&below.outline);
        let label = below.label.unwrap();
        assert!(label.0.y >= hi.y - 1e-6 && label.0.x < hi.x && label.1.x > lo.x, "the label sits under the part");
        // Flip mirrors the symbol.
        let flipped = with(&|a| a.flip = true);
        assert!(flipped.svg.contains("scale(1.0000 -1.0000)") && !base.svg.contains("scale(1.0000 -1.0000)"));
        // Notes are drawn and hit-tested; a dimension without text shows its length.
        let notes = vec![
            DiagramNote { kind: NoteKind::Text, x: 0.0, y: 0.0, text: "Hello".into(), ..Default::default() },
            DiagramNote { kind: NoteKind::Arrow, x: 0.0, y: 0.0, x2: 40.0, y2: 0.0, text: "in".into(), ..Default::default() },
            DiagramNote { kind: NoteKind::Dimension, x: 0.0, y: 50.0, x2: 120.0, y2: 50.0, ..Default::default() },
        ];
        let r = scene.render(&SvgOptions { notes, selected_notes: vec![1], ..Default::default() });
        assert!(r.svg.contains("id=\"notes\"") && r.svg.contains(">Hello<") && r.svg.contains(">120 mm<") && r.svg.contains("id=\"selected-notes\""));
        assert_eq!(r.notes.len(), 3);
        // A page shows its own area at its print scale.
        let mut e = SvgExport::default();
        e.pages.push(lab_core::model::DiagramPage { name: "Detail".into(), area: Some([0.0, 0.0, 200.0, 100.0]), scale: 2.0 });
        let paged = scene.render(&SvgOptions::from(&e));
        assert_eq!(paged.view_box, [0.0, 0.0, 200.0, 100.0]);
        assert!(paged.svg.contains("width=\"100mm\" height=\"50mm\""));
    }

    #[test]
    fn shapes_are_drawn_with_their_style() {
        let (_, scene) = demo_scene();
        let rect = DiagramNote { shape: NoteShape::Rect, x: 90.0, y: 60.0, x2: 10.0, y2: 20.0, text: "Lock".into(), color: "#1971c2".into(), fill: NoteFill::Light, dash: true, behind: true, ..Default::default() };
        let solid = DiagramNote { shape: NoteShape::Ellipse, x2: 40.0, y2: 20.0, text: "Hi".into(), color: "#ffe066".into(), fill: NoteFill::Solid, ..Default::default() };
        let evil = DiagramNote { shape: NoteShape::Line, x2: 40.0, color: "\"/><script>".into(), ..Default::default() };
        let draw = |theme| scene.render(&SvgOptions { theme, notes: vec![rect.clone(), solid.clone(), evil.clone()], selected_notes: vec![0], ..Default::default() });
        let r = draw(SvgTheme::Light);
        // Any two corners give the same box; behind means before the beams, in front after them.
        assert!(r.svg.contains("<rect x=\"10.0\" y=\"20.0\" width=\"80.0\" height=\"40.0\" fill=\"#1971c2\" fill-opacity=\"0.15\" stroke-dasharray="));
        let at = |s: &str| r.svg.find(s).unwrap_or_else(|| panic!("{s}"));
        assert!(at("notes-behind") < at("id=\"beams\"") && at("id=\"beams\"") < at("id=\"notes\""));
        assert!(r.svg.contains("fill=\"#111111\" stroke=\"none\">Hi<"), "dark text on a pale fill");
        assert!(!r.svg.contains("script"));
        assert_eq!(r.svg.matches("class=\"handle\"").count(), 4);
        assert_eq!((r.note_labels[0].is_some(), r.note_labels[2]), (true, None));
        // Black and white has no colour, and an unselected drawing no handles.
        assert!(!draw(SvgTheme::BlackWhite).svg.contains("#1971c2"));
        assert!(!scene.render(&SvgOptions { notes: vec![rect], ..Default::default() }).svg.contains("handle"));
    }

    /// Both edges of every beam drawn at its width, in the order of the beams.
    fn beam_edges(svg: &str) -> Vec<[Vec<DVec2>; 2]> {
        let at = svg.find("<g id=\"beams\"").unwrap();
        let body = &svg[at..];
        let body = &body[..body.find("\n</g>\n").unwrap()];
        body.split("fill-opacity=")
            .skip(1)
            .map(|g| {
                let d = g.split("d=\"").nth(1).unwrap().split('"').next().unwrap();
                let mut sides = d.split('M').skip(1).map(|side| {
                    side.split('L')
                        .map(|p| {
                            let v: Vec<f64> = p.split_whitespace().map(|n| n.parse().unwrap()).collect();
                            DVec2::new(v[0], v[1])
                        })
                        .collect()
                });
                [sides.next().unwrap(), sides.next().unwrap()]
            })
            .collect()
    }

    fn wide(ratio: f64) -> SvgOptions {
        SvgOptions { symbols: true, beam_style: BeamStyle::Width, beam_ratio: ratio, ..Default::default() }
    }

    /// Beams drawn thin: not one byte differs from before beams had a width and notes could be symbols.
    #[test]
    fn beams_as_lines_give_the_drawing_of_older_versions() {
        let hash = |svg: &str| svg.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        let old: SvgExport = serde_json::from_str(r#"{"arrows":true,"beam_style":"line"}"#).unwrap();
        // Of LabSetup 0.0.26. A change on purpose changes this number.
        assert_eq!(hash(&demo_svg(SvgOptions::from(&old))), 0x039b_b2b9_fe72_3669);
        let ratio = demo_svg(SvgOptions { beam_ratio: 50.0, arrows: true, ..Default::default() });
        assert_eq!(hash(&ratio), 0x039b_b2b9_fe72_3669, "the ratio counts only for beams at their width");
        assert!(!ratio.contains("beam-width"));
    }

    /// A beam along +X from its laser at the origin, in a document without parts.
    fn one_beam(q: (f64, f64), lm2: f64, length: f64) -> SvgScene {
        let catalog = Catalog::load_builtin().0;
        let demo = lab_core::sample::demo_document();
        let mut s = lab_optics::trace_document(&demo, &|p| catalog.get(p).cloned()).segments[0].clone();
        (s.start, s.end) = (DVec3::ZERO, DVec3::X * length);
        (s.q_start, s.lm2, s.hit, s.blocked) = (q, lm2, None, Some(NodeId(1)));
        SvgScene::new(&Document::new("beam"), &catalog, &Trace { segments: vec![s] })
    }

    #[test]
    fn a_beam_is_as_wide_as_its_diameter_times_the_ratio() {
        let (w0, lm2) = (0.2, 780e-6);
        let zr = std::f64::consts::PI * w0 * w0 / lm2;
        // The waist is 100 mm from the laser, the end one Rayleigh range after it.
        let scene = one_beam((-100.0, zr), lm2, 100.0 + zr);
        let r = scene.render(&wide(50.0));
        let [left, right] = &beam_edges(&r.svg)[0];
        let width = |x: f64| {
            let y = |side: &[DVec2]| side.iter().min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs())).unwrap().y;
            (y(left) - y(right)).abs()
        };
        assert!((width(100.0) - 2.0 * w0 * 50.0).abs() < 0.02, "{}", width(100.0));
        assert!((width(100.0 + zr) - 2.0 * w0 * 2f64.sqrt() * 50.0).abs() < 0.02, "{}", width(100.0 + zr));
        assert!(r.svg.contains(">Beam width ×50<") && !scene.render(&wide(1.0)).svg.contains("Beam width"));
        // Real size here is thinner than a line: it stays as wide as the line.
        let [left, right] = &beam_edges(&scene.render(&wide(1.0)).svg)[0];
        assert!((left[0].y - right[0].y).abs() >= 1.6 - 1e-9);
        // The page has room for it, and a ratio out of range is held.
        let (lo, hi) = box_of(left);
        assert!(r.view_box[1] < lo.y && r.view_box[1] + r.view_box[3] > hi.y);
        assert!(scene.render(&wide(f64::NAN)).svg.contains("×10<") && scene.render(&wide(1e9)).svg.contains("×200<"));
        let auto = r.auto_ratio.unwrap();
        assert!((1.0..=200.0).contains(&auto) && auto * 2.0 * w0 * 2f64.sqrt() <= 0.03 * (100.0 + zr) + 1e-9);
    }

    #[test]
    fn a_focus_is_drawn_where_the_calculation_has_it() {
        let catalog = Catalog::load_builtin().0;
        let mut doc = lab_core::sample::demo_document();
        // A short lens, so its focus comes before the next part.
        let l1 = id_of(&doc, "L1 (f = 100 mm)");
        doc.node_mut(l1).unwrap().params.insert("focal_length_mm".into(), lab_core::part::ParamValue::Number(25.0));
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let scene = SvgScene::new(&doc, &catalog, &trace);
        let edges = beam_edges(&scene.render(&wide(200.0)).svg);
        assert_eq!(edges.len(), trace.segments.len());
        let mut seen = 0;
        for (s, [left, right]) in trace.segments.iter().zip(&edges) {
            let Some((at, w)) = s.waist.filter(|(p, _)| p.distance(s.start) > 5.0 && p.distance(s.end) > 5.0) else { continue };
            let at = DVec2::new(at.x, -at.y);
            let near = |side: &[DVec2]| side.iter().map(|p| (p.distance(at) - w * 200.0).abs()).fold(f64::MAX, f64::min);
            assert!(near(left) < 0.02 && near(right) < 0.02, "no {w} mm waist at {at}");
            seen += 1;
        }
        assert!(seen > 0, "the demo's lens makes a focus");
        // Beams that go on from another one share its corners: no gap at the mirrors.
        let edges = beam_edges(&scene.render(&wide(20.0)).svg);
        let mut joined = 0;
        for (i, w) in scene.beam_widths.iter().enumerate() {
            let Some(p) = w.from else { continue };
            assert_eq!(trace.segments[p].end, trace.segments[i].start);
            // At a splitter the part that goes through decides how the beam before it ends.
            let dir = |i: usize| (scene.beams[i].1 - scene.beams[i].0).normalize();
            if scene.beam_widths.iter().enumerate().any(|(k, w)| w.from == Some(p) && dir(p).dot(dir(k)) > 0.5) {
                continue;
            }
            for corner in edges[p].iter().map(|side| *side.last().unwrap()) {
                assert!(edges[i].iter().any(|side| side[0].distance(corner) < 0.03), "a gap after beam {p}");
            }
            joined += 1;
        }
        assert!(joined >= 2, "the demo has mirrors");
    }

    /// Themes, stale beams, moved parts and beams into free space work at the beams' width too.
    #[test]
    fn wide_beams_keep_what_lines_have() {
        let (doc, scene) = demo_scene();
        let bw = scene.render(&SvgOptions { theme: SvgTheme::BlackWhite, ..wide(20.0) }).svg;
        assert!(bw.match_indices("fill=\"#").all(|(i, _)| ["#ffffff", "#000000"].contains(&&bw[i + 6..i + 13])));
        let laser = scene.beam_lasers[0];
        let stale = demo_scene().1.stale(&[laser]).render(&SvgOptions { dim_stale: true, ..wide(20.0) }).svg;
        assert!(stale.contains("<g opacity=\"0.35\"><path"));
        let mut m1 = PartExport::new(id_of(&doc, "M1"));
        m1.dx = 30.0;
        let (was, now) = (beam_edges(&scene.render(&wide(20.0)).svg), beam_edges(&scene.render(&SvgOptions { parts: vec![m1], ..wide(20.0) }).svg));
        assert!(was.len() == now.len() && was != now);
        // 5 m into the room: cut at the page, as wide as it is there.
        let mut open = one_beam((0.0, 200.0), 780e-6, 5000.0);
        open.beams[0].3 = true;
        open.beams.push((DVec2::ZERO, DVec2::new(300.0, 0.0), 780.0, false));
        open.beam_lasers.push(laser);
        open.beam_parts.push([None; 2]);
        open.beam_widths.push(BeamWidth { q: (0.0, 200.0), lm2: 780e-6, length: 300.0, from: None });
        open.outlines.push(vec![DVec2::new(0.0, -100.0), DVec2::new(300.0, -100.0), DVec2::new(300.0, 100.0), DVec2::new(0.0, 100.0)]);
        let r = open.render(&wide(20.0));
        let [left, right] = &beam_edges(&r.svg)[0];
        let (end, width) = (*left.last().unwrap(), left.last().unwrap().distance(*right.last().unwrap()));
        assert!(end.x < 400.0, "{end}");
        let want = 40.0 * radius((0.0, 200.0), 780e-6, end.x);
        assert!((width - want).abs() < 0.05, "{width} mm, not {want}");
    }

    #[test]
    fn labels_keep_clear_of_wide_beams() {
        let (_, scene) = demo_scene();
        let r = scene.render(&wide(10.0));
        let hits = |r: &Rendered| {
            let edges = beam_edges(&r.svg);
            r.hits.iter().filter_map(|h| h.label).filter(|(lo, hi)| edges.iter().any(|e| convex_overlap(&around(e), &[*lo, DVec2::new(hi.x, lo.y), *hi, DVec2::new(lo.x, hi.y)]))).count()
        };
        assert_eq!(hits(&r), 0);
    }

    fn free(symbol: &str, x: f64, y: f64) -> DiagramNote {
        DiagramNote { shape: NoteShape::Symbol, symbol: symbol.into(), x, y, x2: x, y2: y, ..Default::default() }
    }

    #[test]
    fn a_drawing_without_parts_fits_what_was_drawn() {
        let catalog = Catalog::load_builtin().0;
        let doc = lab_core::presets::default_document();
        let scene = SvgScene::new(&doc, &catalog, &Trace::default());
        let beam = DiagramNote { shape: NoteShape::Beam, x: 2000.0, y: 100.0, x2: 2300.0, y2: 100.0, wavelength: 532.0, text: "Pump".into(), ..Default::default() };
        let notes = vec![free("laser", 2000.0, 100.0), beam, free("mirror", 2300.0, 100.0)];
        let options = SvgOptions { notes: notes.clone(), arrows: true, holes: true, ..Default::default() };
        let r = scene.render(&options);
        let [x, y, w, h] = r.view_box;
        assert!(x > 1800.0 && x + w < 2500.0 && y > -100.0 && y + h < 300.0, "{:?}", r.view_box);
        assert!(!r.svg.contains("<path id=\"holes\"") && part_group(&r.svg, "platforms").matches("<path").count() == 0, "no table");
        for part in [">532 nm<", ">Pump<", "href=\"#sym-mirror\"", "id=\"arrows\"", "id=\"scale\""] {
            assert!(r.svg.contains(part), "no {part}");
        }
        // Behind the closed laser, whose back hides the beam.
        let at = |s: &str| r.svg.find(s).unwrap_or_else(|| panic!("{s}"));
        assert!(at("id=\"beams\"") < at("href=\"#back-laser\""));
        assert!(!r.svg.contains("Beam width"), "a beam drawn by hand is not calculated");
        // Its size is the one typed, whatever the ratio.
        let hand = |o: &SvgOptions| beam_edges(&scene.render(o).svg);
        assert_eq!(hand(&options), hand(&SvgOptions { beam_style: BeamStyle::Width, beam_ratio: 100.0, ..options.clone() }));
        assert!((hand(&options)[0][0][0].y - hand(&options)[0][1][0].y).abs() - 8.0 < 1e-9);
        // On screen the page does not jump when the first beam brings its wavelength.
        let screen = |notes: Vec<DiagramNote>| SvgScene::new(&Document::new("x"), &catalog, &Trace::default()).render(&SvgOptions { notes, aspect: Some(2.0), ..Default::default() }).view_box;
        let beam = DiagramNote { shape: NoteShape::Beam, x2: 100.0, ..Default::default() };
        assert_eq!(screen(Vec::new()), screen(vec![free("laser", 0.0, 0.0), beam]));
        // The table is there with nothing drawn, and when it is asked for.
        assert!(part_group(&scene.render(&SvgOptions::default()).svg, "platforms").contains("<path"));
        assert!(part_group(&scene.render(&SvgOptions { crop: false, ..options }).svg, "platforms").contains("<path"));
    }

    fn part_group<'a>(svg: &'a str, id: &str) -> &'a str {
        let at = svg.find(&format!("<g id=\"{id}\"")).unwrap();
        &svg[at..at + svg[at..].find("</g>").unwrap()]
    }

    #[test]
    fn a_blank_box_has_its_text_inside_and_other_symbols_below() {
        let scene = SvgScene::new(&Document::new("x"), &Catalog::load_builtin().0, &Trace::default());
        for (id, inside) in [("blank-box", true), ("circle-node", true), ("servo", false), ("summing-junction", false)] {
            for turn in [0.0, 45.0, 90.0, 180.0] {
                for theme in [SvgTheme::Light, SvgTheme::Dark, SvgTheme::BlackWhite] {
                    let n = DiagramNote { rotation: turn, flip: turn == 90.0, text: "Lock box".into(), ..free(id, 50.0, 60.0) };
                    let r = scene.render(&SvgOptions { theme, notes: vec![n.clone()], ..Default::default() });
                    let (lo, hi) = r.note_labels[0].unwrap();
                    let area = note_area(&n).unwrap();
                    assert_eq!(point_in_convex((lo + hi) / 2.0, &area), inside, "{id} at {turn}");
                    if id == "blank-box" && turn != 45.0 {
                        assert!([lo, hi].iter().all(|p| point_in_convex(*p, &area)), "the text leaves the box at {turn}");
                    }
                    // Level text in the page's ink, over the symbol.
                    let at = r.svg.find(&format!("fill=\"{}\" stroke=\"none\">Lock box<", palette(theme).ink)).expect("the text");
                    assert!(at > r.svg.find("<g id=\"symbols\"").unwrap());
                }
            }
        }
    }

    #[test]
    fn the_automatic_ratio_is_round_for_wide_and_thin_beams() {
        let (lm2, length) = (780e-6, 1000.0);
        let auto = |w0: f64| {
            let r = one_beam((0.0, std::f64::consts::PI * w0 * w0 / lm2), lm2, length).render(&wide(10.0));
            r.auto_ratio.unwrap()
        };
        // Diameters of 40, 12, 5, 2.5 and 1 mm on a page a metre wide: about 30 mm, never more.
        assert_eq!([20.0, 6.0, 2.5, 1.25, 0.5].map(auto), [1.0, 2.0, 5.0, 10.0, 20.0]);
        // Spreads to 10 mm by the end: what counts is where it is widest.
        assert_eq!(auto(0.05), 2.0);
    }

    #[test]
    fn words_in_a_mirrored_symbol_stay_readable() {
        for symbol in crate::svg_symbols::symbols().iter().filter(|s| s.inner.contains("label\"")) {
            assert!(symbol.inner.contains(WORDS), "{}", symbol.id);
            for (turn, want) in [(0.0, "scale(1 -1)"), (180.0, "scale(-1 1)"), (90.0, "scale(1 -1)")] {
                let out = readable(symbol.inner, turn);
                assert!(out.contains(want) && !out.contains("NaN") && !out.contains("inf"), "{} {turn}", symbol.id);
            }
        }
        // About the middle of the words: those of the laser are 8 mm high, around its axis.
        let laser = symbol_by_id("laser").unwrap();
        let moved = readable(laser.inner, 180.0);
        let at = moved.split("transform=\"translate(").nth(1).unwrap().split(' ').next().unwrap().parse::<f64>().unwrap();
        assert!((-90.0..-60.0).contains(&at), "{at}");
        // Only a mirrored symbol is drawn on its own.
        let scene = SvgScene::new(&Document::new("Sketch"), &Catalog::default(), &Trace::default());
        let draw = |flip| scene.render(&SvgOptions { notes: vec![DiagramNote { flip, ..free("laser", 0.0, 0.0) }], ..Default::default() }).svg;
        assert!(draw(false).contains("<use href=\"#sym-laser\"") && !draw(false).contains("scale(1 -1)"));
        assert!(!draw(true).contains("<use href=\"#sym-laser\"") && draw(true).contains("scale(1 -1)"));
    }

    #[test]
    fn a_symbol_nobody_knows_is_a_labelled_box() {
        let scene = SvgScene::new(&Document::new("x"), &Catalog::load_builtin().0, &Trace::default());
        let mut odd = free("warp<core", 10.0, 20.0);
        let draw = |n: &DiagramNote| scene.render(&SvgOptions { notes: vec![n.clone()], ..Default::default() });
        let r = draw(&odd);
        assert!(r.svg.contains("class=\"unknown\"") && r.svg.contains(">warp&lt;core<") && !r.svg.contains("<use"));
        assert!(r.notes[0].0.x <= -10.0 && r.notes[0].1.x >= 30.0, "it can be clicked");
        odd.text = "Core".into();
        odd.behind = true;
        assert!(draw(&odd).svg.contains(">Core<") && draw(&odd).svg.contains("class=\"unknown\""));
    }

    #[test]
    fn beams_by_hand_join_and_a_label_of_a_part_avoids_free_symbols() {
        let scene = SvgScene::new(&Document::new("x"), &Catalog::load_builtin().0, &Trace::default());
        let beam = |x: f64, y: f64, x2: f64, y2: f64| DiagramNote { shape: NoteShape::Beam, x, y, x2, y2, ..Default::default() };
        let e = beam_edges(&scene.render(&SvgOptions { notes: vec![beam(0.0, 0.0, 100.0, 0.0), beam(100.0, 0.0, 100.0, 100.0)], ..Default::default() }).svg);
        for corner in e[0].iter().map(|side| *side.last().unwrap()) {
            assert!(e[1].iter().any(|side| side[0].distance(corner) < 0.02));
        }
        let (doc, demo) = demo_scene();
        let m1 = id_of(&doc, "M1");
        let label = |notes| demo.render(&SvgOptions { symbols: true, notes, ..Default::default() }).hits.into_iter().find(|h| h.id == m1).unwrap().label.unwrap();
        let (lo, hi) = label(vec![]);
        let mid = (lo + hi) / 2.0;
        let moved = label(vec![free("cube-bs", mid.x, mid.y)]);
        assert!(!overlap(moved, (mid - DVec2::splat(12.0), mid + DVec2::splat(12.0)), 0.0));
    }
}
