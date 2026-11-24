use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Align2, Color32, ColorImage, FontId, Key, Mesh, PointerButton, Pos2, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

use crate::annot::{self, AKey, AnnTool, Shape, Store};
use crate::dicom_load::{Frame, Geom, Image, Pixels};
use crate::library::{Decoder, Entry, ImgKey, Library, ProblemKind, SeriesRef};
use crate::quant::{self, Colormap, MapKind};
use crate::render;

/// Built with the analysis module (Cargo feature "analysis", on by default). Without it the
/// program is a plain viewer: no colour maps, no quantitative panel, no derived indices.
pub const ANALYSIS_BUILD: bool = cfg!(feature = "analysis");

/// W/L presets (centre, width). The original keeps its presets in its database ("W/L Preset"
/// menu), not in the program, so these are common CT values: estimated.
pub const PRESETS: &[(&str, f64, f64)] = &[
    ("뇌 (Brain)", 40.0, 80.0),
    ("복부 (Abdomen)", 40.0, 400.0),
    ("폐 (Lung)", -600.0, 1500.0),
    ("뼈 (Bone)", 500.0, 2000.0),
    ("종격동 (Mediastinum)", 50.0, 350.0),
    ("간 (Liver)", 60.0, 160.0),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    WindowLevel,
    Pan,
    Zoom,
    Scroll,
    /// pick, move and delete measurements / annotations
    Select,
    /// magnifying glass ("Magnify Glass Size" in PacsPlus.ini)
    Magnify,
    Annot(AnnTool),
}

/// An annotation being drawn.
struct Draft {
    tool: AnnTool,
    pts: Vec<Pos2>,
    /// angle: first arm drawn, waiting for the click that places the third point
    waiting: bool,
}

#[derive(Clone, PartialEq)]
struct TexSig {
    key: ImgKey,
    frame: u32,
    c: i64,
    w: i64,
    invert: bool,
    extra: String,
}

struct View {
    series_uid: Option<String>,
    title: String,
    stack: Vec<(ImgKey, u32)>,
    locs: Vec<Option<f64>>,
    geoms: Vec<Option<Geom>>,
    frame_of_ref: String,
    index: usize,
    wl: Option<(f64, f64)>,
    invert: bool,
    rotate: u8,
    flip_h: bool,
    flip_v: bool,
    zoom: f32,
    pan: Vec2,
    texture: Option<TextureHandle>,
    tex_sig: Option<TexSig>,
    playing: bool,
    last_step: f64,
    scroll_accum: f32,
    draft: Option<Draft>,
    moving: bool,
    last_drag_img: Option<Pos2>,
    last_rect: Rect,
    last_dims: (u32, u32),
    modality: String,
    kind: MapKind,
    field_strength: Option<f64>,
    /// show a quantitative map (PDFF, R2*...) in colour
    color_on: bool,
    cmap: Colormap,
    scale_override: Option<f64>,
    /// colour drawn over the matching water image (anatomy), background masked
    fuse: bool,
    fuse_alpha: f32,
    last_scale: f64,
    last_image: Option<Arc<Image>>,
}

impl Default for View {
    fn default() -> Self {
        View {
            series_uid: None,
            title: String::new(),
            stack: vec![],
            locs: vec![],
            geoms: vec![],
            frame_of_ref: String::new(),
            index: 0,
            wl: None,
            invert: false,
            rotate: 0,
            flip_h: false,
            flip_v: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            texture: None,
            tex_sig: None,
            playing: false,
            last_step: 0.0,
            scroll_accum: 0.0,
            draft: None,
            moving: false,
            last_drag_img: None,
            last_rect: Rect::NOTHING,
            last_dims: (1, 1),
            modality: String::new(),
            kind: MapKind::Other,
            field_strength: None,
            color_on: false,
            cmap: Colormap::Rainbow,
            scale_override: None,
            fuse: true,
            fuse_alpha: 0.65,
            last_scale: 1.0,
            last_image: None,
        }
    }
}

impl View {
    fn reset_view(&mut self) {
        self.wl = None;
        self.invert = false;
        self.rotate = 0;
        self.flip_h = false;
        self.flip_v = false;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }
    fn current(&self) -> Option<&(ImgKey, u32)> {
        self.stack.get(self.index)
    }
    fn step(&mut self, d: i64) {
        if self.stack.is_empty() {
            return;
        }
        let n = self.stack.len() as i64;
        self.index = (self.index as i64 + d).clamp(0, n - 1) as usize;
    }
}

pub struct ViewerApp {
    lib: Library,
    dec: Decoder,
    views: Vec<View>,
    rows: usize,
    cols: usize,
    active: usize,
    tool: Tool,
    show_tags: bool,
    tag_filter: String,
    show_problems: bool,
    errors_only: bool,
    show_overlay: bool,
    sync_scroll: bool,
    show_refs: bool,
    show_ref_bounds: bool,
    sync_wl: bool,
    sync_zoom: bool,
    annots: Store,
    show_annots: bool,
    text_prompt: Option<(AKey, Pos2, String)>,
    show_help: bool,
    /// show only plain measurements of the scanner's own values (no newly calculated indices)
    basic_only: bool,
    show_reg: bool,
    export_req: Option<(Rect, PathBuf)>,
    show_quant: bool,
    /// the analysis module is switched on (research use; see ANALYSIS_BUILD)
    analysis_on: bool,
    /// hide PDFF where R2* is too high (analysis module)
    pub r2_mask_on: bool,
    /// R2* threshold for hiding, 1/s; 0 = automatic by field strength
    r2_mask_thr: f64,
    link_rois: bool,
    /// command line: series (by description text) to show in panes 1, 2, ... once read
    pub pick: Vec<String>,
    /// command line (checks): draw an ellipse ROI in the middle of pane 1
    pub test_roi: bool,
    metric_off: std::collections::HashSet<(MapKind, &'static str)>,
    cine_fps: f32,
    thumbs: HashMap<String, TextureHandle>,
    screenshot: Option<PathBuf>,
    frame_count: u64,
    shot_requested: bool,
    shot_ready_at: u64,
    recent: Vec<String>,
    message: String,
    font_ok: bool,
}

fn install_fonts(ctx: &egui::Context) -> bool {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\malgunsl.ttf",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    ];
    for c in candidates {
        if let Ok(bytes) = std::fs::read(c) {
            fonts.font_data.insert("korean".into(), egui::FontData::from_owned(bytes));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push("korean".into());
            }
            ctx.set_fonts(fonts);
            return true;
        }
    }
    false
}

