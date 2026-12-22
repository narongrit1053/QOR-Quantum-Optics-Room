//! Wire types for the live control channel: one JSON object per line each way.
//! Units are millimetres and degrees (ZYX Euler `[z, y, x]`).

use lab_core::ConstraintKind;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub const MAX_LINE: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub struct Envelope {
    pub v: u32,
    pub doc: Option<String>,
    pub request: Request,
}

#[derive(Debug, PartialEq)]
pub enum Request {
    Read(ReadRequest),
    Write(WriteRequest),
    App(AppRequest),
    View(ViewRequest),
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum ReadRequest {
    Status,
    List { platform: Option<u64> },
    Platforms,
    Holes { platform: u64 },
    Part { id: String },
    Catalog { search: String, limit: Option<usize> },
    Features { node: u64 },
    Beams,
    Bundles,
    Snapshot { path: Option<PathBuf>, width: Option<u32>, height: Option<u32> },
    /// The path tree of every beam (the Beam profile dock's menu), each end with its path key.
    BeamPaths,
    /// One path's caustic: `path` key, or the strongest path through `node`, or the first path.
    BeamProfile { path: Option<String>, node: Option<u64>, samples: Option<usize> },
    /// The beam at a world `point`, or at optical distance `z` along `path`.
    BeamAt { point: Option<[f64; 3]>, path: Option<String>, z: Option<f64> },
    BeamPins,
    /// Straight-line distance between two parts' origins (where the Measure tool snaps) or points.
    Measure { a: MeasureEnd, b: MeasureEnd },
    /// Platform presets for `platform_add`.
    Presets,
    /// The names `set_symbol` takes.
    Symbols,
    /// The Problems panel rows (mesh collisions included), optionally only one `kind` or the rows
    /// involving `node`.
    Problems { kind: Option<String>, node: Option<u64> },
}

/// A node id, or a room point `[x,y,z]`.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum MeasureEnd {
    Node(u64),
    Point([f64; 3]),
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum WriteRequest {
    Place(PlaceArgs),
    Stack(StackArgs),
    PlaceBundle(PlaceBundleArgs),
    Constrain(ConstrainArgs),
    Move { node: u64, position: Option<[f64; 3]>, rotation: Option<[f64; 3]> },
    SetParams { node: u64, params: Map<String, Value> },
    Rename { node: u64, name: String },
    Note { node: u64, text: String },
    /// The part's symbol in the 2D Diagram: a name from `symbols`, or "Auto".
    SetSymbol { node: u64, symbol: String },
    Remove { nodes: Vec<u64> },
    /// Frees an attached part into the room at its current world pose.
    Detach { node: u64 },
    /// Turns a mirror so its reflected beam hits `target` (a node), `hole` (with optional `platform`), or `point` (world mm).
    AimMirror { node: u64, target: Option<u64>, point: Option<[f64; 3]>, hole: Option<HoleArg>, platform: Option<u64> },
    /// A Beam Camera pin at a world `point` on a beam, or at `z` along `path`.
    PinAdd { point: Option<[f64; 3]>, path: Option<String>, z: Option<f64>, name: Option<String> },
    /// `pin` is the number shown in the Beam Camera panel (1 = first).
    PinRemove { pin: usize },
    PinRename { pin: usize, name: String },
    /// A hole-free zone on a platform: `shape` "rect" or "circle", platform-local mm.
    ZoneAdd {
        platform: u64,
        shape: String,
        center: Option<[f64; 2]>,
        size: Option<[f64; 2]>,
        radius: Option<f64>,
        name: Option<String>,
    },
    /// `zone` is the zone number (1 = first).
    ZoneEdit { platform: u64, zone: usize, center: Option<[f64; 2]>, size: Option<[f64; 2]>, radius: Option<f64>, name: Option<String> },
    ZoneRemove { platform: u64, zone: usize },
    /// Room size (a centred rectangle) and walls, mm.
    RoomSet { width: Option<f64>, depth: Option<f64>, height: Option<f64>, thickness: Option<f64> },
    /// Shows (true) or removes (false) the room's floor and walls.
    RoomWalls { on: bool },
    /// A table or breadboard from a preset (see `presets`), optionally at room `position` [x,y],
    /// turned `rotation` degrees, or on platform `on`.
    PlatformAdd { preset: String, position: Option<[f64; 2]>, rotation: Option<f64>, on: Option<u64> },
    Undo,
    Redo,
}

/// App-state requests (the downloadable catalog and reloading): no undo entry, no doc token,
/// not paced.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum AppRequest {
    Book { search: String, limit: Option<usize> },
    BookList,
    BookAdd { parts: Vec<String> },
    BookRemove { parts: Vec<String> },
    BookImport,
    Reload,
    /// new, open, save, save_as or export_svg: asks the user in the app first; answers at once
    /// with an id, then poll `file_status`.
    File { action: String },
    FileStatus,
    /// The Problems panel's "Check again": checks the setup anew and answers with the rows.
    Check { kind: Option<String>, node: Option<u64> },
}

