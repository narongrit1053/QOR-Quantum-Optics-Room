//! Laser beams in the app (M6-PLAN B): the last calculated beams ([`BeamStore`]), which every view
//! and panel shows until the next calculation, and the inspector's beam at the selection.

use std::collections::BTreeSet;

use lab_app::{EditError, EditFieldData, EditOutcome};
use lab_core::part::ParamValue;
use lab_core::units::format_length_with_unit;
use lab_core::{Command, Document, Node, NodeId, Platform, SelectionTarget};
use lab_optics::{PortKind, Segment, Trace};
use lab_ui::AppWindow;
use lab_viewport::{BeamKey, ViewportRequest};

use crate::app_state::AppState;
use crate::ui_models::{self, UiModels};

/// Laser parameters on the source node: (key, label, unit, default).
const PARAMS: [Param; 5] = [
    ("beam_wavelength_nm", "Wavelength", "nm", 780.0),
    ("beam_waist_mm", "Waist (1/e²)", "mm", 0.5),
    ("beam_m2", "M²", "", 1.0),
    ("beam_pol_angle_deg", "Polarization angle", "°", 0.0),
    ("beam_pol_ellipticity_deg", "Ellipticity", "°", 0.0),
];
const WAVEPLATE_PARAMS: [Param; 1] = [("wp_angle_deg", "Fast axis", "°", 0.0)];
const ISOLATOR_PARAMS: [Param; 1] = [("iso_angle_deg", "Input polarizer", "°", 0.0)];
const LENS_PARAMS: [Param; 1] = [("focal_length_mm", "Focal length", "mm", 0.0)];
const BS_PARAMS: [Param; 1] = [("bs_reflect", "Reflects", "0-1", lab_optics::DEFAULT_REFLECT)];
const POLARIZER_PARAMS: [Param; 1] = [("pol_angle_deg", "Pass axis", "°", 0.0)];
const DICHROIC_PARAMS: [Param; 2] = [
    ("dichroic_cutoff_nm", "Cutoff", "nm", lab_optics::DEFAULT_CUTOFF_NM),
    ("dichroic_reflect_above", "Reflects above cutoff", "1 = yes", 0.0),
];
const AOM_PARAMS: [Param; 2] = [
    ("aom_deflection_deg", "Deflection", "°", lab_optics::DEFAULT_AOM_DEFLECTION_DEG),
    ("aom_efficiency", "1st-order efficiency", "0-1", lab_optics::DEFAULT_AOM_EFFICIENCY),
];
/// A fiber coupler: the output collimator it feeds (by name) and the beam it emits there.
const FIBER_PARAMS: [Param; 2] = [("linked_to", "Fiber output", "", 0.0), ("fiber_mfd_mm", "Mode field Ø", "mm", lab_optics::DEFAULT_FIBER_MFD)];
/// A detector's quantum efficiency (0 to 1, used by quantum modes export).
const DETECTOR_PARAMS: [Param; 1] = [("detector_efficiency", "Efficiency", "0-1", 1.0)];

type Param = (&'static str, &'static str, &'static str, f64);

/// The editable beam params of node `id` by its port kinds (a laser wins over the rest).
fn params_of(app: &AppState, id: NodeId) -> &'static [Param] {
    let def = app.session.doc.node(id).and_then(|n| app.catalog.get(&n.part));
    let kinds: Vec<_> = def.map(|d| d.optical_ports.iter().map(|p| PortKind::of(&p.kind, d)).collect()).unwrap_or_default();
    if kinds.contains(&PortKind::Source) {
        &PARAMS
    } else if kinds.iter().any(|k| matches!(k, PortKind::Hwp | PortKind::Qwp)) {
        &WAVEPLATE_PARAMS
    } else if kinds.contains(&PortKind::Isolator) {
        &ISOLATOR_PARAMS
    } else if kinds.contains(&PortKind::Lens) {
        &LENS_PARAMS
    } else if kinds.contains(&PortKind::Bs) {
        &BS_PARAMS
    } else if kinds.contains(&PortKind::Polarizer) {
        &POLARIZER_PARAMS
    } else if kinds.contains(&PortKind::Dichroic) {
        &DICHROIC_PARAMS
    } else if kinds.contains(&PortKind::Aom) {
        &AOM_PARAMS
    } else if def.is_some_and(|d| d.optical_ports.iter().any(|p| p.kind == "fiber")) {
        &FIBER_PARAMS
    } else if def.is_some_and(|d| d.optical_ports.iter().any(|p| p.kind == "detector")) {
        &DETECTOR_PARAMS
    } else {
        &[]
    }
}

/// The last calculated beams. Edits never change them: they stay as they were until the user (or an
/// agent) recalculates, and an edit only takes the "up to date" mark from every laser.
#[derive(Default)]
pub struct BeamStore {
    /// The last mesh-blocked result of each laser, also of those now off or deleted.
    stored: Trace,
    /// Lasers whose stored result was made for the scene as it is now.
    current: BTreeSet<NodeId>,
    /// Counts the edits that can change a beam, so a result knows which scene it was made for.
    scene: u64,
    /// The key of the last calculation asked for, until its result is in.
    running: Option<BeamKey>,
    /// This project's beams were asked for at least once.
    asked: bool,
}

impl BeamStore {
    pub fn running(&self) -> bool {
        self.running.is_some()
    }
}

fn beam_key(app: &AppState) -> BeamKey {
    (app.doc_token, app.beam_store.scene)
}

/// Lasers that are switched on, in document order.
pub fn lasers_on(app: &AppState) -> Vec<NodeId> {
    app.session.doc.nodes.iter().filter(|n| is_laser(app, n.id) && is_on(app, n.id)).map(|n| n.id).collect()
}

/// Brings `app.beams` (what every view and panel shows) and `app.beams_stale` in line with the
/// stored result: the beams of lasers that exist and are on. Tells the 3D view when they changed.
fn show(app: &mut AppState) {
    let on = lasers_on(app);
    let segments = app.beam_store.stored.segments.iter().filter(|s| on.contains(&s.source)).cloned().collect();
    let beams = Trace { segments };
    let stale: Vec<NodeId> = on.into_iter().filter(|id| !app.beam_store.current.contains(id)).collect();
    if app.beams != beams || app.beams_stale != stale {
        app.beams = beams;
        app.beams_stale = stale;
        app.send(ViewportRequest::ShowBeams { trace: app.beams.clone(), stale: app.beams_stale.clone() });
    }
}

/// Every laser is out of date: a part may have entered any beam.
pub fn mark_out_of_date(app: &mut AppState) {
    app.beam_store.scene += 1;
    app.beam_store.current.clear();
    show(app);
}

/// After an edit, undo or redo of the document that was `old`. `new_ids`: the edit gives new parts
/// ids of its own, so a laser with an id that was used before starts without a beam.
pub fn edited(app: &mut AppState, old: &Document, new_ids: bool) {
    if same_scene(old, &app.session.doc) {
        return;
    }
    if new_ids {
        let doc = &app.session.doc;
        app.beam_store.stored.segments.retain(|s| old.node(s.source).is_some() || doc.node(s.source).is_none());
    }
    mark_out_of_date(app);
}

