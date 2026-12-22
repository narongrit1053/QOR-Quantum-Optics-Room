//! Answers the read commands as JSON, without touching the document. Millimetres and degrees.

use std::path::PathBuf;

use lab_core::{Attach, HoleRef, Node, NodeId, Parent, PlatformId};
use serde_json::{json, Value};

use super::features::node_features;
use crate::beam_paths;
use crate::preflight::{Issue, Kind};
use crate::svg_symbols::{choice_name, symbol_choices};
use super::protocol::{ErrorCode, LiveError, ReadRequest};
use super::resolve::{quat_to_euler_deg, Ctx};

pub struct StatusInfo {
    pub version: String,
    pub title: String,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub undo_label: Option<String>,
    /// "3d", "top", "split" or "2d".
    pub view: String,
    /// `{"node": id}`, `{"platform": id}`, "room" or null, and the other selected nodes.
    pub selection: Value,
}

fn err(code: ErrorCode, message: impl Into<String>) -> LiveError {
    LiveError::new(code, message)
}

/// Same spelling as `ParentArg`: `"room"`, `{"platform":1}`, `{"node":5}`.
fn parent_json(p: &Parent) -> Value {
    match p {
        Parent::Room => json!("room"),
        Parent::Platform(id) => json!({"platform": id.0}),
        Parent::Node(id) => json!({"node": id.0}),
    }
}

fn attach_name(a: &Attach) -> &'static str {
    match a {
        Attach::Free => "free",
        Attach::Hole { .. } => "hole",
        Attach::Mate { .. } => "mate",
        Attach::Constrained { .. } => "constrained",
        Attach::Joint(_) => "joint",
    }
}

fn list_item(n: &Node, ctx: &Ctx) -> Value {
    let (vendor, number) =
        ctx.catalog.get(&n.part).map_or((String::new(), n.part.clone()), |d| (d.vendor.clone(), d.part_number.clone()));
    json!({
        "id": n.id.0, "name": n.name, "part": n.part, "vendor": vendor, "part_number": number,
        "parent": parent_json(&n.parent), "attach": attach_name(&n.attach),
        "position": [n.position.x, n.position.y, n.position.z],
        "rotation": quat_to_euler_deg(n.rotation), "locked": n.locked,
        "symbol_2d": choice_name(n.symbol_2d.as_deref()),
    })
}

fn holes(platform: u64, ctx: &Ctx) -> Result<Value, LiveError> {
    let id = PlatformId(platform);
    ctx.doc.platform(id).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {platform}")))?;
    let hs = (ctx.holes)(id).ok_or_else(|| err(ErrorCode::NotFound, format!("platform {platform} has no hole grid")))?;
    let last = HoleRef { col: hs.cols.saturating_sub(1), row: hs.rows.saturating_sub(1) };
    let occupied: Vec<Value> = ctx
        .doc
        .nodes
        .iter()
        .filter(|n| n.parent == Parent::Platform(id))
        .filter_map(|n| match &n.attach {
            Attach::Hole { hole } => hs.label(*hole).map(|l| json!({"hole": l.to_string(), "node": n.id.0})),
            _ => None,
        })
        .collect();
    Ok(json!({
        "pitch": [hs.pitch.x, hs.pitch.y],
        "first": HoleRef { col: 0, row: 0 }.to_string(),
        "last": last.to_string(),
        "thread_radius": hs.thread_radius,
        "occupied": occupied,
    }))
}

