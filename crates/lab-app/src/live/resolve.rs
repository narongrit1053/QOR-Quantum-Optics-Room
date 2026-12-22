//! Turns one write request into one `lab_core::Command`, without touching the document.

use std::rc::Rc;

use lab_catalog::Catalog;
use lab_core::glam::{DQuat, DVec2, DVec3, EulerRot};
use lab_core::part::{ConnectorKind, Feature, Geometry, ParamValue, PartDef};
use lab_core::{
    Attach, Command, Constraint, ConstraintKind, Document, Finish, HoleRef, HoleSet, LatticeIndex, Node, NodeId, Parent, PlatformId, SelectionTarget, Shape, ZoneShape,
};

use lab_optics::PortKind;

use super::features::{FeatureLookup, node_features, platform_features};
use super::protocol::{
    ConstrainArgs, ErrorCode, HoleArg, LiveError, ParentArg, PlaceArgs, PlaceAt, PlaceBundleArgs, StackArgs, WriteRequest,
};

pub struct Ctx<'a> {
    pub doc: &'a Document,
    pub catalog: &'a Catalog,
    pub holes: &'a dyn Fn(PlatformId) -> Option<Rc<HoleSet>>,
    pub features: &'a dyn FeatureLookup,
    pub trace: &'a lab_optics::Trace,
    /// Lasers whose beams in `trace` are out of date.
    pub stale: &'a [NodeId],
    /// The library's saved bundles (assemblies), by name.
    pub bundles: &'a [lab_file::Bundle],
}

pub struct Resolved {
    pub command: Command,
    pub label: String,
    pub select: Option<SelectionTarget>,
}

/// Node params of a laser that the inspector's Beam section edits (`beams.rs` PARAMS + on/off).
pub const LASER_PARAMS: &[&str] =
    &["beam_wavelength_nm", "beam_waist_mm", "beam_m2", "beam_on", "beam_pol_angle_deg", "beam_pol_ellipticity_deg"];
/// Optic overrides of waveplates, isolators, lenses, splitters, polarizers, dichroics, AOMs and fibers.
pub const OPTIC_PARAMS: &[&str] = &[
    "wp_angle_deg",
    "iso_angle_deg",
    "focal_length_mm",
    "bs_reflect",
    "pol_angle_deg",
    "dichroic_cutoff_nm",
    "dichroic_reflect_above",
    "aom_deflection_deg",
    "aom_efficiency",
    "linked_to",
    "fiber_mfd_mm",
    "detector_efficiency",
];

/// Whether `key` (one of [`OPTIC_PARAMS`]) applies to a part with these optical port kinds.
fn optic_param_applies(key: &str, def: &PartDef) -> bool {
    let has = |f: &dyn Fn(PortKind) -> bool| def.optical_ports.iter().any(|p| f(PortKind::of(&p.kind, def)));
    match key {
        "wp_angle_deg" => has(&|k| matches!(k, PortKind::Hwp | PortKind::Qwp)),
        "iso_angle_deg" => has(&|k| k == PortKind::Isolator),
        "focal_length_mm" => has(&|k| k == PortKind::Lens),
        "bs_reflect" => has(&|k| k == PortKind::Bs),
        "pol_angle_deg" => has(&|k| k == PortKind::Polarizer),
        "dichroic_cutoff_nm" | "dichroic_reflect_above" => has(&|k| k == PortKind::Dichroic),
        "aom_deflection_deg" | "aom_efficiency" => has(&|k| k == PortKind::Aom),
        "linked_to" | "fiber_mfd_mm" => def.optical_ports.iter().any(|p| p.kind == "fiber"),
        "detector_efficiency" => def.optical_ports.iter().any(|p| p.kind == "detector"),
        _ => false,
    }
}

const PAINT: [u8; 3] = [210, 210, 205];

/// The `Finish` stored in an imported part's `meta["finish"]` (AnodizedBlack if unknown).
pub fn finish_from_meta(value: &str) -> Finish {
    match value {
        "stainless" => Finish::Stainless,
        "painted" => Finish::Painted { rgb: PAINT },
        _ => Finish::AnodizedBlack,
    }
}

/// ZYX Euler degrees `[z, y, x]` to a rotation.
pub fn euler_deg_to_quat([z, y, x]: [f64; 3]) -> DQuat {
    DQuat::from_euler(EulerRot::ZYX, z.to_radians(), y.to_radians(), x.to_radians())
}

pub fn quat_to_euler_deg(q: DQuat) -> [f64; 3] {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    [z.to_degrees(), y.to_degrees(), x.to_degrees()]
}

/// A part node from the catalog; `None` when `part` is not in it.
pub fn new_part_node(
    catalog: &Catalog,
    part: &str,
    id: u64,
    parent: Parent,
    attach: Attach,
    position: DVec3,
    rotation: DQuat,
) -> Option<Node> {
    let def = catalog.get(part)?;
    // The part's main finish: its first mesh piece.
    let finish = match &def.geometry {
        Geometry::Parametric { generator, params } => lab_parts::generate(generator, params)
            .ok()
            .and_then(|mesh| mesh.pieces.first().map(|(f, _)| f.clone())),
        Geometry::Mesh { .. } => def.meta.get("finish").map(|f| finish_from_meta(f)),
    };
    Some(Node {
        select_lock: false,
        note: String::new(),
        symbol_2d: None,
        id: NodeId(id),
        name: def.name.clone(),
        part: def.id.clone(),
        parent,
        attach,
        position,
        rotation,
        shape: Shape::Part,
        finish: finish.unwrap_or(Finish::AnodizedBlack),
        params: Default::default(),
        pickable: true,
        locked: false,
    })
}

fn err(code: ErrorCode, message: impl Into<String>) -> LiveError {
    LiveError::new(code, message)
}

fn node<'a>(ctx: &'a Ctx, id: u64) -> Result<&'a Node, LiveError> {
    ctx.doc.node(NodeId(id)).ok_or_else(|| err(ErrorCode::NotFound, format!("no node {id}")))
}

