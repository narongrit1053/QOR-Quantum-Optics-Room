//! Problems tab of the bottom dock: lists `lab_app::preflight` issues for the open document. A
//! click selects the part(s) of an issue and frames them.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::preflight::Issue;
use lab_core::SelectionTarget;
use lab_ui::{AppWindow, PreflightRow};
use lab_viewport::{FrameTarget, ViewportRequest};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::ui_models::UiModels;

/// The open document's issues, notes last (the list rows, in order).
pub fn issues(a: &AppState) -> Vec<Issue> {
    let catalog = a.catalog.clone();
    let mut issues = lab_app::preflight::check_cached(&a.session.doc, &|id| catalog.get(id).cloned(), a.settings.show_beams.then_some(&a.beams), &a.collisions);
    issues.sort_by_key(|i| i.kind.is_note());
    issues
}

/// Fills the Problems list and returns the issues.
pub fn fill(ui: &AppWindow, a: &AppState) -> Vec<Issue> {
    let note = note(a);
    let issues = issues(a);
    let rows: Vec<PreflightRow> = issues.iter().map(|i| PreflightRow { kind: i.kind.label().into(), text: i.message.clone().into() }).collect();
    ui.global::<lab_ui::Docks>().set_problems(rows.len() as i32);
    ui.set_preflight_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_preflight_note(note.into());
    issues
}

/// The footer note under the list: why beam problems may be missing or old.
pub fn note(a: &AppState) -> &'static str {
    if !a.settings.show_beams {
        "Beams are hidden: turn beams on so the check can tell which beams parts block."
    } else if !a.beams_stale.is_empty() {
        "Beams are out of date: this list uses the last calculation. Recalculate to check them as the setup is now."
    } else {
        ""
    }
}

/// Checks the open document again and shows the Problems tab.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    crate::docks::show(ui, crate::bottom_dock::PROBLEMS);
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

#[cfg(test)]
mod tests {
    use slint::platform::{Key, WindowEvent};
    use slint::ComponentHandle;

    /// Arrows nudge the selected parts from the viewport, but never while a dock list (the
    /// Problems list) has the keys.
    #[test]
    fn arrows_do_not_nudge_while_a_dock_list_has_focus() {
        let (ui, _app, _models) = crate::controller::tests::demo_app();
        let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let log = actions.clone();
        ui.on_action(move |id| log.borrow_mut().push(id.to_string()));
        ui.set_selection_kind(1);
        let down = || {
            ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::DownArrow.into() });
            ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::DownArrow.into() });
        };
        down();
        assert_eq!(*actions.borrow(), ["nudge.step:0:-1"]);
        ui.global::<lab_ui::EditState>().set_list_focused(true);
        down();
        assert_eq!(actions.borrow().len(), 1, "{:?}", actions.borrow());
    }
}