impl ViewerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Vec<PathBuf>,
        screenshot: Option<PathBuf>,
        layout: (usize, usize),
        active: usize,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        let font_ok = install_fonts(&ctx);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(28, 31, 36);
        visuals.window_fill = Color32::from_rgb(34, 38, 44);
        visuals.extreme_bg_color = Color32::from_rgb(16, 18, 21);
        visuals.selection.bg_fill = Color32::from_rgb(40, 104, 170);
        ctx.set_theme(egui::Theme::Dark);
        ctx.set_visuals_of(egui::Theme::Dark, visuals);
        let recent = if screenshot.is_none() {
            cc.storage.and_then(|s| eframe::get_value::<Vec<String>>(s, "recent")).unwrap_or_default()
        } else {
            vec![]
        };
        let mut app = ViewerApp {
            lib: Library::with_demo(),
            dec: Decoder::new(ctx.clone()),
            views: (0..4).map(|_| View::default()).collect(),
            rows: 1,
            cols: 1,
            active: 0,
            tool: Tool::WindowLevel,
            show_tags: false,
            tag_filter: String::new(),
            show_problems: false,
            errors_only: false,
            show_overlay: true,
            sync_scroll: true,
            show_refs: true,
            show_ref_bounds: true,
            sync_wl: false,
            sync_zoom: false,
            annots: Store::default(),
            show_annots: true,
            text_prompt: None,
            show_help: false,
            basic_only: false,
            show_reg: false,
            export_req: None,
            show_quant: false,
            analysis_on: ANALYSIS_BUILD,
            r2_mask_on: false,
            r2_mask_thr: 0.0,
            link_rois: true,
            pick: vec![],
            test_roi: false,
            metric_off: Default::default(),
            cine_fps: 10.0,
            thumbs: HashMap::new(),
            screenshot,
            frame_count: 0,
            shot_requested: false,
            shot_ready_at: 0,
            recent,
            message: String::new(),
            font_ok,
        };
        if screenshot_mode_off(&app) {
            if let Some(st) = cc.storage {
                app.analysis_on = ANALYSIS_BUILD && eframe::get_value::<bool>(st, "analysis_on").unwrap_or(true);
                app.r2_mask_on = eframe::get_value::<bool>(st, "r2_mask_on").unwrap_or(false);
                app.r2_mask_thr = eframe::get_value::<f64>(st, "r2_mask_thr").unwrap_or(0.0);
            }
        }
        if let Some(r) = app.lib.all_series().first().copied() {
            app.assign(0, r);
            app.views[0].index = app.views[0].stack.len() / 2;
        }
        if app.screenshot.is_some() && open.is_empty() {
            // the screenshot check shows the practice image with one of each measurement
            if let Some(k) = app.views[0].current().cloned() {
                app.annots.add(k.clone(), Shape::Line(Pos2::new(60.0, 60.0), Pos2::new(196.0, 60.0)));
                app.annots.add(k.clone(), Shape::Ellipse(Pos2::new(95.0, 165.0), Pos2::new(160.0, 215.0)));
                app.annots.add(k.clone(), Shape::Angle(Pos2::new(70.0, 120.0), Pos2::new(110.0, 95.0), Pos2::new(150.0, 125.0)));
                app.annots.add(k.clone(), Shape::Rect(Pos2::new(150.0, 70.0), Pos2::new(190.0, 100.0)));
                app.annots.add(k, Shape::Text(Pos2::new(30.0, 240.0), "예시 주석".into()));
                app.annots.selected = None;
            }
        }
        app.rows = layout.0;
        app.cols = layout.1;
        app.active = active.min(layout.0 * layout.1 - 1);
        if !open.is_empty() {
            app.open_paths(open, &ctx);
        }
        app
    }

    fn open_paths(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        if paths.is_empty() {
            return;
        }
        for p in &paths {
            let dir = if p.is_dir() { p.clone() } else { p.parent().map(|x| x.to_path_buf()).unwrap_or_default() };
            let s = dir.display().to_string();
            if !s.is_empty() && self.screenshot.is_none() {
                self.recent.retain(|r| r != &s);
                self.recent.insert(0, s);
                self.recent.truncate(10);
            }
        }
        self.message = format!("{}개 경로를 읽는 중...", paths.len());
        self.lib.scan(paths, ctx.clone());
    }

    fn assign(&mut self, vi: usize, r: SeriesRef) {
        let Some(series) = self.lib.series(r) else { return };
        let study = self.lib.study(r);
        let v = &mut self.views[vi];
        let same = v.series_uid.as_deref() == Some(series.uid.as_str());
        v.series_uid = Some(series.uid.clone());
        v.modality = series.modality.clone();
        let kind_changed = v.kind != series.kind;
        v.kind = series.kind;
        if kind_changed {
            v.color_on = v.kind.is_map();
            v.wl = None;
            v.scale_override = None;
            v.tex_sig = None;
        }
        v.field_strength = series.field_strength;
        v.stack = series.stack();
        v.geoms = series.stack_geoms();
        v.frame_of_ref = series.frame_of_ref();
        v.locs = series.items.iter().flat_map(|it| std::iter::repeat(it.slice).take(it.frames.max(1) as usize)).collect();
        v.title = format!(
            "{}{}{}",
            series.number.map(|n| format!("Se {n}  ")).unwrap_or_default(),
            if series.desc.is_empty() { series.modality.clone() } else { series.desc.clone() },
            study.map(|s| if s.desc.is_empty() { String::new() } else { format!("  ·  {}", s.desc) }).unwrap_or_default()
        );
        if !same {
            v.index = 0;
            v.reset_view();
            v.tex_sig = None;
            v.playing = false;
            v.draft = None;
            v.color_on = v.kind.is_map();
            v.scale_override = None;
        }
        let opened_map = !same && series.kind.is_map();
        let audit_line = format!("시리즈 표시,{},{}", series.uid, series.desc.replace(',', " "));
        if opened_map {
            self.show_quant = true;
        }
        if !same {
            audit(&audit_line);
        }
        let v = &mut self.views[vi];
        if v.index >= v.stack.len() {
            v.index = v.stack.len().saturating_sub(1);
        }
    }

    fn find_series(&self, uid: &str) -> Option<SeriesRef> {
        self.lib.all_series().into_iter().find(|r| self.lib.series(*r).map(|s| s.uid == uid).unwrap_or(false))
    }

    /// After the library changed, keep every view pointing at the same series and image.
    fn refresh_views(&mut self) {
        for vi in 0..self.views.len() {
            let Some(uid) = self.views[vi].series_uid.clone() else { continue };
            match self.find_series(&uid) {
                Some(r) => {
                    let cur = self.views[vi].current().cloned();
                    self.assign(vi, r);
                    if let Some(cur) = cur {
                        if let Some(i) = self.views[vi].stack.iter().position(|k| *k == cur) {
                            self.views[vi].index = i;
                        }
                    }
                }
                None => {
                    self.views[vi] = View::default();
                }
            }
        }
        // fill empty views with series nobody is showing yet
        let shown: Vec<String> = self.views.iter().filter_map(|v| v.series_uid.clone()).collect();
        let mut free: Vec<SeriesRef> = self
            .lib
            .all_series()
            .into_iter()
            .filter(|r| self.lib.series(*r).map(|s| !shown.contains(&s.uid)).unwrap_or(false))
            .collect();
        free.reverse();
        let visible = self.rows * self.cols;
        for vi in 0..visible {
            if self.views[vi].series_uid.is_none() {
                if let Some(r) = free.pop() {
                    self.assign(vi, r);
                }
            }
        }
    }

    fn current_image(&self, vi: usize) -> Option<Arc<Image>> {
        let v = &self.views[vi];
        let (key, _) = v.current()?;
        match self.dec.peek(key) {
            Some(Entry::Ready(img)) => Some(img),
            _ => None,
        }
    }

    /// Move the other panes to the same position as pane `src`.
    /// Only panes whose images lie in the same direction (parallel planes, same frame of
    /// reference) follow; an axial scroll no longer moves a sagittal or coronal series.
    fn sync_from(&mut self, src: usize) {
        if !self.sync_scroll {
            return;
        }
        let src_geom = self.views[src].geoms.get(self.views[src].index).copied().flatten();
        let src_for = self.views[src].frame_of_ref.clone();
        let src_loc = self.views[src].locs.get(self.views[src].index).copied().flatten();
        let visible = self.rows * self.cols;
        for vi in 0..visible {
            if vi == src || self.views[vi].stack.is_empty() {
                continue;
            }
            let v = &mut self.views[vi];
            match src_geom {
                Some(sg) => {
                    if !src_for.is_empty() && !v.frame_of_ref.is_empty() && v.frame_of_ref != src_for {
                        continue;
                    }
                    let n = sg.normal();
                    let target = sg.position_along(n);
                    let best = v
                        .geoms
                        .iter()
                        .enumerate()
                        .filter_map(|(i, g)| g.filter(|g| g.parallel_to(&sg)).map(|g| (i, (g.position_along(n) - target).abs())))
                        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                    if let Some((i, _)) = best {
                        v.index = i;
                    }
                }
                None => {
                    // no geometry in the files: fall back to slice location, only for panes
                    // that have no geometry either
                    let Some(loc) = src_loc else { continue };
                    if v.geoms.iter().any(|g| g.is_some()) {
                        continue;
                    }
                    let best = v
                        .locs
                        .iter()
                        .enumerate()
                        .filter_map(|(i, l)| l.map(|l| (i, (l - loc).abs())))
                        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                    if let Some((i, _)) = best {
                        v.index = i;
                    }
                }
            }
        }
    }

    fn save_report(&mut self) {
        let Some(path) = rfd::FileDialog::new().set_file_name("dicom-문제목록.txt").add_filter("텍스트", &["txt"]).save_file() else {
            return;
        };
        let mut s = format!(
            "DICOM 뷰어 문제 목록\n읽은 영상 파일: {}  실패: {}  건너뜀(DICOM 아님): {}\n\n",
            self.lib.ok_files, self.lib.failed_files, self.lib.skipped
        );
        for p in &self.lib.problems {
            let kind = match p.kind {
                ProblemKind::Error => "오류",
                ProblemKind::Warning => "주의",
                ProblemKind::Info => "정보",
            };
            s += &format!("[{kind}] {}\n    {}\n", p.path, p.reason);
        }
        self.message = match std::fs::write(&path, s) {
            Ok(_) => format!("보고서를 저장했습니다: {}", path.display()),
            Err(e) => format!("보고서를 저장하지 못했습니다: {e}"),
        };
    }

    // -----------------------------------------------------------------------------------------
    // UI parts
    // -----------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------
    // Commands shared by the menu bar, the tool bar, the context menu and the keyboard
    // ---------------------------------------------------------------------------------------

    fn cmd_open_files(&mut self, ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("DICOM", &["dcm", "dicom", "ima", "dic"])
            .add_filter("모든 파일", &["*"])
            .pick_files()
        {
            self.open_paths(files, ctx);
        }
    }

    fn cmd_open_folder(&mut self, ctx: &egui::Context) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.open_paths(vec![dir], ctx);
        }
    }

    fn cmd_close_all(&mut self) {
        self.lib.clear();
        self.dec.clear();
        self.thumbs.clear();
        self.annots = Store::default();
        for v in &mut self.views {
            *v = View::default();
        }
        self.message = "모든 영상을 닫았습니다.".into();
    }

    fn set_layout(&mut self, r: usize, c: usize) {
        self.rows = r;
        self.cols = c;
        if self.active >= r * c {
            self.active = 0;
        }
        self.refresh_views();
    }

    fn cmd_auto_wl(&mut self) {
        let a = self.active;
        if let Some(img) = self.current_image(a) {
            let fi = self.views[a].current().map(|c| c.1).unwrap_or(0) as usize;
            if let Some(f) = img.frames.get(fi).or(img.frames.first()) {
                self.views[a].wl = Some(render::auto_window_percentile(f));
            }
        }
    }

    fn cmd_fit(&mut self) {
        let a = self.active;
        self.views[a].zoom = 1.0;
        self.views[a].pan = Vec2::ZERO;
    }

    /// One image pixel = one screen pixel.
    fn cmd_one_to_one(&mut self, ctx: &egui::Context) {
        let a = self.active;
        let v = &self.views[a];
        let (w, h) = v.last_dims;
        let (dw, dh) = if v.rotate % 2 == 1 { (h as f32, w as f32) } else { (w as f32, h as f32) };
        if v.last_rect.width() > 0.0 && dw > 0.0 && dh > 0.0 {
            let fit = (v.last_rect.width() / dw).min(v.last_rect.height() / dh);
            let ppp = ctx.pixels_per_point();
            self.views[a].zoom = (1.0 / (fit * ppp)).clamp(0.05, 40.0);
        }
    }

    fn current_akey(&self, vi: usize) -> Option<AKey> {
        self.views[vi].current().cloned()
    }

    fn series_akeys(&self, vi: usize) -> Vec<AKey> {
        self.views[vi].stack.clone()
    }

    fn cmd_delete_selected(&mut self) {
        if self.annots.delete_selected() {
            self.message = "선택한 측정/주석을 지웠습니다. (되돌리기: Ctrl+Z)".into();
        } else {
            self.message = "선택된 측정/주석이 없습니다. [선택] 도구로 먼저 눌러 고르세요.".into();
        }
    }

    fn cmd_delete_image(&mut self) {
        if let Some(k) = self.current_akey(self.active) {
            let n = self.annots.clear_image(&k);
            self.message = format!("현재 영상의 측정/주석 {n}개를 지웠습니다. (되돌리기: Ctrl+Z)");
        }
    }

    fn cmd_delete_series(&mut self) {
        let keys = self.series_akeys(self.active);
        let n = self.annots.clear_keys(&keys);
        self.message = format!("현재 시리즈의 측정/주석 {n}개를 지웠습니다.");
    }

    fn cmd_delete_all(&mut self) {
        let n = self.annots.clear_all();
        self.message = format!("모든 측정/주석 {n}개를 지웠습니다.");
    }

    fn cmd_undo(&mut self) {
        if self.annots.undo() {
            self.message = "측정/주석을 한 단계 되돌렸습니다.".into();
        }
    }

    fn cmd_duplicate(&mut self) {
        let keys = self.series_akeys(self.active);
        let n = self.annots.duplicate_selected(&keys);
        self.message = if n > 0 {
            format!("선택한 측정/주석을 시리즈의 다른 영상 {n}장에 복사했습니다.")
        } else {
            "복사할 선택 항목이 없습니다.".into()
        };
    }

    fn cmd_export_view(&mut self, ctx: &egui::Context) {
        let rect = self.views[self.active].last_rect;
        if rect.width() <= 0.0 {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().set_file_name("영상.png").add_filter("PNG 그림", &["png"]).save_file() {
            self.export_req = Some((rect, path));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
    }

    fn cmd_save_tags(&mut self) {
        let Some(img) = self.current_image(self.active) else { return };
        let Some(path) = rfd::FileDialog::new().set_file_name("dicom-태그.txt").add_filter("텍스트", &["txt"]).save_file() else {
            return;
        };
        let mut s = String::new();
        for t in &img.tags {
            s += &format!("{}{} {} {} = {}\n", "  ".repeat(t.depth), t.tag, t.vr, t.name, t.value);
        }
        self.message = match std::fs::write(&path, s) {
            Ok(_) => format!("태그를 저장했습니다: {}", path.display()),
            Err(e) => format!("태그를 저장하지 못했습니다: {e}"),
        };
    }

    fn set_tool(&mut self, t: Tool) {
        self.tool = t;
        for v in &mut self.views {
            v.draft = None;
        }
    }

    // ---------------------------------------------------------------------------------------
    // Menu bar (PACSPLUS-style menus plus MicroDicom's measure / sync options)
    // ---------------------------------------------------------------------------------------

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::menu::bar(ui, |ui| {
            ui.menu_button("파일", |ui| {
                if ui.button("📄 파일 열기...    Ctrl+O").clicked() {
                    ui.close_menu();
                    self.cmd_open_files(ctx);
                }
                if ui.button("📁 폴더 열기...").clicked() {
                    ui.close_menu();
                    self.cmd_open_folder(ctx);
                }
                if let Some(dir) = pacsplus_image_dir() {
                    if ui.button("🏥 PACSPLUS 영상 폴더").clicked() {
                        ui.close_menu();
                        self.open_paths(vec![dir], ctx);
                    }
                }
                ui.menu_button("🕘 최근 폴더", |ui| {
                    if self.recent.is_empty() {
                        ui.label("최근에 연 폴더가 없습니다");
                    }
                    let mut pick = None;
                    for r in &self.recent {
                        if ui.button(r).clicked() {
                            pick = Some(PathBuf::from(r));
                            ui.close_menu();
                        }
                    }
                    if let Some(p) = pick {
                        self.open_paths(vec![p], ctx);
                    }
                });
                ui.separator();
                if ui.button("🖼 현재 화면을 그림(PNG)으로 저장...  Ctrl+S").clicked() {
                    ui.close_menu();
                    self.cmd_export_view(ctx);
                }
                if ui.button("🏷 DICOM 태그를 글자 파일로 저장...").clicked() {
                    ui.close_menu();
                    self.cmd_save_tags();
                }
                if ui.button("💾 문제 목록 보고서 저장...").clicked() {
                    ui.close_menu();
                    self.save_report();
                }
                ui.separator();
                if ui.button("✖ 모두 닫기").clicked() {
                    ui.close_menu();
                    self.cmd_close_all();
                }
                if ui.button("끝내기").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("보기", |ui| {
                for (label, r, c) in [("1 x 1", 1, 1), ("1 x 2", 1, 2), ("2 x 1", 2, 1), ("2 x 2", 2, 2)] {
                    if ui.radio(self.rows == r && self.cols == c, format!("화면 {label}")).clicked() {
                        self.set_layout(r, c);
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.show_overlay, "환자/영상 정보 표시");
                ui.checkbox(&mut self.show_annots, "측정/주석 표시");
                ui.checkbox(&mut self.show_refs, "참조선: 현재 위치");
                ui.checkbox(&mut self.show_ref_bounds, "참조선: 시리즈 처음/끝");
                ui.separator();
                ui.checkbox(&mut self.show_tags, "DICOM 태그 창");
                ui.checkbox(&mut self.show_quant, "정량 분석 패널 (오른쪽)    Q");
                ui.checkbox(&mut self.link_rois, "ROI를 같은 위치의 다른 시리즈에도 표시");
                if ANALYSIS_BUILD {
                    ui.separator();
                    let before = self.analysis_on;
                    ui.checkbox(&mut self.analysis_on, "분석 모듈 사용 (연구용: 컬러 맵·정량 패널·R2* 가림)")
                        .on_hover_text("끄면 일반 PACS 뷰어로만 동작합니다. 분석 기능은 기본 뷰어와 분리된 모듈입니다.");
                    if before != self.analysis_on {
                        audit(&format!("분석 모듈 {},,", if self.analysis_on { "켜기" } else { "끄기" }));
                        for v in &mut self.views {
                            v.tex_sig = None;
                        }
                    }
                }
                ui.checkbox(&mut self.show_problems, "문제 목록");
            });
            ui.menu_button("영상", |ui| {
                let a = self.active;
                if ui.button("자동 W/L    A").clicked() {
                    self.cmd_auto_wl();
                    ui.close_menu();
                }
                if ui.button("파일에 저장된 W/L").clicked() {
                    self.views[a].wl = None;
                    ui.close_menu();
                }
                for (i, (name, c, w)) in PRESETS.iter().enumerate() {
                    if ui.button(format!("{name}  ({w:.0} / {c:.0})    {}", i + 1)).clicked() {
                        self.views[a].wl = Some((*c, *w));
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button("반전    I").clicked() {
                    self.views[a].invert = !self.views[a].invert;
                    ui.close_menu();
                }
                if ui.button("오른쪽으로 90° 회전").clicked() {
                    self.views[a].rotate = (self.views[a].rotate + 1) % 4;
                    ui.close_menu();
                }
                if ui.button("왼쪽으로 90° 회전").clicked() {
                    self.views[a].rotate = (self.views[a].rotate + 3) % 4;
                    ui.close_menu();
                }
                if ui.button("좌우 뒤집기").clicked() {
                    self.views[a].flip_h = !self.views[a].flip_h;
                    ui.close_menu();
                }
                if ui.button("상하 뒤집기").clicked() {
                    self.views[a].flip_v = !self.views[a].flip_v;
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("화면에 맞춤    F").clicked() {
                    self.cmd_fit();
                    ui.close_menu();
                }
                if ui.button("실제 크기 (1:1)").clicked() {
                    self.cmd_one_to_one(ctx);
                    ui.close_menu();
                }
                if ui.button("원래대로    R").clicked() {
                    self.views[a].reset_view();
                    ui.close_menu();
                }
            });
            ui.menu_button("측정/주석", |ui| {
                for t in [AnnTool::Line, AnnTool::Angle, AnnTool::Rect, AnnTool::Ellipse, AnnTool::Freehand, AnnTool::Arrow, AnnTool::Text, AnnTool::Point] {
                    if ui.radio(self.tool == Tool::Annot(t), t.label()).clicked() {
                        self.set_tool(Tool::Annot(t));
                        ui.close_menu();
                    }
                }
                if ui.radio(self.tool == Tool::Select, "↖ 선택 / 옮기기    S").clicked() {
                    self.set_tool(Tool::Select);
                    ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(self.annots.has_selection(), egui::Button::new("선택 항목 지우기    Delete")).clicked() {
                    self.cmd_delete_selected();
                    ui.close_menu();
                }
                if ui.button("현재 영상의 측정/주석 모두 지우기").clicked() {
                    self.cmd_delete_image();
                    ui.close_menu();
                }
                if ui.button("현재 시리즈의 측정/주석 모두 지우기").clicked() {
                    self.cmd_delete_series();
                    ui.close_menu();
                }
                if ui.button("모든 측정/주석 지우기").clicked() {
                    self.cmd_delete_all();
                    ui.close_menu();
                }
                if ui.button("되돌리기    Ctrl+Z").clicked() {
                    self.cmd_undo();
                    ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(self.annots.has_selection(), egui::Button::new("선택 항목을 시리즈 전체 영상에 복사")).clicked() {
                    self.cmd_duplicate();
                    ui.close_menu();
                }
                ui.separator();
                ui.label("길이 단위");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.annots.cm, false, "mm");
                    ui.radio_value(&mut self.annots.cm, true, "cm");
                });
            });
            ui.menu_button("동기화", |ui| {
                ui.checkbox(&mut self.sync_scroll, "위치 (같은 방향 시리즈끼리)");
                ui.checkbox(&mut self.sync_wl, "밝기/대비 (W/L)");
                ui.checkbox(&mut self.sync_zoom, "확대/이동");
            });
            ui.menu_button("도움말", |ui| {
                if ui.button("허가·인증 관련 안내").clicked() {
                    self.show_reg = true;
                    ui.close_menu();
                }
                if ui.button("마우스·단축키 안내    F1").clicked() {
                    self.show_help = true;
                    ui.close_menu();
                }
            });
        });
    }

    // ---------------------------------------------------------------------------------------
    // Tool bar
    // ---------------------------------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if ui.button("📄 열기").on_hover_text("DICOM 파일 열기 (Ctrl+O)").clicked() {
                self.cmd_open_files(ctx);
            }
            if ui.button("📁 폴더").on_hover_text("폴더 안의 모든 DICOM (하위 폴더 포함)").clicked() {
                self.cmd_open_folder(ctx);
            }
            if let Some(dir) = pacsplus_image_dir() {
                if ui.button("🏥 PACSPLUS").on_hover_text(format!("원본 프로그램이 받아 둔 영상 폴더:\n{}", dir.display())).clicked() {
                    self.open_paths(vec![dir], ctx);
                }
            }
            ui.separator();
            for (label, r, c) in [("1x1", 1, 1), ("1x2", 1, 2), ("2x1", 2, 1), ("2x2", 2, 2)] {
                if ui
                    .selectable_label(self.rows == r && self.cols == c, RichText::new(label))
                    .on_hover_text(format!("화면 {r} x {c}"))
                    .clicked()
                {
                    self.set_layout(r, c);
                }
            }
            ui.separator();
            for (t, label, tip) in [
                (Tool::WindowLevel, "◐ W/L", "끌어서 밝기/대비 조절 (W) · 오른쪽 버튼 끌기는 언제나 W/L"),
                (Tool::Pan, "✋ 이동", "끌어서 영상 이동 (P) · 가운데 버튼은 언제나 이동"),
                (Tool::Zoom, "🔍 확대", "위아래로 끌어 확대/축소 (Z) · Ctrl+휠"),
                (Tool::Scroll, "↕ 넘기기", "위아래로 끌어 영상 넘기기 · 휠"),
                (Tool::Magnify, "🔎 돋보기", "누르고 있는 동안 그 부분을 크게 봅니다 (M)"),
                (Tool::Select, "↖ 선택", "측정/주석을 눌러 고르고, 끌어서 옮기고, Delete로 지웁니다 (S)"),
            ] {
                if ui.selectable_label(self.tool == t, label).on_hover_text(tip).clicked() {
                    self.set_tool(t);
                }
            }
            ui.separator();
            for t in [AnnTool::Line, AnnTool::Angle, AnnTool::Rect, AnnTool::Ellipse, AnnTool::Freehand, AnnTool::Arrow, AnnTool::Text, AnnTool::Point] {
                if ui.selectable_label(self.tool == Tool::Annot(t), t.label()).on_hover_text(t.tip()).clicked() {
                    self.set_tool(Tool::Annot(t));
                }
            }
            ui.menu_button(RichText::new("🗑 지우기").color(Color32::from_rgb(255, 170, 150)), |ui| {
                if ui.add_enabled(self.annots.has_selection(), egui::Button::new("선택 항목 지우기 (Delete)")).clicked() {
                    self.cmd_delete_selected();
                    ui.close_menu();
                }
                if ui.button("현재 영상 모두 지우기").clicked() {
                    self.cmd_delete_image();
                    ui.close_menu();
                }
                if ui.button("현재 시리즈 모두 지우기").clicked() {
                    self.cmd_delete_series();
                    ui.close_menu();
                }
                if ui.button("전체 지우기").clicked() {
                    self.cmd_delete_all();
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("되돌리기 (Ctrl+Z)").clicked() {
                    self.cmd_undo();
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("측정/주석 지우기 · 영상 위에서 오른쪽 클릭해도 됩니다");
            ui.separator();
            let a = self.active;
            if ui.button("자동").on_hover_text("자동 W/L (A)").clicked() {
                self.cmd_auto_wl();
            }
            egui::ComboBox::from_id_salt("presets").width(84.0).selected_text("프리셋").show_ui(ui, |ui| {
                if ui.button("파일에 저장된 값").clicked() {
                    self.views[a].wl = None;
                }
                if let Some(img) = self.current_image(a) {
                    for (c, w, e) in &img.window_explanations {
                        let label = if e.is_empty() { format!("파일: {w:.0} / {c:.0}") } else { format!("파일 {e}: {w:.0} / {c:.0}") };
                        if ui.button(label).clicked() {
                            self.views[a].wl = Some((*c, *w));
                        }
                    }
                }
                for (i, (name, c, w)) in PRESETS.iter().enumerate() {
                    if ui.button(format!("{} {name}  ({w:.0} / {c:.0})", i + 1)).clicked() {
                        self.views[a].wl = Some((*c, *w));
                    }
                }
            });
            if ui.selectable_label(self.views[a].invert, "반전").on_hover_text("흑백 반전 (I)").clicked() {
                self.views[a].invert = !self.views[a].invert;
            }
            if ui.button("↻").on_hover_text("90° 회전").clicked() {
                self.views[a].rotate = (self.views[a].rotate + 1) % 4;
            }
            if ui.button("⇔").on_hover_text("좌우 뒤집기").clicked() {
                self.views[a].flip_h = !self.views[a].flip_h;
            }
            if ui.button("⇕").on_hover_text("상하 뒤집기").clicked() {
                self.views[a].flip_v = !self.views[a].flip_v;
            }
            if ui.button("맞춤").on_hover_text("화면에 맞춤 (F)").clicked() {
                self.cmd_fit();
            }
            if ui.button("1:1").on_hover_text("실제 크기").clicked() {
                self.cmd_one_to_one(ctx);
            }
            if ui.button("⟲").on_hover_text("원래대로 (R)").clicked() {
                self.views[a].reset_view();
            }
            ui.separator();
            let playing = self.views[a].playing;
            if ui.selectable_label(playing, if playing { "⏸" } else { "▶" }).on_hover_text("연속 재생 (Space)").clicked() {
                self.views[a].playing = !playing;
            }
            ui.add(egui::DragValue::new(&mut self.cine_fps).range(1.0..=60.0).suffix(" fps").speed(0.2));
            ui.separator();
            ui.checkbox(&mut self.sync_scroll, "위치 동기화")
                .on_hover_text("같은 방향(예: Axial끼리)으로 찍은 다른 창만 같은 위치로 함께 넘깁니다");
            ui.checkbox(&mut self.show_refs, "참조선")
                .on_hover_text("선택된 창의 현재 영상 위치를 다른 방향 영상 위에 선으로 표시합니다");
            if ui.selectable_label(self.show_tags, "🏷 태그").clicked() {
                self.show_tags = !self.show_tags;
            }
            if self.analysis()
                && ui
                .selectable_label(self.show_quant, RichText::new("📊 분석 패널").color(Color32::from_rgb(140, 220, 160)))
                .on_hover_text("오른쪽 정량 분석 패널 열기/닫기 (Q): PDFF·R2*·HU 등 ROI 수치")
                .clicked()
            {
                self.show_quant = !self.show_quant;
            }
            let n_err = self.lib.problems.iter().filter(|p| p.kind == ProblemKind::Error).count();
            let label = if n_err > 0 {
                RichText::new(format!("⚠ 문제 {n_err}")).color(Color32::from_rgb(255, 120, 100))
            } else {
                RichText::new(format!("문제 ({})", self.lib.problems.len()))
            };
            if ui.selectable_label(self.show_problems, label).clicked() {
                self.show_problems = !self.show_problems;
            }
        });
    }

    fn series_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("환자 / 검사");
        if self.lib.patients.is_empty() {
            ui.add_space(8.0);
            ui.label("열린 영상이 없습니다.");
        }
        if self.lib.has_demo() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("파일이나 폴더를 이 창으로 끌어다 놓거나\n위의 [폴더 열기]를 누르세요.\n아래는 연습용 예시 영상입니다.")
                    .color(Color32::from_rgb(170, 190, 210)),
            );
        }
        ui.separator();
        let mut clicked: Option<SeriesRef> = None;
        let mut set_kind: Option<(SeriesRef, MapKind)> = None;
        let analysis_on = self.analysis();
        let mut want_thumbs: Vec<(String, ImgKey)> = Vec::new();
        let active_uid = self.views[self.active].series_uid.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (pi, p) in self.lib.patients.iter().enumerate() {
                let head = format!(
                    "{}  {}{}",
                    if p.name.is_empty() { "(이름 없음)" } else { &p.name },
                    p.id,
                    if p.sex.is_empty() { String::new() } else { format!("  {}", p.sex) }
                );
                egui::CollapsingHeader::new(RichText::new(head).strong()).id_salt(("pat", pi)).default_open(true).show(ui, |ui| {
                    for (si, s) in p.studies.iter().enumerate() {
                        let shead = format!("{}  {}", fmt_date(&s.date), if s.desc.is_empty() { "검사" } else { &s.desc });
                        egui::CollapsingHeader::new(shead).id_salt(("study", pi, si)).default_open(true).show(ui, |ui| {
                            for (ri, r) in s.series.iter().enumerate() {
                                let sel = active_uid.as_deref() == Some(r.uid.as_str());
                                // series that open as a colour map (PDFF, R2*, T2*) stand out in light orange
                                let is_map = analysis_on && r.kind.is_map();
                                let (fill, text, sub) = match (is_map, sel) {
                                    (true, false) => (Color32::from_rgb(255, 214, 168), Color32::from_rgb(45, 30, 15), Color32::from_rgb(110, 70, 30)),
                                    (true, true) => (Color32::from_rgb(244, 168, 92), Color32::from_rgb(30, 18, 5), Color32::from_rgb(80, 45, 10)),
                                    (false, true) => (Color32::from_rgb(38, 70, 110), Color32::from_gray(235), Color32::from_gray(170)),
                                    (false, false) => (Color32::from_rgb(36, 40, 47), Color32::from_gray(220), Color32::from_gray(150)),
                                };
                                let frame = egui::Frame::none()
                                    .fill(fill)
                                    .stroke(if sel { Stroke::new(2.0_f32, Color32::from_rgb(70, 150, 240)) } else { Stroke::NONE })
                                    .rounding(4.0)
                                    .inner_margin(4.0);
                                let resp = frame
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let size = Vec2::splat(56.0);
                                            if let Some(t) = self.thumbs.get(&r.uid) {
                                                let ts = t.size_vec2();
                                                let s = (56.0 / ts.x.max(ts.y)).min(1.0);
                                                ui.add_sized(size, egui::Image::new((t.id(), ts * s)));
                                            } else {
                                                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                                                ui.painter().rect_filled(rect, 3.0, Color32::from_rgb(20, 22, 26));
                                                if let Some(mid) = r.items.get(r.items.len() / 2) {
                                                    want_thumbs.push((r.uid.clone(), mid.key.clone()));
                                                }
                                            }
                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{}{}",
                                                            r.number.map(|n| format!("Se {n} ")).unwrap_or_default(),
                                                            r.modality
                                                        ))
                                                        .strong()
                                                        .color(text),
                                                    );
                                                    if is_map {
                                                        let badge = egui::Frame::none()
                                                            .fill(Color32::from_rgb(214, 96, 20))
                                                            .rounding(3.0)
                                                            .inner_margin(egui::Margin::symmetric(4.0, 0.0));
                                                        badge.show(ui, |ui| {
                                                            ui.label(RichText::new(format!("컬러 {}", r.kind.value_label())).small().strong().color(Color32::WHITE));
                                                        });
                                                    }
                                                });
                                                if !r.desc.is_empty() {
                                                    ui.label(RichText::new(&r.desc).small().color(text));
                                                }
                                                ui.label(RichText::new(format!("{}장", r.image_count())).small().color(sub));
                                            });
                                        });
                                    })
                                    .response;
                                let resp = ui.interact(resp.rect, egui::Id::new(("series", pi, si, ri)), Sense::click());
                                if resp.clicked() {
                                    clicked = Some(SeriesRef { patient: pi, study: si, series: ri });
                                }
                                let tip = format!(
                                    "{}\n영상 종류: {} (판별 근거: {}){}\n오른쪽 클릭: 영상 종류 직접 지정",
                                    if is_map {
                                        "누르면 선택된 화면 칸에 컬러 맵으로 표시합니다 (정량 분석 패널이 함께 열림)"
                                    } else {
                                        "누르면 선택된 화면 칸에 표시합니다"
                                    },
                                    r.kind.name(),
                                    r.kind_reason,
                                    if r.kind != r.kind_auto { " · 직접 지정함" } else { "" }
                                );
                                let this = SeriesRef { patient: pi, study: si, series: ri };
                                resp.clone().context_menu(|ui| {
                                    ui.label(RichText::new("영상 종류 지정").strong());
                                    ui.label(RichText::new(format!("자동 판별: {} ({})", r.kind_auto.name(), r.kind_reason)).small().weak());
                                    for k in quant::ALL_KINDS {
                                        if ui.radio(r.kind == *k, k.name()).clicked() {
                                            set_kind = Some((this, *k));
                                            ui.close_menu();
                                        }
                                    }
                                    if r.kind != r.kind_auto && ui.button("자동 판별로 되돌리기").clicked() {
                                        set_kind = Some((this, r.kind_auto));
                                        ui.close_menu();
                                    }
                                });
                                resp.on_hover_text(tip);
                                ui.add_space(3.0);
                            }
                        });
                    }
                });
            }
        });
        if let Some(r) = clicked {
            let a = self.active;
            self.assign(a, r);
        }
        if let Some((r, k)) = set_kind {
            let uid = self.lib.series(r).map(|s| s.uid.clone());
            if let Some(s) = self.lib.series_mut(r) {
                s.kind = k;
            }
            self.message = format!("시리즈 영상 종류를 '{}'(으)로 지정했습니다.", k.name());
            for vi in 0..self.views.len() {
                if self.views[vi].series_uid.is_some() && self.views[vi].series_uid == uid {
                    self.assign(vi, r);
                }
            }
        }
        // thumbnails: build the ones whose image is ready, ask for the rest
        for (uid, key) in want_thumbs.into_iter().take(6) {
            match self.dec.get(&key, false) {
                Entry::Ready(img) => {
                    if let Some(f) = img.frames.get(img.frames.len() / 2) {
                        let (c, w) = img.window.unwrap_or_else(|| render::auto_window(f));
                        let ci = render::thumbnail(f, c, w, img.monochrome1, 96);
                        let tex = ui.ctx().load_texture(format!("thumb-{uid}"), ci, TextureOptions::LINEAR);
                        self.thumbs.insert(uid, tex);
                    }
                }
                Entry::Failed(_) => {
                    let ci = ColorImage::new([8, 8], Color32::from_rgb(120, 40, 40));
                    let tex = ui.ctx().load_texture(format!("thumb-{uid}"), ci, TextureOptions::NEAREST);
                    self.thumbs.insert(uid, tex);
                }
                Entry::Loading => {}
            }
        }
    }

    fn problems_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("문제 목록");
            ui.label(format!(
                "읽은 영상 파일 {} · 실패 {} · DICOM 아님(건너뜀) {}",
                self.lib.ok_files, self.lib.failed_files, self.lib.skipped
            ));
            ui.checkbox(&mut self.errors_only, "오류만 보기");
            if ui.button("💾 보고서 저장...").clicked() {
                self.save_report();
            }
            if ui.button("목록 비우기").clicked() {
                self.lib.problems.clear();
            }
        });
        ui.label(
            RichText::new("원본 프로그램은 읽지 못한 파일을 대체 그림(default.dcm)으로 바꿔 보여줘서 원인을 알 수 없었습니다. 여기서는 파일마다 이유를 보여줍니다.")
                .small()
                .weak(),
        );
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("problems").striped(true).num_columns(3).show(ui, |ui| {
                for p in &self.lib.problems {
                    if self.errors_only && p.kind != ProblemKind::Error {
                        continue;
                    }
                    let (txt, col) = match p.kind {
                        ProblemKind::Error => ("오류", Color32::from_rgb(255, 110, 100)),
                        ProblemKind::Warning => ("주의", Color32::from_rgb(240, 200, 90)),
                        ProblemKind::Info => ("정보", Color32::from_rgb(150, 190, 230)),
                    };
                    ui.label(RichText::new(txt).color(col).strong());
                    ui.label(RichText::new(&p.path).small());
                    ui.label(&p.reason);
                    ui.end_row();
                }
            });
            if self.lib.problems.is_empty() {
                ui.label("문제가 없습니다.");
            }
        });
    }

    fn tags_window(&mut self, ctx: &egui::Context) {
        let img = self.current_image(self.active);
        let mut open = self.show_tags;
        egui::Window::new("DICOM 태그").open(&mut open).default_size([620.0, 520.0]).show(ctx, |ui| {
            let Some(img) = img else {
                ui.label("선택된 화면에 영상이 없습니다.");
                return;
            };
            ui.horizontal(|ui| {
                ui.label("찾기:");
                ui.text_edit_singleline(&mut self.tag_filter);
                ui.label(format!("전송 구문: {}", crate::dicom_load::ts_name(&img.transfer_syntax)));
            });
            if !img.notes.is_empty() {
                for n in &img.notes {
                    ui.label(RichText::new(format!("⚠ {n}")).color(Color32::from_rgb(240, 200, 90)));
                }
            }
            ui.separator();
            let f = self.tag_filter.to_lowercase();
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("tags").striped(true).num_columns(4).show(ui, |ui| {
                    for t in &img.tags {
                        if !f.is_empty()
                            && !t.name.to_lowercase().contains(&f)
                            && !t.tag.to_lowercase().contains(&f)
                            && !t.value.to_lowercase().contains(&f)
                        {
                            continue;
                        }
                        let indent = "    ".repeat(t.depth);
                        ui.label(RichText::new(format!("{indent}{}", t.tag)).monospace());
                        ui.label(RichText::new(&t.vr).monospace().weak());
                        ui.label(&t.name);
                        ui.label(&t.value);
                        ui.end_row();
                    }
                });
            });
        });
        self.show_tags = open;
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() || self.screenshot.is_some() {
            return;
        }
        let (del, undo, esc, open, save, fit, help, tool_key) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let tool_key = if cmd {
                None
            } else if i.key_pressed(Key::W) {
                Some(Tool::WindowLevel)
            } else if i.key_pressed(Key::P) {
                Some(Tool::Pan)
            } else if i.key_pressed(Key::Z) {
                Some(Tool::Zoom)
            } else if i.key_pressed(Key::M) {
                Some(Tool::Magnify)
            } else if i.key_pressed(Key::S) {
                Some(Tool::Select)
            } else if i.key_pressed(Key::L) {
                Some(Tool::Annot(AnnTool::Line))
            } else if i.key_pressed(Key::G) {
                Some(Tool::Annot(AnnTool::Angle))
            } else if i.key_pressed(Key::B) {
                Some(Tool::Annot(AnnTool::Rect))
            } else if i.key_pressed(Key::E) {
                Some(Tool::Annot(AnnTool::Ellipse))
            } else if i.key_pressed(Key::T) {
                Some(Tool::Annot(AnnTool::Text))
            } else if i.key_pressed(Key::D) {
                Some(Tool::Annot(AnnTool::Freehand))
            } else {
                None
            };
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                cmd && i.key_pressed(Key::Z),
                i.key_pressed(Key::Escape),
                cmd && i.key_pressed(Key::O),
                cmd && i.key_pressed(Key::S),
                !cmd && i.key_pressed(Key::F),
                i.key_pressed(Key::F1),
                tool_key,
            )
        });
        if self.analysis() && ctx.input(|i| !i.modifiers.command && i.key_pressed(Key::Q)) {
            self.show_quant = !self.show_quant;
        }
        if del {
            self.cmd_delete_selected();
        }
        if undo {
            self.cmd_undo();
        }
        if esc {
            for v in &mut self.views {
                v.draft = None;
            }
            self.annots.selected = None;
        }
        if open {
            self.cmd_open_files(ctx);
        }
        if save {
            self.cmd_export_view(ctx);
        }
        if fit {
            self.cmd_fit();
        }
        if help {
            self.show_help = true;
        }
        if let Some(t) = tool_key {
            self.set_tool(t);
        }
        let a = self.active;
        let (up, down, pgup, pgdn, home, end, inv, reset, auto, space, nums) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::PageDown),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                !i.modifiers.command && i.key_pressed(Key::I),
                !i.modifiers.command && i.key_pressed(Key::R),
                !i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Space),
                [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6].map(|k| i.key_pressed(k)),
            )
        });
        let before = self.views[a].index;
        if up {
            self.views[a].step(-1);
        }
        if down {
            self.views[a].step(1);
        }
        if pgup {
            self.views[a].step(-10);
        }
        if pgdn {
            self.views[a].step(10);
        }
        if home {
            self.views[a].index = 0;
        }
        if end {
            self.views[a].index = self.views[a].stack.len().saturating_sub(1);
        }
        if self.views[a].index != before {
            self.sync_from(a);
        }
        if inv {
            self.views[a].invert = !self.views[a].invert;
        }
        if reset {
            self.views[a].reset_view();
        }
        if auto {
            if let Some(img) = self.current_image(a) {
                let fi = self.views[a].current().map(|c| c.1).unwrap_or(0) as usize;
                if let Some(f) = img.frames.get(fi) {
                    self.views[a].wl = Some(render::auto_window_percentile(f));
                }
            }
        }
        if space {
            self.views[a].playing = !self.views[a].playing;
        }
        for (i, pressed) in nums.iter().enumerate() {
            if *pressed {
                if let Some((_, c, w)) = PRESETS.get(i) {
                    self.views[a].wl = Some((*c, *w));
                }
            }
        }
    }

    fn view_pane(&mut self, ui: &mut egui::Ui, vi: usize, rect: Rect) {
        let id = egui::Id::new(("view", vi));
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::BLACK);
        let is_active = vi == self.active;
        if resp.clicked() || resp.drag_started() || resp.secondary_clicked() {
            self.active = vi;
        }

        // cine
        let now = ui.input(|i| i.time);
        if self.views[vi].playing && self.views[vi].stack.len() > 1 {
            let dt = 1.0 / self.cine_fps.max(1.0) as f64;
            if now - self.views[vi].last_step >= dt {
                let v = &mut self.views[vi];
                v.index = (v.index + 1) % v.stack.len();
                v.last_step = now;
                self.sync_from(vi);
            }
            ui.ctx().request_repaint();
        }

        let Some((key, frame_no)) = self.views[vi].current().cloned() else {
            painter.text(rect.center(), Align2::CENTER_CENTER, "왼쪽 목록에서 시리즈를 고르세요", FontId::proportional(15.0), Color32::GRAY);
            draw_border(&painter, rect, is_active);
            return;
        };

        // prefetch neighbours
        let entry = self.dec.get(&key, true);
        for d in [1i64, -1, 2, -2, 3, 4] {
            let j = self.views[vi].index as i64 + d;
            if j >= 0 {
                if let Some((k, _)) = self.views[vi].stack.get(j as usize) {
                    if *k != key {
                        self.dec.get(k, false);
                    }
                }
            }
        }

        let img = match entry {
            Entry::Ready(img) => img,
            Entry::Loading => {
                // keep showing the previous picture while the next one loads (no flicker)
                if let (Some(tex), Some(_)) = (&self.views[vi].texture, &self.views[vi].last_image) {
                    let _ = tex;
                } else {
                    painter.text(rect.center(), Align2::CENTER_CENTER, "불러오는 중...", FontId::proportional(16.0), Color32::LIGHT_GRAY);
                }
                if let Some(prev) = self.views[vi].last_image.clone() {
                    self.draw_image(ui, vi, rect, &prev, &resp, false);
                }
                self.draw_overlay(&painter, vi, rect, None);
                draw_border(&painter, rect, is_active);
                self.scroll_input(ui, vi, &resp);
                return;
            }
            Entry::Failed(reason) => {
                self.views[vi].last_image = None;
                self.error_card(ui, vi, rect, &key, &reason);
                self.draw_overlay(&painter, vi, rect, None);
                draw_border(&painter, rect, is_active);
                self.scroll_input(ui, vi, &resp);
                return;
            }
        };
        self.views[vi].last_image = Some(img.clone());
        let fi = (frame_no as usize).min(img.frames.len().saturating_sub(1));
        let frame = &img.frames[fi];
        self.views[vi].last_rect = rect;
        self.views[vi].last_dims = (frame.width, frame.height);

        // quantitative map: colour range in display units (PDFF %, R2* 1/s ...)
        let kind = self.views[vi].kind;
        let color_mode = self.analysis() && self.views[vi].color_on && kind.is_map() && !img.is_color;
        let scale = self.views[vi].scale_override.unwrap_or_else(|| quant::detect_scale(kind, frame));
        self.views[vi].last_scale = scale;
        let unit = annot::ValueUnit { label: kind.value_label(), suffix: kind.unit(), scale };

        // window / level in effect
        let (mut c, mut w) = if color_mode {
            self.views[vi].wl.unwrap_or_else(|| {
                let (lo, hi) = kind.default_range();
                ((lo + hi) / 2.0, hi - lo)
            })
        } else {
            self.views[vi].wl.or(img.window).unwrap_or_else(|| {
                if img.is_color {
                    (127.5, 255.0)
                } else {
                    render::auto_window(frame)
                }
            })
        };
        let invert = self.views[vi].invert ^ img.monochrome1;
        let under_ready = color_mode && self.views[vi].fuse && self.underlay_ready(vi);
        let mask_ready = color_mode && self.r2_mask_active(vi);
        let extra = if color_mode {
            format!(
                "{:?}{scale}{}{}{}{}{}",
                self.views[vi].cmap,
                self.views[vi].fuse,
                self.views[vi].fuse_alpha,
                under_ready,
                mask_ready,
                self.r2_threshold(vi)
            )
        } else {
            String::new()
        };
        let sig = TexSig { key: key.clone(), frame: fi as u32, c: (c * 100.0) as i64, w: (w * 100.0) as i64, invert, extra };
        if self.views[vi].tex_sig.as_ref() != Some(&sig) || self.views[vi].texture.is_none() {
            let underlay = if under_ready { self.underlay_for(vi, frame) } else { None };
            let ci = if color_mode {
                let hide = if mask_ready { self.r2_hide_mask(vi, frame) } else { None };
                quant::render_map(
                    frame,
                    scale,
                    c - w / 2.0,
                    c + w / 2.0,
                    self.views[vi].cmap,
                    underlay.as_ref(),
                    self.views[vi].fuse_alpha,
                    hide.as_deref(),
                )
            } else {
                render::render(frame, c, w, invert)
            };
            match &mut self.views[vi].texture {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => self.views[vi].texture = Some(ui.ctx().load_texture(format!("view-{vi}"), ci, TextureOptions::LINEAR)),
            }
            self.views[vi].tex_sig = Some(sig);
        }

        let img_rect = self.draw_image(ui, vi, rect, &img, &resp, true);

        // --- mouse interaction ---
        let range = (frame.max - frame.min).max(1.0) as f64;
        let wl_speed = if color_mode {
            let (lo, hi) = kind.default_range();
            ((hi - lo) / 400.0).max(0.01)
        } else {
            (range / 1024.0).max(0.25)
        };
        let delta = resp.drag_delta();
        let primary = resp.dragged_by(PointerButton::Primary);
        let secondary = resp.dragged_by(PointerButton::Secondary);
        let middle = resp.dragged_by(PointerButton::Middle);
        if secondary || (primary && self.tool == Tool::WindowLevel) {
            w = (w + delta.x as f64 * wl_speed).max(1.0);
            c += delta.y as f64 * wl_speed;
            if delta != Vec2::ZERO {
                self.views[vi].wl = Some((c, w));
            }
        } else if middle || (primary && self.tool == Tool::Pan) {
            self.views[vi].pan += delta;
        } else if primary && self.tool == Tool::Zoom {
            let z = (self.views[vi].zoom * (1.0 - delta.y * 0.01)).clamp(0.05, 40.0);
            self.views[vi].zoom = z;
        } else if primary && self.tool == Tool::Scroll {
            self.views[vi].scroll_accum += delta.y;
            while self.views[vi].scroll_accum.abs() >= 8.0 {
                let s = self.views[vi].scroll_accum.signum();
                self.views[vi].step(s as i64);
                self.views[vi].scroll_accum -= s * 8.0;
                self.sync_from(vi);
            }
        }
        // measurements / annotations: draw, select, move
        let akey: AKey = (key.clone(), fi as u32);
        let scale_px = {
            let dw = if self.views[vi].rotate % 2 == 1 { frame.height } else { frame.width } as f32;
            (img_rect.width() / dw.max(1.0)).max(1e-3)
        };
        let tol = 8.0 / scale_px;
        let ptr_img = resp
            .interact_pointer_pos()
            .or(resp.hover_pos())
            .and_then(|p| self.screen_to_image(vi, img_rect, p, frame.width, frame.height));
        let ann_tool = match self.tool {
            Tool::Annot(t) => Some(t),
            _ => None,
        };
        let angle_pending = matches!(&self.views[vi].draft, Some(d) if d.waiting);
        if resp.clicked_by(PointerButton::Primary) || resp.secondary_clicked() {
            if let Some(p) = ptr_img {
                let primary_click = resp.clicked_by(PointerButton::Primary);
                if primary_click && angle_pending {
                    if let Some(d) = self.views[vi].draft.take() {
                        self.annots.add(akey.clone(), Shape::Angle(d.pts[0], d.pts[1], p));
                    }
                } else if let Some(id) = if self.show_annots { self.annots.hit(&akey, p, tol) } else { None } {
                    self.annots.selected = Some((akey.clone(), id));
                } else if primary_click {
                    match ann_tool {
                        Some(AnnTool::Text) => self.text_prompt = Some((akey.clone(), p, String::new())),
                        Some(AnnTool::Point) => {
                            self.annots.add(akey.clone(), Shape::Point(p));
                        }
                        _ => self.annots.selected = None,
                    }
                }
            }
        }
        if resp.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            let start = origin.and_then(|o| self.screen_to_image(vi, img_rect, o, frame.width, frame.height));
            if let (Some(start), Some(now)) = (start, ptr_img) {
                let hit = if self.show_annots { self.annots.hit(&akey, start, tol) } else { None };
                let movable = match hit {
                    Some(id) if self.tool == Tool::Select => Some(id),
                    Some(id) if ann_tool.is_some() && self.annots.is_selected(&akey, id) => Some(id),
                    _ => None,
                };
                if let (Some(id), false) = (movable, angle_pending) {
                    self.annots.selected = Some((akey.clone(), id));
                    self.annots.begin_move();
                    self.views[vi].moving = true;
                    self.views[vi].last_drag_img = Some(now);
                    self.annots.move_selected(now - start);
                } else if let Some(t) = ann_tool {
                    if !angle_pending && matches!(t, AnnTool::Line | AnnTool::Angle | AnnTool::Rect | AnnTool::Ellipse | AnnTool::Arrow | AnnTool::Freehand) {
                        self.views[vi].draft = Some(Draft { tool: t, pts: vec![start, now], waiting: false });
                    }
                }
            }
        }
        if resp.dragged_by(PointerButton::Primary) {
            if let Some(p) = ptr_img {
                if self.views[vi].moving {
                    if let Some(last) = self.views[vi].last_drag_img {
                        self.annots.move_selected(p - last);
                    }
                    self.views[vi].last_drag_img = Some(p);
                } else if let Some(d) = &mut self.views[vi].draft {
                    if d.tool == AnnTool::Freehand {
                        if d.pts.last().map(|l| (*l - p).length() * scale_px > 2.0).unwrap_or(true) {
                            d.pts.push(p);
                        }
                    } else if !d.waiting && d.pts.len() == 2 {
                        d.pts[1] = p;
                    }
                }
            }
        }
        if resp.drag_stopped() {
            if self.views[vi].moving {
                self.views[vi].moving = false;
                self.views[vi].last_drag_img = None;
            } else if let Some(mut d) = self.views[vi].draft.take() {
                if d.tool == AnnTool::Freehand {
                    if d.pts.len() >= 3 && annot::polygon_area(&d.pts) * (scale_px as f64).powi(2) > 20.0 {
                        self.annots.add(akey.clone(), Shape::Poly(d.pts));
                    }
                } else if d.waiting {
                    self.views[vi].draft = Some(d);
                } else if (d.pts[1] - d.pts[0]).length() * scale_px > 3.0 {
                    let (a, b) = (d.pts[0], d.pts[1]);
                    match d.tool {
                        AnnTool::Angle => {
                            d.waiting = true;
                            self.views[vi].draft = Some(d);
                            self.message = "각도: 세 번째 점을 클릭하세요 (Esc 취소)".into();
                        }
                        AnnTool::Line => {
                            self.annots.add(akey.clone(), Shape::Line(a, b));
                        }
                        AnnTool::Rect => {
                            self.annots.add(akey.clone(), Shape::Rect(a, b));
                        }
                        AnnTool::Ellipse => {
                            self.annots.add(akey.clone(), Shape::Ellipse(a, b));
                        }
                        AnnTool::Arrow => {
                            self.annots.add(akey.clone(), Shape::Arrow(a, b));
                        }
                        _ => {}
                    }
                }
            }
        }
        // zoom with ctrl+wheel / pinch
        if resp.hovered() {
            let zd = ui.input(|i| i.zoom_delta());
            if zd != 1.0 {
                self.views[vi].zoom = (self.views[vi].zoom * zd).clamp(0.05, 40.0);
            }
        }
        if resp.double_clicked() && matches!(self.tool, Tool::WindowLevel | Tool::Pan | Tool::Zoom | Tool::Scroll | Tool::Select) {
            // double click: this pane alone, or back to the grid
            if self.rows * self.cols > 1 {
                self.rows = 1;
                self.cols = 1;
                self.views.swap(0, vi);
                self.active = 0;
            }
        }
        self.scroll_input(ui, vi, &resp);

        // cross-reference lines: where the selected pane's image cuts this one
        if self.show_refs && vi != self.active {
            let a = self.active;
            let target = self.views[vi].geoms.get(self.views[vi].index).copied().flatten();
            let (fa, fb) = (&self.views[a].frame_of_ref, &self.views[vi].frame_of_ref);
            let same_space = fa.is_empty() || fb.is_empty() || fa == fb;
            if let (Some(tg), true) = (target, same_space) {
                let ag = &self.views[a].geoms;
                let cur = self.views[a].index;
                let mut lines: Vec<(usize, Color32, f32)> = Vec::new();
                if ag.len() > 1 {
                    let dim = Color32::from_rgba_unmultiplied(90, 160, 255, 150);
                    lines.push((0, dim, 1.0));
                    lines.push((ag.len() - 1, dim, 1.0));
                }
                lines.push((cur, Color32::from_rgb(255, 230, 60), 1.8));
                for (gi, col, width) in lines {
                    let Some(g) = ag.get(gi).copied().flatten() else { continue };
                    let Some(((x0, y0), (x1, y1))) = tg.intersect(&g) else { continue };
                    let pa = self.image_to_screen(vi, img_rect, Pos2::new(x0 as f32 + 0.5, y0 as f32 + 0.5), frame.width, frame.height);
                    let pb = self.image_to_screen(vi, img_rect, Pos2::new(x1 as f32 + 0.5, y1 as f32 + 0.5), frame.width, frame.height);
                    painter.line_segment([pa, pb], Stroke::new(width, col));
                    if gi == cur {
                        let label = format!("{}/{}", cur + 1, ag.len());
                        let left = if pa.x <= pb.x { pa } else { pb };
                        let at = Pos2::new(left.x.max(rect.left() + 4.0), left.y.clamp(rect.top() + 70.0, rect.bottom() - 70.0));
                        shadow_text(&painter, at + Vec2::new(4.0, -4.0), Align2::LEFT_BOTTOM, &label, 12.0, col);
                    }
                }
            }
        }

        // measurements / annotations
        if self.show_annots {
            let to_screen = |p: Pos2| self.image_to_screen(vi, img_rect, p, frame.width, frame.height);
            for a in self.annots.list(&akey) {
                let mut labels = annot::measure(&a.shape, frame, img.pixel_spacing, self.annots.cm, &unit);
                if let Some(l) = self.masked_roi_label(vi, &a.shape, frame, &unit) {
                    labels.insert(0, l);
                }
                annot::draw(&painter, &a.shape, self.annots.is_selected(&akey, a.id), &labels, &to_screen);
            }
            // ROIs drawn in other panes on the same plane (e.g. on the PDFF map) are shown here
            // too, with this image's value inside them
            if self.link_rois && self.analysis() {
                for (poly, label) in self.linked_rois(vi, frame, &unit) {
                    let pts: Vec<Pos2> = poly.iter().map(|p| to_screen(*p)).collect();
                    if pts.len() >= 3 {
                        let br = pts.iter().fold(pts[0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m });
                        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.6_f32, Color32::from_rgb(80, 230, 230))));
                        shadow_text(&painter, br + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, &label, 13.0, Color32::from_rgb(120, 240, 240));
                    }
                }
            }
            if let Some(d) = &self.views[vi].draft {
                let (a, b) = (d.pts[0], d.pts[1]);
                let preview = match d.tool {
                    AnnTool::Angle if d.waiting => ptr_img.map(|c| Shape::Angle(a, b, c)).unwrap_or(Shape::Line(a, b)),
                    AnnTool::Angle | AnnTool::Line => Shape::Line(a, b),
                    AnnTool::Rect => Shape::Rect(a, b),
                    AnnTool::Ellipse => Shape::Ellipse(a, b),
                    AnnTool::Freehand => Shape::Poly(d.pts.clone()),
                    _ => Shape::Arrow(a, b),
                };
                let labels = if d.tool == AnnTool::Freehand { vec![] } else { annot::measure(&preview, frame, img.pixel_spacing, self.annots.cm, &unit) };
                annot::draw(&painter, &preview, true, &labels, &to_screen);
            }
        }

        // magnifying glass
        if self.tool == Tool::Magnify && resp.is_pointer_button_down_on() {
            if let (Some(p), Some(tex)) = (resp.interact_pointer_pos().or(resp.hover_pos()), &self.views[vi].texture) {
                let size = 260.0;
                let factor = 2.5;
                let lens = Rect::from_center_size(p, Vec2::splat(size));
                let src = Rect::from_center_size(p, Vec2::splat(size / factor));
                let src_clip = src.intersect(img_rect);
                painter.rect_filled(lens, 4.0, Color32::BLACK);
                if src_clip.is_positive() {
                    let dst = Rect::from_min_max(
                        lens.min + (src_clip.min - src.min) * factor,
                        lens.min + (src_clip.max - src.min) * factor,
                    );
                    let mut mesh = Mesh::with_texture(tex.id());
                    let sc = [src_clip.left_top(), src_clip.right_top(), src_clip.right_bottom(), src_clip.left_bottom()];
                    let dc = [dst.left_top(), dst.right_top(), dst.right_bottom(), dst.left_bottom()];
                    for (s_pt, d_pt) in sc.iter().zip(dc.iter()) {
                        let dn = Pos2::new((s_pt.x - img_rect.min.x) / img_rect.width(), (s_pt.y - img_rect.min.y) / img_rect.height());
                        mesh.vertices.push(egui::epaint::Vertex { pos: *d_pt, uv: self.display_to_uv(vi, dn), color: Color32::WHITE });
                    }
                    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                    painter.add(egui::Shape::mesh(mesh));
                }
                painter.rect_stroke(lens, 4.0, Stroke::new(1.5_f32, Color32::from_rgb(120, 190, 255)));
                shadow_text(&painter, lens.left_top() + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, &format!("x{factor}"), 12.0, Color32::from_rgb(160, 210, 255));
            }
        }

        // right-click menu (a right-drag still changes W/L)
        let menu_resp = resp.clone();
        menu_resp.context_menu(|ui| {
            ui.set_min_width(220.0);
            if ui.add_enabled(self.annots.has_selection(), egui::Button::new("🗑 선택 항목 지우기    Delete")).clicked() {
                self.cmd_delete_selected();
                ui.close_menu();
            }
            if ui.button("이 영상의 측정/주석 모두 지우기").clicked() {
                let n = self.annots.clear_image(&akey);
                self.message = format!("현재 영상의 측정/주석 {n}개를 지웠습니다.");
                ui.close_menu();
            }
            if ui.button("이 시리즈의 측정/주석 모두 지우기").clicked() {
                let keys = self.series_akeys(vi);
                let n = self.annots.clear_keys(&keys);
                self.message = format!("현재 시리즈의 측정/주석 {n}개를 지웠습니다.");
                ui.close_menu();
            }
            if ui.button("모든 측정/주석 지우기").clicked() {
                self.cmd_delete_all();
                ui.close_menu();
            }
            if ui.button("↶ 되돌리기    Ctrl+Z").clicked() {
                self.cmd_undo();
                ui.close_menu();
            }
            if ui.add_enabled(self.annots.has_selection(), egui::Button::new("선택 항목을 시리즈 전체에 복사")).clicked() {
                let keys = self.series_akeys(vi);
                let n = self.annots.duplicate_selected(&keys);
                self.message = format!("선택한 측정/주석을 {n}장에 복사했습니다.");
                ui.close_menu();
            }
            ui.separator();
            if ui.button("자동 W/L").clicked() {
                self.cmd_auto_wl();
                ui.close_menu();
            }
            if ui.button("화면에 맞춤").clicked() {
                self.cmd_fit();
                ui.close_menu();
            }
            if ui.button("원래대로").clicked() {
                self.views[vi].reset_view();
                ui.close_menu();
            }
            if ui.button("🖼 이 화면을 그림으로 저장...").clicked() {
                ui.close_menu();
                let ctx = ui.ctx().clone();
                self.cmd_export_view(&ctx);
            }
        });

        // pixel value under the mouse
        let hover_val = resp.hover_pos().and_then(|p| {
            let ip = self.screen_to_image(vi, img_rect, p, frame.width, frame.height)?;
            let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
            if x < 0 || y < 0 || x >= frame.width as i64 || y >= frame.height as i64 {
                return None;
            }
            let i = y as usize * frame.width as usize + x as usize;
            Some(match &frame.pixels {
                Pixels::Mono(v) => {
                    if unit.label.is_empty() {
                        format!("({x}, {y})  값: {:.1}", v[i])
                    } else {
                        format!("({x}, {y})  {}: {}", unit.label, unit.fmt(v[i] as f64 * unit.scale))
                    }
                }
                Pixels::Rgb(v) => format!("({x}, {y})  RGB: {} {} {}", v[i * 3], v[i * 3 + 1], v[i * 3 + 2]),
            })
        });

        let (c2, w2) = if color_mode { (c, w) } else { self.views[vi].wl.or(img.window).unwrap_or((c, w)) };
        self.draw_overlay(&painter, vi, rect, Some((&img, c2, w2, hover_val)));
        if color_mode {
            draw_color_bar(&painter, rect, self.views[vi].cmap, c - w / 2.0, c + w / 2.0, kind);
        }
        if !img.notes.is_empty() {
            let badge = Rect::from_min_size(rect.center_top() + Vec2::new(-36.0, 4.0), Vec2::new(72.0, 20.0));
            painter.rect_filled(badge, 4.0, Color32::from_rgba_unmultiplied(120, 90, 10, 220));
            painter.text(badge.center(), Align2::CENTER_CENTER, "⚠ 주의", FontId::proportional(12.0), Color32::WHITE);
            let r = ui.interact(badge, egui::Id::new(("badge", vi)), Sense::hover());
            r.on_hover_text(img.notes.join("\n"));
        }
        draw_border(&painter, rect, is_active);
    }

    fn text_prompt_window(&mut self, ctx: &egui::Context) {
        let Some((k, p, mut txt)) = self.text_prompt.take() else { return };
        let mut keep = true;
        let mut commit = false;
        egui::Window::new("글자 넣기")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("영상에 표시할 글자를 쓰세요");
                let r = ui.add(egui::TextEdit::singleline(&mut txt).desired_width(260.0));
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
                ui.horizontal(|ui| {
                    if ui.button("확인").clicked() {
                        commit = true;
                    }
                    if ui.button("취소").clicked() {
                        keep = false;
                    }
                });
            });
        if commit {
            if !txt.trim().is_empty() {
                self.annots.add(k, Shape::Text(p, txt.trim().to_string()));
            }
        } else if keep {
            self.text_prompt = Some((k, p, txt));
        }
    }

    fn reg_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_reg;
        egui::Window::new("분석 지표와 허가·인증").open(&mut open).default_width(560.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                for (head, body) in REGULATORY_NOTES {
                    ui.label(RichText::new(*head).strong());
                    ui.label(RichText::new(*body).small());
                    ui.add_space(6.0);
                }
                ui.label(
                    RichText::new("이 안내는 일반적인 정보이며 법률 자문이 아닙니다. 정확한 품목·등급과 필요한 자료는 식품의약품안전처 또는 의료기기 인허가 전문가에게 확인하세요.")
                        .small()
                        .color(Color32::from_rgb(240, 200, 120)),
                );
            });
        });
        self.show_reg = open;
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        egui::Window::new("마우스 · 단축키 안내").open(&mut open).default_width(460.0).show(ctx, |ui| {
            egui::Grid::new("help").striped(true).num_columns(2).show(ui, |ui| {
                for (k, d) in [
                    ("마우스 휠", "영상 넘기기"),
                    ("Ctrl + 휠", "확대 / 축소"),
                    ("오른쪽 버튼 끌기", "밝기/대비 (W/L)"),
                    ("오른쪽 클릭", "지우기·되돌리기 등 메뉴"),
                    ("가운데 버튼 끌기", "영상 이동"),
                    ("더블클릭", "이 화면만 크게"),
                    ("↑ ↓ / PgUp PgDn / Home End", "영상 넘기기"),
                    ("W  P  Z  M", "W/L · 이동 · 확대 · 돋보기 도구"),
                    ("S", "선택 도구 (측정/주석 고르기·옮기기)"),
                    ("L  G  B  E  D  T", "길이 · 각도 · 사각형 · 타원 · 자유 ROI · 글자"),
                    ("Q", "정량 분석 패널 열기/닫기"),
                    ("Delete", "선택한 측정/주석 지우기"),
                    ("Ctrl + Z", "측정/주석 되돌리기"),
                    ("Esc", "그리기 취소 / 선택 해제"),
                    ("A  /  1~6", "자동 W/L  /  W/L 프리셋"),
                    ("I  R  F", "반전 · 원래대로 · 화면에 맞춤"),
                    ("Space", "연속 재생 / 정지"),
                    ("Ctrl + O  /  Ctrl + S", "파일 열기  /  현재 화면 그림 저장"),
                ] {
                    ui.label(RichText::new(k).strong());
                    ui.label(d);
                    ui.end_row();
                }
            });
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
        self.show_help = open;
    }

    // ---------------------------------------------------------------------------------------
    // Quantitative analysis: matching series, colour underlay, linked ROIs, side panel
    // ---------------------------------------------------------------------------------------

    /// The image of `kind` in the same study that lies on the same plane as pane `vi`'s current
    /// image (parallel, same frame of reference, within 2 mm). Prefers the same pixel grid.
    /// The analysis module is built in and switched on.
    fn analysis(&self) -> bool {
        ANALYSIS_BUILD && self.analysis_on
    }

    fn r2_threshold(&self, vi: usize) -> f64 {
        if self.r2_mask_thr > 0.0 {
            self.r2_mask_thr
        } else {
            quant::default_r2_mask_threshold(self.views[vi].field_strength.unwrap_or(1.5))
        }
    }

    /// R2* hiding applies to pane `vi`: PDFF map, option on, and a same-plane R2* image loaded.
    fn r2_mask_active(&self, vi: usize) -> bool {
        self.analysis() && self.r2_mask_on && self.views[vi].kind == MapKind::Pdff && self.partner_frame(vi, MapKind::R2Star).is_some()
    }

    /// true = hide, for every pixel of pane `vi`'s PDFF frame.
    fn r2_hide_mask(&self, vi: usize, frame: &Frame) -> Option<Vec<bool>> {
        let (w, h) = (frame.width, frame.height);
        let pts: Vec<Pos2> = (0..h).flat_map(|y| (0..w).map(move |x| Pos2::new(x as f32 + 0.5, y as f32 + 0.5))).collect();
        self.r2_keep(vi, &pts, frame).map(|(keep, _)| keep.into_iter().map(|k| !k).collect())
    }

    /// Which of `pts` (pixel centres of pane `a`'s image) are kept by the R2* hiding, and the
    /// threshold; None when hiding doesn't apply.
    fn r2_keep(&self, a: usize, pts: &[Pos2], own: &Frame) -> Option<(Vec<bool>, f64)> {
        if !self.r2_mask_active(a) {
            return None;
        }
        let thr = self.r2_threshold(a);
        let (r2, sc) = self.values_at(a, MapKind::R2Star, pts, own)?;
        Some((r2.into_iter().map(|x| !(x * sc > thr)).collect(), thr))
    }

    /// First line of an ROI label on a PDFF map while R2* hiding is on.
    fn masked_roi_label(&self, vi: usize, shape: &Shape, frame: &Frame, unit: &annot::ValueUnit) -> Option<String> {
        let poly = annot::polygon_of(shape)?;
        let pts = quant::raster(&poly, (frame.width, frame.height));
        let (keep, thr) = self.r2_keep(vi, &pts, frame)?;
        let Pixels::Mono(v) = &frame.pixels else { return None };
        let vals: Vec<f64> = pts
            .iter()
            .zip(keep.iter())
            .filter(|(_, k)| **k)
            .filter_map(|(p, _)| {
                let (x, y) = (p.x as usize, p.y as usize);
                v.get(y * frame.width as usize + x).map(|x| *x as f64)
            })
            .collect();
        let dropped = pts.len() - vals.len();
        Some(match quant::stats(&vals, unit.scale) {
            Some(st) => format!("가림 적용 {} {}  (R2*>{thr:.0} {dropped}픽셀 제외)", unit.label, unit.fmt(st.mean)),
            None => format!("가림 적용: 남은 픽셀 없음 (R2*>{thr:.0})"),
        })
    }

    fn partner(&self, vi: usize, kind: MapKind) -> Option<(ImgKey, u32, Geom)> {
        let v = &self.views[vi];
        let my = v.geoms.get(v.index).copied().flatten()?;
        let uid = v.series_uid.clone()?;
        let r = self.find_series(&uid)?;
        let study = self.lib.study(r)?;
        let mut best: Option<(f64, bool, ImgKey, u32, Geom)> = None;
        for s in &study.series {
            if s.kind != kind || s.uid == uid {
                continue;
            }
            let fr = s.frame_of_ref();
            if !fr.is_empty() && !v.frame_of_ref.is_empty() && fr != v.frame_of_ref {
                continue;
            }
            let stack = s.stack();
            for (i, g) in s.stack_geoms().into_iter().enumerate() {
                let Some(g) = g else { continue };
                if !g.parallel_to(&my) {
                    continue;
                }
                let d = quant::plane_distance(&my, &g);
                let same_grid = g.rows == my.rows && g.cols == my.cols;
                let better = match &best {
                    None => true,
                    Some((bd, bg, ..)) => d < bd - 0.05 || ((d - bd).abs() <= 0.05 && same_grid && !bg),
                };
                if better {
                    if let Some((k, f)) = stack.get(i) {
                        best = Some((d, same_grid, k.clone(), *f, g));
                    }
                }
            }
        }
        let (d, _, k, f, g) = best?;
        (d <= 2.0).then_some((k, f, g))
    }

    /// The partner image once decoded (asks the decoder for it otherwise).
    fn partner_frame(&self, vi: usize, kind: MapKind) -> Option<(Arc<Image>, usize, Geom)> {
        let (k, f, g) = self.partner(vi, kind)?;
        match self.dec.get(&k, false) {
            Entry::Ready(img) if !img.frames.is_empty() => {
                let fi = (f as usize).min(img.frames.len() - 1);
                Some((img, fi, g))
            }
            _ => None,
        }
    }

    fn underlay_ready(&self, vi: usize) -> bool {
        let water = self.partner_frame(vi, MapKind::Water).is_some();
        if water {
            let fat_exists = self.partner(vi, MapKind::Fat).is_some();
            return !fat_exists || self.partner_frame(vi, MapKind::Fat).is_some();
        }
        self.partner_frame(vi, MapKind::InPhase).is_some()
    }

    /// Anatomy under a colour map: water + fat (= total signal) of the same plane, resampled onto
    /// the map's pixel grid; air and noise (low total signal) get no colour.
    fn underlay_for(&self, vi: usize, frame: &Frame) -> Option<quant::Underlay> {
        let my = self.views[vi].geoms.get(self.views[vi].index).copied().flatten()?;
        let water = self.partner_frame(vi, MapKind::Water);
        let fat = if water.is_some() { self.partner_frame(vi, MapKind::Fat) } else { None };
        let base = water.or_else(|| self.partner_frame(vi, MapKind::InPhase))?;
        let sample = |img: &Image, fi: usize, g: &Geom, p: Pos2| -> f32 {
            let f = &img.frames[fi];
            let q = quant::map_point(p, &my, g);
            let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
            if x < 0 || y < 0 || x >= f.width as i64 || y >= f.height as i64 {
                return 0.0;
            }
            match &f.pixels {
                Pixels::Mono(v) => v[y as usize * f.width as usize + x as usize],
                Pixels::Rgb(_) => 0.0,
            }
        };
        let (w, h) = (frame.width, frame.height);
        let mut values = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let mut v = sample(&base.0, base.1, &base.2, p);
                if let Some(f) = &fat {
                    v += sample(&f.0, f.1, &f.2, p);
                }
                values.push(v);
            }
        }
        let mut s: Vec<f32> = values.iter().copied().step_by((values.len() / 20_000).max(1)).collect();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p99 = s.get((s.len() as f64 * 0.99) as usize).copied().unwrap_or(1.0).max(1.0);
        Some(quant::Underlay { values, center: p99 as f64 / 2.0, width: p99 as f64, mask_below: p99 * 0.06 })
    }

    /// ROIs drawn in other visible panes whose image lies on the same plane, mapped into pane
    /// `vi`'s pixel coordinates, each with this pane's value inside it.
    fn linked_rois(&self, vi: usize, frame: &Frame, unit: &annot::ValueUnit) -> Vec<(Vec<Pos2>, String)> {
        let mut out = Vec::new();
        let Some(my) = self.views[vi].geoms.get(self.views[vi].index).copied().flatten() else { return out };
        let mine = self.views[vi].current().cloned();
        for vj in 0..self.rows * self.cols {
            if vj == vi {
                continue;
            }
            let vw = &self.views[vj];
            let Some(gj) = vw.geoms.get(vw.index).copied().flatten() else { continue };
            let Some(kj) = vw.current().cloned() else { continue };
            if Some(&kj) == mine.as_ref() {
                continue;
            }
            if !vw.frame_of_ref.is_empty() && !self.views[vi].frame_of_ref.is_empty() && vw.frame_of_ref != self.views[vi].frame_of_ref {
                continue;
            }
            if !gj.parallel_to(&my) || quant::plane_distance(&gj, &my) > 2.0 {
                continue;
            }
            for (n, a) in self.annots.list(&kj).iter().enumerate() {
                let Some(poly) = annot::polygon_of(&a.shape) else { continue };
                let mapped: Vec<Pos2> = poly.iter().map(|p| quant::map_point(*p, &gj, &my)).collect();
                let vals = quant::sample_polygon(frame, &mapped, (frame.width, frame.height), &|p| p);
                let text = match quant::stats(&vals, unit.scale) {
                    Some(st) => {
                        let head = if unit.label.is_empty() { "평균" } else { unit.label };
                        format!("연동 ROI {} · {head} {}", n + 1, unit.fmt(st.mean))
                    }
                    None => format!("연동 ROI {}", n + 1),
                };
                out.push((mapped, text));
            }
        }
        out
    }

    /// Values of `kind` at the pixel centres `pts` of pane `a`'s image (NaN where unavailable).
    fn values_at(&self, a: usize, kind: MapKind, pts: &[Pos2], own: &Frame) -> Option<(Vec<f64>, f64)> {
        let sample = |f: &Frame, q: Pos2| -> f64 {
            let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
            if x < 0 || y < 0 || x >= f.width as i64 || y >= f.height as i64 {
                return f64::NAN;
            }
            match &f.pixels {
                Pixels::Mono(v) => v[y as usize * f.width as usize + x as usize] as f64,
                Pixels::Rgb(_) => f64::NAN,
            }
        };
        if kind == self.views[a].kind {
            let scale = self.views[a].last_scale;
            return Some((pts.iter().map(|p| sample(own, *p)).collect(), scale));
        }
        let my = self.views[a].geoms.get(self.views[a].index).copied().flatten()?;
        let (img, fi, g) = self.partner_frame(a, kind)?;
        let f = &img.frames[fi];
        let scale = quant::detect_scale(kind, f);
        Some((pts.iter().map(|p| sample(f, quant::map_point(*p, &my, &g))).collect(), scale))
    }

    fn metric_value(&self, a: usize, m: Metric, pts: &[Pos2], own: &Frame) -> Result<String, String> {
        let kind = self.views[a].kind;
        let finite = |v: Vec<f64>| -> Vec<f64> { v.into_iter().filter(|x| x.is_finite()).collect() };
        match m {
            Metric::Own => {
                let (v, sc) = self.values_at(a, kind, pts, own).ok_or("값 없음")?;
                if let Some((keep, thr)) = self.r2_keep(a, pts, own) {
                    let all = v.len();
                    let kept: Vec<f64> = v.into_iter().zip(keep).filter(|(x, k)| *k && x.is_finite()).map(|(x, _)| x).collect();
                    let dropped = all - kept.len();
                    let st = quant::stats(&kept, sc).ok_or("R2* 가림으로 남은 픽셀이 없습니다")?;
                    return Ok(format!("{}\nR2* > {thr:.0} 1/s 인 {dropped}픽셀 제외 (가림 적용)", fmt_stats(&st, kind.unit())));
                }
                quant::stats(&finite(v), sc).map(|s| fmt_stats(&s, kind.unit())).ok_or_else(|| "ROI가 영상 밖입니다".into())
            }
            Metric::MapOf(k) => {
                let (v, sc) = self.values_at(a, k, pts, own).ok_or_else(|| format!("같은 위치의 {} 없음 (또는 불러오는 중)", k.name()))?;
                let st = quant::stats(&finite(v), sc).ok_or("겹치는 부분 없음")?;
                let mut text = fmt_stats(&st, k.unit());
                if k == MapKind::R2Star {
                    // R2* is not a score: lower R2* = slower signal decay = more trustworthy PDFF
                    let b0 = self.views[a].field_strength.unwrap_or(1.5);
                    text += &format!("\n{}", quant::r2star_reliability(st.mean, b0));
                }
                Ok(text)
            }
            Metric::SignalFf => {
                let (w, _) = self.values_at(a, MapKind::Water, pts, own).ok_or("같은 위치의 Water 영상 없음")?;
                let (f, _) = self.values_at(a, MapKind::Fat, pts, own).ok_or("같은 위치의 Fat 영상 없음")?;
                let ff: Vec<f64> = w.iter().zip(f.iter()).filter(|(w, f)| w.is_finite() && f.is_finite() && **w + **f > 1.0).map(|(w, f)| f / (w + f) * 100.0).collect();
                quant::stats(&ff, 1.0).map(|s| fmt_stats(&s, "%")).ok_or_else(|| "신호가 너무 약함".into())
            }
            Metric::IoFf => {
                let (ip, _) = self.values_at(a, MapKind::InPhase, pts, own).ok_or("같은 위치의 In-phase 영상 없음")?;
                let (op, _) = self.values_at(a, MapKind::OutPhase, pts, own).ok_or("같은 위치의 Out-phase 영상 없음")?;
                let ff: Vec<f64> = ip.iter().zip(op.iter()).filter(|(i, o)| i.is_finite() && o.is_finite() && **i > 1.0).map(|(i, o)| (i - o) / (2.0 * i) * 100.0).collect();
                let st = quant::stats(&ff, 1.0).ok_or("신호가 너무 약함")?;
                let pdff_high = self
                    .values_at(a, MapKind::Pdff, pts, own)
                    .and_then(|(v, sc)| quant::stats(&finite(v), sc))
                    .map(|p| p.mean > 50.0)
                    .unwrap_or(false);
                let warn = if st.mean > 45.0 || pdff_high {
                    "  ⚠ 지방 50% 이상에서는 이 식이 맞지 않습니다 (PDFF를 쓰세요)"
                } else if st.mean < 0.0 || st.sd > 30.0 {
                    "  ⚠ 값이 불안정합니다 (위치 불일치·잡음·철 영향 가능)"
                } else {
                    ""
                };
                Ok(format!("{}{warn}", fmt_stats(&st, "%")))
            }
            Metric::Lic => {
                let b0 = self.views[a].field_strength.unwrap_or(0.0);
                if !(1.4..=1.6).contains(&b0) {
                    return Err(format!("1.5T 전용 식입니다 (이 영상 {b0:.1} T)"));
                }
                let (v, sc) = self.values_at(a, MapKind::R2Star, pts, own).ok_or("같은 위치의 R2* 영상 없음")?;
                let st = quant::stats(&finite(v), sc).ok_or("값 없음")?;
                Ok(format!("{:.2} mg Fe/g (건조 간 중량, R2* 평균 {:.1} 1/s 기준, Wood 2005)", quant::lic_from_r2star_15t(st.mean), st.mean))
            }
        }
    }

    fn quant_panel(&mut self, ui: &mut egui::Ui) {
        let a = self.active;
        ui.horizontal(|ui| {
            ui.heading("📊 정량 분석");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기 (Q)").clicked() {
                    self.show_quant = false;
                }
            });
        });
        let Some(img) = self.current_image(a) else {
            ui.label("선택된 화면에 영상이 없습니다.");
            return;
        };
        let Some((key, fno)) = self.views[a].current().cloned() else { return };
        let fi = (fno as usize).min(img.frames.len().saturating_sub(1));
        let frame = &img.frames[fi];
        let kind = self.views[a].kind;
        ui.label(RichText::new(self.views[a].title.clone()).strong());
        let b0 = self.views[a].field_strength.map(|b| format!(" · {b:.1} T")).unwrap_or_default();
        ui.label(format!("영상 종류: {}{b0}", kind.name()));
        if let Some(r) = self.views[a].series_uid.clone().and_then(|u| self.find_series(&u)) {
            if let Some(sr) = self.lib.series(r) {
                let how = if sr.kind != sr.kind_auto { "직접 지정 (자동: ".to_string() + sr.kind_auto.name() + ")" } else { format!("자동 판별 · {}", sr.kind_reason) };
                ui.label(RichText::new(how).small().weak()).on_hover_text("왼쪽 목록의 시리즈를 오른쪽 클릭하면 영상 종류를 직접 지정할 수 있습니다");
            }
        }

        // --- colour map settings
        if kind.is_map() {
            ui.separator();
            ui.label(RichText::new("컬러 맵").strong());
            let v = &mut self.views[a];
            ui.checkbox(&mut v.color_on, "컬러로 보기 (자동)");
            egui::ComboBox::from_id_salt("cmap").selected_text(v.cmap.name()).show_ui(ui, |ui| {
                for c in [Colormap::Rainbow, Colormap::Fire, Colormap::Gray] {
                    ui.selectable_value(&mut v.cmap, c, c.name());
                }
            });
            let (dlo, dhi) = kind.default_range();
            let (c, w) = v.wl.unwrap_or(((dlo + dhi) / 2.0, dhi - dlo));
            let (mut lo, mut hi) = (c - w / 2.0, c + w / 2.0);
            ui.horizontal(|ui| {
                ui.label("범위");
                let a1 = ui.add(egui::DragValue::new(&mut lo).speed(0.5).suffix(format!(" {}", kind.unit())));
                ui.label("–");
                let a2 = ui.add(egui::DragValue::new(&mut hi).speed(0.5).suffix(format!(" {}", kind.unit())));
                if (a1.changed() || a2.changed()) && hi > lo {
                    v.wl = Some(((lo + hi) / 2.0, hi - lo));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (name, l, h) in kind.range_presets() {
                    if ui.small_button(*name).clicked() {
                        v.wl = Some(((l + h) / 2.0, h - l));
                    }
                }
            });
            let auto = quant::detect_scale(kind, frame);
            ui.horizontal(|ui| {
                ui.label("저장값 배율");
                egui::ComboBox::from_id_salt("scale")
                    .selected_text(match v.scale_override {
                        None => format!("자동 (×{auto})"),
                        Some(s) => format!("×{s}"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut v.scale_override, None, format!("자동 (×{auto})"));
                        ui.selectable_value(&mut v.scale_override, Some(1.0), "×1 (퍼센트로 저장)");
                        ui.selectable_value(&mut v.scale_override, Some(0.1), "×0.1 (0–1000으로 저장)");
                        ui.selectable_value(&mut v.scale_override, Some(100.0), "×100 (0–1로 저장)");
                    });
            });
            ui.checkbox(&mut v.fuse, "Water 영상 위에 겹쳐 보기 (공기·잡음 숨김)");
            if v.fuse {
                ui.add(egui::Slider::new(&mut v.fuse_alpha, 0.2..=1.0).text("색 진하기"));
            }
            if self.views[a].fuse && self.partner(a, MapKind::Water).is_none() && self.partner(a, MapKind::InPhase).is_none() {
                ui.label(RichText::new("같은 위치의 Water 영상이 없어 맵만 표시합니다.").small().weak());
            }
        }

        if kind == MapKind::Pdff {
            ui.separator();
            ui.label(RichText::new("R2* 높은 곳 가리기").strong());
            let auto_thr = quant::default_r2_mask_threshold(self.views[a].field_strength.unwrap_or(1.5));
            let before = self.r2_mask_on;
            ui.checkbox(&mut self.r2_mask_on, "켜기 (모든 PDFF 영상에 처음부터 자동 적용)")
                .on_hover_text("같은 위치 R2* 영상에서 기준보다 높은 화소는 색을 빼고 회색 빗금으로 보이며, ROI 계산에서도 빠집니다");
            if before != self.r2_mask_on {
                audit(&format!("R2* 가림 {},,", if self.r2_mask_on { "켜기" } else { "끄기" }));
            }
            ui.horizontal(|ui| {
                ui.label("기준");
                let mut auto = self.r2_mask_thr <= 0.0;
                if ui.checkbox(&mut auto, format!("자동 ({auto_thr:.0} 1/s)")).changed() {
                    self.r2_mask_thr = if auto { 0.0 } else { auto_thr };
                }
                if !auto {
                    ui.add(egui::DragValue::new(&mut self.r2_mask_thr).range(20.0..=1000.0).speed(1.0).suffix(" 1/s"));
                }
            });
            if self.r2_mask_on && self.partner(a, MapKind::R2Star).is_none() {
                ui.label(RichText::new("같은 위치의 R2* 영상이 없어 가림을 적용할 수 없습니다.").small().color(Color32::from_rgb(240, 200, 120)));
            }
            ui.label(RichText::new("가린 부분은 지워지지 않습니다. 끄면 바로 다시 보입니다.").small().weak());
        }

        // --- metrics the physician can choose
        ui.separator();
        ui.label(RichText::new("추천 지표 (주치의 선택)").strong());
        ui.label(RichText::new("★ 이 영상에 추천 · 체크를 끄면 결과에서 숨깁니다").small().weak());
        ui.checkbox(&mut self.basic_only, "기본 측정만 표시 (새로 계산한 분석 지표 숨김)")
            .on_hover_text("허가·인증 범위를 보수적으로 지킬 때: 장비가 만든 영상 값의 ROI 평균 등 기본 측정만 보입니다");
        let metrics = metric_list(kind);
        for (m, name, rec) in &metrics {
            let derived = is_derived(*m);
            let mut on = !self.metric_off.contains(&(kind, *name));
            let label = if *rec { format!("★ {name}") } else { format!("   {name}") };
            ui.horizontal(|ui| {
                let r = ui.add_enabled(!(derived && self.basic_only), egui::Checkbox::new(&mut on, label));
                if r.changed() {
                    if on {
                        self.metric_off.remove(&(kind, *name));
                    } else {
                        self.metric_off.insert((kind, *name));
                    }
                }
                category_tag(ui, *m);
            });
        }
        if ui.small_button("ⓘ 이 지표들과 허가·인증의 관계").clicked() {
            self.show_reg = true;
        }

        // --- ROI results
        ui.separator();
        ui.label(RichText::new("ROI 결과").strong());
        let akey: AKey = (key.clone(), fi as u32);
        let rois: Vec<Vec<Pos2>> = self.annots.list(&akey).iter().filter_map(|x| annot::polygon_of(&x.shape)).collect();
        let mut report = String::new();
        if rois.is_empty() {
            ui.label("이 영상에 ROI가 없습니다. 아래 도구로 영역을 그리면 바로 값이 나옵니다.");
            ui.horizontal(|ui| {
                for t in [AnnTool::Ellipse, AnnTool::Rect, AnnTool::Freehand] {
                    if ui.button(t.label()).clicked() {
                        self.set_tool(Tool::Annot(t));
                    }
                }
            });
        }
        let spacing = img.pixel_spacing;
        for (i, poly) in rois.iter().enumerate() {
            let pts = quant::raster(poly, (frame.width, frame.height));
            let area = annot::polygon_area(poly) * spacing.map(|(r, c)| r * c).unwrap_or(1.0);
            let area_txt = if spacing.is_some() { format!("{area:.1} mm²") } else { format!("{area:.0} 픽셀²") };
            report += &format!("ROI {} (면적 {area_txt}, {} 픽셀)\n", i + 1, pts.len());
            egui::CollapsingHeader::new(RichText::new(format!("ROI {} · 면적 {area_txt}", i + 1)).color(annot::COLOR))
                .id_salt(("roi", i))
                .default_open(true)
                .show(ui, |ui| {
                    for (m, name, rec) in &metrics {
                        if self.metric_off.contains(&(kind, *name)) || (self.basic_only && is_derived(*m)) {
                            continue;
                        }
                        let res = self.metric_value(a, *m, &pts, frame);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}{name}", if *rec { "★ " } else { "" })).small().color(Color32::from_rgb(170, 200, 230)));
                            category_tag(ui, *m);
                        });
                        match &res {
                            Ok(t) => {
                                ui.label(RichText::new(t).strong());
                                report += &format!("  {name}{}: {t}\n", if is_derived(*m) { " [분석·연구용]" } else { "" });
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).weak());
                            }
                        }
                    }
                });
        }
        if !rois.is_empty() {
            ui.horizontal(|ui| {
                if ui.button("📋 결과 복사").clicked() {
                    let head = format!(
                        "{} / {}\n※ [분석·연구용] 표시 지표는 이 프로그램이 새로 계산한 값으로, 허가받은 진단 기능이 아닙니다.\n",
                        self.views[a].title,
                        kind.name()
                    );
                    ui.ctx().copy_text(format!("{head}{report}"));
                    self.message = "ROI 결과를 복사했습니다.".into();
                    audit("ROI 결과 복사,,");
                }
                if ui.button("💾 CSV 저장...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().set_file_name("roi-결과.csv").add_filter("CSV", &["csv"]).save_file() {
                        let mut csv = String::from("\u{feff}series,image,roi,metric,category,value\n");
                        for (i, poly) in rois.iter().enumerate() {
                            let pts = quant::raster(poly, (frame.width, frame.height));
                            for (m, name, _) in &metrics {
                                if self.metric_off.contains(&(kind, *name)) || (self.basic_only && is_derived(*m)) {
                                    continue;
                                }
                                if let Ok(t) = self.metric_value(a, *m, &pts, frame) {
                                    let cat = if is_derived(*m) { "분석·연구용" } else { "기본 측정" };
                                    csv += &format!("\"{}\",\"{}\",{},\"{name}\",\"{cat}\",\"{t}\"\n", self.views[a].title, key.label(), i + 1);
                                }
                            }
                        }
                        self.message = match std::fs::write(&path, csv) {
                            Ok(_) => format!("ROI 결과를 저장했습니다: {}", path.display()),
                            Err(e) => format!("저장하지 못했습니다: {e}"),
                        };
                        audit(&format!("ROI 결과 저장,{},", path.display()));
                    }
                }
            });
        }

        // --- guidance
        ui.separator();
        egui::CollapsingHeader::new(RichText::new("해석 도움말").strong()).default_open(true).show(ui, |ui| {
            for g in quant::guidance(kind) {
                ui.label(RichText::new(format!("• {g}")).small());
                ui.add_space(2.0);
            }
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new("자동 계산값은 진단 보조용 참고치입니다. 측정 위치와 지표 선택, 최종 판단은 주치의가 합니다.")
                .small()
                .color(Color32::from_rgb(240, 200, 120)),
        );
    }

    fn scroll_input(&mut self, ui: &egui::Ui, vi: usize, resp: &egui::Response) {
        if !resp.hovered() || self.screenshot.is_some() {
            return;
        }
        let (dy, ctrl) = ui.input(|i| (i.raw_scroll_delta.y, i.modifiers.ctrl));
        if ctrl || dy == 0.0 {
            return;
        }
        self.active = vi;
        let v = &mut self.views[vi];
        v.scroll_accum += dy;
        let mut moved = false;
        while v.scroll_accum.abs() >= 20.0 {
            let s = -v.scroll_accum.signum();
            v.step(s as i64);
            v.scroll_accum += s * 20.0;
            moved = true;
        }
        if moved {
            self.sync_from(vi);
        }
    }

    /// Draws the texture for view `vi`, returns the screen rect of the displayed image.
    fn draw_image(&self, ui: &egui::Ui, vi: usize, rect: Rect, img: &Image, _resp: &egui::Response, _fresh: bool) -> Rect {
        let v = &self.views[vi];
        let Some(tex) = &v.texture else { return rect };
        let fi = v.current().map(|c| c.1 as usize).unwrap_or(0).min(img.frames.len().saturating_sub(1));
        let f = &img.frames[fi];
        let disp = self.display_rect(vi, rect, f.width, f.height);
        let painter = ui.painter_at(rect);
        let corners = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
        let mut mesh = Mesh::with_texture(tex.id());
        for d in corners {
            let pos = Pos2::new(disp.min.x + d.x * disp.width(), disp.min.y + d.y * disp.height());
            let uv = self.display_to_uv(vi, d);
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
        disp
    }

    fn display_rect(&self, vi: usize, rect: Rect, w: u32, h: u32) -> Rect {
        let v = &self.views[vi];
        let (dw, dh) = if v.rotate % 2 == 1 { (h as f32, w as f32) } else { (w as f32, h as f32) };
        let fit = (rect.width() / dw).min(rect.height() / dh) * v.zoom;
        Rect::from_center_size(rect.center() + v.pan, Vec2::new(dw * fit, dh * fit))
    }

    /// Display-normalised position -> image-normalised (u, v).
    fn display_to_uv(&self, vi: usize, d: Pos2) -> Pos2 {
        let v = &self.views[vi];
        let mut s = d.x;
        let mut t = d.y;
        if v.flip_h {
            s = 1.0 - s;
        }
        if v.flip_v {
            t = 1.0 - t;
        }
        match v.rotate % 4 {
            1 => Pos2::new(t, 1.0 - s),
            2 => Pos2::new(1.0 - s, 1.0 - t),
            3 => Pos2::new(1.0 - t, s),
            _ => Pos2::new(s, t),
        }
    }

    fn uv_to_display(&self, vi: usize, uv: Pos2) -> Pos2 {
        let v = &self.views[vi];
        let (u, w) = (uv.x, uv.y);
        let (mut s, mut t) = match v.rotate % 4 {
            1 => (1.0 - w, u),
            2 => (1.0 - u, 1.0 - w),
            3 => (w, 1.0 - u),
            _ => (u, w),
        };
        if v.flip_h {
            s = 1.0 - s;
        }
        if v.flip_v {
            t = 1.0 - t;
        }
        Pos2::new(s, t)
    }

    fn screen_to_image(&self, vi: usize, disp: Rect, p: Pos2, w: u32, h: u32) -> Option<Pos2> {
        if disp.width() <= 0.0 || disp.height() <= 0.0 {
            return None;
        }
        let d = Pos2::new((p.x - disp.min.x) / disp.width(), (p.y - disp.min.y) / disp.height());
        let uv = self.display_to_uv(vi, d);
        Some(Pos2::new(uv.x * w as f32, uv.y * h as f32))
    }

    fn image_to_screen(&self, vi: usize, disp: Rect, ip: Pos2, w: u32, h: u32) -> Pos2 {
        let uv = Pos2::new(ip.x / w.max(1) as f32, ip.y / h.max(1) as f32);
        let d = self.uv_to_display(vi, uv);
        Pos2::new(disp.min.x + d.x * disp.width(), disp.min.y + d.y * disp.height())
    }

    fn error_card(&mut self, ui: &mut egui::Ui, vi: usize, rect: Rect, key: &ImgKey, reason: &str) {
        let card = Rect::from_center_size(rect.center(), Vec2::new((rect.width() - 40.0).clamp(200.0, 560.0), 190.0_f32.min(rect.height() - 20.0)));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(card));
        egui::Frame::none()
            .fill(Color32::from_rgb(58, 24, 24))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(200, 80, 70)))
            .rounding(6.0)
            .inner_margin(12.0)
            .show(&mut child, |ui| {
                ui.set_width(card.width() - 24.0);
                ui.label(RichText::new("⚠ 이 영상을 열 수 없습니다").size(17.0).strong().color(Color32::from_rgb(255, 160, 150)));
                ui.add_space(4.0);
                ui.label(RichText::new(reason).color(Color32::WHITE));
                ui.add_space(4.0);
                ui.label(RichText::new(key.label()).small().weak());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("다시 시도").clicked() {
                        self.dec.forget(key);
                        self.views[vi].tex_sig = None;
                    }
                    if ui.button("다음 영상 ▶").clicked() {
                        self.views[vi].step(1);
                    }
                    if ui.button("문제 목록").clicked() {
                        self.show_problems = true;
                    }
                });
            });
    }

    fn draw_overlay(&self, painter: &egui::Painter, vi: usize, rect: Rect, info: Option<(&Image, f64, f64, Option<String>)>) {
        if !self.show_overlay {
            return;
        }
        let v = &self.views[vi];
        let col = Color32::from_rgb(230, 230, 210);
        let size = 13.0;
        let pad = 8.0;
        let uid = v.series_uid.clone().unwrap_or_default();
        let sref = self.find_series(&uid);
        let patient = sref.and_then(|r| self.lib.patient(r));
        let study = sref.and_then(|r| self.lib.study(r));
        let mut tl = Vec::new();
        if let Some(p) = patient {
            tl.push(if p.name.is_empty() { "(이름 없음)".to_string() } else { p.name.clone() });
            tl.push(p.id.clone());
            let ext = format!("{} {}", fmt_date(&p.birth), p.sex).trim().to_string();
            if !ext.is_empty() {
                tl.push(ext);
            }
        }
        let mut tr = Vec::new();
        if let Some(s) = study {
            if !s.desc.is_empty() {
                tr.push(s.desc.clone());
            }
            let dt = format!("{} {}", fmt_date(&s.date), fmt_time(&s.time)).trim().to_string();
            if !dt.is_empty() {
                tr.push(dt);
            }
        }
        if !v.title.is_empty() {
            tr.push(v.title.clone());
        }
        let mut bl = Vec::new();
        let mut br = Vec::new();
        if let Some((img, c, w, hover)) = info {
            // same layout as the original's "W/L : %6d / %6d" status text (0x6cfaf2)
            if self.analysis() && v.color_on && v.kind.is_map() && !img.is_color {
                bl.push(format!("{} 범위 : {:.0} – {:.0} {}", v.kind.value_label(), c - w / 2.0, c + w / 2.0, v.kind.unit()));
            } else {
                bl.push(format!("W/L : {:6} / {:6}", w.round() as i64, c.round() as i64));
            }
            bl.push(format!("확대 : {:.0}%", v.zoom * 100.0));
            if let Some(h) = hover {
                bl.push(h);
            }
            let fi = v.current().map(|c| c.1).unwrap_or(0);
            if img.frames.len() > 1 {
                br.push(format!("프레임 {}/{}", fi + 1, img.frames.len()));
            }
            if let Some(l) = img.slice_location {
                br.push(format!("위치 : {l:.1} mm"));
            }
            if let Some(t) = img.slice_thickness {
                br.push(format!("두께 : {t:.1} mm"));
            }
            if let Some(f) = img.frames.get(fi as usize) {
                br.push(format!("{} x {}", f.width, f.height));
            }
        }
        if !v.stack.is_empty() {
            br.push(format!("영상 : {} / {}", v.index + 1, v.stack.len()));
        }
        if v.invert {
            bl.push("반전".into());
        }
        if self.analysis() && v.color_on && v.kind == MapKind::Pdff && self.r2_mask_on {
            bl.push(format!("R2* > {:.0} 1/s 가림 (회색 빗금)", self.r2_threshold(vi)));
        }
        for (i, t) in tl.iter().enumerate() {
            shadow_text(painter, rect.left_top() + Vec2::new(pad, pad + i as f32 * 17.0), Align2::LEFT_TOP, t, size, col);
        }
        for (i, t) in tr.iter().enumerate() {
            shadow_text(painter, rect.right_top() + Vec2::new(-pad, pad + i as f32 * 17.0), Align2::RIGHT_TOP, t, size, col);
        }
        for (i, t) in bl.iter().rev().enumerate() {
            shadow_text(painter, rect.left_bottom() + Vec2::new(pad, -pad - i as f32 * 17.0), Align2::LEFT_BOTTOM, t, size, col);
        }
        for (i, t) in br.iter().rev().enumerate() {
            shadow_text(painter, rect.right_bottom() + Vec2::new(-pad, -pad - i as f32 * 17.0), Align2::RIGHT_BOTTOM, t, size, col);
        }
        // scroll position bar on the right edge
        if v.stack.len() > 1 {
            let h = rect.height() - 60.0;
            let x = rect.right() - 4.0;
            let y0 = rect.top() + 30.0;
            painter.line_segment([Pos2::new(x, y0), Pos2::new(x, y0 + h)], Stroke::new(2.0_f32, Color32::from_gray(60)));
            let y = y0 + h * v.index as f32 / (v.stack.len() - 1) as f32;
            painter.line_segment([Pos2::new(x, y - 6.0), Pos2::new(x, y + 6.0)], Stroke::new(4.0_f32, Color32::from_rgb(120, 170, 230)));
        }
    }
}

