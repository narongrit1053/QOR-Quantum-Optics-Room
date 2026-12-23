//! In-app updates and What's new. A daily (or manual) check asks GitHub for the newest release
//! that ships an `.msi`; installing downloads it and runs it, and the installer's MajorUpgrade
//! replaces this version. All network access goes through `curl.exe` (`import_url`).

use std::cell::RefCell;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lab_ui::{AppWindow, ChangelogLine};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app_state::AppState;
use crate::import_url::curl_into;

const RELEASES: &str = "https://api.github.com/repos/narongrit1053/QOR-Quantum-Optics-Room/releases?per_page=20";
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAY_S: i64 = 86_400;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub msi_url: String,
    pub msi_size: u64,
    /// SHA-256 in hex, when GitHub gives one.
    pub msi_sha256: Option<String>,
}

/// Where the update stands; the toolbar button's label follows it.
#[derive(Clone, Default)]
enum Stage {
    #[default]
    Offered,
    Downloading,
    /// Downloaded while the sheet was hidden: installing waits for the user.
    Ready,
    Failed(String),
}

/// Set by "Cancel download".
static CANCEL: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The newer release found by the last check.
    static PENDING: RefCell<Option<Release>> = const { RefCell::new(None) };
    static STAGE: RefCell<Stage> = const { RefCell::new(Stage::Offered) };
}

/// "v1.2.3" or "1.2.3" → (1, 2, 3); anything else (pre-release suffixes included) → None.
fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// The newest non-draft release in a GitHub `/releases` response that is newer than `current`
/// and has an `.msi` asset.
fn newest_release(json: &str, current: &str) -> Option<Release> {
    let current = parse_version(current)?;
    let releases: serde_json::Value = serde_json::from_str(json).ok()?;
    releases
        .as_array()?
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let version = parse_version(tag).filter(|v| *v > current)?;
            let msi = r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(".msi")))?;
            let release = Release {
                version: tag.trim_start_matches('v').to_string(),
                notes: r["body"].as_str().unwrap_or("").to_string(),
                msi_url: msi["browser_download_url"].as_str()?.to_string(),
                msi_size: msi["size"].as_u64()?,
                msi_sha256: msi["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
            };
            Some((version, release))
        })
        .max_by_key(|(v, _)| *v)
        .map(|(_, r)| r)
}

/// Markdown to sheet lines: `## x` is a heading, `- x` a bullet; emphasis and code marks dropped.
fn lines(markdown: &str) -> Vec<ChangelogLine> {
    markdown
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("# "))
        .map(|l| {
            let (text, heading) = match l.strip_prefix("## ") {
                Some(h) => (h.to_string(), true),
                None => (l.strip_prefix("- ").map_or_else(|| l.to_string(), |b| format!("• {b}")), false),
            };
            ChangelogLine { text: text.replace("**", "").replace(['*', '`'], "").into(), heading }
        })
        .collect()
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn save(app: &AppState) {
    if let Err(error) = lab_file::save_settings(&app.settings) {
        eprintln!("settings not saved: {error}");
    }
}

fn show_sheet(ui: &AppWindow, title: &str, lines: Vec<ChangelogLine>, button: &str) {
    ui.set_changelog_title(title.into());
    ui.set_changelog_lines(ModelRc::new(VecModel::from(lines)));
    ui.set_changelog_button(button.into());
    ui.set_changelog_busy(false);
    ui.set_changelog_about(false);
    ui.set_changelog_open(true);
}

fn text(s: &str) -> Vec<ChangelogLine> {
    vec![ChangelogLine { text: s.into(), heading: false }]
}

pub fn show_whats_new(ui: &AppWindow) {
    show_sheet(ui, &format!("What's new in LabSetup {CURRENT}"), lines(CHANGELOG), "");
}

/// Help > About & Licenses: version, the Slint credit (drawn by the sheet), third-party notices.
pub fn show_about(ui: &AppWindow) {
    let rows = std::iter::once(ChangelogLine { text: format!("Version {CURRENT}. MIT licensed.").into(), heading: false })
        .chain(NOTICES.iter().flat_map(|(head, body)| {
            [ChangelogLine { text: (*head).into(), heading: true }, ChangelogLine { text: (*body).into(), heading: false }]
        }))
        .collect();
    show_sheet(ui, "About LabSetup", rows, "");
    ui.set_changelog_about(true);
}