/// What the user sees (view mode, camera, selection, the Beam profile dock): no undo entry, no doc
/// token, not paced; refused as busy while the user is in the middle of something.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum ViewRequest {
    /// `mode`: "3d", "top", "split" or "2d" (the 2D Diagram).
    SetView { mode: String },
    Frame { node: Option<u64>, platform: Option<u64>, all: Option<bool> },
    /// `stack`: the whole stack of the one node; `clear`: select nothing.
    Select { nodes: Option<Vec<u64>>, platform: Option<u64>, stack: Option<bool>, clear: Option<bool> },
    /// Opens the Beam profile dock on path `path` and outlines it in yellow in the view.
    ShowPath { path: String, overlay: Option<bool> },
    /// Calculates the beams anew: of `laser`, of the lasers through part `node`, or all. Answered
    /// when the result is in.
    RecalculateBeams { laser: Option<u64>, node: Option<u64> },
}

impl Request {
    /// The wire command name. Exhaustive on purpose: a new command must get a name here and a
    /// row in `live::tools`.
    pub fn cmd_name(&self) -> &'static str {
        match self {
            Self::Read(r) => match r {
                ReadRequest::Status => "status",
                ReadRequest::List { .. } => "list",
                ReadRequest::Platforms => "platforms",
                ReadRequest::Holes { .. } => "holes",
                ReadRequest::Part { .. } => "part",
                ReadRequest::Catalog { .. } => "catalog",
                ReadRequest::Features { .. } => "features",
                ReadRequest::Beams => "beams",
                ReadRequest::Bundles => "bundles",
                ReadRequest::Snapshot { .. } => "snapshot",
                ReadRequest::BeamPaths => "beam_paths",
                ReadRequest::BeamProfile { .. } => "beam_profile",
                ReadRequest::BeamAt { .. } => "beam_at",
                ReadRequest::BeamPins => "beam_pins",
                ReadRequest::Measure { .. } => "measure",
                ReadRequest::Presets => "presets",
                ReadRequest::Symbols => "symbols",
                ReadRequest::Problems { .. } => "problems",
            },
            Self::Write(w) => match w {
                WriteRequest::Place(_) => "place",
                WriteRequest::Stack(_) => "stack",
                WriteRequest::PlaceBundle(_) => "place_bundle",
                WriteRequest::Constrain(_) => "constrain",
                WriteRequest::Move { .. } => "move",
                WriteRequest::SetParams { .. } => "set_params",
                WriteRequest::Rename { .. } => "rename",
                WriteRequest::Note { .. } => "note",
                WriteRequest::SetSymbol { .. } => "set_symbol",
                WriteRequest::Remove { .. } => "remove",
                WriteRequest::Detach { .. } => "detach",
                WriteRequest::AimMirror { .. } => "aim_mirror",
                WriteRequest::PinAdd { .. } => "pin_add",
                WriteRequest::PinRemove { .. } => "pin_remove",
                WriteRequest::PinRename { .. } => "pin_rename",
                WriteRequest::ZoneAdd { .. } => "zone_add",
                WriteRequest::ZoneEdit { .. } => "zone_edit",
                WriteRequest::ZoneRemove { .. } => "zone_remove",
                WriteRequest::RoomSet { .. } => "room_set",
                WriteRequest::RoomWalls { .. } => "room_walls",
                WriteRequest::PlatformAdd { .. } => "platform_add",
                WriteRequest::Undo => "undo",
                WriteRequest::Redo => "redo",
            },
            Self::App(a) => match a {
                AppRequest::Book { .. } => "book",
                AppRequest::BookList => "book_list",
                AppRequest::BookAdd { .. } => "book_add",
                AppRequest::BookRemove { .. } => "book_remove",
                AppRequest::BookImport => "book_import",
                AppRequest::Reload => "reload",
                AppRequest::File { .. } => "file",
                AppRequest::FileStatus => "file_status",
                AppRequest::Check { .. } => "check",
            },
            Self::View(v) => match v {
                ViewRequest::SetView { .. } => "set_view",
                ViewRequest::Frame { .. } => "frame",
                ViewRequest::Select { .. } => "select",
                ViewRequest::ShowPath { .. } => "show_path",
                ViewRequest::RecalculateBeams { .. } => "recalculate_beams",
            },
        }
    }
}

