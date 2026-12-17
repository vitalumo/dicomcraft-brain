#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annot;
mod bleed;
mod brain;
mod cog;
mod app;
mod dicom_load;
mod drives;
mod ecg;
mod study_search;
mod hematoma;
mod infarct;
mod tissue;
mod vessel;
mod volprops;
mod xray;
mod library;
mod license;
mod multimodal;
mod nifti;
mod phantom;
mod quant;
mod render;
mod roi_file;
mod single;
mod spine;
mod bonehu;
mod bonemap;

use std::path::PathBuf;

fn crash_log_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("DicomViewer").join("error-log.txt")
}

fn main() {
    // Record unexpected errors to a log instead of losing them.
    std::panic::set_hook(Box::new(|info| {
        let path = crash_log_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let msg = format!("{:?} {}\n", std::time::SystemTime::now(), info);
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(msg.as_bytes());
        }
        eprintln!("{msg}");
    }));
    license::seal();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut screenshot: Option<PathBuf> = None;
    let mut open: Vec<PathBuf> = Vec::new();
    let mut layout = (1usize, 1usize);
    let mut active = 0usize;
    let mut pick: Vec<String> = Vec::new();
    let mut test_roi = false;
    let mut test_bone = false;
    let mut test_hema = false;
    let mut test_auto = false;
    let mut test_multi = 0u8;
    let mut test_3d = false;
    let mut test_xr = false;
    let mut test_vr = false;
    let mut test_brain = false;
    let mut test_infarct = false;
    let mut test_loc3d = false;
    let mut test_spinehu = false;
    let mut start_tab: Option<u8> = None;
    let mut r2_mask = false;
    let mut new_window = false;
    let mut focus: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--layout" => {
                // e.g. --layout 2x2 : start with the screen split into panes
                if let Some((r, c)) = args.get(i + 1).and_then(|v| v.split_once(['x', 'X'])) {
                    layout = (r.parse().unwrap_or(1usize).clamp(1, 2), c.parse().unwrap_or(1usize).clamp(1, 2));
                }
                i += 1;
            }
            "--pick" => {
                // put the series whose description contains this text into the next pane
                if let Some(t) = args.get(i + 1) {
                    pick.push(t.clone());
                }
                i += 1;
            }
            "--test-roi" => test_roi = true,
            "--test-bone" => test_bone = true,
            "--test-hema" => test_hema = true,
            "--test-auto" => test_auto = true,
            "--test-3d" => test_3d = true,
            "--test-xr" => test_xr = true,
            "--test-vr" => test_vr = true,
            "--test-brain" => test_brain = true,
            "--test-infarct" => test_infarct = true,
            "--test-loc3d" => test_loc3d = true,
            "--test-spinehu" => test_spinehu = true,
            "--test-multi" => test_multi = 1,
            "--test-multi-auto" => test_multi = 2,
            "--test-multi-series" => test_multi = 3,
            "--tab" => {
                // ribbon tab to open: home, measure, muscle, hema, view
                start_tab = args.get(i + 1).and_then(|t| ["home", "measure", "muscle", "hema", "tissue", "view", "multi", "xray", "brain", "cta", "fracture", "infarct", "mri3d", "spinehu", "ctav2"].iter().position(|x| x == t || (t == "bone" && *x == "spinehu"))).map(|p| p as u8);
                i += 1;
            }
            "--r2-mask" => r2_mask = true,
            "--new-window" => new_window = true,
            "--folder-of" => {
                // Explorer "open with" on one file: read every DICOM file in its folder too
                if let Some(f) = args.get(i + 1).map(PathBuf::from) {
                    if f.is_file() && focus.is_none() {
                        focus = Some(f.clone());
                    }
                    open.extend(single::folder_of(&f));
                }
                i += 1;
            }
            "--active" => {
                active = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(0usize).min(3);
                i += 1;
            }
            "--screenshot" => {
                screenshot = args.get(i + 1).map(PathBuf::from);
                i += 1;
            }
            "--series-report" => {
                let root = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                println!("{}", quant::series_report(&root));
                return;
            }
            "--infarct-report" => {
                let root = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                println!("{}", infarct::report(&root));
                return;
            }
            "--scan" => {
                let root = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                let report = library::scan_report(&root);
                println!("{report}");
                return;
            }
            other => open.push(PathBuf::from(other)),
        }
        i += 1;
    }

    // Explorer starts one copy per selected item: send the paths to the window already open
    let testing = screenshot.is_some()
        || test_roi || test_bone || test_hema || test_auto || test_3d || test_xr || test_vr || test_brain || test_infarct || test_loc3d || test_spinehu
        || test_multi != 0
        || !pick.is_empty();
    let req = single::Request { paths: open, focus };
    let inbox = if testing {
        None
    } else {
        match single::start(&req, !new_window) {
            single::Start::Forwarded => return,
            single::Start::Window(inbox) => inbox,
        }
    };
    let single::Request { paths: open, focus } = req;

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("{} {}", license::APP_NAME, env!("CARGO_PKG_VERSION")))
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([800.0, 520.0]);
    if let Ok(img) = image::load_from_memory(include_bytes!("../installer/app.png")) {
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: rgba.into_raw(), width: w, height: h });
    }
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    // screenshot checks: the mouse of whoever is at the computer must not act on the hidden
    // window, and its panel sizes and other window state must not overwrite the real settings
    let persistence_path = screenshot.as_ref().map(|_| std::env::temp_dir().join("dicom-viewer-checks"));
    if screenshot.is_some() {
        viewport = viewport.with_mouse_passthrough(true);
    }
    let options = eframe::NativeOptions { viewport, persistence_path, persist_window: screenshot.is_none(), ..Default::default() };
    let result = eframe::run_native(
        license::APP_NAME,
        options,
        Box::new(move |cc| {
            let mut app = app::ViewerApp::new(cc, open, screenshot, layout, active);
            app.pick = pick;
            app.test_roi = test_roi;
            app.test_bone = test_bone;
            app.test_hema = test_hema;
            app.test_auto = test_auto;
            app.test_multi = test_multi;
            app.test_3d = test_3d;
            app.test_xr = test_xr;
            app.test_vr = test_vr;
            app.test_brain = test_brain;
            app.test_infarct = test_infarct;
            app.test_loc3d = test_loc3d;
            app.spinehu.test = test_spinehu;
            app.start_tab = start_tab;
            app.focus_file = focus;
            if let Some(ib) = inbox {
                ib.attach(&cc.egui_ctx);
                app.inbox = Some(ib);
            }
            if r2_mask {
                app.r2_mask_on = true;
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        eprintln!("창을 열 수 없습니다: {e}");
    }
}
