//! DXF outline import for custom platforms: a small hand-written reader for the ASCII DXF entities
//! that carry a 2D outline (LWPOLYLINE, POLYLINE, LINE, ARC, CIRCLE). The largest closed loop is the
//! platform outline; loops inside it become exclusion zones. Units come from `$INSUNITS`.

use std::collections::HashMap;
use std::f64::consts::TAU;

use lab_core::glam::DVec2;
use lab_core::holes::{ExclusionZone, HoleGrid, ZoneShape};
use lab_core::limits::{MAX_ZONES, OUTLINE_MAX_CORNERS, OUTLINE_MIN_EDGE};
use lab_core::model::{Document, Platform, PlatformId, PlatformKind};
use lab_core::outline::{Outline, OutlineCorner};
use lab_core::presets::{PRESETS, platform_from_preset};
use lab_core::Command;

/// Points are joined into one chain when their ends are this close (mm).
const JOIN_MM: f64 = 0.05;
/// Largest distance between an arc and its chords (mm).
const ARC_TOL_MM: f64 = 0.1;
/// A loop whose points all lie this close (relative) to one radius is a circle zone.
const ROUND: f64 = 0.02;

/// What a DXF file holds: the outline (centred on its bounding box) and the zones inside it, in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub corners: Vec<DVec2>,
    pub zones: Vec<ExclusionZone>,
    pub size: DVec2,
    /// Things the user should know: loops left out, points dropped, units assumed.
    pub notes: Vec<String>,
}

/// One drawn piece: a polyline (arcs already flattened) and whether it closes on itself.
struct Piece {
    points: Vec<DVec2>,
    closed: bool,
}

fn pairs(text: &str) -> Vec<(i32, String)> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        if let Ok(code) = code.trim().parse() {
            out.push((code, value.trim().to_string()));
        }
    }
    out
}

fn num(v: &str) -> f64 {
    v.parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(0.0)
}

/// Points of an arc about `c` from angle `a0` to `a1` (radians, counter-clockwise), ends included.
fn arc(c: DVec2, r: f64, a0: f64, a1: f64) -> Vec<DVec2> {
    if !r.is_finite() || r <= 1e-9 || !c.is_finite() || !a0.is_finite() || !a1.is_finite() {
        return Vec::new();
    }
    let sweep = (a1 - a0).rem_euclid(TAU);
    let sweep = if sweep == 0.0 { TAU } else { sweep };
    // Chord error r(1 - cos(step/2)) <= ARC_TOL_MM.
    let step = 2.0 * (1.0 - (ARC_TOL_MM / r.max(ARC_TOL_MM)).min(1.0)).acos();
    let n = (sweep / step.max(0.02)).ceil().clamp(1.0, 2048.0) as usize;
    (0..=n).map(|i| c + DVec2::from_angle(a0 + sweep * i as f64 / n as f64) * r).collect()
}

/// The points from `a` to `b` of a polyline segment with `bulge` = tan(angle / 4); `a` is not repeated.
fn bulge_segment(a: DVec2, b: DVec2, bulge: f64) -> Vec<DVec2> {
    if !bulge.is_finite() || !a.is_finite() || !b.is_finite() || bulge.abs() < 1e-9 || a.distance(b) < 1e-12 {
        return vec![b];
    }
    let chord = b - a;
    let theta = 4.0 * bulge.atan();
    let radius = chord.length() / (2.0 * (theta / 2.0).sin().abs());
    if !radius.is_finite() || radius <= 1e-9 || chord.length_squared() < 1e-18 {
        return vec![b];
    }
    let mid = (a + b) / 2.0;
    let height = radius * (theta / 2.0).cos();
    // Positive bulge bends right of a CCW segment; centre lies on +chord.perp() for minor arcs (cos > 0).
    let side = if bulge > 0.0 { 1.0 } else { -1.0 };
    let centre = mid + chord.perp().normalize() * height * side;
    let (a0, a1) = ((a - centre).to_angle(), (b - centre).to_angle());
    let mut pts = if bulge > 0.0 { arc(centre, radius, a0, a1) } else { let mut p = arc(centre, radius, a1, a0); p.reverse(); p };
    if pts.len() < 2 {
        return vec![b];
    }
    pts.remove(0);
    pts
}

