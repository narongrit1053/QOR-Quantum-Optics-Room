//! Vector top-view export: platform outlines, the hole grid, part footprints and names, the beams
//! coloured by wavelength, a scale bar and a legend, as one SVG string. Pure: no GPU, no window.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use lab_catalog::Catalog;
use lab_core::glam::{DVec2, DVec3};
use lab_core::model::{Document, Shape};
use lab_core::part::{Geometry, PartDef};
use lab_optics::Trace;

/// What the SVG shows besides outlines and beams.
#[derive(Clone, Copy, Debug)]
pub struct SvgOptions {
    pub holes: bool,
    pub labels: bool,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self { holes: false, labels: true }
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

/// The top view of `doc` and its beam `trace` as an SVG (mm, +X right, +Y up the page).
pub fn top_view_svg(doc: &Document, catalog: &Catalog, trace: &Trace, options: SvgOptions) -> String {
    let flip = |p: DVec2| DVec2::new(p.x, -p.y);
    let mut outlines: Vec<Vec<DVec2>> = Vec::new();
    let mut holes: Vec<DVec2> = Vec::new();
    let mut parts: Vec<Vec<DVec2>> = Vec::new();
    let mut labels: Vec<(DVec2, String)> = Vec::new();
    let mut hole_r = 3.0;
    for platform in &doc.platforms {
        let Some((origin, rot)) = doc.platform_pose(platform.id) else { continue };
        let to_world = |p: DVec2| DVec2::from_angle(rot).rotate(p) + origin.truncate();
        if let Ok(path) = platform.outline_path() {
            outlines.push(path.points.iter().map(|p| flip(to_world(*p))).collect());
        }
        if options.holes
            && let Ok(set) = lab_core::compute_holes(platform)
        {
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
        if options.labels && def.is_some_and(|d| !d.optical_ports.is_empty()) {
            let centre = shape.iter().sum::<DVec2>() / shape.len() as f64;
            labels.push((centre, node.name.clone()));
        }
        parts.push(shape);
    }
    let (sources, _) = lab_optics::scene(doc, &|p| catalog.get(p).cloned());
    let wavelength: HashMap<_, _> = sources.iter().map(|s| (s.node, s.wavelength_nm)).collect();
    // (start, end, wavelength, ends in free space)
    let mut beam: Vec<(DVec2, DVec2, f64, bool)> = trace
        .segments
        .iter()
        .map(|s| {
            let open = s.hit.is_none() && s.blocked.is_none();
            (flip(s.start.truncate()), flip(s.end.truncate()), wavelength.get(&s.source).copied().unwrap_or(780.0), open)
        })
        .collect();

    // Bounds of the platforms, parts and beams that end on something; an open beam end (up to
    // thousands of mm) must not set the page size, so it is clipped to this box plus a margin.
    let bounds = |pts: &mut dyn Iterator<Item = DVec2>| pts.fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
    let drawn = outlines.iter().flatten().chain(parts.iter().flatten()).copied();
    let beam_pts = beam.iter().flat_map(|b| if b.3 { vec![b.0] } else { vec![b.0, b.1] });
    let (mut min, mut max) = bounds(&mut drawn.clone().chain(beam_pts));
    if min.x > max.x {
        (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
    }
    if drawn.clone().next().is_none() {
        // Nothing but beams: they are the drawing.
        (min, max) = bounds(&mut beam.iter().flat_map(|b| [b.0, b.1]));
        if min.x > max.x {
            (min, max) = (DVec2::splat(-500.0), DVec2::splat(500.0));
        }
    }
    let extent = (max - min).max_element().max(1.0);
    let margin = extent * 0.04;
    let (clip_lo, clip_hi) = (min - DVec2::splat(margin), max + DVec2::splat(margin));
    beam = beam
        .into_iter()
        .filter_map(|(a, b, nm, open)| if open { clip_line(a, b, clip_lo, clip_hi).map(|(a, b)| (a, b, nm, open)) } else { Some((a, b, nm, open)) })
        .collect();
    let (font, stroke) = (extent / 70.0, extent / 900.0);
    let legend: BTreeMap<u64, f64> = beam.iter().map(|b| (b.2.round() as u64, b.2)).collect();
    let header = font * (3.5 + legend.len() as f64 * 1.6);
    let footer = font * 4.0;
    let (x0, y0) = (min.x - margin, min.y - margin - header);
    let (w, h) = (max.x - min.x + 2.0 * margin, max.y - min.y + 2.0 * margin + header + footer);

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
    let _ = writeln!(svg, "<g id=\"platforms\" fill=\"#f3f3f3\" stroke=\"#333333\" stroke-width=\"{:.2}\">", stroke * 2.0);
    for o in &outlines {
        let _ = writeln!(svg, "<path d=\"{}\"/>", poly(o));
    }
    let _ = writeln!(svg, "</g>");
    if !holes.is_empty() {
        let mut d = String::new();
        for p in &holes {
            let _ = write!(d, "M {:.1} {:.1} a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 a {hole_r:.2} {hole_r:.2} 0 1 0 {:.2} 0 ", p.x - hole_r, p.y, 2.0 * hole_r, -2.0 * hole_r);
        }
        let _ = writeln!(svg, "<path id=\"holes\" d=\"{d}\" fill=\"none\" stroke=\"#bbbbbb\" stroke-width=\"{stroke:.2}\"/>");
    }
    let _ = writeln!(svg, "<g id=\"parts\" fill=\"#d8dde6\" fill-opacity=\"0.8\" stroke=\"#555555\" stroke-width=\"{stroke:.2}\">");
    for p in &parts {
        let _ = writeln!(svg, "<path d=\"{}\"/>", poly(p));
    }
    let _ = writeln!(svg, "</g>");
    let _ = writeln!(svg, "<g id=\"beams\" fill=\"none\" stroke-width=\"{:.2}\" stroke-linecap=\"round\">", stroke * 2.5);
    for (a, b, nm, _) in &beam {
        let _ = writeln!(svg, "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\"/>", a.x, a.y, b.x, b.y, wavelength_color(*nm));
    }
    let _ = writeln!(svg, "</g>");
    if !labels.is_empty() {
        let _ = writeln!(svg, "<g id=\"labels\" font-size=\"{font:.1}\" fill=\"#111111\" text-anchor=\"middle\">");
        for (at, name) in &labels {
            let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\">{}</text>", at.x, at.y - font * 0.8, escape(name));
        }
        let _ = writeln!(svg, "</g>");
    }
    // Title and legend above the drawing; scale bar below it.
    let _ = writeln!(svg, "<g id=\"legend\" font-size=\"{font:.1}\" fill=\"#111111\">");
    let _ = writeln!(svg, "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{:.1}\" font-weight=\"bold\">{}</text>", min.x, y0 + font * 2.0, font * 1.4, escape(&doc.name));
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
    svg.push_str("</svg>\n");
    svg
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
        assert!(demo_svg(SvgOptions { holes: true, labels: false }).contains("id=\"holes\""));
        assert!(!demo_svg(SvgOptions { holes: false, labels: false }).contains("id=\"labels\""));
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
}
