//! Beam profile tab of the bottom dock: the caustic (±w along the optical path) of one beam path,
//! the optics on it with their symbols and aperture caps, the waists, power and polarization,
//! Beam Camera pins and a hover readout; a tree menu of every path (branching at splitters), and
//! "Overlay all". The shown path is outlined in yellow in the setup view; a path under the pointer
//! in the menu, dashed. The path logic is `lab_app::beam_paths`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;

use lab_app::beam_paths::{self, PathView, RowKind};
use lab_core::SelectionTarget;
use lab_core::glam::DVec3;
use lab_optics::Trace;
use lab_ui::{AppWindow, ProfileLabel, ProfileOptic, ProfilePower, ProfileRow, ProfileTick, ProfileTrace};
use lab_viewport::ViewportRequest;
use slint::{Color, ComponentHandle, Image, ModelRc, VecModel};

use crate::app_state::AppState;

/// Paths drawn at once with "Overlay all".
const MAX_OVERLAY: usize = 8;
/// Closest two optic names (or power labels) may sit, in plot units (1000 across).
const LABEL_GAP: f64 = 75.0;
/// Overlay colours after the first path's own (wavelength) colour.
const PALETTE: [u32; 7] = [0x39c5e0, 0xff5fa2, 0x5fd38d, 0xffb340, 0xa0a8ff, 0xe0e05f, 0xff7b5f];

#[derive(Default)]
struct State {
    /// The path picked in the menu or by a splitter chip; `None` follows the selection.
    picked: Option<String>,
    /// The selection the last fill saw: a new selection on a beam drops `picked`.
    seen: Option<SelectionTarget>,
    folded: HashSet<String>,
    overlay: bool,
    /// The drawn path, its plot scale (zmax, ymax) and the world lines of the shown path.
    view: Option<PathView>,
    scale: (f64, f64),
    selected_lines: Vec<(DVec3, DVec3)>,
    preview_lines: Vec<(DVec3, DVec3)>,
    /// The outline is shown in the view (so it is cleared once).
    outlined: bool,
    probe: Option<DVec3>,
    symbols: HashMap<String, Option<Image>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_profile_hover(move |x| {
        let Some(ui) = w.upgrade() else { return };
        hover(&ui, &a.borrow(), x as f64);
    });
    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_profile_row_hover(move |key| {
        let Some(ui) = w.upgrade() else { return };
        let a = a.borrow();
        let lines = beam_paths::paths(&a.beams).into_iter().find(|p| beam_paths::key(&a.beams, p) == key.as_str()).map(|p| beam_paths::lines(&a.beams, &p)).unwrap_or_default();
        STATE.with(|s| s.borrow_mut().preview_lines = lines);
        sync(&ui, &a);
    });
}

/// The dock's actions: `profile.pick.<key>`, `profile.fold.<key>`, `profile.overlay`, `profile.sync`.
pub fn action(ui: &AppWindow, app: &AppState, id: &str) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(key) = id.strip_prefix("profile.pick.") {
            s.picked = Some(key.to_string());
            s.preview_lines.clear();
        } else if let Some(key) = id.strip_prefix("profile.fold.") {
            if !s.folded.remove(key) {
                s.folded.insert(key.to_string());
            }
        } else if id == "profile.overlay" {
            s.overlay = !s.overlay;
        }
    });
    if id == "profile.sync" {
        sync(ui, app);
    } else {
        crate::bottom_dock::fill(ui, app);
        crate::beams::fill_recalculate(ui, app);
    }
}

/// The laser of the path picked in the menu, while that path exists.
pub fn picked_laser(app: &AppState) -> Option<lab_core::NodeId> {
    let picked = STATE.with(|s| s.borrow().picked.clone())?;
    let path = beam_paths::paths(&app.beams).into_iter().find(|p| beam_paths::key(&app.beams, p) == picked)?;
    Some(app.beams.segments[path[0]].source)
}

/// The laser of the path the dock shows (outlined in yellow in the view).
pub fn shown_laser(app: &AppState) -> Option<lab_core::NodeId> {
    let path = main_path(app, &beam_paths::paths(&app.beams))?;
    Some(app.beams.segments[path[0]].source)
}

