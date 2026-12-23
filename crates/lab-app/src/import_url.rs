//! "Import from URL…" (POLA-170): a Thorlabs item page or a direct .step link → a local
//! STEP file. The network is reached only through Windows' own `curl.exe`, so no network
//! crate is linked into the app (DESIGN.md: offline).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

const CURL: &str = r"C:\Windows\System32\curl.exe";
/// Never set: for downloads nobody can cancel ("Import from URL…").
static NO_CANCEL: AtomicBool = AtomicBool::new(false);
const NOT_SUPPORTED: &str = "Paste a Thorlabs item page (thorlabs.com/item/…) or a direct link to a .step file.";

#[derive(Debug, PartialEq)]
pub enum UrlSource {
    Thorlabs { part: String },
    Direct(String),
}

pub fn classify(url: &str) -> Result<UrlSource, String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    let bare = rest.unwrap_or(&lower);
    let bare = bare.strip_prefix("www.").unwrap_or(bare);
    if let Some(tail) = bare.strip_prefix("thorlabs.com/item/") {
        // Take the part from the original (case kept), at the same offset from the end.
        let tail = &url[url.len() - tail.len()..];
        let part = tail.split(['?', '#', '/']).next().unwrap_or("");
        let part = percent_decode(part);
        if !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || "-_/.+".contains(c)) {
            return Ok(UrlSource::Thorlabs { part });
        }
        return Err(NOT_SUPPORTED.into());
    }
    if rest.is_some() {
        let path = lower.split(['?', '#']).next().unwrap_or("");
        if path.ends_with(".step") || path.ends_with(".stp") {
            return Ok(UrlSource::Direct(url.to_string()));
        }
    }
    Err(NOT_SUPPORTED.into())
}

/// Downloads only over `https://`.
pub(crate) fn require_https(url: &str) -> Result<(), String> {
    if url.trim().get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
        Ok(())
    } else {
        Err(format!("Only https:// links can be downloaded, not {url}"))
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = std::str::from_utf8(&b[i + 1..i + 3]).map_err(|_| ()).and_then(|h| u8::from_str_radix(h, 16).map_err(|_| ())) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The STEP asset URL of `part` in a Thorlabs GraphQL `products` response.
pub fn step_url_from_graphql(json: &str, part: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Thorlabs answered with something unexpected ({e})."))?;
    let items = v["data"]["products"]["items"].as_array().cloned().unwrap_or_default();
    let item = items
        .iter()
        .find(|i| i["code"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(part)))
        .ok_or_else(|| format!("Thorlabs has no item {part}."))?;
    let assets = item["assets"].as_array().cloned().unwrap_or_default();
    let is_step_name = |a: &serde_json::Value| {
        a["name"].as_str().is_some_and(|n| {
            let n = n.to_ascii_lowercase();
            n.ends_with(".step") || n.ends_with(".stp")
        })
    };
    assets
        .iter()
        .find(|a| a["group"].as_str() == Some("Step"))
        .or_else(|| assets.iter().find(|a| is_step_name(a)))
        .and_then(|a| a["url"].as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("Thorlabs has no STEP file for {part}."))
}

/// No limit on the total time, so a slow connection can finish; a request that gets no data at all
/// for a minute ends.
fn curl_command() -> Command {
    let mut cmd = Command::new(CURL);
    cmd.args(["-sSfL", "--connect-timeout", "30", "--speed-limit", "1", "--speed-time", "60", "-A", concat!("LabSetup/", env!("CARGO_PKG_VERSION"))]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

pub(crate) fn curl(args: &[&str], stdin: Option<&str>) -> Result<Vec<u8>, String> {
    curl_or_cancel(args, stdin, &NO_CANCEL)
}

/// [`curl`] that kills curl and returns "Cancelled." once `cancel` is set.
pub(crate) fn curl_or_cancel(args: &[&str], stdin: Option<&str>, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    curl_into(Vec::new(), args, stdin, cancel, &mut || {})
}

/// [`curl_or_cancel`] that writes the answer to `out`, also what arrives before a failure, and
/// calls `tick` about every 100 ms. The data passes through LabSetup, so curl ends with it.
pub(crate) fn curl_into<W: Write + Send + 'static>(
    mut out: W,
    args: &[&str],
    stdin: Option<&str>,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(),
) -> Result<W, String> {
    let mut cmd = curl_command();
    cmd.args(args);
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start {CURL}: {e}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let _ = pipe.write_all(text.as_bytes());
    }
    // Read on threads, so a full pipe never blocks curl while we poll for Cancel.
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let out = std::thread::spawn(move || stdout.map_or(Ok(0), |mut p| std::io::copy(&mut p, &mut out)).map(|_| out));
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.map(|mut p| p.read_to_end(&mut bytes));
        bytes
    });
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out.join(); // so `out` is closed when we return
            return Err("Cancelled.".into());
        }
        tick();
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let (out, err) = (out.join(), err.join().unwrap_or_default());
    let out = out.map_err(|_| "Download failed.")?.map_err(|e| format!("Could not save the download: {e}"))?;
    if !status.success() {
        return Err(format!("Download failed: {}", String::from_utf8_lossy(&err).trim()));
    }
    Ok(out)
}

