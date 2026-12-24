//! UI-thread application state (M1-SPEC §7.5).
//!
//! The document lives here, inside the [`Session`]; the viewport only ever gets snapshots.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use lab_app::Session;
use lab_catalog::Catalog;
use lab_core::{HoleSet, LengthUnit, Platform, PlatformId, SelectionTarget, compute_holes};
use lab_file::{IoWorker, ProjectLocation, RecoveryCandidate, Settings};
use lab_viewport::ViewportRequest;

/// An `ExportImage` request's file and its completion callback.
pub type PendingExport = (std::path::PathBuf, Box<dyn FnOnce(bool)>);

/// The app's only timers. All are single-shot, so an idle app has no wakeups.
#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
#[derive(Default)]
pub struct Timers {
    pub autosave: slint::Timer,
    pub toast: slint::Timer,
    pub status: slint::Timer,
}

/// A save submitted to the I/O worker and not yet answered.
#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
pub struct PendingSave {
    pub ticket: u64,
    /// History state id at submission: the state that is clean once the save succeeds.
    pub state: u64,
    pub location: ProjectLocation,
    pub then: AfterSave,
}

/// What a "Save changes?" sheet interrupted, resumed once the document is saved or discarded.
#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    New,
    NewDiagram,
    Open,
    OpenDemo,
    OpenRecent,
    Close,
}

/// What happens after a save succeeds.
#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterSave {
    Nothing,
    Continue(PendingAction),
    Quit,
}

/// Which sheet is open, and so what its buttons mean.
#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetKind {
    /// Information or an error with a single OK button (closing it has no other effect).
    Message,
    /// "Save changes to …?" [Save] [Don't Save] [Cancel] for `AppState::pending_action`.
    SaveChanges,
    /// "Couldn't save …" [OK] [Save As…].
    SaveFailed,
    /// "Recover unsaved changes?" for `AppState::recovery[0]`: [Restore] [Discard] [Later],
    /// or only [Later] for a newer format.
    Recovery,
    /// POLA-203: "Delete bundle?" [Delete] [Cancel] for `LibraryState::bundle_target`.
    DeleteBundle,
    /// "An AI agent wants to save …" [Allow] [Deny] (`agent::on_confirm`).
    AgentConfirm,
}

