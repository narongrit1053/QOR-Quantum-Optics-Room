//! The one list of live commands: drives `labsetup-cli live --help`, the request line the CLI and
//! the MCP server send, and the MCP tool list. A command missing here fails `table_covers_every_command`.

use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Read,
    Write,
    App,
    View,
}

pub struct Tool {
    /// CLI spelling, e.g. `place-bundle`; the wire name is this with `-` turned into `_`.
    pub cmd: &'static str,
    pub group: Group,
    /// The flags column of `live --help`.
    pub usage: &'static str,
    pub summary: &'static str,
    /// A full CLI example line.
    pub example: &'static str,
    pub example_args: fn() -> Value,
    /// JSON Schema of the args object, without `pid`/`doc`.
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}
fn int(d: &str) -> Value {
    json!({"type": "integer", "description": d})
}
fn num(d: &str) -> Value {
    json!({"type": "number", "description": d})
}
fn text(d: &str) -> Value {
    json!({"type": "string", "description": d})
}
fn vec3(d: &str) -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3, "description": d})
}
fn strings(d: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": d})
}
fn none() -> Value {
    obj(json!({}), &[])
}
fn empty() -> Value {
    json!({})
}
// shortcut: no oneOf/anyOf in schemas (some agent CLIs reject them); alternatives are told in descriptions.
fn hole() -> Value {
    text("hole label like C14")
}
fn problem_filter() -> Value {
    obj(
        json!({
            "kind": text("only this kind: blocked, clipped, collision, unattached, off_table, back_reflection or height_change"),
            "node": int("only rows involving this node"),
        }),
        &[],
    )
}
fn parent() -> Value {
    json!({"type": "object", "description": "{\"platform\": ID}, {\"node\": ID}, or {\"room\": null} for the room"})
}

