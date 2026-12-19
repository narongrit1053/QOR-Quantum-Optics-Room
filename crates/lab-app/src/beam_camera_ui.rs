//! The Beam Camera panel: the live frame where the probe meets a beam, the pins (saved in the
//! project as `Document::beam_pins`, one undo step per change) and the comparison of two pins.
//! The viewport snaps the probe and sends [`lab_viewport::ViewportEvent::BeamProbe`] at most once
//! per frame and only when it moved; the frame is drawn here on the CPU.

use std::cell::RefCell;
use std::rc::Rc;

use lab_app::beam_camera::{FRAME_H, FRAME_W, Spot, frame_width_mm, next_pin_name, render, scale_bar_mm, spot_at};
use lab_core::glam::DVec3;
use lab_core::units::format_length_with_unit;
use lab_core::{BeamPin, Command, LengthUnit};
use lab_ui::{AppWindow, BeamPinMark, BeamPinRow};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::app_state::AppState;
use crate::beams::power_label;
use crate::ui_models::UiModels;

/// More pins than this do not fit the panel.
const MAX_PINS: usize = 8;
/// Comparison thumbnails, px.
const THUMB_W: u32 = 104;
const THUMB_H: u32 = 65;

#[derive(Default)]
struct State {
    /// The probe point on a beam (kept when the pointer leaves the view, for the Pin button).
    probe: Option<DVec3>,
    /// Pins ticked for comparison (indices into `beam_pins`), at most two, oldest first.
    checked: Vec<usize>,
    /// The last pin marks from the viewport, physical px.
    marks: Vec<(usize, lab_viewport::Vec2)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// `ViewportEvent::BeamProbe`: redraws the live frame only.
pub fn on_probe(ui: &AppWindow, app: &AppState, at: Option<DVec3>) {
    STATE.with(|s| s.borrow_mut().probe = at);
    refresh_live(ui, app);
    crate::profile_panel::on_probe(ui, app, at);
}

/// `ViewportEvent::BeamPinMarks`.
pub fn on_marks(ui: &AppWindow, marks: Vec<(usize, lab_viewport::Vec2)>) {
    STATE.with(|s| s.borrow_mut().marks = marks);
    refresh_marks(ui);
}

/// Everything, after a document change, undo or retrace.
pub fn refresh(ui: &AppWindow, app: &AppState) {
    let pins = &app.session.doc.beam_pins;
    STATE.with(|s| s.borrow_mut().checked.retain(|&i| i < pins.len()));
    refresh_live(ui, app);
    refresh_pins(ui, app);
    refresh_marks(ui);
}

/// The tool was switched on or off: forget the probe and the ticks.
pub fn reset(ui: &AppWindow, app: &AppState) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.probe = None;
        s.checked.clear();
    });
    refresh(ui, app);
}

/// First Esc: untick the compared pins. False when nothing was ticked.
pub fn escape(ui: &AppWindow, app: &AppState) -> bool {
    let had = STATE.with(|s| !std::mem::take(&mut s.borrow_mut().checked).is_empty());
    if had {
        refresh_pins(ui, app);
    }
    had
}

fn refresh_live(ui: &AppWindow, app: &AppState) {
    let probe = STATE.with(|s| s.borrow().probe);
    match probe.and_then(|p| spot_at(&app.session.doc, &app.beams, p)) {
        Some(spot) => {
            let width = frame_width_mm(spot.wx.max(spot.wy));
            let bar = scale_bar_mm(width);
            ui.set_beam_camera_frame(image(&spot, width, FRAME_W, FRAME_H));
            ui.set_beam_camera_scale(format_length_with_unit(bar, app.units()).into());
            ui.set_beam_camera_scale_frac((bar / width) as f32);
            ui.set_beam_camera_readout(readout(app, &spot).into());
            ui.set_beam_camera_on_beam(true);
        }
        None => ui.set_beam_camera_on_beam(false),
    }
}