#[allow(dead_code)] // Parts are used only by the file flows (files.rs, T6b).
pub struct AppState {
    pub session: Session,
    pub settings: Settings,
    pub hole_cache: BTreeMap<PlatformId, (Platform, Rc<HoleSet>)>,
    pub requests: Option<async_channel::Sender<ViewportRequest>>,
    pub viewport_size: (u32, u32),
    pub io: Option<IoWorker>,
    pub autosave_available: bool,
    pub next_ticket: u64,
    pub pending_save: Option<PendingSave>,
    pub pending_action: Option<PendingAction>,
    pub sheet: Option<SheetKind>,
    pub recovery: Vec<RecoveryCandidate>,
    pub busy: bool,
    /// Document note while `busy` ("Saving…", "Opening…"); shown instead of the session's note.
    pub busy_note: String,
    /// The isolated platform (POLA-52), so the banner follows renames.
    pub isolated: Option<PlatformId>,
    pub toast_undo: bool,
    pub timers: Timers,
    pub catalog: Arc<Catalog>,
    pub library: crate::library::LibraryState,
    /// Beam height (mm) the laser-head riser lifts to.
    pub beam_height: f64,
    /// Scene-tree rows (`(kind, id)`) whose children are hidden.
    pub scene_collapsed: std::collections::HashSet<(i32, i32)>,
    /// The viewport sent `Ready`.
    pub viewport_ready: bool,
    /// POLA-66. `ExportImage` requests waiting for `ImageExported`, matched by path.
    pub pending_exports: Vec<PendingExport>,
    /// Draft of the open 2D SVG export panel.
    pub svg_edit: Option<crate::svg_panel::SvgEditor>,
    /// The 2D Diagram workspace's editor while that workspace is shown. A cell so the window
    /// refresh (which only reads the state) can redraw it.
    pub diagram: std::cell::RefCell<Option<crate::svg_panel::SvgEditor>>,
    /// The beams every view and panel shows: the last calculation, for the lasers that are on
    /// (kept by `crate::beams`; an edit never changes them).
    pub beams: lab_optics::Trace,
    /// Lasers whose beams are out of date or were never calculated.
    pub beams_stale: Vec<lab_core::NodeId>,
    pub beam_store: crate::beams::BeamStore,
    /// Part pairs the viewport found overlapping (Setup Preflight).
    pub collisions: Vec<(lab_core::NodeId, lab_core::NodeId)>,
    /// M7 A: copied set nodes (in-app clipboard).
    pub clipboard: Vec<lab_core::Node>,
    /// M9 D: hidden nodes (view state: not saved, not undoable).
    pub hidden: std::collections::BTreeSet<lab_core::NodeId>,
    /// M9 D: `view.isolate_selection` is active.
    pub isolated_nodes: bool,
    /// M9 D: `view.walls` hides the walls over the saved preference.
    pub walls_hidden: bool,
    /// POLA-155: `(name, type)` of the DX12 adapters, for the Settings GPU list.
    pub adapters: Vec<(String, lab_viewport::wgpu::DeviceType)>,
    /// Live control: identifies the open document; bumped whenever `session` is replaced.
    pub doc_token: u64,
    /// Live control while switched on.
    pub agent: Option<crate::agent::Agent>,
    /// A gizmo drag is between its first move and its end (agent writes are refused).
    pub dragging: bool,
    /// Current gizmo drag already showed a block-move refusal toast (reset on `done`).
    pub drag_refusal_shown: bool,
    /// Default agent snapshot names count up per process, across agent restarts.
    pub agent_snapshots: u32,
    /// True after the user asked for a beam calculation, cleared by the next result.
    pub beams_recalc_requested: bool,
    /// Mirror being aimed (`Tool::AimMirror` waiting for the target click).
    pub aim_mirror: Option<lab_core::NodeId>,
    /// Current rows displayed in the Parts List drawer (for click/stock/price indexing).
    pub parts_rows: Vec<lab_app::bom_rows::BomRow>,
    /// Per-user on-hand counts and unit prices from `%APPDATA%\LabSetup\stock.json`.
    pub stock: lab_app::stock::StockBook,
    /// Node IDs backing the `Compare with…` drawer (`None` for Removed parts).
    pub compare_nodes: Vec<Option<lab_core::NodeId>>,
    /// Distinct added/moved/changed nodes in the open document for `Highlight All`.
    pub compare_touched: Vec<lab_core::NodeId>,
    /// Left dock Scene tab: the filter text and whether mounts get their own rows.
    pub dock_filter: String,
    pub show_mounts: bool,
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// First doc token of this process: unique across restarts and instances, so an agent's stale
/// token never matches another run's project.
pub fn token_seed(pid: u32, nanos: u128) -> u64 {
    (pid as u64) << 32 | (nanos as u64 & 0xffff_ffff)
}

impl AppState {
    pub fn new(session: Session, settings: Settings) -> Self {
        Self {
            session,
            settings,
            hole_cache: BTreeMap::new(),
            requests: None,
            viewport_size: (0, 0),
            io: None,
            autosave_available: false,
            next_ticket: 1,
            pending_save: None,
            pending_action: None,
            sheet: None,
            recovery: Vec::new(),
            busy: false,
            busy_note: String::new(),
            isolated: None,
            toast_undo: false,
            timers: Timers::default(),
            catalog: Arc::new(Catalog::default()),
            library: Default::default(),
            beam_height: 75.0,
            scene_collapsed: Default::default(),
            viewport_ready: false,
            pending_exports: Vec::new(),
            svg_edit: None,
            diagram: Default::default(),
            beams: Default::default(),
            beams_stale: Vec::new(),
            beam_store: Default::default(),
            collisions: Vec::new(),
            clipboard: Vec::new(),
            hidden: Default::default(),
            isolated_nodes: false,
            walls_hidden: false,
            adapters: Vec::new(),
            doc_token: token_seed(std::process::id(), now_nanos()),
            agent: None,
            dragging: false,
            drag_refusal_shown: false,
            agent_snapshots: 0,
            beams_recalc_requested: false,
            aim_mirror: None,
            parts_rows: Vec::new(),
            stock: lab_app::stock::StockBook::new(),
            compare_nodes: Vec::new(),
            compare_touched: Vec::new(),
            dock_filter: String::new(),
            show_mounts: false,
        }
    }

    /// Sends a request to the viewport. Unbounded: never blocks the UI thread; fails only
    /// before the viewport starts or during shutdown.
    pub fn send(&self, request: ViewportRequest) {
        if let Some(requests) = &self.requests {
            requests.try_send(request).ok();
        }
    }

    pub fn units(&self) -> LengthUnit {
        self.settings.display_unit
    }

    /// Returns a fresh ticket for an I/O job.
    #[allow(dead_code)] // Used by the file flows (T6b).
    pub fn ticket(&mut self) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        ticket
    }

    /// The hole set of `platform`: cached when the cached platform is identical, else computed
    /// (without caching; call [`AppState::update_hole_cache`] first to keep it).
    pub fn holes_for(&self, platform: &Platform) -> Rc<HoleSet> {
        match self.hole_cache.get(&platform.id) {
            Some((cached, holes)) if cached == platform => holes.clone(),
            _ => Rc::new(compute_holes(platform).unwrap_or_else(|_| HoleSet::empty())),
        }
    }

    /// Drops entries of removed platforms and recomputes the entry of the platform the
    /// inspector shows (the selected platform, or the selected node's platform) if it changed.
    pub fn update_hole_cache(&mut self) {
        let doc = &self.session.doc;
        self.hole_cache.retain(|id, _| doc.platform(*id).is_some());
        let shown = match self.session.selection {
            Some(SelectionTarget::Platform(id)) => Some(id),
            Some(SelectionTarget::Node(id)) => doc.root_platform(id),
            _ => None,
        };
        let Some(platform) = shown.and_then(|id| doc.platform(id)) else { return };
        if self.hole_cache.get(&platform.id).is_some_and(|(cached, _)| cached == platform) {
            return;
        }
        let holes = Rc::new(compute_holes(platform).unwrap_or_else(|_| HoleSet::empty()));
        self.hole_cache.insert(platform.id, (platform.clone(), holes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_seed_differs_per_process() {
        let n = now_nanos();
        assert_ne!(token_seed(std::process::id(), n), 1);
        assert_ne!(token_seed(100, n), token_seed(101, n));
        assert_ne!(token_seed(100, 5), token_seed(100, 6));
    }
}
