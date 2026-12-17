//! Problems tab of the bottom dock: lists `lab_app::preflight` issues for the open document. A
//! click selects the part(s) of an issue and frames them.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::preflight::Issue;
use lab_core::SelectionTarget;
use lab_ui::{AppWindow, PreflightRow};
use lab_viewport::{FrameTarget, ViewportRequest};
use slint::{ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::ui_models::UiModels;

/// The open document's issues, notes last (the list rows, in order).
fn issues(a: &AppState) -> Vec<Issue> {
    let catalog = a.catalog.clone();
    let mut issues = lab_app::preflight::check_cached(&a.session.doc, &|id| catalog.get(id).cloned(), a.settings.show_beams.then_some(&a.beams), &a.collisions);
    issues.sort_by_key(|i| i.kind.is_note());
    issues
}

/// Fills the Problems list and returns the issues.
pub fn fill(ui: &AppWindow, a: &AppState) -> Vec<Issue> {
    let note = if !a.settings.show_beams {
        "Beams are hidden: turn beams on so the check can tell which beams parts block."
    } else if ui.get_beams_stale() {
        "Beams are stale: Recalculate beams (View menu) to include parts that block them."
    } else {
        ""
    };
    let issues = issues(a);
    let rows: Vec<PreflightRow> = issues.iter().map(|i| PreflightRow { kind: i.kind.label().into(), text: i.message.clone().into() }).collect();
    ui.set_preflight_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_preflight_note(note.into());
    issues
}

/// Checks the open document again and shows the Problems tab.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    crate::bottom_dock::show(ui, crate::bottom_dock::PROBLEMS);
    crate::bottom_dock::fill(ui, &app.borrow());
}

/// Selects the parts of issue `index` and frames them.
pub fn select(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, index: usize) {
    {
        let mut a = app.borrow_mut();
        let Some(nodes) = issues(&a).get(index).map(|i| i.nodes.clone()) else { return };
        let nodes: Vec<_> = nodes.into_iter().filter(|n| a.session.doc.node(*n).is_some()).collect();
        let Some((&first, rest)) = nodes.split_first() else { return };
        a.session.selection = Some(SelectionTarget::Node(first));
        a.session.extra = rest.to_vec();
        a.send(ViewportRequest::Select(a.session.selection));
        a.send(ViewportRequest::SelectExtra(a.session.extra.clone()));
        a.send(ViewportRequest::Frame(FrameTarget::Selection));
    }
    controller::refresh_all(ui, &app.borrow(), models);
}