/// "Overlay all" is on.
pub fn overlay() -> bool {
    STATE.with(|s| s.borrow().overlay)
}

fn hex(rgb: u32) -> Color {
    Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The wavelength's colour, lifted so violet and deep red read on the dark dock.
fn wavelength_color(nm: f64) -> Color {
    let c = u32::from_str_radix(lab_app::svg::wavelength_color(nm).trim_start_matches('#'), 16).unwrap_or(0x8b7cf6);
    let lift = |v: u32| (v as f64 + (255.0 - v as f64) * 0.35) as u8;
    Color::from_rgb_u8(lift((c >> 16) & 255), lift((c >> 8) & 255), lift(c & 255))
}

/// 1, 2 or 5 times a power of ten, so about `n` steps cover `span`.
fn nice_step(span: f64, n: f64) -> f64 {
    let raw = (span / n).max(1e-9);
    let p = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|s| *s >= raw).unwrap_or(10.0 * p)
}

fn number(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The path to draw: the picked one while it exists, else the strongest path through the
/// selected part, else the first source's strongest path.
fn main_path(app: &AppState, all: &[Vec<usize>]) -> Option<Vec<usize>> {
    let trace = &app.beams;
    let selection = app.session.selection;
    let picked = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.seen != selection {
            s.seen = selection;
            let on_beam = matches!(selection, Some(SelectionTarget::Node(id)) if trace.segments.iter().any(|g| g.hit.as_ref().is_some_and(|(n, _)| *n == id)));
            if on_beam {
                s.picked = None;
            }
        }
        s.picked.clone()
    });
    if let Some(p) = picked.and_then(|k| all.iter().find(|p| beam_paths::key(trace, p) == k)) {
        return Some(p.clone());
    }
    let through = match selection {
        Some(SelectionTarget::Node(id)) => trace.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == id)).or_else(|| trace.segments.iter().position(|s| s.source == id)),
        _ => None,
    };
    through.or((!trace.segments.is_empty()).then_some(0)).map(|i| beam_paths::strongest_through(trace, i))
}

fn symbol_image(app: &AppState, node: lab_core::NodeId) -> Option<Image> {
    let n = app.session.doc.node(node)?;
    let def = app.catalog.get(&n.part)?;
    let auto = || {
        let kind = def.optical_ports.first().map(|p| p.kind.as_str());
        let generator = match &def.geometry {
            lab_core::part::Geometry::Parametric { generator, .. } => Some(generator.as_str()),
            _ => None,
        };
        let focal = def.meta.get("focal_length_mm").and_then(|f| f.trim().parse::<f64>().ok()).filter(|_| kind == Some("lens"));
        let lens = lab_app::svg_symbols::lens_shape(&def.name, def.meta.get("lens_shape").map(String::as_str), focal);
        lab_app::svg_symbols::symbol_for(&n.part, kind, generator, Some(lens))
    };
    let symbol = n.symbol_2d.as_deref().and_then(lab_app::svg_symbols::symbol).or_else(auto)?;
    STATE.with(|s| {
        s.borrow_mut()
            .symbols
            .entry(symbol.id.clone())
            .or_insert_with(|| {
                let [x0, y0, x1, y1] = symbol.bbox;
                let svg = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x0} {y0} {} {}" fill="none" stroke="currentColor" color="#c9ced8" stroke-width="0.8" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
                    x1 - x0,
                    y1 - y0,
                    symbol.inner
                );
                Image::load_from_svg_data(svg.as_bytes()).ok()
            })
            .clone()
    })
}