impl AppRequest {
    /// False for the reads, which are answered even while LabSetup is busy.
    pub fn mutates(&self) -> bool {
        !matches!(self, Self::Book { .. } | Self::BookList | Self::FileStatus | Self::Check { .. })
    }
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct PlaceArgs {
    pub part: String,
    #[serde(flatten)]
    pub at: PlaceAt,
    pub name: Option<String>,
    pub rotate_z: Option<f64>,
}

/// Untagged: the variant is told apart by which keys are present.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum PlaceAt {
    Hole { platform: u64, hole: HoleArg },
    Mate { on: u64, conn: String, parent_conn: String, slide: Option<f64>, twist: Option<f64> },
    /// Off the hole grid on a platform: `[x,y]` platform-local mm, standing on its top.
    Platform { platform: u64, position: [f64; 2] },
    Free { parent: Option<ParentArg>, position: [f64; 3], rotation: Option<[f64; 3]> },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum HoleArg {
    Label(String),
    Index([i32; 2]),
}

/// `"room"`, `{"platform":1}` or `{"node":5}`.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentArg {
    Room,
    Platform(u64),
    Node(u64),
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct StackArgs {
    pub platform: u64,
    pub hole: HoleArg,
    pub holder: String,
    pub post: String,
    pub mount: String,
    pub base: Option<String>,
    pub optic: Option<String>,
    pub axis_height: Option<f64>,
    pub slide: Option<f64>,
    pub rotate_z: Option<f64>,
}

/// A saved library bundle with its anchor on a platform hole, turned about the hole by `rotate_z`.
#[derive(Debug, PartialEq, Deserialize)]
pub struct PlaceBundleArgs {
    pub name: String,
    pub platform: u64,
    pub hole: HoleArg,
    pub rotate_z: Option<f64>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ConstrainArgs {
    pub node: u64,
    pub to: ParentArg,
    pub constraints: Vec<ConstraintArg>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ConstraintArg {
    pub child: String,
    pub parent: String,
    #[serde(default, deserialize_with = "kind_lower")]
    pub kind: Option<ConstraintKind>,
    pub offset: Option<f64>,
    pub angle: Option<f64>,
    pub flip: Option<bool>,
    pub lock_rotation: Option<bool>,
}

/// The wire spells constraint kinds in lower case; `lab_core` serialises PascalCase.
fn kind_lower<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ConstraintKind>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|s| match s.as_str() {
            "mate" => Ok(ConstraintKind::Mate),
            "flush" => Ok(ConstraintKind::Flush),
            "concentric" => Ok(ConstraintKind::Concentric),
            "angle" => Ok(ConstraintKind::Angle),
            _ => Err(serde::de::Error::custom(format!(
                "unknown constraint kind `{s}`, expected mate, flush, concentric or angle"
            ))),
        })
        .transpose()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    BadRequest,
    NotFound,
    Refused,
    Busy,
    DocChanged,
    Disabled,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "bad_request",
            Self::NotFound => "not_found",
            Self::Refused => "refused",
            Self::Busy => "busy",
            Self::DocChanged => "doc_changed",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct LiveError {
    pub code: ErrorCode,
    pub message: String,
}

impl LiveError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    fn bad(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }
}

/// Deserialize `{cmd, args}`. Unit commands may reject an `args` key and struct ones need
/// it, so when args is absent or empty try both shapes.
fn decode<T: for<'a> Deserialize<'a>>(cmd: &Value, args: Option<&Value>) -> Result<T, serde_json::Error> {
    let with = |a: Option<Value>| {
        let mut m = Map::new();
        m.insert("cmd".into(), cmd.clone());
        if let Some(a) = a {
            m.insert("args".into(), a);
        }
        serde_json::from_value::<T>(Value::Object(m))
    };
    let empty = args.map_or(true, |a| a.as_object().is_some_and(|o| o.is_empty()));
    match with(args.cloned()) {
        Err(_) if empty => with(None).or_else(|_| with(Some(json!({})))),
        r => r,
    }
}

/// `args` keys each command accepts (spec: an unknown argument is `bad_request`). serde
/// ignores unknown keys, and `deny_unknown_fields` does not work with flatten/untagged.
const ARGS: &[(&str, &[&str])] = &[
    ("status", &[]),
    ("list", &["platform"]),
    ("platforms", &[]),
    ("holes", &["platform"]),
    ("part", &["id"]),
    ("catalog", &["search", "limit"]),
    ("features", &["node"]),
    ("beams", &[]),
    ("snapshot", &["path", "width", "height"]),
    ("beam_paths", &[]),
    ("beam_profile", &["path", "node", "samples"]),
    ("beam_at", &["point", "path", "z"]),
    ("beam_pins", &[]),
    ("measure", &["a", "b"]),
    ("presets", &[]),
    ("symbols", &[]),
    ("problems", &["kind", "node"]),
    ("check", &["kind", "node"]),
    (
        "place",
        &[
            "part", "name", "rotate_z", "platform", "hole", "on", "conn", "parent_conn", "slide", "twist", "parent",
            "position", "rotation",
        ],
    ),
    ("stack", &["platform", "hole", "holder", "post", "mount", "base", "optic", "axis_height", "slide", "rotate_z"]),
    ("constrain", &["node", "to", "constraints"]),
    ("move", &["node", "position", "rotation"]),
    ("set_params", &["node", "params"]),
    ("rename", &["node", "name"]),
    ("note", &["node", "text"]),
    ("set_symbol", &["node", "symbol"]),
    ("remove", &["nodes"]),
    ("detach", &["node"]),
    ("aim_mirror", &["node", "target", "point", "hole", "platform"]),
    ("pin_add", &["point", "path", "z", "name"]),
    ("pin_remove", &["pin"]),
    ("pin_rename", &["pin", "name"]),
    ("zone_add", &["platform", "shape", "center", "size", "radius", "name"]),
    ("zone_edit", &["platform", "zone", "center", "size", "radius", "name"]),
    ("zone_remove", &["platform", "zone"]),
    ("room_set", &["width", "depth", "height", "thickness"]),
    ("room_walls", &["on"]),
    ("platform_add", &["preset", "position", "rotation", "on"]),
    ("undo", &[]),
    ("redo", &[]),
    ("book", &["search", "limit"]),
    ("book_list", &[]),
    ("book_add", &["parts"]),
    ("book_remove", &["parts"]),
    ("book_import", &[]),
    ("reload", &[]),
    ("file", &["action"]),
    ("file_status", &[]),
    ("set_view", &["mode"]),
    ("frame", &["node", "platform", "all"]),
    ("select", &["nodes", "platform", "stack", "clear"]),
    ("show_path", &["path", "overlay"]),
    ("recalculate_beams", &["laser", "node"]),
];
const CONSTRAINT_ARGS: &[&str] = &["child", "parent", "kind", "offset", "angle", "flip", "lock_rotation"];

fn check_keys(obj: Option<&Map<String, Value>>, allowed: &[&str], what: &str) -> Result<(), LiveError> {
    match obj.into_iter().flat_map(|o| o.keys()).find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(LiveError::bad(format!("unknown argument '{k}' for {what}"))),
        None => Ok(()),
    }
}

