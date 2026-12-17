//! "Catalog…" (POLA-173, POLA-193): browse the catalog database (`lab_catalog::db`), keep a pick
//! list in `%APPDATA%\LabSetup\catalog-list.json`, download & import the list in one batch, and
//! run the in-app Thorlabs update (`catalog_update`).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lab_catalog::book::BookItem;
use lab_catalog::db::CatalogDb;
use lab_ui::{AppWindow, CatalogRow};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::catalog_update::{self, UpdateEvent, thousands};
use lab_app::live::protocol::ErrorCode;

const MAX_ROWS: usize = 500;
/// Longest side of the thumbnail copies the window shows.
const THUMB_PX: u32 = 128;
/// Decoded thumbnails kept per session (about 64 KB each); the cache restarts past this.
const THUMBS_MAX: usize = 1000;
/// How often decoded thumbnails reach the rows.
const THUMB_BATCH: Duration = Duration::from_millis(200);
const START_FAILED: &str =
    "Update stopped: another LabSetup window is updating, or the update folder is not writable. Press Update to continue.";

#[derive(Default)]
struct State {
    query: String,
    /// Index into `categories()`; 0 is "All".
    category: usize,
    selected: Option<String>,
    list: Vec<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Decoded small thumbnails by part, while the window is open (at most `THUMBS_MAX`).
    static THUMBS: RefCell<HashMap<String, slint::Image>> = RefCell::new(HashMap::new());
    /// Applies decoded thumbnails in batches while the window is open.
    static THUMB_TIMER: slint::Timer = slint::Timer::default();
    /// Search debounce: restarted on every keystroke.
    static SEARCH_TIMER: slint::Timer = slint::Timer::default();
    /// The UI thread's own connection; `None` until the startup sync is done (WAL lets it read
    /// while the updater writes).
    static DB: RefCell<Option<CatalogDb>> = const { RefCell::new(None) };
    /// For refreshes that start outside `connect`'s callback (startup sync, update events).
    static APP: RefCell<Option<Rc<RefCell<AppState>>>> = const { RefCell::new(None) };
    /// Bumped on every Update and Cancel; events of an older update are ignored.
    static UPDATE_GEN: Cell<u64> = const { Cell::new(0) };
    /// Watches `catalog_update::running()` while an update runs (a panic sends no event).
    static UPDATE_POLL: slint::Timer = slint::Timer::default();
}

/// `f` on the UI connection; the default (empty) result while the database is not ready.
fn with_db<T: Default>(f: impl FnOnce(&CatalogDb) -> T) -> T {
    DB.with(|d| d.borrow().as_ref().map(f).unwrap_or_default())
}

/// "All", then the distinct second-level categories, sorted.
fn categories() -> Vec<String> {
    std::iter::once("All".to_string()).chain(with_db(CatalogDb::categories)).collect()
}

// shortcut: items are keyed by part number alone, so two vendors sharing one show the first; key by (vendor, part) if that happens.
fn find(part: &str) -> Option<BookItem> {
    with_db(|db| db.find(part))
}

/// Product page URL from the local catalog database for `part`, if present and non-empty.
pub fn find_url(part: &str) -> Option<String> {
    find(part).map(|b| b.url).filter(|u| !u.is_empty())
}

fn list_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("LabSetup").join("catalog-list.json"))
}

fn load_list() -> Vec<String> {
    list_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_list(list: &[String]) {
    let Some(path) = list_path() else { return };
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(list).unwrap_or_default()));
    if let Err(error) = written {
        eprintln!("catalog list not saved: {error}");
    }
}

/// Creates the catalogs folder if missing and opens it in Explorer.
fn open_catalogs_folder() {
    let Some(dir) = lab_catalog::catalogs_dir() else { return };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        eprintln!("could not create {}: {error}", dir.display());
        return;
    }
    if let Err(error) = std::process::Command::new("explorer.exe").arg(&dir).spawn() {
        eprintln!("could not open {}: {error}", dir.display());
    }
}