/// Third-party notices; the full licence texts are in the `licenses` folder of the install.
const NOTICES: &[(&str, &str)] = &[
    ("Slint", "User interface, used under the Slint Royalty-free Desktop, Mobile, and Web Applications License. slint.dev"),
    ("Skia", "2D rendering, BSD-3-Clause. skia.org"),
    ("DirectX Shader Compiler", "3D rendering (dxcompiler.dll), LLVM Release License (University of Illinois/NCSA). dxc-LICENSE.txt"),
    ("Inter font", "SIL Open Font License 1.1."),
    ("step2glb and Open CASCADE", "STEP import helper. Open CASCADE Technology is LGPL-2.1 with the OCCT exception and is loaded as DLLs you can replace. Helper libraries: FreeType (FreeType License), FreeImage (FreeImage Public Licence 1.0), FFmpeg (LGPL-2.1), oneTBB (Apache-2.0), jemalloc (BSD-2-Clause), OpenVR (BSD-3-Clause)."),
    ("Rust libraries", "Bevy, glam, serde and others, under MIT, Apache-2.0, BSD, Zlib or similar licences (see Cargo.lock)."),
    ("Licence texts", "Every licence text is in the licenses folder next to labsetup.exe, with THIRD-PARTY-NOTICES.txt."),
];

/// After the first frame: What's new once per version, then the daily update check.
pub fn startup(ui: &AppWindow, app: &Rc<RefCell<AppState>>) {
    let (first_of_version, check) = {
        let mut a = app.borrow_mut();
        let first = a.settings.last_seen_version != CURRENT;
        a.settings.last_seen_version = CURRENT.to_string();
        if first {
            save(&a);
        }
        (first && a.recovery.is_empty(), a.settings.check_updates && now() - a.settings.last_update_check >= DAY_S)
    };
    if first_of_version {
        show_whats_new(ui);
    }
    if check {
        check_now(ui, app, false);
    }
}

/// Asks GitHub in the background. `manual`: show the result (up to date, failure) in the sheet.
pub fn check_now(ui: &AppWindow, app: &Rc<RefCell<AppState>>, manual: bool) {
    {
        let mut a = app.borrow_mut();
        a.settings.last_update_check = now();
        save(&a);
    }
    if manual {
        show_sheet(ui, "Checking for updates…", Vec::new(), "");
    }
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let result = crate::import_url::curl(&["-H", "Accept: application/vnd.github+json", RELEASES], None)
            .map(|bytes| newest_release(&String::from_utf8_lossy(&bytes), CURRENT));
        let _ = w.upgrade_in_event_loop(move |ui| match result {
            Ok(Some(release)) => {
                // A running download keeps its release.
                if !downloading() && PENDING.with(|p| p.borrow().as_ref() != Some(&release)) {
                    ui.set_update_version(release.version.as_str().into());
                    PENDING.with(|p| *p.borrow_mut() = Some(release));
                    set_stage(&ui, Stage::Offered);
                }
                if manual {
                    show_update(&ui);
                }
            }
            Ok(None) if manual => show_sheet(&ui, &format!("LabSetup {CURRENT} is up to date"), Vec::new(), ""),
            Err(error) if manual => show_sheet(&ui, "Couldn't check for updates", text(&error), ""),
            Ok(None) => {}
            Err(error) => eprintln!("update check: {error}"),
        });
    });
}

pub fn show_update(ui: &AppWindow) {
    let Some(release) = PENDING.with(|p| p.borrow().clone()) else { return };
    let mut body = lines(&release.notes);
    body.insert(0, ChangelogLine { text: format!("You have {CURRENT}. Installing closes LabSetup; save your work first.").into(), heading: false });
    let (title, button) = match STAGE.with(|s| s.borrow().clone()) {
        Stage::Offered | Stage::Downloading => (format!("LabSetup {} is available", release.version), "Download and install"),
        Stage::Ready => (format!("LabSetup {} is ready to install", release.version), "Install"),
        Stage::Failed(error) => {
            body = text(&error);
            ("Couldn't download the update".to_string(), "Try again")
        }
    };
    show_sheet(ui, &title, body, button);
    ui.set_changelog_busy(downloading());
}

fn downloading() -> bool {
    STAGE.with(|s| matches!(*s.borrow(), Stage::Downloading))
}

fn set_stage(ui: &AppWindow, stage: Stage) {
    let version = ui.get_update_version();
    ui.set_update_label(match &stage {
        Stage::Offered => format!("Update to v{version}"),
        Stage::Downloading => "Downloading…".into(),
        Stage::Ready => format!("Install v{version}"),
        Stage::Failed(_) => "Update stopped".into(),
    }.into());
    STAGE.with(|s| *s.borrow_mut() = stage);
}

