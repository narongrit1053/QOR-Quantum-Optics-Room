//! Zone edit from the Room ribbon (Rect zone / Round zone): picks the table, switches to Top view
//! and starts the viewport's zone tool. Each drag it reports becomes one undo step; the selected
//! zone's size is shown next to it, and Esc first drops the zone's handles, then returns to Select.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lab_app::edit::set_zone;
use lab_core::units::format_length_with_unit;
use lab_core::{PlatformId, SelectionTarget, ZoneShape};
use lab_ui::AppWindow;
use lab_viewport::{Tool, ViewportRequest, ZoneKind};

use crate::app_state::AppState;
use crate::controller;
use lab_app::multi_select::Sel;
use crate::ui_models::UiModels;

/// The zone tool's index in `AppWindow::tool`.
pub const TOOL: i32 = 7;
const GESTURE: &str = "zone";

thread_local! {
    /// While zoning: the table, the shape a drag draws and the zone with handles.
    static STATE: Cell<Option<(PlatformId, ZoneKind, Option<usize>)>> = const { Cell::new(None) };
}

pub fn active() -> Option<PlatformId> {
    STATE.with(Cell::get).map(|s| s.0)
}

/// The table zones go on: the selected one, the one under the selected part, else the first
/// with a hole grid.
fn target(app: &AppState) -> Option<PlatformId> {
    let doc = &app.session.doc;
    let has_grid = |id: PlatformId| doc.platform(id).is_some_and(|p| p.hole_grid.is_some());
    let picked = match app.session.selection {
        Some(SelectionTarget::Platform(id)) => Some(id),
        Some(SelectionTarget::Node(id)) => doc.root_platform(id),
        _ => None,
    };
    picked.filter(|&id| has_grid(id)).or_else(|| doc.platforms.iter().map(|p| p.id).find(|&id| has_grid(id)))
}

pub fn start(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, kind: ZoneKind) {
    let Some(pid) = target(&app.borrow()) else {
        controller::show_toast(ui, &app.borrow(), "Add a table first: zones are hole-free areas of a table top.", false);
        return;
    };
    // Ends whatever tool was on (measure points, constrain picks) first.
    controller::run_action(ui, app, models, "tool.select");
    controller::run_action(ui, app, models, "view.top");
    STATE.with(|s| s.set(Some((pid, kind, None))));
    ui.set_tool(TOOL);
    controller::store_sel(&mut app.borrow_mut(), Sel { primary: Some(SelectionTarget::Platform(pid)), extra: Vec::new() });
    {
        let a = app.borrow();
        a.send(ViewportRequest::Frame(lab_viewport::FrameTarget::Platform(pid)));
        a.send(ViewportRequest::SetTool(Tool::Zone { platform: pid, kind }));
    }
    controller::refresh(ui, app, models);
}

/// The zone tool ended (another tool, a new document).
pub fn stop(ui: &AppWindow) {
    if STATE.with(|s| s.take()).is_some() {
        ui.set_measure_text("".into());
        ui.set_measure_anchored(false);
    }
}

/// First Esc: a zone has handles → drop them (the tool stays). Returns false when there was
/// nothing to cancel, so the caller goes back to Select.
pub fn escape(ui: &AppWindow, app: &Rc<RefCell<AppState>>) -> bool {
    let Some((pid, kind, Some(_))) = STATE.with(Cell::get) else { return false };
    STATE.with(|s| s.set(Some((pid, kind, None))));
    // Re-sending the tool resets the viewport's zone selection.
    app.borrow().send(ViewportRequest::SetTool(Tool::Zone { platform: pid, kind }));
    refresh(ui, &app.borrow());
    true
}

pub fn on_selected(ui: &AppWindow, app: &Rc<RefCell<AppState>>, index: Option<usize>) {
    let Some((pid, kind, _)) = STATE.with(Cell::get) else { return };
    STATE.with(|s| s.set(Some((pid, kind, index))));
    refresh(ui, &app.borrow());
}

pub fn on_anchor(ui: &AppWindow, pos: Option<lab_viewport::Vec2>) {
    if active().is_some() {
        crate::measure::on_anchor(ui, pos);
    }
}

