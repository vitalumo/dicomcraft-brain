//! Checking GitHub for a newer release and, on the user's click, downloading and running the new
//! installer ("업데이트" button / the update window).
//!
//! - The latest release is read from the GitHub API; its version (tag) is compared with this
//!   build's. A newer one shows a notice and the [지금 업데이트] button.
//! - Clicking downloads the installer asset, checks its SHA-256 against the published value, then
//!   launches it (Windows asks for admin via the installer's own manifest) and closes the app so
//!   the files can be replaced.
//! - Only a plain GET is sent to GitHub, with a generic User-Agent and no patient or user data.
//!   Automatic checking at start-up can be turned off ("시작할 때 업데이트 확인").
//!
//! No network crate is used: the HTTPS request and the download go through Windows' built-in
//! `curl.exe` (Schannel), and the hash through `certutil`, so nothing new is linked in and the
//! TLS stack is the operating system's.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;

use super::*;

/// owner/repo the releases are published under
const REPO: &str = "hospital-better/dicomcraft-neurospine";

#[derive(Clone)]
pub(super) struct Rel {
    pub version: String,
    pub url: String,
    pub sha256: Option<String>,
    pub notes: String,
    pub size: u64,
}

pub(super) enum Status {
    Idle,
    Checking,
    UpToDate,
    Found(Rel),
    Downloading,
    Error(String),
}

enum Msg {
    UpToDate,
    Found(Rel),
    Err(String),
    /// the verified installer, ready to run
    Ready(PathBuf),
    DlErr(String),
}

pub(super) struct UpdateUi {
    /// check at start-up (persisted)
    pub auto: bool,
    /// the update window is open
    pub show: bool,
    pub status: Status,
    rx: Option<Receiver<Msg>>,
    /// a check or download has been started this session
    started: bool,
}

impl Default for UpdateUi {
    fn default() -> Self {
        UpdateUi { auto: true, show: false, status: Status::Idle, rx: None, started: false }
    }
}

fn curl() -> PathBuf {
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("System32").join("curl.exe");
    if sys.exists() {
        sys
    } else {
        PathBuf::from("curl")
    }
}

fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// GET a URL as text through the OS curl (no `-f`, so a 404 body still comes back).
fn http_get(url: &str) -> Result<String, String> {
    let out = no_window(Command::new(curl()).args([
        "-sSL",
        "--max-time",
        "20",
        "-A",
        "Dicomcraft-neurospine-updater",
        "-H",
        "Accept: application/vnd.github+json",
        url,
    ]))
    .output()
    .map_err(|e| format!("curl 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err("인터넷에 연결하지 못했습니다".into());
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn http_download(url: &str, dest: &Path) -> Result<(), String> {
    let out = no_window(Command::new(curl()).args([
        "-fL",
        "--max-time",
        "900",
        "-A",
        "Dicomcraft-neurospine-updater",
        "-o",
        &dest.to_string_lossy(),
        url,
    ]))
    .output()
    .map_err(|e| format!("curl 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err("내려받기에 실패했습니다".into());
    }
    Ok(())
}

/// SHA-256 of a file via the built-in certutil, as lowercase hex.
fn sha256_file(path: &Path) -> Result<String, String> {
    let out = no_window(Command::new("certutil").args(["-hashfile", &path.to_string_lossy(), "SHA256"])).output().map_err(|e| format!("certutil 실행 실패: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let t = line.trim();
        if !t.is_empty() && t.chars().all(|c| c.is_ascii_hexdigit() || c.is_whitespace()) {
            let h: String = t.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if h.len() == 64 {
                return Ok(h.to_lowercase());
            }
        }
    }
    Err("해시를 계산하지 못했습니다".into())
}

/// Numeric parts of a version, ignoring a leading v.
fn ver_parts(s: &str) -> Vec<u64> {
    s.trim().trim_start_matches(['v', 'V']).split('.').map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)).collect()
}

/// Is `cand` a newer version than `cur`?
fn is_newer(cand: &str, cur: &str) -> bool {
    let (a, b) = (ver_parts(cand), ver_parts(cur));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Read the latest release and, if it is newer than this build, return it.
fn latest_newer_than(current: &str) -> Result<Option<Rel>, String> {
    let json = http_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?;
    let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| format!("응답을 읽지 못했습니다: {e}"))?;
    let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()) else {
        // "Not Found" etc.: no published release yet
        return Ok(None);
    };
    if !is_newer(tag, current) {
        return Ok(None);
    }
    let notes = v.get("body").and_then(|b| b.as_str()).unwrap_or("").to_string();
    let assets = v.get("assets").and_then(|a| a.as_array()).cloned().unwrap_or_default();
    let name_of = |a: &serde_json::Value| a.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let url_of = |a: &serde_json::Value| a.get("browser_download_url").and_then(|u| u.as_str()).unwrap_or("").to_string();
    let exe = assets.iter().find(|a| {
        let n = name_of(a).to_lowercase();
        n.ends_with(".exe") && n.contains("setup")
    });
    let Some(exe) = exe else {
        return Err("새 버전은 있으나 설치 파일이 릴리스에 없습니다. 홈페이지에서 직접 내려받으세요.".into());
    };
    // the matching .sha256.txt asset, if any → "<hash>  <name>"
    let sha = assets
        .iter()
        .find(|a| name_of(a).to_lowercase().ends_with(".sha256.txt"))
        .map(|a| url_of(a))
        .and_then(|u| http_get(&u).ok())
        .and_then(|t| t.split_whitespace().next().map(|h| h.to_lowercase()))
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()));
    Ok(Some(Rel {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        url: url_of(exe),
        sha256: sha,
        notes,
        size: exe.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
    }))
}