/// Downloads `url` to `target`; kills curl and returns "Cancelled." once `cancel` is set.
fn curl_to_file(url: &str, target: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let mut cmd = curl_command();
    cmd.arg("-o").arg(target).args(["--", url]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start {CURL}: {e}"))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.success() {
                return Ok(());
            }
            let mut error = String::new();
            child.stderr.take().map(|mut e| e.read_to_string(&mut error));
            return Err(format!("Download failed: {}", error.trim()));
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Resolves `url` to a STEP file and downloads it into `%LOCALAPPDATA%\LabSetup\downloads`.
pub fn download(url: &str) -> Result<PathBuf, String> {
    let (step_url, file_name): (String, String) = match classify(url)? {
        UrlSource::Thorlabs { part } => {
            let query = format!(
                r#"{{"query":"{{ products(storeId:\"Thorlabs-Website\", cultureName:\"en-US\", query:\"{part}\", first:5){{ items {{ code assets {{ name url group }} }} }} }}"}}"#
            );
            let json = curl(
                &["-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", "https://www.thorlabs.com/graphql"],
                Some(&query),
            )?;
            let step = step_url_from_graphql(&String::from_utf8_lossy(&json), &part)?;
            (step, format!("{}.step", lab_import::sanitize_file_name(&part)))
        }
        UrlSource::Direct(u) => {
            let path = u.split(['?', '#']).next().unwrap_or("");
            let name = percent_decode(path.rsplit('/').next().unwrap_or("download.step"));
            let name = lab_import::sanitize_file_name(&name);
            (u, name)
        }
    };
    save_step(&file_name, &step_url, &NO_CANCEL)
}

/// Downloads catalog part `part`'s STEP file to `%LOCALAPPDATA%\LabSetup\downloads\<part>.step`
/// (unsafe file-name characters written as '_'); stops when `cancel` is set.
pub fn download_step(part: &str, step_url: &str, cancel: &AtomicBool) -> Result<PathBuf, String> {
    save_step(&format!("{}.step", lab_import::sanitize_file_name(part)), step_url, cancel)
}

/// Downloads `step_url` into the downloads folder as `file_name` and checks it is a STEP file.
/// curl writes `<file_name>.part`, renamed only when complete. A file already downloaded from the
/// same URL (Thorlabs URLs carry a version, `?v=`) is reused; `<file_name>.url` remembers the URL.
fn save_step(file_name: &str, step_url: &str, cancel: &AtomicBool) -> Result<PathBuf, String> {
    require_https(step_url)?;
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("LabSetup").join("downloads"))
        .ok_or("%LOCALAPPDATA% is not set.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let path = dir.join(file_name);
    let source = dir.join(format!("{file_name}.url"));
    if std::fs::read_to_string(&source).is_ok_and(|u| u == step_url) && is_step(&path) {
        return Ok(path);
    }
    let partial = dir.join(format!("{file_name}.part"));
    let saved = curl_to_file(step_url, &partial, cancel)
        .and_then(|_| if is_step(&partial) { Ok(()) } else { Err(format!("{step_url} did not return a STEP file.")) })
        .and_then(|_| std::fs::rename(&partial, &path).map_err(|e| format!("Could not save {}: {e}", path.display())));
    if let Err(error) = saved {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    let _ = std::fs::write(&source, step_url); // only a cache hint: without it the next import downloads again
    Ok(path)
}

/// At least 1 KB and starting with the STEP header; reads only the first kilobyte.
fn is_step(path: &Path) -> bool {
    let mut head = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(1024).read_to_end(&mut head)).is_ok()
        && head.len() == 1024
        && head.starts_with(b"ISO-10303-21")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_need_https() {
        assert!(require_https("https://media.thorlabs.com/x.step").is_ok());
        assert!(require_https("HTTPS://x/y.step").is_ok());
        for bad in ["http://x/y.step", "ftp://x/y.step", "-o evil", "file:///c:/x", "", "https:/x"] {
            assert!(require_https(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn step_check_reads_the_header() {
        let dir = std::env::temp_dir().join(format!("labsetup-step-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let mut step = b"ISO-10303-21;\n".to_vec();
        step.resize(5000, b' ');
        assert!(is_step(&file("ok.step", &step)));
        assert!(!is_step(&file("short.step", b"ISO-10303-21;")));
        assert!(!is_step(&file("html.step", &[b'<'; 5000])));
        assert!(!is_step(&dir.join("missing.step")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancelled_download_stops_and_leaves_no_file() {
        let cancel = AtomicBool::new(true);
        let target = std::env::temp_dir().join(format!("labsetup-cancel-{}.part", std::process::id()));
        // 10.255.255.1 never answers, so only the cancel can end this quickly.
        let started = std::time::Instant::now();
        assert_eq!(curl_to_file("https://10.255.255.1/x.step", &target, &cancel), Err("Cancelled.".into()));
        assert!(started.elapsed().as_secs() < 5 && !target.exists());
    }

    #[test]
    fn cancelled_request_kills_curl() {
        let cancel = AtomicBool::new(true);
        let started = std::time::Instant::now();
        let args = ["-X", "POST", "--data-binary", "@-", "https://10.255.255.1/graphql"];
        assert_eq!(curl_or_cancel(&args, Some("{}"), &cancel), Err("Cancelled.".into()));
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn import_url_classify() {
        let t = |p: &str| Ok(UrlSource::Thorlabs { part: p.into() });
        assert_eq!(classify("https://www.thorlabs.com/item/PBS122"), t("PBS122"));
        assert_eq!(classify("thorlabs.com/item/KM100/?tab=x"), t("KM100"));
        assert_eq!(classify("http://www.thorlabs.com/item/SM1L%2F05"), t("SM1L/05"));
        let direct = "https://media.thorlabs.com/globalassets/items/p/pb/pbs/pbs122/24812-e0w.step?v=0116015956";
        assert_eq!(classify(direct), Ok(UrlSource::Direct(direct.into())));
        assert!(classify("https://example.com/page").is_err());
        assert!(classify("ftp://x/y.step").is_err());
    }

    #[test]
    fn import_url_step_url_from_graphql() {
        let json = r#"{"data":{"products":{"items":[{"code":"PBS122","assets":[
            {"name":"PBS122.pdf","url":"https://x/a.pdf","group":"Drawing"},
            {"name":"24812-E0W.step","url":"https://thin01mstroc282prod.dxcloud.episerver.net/globalassets/items/p/pb/pbs/pbs122/24812-e0w.step?v=0116015956","group":"Step"}]}]}}}"#;
        assert!(step_url_from_graphql(json, "pbs122").unwrap().ends_with("24812-e0w.step?v=0116015956"));
        assert!(step_url_from_graphql(json, "KM100").unwrap_err().contains("KM100"));
    }

    #[test]
    #[ignore = "needs the network; run by hand"]
    fn import_url_download_pbs122() {
        let path = download("https://www.thorlabs.com/item/PBS122").unwrap();
        assert!(path.ends_with("PBS122.step"));
        let direct = "https://media.thorlabs.com/globalassets/items/p/pb/pbs/pbs122/24812-e0w.step?v=0116015956";
        assert!(download(direct).unwrap().ends_with("24812-e0w.step"));
    }
}