/// `ViewportEvent::ZoneChanged`: zone `index` (or a new one) takes `shape`; one undo step per drag.
#[allow(clippy::too_many_arguments)]
pub fn on_changed(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    platform: PlatformId,
    index: usize,
    shape: ZoneShape,
    done: bool,
) {
    let changed = {
        let mut a = app.borrow_mut();
        // Agent writes wait until the drag ends, so they don't merge into its undo step.
        a.dragging = !done;
        let session = &mut a.session;
        let command = set_zone(&session.doc, platform, index, Some(shape), None);
        let result = command.map(|c| session.history.execute_coalescing(&mut session.doc, c, format!("Edit Zone {}", index + 1), GESTURE));
        if done {
            session.history.end_gesture();
        }
        match result {
            Some(Ok(changes)) if !changes.is_empty() => Some((Box::new(session.doc.clone()), changes)),
            _ => None,
        }
    };
    if let Some((snapshot, changes)) = changed {
        app.borrow().send(ViewportRequest::ApplyChanges { snapshot, changes });
        controller::refresh(ui, app, models);
        crate::files::arm_autosave(app);
    }
}


/// The step hint, or the selected zone's size next to it.
pub fn refresh(ui: &AppWindow, app: &AppState) {
    let Some((pid, kind, selected)) = STATE.with(Cell::get) else { return };
    let unit = app.units();
    let f = |v: f64| format_length_with_unit(v, unit);
    let zone = selected.and_then(|i| app.session.doc.platform(pid)?.hole_grid.as_ref()?.exclusions.get(i).cloned());
    match zone {
        Some(zone) => {
            controller::set_hint(ui, "");
            let size = match zone.shape {
                ZoneShape::Rect { size, .. } => format!("{} × {}", f(size.x), f(size.y)),
                ZoneShape::Circle { radius, .. } => format!("Ø {}", f(radius * 2.0)),
            };
            ui.set_measure_text(format!("{}  {size}  (Alt: no snap · Esc: done)", zone.name).into());
        }
        None => {
            ui.set_measure_text("".into());
            let what = match kind {
                ZoneKind::Rect => "Drag on the table to draw a zone corner to corner",
                ZoneKind::Round => "Drag on the table from the centre to draw a round zone",
            };
            controller::set_hint(ui, &format!("{what}; drag a zone to move it (Alt: no snap · Esc: back to Select)"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_core::glam::DVec2;

    /// A drag past the last zone adds one; a drag on zone k reshapes it; a bad shape is refused.
    #[test]
    fn zone_drags_add_and_reshape() {
        let mut doc = lab_core::sample::demo_document();
        let pid = doc.platforms[0].id;
        let rect = ZoneShape::Rect { center: DVec2::new(50.0, 25.0), size: DVec2::new(100.0, 50.0) };
        let n = doc.platform(pid).unwrap().hole_grid.as_ref().unwrap().exclusions.len();
        let c = set_zone(&doc, pid, n, Some(rect), None).unwrap();
        lab_core::History::default().execute(&mut doc, c).unwrap();
        let zones = |doc: &lab_core::Document| doc.platform(pid).unwrap().hole_grid.as_ref().unwrap().exclusions.clone();
        assert_eq!(zones(&doc).len(), n + 1);
        assert_eq!(zones(&doc)[n].shape, rect);
        assert_eq!(zones(&doc)[n].name, format!("Zone {}", n + 1));
        let round = ZoneShape::Circle { center: DVec2::ZERO, radius: 30.0 };
        let c = set_zone(&doc, pid, n, Some(round), None).unwrap();
        lab_core::History::default().execute(&mut doc, c).unwrap();
        assert_eq!(zones(&doc).len(), n + 1);
        assert_eq!(zones(&doc)[n].shape, round);
        assert!(set_zone(&doc, pid, n, Some(ZoneShape::Circle { center: DVec2::ZERO, radius: 0.0 }), None).is_none());
    }

    /// A zone drag keeps agent writes out until it ends, so they can't join its undo step.
    #[test]
    fn zone_drag_makes_agent_writes_wait() {
        let (ui, app, models) = crate::controller::tests::demo_app();
        let pid = app.borrow().session.doc.platforms[0].id;
        let rect = ZoneShape::Rect { center: DVec2::new(50.0, 25.0), size: DVec2::new(100.0, 50.0) };
        on_changed(&ui, &app, &models, pid, 0, rect, false);
        assert!(crate::agent::is_busy(&app.borrow(), false), "busy mid-drag");
        on_changed(&ui, &app, &models, pid, 0, rect, true);
        assert!(!crate::agent::is_busy(&app.borrow(), false), "free after the drag");
    }
}
