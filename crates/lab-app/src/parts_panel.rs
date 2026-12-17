//! Parts List drawer: BOM rows with instance highlighting, vendor links, per-user stock and
//! prices (`%APPDATA%\LabSetup\stock.json`), and vendor-grouped to-order CSV export.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::multi_select::Sel;
use lab_app::{bom_rows, stock};
use lab_core::SelectionTarget;
use lab_ui::{AppWindow, PartListRow};
use lab_viewport::{FrameTarget, ViewportRequest};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::controller;
use crate::dialogs::{self, DialogKind, DialogResult};
use crate::ui_models::UiModels;

pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    // The Parts list tab of the bottom dock shows stock from the start.
    app.borrow_mut().stock = stock::load();
    let (w, a, m) = (ui.as_weak(), app.clone(), models.clone());
    ui.on_parts_select(move |index| {
        let Some(ui) = w.upgrade() else { return };
        select(&ui, &a, &m, index as usize);
    });

    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_parts_set_stock(move |index, text| {
        let Some(ui) = w.upgrade() else { return false };
        set_stock(&ui, &a, index as usize, &text)
    });

    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_parts_set_price(move |index, text| {
        let Some(ui) = w.upgrade() else { return false };
        set_price(&ui, &a, index as usize, &text)
    });

    ui.on_parts_open_url(move |url| {
        crate::catalog_book::open_url(&url);
    });

    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_parts_export_order(move || {
        let Some(ui) = w.upgrade() else { return };
        export_order(&ui, &a);
    });
}

pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    app.borrow_mut().stock = stock::load();
    refresh(ui, app);
    crate::bottom_dock::show(ui, crate::bottom_dock::PARTS);
}

pub fn refresh(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (ui_rows, summary) = {
        let mut a = app.borrow_mut();
        let mut rows = bom_rows::rows(&a.session.doc, &a.catalog);
        for row in &mut rows {
            if row.url.is_empty() && !row.part_number.is_empty()
                && let Some(url) = crate::catalog_book::find_url(&row.part_number)
            {
                row.url = url;
            }
        }
        let summary = stock::summarize(&rows, &a.stock);
        let ui_rows: Vec<PartListRow> = rows
            .iter()
            .map(|r| {
                let entry = a.stock.get(&r.stock_key);
                let on_hand = entry.map_or(0, |e| e.on_hand);
                let to_order = stock::to_order(r.quantity, on_hand);
                let unit_price = entry
                    .and_then(|e| e.unit_price)
                    .map_or_else(String::new, |p| format!("{p:.2}"));
                PartListRow {
                    vendor: r.vendor.clone().into(),
                    part_number: r.part_number.clone().into(),
                    name: r.name.clone().into(),
                    spec: r.spec.clone().into(),
                    needed: r.quantity as i32,
                    on_hand: on_hand.to_string().into(),
                    to_order: to_order as i32,
                    unit_price: unit_price.into(),
                    url: r.url.clone().into(),
                }
            })
            .collect();
        let total_items: u32 = rows.iter().map(|r| r.quantity).sum();
        let summary_text = if rows.is_empty() {
            "No parts in project.".to_string()
        } else if summary.unpriced_rows > 0 {
            format!(
                "Total: ${:.2} · To order ({} / {} units): ${:.2} ({} unpriced)",
                summary.total_cost, summary.to_order_units, total_items, summary.to_order_cost, summary.unpriced_rows
            )
        } else {
            format!(
                "Total: ${:.2} · To order ({} / {} units): ${:.2}",
                summary.total_cost, summary.to_order_units, total_items, summary.to_order_cost
            )
        };
        a.parts_rows = rows;
        (ui_rows, summary_text)
    };
    ui.set_parts_rows(ModelRc::new(VecModel::from(ui_rows)));
    ui.set_parts_summary(summary.into());
}

fn select(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, index: usize) {
    let sel = {
        let a = app.borrow();
        let Some(row) = a.parts_rows.get(index) else { return };
        if let Some((&first, rest)) = row.nodes.split_first() {
            Sel { primary: Some(SelectionTarget::Node(first)), extra: rest.to_vec() }
        } else if let Some(&pid) = row.platforms.first() {
            Sel { primary: Some(SelectionTarget::Platform(pid)), extra: Vec::new() }
        } else {
            return;
        }
    };
    controller::select_sel(ui, app, models, sel);
    app.borrow().send(ViewportRequest::Frame(FrameTarget::Selection));
}

fn set_stock(ui: &AppWindow, app: &Rc<RefCell<AppState>>, index: usize, text: &str) -> bool {
    let text = text.trim();
    let count: u32 = if text.is_empty() {
        0
    } else if let Ok(v) = text.parse::<u32>() {
        v
    } else {
        return false;
    };
    let save_res = {
        let mut a = app.borrow_mut();
        let Some(key) = a.parts_rows.get(index).map(|r| r.stock_key.clone()) else { return false };
        let entry = a.stock.entry(key).or_default();
        entry.on_hand = count;
        stock::save(&a.stock)
    };
    if let Err(e) = save_res {
        controller::show_toast(ui, &app.borrow(), &format!("Stock not saved: {e}"), false);
    }
    refresh(ui, app);
    true
}

fn set_price(ui: &AppWindow, app: &Rc<RefCell<AppState>>, index: usize, text: &str) -> bool {
    let text = text.trim().trim_start_matches('$').trim();
    let price = if text.is_empty() {
        None
    } else {
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
            _ => return false,
        }
    };
    let save_res = {
        let mut a = app.borrow_mut();
        let Some(key) = a.parts_rows.get(index).map(|r| r.stock_key.clone()) else { return false };
        let entry = a.stock.entry(key).or_default();
        entry.unit_price = price;
        stock::save(&a.stock)
    };
    if let Err(e) = save_res {
        controller::show_toast(ui, &app.borrow(), &format!("Stock not saved: {e}"), false);
    }
    refresh(ui, app);
    true
}

fn export_order(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (suggested, initial_dir) = {
        let a = app.borrow();
        (format!("{} To-Order.csv", a.session.title()), crate::files::initial_dir(&a))
    };
    let (ui_weak, app) = (ui.as_weak(), app.clone());
    dialogs::show_file_dialog_local(
        dialogs::owner_hwnd(ui.window()),
        DialogKind::SaveCsv { suggested },
        initial_dir,
        move |result| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let text = match result {
                DialogResult::Chosen(path) => {
                    let csv = {
                        let a = app.borrow();
                        let rows = bom_rows::rows(&a.session.doc, &a.catalog);
                        stock::to_order_csv(&rows, &a.stock)
                    };
                    match lab_file::atomic_write(&path, csv.as_bytes()) {
                        Ok(()) => format!("Exported {}", path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into())),
                        Err(_) => "The to-order CSV could not be written.".to_string(),
                    }
                }
                DialogResult::Cancelled | DialogResult::ChosenMany(_) => return,
                DialogResult::Failed(message) => message,
            };
            controller::show_toast(&ui, &app.borrow(), &text, false);
        },
    );
}
