//! The 2D export panel: a preview of the top-view SVG where parts and labels can be selected,
//! moved, turned, scaled and hidden before saving. The adjustments live in a draft; they reach the
//! project (as `svg_export`, one undo step) only when the drawing is saved, and never the 3D scene.

use lab_app::svg::{PartHit, Rendered, SvgOptions, SvgScene};
use lab_core::glam::DVec2;
use lab_core::model::{NodeId, PartExport, SvgExport};
use lab_ui::{AppWindow, SvgPartRow};
use slint::{Image, ModelRc, VecModel};

use crate::app_state::AppState;

#[derive(Clone, Copy)]
enum Grab {
    Part,
    Label,
}

struct Drag {
    id: NodeId,
    grab: Grab,
    start: DVec2,
    original: PartExport,
}

/// Draft state of the open export panel.
pub struct SvgEditor {
    scene: SvgScene,
    pub draft: SvgExport,
    selected: Option<NodeId>,
    drag: Option<Drag>,
    last: Rendered,
    /// Page rectangle kept while a drag is going on.
    frozen: Option<[f64; 4]>,
}

impl SvgEditor {
    pub fn new(scene: SvgScene, mut draft: SvgExport) -> Self {
        // Entries of parts that no longer exist would only sit in the file.
        draft.parts.retain(|p| scene.has_part(p.id));
        let last = scene.render(&SvgOptions::from(&draft));
        Self { scene, draft, selected: None, drag: None, last, frozen: None }
    }

    /// The drawing as it will be saved (no selection frame).
    pub fn final_svg(&self) -> String {
        self.scene.render(&SvgOptions::from(&self.draft)).svg
    }

    /// The draft without neutral entries, ready to store in the project.
    pub fn settings(&self) -> SvgExport {
        let mut s = self.draft.clone();
        s.parts.retain(|p| !p.is_neutral());
        s
    }

    fn options(&self, fast: bool) -> SvgOptions {
        let mut o = SvgOptions::from(&self.draft);
        o.selected = self.selected;
        // The hole grid can be thousands of circles: leave it out while dragging.
        o.holes &= !fast;
        o.page = self.frozen;
        o
    }

    /// Page position (mm) of a pointer position inside the preview box.
    fn to_page(&self, x: f64, y: f64, w: f64, h: f64) -> DVec2 {
        let [vx, vy, vw, vh] = self.last.view_box;
        let scale = (w / vw).min(h / vh).max(1e-9);
        DVec2::new((x - (w - vw * scale) / 2.0) / scale + vx, (y - (h - vh * scale) / 2.0) / scale + vy)
    }

    fn pick(&self, at: DVec2) -> Option<(NodeId, Grab)> {
        let label = |h: &PartHit| h.label.is_some_and(|(lo, hi)| at.cmpge(lo).all() && at.cmple(hi).all());
        self.last
            .hits
            .iter()
            .rev()
            .find(|h| label(h))
            .map(|h| (h.id, Grab::Label))
            .or_else(|| self.last.hits.iter().rev().find(|h| inside(&h.outline, at)).map(|h| (h.id, Grab::Part)))
    }