/// Whether the beams are the same in both: names, notes, locks, colours, pins, the room and the 2D
/// diagram (its settings, a part's symbol) do not touch a beam.
fn same_scene(old: &Document, new: &Document) -> bool {
    let node = |o: &Node, n: &Node| {
        o == n || {
            let mut o = o.clone();
            (o.name, o.note, o.symbol_2d) = (n.name.clone(), n.note.clone(), n.symbol_2d.clone());
            (o.locked, o.select_lock, o.pickable, o.finish) = (n.locked, n.select_lock, n.pickable, n.finish.clone());
            o == *n
        }
    };
    let platform = |o: &Platform, n: &Platform| {
        o == n || {
            let mut o = o.clone();
            (o.name, o.select_lock, o.hole_grid) = (n.name.clone(), n.select_lock, n.hole_grid.clone());
            o == *n
        }
    };
    old.nodes.len() == new.nodes.len()
        && old.platforms.len() == new.platforms.len()
        && old.nodes.iter().zip(&new.nodes).all(|(o, n)| node(o, n))
        && old.platforms.iter().zip(&new.platforms).all(|(o, n)| platform(o, n))
}

/// Asks the 3D view to calculate every laser (`None`) or only these. The result arrives in
/// [`calculated`] with the returned key, or a newer one when requests were joined.
pub fn recalculate(app: &mut AppState, lasers: Option<Vec<NodeId>>) -> BeamKey {
    let key = beam_key(app);
    app.beam_store.asked = true;
    app.beam_store.running = Some(key);
    app.send(ViewportRequest::RecalculateBeams { lasers, key });
    key
}

/// Calculates a project's beams the first time something shows them.
pub fn first_calculation(app: &mut AppState) {
    if !app.beam_store.asked {
        recalculate(app, None);
    }
}

/// Another project was opened (`doc_token` is its own): nothing of the old beams stays.
pub fn opened(app: &mut AppState) {
    app.beam_store = BeamStore { scene: app.beam_store.scene, ..Default::default() };
    show(app);
    if app.settings.show_beams {
        first_calculation(app);
    }
}

/// `ViewportEvent::BeamsTraced`: keeps the beams of `lasers`. They are up to date only when nothing
/// was edited since the calculation was asked for. False: it belongs to a project no longer open.
pub fn calculated(app: &mut AppState, key: BeamKey, lasers: &[NodeId], trace: &Trace) -> bool {
    if key.0 != app.doc_token {
        return false;
    }
    if app.beam_store.running == Some(key) {
        app.beam_store.running = None;
    }
    app.beam_store.stored.replace(lasers, trace);
    if key == beam_key(app) {
        app.beam_store.current.extend(lasers);
    }
    show(app);
    true
}

/// "" while every beam is up to date, else the label over the 3D view and the diagram.
pub fn note(app: &AppState) -> String {
    let (stale, all) = (&app.beams_stale, lasers_on(app).len());
    match stale[..] {
        [] => String::new(),
        _ if app.beam_store.running() => "Calculating beams…".into(),
        [one] if all > 1 => format!("Beams out of date: {}", app.session.doc.node(one).map_or("a laser", |n| n.name.as_str())),
        _ if stale.len() < all => format!("Beams out of date: {} of {all} lasers", stale.len()),
        _ => "Beams out of date".into(),
    }
}

/// The lasers "Recalculate path" can start from: the one of the path picked in the open Beam
/// profile, else those through the selected part or its stack, else the one of the path the
/// open Beam profile shows. A frozen beam keeps its laser, so this also works when every mirror has
/// moved away.
pub fn path_lasers(ui: &AppWindow, app: &AppState) -> Vec<NodeId> {
    let profile = ui.get_bottom_open() && ui.get_bottom_tab() == crate::bottom_dock::PROFILE;
    if let Some(laser) = profile.then(|| crate::profile_panel::picked_laser(app)).flatten() {
        return vec![laser];
    }
    let mut lasers = match app.session.selection {
        Some(SelectionTarget::Node(id)) => lasers_through_stack(app, id),
        _ => Vec::new(),
    };
    if lasers.is_empty() && profile {
        lasers.extend(crate::profile_panel::shown_laser(app));
    }
    lasers
}

/// The lasers through part `id`; for a base, post or mount without a beam of its own, those through
/// the parts it stands together with.
pub fn lasers_through_stack(app: &AppState, id: NodeId) -> Vec<NodeId> {
    let own = lasers_through(app, id);
    if !own.is_empty() {
        return own;
    }
    let (doc, mut out) = (&app.session.doc, Vec::new());
    let base = doc.chain_root(id);
    for part in std::iter::once(base).chain(doc.descendants(base)) {
        for laser in lasers_through(app, part) {
            if !out.contains(&laser) {
                out.push(laser);
            }
        }
    }
    out
}

/// The lasers whose shown beam ends on (or comes from) part `id`.
pub fn lasers_through(app: &AppState, id: NodeId) -> Vec<NodeId> {
    let on = |s: &Segment| s.source == id || s.blocked == Some(id) || s.hit.as_ref().is_some_and(|h| h.0 == id);
    let mut out: Vec<NodeId> = Vec::new();
    for s in app.beams.segments.iter().filter(|s| on(s)) {
        if !out.contains(&s.source) {
            out.push(s.source);
        }
    }
    if out.is_empty() && is_laser(app, id) && is_on(app, id) {
        out.push(id);
    }
    out
}

/// The out-of-date label and what "Recalculate path" offers.
pub fn fill_recalculate(ui: &AppWindow, app: &AppState) {
    ui.set_beams_stale(!app.beams_stale.is_empty());
    ui.set_beams_note(note(app).into());
    ui.set_beams_calculating(!app.beams_stale.is_empty() && app.beam_store.running());
    let lasers = path_lasers(ui, app);
    let name = |id: NodeId| app.session.doc.node(id).map_or_else(|| "laser".to_string(), |n| n.name.clone());
    ui.set_recalc_path_enabled(!lasers.is_empty());
    ui.set_recalc_path_tip(
        match lasers[..] {
            [] => "Recalculate path: select a part the beam reaches, or select the laser and use Calculate this laser".to_string(),
            [one] => format!("Recalculate path: every beam of {}", name(one)),
            _ => format!("Recalculate path: {} lasers pass through this part", lasers.len()),
        }
        .into(),
    );
    let mut rows = Vec::new();
    if lasers.len() > 1 {
        let row = |id: String, label: String| lab_ui::PresetRow { id: id.into(), group: "Lasers through this part".into(), label: label.into(), hint: "".into() };
        rows.push(row("path".into(), format!("All {}", lasers.len())));
        rows.extend(lasers.iter().map(|l| row(l.0.to_string(), name(*l))));
    }
    ui.set_recalc_path_lasers(slint::ModelRc::new(slint::VecModel::from(rows)));
}

/// `beam.recalc.<what>`: `path` (the selected part's or picked path's lasers), `laser` (the selected
/// one) or a laser's id. The error says why there is nothing to calculate.
pub fn recalculate_action(ui: &AppWindow, app: &mut AppState, what: &str) -> Result<(), &'static str> {
    let lasers = match (what, app.session.selection) {
        ("path", _) => path_lasers(ui, app),
        ("laser", Some(SelectionTarget::Node(id))) => vec![id],
        (id, _) => id.parse().map(NodeId).into_iter().collect(),
    };
    let lasers: Vec<NodeId> = lasers.into_iter().filter(|&id| is_laser(app, id) && is_on(app, id)).collect();
    if lasers.is_empty() {
        return Err(if what == "path" { "No beam reaches the selected part. Select its laser and use Calculate this laser." } else { "Select a laser that is switched on." });
    }
    app.beams_recalc_requested = true;
    recalculate(app, Some(lasers));
    fill_recalculate(ui, app);
    Ok(())
}