/// Opens `url` in the default browser; only http(s) links are opened.
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    // rundll32 passes the URL through untouched (`cmd /c start` would split it at '&').
    let mut cmd = std::process::Command::new("rundll32.exe");
    cmd.args(["url.dll,FileProtocolHandler", url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if let Err(error) = cmd.spawn() {
        eprintln!("could not open {url}: {error}");
    }
}

/// `<vendor>_<part>.<ext>` as a safe file name, for an item with an image.
fn thumb_name(item: &BookItem) -> Option<String> {
    let url = item.image.as_deref()?;
    let ext = url.split('?').next()?.rsplit('.').next()?.to_lowercase();
    if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) {
        return None;
    }
    Some(format!("{}.{ext}", lab_import::sanitize_file_name(&format!("{}_{}", item.vendor, item.part))))
}

/// `%LOCALAPPDATA%\LabSetup\thumbs\<thumb_name>`.
fn thumb_path(item: &BookItem) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("LabSetup").join("thumbs");
    Some(dir.join(thumb_name(item)?))
}

/// `<name>.128.png` next to the original: the copy the window shows (the originals are up to
/// 1200 px, about 5 MB each once decoded).
fn small_path(original: &Path) -> PathBuf {
    original.with_extension(format!("{THUMB_PX}.png"))
}

/// Decodes a downloaded original; Slint's loader has no webp, so webp goes through image-webp (POLA-180).
fn decode_original(path: &Path) -> Result<image::RgbaImage, String> {
    if path.extension().is_none_or(|e| e != "webp") {
        return image::open(path).map(|i| i.to_rgba8()).map_err(|e| e.to_string());
    }
    let file = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let mut decoder = image_webp::WebPDecoder::new(file).map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    let mut buf = vec![0; decoder.output_buffer_size().ok_or("webp too large")?];
    decoder.read_image(&mut buf).map_err(|e| e.to_string())?;
    let image = if decoder.has_alpha() {
        image::RgbaImage::from_raw(w, h, buf).map(image::DynamicImage::ImageRgba8)
    } else {
        image::RgbImage::from_raw(w, h, buf).map(image::DynamicImage::ImageRgb8)
    };
    image.map(|i| i.to_rgba8()).ok_or_else(|| "webp size mismatch".into())
}

/// Worker thread: the small copy of `original` as pixels; made and saved next to it on first use.
fn small_pixels(original: &Path) -> Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>, String> {
    let small = small_path(original);
    let image = match image::open(&small) {
        Ok(image) => image.to_rgba8(),
        Err(_) => {
            let image = image::DynamicImage::ImageRgba8(decode_original(original)?).thumbnail(THUMB_PX, THUMB_PX).to_rgba8();
            let tmp = small.with_extension("png.tmp");
            let saved = image.save_with_format(&tmp, image::ImageFormat::Png).map_err(|e| e.to_string());
            if let Err(error) = saved.and_then(|_| std::fs::rename(&tmp, &small).map_err(|e| e.to_string())) {
                eprintln!("thumbnail {}: small copy not saved: {error}", small.display()); // shown anyway
            }
            image
        }
    };
    let (w, h) = image.dimensions();
    Ok(slint::SharedPixelBuffer::clone_from_slice(image.as_raw(), w, h))
}

/// Work for the thumbnail thread, popped from the back: (part, image URL, original file).
static QUEUE: Mutex<Vec<(String, String, PathBuf)>> = Mutex::new(Vec::new());
/// Decoded small thumbnails waiting for the UI thread's next batch.
static DECODED: Mutex<Vec<(String, slint::SharedPixelBuffer<slint::Rgba8Pixel>)>> = Mutex::new(Vec::new());
/// Parts that failed this session, worker flag.
static FAILED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Replaces the queue with the thumbnails of `items` that are not decoded yet (files already on
/// disk first, then downloads) and starts the single worker thread if it is not running; the
/// worker exits when the queue is empty.
fn fetch_thumbs(items: &[BookItem]) {
    let failed = FAILED.lock().unwrap().clone();
    let (local, remote): (Vec<_>, Vec<_>) = THUMBS.with(|t| {
        let t = t.borrow();
        items
            .iter()
            .filter(|i| !failed.contains(&i.part) && !t.contains_key(&i.part))
            .filter_map(|i| Some((i.part.clone(), i.image.clone()?, thumb_path(i)?)))
            .partition(|(_, _, p)| p.exists())
    });
    let jobs: Vec<_> = remote.into_iter().rev().chain(local.into_iter().rev()).collect();
    let empty = jobs.is_empty();
    *QUEUE.lock().unwrap() = jobs;
    if empty || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        let job = QUEUE.lock().unwrap().pop();
        let Some((part, url, path)) = job else {
            RUNNING.store(false, Ordering::SeqCst);
            // A search may have queued work between the pop and the store.
            if QUEUE.lock().unwrap().is_empty() || RUNNING.swap(true, Ordering::SeqCst) {
                return;
            }
            continue;
        };
        let tmp = path.with_extension("part");
        let downloaded = if path.exists() {
            Ok(())
        } else {
            path.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .map_err(|e| e.to_string())
                .and_then(|_| crate::import_url::require_https(&url))
                .and_then(|_| crate::import_url::curl(&["--", &url], None))
                .and_then(|bytes| std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string()))
        };
        match downloaded.and_then(|_| small_pixels(&path)) {
            Ok(pixels) => DECODED.lock().unwrap().push((part, pixels)),
            Err(error) => {
                eprintln!("thumbnail {part}: {error}");
                FAILED.lock().unwrap().insert(part);
            }
        }
    });
}