/// Fills the Beam profile tab; returns the shown path's length (`None`: nothing to plot).
pub fn fill(ui: &AppWindow, a: &AppState) -> Option<f64> {
    let doc = &a.session.doc;
    let trace = &a.beams;
    let catalog = a.catalog.clone();
    let (_, ports) = lab_optics::scene(doc, &|p| catalog.get(p).cloned());
    let all = beam_paths::paths(trace);
    let main = main_path(a, &all).and_then(|p| beam_paths::view(doc, trace, &ports, &p));
    let (overlay, folded) = STATE.with(|s| (s.borrow().overlay, s.borrow().folded.clone()));

    // The path menu.
    let mut colors: HashMap<String, Color> = HashMap::new();
    let main_key = main.as_ref().map(|v| v.key.clone()).unwrap_or_default();
    let mut views: Vec<PathView> = main.iter().cloned().collect();
    if overlay {
        for p in &all {
            if views.len() >= MAX_OVERLAY {
                break;
            }
            if beam_paths::key(trace, p) != main_key
                && let Some(v) = beam_paths::view(doc, trace, &ports, p)
            {
                views.push(v);
            }
        }
    }
    for (i, v) in views.iter().enumerate() {
        colors.insert(v.key.clone(), if i == 0 { wavelength_color(v.wavelength_nm) } else { hex(PALETTE[(i - 1) % PALETTE.len()]) });
    }
    let rows: Vec<ProfileRow> = beam_paths::rows(doc, trace, &ports, &folded)
        .into_iter()
        .map(|r| {
            let nm = trace.segments.iter().position(|s| s.source == r.source).map_or(780.0, |i| trace.segments[i].wavelength_nm);
            ProfileRow {
                level: r.level as i32,
                kind: match r.kind {
                    RowKind::Source => 0,
                    RowKind::Branch => 1,
                    RowKind::Leaf => 2,
                },
                color: colors.get(&r.key).copied().unwrap_or_else(|| wavelength_color(nm)),
                selected: r.kind == RowKind::Leaf && r.key == main_key,
                text: r.text.into(),
                detail: r.detail.into(),
                key: r.key.into(),
                folded: r.folded,
                weak: r.weak,
            }
        })
        .collect();
    ui.set_profile_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_profile_overlay(overlay);

    let Some(v) = main else {
        clear(ui);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.view = None;
            s.selected_lines.clear();
        });
        sync(ui, a);
        return None;
    };

    // Scale: the beam with room for the caps that matter.
    let zmax = views.iter().map(|v| v.length).fold(0.0, f64::max).max(1e-6);
    let wmax = views.iter().map(PathView::max_radius).fold(0.0, f64::max).max(1e-6);
    let caps = v.optics.iter().filter(|o| o.fill() > 0.5).map(|o| o.aperture / 2.0).fold(0.0, f64::max);
    let ymax = (wmax * 1.3).max(caps * 1.08);
    let x = |z: f64| z / zmax * 1000.0;
    let y = |w: f64| 500.0 - w / ymax * 460.0;

    let traces: Vec<ProfileTrace> = views
        .iter()
        .map(|t| {
            let (mut band, mut edge) = (String::new(), String::new());
            for (i, (z, w)) in t.points.iter().enumerate() {
                let _ = write!(band, "{} {:.2} {:.2} ", if i == 0 { "M" } else { "L" }, x(*z), y(*w));
                let _ = write!(edge, "{} {:.2} {:.2} ", if i == 0 { "M" } else { "L" }, x(*z), y(*w));
            }
            for (i, (z, w)) in t.points.iter().rev().enumerate() {
                let _ = write!(band, "L {:.2} {:.2} ", x(*z), y(-*w));
                let _ = write!(edge, "{} {:.2} {:.2} ", if i == 0 { "M" } else { "L" }, x(*z), y(-*w));
            }
            band.push('Z');
            ProfileTrace { band: band.into(), edge: edge.into(), color: colors[&t.key], label: t.title.clone().into() }
        })
        .collect();

    // Axes and grid.
    let mut grid = String::new();
    let ystep = nice_step(ymax, 2.0);
    let mut y_ticks = Vec::new();
    let mut k = -(ymax / ystep).floor();
    while k * ystep <= ymax + 1e-9 {
        let w = k * ystep;
        let _ = write!(grid, "M 0 {:.2} L 1000 {:.2} ", y(w), y(w));
        let label = if w.abs() < 1e-12 { "0".into() } else if w > 0.0 { format!("+{}", number(w)) } else { format!("−{}", number(-w)) };
        y_ticks.push(ProfileTick { pos: y(w) as f32, label: label.into() });
        k += 1.0;
    }
    let xstep = nice_step(zmax, 7.0);
    let x_ticks: Vec<ProfileTick> = (0..=((zmax / xstep).floor() as usize)).filter(|i| x(*i as f64 * xstep) <= 860.0).map(|i| ProfileTick { pos: x(i as f64 * xstep) as f32, label: number(i as f64 * xstep).into() }).collect();

    let dashed = |out: &mut String, x0: f64, y0: f64, x1: f64, y1: f64, dash: f64| {
        let n = (((x1 - x0).hypot(y1 - y0)) / dash / 1.8).ceil().max(1.0) as usize;
        for i in 0..n {
            let (t0, t1) = (i as f64 / n as f64, (i as f64 + 0.55) / n as f64);
            let _ = write!(out, "M {:.2} {:.2} L {:.2} {:.2} ", x0 + (x1 - x0) * t0, y0 + (y1 - y0) * t0, x0 + (x1 - x0) * t1, y0 + (y1 - y0) * t1);
        }
    };

    // Optics: lane, guides and aperture caps.
    let mut labels: Vec<ProfileLabel> = Vec::new();
    let label = |x: f64, y: f64, text: String, kind: i32, key: String| ProfileLabel { x: x as f32, y: y as f32, text: text.into(), kind, key: key.into() };
    let (mut guides, mut cap_ok, mut cap_amber, mut cap_red) = (String::new(), String::new(), String::new(), String::new());
    let mut optics = Vec::new();
    // Names and off-scale arrows that would overlap the one before are left out (hover shows all).
    let (mut named_at, mut arrow_at) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for o in &v.optics {
        let ox = x(o.z);
        dashed(&mut guides, ox, 0.0, ox, 1000.0, 14.0);
        let image = symbol_image(a, o.node);
        let name = if ox - named_at >= LABEL_GAP {
            named_at = ox;
            o.label.clone()
        } else {
            String::new()
        };
        optics.push(ProfileOptic { x: ox as f32, label: name.into(), has_image: image.is_some(), image: image.unwrap_or_default() });
        let fill = o.fill();
        if fill <= 0.0 {
            continue;
        }
        let r = o.aperture / 2.0;
        if r > ymax {
            if ox - arrow_at >= LABEL_GAP * 0.6 {
                arrow_at = ox;
                labels.push(label(ox, 4.0, format!("↑Ø{}", number(o.aperture)), 3, String::new()));
            }
            continue;
        }
        let path = if fill > 0.8 { &mut cap_red } else if fill > 0.5 { &mut cap_amber } else { &mut cap_ok };
        for w in [r, -r] {
            let dir = if w > 0.0 { 18.0 } else { -18.0 };
            let _ = write!(path, "M {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2} ", ox - 6.0, y(w) + dir, ox - 6.0, y(w), ox + 6.0, y(w), ox + 6.0, y(w) + dir);
        }
        if fill > 0.5 {
            labels.push(label(ox, y(r), format!("Ø{} · {:.0} %", number(o.aperture), fill * 100.0), if fill > 0.8 { 2 } else { 1 }, String::new()));
        }
    }

    // Waists with their Rayleigh range, for the shown path; dots for the others.
    let mut rayleigh = String::new();
    for (i, t) in views.iter().enumerate() {
        for wst in &t.waists {
            labels.push(label(x(wst.z), 500.0, String::new(), 7, String::new()));
            if i > 0 {
                continue;
            }
            labels.push(label(x(wst.z), y(-wst.w0), format!("w0 {} mm @ {:.0} mm", number(wst.w0), wst.z), 0, String::new()));
            if 2.0 * wst.zr < 0.6 * zmax {
                let (x0, x1) = (x((wst.z - wst.zr).max(0.0)), x((wst.z + wst.zr).min(v.length)));
                let _ = write!(rayleigh, "M {x0:.2} 0 L {x1:.2} 0 L {x1:.2} 1000 L {x0:.2} 1000 Z ");
            }
        }
    }

    // The other outputs of splitters, passes and pins.
    let mut stubs = String::new();
    for s in &v.stubs {
        let sx = x(s.z);
        dashed(&mut stubs, sx, 500.0, sx + 30.0, 140.0, 10.0);
        labels.push(label(sx + 30.0, 140.0, s.text.clone(), 4, s.key.clone()));
    }
    let mut passes = String::new();
    for (i, p) in v.passes.iter().enumerate() {
        dashed(&mut passes, x(*p), 0.0, x(*p), 1000.0, 10.0);
        labels.push(label(x(*p), 1000.0, format!("← pass {} | pass {} →", i + 1, i + 2), 6, String::new()));
    }
    let mut pins = String::new();
    for (i, pin) in doc.beam_pins.iter().enumerate() {
        if let Some(z) = beam_paths::z_of(trace, &v, pin.at) {
            let _ = write!(pins, "M {:.2} 30 L {:.2} 1000 ", x(z), x(z));
            labels.push(label(x(z), 0.0, (i + 1).to_string(), 5, String::new()));
        }
    }

    let power: Vec<ProfilePower> = v
        .power
        .iter()
        .map(|r| ProfilePower { x0: x(r.z0) as f32, x1: x(r.z1) as f32, label: if x(r.z1) - x(r.z0) >= LABEL_GAP { format!("{} · {}", beam_paths::percent(r.share), r.pol) } else { String::new() }.into(), share: r.share as f32 })
        .collect();

    // Tightest aperture card.
    match v.tightest() {
        Some(o) => {
            let fill = o.fill();
            ui.set_profile_tightest_name(format!("{} · beam fills {:.0} %", o.label, fill * 100.0).into());
            ui.set_profile_tightest_detail(
                format!("Ø{} mm clear aperture{}", number(o.aperture), if fill > 0.8 { ", clipping" } else if fill > 0.5 { ", little margin" } else { ", plenty of margin" }).into(),
            );
            ui.set_profile_tightest_level(if fill > 0.8 { 2 } else if fill > 0.5 { 1 } else { 0 });
        }
        None => {
            ui.set_profile_tightest_name("—".into());
            ui.set_profile_tightest_detail("No aperture on this path".into());
            ui.set_profile_tightest_level(0);
        }
    }

    ui.set_profile_title(v.title.clone().into());
    ui.set_profile_color(colors[&v.key]);
    ui.set_profile_traces(ModelRc::new(VecModel::from(traces)));
    ui.set_profile_grid_path(grid.into());
    ui.set_profile_rayleigh_path(rayleigh.into());
    ui.set_profile_guide_path(guides.into());
    ui.set_profile_cap_ok_path(cap_ok.into());
    ui.set_profile_cap_amber_path(cap_amber.into());
    ui.set_profile_cap_red_path(cap_red.into());
    ui.set_profile_stub_path(stubs.into());
    ui.set_profile_pass_path(passes.into());
    ui.set_profile_pin_path(pins.into());
    ui.set_profile_optics(ModelRc::new(VecModel::from(optics)));
    ui.set_profile_labels(ModelRc::new(VecModel::from(labels)));
    ui.set_profile_x_ticks(ModelRc::new(VecModel::from(x_ticks)));
    ui.set_profile_y_ticks(ModelRc::new(VecModel::from(y_ticks)));
    ui.set_profile_power(ModelRc::new(VecModel::from(power)));
    let length = v.length;
    let lines = beam_paths::lines(trace, &v.segs);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.view = Some(v);
        s.scale = (zmax, ymax);
        s.selected_lines = lines;
    });
    set_probe(ui, trace);
    sync(ui, a);
    Some(length)
}