/// The original stores received images under `ImagePath=` in `PacsPlus.ini` ([Local] section).
fn pacsplus_image_dir() -> Option<PathBuf> {
    let ini = std::path::Path::new("C:\\PACSPLUS\\PPW 5.1\\PacsPlus.ini");
    let bytes = std::fs::read(ini).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let dir = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("ImagePath="))
        .map(|s| PathBuf::from(s.trim()))
        .unwrap_or_else(|| PathBuf::from("C:\\PACSPLUS\\PPW 5.1\\Image"));
    dir.is_dir().then_some(dir)
}

/// Vertical colour scale on the right edge of a pane.
fn draw_color_bar(p: &egui::Painter, rect: Rect, cmap: Colormap, lo: f64, hi: f64, kind: MapKind) {
    let h = (rect.height() * 0.45).clamp(80.0, 260.0);
    let bar = Rect::from_min_size(Pos2::new(rect.right() - 30.0, rect.center().y - h / 2.0), Vec2::new(14.0, h));
    let steps = 64;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let y0 = bar.bottom() - t0 * h;
        let y1 = bar.bottom() - (i + 1) as f32 / steps as f32 * h;
        p.rect_filled(Rect::from_min_max(Pos2::new(bar.left(), y1), Pos2::new(bar.right(), y0 + 0.5)), 0.0, cmap.color(t0 + 0.5 / steps as f32));
    }
    p.rect_stroke(bar, 0.0, Stroke::new(1.0_f32, Color32::from_gray(200)));
    let col = Color32::from_rgb(230, 230, 210);
    for (t, v) in [(1.0f32, hi), (0.5, (lo + hi) / 2.0), (0.0, lo)] {
        let y = bar.bottom() - t * h;
        shadow_text(p, Pos2::new(bar.left() - 4.0, y), Align2::RIGHT_CENTER, &format!("{v:.0}"), 12.0, col);
    }
    shadow_text(p, Pos2::new(bar.center().x, bar.top() - 6.0), Align2::CENTER_BOTTOM, &format!("{} {}", kind.value_label(), kind.unit()), 12.0, col);
}