/// The Beam section for node `id`: hidden for parts without optical ports.
pub fn fill(ui: &AppWindow, app: &AppState, models: &UiModels, id: NodeId) {
    let doc = &app.session.doc;
    let ports = doc.node(id).and_then(|n| app.catalog.get(&n.part)).map(|d| &d.optical_ports);
    let laser = is_laser(app, id);
    let node = doc.node(id);
    let fields = params_of(app, id).iter().map(|(key, label, unit, default)| {
        let stored = node.and_then(|n| n.params.get(*key));
        let value = match (*key, stored) {
            ("linked_to", Some(v)) => v.as_f64().and_then(|i| doc.node(NodeId(i as u64))).map_or(String::new(), |n| n.name.clone()),
            ("linked_to", None) => String::new(),
            ("dichroic_reflect_above", v) => format!("{}", u8::from(matches!(v, Some(ParamValue::Flag(true))))),
            ("focal_length_mm", None) => format!("{}", part_focal(app, id).unwrap_or(lab_optics::DEFAULT_FOCAL_LENGTH)),
            ("fiber_mfd_mm", None) => format!("{}", part_fiber_mfd(app, id).unwrap_or(*default)),
            (_, v) => format!("{}", v.and_then(ParamValue::as_f64).unwrap_or(*default)),
        };
        EditFieldData {
            id: format!("beam.{key}"),
            label: (*label).into(),
            value,
            unit: (*unit).into(),
            enabled: true,
            invalid: false,
        }
    });
    ui_models::sync(&models.beam_fields, fields.map(ui_models::edit_field));
    let on = is_on(app, id);
    ui.set_beam_laser(laser);
    ui.set_beam_on(on);
    let text = match ports {
        None => String::new(),
        Some(p) if p.is_empty() => String::new(),
        _ if laser => String::new(),
        _ => {
            let old = lasers_through(app, id).iter().any(|l| app.beams_stale.contains(l));
            format!("{}{}", if old { "Out of date: from the last calculation.\n" } else { "" }, describe(&app.beams, id, app))
        }
    };
    ui.set_beam_text(text.into());
}

/// The part's own focal length (its `focal_length_mm` meta) when it has a usable one.
fn part_focal(app: &AppState, id: NodeId) -> Option<f64> {
    let def = app.session.doc.node(id).and_then(|n| app.catalog.get(&n.part))?;
    def.meta.get("focal_length_mm")?.parse().ok().filter(|f: &f64| f.is_finite() && *f != 0.0)
}

/// The part's own fiber mode field diameter (`fiber_mfd_mm` meta) when it has a usable one.
fn part_fiber_mfd(app: &AppState, id: NodeId) -> Option<f64> {
    let def = app.session.doc.node(id).and_then(|n| app.catalog.get(&n.part))?;
    def.meta.get("fiber_mfd_mm")?.trim().parse().ok().filter(|m: &f64| m.is_finite() && *m > 0.0)
}

/// Whether node `id`'s part has a mirror or dichroic optical port.
pub fn is_mirror(app: &AppState, id: NodeId) -> bool {
    let def = app.session.doc.node(id).and_then(|n| app.catalog.get(&n.part));
    def.is_some_and(|d| d.optical_ports.iter().any(|p| matches!(PortKind::of(&p.kind, d), PortKind::Mirror | PortKind::Dichroic)))
}

/// Whether node `id`'s part has a source optical port.
pub fn is_laser(app: &AppState, id: NodeId) -> bool {
    let def = app.session.doc.node(id).and_then(|n| app.catalog.get(&n.part));
    def.is_some_and(|d| d.optical_ports.iter().any(|p| PortKind::from_kind(&p.kind) == PortKind::Source))
}

/// Whether laser node `id` is emitting.
pub fn is_on(app: &AppState, id: NodeId) -> bool {
    let node = app.session.doc.node(id);
    !matches!(node.and_then(|n| n.params.get("beam_on")), Some(ParamValue::Flag(false)))
}

/// "62 % power"; a trace of light below 0.5 % reads "<1 % power", not "0 %".
pub fn power_label(power: f64) -> String {
    let percent = format!("{:.0}", power * 100.0);
    if power > 0.0 && percent == "0" { "<1 % power".into() } else { format!("{percent} % power") }
}

/// One line per beam pass that ends on node `id`.
fn describe(trace: &Trace, id: NodeId, app: &AppState) -> String {
    let doc = &app.session.doc;
    let several = doc.nodes.iter().filter(|n| is_laser(app, n.id)).count() > 1;
    let lines: Vec<String> = trace
        .segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.hit.as_ref().is_some_and(|(n, _)| *n == id))
        .enumerate()
        .map(|(k, (i, s))| {
            let name = if several { doc.node(s.source).map_or(String::new(), |n| format!("{}: ", n.name)) } else { String::new() };
            format!(
                "{name}Pass {} · Beam Ø {:.2} mm · {} from source · {} · {}",
                k + 1,
                2.0 * s.w_end,
                format_length_with_unit(trace.path_length(i), app.units()),
                s.polarization().label(),
                power_label(s.power)
            )
        })
        .collect();
    if lines.is_empty() {
        return "No beam".into();
    }
    let catalog = app.catalog.clone();
    let extra = lab_app::profile::coupling_lines(doc, &|p| catalog.get(p).cloned(), trace, id);
    lines.into_iter().chain(extra).collect::<Vec<_>>().join("\n")
}

fn laser(app: &AppState) -> Result<(NodeId, lab_core::part::Params), EditError> {
    let Some(SelectionTarget::Node(id)) = app.session.selection else { return Err(EditError::Stale) };
    let node = app.session.doc.node(id).ok_or(EditError::Stale)?;
    Ok((id, node.params.clone()))
}

