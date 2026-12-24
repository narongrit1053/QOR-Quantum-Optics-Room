//! Document types: room, platforms (tables, breadboards, custom plates) and placed nodes.

use std::collections::HashMap;

use glam::{DQuat, DVec2, DVec3};
use lab_geom::FlatPath;
use serde::{Deserialize, Serialize};

use crate::holes::{HoleGrid, LatticeIndex};
use crate::limits::{LEG_MAX_SPAN, MAX_LEGS};
use crate::migrate::{LoadError, LoadReport};
use crate::outline::{Outline, OutlineError};
use crate::part::{Feature, Frame, Params};
use crate::room::Room;
use crate::units::Mm;

/// Bumped whenever the serialized layout changes; older files are migrated on load.
pub const SCHEMA_VERSION: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlatformId(pub u64);

/// A door or window in a room wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OpeningId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GroupId(pub u64);

/// A named set of chain-root nodes moved together as one block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
    pub members: Vec<NodeId>,
}

/// Per-part adjustments of the 2D SVG export. Page space: millimetres, x right, y down;
/// rotation in degrees clockwise on the page. Only the export reads these, never the 3D scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PartExport {
    pub id: NodeId,
    pub dx: f64,
    pub dy: f64,
    pub rotation: f64,
    pub scale: f64,
    pub hidden: bool,
    pub label_dx: f64,
    pub label_dy: f64,
    /// Mirrored across the part's own axis (2D diagram).
    pub flip: bool,
    /// Label text in place of the automatic tag; empty keeps the tag.
    pub label: String,
    pub label_pos: LabelPos,
    /// The diagram group it is in, shared by parts and notes; 0 is none.
    #[serde(skip_serializing_if = "no_group")]
    pub group: u32,
}

fn no_group(group: &u32) -> bool {
    *group == 0
}

impl PartExport {
    pub fn new(id: NodeId) -> Self {
        Self { id, dx: 0.0, dy: 0.0, rotation: 0.0, scale: 1.0, hidden: false, label_dx: 0.0, label_dy: 0.0, flip: false, label: String::new(), label_pos: LabelPos::Auto, group: 0 }
    }

    /// True when the entry changes nothing (so it can be dropped).
    pub fn is_neutral(&self) -> bool {
        *self == Self::new(self.id)
    }

    /// True when the part is drawn in another way than the 3D layout gives; being in a group is not.
    pub fn is_edited(&self) -> bool {
        !Self { group: 0, ..self.clone() }.is_neutral()
    }
}

impl Default for PartExport {
    fn default() -> Self {
        Self::new(NodeId(0))
    }
}

/// Where a part's label sits in the 2D diagram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelPos {
    /// Placed clear of parts and beams.
    #[default]
    Auto,
    Above,
    Below,
    Left,
    Right,
    Hidden,
}

/// A free note or shape on the 2D diagram. Page millimetres, like [`PartExport`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagramNote {
    pub kind: NoteKind,
    /// A drawn shape. Not a [`NoteKind`]: LabSetup 0.0.26 and older refuse a project with a kind
    /// they do not know, but skip this field (they show the shape's text only).
    pub shape: NoteShape,
    /// Text position, the start of a line, arrow or dimension, or a corner of a shape's box.
    pub x: f64,
    pub y: f64,
    /// End of a line, arrow (its head) or dimension, or the opposite corner of the box.
    pub x2: f64,
    pub y2: f64,
    /// Shown text; a dimension with no text shows its length.
    pub text: String,
    /// "#rrggbb"; empty is the page's ink.
    pub color: String,
    pub fill: NoteFill,
    /// Line width and text size, 1 is normal. The size of a symbol is its scale.
    pub width: f64,
    pub size: f64,
    pub dash: bool,
    /// Drawn behind the beams and parts instead of on top.
    pub behind: bool,
    /// Symbol: its id (one no symbol has is kept, and drawn as a labelled box), its turn (degrees
    /// clockwise on the page) and whether it is mirrored across its own axis. `x`, `y` is its origin.
    pub symbol: String,
    pub rotation: f64,
    pub flip: bool,
    /// Beam: wavelength (nm) and its drawn full width (page mm) at the start and at the end. A
    /// focus is where along the beam it is (0 to 1) and its width there. Drawing sizes, not calculated.
    pub wavelength: f64,
    pub d1: f64,
    pub d2: f64,
    pub focus: Option<f64>,
    pub focus_d: f64,
    /// The diagram group it is in, shared by parts and notes; 0 is none.
    #[serde(skip_serializing_if = "no_group")]
    pub group: u32,
}

impl Default for DiagramNote {
    fn default() -> Self {
        Self { kind: NoteKind::Text, shape: NoteShape::None, x: 0.0, y: 0.0, x2: 0.0, y2: 0.0, text: String::new(), color: String::new(), fill: NoteFill::None, width: 1.0, size: 1.0, dash: false, behind: false, symbol: String::new(), rotation: 0.0, flip: false, wavelength: 780.0, d1: 8.0, d2: 8.0, focus: None, focus_d: 1.0, group: 0 }
    }
}

impl DiagramNote {
    /// A rectangle or ellipse, set by two corners.
    pub fn is_box(&self) -> bool {
        matches!(self.shape, NoteShape::Rect | NoteShape::Ellipse)
    }

    /// Only text: no ends or corners.
    pub fn is_text(&self) -> bool {
        self.shape == NoteShape::None && self.kind == NoteKind::Text
    }

    pub fn is_symbol(&self) -> bool {
        self.shape == NoteShape::Symbol
    }

