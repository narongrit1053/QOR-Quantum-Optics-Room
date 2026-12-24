//! The 2D Diagram workspace (Ctrl+2): the top-view drawing of the SVG export as an editable page.
//! It reuses the export panel's [`SvgEditor`]; every finished edit (a button, a drag) is stored in
//! the project at once as `svg_export` (one undo step each), so the GUI and CLI exports, undo and
//! saving all see the diagram. The 3D layout is never changed by the diagram.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::multi_select::Sel;
use lab_app::svg::SvgScene;
use lab_app::svg_symbols::{Symbol, palette_groups, symbol, thumbnail};
use lab_core::model::{BeamStyle, DiagramNote, LabelPos, NodeId, NoteFill, NoteKind, NoteShape, SvgTheme};
use lab_core::{Command, SelectionTarget};
use lab_ui::{AppWindow, Diagram, DiagramIssue, DiagramRow, SymbolGroup, PaletteItem, SymbolTile, TableFocus};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::dialogs::{self, DialogKind, DialogResult};
use crate::svg_panel::{Item, SvgEditor};
use crate::ui_models::UiModels;

/// Connects the diagram's callbacks. Called once at startup.
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    crate::diagram_image::connect(ui, app);
    let (ui_weak, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.global::<Diagram>().on_action(move |action| {
        if let Some(ui) = ui_weak.upgrade() {
            run(&ui, &a, &m, &action);
        }
    });
    let (ui_weak, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.global::<Diagram>().on_pointer(move |kind, x, y, w, h, ctrl, shift| {
        if let Some(ui) = ui_weak.upgrade() {
            pointer(&ui, &a, &m, &kind, [x, y, w, h].map(f64::from), (ctrl, shift));
        }
    });
}

/// Switches between the 3D Layout (false) and the 2D Diagram (true).
pub fn set_workspace(ui: &AppWindow, app: &Rc<RefCell<AppState>>, diagram: bool) {
    ui.set_workspace(diagram as i32);
    if diagram {
        crate::beams::first_calculation(&mut app.borrow_mut());
    }
    let a = app.borrow();
    if !diagram {
        a.diagram.replace(None);
        return;
    }
    if a.diagram.borrow().is_none() {
        let scene = SvgScene::after(None, &a.session.doc, &a.catalog, &a.beams).stale(&a.beams_stale);
        let mut editor = SvgEditor::new(scene, a.session.doc.svg_export.clone());
        editor.frames = true;
        // Start on the part selected in 3D.
        if let Some(SelectionTarget::Node(id)) = a.session.selection {
            editor.select(Some(id));
        }
        show(ui, &mut editor, false);
        a.diagram.replace(Some(editor));
        return;
    }
    refresh(ui, &a);
}

/// Follows the project (an edit, undo, a 3D change): rebuilds the drawing, keeping the view.
pub fn refresh(ui: &AppWindow, app: &AppState) {
    let mut slot = app.diagram.borrow_mut();
    let Some(editor) = slot.as_mut() else { return };
    if editor.dragging() {
        return;
    }
    let scene = SvgScene::after(Some(editor.scene()), &app.session.doc, &app.catalog, &app.beams).stale(&app.beams_stale);
    editor.reload(scene, app.session.doc.svg_export.clone());
    if let Some(SelectionTarget::Node(id)) = app.session.selection
        && editor.selected_notes().is_empty()
        && !editor.is_selected(Item::Part(id))
    {
        editor.select(Some(id));
    }
    show(ui, editor, false);
}

/// The ribbon's diagram commands (`diagram.*`).
pub fn ribbon(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str) {
    if ui.get_workspace() != 1 {
        set_workspace(ui, app, true);
    }
    let action = match id {
        "rotate" => "rotate:90".to_string(),
        "reset_all" => "reset-all".into(),
        "label" => return edit_label(ui),
        "palette" | "check" => {
            crate::docks::show(ui, if id == "palette" { "symbols" } else { "check" });
            return;
        }
        "toggle.outline" => {
            let symbols = app.borrow().diagram.borrow().as_ref().is_some_and(|e| e.draft.symbols);
            if symbols { "mode:outline" } else { "mode:symbols" }.into()
        }
        "toggle.bw" => "bw".into(),
        _ if id.starts_with("toggle.") => id["toggle.".len()..].into(),
        _ if id.starts_with("tool.") => format!("tool:{}", &id["tool.".len()..]),
        _ if id.starts_with("page.") => format!("page:{}", &id["page.".len()..]),
        _ => id.into(),
    };
    run(ui, app, models, &action);
}

/// Puts the keyboard in the text field of what is selected.
fn edit_label(ui: &AppWindow) {
    let field = if ui.global::<Diagram>().get_sel_kind() == 2 { "diagram.note" } else { "diagram.label" };
    ui.global::<TableFocus>().set_request(field.into());
}

/// An Edit command that means what is selected on the page while the 2D Diagram is shown, not the
/// parts of the 3D layout. False: not for the diagram.
pub fn edit_command(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, id: &str) -> bool {
    if ui.get_workspace() != 1 {
        return false;
    }
    let has_notes = app.borrow().diagram.borrow().as_ref().is_some_and(|e| !e.selected_notes().is_empty());
    let action = match id {
        "edit.group" => "group",
        "edit.ungroup" => "ungroup",
        "selection.delete" => "delete",
        // A copy of a part is one more part of the 3D layout.
        "edit.duplicate" if has_notes => "note-copy",
        _ => return false,
    };
    run(ui, app, models, action);
    true
}

/// One action from the page, its docks or the ribbon.
fn run(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, action: &str) {
    // Showing a part whose symbol is "None" gives it its automatic symbol back.
    let none = app.borrow().diagram.borrow().as_ref().is_some_and(|e| e.selected().is_some_and(|id| e.scene().is_none(id)));
    let action = if none && matches!(action, "hide" | "delete") { "symbol:Auto" } else { action };
    match action {
        "export" => return export(ui, app),
        "edit-label" => return edit_label(ui),
        _ if action.starts_with("palette:") => return fill_palette(ui, &action["palette:".len()..]),
        _ if action.starts_with("symbol:") => {
            // The symbol is a property of the part (also used by the export panel): an edit of the node.
            sync_selection(ui, app, models);
            let has_part = app.borrow().diagram.borrow().as_ref().is_some_and(|e| e.selected().is_some());
            if has_part {
                controller::run_action(ui, app, models, &format!("node.symbol2d.{}", &action["symbol:".len()..]));
            }
            return;
        }
        _ => {}
    }
    let changed = {
        let a = app.borrow();
        let mut slot = a.diagram.borrow_mut();
        let Some(editor) = slot.as_mut() else { return };
        let changed = editor.action(action);
        // The slider is still moving: only the page, and nothing to store yet.
        let moving = action.starts_with("beam-ratio-drag:");
        show(ui, editor, moving);
        changed && !moving
    };
    if changed {
        commit(ui, app, models);
    }
    sync_selection(ui, app, models);
}

/// A pointer event of the page: `[x, y, width, height]` of the pointer and the canvas, and whether
/// Ctrl and Shift are down.
fn pointer(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, kind: &str, [x, y, w, h]: [f64; 4], (ctrl, shift): (bool, bool)) {
    {
        let a = app.borrow();
        let mut slot = a.diagram.borrow_mut();
        let Some(editor) = slot.as_mut() else { return };
        let pixels = f64::from(ui.window().scale_factor());
        editor.set_canvas(w * pixels, h * pixels);
        editor.set_keys(ctrl, shift);
        let changed = match kind {
            // The canvas has a new shape or was just shown.
            "size" => editor.set_aspect(w / h),
            "wheel-in" => editor.wheel(1.0, x, y, w, h),
            "wheel-out" => editor.wheel(-1.0, x, y, w, h),
            "menu" => {
                if !editor.menu_at(x, y, w, h) {
                    return;
                }
                let rows: Vec<PaletteItem> =
                    menu(editor).into_iter().map(|(id, title, keys)| PaletteItem { id: id.into(), title: title.into(), group: "".into(), shortcut: keys.into() }).collect();
                let d = ui.global::<Diagram>();
                d.set_menu(ModelRc::new(VecModel::from(rows)));
                d.set_menu_open(true);
                true
            }
            _ => editor.pointer(kind, x, y, w, h),
        };
        ui.global::<Diagram>().set_framing(editor.framing());
        if changed {
            show(ui, editor, kind == "move");
        }
    }
    if kind == "menu" {
        sync_selection(ui, app, models);
    }
    // The drag is over: store it (one undo step) and select the part in the app too.
    if kind == "up" {
        commit(ui, app, models);
        sync_selection(ui, app, models);
        // A new text is typed over at once.
        if app.borrow().diagram.borrow_mut().as_mut().is_some_and(SvgEditor::take_new_text) {
            ui.global::<TableFocus>().set_request("diagram.note".into());
        }
    }
}

/// The right-click menu for what is selected: action, title, keys.
fn menu(editor: &SvgEditor) -> Vec<(&'static str, &'static str, &'static str)> {
    const LINE: (&str, &str, &str) = ("-", "", "");
    let (parts, notes) = (editor.selected_parts().len(), editor.selected_notes());
    let count = parts + notes.len();
    if count == 0 {
        let mut rows = vec![("select-all", "Select all", "Ctrl+A"), LINE, ("tool:text", "Add text", ""), ("tool:rect", "Add rectangle", ""), ("tool:ellipse", "Add ellipse", ""), ("tool:line", "Add line", ""), ("tool:beam", "Add beam", ""), LINE];
        if editor.draft.parts.iter().any(|p| p.hidden) {
            rows.push(("show-all", "Show hidden parts", ""));
        }
        rows.extend([("zoom:fit", "Fit the page", ""), ("export", "Export…", "")]);
        return rows;
    }
    let note = editor.selected_note().map(|i| &editor.draft.notes[i]);
    let mut rows = Vec::new();
    if note.is_none_or(|n| n.is_symbol()) {
        rows.extend([("rotate:90", "Rotate 90°", "R"), ("flip", "Flip", "F")]);
    }
    if count == 1 {
        rows.push(("edit-label", if note.is_some_and(|n| !n.is_symbol()) { "Edit text" } else { "Edit label" }, "F2"));
    }
    if !notes.is_empty() {
        rows.push(("note-copy", "Duplicate", "Ctrl+D"));
    }
    if parts > 0 {
        rows.push(("back3d", "Back to 3D position", ""));
    }
    rows.push(LINE);
    let grouping = rows.len();
    if count > 1 && !editor.is_group() {
        rows.push(("group", "Group", "Ctrl+G"));
    }
    if editor.in_group() {
        rows.push(("ungroup", "Ungroup", "Ctrl+Shift+G"));
    }
    if rows.len() > grouping {
        rows.push(LINE);
    }
    let behind = |b: bool| notes.iter().any(|&i| editor.draft.notes[i].behind == b);
    if behind(true) {
        rows.push(("order:front", "Bring in front of the parts", ""));
    }
    if behind(false) {
        rows.push(("order:behind", "Send behind the parts", ""));
    }
    let hide = match (parts, notes.is_empty()) {
        (_, true) => "Hide",
        (0, _) => "Delete",
        _ => "Delete, and hide the parts",
    };
    rows.push(("delete", hide, "Del"));
    rows
}

/// Stores the diagram in the project when it differs (one undo step).
fn commit(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let (settings, select, nothing) = {
        let a = app.borrow();
        let slot = a.diagram.borrow();
        let Some(editor) = slot.as_ref() else { return };
        let settings = editor.settings();
        if settings == a.session.doc.svg_export {
            return;
        }
        // The edited part becomes the app's selection too, so the refresh keeps it selected.
        let parts = editor.selected_parts();
        let nothing = parts.is_empty() && editor.selected_notes().is_empty();
        (settings, (!parts.is_empty()).then(|| Sel::from_nodes(&parts)), nothing)
    };
    // Else the refresh after the edit selects the app's part again on the page.
    if nothing {
        controller::store_sel(&mut app.borrow_mut(), Sel::default());
    }
    controller::execute_sel(ui, app, models, "diagram.edit", Command::SetSvgExport(Box::new(settings)), "Edit diagram".into(), select, Vec::new());
}

/// A part selected in the diagram is selected in the app as well (and the other way round in
/// [`refresh`]); a click on empty paper clears both.
fn sync_selection(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let wanted = {
        let a = app.borrow();
        let slot = a.diagram.borrow();
        let Some(editor) = slot.as_ref() else { return };
        let parts = editor.selected_parts();
        if parts.is_empty() && !editor.selected_notes().is_empty() {
            return;
        }
        let wanted = Sel::from_nodes(&parts);
        if wanted.primary == a.session.selection && wanted.extra == a.session.extra {
            return;
        }
        wanted
    };
    controller::select_sel(ui, app, models, wanted);
}

/// Saves the diagram as an SVG file.
fn export(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (svg, suggested, initial_dir) = {
        let a = app.borrow();
        let slot = a.diagram.borrow();
        let Some(editor) = slot.as_ref() else { return };
        (editor.final_svg(), format!("{}.svg", a.session.title()), crate::files::initial_dir(&a))
    };
    let (ui_weak, a) = (ui.as_weak(), app.clone());
    dialogs::show_file_dialog_local(dialogs::owner_hwnd(ui.window()), DialogKind::SaveSvg { suggested }, initial_dir, move |result| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let text = match result {
            DialogResult::Chosen(path) => match lab_file::atomic_write(&path, svg.as_bytes()) {
                Ok(()) => format!("Exported {}", path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into())),
                Err(_) => "The SVG drawing could not be written.".to_string(),
            },
            DialogResult::Cancelled | DialogResult::ChosenMany(_) => return,
            DialogResult::Failed(message) => message,
        };
        controller::show_toast(&ui, &a.borrow(), &text, false);
    });
}

