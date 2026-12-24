//! The 2D export panel and the 2D Diagram editor share this draft editor: parts and labels can be
//! selected and dragged in the export preview; turning, hiding and labels are edited in the 2D
//! Diagram. The adjustments live in a draft; they reach the
//! project (as `svg_export`, one undo step) only when the drawing is saved, and never the 3D scene.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use lab_app::svg::{PartHit, Rendered, SvgOptions, SvgScene, grow_to, is_hex_color, note_area, note_handles};
use lab_app::svg_symbols;
use lab_core::glam::DVec2;
use lab_core::model::{BeamStyle, DiagramNote, DiagramPage, LabelPos, NodeId, NoteFill, NoteKind, NoteShape, PartExport, SvgExport, SvgTheme};
use lab_ui::{AppWindow, SvgPartRow};
use slint::{Image, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::diagram_image::Job;

/// Something on the page that can be selected: a part, or a note (index into `draft.notes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Part(NodeId),
    Note(usize),
}

#[derive(Clone, Copy)]
enum Grab {
    /// Moves everything selected.
    Move,
    /// Moves the label of the part.
    Label,
    /// Moves the end or corner of the note: which of `x`/`x2` and `y`/`y2`. `new`: it is being
    /// drawn, so a click without a drag gives it a size.
    End { x2: bool, y2: bool, new: bool },
}

/// A drag of what is selected.
struct Drag {
    /// What is under the pointer.
    item: Item,
    grab: Grab,
    start: DVec2,
    /// What is selected, as it was before.
    parts: Vec<PartExport>,
    notes: Vec<(usize, DiagramNote)>,
    /// The press itself selected it.
    fresh: bool,
    /// The pointer left the place where it went down: not a click any more.
    moved: bool,
}

/// What the next press on the page draws.
fn tool_note(tool: &str) -> Option<DiagramNote> {
    if let Some(id) = tool.strip_prefix("symbol:") {
        return svg_symbols::symbol(id).map(|s| DiagramNote { shape: NoteShape::Symbol, symbol: s.id.clone(), ..Default::default() });
    }
    let (kind, shape) = match tool {
        "text" => (NoteKind::Text, NoteShape::None),
        "arrow" => (NoteKind::Arrow, NoteShape::None),
        "dimension" => (NoteKind::Dimension, NoteShape::None),
        "line" => (NoteKind::Text, NoteShape::Line),
        "rect" => (NoteKind::Text, NoteShape::Rect),
        "ellipse" => (NoteKind::Text, NoteShape::Ellipse),
        "beam" => (NoteKind::Text, NoteShape::Beam),
        _ => return None,
    };
    let text = if tool == "text" { "Text".into() } else { String::new() };
    // As thick as a beam, so it stands out as much.
    Some(DiagramNote { kind, shape, text, width: 2.0, ..Default::default() })
}

/// `to`, turned about `from` onto the nearest 45° step when it is within 4° of it.
fn snap(from: DVec2, to: DVec2) -> DVec2 {
    let d = to - from;
    let step = std::f64::consts::FRAC_PI_4;
    let near = (d.to_angle() / step).round() * step;
    let along = DVec2::from_angle(near);
    if (d.to_angle() - near).abs() < 4f64.to_radians() { from + along * d.dot(along) } else { to }
}

/// `to`, turned about `from` onto the nearest 45° step.
fn snap_always(from: DVec2, to: DVec2) -> DVec2 {
    let step = std::f64::consts::FRAC_PI_4;
    let along = DVec2::from_angle(((to - from).to_angle() / step).round() * step);
    from + along * (to - from).dot(along)
}

/// `to`, moved so that the box from `from` is as high as it is wide.
fn square(from: DVec2, to: DVec2) -> DVec2 {
    let d = to - from;
    from + DVec2::new(1f64.copysign(d.x), 1f64.copysign(d.y)) * d.abs().max_element()
}

/// The line a note is drawn along, closed for a box.
fn note_path(n: &DiagramNote) -> Vec<DVec2> {
    if let Some(area) = note_area(n) {
        return area;
    }
    let (a, b) = (DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2));
    match n.shape {
        NoteShape::Rect => vec![a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)],
        NoteShape::Ellipse => (0..48).map(|i| (a + b) / 2.0 + DVec2::from_angle(i as f64 / 48.0 * std::f64::consts::TAU) * (b - a) / 2.0).collect(),
        _ if n.is_text() => Vec::new(),
        _ => vec![a, b],
    }
}

/// One finding of the diagram check: text, the action that fixes it, level (1 warning, 2 error).
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub text: String,
    pub fix: String,
    pub level: i32,
}

/// A pan in progress: the page under the pointer stays under the pointer.
struct Pan {
    start: DVec2,
    centre: DVec2,
    view: [f64; 4],
    /// The pointer left the place where it went down: not a click any more.
    moved: bool,
}

/// How far, in pixels, a click may shake, or miss a thin symbol.
const CLICK_SLOP: f64 = 4.0;

const MAX_ZOOM: f64 = 16.0;
/// One notch of the mouse wheel.
const WHEEL_STEP: f64 = 1.25;

/// Draft state of the open export panel.
pub struct SvgEditor {
    scene: Arc<SvgScene>,
    pub draft: SvgExport,
    /// What is selected, each once.
    sel: Vec<Item>,
    drag: Option<Drag>,
    /// Ctrl and Shift, as the last pointer event had them.
    ctrl: bool,
    shift: bool,
    /// A drag on empty paper selects what is inside its frame; without it, it moves a zoomed page.
    pub frames: bool,
    /// Where the frame that is being dragged started, and whether the pointer left that place.
    frame: Option<(DVec2, bool)>,
    last: Rendered,
    /// Page rectangle kept while a drag is going on.
    frozen: Option<[f64; 4]>,
    /// Preview zoom (1 = the whole drawing) and the page point at its centre. Preview only.
    zoom: f64,
    centre: DVec2,
    /// Width / height of the canvas the preview fills; `None` shows just the page.
    aspect: Option<f64>,
    pan: Option<Pan>,
    /// The drawing tool in use ([`tool_note`]); "" selects and moves.
    tool: String,
    /// A text was just placed: its field wants the keyboard.
    new_text: bool,
    /// Pages of a large diagram: the first and the newest one asked for, and what the newest shows.
    pages: Option<(u64, u64)>,
    aim: [f64; 4],
    /// Size of the canvas in pixels, once it is known.
    canvas: Option<(u32, u32)>,
}

/// From this many parts on, the 2D Diagram is drawn on the side ([`crate::diagram_image`]).
const LARGE: usize = 1001;

impl SvgEditor {
    pub fn new(scene: SvgScene, mut draft: SvgExport) -> Self {
        // Entries of parts that no longer exist would only sit in the file.
        draft.parts.retain(|p| scene.has_part(p.id));
        // A large drawing takes a while: only once, by whoever shows it.
        let last = if scene.part_count() < LARGE { scene.render(&SvgOptions::from(&draft)) } else { Rendered::default() };
        Self { scene: Arc::new(scene), pages: None, aim: [0.0; 4], canvas: None, draft, sel: Vec::new(), drag: None, ctrl: false, shift: false, frames: false, frame: None, last, frozen: None, zoom: 1.0, centre: DVec2::ZERO, aspect: None, pan: None, tool: String::new(), new_text: false }
    }

    /// Takes a new scene and settings (after an edit, undo or a 3D change), keeping the
    /// selection, zoom and pan where they still make sense.
    pub fn reload(&mut self, scene: SvgScene, mut draft: SvgExport) {
        draft.parts.retain(|p| scene.has_part(p.id));
        self.sel.retain(|item| match item {
            Item::Part(id) => scene.has_part(*id),
            Item::Note(i) => *i < draft.notes.len(),
        });
        self.scene = Arc::new(scene);
        self.draft = draft;
        self.drag = None;
        self.frame = None;
        self.frozen = None;
        // A page of the large drawing before it must not replace the smaller one.
        if !self.is_large() {
            self.pages = None;
        }
    }

    pub fn scene(&self) -> &SvgScene {
        &self.scene
    }

    /// The part, when it is all that is selected.
    pub fn selected(&self) -> Option<NodeId> {
        if let [Item::Part(id)] = self.sel[..] { Some(id) } else { None }
    }

    /// The note, when it is all that is selected.
    pub fn selected_note(&self) -> Option<usize> {
        if let [Item::Note(i)] = self.sel[..] { Some(i) } else { None }
    }

    pub fn is_selected(&self, item: Item) -> bool {
        self.sel.contains(&item)
    }

    pub fn selected_parts(&self) -> Vec<NodeId> {
        self.sel.iter().filter_map(|i| if let Item::Part(id) = i { Some(*id) } else { None }).collect()
    }

    pub fn selected_notes(&self) -> Vec<usize> {
        self.sel.iter().filter_map(|i| if let Item::Note(i) = i { Some(*i) } else { None }).collect()
    }

    /// The group an item is in; 0 is none.
    fn group_of(&self, item: Item) -> u32 {
        match item {
            Item::Part(id) => self.draft.part(id).map_or(0, |p| p.group),
            Item::Note(i) => self.draft.notes.get(i).map_or(0, |n| n.group),
        }
    }

    fn set_group(&mut self, item: Item, group: u32) {
        match item {
            Item::Part(id) => self.draft.part_mut(id).group = group,
            Item::Note(i) => self.draft.notes[i].group = group,
        }
    }

    /// Everything in the group of `item`, or just the item.
    fn whole(&self, item: Item) -> Vec<Item> {
        let group = self.group_of(item);
        if group == 0 {
            return vec![item];
        }
        let parts = self.draft.parts.iter().filter(|p| p.group == group).map(|p| Item::Part(p.id));
        parts.chain(self.draft.notes.iter().enumerate().filter(|(_, n)| n.group == group).map(|(i, _)| Item::Note(i))).collect()
    }

    /// Everything selected is one whole group.
    pub fn is_group(&self) -> bool {
        self.sel.len() > 1 && self.sel.first().is_some_and(|&i| self.is_whole(i))
    }

    /// The selection is the whole group of `item`, no more.
    fn is_whole(&self, item: Item) -> bool {
        let whole = self.whole(item);
        whole.len() == self.sel.len() && whole.iter().all(|i| self.is_selected(*i))
    }

    /// Something selected is in a group.
    pub fn in_group(&self) -> bool {
        self.sel.iter().any(|&i| self.whole(i).len() > 1)
    }

    /// Adds items, with the rest of their groups.
    fn add(&mut self, items: &[Item]) {
        for item in items.iter().flat_map(|&i| self.whole(i)).collect::<Vec<_>>() {
            if !self.is_selected(item) {
                self.sel.push(item);
            }
        }
    }