    pub fn is_beam(&self) -> bool {
        self.shape == NoteShape::Beam
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteShape {
    #[default]
    None,
    Rect,
    Ellipse,
    Line,
    /// A symbol that stands for no 3D part.
    Symbol,
    /// A beam drawn by hand from `x`, `y` to `x2`, `y2`.
    Beam,
}

/// How a box is filled, always in the colour of its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteFill {
    #[default]
    None,
    /// A see-through tint.
    Light,
    Solid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    #[default]
    Text,
    Arrow,
    Dimension,
}

/// A page of the 2D diagram: a named area of the drawing at a print scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagramPage {
    pub name: String,
    /// `[x, y, width, height]` of the drawing on this page (mm); `None` fits the whole drawing.
    pub area: Option<[f64; 4]>,
    /// Print scale as 1 : `scale`; 0 fits the paper.
    pub scale: f64,
}

impl Default for DiagramPage {
    fn default() -> Self {
        Self { name: "Page 1".into(), area: None, scale: 0.0 }
    }
}

/// Colour scheme of the exported SVG.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvgTheme {
    #[default]
    Light,
    Dark,
    /// Black ink on white, no colour: for print.
    BlackWhite,
}

/// How calculated beams are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeamStyle {
    /// A thin line, whatever the beam's size.
    #[default]
    Line,
    /// As wide as the beam (1/e² diameter), times [`SvgExport::beam_ratio`].
    Width,
}

/// Settings of the top-view SVG export, saved with the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SvgExport {
    /// Draw parts with schematic symbols instead of their real outline.
    pub symbols: bool,
    pub holes: bool,
    pub labels: bool,
    /// Page margin as a percentage of the drawing size.
    pub margin_pct: f64,
    pub theme: SvgTheme,
    /// Fit the page to the optics (parts and beams on the path), not the whole platform.
    pub crop: bool,
    /// Draw an arrowhead on each beam.
    pub arrows: bool,
    pub beam_style: BeamStyle,
    /// How many times wider than real [`BeamStyle::Width`] draws every beam, 1 to 200.
    pub beam_ratio: f64,
    pub parts: Vec<PartExport>,
    /// Free text, arrows and dimensions of the 2D diagram.
    pub notes: Vec<DiagramNote>,
    /// Pages of the 2D diagram; none means one page with the whole drawing.
    pub pages: Vec<DiagramPage>,
    /// The page shown and exported (index into `pages`).
    pub page: usize,
}

impl Default for SvgExport {
    fn default() -> Self {
        Self { symbols: false, holes: false, labels: true, margin_pct: 4.0, theme: SvgTheme::Light, crop: true, arrows: false, beam_style: BeamStyle::Width, beam_ratio: 10.0, parts: Vec::new(), notes: Vec::new(), pages: Vec::new(), page: 0 }
    }
}

impl SvgExport {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn part(&self, id: NodeId) -> Option<&PartExport> {
        self.parts.iter().find(|p| p.id == id)
    }

    /// The entry for `id`, created neutral when missing.
    pub fn part_mut(&mut self, id: NodeId) -> &mut PartExport {
        match self.parts.iter().position(|p| p.id == id) {
            Some(i) => &mut self.parts[i],
            None => {
                self.parts.push(PartExport::new(id));
                self.parts.last_mut().expect("just pushed")
            }
        }
    }

    /// Drops neutral entries and entries of nodes that no longer exist.
    pub fn prune(&mut self, doc: &Document) {
        self.parts.retain(|p| !p.is_neutral() && doc.node(p.id).is_some());
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub schema_version: u32,
    pub name: String,
    pub room: Room,
    pub platforms: Vec<Platform>,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Optional so projects saved before the 2D export panel still load.
    #[serde(default, skip_serializing_if = "SvgExport::is_default")]
    pub svg_export: SvgExport,
    /// Beam Camera pins. Optional so older projects (and their unknown fields) still load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beam_pins: Vec<BeamPin>,
    next_id: u64,
}

/// A Beam Camera pin: a named point on a beam (room frame, mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeamPin {
    pub name: String,
    pub at: DVec3,
}

/// The direct children of every parent, in document order ([`Document::all_children`]).
pub struct AllChildren<'a>(HashMap<Parent, Vec<&'a Node>>);

impl<'a> AllChildren<'a> {
    pub fn of(&self, parent: Parent) -> &[&'a Node] {
        self.0.get(&parent).map_or(&[], Vec::as_slice)
    }

    /// Every node below `parent`, depth-first in document order (parents before children).
    pub fn below(&self, parent: Parent) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut waiting: Vec<&Node> = self.of(parent).iter().rev().copied().collect();
        while let Some(n) = waiting.pop() {
            // Each node has one parent, so only a loop in unvalidated data comes back to the start.
            if parent == Parent::Node(n.id) {
                continue;
            }
            out.push(n.id);
            waiting.extend(self.of(Parent::Node(n.id)).iter().rev());
        }
        out
    }
}

