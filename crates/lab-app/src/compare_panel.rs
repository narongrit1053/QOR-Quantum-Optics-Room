//! In-app `File > Compare with…` panel: diffs the chosen saved baseline against the current
//! open document and lets the user click or highlight changed parts in the viewport.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::diff::{Diff, diff_with};
use lab_app::multi_select::Sel;
use lab_core::{NodeId, SelectionTarget};
use lab_ui::{AppWindow, CompareRow};
use lab_viewport::{FrameTarget, ViewportRequest};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::dialogs::{self, DialogKind, DialogResult};
use crate::ui_models::UiModels;

pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_compare_select(move |index| {
        let Some(ui) = w.upgrade() else { return };
        select(&ui, &a, &m, index as usize);
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_compare_highlight_all(move || {
        let Some(ui) = w.upgrade() else { return };
        highlight_all(&ui, &a, &m);
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_compare_choose(move || {
        let Some(ui) = w.upgrade() else { return };
        choose(&ui, &a, &m);
    });
}

/// Clears any open comparison (e.g. after opening another document).
pub fn clear(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    {
        let mut a = app.borrow_mut();
        a.compare_nodes.clear();
        a.compare_touched.clear();
    }
    ui.set_compare_open(false);
    ui.set_compare_rows(ModelRc::new(VecModel::from(Vec::<CompareRow>::new())));
    ui.set_compare_touched_count(0);
}

/// Prompts the user to pick another project file and compares it against the open document.
pub fn choose(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let initial_dir = crate::files::initial_dir(&app.borrow());
    let (ui_weak, a, m) = (ui.as_weak(), app.clone(), models.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::Open, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let path = match result {
            DialogResult::Chosen(p) => p,
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => return,
            DialogResult::Failed(message) => {
                controller::show_toast(&ui, &a.borrow(), &message, false);
                return;
            }
        };
        let loaded = match lab_file::load_project(&path) {
            Ok(p) => p,
            Err(error) => {
                controller::show_toast(&ui, &a.borrow(), &format!("Couldn't compare: {error}"), false);
                return;
            }
        };
        let baseline_name = loaded.location.display_name();
        let d = {
            let st = a.borrow();
            diff_with(&loaded.document, &st.session.doc, &|id| st.catalog.get(id).cloned())
        };
        show_diff(&ui, &a, &m, &baseline_name, &d);
    });
}

fn build_rows(d: &Diff) -> (Vec<CompareRow>, Vec<Option<NodeId>>) {
    let mut rows = Vec::new();
    let mut nodes = Vec::new();
    for e in &d.added {
        rows.push(CompareRow {
            kind: "Added".into(),
            title: format!("#{} {}", e.id.0, e.name).into(),
            detail: e.part.clone().into(),
            selectable: true,
        });
        nodes.push(Some(e.id));
    }
    for e in &d.removed {
        rows.push(CompareRow {
            kind: "Removed".into(),
            title: format!("#{} {}", e.id.0, e.name).into(),
            detail: format!("{} (not in current version)", e.part).into(),
            selectable: false,
        });
        nodes.push(None);
    }
    for m in &d.moved {
        rows.push(CompareRow {
            kind: "Moved".into(),
            title: format!("#{} {}", m.id.0, m.name).into(),
            detail: m.describe().into(),
            selectable: true,
        });
        nodes.push(Some(m.id));
    }
    for c in &d.changed {
        rows.push(CompareRow {
            kind: "Changed".into(),
            title: format!("#{} {}", c.id.0, c.name).into(),
            detail: c.describe().into(),
            selectable: true,
        });
        nodes.push(Some(c.id));
    }
    for p in &d.platforms {
        rows.push(CompareRow {
            kind: "Platform".into(),
            title: format!("#{} {} {}", p.id, p.name, p.kind).into(),
            detail: p.detail.clone().into(),
            selectable: false,
        });
        nodes.push(None);
    }
    let sources = d.sources.iter().map(|c| ("Beam source", c.id, &c.name, c.kind, &c.detail));
    let constraints = d.constraints.iter().map(|c| ("Constraint", c.id, &c.name, c.kind, &c.detail));
    for (label, id, name, kind, detail) in sources.chain(constraints) {
        let keep = kind != "removed";
        rows.push(CompareRow {
            kind: label.into(),
            title: format!("#{} {} {}", id.0, name, kind).into(),
            detail: detail.clone().into(),
            selectable: keep,
        });
        nodes.push(keep.then_some(id));
    }
    (rows, nodes)
}

fn summary_text(d: &Diff) -> String {
    if d.is_empty() {
        "Identical — no differences.".into()
    } else {
        format!(
            "{} added · {} removed · {} moved · {} changed · {} platform · {} beam · {} constraint",
            d.added.len(),
            d.removed.len(),
            d.moved.len(),
            d.changed.len(),
            d.platforms.len(),
            d.sources.len(),
            d.constraints.len()
        )
    }
}

fn show_diff(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, baseline_name: &str, d: &Diff) {
    let (rows, nodes) = build_rows(d);
    let touched = d.touched();
    let touched_len = touched.len() as i32;
    {
        let mut a = app.borrow_mut();
        a.compare_nodes = nodes;
        a.compare_touched = touched;
    }
    ui.set_parts_open(false);
    ui.set_compare_title(format!("Compare with “{baseline_name}”").into());
    ui.set_compare_summary(summary_text(d).into());
    ui.set_compare_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_compare_touched_count(touched_len);
    ui.set_compare_open(true);
    if touched_len > 0 {
        highlight_all(ui, app, models);
    }
}

fn select(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, index: usize) {
    let id = {
        let a = app.borrow();
        let Some(Some(id)) = a.compare_nodes.get(index).copied() else { return };
        if a.session.doc.node(id).is_none() {
            controller::show_toast(ui, &a, "That part is no longer in the document.", false);
            return;
        }
        id
    };
    let sel = Sel { primary: Some(SelectionTarget::Node(id)), extra: Vec::new() };
    controller::select_sel(ui, app, models, sel);
    app.borrow().send(ViewportRequest::Frame(FrameTarget::Selection));
}

fn highlight_all(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let sel = {
        let a = app.borrow();
        let present: Vec<NodeId> = a.compare_touched.iter().copied().filter(|id| a.session.doc.node(*id).is_some()).collect();
        let Some((&first, rest)) = present.split_first() else { return };
        Sel { primary: Some(SelectionTarget::Node(first)), extra: rest.to_vec() }
    };
    controller::select_sel(ui, app, models, sel);
    app.borrow().send(ViewportRequest::Frame(FrameTarget::Selection));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_mark_added_moved_changed_selectable_and_removed_not() {
        let old = lab_core::sample::demo_document();
        let mut new = lab_core::sample::demo_document();
        let removed_id = new.nodes.remove(0).id;
        let mut added = new.nodes[0].clone();
        added.id = NodeId(9100);
        added.name = "Added Lens".into();
        new.nodes.push(added);
        new.nodes[1].position.x += 10.0;
        new.nodes[1].name = "Renamed".into();

        let d = lab_app::diff::diff(&old, &new);
        let (rows, nodes) = build_rows(&d);
        assert_eq!(rows.len(), nodes.len());
        assert!(rows.iter().any(|r| r.kind == "Added" && r.selectable));
        assert!(rows.iter().any(|r| r.kind == "Removed" && !r.selectable));
        assert!(rows.iter().any(|r| r.kind == "Moved" && r.selectable));
        assert!(rows.iter().any(|r| r.kind == "Changed" && r.selectable));
        assert!(!nodes.contains(&Some(removed_id)));
    }
}
