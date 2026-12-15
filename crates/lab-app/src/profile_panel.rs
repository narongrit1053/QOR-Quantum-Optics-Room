//! Beam Profile sheet: the selected beam's diameter along its path (`lab_app::profile`), drawn with
//! three Slint paths. Each optic on the way shows its clear aperture as a bar and the beam as a dot.

use std::cell::RefCell;
use std::fmt::Write;
use std::rc::Rc;

use lab_app::profile::Profile;
use lab_core::SelectionTarget;
use lab_ui::{AppWindow, PreflightRow};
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

/// Opens the sheet for the selected part's beam, or the first active beam if nothing on a beam is selected.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let profile = {
        let a = app.borrow();
        let catalog = a.catalog.clone();
        let part = |p: &str| catalog.get(p).cloned();
        let selected = match a.session.selection {
            Some(SelectionTarget::Node(id)) => lab_app::profile::profile(&a.session.doc, &part, &a.beams, id),
            _ => None,
        };
        selected.or_else(|| {
            a.beams
                .segments
                .first()
                .and_then(|s| lab_app::profile::profile(&a.session.doc, &part, &a.beams, s.source))
        })
    };
    let Some(p) = profile else {
        crate::controller::show_toast(ui, &app.borrow(), "No active beam to plot (turn beams on and place a laser).", false);
        return;
    };
    let (beam, bars, dots) = paths(&p);
    let rows: Vec<PreflightRow> = p
        .markers
        .iter()
        .map(|m| PreflightRow {
            kind: format!("{:.0} mm", m.distance).into(),
            text: format!("{}: beam Ø {:.2} mm, clear aperture Ø {:.1} mm", m.name, m.diameter, m.aperture).into(),
        })
        .collect();
    ui.set_profile_title(format!("Beam Profile: {}", p.source).into());
    ui.set_profile_beam_path(beam.into());
    ui.set_profile_aperture_path(bars.into());
    ui.set_profile_dots_path(dots.into());
    ui.set_profile_y_label(format!("Beam diameter 0 to {:.1} mm (bars: clear aperture, dots: beam at each optic)", p.max_diameter() * 1.1).into());
    ui.set_profile_x_label(format!("Optical path 0 to {:.0} mm", p.max_distance()).into());
    ui.set_profile_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_profile_open(true);
}