/// Access log (who looked at what, and what was exported), kept for audit:
/// %LOCALAPPDATA%\DicomViewer\audit-log.csv  (UTC time, Windows user, action, details).
pub fn audit(line: &str) {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("DicomViewer");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("audit-log.csv");
    let new = !path.exists();
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    let ts = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60);
    let user = std::env::var("USERNAME").unwrap_or_default();
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        if new {
            let _ = f.write_all("\u{feff}time_utc,user,action,detail1,detail2\n".as_bytes());
        }
        let _ = f.write_all(format!("{ts},{user},{line}\n").as_bytes());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Metric {
    /// this image's own value (PDFF, R2*, HU, signal)
    Own,
    /// the value of another map at the same place (e.g. R2* inside an ROI drawn on PDFF)
    MapOf(MapKind),
    /// fat / (water + fat) x 100 from the water and fat images
    SignalFf,
    /// (in - out) / (2 in) x 100 from in- and out-of-phase images
    IoFf,
    /// liver iron concentration from R2* (1.5 T only)
    Lic,
}

/// Metrics offered for each kind of image: (metric, name, recommended).
fn metric_list(kind: MapKind) -> Vec<(Metric, &'static str, bool)> {
    match kind {
        MapKind::Pdff => vec![
            (Metric::Own, "PDFF (지방분율)", true),
            (Metric::MapOf(MapKind::R2Star), "같은 ROI의 R2* (낮을수록 PDFF 신뢰도 높음)", true),
            (Metric::SignalFf, "Water/Fat 재계산 지방분율 (품질 확인)", false),
            (Metric::IoFf, "In/Out-phase 지방분율", false),
        ],
        MapKind::R2Star => vec![
            (Metric::Own, "R2*", true),
            (Metric::Lic, "간 철 농도 추정 LIC (1.5T 식)", true),
            (Metric::MapOf(MapKind::Pdff), "같은 ROI의 PDFF", true),
        ],
        MapKind::T2Star => vec![(Metric::Own, "T2*", true), (Metric::MapOf(MapKind::Pdff), "같은 ROI의 PDFF", false)],
        MapKind::T1Map => vec![(Metric::Own, "T1 (ms)", true)],
        MapKind::T2Map => vec![(Metric::Own, "T2 (ms)", true)],
        MapKind::Adc => vec![(Metric::Own, "ADC (×10^-3 mm²/s)", true)],
        MapKind::Water | MapKind::Fat => vec![
            (Metric::SignalFf, "신호 지방분율 F/(W+F)", true),
            (Metric::MapOf(MapKind::Pdff), "같은 위치 PDFF 맵", true),
            (Metric::IoFf, "In/Out-phase 지방분율", false),
            (Metric::Own, "신호 평균 (상대값)", false),
        ],
        MapKind::InPhase | MapKind::OutPhase => vec![
            (Metric::IoFf, "In/Out-phase 지방분율 (IP−OP)/(2·IP)", true),
            (Metric::SignalFf, "Water/Fat 신호 지방분율", false),
            (Metric::MapOf(MapKind::Pdff), "같은 위치 PDFF 맵", true),
            (Metric::Own, "신호 평균 (상대값)", false),
        ],
        MapKind::Ct => vec![(Metric::Own, "CT 값 (HU)", true)],
        MapKind::Other => vec![(Metric::Own, "신호 평균 (상대값)", true), (Metric::MapOf(MapKind::Pdff), "같은 위치 PDFF 맵", false)],
    }
}