/// UI thread, every `THUMB_BATCH` while the window is open: hands the decoded thumbnails to the
/// rows in one pass over each model.
fn apply_thumbs(ui: &AppWindow) {
    let decoded = std::mem::take(&mut *DECODED.lock().unwrap());
    if decoded.is_empty() {
        return;
    }
    let new: HashMap<String, slint::Image> = decoded.into_iter().map(|(p, px)| (p, slint::Image::from_rgba8(px))).collect();
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.len() + new.len() > THUMBS_MAX {
            t.clear(); // the rows keep their own copies
        }
        t.extend(new.iter().map(|(p, i)| (p.clone(), i.clone())));
    });
    for model in [ui.get_catalog_rows(), ui.get_catalog_list()] {
        for i in 0..model.row_count() {
            if let Some(mut r) = model.row_data(i)
                && let Some(image) = new.get(r.part.as_str())
            {
                r.thumb = image.clone();
                model.set_row_data(i, r);
            }
        }
    }
}

/// Drops the decoded thumbnails and pending work when the window closes.
fn drop_thumbs() {
    THUMB_TIMER.with(slint::Timer::stop);
    QUEUE.lock().unwrap().clear();
    DECODED.lock().unwrap().clear();
    THUMBS.with(|t| t.borrow_mut().clear());
}

/// Part numbers of the parts in the user library (ids are `<vendor>:<part>`).
fn in_library(app: &AppState) -> BTreeSet<String> {
    let c = &app.catalog;
    c.all()
        .iter()
        .filter(|d| c.source(&d.id) == Some(lab_catalog::Source::User))
        .filter_map(|d| d.id.split_once(':').map(|(_, p)| p.to_string()))
        .collect()
}

fn row(item: &BookItem, library: &BTreeSet<String>, selected: bool) -> CatalogRow {
    let badge = if library.contains(&item.part) {
        "In library"
    } else if item.step.is_none() {
        "No STEP"
    } else {
        ""
    };
    CatalogRow { part: item.part.as_str().into(), name: format!("{} · {}", item.vendor, item.name).into(), badge: badge.into(), selected, thumb: THUMBS.with(|t| t.borrow().get(&item.part).cloned()).unwrap_or_default() }
}

fn refresh(ui: &AppWindow, app: &AppState) {
    STATE.with(|s| {
        let s = s.borrow();
        let library = in_library(app);
        let categories = categories();
        let category = categories.get(s.category).filter(|_| s.category > 0).map(String::as_str);
        let (hits, total) = with_db(|db| db.search(&s.query, category, MAX_ROWS));
        let selected = |i: &BookItem| s.selected.as_deref() == Some(i.part.as_str());
        let rows: Vec<CatalogRow> = hits.iter().map(|i| row(i, &library, selected(i))).collect();
        ui.set_catalog_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_catalog_count(
            if total > MAX_ROWS { format!("showing {MAX_ROWS} of {}", thousands(total)) } else { format!("{} parts", thousands(total)) }.into(),
        );
        let listed: Vec<BookItem> = s.list.iter().filter_map(|p| find(p)).collect();
        let list: Vec<CatalogRow> = listed.iter().map(|i| row(i, &library, selected(i))).collect();
        ui.set_catalog_list(ModelRc::new(VecModel::from(list)));
        fetch_thumbs(&[listed, hits].concat());
        detail(ui, &s);
    });
}