pub fn resolve(req: &WriteRequest, ctx: &Ctx) -> Result<Resolved, LiveError> {
    let (command, label, select) = match req {
        WriteRequest::Place(args) => place(args, ctx)?,
        WriteRequest::Move { node: id, position, rotation } => {
            let n = node(ctx, *id)?;
            if position.is_none() && rotation.is_none() {
                return Err(err(ErrorCode::BadRequest, "move needs position and/or rotation"));
            }
            // The gizmo and nudge refuse locked (grounded) nodes; so does the agent.
            if n.locked {
                return Err(err(ErrorCode::Refused, format!("node {} is locked", n.name)));
            }
            if n.attach != Attach::Free {
                return Err(err(ErrorCode::Refused, format!("node {} is attached; use detach first", n.name)));
            }
            let command = Command::SetPlacement {
                id: n.id,
                position: position.map_or(n.position, DVec3::from),
                rotation: rotation.map_or(n.rotation, euler_deg_to_quat),
            };
            (command, format!("Agent: move {}", n.name), Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::Detach { node: id } => {
            let n = node(ctx, *id)?;
            if n.locked {
                return Err(err(ErrorCode::Refused, format!("node {} is locked", n.name)));
            }
            if n.parent == Parent::Room && n.attach == Attach::Free {
                return Err(err(ErrorCode::Refused, format!("node {} is already free in the room", n.name)));
            }
            // The room-frame pose: the pose in its root frame, turned and moved by the platform.
            let (position, rotation) = ctx.doc.node_pose(n.id).ok_or_else(|| err(ErrorCode::Refused, "the node has a broken parent chain"))?;
            let (position, rotation) = match ctx.doc.root_platform(n.id).and_then(|p| ctx.doc.platform_pose(p)) {
                Some((origin, angle)) => (origin + DQuat::from_rotation_z(angle) * position, DQuat::from_rotation_z(angle) * rotation),
                None => (position, rotation),
            };
            let command = Command::SetAttach { id: n.id, parent: Parent::Room, attach: Attach::Free, position, rotation };
            (command, format!("Agent: detach {}", n.name), Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::Rename { node: id, name } => {
            let n = node(ctx, *id)?;
            let label = format!("Agent: rename {} to {name}", n.name);
            (Command::Rename { id: n.id, name: name.clone() }, label, Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::Note { node: id, text } => {
            let n = node(ctx, *id)?;
            let label = format!("Agent: note on {}", n.name);
            (Command::SetNote { id: n.id, note: text.clone() }, label, Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::SetParams { node: id, params } => {
            let n = node(ctx, *id)?;
            let def = ctx.catalog.get(&n.part);
            // As the inspector: the generator's declared params, plus the beam params of a laser.
            let declared = |k: &str| {
                def.is_some_and(|d| {
                    matches!(&d.geometry, Geometry::Parametric { params, .. } if params.contains_key(k))
                        || (LASER_PARAMS.contains(&k)
                            && d.optical_ports.iter().any(|p| PortKind::of(&p.kind, d) == PortKind::Source))
                        || optic_param_applies(k, d)
                })
            };
            let mut merged = n.params.clone();
            for (k, v) in params {
                if !declared(k) {
                    return Err(err(ErrorCode::BadRequest, format!("part {} has no parameter '{k}'", n.part)));
                }
                let value = match v {
                    serde_json::Value::Number(x) => x.as_f64().map(ParamValue::Number),
                    serde_json::Value::String(s) => Some(ParamValue::Text(s.clone())),
                    serde_json::Value::Bool(b) => Some(ParamValue::Flag(*b)),
                    _ => None,
                };
                let value = value.ok_or_else(|| {
                    err(ErrorCode::BadRequest, format!("parameter {k}: expected a number, string or boolean"))
                })?;
                merged.insert(k.clone(), value);
            }
            let label = format!("Agent: set parameters of {}", n.name);
            (Command::SetParams { id: n.id, params: merged }, label, Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::SetSymbol { node: id, symbol } => {
            let n = node(ctx, *id)?;
            // As in the inspector: a plain box has no symbol.
            if !matches!(n.shape, Shape::Part) {
                return Err(err(ErrorCode::Refused, format!("node {} is not a catalog part, so it has no 2D symbol", n.name)));
            }
            // `action_edit` takes an unknown name as Auto, so a typo must stop here.
            let name = crate::svg_symbols::symbol_choices()
                .into_iter()
                .find(|c| c.eq_ignore_ascii_case(symbol))
                .ok_or_else(|| err(ErrorCode::NotFound, format!("no 2D symbol '{symbol}'; read symbols for the names")))?;
            let on = Some(SelectionTarget::Node(n.id));
            let (command, _) = edit_command(ctx, on, &format!("node.symbol2d.{name}"))?;
            (command, format!("Agent: set the 2D symbol of {} to {name}", n.name), on)
        }
        WriteRequest::Remove { nodes } => {
            if nodes.is_empty() {
                return Err(err(ErrorCode::BadRequest, "remove needs at least one node"));
            }
            for id in nodes {
                node(ctx, *id)?;
            }
            let ids = nodes.iter().map(|i| NodeId(*i)).collect();
            (lab_core::remove_nodes_command(ctx.doc, ids), format!("Agent: remove {} parts", nodes.len()), None)
        }
        WriteRequest::AimMirror { node: id, target, point, hole, platform } => {
            let n = node(ctx, *id)?;
            let target = match (target, point, hole) {
                (Some(t), None, None) if platform.is_none() => crate::aim::Target::Node(node(ctx, *t)?.id),
                (None, Some(p), None) if platform.is_none() => crate::aim::Target::Point(DVec3::from(*p)),
                (None, None, Some(h)) => {
                    let pid = match platform {
                        Some(p) => {
                            let id = PlatformId(*p);
                            ctx.doc.platform(id).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {p}")))?;
                            id
                        }
                        None => ctx
                            .doc
                            .root_platform(n.id)
                            .or_else(|| (ctx.doc.platforms.len() == 1).then(|| ctx.doc.platforms[0].id))
                            .ok_or_else(|| err(ErrorCode::BadRequest, "aim_mirror with hole needs 'platform' when there are several platforms"))?,
                    };
                    let p = ctx.doc.platform(pid).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {}", pid.0)))?;
                    let holes = (ctx.holes)(pid).ok_or_else(|| err(ErrorCode::Refused, format!("platform {} has no holes", p.name)))?;
                    let local = match h {
                        HoleArg::Label(s) => {
                            let r: HoleRef = s.parse().map_err(|e| err(ErrorCode::BadRequest, e))?;
                            holes.hole_at(r).ok_or_else(|| err(ErrorCode::NotFound, format!("no hole {r} on platform {}", p.name)))?
                        }
                        HoleArg::Index([i, j]) => {
                            let idx = LatticeIndex { i: *i, j: *j };
                            holes
                                .contains(idx)
                                .then(|| holes.position(idx))
                                .ok_or_else(|| err(ErrorCode::NotFound, format!("no hole [{i},{j}] on platform {}", p.name)))?
                        }
                    };
                    let (origin, rot_z) = ctx.doc.platform_pose(pid).ok_or_else(|| err(ErrorCode::Refused, "platform has no pose"))?;
                    let world = origin + DQuat::from_rotation_z(rot_z) * local.extend(0.0);
                    crate::aim::Target::Point(world)
                }
                _ => {
                    return Err(err(
                        ErrorCode::BadRequest,
                        "aim_mirror needs one of target (node id), hole (with optional platform), or point [x,y,z]",
                    ))
                }
            };
            let part = |p: &str| ctx.catalog.get(p).cloned();
            let aim = crate::aim::aim_mirror(ctx.doc, &part, n.id, target).map_err(|m| err(ErrorCode::Refused, m))?;
            (aim.command, format!("Agent: {}", aim.label), Some(SelectionTarget::Node(n.id)))
        }
        WriteRequest::PinAdd { point, path, z, name } => {
            let at = match (point, path, z) {
                (Some(p), None, None) => DVec3::from(*p),
                (None, Some(k), Some(z)) => {
                    let v = super::read::view(ctx, &super::read::path_segs(ctx, Some(k), None)?)?;
                    crate::beam_paths::reading(ctx.trace, &v, *z)
                        .ok_or_else(|| err(ErrorCode::NotFound, format!("z {z} mm is off the path (0 to {:.1} mm)", v.length)))?
                        .at
                }
                _ => return Err(err(ErrorCode::BadRequest, "pin_add needs point [x,y,z], or path and z")),
            };
            if crate::beam_camera::spot_at(ctx.trace, at).is_none() {
                return Err(err(ErrorCode::Refused, format!("no beam within {} mm of that point", lab_optics::PROBE_TOL_MM)));
            }
            let pins = crate::beam_camera::pin_added(&ctx.doc.beam_pins, at, name.as_deref())
                .map_err(|m| err(ErrorCode::Refused, m))?
                .ok_or_else(|| err(ErrorCode::Refused, "a pin is already at that point"))?;
            (Command::SetBeamPins(pins), "Agent: pin beam point".into(), None)
        }
        WriteRequest::PinRemove { pin } => {
            let pins = crate::beam_camera::pin_removed(&ctx.doc.beam_pins, pin.wrapping_sub(1))
                .ok_or_else(|| err(ErrorCode::NotFound, format!("no pin {pin}")))?;
            (Command::SetBeamPins(pins), format!("Agent: delete pin {pin}"), None)
        }
        WriteRequest::PinRename { pin, name } => {
            let pins = crate::beam_camera::pin_renamed(&ctx.doc.beam_pins, pin.wrapping_sub(1), name)
                .map_err(|m| err(ErrorCode::BadRequest, m))?
                .ok_or_else(|| err(ErrorCode::Refused, format!("pin {pin} already has that name")))?;
            (Command::SetBeamPins(pins), format!("Agent: rename pin {pin}"), None)
        }
        WriteRequest::ZoneAdd { platform, shape, center, size, radius, name } => {
            let p = platform_of(ctx, *platform)?;
            let index = p.hole_grid.as_ref().ok_or_else(|| err(ErrorCode::Refused, format!("{} has no hole grid", p.name)))?.exclusions.len();
            let (lo, hi) = p.outline.bounds();
            let center = center.map_or((lo + hi) / 2.0, DVec2::from);
            // The ribbon's default sizes: 100 × 100, or r 50.
            let shape = match shape.as_str() {
                "rect" => ZoneShape::Rect { center, size: size.map_or(DVec2::splat(100.0), DVec2::from) },
                "circle" => ZoneShape::Circle { center, radius: radius.unwrap_or(50.0) },
                _ => return Err(err(ErrorCode::BadRequest, "shape must be rect or circle")),
            };
            let command = crate::edit::set_zone(ctx.doc, p.id, index, Some(shape), name.as_deref())
                .ok_or_else(|| err(ErrorCode::Refused, "that zone is not valid on this platform (size or position)"))?;
            (command, format!("Agent: add zone {} on {}", index + 1, p.name), Some(SelectionTarget::Platform(p.id)))
        }
        WriteRequest::ZoneEdit { platform, zone, center, size, radius, name } => {
            let p = platform_of(ctx, *platform)?;
            let i = zone_index(p, *zone)?;
            let old = p.hole_grid.as_ref().map(|g| g.exclusions[i].shape).ok_or_else(|| err(ErrorCode::NotFound, "no zones"))?;
            let shape = match old {
                ZoneShape::Rect { center: c, size: s } if radius.is_none() => {
                    ZoneShape::Rect { center: center.map_or(c, DVec2::from), size: size.map_or(s, DVec2::from) }
                }
                ZoneShape::Circle { center: c, radius: r } if size.is_none() => {
                    ZoneShape::Circle { center: center.map_or(c, DVec2::from), radius: radius.unwrap_or(r) }
                }
                _ => return Err(err(ErrorCode::BadRequest, "a rect zone takes size, a circle zone takes radius")),
            };
            let command = crate::edit::set_zone(ctx.doc, p.id, i, Some(shape), name.as_deref())
                .ok_or_else(|| err(ErrorCode::Refused, "that zone is not valid on this platform (size or position)"))?;
            (command, format!("Agent: edit zone {zone} on {}", p.name), Some(SelectionTarget::Platform(p.id)))
        }
        WriteRequest::ZoneRemove { platform, zone } => {
            let p = platform_of(ctx, *platform)?;
            let i = zone_index(p, *zone)?;
            let label = format!("Agent: delete zone {zone} on {}", p.name);
            let (command, _) = edit_command(ctx, Some(SelectionTarget::Platform(p.id)), &format!("platform.zone.{i}.delete"))?;
            (command, label, Some(SelectionTarget::Platform(p.id)))
        }
        WriteRequest::RoomSet { width, depth, height, thickness } => {
            let mut room = ctx.doc.room.clone();
            let mut moved = 0;
            if width.is_some() || depth.is_some() {
                let size = room
                    .is_centered_rectangle()
                    .ok_or_else(|| err(ErrorCode::Refused, "the room is not a centred rectangle; change its corners by hand"))?;
                let (r, fixes) = room.with_rectangle(DVec2::new(width.unwrap_or(size.x), depth.unwrap_or(size.y))).map_err(|e| err(ErrorCode::Refused, e.to_string()))?;
                (room, moved) = (r, fixes.len());
            }
            if height.is_some() || thickness.is_some() {
                let (r, fixes) = room
                    .with_dimensions(height.unwrap_or(room.wall_height), thickness.unwrap_or(room.wall_thickness))
                    .map_err(|e| err(ErrorCode::Refused, e.to_string()))?;
                (room, moved) = (r, moved + fixes.len());
            }
            if room == ctx.doc.room {
                return Err(err(ErrorCode::BadRequest, "room_set needs width, depth, height or thickness that differ from now"));
            }
            let fit = if moved > 0 { format!(" ({moved} doors or windows moved to fit)") } else { String::new() };
            (Command::SetRoom(Box::new(room)), format!("Agent: change the room{fit}"), None)
        }
        WriteRequest::RoomWalls { on } => {
            if ctx.doc.room.walls == *on {
                return Err(err(ErrorCode::Refused, if *on { "the room is already shown" } else { "the room is already removed" }));
            }
            let (command, label) = edit_command(ctx, Some(SelectionTarget::Room), "room.walls")?;
            (command, format!("Agent: {label}"), None)
        }
        WriteRequest::PlatformAdd { preset, position, rotation, on } => {
            let on = on.map(|p| platform_of(ctx, p).map(|p| SelectionTarget::Platform(p.id))).transpose()?;
            let (mut command, label) = edit_command(ctx, on, &format!("platform.add.{preset}"))?;
            if let Command::AddPlatform { platform, .. } = &mut command {
                if let Some(p) = position {
                    platform.position = DVec2::from(*p);
                }
                if let Some(deg) = rotation {
                    platform.rotation_z = deg.to_radians();
                }
            }
            let select = match &command {
                Command::AddPlatform { platform, .. } => Some(SelectionTarget::Platform(platform.id)),
                _ => None,
            };
            (command, format!("Agent: {label}"), select)
        }
        WriteRequest::Undo | WriteRequest::Redo => {
            return Err(err(ErrorCode::BadRequest, "undo and redo are handled by the app"));
        }
        WriteRequest::Stack(args) => stack(args, ctx)?,
        WriteRequest::PlaceBundle(args) => place_bundle(args, ctx)?,
        WriteRequest::Constrain(args) => constrain(args, ctx)?,
    };
    command.clone().apply(&mut ctx.doc.clone()).map_err(|e| err(ErrorCode::Refused, e.to_string()))?;
    Ok(Resolved { command, label, select })
}

fn platform_of<'a>(ctx: &'a Ctx, id: u64) -> Result<&'a lab_core::Platform, LiveError> {
    ctx.doc.platform(PlatformId(id)).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {id}")))
}

/// Zone number `zone` (1 = first) of `p` as an index.
fn zone_index(p: &lab_core::Platform, zone: usize) -> Result<usize, LiveError> {
    let n = p.hole_grid.as_ref().map_or(0, |g| g.exclusions.len());
    (zone >= 1 && zone <= n).then(|| zone - 1).ok_or_else(|| err(ErrorCode::NotFound, format!("{} has no zone {zone} ({n} zones)", p.name)))
}

/// The inspector's or ribbon's own edit for `action`, with `selection` and millimetres (not the
/// user's display unit): its command and label.
fn edit_command(ctx: &Ctx, selection: Option<SelectionTarget>, action: &str) -> Result<(Command, String), LiveError> {
    let cx = crate::edit::EditContext { doc: ctx.doc, selection, units: lab_core::LengthUnit::Millimetre };
    match crate::edit::action_edit(&cx, action) {
        Ok(crate::edit::EditOutcome::Command { command, label, .. }) => Ok((command, label)),
        Ok(_) => Err(err(ErrorCode::Refused, "nothing to change")),
        Err(e) => Err(err(ErrorCode::Refused, e.to_string())),
    }
}

fn place(args: &PlaceArgs, ctx: &Ctx) -> Result<(Command, String, Option<SelectionTarget>), LiveError> {
    let def = ctx
        .catalog
        .get(&args.part)
        .ok_or_else(|| err(ErrorCode::NotFound, format!("no part {} in the catalog", args.part)))?;
    let id = ctx.doc.next_free_id();
    let (parent, attach, position, rotation) = match &args.at {
        PlaceAt::Hole { platform, hole } => hole_pose(ctx, def, *platform, hole, args.rotate_z)?,
        PlaceAt::Mate { on, conn, parent_conn, slide, twist } => {
            let parent = node(ctx, *on)?;
            let pdef = ctx.catalog.get(&parent.part).ok_or_else(|| {
                err(ErrorCode::NotFound, format!("part {} of node {on} is not in the catalog", parent.part))
            })?;
            let pc = pdef.connector(parent_conn).ok_or_else(|| {
                err(ErrorCode::NotFound, format!("part {} has no connector {parent_conn}", pdef.id))
            })?;
            let cc = def
                .connector(conn)
                .ok_or_else(|| err(ErrorCode::NotFound, format!("part {} has no connector {conn}", def.id)))?;
            if !lab_mates::compatible(&cc.kind, &pc.kind) {
                return Err(err(ErrorCode::Refused, format!("{}.{conn} does not fit {}.{parent_conn}", def.id, pdef.id)));
            }
            let (slide, twist) = (slide.unwrap_or(0.0), twist.unwrap_or(0.0).to_radians());
            let (position, rotation) = lab_mates::mate_pose(&pc.frame, &cc.frame, slide, twist);
            let attach = Attach::Mate { self_conn: conn.clone(), parent_conn: parent_conn.clone(), slide, twist };
            (Parent::Node(parent.id), attach, position, rotation)
        }
        // As an off-grid drop on the platform in the GUI: seated on the top, attached to the platform.
        PlaceAt::Platform { platform, position } => {
            let p = platform_of(ctx, *platform)?;
            let (position, rotation) = lab_mates::seat_pose(def, DVec2::from(*position), args.rotate_z.unwrap_or(0.0).to_radians());
            (Parent::Platform(p.id), Attach::Free, position, rotation)
        }
        PlaceAt::Free { parent, position, rotation } => {
            let parent = match parent {
                None | Some(ParentArg::Room) => Parent::Room,
                Some(ParentArg::Platform(p)) => {
                    ctx.doc.platform(PlatformId(*p)).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {p}")))?;
                    Parent::Platform(PlatformId(*p))
                }
                Some(ParentArg::Node(n)) => Parent::Node(node(ctx, *n)?.id),
            };
            let rotation = rotation.map_or(DQuat::IDENTITY, euler_deg_to_quat);
            (parent, Attach::Free, DVec3::from(*position), rotation)
        }
    };
    let mut new = new_part_node(ctx.catalog, &args.part, id, parent, attach, position, rotation)
        .ok_or_else(|| err(ErrorCode::NotFound, format!("no part {} in the catalog", args.part)))?;
    if let Some(name) = &args.name {
        new.name = name.clone();
    }
    let label = format!("Agent: place {}", def.name);
    Ok((Command::AddNode { node: new, index: None }, label, Some(SelectionTarget::Node(NodeId(id)))))
}

/// Where `def` sits when bolted into a hole, as a hand drop would: its seat on the hole, turned about +Z.
fn hole_pose(
    ctx: &Ctx,
    def: &PartDef,
    platform: u64,
    hole: &HoleArg,
    rotate_z: Option<f64>,
) -> Result<(Parent, Attach, DVec3, DQuat), LiveError> {
    let pid = PlatformId(platform);
    let p = ctx.doc.platform(pid).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {platform}")))?;
    let holes = (ctx.holes)(pid).ok_or_else(|| err(ErrorCode::Refused, format!("platform {} has no holes", p.name)))?;
    let (index, at, text) = match hole {
        HoleArg::Label(s) => {
            let r: HoleRef = s.parse().map_err(|e| err(ErrorCode::BadRequest, e))?;
            (holes.index_of(r), holes.hole_at(r), r.to_string())
        }
        HoleArg::Index([i, j]) => {
            let idx = LatticeIndex { i: *i, j: *j };
            let at = holes.contains(idx).then(|| holes.position(idx));
            (idx, at, holes.label(idx).map_or_else(|| format!("[{i},{j}]"), |l| l.to_string()))
        }
    };
    let at = at.ok_or_else(|| err(ErrorCode::NotFound, format!("no hole {text} on platform {}", p.name)))?;
    let (position, rotation) = lab_mates::seat_pose(def, at, rotate_z.unwrap_or(0.0).to_radians());
    Ok((Parent::Platform(pid), Attach::Hole { hole: index }, position, rotation))
}

fn missing_feature(owner: &str, id: &str) -> LiveError {
    err(ErrorCode::NotFound, format!("{owner} has no feature '{id}'; use features to list them"))
}

type ParentLookup = Box<dyn Fn(&str) -> Result<Feature, LiveError>>;

fn constrain(args: &ConstrainArgs, ctx: &Ctx) -> Result<(Command, String, Option<SelectionTarget>), LiveError> {
    let child = node(ctx, args.node)?;
    if child.locked {
        return Err(err(ErrorCode::Refused, format!("node {} is locked", child.name)));
    }
    let def_of = |n: &Node| {
        ctx.catalog
            .get(&n.part)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("part {} of node {} is not in the catalog", n.part, n.id.0)))
    };
    let child_features = node_features(child, def_of(child)?, ctx.features);
    let (parent, parent_name, parent_feature): (Parent, String, ParentLookup) = match &args.to {
        ParentArg::Room => return Err(err(ErrorCode::BadRequest, "constrain needs a node or platform to constrain to")),
        ParentArg::Platform(p) => {
            let pid = PlatformId(*p);
            let platform = ctx.doc.platform(pid).ok_or_else(|| err(ErrorCode::NotFound, format!("no platform {p}")))?;
            // `top` needs no grid; with none, `hole:` labels are simply not found.
            let holes = (ctx.holes)(pid).unwrap_or_else(|| Rc::new(HoleSet::empty()));
            let lookup = platform_features(platform, &holes);
            let owner = format!("platform {p}");
            (Parent::Platform(pid), platform.name.clone(), Box::new(move |id| lookup(id).ok_or_else(|| missing_feature(&owner, id))))
        }
        ParentArg::Node(n) => {
            let pn = node(ctx, *n)?;
            if pn.id == child.id || ctx.doc.descendants(child.id).contains(&pn.id) {
                return Err(err(ErrorCode::Refused, format!("node {} is carried by {}", pn.name, child.name)));
            }
            let features = node_features(pn, def_of(pn)?, ctx.features);
            let owner = format!("node {n}");
            (
                Parent::Node(pn.id),
                pn.name.clone(),
                Box::new(move |id| {
                    features.iter().find(|f| f.id == id).map(|f| f.feature.clone()).ok_or_else(|| missing_feature(&owner, id))
                }),
            )
        }
    };
    // As the panel: the node's existing constraints to the same parent are kept.
    let mut constraints = match &child.attach {
        Attach::Constrained { constraints } if child.parent == parent => constraints.clone(),
        _ => Vec::new(),
    };
    for c in &args.constraints {
        let cf = child_features
            .iter()
            .find(|f| f.id == c.child)
            .map(|f| f.feature.clone())
            .ok_or_else(|| missing_feature(&format!("node {}", args.node), &c.child))?;
        let pf = parent_feature(&c.parent)?;
        let default = lab_mates::constraints::default_kind(&cf, &pf)
            .ok_or_else(|| err(ErrorCode::Refused, "these features can't be constrained to each other"))?;
        let kind = c.kind.unwrap_or(default);
        // As the panel: Concentric takes axes, Mate and Flush take faces, Angle either.
        let wrong = match (kind, &cf) {
            (ConstraintKind::Concentric, Feature::Plane { .. }) => Some("two axes"),
            (ConstraintKind::Mate | ConstraintKind::Flush, Feature::Axis { .. }) => Some("two faces"),
            _ => None,
        };
        if let Some(need) = wrong {
            return Err(err(ErrorCode::Refused, format!("{kind:?} needs {need}")));
        }
        // Omitted flip: the panel's least-motion choice for axis pairs.
        let flip = c.flip.unwrap_or_else(|| match (&cf, &pf) {
            (Feature::Axis { dir: cd, .. }, Feature::Axis { dir: pd, .. }) => {
                let world = |at| lab_mates::constraints::world_pose(ctx.doc, at).map(|(_, q)| q);
                match (world(Parent::Node(child.id)), world(parent)) {
                    (Some(cq), Some(pq)) => lab_mates::constraints::least_motion_flip(cq, *cd, pq, *pd),
                    _ => false,
                }
            }
            _ => false,
        });
        constraints.push(Constraint {
            kind,
            child: cf,
            parent: pf,
            offset: c.offset.unwrap_or(0.0),
            angle: c.angle.unwrap_or(0.0).to_radians(),
            flip,
            lock_rotation: c.lock_rotation.unwrap_or(false),
        });
    }
    let command = lab_mates::constraints::constrain(ctx.doc, child.id, parent, constraints)
        .ok_or_else(|| err(ErrorCode::NotFound, format!("no node {}", args.node)))?;
    Ok((command, format!("Agent: constrain {} to {parent_name}", child.name), Some(SelectionTarget::Node(child.id))))
}

fn spec_of(args: &StackArgs, slide: f64) -> lab_viewport::StackSpec {
    lab_viewport::StackSpec {
        optic: args.optic.clone(),
        mount: args.mount.clone(),
        base: args.base.clone(),
        holder: args.holder.clone(),
        post: args.post.clone(),
        slide,
    }
}

fn no_chain() -> LiveError {
    err(ErrorCode::NotFound, "a stack part or connector is not in the catalog, or two stack parts do not fit (thread or bore mismatch)")
}

/// Height of the top optic axis above the root part's origin, with the post slid by `spec.slide`.
fn axis_height_of(catalog: &Catalog, spec: &lab_viewport::StackSpec) -> Result<f64, LiveError> {
    let chain = lab_viewport::stack_chain(catalog, spec).ok_or_else(no_chain)?;
    // Compose the parent-relative poses upward from the root's own frame.
    let (mut p, mut q) = (DVec3::ZERO, DQuat::IDENTITY);
    for (_, _, pos, rot) in &chain {
        p += q * *pos;
        q *= *rot;
    }
    let (top, conn) = match &spec.optic {
        Some(o) => (o, "edge"),
        None => (&spec.mount, "optic_seat"),
    };
    let frame = catalog.get(top).and_then(|d| d.connector(conn)).ok_or_else(no_chain)?.frame;
    Ok((p + q * frame.origin).z)
}

fn bore_range(catalog: &Catalog, holder: &str) -> Result<Option<[f64; 2]>, LiveError> {
    let c = catalog
        .get(holder)
        .and_then(|d| d.connector("bore"))
        .ok_or_else(|| err(ErrorCode::NotFound, format!("holder {holder} has no bore connector")))?;
    Ok(match &c.kind {
        ConnectorKind::Bore { range, .. } => *range,
        _ => None,
    })
}

/// The slide that puts the top optic axis `axis_height` mm above the root part's origin (the platform top for a
/// part bolted flat in a hole). `spec_without_slide.slide` is ignored.
pub fn slide_for_axis_height(
    catalog: &Catalog,
    spec_without_slide: &lab_viewport::StackSpec,
    axis_height: f64,
) -> Result<f64, LiveError> {
    let at_zero = axis_height_of(catalog, &lab_viewport::StackSpec { slide: 0.0, ..spec_without_slide.clone() })?;
    let slide = axis_height - at_zero;
    match bore_range(catalog, &spec_without_slide.holder)? {
        Some([lo, hi]) if slide < lo - 1e-9 || slide > hi + 1e-9 => Err(err(
            ErrorCode::Refused,
            format!("beam height {axis_height} mm is out of reach for this post ({:.1}\u{2013}{:.1} mm)", at_zero + lo, at_zero + hi),
        )),
        _ => Ok(slide),
    }
}

fn stack(args: &StackArgs, ctx: &Ctx) -> Result<(Command, String, Option<SelectionTarget>), LiveError> {
    let root_part = args.base.as_deref().unwrap_or(&args.holder);
    let root_def = ctx
        .catalog
        .get(root_part)
        .ok_or_else(|| err(ErrorCode::NotFound, format!("no part {root_part} in the catalog")))?;
    let (parent, attach, position, rotation) = hole_pose(ctx, root_def, args.platform, &args.hole, args.rotate_z)?;
    let slide = match (args.axis_height, args.slide) {
        // shortcut: assumes the root's seat keeps +Z up (true for hole seats, which only turn about Z).
        (Some(h), None) => slide_for_axis_height(ctx.catalog, &spec_of(args, 0.0), h - position.z)?,
        (None, Some(s)) => {
            if let Some([lo, hi]) = bore_range(ctx.catalog, &args.holder)? {
                if s < lo - 1e-9 || s > hi + 1e-9 {
                    return Err(err(ErrorCode::Refused, format!("slide {s} mm is outside the bore range ({lo}\u{2013}{hi} mm)")));
                }
            }
            s
        }
        _ => return Err(err(ErrorCode::BadRequest, "stack needs exactly one of axis_height and slide")),
    };
    let chain = lab_viewport::stack_chain(ctx.catalog, &spec_of(args, slide)).ok_or_else(no_chain)?;
    let first = ctx.doc.next_free_id();
    let mut nodes = vec![new_part_node(ctx.catalog, root_part, first, parent, attach, position, rotation).ok_or_else(no_chain)?];
    for (part, attach, position, rotation) in chain {
        let below = Parent::Node(nodes.last().unwrap().id);
        let id = first + nodes.len() as u64;
        nodes.push(new_part_node(ctx.catalog, &part, id, below, attach, position, rotation).ok_or_else(no_chain)?);
    }
    let mount = ctx.catalog.get(&args.mount).map_or(args.mount.as_str(), |d| d.name.as_str());
    let at = match &args.hole {
        HoleArg::Label(s) => s.clone(),
        HoleArg::Index([i, j]) => format!("[{i},{j}]"),
    };
    Ok((Command::PlaceAssembly { nodes }, format!("Agent: stack {mount} at {at}"), Some(SelectionTarget::Node(NodeId(first)))))
}

fn place_bundle(args: &PlaceBundleArgs, ctx: &Ctx) -> Result<(Command, String, Option<SelectionTarget>), LiveError> {
    let bundle = ctx.bundles.iter().find(|b| b.name == args.name).ok_or_else(|| {
        let names: Vec<&str> = ctx.bundles.iter().map(|b| b.name.as_str()).collect();
        err(ErrorCode::NotFound, format!("no bundle named {:?}; saved bundles: {}", args.name, names.join(", ")))
    })?;
    // As a drop: the anchor (first node) takes the hole's seat pose; the rest follow it.
    let anchor = bundle.nodes.first().ok_or_else(|| err(ErrorCode::Refused, format!("bundle {} is empty", bundle.name)))?;
    let anchor_def = ctx
        .catalog
        .get(&anchor.part)
        .ok_or_else(|| err(ErrorCode::NotFound, format!("bundle {} starts with {}, which is not in the catalog", bundle.name, anchor.part)))?;
    let (parent, attach, position, _) = hole_pose(ctx, anchor_def, args.platform, &args.hole, None)?;
    let keep = |n: &Node| !matches!(n.shape, Shape::Part) || ctx.catalog.get(&n.part).is_some();
    let next = ctx.doc.next_free_id();
    let (mut nodes, skipped) = crate::bundle::place_bundle(&bundle.nodes, next, parent, &attach, position, keep);
    if skipped > 0 {
        // A half-placed assembly is worse than none: name what is missing instead.
        let missing: Vec<&str> = bundle.nodes.iter().filter(|n| !keep(n)).map(|n| n.part.as_str()).collect();
        return Err(err(ErrorCode::NotFound, format!("bundle {} uses parts not in the catalog: {}", bundle.name, missing.join(", "))));
    }
    let holes = match parent {
        Parent::Platform(p) => (ctx.holes)(p),
        _ => None,
    };
    crate::bundle::free_missing_holes(&mut nodes, holes.as_deref());
    if let Some(angle) = args.rotate_z.filter(|a| a.abs() > 1e-9) {
        crate::bundle::turn_roots(&mut nodes, position, angle);
    }
    let at = match &args.hole {
        HoleArg::Label(s) => s.clone(),
        HoleArg::Index([i, j]) => format!("[{i},{j}]"),
    };
    let first = nodes[0].id;
    let command = crate::bundle::bundle_place_command(bundle, nodes, next);
    Ok((command, format!("Agent: place bundle {} at {at}", bundle.name), Some(SelectionTarget::Node(first))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::protocol::{ErrorCode, HoleArg, PlaceArgs, PlaceAt};
    use lab_core::part::{Feature, PartDef};
    use lab_core::HoleRef;

    struct NoFeatures;
    impl FeatureLookup for NoFeatures {
        fn detected(&self, _: &Node, _: &PartDef) -> Vec<Feature> {
            vec![]
        }
    }

    const HOLDER: &str = r#"
id = "test:holder"
name = "Test holder"
category = "posts/holders"
[geometry]
kind = "parametric"
generator = "riser"
params = { length = 20, width = 20, height = 20 }
[[connectors]]
name = "bore"
kind = "bore"
diameter = 12.7
gender = "female"
range = [-30, 30]
frame = { origin = [0, 0, 20], z = [0, 0, 1], x = [1, 0, 0] }
"#;
    const MOUNT: &str = r#"
id = "test:mount"
name = "Test mount"
category = "mounts"
[geometry]
kind = "parametric"
generator = "riser"
params = { length = 30, width = 30, height = 25 }
[[connectors]]
name = "base_tap"
kind = "thread"
spec = "M6"
gender = "female"
frame = { origin = [0, 0, 0], z = [0, 0, -1], x = [1, 0, 0] }
[[connectors]]
name = "optic_seat"
kind = "optic_bore"
diameter = 25.4
gender = "female"
frame = { origin = [0, 0, 25], z = [0, 0, 1], x = [1, 0, 0] }
"#;
    const OPTIC: &str = r#"
id = "test:optic"
name = "Test optic"
category = "optics"
[geometry]
kind = "parametric"
generator = "riser"
params = { length = 25, width = 25, height = 6 }
[[connectors]]
name = "edge"
kind = "optic_bore"
diameter = 25.4
gender = "male"
frame = { origin = [0, 0, 0], z = [0, 0, -1], x = [1, 0, 0] }
"#;
    const POST: &str = r#"
id = "test:post"
name = "Test post"
category = "posts/posts"
[geometry]
kind = "parametric"
generator = "riser"
params = { length = 12, width = 12, height = 50 }
[[connectors]]
name = "bottom"
kind = "bore"
diameter = 12.7
gender = "male"
frame = { origin = [0, 0, 0], z = [0, 0, -1], x = [1, 0, 0] }
[[connectors]]
name = "thread"
kind = "thread"
spec = "M6"
gender = "male"
frame = { origin = [0, 0, 50], z = [0, 0, 1], x = [1, 0, 0] }
[[connectors]]
name = "top"
kind = "thread"
spec = "M6"
gender = "male"
frame = { origin = [0, 0, 50], z = [0, 0, 1], x = [1, 0, 0] }
"#;

    fn catalog() -> Catalog {
        let (builtin, _) = Catalog::load_builtin();
        let mut defs: Vec<PartDef> = builtin.all().into_iter().cloned().collect();
        defs.push(toml::from_str(HOLDER).unwrap());
        defs.push(toml::from_str(POST).unwrap());
        defs.push(toml::from_str(MOUNT).unwrap());
        defs.push(toml::from_str(OPTIC).unwrap());
        Catalog::from_defs(defs)
    }

    struct World {
        doc: Document,
        catalog: Catalog,
        table: PlatformId,
        holes: Rc<HoleSet>,
        bundles: Vec<lab_file::Bundle>,
        trace: lab_optics::Trace,
    }

    impl World {
        fn new() -> Self {
            let doc = lab_core::sample::demo_document();
            let table = doc.platforms[0].id;
            let holes = Rc::new(lab_core::compute_holes(&doc.platforms[0]).unwrap());
            World { doc, catalog: catalog(), table, holes, bundles: Vec::new(), trace: Default::default() }
        }
        fn run(&self, req: WriteRequest) -> Result<Resolved, LiveError> {
            self.run_with(req, &NoFeatures)
        }
        fn run_with(&self, req: WriteRequest, features: &dyn FeatureLookup) -> Result<Resolved, LiveError> {
            let holes = |_: PlatformId| Some(self.holes.clone());
            resolve(&req, &Ctx { doc: &self.doc, catalog: &self.catalog, holes: &holes, features, trace: &self.trace, stale: &[], bundles: &self.bundles })
        }
        fn free_id(&self) -> u64 {
            self.doc.next_free_id()
        }
        /// A holder in the document, free on the table.
        fn with_holder(mut self) -> (Self, u64) {
            let id = self.free_id();
            let n = new_part_node(&self.catalog, "test:holder", id, Parent::Platform(self.table), Attach::Free, DVec3::ZERO, DQuat::IDENTITY)
                .unwrap();
            Command::AddNode { node: n, index: None }.apply(&mut self.doc).unwrap();
            (self, id)
        }
    }

    fn place_hole(part: &str, hole: &str, platform: PlatformId) -> WriteRequest {
        WriteRequest::Place(PlaceArgs {
            part: part.into(),
            at: PlaceAt::Hole { platform: platform.0, hole: HoleArg::Label(hole.into()) },
            name: None,
            rotate_z: None,
        })
    }

    #[test]
    fn place_in_hole_matches_hole_position() {
        let w = World::new();
        let r = w.run(place_hole("generic:riser", "C14", w.table)).unwrap();
        let Command::AddNode { node, .. } = &r.command else { panic!("{:?}", r.command) };
        let c14: HoleRef = "C14".parse().unwrap();
        let want = w.holes.hole_at(c14).unwrap();
        assert!(matches!(node.attach, Attach::Hole { hole } if hole == w.holes.index_of(c14)));
        assert_eq!(node.parent, Parent::Platform(w.table));
        assert!((node.position.truncate() - want).length() < 1e-9, "{:?} vs {want:?}", node.position);
        assert!(r.label.starts_with("Agent: place "), "{}", r.label);
        assert_eq!(r.select, Some(SelectionTarget::Node(node.id)));
    }

    /// Pins go through the Beam Camera's own list edits as one SetBeamPins step labelled "Agent:";
    /// a point off the beams, a second pin on the same point and a missing pin are refused.
    #[test]
    fn pins_add_rename_remove() {
        let mut w = World::new();
        w.trace = lab_optics::trace_document(&w.doc, &|p| w.catalog.get(p).cloned());
        let key = crate::beam_paths::key(&w.trace, &crate::beam_paths::paths(&w.trace)[0]);
        let add = |path: Option<String>, point: Option<[f64; 3]>| WriteRequest::PinAdd { point, z: path.as_ref().map(|_| 30.0), path, name: Some("After".into()) };
        let r = w.run(add(Some(key.clone()), None)).unwrap();
        assert_eq!(r.label, "Agent: pin beam point");
        let Command::SetBeamPins(pins) = r.command.clone() else { panic!("{:?}", r.command) };
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].name, "After");
        r.command.apply(&mut w.doc).unwrap();
        let at = w.doc.beam_pins[0].at;
        assert_eq!(w.run(add(None, Some(at.into()))).err().unwrap().code, ErrorCode::Refused, "already pinned");
        assert_eq!(w.run(add(None, Some((at + DVec3::Z * 50.0).into()))).err().unwrap().code, ErrorCode::Refused, "off the beams");
        let r = w.run(WriteRequest::PinRename { pin: 1, name: "Waist".into() }).unwrap();
        assert!(matches!(&r.command, Command::SetBeamPins(p) if p[0].name == "Waist"));
        let r = w.run(WriteRequest::PinRemove { pin: 1 }).unwrap();
        assert!(matches!(&r.command, Command::SetBeamPins(p) if p.is_empty()));
        assert_eq!(w.run(WriteRequest::PinRemove { pin: 2 }).err().unwrap().code, ErrorCode::NotFound);
        assert_eq!(w.run(WriteRequest::PinRemove { pin: 0 }).err().unwrap().code, ErrorCode::NotFound);
    }

    /// Zones go through set_zone (the zone drag's function) and the inspector's delete, room
    /// edits through the Room's own sizing, platforms through the scene dock's add, all in mm.
    #[test]
    fn layout_writes() {
        let mut w = World::new();
        let t = w.table.0;
        let step = |w: &mut World, req: WriteRequest| {
            let r = w.run(req).unwrap_or_else(|e| panic!("{e:?}"));
            assert!(r.label.starts_with("Agent: "), "{}", r.label);
            r.command.clone().apply(&mut w.doc).unwrap();
            r
        };
        let zones = |w: &World| w.doc.platform(w.table).unwrap().hole_grid.as_ref().unwrap().exclusions.clone();
        let n = zones(&w).len();
        step(&mut w, WriteRequest::ZoneAdd { platform: t, shape: "circle".into(), center: Some([0.0, 0.0]), size: None, radius: Some(40.0), name: Some("Pump".into()) });
        assert_eq!(zones(&w).len(), n + 1);
        assert_eq!(zones(&w)[n].name, "Pump");
        assert_eq!(zones(&w)[n].shape, ZoneShape::Circle { center: DVec2::ZERO, radius: 40.0 });
        step(&mut w, WriteRequest::ZoneEdit { platform: t, zone: n + 1, center: Some([10.0, 0.0]), size: None, radius: None, name: None });
        assert_eq!(zones(&w)[n].shape, ZoneShape::Circle { center: DVec2::new(10.0, 0.0), radius: 40.0 });
        let bad = WriteRequest::ZoneEdit { platform: t, zone: n + 1, center: None, size: Some([1.0, 1.0]), radius: None, name: None };
        assert_eq!(w.run(bad).err().unwrap().code, ErrorCode::BadRequest);
        assert_eq!(w.run(WriteRequest::ZoneRemove { platform: t, zone: n + 2 }).err().unwrap().code, ErrorCode::NotFound);
        step(&mut w, WriteRequest::ZoneRemove { platform: t, zone: n + 1 });
        assert_eq!(zones(&w).len(), n);
        assert_eq!(w.run(WriteRequest::ZoneAdd { platform: t, shape: "star".into(), center: None, size: None, radius: None, name: None }).err().unwrap().code, ErrorCode::BadRequest);

        let walls = w.doc.room.walls;
        step(&mut w, WriteRequest::RoomWalls { on: !walls });
        assert_eq!(w.doc.room.walls, !walls);
        assert_eq!(w.run(WriteRequest::RoomWalls { on: !walls }).err().unwrap().code, ErrorCode::Refused, "a retry does not flip it back");
        let size = w.doc.room.is_centered_rectangle().unwrap();
        step(&mut w, WriteRequest::RoomSet { width: Some(size.x + 500.0), depth: None, height: Some(3200.0), thickness: None });
        assert_eq!(w.doc.room.is_centered_rectangle().unwrap().x, size.x + 500.0);
        assert_eq!(w.doc.room.wall_height, 3200.0);

        let preset = lab_core::presets::PRESETS[0].id;
        let platforms = w.doc.platforms.len();
        let r = step(&mut w, WriteRequest::PlatformAdd { preset: preset.into(), position: Some([4000.0, 0.0]), rotation: Some(90.0), on: None });
        let p = w.doc.platforms.last().unwrap();
        assert_eq!((w.doc.platforms.len(), p.position, r.select), (platforms + 1, DVec2::new(4000.0, 0.0), Some(SelectionTarget::Platform(p.id))));
        assert!((p.rotation_z - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert_eq!(w.run(WriteRequest::PlatformAdd { preset: "nope".into(), position: None, rotation: None, on: None }).err().unwrap().code, ErrorCode::Refused);
    }

    #[test]
    fn place_in_missing_hole_is_not_found() {
        let w = World::new();
        let e = w.run(place_hole("generic:riser", "Z99", w.table)).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound, "{}", e.message);
        assert!(e.message.starts_with("no hole Z99 on platform "), "{}", e.message);
    }

    fn mate(on: u64, part: &str, conn: &str, parent_conn: &str, slide: f64) -> WriteRequest {
        WriteRequest::Place(PlaceArgs {
            part: part.into(),
            at: PlaceAt::Mate { on, conn: conn.into(), parent_conn: parent_conn.into(), slide: Some(slide), twist: None },
            name: None,
            rotate_z: None,
        })
    }

    #[test]
    fn place_mate_uses_mate_pose() {
        let (w, holder) = World::new().with_holder();
        let r = w.run(mate(holder, "test:post", "bottom", "bore", 10.0)).unwrap();
        let Command::AddNode { node, .. } = &r.command else { panic!() };
        let pf = w.catalog.get("test:holder").unwrap().connector("bore").unwrap().frame;
        let cf = w.catalog.get("test:post").unwrap().connector("bottom").unwrap().frame;
        let (p, q) = lab_mates::mate_pose(&pf, &cf, 10.0, 0.0);
        assert!((node.position - p).length() < 1e-9);
        assert!(node.rotation.angle_between(q) < 1e-9);
        assert_eq!(node.parent, Parent::Node(lab_core::NodeId(holder)));
        assert!(matches!(&node.attach, Attach::Mate { self_conn, parent_conn, slide, .. }
            if self_conn == "bottom" && parent_conn == "bore" && *slide == 10.0));
    }

    #[test]
    fn place_mate_incompatible_is_refused() {
        let (w, holder) = World::new().with_holder();
        let e = w.run(mate(holder, "test:post", "thread", "bore", 0.0)).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused, "{}", e.message);
        let e = w.run(mate(holder, "test:post", "nope", "bore", 0.0)).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound);
    }

    #[test]
    fn move_unknown_node_is_not_found() {
        let w = World::new();
        let e = w.run(WriteRequest::Move { node: 9999, position: Some([0.0; 3]), rotation: None }).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound);
    }

    #[test]
    fn move_attached_node_is_refused() {
        let mut w = World::new();
        let id = w.free_id();
        w.run(place_hole("generic:riser", "C14", w.table)).unwrap().command.apply(&mut w.doc).unwrap();
        let e = w.run(WriteRequest::Move { node: id, position: Some([0.0; 3]), rotation: None }).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!(e.message, "node Riser block is attached; use detach first");
    }

    /// A turned, moved table: platform-local [x,y] lands at origin + R·[x,y] in the room, on the top.
    fn turned_table(w: &mut World) {
        let mut p = w.doc.platform(w.table).unwrap().clone();
        p.position += DVec2::new(300.0, -200.0);
        p.rotation_z = 0.5;
        Command::UpdatePlatform { platform: Box::new(p) }.apply(&mut w.doc).unwrap();
    }

    #[test]
    fn place_on_platform_uses_platform_local_mm() {
        let mut w = World::new();
        turned_table(&mut w);
        let req = |rotate_z| {
            WriteRequest::Place(PlaceArgs {
                part: "generic:riser".into(),
                at: PlaceAt::Platform { platform: w.table.0, position: [120.0, -40.0] },
                name: None,
                rotate_z,
            })
        };
        let r = w.run(req(Some(90.0))).unwrap();
        let Command::AddNode { node, .. } = r.command.clone() else { panic!("{:?}", r.command) };
        assert_eq!((node.parent, node.attach.clone()), (Parent::Platform(w.table), Attach::Free));
        let def = w.catalog.get("generic:riser").unwrap();
        let (seat, turn) = lab_mates::seat_pose(def, DVec2::new(120.0, -40.0), std::f64::consts::FRAC_PI_2);
        assert!((node.position - seat).length() < 1e-9 && node.rotation.angle_between(turn) < 1e-9);
        let id = node.id;
        r.command.apply(&mut w.doc).unwrap();
        let (origin, angle) = w.doc.platform_pose(w.table).unwrap();
        let want = origin + DQuat::from_rotation_z(angle) * seat;
        assert!((w.doc.node_room_pos(id).unwrap() - want).length() < 1e-9);
        let e = w.run(WriteRequest::Place(PlaceArgs { part: "generic:riser".into(), at: PlaceAt::Platform { platform: 999, position: [0.0; 2] }, name: None, rotate_z: None }));
        assert_eq!(e.err().unwrap().code, ErrorCode::NotFound);
    }

    #[test]
    fn set_symbol_picks_clears_and_rejects_typos() {
        let mut w = World::new();
        let id = w.doc.nodes.iter().find(|n| matches!(n.shape, Shape::Part)).unwrap().id;
        let set = |w: &World, symbol: &str| w.run(WriteRequest::SetSymbol { node: id.0, symbol: symbol.into() });
        let block = crate::svg_symbols::symbol("block").unwrap();

        let r = set(&w, &block.name.to_lowercase()).unwrap();
        assert!(r.label.starts_with("Agent: ") && r.label.ends_with(&block.name), "{}", r.label);
        r.command.apply(&mut w.doc).unwrap();
        assert_eq!(w.doc.node(id).unwrap().symbol_2d.as_deref(), Some("block"));

        // A typo must not clear the choice.
        assert_eq!(set(&w, "Beam blok").err().unwrap().code, ErrorCode::NotFound);
        assert_eq!(set(&w, &block.name).err().unwrap().code, ErrorCode::Refused, "nothing to change");

        set(&w, "none").unwrap().command.apply(&mut w.doc).unwrap();
        assert_eq!(w.doc.node(id).unwrap().symbol_2d.as_deref(), Some("none"));
        set(&w, "auto").unwrap().command.apply(&mut w.doc).unwrap();
        assert_eq!(w.doc.node(id).unwrap().symbol_2d, None);

        w.doc.node_mut(id).unwrap().shape = Shape::Box { size: DVec3::splat(10.0) };
        assert_eq!(set(&w, &block.name).err().unwrap().code, ErrorCode::Refused);
        assert_eq!(w.run(WriteRequest::SetSymbol { node: 9999, symbol: "Auto".into() }).err().unwrap().code, ErrorCode::NotFound);
    }

    #[test]
    fn detach_keeps_the_world_pose() {
        let mut w = World::new();
        turned_table(&mut w);
        let id = w.free_id();
        let mut place = place_hole("generic:riser", "C14", w.table);
        if let WriteRequest::Place(a) = &mut place {
            a.rotate_z = Some(30.0);
        }
        w.run(place).unwrap().command.apply(&mut w.doc).unwrap();
        let room_rot = |doc: &Document| {
            let (_, r) = doc.node_pose(NodeId(id)).unwrap();
            doc.root_platform(NodeId(id)).and_then(|p| doc.platform_pose(p)).map_or(r, |(_, a)| DQuat::from_rotation_z(a) * r)
        };
        let (before, before_rot) = (w.doc.node_room_pos(NodeId(id)).unwrap(), room_rot(&w.doc));
        let r = w.run(WriteRequest::Detach { node: id }).unwrap();
        assert_eq!(r.label, "Agent: detach Riser block");
        r.command.apply(&mut w.doc).unwrap();
        let n = w.doc.node(NodeId(id)).unwrap();
        assert_eq!((n.parent, n.attach.clone()), (Parent::Room, Attach::Free));
        assert!((w.doc.node_room_pos(NodeId(id)).unwrap() - before).length() < 1e-9);
        // angle_between is acos-limited to ~1e-8 rad for equal rotations.
        assert!(room_rot(&w.doc).angle_between(before_rot) < 1e-6);
        // Free now: move works, a second detach is refused.
        assert!(w.run(WriteRequest::Move { node: id, position: Some([0.0; 3]), rotation: None }).is_ok());
        assert_eq!(w.run(WriteRequest::Detach { node: id }).err().unwrap().code, ErrorCode::Refused);
    }

    #[test]
    fn move_locked_node_is_refused() {
        let (mut w, holder) = World::new().with_holder();
        Command::SetLocked { id: lab_core::NodeId(holder), locked: true }.apply(&mut w.doc).unwrap();
        let e = w.run(WriteRequest::Move { node: holder, position: Some([0.0; 3]), rotation: None }).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!(e.message, "node Test holder is locked");
        // The UI does not refuse these on a locked node, so neither does the agent.
        assert!(w.run(WriteRequest::Rename { node: holder, name: "H".into() }).is_ok());
        assert!(w.run(WriteRequest::Remove { nodes: vec![holder] }).is_ok());
    }

    #[test]
    fn move_free_node_sets_placement() {
        let (w, holder) = World::new().with_holder();
        let r = w
            .run(WriteRequest::Move { node: holder, position: Some([1.0, 2.0, 3.0]), rotation: Some([90.0, 0.0, 0.0]) })
            .unwrap();
        let Command::SetPlacement { position, rotation, .. } = r.command else { panic!() };
        assert_eq!(position, DVec3::new(1.0, 2.0, 3.0));
        assert!(rotation.angle_between(DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2)) < 1e-9);
        assert_eq!(r.label, "Agent: move Test holder");
    }

    #[test]
    fn rename_and_remove_labels() {
        let (w, holder) = World::new().with_holder();
        let r = w.run(WriteRequest::Rename { node: holder, name: "H1".into() }).unwrap();
        assert_eq!(r.label, "Agent: rename Test holder to H1");
        let r = w.run(WriteRequest::Note { node: holder, text: "hi".into() }).unwrap();
        assert_eq!(r.label, "Agent: note on Test holder");
        let r = w.run(WriteRequest::Remove { nodes: vec![holder] }).unwrap();
        assert_eq!(r.label, "Agent: remove 1 parts");
        assert_eq!(r.select, None);
    }

    #[test]
    fn remove_grouped_node_updates_groups() {
        let (w, a) = World::new().with_holder();
        let (mut w, b) = w.with_holder();
        let gid = lab_core::GroupId(w.doc.allocate_id());
        w.doc.groups.push(lab_core::Group {
            id: gid,
            name: "Group 1".into(),
            members: vec![NodeId(a), NodeId(b)],
        });
        let r = w.run(WriteRequest::Remove { nodes: vec![a] }).unwrap();
        r.command.apply(&mut w.doc).unwrap();
        assert_eq!(w.doc.groups[0].members, vec![NodeId(b)], "removing a member must drop it from the group");
        let r = w.run(WriteRequest::Remove { nodes: vec![b] }).unwrap();
        r.command.apply(&mut w.doc).unwrap();
        assert!(w.doc.groups.is_empty(), "removing the last member must drop the group");
    }

    #[test]
    fn set_params_merges_over_existing() {
        let (mut w, holder) = World::new().with_holder();
        let mut first = serde_json::Map::new();
        first.insert("height".into(), serde_json::json!(30.0));
        let r = w.run(WriteRequest::SetParams { node: holder, params: first }).unwrap();
        r.command.apply(&mut w.doc).unwrap();
        let mut second = serde_json::Map::new();
        second.insert("width".into(), serde_json::json!(25.0));
        let r = w.run(WriteRequest::SetParams { node: holder, params: second }).unwrap();
        let Command::SetParams { params, .. } = r.command else { panic!() };
        assert_eq!(params.len(), 2);
        assert_eq!(params["height"].as_f64(), Some(30.0));
    }

    #[test]
    fn set_params_refuses_undeclared_keys() {
        let (w, holder) = World::new().with_holder();
        let params = |k: &str| serde_json::Map::from_iter([(k.to_string(), serde_json::json!(1.0))]);
        let e = w.run(WriteRequest::SetParams { node: holder, params: params("label") }).err().unwrap();
        assert_eq!(e.code, ErrorCode::BadRequest);
        assert_eq!(e.message, "part test:holder has no parameter 'label'");
        // Beam params belong to lasers only.
        assert!(w.run(WriteRequest::SetParams { node: holder, params: params("beam_wavelength_nm") }).is_err());

        let mut w = w;
        let id = w.free_id();
        let laser = new_part_node(&w.catalog, "generic:starter-laser", id, Parent::Platform(w.table), Attach::Free, DVec3::ZERO, DQuat::IDENTITY)
            .unwrap();
        Command::AddNode { node: laser, index: None }.apply(&mut w.doc).unwrap();
        assert!(w.run(WriteRequest::SetParams { node: id, params: params("beam_wavelength_nm") }).is_ok());
        assert!(w.run(WriteRequest::SetParams { node: id, params: params("length") }).is_ok());
    }

    /// A holder with a post on it, and a second root (a mount) 25 mm along +X of the holder.
    fn pair_bundle(w: &World) -> lab_file::Bundle {
        let part = |part: &str, id: u64, parent: Parent, at: DVec3| {
            new_part_node(&w.catalog, part, id, parent, Attach::Free, at, DQuat::IDENTITY).unwrap()
        };
        lab_file::Bundle {
            name: "Pair".into(),
            nodes: vec![
                part("test:holder", 7, Parent::Platform(w.table), DVec3::ZERO),
                part("test:post", 8, Parent::Node(NodeId(7)), DVec3::new(0.0, 0.0, 10.0)),
                part("test:mount", 9, Parent::Platform(w.table), DVec3::new(25.0, 0.0, 0.0)),
            ],
            group: None,
        }
    }

    fn bundle_args(w: &World, name: &str, rotate_z: Option<f64>) -> WriteRequest {
        WriteRequest::PlaceBundle(PlaceBundleArgs { name: name.into(), platform: w.table.0, hole: HoleArg::Label("C14".into()), rotate_z })
    }

    #[test]
    fn place_bundle_puts_the_anchor_on_the_hole_with_fresh_ids() {
        let mut w = World::new();
        w.bundles = vec![pair_bundle(&w)];
        let r = w.run(bundle_args(&w, "Pair", None)).unwrap();
        let Command::PlaceAssembly { nodes } = &r.command else { panic!("{:?}", r.command) };
        let first = w.free_id();
        assert_eq!(nodes.iter().map(|n| n.id.0).collect::<Vec<_>>(), [first, first + 1, first + 2]);
        assert_eq!(nodes[1].parent, Parent::Node(NodeId(first)), "child follows its remapped parent");
        assert_eq!(nodes[1].position, DVec3::new(0.0, 0.0, 10.0), "child pose stays parent-relative");
        // The anchor lands where a single holder placed on C14 would.
        let single = w.run(WriteRequest::Place(PlaceArgs {
            part: "test:holder".into(),
            at: PlaceAt::Hole { platform: w.table.0, hole: HoleArg::Label("C14".into()) },
            name: None,
            rotate_z: None,
        }));
        let Command::AddNode { node, .. } = single.unwrap().command else { panic!() };
        assert!((nodes[0].position - node.position).length() < 1e-9);
        assert!((nodes[2].position - node.position - DVec3::new(25.0, 0.0, 0.0)).length() < 1e-9);
    }

    #[test]
    fn place_bundle_turns_roots_about_the_hole() {
        let mut w = World::new();
        w.bundles = vec![pair_bundle(&w)];
        let Command::PlaceAssembly { nodes } = w.run(bundle_args(&w, "Pair", Some(90.0))).unwrap().command else { panic!() };
        let pivot = nodes[0].position;
        assert!((nodes[2].position - pivot - DVec3::new(0.0, 25.0, 0.0)).length() < 1e-9, "{:?}", nodes[2].position - pivot);
        let turned = nodes[0].rotation * DVec3::X;
        assert!((turned - DVec3::Y).length() < 1e-9, "anchor turned 90 deg: {turned:?}");
        assert_eq!(nodes[1].position, DVec3::new(0.0, 0.0, 10.0), "children are not turned twice");
    }

    #[test]
    fn place_bundle_refuses_unknown_names_and_missing_parts() {
        let mut w = World::new();
        let mut broken = pair_bundle(&w);
        broken.name = "Broken".into();
        broken.nodes[2].part = "nope:gone".into();
        w.bundles = vec![pair_bundle(&w), broken];
        let e = w.run(bundle_args(&w, "Nope", None)).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(e.message.contains("Pair"), "lists saved bundles: {}", e.message);
        let e = w.run(bundle_args(&w, "Broken", None)).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(e.message.contains("nope:gone"), "{}", e.message);
    }

    fn stack_args(axis_height: Option<f64>, slide: Option<f64>) -> StackArgs {
        StackArgs {
            platform: 0,
            hole: HoleArg::Label("C14".into()),
            holder: "test:holder".into(),
            post: "test:post".into(),
            mount: "test:mount".into(),
            base: None,
            optic: Some("test:optic".into()),
            axis_height,
            slide,
            rotate_z: None,
        }
    }

    fn stack_world() -> World {
        World::new()
    }

    #[test]
    fn stack_matches_library_chain() {
        let w = stack_world();
        let mut args = stack_args(None, Some(5.0));
        args.platform = w.table.0;
        let r = w.run(WriteRequest::Stack(args)).unwrap();
        let Command::PlaceAssembly { nodes } = &r.command else { panic!("{:?}", r.command) };
        let spec = lab_viewport::StackSpec {
            optic: Some("test:optic".into()),
            mount: "test:mount".into(),
            base: None,
            holder: "test:holder".into(),
            post: "test:post".into(),
            slide: 5.0,
        };
        let chain = lab_viewport::stack_chain(&w.catalog, &spec).unwrap();
        assert_eq!(nodes.len(), chain.len() + 1);
        let first = w.free_id();
        for (k, (part, attach, position, rotation)) in chain.iter().enumerate() {
            let n = &nodes[k + 1];
            assert_eq!(n.id.0, first + k as u64 + 1);
            assert_eq!(&n.part, part);
            assert_eq!(&n.attach, attach);
            assert!((n.position - *position).length() < 1e-9);
            assert!(n.rotation.angle_between(*rotation) < 1e-9);
            assert_eq!(n.parent, Parent::Node(nodes[k].id));
        }
        assert_eq!(nodes[0].part, "test:holder");
        assert!(matches!(nodes[0].attach, Attach::Hole { .. }));
        assert_eq!(r.label, "Agent: stack Test mount at C14");
        assert_eq!(r.select, Some(SelectionTarget::Node(NodeId(first))));
    }

    #[test]
    fn stack_refuses_a_post_whose_thread_does_not_fit_the_mount() {
        use lab_core::part::{ConnectorKind, Gender};
        let mut w = stack_world();
        let mut defs: Vec<PartDef> = w.catalog.all().into_iter().cloned().collect();
        let tap = defs.iter_mut().find(|d| d.id == "test:mount").unwrap().connectors.iter_mut().find(|c| c.name == "base_tap").unwrap();
        tap.kind = ConnectorKind::Thread { spec: "M4".into(), gender: Gender::Female };
        w.catalog = Catalog::from_defs(defs);
        let mut args = stack_args(None, Some(5.0));
        args.platform = w.table.0;
        assert!(w.run(WriteRequest::Stack(args)).is_err());
    }

    #[test]
    fn solver_never_pairs_km100_with_a_metric_post() {
        let catalog = catalog();
        let km100 = catalog.get("thorlabs:KM100").unwrap();
        for h in [50.0, 75.0, 100.0] {
            let s = lab_mates::solver::solve_stack(km100, h, &catalog.in_category("posts")).unwrap();
            assert!(!s.post.ends_with("/M"), "{s:?}");
        }
    }

    #[test]
    fn stack_axis_height_lands_at_height() {
        let w = stack_world();
        let mut args = stack_args(Some(75.0), None);
        args.platform = w.table.0;
        let r = w.run(WriteRequest::Stack(args)).unwrap();
        let mut doc = w.doc.clone();
        r.command.clone().apply(&mut doc).unwrap();
        let Command::PlaceAssembly { nodes } = &r.command else { panic!() };
        let top = nodes.last().unwrap();
        let edge = w.catalog.get("test:optic").unwrap().connector("edge").unwrap().frame.origin;
        let (p, q) = lab_mates::constraints::world_pose(&doc, Parent::Node(top.id)).unwrap();
        let (pp, _) = lab_mates::constraints::world_pose(&doc, Parent::Platform(w.table)).unwrap();
        let z = (p + q * edge).z - pp.z;
        assert!((z - 75.0).abs() < 1e-6, "axis at {z}");
    }

    #[test]
    fn stack_height_out_of_range_is_refused() {
        let w = stack_world();
        let mut args = stack_args(Some(1000.0), None);
        args.platform = w.table.0;
        let e = w.run(WriteRequest::Stack(args)).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused, "{}", e.message);
        assert!(e.message.starts_with("beam height 1000 mm is out of reach for this post (65.0"), "{}", e.message);
    }

    #[test]
    fn stack_needs_one_of_height_or_slide() {
        let w = stack_world();
        for (h, s) in [(None, None), (Some(75.0), Some(0.0))] {
            let mut args = stack_args(h, s);
            args.platform = w.table.0;
            let e = w.run(WriteRequest::Stack(args)).err().unwrap();
            assert_eq!(e.code, ErrorCode::BadRequest, "{}", e.message);
        }
    }

    /// A holder and a free post, both free on the table.
    fn holder_and_post() -> (World, u64, u64) {
        let (mut w, holder) = World::new().with_holder();
        let post = w.free_id();
        let n = new_part_node(
            &w.catalog,
            "test:post",
            post,
            Parent::Platform(w.table),
            Attach::Free,
            DVec3::new(50.0, 10.0, 0.0),
            DQuat::IDENTITY,
        )
        .unwrap();
        Command::AddNode { node: n, index: None }.apply(&mut w.doc).unwrap();
        (w, holder, post)
    }

    fn constrain_req(node: u64, to: ParentArg, child: &str, parent: &str, kind: Option<ConstraintKind>) -> WriteRequest {
        WriteRequest::Constrain(ConstrainArgs {
            node,
            to,
            constraints: vec![crate::live::protocol::ConstraintArg {
                child: child.into(),
                parent: parent.into(),
                kind,
                offset: None,
                angle: None,
                flip: None,
                lock_rotation: None,
            }],
        })
    }

    fn concentric(w: &World, child: (&str, &str), parent: Feature, flip: bool) -> Constraint {
        let cf = crate::live::features::connector_feature(w.catalog.get(child.0).unwrap().connector(child.1).unwrap());
        Constraint { kind: ConstraintKind::Concentric, child: cf, parent, offset: 0.0, angle: 0.0, flip, lock_rotation: false }
    }

    /// The post's `bottom` (-Z) into the upright holder bore (+Z): least motion flips.
    #[test]
    fn constrain_omitted_flip_is_least_motion() {
        let (w, holder, post) = holder_and_post();
        let bore = crate::live::features::connector_feature(w.catalog.get("test:holder").unwrap().connector("bore").unwrap());
        let Feature::Axis { dir, .. } = &bore else { panic!() };
        let bottom = w.catalog.get("test:post").unwrap().connector("bottom").unwrap().frame.z;
        let want = lab_mates::constraints::least_motion_flip(DQuat::IDENTITY, bottom, DQuat::IDENTITY, *dir);
        assert!(want);
        let r = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", None)).unwrap();
        let Command::SetAttach { attach: Attach::Constrained { constraints }, .. } = &r.command else { panic!() };
        assert_eq!(constraints[0].flip, want);
        // An explicit flip wins.
        let mut req = constrain_req(post, ParentArg::Node(holder), "bottom", "bore", None);
        let WriteRequest::Constrain(a) = &mut req else { panic!() };
        a.constraints[0].flip = Some(false);
        let r = w.run(req).unwrap();
        let Command::SetAttach { attach: Attach::Constrained { constraints }, .. } = &r.command else { panic!() };
        assert!(!constraints[0].flip);
    }

    struct Plane;
    impl FeatureLookup for Plane {
        fn detected(&self, _: &Node, _: &PartDef) -> Vec<Feature> {
            vec![Feature::Plane { origin: DVec3::ZERO, normal: DVec3::Z }]
        }
    }

    #[test]
    fn constrain_twice_appends() {
        let (mut w, holder, post) = holder_and_post();
        let first = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", Some(ConstraintKind::Concentric))).unwrap();
        first.command.apply(&mut w.doc).unwrap();
        let second = w
            .run_with(constrain_req(post, ParentArg::Node(holder), "f1", "f1", Some(ConstraintKind::Flush)), &Plane)
            .unwrap();
        let Command::SetAttach { attach: Attach::Constrained { constraints }, .. } = &second.command else { panic!() };
        assert_eq!(constraints.len(), 2);
        assert_eq!(constraints[0].kind, ConstraintKind::Concentric);
        assert_eq!(constraints[1].kind, ConstraintKind::Flush);
    }

    #[test]
    fn constrain_with_connector_ids() {
        let (w, holder, post) = holder_and_post();
        let r = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", Some(ConstraintKind::Concentric))).unwrap();
        let bore = crate::live::features::connector_feature(w.catalog.get("test:holder").unwrap().connector("bore").unwrap());
        let want = lab_mates::constraints::constrain(
            &w.doc,
            NodeId(post),
            Parent::Node(NodeId(holder)),
            vec![concentric(&w, ("test:post", "bottom"), bore, true)],
        )
        .unwrap();
        assert_eq!(r.command, want);
        let Command::SetAttach { attach: Attach::Constrained { constraints }, .. } = &r.command else { panic!("{:?}", r.command) };
        assert_eq!(constraints.len(), 1);
        assert_eq!(constraints[0].kind, ConstraintKind::Concentric);
        assert_eq!(r.label, "Agent: constrain Test post to Test holder");
        assert_eq!(r.select, Some(SelectionTarget::Node(NodeId(post))));
    }

    #[test]
    fn constrain_default_kind() {
        let (w, holder, post) = holder_and_post();
        let explicit = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", Some(ConstraintKind::Concentric))).unwrap();
        let defaulted = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", None)).unwrap();
        assert_eq!(defaulted.command, explicit.command);
    }

    #[test]
    fn constrain_to_platform_hole() {
        let (w, _, post) = holder_and_post();
        let r = w.run(constrain_req(post, ParentArg::Platform(w.table.0), "bottom", "hole:C14", None)).unwrap();
        let at = w.holes.hole_at("C14".parse().unwrap()).unwrap();
        let Command::SetAttach { parent, attach: Attach::Constrained { constraints }, .. } = &r.command else { panic!() };
        assert_eq!(*parent, Parent::Platform(w.table));
        assert_eq!(
            constraints[0].parent,
            Feature::Axis { origin: at.extend(0.0), dir: DVec3::Z, radius: w.holes.thread_radius, hole: true }
        );
    }

    #[test]
    fn constrain_to_platform_top_needs_no_hole_grid() {
        let (w, _, post) = holder_and_post();
        let no_grid = |_: PlatformId| None;
        let trace = lab_optics::Trace::default();
        let ctx = Ctx { doc: &w.doc, catalog: &w.catalog, holes: &no_grid, features: &Plane, trace: &trace, stale: &[], bundles: &[] };
        let to = || ParentArg::Platform(w.table.0);
        assert!(resolve(&constrain_req(post, to(), "f1", "top", Some(ConstraintKind::Flush)), &ctx).is_ok());
        let e = resolve(&constrain_req(post, to(), "f1", "hole:C14", None), &ctx).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound, "{}", e.message);
    }

    #[test]
    fn constrain_unknown_feature_is_not_found() {
        let (w, holder, post) = holder_and_post();
        let e = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "f9", None)).err().unwrap();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.message, format!("node {holder} has no feature 'f9'; use features to list them"));
        let e = w.run(constrain_req(post, ParentArg::Node(holder), "zzz", "bore", None)).err().unwrap();
        assert_eq!(e.message, format!("node {post} has no feature 'zzz'; use features to list them"));
    }

    #[test]
    fn constrain_mismatched_features_are_refused() {
        let (w, _, post) = holder_and_post();
        let e = w.run(constrain_req(post, ParentArg::Platform(w.table.0), "bottom", "top", None)).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!(e.message, "these features can't be constrained to each other");
    }

    #[test]
    fn constrain_locked_node_is_refused() {
        let (mut w, holder, post) = holder_and_post();
        Command::SetLocked { id: NodeId(post), locked: true }.apply(&mut w.doc).unwrap();
        let e = w.run(constrain_req(post, ParentArg::Node(holder), "bottom", "bore", None)).err().unwrap();
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!(e.message, "node Test post is locked");
    }

    #[test]
    fn euler_round_trip() {
        for a in [[0.0, 0.0, 0.0], [30.0, 20.0, -10.0], [-170.0, 45.0, 80.0], [90.0, -60.0, 120.0]] {
            let b = quat_to_euler_deg(euler_deg_to_quat(a));
            assert!(euler_deg_to_quat(b).angle_between(euler_deg_to_quat(a)) < 1e-9, "{a:?} {b:?}");
            if a[1].abs() < 89.0 && a[0].abs() < 180.0 && a[2].abs() < 180.0 {
                for k in 0..3 {
                    assert!((a[k] - b[k]).abs() < 1e-6, "{a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn aim_mirror_targets_node_or_hole() {
        let mut doc = lab_core::sample::demo_document();
        let catalog = catalog();
        let m1 = doc.nodes.iter().find(|n| n.name == "M1").unwrap().id;
        let m2 = doc.nodes.iter().find(|n| n.name == "M2").unwrap().id;
        let pid = doc.platforms[0].id;
        let holes = Rc::new(lab_core::compute_holes(doc.platform(pid).unwrap()).unwrap());
        let root = crate::views::set_root(&doc, m1);
        let n = doc.node(root).unwrap().clone();
        Command::SetPlacement { id: root, position: n.position, rotation: DQuat::from_rotation_z(0.08) * n.rotation }
            .apply(&mut doc)
            .unwrap();

        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let get_holes = |id: PlatformId| (id == pid).then(|| holes.clone());
        let ctx = Ctx { doc: &doc, catalog: &catalog, holes: &get_holes, features: &Plane, trace: &trace, stale: &[], bundles: &[] };
        let r = resolve(
            &WriteRequest::AimMirror { node: m1.0, target: Some(m2.0), point: None, hole: None, platform: None },
            &ctx,
        )
        .unwrap();
        let mut aimed = doc.clone();
        r.command.apply(&mut aimed).unwrap();
        let after = lab_optics::trace_document(&aimed, &|p| catalog.get(p).cloned());
        assert!(after.radius_at(m2).is_some(), "target M2 should be hit after live aim_mirror");

        let r2 = resolve(
            &WriteRequest::AimMirror { node: m1.0, target: None, point: None, hole: Some(HoleArg::Label("C5".into())), platform: None },
            &ctx,
        )
        .unwrap();
        assert!(matches!(r2.command, Command::SetPlacement { .. } | Command::SetAttach { .. }));
        assert!(resolve(&WriteRequest::AimMirror { node: m1.0, target: Some(m2.0), point: Some([0.0, 0.0, 0.0]), hole: None, platform: None }, &ctx).is_err());
    }
}