const TOOLS: &[Tool] = &[
    // Reads
    Tool {
        cmd: "status",
        group: Group::Read,
        usage: "",
        summary: "the open project and its doc token (pass it as doc on writes); beams_out_of_date lists the lasers to recalculate",
        example: "live status",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "list",
        group: Group::Read,
        usage: "[--platform ID]",
        summary: "parts with ids, names, parents and poses",
        example: "live list --platform 1",
        example_args: || json!({"platform": 1}),
        schema: || obj(json!({"platform": int("only parts on this platform")}), &[]),
    },
    Tool {
        cmd: "platforms",
        group: Group::Read,
        usage: "",
        summary: "breadboards and tables with their ids",
        example: "live platforms",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "holes",
        group: Group::Read,
        usage: "--platform ID",
        summary: "the hole grid of a platform (labels like C14)",
        example: "live holes --platform 1",
        example_args: || json!({"platform": 1}),
        schema: || obj(json!({"platform": int("platform id")}), &["platform"]),
    },
    Tool {
        cmd: "part",
        group: Group::Read,
        usage: "--id CATALOG_ID",
        summary: "one catalog part: size, connectors, parameters",
        example: "live part --id thorlabs:KM100",
        example_args: || json!({"id": "thorlabs:KM100"}),
        schema: || obj(json!({"id": text("catalog id like thorlabs:KM100")}), &["id"]),
    },
    Tool {
        cmd: "catalog",
        group: Group::Read,
        usage: "--search TEXT [--limit N]",
        summary: "parts in the library",
        example: "live catalog --search \"post holder\" --limit 10",
        example_args: || json!({"search": "post holder", "limit": 10}),
        schema: || obj(json!({"search": text("words to match"), "limit": int("most rows to return")}), &["search"]),
    },
    Tool {
        cmd: "features",
        group: Group::Read,
        usage: "--node ID",
        summary: "a placed part's named features (faces, axes) for constrain",
        example: "live features --node 5",
        example_args: || json!({"node": 5}),
        schema: || obj(json!({"node": int("node id")}), &["node"]),
    },
    Tool {
        cmd: "beams",
        group: Group::Read,
        usage: "",
        summary: "beam pieces of the last calculation, each with its laser (source) and out_of_date: true when the setup changed since (then recalculate-beams)",
        example: "live beams",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "bundles",
        group: Group::Read,
        usage: "",
        summary: "saved library bundles (name, group, parts)",
        example: "live bundles",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "snapshot",
        group: Group::Read,
        usage: "[--path FILE] [--width N] [--height N]",
        summary: "render the 3D view to a PNG",
        example: "live snapshot --path view.png",
        example_args: || json!({"path": "view.png"}),
        schema: || {
            obj(
                json!({"path": text("absolute PNG path to write; a temp file when left out"), "width": int("pixels, default 1280"), "height": int("pixels, default 800")}),
                &[],
            )
        },
    },
    Tool {
        cmd: "beam-paths",
        group: Group::Read,
        usage: "",
        summary: "every beam path as a tree that branches at each splitter (T/R, p/s, power %, length); each end has a path key",
        example: "live beam-paths",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "beam-profile",
        group: Group::Read,
        usage: "[--path KEY | --node ID] [--samples N]",
        summary: "one path's beam: radius samples [z,w] along it, waists (w0, zR), each optic's aperture fill, power and polarization steps, other splitter outputs",
        example: "live beam-profile --path \"1:5out,x\" --samples 40",
        example_args: || json!({"path": "1:5out,x", "samples": 40}),
        schema: || {
            obj(
                json!({"path": text("path key from beam_paths"), "node": int("or: the strongest path through this part"), "samples": int("radius samples, default 50")}),
                &[],
            )
        },
    },
    Tool {
        cmd: "beam-at",
        group: Group::Read,
        usage: "(--point \"[x,y,z]\" | --path KEY --z MM)",
        summary: "the beam at a point (within 2 mm) or z mm along a path: 1/e2 diameter, power share of the source, height, curvature, pass",
        example: "live beam-at --path \"1:5out,x\" --z 250",
        example_args: || json!({"path": "1:5out,x", "z": 250}),
        schema: || obj(json!({"point": vec3("[x,y,z] mm on a beam"), "path": text("path key"), "z": num("mm along the path")}), &[]),
    },
    Tool {
        cmd: "beam-pins",
        group: Group::Read,
        usage: "",
        summary: "the Beam Camera pins with the beam at each",
        example: "live beam-pins",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "measure",
        group: Group::Read,
        usage: "--a NODE|\"[x,y,z]\" --b NODE|\"[x,y,z]\"",
        summary: "distance between two parts' origins (as the Measure tool snaps) or room points: distance, dx, dy, dz",
        example: "live measure --a 5 --b 7",
        example_args: || json!({"a": 5, "b": 7}),
        schema: || obj(json!({"a": json!({"description": "node id, or [x,y,z] mm"}), "b": json!({"description": "node id, or [x,y,z] mm"})}), &["a", "b"]),
    },
    Tool {
        cmd: "presets",
        group: Group::Read,
        usage: "",
        summary: "table and breadboard presets for platform-add",
        example: "live presets",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "symbols",
        group: Group::Read,
        usage: "",
        summary: "the 2D Diagram symbols that set-symbol takes; list shows each part's current choice as symbol_2d",
        example: "live symbols",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "problems",
        group: Group::Read,
        usage: "[--kind KIND] [--node ID]",
        summary: "the Problems panel rows (mesh collisions, blocked/clipped beams, ...): kind, label, severity problem|note, message, nodes",
        example: "live problems --kind collision --node 5",
        example_args: || json!({"kind": "collision", "node": 5}),
        schema: problem_filter,
    },
    // Writes
    Tool {
        cmd: "place",
        group: Group::Write,
        usage: "--part ID, then one of --platform ID --hole C14 | --platform ID --position \"[x,y]\" | --on NODE --conn NAME --parent-conn NAME\n             [--slide MM] [--twist DEG] | --position \"[x,y,z]\" [--rotation \"[z,y,x]\"]; optional --name TEXT --rotate-z DEG",
        summary: "add a part: in a platform hole (platform+hole), off-grid on a platform (platform + position [x,y] platform mm, on its top), on another part's connector (on+conn+parent_conn), or free in the room (position [x,y,z])",
        example: "live place --part thorlabs:KM100 --platform 1 --hole C14 --rotate-z 90 --doc TOKEN",
        example_args: || json!({"part": "thorlabs:KM100", "platform": 1, "hole": "C14", "rotate_z": 90}),
        schema: || {
            obj(
                json!({
                    "part": text("catalog id"),
                    "platform": int("platform id, with hole or with position [x,y]"),
                    "hole": hole(),
                    "on": int("node to mount on, with conn and parent_conn"),
                    "conn": text("connector of the new part"),
                    "parent_conn": text("connector of the part it goes on"),
                    "slide": num("mm along the connector"),
                    "twist": num("degrees about the connector"),
                    "parent": parent(),
                    "position": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3, "description": "[x,y] platform mm with platform, else [x,y,z] room mm (free); not with hole"},
                    "rotation": vec3("[z,y,x] degrees"),
                    "name": text("display name"),
                    "rotate_z": num("degrees about the vertical"),
                }),
                &["part"],
            )
        },
    },
    Tool {
        cmd: "stack",
        group: Group::Write,
        usage: "--platform ID --hole C14 --holder ID --post ID --mount ID [--base ID] [--optic ID] (--axis-height MM | --slide MM) [--rotate-z DEG]",
        summary: "post holder + post + mount (+ optic) in one step, at a beam height",
        example: "live stack --platform 1 --hole C14 --holder H --post P --mount M --axis-height 75 --doc TOKEN",
        example_args: || json!({"platform": 1, "hole": "C14", "holder": "H", "post": "P", "mount": "M", "axis_height": 75}),
        schema: || {
            obj(
                json!({
                    "platform": int("platform id"),
                    "hole": hole(),
                    "holder": text("post holder catalog id"),
                    "post": text("post catalog id"),
                    "mount": text("mount catalog id"),
                    "base": text("base catalog id"),
                    "optic": text("optic catalog id"),
                    "axis_height": num("optical axis height in mm (or give slide)"),
                    "slide": num("post slide in mm (or give axis_height)"),
                    "rotate_z": num("degrees about the vertical"),
                }),
                &["platform", "hole", "holder", "post", "mount"],
            )
        },
    },
    Tool {
        cmd: "place-bundle",
        group: Group::Write,
        usage: "--name NAME --platform ID --hole C14 [--rotate-z DEG]",
        summary: "a saved bundle, its first part on the hole as when dropped, turned about the hole",
        example: "live place-bundle --name \"QWP set\" --platform 1 --hole C14 --rotate-z 90 --doc TOKEN",
        example_args: || json!({"name": "QWP set", "platform": 1, "hole": "C14", "rotate_z": 90}),
        schema: || {
            obj(
                json!({"name": text("bundle name (see bundles)"), "platform": int("platform id"), "hole": hole(), "rotate_z": num("degrees about the hole")}),
                &["name", "platform", "hole"],
            )
        },
    },
    Tool {
        cmd: "constrain",
        group: Group::Write,
        usage: "--node ID, --to room | {\"platform\":ID} | {\"node\":ID}, --constraints [{child,parent,kind?,offset?,angle?,flip?,lock_rotation?}]",
        summary: "attach a part with constraints between its features and another's (read features first)",
        example: "live constrain --node 5 --json '{\"to\":{\"node\":4},\"constraints\":[{\"child\":\"bottom\",\"parent\":\"top\",\"kind\":\"mate\"}]}' --doc TOKEN",
        example_args: || json!({"node": 5, "to": {"node": 4}, "constraints": [{"child": "bottom", "parent": "top", "kind": "mate"}]}),
        schema: || {
            obj(
                json!({
                    "node": int("the part to constrain"),
                    "to": parent(),
                    "constraints": {"type": "array", "items": {"type": "object", "properties": {
                        "child": text("feature of node"),
                        "parent": text("feature of the other part"),
                        "kind": text("mate, flush, concentric or angle"),
                        "offset": num("mm"),
                        "angle": num("degrees"),
                        "flip": {"type": "boolean"},
                        "lock_rotation": {"type": "boolean"},
                    }, "required": ["child", "parent"]}},
                }),
                &["node", "to", "constraints"],
            )
        },
    },
    Tool {
        cmd: "move",
        group: Group::Write,
        usage: "--node ID [--position \"[x,y,z]\"] [--rotation \"[z,y,x]\"]",
        summary: "set a free part's position and/or rotation (an attached part: detach it first); position is in the part's parent frame: platform mm (z from the top) for platform parts, room mm for room parts",
        example: "live move --node 5 --position \"[10,0,0]\" --doc TOKEN",
        example_args: || json!({"node": 5, "position": [10, 0, 0]}),
        schema: || obj(json!({"node": int("node id"), "position": vec3("[x,y,z] mm in the parent frame: platform mm (z from the top) for platform parts, room mm for room parts"), "rotation": vec3("[z,y,x] degrees")}), &["node"]),
    },
    Tool {
        cmd: "set-params",
        group: Group::Write,
        usage: "--node ID --params {...}",
        summary: "change a part's parameters",
        example: "live set-params --node 2 --params '{\"beam_wavelength_nm\":532}' --doc TOKEN",
        example_args: || json!({"node": 2, "params": {"beam_wavelength_nm": 532}}),
        schema: || obj(json!({"node": int("node id"), "params": {"type": "object", "description": "parameter name to value"}}), &["node", "params"]),
    },
    Tool {
        cmd: "rename",
        group: Group::Write,
        usage: "--node ID --name TEXT",
        summary: "rename a part",
        example: "live rename --node 5 --name \"Fold mirror\" --doc TOKEN",
        example_args: || json!({"node": 5, "name": "Fold mirror"}),
        schema: || obj(json!({"node": int("node id"), "name": text("new name")}), &["node", "name"]),
    },
    Tool {
        cmd: "note",
        group: Group::Write,
        usage: "--node ID --text TEXT",
        summary: "set a part's note",
        example: "live note --node 5 --text \"Check angle\" --doc TOKEN",
        example_args: || json!({"node": 5, "text": "Check angle"}),
        schema: || obj(json!({"node": int("node id"), "text": text("note text")}), &["node", "text"]),
    },
    Tool {
        cmd: "set-symbol",
        group: Group::Write,
        usage: "--node ID --symbol NAME",
        summary: "choose a part's symbol in the 2D Diagram (a name from symbols), None to leave the part out of the diagram, or Auto to let LabSetup pick it",
        example: "live set-symbol --node 5 --symbol \"Beam block\" --doc TOKEN",
        example_args: || json!({"node": 5, "symbol": "Beam block"}),
        schema: || obj(json!({"node": int("node id"), "symbol": text("symbol name from symbols, None (not drawn) or Auto")}), &["node", "symbol"]),
    },
    Tool {
        cmd: "remove",
        group: Group::Write,
        usage: "--nodes \"[ID,...]\"",
        summary: "delete parts",
        example: "live remove --nodes \"[5,6]\" --doc TOKEN",
        example_args: || json!({"nodes": [5, 6]}),
        schema: || obj(json!({"nodes": {"type": "array", "items": {"type": "integer"}, "description": "node ids"}}), &["nodes"]),
    },
    Tool {
        cmd: "detach",
        group: Group::Write,
        usage: "--node ID",
        summary: "free an attached part (hole, platform, mate, constraints) into the room where it stands, so move works on it",
        example: "live detach --node 5 --doc TOKEN",
        example_args: || json!({"node": 5}),
        schema: || obj(json!({"node": int("node id")}), &["node"]),
    },
    Tool {
        cmd: "aim-mirror",
        group: Group::Write,
        usage: "--node ID (--target ID | --hole LABEL [--platform ID] | --point \"[x,y,z]\")",
        summary: "turn a mirror so its reflected beam hits a part, table hole, or world point",
        example: "live aim-mirror --node 7 --target 12 --doc TOKEN",
        example_args: || json!({"node": 7, "target": 12}),
        schema: || obj(json!({
            "node": int("mirror node id"),
            "target": int("node id to hit"),
            "hole": hole(),
            "platform": int("platform id for hole (defaults to the mirror's platform)"),
            "point": vec3("[x,y,z] mm to hit, instead of target or hole")
        }), &["node"]),
    },
    Tool {
        cmd: "pin-add",
        group: Group::Write,
        usage: "(--point \"[x,y,z]\" | --path KEY --z MM) [--name TEXT]",
        summary: "add a Beam Camera pin on a beam (up to 8)",
        example: "live pin-add --path \"1:5out,x\" --z 250 --name \"After L1\" --doc TOKEN",
        example_args: || json!({"path": "1:5out,x", "z": 250, "name": "After L1"}),
        schema: || {
            obj(json!({"point": vec3("[x,y,z] mm on a beam"), "path": text("path key"), "z": num("mm along the path"), "name": text("pin name")}), &[])
        },
    },
    Tool {
        cmd: "pin-remove",
        group: Group::Write,
        usage: "--pin N",
        summary: "delete a Beam Camera pin",
        example: "live pin-remove --pin 2 --doc TOKEN",
        example_args: || json!({"pin": 2}),
        schema: || obj(json!({"pin": int("pin number, 1 = first")}), &["pin"]),
    },
    Tool {
        cmd: "pin-rename",
        group: Group::Write,
        usage: "--pin N --name TEXT",
        summary: "rename a Beam Camera pin",
        example: "live pin-rename --pin 1 --name Waist --doc TOKEN",
        example_args: || json!({"pin": 1, "name": "Waist"}),
        schema: || obj(json!({"pin": int("pin number, 1 = first"), "name": text("new name")}), &["pin", "name"]),
    },
    Tool {
        cmd: "zone-add",
        group: Group::Write,
        usage: "--platform ID --shape rect|circle [--center \"[x,y]\"] [--size \"[w,h]\" | --radius MM] [--name TEXT]",
        summary: "a zone without holes on a platform, platform-local mm (default: 100 x 100 or r 50 at the centre)",
        example: "live zone-add --platform 1 --shape rect --center \"[200,0]\" --size \"[150,100]\" --name Pump --doc TOKEN",
        example_args: || json!({"platform": 1, "shape": "rect", "center": [200, 0], "size": [150, 100], "name": "Pump"}),
        schema: || {
            obj(
                json!({
                    "platform": int("platform id"),
                    "shape": text("rect or circle"),
                    "center": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[x,y] platform-local mm"},
                    "size": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[w,h] mm of a rect"},
                    "radius": num("mm of a circle"),
                    "name": text("zone name"),
                }),
                &["platform", "shape"],
            )
        },
    },
    Tool {
        cmd: "zone-edit",
        group: Group::Write,
        usage: "--platform ID --zone N [--center \"[x,y]\"] [--size \"[w,h]\" | --radius MM] [--name TEXT]",
        summary: "move, resize or rename a zone (numbers as in platforms)",
        example: "live zone-edit --platform 1 --zone 1 --center \"[250,0]\" --doc TOKEN",
        example_args: || json!({"platform": 1, "zone": 1, "center": [250, 0]}),
        schema: || {
            obj(
                json!({
                    "platform": int("platform id"),
                    "zone": int("zone number, 1 = first"),
                    "center": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[x,y] platform-local mm"},
                    "size": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[w,h] mm of a rect"},
                    "radius": num("mm of a circle"),
                    "name": text("zone name"),
                }),
                &["platform", "zone"],
            )
        },
    },
    Tool {
        cmd: "zone-remove",
        group: Group::Write,
        usage: "--platform ID --zone N",
        summary: "delete a zone (later zones move up one number)",
        example: "live zone-remove --platform 1 --zone 1 --doc TOKEN",
        example_args: || json!({"platform": 1, "zone": 1}),
        schema: || obj(json!({"platform": int("platform id"), "zone": int("zone number, 1 = first")}), &["platform", "zone"]),
    },
    Tool {
        cmd: "room-set",
        group: Group::Write,
        usage: "[--width MM] [--depth MM] [--height MM] [--thickness MM]",
        summary: "room size (a centred rectangle) and wall height and thickness, in one step",
        example: "live room-set --width 7000 --depth 5000 --doc TOKEN",
        example_args: || json!({"width": 7000, "depth": 5000}),
        schema: || obj(json!({"width": num("mm along x"), "depth": num("mm along y"), "height": num("wall height mm"), "thickness": num("wall thickness mm")}), &[]),
    },
    Tool {
        cmd: "room-walls",
        group: Group::Write,
        usage: "--on true|false",
        summary: "add (true) or remove (false) the room's floor and walls",
        example: "live room-walls --on true --doc TOKEN",
        example_args: || json!({"on": true}),
        schema: || obj(json!({"on": {"type": "boolean", "description": "true adds the room"}}), &["on"]),
    },
    Tool {
        cmd: "platform-add",
        group: Group::Write,
        usage: "--preset ID [--position \"[x,y]\"] [--rotation DEG] [--on PLATFORM]",
        summary: "add a table or breadboard from a preset (see presets), at a room position or on another platform",
        example: "live platform-add --preset table-m-1500x1200 --position \"[0,2000]\" --doc TOKEN",
        example_args: || json!({"preset": "table-m-1500x1200", "position": [0, 2000]}),
        schema: || {
            obj(
                json!({
                    "preset": text("preset id from presets"),
                    "position": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[x,y] room mm"},
                    "rotation": num("degrees about the vertical"),
                    "on": int("platform to stand on"),
                }),
                &["preset"],
            )
        },
    },
    Tool {
        cmd: "undo",
        group: Group::Write,
        usage: "",
        summary: "undo the last step",
        example: "live undo",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "redo",
        group: Group::Write,
        usage: "",
        summary: "redo the last undone step",
        example: "live redo",
        example_args: empty,
        schema: none,
    },
    // Downloadable catalog and reloading
    Tool {
        cmd: "book",
        group: Group::App,
        usage: "--search TEXT [--limit N]",
        summary: "catalog rows: vendor, part, name, has_step, in_library, listed",
        example: "live book --search PBS122 --limit 5",
        example_args: || json!({"search": "PBS122", "limit": 5}),
        schema: || obj(json!({"search": text("words to match"), "limit": int("most rows to return")}), &["search"]),
    },
    Tool {
        cmd: "book-list",
        group: Group::App,
        usage: "",
        summary: "the download list and the Download & import progress",
        example: "live book-list",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "book-add",
        group: Group::App,
        usage: "--parts '[\"PBS122\"]'",
        summary: "put parts with a STEP file on the download list",
        example: "live book-add --parts '[\"PBS122\"]'",
        example_args: || json!({"parts": ["PBS122"]}),
        schema: || obj(json!({"parts": strings("part numbers")}), &["parts"]),
    },
    Tool {
        cmd: "book-remove",
        group: Group::App,
        usage: "--parts '[\"PBS122\"]'",
        summary: "take parts off the download list",
        example: "live book-remove --parts '[\"PBS122\"]'",
        example_args: || json!({"parts": ["PBS122"]}),
        schema: || obj(json!({"parts": strings("part numbers")}), &["parts"]),
    },
    Tool {
        cmd: "book-import",
        group: Group::App,
        usage: "",
        summary: "Download & import the list, as in the Catalog window; returns at once, poll book-list",
        example: "live book-import",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "reload",
        group: Group::App,
        usage: "",
        summary: "re-read catalog files and the part library, then recompute the beam",
        example: "live reload",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "file",
        group: Group::App,
        usage: "--action new|open|save|save_as|export_svg",
        summary: "ask the user to allow a File action (they get Allow / Deny in LabSetup, then pick the file); returns at once, poll file-status",
        example: "live file --action save",
        example_args: || json!({"action": "save"}),
        schema: || obj(json!({"action": text("new, open, save, save_as or export_svg")}), &["action"]),
    },
    Tool {
        cmd: "file-status",
        group: Group::App,
        usage: "",
        summary: "the last file request: asking, running or done; refused when the user denied it or did not answer",
        example: "live file-status",
        example_args: empty,
        schema: none,
    },
    Tool {
        cmd: "check",
        group: Group::App,
        usage: "[--kind KIND] [--node ID]",
        summary: "the Problems panel's Check again: check the setup anew, show the Problems tab, answer as problems",
        example: "live check",
        example_args: empty,
        schema: problem_filter,
    },
    // What the user sees
    Tool {
        cmd: "set-view",
        group: Group::View,
        usage: "--mode 3d|top|split|2d",
        summary: "switch the view: 3D, Top, Split, or the 2D Diagram",
        example: "live set-view --mode top",
        example_args: || json!({"mode": "top"}),
        schema: || obj(json!({"mode": text("3d, top, split or 2d")}), &["mode"]),
    },
    Tool {
        cmd: "frame",
        group: Group::View,
        usage: "(--node ID | --platform ID | --all true)",
        summary: "move the camera to fit a part, a platform or everything (the selection stays)",
        example: "live frame --node 5",
        example_args: || json!({"node": 5}),
        schema: || obj(json!({"node": int("part to fit"), "platform": int("platform to fit"), "all": {"type": "boolean", "description": "fit everything"}}), &[]),
    },
    Tool {
        cmd: "select",
        group: Group::View,
        usage: "(--nodes \"[ID,...]\" [--stack true] | --platform ID | --clear true)",
        summary: "select parts as a click would (this replaces the user's selection); stack: the whole stack of one part",
        example: "live select --nodes \"[5,6]\"",
        example_args: || json!({"nodes": [5, 6]}),
        schema: || {
            obj(
                json!({
                    "nodes": {"type": "array", "items": {"type": "integer"}, "description": "node ids"},
                    "platform": int("platform id"),
                    "stack": {"type": "boolean", "description": "the whole stack of the one node"},
                    "clear": {"type": "boolean", "description": "select nothing"},
                }),
                &[],
            )
        },
    },
    Tool {
        cmd: "show-path",
        group: Group::View,
        usage: "--path KEY [--overlay true|false]",
        summary: "open the Beam profile dock on a path and outline that path in yellow in the view, to show the user",
        example: "live show-path --path \"1:5out,x\"",
        example_args: || json!({"path": "1:5out,x"}),
        schema: || obj(json!({"path": text("path key from beam_paths"), "overlay": {"type": "boolean", "description": "draw every path together"}}), &["path"]),
    },
    Tool {
        cmd: "recalculate-beams",
        group: Group::View,
        usage: "[--laser ID | --node ID]",
        summary: "calculate the beams anew (all, one laser, or the lasers through a part); beams never follow an edit by themselves, so do this after edits and before reading beams; answers with the lasers done and those still out of date",
        example: "live recalculate-beams --laser 5",
        example_args: || json!({"laser": 5}),
        schema: || obj(json!({"laser": int("only this laser"), "node": int("or: only the lasers whose beam reaches this part")}), &[]),
    },
];

