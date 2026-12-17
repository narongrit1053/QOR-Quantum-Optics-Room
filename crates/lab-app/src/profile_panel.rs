//! Beam Profile tab of the bottom dock: the selected beam's diameter along its path (`lab_app::profile`), drawn with
//! three Slint paths. Each optic on the way shows its clear aperture as a bar and the beam as a dot.

use std::cell::RefCell;
use std::fmt::Write;
use std::rc::Rc;

use lab_app::profile::Profile;
use lab_core::SelectionTarget;
use lab_ui::{AppWindow, ProfileMark};
use slint::{ModelRc, VecModel};

use crate::app_state::AppState;

const W: f64 = 540.0;
const H: f64 = 200.0;
const PAD: f64 = 8.0;

/// SVG path data (beam curve, aperture bars, beam dots) for `p` in a `W` x `H` box.
fn paths(p: &Profile) -> (String, String, String) {
    let (dist, dia) = (p.max_distance().max(1e-9), (p.max_diameter() * 1.1).max(1e-9));
    let x = |d: f64| PAD + d / dist * (W - 2.0 * PAD);
    let y = |v: f64| (H - PAD) - v / dia * (H - 2.0 * PAD);
    let (mut beam, mut bars, mut dots) = (String::new(), String::new(), String::new());
    for (i, (d, v)) in p.points.iter().enumerate() {
        let _ = write!(beam, "{} {:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x(*d), y(*v));
    }
    for m in &p.markers {
        let _ = write!(bars, "M {:.1} {:.1} L {:.1} {:.1} ", x(m.distance), H - PAD, x(m.distance), y(m.aperture));
        let (cx, cy) = (x(m.distance), y(m.diameter));
        let _ = write!(dots, "M {:.1} {:.1} a 4 4 0 1 0 8 0 a 4 4 0 1 0 -8 0 ", cx - 4.0, cy);
    }
    (beam, bars, dots)
}

/// Draws the selected part's beam, or the first active beam if nothing on a beam is selected, in
/// the bottom dock's Beam profile tab; returns the plotted path length (`None`: nothing to plot).
pub fn fill(ui: &AppWindow, a: &AppState) -> Option<f64> {
    let catalog = a.catalog.clone();
    let part = |p: &str| catalog.get(p).cloned();
    let selected = match a.session.selection {
        Some(SelectionTarget::Node(id)) => lab_app::profile::profile(&a.session.doc, &part, &a.beams, id),
        _ => None,
    };
    let profile = selected.or_else(|| {
        a.beams
            .segments
            .first()
            .and_then(|s| lab_app::profile::profile(&a.session.doc, &part, &a.beams, s.source))
    });
    let Some(p) = profile else {
        ui.set_profile_title("Beam diameter along the path, with each optic's clear aperture".into());
        for set in [AppWindow::set_profile_beam_path, AppWindow::set_profile_aperture_path, AppWindow::set_profile_dots_path, AppWindow::set_profile_x_label] {
            set(ui, "".into());
        }
        ui.set_profile_marks(ModelRc::new(VecModel::from(Vec::<ProfileMark>::new())));
        return None;
    };
    let (beam, bars, dots) = paths(&p);
    let dist = p.max_distance().max(1e-9);
    let marks: Vec<ProfileMark> = p
        .markers
        .iter()
        .map(|m| ProfileMark { x: (PAD + m.distance / dist * (W - 2.0 * PAD)) as f32, label: m.name.clone().into() })
        .collect();
    ui.set_profile_title(
        format!("{} · beam diameter 0 to {:.1} mm along the path; grey bars: each optic's clear aperture", p.source, p.max_diameter() * 1.1).into(),
    );
    ui.set_profile_beam_path(beam.into());
    ui.set_profile_aperture_path(bars.into());
    ui.set_profile_dots_path(dots.into());
    ui.set_profile_x_label(format!("Optical path 0 to {:.0} mm", p.max_distance()).into());
    ui.set_profile_marks(ModelRc::new(VecModel::from(marks)));
    Some(p.max_distance())
}

/// Opens the bottom dock on the Beam profile tab.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    crate::bottom_dock::show(ui, crate::bottom_dock::PROFILE);
    let a = app.borrow();
    crate::bottom_dock::fill(ui, &a);
    if a.beams.segments.is_empty() {
        crate::controller::show_toast(ui, &a, "No active beam to plot (turn beams on and place a laser).", false);
    }
}
