//! Live control in the running app: pipe requests are handed to the UI thread, reads answered
//! at once, writes paced through a queue and applied like hand edits.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use lab_app::live::features::FeatureLookup;
use lab_app::live::protocol::{
    AppRequest, Envelope, ErrorCode, LiveError, ReadRequest, Request, ViewRequest, WriteRequest, err_line, ok_line, parse_line,
};
use lab_app::live::read::{StatusInfo, read};
use lab_app::live::resolve::{Ctx, quat_to_euler_deg, resolve};
use lab_core::Node;
use lab_core::part::{Feature, PartDef};
use lab_ui::AppWindow;
use lab_viewport::BeamKey;
use serde_json::{Value, json};
use slint::ComponentHandle;

use crate::app_state::AppState;
use crate::controller;
use crate::ui_models::UiModels;

/// Writes are applied no faster than one per `PACE`.
const PACE: Duration = Duration::from_millis(300);
/// The badge shows while a client was seen this recently.
const BADGE_WINDOW: Duration = Duration::from_secs(10);

/// Live control while it is switched on (`AppState::agent`).
pub struct Agent {
    #[cfg(windows)]
    server: lab_app::live::pipe::Server,
    queue: VecDeque<Queued>,
    pacer: Pacer,
    /// Single-shot: armed only while writes wait, so an idle app has no wakeups.
    timer: slint::Timer,
    /// Label of the agent's last applied write (for the badge).
    pub last_label: Option<String>,
    /// Repeating 1 s check that hides the badge; runs only while the badge is shown.
    badge_timer: slint::Timer,
    /// The user pressed Stop in the activity panel: every request is refused until Resume.
    stopped: bool,
}

impl Agent {
    fn last_seen(&self) -> Option<Instant> {
        #[cfg(windows)]
        return self.server.last_seen();
        #[cfg(not(windows))]
        None
    }
}

struct Queued {
    doc: Option<String>,
    request: WriteRequest,
    reply: Reply,
}

/// The one way a reply leaves the app; it also records the outcome in the activity panel.
struct Reply {
    tx: Sender<String>,
    entry: u64,
}

impl Reply {
    /// Logs the request line as a new entry.
    fn new(tx: Sender<String>, line: &str) -> Self {
        let v: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let tool = v["cmd"].as_str().unwrap_or("?").to_string();
        let mut args = v.get("args").map_or(String::new(), Value::to_string);
        if args.chars().count() > 80 {
            args = args.chars().take(79).collect::<String>() + "…";
        }
        let time = crate::files::clock_time(std::time::SystemTime::now());
        let entry = LOG.with(|l| {
            let mut l = l.borrow_mut();
            let id = l.back().map_or(1, |e: &LogEntry| e.id + 1);
            l.push_back(LogEntry { id, time, tool, args, result: None });
            if l.len() > MAX_LOG {
                l.pop_front();
            }
            id
        });
        show_log();
        Self { tx, entry }
    }

    fn send(&self, line: String) {
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let result = match v["ok"].as_bool() {
            Some(true) => (true, "ok".to_string()),
            _ => (false, v["error"]["code"].as_str().unwrap_or("error").to_string()),
        };
        LOG.with(|l| {
            if let Some(e) = l.borrow_mut().iter_mut().find(|e| e.id == self.entry) {
                e.result = Some(result);
            }
        });
        show_log();
        let _ = self.tx.send(line);
    }
}

/// Requests kept in the activity panel.
const MAX_LOG: usize = 200;

struct LogEntry {
    id: u64,
    time: String,
    tool: String,
    args: String,
    /// ok, and "ok" or the error code; `None` while it waits.
    result: Option<(bool, String)>,
}

/// Fills the panel on the next turn: replies are sent while `AppState` may be borrowed.
fn show_log() {
    slint::Timer::single_shot(Duration::ZERO, || {
        let Some((ui, app, _)) = context() else { return };
        let rows: Vec<lab_ui::AgentLogRow> = LOG.with(|l| {
            l.borrow()
                .iter()
                .rev()
                .map(|e| lab_ui::AgentLogRow {
                    time: e.time.as_str().into(),
                    tool: e.tool.as_str().into(),
                    args: e.args.as_str().into(),
                    ok: e.result.as_ref().is_none_or(|r| r.0),
                    result: e.result.as_ref().map_or("waiting", |r| r.1.as_str()).into(),
                })
                .collect()
        });
        ui.set_agent_log(slint::ModelRc::new(slint::VecModel::from(rows)));
        let a = app.borrow();
        ui.set_agent_enabled(a.agent.is_some());
        ui.set_agent_stopped(a.agent.as_ref().is_some_and(|g| g.stopped));
    });
}

/// The panel's Stop and Resume, and opening or closing it (the badge).
pub fn panel_action(ui: &AppWindow, app: &Rc<RefCell<AppState>>, id: &str) {
    match id {
        "agent.panel" => ui.set_agent_panel_open(!ui.get_agent_panel_open()),
        "agent.stop" => stop_requests(ui, app),
        "agent.resume" => {
            if let Some(agent) = app.borrow_mut().agent.as_mut() {
                agent.stopped = false;
            }
            refresh_badge(ui, app, false);
        }
        _ => {}
    }
    show_log();
}

fn stopped_error() -> LiveError {
    LiveError::new(ErrorCode::Refused, "stopped by user: the user pressed Stop in LabSetup's AI agent panel; ask them to press Resume")
}

/// Stop: refuses queued writes and an open file question; the Settings toggle stays on.
fn stop_requests(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let queue = {
        let mut a = app.borrow_mut();
        let Some(agent) = a.agent.as_mut() else { return };
        agent.stopped = true;
        agent.timer.stop();
        std::mem::take(&mut agent.queue)
    };
    let token = app.borrow().doc_token.to_string();
    for q in queue {
        q.reply.send(err_line(&token, &stopped_error()));
    }
    end_confirm(ui, app, "stopped");
    refresh_badge(ui, app, false);
}

type Context = (slint::Weak<AppWindow>, Rc<RefCell<AppState>>, Rc<UiModels>);

thread_local! {
    /// The UI-thread objects the pipe threads' requests are run against.
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    /// Detected features by `(part id, node params as JSON)`.
    static FEATURES: RefCell<HashMap<(String, String), Vec<Feature>>> = RefCell::new(HashMap::new());
    /// The activity panel's requests, oldest first (outside `AppState`: replies are sent while it is borrowed).
    static LOG: RefCell<VecDeque<LogEntry>> = const { RefCell::new(VecDeque::new()) };
}

fn context() -> Option<(AppWindow, Rc<RefCell<AppState>>, Rc<UiModels>)> {
    CONTEXT.with(|c| {
        let (ui, app, models) = c.borrow().clone()?;
        Some((ui.upgrade()?, app, models))
    })
}

pub fn connect(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    CONTEXT.with(|c| *c.borrow_mut() = Some((ui.as_weak(), app.clone(), models.clone())));
    ui.on_agent_badge_clicked({
        let ui = ui.as_weak();
        let app = app.clone();
        move || {
            if let Some(ui) = ui.upgrade() {
                panel_action(&ui, &app, "agent.panel");
            }
        }
    });
    if app.borrow().settings.allow_agents {
        set_enabled(ui, app, models, true);
    }
}

