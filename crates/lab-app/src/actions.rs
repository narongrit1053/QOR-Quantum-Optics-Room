//! Every app action the command palette can run (POLA-65). The handlers own the ids;
//! a new action anywhere must get a row here.

pub struct ActionInfo {
    pub id: &'static str,       // the string sent to `on_action`
    pub title: &'static str,    // "Export PNG…"
    pub group: &'static str,    // "File", "Edit", "View", "Tools", "Platform", "Room"
    pub keywords: &'static str, // extra search words, space separated
    pub shortcut: &'static str, // "Ctrl+S", "" if none
}

const fn a(id: &'static str, title: &'static str, group: &'static str, keywords: &'static str, shortcut: &'static str) -> ActionInfo {
    ActionInfo { id, title, group, keywords, shortcut }
}

pub const ACTIONS: &[ActionInfo] = &[
    a("file.new", "New Project", "File", "create blank", "Ctrl+N"),
    a("file.new_diagram", "New 2D Diagram", "File", "create blank drawing sketch schematic without 3d parts", ""),
    a("file.open", "Open…", "File", "load project", "Ctrl+O"),
    a("file.open_demo", "Open Demo Project", "File", "example sample", ""),
    a("file.start_page", "Start Page", "File", "home welcome recent projects", ""),
    a("file.reopen_last", "Reopen Last Project on Start", "File", "startup restore recent", ""),
    a("file.save", "Save", "File", "write", "Ctrl+S"),
    a("file.save_as", "Save As…", "File", "write copy", "Ctrl+Shift+S"),
    a("file.save_folder", "Save as Folder…", "File", "write directory", ""),
    a("file.export_png", "Export PNG…", "File", "image screenshot picture render", ""),
    a("file.export_svg", "Export SVG (Top View)…", "File", "svg vector drawing top view print diagram export", ""),
    a("file.export_modes", "Export Quantum Modes (JSON)…", "File", "quantum modes circuit qutip unitary json export", ""),
    a("file.export_bom", "Export BOM (CSV)…", "File", "bill of materials parts list excel", ""),
    a("file.compare", "Compare with…", "File", "diff compare version changes", ""),
    a("view.parts_list", "Parts List…", "View", "bom parts list stock price vendor order", ""),
    a("import.step", "Import Vendor Part…", "File", "step stp glb mesh cad", ""),
    a("import.url", "Import from URL…", "File", "url link web download thorlabs step", ""),
    a("catalog.open", "Catalog…", "File", "vendor book catalog browse download parts list", ""),
    a("library.import_folder", "Import Folder into Library…", "File", "step stp batch directory thorlabs vendor", ""),
    a("import.step_insert", "Insert STEP…", "File", "step stp cad quick drop add", ""),
    a("edit.undo", "Undo", "Edit", "revert", "Ctrl+Z"),
    a("edit.redo", "Redo", "Edit", "repeat", "Ctrl+Y"),
    a("selection.delete", "Delete Selection", "Edit", "remove", "Del"),
    a("edit.copy", "Copy", "Edit", "clipboard", "Ctrl+C"),
    a("edit.cut", "Cut", "Edit", "clipboard remove", "Ctrl+X"),
    a("edit.paste", "Paste", "Edit", "clipboard insert", "Ctrl+V"),
    a("edit.duplicate", "Duplicate", "Edit", "copy clone repeat", "Ctrl+D"),
    a("edit.group", "Group", "Edit", "group folder block", "Ctrl+G"),
    a("edit.ungroup", "Ungroup", "Edit", "ungroup folder block", "Ctrl+Shift+G"),
    a("workspace.layout", "3D Layout", "View", "workspace layout 3d", "Ctrl+1"),
    a("workspace.diagram", "2D Diagram", "View", "workspace diagram 2d schematic symbols page", "Ctrl+2"),
    a("view.3d", "3D view", "View", "perspective orbit", "P"),
    a("view.top", "Top view", "View", "plan orthographic 2d", "T"),
    a("view.split", "Split view", "View", "side by side 3d top", ""),
    a("view.frame_all", "Frame All", "View", "zoom fit everything", "Shift+F"),
    a("view.frame_selection", "Frame Selection", "View", "zoom fit focus", "F"),
    a("view.isolate", "Isolate Plate", "View", "platform hide others", ""),
    a("view.show_all", "Show All", "View", "unisolate exit isolation", "Esc"),
    a("library.show_builtin", "Show Built-in Demo Parts", "View", "library demo example parts catalog", ""),
    a("library.open", "Open Library", "View", "library parts components catalog browse", "A"),
    a("library.save_bundle", "Save Selection as Bundle…", "Edit", "bundle set group assembly library reuse save", ""),
    a("library.find", "Find Part", "View", "library search part catalog", "Ctrl+F"),
    a("view.beams", "Show beams", "View", "laser beam path optics trace", ""),
    a("view.beams_recalc", "Recalculate all beams", "View", "laser beam path optics trace block mesh update", ""),
    a("beam.recalc.path", "Recalculate path", "View", "laser beam selected part highlighted trace update", ""),
    a("beam.recalc.laser", "Calculate this laser", "View", "laser beam selected trace update", ""),
    a("view.theme.dark", "Dark Theme", "View", "appearance colour color", ""),
    a("view.theme.light", "Light Theme", "View", "appearance colour color", ""),
    a("view.theme.contrast", "High Contrast Theme", "View", "appearance accessibility colour color", ""),
    a("agents.connect", "Connect AI Agents", "File", "ai agent mcp claude codex gemini cursor copilot antigravity connect", ""),
    a("app.settings", "Settings…", "File", "preferences options graphics gpu quality anti-aliasing msaa shadows", "Ctrl+,"),
    a("agent.panel", "AI Agent Activity", "File", "ai agent mcp activity log stop resume requests", ""),
    a("help.shortcuts", "Keyboard Shortcuts", "View", "keys help cheat sheet", "?"),
    a("help.changelog", "What's New", "Help", "changelog release notes version history", ""),
    a("view.beam_profile", "Beam Profile", "View", "beam diameter width waist aperture distance chart fiber coupling", ""),
    a("edit.aim_mirror", "Aim Mirror at Target", "Edit", "mirror aim point turn reflect target select two", ""),
    a("view.bottom_dock", "Show/Hide Bottom Panel", "View", "dock beam profile problems parts list compare panel", ""),
    a("view.panels_reset", "Reset Panel Layout", "View", "dock panels tabs move size width height default", ""),
    a("view.preflight", "Setup Preflight", "View", "check issues blocked clipped collision attached table edge back reflection height validate", ""),
    a("help.about", "About & Licenses", "Help", "about version credits licence license slint third party notices", ""),
    a("app.check_updates", "Check for Updates", "Help", "update upgrade new version release install", ""),
    a("app.auto_updates", "Automatic Update Checks", "Help", "update daily check on off offline", ""),
    a("palette.open", "Command Palette", "View", "search actions commands", "S / Ctrl+K"),
    a("tool.select", "Select Tool", "Tools", "pointer pick", ""),
    a("tool.move", "Move Tool", "Tools", "translate drag gizmo", "M"),
    a("tool.rotate", "Rotate Tool", "Tools", "turn angle gizmo", ""),
    a("tool.measure", "Measure Tool", "Tools", "distance ruler dimension", "I"),
    a("tool.beam_camera", "Beam Camera", "Tools", "beam camera ccd spot profile profiler probe pin compare", ""),
    a("tool.constrain", "Constrain", "Tools", "joint mate flush concentric angle align face axis", ""),
    a("tool.rotate_left", "Rotate −15°", "Tools", "turn nudge counterclockwise", "Shift+R"),
    a("tool.rotate_right", "Rotate +15°", "Tools", "turn nudge clockwise", "R"),
    a("tool.ground", "Ground", "Tools", "fix lock anchor", ""),
    // Rigid Group returns with multi-selection (POLA-182): one selected node cannot group.
    a("view.focus", "Focus Mode", "View", "fullscreen hide panels ribbon menu canvas distraction free", "F11"),
    a("view.hide", "Hide/Show", "View", "visibility toggle selection", "H"),
    a("view.walls", "Hide Room Walls", "View", "room visibility", ""),
    a("scene.show_mounts", "Show/Hide Mounts in Scene", "View", "posts holders bases scene list", ""),
    a("view.isolate_selection", "Isolate Selection", "View", "focus hide others", ""),
    a("view.part_box", "Open Part Box", "View", "floating preview pick", ""),
    a("edit.rotate_90", "Rotate 90°", "Edit", "turn quarter", ""),
    a("platform.zone.add_rect", "Add Rectangular Zone", "Platform", "keep out area", ""),
    a("platform.zone.add_circle", "Add Circular Zone", "Platform", "keep out area round", ""),
    a("platform.import_dxf", "Import Platform Outline (DXF)…", "Platform", "dxf cad custom outline platform table breadboard import", ""),
    a("platform.delete", "Delete Platform", "Platform", "remove table breadboard", ""),
    a("room.walls", "Add or Remove Room", "Room", "walls floor room toggle", ""),
    a("room.door.add", "Add Door", "Room", "opening wall", ""),
    a("room.window.add", "Add Window", "Room", "opening wall", ""),
];