/// "Cancel download": what arrived stays on disk for the next try.
pub fn cancel(ui: &AppWindow) {
    CANCEL.store(true, Ordering::SeqCst);
    ui.set_changelog_open(false);
}

fn download_path(version: &str) -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("LabSetup").join("downloads").join(format!("LabSetup-{}.msi", lab_import::sanitize_file_name(version))))
}

fn sha256(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut hash = [0u8; 32];
    let len = u32::try_from(bytes.len()).ok()?;
    // SAFETY: `bytes` is readable for `len` bytes and `hash` writable for its 32; no key is given.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, bytes.as_ptr(), len, hash.as_mut_ptr(), 32) };
    (status == 0).then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// `path` is the complete installer of `release`.
fn is_complete(path: &Path, release: &Release) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == release.msi_size)
        && release.msi_sha256.as_ref().is_none_or(|want| std::fs::read(path).is_ok_and(|b| sha256(&b).as_ref() == Some(want)))
}

/// Downloads the installer to `path`, however long it takes. It grows in `<path>.part`, which
/// outlives a failure, Cancel and closing LabSetup, so the next call continues it. A connection
/// that breaks after it brought something is tried again at once. `progress` gets the bytes so far.
fn download(release: &Release, path: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    if is_complete(path, release) {
        return Ok(());
    }
    let part = path.with_extension("msi.part");
    loop {
        // Only readers may share it: a second LabSetup must not write to the same file.
        let file = std::fs::OpenOptions::new().create(true).append(true).share_mode(1).open(&part);
        let file = file.map_err(|e| format!("Could not write {}: {e}", part.display()))?;
        let size = file.try_clone().map_err(|e| e.to_string())?;
        let size = move || size.metadata().map_or(0, |m| m.len());
        let start = size();
        if start >= release.msi_size {
            break;
        }
        let from = start.to_string();
        match curl_into(file, &["-C", &from, "--", &release.msi_url], None, cancel, &mut || progress(size())) {
            Ok(_) => break,
            // The server cannot continue a file: start again.
            Err(error) if start > 0 && error.contains("(33)") => {
                drop(size);
                std::fs::remove_file(&part).map_err(|e| e.to_string())?;
            }
            Err(_) if size() > start && !cancel.load(Ordering::SeqCst) => std::thread::sleep(Duration::from_secs(1)),
            Err(error) => return Err(error),
        }
    }
    if !is_complete(&part, release) {
        let _ = std::fs::remove_file(&part);
        return Err("The downloaded installer is damaged. Try again to download it from the start.".into());
    }
    std::fs::rename(&part, path).map_err(|e| e.to_string())
}

/// "23.4 of 62.3 MB · 480 KB/s · about 2 min left"; `speed` in bytes per second.
fn progress_text(done: u64, total: u64, speed: f64) -> String {
    let mb = |b: u64| b as f64 / 1e6;
    let rest = if speed < 1000.0 {
        "waiting for the connection".to_string()
    } else {
        let rate = if speed < 1e6 { format!("{:.0} KB/s", speed / 1e3) } else { format!("{:.1} MB/s", speed / 1e6) };
        match (total.saturating_sub(done) as f64 / speed / 60.0).ceil() as u64 {
            0 | 1 => format!("{rate} · less than a minute left"),
            m @ 2..120 => format!("{rate} · about {m} min left"),
            m => format!("{rate} · about {} hours left", m.div_ceil(60)),
        }
    };
    format!("{:.1} of {:.1} MB · {rest}", mb(done), mb(total))
}