pub fn read(req: &ReadRequest, ctx: &Ctx, status: &StatusInfo) -> Result<Value, LiveError> {
    Ok(match req {
        ReadRequest::Status => json!({
            "version": status.version, "title": status.title, "path": status.path,
            "dirty": status.dirty, "undo": status.undo_label, "view": status.view, "selection": status.selection,
            "beams_out_of_date": lasers(ctx.stale),
        }),
        ReadRequest::List { platform } => Value::Array(
            ctx.doc
                .nodes
                .iter()
                .filter(|n| platform.is_none_or(|p| ctx.doc.root_platform(n.id) == Some(PlatformId(p))))
                .map(|n| list_item(n, ctx))
                .collect(),
        ),
        ReadRequest::Platforms => Value::Array(
            ctx.doc
                .platforms
                .iter()
                .map(|p| {
                    let (lo, hi) = p.outline.bounds();
                    json!({
                        "id": p.id.0, "name": p.name, "kind": p.kind, "top_height": p.top_height,
                        "bounds": [[lo.x, lo.y], [hi.x, hi.y]], "hole_grid": p.hole_grid.is_some(),
                        "position": [p.position.x, p.position.y], "rotation": p.rotation_z.to_degrees(),
                        "zones": p.hole_grid.iter().flat_map(|g| &g.exclusions).enumerate().map(|(i, z)| zone_json(i, z)).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        ),
        ReadRequest::Holes { platform } => holes(*platform, ctx)?,
        ReadRequest::Part { id } => {
            let d = ctx.catalog.get(id).ok_or_else(|| err(ErrorCode::NotFound, format!("no part {id} in the catalog")))?;
            let connectors: Vec<Value> =
                d.connectors.iter().map(|c| json!({"name": c.name, "kind": c.kind, "frame": c.frame})).collect();
            json!({
                "id": d.id, "name": d.name, "vendor": d.vendor, "part_number": d.part_number,
                "category": d.category, "connectors": connectors,
            })
        }
        ReadRequest::Catalog { search, limit } => Value::Array(
            ctx.catalog
                .search(search, limit.unwrap_or(50))
                .into_iter()
                .map(|d| json!({"id": d.id, "vendor": d.vendor, "part_number": d.part_number, "name": d.name}))
                .collect(),
        ),
        ReadRequest::Features { node } => {
            let n = ctx.doc.node(NodeId(*node)).ok_or_else(|| err(ErrorCode::NotFound, format!("no node {node}")))?;
            let d = ctx.catalog.get(&n.part).ok_or_else(|| {
                err(ErrorCode::NotFound, format!("part {} of node {node} is not in the catalog", n.part))
            })?;
            Value::Array(
                node_features(n, d, ctx.features)
                    .into_iter()
                    .map(|f| json!({"id": f.id, "source": f.source, "description": f.description, "feature": f.feature}))
                    .collect(),
            )
        }
        ReadRequest::Beams => Value::Array(
            ctx.trace
                .segments
                .iter()
                .map(|s| {
                    let pol = s.polarization();
                    json!({
                        "start": [s.start.x, s.start.y, s.start.z], "end": [s.end.x, s.end.y, s.end.z],
                        "hits": s.hit.as_ref().map(|(n, _)| n.0), "radius": [s.w_start, s.w_end],
                        "source": s.source.0, "out_of_date": ctx.stale.contains(&s.source),
                        "power": s.power, "polarization": pol.label(),
                        "azimuth_deg": pol.azimuth_deg, "ellipticity_deg": pol.ellipticity_deg,
                    })
                })
                .collect(),
        ),
        ReadRequest::Bundles => Value::Array(
            ctx.bundles
                .iter()
                .map(|b| {
                    let parts: Vec<&str> = b.nodes.iter().map(|n| n.part.as_str()).collect();
                    json!({"name": b.name, "group": b.group, "anchor": parts.first(), "parts": parts})
                })
                .collect(),
        ),
        ReadRequest::Snapshot { .. } => return Err(err(ErrorCode::BadRequest, "snapshot is handled by the app")),
        // Mesh collisions live in the viewport, so the app answers with `problems`.
        ReadRequest::Problems { .. } => return Err(err(ErrorCode::BadRequest, "problems is handled by the app")),
        ReadRequest::Measure { a, b } => {
            let (a, b) = (end(ctx, a)?, end(ctx, b)?);
            let d = b - a;
            json!({"distance": d.length(), "dx": d.x, "dy": d.y, "dz": d.z, "a": [a.x, a.y, a.z], "b": [b.x, b.y, b.z]})
        }
        ReadRequest::Presets => Value::Array(
            lab_core::presets::PRESETS
                .iter()
                .map(|p| json!({"preset": p.id, "label": p.label, "kind": p.kind, "size": [p.size.0, p.size.1]}))
                .chain([json!({"preset": "raised-bb", "label": "Raised breadboard (needs on: a platform)"})])
                .collect(),
        ),
        ReadRequest::Symbols => json!(symbol_choices()),
        ReadRequest::BeamPaths => beam_paths(ctx),
        ReadRequest::BeamProfile { path, node, samples } => beam_profile(ctx, path.as_deref(), *node, *samples)?,
        ReadRequest::BeamAt { point, path, z } => beam_at(ctx, *point, path.as_deref(), *z)?,
        ReadRequest::BeamPins => Value::Array(
            ctx.doc
                .beam_pins
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mut v = spot_json(ctx, p.at);
                    v["pin"] = json!(i + 1);
                    v["name"] = json!(p.name);
                    v
                })
                .collect(),
        ),
    })
}

/// The Problems panel `rows` (in its order) as JSON, only `kind` (a [`Kind::key`]) and/or the rows
/// involving `node` when given; `note` is the panel's footer note (beams hidden or stale).
pub fn problems(doc: &lab_core::Document, rows: &[Issue], note: &str, kind: Option<&str>, node: Option<u64>) -> Result<Value, LiveError> {
    if let Some(n) = node
        && doc.node(NodeId(n)).is_none()
    {
        return Err(err(ErrorCode::NotFound, format!("no node {n}")));
    }
    if let Some(k) = kind
        && !Kind::ALL.iter().any(|x| x.key() == k)
    {
        let keys: Vec<&str> = Kind::ALL.iter().map(|x| x.key()).collect();
        return Err(err(ErrorCode::BadRequest, format!("unknown kind '{k}', expected one of {}", keys.join(", "))));
    }
    let rows: Vec<Value> = rows
        .iter()
        .filter(|i| kind.is_none_or(|k| i.kind.key() == k))
        .filter(|i| node.is_none_or(|n| i.nodes.contains(&NodeId(n))))
        .map(|i| {
            let mut v = json!({
                "kind": i.kind.key(), "label": i.kind.label(),
                "severity": if i.kind.is_note() { "note" } else { "problem" },
                "message": i.message, "nodes": i.nodes.iter().map(|n| n.0).collect::<Vec<_>>(),
            });
            if let Some(p) = i.point {
                v["point"] = json!([p.x, p.y, p.z]);
            }
            v
        })
        .collect();
    Ok(json!({"rows": rows, "note": note}))
}

/// Zone `i` as the agent numbers it (1 = first), platform-local mm.
pub fn zone_json(i: usize, z: &lab_core::holes::ExclusionZone) -> Value {
    match z.shape {
        lab_core::ZoneShape::Rect { center, size } => {
            json!({"zone": i + 1, "name": z.name, "shape": "rect", "center": [center.x, center.y], "size": [size.x, size.y]})
        }
        lab_core::ZoneShape::Circle { center, radius } => {
            json!({"zone": i + 1, "name": z.name, "shape": "circle", "center": [center.x, center.y], "radius": radius})
        }
    }
}

/// A measure end in the room frame: a part's origin, as the Measure tool snaps, or a point.
fn end(ctx: &Ctx, e: &super::protocol::MeasureEnd) -> Result<lab_core::glam::DVec3, LiveError> {
    match e {
        super::protocol::MeasureEnd::Point(p) => Ok((*p).into()),
        super::protocol::MeasureEnd::Node(n) => {
            ctx.doc.node_room_pos(NodeId(*n)).ok_or_else(|| err(ErrorCode::NotFound, format!("no node {n}")))
        }
    }
}

fn ports(ctx: &Ctx) -> Vec<lab_optics::Port> {
    lab_optics::scene(ctx.doc, &|p| ctx.catalog.get(p).cloned()).1
}

fn lasers(ids: &[NodeId]) -> Vec<u64> {
    ids.iter().map(|n| n.0).collect()
}

/// The Beam profile dock's path menu, every row, with all branches open.
fn beam_paths(ctx: &Ctx) -> Value {
    let rows = beam_paths::rows(ctx.doc, ctx.trace, &ports(ctx), &Default::default());
    let kind = |k: beam_paths::RowKind| match k {
        beam_paths::RowKind::Source => "source",
        beam_paths::RowKind::Branch => "branch",
        beam_paths::RowKind::Leaf => "end",
    };
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut v = json!({"level": r.level, "kind": kind(r.kind), "text": r.text, "detail": r.detail, "source": r.source.0});
            if r.kind == beam_paths::RowKind::Leaf {
                v["path"] = json!(r.key);
                v["weak"] = json!(r.weak);
            }
            v
        })
        .collect();
    json!({"rows": rows, "truncated": beam_paths::paths(ctx.trace).len() >= beam_paths::MAX_PATHS, "out_of_date": lasers(ctx.stale)})
}