/// A committed `beam.<param>` field.
pub fn field_edit(app: &AppState, field: &str, text: &str) -> Result<EditOutcome, EditError> {
    let (id, mut params) = laser(app)?;
    let key = field.strip_prefix("beam.").ok_or_else(|| EditError::UnknownField(field.into()))?;
    let (_, label, _, default) =
        params_of(app, id).iter().find(|p| p.0 == key).ok_or_else(|| EditError::UnknownField(field.into()))?;
    if key == "linked_to" {
        return link_edit(app, id, params, text);
    }
    let text = text.trim();
    let signed = matches!(key, "focal_length_mm" | "aom_deflection_deg");
    let angle = key.ends_with("_deg") && !signed;
    let ratio = matches!(key, "bs_reflect" | "aom_efficiency" | "detector_efficiency");
    let flag = key == "dichroic_reflect_above";
    let value: f64 = text
        .parse()
        .ok()
        .filter(|v: &f64| {
            v.is_finite()
                && if signed { key != "focal_length_mm" || *v != 0.0 } else if angle || flag { true } else if ratio { (0.0..=1.0).contains(v) } else { *v > 0.0 }
        })
        .ok_or_else(|| {
            EditError::Invalid(match key {
                "focal_length_mm" => format!("{label} must be a number other than 0 (negative = diverging)."),
                "aom_deflection_deg" => format!("{label} must be a number."),
                _ if ratio => format!("{label} must be a number from 0 to 1."),
                _ => format!("{label} must be a {}number.", if angle || flag { "" } else { "positive " }),
            })
        })?;
    let value = match key {
        "beam_pol_ellipticity_deg" => value.clamp(-45.0, 45.0),
        "aom_deflection_deg" => value.clamp(-45.0, 45.0),
        _ if angle => value.rem_euclid(180.0) % 180.0,
        _ => value,
    };
    let new = if flag { ParamValue::Flag(value != 0.0) } else { ParamValue::Number(value) };
    let current = match (key, params.get(key)) {
        (_, Some(v)) if flag => v.clone(),
        (_, _) if flag => ParamValue::Flag(false),
        ("focal_length_mm", None) => ParamValue::Number(part_focal(app, id).unwrap_or(lab_optics::DEFAULT_FOCAL_LENGTH)),
        ("fiber_mfd_mm", None) => ParamValue::Number(part_fiber_mfd(app, id).unwrap_or(*default)),
        (_, v) => ParamValue::Number(v.and_then(ParamValue::as_f64).unwrap_or(*default)),
    };
    if current == new {
        return Ok(EditOutcome::Nothing);
    }
    params.insert(key.into(), new);
    Ok(command(id, params, "Edit optic"))
}

/// `beam.linked_to`: the name (or id) of the output collimator a fiber coupler feeds; empty unlinks.
fn link_edit(app: &AppState, id: NodeId, mut params: lab_core::part::Params, text: &str) -> Result<EditOutcome, EditError> {
    let text = text.trim();
    let doc = &app.session.doc;
    let target = if text.is_empty() {
        None
    } else {
        let by_name = || doc.nodes.iter().find(|n| n.name.eq_ignore_ascii_case(text));
        let node = by_name().or_else(|| text.parse::<u64>().ok().and_then(|i| doc.node(NodeId(i))));
        let node = node.filter(|n| n.id != id).ok_or_else(|| EditError::Invalid(format!("No other part is named \"{text}\".")))?;
        Some(node.id)
    };
    let current = params.get("linked_to").and_then(ParamValue::as_f64).map(|i| NodeId(i as u64));
    if current == target {
        return Ok(EditOutcome::Nothing);
    }
    match target {
        Some(t) => params.insert("linked_to".into(), ParamValue::Number(t.0 as f64)),
        None => params.remove("linked_to"),
    };
    Ok(command(id, params, "Link fiber"))
}

/// `beam.toggle`: switches the selected laser on or off.
pub fn toggle(app: &AppState) -> Result<EditOutcome, EditError> {
    let (id, mut params) = laser(app)?;
    let on = !matches!(params.get("beam_on"), Some(ParamValue::Flag(false)));
    params.insert("beam_on".into(), ParamValue::Flag(!on));
    Ok(command(id, params, if on { "Turn Laser Off" } else { "Turn Laser On" }))
}

/// Turns `mirror` so its reflected beam hits `target`, returning the undoable command and summary.
pub fn aim_with_message(app: &AppState, mirror: NodeId, target: lab_app::aim::Target) -> Result<(EditOutcome, String), EditError> {
    let catalog = app.catalog.clone();
    let aim = lab_app::aim::aim_mirror(&app.session.doc, &|p| catalog.get(p).cloned(), mirror, target)
        .map_err(EditError::Invalid)?;
    Ok((
        EditOutcome::Command { command: aim.command, label: aim.label, select: None, fixes: Vec::new() },
        aim.message,
    ))
}

fn command(id: NodeId, params: lab_core::part::Params, label: &str) -> EditOutcome {
    EditOutcome::Command { command: Command::SetParams { id, params }, label: label.into(), select: None, fixes: Vec::new() }
}

/// Tests have no 3D view: the calculation at once, without mesh blocking.
#[cfg(test)]
pub fn calculate_now(app: &mut AppState, only: Option<&[NodeId]>) {
    let catalog = app.catalog.clone();
    let (lasers, trace) = lab_optics::trace_lasers(&app.session.doc, &|id| catalog.get(id).cloned(), only, &|_, _, _, _| None);
    let key = beam_key(app);
    assert!(calculated(app, key, &lasers, &trace));
}

#[cfg(test)]
mod tests {
    #[test]
    fn live_set_params_knows_every_beam_param() {
        use lab_app::live::resolve::{LASER_PARAMS, OPTIC_PARAMS};
        let all = super::PARAMS.iter().chain(&super::WAVEPLATE_PARAMS).chain(&super::ISOLATOR_PARAMS)
            .chain(&super::LENS_PARAMS)
            .chain(&super::BS_PARAMS)
            .chain(&super::POLARIZER_PARAMS)
            .chain(&super::DICHROIC_PARAMS)
            .chain(&super::AOM_PARAMS)
            .chain(&super::FIBER_PARAMS)
            .chain(&super::DETECTOR_PARAMS);
        for (key, ..) in all {
            assert!(LASER_PARAMS.contains(key) || OPTIC_PARAMS.contains(key), "{key}");
        }
    }

    fn new_app(doc: Document) -> crate::app_state::AppState {
        let mut app = crate::app_state::AppState::new(lab_app::Session::new_clean(doc, None), lab_file::Settings::default());
        app.catalog = std::sync::Arc::new(Catalog::load_builtin().0);
        app
    }

    fn app_with(doc: Document) -> crate::app_state::AppState {
        let mut app = new_app(doc);
        super::calculate_now(&mut app, None);
        app
    }

    #[test]
    fn demo_inspector_shows_state_and_power() {
        let app = app_with(lab_core::sample::demo_document());
        let id = |name: &str| app.session.doc.nodes.iter().find(|n| n.name.starts_with(name) && !n.name.contains('·')).unwrap().id;
        let pbs = super::describe(&app.beams, id("PBS"), &app);
        assert!(pbs.contains("Linear") && pbs.contains("% power"), "{pbs}");
        let d1 = super::describe(&app.beams, id("D1"), &app);
        assert!(d1.contains("50 % power"), "{d1}");
    }

    /// The demo with a second laser beside it: (app, first laser, second laser).
    fn two_lasers() -> (crate::app_state::AppState, NodeId, NodeId) {
        let mut app = app_with(lab_core::sample::demo_document());
        let first = super::lasers_on(&app)[0];
        let mut twin = app.session.doc.node(first).unwrap().clone();
        twin.id = NodeId(app.session.doc.next_free_id());
        twin.name = "Laser 2".into();
        twin.position.z += 60.0;
        let second = twin.id;
        edit(&mut app, Command::AddNode { node: twin, index: None });
        (app, first, second)
    }

    /// An edit as `controller::execute` makes it.
    fn edit(app: &mut crate::app_state::AppState, command: Command) {
        let old = app.session.doc.clone();
        app.session.execute(command, None).unwrap();
        super::edited(app, &old, true);
    }

