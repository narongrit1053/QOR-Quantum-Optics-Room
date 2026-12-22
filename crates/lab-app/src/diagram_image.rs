//! Draws the page of a very large 2D Diagram on a thread of its own, so the window stays usable
//! meanwhile. It is the drawing and the picture [`SvgEditor::render_image`] makes at once for the
//! usual projects; a page asked for while another is drawn waits, and only the newest one is drawn.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use i_slint_common::sharedfontique::{self, svg::query_font};
use lab_app::svg::{Rendered, SvgOptions, SvgScene};
use lab_ui::{AppWindow, Diagram};
use resvg::{tiny_skia, usvg};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::app_state::AppState;

/// The font the window (and so a page drawn by it) uses.
static INTER: &[u8] = include_bytes!("../../../library/fonts/Inter-VariableFont.ttf");

/// A page to draw, and which one it is.
pub struct Job {
    pub id: u64,
    pub scene: Arc<SvgScene>,
    pub options: SvgOptions,
    /// Pixels the page has on the screen.
    pub size: (u32, u32),
}

/// A drawn page.
pub struct Page {
    pub id: u64,
    pub rendered: Rendered,
    pub pixels: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

thread_local! {
    static JOBS: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) };
    #[allow(clippy::type_complexity)]
    static SHOW: RefCell<Option<Rc<dyn Fn(Page)>>> = const { RefCell::new(None) };
}

/// Shows the drawn pages in the diagram they were asked for. Called once at startup.
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (ui, app) = (ui.as_weak(), app.clone());
    let show = move |page: Page| {
        let Some(ui) = ui.upgrade() else { return };
        let app = app.borrow();
        let mut slot = app.diagram.borrow_mut();
        // A page of a diagram that was closed meanwhile is not shown.
        let Some(editor) = slot.as_mut().filter(|e| e.asked_for(page.id)) else { return };
        if let Some(pixels) = page.pixels {
            ui.global::<Diagram>().set_image(Image::from_rgba8_premultiplied(pixels));
        }
        editor.drawn(page.id, page.rendered);
        if !editor.dragging() {
            crate::diagram::show_issues(&ui, editor);
        }
    };
    SHOW.with(|s| *s.borrow_mut() = Some(Rc::new(show)));
}

/// Has the page drawn; it shows up when it is ready.
pub fn draw(job: Job) {
    JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        let jobs = jobs.get_or_insert_with(|| {
            let (tx, rx) = channel();
            std::thread::Builder::new().name("diagram".into()).spawn(move || work(rx)).expect("a thread");
            tx
        });
        let _ = jobs.send(job);
    });
}

fn work(jobs: Receiver<Job>) {
    let mut fonts = Fonts::new();
    while let Ok(mut job) = jobs.recv() {
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        let rendered = job.scene.render(&job.options);
        let pixels = fonts.picture(&rendered.svg, job.size);
        let page = Page { id: job.id, rendered, pixels };
        let shown = slint::invoke_from_event_loop(move || {
            let show = SHOW.with(|s| s.borrow().clone());
            if let Some(show) = show {
                show(page);
            }
        });
        if shown.is_err() {
            return;
        }
    }
}

/// The fonts of the window: Slint can only be asked for them on the window's own thread.
struct Fonts(Arc<Mutex<sharedfontique::Collection>>);

impl Fonts {
    fn new() -> Self {
        let mut fonts = sharedfontique::create_collection(false);
        fonts.inner.register_fonts(INTER.to_vec().into(), None);
        Self(Arc::new(Mutex::new(fonts)))
    }

    /// The drawing as large as fits in `size` pixels, the way Slint makes a picture of it.
    fn picture(&mut self, svg: &str, size: (u32, u32)) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        let fonts = self.0.clone();
        let options = sharedfontique::svg::options(move |families, attributes, needed| {
            let mut fonts = fonts.lock().ok()?;
            let sharedfontique::Collection { inner, source_cache, .. } = &mut *fonts;
            query_font(inner, source_cache, families, attributes, needed)
        });
        let tree = usvg::Tree::from_str(svg, &options).ok()?;
        let size = tree.size().to_int_size().scale_to(tiny_skia::IntSize::from_wh(size.0, size.1)?);
        let (w, h) = (size.width(), size.height());
        let scale = tiny_skia::Transform::from_scale(w as f32 / tree.size().width(), h as f32 / tree.size().height());
        let mut pixels = SharedPixelBuffer::new(w, h);
        resvg::render(&tree, scale, &mut tiny_skia::PixmapMut::from_bytes(pixels.make_mut_bytes(), w, h)?);
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture made on the side is the one Slint makes, letter for letter.
    #[test]
    fn the_picture_is_the_one_slint_makes() {
        let (_ui, app, _models) = crate::controller::tests::demo_app();
        let a = app.borrow();
        let svg = SvgScene::new(&a.session.doc, &a.catalog, &a.beams).render(&SvgOptions { aspect: Some(1.5), ..Default::default() }).svg;
        assert!(svg.contains("<text"));
        // Whole pixels: at its own size Slint does not scale the picture at all.
        let (start, rest) = svg.split_once(" width=\"").unwrap();
        let svg = format!("{start} width=\"1800\" height=\"1200\" {}", &rest[rest.find("font-family").unwrap()..]);
        let theirs = Image::load_from_svg_data(svg.as_bytes()).unwrap().to_rgba8_premultiplied().unwrap();
        let ours = Fonts::new().picture(&svg, (theirs.width(), theirs.height())).unwrap();
        assert_eq!((ours.width(), ours.height()), (theirs.width(), theirs.height()));
        let differ = ours.as_slice().iter().zip(theirs.as_slice()).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "of {} pixels", ours.as_slice().len());
    }
}
