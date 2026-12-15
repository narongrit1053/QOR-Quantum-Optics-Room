//! Setup Preflight panel: lists `lab_app::preflight` issues for the open document. A click selects
//! the part(s) of an issue and frames them.

use std::cell::RefCell;
use std::rc::Rc;

use lab_core::SelectionTarget;
use lab_ui::{AppWindow, PreflightRow};
use lab_viewport::{FrameTarget, ViewportRequest};
use slint::{ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::ui_models::UiModels;

/// Checks the open document and shows the list.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let note = {
        let mut a = app.borrow_mut();
        let catalog = a.catalog.clone();
        a.preflight = lab_app::preflight::check_cached(
            &a.session.doc,
            &|id| catalog.get(id).cloned(),
            a.settings.show_beams.then_some(&a.beams),
            &a.collisions,
        );
        if !a.settings.show_beams {
            "Beams are hidden: the beams were traced fresh, but only the 3D view can tell which are blocked by a part. Turn beams on for that."
        } else if ui.get_beams_stale() {
            "Beams are stale: Recalculate beams (View menu) to include parts that block them."
        } else {
            ""
        }
    };
    let rows: Vec<PreflightRow> = app
        .borrow()
        .preflight
        .iter()
        .map(|i| PreflightRow { kind: i.kind.label().into(), text: i.message.clone().into() })
        .collect();
    ui.set_preflight_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_preflight_note(note.into());
    ui.set_preflight_open(true);
}

/// Selects the parts of issue `index`, frames them and closes the panel.
pub fn select(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, index: usize) {
    {
        let mut a = app.borrow_mut();
        let Some(nodes) = a.preflight.get(index).map(|i| i.nodes.clone()) else { return };
        let nodes: Vec<_> = nodes.into_iter().filter(|n| a.session.doc.node(*n).is_some()).collect();
        let Some((&first, rest)) = nodes.split_first() else { return };
        a.session.selection = Some(SelectionTarget::Node(first));
        a.session.extra = rest.to_vec();
        a.send(ViewportRequest::Select(a.session.selection));
        a.send(ViewportRequest::SelectExtra(a.session.extra.clone()));
        a.send(ViewportRequest::Frame(FrameTarget::Selection));
    }
    ui.set_preflight_open(false);
    controller::refresh_all(ui, &app.borrow(), models);
}