/// The pieces (already scaled to mm) and reader notes of a DXF text.
fn read(text: &str) -> Result<(Vec<Piece>, Vec<String>), String> {
    if text.contains('\0') {
        return Err("This is not an ASCII DXF file (binary DXF is not supported).".into());
    }
    let all = pairs(text);
    if !all.iter().any(|(c, v)| *c == 0 && v == "SECTION") {
        return Err("This is not an ASCII DXF file (binary DXF is not supported).".into());
    }
    let mut notes = Vec::new();
    let mut scale = 1.0;
    if let Some(i) = all.iter().position(|(c, v)| *c == 9 && v == "$INSUNITS") {
        let units = all[i + 1..]
            .iter()
            .take_while(|(c, _)| *c != 9 && *c != 0)
            .find(|(c, _)| *c == 70)
            .map_or(0, |(_, v)| num(v) as i32);
        scale = match units {
            0 | 4 => 1.0,
            1 => 25.4,
            2 => 304.8,
            5 => 10.0,
            6 => 1000.0,
            3 => return Err("The DXF units are miles; use mm, cm, m, inch or feet.".into()),
            u => return Err(format!("The DXF units (code {u}) are not supported; use mm, cm, m, inch or feet.")),
        };
        if units == 0 {
            notes.push("The DXF has no units; read as millimetres.".into());
        }
    } else {
        notes.push("The DXF has no $INSUNITS; read as millimetres.".into());
    }
    // Entities: groups starting at a code-0 pair between `(0, SECTION) (2, ENTITIES)` and `ENDSEC`.
    let start = all
        .windows(2)
        .position(|w| w[0].0 == 0 && w[0].1 == "SECTION" && w[1].0 == 2 && w[1].1 == "ENTITIES")
        .ok_or("The DXF has no ENTITIES section.")?
        + 1;
    let end = all[start + 1..].iter().position(|(c, v)| *c == 0 && v == "ENDSEC").map_or(all.len(), |e| start + 1 + e);
    let mut groups: Vec<(String, Vec<(i32, String)>)> = Vec::new();
    for (code, value) in &all[start + 1..end] {
        if *code == 0 {
            groups.push((value.clone(), Vec::new()));
        } else if let Some(g) = groups.last_mut() {
            g.1.push((*code, value.clone()));
        }
    }
    let first = |g: &[(i32, String)], code: i32| g.iter().find(|(c, _)| *c == code).map_or(0.0, |(_, v)| num(v));
    // The extrusion direction (codes 210, 220, 230) of an ARC or CIRCLE: true for (0, 0, -1), the
    // only tilted case read; any other non-vertical direction is read as flat, with a note.
    let facing_down = |g: &[(i32, String)], notes: &mut Vec<String>| {
        let n = [first(g, 210), first(g, 220), if g.iter().any(|(c, _)| *c == 230) { first(g, 230) } else { 1.0 }];
        if n[0].abs() < 1e-6 && n[1].abs() < 1e-6 {
            return n[2] < 0.0;
        }
        let msg = "An arc or circle has a tilted extrusion direction; it was read as flat.";
        if !notes.iter().any(|m| m == msg) {
            notes.push(msg.into());
        }
        false
    };
    let mut pieces = Vec::new();
    let mut k = 0;
    while k < groups.len() {
        let (kind, g) = (&groups[k].0, &groups[k].1);
        k += 1;
        match kind.as_str() {
            "LINE" => {
                let (a, b) = (DVec2::new(first(g, 10), first(g, 20)) * scale, DVec2::new(first(g, 11), first(g, 21)) * scale);
                if a.is_finite() && b.is_finite() {
                    pieces.push(Piece { points: vec![a, b], closed: false });
                }
            }
            "ARC" => {
                let mut c = DVec2::new(first(g, 10), first(g, 20)) * scale;
                let r = first(g, 40) * scale;
                let (mut a0, mut a1) = (first(g, 50).to_radians(), first(g, 51).to_radians());
                if facing_down(g, &mut notes) {
                    // Extrusion (0,0,-1): the entity's X axis runs against the drawing's. Mirror X:
                    // a point at angle t lands at pi - t, so the sweep a0..a1 becomes pi-a1..pi-a0.
                    (c.x, a0, a1) = (-c.x, std::f64::consts::PI - a1, std::f64::consts::PI - a0);
                }
                let points = arc(c, r, a0, a1);
                if points.len() >= 2 {
                    pieces.push(Piece { points, closed: false });
                }
            }
            "CIRCLE" => {
                let mut c = DVec2::new(first(g, 10), first(g, 20)) * scale;
                if facing_down(g, &mut notes) {
                    c.x = -c.x;
                }
                let r = first(g, 40) * scale;
                let mut points = arc(c, r, 0.0, TAU);
                if points.len() >= 4 {
                    points.pop();
                    pieces.push(Piece { points, closed: true });
                }
            }
            "LWPOLYLINE" => {
                let closed = first(g, 70) as i32 & 1 == 1;
                let mut verts: Vec<(DVec2, f64)> = Vec::new();
                for (code, v) in g {
                    match code {
                        10 => verts.push((DVec2::new(num(v) * scale, 0.0), 0.0)),
                        20 => {
                            if let Some(l) = verts.last_mut() {
                                l.0.y = num(v) * scale;
                            }
                        }
                        42 => {
                            if let Some(l) = verts.last_mut() {
                                l.1 = num(v);
                            }
                        }
                        _ => {}
                    }
                }
                verts.retain(|(p, b)| p.is_finite() && b.is_finite());
                pieces.push(polyline(&verts, closed));
            }
            "POLYLINE" => {
                let closed = first(g, 70) as i32 & 1 == 1;
                let mut verts = Vec::new();
                while k < groups.len() && groups[k].0 != "SEQEND" {
                    if groups[k].0 == "VERTEX" {
                        let v = &groups[k].1;
                        let p = DVec2::new(first(v, 10), first(v, 20)) * scale;
                        let b = first(v, 42);
                        if p.is_finite() && b.is_finite() {
                            verts.push((p, b));
                        }
                    }
                    k += 1;
                }
                pieces.push(polyline(&verts, closed));
            }
            _ => {}
        }
    }
    Ok((pieces, notes))
}