    fn undo(app: &mut crate::app_state::AppState) {
        let old = app.session.doc.clone();
        app.session.undo().unwrap().unwrap();
        super::edited(app, &old, false);
    }

    fn slide(app: &mut crate::app_state::AppState, id: NodeId, by: f64) {
        let n = app.session.doc.node(id).unwrap();
        let (position, rotation) = (n.position + DVec3::new(by, by, 0.0), n.rotation);
        edit(app, Command::SetPlacement { id, position, rotation });
    }

    fn switch(app: &mut crate::app_state::AppState, id: NodeId) {
        app.session.selection = Some(lab_core::SelectionTarget::Node(id));
        let Ok(lab_app::EditOutcome::Command { command, .. }) = super::toggle(app) else { panic!() };
        edit(app, command);
    }

    fn of(app: &crate::app_state::AppState, laser: NodeId) -> Vec<lab_optics::Segment> {
        app.beams.segments.iter().filter(|s| s.source == laser).cloned().collect()
    }

    fn mirrors(app: &crate::app_state::AppState) -> Vec<NodeId> {
        app.session.doc.nodes.iter().map(|n| n.id).filter(|&id| super::is_mirror(app, id)).collect()
    }

    #[test]
    fn a_move_freezes_the_beams_and_pins_and_symbols_leave_them_up_to_date() {
        let (mut app, first, second) = two_lasers();
        super::calculate_now(&mut app, None);
        assert!(app.beams_stale.is_empty() && super::note(&app).is_empty());
        let before = app.beams.clone();
        let m1 = mirrors(&app)[0];
        let export = lab_core::model::SvgExport { symbols: true, holes: true, ..Default::default() };
        let pin = lab_core::model::BeamPin { name: "p".into(), at: before.segments[0].end };
        for command in [
            Command::SetSymbol2d { id: m1, symbol: Some("none".into()) },
            Command::SetSvgExport(Box::new(export)),
            Command::SetBeamPins(vec![pin]),
            Command::Rename { id: m1, name: "Mirror".into() },
        ] {
            edit(&mut app, command);
            assert!(app.beams_stale.is_empty());
        }
        slide(&mut app, m1, 40.0);
        assert_eq!(app.beams, before, "the drawn beams stay");
        assert_eq!(app.beams_stale, [first, second]);
        assert_eq!(super::note(&app), "Beams out of date");
        undo(&mut app);
        assert_eq!((&app.beams, app.beams_stale.len()), (&before, 2), "undo does not calculate either");
    }

    #[test]
    fn recalculating_one_laser_leaves_the_other_as_it_was() {
        let (mut app, first, second) = two_lasers();
        assert!(of(&app, second).is_empty(), "a new laser has no beam until it is calculated");
        assert!(app.beams_stale.contains(&second));
        super::calculate_now(&mut app, None);
        let (old_first, old_second) = (of(&app, first), of(&app, second));
        // Every mirror goes: the frozen path still leads back to its laser.
        let m1 = mirrors(&app)[0];
        for m in mirrors(&app) {
            slide(&mut app, m, 3000.0);
        }
        assert_eq!(super::lasers_through(&app, m1), [first]);
        super::calculate_now(&mut app, Some(&[first]));
        assert_ne!(of(&app, first), old_first);
        assert_eq!(of(&app, second), old_second);
        assert_eq!(app.beams_stale, [second]);
        assert_eq!(super::note(&app), "Beams out of date: Laser 2");
        // Together, and in trace order: every beam piece still finds the one before it.
        let split = app.beams.segments.iter().position(|s| s.source == second).unwrap();
        assert!(app.beams.segments[..split].iter().all(|s| s.source == first) && app.beams.segments[split..].iter().all(|s| s.source == second));
        assert!(super::lasers_through(&app, m1).is_empty(), "no beam reaches it now");
        super::calculate_now(&mut app, Some(&[second]));
        assert!(app.beams_stale.is_empty());
    }

    /// People move the base, not the glass: a part without a beam stands for its stack.
    #[test]
    fn a_base_or_mount_leads_to_the_lasers_of_its_stack() {
        let mut app = new_app(lab_core::sample::demo_document());
        let m1 = mirrors(&app)[0];
        let base = app.session.doc.nodes.iter().find(|n| n.name == "M1 · base").unwrap().id;
        let mount = app.session.doc.nodes.iter().find(|n| n.name == "M1 · mount").unwrap().id;
        for (part, on) in [(mount, base), (m1, mount)] {
            app.session.doc.node_mut(part).unwrap().parent = Parent::Node(on);
        }
        // Placed as before, now measured from the part below.
        let at = |app: &crate::app_state::AppState, id| app.session.doc.node(id).map(|n| (n.position, n.rotation)).unwrap();
        for (part, on) in [(m1, mount), (mount, base)] {
            let ((p, r), (p0, r0)) = (at(&app, part), at(&app, on));
            let n = app.session.doc.node_mut(part).unwrap();
            (n.position, n.rotation) = (r0.inverse() * (p - p0), r0.inverse() * r);
        }
        super::calculate_now(&mut app, None);
        let laser = super::lasers_on(&app)[0];
        assert_eq!(super::lasers_through(&app, m1), [laser]);
        for part in [base, mount, m1] {
            assert_eq!(super::lasers_through_stack(&app, part), [laser]);
        }
        assert!(super::lasers_through(&app, base).is_empty());
        let alone = app.session.doc.nodes.iter().find(|n| n.name == "M2 · base").unwrap().id;
        assert!(super::lasers_through_stack(&app, alone).is_empty(), "nothing on this one");
    }

    #[test]
    fn a_laser_switched_off_or_deleted_hides_its_frozen_beam_and_gets_it_back() {
        let (mut app, first, second) = two_lasers();
        super::calculate_now(&mut app, None);
        let (all, beam) = (app.beams.clone(), of(&app, second));
        switch(&mut app, second);
        assert!(of(&app, second).is_empty() && !of(&app, first).is_empty());
        assert_eq!(app.beams_stale, [first], "a laser that is off is not out of date");
        // Calculating the rest does not lose it.
        super::calculate_now(&mut app, None);
        switch(&mut app, second);
        assert_eq!(of(&app, second), beam);
        assert_eq!(app.beams_stale, [first, second]);
        edit(&mut app, Command::RemoveNodes(vec![second]));
        assert!(of(&app, second).is_empty());
        undo(&mut app);
        assert_eq!(app.beams, all);
        assert!(app.beams_stale.contains(&second));
        // A different laser that gets a used id starts without a beam.
        let mut other = app.session.doc.node(second).unwrap().clone();
        edit(&mut app, Command::RemoveNodes(vec![second]));
        other.name = "Laser 3".into();
        edit(&mut app, Command::AddNode { node: other, index: None });
        assert!(of(&app, second).is_empty());
    }

    #[test]
    fn a_result_older_than_the_last_edit_is_shown_but_stays_out_of_date() {
        let mut app = app_with(lab_core::sample::demo_document());
        let (first, m1) = (super::lasers_on(&app)[0], mirrors(&app)[0]);
        let mut result = app.beams.clone();
        result.segments.truncate(1);
        super::recalculate(&mut app, None);
        let asked = super::beam_key(&app);
        slide(&mut app, m1, 40.0);
        assert_eq!(super::note(&app), "Calculating beams…");
        assert!(super::calculated(&mut app, asked, &[first], &result));
        assert_eq!((&app.beams, &app.beams_stale[..]), (&result, &[first][..]));
        assert_eq!(super::note(&app), "Beams out of date");
        // Of a project that is no longer open: dropped.
        let old = super::beam_key(&app);
        app.doc_token += 1;
        super::opened(&mut app);
        assert!(!super::calculated(&mut app, old, &[first], &result));
        assert!(app.beams.segments.is_empty());
    }