/// The readout lines under the frame.
fn readout(app: &AppState, spot: &Spot) -> String {
    let unit = app.units();
    let source = app.session.doc.node(spot.source).map_or_else(|| "the source".into(), |n| n.name.clone());
    let pass = if spot.passes > 1 { format!(" · pass 1 of {}", spot.passes) } else { String::new() };
    [
        format!("{} from {source}{pass}", format_length_with_unit(spot.distance, unit)),
        format!("1/e² Ø  x {}  ·  y {}", diameter(spot.wx, unit), diameter(spot.wy, unit)),
        format!("Peak {:.2}× the source's", spot.peak),
        format!("{:.0} nm · {}", spot.wavelength_nm, power_label(spot.power)),
    ]
    .join("\n")
}

fn diameter(w: f64, unit: LengthUnit) -> String {
    format_length_with_unit(2.0 * w, unit)
}

fn image(spot: &Spot, width_mm: f64, w: u32, h: u32) -> Image {
    let rgba = render(spot.wx, spot.wy, width_mm, w, h);
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, w, h))
}

fn refresh_pins(ui: &AppWindow, app: &AppState) {
    let doc = &app.session.doc;
    let unit = app.units();
    let checked = STATE.with(|s| s.borrow().checked.clone());
    let spots: Vec<Option<Spot>> = doc.beam_pins.iter().map(|p| spot_at(doc, &app.beams, p.at)).collect();
    let rows: Vec<BeamPinRow> = doc
        .beam_pins
        .iter()
        .zip(&spots)
        .enumerate()
        .map(|(i, (pin, spot))| BeamPinRow {
            number: i as i32 + 1,
            name: pin.name.clone().into(),
            detail: match spot {
                Some(s) => format!("{} · Ø {}", format_length_with_unit(s.distance, unit), diameter(s.wx.max(s.wy), unit)),
                None => "No beam here now".into(),
            }
            .into(),
            checked: checked.contains(&i),
        })
        .collect();
    ui.set_beam_pins(ModelRc::new(VecModel::from(rows)));

    let pair = match checked[..] {
        [a, b] => spots[a].as_ref().zip(spots[b].as_ref()).map(|(sa, sb)| ((a, sa), (b, sb))),
        _ => None,
    };
    match pair {
        Some(((a, sa), (b, sb))) => {
            // One scale for both, so the sizes compare at a glance.
            let width = frame_width_mm(sa.wx.max(sa.wy).max(sb.wx).max(sb.wy));
            ui.set_beam_compare_a(image(sa, width, THUMB_W, THUMB_H));
            ui.set_beam_compare_b(image(sb, width, THUMB_W, THUMB_H));
            ui.set_beam_compare_a_name(format!("{} · {}", a + 1, doc.beam_pins[a].name).into());
            ui.set_beam_compare_b_name(format!("{} · {}", b + 1, doc.beam_pins[b].name).into());
            ui.set_beam_compare_text(compare_text(sa, sb, width, unit).into());
            ui.set_beam_compare_on(true);
        }
        None => {
            ui.set_beam_compare_on(false);
            if checked.len() == 2 {
                ui.set_beam_compare_text("".into());
            }
        }
    }
}

/// The differences from the first ticked pin to the second.
fn compare_text(a: &Spot, b: &Spot, width: f64, unit: LengthUnit) -> String {
    let signed = |v: f64| {
        let text = format_length_with_unit(v.abs(), unit);
        if v < 0.0 { format!("−{text}") } else { format!("+{text}") }
    };
    let (da, db) = (2.0 * a.wx.max(a.wy), 2.0 * b.wx.max(b.wy));
    let percent = if da > 0.0 { format!(" ({:+.0} %)", (db / da - 1.0) * 100.0) } else { String::new() };
    let peak = if a.peak > 0.0 { format!("Peak ×{:.2}", b.peak / a.peak) } else { String::new() };
    format!(
        "Along the path {}\nØ {} → {}  {}{percent}\n{peak} · both frames {} wide",
        signed(b.distance - a.distance),
        format_length_with_unit(da, unit),
        format_length_with_unit(db, unit),
        signed(db - da),
        format_length_with_unit(width, unit),
    )
}