/// The problems found in the drawing shown.
pub fn show_issues(ui: &AppWindow, editor: &SvgEditor) {
    let issues: Vec<DiagramIssue> =
        editor.checks().into_iter().map(|i| DiagramIssue { text: i.text.into(), fix: i.fix.into(), level: i.level }).collect();
    ui.global::<lab_ui::Docks>().set_issues(issues.len() as i32);
    ui.global::<Diagram>().set_issues(ModelRc::new(VecModel::from(issues)));
}

/// Copies the editor into the `Diagram` global. `fast` (while dragging) only redraws the page.
fn show(ui: &AppWindow, editor: &mut SvgEditor, fast: bool) {
    let d = ui.global::<Diagram>();
    if editor.is_large() {
        if let Some(job) = editor.next_page(fast) {
            crate::diagram_image::draw(job);
        }
    } else if let Some(image) = editor.render_image(fast) {
        d.set_image(image);
    }
    if fast {
        return;
    }
    let draft = &editor.draft;
    d.set_outline(!draft.symbols);
    d.set_bw(draft.theme == SvgTheme::BlackWhite);
    d.set_labels(draft.labels);
    d.set_holes(draft.holes);
    d.set_arrows(draft.arrows);
    d.set_crop(draft.crop);
    d.set_beam_wide(draft.beam_style == BeamStyle::Width);
    d.set_beam_ratio(draft.beam_ratio as f32);
    d.set_beam_ratio_text(short(draft.beam_ratio).into());
    d.set_tool(editor.tool().into());
    d.set_zoom(format!("{:.0}%", editor.zoom() * 100.0).into());

    let scene = editor.scene();
    let tag = |id: NodeId| scene.part_tag(id).unwrap_or("").to_string();
    let mut rows: Vec<DiagramRow> = scene
        .optical_parts()
        .map(|(id, name, _)| {
            let p = draft.part(id);
            DiagramRow {
                kind: 0,
                id: id.0 as i32,
                name: name.into(),
                tag: tag(id).into(),
                selected: editor.is_selected(Item::Part(id)),
                hidden: scene.is_none(id) || p.is_some_and(|p| p.hidden),
                edited: p.is_some_and(|p| p.is_edited()),
            }
        })
        .collect();
    rows.extend(draft.notes.iter().enumerate().map(|(i, n)| DiagramRow {
        kind: 1,
        id: i as i32,
        name: note_title(n, &n.text).into(),
        tag: match n.shape {
            NoteShape::None => "Note",
            NoteShape::Symbol => "Sym",
            NoteShape::Beam => "Beam",
            _ => "Shape",
        }
        .into(),
        selected: editor.is_selected(Item::Note(i)),
        hidden: false,
        edited: false,
    }));
    d.set_rows(ModelRc::new(VecModel::from(rows)));

    let pages: Vec<slint::SharedString> =
        if draft.pages.is_empty() { vec!["Page 1".into()] } else { draft.pages.iter().map(|p| p.name.as_str().into()).collect() };
    let page = draft.page.min(pages.len() - 1);
    d.set_pages(ModelRc::new(VecModel::from(pages)));
    d.set_page(page as i32);
    let current = draft.pages.get(page);
    d.set_page_name(current.map_or("Page 1", |p| p.name.as_str()).into());
    d.set_page_scale(current.filter(|p| p.scale > 0.0).map_or(String::new(), |p| format!("{}", p.scale)).into());

    let note = editor.selected_note().and_then(|i| draft.notes.get(i));
    let (parts, notes) = (editor.selected_parts().len(), editor.selected_notes().len());
    let kind = match (parts, notes) {
        (0, 0) => 0,
        (1, 0) => 1,
        (0, 1) => 2,
        _ => 3,
    };
    d.set_sel_grouped(editor.in_group());
    d.set_sel_one_group(editor.is_group());
    d.set_sel_notes(notes as i32);
    d.set_sel_parts(parts as i32);
    d.set_sel_kind(kind);
    if let Some(n) = note {
        d.set_note_kind(note_title(n, "").into());
        d.set_note_text(n.text.as_str().into());
        d.set_note_is_box(n.is_box());
        d.set_note_is_text(n.is_text());
        d.set_note_color(n.color.as_str().into());
        d.set_note_fill(match n.fill {
            NoteFill::None => 0,
            NoteFill::Light => 1,
            NoteFill::Solid => 2,
        });
        d.set_note_width(n.width as f32);
        d.set_note_size(n.size as f32);
        d.set_note_dash(n.dash);
        d.set_note_behind(n.behind);
        d.set_note_is_symbol(n.is_symbol());
        d.set_note_is_beam(n.is_beam());
        d.set_note_scale(short(n.size).into());
        d.set_note_angle(short(n.rotation).into());
        d.set_note_flip(n.flip);
        d.set_note_nm(short(n.wavelength).into());
        d.set_note_d1(short(n.d1).into());
        d.set_note_d2(short(n.d2).into());
        d.set_note_focus(n.focus.map_or(String::new(), |f| short(f * 100.0)).into());
        d.set_note_focus_d(short(n.focus_d).into());
        d.set_note_profile(match n.focus {
            Some(_) => 3,
            None if (n.d1 - n.d2).abs() < 1e-6 => 0,
            None if n.d1 > n.d2 => 1,
            None => 2,
        });
    }
    if let Some(id) = editor.selected() {
        let p = draft.part(id).cloned().unwrap_or_else(|| lab_core::model::PartExport::new(id));
        d.set_sel_name(scene.part_name(id).unwrap_or("?").into());
        let t = tag(id);
        d.set_sel_line(if t.is_empty() { "Part".to_string() } else { format!("Tag {t}") }.into());
        d.set_sel_label(p.label.as_str().into());
        d.set_sel_tag(t.into());
        d.set_sel_labelpos(match p.label_pos {
            LabelPos::Auto => 0,
            LabelPos::Above => 1,
            LabelPos::Below => 2,
            LabelPos::Left => 3,
            LabelPos::Right => 4,
            LabelPos::Hidden => 5,
        });
        let r = p.rotation.rem_euclid(360.0);
        d.set_sel_rot([0.0, 90.0, 180.0, 270.0].iter().position(|q| (r - q).abs() < 1e-6).map_or(-1, |i| i as i32));
        d.set_sel_flip(p.flip);
        d.set_sel_hidden(scene.is_none(id) || p.hidden);
        let moved = p.dx != 0.0 || p.dy != 0.0 || p.rotation != 0.0 || p.flip || p.scale != 1.0;
        d.set_sel_moved(
            if moved {
                format!("Moved {:.1}, {:.1} mm and turned {:.0}° in the diagram only. The 3D layout is unchanged.", p.dx, p.dy, p.rotation)
            } else {
                "Follows the 3D layout. Drag the symbol to move it in the diagram only.".to_string()
            }
            .into(),
        );
    }

    show_issues(ui, editor);
    if d.get_palette().row_count() == 0 && d.get_palette_search().is_empty() {
        fill_palette(ui, "");
    }
}

