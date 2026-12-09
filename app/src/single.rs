//! One window for everything opened from Explorer.
//!
//! Right-clicking several folders or files in Explorer starts the program once per item. The
//! first copy listens on a local-only port (127.0.0.1); later copies hand their paths to it and
//! quit, so all the images land in one window and are shown as one person's record.
//! A copy started with no paths, or in test / screenshot mode, never forwards.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAGIC: &str = "DICOMVIEWER-OPEN 1";
const REPLY: &str = "OK";

/// The full build and the basic (certification) build keep separate windows.
fn port() -> u16 {
    if crate::app::ANALYSIS_BUILD {
        47_613
    } else {
        47_614
    }
}

/// What one start of the program asks to open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub paths: Vec<PathBuf>,
    /// file the person clicked: its series is shown first, at that image
    pub focus: Option<PathBuf>,
}

impl Request {
    fn encode(&self) -> String {
        let mut s = format!("{MAGIC}\n");
        for p in &self.paths {
            s += &format!("open\t{}\n", p.display());
        }
        if let Some(f) = &self.focus {
            s += &format!("focus\t{}\n", f.display());
        }
        s += "end\n";
        s
    }

    fn decode(text: &str) -> Option<Request> {
        let mut lines = text.lines();
        if lines.next()? != MAGIC {
            return None;
        }
        let mut r = Request::default();
        let mut ended = false;
        for l in lines {
            match l.split_once('\t') {
                Some(("open", p)) => r.paths.push(PathBuf::from(p)),
                Some(("focus", p)) => r.focus = Some(PathBuf::from(p)),
                _ if l == "end" => {
                    ended = true;
                    break;
                }
                _ => {}
            }
        }
        ended.then_some(r)
    }
}

/// The DICOM files beside `file` (same folder, not its sub-folders), the file itself first.
/// Used for "open this file": the whole series and its neighbours come along, as in other viewers.
pub fn folder_of(file: &Path) -> Vec<PathBuf> {
    if file.is_dir() {
        return vec![file.to_path_buf()];
    }
    let mut out = vec![file.to_path_buf()];
    let Some(dir) = file.parent() else { return out };
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let mut v: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| p != file && (crate::dicom_load::looks_like_dicom(p) || crate::nifti::is_nifti(p)))
        .collect();
    v.sort();
    out.extend(v);
    out
}

/// Paths sent by later copies of the program, waiting for the window to take them.
pub struct Inbox {
    rx: Receiver<Request>,
    ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl Inbox {
    /// Lets the listener wake the window when paths arrive.
    pub fn attach(&self, ctx: &egui::Context) {
        *self.ctx.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
    }
    pub fn take(&self) -> Vec<Request> {
        self.rx.try_iter().collect()
    }
}

pub enum Start {
    /// this copy shows the window (and receives paths from later copies when it has an inbox)
    Window(Option<Inbox>),
    /// the paths went to the window already open: quit
    Forwarded,
}

/// Decide whether this copy opens the window or hands its paths to one already open.
pub fn start(req: &Request, may_forward: bool) -> Start {
    let wants = may_forward && !req.paths.is_empty();
    // Several copies started at once (multi-select in Explorer) race for the port: one wins,
    // the rest retry sending to it.
    for attempt in 0..30 {
        if wants && forward(req) {
            return Start::Forwarded;
        }
        match TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port())) {
            Ok(l) => return Start::Window(Some(listen(l))),
            Err(_) if !wants => return Start::Window(None),
            Err(_) => {
                if attempt >= 29 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    // the port is taken by something that does not answer: open a window of our own
    Start::Window(None)
}

fn forward(req: &Request) -> bool {
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port()).into();
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    if s.write_all(req.encode().as_bytes()).is_err() {
        return false;
    }
    let _ = s.flush();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).is_ok() && line.trim() == REPLY
}

fn listen(l: TcpListener) -> Inbox {
    let (tx, rx): (Sender<Request>, Receiver<Request>) = channel();
    let ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let wake = ctx.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut s) = conn else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            // read until the "end" line (at most 16 MB of paths)
            while buf.len() < 16 << 20 {
                match s.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.ends_with(b"end\n") {
                            break;
                        }
                    }
                }
            }
            let Some(req) = Request::decode(&String::from_utf8_lossy(&buf)) else { continue };
            let _ = s.write_all(format!("{REPLY}\n").as_bytes());
            if tx.send(req).is_err() {
                break;
            }
            if let Some(c) = wake.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                c.request_repaint();
            }
        }
    });
    Inbox { rx, ctx }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip() {
        let r = Request {
            paths: vec![PathBuf::from(r"C:\PACS\검사 1"), PathBuf::from(r"D:\CD\IMG0001")],
            focus: Some(PathBuf::from(r"D:\CD\IMG0001")),
        };
        assert_eq!(Request::decode(&r.encode()), Some(r));
        assert_eq!(Request::decode("HELLO\nend\n"), None);
        // cut off before the end line: not taken
        assert_eq!(Request::decode(&format!("{MAGIC}\nopen\tC:\\x\n")), None);
    }

    #[test]
    fn folder_of_lists_neighbours() {
        let dir = std::env::temp_dir().join(format!("dv-folder-of-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("sub"));
        for n in ["b.dcm", "a.dcm", "IM0001", "note.txt", "sub/c.dcm"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let got = folder_of(&dir.join("b.dcm"));
        let names: Vec<String> = got.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["b.dcm", "IM0001", "a.dcm"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