fn polyline(verts: &[(DVec2, f64)], closed: bool) -> Piece {
    let Some(&(first, _)) = verts.first() else { return Piece { points: Vec::new(), closed } };
    let mut points = vec![first];
    for (i, &(a, bulge)) in verts.iter().enumerate() {
        let next = match verts.get(i + 1) {
            Some(&(b, _)) => b,
            None if closed => first,
            None => break,
        };
        points.extend(bulge_segment(a, next, bulge));
    }
    if closed && points.len() > 1 && points.last().is_some_and(|l| l.distance(first) < 1e-9) {
        points.pop();
    }
    Piece { points, closed }
}

/// Joins open pieces end to end into closed loops; open chains that do not close are returned apart.
/// Chain ends are looked up in a hash map of grid cells `JOIN_MM` wide, so joining is linear in
/// the number of pieces, not quadratic.
fn loops(pieces: Vec<Piece>) -> (Vec<Vec<DVec2>>, usize) {
    let (mut done, mut pool): (Vec<Vec<DVec2>>, Vec<Option<Vec<DVec2>>>) = (Vec::new(), Vec::new());
    for p in pieces {
        match (p.closed, p.points.len()) {
            (_, n) if n < 2 => {}
            (true, n) if n >= 3 => done.push(p.points),
            _ => pool.push(Some(p.points)),
        }
    }
    let cell = |p: DVec2| ((p.x / JOIN_MM).floor() as i64, (p.y / JOIN_MM).floor() as i64);
    // Cell -> (piece, true when it is the piece's last point). Taken pieces are skipped on lookup.
    let mut ends: HashMap<(i64, i64), Vec<(usize, bool)>> = HashMap::new();
    for (i, o) in pool.iter().enumerate() {
        let o = o.as_ref().unwrap();
        ends.entry(cell(o[0])).or_default().push((i, false));
        ends.entry(cell(*o.last().unwrap())).or_default().push((i, true));
    }
    let mut dangling = 0;
    for first in (0..pool.len()).rev() {
        let Some(mut chain) = pool[first].take() else { continue };
        loop {
            if chain.len() >= 3 && chain[0].distance(*chain.last().unwrap()) < JOIN_MM {
                chain.pop();
                done.push(chain);
                break;
            }
            let end = *chain.last().unwrap();
            let (cx, cy) = cell(end);
            let found = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy))).find_map(|c| {
                ends.get(&c)?.iter().find_map(|&(i, at_end)| {
                    let o = pool[i].as_ref()?;
                    let p = if at_end { *o.last().unwrap() } else { o[0] };
                    (p.distance(end) < JOIN_MM).then_some((i, at_end))
                })
            });
            let Some((i, flip)) = found else {
                dangling += 1;
                break;
            };
            let mut next = pool[i].take().unwrap();
            if flip {
                next.reverse();
            }
            chain.extend(next.into_iter().skip(1));
        }
    }
    (done, dangling)
}