/// Lists the symbols of the palette that match `search`, by group, with their pictures.
fn fill_palette(ui: &AppWindow, search: &str) {
    thread_local! {
        static PICTURES: RefCell<std::collections::HashMap<&'static str, slint::Image>> = RefCell::default();
    }
    let picture = |s: &'static Symbol| {
        PICTURES.with(|p| p.borrow_mut().entry(&s.id).or_insert_with(|| slint::Image::load_from_svg_data(thumbnail(s).as_bytes()).unwrap_or_default()).clone())
    };
    let groups = palette_groups(search).into_iter().map(|(title, symbols)| {
        let tiles: Vec<SymbolTile> = symbols.into_iter().map(|s| SymbolTile { id: s.id.as_str().into(), name: s.name.as_str().into(), image: picture(s) }).collect();
        SymbolGroup { title: title.to_uppercase().into(), symbols: ModelRc::new(VecModel::from(tiles)) }
    });
    let d = ui.global::<Diagram>();
    d.set_palette_search(search.into());
    d.set_palette(ModelRc::new(VecModel::from(groups.collect::<Vec<_>>())));
}

/// A number for a field: at most two decimals.
fn short(v: f64) -> String {
    format!("{}", (v * 100.0).round() / 100.0)
}

fn note_title(note: &DiagramNote, text: &str) -> String {
    let name = match (note.shape, note.kind) {
        (NoteShape::Rect, _) => "Rectangle",
        (NoteShape::Ellipse, _) => "Ellipse",
        (NoteShape::Line, _) => "Line",
        (NoteShape::Symbol, _) => symbol(&note.symbol).map_or("Unknown symbol", |s| s.name.as_str()),
        (NoteShape::Beam, _) => "Beam",
        (NoteShape::None, NoteKind::Text) => "Text",
        (NoteShape::None, NoteKind::Arrow) => "Arrow",
        (NoteShape::None, NoteKind::Dimension) => "Dimension",
    };
    if text.is_empty() { name.to_string() } else { format!("{name}: {text}") }
}