fn refresh_marks(ui: &AppWindow) {
    let scale = ui.window().scale_factor();
    let marks: Vec<BeamPinMark> = STATE.with(|s| {
        s.borrow().marks.iter().map(|(i, p)| BeamPinMark { number: *i as i32 + 1, x: p.x / scale, y: p.y / scale }).collect()
    });
    ui.set_beam_pin_marks(ModelRc::new(VecModel::from(marks)));
}

fn set_pins(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, pins: Vec<BeamPin>, label: &str) {
    crate::controller::execute(ui, app, models, "beamcam", Command::SetBeamPins(pins), label.into(), None, Vec::new());
}

/// Pins `at` (a click on a beam), or the probe point when `at` is `None` (the Pin button).
pub fn pin(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, at: Option<DVec3>) {
    let Some(at) = at.or_else(|| STATE.with(|s| s.borrow().probe)) else { return };
    let pins = {
        let a = app.borrow();
        let mut pins = a.session.doc.beam_pins.clone();
        if pins.len() >= MAX_PINS {
            crate::controller::show_toast(ui, &a, &format!("Up to {MAX_PINS} pins. Delete one to pin another."), false);
            return;
        }
        if pins.iter().any(|p| p.at.distance(at) < 1e-6) {
            return;
        }
        pins.push(BeamPin { name: next_pin_name(&pins), at });
        pins
    };
    set_pins(ui, app, models, pins, "Pin beam point");
}

pub fn delete(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, i: usize) {
    let mut pins = app.borrow().session.doc.beam_pins.clone();
    if i >= pins.len() {
        return;
    }
    pins.remove(i);
    // Ticks follow their pins.
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.checked.retain(|&k| k != i);
        for k in &mut s.checked {
            if *k > i {
                *k -= 1;
            }
        }
    });
    set_pins(ui, app, models, pins, "Delete pin");
}

/// Renames pin `i`; false refuses an empty name.
pub fn rename(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, i: usize, text: &str) -> bool {
    let name = text.trim();
    let mut pins = app.borrow().session.doc.beam_pins.clone();
    let Some(pin) = pins.get_mut(i) else { return false };
    if name.is_empty() {
        return false;
    }
    if pin.name == name {
        return true;
    }
    pin.name = name.into();
    set_pins(ui, app, models, pins, "Rename pin");
    true
}

/// Ticks or unticks pin `i`; a third tick replaces the oldest.
pub fn toggle_check(ui: &AppWindow, app: &AppState, i: usize) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(k) = s.checked.iter().position(|&c| c == i) {
            s.checked.remove(k);
        } else {
            if s.checked.len() == 2 {
                s.checked.remove(0);
            }
            s.checked.push(i);
        }
    });
    refresh_pins(ui, app);
}

#[cfg(test)]
mod tests {
    use lab_core::NodeId;

    use super::*;

    fn spot(distance: f64, w: f64, peak: f64) -> Spot {
        Spot { source: NodeId(1), distance, wx: w, wy: w, peak, power: 1.0, wavelength_nm: 780.0, passes: 1 }
    }

    #[test]
    fn compare_text_reports_the_differences() {
        let text = compare_text(&spot(100.0, 0.5, 1.0), &spot(350.0, 0.75, 0.25), 5.0, LengthUnit::Millimetre);
        for want in ["Along the path +250 mm", "Ø 1 mm → 1.5 mm  +0.5 mm (+50 %)", "Peak ×0.25", "5 mm wide"] {
            assert!(text.contains(want), "{want} missing in {text}");
        }
        let back = compare_text(&spot(350.0, 0.75, 1.0), &spot(100.0, 0.5, 1.0), 5.0, LengthUnit::Millimetre);
        assert!(back.contains("Along the path −250 mm") && back.contains("−0.5 mm (-33 %)"), "{back}");
    }
}