/// Starts or stops the pipe server (the Settings toggle).
pub fn set_enabled(ui: &AppWindow, app: &Rc<RefCell<AppState>>, _models: &Rc<UiModels>, on: bool) {
    if !on {
        stop(ui, app, disabled());
        return;
    }
    if app.borrow().agent.is_some() {
        return;
    }
    match start_server() {
        Ok(_server) => {
            app.borrow_mut().agent = Some(Agent {
                #[cfg(windows)]
                server: _server,
                queue: VecDeque::new(),
                pacer: Pacer::default(),
                timer: slint::Timer::default(),
                last_label: None,
                badge_timer: slint::Timer::default(),
                stopped: false,
            });
        }
        Err(error) => {
            eprintln!("live control: {error}");
            let text = format!("AI agent control couldn't start: {error}");
            controller::show_toast(ui, &app.borrow(), &text, false);
        }
    }
}

/// Stops the server on app exit; queued writes are told the app is closing.
pub fn shut_down(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    stop(ui, app, closing());
}

/// Stops the server, answering every queued write with `why`.
fn stop(ui: &AppWindow, app: &Rc<RefCell<AppState>>, why: LiveError) {
    let Some(agent) = app.borrow_mut().agent.take() else { return };
    let token = app.borrow().doc_token.to_string();
    for q in agent.queue {
        q.reply.send(err_line(&token, &why));
    }
    #[cfg(windows)]
    agent.server.stop();
    ui.set_agent_status("".into());
    end_confirm(ui, app, "stopped");
    show_log();
}

fn closing() -> LiveError {
    LiveError::new(ErrorCode::Disabled, "LabSetup is closing")
}

#[cfg(windows)]
fn start_server() -> std::io::Result<lab_app::live::pipe::Server> {
    use lab_app::live::pipe::{Server, pipe_name};
    Server::start(&pipe_name(std::process::id()), |line| {
        let (tx, rx): (Sender<String>, Receiver<String>) = mpsc::channel();
        let fallback = tx.clone();
        if slint::invoke_from_event_loop(move || on_line(line, tx)).is_err() {
            let _ = fallback.send(err_line("", &closing()));
        }
        rx
    })
}

#[cfg(not(windows))]
fn start_server() -> std::io::Result<()> {
    Err(std::io::Error::other("live control needs Windows"))
}

/// A write is refused while the user is in the middle of something (spec "Concurrency").
/// `ui_busy`: a Slint-side sheet or dialog is open, or the start page hides the document.
pub fn is_busy(a: &AppState, ui_busy: bool) -> bool {
    ui_busy
        || a.busy
        || a.sheet.is_some()
        || a.pending_action.is_some()
        || a.dragging
        || crate::constrain::is_open()
        || crate::wizard::is_open()
}

/// Busy for app requests (catalog, reload): they don't touch the document, so the Catalog
/// window (which shows the agent's list changes) and the start page don't block them.
fn app_busy(state_busy: bool, modal: bool, catalog_open: bool, importing: bool) -> bool {
    state_busy || importing || (modal && !catalog_open)
}

fn ui_busy(ui: &AppWindow) -> bool {
    ui.get_modal() || ui.get_start_page_visible()
}

fn disabled() -> LiveError {
    LiveError::new(ErrorCode::Disabled, "AI agent control is switched off in LabSetup's Settings")
}

fn admit(env: &Envelope, token: u64, busy: bool) -> Result<(), LiveError> {
    match &env.request {
        Request::Read(_) => return Ok(()),
        // App and view requests don't touch the document: no token check.
        Request::App(r) if !r.mutates() || !busy => return Ok(()),
        Request::View(_) if !busy => return Ok(()),
        Request::View(_) => return Err(LiveError::new(ErrorCode::Busy, "the user is in the middle of something; retry shortly")),
        _ => {}
    }
    if env.doc.as_ref().is_some_and(|d| *d != token.to_string()) {
        return Err(LiveError::new(ErrorCode::DocChanged, "another project was opened; read it again"));
    }
    if busy {
        return Err(LiveError::new(ErrorCode::Busy, "LabSetup is in the middle of an edit; retry shortly"));
    }
    Ok(())
}

#[derive(Default)]
struct Pacer {
    last: Option<Instant>,
}

impl Pacer {
    /// True (and counted as a write) when `PACE` has passed since the last one.
    fn ready(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now.duration_since(last) < PACE) {
            return false;
        }
        self.last = Some(now);
        true
    }

    fn wait(&self, now: Instant) -> Duration {
        self.last.map_or(Duration::ZERO, |last| PACE.saturating_sub(now.duration_since(last)))
    }
}

/// Runs on the UI thread for each request line; sends exactly one reply line.
fn on_line(line: String, reply: Sender<String>) {
    let reply = Reply::new(reply, &line);
    let Some((ui, app, models)) = context() else {
        reply.send(err_line("", &disabled()));
        return;
    };
    let token = app.borrow().doc_token;
    let fail = |e: LiveError| reply.send(err_line(&token.to_string(), &e));
    let stopped = match app.borrow().agent.as_ref() {
        None => return fail(disabled()), // raced a disable
        Some(agent) => agent.stopped,
    };
    if stopped {
        return fail(stopped_error());
    }
    let env = match parse_line(&line) {
        Ok(env) => env,
        Err(e) => return fail(e),
    };
    refresh_badge(&ui, &app, true);
    let busy = match &env.request {
        Request::App(_) => {
            app_busy(is_busy(&app.borrow(), false), ui.get_modal(), ui.get_catalog_open(), crate::import::progress().is_some())
        }
        _ => is_busy(&app.borrow(), ui_busy(&ui)),
    };
    if let Err(e) = admit(&env, token, busy) {
        return fail(e);
    }
    match env.request {
        Request::Read(ReadRequest::Snapshot { path, width, height }) => snapshot(&app, path, width, height, reply),
        Request::Read(ReadRequest::Problems { kind, node }) => {
            let a = app.borrow();
            reply.send(answer(&a, problem_rows(&a, kind.as_deref(), node)));
        }
        Request::Read(r) => {
            let a = app.borrow();
            let status = StatusInfo {
                version: env!("CARGO_PKG_VERSION").into(),
                title: a.session.title(),
                path: a.session.location.as_ref().map(|l| l.path.clone()),
                dirty: a.session.is_dirty(),
                undo_label: a.session.history.undo_label().map(str::to_owned),
                view: view_name(&ui).into(),
                selection: selection_json(&a),
            };
            reply.send(answer(&a, with_ctx(&a, |ctx| read(&r, ctx, &status))));
        }
        Request::App(r) => {
            let line = app_request(&ui, &app, &models, r);
            reply.send(line);
        }
        Request::View(ViewRequest::RecalculateBeams { laser, node }) => recalculate_beams(&app, laser, node, reply),
        Request::View(r) => {
            let result = view_request(&ui, &app, &models, r);
            reply.send(answer(&app.borrow(), result));
        }
        Request::Write(request) => {
            if let Some(agent) = app.borrow_mut().agent.as_mut() {
                agent.queue.push_back(Queued { doc: env.doc, request, reply });
            }
            drain(&ui, &app, &models);
        }
    }
}