impl Document {
    /// An empty document: the default room, no platforms, no nodes.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: name.into(),
            room: Room::default(),
            platforms: Vec::new(),
            nodes: Vec::new(),
            groups: Vec::new(),
            svg_export: SvgExport::default(),
            beam_pins: Vec::new(),
            next_id: 1,
        }
    }

    /// Mutating allocation. Only for building documents outside `History` (samples,
    /// `default_document`, tests); app code uses [`Document::next_free_id`].
    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Non-mutating: the id the next new object should use (plus k for several). Ids are unique
    /// across nodes, platforms and openings, and only grow (M1-SPEC D12).
    pub fn next_free_id(&self) -> u64 {
        self.next_id
    }

    /// `next_id = max(next_id, used + 1)`.
    pub(crate) fn bump_next_id(&mut self, used: u64) {
        self.next_id = self.next_id.max(used.saturating_add(1));
    }

    pub(crate) fn set_next_id(&mut self, next: u64) {
        self.next_id = next;
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.node_index(id).map(|i| &self.nodes[i])
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.node_index(id).map(|i| &mut self.nodes[i])
    }

    /// Fast without an index to keep up to date: ids only grow, new nodes go last and an undone
    /// removal goes back to its place, so the nodes are in id order and halving finds the id. In a
    /// file with another order every node is looked at.
    pub fn node_index(&self, id: NodeId) -> Option<usize> {
        self.nodes.binary_search_by_key(&id, |n| n.id).ok().or_else(|| self.nodes.iter().position(|n| n.id == id))
    }

    pub fn platform(&self, id: PlatformId) -> Option<&Platform> {
        self.platforms.iter().find(|p| p.id == id)
    }

    pub fn platform_index(&self, id: PlatformId) -> Option<usize> {
        self.platforms.iter().position(|p| p.id == id)
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_of(&self, node: NodeId) -> Option<&Group> {
        self.groups.iter().find(|g| g.members.contains(&node))
    }

    /// Walks up every `Parent::Node` link (any attach) until the parent is a platform or the room.
    pub fn chain_root(&self, id: NodeId) -> NodeId {
        let Some(mut node) = self.node(id) else { return id };
        // A valid chain has at most `nodes.len()` links; the bound stops cycles in unvalidated data.
        for _ in 0..self.nodes.len() {
            match node.parent {
                Parent::Node(p) => match self.node(p) {
                    Some(parent) => node = parent,
                    None => break,
                },
                Parent::Platform(_) | Parent::Room => break,
            }
        }
        node.id
    }

    /// The `parent` of `chain_root(id)` (or `Parent::Room` if `id` is unknown).
    pub fn top_parent(&self, id: NodeId) -> Parent {
        self.node(self.chain_root(id)).map_or(Parent::Room, |n| n.parent)
    }

    /// The nodes whose root platform is `id`, in document order.
    pub fn nodes_on(&self, id: PlatformId) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(move |n| self.root_platform(n.id) == Some(id))
    }

    /// The platform at the root of the node's parent chain; `None` for room-rooted chains,
    /// unknown nodes and broken chains.
    pub fn root_platform(&self, id: NodeId) -> Option<PlatformId> {
        let mut node = self.node(id)?;
        // A valid chain has at most `nodes.len()` links; the bound stops cycles in unvalidated data.
        for _ in 0..=self.nodes.len() {
            match node.parent {
                Parent::Room => return None,
                Parent::Platform(p) => return Some(p),
                Parent::Node(n) => node = self.node(n)?,
            }
        }
        None
    }

    /// Pose in the root frame (root platform frame, or room frame for `Parent::Room` chains).
    pub fn node_pose(&self, id: NodeId) -> Option<(DVec3, DQuat)> {
        let mut node = self.node(id)?;
        let (mut position, mut rotation) = (node.position, node.rotation);
        for _ in 0..=self.nodes.len() {
            match node.parent {
                Parent::Room | Parent::Platform(_) => return Some((position, rotation)),
                Parent::Node(n) => {
                    node = self.node(n)?;
                    position = node.position + node.rotation * position;
                    rotation = node.rotation * rotation;
                }
            }
        }
        None
    }

    /// The direct children of `parent`, in document order.
    pub fn children(&self, parent: Parent) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(move |n| n.parent == parent)
    }

    /// The children of every parent at once, for an operation that asks for those of many.
    pub fn all_children(&self) -> AllChildren<'_> {
        let mut children: HashMap<Parent, Vec<&Node>> = HashMap::new();
        for n in &self.nodes {
            children.entry(n.parent).or_default().push(n);
        }
        AllChildren(children)
    }

    /// Every node below `id` (not `id` itself), depth-first in document order.
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.collect_descendants(id, id, &mut out);
        out
    }

    fn collect_descendants(&self, at: NodeId, root: NodeId, out: &mut Vec<NodeId>) {
        for c in self.children(Parent::Node(at)) {
            // Skipping seen ids stops cycles in unvalidated data.
            if c.id == root || out.contains(&c.id) {
                continue;
            }
            out.push(c.id);
            self.collect_descendants(c.id, root, out);
        }
    }

    /// A node's origin in the room frame (mm): where the Measure tool snaps on a part.
    pub fn node_room_pos(&self, id: NodeId) -> Option<DVec3> {
        let (pos, _) = self.node_pose(id)?;
        Some(match self.root_platform(id).and_then(|p| self.platform_pose(p)) {
            Some((origin, angle)) => origin + DQuat::from_rotation_z(angle) * pos,
            None => pos,
        })
    }

    /// Room-frame origin of the platform frame (on its top surface) and its rotation about Z,
    /// composing `OnPlatform` chains. `None` for unknown platforms and broken chains.
    pub fn platform_pose(&self, id: PlatformId) -> Option<(DVec3, f64)> {
        let mut chain = vec![self.platform(id)?];
        while let Support::OnPlatform { parent, .. } = chain[chain.len() - 1].support {
            if chain.len() > self.platforms.len() {
                return None;
            }
            chain.push(self.platform(parent)?);
        }
        let root = chain.pop()?;
        let mut origin = root.position.extend(root.top_height);
        let mut rotation = root.rotation_z;
        for p in chain.into_iter().rev() {
            let Support::OnPlatform { standoff, .. } = p.support else { return None };
            origin += DVec2::from_angle(rotation).rotate(p.position).extend(standoff + p.thickness);
            rotation += p.rotation_z;
        }
        Some((origin, rotation))
    }

    /// Room-space bounding box of a platform, with stacked platforms at their composed pose.
    pub fn platform_room_aabb(&self, id: PlatformId) -> Option<(DVec3, DVec3)> {
        let p = self.platform(id)?;
        if !matches!(p.support, Support::OnPlatform { .. }) {
            return Some(p.room_aabb());
        }
        let (origin, rotation) = self.platform_pose(id)?;
        let points: Vec<DVec2> =
            p.outline.corners().iter().map(|c| origin.truncate() + DVec2::from_angle(rotation).rotate(c.point)).collect();
        let (lo, hi) = lab_geom::bounds(&points);
        Some((lo.extend(origin.z - p.thickness), hi.extend(origin.z)))
    }

    /// Whether any node, platform, opening or group uses `raw` as its id.
    pub fn contains_id(&self, raw: u64) -> bool {
        self.nodes.iter().any(|n| n.id.0 == raw)
            || self.platforms.iter().any(|p| p.id.0 == raw)
            || self.room.openings.iter().any(|o| o.id.0 == raw)
            || self.groups.iter().any(|g| g.id.0 == raw)
    }

    /// Largest id in use; 0 if the document has no nodes, platforms, openings or groups.
    pub fn max_id(&self) -> u64 {
        let nodes = self.nodes.iter().map(|n| n.id.0);
        let platforms = self.platforms.iter().map(|p| p.id.0);
        let openings = self.room.openings.iter().map(|o| o.id.0);
        let groups = self.groups.iter().map(|g| g.id.0);
        nodes.chain(platforms).chain(openings).chain(groups).max().unwrap_or(0)
    }

    /// Equality ignoring `next_id` (which only grows). Use in every undo/redo test.
    pub fn content_eq(&self, other: &Document) -> bool {
        self.schema_version == other.schema_version
            && self.name == other.name
            && self.room == other.room
            && self.platforms == other.platforms
            && self.nodes == other.nodes
            && self.groups == other.groups
            && self.svg_export == other.svg_export
            && self.beam_pins == other.beam_pins
    }

    /// Pretty JSON.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Parses, migrates, repairs and validates a project (M1-SPEC §3.11).
    pub fn from_json(json: &str) -> Result<(Document, LoadReport), LoadError> {
        crate::migrate::load(json)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlatformKind {
    OpticalTable,
    Breadboard,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    Stainless,
    BlackAnodized,
}

/// An optical table, breadboard or custom platform.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Platform {
    pub id: PlatformId,
    pub name: String,
    pub kind: PlatformKind,
    pub surface: Surface,
    /// Top-surface outline in the platform frame.
    pub outline: Outline,
    pub thickness: Mm,
    /// Height of the top surface above the floor.
    pub top_height: Mm,
    /// Frame origin in room coordinates.
    pub position: DVec2,
    /// Rotation about room +Z.
    pub rotation_z: f64,
    pub hole_grid: Option<HoleGrid>,
    pub support: Support,
    /// Plain clicks pass through; Shift+click selects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub select_lock: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Support {
    /// Legs inset from the outline, reaching the floor.
    Legs { size: Mm, inset: Mm },
    /// Sits directly on whatever is below it (e.g. a breadboard on a table).
    Fixed,
    /// Pneumatic isolators under the corners.
    Isolators { size: Mm, inset: Mm },
    /// Sits on `parent` on standoffs: `position`/`rotation_z` are in the parent's platform frame
    /// and the platform's top is `standoff + thickness` above the parent's top (`top_height` unused).
    OnPlatform { parent: PlatformId, standoff: Mm },
}