/// Case-insensitive; ranks prefix of title > word prefix > subsequence over title+group+keywords.
/// Empty query returns all, in table order. Pure.
pub fn search(query: &str) -> Vec<&'static ActionInfo> {
    let q = query.trim().to_lowercase();
    let mut hits: Vec<(u8, &'static ActionInfo)> = ACTIONS
        .iter()
        .filter_map(|info| {
            if q.is_empty() {
                return Some((0, info));
            }
            let title = info.title.to_lowercase();
            let all = format!("{} {} {}", title, info.group.to_lowercase(), info.keywords.to_lowercase());
            if title.starts_with(&q) {
                Some((0, info))
            } else if all.split_whitespace().any(|w| w.starts_with(&q)) {
                Some((1, info))
            } else if is_subsequence(&q, &all) {
                Some((2, info))
            } else {
                None
            }
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank); // stable: table order within a rank
    hits.into_iter().map(|(_, info)| info).collect()
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut hay = hay.chars();
    needle.chars().filter(|c| !c.is_whitespace()).all(|c| hay.any(|h| h == c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ranks_prefix_first_and_empty_returns_all() {
        assert_eq!(search("").len(), ACTIONS.len());
        assert_eq!(search("top")[0].id, "view.top");
        assert_eq!(search("save")[0].id, "file.save");
        // Title prefix ("Select Tool") beats word prefix ("Delete Selection") beats subsequence.
        let hits: Vec<_> = search("sel").iter().map(|a| a.id).collect();
        assert_eq!(&hits[..2], &["tool.select", "selection.delete"]);
        assert!(search("zzzq").is_empty());
    }
}
