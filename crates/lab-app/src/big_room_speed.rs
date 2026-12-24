//! What one edit costs the window in a large made-up room.
//!
//! The times of each step at 1,000, 5,000 and 10,000 parts (a release build is about twice as fast):
//! `cargo test -p lab-app --bin labsetup big_room_speed -- --ignored --nocapture --test-threads 1`

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use lab_core::glam::DVec3;
use lab_core::{Command, NodeId, SelectionTarget};
use lab_ui::AppWindow;
use lab_viewport::big_room::big_room;

use crate::app_state::AppState;
use crate::controller;
use crate::ui_models::UiModels;

/// Opens a test room of `parts` parts with its beams calculated and a stack selected, which is returned.
fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, parts: usize) -> NodeId {
    let base = {
        let mut a = app.borrow_mut();
        a.session = lab_app::Session::new_clean(big_room(&a.catalog, parts), None);
        crate::beams::calculate_now(&mut a, None);
        let base = a.session.doc.nodes.iter().find(|n| n.name == "S5 base").unwrap().id;
        a.session.selection = Some(SelectionTarget::Node(base));
        base
    };
    ui.set_bottom_open(true);
    crate::diagram::set_workspace(ui, app, false);
    controller::refresh(ui, app, models);
    base
}

fn step(app: &Rc<RefCell<AppState>>, base: NodeId) -> Command {
    let n = app.borrow().session.doc.node(base).unwrap().clone();
    Command::SetPlacement { id: base, position: n.position + DVec3::X, rotation: n.rotation }
}

#[test]
#[ignore = "prints times"]
fn times_of_one_edit() {
    let (ui, app, models) = controller::tests::demo_app();
    for parts in [1000, 5000, 10_000] {
        let base = open(&ui, &app, &models, parts);
        println!("\n{parts} parts");
        let time = |what: &str, f: &mut dyn FnMut()| {
            let best = (0..3).map(|_| { let t = Instant::now(); f(); t.elapsed().as_secs_f64() * 1000.0 }).fold(f64::MAX, f64::min);
            println!("  {best:9.2} ms  {what}");
        };
        time("a whole edit", &mut || {
            let command = step(&app, base);
            assert!(controller::execute(&ui, &app, &models, "", command, "Move".into(), None, Vec::new()));
        });
        time("a whole undo and redo", &mut || {
            controller::undo_redo(&ui, &app, &models, false);
            controller::undo_redo(&ui, &app, &models, true);
        });
        time("collisions shown", &mut || controller::refresh_problems(&ui, &app.borrow(), &models));
        app.borrow_mut().settings.show_beams = false;
        time("a whole edit, beams hidden", &mut || {
            let command = step(&app, base);
            assert!(controller::execute(&ui, &app, &models, "", command, "Move".into(), None, Vec::new()));
        });
        app.borrow_mut().settings.show_beams = true;
        time("  refresh", &mut || controller::refresh(&ui, &app, &models));
        let a = app.borrow();
        let old = a.session.doc.clone();
        time("  copy of the document", &mut || drop(a.session.doc.clone()));
        time("  comparison of two documents", &mut || assert!(old == a.session.doc));
        time("  scene tree", &mut || {
            crate::ui_models::fill_scene(&models, lab_app::views::scene_rows(&a.session.doc, a.session.selection, &a.session.extra, &a.scene_collapsed))
        });
        time("  scene dock", &mut || crate::scene_dock::fill(&a, &models));
        time("    owners", &mut || drop(crate::scene_dock::owners(&a)));
        time("  bottom dock", &mut || crate::bottom_dock::fill(&ui, &a));
        time("    beam profile", &mut || _ = crate::profile_panel::fill(&ui, &a));
        time("    problems", &mut || drop(crate::preflight_panel::fill(&ui, &a)));
        time("  properties: worst problem", &mut || drop(crate::scene_dock::issue(&a, base)));
        time("  properties: beam", &mut || crate::beams::fill(&ui, &a, &models, base));
        time("  overlay", &mut || crate::overlay::refresh(&ui, &a));
        time("  recalculate buttons", &mut || crate::beams::fill_recalculate(&ui, &a));
        time("  ports of the optics", &mut || drop(lab_optics::scene(&a.session.doc, &|id| a.catalog.get(id).cloned())));
        drop(a);
        time("  parts list", &mut || crate::parts_panel::refresh(&ui, &app));
        time("2D: open", &mut || {
            crate::diagram::set_workspace(&ui, &app, false);
            crate::diagram::set_workspace(&ui, &app, true);
        });
        let a = app.borrow();
        time("  2D: the drawing's parts", &mut || drop(lab_app::svg::SvgScene::new(&a.session.doc, &a.catalog, &a.beams)));
        let scene = lab_app::svg::SvgScene::new(&a.session.doc, &a.catalog, &a.beams);
        let options = lab_app::svg::SvgOptions { aspect: Some(1.5), ..(&a.session.doc.svg_export).into() };
        time("  2D: hole grids", &mut || a.session.doc.platforms.iter().for_each(|p| drop(lab_core::compute_holes(p))));
        time("  2D: the page as text", &mut || drop(scene.render(&options)));
        let wide = lab_app::svg::SvgOptions { beam_style: lab_core::model::BeamStyle::Width, ..options.clone() };
        time("  2D: the same with beams at their width", &mut || drop(scene.render(&wide)));
        let svg = scene.render(&wide).svg;
        time(&format!("  2D: that text ({} kB) as an image", svg.len() / 1000), &mut || drop(slint::Image::load_from_svg_data(svg.as_bytes())));
        let svg = scene.render(&options).svg;
        time(&format!("  2D: the text ({} kB) as an image", svg.len() / 1000), &mut || drop(slint::Image::load_from_svg_data(svg.as_bytes())));
        drop(a);
        time("a whole edit in 2D", &mut || {
            let command = step(&app, base);
            assert!(controller::execute(&ui, &app, &models, "", command, "Move".into(), None, Vec::new()));
        });
    }
}