/// The downloadable catalog and reloading (spec 2026-11-22-live-catalog): answered at once, no undo.
fn app_request(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, r: AppRequest) -> String {
    let busy = |why: &str| answer(&app.borrow(), Err(LiveError::new(ErrorCode::Busy, why)));
    if r.mutates() && crate::catalog_update::running() {
        return busy("the catalog is updating; retry when it is done");
    }
    let result = match r {
        AppRequest::Book { search, limit } => {
            Ok(json!(crate::catalog_book::search(ui, &app.borrow(), &search, limit.unwrap_or(50))))
        }
        AppRequest::BookList => {
            let progress = crate::import::progress();
            Ok(json!({
                "list": crate::catalog_book::list(ui),
                "running": progress.is_some(),
                "done": progress.map_or(0, |p| p.0),
                "total": progress.map_or(0, |p| p.1),
                "failed": progress.map_or(0, |p| p.2),
                "last_summary": crate::import::last_summary(),
            }))
        }
        AppRequest::BookAdd { parts } | AppRequest::BookRemove { parts } if parts.is_empty() => {
            Err(LiveError::new(ErrorCode::BadRequest, "'parts' needs at least one part number"))
        }
        AppRequest::BookAdd { parts } => add(ui, app, &parts, true),
        AppRequest::BookRemove { parts } => add(ui, app, &parts, false),
        AppRequest::BookImport | AppRequest::Reload if crate::import::progress().is_some() => {
            return busy("a Download & import is running; retry when it is done");
        }
        AppRequest::BookImport => match crate::catalog_book::start_import(ui, app) {
            Ok(count) => Ok(json!({"started": count > 0, "count": count})),
            Err(message) => Err(LiveError::new(ErrorCode::Busy, message)),
        },
        AppRequest::File { action } => file_request(ui, app, &action),
        AppRequest::FileStatus => file_status(&app.borrow()),
        AppRequest::Check { kind, node } => {
            crate::preflight_panel::open(ui, app);
            problem_rows(&app.borrow(), kind.as_deref(), node)
        }
        AppRequest::Reload => {
            let skipped = crate::catalog_book::resync(ui);
            let warnings = crate::library::reload_catalog(&mut app.borrow_mut(), models);
            crate::library::sync_ui(ui, &app.borrow());
            controller::refresh(ui, app, models);
            Ok(json!({
                "skipped": skipped.iter().map(|(file, error)| json!({"file": file, "error": error})).collect::<Vec<_>>(),
                "warnings": warnings,
                "parts": app.borrow().catalog.all().len(),
            }))
        }
    };
    answer(&app.borrow(), result)
}

/// A file action the agent asked for: `state` is asking, running, done, failed, denied,
/// timed_out, stopped or cancelled.
#[derive(Clone, Debug, PartialEq)]
struct FileJob {
    id: u32,
    action: String,
    state: &'static str,
    /// The doc token when the user allowed it (new and open are done when it changes).
    token: u64,
}

thread_local! {
    static FILE_JOB: RefCell<Option<FileJob>> = const { RefCell::new(None) };
    /// Closes an unanswered confirm.
    static CONFIRM_TIMER: slint::Timer = slint::Timer::default();
}

/// How long the user has to answer the confirm.
const CONFIRM_WAIT: Duration = Duration::from_secs(120);

/// Agent action, File menu action, what the confirm says it wants to do.
const FILE_ACTIONS: &[(&str, &str, &str)] = &[
    ("new", "file.new", "start a new project"),
    ("open", "file.open", "open another project"),
    ("save", "file.save", "save"),
    ("save_as", "file.save_as", "save a copy of"),
    ("export_svg", "file.export_svg", "export the top view as SVG of"),
];

fn set_job(f: impl FnOnce(&mut Option<FileJob>)) {
    FILE_JOB.with(|j| f(&mut j.borrow_mut()));
}

/// Asks the user in the app; the File menu's own action runs only on Allow. Answers at once.
fn file_request(ui: &AppWindow, app: &Rc<RefCell<AppState>>, action: &str) -> Result<Value, LiveError> {
    if action == "export_pdf" {
        return Err(LiveError::new(ErrorCode::Refused, "LabSetup has no PDF export; use export_svg"));
    }
    let Some(&(_, _, verb)) = FILE_ACTIONS.iter().find(|a| a.0 == action) else {
        return Err(LiveError::new(ErrorCode::BadRequest, "action must be new, open, save, save_as or export_svg"));
    };
    if FILE_JOB.with(|j| j.borrow().as_ref().is_some_and(|j| j.state == "asking")) || is_busy(&app.borrow(), ui_busy(ui)) {
        return Err(LiveError::new(ErrorCode::Busy, "the user is busy or still answering a request; retry shortly"));
    }
    let id = FILE_JOB.with(|j| j.borrow().as_ref().map_or(1, |j| j.id + 1));
    let what = match action {
        "new" | "open" => verb.to_string(),
        _ => format!("{verb} “{}”", app.borrow().session.title()),
    };
    controller::show_sheet(
        ui,
        &mut app.borrow_mut(),
        crate::app_state::SheetKind::AgentConfirm,
        &format!("An AI agent wants to {what}"),
        "Nothing happens unless you allow it. You still choose the file in the next window.",
        &["Allow", "Deny"],
        1,
        -1,
    );
    set_job(|j| *j = Some(FileJob { id, action: action.into(), state: "asking", token: 0 }));
    CONFIRM_TIMER.with(|t| {
        t.start(slint::TimerMode::SingleShot, CONFIRM_WAIT, move || {
            let Some((ui, app, _)) = context() else { return };
            end_confirm(&ui, &app, "timed_out");
        })
    });
    Ok(json!({"id": id, "state": "asking"}))
}

/// Closes an open confirm with `state` (no answer: timed_out; Stop: stopped).
fn end_confirm(ui: &AppWindow, app: &Rc<RefCell<AppState>>, state: &'static str) {
    let asking = FILE_JOB.with(|j| j.borrow().as_ref().is_some_and(|j| j.state == "asking"));
    if !asking {
        return;
    }
    CONFIRM_TIMER.with(|t| t.stop());
    set_job(|j| j.as_mut().unwrap().state = state);
    let mut a = app.borrow_mut();
    if a.sheet == Some(crate::app_state::SheetKind::AgentConfirm) {
        controller::close_sheet(ui, &mut a);
    }
}

/// The confirm's Allow (true) or Deny.
pub fn on_confirm(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, allow: bool) {
    controller::close_sheet(ui, &mut app.borrow_mut());
    CONFIRM_TIMER.with(|t| t.stop());
    let Some(job) = FILE_JOB.with(|j| j.borrow().clone()).filter(|j| j.state == "asking") else { return };
    if !allow {
        return set_job(|j| j.as_mut().unwrap().state = "denied");
    }
    // The export panel opens and the user finishes there; the rest end in a save or a load.
    let state = if job.action == "export_svg" { "done" } else { "running" };
    let token = app.borrow().doc_token;
    set_job(|j| *j = Some(FileJob { state, token, ..job.clone() }));
    let id = FILE_ACTIONS.iter().find(|a| a.0 == job.action).map_or("", |a| a.1);
    crate::files::handle_file_action(ui, app, models, id);
}

/// A save or load ended (`files::handle_io_result`).
pub fn file_io_done(ok: bool) {
    end_running(if ok { "done" } else { "failed" });
}

/// The user cancelled the Open or Save window, or the "Save changes?" question.
pub fn file_cancelled() {
    end_running("cancelled");
}

fn end_running(state: &'static str) {
    set_job(|j| {
        if let Some(j) = j.as_mut().filter(|j| j.state == "running") {
            j.state = state;
        }
    });
}