impl Platform {
    fn rotation(&self) -> DVec2 {
        DVec2::from_angle(self.rotation_z)
    }

    /// Platform-local point to room coordinates.
    pub fn local_to_room(&self, p: DVec2) -> DVec2 {
        self.position + self.rotation().rotate(p)
    }

    /// Room point to platform-local coordinates.
    pub fn room_to_local(&self, p: DVec2) -> DVec2 {
        let r = self.rotation();
        DVec2::new(r.x, -r.y).rotate(p - self.position)
    }

    /// The flattened outline (fillets as arcs within FLATTEN_TOLERANCE), validated.
    pub fn outline_path(&self) -> Result<FlatPath, OutlineError> {
        self.outline.flatten()
    }

    /// Leg centres in the platform frame (M1-SPEC §3.3); empty for `Support::Fixed`.
    pub fn leg_positions(&self) -> Vec<DVec2> {
        let Support::Legs { size, inset } = self.support else {
            return Vec::new();
        };
        let Ok(path) = self.outline_path() else {
            return Vec::new();
        };
        let flat = &path.points;
        let mut corners: Vec<DVec2> = self.outline.corners().iter().map(|c| c.point).collect();
        if lab_geom::signed_area(&corners) < 0.0 {
            corners.reverse();
        }
        let n = corners.len();

        // 1. Corner candidates at distance `inset` from both edges of every corner up to 150°.
        let max_angle = 150f64.to_radians() + 1e-9;
        let candidates: Vec<DVec2> = (0..n)
            .filter(|&k| lab_geom::interior_angle(&corners, k) <= max_angle)
            .map(|k| {
                let p = corners[k];
                let u = (corners[(k + n - 1) % n] - p).normalize_or_zero();
                let v = (corners[(k + 1) % n] - p).normalize_or_zero();
                let theta = u.dot(v).clamp(-1.0, 1.0).acos();
                p + (u + v).normalize_or_zero() * (inset / (theta / 2.0).sin())
            })
            .collect();

        // 2. Span fill between consecutive candidates along the outline.
        let m = candidates.len();
        let mut points = Vec::with_capacity(m * 2);
        for k in 0..m {
            let a = candidates[k];
            points.push(a);
            let b = candidates[(k + 1) % m];
            let d = a.distance(b);
            if m > 1 && d > LEG_MAX_SPAN {
                let extra = (d / LEG_MAX_SPAN).ceil() as usize - 1;
                for s in 1..=extra {
                    points.push(a + (b - a) * (s as f64 / (extra + 1) as f64));
                }
            }
        }

        // 3. Keep test and 4. spacing.
        let select = |points: &[DVec2]| {
            let mut kept: Vec<DVec2> = Vec::new();
            for &c in points {
                if kept.len() == MAX_LEGS {
                    break;
                }
                let inside =
                    lab_geom::point_in_polygon(flat, c) && lab_geom::distance_to_boundary(flat, c) >= size * 0.7072;
                if inside && kept.iter().all(|k| k.distance(c) >= size) {
                    kept.push(c);
                }
            }
            kept
        };
        let legs = select(&points);
        if !legs.is_empty() {
            return legs;
        }

        // 5. Fallback: the bounding box corners inset, then the centre.
        let (lo, hi) = self.outline.bounds();
        let legs = select(&[
            DVec2::new(lo.x + inset, lo.y + inset),
            DVec2::new(hi.x - inset, lo.y + inset),
            DVec2::new(hi.x - inset, hi.y - inset),
            DVec2::new(lo.x + inset, hi.y - inset),
        ]);
        if !legs.is_empty() {
            return legs;
        }
        let centre = (lo + hi) / 2.0;
        if lab_geom::point_in_polygon(flat, centre) { vec![centre] } else { Vec::new() }
    }