pub fn tools() -> &'static [Tool] {
    TOOLS
}

/// `place-bundle` or `place_bundle`.
pub fn find(cmd: &str) -> Option<&'static Tool> {
    let cmd = cmd.replace('_', "-");
    TOOLS.iter().find(|t| t.cmd == cmd)
}

/// The pipe request line for `cmd` (either spelling).
pub fn request_line(cmd: &str, args: Map<String, Value>, doc: Option<&str>) -> String {
    let mut env = Map::new();
    env.insert("v".into(), 1.into());
    env.insert("cmd".into(), cmd.replace('-', "_").into());
    env.insert("args".into(), args.into());
    if let Some(d) = doc {
        env.insert("doc".into(), d.into());
    }
    Value::Object(env).to_string()
}

const USAGE: &str = "labsetup-cli live <command> [--pid N] [--doc TOKEN] [--json ARGS] [--arg-name value ...]";

/// The agent rules of `live --help`; Settings' "Copy setup for AI agent" repeats them.
pub const RULES: &str = r#"Read `status` first and pass its doc token with --doc on writes. Use `features <node>` before `constrain`. Units are mm and degrees.
Pass --pid N when several LabSetup windows run.
Place with `place --platform ID --hole C14` (or `--position "[x,y]"` platform mm, off the grid); `move` takes free parts only: `detach` an attached part first.
`move` position is in the part's parent frame: platform mm (z from the top) for platform parts, room mm for room parts.
Beams do not follow edits: run `recalculate-beams` after moving, adding or changing parts, before reading beams or problems.
Measure the beam (`beam-profile`, `beam-at`) before saying a setup works; `show-path` and `frame` show the user.
Verify with `problems` (collisions, blocked beams, as in the Problems panel); `check` runs the check again first.
`file` asks the user to Allow it in LabSetup; poll `file-status`. A request refused as "stopped by user" waits for Resume."#;