fn file_status(a: &AppState) -> Result<Value, LiveError> {
    let mut job = FILE_JOB.with(|j| j.borrow().clone()).ok_or_else(|| LiveError::new(ErrorCode::NotFound, "no file request yet"))?;
    if job.state == "running" && matches!(job.action.as_str(), "new" | "open") && a.doc_token != job.token {
        job.state = "done";
        set_job(|j| *j = Some(job.clone()));
    }
    let refused = |m: &str| Err(LiveError::new(ErrorCode::Refused, format!("file request {}: {m}", job.id)));
    match job.state {
        "denied" => refused("the user denied it"),
        "timed_out" => refused("the user did not answer in 2 minutes"),
        "stopped" => refused("the user stopped AI control"),
        "cancelled" => refused("the user cancelled it"),
        state => {
            let note = match (state, job.action.as_str()) {
                ("running", _) => "waiting for the user in the file window",
                ("done", "export_svg") => "the SVG export panel is open; the user picks where to save",
                ("done", "new" | "open") => "another project is open: read status again for its doc token",
                _ => "",
            };
            Ok(json!({"id": job.id, "action": job.action, "state": state, "note": note, "title": a.session.title(), "dirty": a.session.is_dirty()}))
        }
    }
}

fn view_name(ui: &AppWindow) -> &'static str {
    match (ui.get_workspace(), ui.get_view_mode()) {
        (1, _) => "2d",
        (_, 1) => "top",
        (_, 2) => "split",
        _ => "3d",
    }
}

fn selection_json(a: &AppState) -> Value {
    use lab_core::SelectionTarget;
    let primary = match a.session.selection {
        Some(SelectionTarget::Node(id)) => json!({"node": id.0}),
        Some(SelectionTarget::Platform(id)) => json!({"platform": id.0}),
        Some(SelectionTarget::Room) => json!("room"),
        None => Value::Null,
    };
    json!({"primary": primary, "extra": a.session.extra.iter().map(|n| n.0).collect::<Vec<_>>()})
}

/// What the user sees, through the same actions as the ribbon, the scene list and the path menu.
fn view_request(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>, r: ViewRequest) -> Result<Value, LiveError> {
    let bad = |m: &str| Err(LiveError::new(ErrorCode::BadRequest, m));
    let missing = |m: String| LiveError::new(ErrorCode::NotFound, m);
    match r {
        ViewRequest::SetView { mode } => {
            let ids: &[&str] = match mode.as_str() {
                "3d" => &["workspace.layout", "view.3d"],
                "top" => &["workspace.layout", "view.top"],
                "split" => &["workspace.layout", "view.split"],
                "2d" => &["workspace.diagram"],
                _ => return bad("mode must be 3d, top, split or 2d"),
            };
            for id in ids {
                controller::run_action(ui, app, models, id);
            }
            Ok(json!({"view": view_name(ui)}))
        }
        ViewRequest::Frame { node, platform, all } => {
            let a = app.borrow();
            let target = match (node, platform, all.unwrap_or(false)) {
                (Some(n), None, false) => {
                    a.session.doc.node(lab_core::NodeId(n)).ok_or_else(|| missing(format!("no node {n}")))?;
                    lab_viewport::FrameTarget::Node(lab_core::NodeId(n))
                }
                (None, Some(p), false) => {
                    a.session.doc.platform(lab_core::PlatformId(p)).ok_or_else(|| missing(format!("no platform {p}")))?;
                    lab_viewport::FrameTarget::Platform(lab_core::PlatformId(p))
                }
                (None, None, true) => lab_viewport::FrameTarget::All,
                _ => return bad("frame needs one of node, platform or all: true"),
            };
            if ui.get_workspace() == 1 {
                return Err(LiveError::new(ErrorCode::Refused, "frame works in the 3D layout; set_view 3d or top first"));
            }
            a.send(lab_viewport::ViewportRequest::Frame(target));
            Ok(json!({"view": view_name(ui)}))
        }
        ViewRequest::Select { nodes, platform, stack, clear } => {
            let sel = {
                let a = app.borrow();
                let doc = &a.session.doc;
                match (nodes.unwrap_or_default().as_slice(), platform, clear.unwrap_or(false)) {
                    ([], None, true) => lab_app::multi_select::Sel::default(),
                    ([], Some(p), false) => {
                        doc.platform(lab_core::PlatformId(p)).ok_or_else(|| missing(format!("no platform {p}")))?;
                        lab_app::multi_select::Sel { primary: Some(lab_core::SelectionTarget::Platform(lab_core::PlatformId(p))), extra: Vec::new() }
                    }
                    (ids, None, false) if !ids.is_empty() => {
                        let ids: Vec<lab_core::NodeId> = ids.iter().map(|&n| lab_core::NodeId(n)).collect();
                        if let Some(n) = ids.iter().find(|&&n| doc.node(n).is_none()) {
                            return Err(missing(format!("no node {}", n.0)));
                        }
                        match (stack.unwrap_or(false), ids.as_slice()) {
                            (false, _) => lab_app::multi_select::Sel::from_nodes(&ids),
                            (true, [one]) => lab_app::multi_select::stack(doc, *one),
                            (true, _) => return bad("stack selects the stack of one node"),
                        }
                    }
                    _ => return bad("select needs nodes, platform, or clear: true"),
                }
            };
            controller::select_sel(ui, app, models, sel);
            Ok(json!({"selection": selection_json(&app.borrow())}))
        }
        ViewRequest::ShowPath { path, overlay } => {
            let title = {
                let a = app.borrow();
                with_ctx(&a, |ctx| {
                    let segs = lab_app::live::read::path_segs(ctx, Some(&path), None)?;
                    lab_app::live::read::view(ctx, &segs).map(|v| v.title)
                })?
            };
            crate::profile_panel::open(ui, app);
            let a = app.borrow();
            crate::profile_panel::action(ui, &a, &format!("profile.pick.{path}"));
            if overlay.is_some_and(|o| o != crate::profile_panel::overlay()) {
                crate::profile_panel::action(ui, &a, "profile.overlay");
            }
            crate::profile_panel::action(ui, &a, "profile.sync");
            Ok(json!({"path": path, "title": title, "overlay": crate::profile_panel::overlay()}))
        }
        ViewRequest::RecalculateBeams { .. } => bad("recalculate_beams is answered when the result is in"),
    }
}

thread_local! {
    /// Agents waiting for a beam calculation.
    static BEAM_REPLIES: RefCell<Vec<BeamReply>> = const { RefCell::new(Vec::new()) };
}

/// An agent waiting for the calculation of `lasers` (`None`: all) of the scene `key`.
struct BeamReply {
    key: BeamKey,
    lasers: Option<Vec<lab_core::NodeId>>,
    reply: Reply,
}

impl BeamReply {
    /// Whether the result of request `asked`, made for `key`, answers this one: the same project, not
    /// older, and every laser asked for. The 3D view answers each request, alone or joined with
    /// later ones, so one that does always comes.
    fn answered_by(&self, key: BeamKey, asked: Option<&[lab_core::NodeId]>) -> bool {
        key.0 == self.key.0
            && key.1 >= self.key.1
            && match (asked, &self.lasers) {
                (None, _) => true,
                (Some(asked), Some(mine)) => mine.iter().all(|l| asked.contains(l)),
                (Some(_), None) => false,
            }
    }
}

