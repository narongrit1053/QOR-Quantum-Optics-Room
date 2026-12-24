//! The panels around the page (docks.slint): which dock holds each tab, in what order and at what
//! size. The arrangement is state of the window (the `Docks` global); this file finds and moves
//! tabs and keeps the arrangement in the settings.

use std::cell::RefCell;
use std::rc::Rc;

use lab_file::{PanelLayout, Settings};
use lab_ui::{AppWindow, DockSet, Docks};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::app_state::AppState;

const BOTTOM: usize = 1;

/// Puts the saved arrangement in the window and follows its changes. Called once at startup.
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let docks = ui.global::<Docks>();
    let usual = [docks.get_layout(), docks.get_diagram()];
    restore(ui, &app.borrow().settings);
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    docks.on_move(move |id, dock, target| {
        if let Some(ui) = ui_weak.upgrade() {
            move_tab(&ui, &id, dock.clamp(0, 2) as usize, &target);
            // It may have been out of sight and not kept up to date.
            crate::parts_panel::refresh(&ui, &a);
            crate::bottom_dock::fill(&ui, &a.borrow());
            save(&ui, &a);
        }
    });
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    docks.on_resized(move || {
        if let Some(ui) = ui_weak.upgrade() {
            save(&ui, &a);
        }
    });
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    docks.on_reset(move || {
        if let Some(ui) = ui_weak.upgrade() {
            let docks = ui.global::<Docks>();
            docks.set_layout(usual[0].clone());
            docks.set_diagram(usual[1].clone());
            ui.set_bottom_open(true);
            crate::parts_panel::refresh(&ui, &a);
            crate::bottom_dock::fill(&ui, &a.borrow());
            save(&ui, &a);
        }
    });
}

/// The saved arrangement over the usual one. Tabs of another version are left out, new ones get
/// their usual place.
fn restore(ui: &AppWindow, settings: &Settings) {
    let docks = ui.global::<Docks>();
    let [layout, diagram] = &settings.panels;
    docks.set_layout(merged(docks.get_layout(), layout));
    docks.set_diagram(merged(docks.get_diagram(), diagram));
}

fn save(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let docks = ui.global::<Docks>();
    let panels = [docks.get_layout(), docks.get_diagram()].map(|set| {
        let tabs = tabs(&set).map(|t| t.iter().map(ToString::to_string).collect());
        PanelLayout { tabs, sizes: [set.left_size, set.bottom_size, set.right_size] }
    });
    if app.borrow().settings.panels != panels {
        app.borrow_mut().settings.panels = panels;
        crate::files::save_app_settings(app);
    }
}

fn merged(usual: DockSet, saved: &PanelLayout) -> DockSet {
    let mut set = usual.clone();
    if saved.tabs.iter().any(|t| !t.is_empty()) {
        let known = tabs(&usual);
        let mut new: [Vec<SharedString>; 3] = Default::default();
        for (dock, ids) in saved.tabs.iter().enumerate() {
            for id in ids {
                let id = SharedString::from(id);
                if known.iter().any(|t| t.contains(&id)) && !new.iter().any(|t| t.contains(&id)) {
                    new[dock].push(id);
                }
            }
        }
        for (dock, ids) in known.iter().enumerate() {
            let missing: Vec<_> = ids.iter().filter(|id| !new.iter().any(|t| t.contains(id))).cloned().collect();
            new[dock].extend(missing);
        }
        set_tabs(&mut set, new);
    }
    let size = |saved: f32, usual: f32| if saved.is_finite() && saved > 0.0 { saved } else { usual };
    set.left_size = size(saved.sizes[0], set.left_size);
    set.bottom_size = size(saved.sizes[1], set.bottom_size);
    set.right_size = size(saved.sizes[2], set.right_size);
    set
}

/// The tabs of the left, bottom and right dock.
fn tabs(set: &DockSet) -> [Vec<SharedString>; 3] {
    [&set.left, &set.bottom, &set.right].map(|m| m.iter().collect())
}

/// Every dock shows a tab it has: the one it showed, else its first.
fn set_tabs(set: &mut DockSet, new: [Vec<SharedString>; 3]) {
    for (ids, front) in new.iter().zip([&mut set.left_tab, &mut set.bottom_tab, &mut set.right_tab]) {
        if !ids.contains(front) {
            *front = ids.first().cloned().unwrap_or_default();
        }
    }
    [set.left, set.bottom, set.right] = new.map(|ids| ModelRc::new(VecModel::from(ids)));
}

fn front(set: &mut DockSet, dock: usize) -> &mut SharedString {
    [&mut set.left_tab, &mut set.bottom_tab, &mut set.right_tab].into_iter().nth(dock).expect("three docks")
}

/// Changes the arrangement that has the tab `id`, given the dock it is in.
fn change(ui: &AppWindow, id: &str, f: impl FnOnce(&mut DockSet, usize)) {
    let docks = ui.global::<Docks>();
    let of = |set: &DockSet| tabs(set).iter().position(|t| t.iter().any(|t| t == id));
    let (mut layout, mut diagram) = (docks.get_layout(), docks.get_diagram());
    if let Some(dock) = of(&layout) {
        f(&mut layout, dock);
        docks.set_layout(layout);
    } else if let Some(dock) = of(&diagram) {
        f(&mut diagram, dock);
        docks.set_diagram(diagram);
    }
}