pub fn parse_line(line: &str) -> Result<Envelope, LiveError> {
    let val: Value = serde_json::from_str(line).map_err(|e| LiveError::bad(format!("invalid JSON: {e}")))?;
    let obj = val.as_object().ok_or_else(|| LiveError::bad("request must be a JSON object"))?;
    if obj.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(LiveError::bad("unsupported protocol version: field \"v\" must be 1"));
    }
    let doc = match obj.get("doc") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(LiveError::bad("field \"doc\" must be a string")),
    };
    let cmd = obj.get("cmd").ok_or_else(|| LiveError::bad("missing field \"cmd\""))?;
    let args = obj.get("args");
    let request = match (
        decode::<ReadRequest>(cmd, args),
        decode::<WriteRequest>(cmd, args),
        decode::<AppRequest>(cmd, args),
        decode::<ViewRequest>(cmd, args),
    ) {
        (Ok(r), ..) => Request::Read(r),
        (_, Ok(w), ..) => Request::Write(w),
        (_, _, Ok(a), _) => Request::App(a),
        (.., Ok(v)) => Request::View(v),
        // Each enum rejects the others' commands as unknown; report the one that knew it.
        (Err(re), Err(we), Err(ae), Err(ve)) => {
            let unknown = |e: &serde_json::Error| e.to_string().contains("unknown variant");
            let e = [re, ae, ve].into_iter().find(|e| !unknown(e)).unwrap_or(we);
            return Err(LiveError::bad(e.to_string()));
        }
    };
    let name = cmd.as_str().unwrap_or_default();
    if let Some((_, allowed)) = ARGS.iter().find(|(c, _)| *c == name) {
        check_keys(args.and_then(Value::as_object), allowed, name)?;
    }
    if let Request::Write(WriteRequest::Constrain(_)) = &request {
        for c in args.and_then(|a| a.get("constraints")).and_then(Value::as_array).into_iter().flatten() {
            check_keys(c.as_object(), CONSTRAINT_ARGS, "a constraint")?;
        }
    }
    // Untagged PlaceAt falls through to Free when hole/mate keys are incomplete, silently
    // dropping them; refuse instead of placing the part somewhere the agent did not ask.
    let has = |k: &str| args.and_then(|a| a.get(k)).is_some();
    if let Request::Write(WriteRequest::Place(_)) = &request
        && has("hole")
        && has("position")
    {
        return Err(LiveError::bad("place takes 'hole' or 'position', not both"));
    }
    if let Request::Write(WriteRequest::Place(PlaceArgs { at: PlaceAt::Free { .. }, .. })) = &request {
        if has("platform") && has("position") {
            return Err(LiveError::bad("place on a platform takes 'position' [x,y] in platform mm (it stands on the top)"));
        }
        if has("platform") || has("hole") {
            return Err(LiveError::bad("place in a hole needs both 'platform' and 'hole'"));
        }
        if has("on") || has("conn") || has("parent_conn") {
            return Err(LiveError::bad("place on a part needs 'on', 'conn' and 'parent_conn'"));
        }
    }
    Ok(Envelope { v: 1, doc, request })
}