/// The path with key `path`, else the strongest path through `node`, else the first path.
pub fn path_segs(ctx: &Ctx, path: Option<&str>, node: Option<u64>) -> Result<Vec<usize>, LiveError> {
    let trace = ctx.trace;
    if let Some(k) = path {
        return beam_paths::paths(trace)
            .into_iter()
            .find(|p| beam_paths::key(trace, p) == k)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no beam path '{k}'; read beam_paths for the keys")));
    }
    if let Some(n) = node {
        let i = trace
            .segments
            .iter()
            .position(|s| s.hit.as_ref().is_some_and(|(h, _)| h.0 == n))
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no beam reaches node {n}")))?;
        return Ok(beam_paths::strongest_through(trace, i));
    }
    beam_paths::paths(trace).into_iter().next().ok_or_else(|| err(ErrorCode::NotFound, "there are no beams"))
}

pub fn view(ctx: &Ctx, segs: &[usize]) -> Result<beam_paths::PathView, LiveError> {
    beam_paths::view(ctx.doc, ctx.trace, &ports(ctx), segs).ok_or_else(|| err(ErrorCode::NotFound, "the path is empty"))
}

fn optic_json(o: &beam_paths::Optic) -> Value {
    json!({
        "z": o.z, "node": o.node.0, "label": o.label, "kind": o.kind.map(|k| format!("{k:?}")),
        "aperture": o.aperture, "diameter": o.diameter, "fill": o.fill(),
    })
}

