//! Callback wiring, the edit pipeline, undo/redo, selection, toasts and refresh (M1-SPEC §7.5).
//!
//! **Borrow rule.** A callback borrows the state, mutates it, collects follow-ups, drops the
//! borrow, and only then calls into Slint or sends viewport requests. A borrow is never held
//! across `invoke_from_event_loop`, a dialog, or a Slint call that can re-enter.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use lab_app::multi_select::{self, Sel};
use lab_app::{
    EditContext, EditError, EditOutcome, PreferenceChange, PreviewTarget, Session, corner_labels, edit, node_view,
    outline_preview, platform_view, preset_rows, project_detail, room_view, scene_rows, wall_labels, window_title,
};
use lab_core::glam::DVec2;
use lab_core::{
    ChangeSet, Command, CommandError, LengthUnit, NodeId, OpeningFix, Outline, OutlineCorner, SelectionTarget,
    WallDisplay, remove_nodes_command,
};
use lab_ui::AppWindow;
use lab_viewport::{DragUnit, FrameTarget, Tool, ViewMode, ViewportRequest};
use slint::{ComponentHandle, Model, SharedString};

use crate::app_state::{AppState, SheetKind};
use crate::files;
use crate::ui_models::{self, UiModels};

/// Wires every AppWindow callback except the viewport input ones (`bridge::connect_input`).
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    crate::wizard::connect(ui, app, models);
    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_field_committed(move |id, text| {
        let Some(ui) = w.upgrade() else { return false };
        on_field_committed(&ui, &a, &m, &id, &text)
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_field_edited(move |id, text| {
        let Some(ui) = w.upgrade() else { return };
        on_field_edited(&ui, &a, &m, &id, &text);
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_choice_selected(move |id, index| {
        let Some(ui) = w.upgrade() else { return };
        on_choice_selected(&ui, &a, &m, &id, index);
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_action(move |id| {
        let Some(ui) = w.upgrade() else { return };
        run_action(&ui, &a, &m, &id);
    });

    crate::import::connect(ui, app, models);
    crate::catalog_book::connect(ui, app);
    crate::catalog_book::startup_sync(ui);
    crate::palette::connect(ui, app, models);
    crate::settings_ui::connect(ui, app, models);

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_paste_corners(move |target, text| {
        let Some(ui) = w.upgrade() else { return SharedString::new() };
        on_paste_corners(&ui, &a, &m, &target, &text).into()
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_sheet_button(move |button| {
        let Some(ui) = w.upgrade() else { return };
        let kind = a.borrow().sheet;
        match kind {
            Some(SheetKind::Message) | None => close_sheet(&ui, &mut a.borrow_mut()),
            Some(SheetKind::DeleteBundle) => {
                let mut a = a.borrow_mut();
                close_sheet(&ui, &mut a);
                if button == 0 {
                    crate::library::delete_bundle(&ui, &mut a, &m);
                }
            }
            Some(SheetKind::AgentConfirm) => crate::agent::on_confirm(&ui, &a, &m, button == 0),
            Some(_) => files::handle_sheet_button(&ui, &a, &m, button),
        }
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_toast_action_clicked(move || {
        let Some(ui) = w.upgrade() else { return };
        let undo = std::mem::take(&mut a.borrow_mut().toast_undo);
        hide_toast(&ui);
        if undo {
            undo_redo(&ui, &a, &m, false);
        }
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_scene_row_clicked(move |kind, id, ctrl, shift| {
        let Some(ui) = w.upgrade() else { return };
        let Some(next) = ({
            let a = a.borrow();
            let prev = current_sel(&a.session);
            multi_select::scene_row_click(&a.session.doc, &prev, kind, id, ctrl, shift, || {
                (0..m.dock_rows.row_count()).filter_map(|i| m.dock_rows.row_data(i)).map(|r| (r.kind, r.id)).collect()
            })
        }) else {
            return;
        };
        select_sel(&ui, &a, &m, next);
    });

    // M9 E2: typed value during a drag; Enter applies it exactly and ends the drag.
    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_drag_value_key(move |key| {
        let Some(ui) = w.upgrade() else { return false };
        let mut text = ui.get_drag_value().to_string();
        match key.as_str() {
            "\n" | "\r" => {
                // Lengths are typed in the display unit; the drag takes mm.
                let value = if ui.get_drag_value_unit() == "°" {
                    text.parse::<f64>().ok()
                } else {
                    let units = a.borrow().units();
                    lab_core::units::parse_length(&text, units).ok()
                };
                if let Some(v) = value {
                    a.borrow().send(ViewportRequest::DragValue(v));
                    ui.set_drag_value_open(false);
                }
                return true;
            }
            "\u{1b}" => text.clear(),
            "\u{8}" => {
                text.pop();
            }
            k if k == "." || k == "-" || (k.len() == 1 && k.chars().all(|c| c.is_ascii_digit())) => text.push_str(k),
            _ => return false,
        }
        ui.set_drag_value(text.into());
        true
    });

    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_clear_selection(move || {
        let Some(ui) = w.upgrade() else { return };
        if a.borrow_mut().aim_mirror.take().is_some() {
            a.borrow().send(ViewportRequest::SetTool(Tool::Select));
            set_hint(&ui, "");
            return;
        }
        select(&ui, &a, &m, None);
    });

    let a = app.clone();
    ui.on_view_mode_requested(move |mode| {
        let mode = match mode {
            1 => ViewMode::Top,
            2 => ViewMode::Split,
            _ => ViewMode::Perspective,
        };
        a.borrow().send(ViewportRequest::SetViewMode(mode));
    });
    crate::view_cube::wire(ui, app);
    app.borrow().send(ViewportRequest::SetReduceMotion(reduce_motion()));
}

/// Windows "Show animations in Windows" off (`SPI_GETCLIENTAREAANIMATION` false), read once.
#[cfg(windows)]
fn reduce_motion() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut core::ffi::c_void, win_ini: u32) -> i32;
    }
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut on: i32 = 1;
    // SAFETY: the action writes one BOOL into `on`, which outlives the call.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(not(windows))]
fn reduce_motion() -> bool {
    false
}

/// Copies the whole state into the window: title, undo state, preferences, scene, inspector.
pub fn refresh_all(ui: &AppWindow, app: &AppState, models: &UiModels) {
    refresh_document(ui, app, models);
    refresh_inspector(ui, app, models);
    crate::overlay::refresh(ui, app);
    crate::beam_camera_ui::refresh(ui, app);
    crate::zone::refresh(ui, app);
    crate::beams::fill_recalculate(ui, app);
    // Select and Move: what dragging the selected stacked part moves.
    let tool = ui.get_tool();
    if matches!(tool, 0 | 1) && app.aim_mirror.is_none() {
        let hint = multi_select::stack_hint(&app.session.doc, &app.catalog, &current_sel(&app.session));
        set_hint(ui, hint.as_deref().unwrap_or(if tool == 1 { "Esc: back to Select" } else { "" }));
    }
    ui.set_busy(app.busy);
}

/// The isolate banner's platform name.
pub fn refresh_isolated(ui: &AppWindow, app: &AppState) {
    let name = app.isolated.and_then(|id| app.session.doc.platform(id)).map(|p| p.name.clone());
    let name = name.or(app.isolated_nodes.then(|| "Selection".to_string()));
    ui.set_isolated_name(name.unwrap_or_default().into());
}

/// Title, dirty state, notes, undo/redo, preferences and scene rows (everything but the inspector).
fn refresh_document(ui: &AppWindow, app: &AppState, models: &UiModels) {
    let session = &app.session;
    let title = session.title();
    let dirty = session.is_dirty();
    ui.set_window_title(window_title(&title, dirty).into());
    ui.set_project_name(title.into());
    ui.set_project_detail(project_detail(&session.doc).into());
    ui.set_dirty(dirty);
    let note = if !app.busy_note.is_empty() {
        app.busy_note.as_str()
    } else if session.recovered {
        "Recovered — not saved yet"
    } else if session.migrated_from.is_some() {
        "Converted from an older format"
    } else {
        ""
    };
    ui.set_document_note(note.into());
    refresh_isolated(ui, app);

    let history = &session.history;
    ui.set_can_undo(history.can_undo());
    ui.set_can_redo(history.can_redo());
    ui.set_undo_label(history.undo_label().map_or("Undo".into(), |l| format!("Undo {l}")).into());
    ui.set_redo_label(history.redo_label().map_or("Redo".into(), |l| format!("Redo {l}")).into());

    ui.set_display_unit(unit_index(app.units()));
    ui.set_wall_display(wall_index(app.settings.wall_display));
    ui.set_show_beams(app.settings.show_beams);
    ui.set_has_room(session.doc.room.walls);
    ui.set_show_builtin_parts(app.settings.show_builtin_parts);
    ui_models::fill_presets(models, preset_rows(app.units()));
    ui_models::fill_scene(models, scene_rows(&session.doc, session.selection, &session.extra, &app.scene_collapsed));
    crate::scene_dock::fill(app, models);
    crate::bottom_dock::fill(ui, app);
    crate::relations::fill(ui, &session.doc, session.selection);
    if ui.get_workspace() == 1 {
        crate::diagram::refresh(ui, app);
    }
}

/// Shows newly found or cleared collisions: marks in the parts list, the Problems list and the
/// selected part. The 3D view reports them a moment after the edit.
pub fn refresh_problems(ui: &AppWindow, app: &AppState, models: &UiModels) {
    crate::scene_dock::fill(app, models);
    crate::bottom_dock::fill(ui, app);
    if let Some(SelectionTarget::Node(id)) = app.session.selection {
        show_part_warning(ui, app, id);
    }
}

fn show_part_warning(ui: &AppWindow, app: &AppState, id: lab_core::NodeId) {
    let (warning, level) = crate::scene_dock::issue(app, id).unwrap_or_default();
    ui.set_part_warning(warning.into());
    ui.set_part_warning_level(level);
}

/// The inspector for the current selection, including every choice property.
fn refresh_inspector(ui: &AppWindow, app: &AppState, models: &UiModels) {
    let doc = &app.session.doc;
    let units = app.units();
    let kind = match app.session.selection {
        Some(SelectionTarget::Node(id)) => match doc.node(id) {
            Some(node) => {
                let holes = doc.root_platform(id).and_then(|p| doc.platform(p)).map(|p| app.holes_for(p));
                ui_models::fill_node(ui, models, node_view(doc, &app.catalog, node, holes.as_deref(), units));
                let category = app.catalog.get(&node.part).map_or(String::new(), |d| d.category.clone());
                ui.set_part_line(if category.is_empty() { node.part.clone() } else { format!("{} · {category}", node.part) }.into());
                show_part_warning(ui, app, id);
                ui.set_part_hidden(app.hidden.contains(&id));
                ui.set_part_locked(node.locked);
                ui_models::sync(&models.constraint_rows, crate::constrain::rows(node, units));
                crate::beams::fill(ui, app, models, id);
                // The 2D symbol list: only for catalog parts (a plain box has no symbol).
                let part = matches!(node.shape, lab_core::Shape::Part);
                let choices: Vec<slint::SharedString> = if part { lab_app::svg_symbols::symbol_choices().into_iter().map(Into::into).collect() } else { Vec::new() };
                ui.set_symbol_options(slint::ModelRc::new(slint::VecModel::from(choices)));
                // Where the part's symbol sits in that list (0 is Auto), set on every refresh.
                let picked = lab_app::svg_symbols::choice_name(node.symbol_2d.as_deref());
                let index = lab_app::svg_symbols::symbol_choices().iter().position(|c| *c == picked).unwrap_or(0);
                ui.set_symbol_index(index as i32);
                1
            }
            None => 0,
        },
        Some(SelectionTarget::Platform(id)) => match doc.platform(id) {
            Some(platform) => {
                let holes = app.holes_for(platform);
                ui_models::fill_platform(ui, models, platform_view(doc, platform, &holes, units));
                2
            }
            None => 0,
        },
        Some(SelectionTarget::Room) => {
            ui_models::fill_room(ui, models, room_view(doc, units));
            3
        }
        None => 0,
    };
    ui.set_selection_kind(kind);
}

/// Refreshes everything after a state change (updating the hole cache first).
pub(crate) fn refresh(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels) {
    app.borrow_mut().update_hole_cache();
    refresh_all(ui, &app.borrow(), models);
    if crate::bottom_dock::live(ui) {
        crate::parts_panel::refresh(ui, app);
    }
}

/// Replaces the open document: sends `LoadDocument` + `Frame(All)`, clears the selection, refreshes.
#[allow(dead_code)] // Used by the file flows (T6b).
pub fn replace_document(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, session: Session) {
    let snapshot = {
        let mut a = app.borrow_mut();
        a.session = session;
        a.doc_token += 1;
        a.dragging = false;
        a.drag_refusal_shown = false;
        a.aim_mirror = None;
        a.session.selection = None;
        a.session.extra.clear();
        a.hole_cache.clear();
        a.toast_undo = false;
        a.timers.autosave.stop();
        Box::new(a.session.doc.clone())
    };
    {
        let a = app.borrow();
        a.send(ViewportRequest::LoadDocument(snapshot));
        a.send(ViewportRequest::Select(None));
        a.send(ViewportRequest::SelectExtra(Vec::new()));
        a.send(ViewportRequest::Frame(FrameTarget::All));
    }
    crate::beams::opened(&mut app.borrow_mut());
    crate::agent::beams_project_closed(&app.borrow());
    ui.set_inspector_error("".into());
    ui.set_paste_target("".into());
    ui.set_beam_tip(Default::default());
    crate::compare_panel::clear(ui, app);
    crate::zone::stop(ui);
    set_hint(ui, "");
    app.borrow().send(ViewportRequest::SetTool(Tool::Select));
    refresh(ui, app, models);
}

/// M9 D. The tool step hint at the bottom centre of the viewport; empty hides it.
pub const FIRST_POINT_HINT: &str = "Click the first point (Esc: back to Select)";

/// Esc in the viewport with a tool active (two-stage): the first Esc cancels what the tool is
/// in the middle of and keeps the tool; with nothing in progress it returns to Select.
fn tool_escape(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let cancelled = match ui.get_tool() {
        3 if crate::measure::active() => {
            // Re-selecting the tool clears the measurement.
            run_action(ui, app, models, "tool.measure");
            true
        }
        4 => crate::constrain::escape(ui, app),
        crate::zone::TOOL => crate::zone::escape(ui, app),
        6 => crate::beam_camera_ui::escape(ui, &app.borrow()),
        _ => false,
    };
    if !cancelled {
        run_action(ui, app, models, "tool.select");
    }
}

pub fn set_hint(ui: &AppWindow, text: &str) {
    ui.set_tool_hint(text.into());
}

/// Shows a single-shot toast: 2.4 s, or 5 s with an Undo button. The caller sets
/// `AppState::toast_undo` to match `undo`.
/// M9 E2. A drag began: open the empty numeric field in the drag's unit.
pub fn on_drag_started(ui: &AppWindow, unit: DragUnit) {
    ui.set_drag_value("".into());
    ui.set_drag_value_unit(match unit {
        DragUnit::Mm if ui.get_display_unit() == unit_index(LengthUnit::Inch) => "in",
        DragUnit::Mm => "mm",
        DragUnit::Degrees => "°",
    }
    .into());
    ui.set_drag_value_open(true);
}

pub fn show_toast(ui: &AppWindow, app: &AppState, text: &str, undo: bool) {
    ui.set_toast(text.into());
    ui.set_toast_action(if undo { "Undo" } else { "" }.into());
    let ui_weak = ui.as_weak();
    let duration = Duration::from_millis(if undo { 5000 } else { 2400 });
    app.timers.toast.start(slint::TimerMode::SingleShot, duration, move || {
        if let Some(ui) = ui_weak.upgrade() {
            hide_toast(&ui);
        }
    });
}

fn hide_toast(ui: &AppWindow) {
    ui.set_toast("".into());
    ui.set_toast_action("".into());
}

/// Opens a modal sheet. `default` is the Return button, `destructive` is -1 for none.
#[allow(clippy::too_many_arguments)]
pub fn show_sheet(
    ui: &AppWindow,
    app: &mut AppState,
    kind: SheetKind,
    title: &str,
    message: &str,
    buttons: &[&str],
    default: i32,
    destructive: i32,
) {
    app.sheet = Some(kind);
    match ui_models::vec_model(&ui.get_sheet_buttons()) {
        Some(model) => ui_models::sync(model, buttons.iter().map(|b| SharedString::from(*b))),
        None => ui.set_sheet_buttons(slint::ModelRc::new(slint::VecModel::from(
            buttons.iter().map(|b| SharedString::from(*b)).collect::<Vec<_>>(),
        ))),
    }
    ui.set_sheet_title(title.into());
    ui.set_sheet_message(message.into());
    ui.set_sheet_default(default);
    ui.set_sheet_destructive(destructive);
    ui.set_sheet_open(true);
}

/// Closes the open sheet (any kind).
pub fn close_sheet(ui: &AppWindow, app: &mut AppState) {
    app.sheet = None;
    ui.set_sheet_open(false);
}

// ── Edit pipeline ──────────────────────────────────────────────────────────────────────────

fn on_field_committed(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str, text: &str) -> bool {
    if id.starts_with("cpanel.") {
        return crate::constrain::panel_field(ui, app, models, id, text);
    }
    if let Some(i) = id.strip_prefix("beamcam.rename.").and_then(|i| i.parse().ok()) {
        return crate::beam_camera_ui::rename(ui, app, models, i, text);
    }
    let outcome = {
        let a = app.borrow();
        if let Some((node, field)) = set_field(id) {
            let cx = EditContext { selection: Some(SelectionTarget::Node(node)), ..context(&a) };
            edit::node_field_edit(&cx, &a.catalog, field, text)
        } else if id.starts_with("beam.") {
            crate::beams::field_edit(&a, id, text)
        } else if id.starts_with("constraint.") {
            crate::constrain::field_edit(&a, id, text)
        } else if id.starts_with("node.") {
            edit::node_field_edit(&context(&a), &a.catalog, id, text)
        } else {
            edit::field_edit(&context(&a), id, text)
        }
    };
    apply_outcome(ui, app, models, id, outcome)
}

/// `set.<node id>:<node field>` (a Set row field) → (node, field).
fn set_field(id: &str) -> Option<(NodeId, &str)> {
    let (node, field) = id.strip_prefix("set.")?.split_once(':')?;
    Some((NodeId(node.parse().ok()?), field))
}

fn on_choice_selected(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str, index: i32) {
    let outcome = {
        let a = app.borrow();
        edit::choice_edit(&context(&a), id, index)
    };
    if !apply_outcome(ui, app, models, id, outcome) {
        return;
    }
    // Controlled choices (D22): the property must equal the document even when nothing
    // changed, so the thumb never stays where the user clicked unless the value moved there.
    refresh_all(ui, &app.borrow(), models);
}

pub(crate) fn run_action(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str) {
    if crate::diagram::edit_command(ui, app, models, id) {
        return;
    }
    match id {
        "edit.undo" => undo_redo(ui, app, models, false),
        "edit.redo" => undo_redo(ui, app, models, true),
        "view.frame_all" => {
            // In Top, F frames the selected platform (POLA-49).
            let a = app.borrow();
            let target = match a.session.selection {
                Some(SelectionTarget::Platform(id)) if ui.get_view_mode() == 1 => FrameTarget::Platform(id),
                _ => FrameTarget::All,
            };
            a.send(ViewportRequest::Frame(target));
        }
        "view.focus" => ui.set_focus_mode(!ui.get_focus_mode()),
        "view.beams" => {
            let settings = {
                let mut a = app.borrow_mut();
                a.settings.show_beams = !a.settings.show_beams;
                a.send(ViewportRequest::SetBeams(a.settings.show_beams));
                if a.settings.show_beams {
                    crate::beams::first_calculation(&mut a);
                }
                a.settings.clone()
            };
            ui.set_show_beams(settings.show_beams);
            if !settings.show_beams {
                ui.set_beam_tip(Default::default());
            }
            if let Err(error) = lab_file::save_settings(&settings) {
                eprintln!("settings not saved: {error}");
            }
        }
        "view.beams_recalc" => {
            let mut a = app.borrow_mut();
            a.beams_recalc_requested = true;
            crate::beams::recalculate(&mut a, None);
            crate::beams::fill_recalculate(ui, &a);
        }
        _ if id.starts_with("beam.recalc.") => {
            let result = crate::beams::recalculate_action(ui, &mut app.borrow_mut(), &id["beam.recalc.".len()..]);
            if let Err(why) = result {
                show_toast(ui, &app.borrow(), why, false);
            }
        }
        "library.show_builtin" => {
            let settings = {
                let mut a = app.borrow_mut();
                a.settings.show_builtin_parts = !a.settings.show_builtin_parts;
                crate::library::fill(&a, models);
                a.settings.clone()
            };
            ui.set_show_builtin_parts(settings.show_builtin_parts);
            if let Err(error) = lab_file::save_settings(&settings) {
                eprintln!("settings not saved: {error}");
            }
        }
        "library.open" => ui.set_library_open(!ui.get_library_open()),
        "library.save_bundle" => {
            let a = app.borrow();
            let selected = a.session.selected_nodes();
            crate::library::save_bundle_prompt(ui, &a, &selected);
        }
        "library.find" => {
            ui.set_library_open(true);
            ui.invoke_find_part();
        }
        "selection.delete" => {
            let outcome = {
                let a = app.borrow();
                let nodes = a.session.selected_nodes();
                if !nodes.is_empty() {
                    let command = remove_nodes_command(&a.session.doc, nodes);
                    let label = command.label(&a.session.doc);
                    Ok(EditOutcome::Command { command, label, select: None, fixes: Vec::new() })
                } else {
                    edit::action_edit(&context(&a), id)
                }
            };
            apply_outcome(ui, app, models, id, outcome);
        }
        "selection.lock" | "selection.unlock" => {
            let outcome = {
                let a = app.borrow();
                let on = id == "selection.lock";
                let nodes = a.session.selected_nodes();
                if !nodes.is_empty() {
                    let count = nodes.len();
                    let command = if count == 1 {
                        Command::SetSelectLock { target: SelectionTarget::Node(nodes[0]), on }
                    } else {
                        Command::Batch(
                            nodes
                                .into_iter()
                                .map(|n| Command::SetSelectLock { target: SelectionTarget::Node(n), on })
                                .collect(),
                        )
                    };
                    let label = if count == 1 {
                        command.label(&a.session.doc)
                    } else {
                        format!("{} {count} parts", if on { "Lock" } else { "Unlock" })
                    };
                    Ok(EditOutcome::Command { command, label, select: None, fixes: Vec::new() })
                } else if let Some(t @ SelectionTarget::Platform(_)) = a.session.selection {
                    let command = Command::SetSelectLock { target: t, on };
                    let label = command.label(&a.session.doc);
                    Ok(EditOutcome::Command { command, label, select: None, fixes: Vec::new() })
                } else {
                    Ok(EditOutcome::Nothing)
                }
            };
            apply_outcome(ui, app, models, id, outcome);
        }
        "beam.toggle" => {
            let outcome = crate::beams::toggle(&app.borrow());
            apply_outcome(ui, app, models, id, outcome);
        }
        "edit.aim_mirror" => {
            let (sel, first_extra, is_mirror, name) = {
                let a = app.borrow();
                let mirror = match a.session.selection {
                    Some(SelectionTarget::Node(id)) => Some(id),
                    _ => None,
                };
                let is_m = mirror.is_some_and(|id| crate::beams::is_mirror(&a, id));
                let name = mirror.and_then(|id| a.session.doc.node(id)).map(|n| n.name.clone()).unwrap_or_default();
                (mirror, a.session.extra.first().copied(), is_m, name)
            };
            if let (Some(mirror), Some(target)) = (sel, first_extra) {
                // Bound first: a borrow in the match head would live through the arms' borrow_mut.
                let aimed = crate::beams::aim_with_message(&app.borrow(), mirror, lab_app::aim::Target::Node(target));
                match aimed {
                    Ok((outcome, msg)) => {
                        if apply_outcome(ui, app, models, id, Ok(outcome)) {
                            app.borrow_mut().toast_undo = true;
                            show_toast(ui, &app.borrow(), &msg, true);
                        }
                    }
                    Err(e) => {
                        apply_outcome(ui, app, models, id, Err(e));
                    }
                }
            } else if let Some(mirror) = sel.filter(|_| is_mirror) {
                let mut a = app.borrow_mut();
                a.aim_mirror = Some(mirror);
                a.send(ViewportRequest::SetTool(Tool::AimMirror));
                set_hint(ui, &format!("Click an optic or table hole to aim {name} (Esc to cancel)"));
            } else {
                show_toast(ui, &app.borrow(), "Select a mirror first, then pick Aim Mirror.", false);
            }
        }
        "view.beam_profile" => crate::profile_panel::open(ui, app),
        "part.connectors" => {
            let a = app.borrow();
            let part = match a.session.selection {
                Some(SelectionTarget::Node(id)) => a.session.doc.node(id).map(|n| n.part.clone()),
                _ => None,
            };
            if let Some(part) = part {
                crate::wizard::open(ui, &a, &part);
            }
        }
        "view.parts_list" => crate::parts_panel::open(ui, app),
        "view.frame_selection" => app.borrow().send(ViewportRequest::Frame(FrameTarget::Selection)),
        "view.isolate" => {
            let app = app.borrow();
            let platform = match app.session.selection {
                Some(SelectionTarget::Platform(id)) => Some(id),
                Some(SelectionTarget::Node(id)) => app.session.doc.root_platform(id),
                _ => None,
            };
            if platform.is_some() {
                app.send(ViewportRequest::Isolate(platform));
            }
        }
        "view.theme.dark" | "view.theme.light" | "view.theme.contrast" => {
            let mode = match id {
                "view.theme.light" => lab_core::ThemeMode::Light,
                "view.theme.contrast" => lab_core::ThemeMode::HighContrast,
                _ => lab_core::ThemeMode::Dark,
            };
            crate::apply_theme(ui, mode);
            let settings = {
                let mut a = app.borrow_mut();
                a.settings.theme = mode;
                a.settings.clone()
            };
            if let Err(error) = lab_file::save_settings(&settings) {
                eprintln!("settings not saved: {error}");
            }
        }
        "view.show_all" => {
            let mut a = app.borrow_mut();
            a.hidden.clear();
            a.isolated_nodes = false;
            a.send(ViewportRequest::SetHidden(Vec::new()));
            a.send(ViewportRequest::IsolateNodes(None));
            a.send(ViewportRequest::Isolate(None));
            crate::scene_dock::fill(&a, models);
        }
        "view.part_box" => {
            // Opens the part box with the Constrain Components panel (POLA-147).
            run_action(ui, app, models, "tool.constrain");
        }
        "scene.show_mounts" => {
            let mut a = app.borrow_mut();
            a.show_mounts = !a.show_mounts;
            crate::scene_dock::fill(&a, models);
        }
        "view.hide" => {
            let mut a = app.borrow_mut();
            let nodes = a.session.selected_nodes();
            if nodes.is_empty() {
                a.hidden.clear();
            } else {
                let hide = nodes.iter().any(|n| !a.hidden.contains(n));
                for n in nodes {
                    if hide {
                        a.hidden.insert(n);
                    } else {
                        a.hidden.remove(&n);
                    }
                }
            }
            let ids = a.hidden.iter().copied().collect();
            a.send(ViewportRequest::SetHidden(ids));
            crate::scene_dock::fill(&a, models);
        }
        "view.isolate_selection" => {
            let nodes = app.borrow().session.selected_nodes();
            if nodes.is_empty() {
                return;
            }
            {
                let mut a = app.borrow_mut();
                a.isolated_nodes = true;
                a.send(ViewportRequest::IsolateNodes(Some(nodes)));
            }
            refresh_isolated(ui, &app.borrow());
        }
        "view.walls" => {
            let mut a = app.borrow_mut();
            a.walls_hidden = !a.walls_hidden;
            let display = if a.walls_hidden { WallDisplay::Hidden } else { a.settings.wall_display };
            a.send(ViewportRequest::SetWallDisplay(display));
        }
        "view.context_menu" => {
            let a = app.borrow();
            let (target, (w, h)) = (a.session.selection, a.viewport_size);
            // shortcut: opens at the viewport centre, not the node's projected origin; needs a projection query to the viewport.
            crate::context_menu::open(ui, &a, target, lab_viewport::Vec2::new(w as f32 / 2.0, h as f32 / 2.0));
        }
        "view.top" | "view.3d" => {
            let top = id == "view.top";
            ui.set_view_mode(i32::from(top));
            let mode = if top { ViewMode::Top } else { ViewMode::Perspective };
            app.borrow().send(ViewportRequest::SetViewMode(mode));
        }
        "platform.zone.add_rect" => crate::zone::start(ui, app, models, lab_viewport::ZoneKind::Rect),
        "platform.zone.add_circle" => crate::zone::start(ui, app, models, lab_viewport::ZoneKind::Round),
        "view.split" => {
            ui.set_view_mode(2);
            app.borrow().send(ViewportRequest::SetViewMode(ViewMode::Split));
        }
        "palette.open" => ui.set_palette_open(true),
        "workspace.layout" => crate::diagram::set_workspace(ui, app, false),
        "workspace.diagram" => crate::diagram::set_workspace(ui, app, true),
        id if id.starts_with("diagram.") => crate::diagram::ribbon(ui, app, models, &id["diagram.".len()..]),
        "app.settings" => crate::settings_ui::open(ui, &app.borrow()),
        "agent.panel" | "agent.stop" | "agent.resume" => crate::agent::panel_action(ui, app, id),
        "help.shortcuts" => {
            let rows = crate::actions::ACTIONS
                .iter()
                .filter(|a| !a.shortcut.is_empty())
                .map(|a| lab_ui::PaletteItem { id: a.id.into(), title: a.title.into(), group: a.group.into(), shortcut: a.shortcut.into() })
                .chain(NUDGE_KEYS.iter().map(|(title, keys)| lab_ui::PaletteItem {
                    id: "".into(),
                    title: (*title).into(),
                    group: "Edit".into(),
                    shortcut: (*keys).into(),
                }))
                .collect::<Vec<_>>();
            ui.set_shortcut_items(slint::ModelRc::new(slint::VecModel::from(rows)));
            ui.set_shortcuts_open(true);
        }
        "set.select_root" => {
            let root = match app.borrow().session.selection {
                Some(SelectionTarget::Node(id)) => lab_app::set_root(&app.borrow().session.doc, id),
                _ => return,
            };
            select(ui, app, models, Some(SelectionTarget::Node(root)));
        }
        id if id.starts_with("set.select.") => {
            if let Ok(n) = id["set.select.".len()..].parse() {
                select(ui, app, models, Some(SelectionTarget::Node(NodeId(n))));
            }
        }
        "inspector.dismiss_error" => {
            ui.set_inspector_error("".into());
            // Drops any live-preview state (corner tint, previewed outline).
            refresh_all(ui, &app.borrow(), models);
        }
        "import.step" => crate::import::choose_file(ui, app, models),
        "platform.import_dxf" => import_dxf_platform(ui, app, models),
        "import.url" => crate::import::choose_url(ui),
        "catalog.open" => crate::catalog_book::open(ui, &app.borrow()),
        id if id.starts_with("open.url:") => crate::catalog_book::open_url(&id["open.url:".len()..]),
        "help.changelog" => crate::update::show_whats_new(ui),
        "view.preflight" => crate::preflight_panel::open(ui, app),
        "view.panels_reset" => ui.global::<lab_ui::Docks>().invoke_reset(),
        "view.bottom_dock" => {
            ui.set_bottom_open(!ui.get_bottom_open());
            if ui.get_bottom_open() && ui.get_dock_h() <= 0.0 && !ui.get_focus_mode() {
                show_toast(ui, &app.borrow(), "The bottom panel has no tabs: drag one to the bottom edge.", false);
            }
            if ui.get_bottom_open() {
                crate::parts_panel::refresh(ui, app);
                crate::bottom_dock::fill(ui, &app.borrow());
            }
        }
        _ if id.starts_with("preflight.select.") => {
            if let Ok(i) = id["preflight.select.".len()..].parse() {
                crate::preflight_panel::select(ui, app, models, i);
            }
        }
        "help.about" => crate::update::show_about(ui),
        "agents.connect" => crate::settings_ui::connect_agents(ui, &app.borrow()),
        "app.check_updates" => crate::update::check_now(ui, app, true),
        "app.auto_updates" => {
            let on = crate::update::toggle_auto(app);
            show_toast(ui, &app.borrow(), if on { "Daily update checks on" } else { "Daily update checks off" }, false);
        }
        "update.show" => crate::update::show_update(ui),
        "update.install" => crate::update::install(ui),
        "update.cancel" => crate::update::cancel(ui),
        "bug.report" => crate::catalog_book::open_url(&format!(
            "https://github.com/narongrit1053/QOR-Quantum-Optics-Room/issues/new?body=LabSetup%20{}%0A%0AWhat%20happened%3A%0A",
            env!("CARGO_PKG_VERSION")
        )),
        "library.import_folder" => crate::import::choose_folder(ui),
        "import.step_insert" => crate::import::insert_dialog(ui, app, models),
        "paste.cancel" => ui.set_paste_target("".into()),
        "tool.escape" => tool_escape(ui, app, models),
        "beamcam.pin" => crate::beam_camera_ui::pin(ui, app, models, None),
        id if id.starts_with("profile.") => crate::profile_panel::action(ui, &app.borrow(), id),
        id if id.starts_with("beamcam.delete.") => {
            if let Ok(i) = id["beamcam.delete.".len()..].parse() {
                crate::beam_camera_ui::delete(ui, app, models, i);
            }
        }
        id if id.starts_with("beamcam.check.") => {
            if let Ok(i) = id["beamcam.check.".len()..].parse() {
                crate::beam_camera_ui::toggle_check(ui, &app.borrow(), i);
            }
        }
        "tool.select" | "tool.move" | "tool.rotate" | "tool.measure" | "tool.constrain" | "tool.beam_camera" => {
            let (index, tool) = match id {
                "tool.move" => (1, Tool::Move),
                "tool.rotate" => (2, Tool::Rotate),
                "tool.measure" => (3, Tool::Measure),
                "tool.constrain" => (4, Tool::Constrain),
                "tool.beam_camera" => (6, Tool::BeamCamera),
                _ => (0, Tool::Select),
            };
            ui.set_tool(index);
            app.borrow_mut().aim_mirror = None;
            // A tool's own hint is set below or by its reset.
            set_hint(ui, "");
            crate::constrain::reset(ui, app, models, tool == Tool::Constrain);
            crate::zone::stop(ui);
            crate::beam_camera_ui::reset(ui, &app.borrow());
            match tool {
                Tool::Measure => set_hint(ui, FIRST_POINT_HINT),
                Tool::BeamCamera => set_hint(ui, "Hover a beam to see its spot; click to pin (Esc: back to Select)"),
                Tool::Move | Tool::Rotate => set_hint(ui, "Esc: back to Select"),
                _ => {}
            }
            app.borrow().send(ViewportRequest::SetTool(tool));
        }
        "edit.group" => {
            let (command, label, sel) = {
                let a = app.borrow();
                let nodes = a.session.selected_nodes();
                let (command, group) = multi_select::make_group_command(&a.session.doc, &nodes);
                let label = command.label(&a.session.doc);
                let sel = Sel::from_nodes(&group.members);
                (command, label, sel)
            };
            if let Err(error) = execute_sel_raw(ui, app, models, command, label, Some(sel), Vec::new()) {
                show_toast(ui, &app.borrow(), &multi_select::group_error_message(&error), false);
            }
        }
        "edit.ungroup" => {
            let found = {
                let a = app.borrow();
                let doc = &a.session.doc;
                a.session
                    .selected_nodes()
                    .into_iter()
                    .find_map(|nid| doc.group_of(doc.chain_root(nid)).map(|g| (g.id, format!("Ungroup {}", g.name))))
            };
            if let Some((gid, label)) = found {
                execute(ui, app, models, id, Command::RemoveGroup(gid), label, None, Vec::new());
            }
        }
        "edit.copy" | "edit.cut" | "edit.paste" | "edit.duplicate" => {
            let (cut_cmd, pasted) = {
                let mut a = app.borrow_mut();
                let selected = a.session.selected_nodes();
                if id != "edit.paste" && selected.is_empty() {
                    return;
                }
                let copied = crate::clipboard::copy(&a.session.doc, &selected);
                if id == "edit.duplicate" {
                    (None, crate::clipboard::paste(&a.session.doc, &copied))
                } else if id == "edit.cut" {
                    let cut_roots = multi_select::chain_roots(&a.session.doc, &selected);
                    let cmd = remove_nodes_command(&a.session.doc, cut_roots);
                    a.clipboard = copied;
                    (Some(cmd), None)
                } else {
                    if id == "edit.copy" {
                        a.clipboard = copied;
                    }
                    (None, if id == "edit.paste" { crate::clipboard::paste(&a.session.doc, &a.clipboard) } else { None })
                }
            };
            if let Some(command) = cut_cmd {
                execute(ui, app, models, id, command, "Cut".into(), None, Vec::new());
            } else if let Some((command, roots)) = pasted {
                let label = if id == "edit.paste" { "Paste" } else { "Duplicate" };
                let sel = (!roots.is_empty()).then(|| Sel::from_nodes(&roots));
                execute_sel(ui, app, models, id, command, label.into(), sel, Vec::new());
            }
        }
        _ if id.starts_with("nudge.") || id == "tool.rotate_left" || id == "tool.rotate_right" || id == "edit.rotate_90" => {
            let how = match id {
                "edit.rotate_90" => crate::nudge::Nudge::Turn { degrees: 90.0 },
                "tool.rotate_left" => crate::nudge::Nudge::Turn { degrees: -15.0 },
                "tool.rotate_right" => crate::nudge::Nudge::Turn { degrees: 15.0 },
                _ => {
                    // "nudge.step:dx:dy" (holes) or "nudge.fine:dx:dy" (mm).
                    let mut parts = id["nudge.".len()..].split(':');
                    let kind = parts.next().unwrap_or("");
                    let mut d = || parts.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
                    let (dx, dy) = (d(), d());
                    if kind == "fine" {
                        crate::nudge::Nudge::Fine { dx: f64::from(dx), dy: f64::from(dy) }
                    } else {
                        crate::nudge::Nudge::Step { dx, dy }
                    }
                }
            };
            let nodes = if matches!(how, crate::nudge::Nudge::Turn { .. }) {
                match app.borrow().session.selection {
                    Some(SelectionTarget::Node(node)) => vec![node],
                    _ => return,
                }
            } else {
                let nodes = app.borrow().session.selected_nodes();
                if nodes.is_empty() {
                    return;
                }
                nodes
            };
            let label = if matches!(how, crate::nudge::Nudge::Turn { .. }) { "Rotate" } else { "Nudge" };
            let result = crate::nudge::nudge(&app.borrow().session.doc, &nodes, how);
            match result {
                Ok(Some(command)) => {
                    execute(ui, app, models, id, command, label.into(), None, Vec::new());
                }
                Ok(None) => {}
                Err(error) => {
                    let text = match error {
                        crate::nudge::NudgeError::Locked => "Part is locked",
                        crate::nudge::NudgeError::Jointed => "Part is jointed; move it through its joint",
                        crate::nudge::NudgeError::NoHole => "No hole there",
                        crate::nudge::NudgeError::MixedParents => "Can't move parts on different platforms together",
                    };
                    show_toast(ui, &app.borrow(), text, false);
                }
            }
        }
        _ if id.starts_with("file.") => files::handle_file_action(ui, app, models, id),
        "tool.ground" => crate::constrain::ground(ui, app, models),
        _ if id.starts_with("cpanel.") => crate::constrain::panel_action(ui, app, models, id),
        _ if id.starts_with("relation.") => crate::relations::run(ui, app, models, id),
        _ if id.starts_with("constraint.") => {
            let outcome = crate::constrain::action_edit(&app.borrow(), id);
            apply_outcome(ui, app, models, id, outcome);
        }
        _ => {
            let outcome = {
                let a = app.borrow();
                edit::action_edit(&context(&a), id)
            };
            apply_outcome(ui, app, models, id, outcome);
        }
    }
}

fn context(a: &AppState) -> EditContext<'_> {
    EditContext { doc: &a.session.doc, selection: a.session.selection, units: a.units() }
}

/// Applies an edit outcome. Returns `false` when it was refused (the field keeps its text).
fn apply_outcome(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    id: &str,
    outcome: Result<EditOutcome, EditError>,
) -> bool {
    match outcome {
        Err(error) => {
            refuse(ui, app, models, id, &error.to_string(), lab_app::invalid_row(&error));
            false
        }
        Ok(EditOutcome::Nothing) => true,
        Ok(EditOutcome::Preference(change)) => {
            apply_preference(ui, app, models, change);
            true
        }
        Ok(EditOutcome::OpenPaste(target)) => {
            ui.set_paste_target(target.into());
            true
        }
        Ok(EditOutcome::Command { command, label, select, fixes }) => {
            execute(ui, app, models, id, command, label, select, fixes)
        }
    }
}

/// Shows a refusal: the banner, the inspector refreshed to the document (choices included),
/// and the offending corner row tinted for corner edits.
fn refuse(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels, id: &str, message: &str, row: Option<usize>) {
    refresh_all(ui, &app.borrow(), models);
    ui.set_inspector_error(message.into());
    let row = row.map_or(-1, |r| r as i32);
    if id.starts_with("platform.corner") {
        ui.set_platform_corner_invalid(row);
    } else if id.starts_with("room.corner") {
        ui.set_room_corner_invalid(row);
    }
}

/// Arrow-key nudge rows for the shortcut sheet (they are not palette actions).
const NUDGE_KEYS: [(&str, &str); 9] = [
    ("Nudge selection one hole", "Arrows"),
    ("Nudge selection 5 mm", "Shift+Arrows"),
    ("Nudge selection 1 mm", "Alt+Arrows"),
    ("2D Diagram: select all", "Ctrl+A"),
    ("2D Diagram: select several", "Drag on empty paper"),
    ("2D Diagram: add to or take from the selection", "Ctrl+Click"),
    ("2D Diagram: draw or resize with equal sides, or in 45° steps", "Ctrl+Drag"),
    ("2D Diagram: draw or resize around the centre", "Shift+Drag"),
    ("2D Diagram: move the page", "Right or middle drag"),
];

fn apply_preference(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels, change: PreferenceChange) {
    let (settings, walls) = {
        let mut a = app.borrow_mut();
        let walls = match change {
            PreferenceChange::Units(unit) => {
                a.settings.display_unit = unit;
                crate::measure::refresh(ui, unit);
                None
            }
            PreferenceChange::Walls(display) => {
                a.settings.wall_display = display;
                Some(display)
            }
        };
        (a.settings.clone(), walls)
    };
    if let Some(display) = walls {
        app.borrow().send(ViewportRequest::SetWallDisplay(display));
    }
    if let Err(error) = lab_file::save_settings(&settings) {
        eprintln!("settings not saved: {error}");
    }
    refresh_all(ui, &app.borrow(), models);
}

/// Runs a command through the history (edit flow step 5).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    id: &str,
    command: Command,
    label: String,
    select: Option<SelectionTarget>,
    fixes: Vec<OpeningFix>,
) -> bool {
    let sel = select.map(|t| Sel { primary: Some(t), extra: Vec::new() });
    execute_sel(ui, app, models, id, command, label, sel, fixes)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_sel(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    id: &str,
    command: Command,
    label: String,
    select: Option<Sel>,
    fixes: Vec<OpeningFix>,
) -> bool {
    match execute_sel_raw(ui, app, models, command, label, select, fixes) {
        Ok(()) => true,
        Err(error) => {
            refuse(ui, app, models, id, &error.to_string(), None);
            false
        }
    }
}

fn execute_sel_raw(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    command: Command,
    label: String,
    select: Option<Sel>,
    fixes: Vec<OpeningFix>,
) -> Result<(), CommandError> {
    let result = {
        let mut a = app.borrow_mut();
        // Captured before the command removes it, for the toast.
        let removed_platform = match &command {
            Command::RemovePlatform(pid) => Some(*pid),
            Command::Batch(cmds) => cmds.iter().find_map(|c| match c {
                Command::RemovePlatform(pid) => Some(*pid),
                _ => None,
            }),
            _ => None,
        };
        let deleted = removed_platform.and_then(|pid| {
            a.session.doc.platform(pid).map(|p| (p.name.clone(), a.session.doc.nodes_on(pid).count()))
        });
        let before = current_sel(&a.session);
        let select_requested = select.is_some();
        let old = a.session.doc.clone();
        match a.session.execute(command, Some(label)) {
            Ok(changes) => {
                crate::beams::edited(&mut a, &old, true);
                if let Some(sel) = select {
                    let norm = normalize_sel(&a.session.doc, sel);
                    if norm.primary.is_some() {
                        a.session.selection = norm.primary;
                        a.session.extra = norm.extra;
                    }
                }
                a.session.fix_selection();
                let after = current_sel(&a.session);
                let snapshot = (!changes.is_empty()).then(|| Box::new(a.session.doc.clone()));
                let toast = toast_for(&fixes, deleted);
                a.toast_undo = toast.is_some();
                Ok((snapshot, changes, (after != before || select_requested).then_some(after), toast))
            }
            Err(error) => Err(error),
        }
    };
    let (snapshot, changes, selection, toast) = result?;
    ui.set_inspector_error("".into());
    {
        let a = app.borrow();
        if let Some(snapshot) = snapshot {
            a.send(ViewportRequest::ApplyChanges { snapshot, changes });
        }
        // Send selection after ApplyChanges so the viewport filters extras against the new snapshot.
        if let Some(sel) = selection {
            a.send(ViewportRequest::Select(sel.primary));
            a.send(ViewportRequest::SelectExtra(sel.extra));
        }
    }
    refresh(ui, app, models);
    if let Some(text) = toast {
        show_toast(ui, &app.borrow(), &text, true);
    }
    files::arm_autosave(app);
    Ok(())
}

/// The Undo toast for door refits or a platform deletion, if any.
fn toast_for(fixes: &[OpeningFix], deleted: Option<(String, usize)>) -> Option<String> {
    if let Some((name, parts)) = deleted {
        return Some(match parts {
            0 => format!("Deleted {name}"),
            1 => format!("Deleted {name} and 1 part"),
            n => format!("Deleted {name} and {n} parts"),
        });
    }
    let text = fixes
        .iter()
        .map(|fix| match fix {
            OpeningFix::Moved { name, wall, .. } => format!("Moved {name} to fit Wall {}", wall + 1),
            OpeningFix::Removed { name, .. } => format!("Removed {name}, which no longer fits"),
        })
        .collect::<Vec<_>>();
    (!text.is_empty()).then(|| text.join(" · "))
}

pub(crate) fn undo_redo(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, redo: bool) {
    let outcome = {
        let mut a = app.borrow_mut();
        let history = &a.session.history;
        let label = if redo { history.redo_label() } else { history.undo_label() }.map(str::to_owned);
        let before = current_sel(&a.session);
        let old = a.session.doc.clone();
        let result = if redo { a.session.redo() } else { a.session.undo() };
        match result {
            None => return,
            Some(Ok(changes)) => {
                crate::beams::edited(&mut a, &old, false);
                if let Some(target) = changes.single_target()
                    && Some(target) != a.session.selection
                    && target.exists_in(&a.session.doc)
                {
                    a.session.selection = Some(target);
                    a.session.extra.clear();
                }
                a.session.fix_selection();
                let after = current_sel(&a.session);
                a.toast_undo = false;
                Ok((Box::new(a.session.doc.clone()), changes, (after != before).then_some(after), label))
            }
            Some(Err(error)) => {
                // The document is whatever the failed step left; drop the history and resync.
                a.session.history.clear();
                a.session.fix_selection();
                Err((Box::new(a.session.doc.clone()), error))
            }
        }
    };
    match outcome {
        Ok((snapshot, changes, selection, label)) => {
            ui.set_inspector_error("".into());
            {
                let a = app.borrow();
                send_changes(&a, snapshot, changes);
                if let Some(sel) = selection {
                    a.send(ViewportRequest::Select(sel.primary));
                    a.send(ViewportRequest::SelectExtra(sel.extra));
                }
            }
            refresh(ui, app, models);
            let text = match (redo, label) {
                (false, Some(l)) => format!("Undid: {l}"),
                (true, Some(l)) => format!("Redid: {l}"),
                (false, None) => "Undid".into(),
                (true, None) => "Redid".into(),
            };
            show_toast(ui, &app.borrow(), &text, false);
            files::arm_autosave(app);
        }
        Err((snapshot, error)) => {
            eprintln!("history failure: {error}");
            app.borrow().send(ViewportRequest::LoadDocument(snapshot));
            crate::beams::mark_out_of_date(&mut app.borrow_mut());
            refresh(ui, app, models);
            show_sheet(
                ui,
                &mut app.borrow_mut(),
                SheetKind::Message,
                "Undo history was reset",
                "Undo history was reset because of an internal error.",
                &["OK"],
                0,
                -1,
            );
            files::arm_autosave(app);
        }
    }
}

fn send_changes(a: &AppState, snapshot: Box<lab_core::Document>, changes: ChangeSet) {
    if !changes.is_empty() {
        a.send(ViewportRequest::ApplyChanges { snapshot, changes });
    }
}

// ── Live preview and paste ─────────────────────────────────────────────────────────────────

/// Live preview of a corner or zone cell: only the preview, its labels, the row tint and the
/// banner change. No command is issued; the 3D view updates on commit.
fn on_field_edited(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str, text: &str) {
    if !(id.contains(".corner.") || id.contains(".zone.")) {
        return;
    }
    let preview = {
        let a = app.borrow();
        edit::preview_edit(&context(&a), id, text)
    };
    let room = id.starts_with("room.");
    match preview {
        Ok(PreviewTarget::Platform(platform)) => {
            let flat = platform.outline_path().map(|f| f.points).unwrap_or_default();
            let zones = platform.hole_grid.as_ref().map(|g| g.exclusions.as_slice()).unwrap_or(&[]);
            let preview = outline_preview(&flat, zones, &[]);
            let corners: Vec<DVec2> = platform.outline.corners().iter().map(|c| c.point).collect();
            let labels = corner_labels(&corners, &preview);
            ui_models::fill_platform_preview(ui, models, preview, labels);
            ui.set_platform_corner_invalid(-1);
            ui.set_inspector_error("".into());
        }
        Ok(PreviewTarget::Room(new_room)) => {
            let preview = outline_preview(&new_room.outline, &[], &[]);
            let mut labels = corner_labels(&new_room.outline, &preview);
            labels.extend(wall_labels(&new_room, &preview));
            ui_models::fill_room_preview(ui, models, preview, labels);
            ui.set_room_corner_invalid(-1);
            ui.set_inspector_error("".into());
        }
        Err((error, row)) => {
            ui.set_inspector_error(error.to_string().into());
            if id.contains(".corner.") {
                let row = row.map_or(-1, |r| r as i32);
                if room {
                    ui.set_room_corner_invalid(row);
                } else {
                    ui.set_platform_corner_invalid(row);
                }
            }
        }
    }
}

/// Applies pasted corners to the selected platform (converted to Custom) or the room.
/// Returns "" when applied (the sheet closes) or the error text (the sheet stays open).
fn on_paste_corners(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, target: &str, text: &str) -> String {
    let built = {
        let a = app.borrow();
        build_paste(&a, target, text)
    };
    let (command, label, fixes) = match built {
        Ok(built) => built,
        Err(message) => return message,
    };
    if execute(ui, app, models, &format!("{target}.corners.paste"), command, label, None, fixes) {
        ui.set_paste_target("".into());
        String::new()
    } else {
        // `refuse` showed the reason in the inspector banner; repeat it in the sheet.
        ui.get_inspector_error().to_string()
    }
}

fn build_paste(a: &AppState, target: &str, text: &str) -> Result<(Command, String, Vec<OpeningFix>), String> {
    let doc = &a.session.doc;
    let units: LengthUnit = a.units();
    match target {
        "platform" => {
            let Some(SelectionTarget::Platform(id)) = a.session.selection else {
                return Err(EditError::Stale.to_string());
            };
            let platform = doc.platform(id).ok_or_else(|| EditError::Stale.to_string())?;
            let corners: Vec<OutlineCorner> = edit::parse_pasted_corners(text, units, true)?;
            let mut new = platform.clone();
            new.outline = Outline::Polygon { corners };
            new.validate().map_err(|e| e.to_string())?;
            Ok((Command::UpdatePlatform { platform: Box::new(new) }, "Paste Corners".into(), Vec::new()))
        }
        "room" => {
            let corners = edit::parse_pasted_corners(text, units, false)?;
            let points: Vec<DVec2> = corners.iter().map(|c| c.point).collect();
            let mut room = doc.room.clone();
            room.outline = points;
            let fixes = room.refit_openings();
            room.validate().map_err(|e| e.to_string())?;
            Ok((Command::SetRoom(Box::new(room)), "Paste Corners".into(), fixes))
        }
        _ => Err(format!("Unknown paste target {target}")),
    }
}

// ── Selection ──────────────────────────────────────────────────────────────────────────────

fn current_sel(session: &Session) -> Sel {
    Sel { primary: session.selection, extra: session.extra.clone() }
}

fn normalize_sel(doc: &lab_core::Document, sel: Sel) -> Sel {
    let primary = sel.primary.filter(|t| t.exists_in(doc));
    let Some(SelectionTarget::Node(pid)) = primary else {
        return Sel { primary, extra: Vec::new() };
    };
    let mut extra = Vec::new();
    for id in sel.extra {
        if id != pid && doc.node(id).is_some() && !extra.contains(&id) {
            extra.push(id);
        }
    }
    Sel { primary, extra }
}

/// Stores `sel` (clearing extras whenever the primary is not a node) and syncs both primary and
/// extras to the viewport. Returns true if the stored selection changed.
pub(crate) fn store_sel(a: &mut AppState, sel: Sel) -> bool {
    let before = current_sel(&a.session);
    let next = normalize_sel(&a.session.doc, sel);
    a.session.selection = next.primary;
    a.session.extra = next.extra.clone();
    a.send(ViewportRequest::Select(next.primary));
    a.send(ViewportRequest::SelectExtra(next.extra));
    before != current_sel(&a.session)
}

/// Selection set from the UI (scene row click, clear, folder actions): stored locally, sent, refreshed.
pub(crate) fn select_sel(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels, sel: Sel) {
    // Selecting anything but the zoned table ends zone edit (and its fading).
    if crate::zone::active().is_some_and(|pid| sel.primary != Some(SelectionTarget::Platform(pid))) {
        let tool = Tool::Select;
        ui.set_tool(0);
        crate::zone::stop(ui);
        set_hint(ui, "");
        app.borrow().send(ViewportRequest::SetTool(tool));
    }
    let changed = store_sel(&mut app.borrow_mut(), sel);
    if changed {
        ui.set_inspector_error("".into());
    }
    refresh(ui, app, models);
}

fn select(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels, target: Option<SelectionTarget>) {
    select_sel(ui, app, models, Sel { primary: target, extra: Vec::new() });
}

/// `ViewportEvent::SelectionChanged`: validated against the document, passed through group click rules.
pub fn on_viewport_selection(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &UiModels,
    target: Option<SelectionTarget>,
) {
    let changed = {
        let mut a = app.borrow_mut();
        if let Some(t) = target
            && !t.exists_in(&a.session.doc)
        {
            let cur = current_sel(&a.session);
            store_sel(&mut a, cur);
            return;
        }
        let prev = current_sel(&a.session);
        let next = multi_select::click(&a.session.doc, &prev, target);
        store_sel(&mut a, next)
    };
    if !changed {
        return;
    }
    ui.set_inspector_error("".into());
    refresh(ui, app, models);
}

/// `ViewportEvent::StackSelected`: Alt+click, or a second click, on a stacked part.
pub fn on_viewport_stack(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &UiModels, node: NodeId) {
    let changed = {
        let mut a = app.borrow_mut();
        if a.session.doc.node(node).is_none() {
            return;
        }
        let next = multi_select::stack(&a.session.doc, node);
        store_sel(&mut a, next)
    };
    if changed {
        ui.set_inspector_error("".into());
        refresh(ui, app, models);
    }
}

/// `ViewportEvent::BeamHover`: the beam's height above the table beside the pointer.
pub fn on_beam_hover(ui: &AppWindow, app: &Rc<RefCell<AppState>>, hit: Option<(lab_core::glam::DVec3, lab_viewport::Vec2)>) {
    let app = app.borrow();
    // The Beam Camera panel shows the beam instead.
    let tip = hit.filter(|_| ui.get_tool() != 6).and_then(|(at, pos)| {
        let (height, table) = lab_app::profile::beam_height(&app.session.doc, &app.beams, at)?;
        let pos = pos / ui.window().scale_factor();
        let text = format!("Beam {} above {table}", lab_core::units::format_length_with_unit(height, app.units()));
        Some(lab_ui::OverlayItem { x: pos.x, y: pos.y, text: text.into(), commands: "".into() })
    });
    ui.set_beam_tip(tip.unwrap_or_default());
}

/// `ViewportEvent::AimTarget`: finishes Aim Mirror after picking an optic or hole in the viewport.
pub fn on_aim_target(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    node: Option<NodeId>,
    point: Option<lab_core::glam::DVec3>,
) {
    let mirror = app.borrow_mut().aim_mirror.take();
    app.borrow().send(ViewportRequest::SetTool(Tool::Select));
    set_hint(ui, "");
    let Some(mirror) = mirror else { return };
    let target = match (node, point) {
        (Some(id), _) => lab_app::aim::Target::Node(id),
        (None, Some(p)) => lab_app::aim::Target::Point(p),
        (None, None) => return,
    };
    // Bound first: a borrow in the match head would live through the arms' borrow_mut.
    let aimed = crate::beams::aim_with_message(&app.borrow(), mirror, target);
    match aimed {
        Ok((outcome, msg)) => {
            if apply_outcome(ui, app, models, "edit.aim_mirror", Ok(outcome)) {
                app.borrow_mut().toast_undo = true;
                show_toast(ui, &app.borrow(), &msg, true);
            }
        }
        Err(e) => show_toast(ui, &app.borrow(), &e.to_string(), false),
    }
}

/// `ViewportEvent::SelectionToggled`: Ctrl+click in the viewport.
pub fn on_viewport_toggle(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &UiModels,
    target: SelectionTarget,
) {
    let changed = {
        let mut a = app.borrow_mut();
        if !target.exists_in(&a.session.doc) {
            return;
        }
        let prev = current_sel(&a.session);
        let next = match target {
            SelectionTarget::Node(id) => multi_select::toggle(&prev, id),
            _ => Sel { primary: Some(target), extra: Vec::new() },
        };
        store_sel(&mut a, next)
    };
    if !changed {
        return;
    }
    ui.set_inspector_error("".into());
    refresh(ui, app, models);
}

/// `ViewportEvent::ContextMenu`: right-click on a selected node keeps the multi-selection;
/// right-click outside clears stale extras before opening the menu.
pub fn on_viewport_context_menu(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &UiModels,
    target: Option<SelectionTarget>,
    pos: lab_viewport::Vec2,
) {
    let (valid, changed) = {
        let mut a = app.borrow_mut();
        let valid = target.filter(|t| t.exists_in(&a.session.doc));
        let prev = current_sel(&a.session);
        let next = multi_select::right_click(&a.session.doc, &prev, valid);
        (valid, store_sel(&mut a, next))
    };
    if changed {
        ui.set_inspector_error("".into());
        refresh(ui, app, models);
    }
    crate::context_menu::open(ui, &app.borrow(), valid, pos);
}

fn unit_index(unit: LengthUnit) -> i32 {
    match unit {
        LengthUnit::Millimetre => 0,
        LengthUnit::Inch => 1,
    }
}

fn wall_index(display: WallDisplay) -> i32 {
    match display {
        WallDisplay::Auto => 0,
        WallDisplay::Always => 1,
        WallDisplay::Hidden => 2,
    }
}

fn import_dxf_platform(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    use crate::dialogs::{self, DialogKind, DialogResult};
    let initial_dir = files::initial_dir(&app.borrow());
    let (ui_weak, app, models) = (ui.as_weak(), app.clone(), models.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::OpenDxf, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let path = match result {
            DialogResult::Chosen(p) => p,
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => return,
            DialogResult::Failed(message) => {
                show_toast(&ui, &app.borrow(), &message, false);
                return;
            }
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                show_toast(&ui, &app.borrow(), &format!("Couldn't read DXF: {e}"), false);
                return;
            }
        };
        let imported = match lab_app::dxf::parse(&text) {
            Ok(imp) => imp,
            Err(e) => {
                show_toast(&ui, &app.borrow(), &e, false);
                return;
            }
        };
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (command, pid) = {
            let a = app.borrow();
            let cmd = lab_app::dxf::add_platform(&a.session.doc, &imported, &stem);
            let pid = match &cmd {
                Command::AddPlatform { platform, .. } => platform.id,
                _ => return,
            };
            (cmd, pid)
        };
        let zones = imported.zones.len();
        let note = imported.notes.first().map(|n| format!(" ({n})")).unwrap_or_default();
        let msg = if zones == 0 {
            format!("Imported DXF platform ({:.0} × {:.0} mm){note}", imported.size.x, imported.size.y)
        } else {
            format!("Imported DXF platform ({:.0} × {:.0} mm, {zones} cut-out(s)){note}", imported.size.x, imported.size.y)
        };
        if execute(&ui, &app, &models, "platform.import_dxf", command, "Import DXF Platform".into(), Some(SelectionTarget::Platform(pid)), Vec::new()) {
            app.borrow().send(ViewportRequest::Frame(FrameTarget::Selection));
            app.borrow_mut().toast_undo = true;
            show_toast(&ui, &app.borrow(), &msg, true);
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A headless window and the demo project, wired like `main`.
    pub(crate) fn demo_app() -> (AppWindow, Rc<RefCell<AppState>>, Rc<UiModels>) {
        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        let models = UiModels::install(&ui);
        let session = lab_app::Session::new_clean(lab_core::sample::demo_document(), None);
        let mut state = AppState::new(session, lab_file::Settings::default());
        state.catalog = std::sync::Arc::new(lab_catalog::Catalog::load_builtin().0);
        crate::beams::calculate_now(&mut state, None);
        (ui, Rc::new(RefCell::new(state)), models)
    }

    fn node(app: &Rc<RefCell<AppState>>, name: &str) -> NodeId {
        app.borrow().session.doc.nodes.iter().find(|n| n.name.starts_with(name) && !n.name.contains('·')).unwrap().id
    }

    /// Moves the stack of `id` outside the undo history and retraces.
    fn place(app: &Rc<RefCell<AppState>>, id: NodeId, lift: f64, turn: f64) {
        let mut a = app.borrow_mut();
        let root = lab_app::set_root(&a.session.doc, id);
        let n = a.session.doc.node(root).unwrap().clone();
        let position = n.position + lab_core::glam::DVec3::Z * lift;
        let rotation = lab_core::glam::DQuat::from_rotation_z(turn) * n.rotation;
        lab_core::History::default().execute(&mut a.session.doc, Command::SetPlacement { id: root, position, rotation }).unwrap();
        crate::beams::calculate_now(&mut a, None);
    }

    /// Regression: a successful aim kept `app.borrow()` alive in the match head while the
    /// Ok arm called `borrow_mut`, so every aim closed the app ("RefCell already borrowed").
    /// Collisions arrive a moment after an edit: the lists and the selected part show them then,
    /// and stop showing them when they are gone.
    #[test]
    fn collisions_show_up_and_go_away_without_another_edit() {
        let (ui, app, models) = demo_app();
        let ids: Vec<_> = ["M1", "M2"].map(|name| app.borrow().session.doc.nodes.iter().find(|n| n.name == name).unwrap().id).to_vec();
        app.borrow_mut().session.selection = Some(SelectionTarget::Node(ids[0]));
        ui.set_bottom_open(true);
        refresh(&ui, &app, &models);
        let seen = || (ui.get_part_warning().to_string(), ui.get_preflight_rows().iter().filter(|r| r.kind == "Collision").count());
        let before = seen();
        assert_eq!(before.1, 0);
        app.borrow_mut().collisions = vec![(ids[0], ids[1])];
        refresh_problems(&ui, &app.borrow(), &models);
        assert_eq!(seen(), ("Collision".to_string(), 1));
        app.borrow_mut().collisions.clear();
        refresh_problems(&ui, &app.borrow(), &models);
        assert_eq!(seen(), before);
    }

    #[test]
    fn aim_mirror_by_picking_a_target_turns_the_mirror() {
        let (ui, app, models) = demo_app();
        let (m1, m2) = (node(&app, "M1"), node(&app, "M2"));
        place(&app, m1, 0.0, 0.05);
        app.borrow_mut().aim_mirror = Some(m1);
        on_aim_target(&ui, &app, &models, Some(m2), None);
        assert!(app.borrow().session.history.can_undo(), "the aim is one undo step");
        assert!(ui.get_toast().starts_with("Turned M1"), "{}", ui.get_toast());
    }

    /// Frozen beams: aiming works on the setup as it is now and leaves the shown beams alone.
    #[test]
    fn aim_mirror_after_a_move_uses_the_beam_as_it_is_now() {
        let (ui, app, models) = demo_app();
        let (m1, m2) = (node(&app, "M1"), node(&app, "M2"));
        let shown = app.borrow().beams.clone();
        let command = {
            let a = app.borrow();
            let n = a.session.doc.node(lab_app::set_root(&a.session.doc, m1)).unwrap();
            // Down the beam and turned: its old hit point and angle are both wrong now.
            Command::SetPlacement { id: n.id, position: n.position, rotation: lab_core::glam::DQuat::from_rotation_z(0.2) * n.rotation }
        };
        assert!(execute(&ui, &app, &models, "test", command, "Turn".into(), None, Vec::new()));
        assert!(ui.get_beams_stale() && ui.get_beams_note() == "Beams out of date");
        app.borrow_mut().aim_mirror = Some(m1);
        on_aim_target(&ui, &app, &models, Some(m2), None);
        assert!(ui.get_toast().starts_with("Turned M1"), "{}", ui.get_toast());
        let a = app.borrow();
        assert_eq!(a.beams, shown);
        let now = lab_optics::trace_document(&a.session.doc, &|p| a.catalog.get(p).cloned());
        let hit = |n: NodeId| now.segments.iter().position(|s| s.hit.as_ref().is_some_and(|h| h.0 == n)).unwrap();
        assert_eq!(hit(m2), hit(m1) + 1, "the beam from M1 lands on M2");
    }

    #[test]
    fn aim_mirror_from_the_ribbon_with_two_picks_turns_the_mirror() {
        let (ui, app, models) = demo_app();
        let (m1, m2) = (node(&app, "M1"), node(&app, "M2"));
        place(&app, m1, 0.0, 0.05);
        {
            let mut a = app.borrow_mut();
            a.session.selection = Some(SelectionTarget::Node(m1));
            a.session.extra = vec![m2];
        }
        run_action(&ui, &app, &models, "edit.aim_mirror");
        assert!(app.borrow().session.history.can_undo());
        assert!(ui.get_toast().starts_with("Turned M1"), "{}", ui.get_toast());
    }

    #[test]
    fn aim_mirror_without_a_beam_says_so_and_changes_nothing() {
        let (ui, app, models) = demo_app();
        let (m1, m2) = (node(&app, "M1"), node(&app, "M2"));
        place(&app, m2, 1000.0, 0.0); // far above the beam
        app.borrow_mut().aim_mirror = Some(m2);
        on_aim_target(&ui, &app, &models, Some(m1), None);
        assert!(!app.borrow().session.history.can_undo());
        assert_eq!(ui.get_toast(), "No beam reaches M2.");
    }
}
