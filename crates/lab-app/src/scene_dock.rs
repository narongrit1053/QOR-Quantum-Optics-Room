//! The Scene tab of the left dock: one flat row per optical part under its table. Mounts, posts,
//! holders and bases fold into the optic they carry (or that carries them); "Show Mounts" lists
//! every part. Status dots come from the Setup Preflight issues.

use std::collections::HashMap;

use lab_app::preflight::Kind;
use lab_core::{Document, NodeId, Parent, SelectionTarget};
use lab_ui::DockRow;

use crate::app_state::AppState;
use crate::ui_models::{self, UiModels};

/// Status dot: none, problem (red), warning (yellow), laser (beam dash).
const PROBLEM: i32 = 1;
const WARNING: i32 = 2;
const LASER: i32 = 3;

/// The row glyph for an optical port kind.
fn glyph(kind: Option<&str>) -> &'static str {
    match kind {
        Some("source") => "◉",
        Some("mirror" | "dichroic") => "╱",
        Some("lens") => "◯",
        Some("bs" | "pbs" | "splitter") => "◇",
        Some("hwp" | "qwp" | "waveplate" | "polarizer") => "│",
        Some("isolator") => "▤",
        Some("eom") => "▥",
        Some("aom") => "▦",
        Some("detector") => "◐",
        Some("dump") => "■",
        Some("fiber") => "⊙",
        Some(_) => "◆",
        None => "▫",
    }
}

fn is_optic(app: &AppState, id: NodeId) -> bool {
    let doc = &app.session.doc;
    doc.node(id).and_then(|n| app.catalog.get(&n.part)).is_some_and(|d| !d.optical_ports.is_empty())
}

/// Every node in tree order (parents before children) below `parent`.
fn walk(doc: &Document, parent: Parent, out: &mut Vec<NodeId>) {
    for n in doc.children(parent) {
        if out.contains(&n.id) {
            continue; // cycle in unvalidated data
        }
        out.push(n.id);
        walk(doc, Parent::Node(n.id), out);
    }
}

/// Which row each node folds into: its nearest optic ancestor, else itself when it is an optic,
/// else its first optic descendant, else itself.
pub fn owners(app: &AppState) -> HashMap<NodeId, NodeId> {
    let doc = &app.session.doc;
    let mut out = HashMap::new();
    for n in &doc.nodes {
        let mut owner = None;
        let (mut cur, mut steps) = (n.id, 0);
        while steps <= doc.nodes.len() {
            if is_optic(app, cur) {
                owner = Some(cur);
                break;
            }
            match doc.node(cur).map(|c| c.parent) {
                Some(Parent::Node(p)) => cur = p,
                _ => break,
            }
            steps += 1;
        }
        let owner = owner.or_else(|| {
            let mut below = Vec::new();
            walk(doc, Parent::Node(n.id), &mut below);
            below.into_iter().find(|&id| is_optic(app, id))
        });
        out.insert(n.id, owner.unwrap_or(n.id));
    }
    out
}

/// The worst Setup Preflight issue on a part or anything folded into it: the message and
/// the level (`PROBLEM` or `WARNING`), for the Properties dock chip.
pub fn issue(app: &AppState, id: NodeId) -> Option<(String, i32)> {
    let owners = owners(app);
    let owner = |n: NodeId| owners.get(&n).copied().unwrap_or(n);
    let catalog = app.catalog.clone();
    let issues = lab_app::preflight::check_cached(&app.session.doc, &|p| catalog.get(p).cloned(), app.settings.show_beams.then_some(&app.beams), &app.collisions);
    issues
        .iter()
        .filter(|i| !i.kind.is_note() && i.nodes.iter().any(|&n| owner(n) == owner(id)))
        .map(|i| (i.kind.label().to_string(), if matches!(i.kind, Kind::Blocked | Kind::Collision | Kind::BackReflection) { PROBLEM } else { WARNING }))
        .min_by_key(|(_, level)| *level)
}