/// The caustic of one path, as the Beam profile dock draws it.
fn beam_profile(ctx: &Ctx, path: Option<&str>, node: Option<u64>, samples: Option<usize>) -> Result<Value, LiveError> {
    let v = view(ctx, &path_segs(ctx, path, node)?)?;
    let n = samples.unwrap_or(50).clamp(2, 500);
    let step = (v.points.len() as f64 / n as f64).max(1.0);
    let mut points: Vec<[f64; 2]> = (0..n.min(v.points.len())).map(|k| v.points[(k as f64 * step) as usize]).map(|(z, w)| [z, w]).collect();
    if let Some(&(z, w)) = v.points.last()
        && points.last() != Some(&[z, w])
    {
        points.push([z, w]);
    }
    Ok(json!({
        "path": v.key, "title": v.title, "source": v.source.0, "out_of_date": ctx.stale.contains(&v.source), "length": v.length, "wavelength_nm": v.wavelength_nm,
        "waists": v.waists.iter().map(|w| json!({"z": w.z, "w0": w.w0, "zr": w.zr})).collect::<Vec<_>>(),
        "optics": v.optics.iter().map(optic_json).collect::<Vec<_>>(),
        "tightest": v.tightest().map(optic_json),
        "power": v.power.iter().map(|p| json!({"from": p.z0, "to": p.z1, "share": p.share, "polarization": p.pol})).collect::<Vec<_>>(),
        "other_outputs": v.stubs.iter().map(|s| json!({"z": s.z, "text": s.text, "path": s.key})).collect::<Vec<_>>(),
        "passes": v.passes,
        "samples": points,
    }))
}

/// What the Beam Camera shows at `at`, or `on_beam: false`.
fn spot_json(ctx: &Ctx, at: lab_core::glam::DVec3) -> Value {
    let point = [at.x, at.y, at.z];
    let Some(s) = crate::beam_camera::spot_at(ctx.trace, at) else { return json!({"at": point, "on_beam": false}) };
    let height = crate::profile::beam_height(ctx.doc, ctx.trace, at);
    json!({
        "at": point, "on_beam": true, "source": s.source.0, "out_of_date": ctx.stale.contains(&s.source), "distance": s.distance, "diameter": 2.0 * s.wx,
        "peak": s.peak, "power": s.power, "wavelength_nm": s.wavelength_nm, "passes": s.passes,
        "height": height.as_ref().map(|h| h.0), "table": height.map(|h| h.1),
    })
}