fn clear(ui: &AppWindow) {
    ui.set_profile_title("".into());
    ui.set_profile_traces(ModelRc::new(VecModel::from(Vec::<ProfileTrace>::new())));
    for set in [
        AppWindow::set_profile_grid_path,
        AppWindow::set_profile_rayleigh_path,
        AppWindow::set_profile_guide_path,
        AppWindow::set_profile_cap_ok_path,
        AppWindow::set_profile_cap_amber_path,
        AppWindow::set_profile_cap_red_path,
        AppWindow::set_profile_stub_path,
        AppWindow::set_profile_pass_path,
        AppWindow::set_profile_pin_path,
    ] {
        set(ui, "".into());
    }
    ui.set_profile_optics(ModelRc::new(VecModel::from(Vec::<ProfileOptic>::new())));
    ui.set_profile_labels(ModelRc::new(VecModel::from(Vec::<ProfileLabel>::new())));
    ui.set_profile_x_ticks(ModelRc::new(VecModel::from(Vec::<ProfileTick>::new())));
    ui.set_profile_y_ticks(ModelRc::new(VecModel::from(Vec::<ProfileTick>::new())));
    ui.set_profile_power(ModelRc::new(VecModel::from(Vec::<ProfilePower>::new())));
    ui.set_profile_tightest_name("—".into());
    ui.set_profile_tightest_detail("".into());
    ui.set_profile_hover_x(-1.0);
    ui.set_profile_probe_x(-1.0);
}