/// Newly calculated indices (not just the scanner's own pixel values read inside an ROI).
fn is_derived(m: Metric) -> bool {
    matches!(m, Metric::SignalFf | Metric::IoFf | Metric::Lic)
}

fn category_tag(ui: &mut egui::Ui, m: Metric) {
    if is_derived(m) {
        ui.label(RichText::new("분석·연구용").small().color(Color32::from_rgb(255, 170, 90)))
            .on_hover_text("이 프로그램이 다른 영상들로 새로 계산한 지표입니다. 진단에 쓰려면 별도의 허가·검증이 필요할 수 있습니다.");
    } else {
        ui.label(RichText::new("기본 측정").small().color(Color32::from_rgb(130, 200, 140)))
            .on_hover_text("장비(MRI·CT)가 만든 영상 값을 ROI 안에서 평균·표준편차로 읽은 것입니다. 일반 PACS의 ROI 측정과 같은 종류입니다.");
    }
}

/// What the panel's indices mean for medical device approval in Korea (general information).
const REGULATORY_NOTES: &[(&str, &str)] = &[
    (
        "1. PACS 자체가 의료기기입니다",
        "국내에서 진료에 쓰는 PACS(영상 저장·전송·표시 소프트웨어)는 의료기기로 관리되어, 병원에서 진단용으로 쓰려면 식약처 허가·인증을 받은 제품이어야 합니다. 이 프로그램은 아직 허가·인증을 받지 않았으므로 지금은 연구·검토용으로만 쓰는 것이 안전합니다.",
    ),
    (
        "2. '기본 측정' 지표 (초록색 표시)",
        "PDFF·R2*·HU처럼 장비(MRI·CT)가 이미 만든 영상 값을 ROI 안에서 평균·표준편차·중앙값으로 읽는 것은 일반 PACS의 ROI 측정 기능과 같은 종류입니다. 원래 값은 MRI 장비(IDEAL IQ)가 계산한 것이고, 뷰어는 읽어서 보여줄 뿐입니다. 다른 시리즈의 같은 위치 값을 함께 보여주는 것(예: PDFF ROI 안의 R2*)도 이 범주에 가깝지만, 위치 맞춤 정확도는 검증 대상이 될 수 있습니다.",
    ),
    (
        "3. '분석·연구용' 지표 (주황색 표시)",
        "Water/Fat로 지방분율 재계산, In/Out-phase 지방분율, R2*로 간 철 농도(LIC) 추정처럼 이 프로그램이 새로 수치를 만들어 내는 기능은 '영상 분석 소프트웨어' 성격이 강해, 진단에 쓰려면 별도 품목으로 허가·인증과 성능(정확도) 검증 자료가 필요할 수 있습니다. 그래서 결과·복사·CSV에 [분석·연구용]으로 따로 표시합니다.",
    ),
    (
        "4. '추천 지표'와 최종 선택",
        "영상 종류별로 지표를 추천만 하고 표시 여부는 주치의가 고르게 한 것은, 프로그램이 진단을 내리지 않고 의사의 판단을 돕는 구조를 유지하기 위한 것입니다. 정상·비정상 판정이나 질병명을 자동으로 붙이는 기능은 넣지 않았습니다.",
    ),
    (
        "5. 허가 범위를 보수적으로 지키려면",
        "분석 패널의 '기본 측정만 표시'를 켜면 새로 계산한 지표가 모두 숨겨집니다. 연구에 쓸 때는 결과 파일의 'category'(분류) 열로 기본 측정과 분석 지표를 구분해 보관하세요.",
    ),
    (
        "7. 분석 기능은 분리된 모듈입니다",
        "컬러 맵, 정량 분석 패널, R2* 가림, 새로 계산하는 지표, 다른 시리즈 ROI 연동은 모두 '분석 모듈'에 들어 있습니다. 보기 메뉴에서 끄면 일반 PACS 뷰어(영상 표시·W/L·길이·각도·ROI 평균 등 기본 측정)로만 동작하고, 분석 모듈을 아예 빼고 만든 기본 뷰어판도 만들 수 있습니다. 인증·허가는 기본 뷰어를 대상으로 하고, 분석 모듈은 연구용 또는 별도 허가 대상으로 나누어 관리할 수 있습니다. 켜고 끈 기록은 접속 기록(audit-log)에 남습니다.",
    ),
    (
        "6. 'PACS 인증'과 보험 관련 기준은 별개입니다",
        "건강보험에서 영상 저장·전송(PACS) 관련 수가를 인정받는 기준은 의료기기 허가와 별도로, 주로 DICOM 표준 준수, 영상 보존, 전송 체계 등을 봅니다. 병원이 따르는 구체적인 인증 기준표를 알려 주시면 항목별로 맞춰 점검하겠습니다.",
    ),
];

