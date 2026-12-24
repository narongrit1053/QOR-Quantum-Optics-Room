//! Bottom dock (final studio mockup): Beam profile with live numbers, Problems, Parts list and
//! Compare as tabs under the viewport. The beam and problem tabs refresh live while it is open.

use lab_app::preflight::{Issue, Kind};
use lab_core::NodeId;
use lab_ui::{AppWindow, DockCard};
use slint::{ModelRc, VecModel};

use crate::app_state::AppState;

pub const PROFILE: &str = "profile";
pub const PROBLEMS: &str = "problems";
pub const PARTS: &str = "parts";
pub const COMPARE: &str = "compare";

/// Whether the panes are kept up to date: the bottom dock is open, or one of them is in a side dock.
pub fn live(ui: &AppWindow) -> bool {
    ui.get_bottom_open() || [PROFILE, PROBLEMS, PARTS].iter().any(|id| crate::docks::beside(ui, id))
}

/// Refreshes the beam profile, its numbers and the problem list (only while they can be seen).
pub fn fill(ui: &AppWindow, app: &AppState) {
    if !live(ui) {
        return;
    }
    let path = crate::profile_panel::fill(ui, app);
    let issues = crate::preflight_panel::fill(ui, app);
    ui.set_bottom_cards(ModelRc::new(VecModel::from(cards(app, &issues, path))));
}

fn card(label: &str, value: String, level: i32) -> DockCard {
    DockCard { label: label.into(), value: value.into(), level }
}

/// The four live numbers: power reaching a detector, the best fiber mode match, the plotted path
/// length and how many optics clip the beam. "— (laser off)" while no beam is traced.
fn cards(app: &AppState, issues: &[Issue], path_mm: Option<f64>) -> Vec<DockCard> {
    let trace = &app.beams;
    if trace.segments.is_empty() {
        return vec![
            card("Power at PD", "— (laser off)".into(), 0),
            card("Mode match", "—".into(), 0),
            card("Path length", "—".into(), 0),
            card("Clipped", "—".into(), 0),
        ];
    }
    let doc = &app.session.doc;
    let has_port = |node: NodeId, kind: &str| {
        doc.node(node)
            .and_then(|n| app.catalog.get(&n.part))
            .is_some_and(|d| d.optical_ports.iter().any(|p| p.kind == kind))
    };
    let pd = trace
        .segments
        .iter()
        .filter(|s| s.hit.as_ref().is_some_and(|(n, _)| has_port(*n, "detector")))
        .map(|s| s.power)
        .fold(None, |best: Option<f64>, p| Some(best.map_or(p, |b| b.max(p))));
    let power = pd.map_or("— (no detector)".to_string(), |p| crate::beams::power_label(p).trim_end_matches(" power").to_string());
    let catalog = app.catalog.clone();
    let (mode, mode_level) = match lab_app::profile::best_coupling(doc, &|id| catalog.get(id).cloned(), trace) {
        Some(c) => (format!("{:.0} %", c * 100.0), if c < 0.9 { 2 } else { 0 }),
        None => ("— (no fiber)".into(), 0),
    };
    let path = path_mm.map_or("—".into(), |d| lab_core::units::format_length_with_unit(d, app.units()));
    let clipped = issues.iter().filter(|i| i.kind == Kind::Clipped).count();
    vec![
        card("Power at PD", power, 0),
        card("Mode match", mode, mode_level),
        card("Path length", path, 0),
        card("Clipped", clipped.to_string(), if clipped > 0 { 2 } else { 0 }),
    ]
}