    /// The drawn parts and the notes that `inside` accepts, each by its outline.
    fn drawn_items(&self, inside: impl Fn(&[DVec2]) -> bool) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        for h in self.last.hits.iter().filter(|h| self.scene.has_part(h.id) && inside(&h.outline)) {
            let item = Item::Part(self.scene.optic_for(h.id));
            if !out.contains(&item) {
                out.push(item);
            }
        }
        out.extend((0..self.draft.notes.len()).filter(|&i| {
            let path = note_path(&self.draft.notes[i]);
            let label = self.last.note_labels.get(i).copied().flatten().map(|(lo, hi)| vec![lo, hi]);
            // A text is only its text; of the others the drawing counts, not the text beside it.
            if path.is_empty() { label.is_some_and(|l| inside(&l)) } else { inside(&path) }
        }).map(Item::Note));
        out
    }

    /// A frame is being dragged on the page.
    pub fn framing(&self) -> bool {
        self.frame.is_some()
    }

    /// The keys held down during the next pointer event.
    pub fn set_keys(&mut self, ctrl: bool, shift: bool) {
        (self.ctrl, self.shift) = (ctrl, shift);
    }

    pub fn tool(&self) -> &str {
        &self.tool
    }

    /// True once after a text was placed on the page.
    pub fn take_new_text(&mut self) -> bool {
        std::mem::take(&mut self.new_text)
    }

    /// The topmost note at a page position. `above`: the ones that win over a part there (the line
    /// or text of a note in front, and all of a solid box). Otherwise the rest: what lies behind,
    /// and the inside of a filled box, so the parts in it can still be clicked.
    fn note_at(&self, at: DVec2, slop: f64, above: bool) -> Option<usize> {
        (0..self.draft.notes.len()).rev().find(|&i| {
            let n = &self.draft.notes[i];
            let label = self.last.note_labels.get(i).copied().flatten();
            let path = note_path(n);
            let on_label = label.is_some_and(|(lo, hi)| at.cmpge(lo).all() && at.cmple(hi).all());
            let line = on_label || distance(&path, at) <= slop;
            let within = (n.is_symbol() || n.is_beam() || (n.is_box() && n.fill != NoteFill::None)) && inside(&path, at);
            // A beam passes behind the symbols, so only its text is on top.
            let wins = !n.behind && if n.is_beam() { on_label } else { line || (within && (n.is_symbol() || n.fill == NoteFill::Solid)) };
            if above { wins } else { line || within }
        })
    }

    /// Where a beam's end (or a symbol placed there) goes when it is near the end of another beam
    /// or the origin of a free symbol. With it the beam that ends there. `skip` is the one that moves.
    fn joint(&self, skip: usize, at: DVec2, reach: f64) -> Option<(DVec2, Option<usize>)> {
        let notes = || self.draft.notes.iter().enumerate().filter(move |(i, _)| *i != skip);
        let ends = notes().filter(|(_, n)| n.is_beam()).map(|(i, n)| (DVec2::new(n.x2, n.y2), Some(i)));
        let others = notes().filter(|(_, n)| n.is_beam() || n.is_symbol()).map(|(_, n)| (DVec2::new(n.x, n.y), None));
        // The first of several at one place counts: the end of a beam.
        ends.chain(others).filter(|(p, _)| p.distance(at) <= reach).min_by(|a, b| a.0.distance(at).total_cmp(&b.0.distance(at)))
    }

    pub fn select(&mut self, id: Option<NodeId>) {
        match id.filter(|id| self.scene.has_part(*id)) {
            Some(id) => self.sel = vec![Item::Part(id)],
            None => self.sel.retain(|i| matches!(i, Item::Note(_))),
        }
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// A drag is going on (the settings are not final yet).
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.frame.is_some()
    }

    /// The current page, created when the diagram has none yet.
    fn page_mut(&mut self) -> &mut DiagramPage {
        if self.draft.pages.is_empty() {
            self.draft.pages.push(DiagramPage::default());
        }
        self.draft.page = self.draft.page.min(self.draft.pages.len() - 1);
        &mut self.draft.pages[self.draft.page]
    }

    /// Renders the drawing (with the selection frame) and keeps it for hit tests.
    pub fn render_image(&mut self, fast: bool) -> Option<Image> {
        let rendered = self.scene.render(&self.options(fast));
        let image = Image::load_from_svg_data(rendered.svg.as_bytes()).ok();
        self.last = rendered;
        image
    }

    /// So many parts that drawing them would hold up the window.
    pub fn is_large(&self) -> bool {
        self.scene.part_count() >= LARGE
    }

    /// The size of the canvas on the screen, in pixels.
    pub fn set_canvas(&mut self, w: f64, h: f64) {
        self.canvas = (w >= 1.0 && h >= 1.0).then_some((w.round() as u32, h.round() as u32)).or(self.canvas);
    }

    /// The page to draw on the side, once the canvas is known. Pointer positions count on what it
    /// will show from now on.
    pub fn next_page(&mut self, fast: bool) -> Option<Job> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let size = self.canvas?;
        let options = self.options(fast);
        let id = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        self.pages = Some((self.pages.map_or(id, |p| p.0), id));
        self.aim = options.page.unwrap_or_else(|| grow_to(self.last.fit, options.aspect));
        self.last.view_box = self.aim;
        Some(Job { id, scene: self.scene.clone(), options, size })
    }

    /// The page was asked for by this editor.
    pub fn asked_for(&self, page: u64) -> bool {
        self.pages.is_some_and(|(first, newest)| (first..=newest).contains(&page))
    }

    /// Takes a page drawn on the side for hit tests.
    pub fn drawn(&mut self, page: u64, rendered: Rendered) {
        self.last = rendered;
        if self.pages.is_some_and(|(_, newest)| page != newest) {
            self.last.view_box = self.aim;
        }
    }

    /// Problems of the diagram, each with the action that fixes it.
    pub fn checks(&self) -> Vec<Issue> {
        let mut out = Vec::new();
        let name = |id| self.scene.part_name(id).unwrap_or("?").to_string();
        let overlap = |a: (DVec2, DVec2), b: (DVec2, DVec2)| a.0.cmple(b.1).all() && b.0.cmple(a.1).all();
        let labels: Vec<(NodeId, (DVec2, DVec2))> = self.last.hits.iter().filter_map(|h| h.label.map(|l| (h.id, l))).collect();
        for (i, (a, la)) in labels.iter().enumerate() {
            if let Some((b, _)) = labels[i + 1..].iter().find(|(_, lb)| overlap(*la, *lb)) {
                out.push(Issue { text: format!("Labels of {} and {} overlap", name(*a), name(*b)), fix: format!("fix-label:{}", b.0), level: 1 });
            }
        }
        let area = self.draft.pages.get(self.draft.page).and_then(|p| p.area);
        if let Some([x, y, w, h]) = area {
            for hit in &self.last.hits {
                let inside = hit.outline.iter().all(|p| p.x >= x && p.y >= y && p.x <= x + w && p.y <= y + h);
                if !inside {
                    out.push(Issue { text: format!("{} is outside the page area", name(hit.id)), fix: "page:fit".into(), level: 1 });
                }
            }
        }
        for p in self.draft.parts.iter().filter(|p| p.hidden && self.scene.beam_touches(p.id)) {
            out.push(Issue { text: format!("{} is hidden but beams reach it", name(p.id)), fix: format!("show:{}", p.id.0), level: 2 });
        }
        out
    }

    /// The drawing as it will be saved (no selection frame).
    pub fn final_svg(&self) -> String {
        self.scene.render(&SvgOptions::from(&self.draft)).svg
    }

    /// The draft without neutral entries, ready to store in the project.
    pub fn settings(&self) -> SvgExport {
        let mut s = self.draft.clone();
        s.parts.retain(|p| !p.is_neutral());
        s
    }

    fn options(&self, fast: bool) -> SvgOptions {
        let mut o = SvgOptions::from(&self.draft);
        o.selected = self.selected_parts();
        // The hole grid can be thousands of circles: leave it out while dragging.
        o.holes &= !fast;
        o.aspect = self.aspect;
        o.page = self.frozen.or_else(|| self.zoom_page());
        o.selected_notes = self.selected_notes();
        o.dim_stale = true;
        o
    }

    /// The page rectangle of the zoomed preview; `None` when it shows the whole drawing.
    fn zoom_page(&self) -> Option<[f64; 4]> {
        if self.zoom <= 1.0 {
            return None;
        }
        let [_, _, w, h] = grow_to(self.last.fit, self.aspect);
        let (w, h) = (w / self.zoom, h / self.zoom);
        Some([self.centre.x - w / 2.0, self.centre.y - h / 2.0, w, h])
    }

    fn zoom_by(&mut self, factor: f64) {
        let [x, y, w, h] = self.last.fit;
        if self.zoom <= 1.0 {
            // Start from the selected part when there is one, else from the middle of the drawing.
            let part = self.selected().and_then(|id| self.scene.part_origin(id));
            self.centre = part.unwrap_or(DVec2::new(x + w / 2.0, y + h / 2.0));
        }
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
    }

    /// Fills a canvas of this shape (width / height) with the drawing. Returns true when it changed.
    pub fn set_aspect(&mut self, aspect: f64) -> bool {
        let new = (aspect.is_finite() && aspect > 0.0).then_some(aspect);
        let changed = new != self.aspect;
        self.aspect = new;
        changed
    }

    /// Zooms by wheel notches (positive: in), keeping what is under the pointer in place.
    pub fn wheel(&mut self, notches: f64, x: f64, y: f64, w: f64, h: f64) -> bool {
        if w < 1.0 || h < 1.0 || self.last.svg.is_empty() || self.dragging() || self.pan.is_some() {
            return false;
        }
        let at = self.to_page(x, y, w, h);
        let [vx, vy, vw, vh] = self.last.view_box;
        let middle = DVec2::new(vx + vw / 2.0, vy + vh / 2.0);
        let zoom = (self.zoom * WHEEL_STEP.powf(notches)).clamp(1.0, MAX_ZOOM);
        // Rounding must not leave a drawing at "100%" that still pans.
        let zoom = if zoom < 1.001 { 1.0 } else { zoom };
        if zoom == self.zoom {
            return false;
        }
        self.centre = at - (at - middle) * (self.zoom / zoom);
        self.zoom = zoom;
        true
    }

    /// Page position (mm) of a pointer position inside the preview box.
    fn to_page(&self, x: f64, y: f64, w: f64, h: f64) -> DVec2 {
        Self::to_page_in(self.last.view_box, x, y, w, h)
    }

    fn to_page_in([vx, vy, vw, vh]: [f64; 4], x: f64, y: f64, w: f64, h: f64) -> DVec2 {
        let scale = (w / vw).min(h / vh).max(1e-9);
        DVec2::new((x - (w - vw * scale) / 2.0) / scale + vx, (y - (h - vh * scale) / 2.0) / scale + vy)
    }

    /// What is at a page position, else the nearest part no more than `slop` mm away.
    fn pick(&self, at: DVec2, slop: f64) -> Option<(Item, Grab)> {
        let label = |h: &PartHit| h.label.is_some_and(|(lo, hi)| at.cmpge(lo).all() && at.cmple(hi).all());
        // A click on a mount picks the optic it holds: the stack moves as one.
        let part = |h: &PartHit| (Item::Part(self.scene.optic_for(h.id)), Grab::Move);
        self.last
            .hits
            .iter()
            .rev()
            .filter(|h| self.scene.has_part(h.id))
            .find(|h| label(h))
            .map(|h| (Item::Part(h.id), Grab::Label))
            .or_else(|| self.last.hits.iter().rev().filter(|h| self.scene.has_part(h.id)).find(|h| inside(&h.outline, at)).map(part))
            .or_else(|| {
                let far = self.last.hits.iter().filter(|h| self.scene.has_part(h.id)).map(|h| (h, distance(&h.outline, at)));
                far.filter(|(_, d)| *d <= slop).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| part(h))
            })
    }

    /// What a click at a page position takes: a note on top, a part, a note behind.
    fn hit(&self, at: DVec2, slop: f64) -> Option<(Item, Grab)> {
        let note = |above| self.note_at(at, slop, above).map(|i| (Item::Note(i), Grab::Move));
        note(true).or_else(|| self.pick(at, slop)).or_else(|| note(false))
    }

    /// Pointer events from the preview. Returns true when the drawing changed.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64, w: f64, h: f64) -> bool {
        // Nothing to click before the first page of a large diagram is there.
        if w < 1.0 || h < 1.0 || self.last.svg.is_empty() {
            return false;
        }
        let at = self.to_page(x, y, w, h);
        let slop = CLICK_SLOP * self.to_page(x + 1.0, y, w, h).distance(at);
        match kind {
            // The right or middle button: moves a zoomed page, whatever is under the pointer.
            "pan" => {
                if self.dragging() {
                    return false;
                }
                self.pan = Some(Pan { start: at, centre: self.centre, view: self.last.view_box, moved: false });
                false
            }
            "down" => {
                if let Some(mut note) = tool_note(&self.tool) {
                    self.tool.clear();
                    let joint = if note.is_beam() || note.is_symbol() { self.joint(usize::MAX, at, 3.0 * slop) } else { None };
                    let from = joint.map_or(at, |j| j.0);
                    // A beam that goes on from another one has its size and colour.
                    if let Some(before) = joint.and_then(|j| j.1).map(|i| &self.draft.notes[i]).filter(|_| note.is_beam()) {
                        (note.d1, note.d2, note.wavelength) = (before.d2, before.d2, before.wavelength);
                    }
                    let to = if note.is_symbol() { from } else { at };
                    self.draft.notes.push(DiagramNote { x: from.x, y: from.y, x2: to.x, y2: to.y, ..note });
                    self.sel = vec![Item::Note(self.draft.notes.len() - 1)];
                    self.grab(self.sel[0], Grab::End { x2: true, y2: true, new: true }, at, true);
                    return true;
                }
                // An end or corner of the selected note comes first, then what is on top.
                let handle = self.selected_note().and_then(|i| {
                    let handles = note_handles(self.draft.notes.get(i)?);
                    let (p, x2, y2) = handles.into_iter().min_by(|a, b| a.0.distance(at).total_cmp(&b.0.distance(at)))?;
                    (p.distance(at) <= 2.0 * slop).then_some((i, x2, y2))
                });
                if let Some((index, x2, y2)) = handle {
                    self.grab(Item::Note(index), Grab::End { x2, y2, new: false }, at, false);
                    return true;
                }
                let more = self.ctrl || self.shift;
                let Some((item, grab)) = self.hit(at, slop) else {
                    if self.frames {
                        self.frame = Some((at, false));
                        return false;
                    }
                    // A drag on empty paper moves a zoomed drawing, keeping the selection; a click
                    // there unselects once the button is up.
                    self.pan = (self.zoom > 1.0).then_some(Pan { start: at, centre: self.centre, view: self.last.view_box, moved: false });
                    if self.pan.is_none() {
                        self.sel.clear();
                    }
                    return true;
                };
                if more {
                    // In or out of the selection, with its group.
                    if self.is_selected(item) {
                        let whole = self.whole(item);
                        self.sel.retain(|i| !whole.contains(i));
                    } else {
                        self.add(&[item]);
                    }
                    return true;
                }
                let fresh = !self.is_selected(item);
                if fresh {
                    self.sel = self.whole(item);
                }
                // The label of one part can be moved; of several it moves with them.
                let grab = if self.sel.len() > 1 { Grab::Move } else { grab };
                self.grab(item, grab, at, fresh);
                true
            }
            "move" => {
                if let Some((start, moved)) = &mut self.frame {
                    *moved |= at.distance(*start) > slop;
                    return false;
                }
                if let Some(pan) = &mut self.pan {
                    let here = Self::to_page_in(pan.view, x, y, w, h);
                    let pixel = Self::to_page_in(pan.view, x + 1.0, y, w, h).distance(here);
                    pan.moved |= here.distance(pan.start) > CLICK_SLOP * pixel;
                    if !pan.moved {
                        return false;
                    }
                    self.centre = pan.centre - (here - pan.start);
                    return true;
                }
                let Some(d) = &mut self.drag else { return false };
                d.moved |= at.distance(d.start) > slop;
                if let Grab::End { x2, y2, .. } = d.grab {
                    self.drag_end(at, x2, y2, 3.0 * slop);
                    return true;
                }
                // A click that shakes moves nothing.
                if !d.moved {
                    return false;
                }
                let delta = at - d.start;
                for o in &d.parts {
                    let p = self.draft.part_mut(o.id);
                    match d.grab {
                        Grab::Label => (p.label_dx, p.label_dy) = (o.label_dx + delta.x, o.label_dy + delta.y),
                        _ => (p.dx, p.dy) = (o.dx + delta.x, o.dy + delta.y),
                    }
                }
                for (i, o) in &d.notes {
                    shift_note(&mut self.draft.notes[*i], o, delta);
                }
                true
            }
            "up" => {
                self.frozen = None;
                if self.pan.as_ref().is_some_and(|p| !p.moved) {
                    self.sel.clear();
                }
                if let Some((start, moved)) = self.frame.take() {
                    if !(self.ctrl || self.shift) {
                        self.sel.clear();
                    }
                    if moved {
                        let (lo, hi) = (start.min(at), start.max(at));
                        let inside = self.drawn_items(|path| path.iter().all(|p| p.cmpge(lo).all() && p.cmple(hi).all()));
                        self.add(&inside);
                    }
                    return true;
                }
                let drag = self.drag.take();
                match &drag {
                    Some(Drag { item: Item::Note(index), grab: Grab::End { new: true, .. }, start, .. }) => {
                        let wide = self.last.view_box[2] * 0.08;
                        let n = &mut self.draft.notes[*index];
                        self.new_text = n.is_text();
                        let clicked = at.distance(*start) <= 2.0 * slop;
                        if clicked && n.is_beam() {
                            // It starts where the click was, or on the beam it goes on from.
                            (n.x2, n.y2) = (n.x + 2.0 * wide, n.y);
                        } else if clicked && !n.is_text() && !n.is_symbol() {
                            // Just a click: a shape of a usual size around it.
                            let tall = if n.is_box() { wide * if self.ctrl { 1.0 } else { 0.6 } } else { 0.0 };
                            (n.x, n.y, n.x2, n.y2) = (start.x - wide, start.y - tall, start.x + wide, start.y + tall);
                        }
                    }
                    // A click on one of several takes its group, and a click in a group that one.
                    Some(Drag { item, grab: Grab::Move, fresh: false, moved: false, .. }) if self.sel.len() > 1 => {
                        self.sel = if self.is_whole(*item) { vec![*item] } else { self.whole(*item) };
                    }
                    _ => {}
                }
                self.pan.take().is_some() | drag.is_some()
            }
            _ => false,
        }
    }

    /// Starts a drag of what is selected.
    fn grab(&mut self, item: Item, grab: Grab, start: DVec2, fresh: bool) {
        self.frozen = Some(self.last.view_box);
        let parts = self.selected_parts().into_iter().map(|id| self.draft.part(id).cloned().unwrap_or_else(|| PartExport::new(id))).collect();
        let notes = self.selected_notes().into_iter().map(|i| (i, self.draft.notes[i].clone())).collect();
        self.drag = Some(Drag { item, grab, start, parts, notes, fresh, moved: false });
    }

    /// Moves the end or corner that is being dragged. Ctrl makes a box as high as it is wide and
    /// turns a line to 45° steps; Shift moves the other side as much the other way, so the
    /// centre stays.
    fn drag_end(&mut self, at: DVec2, x2: bool, y2: bool, reach: f64) {
        let Some(d) = &self.drag else { return };
        let Some((i, o)) = d.notes.first().cloned() else { return };
        let delta = at - d.start;
        if o.is_text() || o.is_symbol() {
            return shift_note(&mut self.draft.notes[i], &o, delta);
        }
        let end = |far: bool| DVec2::new(if x2 == far { o.x2 } else { o.x }, if y2 == far { o.y2 } else { o.y });
        let (from, other) = (end(true), end(false));
        let fixed = if self.shift { (from + other) / 2.0 } else { other };
        let mut to = from + delta;
        // Not onto its own fixed end: that would leave no beam.
        let joint = if o.is_beam() { self.joint(i, to, reach).map(|j| j.0).filter(|p| p.distance(fixed) > 1e-6) } else { None };
        if let Some(joint) = joint {
            to = joint;
        } else if o.is_box() {
            if self.ctrl {
                to = square(fixed, to);
            }
        } else {
            to = if self.ctrl { snap_always(fixed, to) } else { snap(fixed, to) };
        }
        let other = if self.shift { 2.0 * fixed - to } else { other };
        let n = &mut self.draft.notes[i];
        (n.x, n.x2) = if x2 { (other.x, to.x) } else { (to.x, other.x) };
        (n.y, n.y2) = if y2 { (other.y, to.y) } else { (to.y, other.y) };
    }

    /// Ends a press of the right button. True when it was a click, not a drag of the page: what is
    /// there is selected now, for the menu.
    pub fn menu_at(&mut self, x: f64, y: f64, w: f64, h: f64) -> bool {
        if self.pan.take().is_none_or(|p| p.moved) {
            return false;
        }
        let at = self.to_page(x, y, w, h);
        self.tool.clear();
        match self.hit(at, CLICK_SLOP * self.to_page(x + 1.0, y, w, h).distance(at)) {
            Some((item, _)) if self.is_selected(item) => {}
            Some((item, _)) => self.sel = self.whole(item),
            None => self.sel.clear(),
        }
        true
    }

    /// Turns the selected items by a quarter (`turn` = 90 or -90), or mirrors them left to right
    /// (`None`), as one picture about its middle.
    fn arrange(&mut self, turn: Option<f64>) {
        let symbols = self.draft.symbols;
        let parts: Vec<(NodeId, DVec2, f64)> = self
            .selected_parts()
            .into_iter()
            .filter_map(|id| {
                let (pivot, axis) = self.scene.part_pivot(id, symbols)?;
                Some((id, pivot + self.draft.part(id).map_or(DVec2::ZERO, |p| DVec2::new(p.dx, p.dy)), axis.to_degrees()))
            })
            .collect();
        let notes = self.selected_notes();
        let ends = notes.iter().flat_map(|&i| {
            let n = &self.draft.notes[i];
            let a = DVec2::new(n.x, n.y);
            [a, if n.is_text() || n.is_symbol() { a } else { DVec2::new(n.x2, n.y2) }]
        });
        let points: Vec<DVec2> = parts.iter().map(|p| p.1).chain(ends).collect();
        let Some(lo) = points.iter().copied().reduce(DVec2::min) else { return };
        let middle = (lo + points.iter().copied().fold(lo, DVec2::max)) / 2.0;
        let goes = |p: DVec2| {
            let d = p - middle;
            middle + match turn {
                Some(t) if t > 0.0 => d.perp(),
                Some(_) => -d.perp(),
                None => DVec2::new(-d.x, d.y),
            }
        };
        // Mirrored left to right, a drawing turned by `a` and mirrored across its axis or not is
        // turned by 180° - `a` and the other of the two.
        let turned = |a: f64| turn.map_or(180.0 - a, |t| a + t).rem_euclid(360.0);
        for (id, at, axis) in parts {
            let by = goes(at) - at;
            let p = self.draft.part_mut(id);
            (p.dx, p.dy) = (p.dx + by.x, p.dy + by.y);
            p.rotation = if turn.is_some() { turned(p.rotation) } else { (turned(axis + p.rotation) - axis).rem_euclid(360.0) };
            p.flip ^= turn.is_none();
        }
        for i in notes {
            let n = &mut self.draft.notes[i];
            let (a, b) = (goes(DVec2::new(n.x, n.y)), goes(DVec2::new(n.x2, n.y2)));
            (n.x, n.y, n.x2, n.y2) = (a.x, a.y, b.x, b.y);
            if n.is_symbol() {
                n.rotation = turned(n.rotation);
                n.flip ^= turn.is_none();
            }
        }
    }

    /// A button of the panel. Returns true when the drawing changed.
    pub fn action(&mut self, action: &str) -> bool {
        let (name, arg) = action.split_once(':').unwrap_or((action, ""));
        let number = |s: &str| s.parse::<f64>().ok();
        match name {
            "mode" => self.draft.symbols = arg == "symbols",
            "holes" => self.draft.holes = !self.draft.holes,
            "labels" => self.draft.labels = !self.draft.labels,
            "theme" => {
                self.draft.theme = match self.draft.theme {
                    SvgTheme::Light => SvgTheme::Dark,
                    SvgTheme::Dark => SvgTheme::BlackWhite,
                    SvgTheme::BlackWhite => SvgTheme::Light,
                }
            }
            "crop" => {
                self.draft.crop = !self.draft.crop;
                self.zoom = 1.0;
            }
            "arrows" => self.draft.arrows = !self.draft.arrows,
            "beam-style" => {
                let width = if arg.is_empty() { self.draft.beam_style == BeamStyle::Line } else { arg == "width" };
                self.draft.beam_style = if width { BeamStyle::Width } else { BeamStyle::Line };
            }
            // The slider sends the second one while it moves: not an undo step each.
            "beam-ratio" | "beam-ratio-drag" => {
                let Some(ratio) = number(arg.trim().trim_start_matches(['x', '×'])).filter(|r| r.is_finite()) else { return false };
                self.draft.beam_ratio = ratio.clamp(1.0, 200.0);
            }
            "beam-auto" => {
                let Some(ratio) = self.last.auto_ratio else { return false };
                (self.draft.beam_style, self.draft.beam_ratio) = (BeamStyle::Width, ratio);
            }
            "zoom" => match arg {
                "in" => self.zoom_by(2.0),
                "out" => self.zoom_by(0.5),
                _ => self.zoom = 1.0,
            },
            "margin" => self.draft.margin_pct = (self.draft.margin_pct + number(arg).unwrap_or(0.0)).clamp(0.0, 20.0),
            "select" => {
                let rows: Vec<NodeId> = self.scene.optical_parts().map(|(id, ..)| id).collect();
                self.sel = arg.parse::<usize>().ok().and_then(|i| rows.get(i)).map(|id| Item::Part(*id)).into_iter().collect();
            }
            // Back to the 3D layout; the groups stay.
            "reset-all" => {
                self.draft.parts.retain(|p| p.group != 0);
                self.draft.parts.iter_mut().for_each(|p| *p = PartExport { group: p.group, ..PartExport::new(p.id) });
            }
            "bw" => {
                self.draft.theme = if self.draft.theme == SvgTheme::BlackWhite { SvgTheme::Light } else { SvgTheme::BlackWhite };
            }
            "select-id" => {
                let id = arg.parse().ok().map(NodeId);
                self.tool.clear();
                self.select(id);
                if id.is_none() {
                    self.sel.clear();
                }
            }
            "select-note" => self.sel = arg.parse().ok().filter(|i| *i < self.draft.notes.len()).map(Item::Note).into_iter().collect(),
            // Ctrl+click in the list: in or out of the selection, without the rest of its group.
            "toggle-id" | "toggle-note" => {
                let item = match arg.parse::<u64>() {
                    Ok(id) if name == "toggle-id" && self.scene.has_part(NodeId(id)) => Item::Part(NodeId(id)),
                    Ok(i) if name == "toggle-note" && (i as usize) < self.draft.notes.len() => Item::Note(i as usize),
                    _ => return false,
                };
                if self.is_selected(item) {
                    self.sel.retain(|i| *i != item);
                } else {
                    self.sel.push(item);
                }
            }
            "select-all" => {
                self.tool.clear();
                self.sel = self.drawn_items(|_| true);
            }
            "group" => {
                if self.sel.len() < 2 || self.is_group() {
                    return false;
                }
                let group = self.free_group();
                for item in self.sel.clone() {
                    self.set_group(item, group);
                }
            }
            "ungroup" => {
                if !self.in_group() {
                    return false;
                }
                for item in self.sel.clone().into_iter().flat_map(|i| self.whole(i)).collect::<Vec<_>>() {
                    self.set_group(item, 0);
                }
            }
            // The same tool again puts it away.
            "tool" => {
                self.tool = if self.tool == arg || tool_note(arg).is_none() { String::new() } else { arg.into() };
                self.sel.clear();
            }
            "note-style" => {
                let Some(n) = self.selected_note().and_then(|i| self.draft.notes.get_mut(i)) else { return false };
                let (what, value) = arg.split_once(':').unwrap_or((arg, ""));
                match what {
                    "color" if value.is_empty() || is_hex_color(value) => n.color = value.to_lowercase(),
                    "fill" => {
                        n.fill = match value {
                            "light" => NoteFill::Light,
                            "solid" => NoteFill::Solid,
                            _ => NoteFill::None,
                        }
                    }
                    "width" => n.width = number(value).unwrap_or(1.0).clamp(0.25, 10.0),
                    "size" => n.size = number(value).unwrap_or(1.0).clamp(if n.is_symbol() { 0.1 } else { 0.25 }, 10.0),
                    "dash" => n.dash = !n.dash,
                    "behind" => n.behind = !n.behind,
                    "nm" | "d1" | "d2" | "focus" | "focus-d" => {
                        let Some(v) = number(value.trim()).filter(|v| v.is_finite()) else { return false };
                        match what {
                            "nm" => n.wavelength = v.clamp(100.0, 20_000.0),
                            "d1" => n.d1 = v.clamp(0.0, 1000.0),
                            "d2" => n.d2 = v.clamp(0.0, 1000.0),
                            // Shown as a percentage of the way.
                            "focus" => n.focus = Some(v.clamp(0.0, 100.0) / 100.0),
                            _ => n.focus_d = v.clamp(0.0, 1000.0),
                        }
                    }
                    "profile" => {
                        let wide = n.d1.max(n.d2).max(1.0);
                        n.focus = None;
                        match value {
                            "converging" => (n.d1, n.d2) = (wide, wide / 5.0),
                            "diverging" => (n.d1, n.d2) = (wide / 5.0, wide),
                            "focus" => (n.d1, n.d2, n.focus, n.focus_d) = (wide, wide, Some(0.5), wide / 8.0),
                            _ => (n.d1, n.d2) = (wide, wide),
                        }
                    }
                    _ => return false,
                }
            }
            "note-copy" => {
                let notes = self.selected_notes();
                if notes.is_empty() {
                    return false;
                }
                let by = DVec2::splat(self.last.view_box[2] * 0.02);
                let first = self.draft.notes.len();
                // Copies of a group are a group of their own.
                let mut groups: Vec<(u32, u32)> = Vec::new();
                for i in notes {
                    let o = self.draft.notes[i].clone();
                    let mut n = o.clone();
                    shift_note(&mut n, &o, by);
                    if o.group != 0 {
                        let known = groups.iter().find(|g| g.0 == o.group).map(|g| g.1);
                        n.group = known.unwrap_or_else(|| self.free_group());
                        groups.push((o.group, n.group));
                    }
                    self.draft.notes.push(n);
                }
                self.sel = (first..self.draft.notes.len()).map(Item::Note).collect();
            }
            "move" => {
                let Some((dx, dy)) = arg.split_once(',').and_then(|(x, y)| Some((number(x)?, number(y)?))) else { return false };
                if self.sel.is_empty() {
                    return false;
                }
                for id in self.selected_parts() {
                    let p = self.draft.part_mut(id);
                    (p.dx, p.dy) = (p.dx + dx, p.dy + dy);
                }
                for i in self.selected_notes() {
                    let o = self.draft.notes[i].clone();
                    shift_note(&mut self.draft.notes[i], &o, DVec2::new(dx, dy));
                }
            }
            "note-text" => {
                let Some(n) = self.selected_note().and_then(|i| self.draft.notes.get_mut(i)) else { return false };
                n.text = arg.into();
            }
            // Notes are deleted, parts hidden: they are still in the 3D layout. The same again
            // shows a single part.
            "delete" if self.selected().is_some() => return self.action("hide"),
            "delete" | "note-delete" => {
                if self.sel.is_empty() {
                    return false;
                }
                for id in self.selected_parts() {
                    self.draft.part_mut(id).hidden = true;
                }
                let gone = self.selected_notes();
                let mut i = 0..;
                self.draft.notes.retain(|_| !gone.contains(&i.next().unwrap_or(0)));
                self.sel.clear();
            }
            "show-all" => self.draft.parts.iter_mut().for_each(|p| p.hidden = false),
            "order" => {
                for i in self.selected_notes() {
                    self.draft.notes[i].behind = arg == "behind";
                }
            }
            "hide" if self.sel.len() > 1 => {
                let parts = self.selected_parts();
                let hidden = parts.iter().any(|id| self.draft.part(*id).is_none_or(|p| !p.hidden));
                parts.into_iter().for_each(|id| self.draft.part_mut(id).hidden = hidden);
            }
            // Back to where the 3D layout puts them; label texts and sides stay.
            "back3d" => {
                let parts = self.selected_parts();
                for id in &parts {
                    let p = self.draft.part_mut(*id);
                    (p.dx, p.dy, p.rotation, p.scale, p.flip) = (0.0, 0.0, 0.0, 1.0, false);
                }
                return !parts.is_empty();
            }
            "rotate" | "flip" if self.sel.len() > 1 => {
                let turn = number(arg).filter(|t| t.abs() == 90.0);
                if name == "rotate" && turn.is_none() {
                    return false;
                }
                self.arrange(turn);
            }
            "show" => {
                let Ok(id) = arg.parse().map(NodeId) else { return false };
                self.draft.part_mut(id).hidden = false;
            }
            "fix-label" => {
                let Ok(id) = arg.parse().map(NodeId) else { return false };
                let p = self.draft.part_mut(id);
                (p.label_dx, p.label_dy, p.label_pos) = (0.0, 0.0, LabelPos::Below);
            }
            "rotate" | "rot" | "flip" if self.selected_note().is_some() => {
                let Some(n) = self.selected_note().and_then(|i| self.draft.notes.get_mut(i)).filter(|n| n.is_symbol()) else { return false };
                match name {
                    "flip" => n.flip = !n.flip,
                    _ => {
                        let Some(turn) = number(arg.trim().trim_end_matches('°')).filter(|v| v.is_finite()) else { return false };
                        n.rotation = (turn + if name == "rotate" { n.rotation } else { 0.0 }).rem_euclid(360.0);
                    }
                }
            }
            "page" => {
                let (what, value) = arg.split_once(':').unwrap_or((arg, ""));
                match what {
                    "add" => {
                        self.page_mut();
                        let name = format!("Page {}", self.draft.pages.len() + 1);
                        self.draft.pages.push(DiagramPage { name, ..Default::default() });
                        self.draft.page = self.draft.pages.len() - 1;
                    }
                    "select" => {
                        let Some(i) = value.parse::<usize>().ok().filter(|i| *i < self.draft.pages.len().max(1)) else { return false };
                        self.draft.page = i;
                    }
                    "area" => {
                        let view = self.last.view_box;
                        self.page_mut().area = Some(view);
                    }
                    "fit" => self.page_mut().area = None,
                    "rename" if !value.trim().is_empty() => self.page_mut().name = value.trim().into(),
                    "scale" => self.page_mut().scale = number(value).unwrap_or(0.0).max(0.0),
                    "delete" if self.draft.pages.len() > 1 => {
                        let i = self.draft.page.min(self.draft.pages.len() - 1);
                        self.draft.pages.remove(i);
                        self.draft.page = i.saturating_sub(1);
                    }
                    _ => return false,
                }
                self.zoom = 1.0;
            }
            _ => {
                let Some(id) = self.selected() else { return false };
                match name {
                    "rotate" => {
                        let p = self.draft.part_mut(id);
                        p.rotation = (p.rotation + number(arg).unwrap_or(0.0)).rem_euclid(360.0);
                    }
                    "hide" => {
                        let p = self.draft.part_mut(id);
                        p.hidden = !p.hidden;
                    }
                    "flip" => {
                        let p = self.draft.part_mut(id);
                        p.flip = !p.flip;
                    }
                    "label" => self.draft.part_mut(id).label = arg.trim().into(),
                    "labelpos" => {
                        self.draft.part_mut(id).label_pos = match arg {
                            "above" => LabelPos::Above,
                            "below" => LabelPos::Below,
                            "left" => LabelPos::Left,
                            "right" => LabelPos::Right,
                            "hidden" => LabelPos::Hidden,
                            _ => LabelPos::Auto,
                        }
                    }
                    "rot" => self.draft.part_mut(id).rotation = number(arg).unwrap_or(0.0).rem_euclid(360.0),
                    _ => return false,
                }
            }
        }
        true
    }

    /// A group number that is not in use.
    fn free_group(&self) -> u32 {
        self.draft.parts.iter().map(|p| p.group).chain(self.draft.notes.iter().map(|n| n.group)).max().unwrap_or(0) + 1
    }

    fn selection_text(&self) -> String {
        let Some(id) = self.selected() else { return "No part selected. Click one in the preview or the list.".into() };
        let name = self.scene.part_name(id).unwrap_or("?");
        if self.scene.is_none(id) {
            return format!("{name}: not shown (2D symbol: None)");
        }
        let Some(p) = self.draft.part(id).filter(|p| p.is_edited()) else { return format!("{name}: unchanged") };
        let mut notes = Vec::new();
        if p.dx != 0.0 || p.dy != 0.0 {
            notes.push(format!("moved {:.1}, {:.1} mm", p.dx, p.dy));
        }
        if p.rotation != 0.0 {
            notes.push(format!("turned {:.0}°", p.rotation));
        }
        if p.scale != 1.0 {
            notes.push(format!("scale {:.2}", p.scale));
        }
        if p.label_dx != 0.0 || p.label_dy != 0.0 {
            notes.push("label moved".into());
        }
        if p.hidden {
            notes.push("hidden".into());
        }
        format!("{name}: {}", notes.join(", "))
    }

    /// Redraws the preview and the panel's properties. `fast` while a drag is going on.
    pub fn refresh(&mut self, ui: &AppWindow, fast: bool) {
        if let Some(image) = self.render_image(fast) {
            ui.set_export_svg_preview(image);
        }
        ui.set_export_svg_symbols(self.draft.symbols);
        ui.set_export_svg_holes(self.draft.holes);
        ui.set_export_svg_labels(self.draft.labels);
        ui.set_export_svg_theme(
            match self.draft.theme {
                SvgTheme::Light => "Light",
                SvgTheme::Dark => "Dark",
                SvgTheme::BlackWhite => "B/W",
            }
            .into(),
        );
        ui.set_export_svg_crop(self.draft.crop);
        ui.set_export_svg_arrows(self.draft.arrows);
        ui.set_export_svg_zoom(format!("{:.0}%", self.zoom * 100.0).into());
        ui.set_export_svg_margin(format!("{:.0}%", self.draft.margin_pct).into());
        ui.set_export_svg_selection(self.selection_text().into());
        let rows: Vec<SvgPartRow> = self
            .scene
            .optical_parts()
            .map(|(id, name, symbol)| {
                let p = self.draft.part(id);
                SvgPartRow {
                    name: name.into(),
                    selected: self.is_selected(Item::Part(id)),
                    hidden: self.scene.is_none(id) || p.is_some_and(|p| p.hidden),
                    symbol,
                    edited: p.is_some_and(|p| p.is_edited()),
                }
            })
            .collect();
        ui.set_export_svg_parts(ModelRc::new(VecModel::from(rows)));
    }
}