fn area(p: &[DVec2]) -> f64 {
    if p.len() < 3 {
        return 0.0;
    }
    p.iter().enumerate().map(|(i, a)| a.perp_dot(p[(i + 1) % p.len()])).sum::<f64>() / 2.0
}

fn contains(poly: &[DVec2], p: DVec2) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    for (i, a) in poly.iter().enumerate() {
        let b = poly[(i + 1) % poly.len()];
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

/// Drops repeated and collinear points, then thins the loop (growing tolerance)
/// until it fits the platform corner limit.
fn simplify(mut p: Vec<DVec2>) -> Vec<DVec2> {
    if p.len() < 3 {
        return p;
    }
    let mut tol = 0.01_f64;
    loop {
        if !tol.is_finite() || tol > 1e9 {
            p.truncate(OUTLINE_MAX_CORNERS);
            return p;
        }
        let n = p.len();
        let keep: Vec<DVec2> = (0..n)
            .filter(|&i| {
                let (a, b, c) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n]);
                b.distance(a) >= OUTLINE_MIN_EDGE && (c - a).perp_dot(b - a).abs() / (c - a).length().max(1e-12) > tol
            })
            .map(|i| p[i])
            .collect();
        if keep.len() == p.len() && keep.len() <= OUTLINE_MAX_CORNERS {
            return keep;
        }
        if keep.len() < 3 {
            if p.len() <= OUTLINE_MAX_CORNERS {
                return p;
            }
            let step = (p.len() / OUTLINE_MAX_CORNERS).max(1);
            return p.into_iter().step_by(step).take(OUTLINE_MAX_CORNERS).collect();
        }
        p = keep;
        tol *= 1.5;
    }
}

/// Reads the DXF `text` into an outline and zones.
pub fn parse(text: &str) -> Result<Imported, String> {
    let (pieces, mut notes) = read(text)?;
    let (mut found, dangling) = loops(pieces);
    found.retain(|l| l.len() >= 3 && l.iter().all(|p| p.is_finite()));
    if dangling > 0 {
        notes.push(format!("{dangling} open line chain(s) did not close and were left out."));
    }
    found.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()));
    let Some(outer) = found.first().cloned() else {
        return Err("No closed outline found: draw it as a closed polyline, or lines and arcs that join end to end.".into());
    };
    let (lo, hi) = lab_geom::bounds(&outer);
    let centre = (lo + hi) / 2.0;
    let mut corners: Vec<DVec2> = simplify(outer.iter().map(|p| *p - centre).collect());
    if area(&corners) < 0.0 {
        corners.reverse();
    }
    let poly = Outline::Polygon { corners: corners.iter().map(|&point| OutlineCorner::sharp(point)).collect() };
    poly.validate().map_err(|e| e.to_string())?;
    let mut zones = Vec::new();
    let mut skipped = 0;
    for inner in &found[1..] {
        if inner.len() < 3 {
            continue;
        }
        let mid = inner.iter().sum::<DVec2>() / inner.len() as f64;
        if !contains(&outer, mid) || zones.len() >= MAX_ZONES {
            skipped += 1;
            continue;
        }
        let (ilo, ihi) = lab_geom::bounds(inner);
        let c = (ilo + ihi) / 2.0 - centre;
        let radii: Vec<f64> = inner.iter().map(|p| p.distance(mid)).collect();
        let mean = radii.iter().sum::<f64>() / radii.len() as f64;
        if !mean.is_finite() || mean <= 1e-6 || (ihi - ilo).x <= 1e-3 || (ihi - ilo).y <= 1e-3 {
            continue;
        }
        let shape = if inner.len() >= 8 && radii.iter().all(|r| (r - mean).abs() <= ROUND * mean) {
            ZoneShape::Circle { center: mid - centre, radius: mean }
        } else {
            ZoneShape::Rect { center: c, size: ihi - ilo }
        };
        zones.push(ExclusionZone { name: format!("Cut-out {}", zones.len() + 1), shape });
    }
    if skipped > 0 {
        notes.push(format!("{skipped} loop(s) outside the outline or past the {MAX_ZONES}-zone limit were left out."));
    }
    Ok(Imported { corners, zones, size: hi - lo, notes })
}

