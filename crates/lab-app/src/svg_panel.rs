//! The 2D export panel: a preview of the top-view SVG where parts and labels can be selected,
//! moved, turned, scaled and hidden before saving. The adjustments live in a draft; they reach the
//! project (as `svg_export`, one undo step) only when the drawing is saved, and never the 3D scene.

use lab_app::svg::{PartHit, Rendered, SvgOptions, SvgScene};
use lab_core::glam::DVec2;
use lab_core::model::{NodeId, PartExport, SvgExport, SvgTheme};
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

/// A pan in progress: the page under the pointer stays under the pointer.
struct Pan {
    start: DVec2,
    centre: DVec2,
    view: [f64; 4],
}

const MAX_ZOOM: f64 = 16.0;

/// Draft state of the open export panel.
pub struct SvgEditor {
    scene: SvgScene,
    pub draft: SvgExport,
    selected: Option<NodeId>,
    drag: Option<Drag>,
    last: Rendered,
    /// Page rectangle kept while a drag is going on.
    frozen: Option<[f64; 4]>,
    /// Preview zoom (1 = the whole drawing) and the page point at its centre. Preview only.
    zoom: f64,
    centre: DVec2,
    pan: Option<Pan>,
}

impl SvgEditor {
    pub fn new(scene: SvgScene, mut draft: SvgExport) -> Self {
        // Entries of parts that no longer exist would only sit in the file.
        draft.parts.retain(|p| scene.has_part(p.id));
        let last = scene.render(&SvgOptions::from(&draft));
        Self { scene, draft, selected: None, drag: None, last, frozen: None, zoom: 1.0, centre: DVec2::ZERO, pan: None }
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
        o.page = self.frozen.or_else(|| self.zoom_page());
        o
    }

    /// The page rectangle of the zoomed preview; `None` when it shows the whole drawing.
    fn zoom_page(&self) -> Option<[f64; 4]> {
        if self.zoom <= 1.0 {
            return None;
        }
        let [_, _, w, h] = self.last.fit;
        let (w, h) = (w / self.zoom, h / self.zoom);
        Some([self.centre.x - w / 2.0, self.centre.y - h / 2.0, w, h])
    }

    fn zoom_by(&mut self, factor: f64) {
        let [x, y, w, h] = self.last.fit;
        if self.zoom <= 1.0 {
            // Start from the selected part when there is one, else from the middle of the drawing.
            let part = self.selected.and_then(|id| self.scene.part_origin(id));
            self.centre = part.unwrap_or(DVec2::new(x + w / 2.0, y + h / 2.0));
        }
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
    }

    /// Page position (mm) of a pointer position inside the preview box.
    fn to_page(&self, x: f64, y: f64, w: f64, h: f64) -> DVec2 {
        Self::to_page_in(self.last.view_box, x, y, w, h)
    }