// ShellExecuteW: launch the installer so Windows honours its admin manifest (shows UAC).
#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(hwnd: *mut c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}

#[cfg(windows)]
fn run_installer(path: &Path) -> Result<(), String> {
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let op = wide("open");
    let file = wide(&path.to_string_lossy());
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    if r > 32 {
        Ok(())
    } else {
        Err(format!("설치 프로그램을 실행하지 못했습니다 (코드 {r})"))
    }
}

#[cfg(not(windows))]
fn run_installer(_path: &Path) -> Result<(), String> {
    Err("Windows에서만 지원합니다".into())
}

impl ViewerApp {
    /// Open the update window; start a check if none has run yet.
    pub(super) fn update_open(&mut self, ctx: &egui::Context) {
        self.update.show = true;
        if matches!(self.update.status, Status::Idle | Status::UpToDate | Status::Error(_)) {
            self.update_check(ctx);
        }
    }

    /// Ask GitHub for the latest release in the background.
    pub(super) fn update_check(&mut self, ctx: &egui::Context) {
        if matches!(self.update.status, Status::Checking | Status::Downloading) {
            return;
        }
        self.update.started = true;
        self.update.status = Status::Checking;
        let (tx, rx) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        let ctx = ctx.clone();
        let cur = env!("CARGO_PKG_VERSION").to_string();
        std::thread::spawn(move || {
            let msg = match latest_newer_than(&cur) {
                Ok(Some(r)) => Msg::Found(r),
                Ok(None) => Msg::UpToDate,
                Err(e) => Msg::Err(e),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Download the installer of `rel`, verify its hash, in the background.
    fn update_download(&mut self, ctx: &egui::Context, rel: Rel) {
        self.update.status = Status::Downloading;
        let (tx, rx) = std::sync::mpsc::channel();
        self.update.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let dir = std::env::temp_dir().join("Dicomcraft-neurospine-update");
            let _ = std::fs::create_dir_all(&dir);
            let name = rel.url.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("Dicomcraft-neurospine-Setup.exe");
            let dest = dir.join(name);
            let msg = match http_download(&rel.url, &dest) {
                Err(e) => Msg::DlErr(e),
                Ok(()) => match &rel.sha256 {
                    Some(want) => match sha256_file(&dest) {
                        Ok(got) if &got == want => Msg::Ready(dest),
                        Ok(_) => {
                            let _ = std::fs::remove_file(&dest);
                            Msg::DlErr("내려받은 파일이 손상되었거나 변조되었습니다 (해시 불일치). 설치를 중단했습니다.".into())
                        }
                        Err(e) => Msg::DlErr(e),
                    },
                    // no published hash: still install, but say so
                    None => Msg::Ready(dest),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Drain background results each frame; launch the installer when it is ready.
    pub(super) fn update_poll(&mut self, ctx: &egui::Context) {
        if self.update.auto && !self.update.started && !self.lib.has_demo() && self.screenshot.is_none() {
            self.update_check(ctx);
        }
        let Some(rx) = &self.update.rx else { return };
        let Ok(msg) = rx.try_recv() else { return };
        self.update.rx = None;
        match msg {
            Msg::UpToDate => {
                self.update.status = Status::UpToDate;
            }
            Msg::Found(r) => {
                self.message = format!("새 버전 {}이(가) 있습니다. [업데이트]에서 받을 수 있습니다.", r.version);
                self.update.show = true;
                self.update.status = Status::Found(r);
            }
            Msg::Err(e) => self.update.status = Status::Error(e),
            Msg::DlErr(e) => self.update.status = Status::Error(e),
            Msg::Ready(path) => {
                // launch the installer and quit so it can replace the files
                match run_installer(&path) {
                    Ok(()) => {
                        self.message = "설치 프로그램을 실행합니다. 프로그램을 닫습니다…".into();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        std::process::exit(0);
                    }
                    Err(e) => self.update.status = Status::Error(e),
                }
            }
        }
    }

    pub(super) fn update_window(&mut self, ctx: &egui::Context) {
        if !self.update.show {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut do_check = false;
        let mut download: Option<Rel> = None;
        let mut auto = self.update.auto;
        egui::Window::new("🔄 업데이트").open(&mut open).default_width(460.0).show(ctx, |ui| {
            ui.label(RichText::new(format!("현재 버전: {} ({})", crate::license::APP_NAME, env!("CARGO_PKG_VERSION"))).strong());
            ui.add_space(4.0);
            match &self.update.status {
                Status::Idle => {
                    ui.label("업데이트를 확인하려면 아래 버튼을 누르세요.");
                }
                Status::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("최신 버전을 확인하는 중…");
                    });
                }
                Status::UpToDate => {
                    ui.label(RichText::new("✔ 최신 버전을 쓰고 있습니다.").color(Color32::from_rgb(150, 210, 160)));
                }
                Status::Downloading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("새 버전을 내려받는 중… (받은 뒤 설치 프로그램이 실행됩니다)");
                    });
                }
                Status::Error(e) => {
                    ui.label(RichText::new(format!("⚠ {e}")).color(Color32::from_rgb(255, 150, 90)));
                }
                Status::Found(r) => {
                    ui.label(RichText::new(format!("새 버전 {} 이(가) 있습니다!", r.version)).strong().color(super::search::HIT));
                    if r.size > 0 {
                        ui.label(RichText::new(format!("내려받기 크기: 약 {:.1} MB{}", r.size as f64 / (1024.0 * 1024.0), if r.sha256.is_some() { " · 무결성 확인(SHA-256)함" } else { " · (게시된 해시 없음)" })).small().color(Color32::from_gray(180)));
                    }
                    if !r.notes.trim().is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("바뀐 점:").small().strong());
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.label(RichText::new(r.notes.trim()).small());
                        });
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let b = egui::Button::new(RichText::new("⬇ 지금 업데이트").strong().color(Color32::BLACK)).fill(super::search::HIT);
                        if ui.add(b).on_hover_text("새 설치 파일을 받아 무결성을 확인한 뒤 설치 프로그램을 실행합니다.\n코드 서명이 아직 없어 Windows SmartScreen 경고가 나올 수 있습니다 ([추가 정보]→[실행]).").clicked() {
                            download = Some(r.clone());
                        }
                        if ui.button("나중에").clicked() {
                            close = true;
                        }
                    });
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add_enabled(!matches!(self.update.status, Status::Checking | Status::Downloading), egui::Button::new("다시 확인")).clicked() {
                    do_check = true;
                }
                ui.checkbox(&mut auto, "시작할 때 업데이트 확인").on_hover_text("켜면 프로그램을 열 때 GitHub에서 새 버전을 조용히 확인합니다 (환자 정보는 보내지 않습니다).");
            });
        });
        self.update.auto = auto;
        if !open || close {
            self.update.show = false;
        }
        if do_check {
            self.update_check(ctx);
        }
        if let Some(r) = download {
            self.update_download(ctx, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_newer, ver_parts};

    #[test]
    fn version_compare() {
        assert!(is_newer("1.19.0", "1.18.0"));
        assert!(is_newer("v1.18.1", "1.18.0"));
        assert!(is_newer("2.0.0", "1.18.0"));
        assert!(is_newer("1.18.0", "1.17.9"));
        assert!(!is_newer("1.18.0", "1.18.0"));
        assert!(!is_newer("1.17.0", "1.18.0"));
        assert!(!is_newer("1.18", "1.18.0"));
        assert!(is_newer("1.18.0.1", "1.18.0"));
        assert_eq!(ver_parts("v1.18.0"), vec![1, 18, 0]);
    }
}