/// Takes out the waiting agents that `pick` picks.
fn take_beam_replies(pick: impl Fn(&BeamReply) -> bool) -> Vec<BeamReply> {
    BEAM_REPLIES.with(|r| {
        let mut r = r.borrow_mut();
        let (taken, kept) = std::mem::take(&mut *r).into_iter().partition(pick);
        *r = kept;
        taken
    })
}

/// Asks for a beam calculation; [`beams_calculated`] answers.
fn recalculate_beams(app: &Rc<RefCell<AppState>>, laser: Option<u64>, node: Option<u64>, reply: Reply) {
    if context().is_some_and(|(ui, ..)| ui.get_viewport_failed()) {
        return reply.send(answer(&app.borrow(), Err(no_beams())));
    }
    let lasers = beam_lasers(&app.borrow(), laser, node);
    match lasers {
        Ok(lasers) => {
            let key = crate::beams::recalculate(&mut app.borrow_mut(), lasers.clone());
            BEAM_REPLIES.with(|r| r.borrow_mut().push(BeamReply { key, lasers, reply }));
        }
        Err(e) => reply.send(answer(&app.borrow(), Err(e))),
    }
}

/// The lasers to calculate (`None`: all).
fn beam_lasers(a: &AppState, laser: Option<u64>, node: Option<u64>) -> Result<Option<Vec<lab_core::NodeId>>, LiveError> {
    let refused = |m: String| Err(LiveError::new(ErrorCode::Refused, m));
    let id = match (laser, node) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => return Err(LiveError::new(ErrorCode::BadRequest, "give laser or node, not both")),
        (Some(id), None) | (None, Some(id)) => lab_core::NodeId(id),
    };
    if a.session.doc.node(id).is_none() {
        return Err(LiveError::new(ErrorCode::NotFound, format!("no node {}", id.0)));
    }
    if laser.is_none() {
        let through = crate::beams::lasers_through_stack(a, id);
        return if through.is_empty() { refused(format!("no beam reaches node {}; give the laser", id.0)) } else { Ok(Some(through)) };
    }
    if !crate::beams::is_laser(a, id) {
        return refused(format!("node {} is not a laser", id.0));
    }
    if !crate::beams::is_on(a, id) {
        return refused(format!("laser {} is switched off", id.0));
    }
    Ok(Some(vec![id]))
}

/// A calculation came in: tells the agents it answers.
pub fn beams_calculated(a: &AppState, key: BeamKey, asked: Option<&[lab_core::NodeId]>, lasers: &[lab_core::NodeId]) {
    let ids = |v: &[lab_core::NodeId]| v.iter().map(|n| n.0).collect::<Vec<_>>();
    for waiting in take_beam_replies(|w| w.answered_by(key, asked)) {
        waiting.reply.send(answer(a, Ok(json!({"recalculated": ids(lasers), "out_of_date": ids(&a.beams_stale)}))));
    }
}

/// Another project was opened: agents that wait for beams of the old one get an error.
pub fn beams_project_closed(a: &AppState) {
    for waiting in take_beam_replies(|w| w.key.0 != a.doc_token) {
        waiting.reply.send(answer(a, Err(LiveError::new(ErrorCode::DocChanged, "another project was opened before the beams were calculated"))));
    }
}

fn no_beams() -> LiveError {
    LiveError::new(ErrorCode::Refused, "the 3D view stopped, so beams cannot be calculated; restart LabSetup")
}

/// The 3D view stopped: no result will come.
pub fn beams_impossible(a: &AppState) {
    for waiting in take_beam_replies(|_| true) {
        waiting.reply.send(answer(a, Err(no_beams())));
    }
}

/// The Problems panel rows, with the viewport's mesh collisions and mesh-blocked beams.
fn problem_rows(a: &AppState, kind: Option<&str>, node: Option<u64>) -> Result<Value, LiveError> {
    lab_app::live::read::problems(&a.session.doc, &crate::preflight_panel::issues(a), crate::preflight_panel::note(a), kind, node)
}

fn add(ui: &AppWindow, app: &Rc<RefCell<AppState>>, parts: &[String], add: bool) -> Result<Value, LiveError> {
    crate::catalog_book::add_parts(ui, &app.borrow(), parts, add)
        .map(|list| json!({"list": list}))
        .map_err(|(code, message)| LiveError::new(code, message))
}

fn answer(a: &AppState, result: Result<Value, LiveError>) -> String {
    let token = a.doc_token.to_string();
    match result {
        Ok(v) => ok_line(&token, v),
        Err(e) => err_line(&token, &e),
    }
}

struct Features;

impl FeatureLookup for Features {
    fn detected(&self, node: &Node, def: &PartDef) -> Vec<Feature> {
        if !def.features.is_empty() {
            return def.features.clone();
        }
        let key = (def.id.clone(), serde_json::to_string(&node.params).unwrap_or_default());
        if let Some(found) = FEATURES.with(|f| f.borrow().get(&key).cloned()) {
            return found;
        }
        let found = crate::constrain::part_mesh(def, node).map(|m| lab_import::features::detect(&m)).unwrap_or_default();
        FEATURES.with(|f| f.borrow_mut().insert(key, found.clone()));
        found
    }
}

/// The beams as shown, which may be out of date.
fn with_ctx<R>(a: &AppState, f: impl FnOnce(&Ctx) -> R) -> R {
    ctx_on(a, &a.beams, &a.beams_stale, f)
}

/// For writes: a position worked out from a beam (a pin at a distance along a path) must not come
/// from an out-of-date one, so it uses a trace of its own; the shown beams stay.
fn with_fresh_ctx<R>(a: &AppState, f: impl FnOnce(&Ctx) -> R) -> R {
    if a.beams_stale.is_empty() {
        return with_ctx(a, f);
    }
    let fresh = lab_optics::trace_document(&a.session.doc, &|p| a.catalog.get(p).cloned());
    ctx_on(a, &fresh, &[], f)
}

fn ctx_on<R>(a: &AppState, trace: &lab_optics::Trace, stale: &[lab_core::NodeId], f: impl FnOnce(&Ctx) -> R) -> R {
    let holes = |id| a.session.doc.platform(id).map(|p| a.holes_for(p));
    f(&Ctx { doc: &a.session.doc, catalog: &a.catalog, holes: &holes, features: &Features, trace, stale, bundles: &a.settings.bundles })
}

fn snapshot(app: &Rc<RefCell<AppState>>, path: Option<PathBuf>, width: Option<u32>, height: Option<u32>, reply: Reply) {
    let path = path.unwrap_or_else(|| {
        let mut a = app.borrow_mut();
        a.agent_snapshots += 1;
        std::env::temp_dir().join(format!("labsetup-agent-{}-{}.png", std::process::id(), a.agent_snapshots))
    });
    let weak = Rc::downgrade(app);
    let shown = path.clone();
    let done = move |ok: bool| {
        let Some(app) = weak.upgrade() else { return };
        let result = if ok {
            Ok(json!({ "path": shown }))
        } else {
            Err(LiveError::new(ErrorCode::Refused, "the view could not be rendered"))
        };
        reply.send(answer(&app.borrow(), result));
    };
    crate::export_png::render_to(app, path, width.unwrap_or(1280), height.unwrap_or(800), Box::new(done));
}