/// Puts `n` at where `o` was, moved by `by`.
fn shift_note(n: &mut DiagramNote, o: &DiagramNote, by: DVec2) {
    (n.x, n.y, n.x2, n.y2) = (o.x + by.x, o.y + by.y, o.x2 + by.x, o.y2 + by.y);
}

/// Distance from `p` to the nearest edge of the polygon.
fn distance(poly: &[DVec2], p: DVec2) -> f64 {
    (0..poly.len())
        .map(|i| {
            let (a, d) = (poly[i], poly[(i + 1) % poly.len()] - poly[i]);
            p.distance(a + d * ((p - a).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0))
        })
        .fold(f64::MAX, f64::min)
}

/// Ray casting: is `p` inside the polygon?
fn inside(poly: &[DVec2], p: DVec2) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Builds the editor from the open project and shows it in the sheet.
pub fn open(ui: &AppWindow, app: &mut AppState) {
    let scene = SvgScene::new(&app.session.doc, &app.catalog, &app.beams);
    let mut editor = SvgEditor::new(scene, app.session.doc.svg_export.clone());
    editor.refresh(ui, false);
    app.svg_edit = Some(editor);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A large diagram is drawn on the side: pointer positions count on the newest page asked for,
    /// and pages of another diagram are not taken.
    #[test]
    fn a_large_diagram_waits_for_its_page() {
        let catalog = lab_catalog::Catalog::load_builtin().0;
        let doc = lab_viewport::big_room::big_room(&catalog, LARGE + 50);
        let mut e = SvgEditor::new(SvgScene::new(&doc, &catalog, &Default::default()), SvgExport::default());
        assert!(e.is_large() && !demo_editor().is_large());
        let (w, h) = (900.0, 600.0);
        assert!(!e.wheel(1.0, 1.0, 1.0, w, h) && !e.pointer("down", 1.0, 1.0, w, h), "no page yet");
        assert!(e.next_page(false).is_none(), "no canvas yet");
        e.set_canvas(w, h);
        e.set_aspect(w / h);
        let draw = |job: &Job| job.scene.render(&job.options);
        let first = e.next_page(false).unwrap();
        assert_eq!(first.size, (900, 600));
        e.drawn(first.id, draw(&first));
        assert_eq!(e.last.svg, { let mut now = SvgEditor::new(SvgScene::new(&doc, &catalog, &Default::default()), SvgExport::default()); now.set_aspect(w / h); now.render_image(false); now.last.svg });
        // Two notches before the first of the two pages is there: the point under the pointer stays.
        let at = e.to_page(100.0, 500.0, w, h);
        assert!(e.wheel(1.0, 100.0, 500.0, w, h));
        let second = e.next_page(false).unwrap();
        assert!(e.to_page(100.0, 500.0, w, h).distance(at) < 1e-6);
        assert!(e.wheel(1.0, 100.0, 500.0, w, h));
        let third = e.next_page(false).unwrap();
        e.drawn(second.id, draw(&second));
        assert!(e.to_page(100.0, 500.0, w, h).distance(at) < 1e-6);
        e.drawn(third.id, draw(&third));
        assert!(e.to_page(100.0, 500.0, w, h).distance(at) < 1e-6);
        assert!(e.asked_for(second.id) && e.asked_for(third.id));
        let other = SvgEditor { canvas: e.canvas, ..SvgEditor::new(SvgScene::new(&doc, &catalog, &Default::default()), SvgExport::default()) }.next_page(false).unwrap();
        assert!(!e.asked_for(other.id));
    }

    /// Parts are removed while the page of a large diagram is still drawn: the smaller diagram is
    /// drawn at once, and the late page does not replace it. Large again, it is drawn on the side.
    #[test]
    fn a_late_page_does_not_replace_a_diagram_that_is_no_longer_large() {
        let catalog = lab_catalog::Catalog::load_builtin().0;
        let doc = lab_viewport::big_room::big_room(&catalog, LARGE + 50);
        let scene = |doc: &lab_core::Document| SvgScene::new(doc, &catalog, &Default::default());
        let small = lab_core::sample::demo_document();
        let mut e = SvgEditor::new(scene(&doc), SvgExport::default());
        e.set_canvas(900.0, 600.0);
        let late = e.next_page(false).unwrap();
        e.reload(scene(&small), SvgExport::default());
        assert!(!e.is_large() && e.render_image(false).is_some());
        assert!(!e.asked_for(late.id), "an old page would replace the new drawing");
        e.reload(scene(&doc), SvgExport::default());
        let next = e.next_page(false).unwrap();
        assert!(e.asked_for(next.id) && !e.asked_for(late.id));
    }

    fn demo_editor() -> SvgEditor {
        let catalog = lab_catalog::Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        SvgEditor::new(SvgScene::new(&doc, &catalog, &trace), SvgExport::default())
    }

    #[test]
    fn out_of_date_beams_are_faint_on_screen_and_never_in_the_file() {
        let mut e = demo_editor();
        let file = e.final_svg();
        e.render_image(false);
        assert!(!e.last.svg.contains("opacity=\"0.35\""));
        let doc = lab_core::sample::demo_document();
        let catalog = lab_catalog::Catalog::load_builtin().0;
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let laser = trace.segments[0].source;
        e.reload(SvgScene::new(&doc, &catalog, &trace).stale(&[laser]), SvgExport::default());
        e.render_image(false);
        assert!(e.last.svg.contains("opacity=\"0.35\""));
        assert_eq!(e.final_svg(), file);
    }

    #[test]
    fn theme_crop_and_arrows_buttons_change_the_draft() {
        let mut e = demo_editor();
        assert_eq!((e.draft.theme, e.draft.crop, e.draft.arrows), (SvgTheme::Light, true, false));
        for want in [SvgTheme::Dark, SvgTheme::BlackWhite, SvgTheme::Light] {
            assert!(e.action("theme"));
            assert_eq!(e.draft.theme, want);
        }
        e.action("crop");
        e.action("arrows");
        assert_eq!((e.draft.crop, e.draft.arrows), (false, true));
        // The saved drawing follows the draft.
        e.draft.theme = SvgTheme::Dark;
        assert!(e.final_svg().contains("#1e1f22"));
    }

    #[test]
    fn zoom_narrows_the_page_and_fit_restores_it() {
        let mut e = demo_editor();
        let [fx, fy, fw, fh] = e.last.fit;
        assert!(e.zoom_page().is_none());
        e.action("zoom:in");
        let [x, y, w, h] = e.zoom_page().unwrap();
        assert!((w - fw / 2.0).abs() < 1e-9 && (h - fh / 2.0).abs() < 1e-9);
        // Zoomed about the middle of the drawing.
        assert!((x + w / 2.0 - (fx + fw / 2.0)).abs() < 1e-9 && (y + h / 2.0 - (fy + fh / 2.0)).abs() < 1e-9);
        for _ in 0..10 {
            e.action("zoom:in");
        }
        assert_eq!(e.zoom, MAX_ZOOM);
        e.action("zoom:out");
        assert_eq!(e.zoom, MAX_ZOOM / 2.0);
        e.action("zoom:fit");
        assert!(e.zoom_page().is_none());
        // Zooming out below the whole drawing is not possible.
        e.action("zoom:out");
        assert_eq!(e.zoom, 1.0);
    }

    #[test]
    fn the_drawing_fills_the_canvas_and_the_wheel_zooms_at_the_pointer() {
        let mut e = demo_editor();
        let file = e.final_svg();
        let (w, h) = (1300.0, 540.0);
        assert!(e.set_aspect(w / h) && !e.set_aspect(w / h));
        e.render_image(false);
        let shape = |v: [f64; 4]| v[2] / v[3];
        assert!((shape(e.last.view_box) - w / h).abs() < 1e-9, "no empty bars at 100%");
        // The corners of the canvas are the corners of the page.
        let [vx, vy, vw, vh] = e.last.view_box;
        assert!(e.to_page(0.0, 0.0, w, h).distance(DVec2::new(vx, vy)) < 1e-6);
        assert!(e.to_page(w, h, w, h).distance(DVec2::new(vx + vw, vy + vh)) < 1e-6);
        // Three notches in at a point near the right edge: it stays under the pointer.
        let under = e.to_page(1200.0, 100.0, w, h);
        for _ in 0..3 {
            assert!(e.wheel(1.0, 1200.0, 100.0, w, h));
            e.render_image(false);
            assert!((shape(e.last.view_box) - w / h).abs() < 1e-9, "zoomed, it still fills the canvas");
            assert!(e.to_page(1200.0, 100.0, w, h).distance(under) < 1e-6);
        }
        for _ in 0..3 {
            e.wheel(-1.0, 300.0, 400.0, w, h);
            e.render_image(false);
        }
        assert_eq!(e.zoom, 1.0);
        assert!(!e.wheel(-1.0, 300.0, 400.0, w, h));
        assert_eq!(e.final_svg(), file, "the saved drawing does not depend on the canvas");
    }

    #[test]
    fn dragging_empty_paper_pans_a_zoomed_drawing() {
        let mut e = demo_editor();
        // Not zoomed: nothing to pan, an empty click only clears the selection.
        e.pointer("down", 1.0, 1.0, 400.0, 300.0);
        e.pointer("move", 40.0, 40.0, 400.0, 300.0);
        e.pointer("up", 40.0, 40.0, 400.0, 300.0);
        assert_eq!(e.centre, DVec2::ZERO);
        e.action("zoom:in");
        let before = e.centre;
        let rect = e.zoom_page().unwrap();
        e.last.view_box = rect;
        e.last.hits.clear();
        e.pointer("down", 200.0, 150.0, 400.0, 300.0);
        e.pointer("move", 100.0, 150.0, 400.0, 300.0);
        e.pointer("up", 100.0, 150.0, 400.0, 300.0);
        // The paper followed the pointer to the left, so the view moved right.
        assert!(e.centre.x > before.x && (e.centre.y - before.y).abs() < 1e-9);
    }

    /// A click on empty paper unselects, zoomed or not; a drag there only pans.
    #[test]
    fn an_empty_click_unselects_a_zoomed_drawing_and_a_pan_does_not() {
        let mut e = demo_editor();
        let id = e.scene.optical_parts().next().unwrap().0;
        for zoom in [1.0, 4.0] {
            e.zoom = zoom;
            e.last.hits.clear();
            e.select(Some(id));
            let centre = e.centre;
            e.pointer("down", 200.0, 150.0, 400.0, 300.0);
            e.pointer("move", 201.0, 150.0, 400.0, 300.0);
            assert!(e.pointer("up", 201.0, 150.0, 400.0, 300.0) || zoom == 1.0);
            assert_eq!((e.selected(), e.centre), (None, centre), "zoom {zoom}: a click that shakes by a pixel");
        }
        e.select(Some(id));
        e.pointer("down", 200.0, 150.0, 400.0, 300.0);
        e.pointer("move", 100.0, 150.0, 400.0, 300.0);
        e.pointer("move", 200.0, 150.0, 400.0, 300.0);
        e.pointer("up", 200.0, 150.0, 400.0, 300.0);
        assert_eq!(e.selected(), Some(id), "a pan keeps the selection, also when it comes back");
    }

    /// Thin symbols are picked a few pixels beside them, but not from afar.
    #[test]
    fn a_click_just_beside_a_thin_symbol_picks_it() {
        let mut e = demo_editor();
        let id = e.scene.optical_parts().next().unwrap().0;
        e.last.view_box = [0.0, 0.0, 400.0, 300.0];
        e.last.notes.clear();
        let bar = vec![DVec2::new(100.0, 100.0), DVec2::new(101.0, 100.0), DVec2::new(101.0, 120.0), DVec2::new(100.0, 120.0)];
        e.last.hits = vec![PartHit { id, outline: bar, label: None }];
        for (x, hit) in [(100.5, true), (104.0, true), (110.0, false)] {
            e.pointer("down", x, 110.0, 400.0, 300.0);
            e.pointer("up", x, 110.0, 400.0, 300.0);
            assert_eq!(e.selected().is_some(), hit, "click at {x}");
        }
    }

    #[test]
    fn diagram_actions_edit_the_selected_part_and_back3d_keeps_the_label() {
        let mut e = demo_editor();
        let id = e.scene.optical_parts().next().unwrap().0;
        // Nothing selected: part actions do nothing.
        assert!(!e.action("flip"));
        assert!(e.action(&format!("select-id:{}", id.0)));
        assert_eq!(e.selected(), Some(id));
        for a in ["flip", "rot:90", "label:Main laser", "labelpos:below"] {
            assert!(e.action(a), "{a}");
        }
        e.draft.part_mut(id).dx = 5.0;
        let p = e.draft.part(id).unwrap().clone();
        assert!(p.flip && p.rotation == 90.0 && p.label == "Main laser" && p.label_pos == LabelPos::Below && p.dx == 5.0);
        assert!(e.action("back3d"));
        let p = e.draft.part(id).unwrap();
        assert!(!p.flip && p.rotation == 0.0 && p.dx == 0.0 && p.label == "Main laser" && p.label_pos == LabelPos::Below);
        // Esc clears the selection.
        e.action("select-id:");
        assert_eq!(e.selected(), None);
    }

    #[test]
    fn notes_are_added_selected_edited_and_deleted() {
        let mut e = demo_editor();
        e.render_image(false);
        for (i, tool) in ["text", "arrow", "dimension"].into_iter().enumerate() {
            assert!(e.action(&format!("tool:{tool}")));
            click(&mut e, 30.0, 40.0 + 60.0 * i as f64);
            assert_eq!(e.take_new_text(), tool == "text");
            assert_eq!(e.tool(), "");
        }
        assert_eq!(e.draft.notes.len(), 3);
        assert_eq!(e.draft.notes[1].kind, NoteKind::Arrow);
        assert_eq!(e.selected_note(), Some(2));
        e.action("select-note:0");
        e.action("note-text:Lock point");
        assert_eq!(e.draft.notes[0].text, "Lock point");
        e.action("note-delete");
        assert_eq!(e.draft.notes.len(), 2);
        assert_eq!(e.selected_note(), None);
        // The saved drawing has the notes.
        assert!(e.final_svg().contains("id=\"notes\""));
    }

    fn click(e: &mut SvgEditor, x: f64, y: f64) {
        drag(e, (x, y), (x, y));
    }

    fn drag(e: &mut SvgEditor, a: (f64, f64), b: (f64, f64)) {
        e.pointer("down", a.0, a.1, 400.0, 300.0);
        e.render_image(true);
        if a != b {
            e.pointer("move", b.0, b.1, 400.0, 300.0);
        }
        e.pointer("up", b.0, b.1, 400.0, 300.0);
        e.render_image(false);
    }

    /// Where a page position is on the 400 x 300 canvas.
    fn pixel(e: &SvgEditor, x: f64, y: f64) -> (f64, f64) {
        let (o, d) = (e.to_page(0.0, 0.0, 400.0, 300.0), e.to_page(1.0, 1.0, 400.0, 300.0));
        ((x - o.x) / (d.x - o.x), (y - o.y) / (d.y - o.y))
    }

    #[test]
    fn a_shape_is_drawn_resized_styled_and_copied() {
        let mut e = demo_editor();
        e.set_aspect(4.0 / 3.0);
        e.render_image(false);
        let (a, b) = (e.to_page(100.0, 100.0, 400.0, 300.0), e.to_page(200.0, 180.0, 400.0, 300.0));
        e.action("tool:rect");
        drag(&mut e, (100.0, 100.0), (200.0, 180.0));
        let n = e.draft.notes[0].clone();
        assert_eq!(n.shape, NoteShape::Rect);
        assert!(DVec2::new(n.x, n.y).distance(a) < 1e-6 && DVec2::new(n.x2, n.y2).distance(b) < 1e-6);
        // A corner moves only its own two edges.
        let corner = pixel(&e, n.x2, n.y);
        drag(&mut e, corner, (corner.0 + 20.0, corner.1 - 10.0));
        let m = e.draft.notes[0].clone();
        assert!(m.x == n.x && m.y2 == n.y2 && m.x2 > n.x2 && m.y < n.y);
        // Styles; a colour that is none is refused.
        for a in ["color:#1971C2", "fill:light", "width:2", "size:1.5", "dash", "behind"] {
            assert!(e.action(&format!("note-style:{a}")), "{a}");
        }
        assert!(!e.action("note-style:color:red"));
        let m = e.draft.notes[0].clone();
        assert!(m.color == "#1971c2" && m.fill == NoteFill::Light && m.width == 2.0 && m.size == 1.5 && m.dash && m.behind);
        // Copy, nudge.
        assert!(e.action("note-copy") && e.action("move:10,0"));
        assert_eq!((e.draft.notes.len(), e.selected_note()), (2, Some(1)));
        assert!(e.draft.notes[1].x > m.x + 10.0 && e.draft.notes[1].color == m.color);
        // The tool is put away by Esc and by choosing it again.
        for off in ["select-id:", "tool:line"] {
            e.action("tool:line");
            assert_eq!(e.tool(), "line");
            e.action(off);
            assert_eq!(e.tool(), "");
        }
    }

    /// An editor of a project without any 3D part or table, as "New 2D Diagram" makes it.
    fn blank_editor() -> SvgEditor {
        let doc = lab_core::Document::new("Sketch");
        let mut e = SvgEditor::new(SvgScene::new(&doc, &lab_catalog::Catalog::default(), &Default::default()), SvgExport::default());
        e.set_aspect(4.0 / 3.0);
        e.render_image(false);
        e
    }

    #[test]
    fn a_free_symbol_is_placed_turned_flipped_and_clicked_exactly() {
        let mut e = blank_editor();
        assert!(e.action("tool:symbol:laser"));
        assert_eq!(e.tool(), "symbol:laser");
        let at = e.to_page(150.0, 150.0, 400.0, 300.0);
        drag(&mut e, (150.0, 150.0), (150.0, 150.0));
        let n = e.draft.notes[0].clone();
        assert!(n.is_symbol() && n.symbol == "laser" && DVec2::new(n.x, n.y).distance(at) < 1e-6);
        assert!(e.last.svg.contains("href=\"#sym-laser\"") && e.last.svg.contains("href=\"#back-laser\""));
        for a in ["rotate:90", "flip", "note-style:size:2", "note-text:Pump", "note-style:behind", "note-style:behind"] {
            assert!(e.action(a), "{a}");
        }
        let n = e.draft.notes[0].clone();
        assert!(n.rotation == 90.0 && n.flip && n.size == 2.0 && n.text == "Pump");
        e.render_image(false);
        assert!(e.last.svg.contains("rotate(90.00) scale(2.0000 -2.0000)") && e.last.svg.contains(">Pump<"));
        // The laser lies behind its port, 140 mm up the page now: a click there takes it, beside it not.
        for (x, y, hit) in [(n.x, n.y - 100.0, true), (n.x + 60.0, n.y - 100.0, false), (n.x, n.y + 60.0, false)] {
            e.action("select-id:");
            let p = pixel(&e, x, y);
            click(&mut e, p.0, p.1);
            assert_eq!(e.selected_note(), hit.then_some(0), "{x} {y}");
        }
        e.action("select-note:0");
        assert!(e.action("note-copy") && e.action("rot:45") && e.action("note-delete"));
        assert_eq!(e.draft.notes.len(), 1);
        // Esc puts the symbol away, and one that does not exist is no tool.
        e.action("tool:symbol:laser");
        e.action("select-id:");
        assert_eq!(e.tool(), "");
        e.action("tool:symbol:nothing");
        assert_eq!(e.tool(), "");
    }

    #[test]
    fn a_beam_goes_on_from_another_one_and_snaps() {
        let mut e = blank_editor();
        e.action("tool:beam");
        drag(&mut e, (60.0, 150.0), (200.0, 153.0));
        let first = e.draft.notes[0].clone();
        assert!(first.is_beam() && (first.y - first.y2).abs() < 1e-9, "level");
        for a in ["nm:532", "d1:12", "d2:4"] {
            assert!(e.action(&format!("note-style:{a}")), "{a}");
        }
        // Started a few pixels beside the end of the first.
        let end = pixel(&e, first.x2, first.y2);
        e.action("tool:beam");
        drag(&mut e, (end.0 + 5.0, end.1 - 4.0), (end.0, end.1 + 80.0));
        let second = e.draft.notes[1].clone();
        assert_eq!((second.x, second.y), (first.x2, first.y2));
        assert!(second.d1 == 4.0 && second.d2 == 4.0 && second.wavelength == 532.0);
        assert!((second.x2 - second.x).abs() < 1e-9 && second.y2 > second.y, "straight down");
        // An end goes to the origin of a symbol.
        e.action("tool:symbol:mirror");
        drag(&mut e, (320.0, 60.0), (320.0, 60.0));
        let mirror = e.draft.notes[2].clone();
        e.action("select-note:1");
        e.render_image(false);
        let end = pixel(&e, second.x2, second.y2);
        drag(&mut e, end, (324.0, 57.0));
        assert_eq!((e.draft.notes[1].x2, e.draft.notes[1].y2), (mirror.x, mirror.y));
        // Clicking the symbol there takes the symbol, on the way the beam.
        e.action("select-id:");
        click(&mut e, 320.0, 60.0);
        assert_eq!(e.selected_note(), Some(2));
        let mid = pixel(&e, (first.x + first.x2) / 2.0, first.y);
        click(&mut e, mid.0, mid.1);
        assert_eq!(e.selected_note(), Some(0));
        for (profile, want) in [("converging", (12.0, 2.4, None)), ("diverging", (2.4, 12.0, None)), ("focus", (12.0, 12.0, Some(0.5))), ("parallel", (12.0, 12.0, None))] {
            e.action(&format!("note-style:profile:{profile}"));
            let n = &e.draft.notes[0];
            assert_eq!((n.d1, n.d2, n.focus), want, "{profile}");
        }
        // A click gives a beam of a usual length.
        e.action("tool:beam");
        click(&mut e, 100.0, 250.0);
        let n = e.draft.notes.last().unwrap();
        assert!(n.x2 > n.x + 20.0 && n.y == n.y2);
    }

    #[test]
    fn the_beam_width_is_switched_set_and_picked() {
        let mut e = demo_editor();
        assert!(e.draft.beam_style == BeamStyle::Width, "beams have their width without a choice");
        assert!(e.action("beam-style") && e.draft.beam_style == BeamStyle::Line);
        assert!(e.action("beam-style") && e.draft.beam_style == BeamStyle::Width);
        assert!(e.action("beam-ratio:500") && e.draft.beam_ratio == 200.0);
        assert!(e.action("beam-ratio: x25 ") && e.draft.beam_ratio == 25.0);
        assert!(!e.action("beam-ratio:wide") && e.draft.beam_ratio == 25.0);
        e.action("beam-style:line");
        assert!(e.action("beam-auto") && e.draft.beam_style == BeamStyle::Width);
        assert!((1.0..=200.0).contains(&e.draft.beam_ratio) && e.draft.beam_ratio != 25.0);
        assert!(e.final_svg().contains("Beam width ×"));
        assert!(!blank_editor().action("beam-auto"), "no beams");
    }

    #[test]
    fn the_page_without_parts_stays_in_place_while_drawing() {
        let mut e = blank_editor();
        let page = e.last.view_box;
        for (i, tool) in ["symbol:laser", "symbol:mirror", "text"].iter().enumerate() {
            e.action(&format!("tool:{tool}"));
            click(&mut e, 120.0 + 60.0 * i as f64, 150.0);
            assert_eq!(e.last.view_box, page, "{tool}");
        }
        // The exported page is only as large as the drawing.
        let svg = e.final_svg();
        assert!(!svg.contains("handle") && svg.contains("href=\"#sym-mirror\""));
        e.set_aspect(0.0);
        e.action("select-id:");
        e.render_image(false);
        assert!(e.last.view_box[2] < page[2]);
    }

    /// A page with three boxes, 40 x 40 px, at x = 60, 160 and 260 px, that selects by a frame.
    fn boxes() -> SvgEditor {
        let mut e = blank_editor();
        e.frames = true;
        for x in [60.0, 160.0, 260.0] {
            e.action("tool:rect");
            drag(&mut e, (x, 100.0), (x + 40.0, 140.0));
            e.action("note-style:fill:solid");
        }
        e.action("select-id:");
        e.render_image(false);
        e
    }

    #[test]
    fn a_frame_and_ctrl_select_several_that_move_together() {
        let mut e = boxes();
        // Only what is wholly inside, whichever way the frame is drawn.
        drag(&mut e, (220.0, 160.0), (50.0, 90.0));
        assert_eq!(e.selected_notes(), [0, 1]);
        assert!(e.selected_note().is_none() && !e.last.svg.contains("class=\"handle\""));
        drag(&mut e, (50.0, 90.0), (180.0, 160.0));
        assert_eq!(e.selected_notes(), [0]);
        // Ctrl adds by a frame and by a click, and takes out.
        e.set_keys(true, false);
        drag(&mut e, (250.0, 90.0), (320.0, 160.0));
        assert_eq!(e.selected_notes(), [0, 2]);
        click(&mut e, 180.0, 120.0);
        click(&mut e, 80.0, 120.0);
        assert_eq!(e.selected_notes(), [2, 1]);
        click(&mut e, 10.0, 10.0);
        assert_eq!(e.selected_notes(), [2, 1], "an empty click with Ctrl keeps them");
        e.set_keys(false, false);
        // A drag of one moves both, a shake none.
        let before = e.draft.notes.clone();
        drag(&mut e, (180.0, 120.0), (182.0, 121.0));
        assert_eq!(e.draft.notes, before);
        assert_eq!(e.selected_notes(), [1], "a click takes one of several");
        e.action("toggle-note:2");
        drag(&mut e, (180.0, 120.0), (180.0, 160.0));
        let by: Vec<f64> = e.draft.notes.iter().zip(&before).map(|(n, o)| n.y - o.y).collect();
        assert!(by[0] == 0.0 && by[1] > 1.0 && by[1] == by[2]);
        assert_eq!(e.selected_notes(), [1, 2]);
        // Arrow keys, delete, an empty click.
        assert!(e.action("move:5,0") && e.action("delete"));
        assert_eq!(e.draft.notes, before[..1]);
        assert!(e.action("select-all") && e.selected_note() == Some(0));
        click(&mut e, 10.0, 10.0);
        assert!(e.selected_notes().is_empty());
    }

    #[test]
    fn a_group_is_selected_as_one_copied_turned_and_ungrouped() {
        let mut e = boxes();
        assert!(!e.action("group"), "nothing selected");
        drag(&mut e, (50.0, 90.0), (220.0, 160.0));
        assert!(e.action("group") && e.is_group() && !e.action("group"));
        click(&mut e, 280.0, 120.0);
        assert_eq!(e.selected_notes(), [2]);
        // One click takes the group, the next one only that box; a drag moves the group.
        click(&mut e, 80.0, 120.0);
        assert_eq!(e.selected_notes(), [0, 1]);
        click(&mut e, 80.0, 120.0);
        assert_eq!(e.selected_notes(), [0]);
        assert!(!e.is_group() && e.in_group());
        click(&mut e, 280.0, 120.0);
        // A frame over one of the two takes both.
        drag(&mut e, (50.0, 90.0), (110.0, 160.0));
        assert!(e.is_group());
        // The copy is a group of its own.
        assert!(e.action("note-copy") && e.is_group());
        assert_eq!(e.selected_notes(), [3, 4]);
        let groups: Vec<u32> = e.draft.notes.iter().map(|n| n.group).collect();
        assert_eq!(groups, [1, 1, 0, 2, 2]);
        // Four quarter turns, and two flips, give the same drawing.
        let before = e.draft.notes.clone();
        assert!(e.action("rotate:90"));
        let (a, b) = (&e.draft.notes[3], &e.draft.notes[4]);
        assert!((a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() > 1.0, "side by side became one above the other");
        for a in ["rotate:90", "rotate:90", "rotate:90", "flip", "flip"] {
            assert!(e.action(a));
        }
        for (n, o) in e.draft.notes.iter().zip(&before) {
            assert!((n.x - o.x).abs() < 1e-6 && (n.y2 - o.y2).abs() < 1e-6);
        }
        assert!(e.action("ungroup") && !e.in_group() && !e.action("ungroup"));
        assert_eq!(e.selected_notes(), [3, 4]);
        assert_eq!(e.draft.notes[0].group, 1);
    }

    #[test]
    fn parts_and_notes_form_one_group() {
        let mut e = demo_editor();
        e.frames = true;
        e.set_aspect(4.0 / 3.0);
        e.render_image(false);
        e.action("select-all");
        let parts = e.selected_parts();
        assert!(parts.len() > 2 && parts.iter().all(|id| e.scene.optic_for(*id) == *id));
        e.action("tool:text");
        click(&mut e, 5.0, 5.0);
        let (a, b) = (parts[0], parts[1]);
        e.action(&format!("select-id:{}", a.0));
        e.action(&format!("toggle-id:{}", b.0));
        e.action("toggle-note:0");
        assert!(e.action("group") && e.is_group());
        assert!(e.settings().part(a).is_some_and(|p| p.group == 1 && !p.is_edited()), "kept in the project");
        // Turned a quarter, the parts and their symbols go around the common middle.
        let origins = |e: &SvgEditor| [a, b].map(|id| e.scene.part_pivot(id, e.draft.symbols).unwrap().0 + e.draft.part(id).map_or(DVec2::ZERO, |p| DVec2::new(p.dx, p.dy)));
        let before = origins(&e);
        e.action("rotate:90");
        let after = origins(&e);
        assert!((after[1] - after[0]).distance((before[1] - before[0]).perp()) < 1e-6);
        assert_eq!(e.draft.part(a).unwrap().rotation, 90.0);
        e.action("flip");
        assert!((origins(&e)[1] - origins(&e)[0]).distance((after[1] - after[0]) * DVec2::new(-1.0, 1.0)) < 1e-6);
        e.action("reset-all");
        assert!(e.is_group() && !e.draft.part(a).unwrap().is_edited(), "the 3D position, still a group");
        // Deleting hides the parts; "Show hidden parts" brings them back.
        e.action("delete");
        assert!(e.draft.notes.is_empty() && e.draft.part(a).unwrap().hidden && e.draft.part(b).unwrap().hidden);
        e.action("show-all");
        assert!(!e.draft.part(a).unwrap().hidden);
    }

    /// A flipped part looks like its mirror image: the outline on the page is mirrored left to right.
    #[test]
    fn flipping_several_mirrors_the_picture() {
        for symbols in [false, true] {
            let mut e = demo_editor();
            e.draft.symbols = symbols;
            e.render_image(false);
            e.action("select-all");
            let ids = e.selected_parts();
            e.action("rotate:90");
            e.action(&format!("select-id:{}", ids[0].0));
            e.action("rotate:30");
            e.action("select-all");
            e.render_image(false);
            let outline = |e: &SvgEditor, id: NodeId| e.last.hits.iter().find(|h| h.id == id).unwrap().outline.clone();
            let before: Vec<_> = ids.iter().map(|&id| outline(&e, id)).collect();
            e.action("flip");
            e.render_image(false);
            // All about one upright line: x + mirrored x is the same for every corner.
            let mut twice = None;
            for (&id, old) in ids.iter().zip(&before) {
                for (p, q) in old.iter().zip(outline(&e, id)) {
                    let sum = *twice.get_or_insert(p.x + q.x);
                    assert!((p.x + q.x - sum).abs() < 1e-6 && (p.y - q.y).abs() < 1e-6, "symbols {symbols}: {:?}", e.scene.part_name(id));
                }
            }
        }
    }

    #[test]
    fn ctrl_makes_shapes_even_and_shift_keeps_their_centre() {
        let mut e = blank_editor();
        let mut draw = |tool: &str, keys: (bool, bool), to: (f64, f64)| {
            e.action(&format!("tool:{tool}"));
            e.set_keys(keys.0, keys.1);
            drag(&mut e, (200.0, 150.0), to);
            e.set_keys(false, false);
            let start = e.to_page(200.0, 150.0, 400.0, 300.0);
            let n = e.draft.notes.pop().unwrap();
            e.action("select-id:");
            e.render_image(false);
            (start, DVec2::new(n.x, n.y), DVec2::new(n.x2, n.y2))
        };
        for tool in ["rect", "ellipse"] {
            let (s, a, b) = draw(tool, (true, false), (260.0, 130.0));
            let d = b - a;
            assert!(a.distance(s) < 1e-9 && (d.x + d.y).abs() < 1e-9 && d.x > 1.0, "a square, up to the right");
            let (s, a, b) = draw(tool, (false, true), (260.0, 180.0));
            assert!(((a + b) / 2.0).distance(s) < 1e-9 && ((b - a).x / (b - a).y - 2.0).abs() < 1e-6);
            let (s, a, b) = draw(tool, (true, true), (260.0, 180.0));
            assert!(((a + b) / 2.0).distance(s) < 1e-9 && ((b - a).x - (b - a).y).abs() < 1e-9);
        }
        for tool in ["line", "arrow", "beam"] {
            let (_, a, b) = draw(tool, (true, false), (260.0, 180.0));
            assert!(((b - a).x - (b - a).y).abs() < 1e-9, "{tool} at 45°");
            let (s, a, b) = draw(tool, (false, true), (260.0, 180.0));
            assert!(((a + b) / 2.0).distance(s) < 1e-9 && a.distance(b) > 1.0, "{tool} from its centre");
        }
        // The same when a corner of a finished box is dragged; without the keys the other corner stays.
        e.action("tool:rect");
        drag(&mut e, (150.0, 100.0), (250.0, 160.0));
        let o = e.draft.notes[0].clone();
        for (ctrl, shift) in [(false, false), (true, false), (false, true), (true, true)] {
            e.draft.notes[0] = o.clone();
            e.render_image(false);
            let corner = pixel(&e, o.x, o.y2);
            e.set_keys(ctrl, shift);
            drag(&mut e, corner, (corner.0 - 30.0, corner.1 + 10.0));
            e.set_keys(false, false);
            let n = e.draft.notes[0].clone();
            let size = DVec2::new(n.x2 - n.x, n.y2 - n.y);
            assert_eq!(ctrl, (size.x - size.y).abs() < 1e-6);
            let centre = |n: &DiagramNote| DVec2::new(n.x + n.x2, n.y + n.y2) / 2.0;
            assert_eq!(shift, centre(&n).distance(centre(&o)) < 1e-6);
            assert!(shift || (n.x2 == o.x2 && n.y == o.y));
        }
    }

    #[test]
    fn the_right_button_pans_or_opens_the_menu() {
        let mut e = boxes();
        // A click takes what is there, and keeps several when it is one of them.
        e.pointer("pan", 80.0, 120.0, 400.0, 300.0);
        assert!(e.menu_at(81.0, 120.0, 400.0, 300.0));
        assert_eq!(e.selected_notes(), [0]);
        e.action("select-all");
        e.pointer("pan", 80.0, 120.0, 400.0, 300.0);
        assert!(e.menu_at(80.0, 120.0, 400.0, 300.0) && e.selected_notes().len() == 3);
        // A drag moves the zoomed page, also over a box, and changes nothing else.
        e.action("zoom:in");
        e.render_image(false);
        let (centre, notes) = (e.centre, e.draft.notes.clone());
        e.pointer("pan", 200.0, 150.0, 400.0, 300.0);
        e.pointer("move", 150.0, 150.0, 400.0, 300.0);
        assert!(!e.menu_at(150.0, 150.0, 400.0, 300.0));
        assert!(e.centre.x > centre.x && e.draft.notes == notes && e.selected_notes().len() == 3);
        // The left button draws a frame on a zoomed page too.
        let centre = e.centre;
        drag(&mut e, (2.0, 2.0), (30.0, 30.0));
        assert!(e.centre == centre && e.selected_notes().is_empty());
    }

    #[test]
    fn a_nearly_level_line_becomes_level() {
        let mut e = demo_editor();
        e.set_aspect(4.0 / 3.0);
        e.render_image(false);
        e.action("tool:line");
        drag(&mut e, (100.0, 100.0), (200.0, 104.0));
        let n = &e.draft.notes[0];
        assert!((n.y - n.y2).abs() < 1e-9 && n.x2 > n.x);
        assert_eq!(snap(DVec2::ZERO, DVec2::new(10.0, 4.0)), DVec2::new(10.0, 4.0));
        assert!(snap(DVec2::ZERO, DVec2::new(-10.0, 0.2)).y.abs() < 1e-9);
    }

    #[test]
    fn parts_inside_a_shape_can_still_be_clicked() {
        let mut e = demo_editor();
        e.set_aspect(4.0 / 3.0);
        e.render_image(false);
        let (id, name, _) = e.scene.optical_parts().next().unwrap();
        let (name, at) = (name.to_string(), e.scene.part_origin(id).unwrap());
        e.draft.notes.push(DiagramNote { shape: NoteShape::Rect, x: at.x - 150.0, y: at.y - 150.0, x2: at.x + 150.0, y2: at.y + 150.0, ..Default::default() });
        let mut at_part = |fill, behind| {
            (e.draft.notes[0].fill, e.draft.notes[0].behind) = (fill, behind);
            e.render_image(false);
            let p = pixel(&e, at.x, at.y);
            click(&mut e, p.0, p.1);
            (e.selected().is_some(), e.selected_note())
        };
        for (fill, behind) in [(NoteFill::None, false), (NoteFill::Light, false), (NoteFill::Light, true), (NoteFill::Solid, true)] {
            assert_eq!(at_part(fill, behind), (true, None), "{name}: {fill:?}, behind {behind}");
        }
        assert_eq!(at_part(NoteFill::Solid, false), (false, Some(0)));
    }

    #[test]
    fn pages_are_added_renamed_selected_and_deleted() {
        let mut e = demo_editor();
        e.render_image(false);
        assert!(e.action("page:add"));
        assert_eq!((e.draft.pages.len(), e.draft.page), (2, 1));
        assert!(e.action("page:rename:Cavity detail"));
        assert!(e.action("page:area"));
        assert!(e.draft.pages[1].area.is_some());
        assert!(e.action("page:select:0"));
        assert_eq!(e.draft.page, 0);
        assert!(!e.action("page:select:5"));
        e.action("page:select:1");
        assert!(e.action("page:delete"));
        assert_eq!((e.draft.pages.len(), e.draft.page, e.draft.pages[0].name.as_str()), (1, 0, "Page 1"));
        // The last page stays.
        assert!(!e.action("page:delete"));
    }

    #[test]
    fn hidden_part_on_a_beam_is_a_check_with_a_fix() {
        let mut e = demo_editor();
        let id = e.scene.optical_parts().map(|(id, ..)| id).find(|id| e.scene.beam_touches(*id)).unwrap();
        e.action(&format!("select-id:{}", id.0));
        e.action("hide");
        e.render_image(false);
        let issue = e.checks().into_iter().find(|i| i.level == 2).expect("hidden part with beams");
        assert!(e.action(&issue.fix));
        assert!(!e.draft.part(id).unwrap().hidden);
    }

    /// The export panel no longer edits single parts (POLA batch 1): those actions are gone.
    #[test]
    fn export_panel_part_edit_actions_are_gone() {
        let mut e = demo_editor();
        let id = e.scene.optical_parts().next().unwrap().0;
        e.action(&format!("select-id:{}", id.0));
        for a in ["scale:1.1", "reset"] {
            assert!(!e.action(a), "{a}");
        }
        assert!(e.draft.part(id).is_none_or(|p| p.is_neutral()));
    }

    #[test]
    fn point_in_polygon() {
        let square = [DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), DVec2::new(4.0, 4.0), DVec2::new(0.0, 4.0)];
        assert!(inside(&square, DVec2::new(2.0, 2.0)));
        assert!(!inside(&square, DVec2::new(5.0, 2.0)));
        assert!(!inside(&[], DVec2::ZERO));
    }
}