/// The detail pane for the selected part.
fn detail(ui: &AppWindow, s: &State) {
    let item = s.selected.as_deref().and_then(find);
    let item = item.as_ref();
    let text = |f: fn(&BookItem) -> Option<&String>| item.and_then(f).map_or_else(Default::default, |t| t.as_str().into());
    ui.set_catalog_part(text(|i| Some(&i.part)));
    ui.set_catalog_name(text(|i| Some(&i.name)));
    let path = |i: &BookItem| std::iter::once(&i.vendor).chain(&i.category).cloned().collect::<Vec<_>>().join(" › ");
    ui.set_catalog_path(item.map_or_else(Default::default, |i| path(i).into()));
    ui.set_catalog_description(text(|i| Some(&i.description)));
    ui.set_catalog_url(text(|i| Some(&i.url)));
    ui.set_catalog_cad_pdf(text(|i| i.cad_pdf.as_ref()));
    ui.set_catalog_step_url(text(|i| i.step.as_ref()));
    ui.set_catalog_listed(item.is_some_and(|i| s.list.contains(&i.part)));
}

/// Moves the `selected` flag in both models and updates the detail pane; nothing is rebuilt.
fn select(ui: &AppWindow, part: &str) {
    for model in [ui.get_catalog_rows(), ui.get_catalog_list()] {
        for i in 0..model.row_count() {
            if let Some(mut r) = model.row_data(i).filter(|r| r.selected != (r.part == part)) {
                r.selected = r.part == part;
                model.set_row_data(i, r);
            }
        }
    }
    STATE.with(|s| detail(ui, &s.borrow()));
}

/// Shows the window; the list is read from disk each time it opens.
pub fn open(ui: &AppWindow, app: &AppState) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.list = load_list();
        // The search box opens empty, so the filter must too.
        s.query.clear();
    });
    load_meta(ui);
    ui.set_catalog_category(STATE.with(|s| s.borrow().category) as i32);
    refresh(ui, app);
    let w = ui.as_weak();
    THUMB_TIMER.with(|t| {
        t.start(slint::TimerMode::Repeated, THUMB_BATCH, move || {
            if let Some(ui) = w.upgrade() {
                apply_thumbs(&ui);
            }
        })
    });
    ui.set_catalog_open(true);
}

/// Categories, the empty flag and the override hint, from the database.
fn load_meta(ui: &AppWindow) {
    ui.set_catalog_categories(ModelRc::new(VecModel::from(categories().into_iter().map(Into::into).collect::<Vec<_>>())));
    let has_rows = with_db(|db| !db.is_empty());
    ui.set_catalog_empty(!has_rows && !ui.get_catalog_updating());
    let hint = with_db(CatalogDb::overrides).into_iter().next().map(|(file, n)| {
        format!("{file} overrides {} updated Thorlabs parts. Remove it from the catalogs folder to use the update.", thousands(n))
    });
    ui.set_catalog_hint(hint.unwrap_or_default().into());
}

/// `Thorlabs parts updated <date> · A full update takes about 20 min.`
fn idle_status() -> String {
    let updated = with_db(CatalogDb::last_updated).map_or_else(
        || "Thorlabs parts never updated".to_string(),
        |t| {
            let time = std::time::UNIX_EPOCH + Duration::from_secs(t.max(0) as u64);
            let [year, month, day, ..] = crate::files::local_parts(time);
            format!("Thorlabs parts updated {year:04}-{month:02}-{day:02}")
        },
    );
    match with_db(catalog_update::planned_requests) {
        Some(n) => format!("{updated} · A full update takes {}.", catalog_update::duration_text(n)),
        None => updated,
    }
}

/// Opens the database and imports changed catalog JSON files on a background thread, then gives
/// the UI thread its own connection and shows the rows.
pub fn startup_sync(ui: &AppWindow) {
    ui.set_catalog_loading(true);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        // Opened here, not on the UI thread: `open` writes, and may wait on another process's swap.
        let db = match lab_catalog::catalog_db_path().as_deref().map(CatalogDb::open) {
            Some(Ok(mut db)) => {
                if let Some(dir) = lab_catalog::catalogs_dir() {
                    for (file, error) in db.sync_json_dir(&dir).skipped {
                        eprintln!("catalog {file} skipped: {error}");
                    }
                }
                Some(db)
            }
            Some(Err(error)) => {
                eprintln!("catalog database not opened: {error}");
                None
            }
            None => {
                eprintln!("catalog database not opened: LOCALAPPDATA is not set");
                None
            }
        };
        let _ = w.upgrade_in_event_loop(move |ui| {
            DB.with(|d| *d.borrow_mut() = db);
            ui.set_catalog_loading(false);
            ui.set_catalog_update_status(idle_status().into());
            show_db(&ui);
        });
    });
}