/// "Agent connected" until a write, then "Agent: <step>" (labels already carry the prefix).
fn badge_text(label: Option<&str>) -> String {
    match label {
        Some(l) => format!("Agent: {}", l.strip_prefix("Agent: ").unwrap_or(l)),
        None => "Agent connected".into(),
    }
}

fn badge_visible(last_seen: Option<Instant>, now: Instant) -> bool {
    last_seen.is_some_and(|t| now.saturating_duration_since(t) < BADGE_WINDOW)
}

/// Shows or hides the badge. `seen` marks a request just arrived. The 1 s timer runs only
/// while the badge is up, so an idle app has no wakeups.
fn refresh_badge(ui: &AppWindow, app: &Rc<RefCell<AppState>>, seen: bool) {
    let mut a = app.borrow_mut();
    let Some(agent) = a.agent.as_mut() else { return };
    if agent.stopped {
        // Stays up, so the user can find Resume.
        ui.set_agent_status("Agent stopped".into());
        agent.badge_timer.stop();
    } else if seen || badge_visible(agent.last_seen(), Instant::now()) {
        ui.set_agent_status(badge_text(agent.last_label.as_deref()).into());
        if !agent.badge_timer.running() {
            agent.badge_timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
                if let Some((ui, app, _)) = context() {
                    refresh_badge(&ui, &app, false);
                }
            });
        }
    } else {
        ui.set_agent_status("".into());
        agent.badge_timer.stop();
    }
}

/// Applies the next queued write if the pacer allows, then arms the timer for the rest.
fn drain(ui: &AppWindow, app: &Rc<RefCell<AppState>>, models: &Rc<UiModels>) {
    let job = {
        let mut a = app.borrow_mut();
        let Some(agent) = a.agent.as_mut() else { return };
        if !agent.queue.is_empty() && agent.pacer.ready(Instant::now()) { agent.queue.pop_front() } else { None }
    };
    if let Some(job) = job {
        let line = apply(ui, app, models, job.doc, job.request);
        job.reply.send(line);
    }
    let mut a = app.borrow_mut();
    let Some(agent) = a.agent.as_mut() else { return };
    if agent.queue.is_empty() {
        agent.timer.stop();
    } else if !agent.timer.running() {
        agent.timer.start(slint::TimerMode::SingleShot, agent.pacer.wait(Instant::now()), || {
            if let Some((ui, app, models)) = context() {
                drain(&ui, &app, &models);
            }
        });
    }
}