const FLAGS: &str = r#"Flags become args one-to-one, with - turned into _ (--axis-height 75 sends axis_height: 75). A value that is
a JSON number, array or object (--position "[10,0,0]", --to '{"node":4}') is sent as one, anything else as a
string (--to room). String-valued options (part, id, name, text, symbol, search, hole, ...) are always sent as text, except
--hole "[col,row]", which goes as an array. --json merges a
JSON object of args over the flags. Prints the reply line; exit 0 if ok, 1 on an error reply, 2 on usage or
connection failure."#;

/// The full `labsetup-cli live --help` text.
pub fn help_text() -> String {
    let mut h = format!("{USAGE}\n\n{RULES}\n\n{FLAGS}");
    for (group, title) in [
        (Group::Read, "Reads:"),
        (Group::Write, "Writes (each is one undo step, labelled \"Agent: ...\"):"),
        (
            Group::App,
            "Catalog, reloading and files (no undo step, no --doc needed; book-add, book-remove, book-import, reload\nand file are refused as busy while LabSetup is busy, importing or updating the catalog):",
        ),
        (Group::View, "What the user sees (no undo step, no --doc needed; busy while the user is in the middle of something):"),
    ] {
        h.push_str("\n\n");
        h.push_str(title);
        for t in TOOLS.iter().filter(|t| t.group == group) {
            h.push_str(format!("\n  {:<12} {}", t.cmd, t.usage).trim_end());
            h.push_str(&format!("\n               {}\n               {}", t.summary, t.example));
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::protocol;
    use std::collections::BTreeSet;

    const ALL_CMDS: &[&str] = &[
        "status", "list", "platforms", "holes", "part", "catalog", "features", "beams", "bundles", "snapshot",
        "beam_paths", "beam_profile", "beam_at", "beam_pins", "measure", "presets", "symbols", "problems", "check",
        "place", "stack", "place_bundle", "constrain", "move", "set_params", "rename", "note", "set_symbol", "remove", "detach", "aim_mirror",
        "pin_add", "pin_remove", "pin_rename", "zone_add", "zone_edit", "zone_remove", "room_set", "room_walls", "platform_add",
        "undo", "redo",
        "book", "book_list", "book_add", "book_remove", "book_import", "reload", "file", "file_status",
        "set_view", "frame", "select", "show_path", "recalculate_beams",
    ];

    #[test]
    fn every_tool_example_parses_to_its_own_command() {
        for t in tools() {
            let line = request_line(t.cmd, (t.example_args)().as_object().unwrap().clone(), Some("T"));
            let env = protocol::parse_line(&line).unwrap_or_else(|e| panic!("{}: {e:?}", t.cmd));
            assert_eq!(env.request.cmd_name(), t.cmd.replace('-', "_"));
        }
    }

    #[test]
    fn table_covers_every_command() {
        let names: BTreeSet<String> = tools().iter().map(|t| t.cmd.replace('-', "_")).collect();
        assert_eq!(names.len(), tools().len());
        assert_eq!(names, ALL_CMDS.iter().map(|s| s.to_string()).collect());
    }

    #[test]
    fn schemas_are_objects_listing_required_keys_that_examples_have() {
        for t in tools() {
            let s = (t.schema)();
            assert_eq!(s["type"], "object", "{}", t.cmd);
            for k in s["required"].as_array().into_iter().flatten() {
                assert!((t.example_args)().get(k.as_str().unwrap()).is_some(), "{} example lacks {k}", t.cmd);
            }
        }
    }

    #[test]
    fn help_mentions_every_command_and_example() {
        let h = help_text();
        for t in tools() {
            assert!(h.contains(t.example), "{}", t.cmd);
        }
    }

    #[test]
    fn to_and_parent_are_typed_objects_and_room_object_parses() {
        assert_eq!((find("place").unwrap().schema)()["properties"]["parent"]["type"], "object");
        assert_eq!((find("constrain").unwrap().schema)()["properties"]["to"]["type"], "object");
        let mut args = serde_json::Map::new();
        args.insert("node".into(), json!(5));
        args.insert("to".into(), json!({"room": null}));
        args.insert("constraints".into(), json!([{"child": "bottom", "parent": "top"}]));
        protocol::parse_line(&request_line("constrain", args, Some("T"))).unwrap();
    }

    #[test]
    fn find_accepts_both_spellings() {
        assert_eq!(find("place-bundle").map(|t| t.cmd), Some("place-bundle"));
        assert_eq!(find("place_bundle").map(|t| t.cmd), Some("place-bundle"));
        assert!(find("nope").is_none());
    }
}