/// The plot's hover line at `x` (0..1000 across the plot; negative: the pointer left).
fn hover(ui: &AppWindow, app: &AppState, x: f64) {
    let reading = STATE.with(|s| {
        let s = s.borrow();
        let v = s.view.as_ref().filter(|_| x >= 0.0)?;
        let (zmax, ymax) = s.scale;
        let z = (x / 1000.0 * zmax).clamp(0.0, v.length);
        beam_paths::reading(&app.beams, v, z).map(|r| (r, z, ymax, zmax, v.passes.len()))
    });
    let Some((r, z, ymax, zmax, passes)) = reading else {
        ui.set_profile_hover_x(-1.0);
        app.send(ViewportRequest::ProfileProbe(None));
        return;
    };
    let y = |w: f64| (500.0 - w / ymax * 460.0) as f32;
    let curvature = if r.r.is_infinite() || r.r.abs() > 1e7 {
        "∞ (flat)".to_string()
    } else if r.r.abs() >= 1e4 {
        format!("{:+.1} m", r.r / 1000.0)
    } else {
        format!("{:+.0} mm", r.r)
    };
    let pass = if passes > 0 { format!(" · pass {}", r.pass) } else { String::new() };
    ui.set_profile_hover_x((z / zmax * 1000.0) as f32);
    ui.set_profile_hover_top(y(r.w));
    ui.set_profile_hover_bottom(y(-r.w));
    ui.set_profile_hover_text(
        format!("z  {z:.1} mm{pass}\nØ 1/e²  {} mm\nR  {curvature}\nPower  {} of source\n● shown in the view", number(2.0 * r.w), beam_paths::percent(r.share)).into(),
    );
    app.send(ViewportRequest::ProfileProbe(Some(r.at)));
}