/// The beam at a world point, or at distance `z` along a path (with curvature and pass).
fn beam_at(ctx: &Ctx, point: Option<[f64; 3]>, path: Option<&str>, z: Option<f64>) -> Result<Value, LiveError> {
    match (point, path, z) {
        (Some(p), None, None) => {
            let v = spot_json(ctx, p.into());
            if v["on_beam"] == false {
                let tol = lab_optics::PROBE_TOL_MM;
                return Err(err(ErrorCode::NotFound, format!("no beam within {tol} mm of that point")));
            }
            Ok(v)
        }
        (None, Some(k), Some(z)) => {
            let v = view(ctx, &path_segs(ctx, Some(k), None)?)?;
            let r = beam_paths::reading(ctx.trace, &v, z)
                .ok_or_else(|| err(ErrorCode::NotFound, format!("z {z} mm is off the path (0 to {:.1} mm)", v.length)))?;
            let mut out = spot_json(ctx, r.at);
            out["z"] = json!(z);
            out["distance"] = json!(z);
            out["diameter"] = json!(2.0 * r.w);
            out["power"] = json!(r.share);
            out["pass"] = json!(r.pass);
            out["curvature"] = if r.r.is_finite() { json!(r.r) } else { Value::Null };
            Ok(out)
        }
        _ => Err(err(ErrorCode::BadRequest, "beam_at needs point [x,y,z], or path and z")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::features::FeatureLookup;
    use lab_catalog::Catalog;
    use lab_core::glam::{DQuat, DVec3};
    use lab_core::part::{Feature, PartDef};
    use lab_core::{Command, Document, HoleSet};
    use std::rc::Rc;

    struct NoFeatures;
    impl FeatureLookup for NoFeatures {
        fn detected(&self, _: &Node, _: &PartDef) -> Vec<Feature> {
            vec![]
        }
    }

    fn status() -> StatusInfo {
        StatusInfo {
            version: "1".into(),
            title: "T".into(),
            path: None,
            dirty: true,
            undo_label: Some("Agent: x".into()),
            view: "3d".into(),
            selection: Value::Null,
        }
    }

    struct World {
        doc: Document,
        catalog: Catalog,
        holes: Rc<HoleSet>,
        trace: lab_optics::Trace,
        stale: Vec<NodeId>,
    }

    impl World {
        fn new() -> Self {
            let doc = lab_core::sample::demo_document();
            let holes = Rc::new(lab_core::compute_holes(&doc.platforms[0]).unwrap());
            World { doc, catalog: Catalog::load_builtin().0, holes, trace: Default::default(), stale: Vec::new() }
        }
        fn read(&self, req: ReadRequest) -> Result<Value, LiveError> {
            let holes = |_: PlatformId| Some(self.holes.clone());
            let ctx = Ctx { doc: &self.doc, catalog: &self.catalog, holes: &holes, features: &NoFeatures, trace: &self.trace, stale: &self.stale, bundles: &[] };
            read(&req, &ctx, &status())
        }
        fn table(&self) -> u64 {
            self.doc.platforms[0].id.0
        }
    }

    #[test]
    fn status_shape() {
        let v = World::new().read(ReadRequest::Status).unwrap();
        assert_eq!(
            v,
            json!({"version": "1", "title": "T", "path": null, "dirty": true, "undo": "Agent: x", "view": "3d", "selection": null, "beams_out_of_date": []})
        );
    }

    #[test]
    fn list_has_every_node() {
        let w = World::new();
        let v = w.read(ReadRequest::List { platform: None }).unwrap();
        let items = v.as_array().unwrap();
        assert_eq!(items.len(), w.doc.nodes.len());
        assert_eq!(items[0]["id"], w.doc.nodes[0].id.0);
        for k in ["name", "part", "vendor", "part_number", "parent", "attach", "position", "rotation", "locked"] {
            assert!(items[0].get(k).is_some(), "missing {k}");
        }
        assert_eq!(items[0]["rotation"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn symbols_are_listed_and_list_shows_the_choice() {
        let mut w = World::new();
        let names = w.read(ReadRequest::Symbols).unwrap();
        assert_eq!(names[0], "Auto");
        assert!(names.as_array().unwrap().len() > 30);
        let choice = |w: &World| w.read(ReadRequest::List { platform: None }).unwrap()[0]["symbol_2d"].clone();
        assert_eq!(choice(&w), "Auto");
        let block = crate::svg_symbols::symbol("block").unwrap();
        w.doc.nodes[0].symbol_2d = Some(block.id.clone());
        assert_eq!(choice(&w), block.name.as_str());
        w.doc.nodes[0].symbol_2d = Some("none".into());
        assert_eq!(choice(&w), "None");
        w.doc.nodes[0].symbol_2d = Some("no-such-symbol".into());
        assert_eq!(choice(&w), "Auto", "an unknown id draws the automatic symbol");
    }

    #[test]
    fn list_filters_by_platform() {
        let w = World::new();
        let all = w.read(ReadRequest::List { platform: None }).unwrap().as_array().unwrap().len();
        let on = w.read(ReadRequest::List { platform: Some(w.table()) }).unwrap();
        let want = w.doc.nodes_on(w.doc.platforms[0].id).count();
        assert_eq!(on.as_array().unwrap().len(), want);
        assert!(want > 0 && want <= all);
        assert!(w.read(ReadRequest::List { platform: Some(9999) }).unwrap().as_array().unwrap().is_empty());
    }

    #[test]
    fn platforms_shape() {
        let w = World::new();
        let v = w.read(ReadRequest::Platforms).unwrap();
        let p = &v[0];
        assert_eq!(p["id"], w.table());
        assert_eq!(p["hole_grid"], true);
        assert_eq!(p["bounds"].as_array().unwrap().len(), 2);
        assert!(p["kind"].is_string() && p["top_height"].is_number());
    }

    #[test]
    fn holes_reports_occupied() {
        let mut w = World::new();
        let part = w.catalog.all()[0].id.clone();
        let idx = w.holes.index_of("C14".parse().unwrap());
        let id = w.doc.next_free_id();
        let table = w.doc.platforms[0].id;
        let node = crate::live::resolve::new_part_node(
            &w.catalog,
            &part,
            id,
            Parent::Platform(table),
            Attach::Hole { hole: idx },
            DVec3::ZERO,
            DQuat::IDENTITY,
        )
        .unwrap();
        Command::AddNode { node, index: None }.apply(&mut w.doc).unwrap();
        let v = w.read(ReadRequest::Holes { platform: w.table() }).unwrap();
        assert_eq!(v["first"], "A1");
        assert_eq!(v["occupied"], json!([{"hole": "C14", "node": id}]));
        assert_eq!(v["pitch"], json!([w.holes.pitch.x, w.holes.pitch.y]));
        assert!(v["last"].as_str().unwrap().len() >= 2);
        assert_eq!(w.read(ReadRequest::Holes { platform: 9999 }).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn part_unknown_is_not_found() {
        let w = World::new();
        assert_eq!(w.read(ReadRequest::Part { id: "nope:none".into() }).unwrap_err().code, ErrorCode::NotFound);
        let id = w.catalog.all().into_iter().find(|d| !d.connectors.is_empty()).unwrap().id.clone();
        let v = w.read(ReadRequest::Part { id: id.clone() }).unwrap();
        assert_eq!(v["id"], id);
        let c = &v["connectors"][0];
        assert!(c["name"].is_string() && c["frame"]["origin"].is_array() && c["frame"]["z"].is_array());
    }

    #[test]
    fn catalog_respects_limit() {
        let w = World::new();
        let v = w.read(ReadRequest::Catalog { search: String::new(), limit: Some(3) }).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 3);
        for k in ["id", "vendor", "part_number", "name"] {
            assert!(v[0].get(k).is_some());
        }
        let d = w.read(ReadRequest::Catalog { search: String::new(), limit: None }).unwrap();
        assert_eq!(d.as_array().unwrap().len(), w.catalog.all().len().min(50));
    }

    #[test]
    fn features_shape() {
        let w = World::new();
        let n = w.doc.nodes.iter().find(|n| w.catalog.get(&n.part).is_some_and(|d| !d.connectors.is_empty())).unwrap();
        let v = w.read(ReadRequest::Features { node: n.id.0 }).unwrap();
        let f = &v[0];
        assert_eq!(f["source"], "connector");
        assert!(f["id"].is_string() && f["description"].is_string());
        assert!(matches!(f["feature"]["type"].as_str(), Some("plane" | "axis")));
        assert_eq!(w.read(ReadRequest::Features { node: 9999 }).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn beams_shape() {
        let mut w = World::new();
        let seg = |hit: Option<(NodeId, String)>| lab_optics::Segment {
            source: NodeId(1),
            start: DVec3::new(0.0, 0.0, 10.0),
            end: DVec3::new(100.0, 0.0, 10.0),
            w_start: 0.5,
            w_end: 0.6,
            waist: None,
            hit,
            blocked: None,
            depth: 0,
            field: lab_optics::Field { re: DVec3::Y, im: DVec3::ZERO },
            power: 1.0,
            q_start: (0.0, 1.0),
            lm2: 1e-3,
            frame_x: DVec3::X,
            wavelength_nm: 780.0,
            path_start: 0.0,
        };
        w.trace.segments = vec![seg(Some((NodeId(7), "in".into()))), seg(None)];
        w.stale = vec![NodeId(1)];
        let v = w.read(ReadRequest::Beams).unwrap();
        assert_eq!(v[0]["hits"], 7);
        assert!(v[1]["hits"].is_null());
        assert_eq!(v[0]["start"], json!([0.0, 0.0, 10.0]));
        assert_eq!(v[0]["end"], json!([100.0, 0.0, 10.0]));
        assert_eq!(v[0]["radius"], json!([0.5, 0.6]));
    }

    fn traced() -> World {
        let mut w = World::new();
        w.trace = lab_optics::trace_document(&w.doc, &|p| w.catalog.get(p).cloned());
        w
    }

    /// The demo's PBS splits the beam: the tree lists the source, a branch and two ends with keys,
    /// and a profile of an end is that path's caustic, as the dock draws it.
    #[test]
    fn beam_paths_and_profile() {
        let w = traced();
        let tree = w.read(ReadRequest::BeamPaths).unwrap();
        assert_eq!(tree["truncated"], false);
        let rows = tree["rows"].as_array().unwrap();
        assert_eq!(rows[0]["kind"], "source");
        let ends: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "end").collect();
        assert!(ends.len() >= 2, "{tree}");
        let key = ends[0]["path"].as_str().unwrap().to_string();
        let v = w.read(ReadRequest::BeamProfile { path: Some(key.clone()), node: None, samples: Some(10) }).unwrap();
        assert_eq!(v["path"], key);
        let samples = v["samples"].as_array().unwrap();
        assert!(samples.len() >= 10 && samples.len() <= 11, "{}", samples.len());
        assert_eq!(samples.last().unwrap()[0].as_f64().unwrap(), v["length"].as_f64().unwrap());
        assert!(v["optics"].as_array().unwrap().iter().any(|o| o["label"].as_str().unwrap().starts_with("PBS")));
        assert!(v["tightest"]["fill"].as_f64().unwrap() > 0.0);
        assert_eq!(v["other_outputs"].as_array().unwrap().len(), 1);
        assert!(v["power"].as_array().unwrap().len() >= 2);
        let missing = w.read(ReadRequest::BeamProfile { path: Some("9:x".into()), node: None, samples: None });
        assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
        // Without a key: the first path.
        assert!(w.read(ReadRequest::BeamProfile { path: None, node: None, samples: None }).unwrap()["title"].is_string());
    }

    /// A reading along a path and at the same world point agree on the diameter; off the beams is not_found.
    #[test]
    fn beam_at_path_and_point() {
        let w = traced();
        let key = beam_paths::key(&w.trace, &beam_paths::paths(&w.trace)[0]);
        let a = w.read(ReadRequest::BeamAt { point: None, path: Some(key.clone()), z: Some(30.0) }).unwrap();
        assert_eq!(a["on_beam"], true);
        assert_eq!(a["pass"], 1);
        let at: [f64; 3] = serde_json::from_value(a["at"].clone()).unwrap();
        let b = w.read(ReadRequest::BeamAt { point: Some(at), path: None, z: None }).unwrap();
        assert!((a["diameter"].as_f64().unwrap() - b["diameter"].as_f64().unwrap()).abs() < 1e-9);
        assert!(b["height"].is_number());
        let off = w.read(ReadRequest::BeamAt { point: Some([at[0], at[1], at[2] + 50.0]), path: None, z: None });
        assert_eq!(off.unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(w.read(ReadRequest::BeamAt { point: None, path: Some(key), z: None }).unwrap_err().code, ErrorCode::BadRequest);
    }

    #[test]
    fn beam_pins_read_the_spot() {
        let mut w = traced();
        let s = &w.trace.segments[0];
        w.doc.beam_pins = vec![lab_core::BeamPin { name: "P".into(), at: s.start.lerp(s.end, 0.5) }];
        let v = w.read(ReadRequest::BeamPins).unwrap();
        assert_eq!((v[0]["pin"].as_u64(), v[0]["name"].as_str(), v[0]["on_beam"].as_bool()), (Some(1), Some("P"), Some(true)));
    }

    #[test]
    fn measure_parts_and_points() {
        use super::super::protocol::MeasureEnd;
        let w = World::new();
        let (a, b) = (w.doc.nodes[0].id, w.doc.nodes[1].id);
        let v = w.read(ReadRequest::Measure { a: MeasureEnd::Node(a.0), b: MeasureEnd::Node(b.0) }).unwrap();
        let want = w.doc.node_room_pos(a).unwrap().distance(w.doc.node_room_pos(b).unwrap());
        assert!((v["distance"].as_f64().unwrap() - want).abs() < 1e-9);
        let p = w.read(ReadRequest::Measure { a: MeasureEnd::Point([0.0; 3]), b: MeasureEnd::Point([3.0, 4.0, 0.0]) }).unwrap();
        assert_eq!((p["distance"].as_f64(), p["dx"].as_f64()), (Some(5.0), Some(3.0)));
        assert_eq!(w.read(ReadRequest::Measure { a: MeasureEnd::Node(9999), b: MeasureEnd::Node(a.0) }).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn presets_and_zones_are_listed() {
        let w = World::new();
        let presets = w.read(ReadRequest::Presets).unwrap();
        assert!(presets.as_array().unwrap().len() > 2 && presets[0]["preset"].is_string());
        assert!(w.read(ReadRequest::Platforms).unwrap()[0]["zones"].is_array());
    }

    /// The demo with a mesh collision between its first two parts, checked as the panel does.
    fn problem_rows(w: &World) -> (Vec<Issue>, NodeId, NodeId) {
        let (a, b) = (w.doc.nodes[0].id, w.doc.nodes[1].id);
        let mut rows = crate::preflight::check_cached(&w.doc, &|p| w.catalog.get(p).cloned(), Some(&w.trace), &[(a, b)]);
        rows.sort_by_key(|i| i.kind.is_note());
        (rows, a, b)
    }

    #[test]
    fn problems_shape_and_collision_pair() {
        let w = traced();
        let (rows, a, b) = problem_rows(&w);
        let v = problems(&w.doc, &rows, "n", None, None).unwrap();
        assert_eq!(v["note"], "n");
        let out = v["rows"].as_array().unwrap();
        assert_eq!(out.len(), rows.len());
        let c = out.iter().find(|r| r["kind"] == "collision").expect("collision row");
        assert_eq!(c["nodes"], json!([a.0, b.0]));
        assert_eq!((c["label"].as_str(), c["severity"].as_str()), (Some("Collision"), Some("problem")));
        assert!(c["message"].as_str().unwrap().contains("collides with"));
        assert!(c.get("point").is_none());
        for r in out {
            assert_eq!(r["severity"] == "note", r["kind"] == "unattached", "{r}");
        }
    }

    #[test]
    fn problems_filters_by_kind_and_node() {
        let w = traced();
        let (rows, a, b) = problem_rows(&w);
        let only = problems(&w.doc, &rows, "", Some("collision"), None).unwrap();
        assert_eq!(only["rows"].as_array().unwrap().len(), 1);
        let by_node = problems(&w.doc, &rows, "", None, Some(b.0)).unwrap();
        let by_node = by_node["rows"].as_array().unwrap();
        assert!(!by_node.is_empty());
        assert!(by_node.iter().all(|r| r["nodes"].as_array().unwrap().contains(&json!(b.0))), "{by_node:?}");
        let both = problems(&w.doc, &rows, "", Some("collision"), Some(a.0)).unwrap();
        assert_eq!(both["rows"][0]["nodes"], json!([a.0, b.0]));
        assert_eq!(problems(&w.doc, &rows, "", None, Some(9999)).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(problems(&w.doc, &rows, "", Some("crash"), None).unwrap_err().code, ErrorCode::BadRequest);
    }

    #[test]
    fn snapshot_is_bad_request() {
        let r = World::new().read(ReadRequest::Snapshot { path: None, width: None, height: None });
        assert_eq!(r.unwrap_err().code, ErrorCode::BadRequest);
    }
}