    fn to_page_in([vx, vy, vw, vh]: [f64; 4], x: f64, y: f64, w: f64, h: f64) -> DVec2 {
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
                // A drag on empty paper moves a zoomed drawing, keeping the selection.
                self.pan = (hit.is_none() && self.zoom > 1.0).then_some(Pan { start: at, centre: self.centre, view: self.last.view_box });
                if self.pan.is_none() {
                    self.selected = hit.map(|(id, _)| id);
                }
                self.frozen = hit.map(|_| self.last.view_box);
                self.drag = hit.map(|(id, grab)| Drag { id, grab, start: at, original: self.draft.part(id).cloned().unwrap_or_else(|| PartExport::new(id)) });
                true
            }
            "move" => {
                if let Some(pan) = &self.pan {
                    let here = Self::to_page_in(pan.view, x, y, w, h);
                    self.centre = pan.centre - (here - pan.start);
                    return true;
                }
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
                self.pan.take().is_some() | self.drag.take().is_some()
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
            "theme" => {
                self.draft.theme = match self.draft.theme {
                    SvgTheme::Light => SvgTheme::Dark,
                    SvgTheme::Dark => SvgTheme::BlackWhite,
                    SvgTheme::BlackWhite => SvgTheme::Light,
                }
            }
            "crop" => {
                self.draft.crop = !self.draft.crop;
                self.zoom = 1.0;
            }
            "arrows" => self.draft.arrows = !self.draft.arrows,
            "zoom" => match arg {
                "in" => self.zoom_by(2.0),
                "out" => self.zoom_by(0.5),
                _ => self.zoom = 1.0,
            },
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
        ui.set_export_svg_theme(
            match self.draft.theme {
                SvgTheme::Light => "Light",
                SvgTheme::Dark => "Dark",
                SvgTheme::BlackWhite => "B/W",
            }
            .into(),
        );
        ui.set_export_svg_crop(self.draft.crop);
        ui.set_export_svg_arrows(self.draft.arrows);
        ui.set_export_svg_zoom(format!("{:.0}%", self.zoom * 100.0).into());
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

    fn demo_editor() -> SvgEditor {
        let catalog = lab_catalog::Catalog::load_builtin().0;
        let doc = lab_core::sample::demo_document();
        let trace = lab_optics::trace_document(&doc, &|p| catalog.get(p).cloned());
        SvgEditor::new(SvgScene::new(&doc, &catalog, &trace), SvgExport::default())
    }

    #[test]
    fn theme_crop_and_arrows_buttons_change_the_draft() {
        let mut e = demo_editor();
        assert_eq!((e.draft.theme, e.draft.crop, e.draft.arrows), (SvgTheme::Light, true, false));
        for want in [SvgTheme::Dark, SvgTheme::BlackWhite, SvgTheme::Light] {
            assert!(e.action("theme"));
            assert_eq!(e.draft.theme, want);
        }
        e.action("crop");
        e.action("arrows");
        assert_eq!((e.draft.crop, e.draft.arrows), (false, true));
        // The saved drawing follows the draft.
        e.draft.theme = SvgTheme::Dark;
        assert!(e.final_svg().contains("#1e1f22"));
    }

    #[test]
    fn zoom_narrows_the_page_and_fit_restores_it() {
        let mut e = demo_editor();
        let [fx, fy, fw, fh] = e.last.fit;
        assert!(e.zoom_page().is_none());
        e.action("zoom:in");
        let [x, y, w, h] = e.zoom_page().unwrap();
        assert!((w - fw / 2.0).abs() < 1e-9 && (h - fh / 2.0).abs() < 1e-9);
        // Zoomed about the middle of the drawing.
        assert!((x + w / 2.0 - (fx + fw / 2.0)).abs() < 1e-9 && (y + h / 2.0 - (fy + fh / 2.0)).abs() < 1e-9);
        for _ in 0..10 {
            e.action("zoom:in");
        }
        assert_eq!(e.zoom, MAX_ZOOM);
        e.action("zoom:out");
        assert_eq!(e.zoom, MAX_ZOOM / 2.0);
        e.action("zoom:fit");
        assert!(e.zoom_page().is_none());
        // Zooming out below the whole drawing is not possible.
        e.action("zoom:out");
        assert_eq!(e.zoom, 1.0);
    }

    #[test]
    fn dragging_empty_paper_pans_a_zoomed_drawing() {
        let mut e = demo_editor();
        // Not zoomed: nothing to pan, an empty click only clears the selection.
        e.pointer("down", 1.0, 1.0, 400.0, 300.0);
        e.pointer("move", 40.0, 40.0, 400.0, 300.0);
        e.pointer("up", 40.0, 40.0, 400.0, 300.0);
        assert_eq!(e.centre, DVec2::ZERO);
        e.action("zoom:in");
        let before = e.centre;
        let rect = e.zoom_page().unwrap();
        e.last.view_box = rect;
        e.last.hits.clear();
        e.pointer("down", 200.0, 150.0, 400.0, 300.0);
        e.pointer("move", 100.0, 150.0, 400.0, 300.0);
        e.pointer("up", 100.0, 150.0, 400.0, 300.0);
        // The paper followed the pointer to the left, so the view moved right.
        assert!(e.centre.x > before.x && (e.centre.y - before.y).abs() < 1e-9);
    }

    #[test]
    fn point_in_polygon() {
        let square = [DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), DVec2::new(4.0, 4.0), DVec2::new(0.0, 4.0)];
        assert!(inside(&square, DVec2::new(2.0, 2.0)));
        assert!(!inside(&square, DVec2::new(5.0, 2.0)));
        assert!(!inside(&[], DVec2::ZERO));
    }
}
