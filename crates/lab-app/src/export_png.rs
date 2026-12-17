//! PNG export of the current view (M5-PLAN POLA-66): size sheet → save dialog → `ExportImage`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lab_core::Command;
use lab_ui::AppWindow;
use lab_viewport::ViewportRequest;
use slint::ComponentHandle;

use crate::app_state::AppState;
use crate::controller;
use crate::dialogs::{self, DialogKind, DialogResult};
use crate::ui_models::UiModels;

/// Connects the export sheet's callbacks. Called once at startup.
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    ui.on_export_png(move |width, height| {
        let Some(ui) = ui_weak.upgrade() else { return };
        ui.set_export_open(false);
        choose_file(&ui, &a, width.max(1) as u32, height.max(1) as u32);
    });
    let (ui_weak, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_export_svg(move || {
        let Some(ui) = ui_weak.upgrade() else { return };
        ui.set_export_open(false);
        choose_svg_file(&ui, &a, &m);
    });
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    ui.on_export_svg_action(move |action| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut st = a.borrow_mut();
        if let Some(mut ed) = st.svg_edit.take() {
            if ed.action(&action) {
                ed.refresh(&ui, false);
            }
            st.svg_edit = Some(ed);
        }
    });
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    ui.on_export_svg_pointer(move |kind, x, y, w, h| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut st = a.borrow_mut();
        if let Some(mut ed) = st.svg_edit.take() {
            if ed.pointer(&kind, x.into(), y.into(), w.into(), h.into()) {
                ed.refresh(&ui, kind == "move");
            }
            st.svg_edit = Some(ed);
        }
    });
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    ui.on_export_cancel(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_export_open(false);
        }
        a.borrow_mut().svg_edit = None;
    });
}

/// Opens the export dialog (size), then the save dialog, then sends `ExportImage`.
pub fn start(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (w, h) = app.borrow().viewport_size;
    ui.set_export_svg_mode(false);
    ui.set_export_screen_width(w.max(16) as i32);
    ui.set_export_screen_height(h.max(16) as i32);
    ui.set_export_open(true);
}

/// Opens the export sheet in SVG top-view mode, then saves the vector drawing with no GPU capture.
pub fn start_svg(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    crate::svg_panel::open(ui, &mut app.borrow_mut());
    ui.set_export_svg_mode(true);
    ui.set_export_open(true);
}

fn choose_svg_file(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let (suggested, initial_dir) = {
        let a = app.borrow();
        (format!("{}.svg", a.session.title()), crate::files::initial_dir(&a))
    };
    let (ui_weak, a, m) = (ui.as_weak(), app.clone(), models.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::SaveSvg { suggested }, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let text = match result {
            DialogResult::Chosen(path) => {
                let Some(editor) = a.borrow_mut().svg_edit.take() else { return };
                let (svg, settings) = (editor.final_svg(), editor.settings());
                // Keep the panel's settings with the project (one undo step); the 3D scene is untouched.
                if settings != a.borrow().session.doc.svg_export {
                    controller::execute(&ui, &a, &m, "export.svg", Command::SetSvgExport(Box::new(settings)), "Edit SVG export".into(), None, Vec::new());
                }
                match lab_file::atomic_write(&path, svg.as_bytes()) {
                    Ok(()) => format!("Exported {}", path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into())),
                    Err(_) => "The SVG drawing could not be written.".to_string(),
                }
            }
            // Back to the panel with the adjustments still in place.
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => {
                ui.set_export_open(true);
                return;
            }
            DialogResult::Failed(message) => message,
        };
        controller::show_toast(&ui, &a.borrow(), &text, false);
    });
}

/// Exports the optical modes, elements and unitary transfer matrix as JSON (quantum circuit export).
pub fn export_modes(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (suggested, initial_dir) = {
        let a = app.borrow();
        (format!("{} Modes.json", a.session.title()), crate::files::initial_dir(&a))
    };
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::SaveJson { suggested }, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let text = match result {
            DialogResult::Chosen(path) => {
                let json = {
                    let st = a.borrow();
                    let val = lab_app::modes::export(&st.session.doc, &st.catalog);
                    serde_json::to_string_pretty(&val)
                };
                match json.map_err(|e| e.to_string()).and_then(|s| lab_file::atomic_write(&path, s.as_bytes()).map_err(|e| e.to_string())) {
                    Ok(()) => format!("Exported {}", path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into())),
                    Err(_) => "The quantum modes JSON could not be written.".to_string(),
                }
            }
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => return,
            DialogResult::Failed(message) => message,
        };
        controller::show_toast(&ui, &a.borrow(), &text, false);
    });
}

fn choose_file(ui: &AppWindow, app: &Rc<RefCell<AppState>>, width: u32, height: u32) {
    let (suggested, initial_dir) = {
        let a = app.borrow();
        (format!("{}.png", a.session.title()), crate::files::initial_dir(&a))
    };
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::SavePng { suggested }, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        match result {
            DialogResult::Chosen(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let (ui_weak, app) = (ui.as_weak(), a.clone());
                let done = move |ok: bool| {
                    let Some(ui) = ui_weak.upgrade() else { return };
                    let text = if ok { format!("Exported {name}") } else { "The image could not be written.".into() };
                    controller::show_toast(&ui, &app.borrow(), &text, false);
                };
                render_to(&a, path, width, height, Box::new(done));
            }
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => {}
            DialogResult::Failed(message) => controller::show_toast(&ui, &a.borrow(), &message, false),
        }
    });
}

/// Sends `ExportImage` and calls `done(ok)` on the UI thread when `ImageExported` for `path`
/// arrives. If the viewport is not `Ready`, calls `done(false)` at once.
pub fn render_to(app: &Rc<RefCell<AppState>>, path: PathBuf, width: u32, height: u32, done: Box<dyn FnOnce(bool)>) {
    let mut a = app.borrow_mut();
    if !a.viewport_ready {
        drop(a);
        done(false);
        return;
    }
    a.pending_exports.push((path.clone(), done));
    a.send(ViewportRequest::ExportImage { path: path.clone(), width, height });
    drop(a);
    // A dead or stuck viewport never answers; without this, Save (which waits for the
    // thumbnail) shows "Saving…" forever. `finished` ignores a reply that comes later.
    // shortcut: keyed by path, so a second export to the same path within the timeout can be
    // failed early by the first one's timer; give exports an id if that ever matters.
    let weak = Rc::downgrade(app);
    slint::Timer::single_shot(EXPORT_TIMEOUT, move || {
        if let Some(app) = weak.upgrade() {
            finished(&app, &path, false);
        }
    });
}

/// Longer than a cold first render (shader compile) takes on a slow GPU.
const EXPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Routes `ImageExported` to its pending `done`.
pub fn finished(app: &Rc<RefCell<AppState>>, path: &Path, ok: bool) {
    let done = {
        let mut a = app.borrow_mut();
        let Some(i) = a.pending_exports.iter().position(|(p, _)| p == path) else { return };
        a.pending_exports.remove(i).1
    };
    done(ok);
}