pub fn rows(app: &AppState) -> Vec<DockRow> {
    let doc = &app.session.doc;
    let owners = owners(app);
    let owner = |id: NodeId| owners.get(&id).copied().unwrap_or(id);

    let catalog = app.catalog.clone();
    let issues = lab_app::preflight::check_cached(doc, &|id| catalog.get(id).cloned(), app.settings.show_beams.then_some(&app.beams), &app.collisions);
    let mut status: HashMap<NodeId, i32> = HashMap::new();
    for issue in issues.iter().filter(|i| !i.kind.is_note()) {
        let level = if matches!(issue.kind, Kind::Blocked | Kind::Collision | Kind::BackReflection) { PROBLEM } else { WARNING };
        for &n in &issue.nodes {
            let s = status.entry(owner(n)).or_insert(level);
            *s = (*s).min(level);
        }
    }

    let selected: Vec<NodeId> = match app.session.selection {
        Some(SelectionTarget::Node(id)) => std::iter::once(id).chain(app.session.extra.iter().copied()).map(owner).collect(),
        _ => Vec::new(),
    };
    let query = app.dock_filter.trim().to_lowercase();
    let node_row = |id: NodeId, depth: i32| -> Option<DockRow> {
        let n = doc.node(id)?;
        let label = if n.name.is_empty() { n.part.clone() } else { n.name.clone() };
        if !query.is_empty() && !label.to_lowercase().contains(&query) {
            return None;
        }
        let def = app.catalog.get(&n.part);
        let kind = def.and_then(|d| d.optical_ports.first()).map(|p| p.kind.as_str());
        let laser = crate::beams::is_laser(app, id);
        let folded: Vec<NodeId> = owners.iter().filter(|&(_, &o)| o == id).map(|(&k, _)| k).collect();
        Some(DockRow {
            kind: 0,
            id: id.0 as i32,
            label: label.into(),
            glyph: glyph(kind).into(),
            status: status.get(&id).copied().unwrap_or(if laser { LASER } else { 0 }),
            beam_on: laser && crate::beams::is_on(app, id),
            selected: selected.contains(&id),
            hidden: !folded.is_empty() && folded.iter().all(|f| app.hidden.contains(f)),
            locked: n.locked,
            depth,
        })
    };
    let listed = |id: NodeId| app.show_mounts || owner(id) == id;

    let mut out = Vec::new();
    for p in &doc.platforms {
        let mut ids = Vec::new();
        walk(doc, Parent::Platform(p.id), &mut ids);
        let rows: Vec<DockRow> = ids.into_iter().filter(|&id| listed(id)).filter_map(|id| node_row(id, 1)).collect();
        if query.is_empty() || !rows.is_empty() {
            out.push(DockRow {
                kind: 1,
                id: p.id.0 as i32,
                label: p.name.clone().into(),
                glyph: "▭".into(),
                selected: app.session.selection == Some(SelectionTarget::Platform(p.id)),
                ..Default::default()
            });
        }
        out.extend(rows);
    }
    let mut ids = Vec::new();
    walk(doc, Parent::Room, &mut ids);
    out.extend(ids.into_iter().filter(|&id| listed(id)).filter_map(|id| node_row(id, 0)));
    out
}

pub fn fill(app: &AppState, models: &UiModels) {
    ui_models::sync(&models.dock_rows, rows(app));
}

/// The node and every node folded into its row (for hide).
pub fn folded(app: &AppState, id: NodeId) -> Vec<NodeId> {
    let owners = owners(app);
    let mut out: Vec<NodeId> = owners.iter().filter(|&(_, &o)| o == id).map(|(&k, _)| k).collect();
    if !out.contains(&id) {
        out.push(id);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo layout with each "M1 · post" style part hung under its optic, as placing parts
    /// on mounts does in the app (the demo itself keeps everything flat on the table).
    fn demo() -> AppState {
        let mut doc = lab_core::sample::demo_document();
        let names: Vec<(String, NodeId)> = doc.nodes.iter().map(|n| (n.name.clone(), n.id)).collect();
        for n in &mut doc.nodes {
            if let Some((optic, _)) = n.name.split_once(" · ") {
                if let Some((_, id)) = names.iter().find(|(name, _)| name == optic) {
                    n.parent = lab_core::Parent::Node(*id);
                }
            }
        }
        let mut app = AppState::new(lab_app::Session::new_clean(doc, None), lab_file::Settings::default());
        app.catalog = std::sync::Arc::new(lab_catalog::Catalog::load_builtin().0);
        app
    }

    #[test]
    fn mounts_fold_into_their_optic() {
        let mut app = demo();
        let rows = rows(&app);
        let parts = rows.iter().filter(|r| r.kind == 0).count();
        assert!(rows.first().is_some_and(|r| r.kind == 1), "the table row comes first");
        assert!(parts > 0 && parts < app.session.doc.nodes.len(), "{parts} rows for {} nodes", app.session.doc.nodes.len());
        app.show_mounts = true;
        assert_eq!(super::rows(&app).iter().filter(|r| r.kind == 0).count(), app.session.doc.nodes.len());
    }

    #[test]
    fn filter_keeps_matching_rows() {
        let mut app = demo();
        let first = rows(&app).into_iter().find(|r| r.kind == 0).unwrap();
        app.dock_filter = first.label.to_uppercase();
        let rows = rows(&app);
        assert!(rows.iter().filter(|r| r.kind == 0).all(|r| r.label.to_lowercase().contains(&first.label.to_lowercase())));
        assert!(rows.iter().any(|r| r.id == first.id && r.kind == 0));
    }
}