/// Moves a tab into `dock`, to the place of the tab `target` (at the end without one), and shows it.
fn move_tab(ui: &AppWindow, id: &str, dock: usize, target: &str) {
    change(ui, id, |set, _| {
        let mut new = tabs(set);
        let at = new[dock].iter().position(|t| t == target);
        for ids in &mut new {
            ids.retain(|t| t != id);
        }
        let at = at.unwrap_or(usize::MAX).min(new[dock].len());
        new[dock].insert(at, id.into());
        set_tabs(set, new);
        *front(set, dock) = id.into();
    });
}

/// Brings a tab to the front, wherever it is.
pub fn show(ui: &AppWindow, id: &str) {
    change(ui, id, |set, dock| {
        *front(set, dock) = id.into();
        if dock == BOTTOM {
            ui.set_bottom_open(true);
        }
    });
}

/// Whether the 3D Layout has this tab in front.
pub fn shown(ui: &AppWindow, id: &str) -> bool {
    let set = ui.global::<Docks>().get_layout();
    set.left_tab == id || set.right_tab == id || set.bottom_tab == id && ui.get_bottom_open()
}

/// Whether the 3D Layout has this tab in a side dock, where closing the bottom panel leaves it.
pub fn beside(ui: &AppWindow, id: &str) -> bool {
    let [left, _, right] = tabs(&ui.global::<Docks>().get_layout());
    left.iter().chain(&right).any(|t| t == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> AppWindow {
        i_slint_backend_testing::init_no_event_loop();
        AppWindow::new().unwrap()
    }

    fn names(set: &DockSet) -> [Vec<String>; 3] {
        tabs(set).map(|t| t.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn a_new_installation_has_symbols_left_with_layers_and_pages_beside_it() {
        let ui = window();
        restore(&ui, &Settings::default());
        let set = ui.global::<Docks>().get_diagram();
        assert_eq!(names(&set)[0], ["symbols", "layers", "pages"]);
        assert_eq!(set.left_tab, "symbols");
        assert!(ui.global::<Docks>().get_layout().bottom_size <= 260.0, "the beam profile leaves room for the setup");
    }

    #[test]
    fn a_tab_moves_between_docks_and_within_one() {
        let ui = window();
        let docks = ui.global::<Docks>();
        move_tab(&ui, "scene", 1, "problems");
        let set = docks.get_layout();
        assert_eq!(names(&set), [vec!["library"], vec!["profile", "scene", "problems", "parts", "compare"], vec!["properties"]]);
        assert_eq!((set.left_tab.as_str(), set.bottom_tab.as_str()), ("library", "scene"));
        // Within a dock it takes the place of the tab it is dropped on, both ways.
        move_tab(&ui, "scene", 1, "parts");
        assert_eq!(names(&docks.get_layout())[1], ["profile", "problems", "parts", "scene", "compare"]);
        move_tab(&ui, "scene", 1, "profile");
        assert_eq!(names(&docks.get_layout())[1], ["scene", "profile", "problems", "parts", "compare"]);
        // Dropped on itself nothing changes, and an empty dock is left without a tab in front.
        move_tab(&ui, "scene", 1, "scene");
        assert_eq!(names(&docks.get_layout())[1], ["scene", "profile", "problems", "parts", "compare"]);
        move_tab(&ui, "properties", 0, "");
        let set = docks.get_layout();
        assert_eq!((names(&set)[2].len(), set.right_tab.as_str(), set.left_tab.as_str()), (0, "", "properties"));
        // The other workspace has its own.
        move_tab(&ui, "symbols", 1, "");
        assert_eq!(names(&docks.get_diagram()), [vec!["layers", "pages"], vec!["symbols"], vec!["diagram", "check"]]);
        assert_eq!(names(&docks.get_layout())[0], ["library", "properties"]);
    }

    #[test]
    fn a_tab_is_found_where_it_was_moved_to() {
        let ui = window();
        ui.set_bottom_open(false);
        assert!(!shown(&ui, "profile"));
        show(&ui, "problems");
        assert!(ui.get_bottom_open() && shown(&ui, "problems") && !shown(&ui, "profile"));
        move_tab(&ui, "profile", 2, "");
        ui.set_bottom_open(false);
        assert!(shown(&ui, "profile") && beside(&ui, "profile") && !beside(&ui, "problems"));
        show(&ui, "properties");
        assert!(!shown(&ui, "profile") && !ui.get_bottom_open());
    }

    #[test]
    fn the_saved_arrangement_comes_back_with_every_tab_once() {
        let ui = window();
        let mut settings = Settings::default();
        settings.panels[0] = PanelLayout {
            tabs: [vec!["profile".into(), "gone".into(), "profile".into()], vec![], vec!["profile".into(), "library".into()]],
            sizes: [333.0, 0.0, -5.0],
        };
        let settings: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        restore(&ui, &settings);
        let set = ui.global::<Docks>().get_layout();
        assert_eq!(names(&set), [vec!["profile", "scene"], vec!["problems", "parts", "compare"], vec!["library", "properties"]]);
        assert_eq!([set.left_size, set.bottom_size, set.right_size], [333.0, 260.0, 300.0]);
        assert_eq!((set.left_tab.as_str(), set.bottom_tab.as_str(), set.right_tab.as_str()), ("scene", "problems", "properties"), "the usual tab stays in front where it can");
    }
}