/// Applies one write through the history, exactly like a hand edit; returns the reply line.
fn apply(
    ui: &AppWindow,
    app: &Rc<RefCell<AppState>>,
    models: &Rc<UiModels>,
    doc: Option<String>,
    request: WriteRequest,
) -> String {
    // Checked again: the project or the user's state may have changed while it waited.
    let admitted = {
        let a = app.borrow();
        // Any write stands in for this one: admit only looks at its kind.
        let env = Envelope { v: 1, doc, request: Request::Write(WriteRequest::Undo) };
        admit(&env, a.doc_token, is_busy(&a, ui_busy(ui)))
    };
    if let Err(e) = admitted {
        return answer(&app.borrow(), Err(e));
    }
    let before = app.borrow().session.doc.clone();
    let label = match request {
        WriteRequest::Undo | WriteRequest::Redo => {
            let redo = matches!(request, WriteRequest::Redo);
            let has = {
                let history = &app.borrow().session.history;
                if redo { history.can_redo() } else { history.can_undo() }
            };
            if !has {
                let what = if redo { "nothing to redo" } else { "nothing to undo" };
                return answer(&app.borrow(), Err(LiveError::new(ErrorCode::Refused, what)));
            }
            controller::undo_redo(ui, app, models, redo);
            if redo { "Agent: redo" } else { "Agent: undo" }.to_string()
        }
        request => {
            let resolved = {
                let a = app.borrow();
                with_fresh_ctx(&a, |ctx| resolve(&request, ctx))
            };
            let resolved = match resolved {
                Ok(r) => r,
                Err(e) => return answer(&app.borrow(), Err(e)),
            };
            let label = resolved.label.clone();
            if !controller::execute(ui, app, models, "live", resolved.command, label.clone(), resolved.select, vec![]) {
                let shown = ui.get_inspector_error().to_string();
                let message = if shown.is_empty() { "LabSetup could not apply this change".into() } else { shown };
                return answer(&app.borrow(), Err(LiveError::new(ErrorCode::Refused, message)));
            }
            label
        }
    };
    if let Some(agent) = app.borrow_mut().agent.as_mut() {
        agent.last_label = Some(label);
    }
    refresh_badge(ui, app, true);
    let a = app.borrow();
    let doc = &a.session.doc;
    let changed: Vec<&Node> = doc.nodes.iter().filter(|n| before.node(n.id) != Some(*n)).collect();
    let mut result = json!({
        "changed": changed.iter().map(|n| n.id.0).collect::<Vec<_>>(),
        "poses": changed.iter().map(|n| json!({
            "id": n.id.0,
            "position": [n.position.x, n.position.y, n.position.z],
            "rotation": quat_to_euler_deg(n.rotation),
        })).collect::<Vec<_>>(),
        "undo": a.session.history.undo_label(),
    });
    // Writes that are not about parts say what else they changed.
    let platforms: Vec<u64> = doc.platforms.iter().filter(|p| !before.platforms.contains(p)).map(|p| p.id.0).collect();
    if !platforms.is_empty() {
        result["platforms"] = json!(platforms);
    }
    if doc.room != before.room {
        result["room"] = json!(true);
    }
    if doc.beam_pins != before.beam_pins {
        result["pins"] = json!(doc.beam_pins.iter().enumerate().map(|(i, p)| json!({"pin": i + 1, "name": p.name, "at": [p.at.x, p.at.y, p.at.z]})).collect::<Vec<_>>());
    }
    answer(&a, Ok(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_app::live::protocol::{parse_line, ErrorCode};

    fn env(line: &str) -> Envelope {
        parse_line(line).unwrap()
    }

    /// A write that works a position out from a beam does not use an out-of-date one.
    #[test]
    fn writes_trace_afresh_while_the_shown_beams_are_out_of_date() {
        let (_ui, app, _models) = crate::controller::tests::demo_app();
        let mut a = app.borrow_mut();
        let laser = crate::beams::lasers_on(&a)[0];
        assert!(with_fresh_ctx(&a, |c| std::ptr::eq(c.trace, &a.beams)), "up to date: the shown beams");
        a.session.doc.nodes.iter_mut().find(|n| n.id == laser).unwrap().position.x += 5.0;
        crate::beams::mark_out_of_date(&mut a);
        let now = lab_optics::trace_document(&a.session.doc, &|p| a.catalog.get(p).cloned());
        assert_eq!(with_fresh_ctx(&a, |c| c.trace.clone()), now);
        assert_ne!(a.beams, now);
        assert_eq!(with_ctx(&a, |c| c.stale.to_vec()), [laser]);
        // What an agent may ask to calculate.
        assert_eq!(beam_lasers(&a, None, None), Ok(None));
        assert_eq!(beam_lasers(&a, Some(laser.0), None), Ok(Some(vec![laser])));
        let hit = a.beams.segments[0].hit.as_ref().unwrap().0;
        assert_eq!(beam_lasers(&a, None, Some(hit.0)), Ok(Some(vec![laser])));
        assert_eq!(beam_lasers(&a, Some(hit.0), None).unwrap_err().code, ErrorCode::Refused);
        assert_eq!(beam_lasers(&a, Some(9999), None).unwrap_err().code, ErrorCode::NotFound);
    }

    /// Each waiting agent gets the result it asked for, or an error, and none waits forever.
    #[test]
    fn waiting_agents_get_their_own_calculation() {
        let (_ui, app, _models) = crate::controller::tests::demo_app();
        let a = app.borrow();
        let doc = a.doc_token;
        let (one, two) = (lab_core::NodeId(1), lab_core::NodeId(2));
        let wait = |scene: u64, lasers: Option<Vec<lab_core::NodeId>>| {
            let (tx, rx) = std::sync::mpsc::channel();
            let reply = Reply { tx, entry: 0 };
            BEAM_REPLIES.with(|r| r.borrow_mut().push(BeamReply { key: (doc, scene), lasers, reply }));
            move || rx.try_recv().ok().map(|l| serde_json::from_str::<Value>(&l).unwrap())
        };
        let (all, first, second) = (wait(5, None), wait(5, Some(vec![one])), wait(6, Some(vec![two])));
        beams_calculated(&a, (doc.wrapping_sub(1), 9), None, &[one, two]);
        beams_calculated(&a, (doc, 4), None, &[one, two]);
        assert!(all().is_none() && first().is_none() && second().is_none(), "another project or an older scene");
        // Laser 1 was switched off meanwhile: still the answer to the request for it.
        beams_calculated(&a, (doc, 5), Some(&[one]), &[]);
        assert_eq!(first().unwrap()["result"]["recalculated"], json!([]));
        assert!(all().is_none() && second().is_none());
        // Two requests joined into one with the newest key.
        beams_calculated(&a, (doc, 6), None, &[one, two]);
        assert_eq!(all().unwrap()["result"]["recalculated"], json!([1, 2]));
        assert_eq!(second().unwrap()["ok"], true);
        // Another project; then the 3D view stops.
        let late = wait(7, None);
        beams_project_closed(&a);
        assert!(late().is_none(), "its project is still open");
        BEAM_REPLIES.with(|r| r.borrow_mut()[0].key.0 = doc.wrapping_sub(1));
        beams_project_closed(&a);
        assert_eq!(late().unwrap()["error"]["code"], "doc_changed");
        let last = wait(8, None);
        beams_impossible(&a);
        assert_eq!(last().unwrap()["error"]["code"], "refused");
    }

    #[test]
    fn view_requests_ignore_the_token_but_not_busy() {
        let e = env(r#"{"v":1,"cmd":"frame","args":{"all":true},"doc":"old"}"#);
        assert!(admit(&e, 1, false).is_ok());
        assert_eq!(admit(&e, 1, true).unwrap_err().code, ErrorCode::Busy);
    }

    /// The view tools run the ribbon's view actions, the scene list's selection and the path menu's pick.
    #[test]
    fn view_tools_drive_the_window() {
        let (ui, app, models) = crate::controller::tests::demo_app();
        let run = |r: ViewRequest| view_request(&ui, &app, &models, r);
        let mode = |m: &str| ViewRequest::SetView { mode: m.into() };
        assert_eq!(run(mode("top")).unwrap()["view"], "top");
        assert_eq!((ui.get_view_mode(), ui.get_workspace()), (1, 0));
        assert_eq!(run(mode("2d")).unwrap()["view"], "2d");
        assert_eq!(run(ViewRequest::Frame { node: None, platform: None, all: Some(true) }).unwrap_err().code, ErrorCode::Refused);
        assert_eq!(run(mode("3d")).unwrap()["view"], "3d");
        assert_eq!(ui.get_workspace(), 0);
        assert_eq!(run(mode("side")).unwrap_err().code, ErrorCode::BadRequest);

        let m1 = app.borrow().session.doc.nodes.iter().find(|n| n.name == "M1").unwrap().id.0;
        assert!(run(ViewRequest::Frame { node: Some(m1), platform: None, all: None }).is_ok());
        assert_eq!(run(ViewRequest::Frame { node: Some(9999), platform: None, all: None }).unwrap_err().code, ErrorCode::NotFound);

        let sel = run(ViewRequest::Select { nodes: Some(vec![m1]), platform: None, stack: None, clear: None }).unwrap();
        assert_eq!(sel["selection"]["primary"], json!({"node": m1}));
        // A part stacked on M1.
        let (root, under) = {
            let mut a = app.borrow_mut();
            let doc = &mut a.session.doc;
            let mut n = doc.node(lab_core::NodeId(m1)).unwrap().clone();
            n.id = lab_core::NodeId(doc.next_free_id());
            (n.parent, n.attach) = (lab_core::Parent::Node(lab_core::NodeId(m1)), lab_core::Attach::Free);
            let id = n.id;
            lab_core::Command::AddNode { node: n, index: None }.apply(doc).unwrap();
            (doc.chain_root(id).0, id.0)
        };
        assert_ne!(root, under);
        let stack = run(ViewRequest::Select { nodes: Some(vec![under]), platform: None, stack: Some(true), clear: None }).unwrap();
        assert_eq!(stack["selection"]["primary"], json!({"node": root}), "{stack}");
        assert_eq!(run(ViewRequest::Select { nodes: None, platform: None, stack: None, clear: Some(true) }).unwrap()["selection"]["primary"], Value::Null);
        assert_eq!(run(ViewRequest::Select { nodes: Some(vec![9999]), platform: None, stack: None, clear: None }).unwrap_err().code, ErrorCode::NotFound);

        let key = {
            let a = app.borrow();
            lab_app::beam_paths::key(&a.beams, &lab_app::beam_paths::paths(&a.beams)[1])
        };
        let shown = run(ViewRequest::ShowPath { path: key.clone(), overlay: None }).unwrap();
        assert!(shown["title"].as_str().unwrap().ends_with(" mm"));
        assert!(ui.get_bottom_open() && ui.get_bottom_tab() == crate::bottom_dock::PROFILE);
        assert_eq!(run(ViewRequest::ShowPath { path: "9:x".into(), overlay: None }).unwrap_err().code, ErrorCode::NotFound);
    }

    /// A file action asks first: the confirm sheet opens and nothing runs; Deny or no answer
    /// refuses it, Allow runs the File menu's action. Never silent, one question at a time.
    #[test]
    fn file_actions_ask_the_user_first() {
        let (ui, app, models) = crate::controller::tests::demo_app();
        let asked = file_request(&ui, &app, "save").unwrap();
        assert_eq!(asked["state"], "asking");
        assert!(ui.get_sheet_open() && ui.get_sheet_title().starts_with("An AI agent wants to save"), "{}", ui.get_sheet_title());
        assert_eq!(app.borrow().sheet, Some(crate::app_state::SheetKind::AgentConfirm));
        assert_eq!(file_status(&app.borrow()).unwrap()["state"], "asking");
        assert_eq!(file_request(&ui, &app, "save").unwrap_err().code, ErrorCode::Busy, "one question at a time");

        on_confirm(&ui, &app, &models, false);
        assert!(!ui.get_sheet_open());
        let denied = file_status(&app.borrow()).unwrap_err();
        assert!(denied.code == ErrorCode::Refused && denied.message.contains("denied"), "{denied:?}");

        file_request(&ui, &app, "save_as").unwrap();
        end_confirm(&ui, &app, "timed_out");
        assert!(!ui.get_sheet_open());
        assert!(file_status(&app.borrow()).unwrap_err().message.contains("did not answer"));

        let n = file_request(&ui, &app, "export_svg").unwrap()["id"].clone();
        on_confirm(&ui, &app, &models, true);
        let done = file_status(&app.borrow()).unwrap();
        assert_eq!((done["id"].clone(), done["state"].as_str()), (n, Some("done")));

        file_request(&ui, &app, "save").unwrap();
        on_confirm(&ui, &app, &models, true);
        assert_eq!(file_status(&app.borrow()).unwrap()["state"], "running");
        file_io_done(true);
        assert_eq!(file_status(&app.borrow()).unwrap()["state"], "done");
        file_cancelled();
        assert_eq!(file_status(&app.borrow()).unwrap()["state"], "done", "only a running job is cancelled");

        file_request(&ui, &app, "open").unwrap();
        on_confirm(&ui, &app, &models, true);
        file_cancelled();
        let cancelled = file_status(&app.borrow()).unwrap_err();
        assert!(cancelled.code == ErrorCode::Refused && cancelled.message.contains("cancelled"), "{cancelled:?}");

        assert_eq!(file_request(&ui, &app, "export_pdf").unwrap_err().code, ErrorCode::Refused);
        assert_eq!(file_request(&ui, &app, "delete").unwrap_err().code, ErrorCode::BadRequest);
    }

    /// Stop refuses every request with "stopped by user" (not "disabled") and closes an open
    /// file question; Resume lets them through again. Each request is logged with its outcome.
    #[cfg(windows)]
    #[test]
    fn stop_and_resume_and_the_log() {
        let (ui, app, models) = crate::controller::tests::demo_app();
        connect(&ui, &app, &models);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let server = lab_app::live::pipe::Server::start(&format!(r"\\.\pipe\labsetup-agent-test-{nanos}"), |_| mpsc::channel().1).unwrap();
        app.borrow_mut().agent = Some(Agent {
            server,
            queue: VecDeque::new(),
            pacer: Pacer::default(),
            timer: slint::Timer::default(),
            last_label: None,
            badge_timer: slint::Timer::default(),
            stopped: false,
        });
        let ask = |line: &str| {
            let (tx, rx) = mpsc::channel();
            on_line(line.into(), tx);
            serde_json::from_str::<Value>(&rx.recv().unwrap()).unwrap()
        };
        let status = r#"{"v":1,"cmd":"status"}"#;
        assert_eq!(ask(status)["ok"], true);
        file_request(&ui, &app, "save").unwrap();

        panel_action(&ui, &app, "agent.stop");
        let r = ask(status);
        assert_eq!(r["error"]["code"], "refused");
        assert!(r["error"]["message"].as_str().unwrap().starts_with("stopped by user"));
        assert!(!ui.get_sheet_open(), "Stop closes the file question");
        assert!(file_status(&app.borrow()).unwrap_err().message.contains("stopped"));
        assert_eq!(ui.get_agent_status(), "Agent stopped");
        assert!(app.borrow().settings.allow_agents == lab_file::Settings::default().allow_agents, "the Settings toggle is untouched");

        panel_action(&ui, &app, "agent.resume");
        assert_eq!(ask(status)["ok"], true);
        let log: Vec<(String, Option<(bool, String)>)> = LOG.with(|l| l.borrow().iter().map(|e| (e.tool.clone(), e.result.clone())).collect());
        let tail = &log[log.len() - 3..];
        assert_eq!(tail[0], ("status".into(), Some((true, "ok".into()))));
        assert_eq!(tail[1], ("status".into(), Some((false, "refused".into()))));
        assert_eq!(tail[2], ("status".into(), Some((true, "ok".into()))));
        panel_action(&ui, &app, "agent.panel");
        assert!(ui.get_agent_panel_open());
        shut_down(&ui, &app);
    }

    #[test]
    fn write_with_old_token_is_doc_changed() {
        let e = env(r#"{"v":1,"cmd":"rename","args":{"node":1,"name":"M1"},"doc":"1"}"#);
        assert_eq!(admit(&e, 2, false).unwrap_err().code, ErrorCode::DocChanged);
        assert!(admit(&e, 1, false).is_ok());
    }

    #[test]
    fn write_while_busy_is_busy() {
        let e = env(r#"{"v":1,"cmd":"undo"}"#);
        assert_eq!(admit(&e, 1, true).unwrap_err().code, ErrorCode::Busy);
    }

    #[test]
    fn catalog_window_alone_does_not_block_app_requests() {
        assert!(!app_busy(false, true, true, false));
        assert!(app_busy(false, true, false, false), "another sheet is open");
        assert!(app_busy(false, true, true, true), "an import is running");
        assert!(app_busy(true, false, false, false), "the user is editing");
    }

    #[test]
    fn app_read_ignores_busy() {
        let e = env(r#"{"v":1,"cmd":"book_list","doc":"old"}"#);
        assert!(admit(&e, 1, true).is_ok());
    }

    #[test]
    fn app_write_while_busy_is_busy() {
        let e = env(r#"{"v":1,"cmd":"book_add","args":{"parts":["PBS122"]}}"#);
        assert_eq!(admit(&e, 1, true).unwrap_err().code, ErrorCode::Busy);
    }

    #[test]
    fn app_write_ignores_doc_token() {
        let e = env(r#"{"v":1,"cmd":"reload","doc":"old"}"#);
        assert!(admit(&e, 1, false).is_ok());
    }

    #[test]
    fn ui_side_sheet_makes_busy() {
        let a = AppState::new(
            lab_app::Session::new_clean(lab_core::presets::default_document(), None),
            lab_file::Settings::default(),
        );
        assert!(!is_busy(&a, false));
        assert!(is_busy(&a, true));
    }

    #[test]
    fn read_ignores_busy() {
        let e = env(r#"{"v":1,"cmd":"status","doc":"1"}"#);
        assert!(admit(&e, 1, true).is_ok());
    }

    #[test]
    fn write_without_token_is_admitted() {
        let e = env(r#"{"v":1,"cmd":"rename","args":{"node":1,"name":"M1"}}"#);
        assert!(admit(&e, 7, false).is_ok());
    }

    #[test]
    fn badge_text_strips_prefix() {
        assert_eq!(badge_text(None), "Agent connected");
        assert_eq!(badge_text(Some("Agent: place KM100")), "Agent: place KM100");
        assert_eq!(badge_text(Some("place KM100")), "Agent: place KM100");
    }

    #[test]
    fn badge_hides_after_ten_seconds() {
        let t = Instant::now();
        assert!(badge_visible(Some(t), t + Duration::from_secs(9)));
        assert!(!badge_visible(Some(t), t + Duration::from_secs(10)));
        assert!(!badge_visible(None, t));
    }

    #[test]
    fn pacer_spaces_writes_300ms() {
        let mut p = Pacer::default();
        let t = Instant::now();
        assert!(p.ready(t));
        assert!(!p.ready(t + Duration::from_millis(299)));
        assert!(p.ready(t + PACE));
        assert!(!p.ready(t + PACE + Duration::from_millis(100)));
        assert!(p.ready(t + PACE * 2));
        assert_eq!(p.wait(t + PACE * 2 + Duration::from_millis(100)), Duration::from_millis(200));
    }
}