/// The Beam Camera probe moved: mark it on the plot when it is on the shown path.
pub fn on_probe(ui: &AppWindow, app: &AppState, at: Option<DVec3>) {
    STATE.with(|s| s.borrow_mut().probe = at);
    set_probe(ui, &app.beams);
}

fn set_probe(ui: &AppWindow, trace: &Trace) {
    let x = STATE.with(|s| {
        let s = s.borrow();
        let (v, at) = (s.view.as_ref()?, s.probe?);
        beam_paths::z_of(trace, v, at).map(|z| z / s.scale.0 * 1000.0)
    });
    ui.set_profile_probe_x(x.map_or(-1.0, |x| x as f32));
}

/// Outlines the shown path in the setup view while the dock shows the Beam profile tab.
fn sync(ui: &AppWindow, app: &AppState) {
    let on = ui.get_bottom_open() && ui.get_bottom_tab() == crate::bottom_dock::PROFILE;
    let request = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if on {
            s.outlined = true;
            Some((s.selected_lines.clone(), s.preview_lines.clone()))
        } else if std::mem::take(&mut s.outlined) {
            s.preview_lines.clear();
            Some((Vec::new(), Vec::new()))
        } else {
            None
        }
    });
    if let Some((selected, preview)) = request {
        if !on {
            app.send(ViewportRequest::ProfileProbe(None));
        }
        app.send(ViewportRequest::BeamPathOutline { selected, preview });
    }
}

/// Opens the bottom dock on the Beam profile tab.
pub fn open(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    crate::bottom_dock::show(ui, crate::bottom_dock::PROFILE);
    let a = app.borrow();
    crate::bottom_dock::fill(ui, &a);
    if a.beams.segments.is_empty() {
        crate::controller::show_toast(ui, &a, "No beam to plot: place a laser, switch it on and recalculate the beams.", false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_steps() {
        assert_eq!(nice_step(0.8, 2.0), 0.5);
        assert_eq!(nice_step(722.0, 7.0), 200.0);
        assert_eq!(nice_step(1680.0, 7.0), 500.0);
        assert_eq!(number(0.4000), "0.4");
        assert_eq!(number(25.4), "25.4");
    }
}

