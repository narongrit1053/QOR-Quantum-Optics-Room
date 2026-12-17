//! M9 D. The viewport's right-click menu: rows for the clicked node, platform or empty space,
//! each dispatching an action id.

use lab_core::SelectionTarget;

use crate::app_state::AppState;
use lab_ui::{AppWindow, PaletteItem};
use lab_viewport::Vec2;
use slint::{ComponentHandle, ModelRc, VecModel};

/// Rows (action id, title) for what was right-clicked.
fn rows(app: &AppState, target: Option<SelectionTarget>) -> Vec<(&'static str, &'static str)> {
    let doc = &app.session.doc;
    let lock = |locked: bool| if locked { ("selection.unlock", "Unlock") } else { ("selection.lock", "Lock") };
    match target {
        Some(SelectionTarget::Node(id)) => {
            let mut rows = vec![
                ("tool.constrain", "Constrain"),
                ("tool.move", "Move"),
                ("edit.rotate_90", "Rotate 90°"),
                ("edit.duplicate", "Duplicate"),
                ("view.hide", "Hide"),
                ("view.isolate_selection", "Isolate"),
            ];
            if crate::beams::is_laser(app, id) {
                rows.push(("beam.toggle", if crate::beams::is_on(app, id) { "Turn Laser Off" } else { "Turn Laser On" }));
            }
            if crate::beams::is_mirror(app, id) {
                rows.push(("edit.aim_mirror", "Aim Mirror…"));
            }
            if app.session.selected_nodes().len() >= 2 {
                rows.push(("edit.group", "Group"));
            }
            if doc.group_of(doc.chain_root(id)).is_some() {
                rows.push(("edit.ungroup", "Ungroup"));
            }
            rows.push(lock(doc.node(id).is_some_and(|n| n.select_lock)));
            rows.push(("library.save_bundle", "Save as Bundle…"));
            rows.push(("selection.delete", "Delete"));
            rows
        }
        Some(SelectionTarget::Platform(id)) => vec![
            ("view.isolate", "Isolate Plate"),
            lock(doc.platform(id).is_some_and(|p| p.select_lock)),
            ("view.walls", "Hide Room Walls"),
        ],
        _ => vec![("view.walls", "Hide Room Walls"), ("view.show_all", "Show All")],
    }
}

/// Opens the menu at `pos` (physical px, viewport-relative).
pub fn open(ui: &AppWindow, app: &AppState, target: Option<SelectionTarget>, pos: Vec2) {
    show(ui, rows(app, target), pos);
}

/// The menu for a left dock row: the part menu plus the Show/Hide Mounts toggle.
pub fn open_from_dock(ui: &AppWindow, app: &AppState, target: Option<SelectionTarget>, pos: Vec2) {
    let mut rows = rows(app, target);
    rows.push(if app.show_mounts { ("scene.show_mounts", "Hide Mounts") } else { ("scene.show_mounts", "Show Mounts") });
    show(ui, rows, pos);
}

fn show(ui: &AppWindow, rows: Vec<(&'static str, &'static str)>, pos: Vec2) {
    let items: Vec<PaletteItem> = rows
        .into_iter()
        .map(|(id, title)| PaletteItem { id: id.into(), title: title.into(), group: "".into(), shortcut: "".into() })
        .collect();
    let scale = ui.window().scale_factor();
    ui.set_context_rows(ModelRc::new(VecModel::from(items)));
    ui.set_context_x(pos.x / scale);
    ui.set_context_y(pos.y / scale);
    ui.invoke_open_context_menu();
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_core::{Group, GroupId, NodeId, Parent};

    fn ids(app: &AppState, target: Option<SelectionTarget>) -> Vec<&'static str> {
        rows(app, target).into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn node_menu_shows_group_and_ungroup_when_applicable() {
        let mut doc = lab_core::sample::demo_document();
        let plat = doc.platforms[0].id;
        let roots: Vec<NodeId> = doc.children(Parent::Platform(plat)).map(|n| n.id).collect();
        assert!(roots.len() >= 2);
        let (n1, n2) = (roots[0], roots[1]);

        let mut app = AppState::new(lab_app::Session::new_clean(doc.clone(), None), lab_file::Settings::default());
        app.session.selection = Some(SelectionTarget::Node(n1));
        let single = ids(&app, Some(SelectionTarget::Node(n1)));
        assert!(!single.contains(&"edit.group"));
        assert!(!single.contains(&"edit.ungroup"));

        // Selecting 2+ nodes adds Group.
        app.session.extra = vec![n2];
        let multi = ids(&app, Some(SelectionTarget::Node(n1)));
        assert!(multi.contains(&"edit.group"));
        assert!(!multi.contains(&"edit.ungroup"));

        // Grouping n1 and n2 adds Ungroup (also for a child of n1).
        let gid = GroupId(doc.allocate_id());
        doc.groups.push(Group { id: gid, name: "Group 1".into(), members: vec![n1, n2] });
        app.session.doc = doc;
        app.session.extra.clear();
        let grouped = ids(&app, Some(SelectionTarget::Node(n1)));
        assert!(!grouped.contains(&"edit.group"));
        assert!(grouped.contains(&"edit.ungroup"));
    }
}