    /// Room-space bounding box of the platform, down to the floor for legs, otherwise to the
    /// underside.
    pub fn room_aabb(&self) -> (DVec3, DVec3) {
        let points: Vec<DVec2> = self.outline.corners().iter().map(|c| self.local_to_room(c.point)).collect();
        let (lo, hi) = lab_geom::bounds(&points);
        let bottom = match self.support {
            Support::Legs { .. } | Support::Isolators { .. } => 0.0,
            // An OnPlatform box from its own fields; Document::platform_room_aabb composes the pose.
            Support::Fixed | Support::OnPlatform { .. } => self.top_height - self.thickness,
        };
        (lo.extend(bottom), hi.extend(self.top_height))
    }
}

/// What a node is placed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Parent {
    Room,
    Platform(PlatformId),
    Node(NodeId),
}

/// How a node is held by its parent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Attach {
    Free,
    /// Bolted to a platform hole.
    Hole { hole: LatticeIndex },
    /// Connector to connector (docs/M2-PLAN.md, "Mate pose").
    Mate { self_conn: String, parent_conn: String, slide: Mm, twist: f64 },
    /// Feature-to-feature constraints to the parent (docs/M8-PLAN.md B); solved by `lab_mates::constraints`.
    Constrained { constraints: Vec<Constraint> },
    /// Closed-form joint to the parent (docs/M9-PLAN.md C); posed by `lab_mates::joints`.
    Joint(Joint),
}

/// A joint between a child origin frame and a parent origin frame (docs/M9-PLAN.md C).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub kind: JointKind,
    /// Joint origin in the child's part frame (z = joint axis).
    pub child: Frame,
    /// In the parent's frame (part frame / platform frame).
    pub parent: Frame,
    /// mm, in the parent origin frame.
    #[serde(default)]
    pub offset: DVec3,
    /// Radians, about the parent origin z.
    #[serde(default)]
    pub angle: f64,
    /// Child z runs against parent z.
    #[serde(default)]
    pub flip: bool,
    /// Current DOF values (mm / rad), order = `lab_mates::joints::dofs(kind)`.
    #[serde(default)]
    pub values: [f64; 3],
    #[serde(default)]
    pub limits: [Option<Limit>; 3],
    /// Pose kept, motion and re-solve off.
    #[serde(default)]
    pub suppressed: bool,
    /// Creation order (relationships bar).
    #[serde(default)]
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub min: f64,
    pub max: f64,
    pub rest: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointKind {
    Rigid,
    Revolute,
    Slider,
    Cylindrical,
    PinSlot,
    Planar,
    Ball,
}

/// One constraint between a child feature and a parent feature (docs/M8-PLAN.md B).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constraint {
    pub kind: ConstraintKind,
    /// In the child's part frame.
    pub child: Feature,
    /// In the parent's frame (part frame for a node, platform frame for a platform).
    pub parent: Feature,
    /// Mate/Flush: gap along the parent normal. Concentric: unused in v1 (the axial slide stays free).
    #[serde(default)]
    pub offset: Mm,
    /// Radians: Angle kind, or the Concentric twist when `lock_rotation`.
    #[serde(default)]
    pub angle: f64,
    /// Concentric: the child axis runs against the parent axis.
    #[serde(default)]
    pub flip: bool,
    #[serde(default)]
    pub lock_rotation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConstraintKind {
    Mate,
    Flush,
    Concentric,
    Angle,
}

/// A placed object: a catalog part, or (M0/M1) a primitive shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub name: String,
    /// Catalog part id, e.g. `generic:post-12.7`.
    pub part: String,
    pub parent: Parent,
    pub attach: Attach,
    /// Relative to the parent frame: room, platform frame (origin on the top surface), or the
    /// parent node's frame. Box/Cylinder: centre of the shape. Part: the part origin.
    pub position: DVec3,
    pub rotation: DQuat,
    pub shape: Shape,
    pub finish: Finish,
    /// Overrides of the catalog def's generator params.
    #[serde(default)]
    pub params: Params,
    pub pickable: bool,
    #[serde(default)]
    pub locked: bool,
    /// Plain clicks pass through; Shift+click selects (distinct from `locked`, which grounds).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub select_lock: bool,
    /// Free-text user note (M7 D).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The 2D symbol the SVG export draws for this part, by symbol id (`None`: picked from the
    /// part automatically). `none` leaves the part out of the diagram; any other id no symbol has
    /// is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_2d: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Box {
        size: DVec3,
    },
    /// Axis along local +Z, centred on the node position.
    Cylinder {
        radius: Mm,
        length: Mm,
    },
    /// Mesh from the catalog def of `Node::part` with `Node::params`; position is the part origin.
    Part,
}