    /// The viewport calculates on opening, on a request and never on an edit or a visibility change.
    #[test]
    fn only_opening_and_asking_send_a_calculation() {
        use lab_viewport::ViewportRequest as R;
        let mut app = app_with(lab_core::sample::demo_document());
        let (tx, rx) = async_channel::unbounded();
        app.requests = Some(tx);
        let sent = || std::iter::from_fn(|| rx.try_recv().ok()).map(|r| matches!(r, R::RecalculateBeams { .. })).filter(|r| *r).count();
        app.settings.show_beams = false;
        super::opened(&mut app);
        assert_eq!(sent(), 0, "hidden: calculated when first shown");
        super::first_calculation(&mut app);
        super::first_calculation(&mut app);
        assert_eq!(sent(), 1);
        let m1 = mirrors(&app)[0];
        slide(&mut app, m1, 40.0);
        super::first_calculation(&mut app);
        assert_eq!(sent(), 0);
        app.settings.show_beams = true;
        app.doc_token += 1;
        super::opened(&mut app);
        assert_eq!(sent(), 1);
    }

    #[test]
    fn power_label_shows_a_trace_of_light() {
        assert_eq!(super::power_label(0.004), "<1 % power");
        assert_eq!(super::power_label(0.0), "0 % power");
        assert_eq!(super::power_label(0.5), "50 % power");
        assert_eq!(super::power_label(0.005), "<1 % power");
        assert_eq!(super::power_label(0.006), "1 % power");
    }