/// The command that adds the imported outline as a new custom platform named `name`.
pub fn add_platform(doc: &Document, imported: &Imported, name: &str) -> Command {
    let preset = PRESETS.iter().find(|p| p.id == "custom").expect("the custom preset exists");
    let id = PlatformId(doc.next_free_id());
    let mut p: Platform = platform_from_preset(doc, preset, id, None);
    p.kind = PlatformKind::Custom;
    if !name.is_empty() {
        p.name = name.chars().take(lab_core::limits::NAME_MAX_CHARS).collect();
    }
    p.outline = Outline::Polygon { corners: imported.corners.iter().map(|&point| OutlineCorner { point, radius: 0.0 }).collect() };
    let grid = p.hole_grid.get_or_insert_with(HoleGrid::metric);
    grid.exclusions = imported.zones.clone();
    p.position = lab_core::presets::free_position(doc, &p);
    Command::AddPlatform { platform: Box::new(p), index: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DXF text from `(code, value)` pairs.
    fn dxf(units: Option<i32>, entities: &[(i32, &str)]) -> String {
        let mut s = String::from("0\nSECTION\n2\nHEADER\n");
        if let Some(u) = units {
            s += &format!("9\n$INSUNITS\n70\n{u}\n");
        }
        s += "0\nENDSEC\n0\nSECTION\n2\nENTITIES\n";
        for (c, v) in entities {
            s += &format!("{c}\n{v}\n");
        }
        s + "0\nENDSEC\n0\nEOF\n"
    }

    fn rect_lw(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(i32, String)> {
        let mut e = vec![(0, "LWPOLYLINE".to_string()), (90, "4".into()), (70, "1".into())];
        for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
            e.push((10, x.to_string()));
            e.push((20, y.to_string()));
        }
        e
    }

    fn text(units: Option<i32>, parts: &[Vec<(i32, String)>]) -> String {
        let flat: Vec<(i32, String)> = parts.iter().flatten().cloned().collect();
        let refs: Vec<(i32, &str)> = flat.iter().map(|(c, v)| (*c, v.as_str())).collect();
        dxf(units, &refs)
    }

    #[test]
    fn lwpolyline_rectangle_in_millimetres() {
        let i = parse(&text(Some(4), &[rect_lw(0.0, 0.0, 600.0, 300.0)])).unwrap();
        assert_eq!(i.corners.len(), 4);
        assert_eq!(i.size, DVec2::new(600.0, 300.0));
        let (lo, hi) = lab_geom::bounds(&i.corners);
        assert_eq!((lo, hi), (DVec2::new(-300.0, -150.0), DVec2::new(300.0, 150.0)));
        assert!(area(&i.corners) > 0.0 && i.zones.is_empty());
    }

    #[test]
    fn inches_are_converted_and_unitless_files_are_noted() {
        let i = parse(&text(Some(1), &[rect_lw(0.0, 0.0, 12.0, 6.0)])).unwrap();
        assert!((i.size.x - 304.8).abs() < 1e-9 && (i.size.y - 152.4).abs() < 1e-9);
        let i = parse(&text(None, &[rect_lw(0.0, 0.0, 100.0, 100.0)])).unwrap();
        assert!(i.notes.iter().any(|n| n.contains("millimetres")));
    }

    #[test]
    fn lines_and_arcs_join_into_one_closed_outline() {
        // A 200 x 100 stadium: two lines and two half-circle arcs.
        let e: Vec<(i32, &str)> = vec![
            (0, "LINE"), (10, "0"), (20, "0"), (11, "100"), (21, "0"),
            (0, "ARC"), (10, "100"), (20, "50"), (40, "50"), (50, "270"), (51, "90"),
            (0, "LINE"), (10, "100"), (20, "100"), (11, "0"), (21, "100"),
            (0, "ARC"), (10, "0"), (20, "50"), (40, "50"), (50, "90"), (51, "270"),
        ];
        let i = parse(&dxf(Some(4), &e)).unwrap();
        assert!((i.size.x - 200.0).abs() < 0.2 && (i.size.y - 100.0).abs() < 0.2, "{:?}", i.size);
        assert!(i.corners.len() > 8 && i.corners.len() <= OUTLINE_MAX_CORNERS);
        assert!(i.notes.iter().all(|n| !n.contains("open")));
    }

    #[test]
    fn bulge_makes_a_round_end() {
        // A closed polyline whose bottom edge bulges outwards by a half circle (bulge 1).
        let e = vec![
            (0, "LWPOLYLINE"), (90, "4"), (70, "1"),
            (10, "0"), (20, "0"), (42, "1"),
            (10, "100"), (20, "0"),
            (10, "100"), (20, "100"),
            (10, "0"), (20, "100"),
        ];
        let i = parse(&dxf(Some(4), &e)).unwrap();
        assert!(i.size.y > 140.0, "the bulge adds height: {:?}", i.size);
    }

    #[test]
    fn inner_loops_become_zones() {
        let circle = vec![(0, "CIRCLE".to_string()), (10, "300".into()), (20, "150".into()), (40, "40".into())];
        let i = parse(&text(Some(4), &[rect_lw(0.0, 0.0, 600.0, 300.0), circle, rect_lw(50.0, 50.0, 100.0, 80.0)])).unwrap();
        assert_eq!(i.zones.len(), 2, "{:?}", i.zones);
        assert!(i.zones.iter().any(|z| matches!(z.shape, ZoneShape::Circle { radius, center } if (radius - 40.0).abs() < 0.1 && center.length() < 0.1)));
        assert!(i.zones.iter().any(|z| matches!(z.shape, ZoneShape::Rect { size, .. } if (size - DVec2::new(50.0, 30.0)).length() < 1e-9)));
    }

    #[test]
    fn old_style_polyline_with_vertices() {
        let mut e = vec![(0, "POLYLINE".to_string()), (70, "1".into())];
        for (x, y) in [(0.0, 0.0), (400.0, 0.0), (400.0, 200.0), (0.0, 200.0)] {
            e.extend([(0, "VERTEX".to_string()), (10, x.to_string()), (20, y.to_string())]);
        }
        e.push((0, "SEQEND".to_string()));
        let i = parse(&text(Some(4), &[e])).unwrap();
        assert_eq!(i.corners.len(), 4);
    }

    #[test]
    fn bad_files_say_why() {
        assert!(parse("hello").unwrap_err().contains("ASCII DXF"));
        assert!(parse(&dxf(Some(4), &[(0, "LINE"), (10, "0"), (20, "0"), (11, "10"), (21, "0")])).unwrap_err().contains("closed"));
        assert!(parse(&text(Some(3), &[rect_lw(0.0, 0.0, 1.0, 1.0)])).unwrap_err().contains("miles"));
    }

    #[test]
    fn a_dense_outline_is_thinned_to_the_corner_limit() {
        // A circle of 500 points.
        let mut e = vec![(0, "LWPOLYLINE".to_string()), (90, "500".into()), (70, "1".into())];
        for k in 0..500 {
            let a = TAU * k as f64 / 500.0;
            e.extend([(10, (300.0 * a.cos()).to_string()), (20, (300.0 * a.sin()).to_string())]);
        }
        let i = parse(&text(Some(4), &[e])).unwrap();
        assert!(i.corners.len() <= OUTLINE_MAX_CORNERS, "{}", i.corners.len());
    }

    #[test]
    fn the_command_adds_a_valid_custom_platform() {
        let i = parse(&text(Some(4), &[rect_lw(0.0, 0.0, 600.0, 300.0), rect_lw(100.0, 100.0, 150.0, 150.0)])).unwrap();
        let mut doc = Document::new("t");
        add_platform(&doc, &i, "Plate").apply(&mut doc).unwrap();
        let p = &doc.platforms[0];
        assert_eq!((p.name.as_str(), p.kind), ("Plate", PlatformKind::Custom));
        assert_eq!(p.hole_grid.as_ref().unwrap().exclusions.len(), 1);
    }

    #[test]
    fn dxf_fixtures_parse_and_validate_in_document() {
        let rect = parse(include_str!("testdata/rect_mm.dxf")).unwrap();
        assert_eq!(rect.size, DVec2::new(600.0, 450.0));
        let stadium = parse(include_str!("testdata/stadium_inch.dxf")).unwrap();
        assert!((stadium.size.x - 14.0 * 25.4).abs() < 0.5 && (stadium.size.y - 4.0 * 25.4).abs() < 0.5, "{:?}", stadium.size);
        let plate = parse(include_str!("testdata/plate_with_cutout.dxf")).unwrap();
        assert_eq!(plate.size, DVec2::new(800.0, 600.0));
        assert_eq!(plate.zones.len(), 1);
        for (name, imp) in [("Rect", rect), ("Stadium", stadium), ("Plate", plate)] {
            let mut doc = Document::new("dxf");
            add_platform(&doc, &imp, name).apply(&mut doc).unwrap();
            assert!(doc.validate().is_ok(), "{name}: {:?}", doc.validate());
        }
    }

    #[test]
    fn minor_positive_and_negative_bulges_curve_in_expected_directions() {
        // Minor positive bulge bows outward (negative Y on the bottom edge (0,0)->(100,0)).
        let pos = bulge_segment(DVec2::ZERO, DVec2::new(100.0, 0.0), 0.5);
        assert!(pos.iter().all(|p| p.y <= 1e-9) && pos.iter().any(|p| p.y < -20.0), "{pos:?}");
        // Minor negative bulge bows inward (positive Y).
        let neg = bulge_segment(DVec2::ZERO, DVec2::new(100.0, 0.0), -0.5);
        assert!(neg.iter().all(|p| p.y >= -1e-9) && neg.iter().any(|p| p.y > 20.0), "{neg:?}");
    }

    #[test]
    fn inch_gaps_above_join_tolerance_do_not_falsely_join() {
        // 0.02 in = 0.508 mm > JOIN_MM (0.05 mm); only closes if scaled BEFORE loops().
        let e: Vec<(i32, &str)> = vec![
            (0, "LINE"), (10, "0"), (20, "0"), (11, "10"), (21, "0"),
            (0, "LINE"), (10, "10.02"), (20, "0"), (11, "10"), (21, "5"),
            (0, "LINE"), (10, "10"), (20, "5"), (11, "0"), (21, "0"),
        ];
        assert!(parse(&dxf(Some(1), &e)).is_err());
    }

    #[test]
    fn corrupt_and_degenerate_dxf_inputs_never_panic() {
        for bad in [
            "",
            "\0\0SECTION\0ENTITIES",
            "0\nSECTION\n2\nENTITIES\n0\nARC\n10\nNaN\n20\n0\n40\n0\n50\n0\n51\n90\n0\nENDSEC",
            "0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n70\n1\n10\ninf\n20\n0\n42\n1e12\n10\n10\n20\n0\n10\n10\n20\n10\n0\nENDSEC",
            "0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n70\n1\n10",
            &text(Some(4), &[vec![
                (0, "LWPOLYLINE".into()), (70, "1".into()),
                (10, "0".into()), (20, "0".into()),
                (10, "200".into()), (20, "200".into()),
                (10, "200".into()), (20, "0".into()),
                (10, "0".into()), (20, "200".into()),
            ]]),
        ] {
            let _ = parse(bad);
        }
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(i32, String)> {
        [(0, "LINE".to_string()), (10, x0.to_string()), (20, y0.to_string()), (11, x1.to_string()), (21, y1.to_string())].into()
    }

    fn arc_ent(cx: f64, cy: f64, r: f64, a0: f64, a1: f64, extrusion_down: bool) -> Vec<(i32, String)> {
        let mut e: Vec<(i32, String)> = vec![
            (0, "ARC".into()),
            (10, cx.to_string()),
            (20, cy.to_string()),
            (40, r.to_string()),
            (50, a0.to_string()),
            (51, a1.to_string()),
        ];
        if extrusion_down {
            e.extend([(210, "0".into()), (220, "0".into()), (230, "-1".into())]);
        }
        e
    }

    #[test]
    fn an_arc_extruded_down_is_mirrored_in_x() {
        // A half disc drawn on the back side: OCS centre (50, 0) is (-50, 0) in the drawing, and the
        // arc 0..180 runs from (-150, 0) over the top to (50, 0), closed by one line.
        let flipped = parse(&text(Some(4), &[arc_ent(50.0, 0.0, 100.0, 0.0, 180.0, true), line(-150.0, 0.0, 50.0, 0.0)])).unwrap();
        assert!((flipped.size.x - 200.0).abs() < 0.5 && (flipped.size.y - 100.0).abs() < 0.5, "{:?}", flipped.size);
        // Without the extrusion the arc ends at (150, 0) and (-50, 0): the line does not close it.
        assert!(parse(&text(Some(4), &[arc_ent(50.0, 0.0, 100.0, 0.0, 180.0, false), line(-150.0, 0.0, 50.0, 0.0)])).is_err());
        // A quarter arc 0..90 extruded down is the quarter 90..180 drawn flat.
        let down = parse(&text(Some(4), &[arc_ent(0.0, 0.0, 100.0, 0.0, 90.0, true), line(0.0, 100.0, 0.0, 0.0), line(0.0, 0.0, -100.0, 0.0)])).unwrap();
        let flat = parse(&text(Some(4), &[arc_ent(0.0, 0.0, 100.0, 90.0, 180.0, false), line(0.0, 100.0, 0.0, 0.0), line(0.0, 0.0, -100.0, 0.0)])).unwrap();
        assert!((down.size - flat.size).length() < 1e-6 && down.corners.len() == flat.corners.len(), "{:?} {:?}", down.size, flat.size);
    }

    #[test]
    fn a_circle_extruded_down_is_mirrored_in_x_and_tilted_ones_are_noted() {
        let mut circle: Vec<(i32, String)> = vec![(0, "CIRCLE".into()), (10, "40".into()), (20, "0".into()), (40, "10".into())];
        circle.extend([(210, "0".into()), (220, "0".into()), (230, "-1".into())]);
        let (pieces, notes) = read(&text(Some(4), &[circle.clone()])).unwrap();
        assert!(notes.iter().all(|n| !n.contains("tilted")));
        let (lo, hi) = lab_geom::bounds(&pieces[0].points);
        assert!(((lo.x + hi.x) / 2.0 + 40.0).abs() < 0.5, "centre x {}", (lo.x + hi.x) / 2.0);
        circle[4] = (210, "0.6".into());
        circle[6] = (230, "0.8".into());
        let (pieces, notes) = read(&text(Some(4), &[circle])).unwrap();
        assert!(notes.iter().any(|n| n.contains("tilted")), "{notes:?}");
        let (lo, hi) = lab_geom::bounds(&pieces[0].points);
        assert!(((lo.x + hi.x) / 2.0 - 40.0).abs() < 0.5);
    }

    #[test]
    fn many_shuffled_pieces_join_into_one_loop() {
        let n = 20_000usize;
        let at = |i: usize| DVec2::from_angle(TAU * (i % n) as f64 / n as f64) * 500.0;
        // Pieces in a scrambled order, every third one reversed.
        let pieces: Vec<Piece> = (0..n)
            .map(|k| {
                let i = (k * 7919) % n;
                let mut points = vec![at(i), at(i + 1)];
                if k % 3 == 0 {
                    points.reverse();
                }
                Piece { points, closed: false }
            })
            .collect();
        let (done, dangling) = loops(pieces);
        assert_eq!((done.len(), dangling), (1, 0));
        assert_eq!(done[0].len(), n);
    }
}