fn fmt_stats(st: &quant::Stats, unit: &str) -> String {
    format!(
        "{:.1} ± {:.1} {unit}   (중앙값 {:.1}, 범위 {:.1}–{:.1}, n={})",
        st.mean, st.sd, st.median, st.min, st.max, st.n
    )
}

fn screenshot_mode_off(app: &ViewerApp) -> bool {
    app.screenshot.is_none()
}

fn draw_border(p: &egui::Painter, rect: Rect, active: bool) {
    let c = if active { Color32::from_rgb(70, 150, 240) } else { Color32::from_gray(55) };
    p.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(if active { 2.0_f32 } else { 1.0 }, c));
}

fn shadow_text(p: &egui::Painter, pos: Pos2, align: Align2, text: &str, size: f32, col: Color32) {
    p.text(pos + Vec2::new(1.0, 1.0), align, text, FontId::proportional(size), Color32::BLACK);
    p.text(pos, align, text, FontId::proportional(size), col);
}

fn fmt_date(d: &str) -> String {
    let d = d.trim();
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8])
    } else {
        d.to_string()
    }
}

fn fmt_time(t: &str) -> String {
    let t = t.trim();
    if t.len() >= 4 && t[..4].chars().all(|c| c.is_ascii_digit()) {
        format!("{}:{}", &t[0..2], &t[2..4])
    } else {
        t.to_string()
    }
}