impl Shape {
    /// Half-extent along local +Z, i.e. how far the shape reaches above its centre.
    pub fn half_height(&self) -> Mm {
        match self {
            Shape::Box { size } => size.z / 2.0,
            Shape::Cylinder { length, .. } => length / 2.0,
            Shape::Part => 0.0,
        }
    }
}

/// Surface finish. The viewport decides how each finish is rendered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Finish {
    AnodizedBlack,
    Stainless,
    Mirror,
    Glass,
    Painted {
        rgb: [u8; 3],
    },
    /// A visualised laser beam (not a physical part).
    Beam {
        wavelength_nm: f64,
    },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::outline::{OutlineCorner, RectCorner};

    fn v(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    fn table(outline: Outline, inset: f64) -> Platform {
        Platform { select_lock: false,
            id: PlatformId(1),
            name: "Table A".into(),
            kind: PlatformKind::OpticalTable,
            surface: Surface::Stainless,
            outline,
            thickness: 210.0,
            top_height: 800.0,
            position: DVec2::ZERO,
            rotation_z: 0.0,
            hole_grid: Some(HoleGrid::metric()),
            support: Support::Legs { size: 120.0, inset },
        }
    }

    fn key(p: DVec2) -> (i64, i64) {
        ((p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64)
    }

    #[test]
    fn l1_rectangle_legs_match_m0() {
        let p = table(Outline::Rectangle { size: v(1200.0, 900.0) }, 120.0);
        let legs = p.leg_positions();
        let (hx, hy) = (600.0 - 120.0, 450.0 - 120.0);
        let m0: BTreeSet<_> = [v(-hx, -hy), v(hx, -hy), v(hx, hy), v(-hx, hy)].into_iter().map(key).collect();
        assert_eq!(legs.len(), 4);
        for leg in &legs {
            let near = [v(-hx, -hy), v(hx, -hy), v(hx, hy), v(-hx, hy)].iter().any(|m| m.distance(*leg) < 1e-9);
            assert!(near, "{leg}");
        }
        assert_eq!(legs.iter().copied().map(key).collect::<BTreeSet<_>>(), m0);
    }

    #[test]
    fn l1_span_fill() {
        let legs = table(Outline::Rectangle { size: v(3000.0, 1500.0) }, 150.0).leg_positions();
        assert_eq!(legs.len(), 6);
        assert!(legs.iter().any(|p| p.distance(v(0.0, -600.0)) < 1e-9));
        assert!(legs.iter().any(|p| p.distance(v(0.0, 600.0)) < 1e-9));
        assert_eq!(table(Outline::Rectangle { size: v(2400.0, 1200.0) }, 150.0).leg_positions().len(), 4);
        // A clockwise polygon gives the same legs.
        let mut corners = Outline::Rectangle { size: v(3000.0, 1500.0) }.corners();
        corners.reverse();
        let cw = table(Outline::Polygon { corners }, 150.0).leg_positions();
        assert_eq!(cw.iter().copied().map(key).collect::<BTreeSet<_>>(), legs.iter().copied().map(key).collect());
    }

    #[test]
    fn l1_l_shape_has_five_legs() {
        let outline =
            Outline::LShape { size: v(1200.0, 900.0), notch: v(400.0, 300.0), notch_corner: RectCorner::XPosYPos };
        let legs = table(outline, 150.0).leg_positions();
        assert_eq!(legs.len(), 5);
        assert!(!legs.iter().any(|p| p.x > 200.0 - 1e-9 && p.y > 150.0 - 1e-9));
    }

    #[test]
    fn l1_forty_gon() {
        // Alternating tips and dents: 20 convex corners below 150°.
        let corners: Vec<OutlineCorner> = (0..40)
            .map(|k| {
                let a = k as f64 * std::f64::consts::TAU / 40.0;
                let r = if k % 2 == 0 { 2000.0 } else { 1500.0 };
                OutlineCorner::sharp(v(a.cos(), a.sin()) * r)
            })
            .collect();
        let p = table(Outline::Polygon { corners }, 150.0);
        let legs = p.leg_positions();
        assert!(!legs.is_empty() && legs.len() <= MAX_LEGS, "{}", legs.len());
        let flat = p.outline_path().unwrap().points;
        for leg in &legs {
            assert!(lab_geom::point_in_polygon(&flat, *leg));
            assert!(lab_geom::distance_to_boundary(&flat, *leg) >= 120.0 * 0.7072);
        }
        // A regular 40-gon has no corner below 150°: the fallback leaves only the centre.
        let corners: Vec<OutlineCorner> = (0..40)
            .map(|k| OutlineCorner::sharp(DVec2::from_angle(k as f64 * std::f64::consts::TAU / 40.0) * 1000.0))
            .collect();
        let legs = table(Outline::Polygon { corners }, 150.0).leg_positions();
        assert_eq!(legs.len(), 1);
        assert!(legs[0].length() < 1e-9);
    }

    #[test]
    fn fixed_support_and_frames() {
        let mut p = table(Outline::Rectangle { size: v(600.0, 400.0) }, 120.0);
        p.position = v(1000.0, -500.0);
        p.rotation_z = std::f64::consts::FRAC_PI_2;
        let room = p.local_to_room(v(300.0, 0.0));
        assert!(room.distance(v(1000.0, -200.0)) < 1e-9);
        assert!(p.room_to_local(room).distance(v(300.0, 0.0)) < 1e-9);
        let (lo, hi) = p.room_aabb();
        assert!(lo.distance(DVec3::new(800.0, -800.0, 0.0)) < 1e-9, "{lo}");
        assert!(hi.distance(DVec3::new(1200.0, -200.0, 800.0)) < 1e-9, "{hi}");
        p.support = Support::Fixed;
        assert!(p.leg_positions().is_empty());
        assert_eq!(p.room_aabb().0.z, 590.0);
    }

    #[test]
    fn ids_and_lookup() {
        let mut doc = Document::new("Test");
        assert_eq!(doc.max_id(), 0);
        assert_eq!(doc.next_free_id(), 1);
        assert_eq!(doc.allocate_id(), 1);
        assert_eq!(doc.next_free_id(), 2);
        doc.bump_next_id(10);
        assert_eq!(doc.next_free_id(), 11);
        doc.bump_next_id(3);
        assert_eq!(doc.next_free_id(), 11);
        let mut other = doc.clone();
        other.set_next_id(50);
        assert!(doc.content_eq(&other));
        assert_ne!(doc, other);
        other.name = "Other".into();
        assert!(!doc.content_eq(&other));
        assert!(!doc.contains_id(1));
        assert_eq!(doc.schema_version, SCHEMA_VERSION);
    }

    fn node(id: u64, parent: Parent, attach: Attach) -> Node {
        Node {
            id: NodeId(id),
            name: format!("Node {id}"),
            part: "generic:box".into(),
            parent,
            attach,
            position: DVec3::ZERO,
            rotation: DQuat::IDENTITY,
            shape: Shape::Part,
            finish: Finish::AnodizedBlack,
            params: Params::new(),
            pickable: true,
            locked: false,
            select_lock: false,
            note: String::new(),
            symbol_2d: None,
        }
    }

    #[test]
    fn symbol_2d_is_saved_only_when_set_and_old_files_load() {
        let mut n = node(1, Parent::Platform(PlatformId(10)), Attach::Free);
        let plain = serde_json::to_string(&n).unwrap();
        assert!(!plain.contains("symbol_2d"), "an automatic symbol writes nothing");
        // A node saved before the field existed loads with the automatic symbol.
        assert_eq!(serde_json::from_str::<Node>(&plain).unwrap().symbol_2d, None);
        n.symbol_2d = Some("cavity".into());
        let saved = serde_json::to_string(&n).unwrap();
        assert!(saved.contains("\"symbol_2d\":\"cavity\""));
        assert_eq!(serde_json::from_str::<Node>(&saved).unwrap(), n);
    }

    #[test]
    fn old_document_without_groups_loads() {
        let doc = Document::new("Legacy");
        let mut value = serde_json::to_value(&doc).unwrap();
        assert!(value.as_object_mut().unwrap().remove("groups").is_some());
        let loaded: Document = serde_json::from_value(value.clone()).unwrap();
        assert!(loaded.groups.is_empty());
        let (migrated, _) = Document::from_json(&value.to_string()).unwrap();
        assert!(migrated.groups.is_empty());
    }

    #[test]
    fn chain_root_walks_mate_constrained_and_joint() {
        let mut doc = Document::new("Chain");
        let plat = Parent::Platform(PlatformId(10));
        let frame = Frame { origin: DVec3::ZERO, z: DVec3::Z, x: DVec3::X };
        doc.nodes.push(node(1, plat, Attach::Free));
        doc.nodes.push(node(
            2,
            Parent::Node(NodeId(1)),
            Attach::Mate { self_conn: "a".into(), parent_conn: "b".into(), slide: 0.0, twist: 0.0 },
        ));
        doc.nodes.push(node(3, Parent::Node(NodeId(2)), Attach::Constrained { constraints: Vec::new() }));
        doc.nodes.push(node(
            4,
            Parent::Node(NodeId(3)),
            Attach::Joint(Joint {
                kind: JointKind::Rigid,
                child: frame,
                parent: frame,
                offset: DVec3::ZERO,
                angle: 0.0,
                flip: false,
                values: [0.0; 3],
                limits: [None; 3],
                suppressed: false,
                seq: 0,
            }),
        ));
        assert_eq!(doc.chain_root(NodeId(4)), NodeId(1));
        assert_eq!(doc.chain_root(NodeId(1)), NodeId(1));
        assert_eq!(doc.top_parent(NodeId(4)), plat);

        // Cycle guard terminates on unvalidated cyclic data.
        doc.nodes.push(node(5, Parent::Node(NodeId(6)), Attach::Free));
        doc.nodes.push(node(6, Parent::Node(NodeId(5)), Attach::Free));
        let root = doc.chain_root(NodeId(5));
        assert!(root == NodeId(5) || root == NodeId(6));
    }

    /// Finding a part by halving the list finds what a look at every part finds, in any order.
    #[test]
    fn a_node_is_found_in_any_document_order() {
        let mut doc = Document::new("Order");
        for id in [2, 3, 5, 8, 13, 21, 34] {
            doc.nodes.push(node(id, Parent::Room, Attach::Free));
        }
        for turn in 0..7 {
            for id in (0..40).map(NodeId) {
                let slow = doc.nodes.iter().position(|n| n.id == id);
                assert_eq!(doc.node_index(id), slow, "{turn}");
                assert_eq!(doc.node(id).map(|n| n.id), slow.map(|_| id));
                assert_eq!(doc.node_mut(id).map(|n| n.id), slow.map(|_| id));
            }
            doc.nodes.rotate_left(1);
            doc.nodes.swap(turn, 3);
        }
    }

    #[test]
    fn all_children_are_those_asked_for_one_by_one() {
        let (mut doc, _) = Document::from_json(&crate::sample::demo_document().to_json().unwrap()).unwrap();
        // Hang the parts in chains and branches, some onto later ones.
        let ids: Vec<NodeId> = doc.nodes.iter().map(|n| n.id).collect();
        for (i, n) in doc.nodes.iter_mut().enumerate() {
            if i % 5 != 0 {
                n.parent = Parent::Node(ids[i / 2]);
            } else if i % 10 == 5 && i + 1 < ids.len() {
                n.parent = Parent::Node(ids[i - 5]);
            }
        }
        let all = doc.all_children();
        for id in ids {
            assert_eq!(all.of(Parent::Node(id)).iter().map(|n| n.id).collect::<Vec<_>>(), doc.children(Parent::Node(id)).map(|n| n.id).collect::<Vec<_>>());
            assert_eq!(all.below(Parent::Node(id)), doc.descendants(id));
        }
        // A loop ends.
        let mut doc = Document::new("Loop");
        doc.nodes.push(node(5, Parent::Node(NodeId(6)), Attach::Free));
        doc.nodes.push(node(6, Parent::Node(NodeId(5)), Attach::Free));
        assert_eq!(doc.all_children().below(Parent::Node(NodeId(5))), doc.descendants(NodeId(5)));
    }

    #[test]
    fn contains_id_sees_groups() {
        let mut doc = Document::new("Groups");
        let before = doc.clone();
        let group = crate::Group { id: crate::GroupId(77), name: "Optics".into(), members: vec![NodeId(1), NodeId(2)] };
        doc.groups.push(group.clone());
        assert!(doc.contains_id(77));
        assert_eq!(doc.max_id(), 77);
        assert_eq!(doc.group(GroupId(77)), Some(&group));
        assert_eq!(doc.group(GroupId(99)), None);
        assert_eq!(doc.group_of(NodeId(2)), Some(&group));
        assert_eq!(doc.group_of(NodeId(3)), None);
        assert!(!doc.content_eq(&before));
    }
}

#[cfg(test)]
mod svg_export_tests {
    use super::*;

    #[test]
    fn old_project_without_svg_export_loads_and_stays_clean() {
        let mut doc = Document::new("old");
        let json = doc.to_json().unwrap();
        assert!(!json.contains("svg_export"), "default settings are not written");
        let (loaded, _) = Document::from_json(&json).unwrap();
        assert!(loaded.svg_export.is_default());

        doc.svg_export.symbols = true;
        doc.svg_export.part_mut(NodeId(7)).rotation = 90.0;
        let (back, _) = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(back.svg_export, doc.svg_export);
    }

    #[test]
    fn partial_settings_fill_in_defaults() {
        let e: SvgExport = serde_json::from_str(r#"{"symbols":true,"parts":[{"id":3,"dx":5.0}]}"#).unwrap();
        assert!(e.symbols && e.labels && e.margin_pct == 4.0);
        assert_eq!(e.parts[0].scale, 1.0);
        // Files from before the 2D diagram have no flip, label, notes or pages.
        let p = &e.parts[0];
        assert!(!p.flip && p.label.is_empty() && p.label_pos == LabelPos::Auto);
        assert!(e.notes.is_empty() && e.pages.is_empty() && e.page == 0);
        assert!(e.beam_style == BeamStyle::Width && e.beam_ratio == 10.0);
    }

    #[test]
    fn older_versions_can_still_read_a_shape() {
        let shape = DiagramNote { shape: NoteShape::Ellipse, ..Default::default() };
        // The kind stays one of the three they know.
        assert_eq!(serde_json::to_value(&shape).unwrap()["kind"], "text");
        // And a note of theirs is a plain one here.
        let old: DiagramNote = serde_json::from_str(r#"{"kind":"arrow","x":1.0,"y":2.0,"x2":3.0,"y2":4.0,"text":"in"}"#).unwrap();
        assert!(old.width == 1.0 && old.size == 1.0 && old.shape == NoteShape::None && old.color.is_empty());
    }

    #[test]
    fn diagram_data_round_trips() {
        let mut doc = Document::new("diagram");
        let p = doc.svg_export.part_mut(NodeId(4));
        (p.flip, p.label, p.label_pos) = (true, "Pump".into(), LabelPos::Below);
        doc.svg_export.notes.push(DiagramNote { kind: NoteKind::Dimension, x: 1.0, y: 2.0, x2: 50.0, y2: 2.0, ..Default::default() });
        doc.svg_export.notes.push(DiagramNote { shape: NoteShape::Rect, x2: 9.0, y2: 8.0, color: "#1971c2".into(), fill: NoteFill::Light, width: 2.0, dash: true, behind: true, ..Default::default() });
        doc.svg_export.notes.push(DiagramNote { shape: NoteShape::Symbol, symbol: "from-a-newer-version".into(), rotation: 30.0, flip: true, size: 2.0, ..Default::default() });
        doc.svg_export.notes.push(DiagramNote { shape: NoteShape::Beam, x2: 90.0, wavelength: 461.0, d1: 6.0, d2: 2.0, focus: Some(0.25), focus_d: 0.5, group: 3, ..Default::default() });
        (doc.svg_export.beam_style, doc.svg_export.beam_ratio) = (BeamStyle::Line, 25.0);
        doc.svg_export.pages.push(DiagramPage { name: "Detail".into(), area: Some([0.0, 0.0, 100.0, 80.0]), scale: 2.0 });
        doc.svg_export.page = 0;
        let (back, _) = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(back.svg_export, doc.svg_export);
        assert!(!back.svg_export.parts[0].is_neutral());
    }
}