/// Downloads the pending release's MSI, starts it, and asks the window to close (which offers
/// to save unsaved changes first). With the sheet hidden meanwhile, it only offers to install.
pub fn install(ui: &AppWindow) {
    let Some(release) = PENDING.with(|p| p.borrow().clone()) else { return };
    let Some(path) = download_path(&release.version) else { return };
    if downloading() {
        return show_update(ui);
    }
    CANCEL.store(false, Ordering::SeqCst);
    set_stage(ui, Stage::Downloading);
    ui.set_changelog_progress(0.0);
    ui.set_changelog_progress_text("Connecting…".into());
    show_update(ui); // from Settings' Update button too, so the download is visible
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let bar = w.clone();
        let (mut last, mut speed) = (None::<(Instant, u64)>, None::<f64>);
        let mut progress = |done: u64| {
            let Some((at, before)) = last else {
                last = Some((Instant::now(), done));
                return;
            };
            let dt = at.elapsed().as_secs_f64();
            if dt < 1.0 {
                return;
            }
            last = Some((Instant::now(), done));
            let now = done.saturating_sub(before) as f64 / dt;
            let smooth = speed.map_or(now, |s| 0.7 * s + 0.3 * now);
            speed = Some(smooth);
            let part = done as f32 / release.msi_size.max(1) as f32;
            let line = progress_text(done, release.msi_size, smooth);
            let _ = bar.upgrade_in_event_loop(move |ui| {
                ui.set_changelog_progress(part);
                ui.set_changelog_progress_text(line.into());
                ui.set_update_label(format!("Downloading {:.0}%", (part * 100.0).floor()).into());
            });
        };
        let downloaded = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|_| crate::import_url::require_https(&release.msi_url))
            .and_then(|_| download(&release, &path, &CANCEL, &mut progress));
        let kept = std::fs::metadata(path.with_extension("msi.part")).is_ok_and(|m| m.len() > 0);
        let _ = w.upgrade_in_event_loop(move |ui| {
            let visible = ui.get_changelog_open() && ui.get_changelog_busy();
            let result = match downloaded {
                Err(_) if CANCEL.load(Ordering::SeqCst) => return set_stage(&ui, Stage::Offered),
                Ok(()) if !visible => return set_stage(&ui, Stage::Ready),
                Ok(()) => std::process::Command::new("msiexec.exe").arg("/i").arg(&path).spawn().map(drop).map_err(|e| e.to_string()),
                Err(error) if kept => Err(format!("{error}\nThe part that arrived is kept. Try again continues from there.")),
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {
                    set_stage(&ui, Stage::Ready);
                    ui.set_changelog_open(false);
                    let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::CloseRequested);
                }
                Err(error) => {
                    set_stage(&ui, Stage::Failed(error));
                    if visible {
                        show_update(&ui);
                    }
                }
            }
        });
    });
}