// Built by hand because serde_json's map sorts keys; the wire order is ok, doc, result/error.
pub fn ok_line(doc: &str, result: Value) -> String {
    format!("{{\"ok\":true,\"doc\":{},\"result\":{result}}}\n", Value::from(doc))
}

pub fn err_line(doc: &str, e: &LiveError) -> String {
    let err = json!({"code": e.code.as_str(), "message": e.message});
    format!("{{\"ok\":false,\"doc\":{},\"error\":{err}}}\n", Value::from(doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Request {
        parse_line(s).unwrap_or_else(|e| panic!("{s}: {e:?}")).request
    }
    fn r(x: ReadRequest) -> Request {
        Request::Read(x)
    }
    fn w(x: WriteRequest) -> Request {
        Request::Write(x)
    }

    #[test]
    fn app_requests_parse() {
        assert_eq!(
            p(r#"{"v":1,"cmd":"book_add","args":{"parts":["PBS122"]}}"#),
            Request::App(AppRequest::BookAdd { parts: vec!["PBS122".into()] })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"reload"}"#), Request::App(AppRequest::Reload));
        let e = parse_line(r#"{"v":1,"cmd":"book","args":{"search":"pbs","colour":1}}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
        assert!(!AppRequest::BookList.mutates());
        assert!(AppRequest::BookImport.mutates());
        assert_eq!(p(r#"{"v":1,"cmd":"file","args":{"action":"save"}}"#), Request::App(AppRequest::File { action: "save".into() }));
        assert_eq!(p(r#"{"v":1,"cmd":"file_status"}"#), Request::App(AppRequest::FileStatus));
        assert!(!AppRequest::FileStatus.mutates());
    }

    #[test]
    fn problems_and_check_parse() {
        assert_eq!(p(r#"{"v":1,"cmd":"problems"}"#), r(ReadRequest::Problems { kind: None, node: None }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"problems","args":{"kind":"collision","node":7}}"#),
            r(ReadRequest::Problems { kind: Some("collision".into()), node: Some(7) })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"check"}"#), Request::App(AppRequest::Check { kind: None, node: None }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"check","args":{"node":3}}"#),
            Request::App(AppRequest::Check { kind: None, node: Some(3) })
        );
        assert!(!AppRequest::Check { kind: None, node: None }.mutates());
        let e = parse_line(r#"{"v":1,"cmd":"problems","args":{"severity":"note"}}"#).unwrap_err();
        assert!(e.message.contains("'severity' for problems"), "{}", e.message);
    }

    #[test]
    fn parses_every_command() {
        let env = parse_line(r#"{"v":1,"cmd":"status","doc":"d1"}"#).unwrap();
        assert_eq!((env.v, env.doc.as_deref()), (1, Some("d1")));
        assert_eq!(env.request, r(ReadRequest::Status));
        assert_eq!(p(r#"{"v":1,"cmd":"list"}"#), r(ReadRequest::List { platform: None }));
        assert_eq!(p(r#"{"v":1,"cmd":"list","args":{"platform":2}}"#), r(ReadRequest::List { platform: Some(2) }));
        assert_eq!(p(r#"{"v":1,"cmd":"platforms","args":{}}"#), r(ReadRequest::Platforms));
        assert_eq!(p(r#"{"v":1,"cmd":"holes","args":{"platform":1}}"#), r(ReadRequest::Holes { platform: 1 }));
        assert_eq!(p(r#"{"v":1,"cmd":"part","args":{"id":"KM100"}}"#), r(ReadRequest::Part { id: "KM100".into() }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"catalog","args":{"search":"mirror","limit":5}}"#),
            r(ReadRequest::Catalog { search: "mirror".into(), limit: Some(5) })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"features","args":{"node":3}}"#), r(ReadRequest::Features { node: 3 }));
        assert_eq!(p(r#"{"v":1,"cmd":"beams"}"#), r(ReadRequest::Beams));
        assert_eq!(
            p(r#"{"v":1,"cmd":"snapshot","args":{"path":"a.png","width":640}}"#),
            r(ReadRequest::Snapshot { path: Some("a.png".into()), width: Some(640), height: None })
        );

        let place = |at, name: Option<&str>| {
            w(WriteRequest::Place(PlaceArgs { part: "x".into(), at, name: name.map(Into::into), rotate_z: None }))
        };
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","platform":1,"hole":"C14"}}"#),
            place(PlaceAt::Hole { platform: 1, hole: HoleArg::Label("C14".into()) }, None)
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","platform":1,"hole":[13,2],"name":"m"}}"#),
            place(PlaceAt::Hole { platform: 1, hole: HoleArg::Index([13, 2]) }, Some("m"))
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","on":4,"conn":"a","parent_conn":"b","slide":1.5}}"#),
            place(
                PlaceAt::Mate { on: 4, conn: "a".into(), parent_conn: "b".into(), slide: Some(1.5), twist: None },
                None
            )
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","parent":{"node":5},"position":[1,2,3],"rotation":[0,0,90]}}"#),
            place(
                PlaceAt::Free {
                    parent: Some(ParentArg::Node(5)),
                    position: [1.0, 2.0, 3.0],
                    rotation: Some([0.0, 0.0, 90.0])
                },
                None
            )
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","position":[0,0,0]}}"#),
            place(PlaceAt::Free { parent: None, position: [0.0; 3], rotation: None }, None)
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"stack","args":{"platform":1,"hole":"A1","holder":"h","post":"p","mount":"m","axis_height":50}}"#),
            w(WriteRequest::Stack(StackArgs {
                platform: 1,
                hole: HoleArg::Label("A1".into()),
                holder: "h".into(),
                post: "p".into(),
                mount: "m".into(),
                base: None,
                optic: None,
                axis_height: Some(50.0),
                slide: None,
                rotate_z: None
            }))
        );
        let c = |kind| ConstraintArg {
            child: "c".into(),
            parent: "p".into(),
            kind,
            offset: None,
            angle: None,
            flip: None,
            lock_rotation: None,
        };
        for (to, want) in [
            (r#""room""#, ParentArg::Room),
            (r#"{"platform":1}"#, ParentArg::Platform(1)),
            (r#"{"node":5}"#, ParentArg::Node(5)),
        ] {
            let line = format!(
                r#"{{"v":1,"cmd":"constrain","args":{{"node":2,"to":{to},"constraints":[{{"child":"c","parent":"p"}},{{"child":"c","parent":"p","kind":"flush"}}]}}}}"#
            );
            assert_eq!(
                p(&line),
                w(WriteRequest::Constrain(ConstrainArgs {
                    node: 2,
                    to: want,
                    constraints: vec![c(None), c(Some(ConstraintKind::Flush))]
                }))
            );
        }
        assert_eq!(
            p(r#"{"v":1,"cmd":"move","args":{"node":1,"position":[1,2,3]}}"#),
            w(WriteRequest::Move { node: 1, position: Some([1.0, 2.0, 3.0]), rotation: None })
        );
        let params = serde_json::from_str::<Map<String, Value>>(r#"{"k":1}"#).unwrap();
        assert_eq!(
            p(r#"{"v":1,"cmd":"set_params","args":{"node":1,"params":{"k":1}}}"#),
            w(WriteRequest::SetParams { node: 1, params })
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"rename","args":{"node":1,"name":"n"}}"#),
            w(WriteRequest::Rename { node: 1, name: "n".into() })
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"note","args":{"node":1,"text":"t"}}"#),
            w(WriteRequest::Note { node: 1, text: "t".into() })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"remove","args":{"nodes":[1,2]}}"#), w(WriteRequest::Remove { nodes: vec![1, 2] }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"aim_mirror","args":{"node":7,"hole":"C14"}}"#),
            w(WriteRequest::AimMirror {
                node: 7,
                target: None,
                point: None,
                hole: Some(HoleArg::Label("C14".into())),
                platform: None,
            })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"beam_paths"}"#), r(ReadRequest::BeamPaths));
        assert_eq!(
            p(r#"{"v":1,"cmd":"beam_profile","args":{"path":"1:5a,x"}}"#),
            r(ReadRequest::BeamProfile { path: Some("1:5a,x".into()), node: None, samples: None })
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"beam_at","args":{"point":[1,2,3]}}"#),
            r(ReadRequest::BeamAt { point: Some([1.0, 2.0, 3.0]), path: None, z: None })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"beam_pins"}"#), r(ReadRequest::BeamPins));
        assert_eq!(
            p(r#"{"v":1,"cmd":"pin_add","args":{"path":"k","z":5,"name":"n"}}"#),
            w(WriteRequest::PinAdd { point: None, path: Some("k".into()), z: Some(5.0), name: Some("n".into()) })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"pin_remove","args":{"pin":2}}"#), w(WriteRequest::PinRemove { pin: 2 }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"pin_rename","args":{"pin":1,"name":"W"}}"#),
            w(WriteRequest::PinRename { pin: 1, name: "W".into() })
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"measure","args":{"a":5,"b":[1,2,3]}}"#),
            r(ReadRequest::Measure { a: MeasureEnd::Node(5), b: MeasureEnd::Point([1.0, 2.0, 3.0]) })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"presets"}"#), r(ReadRequest::Presets));
        assert_eq!(p(r#"{"v":1,"cmd":"symbols"}"#), r(ReadRequest::Symbols));
        assert_eq!(
            p(r#"{"v":1,"cmd":"zone_add","args":{"platform":1,"shape":"circle","center":[0,0],"radius":40}}"#),
            w(WriteRequest::ZoneAdd { platform: 1, shape: "circle".into(), center: Some([0.0, 0.0]), size: None, radius: Some(40.0), name: None })
        );
        assert_eq!(
            p(r#"{"v":1,"cmd":"zone_edit","args":{"platform":1,"zone":2,"name":"Pump"}}"#),
            w(WriteRequest::ZoneEdit { platform: 1, zone: 2, center: None, size: None, radius: None, name: Some("Pump".into()) })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"zone_remove","args":{"platform":1,"zone":1}}"#), w(WriteRequest::ZoneRemove { platform: 1, zone: 1 }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"room_set","args":{"width":7000}}"#),
            w(WriteRequest::RoomSet { width: Some(7000.0), depth: None, height: None, thickness: None })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"room_walls","args":{"on":true}}"#), w(WriteRequest::RoomWalls { on: true }));
        assert_eq!(
            p(r#"{"v":1,"cmd":"platform_add","args":{"preset":"x","position":[1,2]}}"#),
            w(WriteRequest::PlatformAdd { preset: "x".into(), position: Some([1.0, 2.0]), rotation: None, on: None })
        );
        assert_eq!(p(r#"{"v":1,"cmd":"undo"}"#), w(WriteRequest::Undo));
        assert_eq!(p(r#"{"v":1,"cmd":"redo"}"#), w(WriteRequest::Redo));
    }

    #[test]
    fn view_requests_parse() {
        let v = |s: &str| match p(s) {
            Request::View(v) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(v(r#"{"v":1,"cmd":"set_view","args":{"mode":"top"}}"#), ViewRequest::SetView { mode: "top".into() });
        assert_eq!(v(r#"{"v":1,"cmd":"frame","args":{"node":5}}"#), ViewRequest::Frame { node: Some(5), platform: None, all: None });
        assert_eq!(
            v(r#"{"v":1,"cmd":"select","args":{"nodes":[5],"stack":true}}"#),
            ViewRequest::Select { nodes: Some(vec![5]), platform: None, stack: Some(true), clear: None }
        );
        assert_eq!(v(r#"{"v":1,"cmd":"show_path","args":{"path":"1:x"}}"#), ViewRequest::ShowPath { path: "1:x".into(), overlay: None });
        let e = parse_line(r#"{"v":1,"cmd":"set_view","args":{"mode":"top","zoom":2}}"#).unwrap_err();
        assert!(e.message.contains("'zoom' for set_view"), "{}", e.message);
        let e = parse_line(r#"{"v":1,"cmd":"show_path"}"#).unwrap_err();
        assert!(e.message.contains("path"), "{}", e.message);
    }

    #[test]
    fn rejects_bad_requests() {
        for (line, needle) in [
            ("", ""),
            ("{", ""),
            (r#"{"v":2,"cmd":"status"}"#, "v"),
            (r#"{"v":1,"cmd":"frobnicate"}"#, "frobnicate"),
            (r#"{"v":1,"cmd":"rename","args":{"node":1}}"#, "name"),
            (
                r#"{"v":1,"cmd":"constrain","args":{"node":1,"to":"room","constraints":[{"child":"a","parent":"b","kind":"weld"}]}}"#,
                "weld",
            ),
        ] {
            let e = parse_line(line).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest, "{line}");
            assert!(e.message.contains(needle), "{line}: {}", e.message);
        }
    }

    #[test]
    fn place_partial_hole_args_is_bad_request() {
        for (line, needle) in [
            (r#"{"v":1,"cmd":"place","args":{"part":"x","platform":1,"position":[0,0,0]}}"#, "[x,y] in platform mm"),
            (r#"{"v":1,"cmd":"place","args":{"part":"x","hole":"C14","position":[0,0,0]}}"#, "'hole' or 'position', not both"),
            (r#"{"v":1,"cmd":"place","args":{"part":"x","platform":1,"hole":"C14","position":[0,0]}}"#, "'hole' or 'position', not both"),
            (r#"{"v":1,"cmd":"place","args":{"part":"x","hole":"C14","parent":"room","position":[0,0,0]}}"#, "not both"),
        ] {
            let e = parse_line(line).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest, "{line}");
            assert!(e.message.contains(needle), "{line}: {}", e.message);
        }
    }

    #[test]
    fn place_on_platform_and_detach_parse() {
        assert_eq!(
            p(r#"{"v":1,"cmd":"place","args":{"part":"x","platform":1,"position":[120,-40],"rotate_z":90}}"#),
            w(WriteRequest::Place(PlaceArgs {
                part: "x".into(),
                at: PlaceAt::Platform { platform: 1, position: [120.0, -40.0] },
                name: None,
                rotate_z: Some(90.0)
            }))
        );
        assert_eq!(p(r#"{"v":1,"cmd":"detach","args":{"node":5}}"#), w(WriteRequest::Detach { node: 5 }));
        assert!(parse_line(r#"{"v":1,"cmd":"detach","args":{"node":5,"to":"room"}}"#).is_err());
    }

    #[test]
    fn place_partial_mate_args_is_bad_request() {
        let line = r#"{"v":1,"cmd":"place","args":{"part":"x","on":4,"conn":"a","position":[0,0,0]}}"#;
        let e = parse_line(line).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
        assert!(e.message.contains("'on', 'conn' and 'parent_conn'"), "{}", e.message);
    }

    #[test]
    fn unknown_argument_is_bad_request() {
        for (line, needle) in [
            (r#"{"v":1,"cmd":"place","args":{"part":"x","position":[0,0,0],"rotatez":90}}"#, "'rotatez' for place"),
            (r#"{"v":1,"cmd":"move","args":{"node":1,"pos":[1,2,3]}}"#, "'pos' for move"),
            (
                r#"{"v":1,"cmd":"constrain","args":{"node":1,"to":"room","constraints":[{"child":"a","parent":"b","offest":1}]}}"#,
                "'offest' for a constraint",
            ),
        ] {
            let e = parse_line(line).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest, "{line}");
            assert!(e.message.contains(needle), "{line}: {}", e.message);
        }
    }

    #[test]
    fn response_lines() {
        assert_eq!(ok_line("d1", json!({"x":1})), "{\"ok\":true,\"doc\":\"d1\",\"result\":{\"x\":1}}\n");
        let l = err_line("d1", &LiveError::new(ErrorCode::NotFound, "no node 9"));
        assert!(l.contains("\"code\":\"not_found\"") && l.ends_with('\n'), "{l}");
    }
}