    /// Pointer events from the preview. Returns true when the drawing changed.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64, w: f64, h: f64) -> bool {
        if w < 1.0 || h < 1.0 {
            return false;
        }
        let at = self.to_page(x, y, w, h);
        match kind {
            "down" => {
                let hit = self.pick(at);
                self.selected = hit.map(|(id, _)| id);
                self.frozen = hit.map(|_| self.last.view_box);
                self.drag = hit.map(|(id, grab)| Drag { id, grab, start: at, original: self.draft.part(id).cloned().unwrap_or_else(|| PartExport::new(id)) });
                true
            }
            "move" => {
                let Some(d) = &self.drag else { return false };
                let delta = at - d.start;
                let (id, grab, o) = (d.id, d.grab, d.original.clone());
                let p = self.draft.part_mut(id);
                match grab {
                    Grab::Part => (p.dx, p.dy) = (o.dx + delta.x, o.dy + delta.y),
                    Grab::Label => (p.label_dx, p.label_dy) = (o.label_dx + delta.x, o.label_dy + delta.y),
                }
                true
            }
            "up" => {
                self.frozen = None;
                self.drag.take().is_some()
            }
            _ => false,
        }
    }

    /// A button of the panel. Returns true when the drawing changed.
    pub fn action(&mut self, action: &str) -> bool {
        let (name, arg) = action.split_once(':').unwrap_or((action, ""));
        let number = |s: &str| s.parse::<f64>().ok();
        match name {
            "mode" => self.draft.symbols = arg == "symbols",
            "holes" => self.draft.holes = !self.draft.holes,
            "labels" => self.draft.labels = !self.draft.labels,
            "margin" => self.draft.margin_pct = (self.draft.margin_pct + number(arg).unwrap_or(0.0)).clamp(0.0, 20.0),
            "select" => {
                let rows: Vec<NodeId> = self.scene.optical_parts().map(|(id, ..)| id).collect();
                self.selected = arg.parse::<usize>().ok().and_then(|i| rows.get(i).copied());
            }
            "reset-all" => self.draft.parts.clear(),
            _ => {
                let Some(id) = self.selected else { return false };
                match name {
                    "move" => {
                        let (a, b) = arg.split_once(',').unzip();
                        let (dx, dy) = (a.and_then(number).unwrap_or(0.0), b.and_then(number).unwrap_or(0.0));
                        let p = self.draft.part_mut(id);
                        (p.dx, p.dy) = (p.dx + dx, p.dy + dy);
                    }
                    "rotate" => {
                        let p = self.draft.part_mut(id);
                        p.rotation = (p.rotation + number(arg).unwrap_or(0.0)).rem_euclid(360.0);
                    }
                    "scale" => {
                        let p = self.draft.part_mut(id);
                        p.scale = (p.scale * number(arg).unwrap_or(1.0)).clamp(0.1, 10.0);
                    }
                    "hide" => {
                        let p = self.draft.part_mut(id);
                        p.hidden = !p.hidden;
                    }
                    "reset" => self.draft.parts.retain(|p| p.id != id),
                    _ => return false,
                }
            }
        }
        true
    }

    fn selection_text(&self) -> String {
        let Some(id) = self.selected else { return "No part selected. Click one in the preview or the list.".into() };
        let name = self.scene.part_name(id).unwrap_or("?");
        let Some(p) = self.draft.part(id).filter(|p| !p.is_neutral()) else { return format!("{name}: unchanged") };
        let mut notes = Vec::new();
        if p.dx != 0.0 || p.dy != 0.0 {
            notes.push(format!("moved {:.1}, {:.1} mm", p.dx, p.dy));
        }
        if p.rotation != 0.0 {
            notes.push(format!("turned {:.0}°", p.rotation));
        }
        if p.scale != 1.0 {
            notes.push(format!("scale {:.2}", p.scale));
        }
        if p.label_dx != 0.0 || p.label_dy != 0.0 {
            notes.push("label moved".into());
        }
        if p.hidden {
            notes.push("hidden".into());
        }
        format!("{name}: {}", notes.join(", "))
    }

    /// Redraws the preview and the panel's properties. `fast` while a drag is going on.
    pub fn refresh(&mut self, ui: &AppWindow, fast: bool) {
        let rendered = self.scene.render(&self.options(fast));
        if let Ok(image) = Image::load_from_svg_data(rendered.svg.as_bytes()) {
            ui.set_export_svg_preview(image);
        }
        self.last = rendered;
        ui.set_export_svg_symbols(self.draft.symbols);
        ui.set_export_svg_holes(self.draft.holes);
        ui.set_export_svg_labels(self.draft.labels);
        ui.set_export_svg_margin(format!("{:.0}%", self.draft.margin_pct).into());
        ui.set_export_svg_selection(self.selection_text().into());
        let rows: Vec<SvgPartRow> = self
            .scene
            .optical_parts()
            .map(|(id, name, symbol)| {
                let p = self.draft.part(id);
                SvgPartRow {
                    name: name.into(),
                    selected: self.selected == Some(id),
                    hidden: p.is_some_and(|p| p.hidden),
                    symbol,
                    edited: p.is_some_and(|p| !p.is_neutral()),
                }
            })
            .collect();
        ui.set_export_svg_parts(ModelRc::new(VecModel::from(rows)));
    }
}

/// Ray casting: is `p` inside the polygon?
fn inside(poly: &[DVec2], p: DVec2) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Builds the editor from the open project and shows it in the sheet.
pub fn open(ui: &AppWindow, app: &mut AppState) {
    let scene = SvgScene::new(&app.session.doc, &app.catalog, &app.beams);
    let mut editor = SvgEditor::new(scene, app.session.doc.svg_export.clone());
    editor.refresh(ui, false);
    app.svg_edit = Some(editor);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_in_polygon() {
        let square = [DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), DVec2::new(4.0, 4.0), DVec2::new(0.0, 4.0)];
        assert!(inside(&square, DVec2::new(2.0, 2.0)));
        assert!(!inside(&square, DVec2::new(5.0, 2.0)));
        assert!(!inside(&[], DVec2::ZERO));
    }
}