/// After the database changed: meta, and the rows if the window is open.
fn show_db(ui: &AppWindow) {
    load_meta(ui);
    if ui.get_catalog_open()
        && let Some(app) = APP.with(|a| a.borrow().clone())
    {
        refresh(ui, &app.borrow());
    }
}

/// Ends the update state: the button turns back into Update and `status` is shown.
fn update_ended(ui: &AppWindow, status: String) {
    UPDATE_POLL.with(|t| t.stop());
    ui.set_catalog_updating(false);
    ui.set_catalog_update_status(status.into());
    load_meta(ui);
}

fn stopped(reason: &str) -> String {
    format!("Update stopped: {reason}. Press Update to continue.")
}

fn on_update_event(ui: &AppWindow, generation: u64, event: UpdateEvent) {
    if UPDATE_GEN.with(Cell::get) != generation {
        // A cancel that came too late: the swap is done, so show its rows (unless a new update owns the status).
        if let UpdateEvent::Finished(_) = event {
            if !ui.get_catalog_updating() {
                ui.set_catalog_update_status(idle_status().into());
            }
            show_db(ui);
        }
        return; // an update the user cancelled
    }
    match event {
        UpdateEvent::Progress { section, done, total } => ui.set_catalog_update_status(
            format!("Updating Thorlabs: {section} · request {done} of about {total} · {} left", catalog_update::duration_text(total - done))
                .into(),
        ),
        UpdateEvent::Notice(text) => ui.set_catalog_update_status(text.into()),
        UpdateEvent::Finished(n) => {
            eprintln!("catalog update: {n} Thorlabs parts stored");
            update_ended(ui, idle_status());
            show_db(ui);
        }
        UpdateEvent::Stopped(text) => update_ended(ui, text),
    }
}

fn start_update(ui: &AppWindow) {
    // A cancelled worker notices within a quarter second; give it that before starting a new one.
    wait_until_stopped(Duration::from_secs(2));
    let generation = UPDATE_GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    let w = ui.as_weak();
    let started = catalog_update::start(move |event| {
        let _ = w.upgrade_in_event_loop(move |ui| on_update_event(&ui, generation, event));
    });
    if !started {
        return update_ended(ui, START_FAILED.into());
    }
    ui.set_catalog_updating(true);
    ui.set_catalog_empty(false);
    let w = ui.as_weak();
    let misses = Cell::new(0);
    UPDATE_POLL.with(|t| {
        t.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
            // The worker clears `running()` just before its last event, so one miss may be that event in flight.
            misses.set(if catalog_update::running() { 0 } else { misses.get() + 1 });
            if misses.get() >= 2
                && let Some(ui) = w.upgrade().filter(|_| UPDATE_GEN.with(Cell::get) == generation)
            {
                update_ended(&ui, stopped("the update ended unexpectedly"));
            }
        })
    });
}

fn cancel_update(ui: &AppWindow) {
    catalog_update::cancel();
    UPDATE_GEN.with(|g| g.set(g.get() + 1));
    update_ended(ui, stopped("cancelled"));
}

fn wait_until_stopped(limit: Duration) {
    let end = Instant::now() + limit;
    while catalog_update::running() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// At quit: cancels a running update and waits up to 2 s, so its lock does not block the next launch.
pub fn stop_update() {
    if catalog_update::running() {
        catalog_update::cancel();
        wait_until_stopped(Duration::from_secs(2));
    }
}

/// After a book batch: parts now in the library leave the list; failed ones stay.
pub fn after_import(ui: &AppWindow, app: &AppState) {
    let library = in_library(app);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.list.retain(|p| !library.contains(p));
        save_list(&s.list);
    });
    if ui.get_catalog_open() {
        refresh(ui, app);
    }
}

pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    let (w, a) = (ui.as_weak(), app.clone());
    ui.on_catalog_cmd(move |verb, arg| {
        let Some(ui) = w.upgrade() else { return };
        let arg = arg.to_string();
        let changed_list = STATE.with(|s| {
            let mut s = s.borrow_mut();
            match verb.as_str() {
                "search" => s.query = arg.clone(),
                "category" => s.category = arg.parse().unwrap_or(0),
                "select" => s.selected = Some(arg.clone()),
                "add" => {
                    let part = s.selected.clone().filter(|p| find(p).is_some_and(|i| i.step.is_some()));
                    if let Some(part) = part.filter(|p| !s.list.contains(p)) {
                        s.list.push(part);
                        return true;
                    }
                }
                "remove" => {
                    s.list.retain(|p| *p != arg);
                    return true;
                }
                "clear" => {
                    s.list.clear();
                    return true;
                }
                _ => {}
            }
            false
        });
        match verb.as_str() {
            "link" => return open_url(&arg),
            "folder" => return open_catalogs_folder(),
            "update" => return start_update(&ui),
            "cancel-update" => return cancel_update(&ui),
            "close" => {
                ui.set_catalog_open(false);
                drop_thumbs();
                // Closed: drop the rows so nothing is kept or laid out.
                ui.set_catalog_rows(ModelRc::default());
                ui.set_catalog_list(ModelRc::default());
                return;
            }
            "select" => return select(&ui, &arg),
            "search" => {
                let (w, a) = (w.clone(), a.clone());
                SEARCH_TIMER.with(|t| {
                    t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(150), move || {
                        if let Some(ui) = w.upgrade().filter(|ui| ui.get_catalog_open()) {
                            refresh(&ui, &a.borrow());
                        }
                    })
                });
                return;
            }
            "import" => {
                if let Err(message) = start_import(&ui, &a) {
                    ui.set_catalog_update_status(message.into());
                }
                return;
            }
            _ => {}
        }
        if changed_list {
            STATE.with(|s| save_list(&s.borrow().list));
        }
        refresh(&ui, &a.borrow());
    });
}

// ── Live control (spec 2026-11-22-live-catalog) ───────────────────────────────────────────────

/// Adds (or removes) `parts` on `list`, all or nothing. `has_step` is `None` for a part the
/// catalog doesn't know.
pub fn edit_list(
    list: &mut Vec<String>,
    add: bool,
    parts: &[String],
    has_step: impl Fn(&str) -> Option<bool>,
) -> Result<(), (ErrorCode, String)> {
    if !add {
        list.retain(|p| !parts.contains(p));
        return Ok(());
    }
    for p in parts {
        match has_step(p) {
            None => return Err((ErrorCode::NotFound, format!("no part '{p}' in the catalog"))),
            Some(false) => return Err((ErrorCode::Refused, format!("'{p}' has no STEP file to download"))),
            Some(true) => {}
        }
    }
    for p in parts {
        if !list.contains(p) {
            list.push(p.clone());
        }
    }
    Ok(())
}

/// The list as saved: the window's copy while it is open, else `catalog-list.json`.
fn sync_list(ui: &AppWindow) {
    if !ui.get_catalog_open() {
        STATE.with(|s| s.borrow_mut().list = load_list());
    }
}

pub fn list(ui: &AppWindow) -> Vec<String> {
    sync_list(ui);
    STATE.with(|s| s.borrow().list.clone())
}

/// Adds or removes `parts` on the download list and saves it; returns the new list.
pub fn add_parts(ui: &AppWindow, app: &AppState, parts: &[String], add: bool) -> Result<Vec<String>, (ErrorCode, String)> {
    sync_list(ui);
    let list = STATE.with(|s| {
        let mut s = s.borrow_mut();
        edit_list(&mut s.list, add, parts, |p| find(p).map(|i| i.step.is_some()))?;
        save_list(&s.list);
        Ok(s.list.clone())
    })?;
    if ui.get_catalog_open() {
        refresh(ui, app);
    }
    Ok(list)
}

/// Downloadable-catalog rows for `query`.
pub fn search(ui: &AppWindow, app: &AppState, query: &str, limit: usize) -> Vec<serde_json::Value> {
    let library = in_library(app);
    let listed = list(ui);
    with_db(|db| db.search(query, None, limit).0)
        .iter()
        .map(|i| {
            serde_json::json!({
                "vendor": i.vendor, "part": i.part, "name": i.name, "has_step": i.step.is_some(),
                "in_library": library.contains(&i.part), "listed": listed.contains(&i.part),
            })
        })
        .collect()
}