impl eframe::App for ViewerApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.screenshot.is_none() {
            eframe::set_value(storage, "recent", &self.recent);
            eframe::set_value(storage, "analysis_on", &self.analysis_on);
            eframe::set_value(storage, "r2_mask_on", &self.r2_mask_on);
            eframe::set_value(storage, "r2_mask_thr", &self.r2_mask_thr);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;

        // screenshot check: draw ~120 frames, save the window, exit
        if let Some(path) = self.screenshot.clone() {
            ctx.request_repaint();
            // wait for folders given on the command line to be read and shown
            let busy = self.lib.scanning > 0 || !self.pick.is_empty() || self.test_roi;
            if busy {
                self.shot_ready_at = self.frame_count + 90;
            }
            if self.frame_count >= 120 && self.frame_count >= self.shot_ready_at && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = shot {
                let [w, h] = img.size;
                let mut bytes = Vec::with_capacity(w * h * 4);
                for p in &img.pixels {
                    bytes.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
                }
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    if let Err(e) = buf.save(&path) {
                        eprintln!("screenshot save failed: {e}");
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if self.frame_count > 20000 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        // "save this pane as a picture": crop the window screenshot to the pane
        if self.screenshot.is_none() && self.export_req.is_some() {
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = shot {
                if let Some((rect, path)) = self.export_req.take() {
                    let part = img.region(&rect, Some(ctx.pixels_per_point()));
                    let [w, h] = part.size;
                    let mut bytes = Vec::with_capacity(w * h * 4);
                    for p in &part.pixels {
                        bytes.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
                    }
                    self.message = match image::RgbaImage::from_raw(w as u32, h as u32, bytes).map(|b| b.save(&path)) {
                        Some(Ok(_)) => format!("그림으로 저장했습니다: {}", path.display()),
                        Some(Err(e)) => format!("그림을 저장하지 못했습니다: {e}"),
                        None => "그림을 저장하지 못했습니다.".into(),
                    };
                }
            }
        }

        // files dropped onto the window
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.open_paths(dropped, ctx);
        }

        if self.lib.poll() {
            self.refresh_views();
            if self.lib.scanning == 0 {
                self.message = format!(
                    "읽기 완료: 영상 파일 {}개{}",
                    self.lib.ok_files,
                    if self.lib.failed_files > 0 { format!(", 열 수 없는 파일 {}개 (문제 목록 참고)", self.lib.failed_files) } else { String::new() }
                );
            }
        }

        if !self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() {
            let picks = std::mem::take(&mut self.pick);
            for (vi, t) in picks.iter().enumerate().take(4) {
                let t = t.to_lowercase();
                if let Some(r) = self.lib.all_series().into_iter().find(|r| self.lib.series(*r).map(|s| s.desc.to_lowercase().contains(&t)).unwrap_or(false)) {
                    self.assign(vi, r);
                    let n = self.views[vi].stack.len();
                    self.views[vi].index = n / 2;
                }
            }
            let a = self.active;
            self.sync_from(a);
        }
        if self.test_roi && self.pick.is_empty() {
            if let (Some(k), Some(img)) = (self.views[0].current().cloned(), self.current_image(0)) {
                if self.annots.list(&k).is_empty() {
                    let f = &img.frames[0];
                    let (w, h) = (f.width as f32, f.height as f32);
                    self.annots.add(k.clone(), Shape::Ellipse(Pos2::new(w * 0.40, h * 0.62), Pos2::new(w * 0.48, h * 0.70)));
                    self.annots.selected = None;
                    self.test_roi = false;
                }
            }
        }
        self.keyboard(ctx);

        egui::TopBottomPanel::top("menubar").show(ctx, |ui| {
            self.menu_bar(ui, ctx);
        });

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.add_space(3.0);
            self.toolbar(ui, ctx);
            ui.add_space(3.0);
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.lib.scanning > 0 {
                    ui.spinner();
                    ui.label(format!("읽는 중 {} / {}", self.lib.scan_done, self.lib.scan_total));
                    if self.lib.scan_total > 0 {
                        ui.add(egui::ProgressBar::new(self.lib.scan_done as f32 / self.lib.scan_total as f32).desired_width(160.0));
                    }
                } else {
                    ui.label(&self.message);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("메모리 {} MB", self.dec.memory_used() / (1024 * 1024))).weak());
                    if self.analysis() {
                        ui.label(RichText::new("분석 모듈 켜짐 (연구용)").small().color(Color32::from_rgb(255, 170, 90)))
                            .on_hover_text("보기 메뉴에서 끌 수 있습니다");
                    } else {
                        ui.label(RichText::new("기본 뷰어 모드").small().color(Color32::from_rgb(130, 200, 140)));
                    }
                    if !self.font_ok {
                        ui.label(RichText::new("한글 글꼴을 찾지 못했습니다").color(Color32::YELLOW));
                    }
                });
            });
        });

        if self.show_problems {
            egui::TopBottomPanel::bottom("problems").resizable(true).default_height(200.0).show(ctx, |ui| {
                self.problems_panel(ui);
            });
        }

        if self.show_quant && self.analysis() {
            egui::SidePanel::right("quant").resizable(true).default_width(330.0).min_width(260.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.quant_panel(ui);
                });
            });
        }

        egui::SidePanel::left("series").resizable(true).default_width(260.0).show(ctx, |ui| {
            self.series_panel(ui);
        });

        if self.show_tags {
            self.tags_window(ctx);
        }
        self.text_prompt_window(ctx);
        self.help_window(ctx);
        self.reg_window(ctx);

        egui::CentralPanel::default().frame(egui::Frame::none().fill(Color32::BLACK)).show(ctx, |ui| {
            let full = ui.max_rect();
            let gap = 2.0;
            let cw = (full.width() - gap * (self.cols as f32 - 1.0)) / self.cols as f32;
            let rh = (full.height() - gap * (self.rows as f32 - 1.0)) / self.rows as f32;
            for r in 0..self.rows {
                for c in 0..self.cols {
                    let vi = r * self.cols + c;
                    let rect = Rect::from_min_size(
                        Pos2::new(full.left() + c as f32 * (cw + gap), full.top() + r as f32 * (rh + gap)),
                        Vec2::new(cw, rh),
                    );
                    self.view_pane(ui, vi, rect);
                }
            }
        });

        // MicroDicom-style synchronisation of windowing and zoom between panes
        let a = self.active;
        let visible = self.rows * self.cols;
        if self.sync_wl {
            if let Some(wl) = self.views[a].wl {
                let m = self.views[a].modality.clone();
                for vi in 0..visible {
                    if vi != a && self.views[vi].modality == m {
                        self.views[vi].wl = Some(wl);
                    }
                }
            }
        }
        if self.sync_zoom {
            let (z, p) = (self.views[a].zoom, self.views[a].pan);
            for vi in 0..visible {
                if vi != a {
                    self.views[vi].zoom = z;
                    self.views[vi].pan = p;
                }
            }
        }
    }
}