    #[test]
    fn double_pass_lists_two_lines() {
        use lab_optics::{Field, Segment};
        let seg = |hit| Segment {
            source: NodeId(1), start: DVec3::ZERO, end: DVec3::X * 100.0, w_start: 0.5, w_end: 0.5, waist: None,
            hit: Some((hit, "p".into())), blocked: None, depth: 0, field: Field { re: DVec3::Y, im: DVec3::ZERO }, power: 1.0, q_start: (0.0, 1.0), lm2: 1e-3,
            frame_x: DVec3::X,
            wavelength_nm: 780.0,
            path_start: 0.0,
        };
        let mut app = new_app(Document::new("x"));
        app.beams.segments = vec![seg(NodeId(7)), seg(NodeId(8)), seg(NodeId(7))];
        let text = super::describe(&app.beams, NodeId(7), &app);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with("Pass 1") && lines[1].starts_with("Pass 2"), "{text}");
        assert_eq!(super::describe(&app.beams, NodeId(9), &app), "No beam");
    }

    /// The demo-style table with one laser at (0,-300) firing along +Y.
    fn laser_table(catalog: &Catalog) -> Document {
        let mut doc = Document::new("Pass");
        doc.platforms.push(Platform { select_lock: false, id: PlatformId(1), name: "Table 1".into(), kind: PlatformKind::OpticalTable,
            surface: Surface::Stainless, outline: Outline::Rectangle { size: DVec2::new(1200.0, 900.0) }, thickness: 100.0,
            top_height: 800.0, position: DVec2::ZERO, rotation_z: 0.0, hole_grid: Some(HoleGrid::metric()),
            support: Support::Legs { size: 120.0, inset: 150.0 } });
        let laser = lab_app::live::resolve::new_part_node(catalog, "generic:laser-head", 100, Parent::Platform(PlatformId(1)),
            Attach::Free, DVec3::new(0.0, -300.0, 0.0), DQuat::IDENTITY).unwrap();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes: vec![laser] }).unwrap();
        doc
    }

    /// Lenses, splitters, polarizers, dichroics, AOMs and fiber parts get their optic fields; the edits validate.
    #[test]
    fn optic_fields_edit_the_node_params() {
        let (catalog, _) = Catalog::load_builtin();
        let parts = ["generic:lens-1in", "generic:bs-cube-1in", "generic:pbs-cube-1in", "generic:polarizer-1in", "generic:dichroic-1in",
            "generic:aom-first-order", "generic:fiber-output", "generic:mirror-1in"];
        let mut doc = laser_table(&catalog);
        let nodes: Vec<_> = parts.iter().enumerate().map(|(i, p)| {
            lab_app::live::resolve::new_part_node(&catalog, p, 200 + i as u64, Parent::Platform(PlatformId(1)),
                Attach::Free, DVec3::new(100.0 * i as f64, 0.0, 0.0), DQuat::IDENTITY).unwrap()
        }).collect();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes }).unwrap();
        let mut app = new_app(doc);
        let keys = |app: &crate::app_state::AppState, i: u64| super::params_of(app, NodeId(200 + i)).iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(keys(&app, 0), ["focal_length_mm"]);
        assert_eq!(keys(&app, 1), ["bs_reflect"]);
        assert!(keys(&app, 2).is_empty() && keys(&app, 7).is_empty());
        assert_eq!(keys(&app, 3), ["pol_angle_deg"]);
        assert_eq!(keys(&app, 4), ["dichroic_cutoff_nm", "dichroic_reflect_above"]);
        assert_eq!(keys(&app, 5), ["aom_deflection_deg", "aom_efficiency"]);
        assert_eq!(keys(&app, 6), ["linked_to", "fiber_mfd_mm"]);
        let edit = |app: &mut crate::app_state::AppState, i: u64, field: &str, text: &str| {
            app.session.selection = Some(lab_core::SelectionTarget::Node(NodeId(200 + i)));
            super::field_edit(app, field, text)
        };
        let stored = |app: &mut crate::app_state::AppState, i: u64, field: &str, text: &str| match edit(app, i, field, text) {
            Ok(lab_app::EditOutcome::Command { command: Command::SetParams { params, .. }, .. }) => params.get(&field[5..]).cloned(),
            other => panic!("{other:?}"),
        };
        assert_eq!(stored(&mut app, 0, "beam.focal_length_mm", "-75"), Some(ParamValue::Number(-75.0)));
        assert!(matches!(edit(&mut app, 0, "beam.focal_length_mm", "0"), Err(lab_app::EditError::Invalid(_))));
        assert!(matches!(edit(&mut app, 0, "beam.focal_length_mm", "100"), Ok(lab_app::EditOutcome::Nothing)), "the part's own value");
        assert_eq!(stored(&mut app, 1, "beam.bs_reflect", "0.3"), Some(ParamValue::Number(0.3)));
        assert!(matches!(edit(&mut app, 1, "beam.bs_reflect", "1.2"), Err(lab_app::EditError::Invalid(_))));
        assert_eq!(stored(&mut app, 4, "beam.dichroic_reflect_above", "1"), Some(ParamValue::Flag(true)));
        assert_eq!(stored(&mut app, 5, "beam.aom_deflection_deg", "-3"), Some(ParamValue::Number(-3.0)));
        // A fiber coupler links to another part by name; unknown names are refused; empty unlinks.
        let name = app.session.doc.node(NodeId(206)).unwrap().name.clone();
        let other = app.session.doc.node(NodeId(200)).unwrap().name.clone();
        assert_eq!(stored(&mut app, 6, "beam.linked_to", &other), Some(ParamValue::Number(200.0)));
        assert!(matches!(edit(&mut app, 6, "beam.linked_to", &name), Err(lab_app::EditError::Invalid(_))), "not to itself");
        assert!(matches!(edit(&mut app, 6, "beam.linked_to", "nope"), Err(lab_app::EditError::Invalid(_))));
        assert!(matches!(edit(&mut app, 6, "beam.linked_to", ""), Ok(lab_app::EditOutcome::Nothing)));
    }

    /// A real double pass: a QWP at 45 in front of a mirror that sends the beam back through it.
    #[test]
    fn real_double_pass_changes_state() {
        let (catalog, _) = Catalog::load_builtin();
        let qwp_part = catalog.all().into_iter().find(|d| d.optical_ports.iter().any(|p| p.kind == "qwp")).unwrap().id.clone();
        let mut doc = laser_table(&catalog);
        let hit_twice = |d: &Document, id: NodeId| {
            let t = lab_optics::trace_document(d, &|p| catalog.get(p).cloned());
            t.segments.iter().filter(|s| s.hit.as_ref().is_some_and(|h| h.0 == id)).count() == 2
        };
        let qwp = aim(&mut doc, &catalog, &qwp_part, "thorlabs:FMP1", DVec2::new(0.0, -100.0), &|d, id| hits(d, &catalog, id));
        let mut params = doc.node(qwp).unwrap().params.clone();
        params.insert("wp_angle_deg".into(), ParamValue::Number(45.0));
        History::default().execute(&mut doc, Command::SetParams { id: qwp, params }).unwrap();
        aim(&mut doc, &catalog, "generic:mirror-1in", "thorlabs:KM100", DVec2::new(0.0, 150.0), &|d, _| hit_twice(d, qwp));
        let app = app_with(doc);
        let text = super::describe(&app.beams, qwp, &app);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("Linear 0°"), "{text}");
        assert!(lines[1].contains("Circular"), "{text}");
    }

    /// Fields come from the part's port kinds: a laser wins, plates and isolators get their angle.
    #[test]
    fn params_follow_port_kinds() {
        let (builtin, _) = Catalog::load_builtin();
        let mut multi = builtin.get("generic:laser-head").unwrap().clone();
        multi.id = "test:laser-isolator".into();
        let port = builtin.get("generic:isolator").unwrap().optical_ports[0].clone();
        multi.optical_ports.push(port);
        let qwp_part = builtin.all().into_iter().find(|d| d.optical_ports.iter().any(|p| p.kind == "qwp")).unwrap().id.clone();
        // A catalog import with the legacy generic kind: read from its name.
        let mut legacy = builtin.get(&qwp_part).unwrap().clone();
        legacy.id = "test:legacy-hwp".into();
        legacy.name = "Zero-Order Half-Wave Plate, 850 nm".into();
        legacy.optical_ports[0].kind = "waveplate".into();
        let mut defs: Vec<_> = builtin.all().into_iter().cloned().collect();
        defs.push(multi);
        defs.push(legacy);
        let mut doc = laser_table(&builtin);
        let parts = ["generic:isolator", &qwp_part, "generic:pbs-cube-1in", "generic:mirror-1in", "test:laser-isolator", "generic:laser-head", "test:legacy-hwp"];
        let nodes: Vec<_> = parts.iter().enumerate().map(|(i, p)| {
            lab_app::live::resolve::new_part_node(&Catalog::from_defs(defs.clone()), p, 200 + i as u64, Parent::Platform(PlatformId(1)),
                Attach::Free, DVec3::new(100.0 * i as f64, 0.0, 0.0), DQuat::IDENTITY).unwrap()
        }).collect();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes }).unwrap();
        let mut app = new_app(doc);
        app.catalog = std::sync::Arc::new(Catalog::from_defs(defs));
        let keys = |i: u64| super::params_of(&app, NodeId(200 + i)).iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(keys(0), ["iso_angle_deg"]);
        assert_eq!(keys(1), ["wp_angle_deg"]);
        assert!(keys(2).is_empty() && keys(3).is_empty());
        assert_eq!(keys(4).len(), 5, "laser wins");
        assert_eq!(keys(5).len(), 5);
        assert_eq!(keys(6), ["wp_angle_deg"], "legacy waveplate read from its name");
    }

    #[test]
    fn angle_wrap_stays_below_180() {
        let mut app = app_with(lab_core::sample::demo_document());
        let hwp = app.session.doc.nodes.iter().find(|n| n.name.starts_with("HWP") && !n.name.contains('·')).unwrap().id;
        app.session.selection = Some(lab_core::SelectionTarget::Node(hwp));
        let Ok(lab_app::EditOutcome::Command { command: Command::SetParams { params, .. }, .. }) = super::field_edit(&app, "beam.wp_angle_deg", "-1e-20") else { panic!() };
        let v = params["wp_angle_deg"].as_f64().unwrap();
        assert!((0.0..180.0).contains(&v), "{v}");
    }

    #[test]
    fn angle_fields_wrap() {
        let doc = lab_core::sample::demo_document();
        let hwp = doc.nodes.iter().find(|n| n.name.starts_with("HWP") && !n.name.contains('·')).unwrap().id;
        let mut app = app_with(doc);
        app.session.selection = Some(lab_core::SelectionTarget::Node(hwp));
        let stored = |app: &crate::app_state::AppState, text: &str, field: &str| match super::field_edit(app, field, text) {
            Ok(lab_app::EditOutcome::Command { command: Command::SetParams { params, .. }, .. }) => {
                params.get(field.strip_prefix("beam.").unwrap()).and_then(|v| v.as_f64())
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(stored(&app, "400", "beam.wp_angle_deg"), Some(40.0));
        assert_eq!(stored(&app, "-30", "beam.wp_angle_deg"), Some(150.0));
        assert!(matches!(super::field_edit(&app, "beam.wp_angle_deg", "abc"), Err(lab_app::EditError::Invalid(_))));
        let laser = app.session.doc.nodes.iter().find(|n| super::is_laser(&app, n.id)).unwrap().id;
        app.session.selection = Some(lab_core::SelectionTarget::Node(laser));
        assert_eq!(stored(&app, "60", "beam.beam_pol_ellipticity_deg"), Some(45.0));
    }

    use lab_catalog::Catalog;
    use lab_core::glam::{DQuat, DVec2, DVec3};
    use lab_core::holes::HoleGrid;
    use lab_core::model::{Attach, Document, NodeId, Parent, Platform, PlatformId, PlatformKind, Support, Surface};
    use lab_core::outline::Outline;
    use lab_core::{Command, History};
    use lab_core::part::ParamValue;
    use lab_viewport::{DragItem, StackSpec};

    /// Places a 75 mm stack of `optic` in `mount` at `at`, turned `yaw`; returns the optic's id.
    fn stack(doc: &mut Document, catalog: &Catalog, optic: &str, mount: &str, at: DVec2, yaw: f64) -> NodeId {
        let def = catalog.get(mount).unwrap();
        let sol = lab_mates::solver::solve_stack(def, 75.0, &catalog.in_category("posts")).unwrap();
        let spec = StackSpec { optic: Some(optic.into()), mount: mount.into(), base: sol.base, holder: sol.holder, post: sol.post, slide: sol.slide };
        let root = DragItem::Stack(spec.clone()).root().to_string();
        let (p, r) = lab_mates::seat_pose(catalog.get(&root).unwrap(), at, yaw);
        let next = doc.nodes.iter().map(|n| n.id.0).max().unwrap_or(0) + 1;
        let platform = Parent::Platform(PlatformId(1));
        let mut nodes = vec![lab_app::live::resolve::new_part_node(catalog, &root, next, platform, Attach::Free, p, r).unwrap()];
        for (part, attach, position, rotation) in lab_viewport::stack_chain(catalog, &spec).unwrap() {
            let below = Parent::Node(nodes.last().unwrap().id);
            let id = next + nodes.len() as u64;
            nodes.push(lab_app::live::resolve::new_part_node(catalog, &part, id, below, attach, position, rotation).unwrap());
        }
        let optic = nodes.last().unwrap().id;
        History::default().execute(doc, Command::PlaceAssembly { nodes }).unwrap();
        optic
    }

    fn hits(doc: &Document, catalog: &Catalog, id: NodeId) -> bool {
        let trace = lab_optics::trace_document(doc, &|p| catalog.get(p).cloned());
        trace.radius_at(id).is_some()
    }

    /// Adds a stack, trying the yaws in turn until the beam hits it (and the next check passes).
    fn aim(doc: &mut Document, catalog: &Catalog, optic: &str, mount: &str, at: DVec2, ok: &dyn Fn(&Document, NodeId) -> bool) -> NodeId {
        for deg in (0..360).step_by(15) {
            let mut trial = doc.clone();
            let id = stack(&mut trial, catalog, optic, mount, at, (deg as f64).to_radians());
            if ok(&trial, id) {
                *doc = trial;
                return id;
            }
        }
        panic!("no yaw puts {optic} in the beam at {at}");
    }

    /// POLA-101: the demo's M1 (a primitive-shape node) is traced, and a rotation typed in the
    /// inspector turns the beam leaving it.
    #[test]
    fn demo_mirror_rotation_moves_the_beam() {
        let (catalog, _) = Catalog::load_builtin();
        let mut doc = lab_core::sample::demo_document();
        let m1 = doc.nodes.iter().find(|n| n.name == "M1").unwrap().id;
        let trace = |d: &Document| lab_optics::trace_document(d, &|p| catalog.get(p).cloned());
        let after = |d: &Document| {
            let t = trace(d);
            let i = t.segments.iter().position(|s| s.hit.as_ref().is_some_and(|(n, _)| *n == m1)).expect("M1 not hit");
            let s = t.segments.iter().skip(i + 1).find(|s| s.start.distance(t.segments[i].end) < 1e-6).unwrap();
            (s.end - s.start).normalize()
        };
        assert!(trace(&doc).radius_at(m1).is_some());
        let before = after(&doc);
        let cx = lab_app::EditContext { doc: &doc, selection: Some(lab_core::SelectionTarget::Node(m1)), units: lab_core::units::LengthUnit::Millimetre };
        let lab_app::EditOutcome::Command { command, .. } = lab_app::node_field_edit(&cx, &catalog, "node.rotation", "120").unwrap() else {
            panic!("no command")
        };
        History::default().execute(&mut doc, command).unwrap();
        assert!(after(&doc).dot(before) < 0.99, "beam after M1 did not turn");
    }

    /// POLA-103: the demo beam is focused by L1, split by the PBS and ends on both detectors.
    #[test]
    fn demo_beam_ends_on_the_detectors() {
        let (catalog, _) = Catalog::load_builtin();
        let doc = lab_core::sample::demo_document();
        let t = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        let id = |name: &str| doc.nodes.iter().find(|n| n.name.starts_with(name) && !n.name.contains('·')).unwrap().id;
        for name in ["M1", "M2", "L1", "HWP", "PBS", "D1", "D2"] {
            assert!(t.radius_at(id(name)).is_some(), "{name} not hit");
        }
        assert!(t.segments.iter().any(|s| s.waist.is_some()), "no focus after L1");
        let ends: Vec<_> = t.segments.iter().filter(|s| s.depth > 0).filter_map(|s| s.hit.as_ref().map(|h| h.0)).collect();
        assert!(ends.contains(&id("D1")) && ends.contains(&id("D2")));
    }

    /// Exit-walkthrough scene: laser (its 75 mm axis is at beam height), two mirror sets
    /// folding the beam, a lens set focusing it. `LABSETUP_BEAM_SCENE=<path>` writes it as a project.
    #[test]
    fn beam_through_mirror_and_lens_sets() {
        let (catalog, _) = Catalog::load_builtin();
        let mut doc = Document::new("Beams");
        doc.platforms.push(Platform { select_lock: false,
            id: PlatformId(1),
            name: "Table 1".into(),
            kind: PlatformKind::OpticalTable,
            surface: Surface::Stainless,
            outline: Outline::Rectangle { size: DVec2::new(1200.0, 900.0) },
            thickness: 100.0,
            top_height: 800.0,
            position: DVec2::ZERO,
            rotation_z: 0.0,
            hole_grid: Some(HoleGrid::metric()),
            support: Support::Legs { size: 120.0, inset: 150.0 },
        });
        let laser = lab_app::live::resolve::new_part_node(
            &catalog,
            "generic:laser-head",
            100,
            Parent::Platform(PlatformId(1)),
            Attach::Free,
            DVec3::new(0.0, -300.0, 0.0),
            DQuat::IDENTITY,
        )
        .unwrap();
        History::default().execute(&mut doc, Command::PlaceAssembly { nodes: vec![laser] }).unwrap();
        let trace = |d: &Document| lab_optics::trace_document(d, &|p| catalog.get(p).cloned());
        // Each fold must send the beam on along +X, then +Y.
        let along = |d: &Document, dir: DVec3| trace(d).segments.last().is_some_and(|s| (s.end - s.start).normalize().dot(dir) > 0.99);
        let m1 = aim(&mut doc, &catalog, "generic:mirror-1in", "thorlabs:KM100", DVec2::new(0.0, 0.0), &|d, id| {
            hits(d, &catalog, id) && along(d, DVec3::X)
        });
        let m2 = aim(&mut doc, &catalog, "generic:mirror-1in", "thorlabs:KM100", DVec2::new(250.0, 0.0), &|d, id| {
            hits(d, &catalog, id) && along(d, DVec3::Y)
        });
        let lens = aim(&mut doc, &catalog, "generic:lens-1in", "thorlabs:FMP1", DVec2::new(250.0, 200.0), &|d, id| hits(d, &catalog, id));
        let t = trace(&doc);
        assert!(t.radius_at(m1).is_some() && t.radius_at(m2).is_some() && t.radius_at(lens).is_some());
        assert!(t.segments.iter().any(|s| s.waist.is_some()), "no focus after the lens");
        if let Ok(path) = std::env::var("LABSETUP_BEAM_SCENE") {
            std::fs::write(path, lab_file::encode_archive(&doc).unwrap()).unwrap();
        }
    }
}