/// Starts Download & import for the list, like the window's button; the number of parts sent.
/// No borrow of `app` is held while the batch starts: it can end at once, and `end_batch`
/// borrows the app mutably.
pub fn start_import(ui: &AppWindow, app: &Rc<RefCell<AppState>>) -> Result<usize, String> {
    // Its Thorlabs requests would break the updater's one-request-per-30-s gap.
    if catalog_update::running() {
        return Err("Download & import is paused while the catalog updates.".into());
    }
    sync_list(ui);
    let library = in_library(&app.borrow());
    let items: Vec<BookItem> =
        STATE.with(|s| s.borrow().list.iter().filter(|p| !library.contains(*p)).filter_map(|p| find(p)).collect());
    if items.is_empty() {
        // Everything is in the library already: the list is done.
        after_import(ui, &app.borrow());
        return Ok(0);
    }
    let n = items.len();
    crate::import::start_book_batch(ui, items);
    Ok(n)
}

/// Imports changed catalog JSON files now (normally done at startup); the files skipped.
pub fn resync(ui: &AppWindow) -> Vec<(String, String)> {
    let skipped = DB.with(|d| {
        let mut d = d.borrow_mut();
        let (Some(db), Some(dir)) = (d.as_mut(), lab_catalog::catalogs_dir()) else { return Vec::new() };
        db.sync_json_dir(&dir).skipped
    });
    show_db(ui);
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_step(p: &str) -> Option<bool> {
        match p {
            "A" | "B" => Some(true),
            "C" => Some(false),
            _ => None,
        }
    }

    #[test]
    fn thumbnail_names_are_safe_file_names() {
        let item = |vendor: &str, part: &str, image: &str| BookItem {
            vendor: vendor.into(),
            part: part.into(),
            name: String::new(),
            description: String::new(),
            category: Vec::new(),
            url: String::new(),
            cad_pdf: None,
            step: None,
            image: Some(image.into()),
        };
        let name = thumb_name(&item("v\"x", r"a*b?c:d/..\e", "https://h/p.png?x=1")).unwrap();
        assert!(!name.contains(['"', '*', '?', ':', '/', '\\']) && !name.contains(".."), "{name}");
        assert!(name.ends_with(".png"));
        assert_eq!(thumb_name(&item("thorlabs", "KM100/M", "https://h/p.JPG")).unwrap(), "thorlabs_KM100_M.jpg");
        assert!(thumb_name(&item("v", "p", "https://h/p.exe")).is_none());
    }

    #[test]
    fn small_thumbnail_is_made_once_and_kept_next_to_the_original() {
        let dir = std::env::temp_dir().join(format!("labsetup-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("Thorlabs_X.png");
        image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 20, 30, 255])).save(&original).unwrap();
        let px = small_pixels(&original).unwrap();
        assert_eq!((px.width(), px.height()), (128, 64));
        let small = dir.join("Thorlabs_X.128.png");
        assert!(small.is_file() && original.is_file());
        std::fs::remove_file(&original).unwrap(); // the second call reads only the small copy
        let px = small_pixels(&original).unwrap();
        assert_eq!((px.width(), px.height(), px.as_slice()[0].r), (128, 64, 10));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn edit_list_rules() {
        let mut list = s(&["A"]);
        edit_list(&mut list, true, &s(&["B"]), has_step).unwrap();
        assert_eq!(list, s(&["A", "B"]));
        let e = edit_list(&mut list, true, &s(&["B", "Z"]), has_step).unwrap_err();
        assert_eq!(e.0, ErrorCode::NotFound);
        assert!(e.1.contains('Z'), "{}", e.1);
        assert_eq!(list, s(&["A", "B"]), "all or nothing");
        assert_eq!(edit_list(&mut list, true, &s(&["C"]), has_step).unwrap_err().0, ErrorCode::Refused);
        edit_list(&mut list, true, &s(&["A"]), has_step).unwrap();
        assert_eq!(list, s(&["A", "B"]));
        edit_list(&mut list, false, &s(&["A", "Q"]), has_step).unwrap();
        assert_eq!(list, s(&["B"]));
    }
}