/// `app.auto_updates`: turns the daily check on or off.
pub fn toggle_auto(app: &Rc<RefCell<AppState>>) -> bool {
    let mut a = app.borrow_mut();
    a.settings.check_updates = !a.settings.check_updates;
    save(&a);
    a.settings.check_updates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(parse_version("v0.0.6"), Some((0, 0, 6)));
        assert_eq!(parse_version("1.10.0"), Some((1, 10, 0)));
        assert!(parse_version("v0.1.0") > parse_version("v0.0.10"));
        assert_eq!(parse_version("v0.0.7-rc1"), None);
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("pola-195"), None);
    }

    #[test]
    fn picks_newest_release_with_msi() {
        let json = r##"[
            {"tag_name":"v0.0.9","draft":true,"body":"","assets":[{"name":"LabSetup-0.0.9.msi","browser_download_url":"u9","size":7}]},
            {"tag_name":"v0.0.8","draft":false,"body":"zip only","assets":[{"name":"LabSetup-v0.0.8-windows-x64.zip","browser_download_url":"z8"}]},
            {"tag_name":"v0.0.7","draft":false,"body":"notes 7","assets":[{"name":"LabSetup-0.0.7.MSI","browser_download_url":"u7","size":7,"digest":"sha256:AB"}]},
            {"tag_name":"v0.0.5","draft":false,"body":"","assets":[{"name":"LabSetup-0.0.5.msi","browser_download_url":"u5","size":7}]}
        ]"##;
        let r = newest_release(json, "0.0.6").unwrap();
        assert_eq!((r.version.as_str(), r.msi_url.as_str()), ("0.0.7", "u7"));
        assert_eq!((r.msi_size, r.msi_sha256.as_deref()), (7, Some("ab")));
        assert_eq!(newest_release(json, "0.0.7"), None);
        assert_eq!(newest_release("{\"message\":\"rate limited\"}", "0.0.6"), None);
        assert_eq!(newest_release("not json", "0.0.6"), None);
    }

    #[test]
    fn progress_reads_well() {
        assert_eq!(progress_text(23_400_000, 62_300_000, 480_000.0), "23.4 of 62.3 MB · 480 KB/s · about 2 min left");
        assert_eq!(progress_text(60_000_000, 62_300_000, 1_200_000.0), "60.0 of 62.3 MB · 1.2 MB/s · less than a minute left");
        assert_eq!(progress_text(0, 62_300_000, 5_000.0), "0.0 of 62.3 MB · 5 KB/s · about 4 hours left");
        assert_eq!(progress_text(0, 62_300_000, 0.0), "0.0 of 62.3 MB · waiting for the connection");
    }

    /// Serves `body` on this PC, one connection per entry of `sends`: how many bytes go out before
    /// the connection breaks. Without `ranges` it answers a request to continue with the whole file.
    fn serve(body: Vec<u8>, sends: &'static [usize], ranges: bool) -> (String, std::thread::JoinHandle<Vec<usize>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.msi", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let mut starts = Vec::new();
            for &send in sends {
                let (mut stream, _) = listener.accept().unwrap();
                let request = BufReader::new(&stream).lines().map(|l| l.unwrap()).take_while(|l| !l.is_empty());
                let from = request
                    .filter_map(|l| l.to_lowercase().strip_prefix("range: bytes=").map(|r| r.trim_end_matches('-').parse().unwrap()))
                    .last()
                    .unwrap_or(0);
                starts.push(from);
                let (from, status) = if ranges && from > 0 { (from, "206 Partial Content") } else { (0, "200 OK") };
                let (rest, total) = (&body[from..], body.len());
                let range = if from > 0 { format!("Content-Range: bytes {from}-{}/{total}\r\n", total - 1) } else { String::new() };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{range}Connection: close\r\n\r\n", rest.len());
                let _ = stream.write_all(&rest[..send.min(rest.len())]);
            }
            starts
        });
        (url, served)
    }

    fn msi(name: &str) -> (PathBuf, PathBuf, Vec<u8>) {
        let dir = std::env::temp_dir().join(format!("labsetup-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.join("LabSetup-9.9.9.msi"), dir.join("LabSetup-9.9.9.msi.part"), (0..300_000u32).map(|i| (i * 7 / 5) as u8).collect())
    }

    fn release(url: String, body: &[u8]) -> Release {
        Release { version: "9.9.9".into(), notes: String::new(), msi_url: url, msi_size: body.len() as u64, msi_sha256: sha256(body) }
    }

    #[test]
    fn broken_download_continues_where_it_stopped() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let (path, part, body) = msi("resume");
        std::fs::write(&part, &body[..1000]).unwrap(); // left by an earlier run
        let (url, served) = serve(body.clone(), &[100_000, usize::MAX], true);
        let release = release(url, &body);
        let go = AtomicBool::new(false);
        download(&release, &path, &go, &mut |done| assert!(done >= 1000)).unwrap();
        assert_eq!(served.join().unwrap(), [1000, 101_000]);
        assert!(std::fs::read(&path).unwrap() == body && !part.exists());
        // The server is gone: the finished file is used again.
        download(&release, &path, &go, &mut |_| {}).unwrap();
        // With nothing arriving, the error comes back and the part stays.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&part, &body[..1000]).unwrap();
        assert!(download(&release, &path, &go, &mut |_| {}).unwrap_err().starts_with("Download failed"));
        assert_eq!(std::fs::read(&part).unwrap(), body[..1000]);
        // Cancel keeps it too.
        assert_eq!(download(&release, &path, &AtomicBool::new(true), &mut |_| {}), Err("Cancelled.".into()));
        assert!(part.exists());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn wrong_or_unresumable_part_starts_over() {
        let (path, part, body) = msi("restart");
        std::fs::write(&part, &body[..1000]).unwrap();
        let (url, served) = serve(body.clone(), &[usize::MAX, usize::MAX], false);
        download(&release(url, &body), &path, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(served.join().unwrap(), [1000, 0]);
        assert!(std::fs::read(&path).unwrap() == body);
        // A damaged part is never installed and does not stay.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&part, vec![0; body.len()]).unwrap();
        let error = download(&release("http://127.0.0.1:9/".into(), &body), &path, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(error.contains("damaged") && !part.exists() && !path.exists());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn markdown_becomes_lines() {
        let l = lines("# Changelog\n\n## v0.0.6\n\n- **Faster** `catalog`, *really*\nPlain text.\r\n");
        let got: Vec<(String, bool)> = l.iter().map(|x| (x.text.to_string(), x.heading)).collect();
        assert_eq!(got, [("v0.0.6".into(), true), ("• Faster catalog, really".into(), false), ("Plain text.".into(), false)]);
        assert!(!lines(CHANGELOG).is_empty());
    }
}
