use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Align2, Color32, ColorImage, FontId, Key, Mesh, PointerButton, Pos2, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::annot::{self, AKey, Ann, AnnTool, Ap, Role, RoiTag, Shape, Side, Store, LEVELS};
use crate::dicom_load::{dot, Frame, Geom, Image, Pixels};
use crate::library::{Decoder, Entry, ImgKey, Library, ProblemKind, SeriesRef};
use crate::quant::{self, Colormap, MapKind};
use crate::render;
use crate::hematoma;

mod brain;
mod cogpanel;
mod cta;
mod ctav2;
mod fracture;
mod spinehu;
mod bonefile;
mod hema;
mod infarct;
mod loc3d;
mod fatgrade;
mod legend;
mod multi;
mod nav;
mod nifti_io;
mod newdoc;
mod ribbon;
mod timeline;
mod search;
mod discs;
mod update;
mod tissue;
mod vol3d;
mod volren;
mod xr;
use hema::HemaMap;
use multi::MultiMap;
use tissue::TissueMap;
use ribbon::{PanelCtx, RibbonTab};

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
    /// partial erase of area ROIs with a round brush
    Erase,
}

/// Where an image sits (for ROIs on images not shown in any pane, e.g. sagittal level boxes).
#[derive(Clone)]
struct KeyInfo {
    geom: Option<Geom>,
    frame_of_ref: String,
    desc: String,
    index: usize,
}

/// Classification actually in effect for one ROI: (value, set by hand).
#[derive(Clone, Copy, Default)]
struct EffTag {
    level: Option<(u8, bool)>,
    side: Option<(Side, bool)>,
    ap: Option<(Ap, bool)>,
}

impl EffTag {
    fn text(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if let Some((l, _)) = self.level {
            parts.push(LEVELS[l as usize]);
        }
        if let Some((s, _)) = self.side {
            parts.push(s.name());
        }
        if let Some((a, _)) = self.ap {
            parts.push(a.name());
        }
        parts.join(" · ")
    }
}

/// The vertebra a slice is referred to: centre of mass in this image's pixels and in space.
struct VertRef {
    com_px: Pos2,
    com_pt: Option<[f64; 3]>,
}

/// Muscle PDFF / R2* of one axial slice, split by side (patient left / right of the vertebra
/// centre of mass, along a line the user can tilt) and by distance band from the vertebra edge
/// (0-0.5, 0.5-1, 1-2, 2 cm+). Zone index = side * NBAND + band; side 0 = Lt, 1 = Rt.
const NBAND: usize = 4;
const NZ: usize = 2 * NBAND;
const BAND_COLORS: [Color32; NBAND] = [
    Color32::from_rgb(120, 200, 255),
    Color32::from_rgb(80, 150, 240),
    Color32::from_rgb(120, 230, 150),
    Color32::from_rgb(235, 200, 90),
];
const SIDE_COLORS: [Color32; 2] = [Color32::from_rgb(90, 180, 255), Color32::from_rgb(255, 170, 90)];
fn side_name(s: usize) -> &'static str {
    if s == 0 { "좌 Lt" } else { "우 Rt" }
}

struct SliceZones {
    idx: usize,
    level: Option<u8>,
    /// [side * NBAND + band]
    pdff: Vec<Vec<f64>>,
    r2: Vec<Vec<f64>>,
    dropped: Vec<usize>,
    area_mm2: Vec<f64>,
    vert_pdff: Vec<f64>,
    vert_r2: Vec<f64>,
    note: Vec<String>,
}

impl SliceZones {
    fn pdff_mean(&self, side: usize, band: usize) -> Option<f64> {
        quant::stats(&self.pdff[side * NBAND + band], 1.0).map(|s| s.mean)
    }
}

/// The left/right dividing line on one image (image pixel coordinates).
#[derive(Clone, Copy)]
struct Divider {
    com: Pos2,
    end_a: Pos2,
    end_p: Pos2,
    lt: Pos2,
    rt: Pos2,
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
    /// hematoma stage colour map drawn over the image
    hema_tex: Option<TextureHandle>,
    hema_tex_sig: u64,
    tissue_tex: Option<TextureHandle>,
    tissue_tex_sig: u64,
    /// CT tissue analysis on a non-CT (MRI) series: the user confirmed "강제 보기" for this series
    tissue_force: bool,
    multi_tex: Option<TextureHandle>,
    multi_tex_sig: u64,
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
            hema_tex: None,
            hema_tex_sig: 0,
            tissue_tex: None,
            tissue_tex_sig: 0,
            tissue_force: false,
            multi_tex: None,
            multi_tex_sig: 0,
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
    show_license: bool,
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
    /// command line (checks): vertebra + muscle ROIs on pane 1 (axial), a level box on pane 2
    /// (sagittal), a partial erase, and the Bone ROI panel opened.
    /// Vertebra box as fractions of the image: env DV_TEST_BONE="x0,y0,x1,y1".
    pub test_bone: bool,
    /// command line (checks): pick T1 / T2, show them side by side with the whole-slice stage map
    pub test_hema: bool,
    pub test_auto: bool,
    /// command line (checks): open this ribbon tab (0 home .. 4 view)
    pub start_tab: Option<u8>,
    metric_off: std::collections::HashSet<(MapKind, &'static str)>,
    cine_fps: f32,
    thumbs: HashMap<String, TextureHandle>,
    /// series whose thumbnail was asked for, oldest first (to drop the oldest when there are many)
    thumb_order: std::collections::VecDeque<String>,
    screenshot: Option<PathBuf>,
    frame_count: u64,
    shot_requested: bool,
    shot_ready_at: u64,
    recent: Vec<String>,
    message: String,
    font_ok: bool,
    /// Bone ROI panel (right of the analysis panel)
    show_bone: bool,
    /// what a newly drawn area ROI stands for
    draw_role: Role,
    /// level given to the next sagittal level box
    next_level: u8,
    /// eraser brush radius, mm
    erase_mm: f32,
    erase_selected_only: bool,
    /// near band width and outer limit around the vertebra, mm
    band_edges: [f64; 3],
    bone_div_angle: f32,
    bone_pin: Option<usize>,
    show_bands: bool,
    /// pane the Bone ROI panel reports on (the last axial pane selected)
    bone_vi: usize,
    key_info: RefCell<HashMap<AKey, KeyInfo>>,
    /// Bone ROI results per slice and band outlines per image, with the settings they were made with
    zone_cache: RefCell<HashMap<AKey, (u64, Rc<SliceZones>)>>,
    band_cache: RefCell<HashMap<AKey, (u64, Rc<BandOutline>)>>,
    /// Office-style ribbon
    ribbon_tab: RibbonTab,
    ribbon_collapsed: bool,
    /// which analysis the right-hand panels show
    panel_ctx: PanelCtx,
    /// Hematoma analysis: T1 / T2 series, settings, results
    show_hema: bool,
    hema_overlay: bool,
    hema_t1: Option<String>,
    hema_t2: Option<String>,
    /// sagittal T1 / T2 pair (hema_t1 / hema_t2 are the axial pair)
    hema_t1s: Option<String>,
    hema_t2s: Option<String>,
    hema_th: hematoma::Thresholds,
    hema_median: bool,
    /// true = only inside the hematoma ROIs, false = the whole slice
    hema_scope_roi: bool,
    hema_fat_thr: f32,
    hema_alpha: f32,
    hema_show_other: bool,
    show_hema_table: bool,
    hema_cache: RefCell<HashMap<AKey, (u64, Rc<HemaMap>)>>,
    show_tissue: bool,
    tissue_hu: crate::tissue::HuBreaks,
    tissue_fat_thr: f32,
    tissue_alpha: f32,
    tissue_hide: std::collections::HashSet<u8>,
    tissue_cache: RefCell<HashMap<AKey, (u64, Rc<TissueMap>)>>,
    /// Multimodal muscle (PDFF + R2* + T1 + T2): panel, overlay, settings
    show_multi: bool,
    multi_overlay: bool,
    multi_th: crate::multimodal::Thresholds,
    multi_alpha: f32,
    multi_conf_alpha: bool,
    multi_hide: std::collections::HashSet<u8>,
    multi_cache: RefCell<HashMap<AKey, (u64, Rc<MultiMap>)>>,
    /// pane whose "강제 보기" (CT tissue analysis on MRI) waits for confirmation in the popup
    tissue_force_ask: Option<usize>,
    /// (hematoma, tissue, multimodal) overlay switches last frame: only one colour overlay at a time
    overlay_prev: (bool, bool, bool),
    /// automatic muscle ROIs are limited to this distance from the vertebra centre, mm
    multi_auto_radius_mm: f32,
    /// "whole series" auto-ROI in progress
    auto_job: Option<multi::AutoJob>,
    /// 3-D view of chosen CT tissues
    vol3d: vol3d::Vol3d,
    /// spine X-ray analysis (AP + lateral)
    xr: xr::XrState,
    pub test_xr: bool,
    /// CT brain volume / ventricles / atrophy
    brain: brain::BrainState,
    /// CT angiography: lumen cross-sections, ROI for the 3-D view
    cta: cta::CtaState,
    fusion: ctav2::Fusion,
    test_drag_step: u32,
    test_drag_start: Option<Pos2>,
    /// vertebral compression fractures on CT
    fracture: fracture::FractureState,
    pub spinehu: spinehu::SpineHuState,
    /// acute infarct on diffusion MRI
    infarct: infarct::InfarctState,
    loc3d: loc3d::Loc3dState,
    pub test_infarct: bool,
    pub test_loc3d: bool,
    /// paths sent by copies of the program started from Explorer
    pub inbox: Option<crate::single::Inbox>,
    /// file clicked in Explorer: its series is shown at that image once read
    pub focus_file: Option<PathBuf>,
    newdoc_pending: Option<newdoc::NewdocPending>,
    nav: nav::NavState,
    /// [💿 CD·DVD 여러 장] window
    discs: discs::DiscUi,
    update: update::UpdateUi,
    /// last look at the PC's free memory (the image cache follows it)
    mem_checked: std::time::Instant,
    pub test_brain: bool,
    test_brain_manual: bool,
    /// NIfTI files whose saved annotations were already looked at
    nii_seen: std::collections::HashSet<PathBuf>,
    /// GPU volume rendering of a CT series (fills the image area)
    volren: volren::VolRen,
    pub test_vr: bool,
    pub test_3d: bool,
    pub test_multi: u8,
    /// `annots.rev` when the ROI file was last written (ROIs are kept between sessions)
    roi_saved_rev: u64,
}

/// Band outlines around a vertebra ROI (image pixel coordinates).
struct BandOutline {
    /// outline of each distance-band edge
    rings: Vec<Vec<[Pos2; 2]>>,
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
            show_license: false,
            export_req: None,
            show_quant: false,
            analysis_on: ANALYSIS_BUILD,
            r2_mask_on: false,
            r2_mask_thr: 0.0,
            link_rois: true,
            pick: vec![],
            test_roi: false,
            test_bone: false,
            test_hema: false,
            test_auto: false,
            start_tab: None,
            metric_off: Default::default(),
            cine_fps: 10.0,
            thumbs: HashMap::new(),
            thumb_order: Default::default(),
            screenshot,
            frame_count: 0,
            shot_requested: false,
            shot_ready_at: 0,
            recent,
            message: String::new(),
            font_ok,
            show_bone: false,
            draw_role: Role::General,
            next_level: 1,
            erase_mm: 3.0,
            erase_selected_only: false,
            band_edges: [5.0, 10.0, 20.0],
            bone_div_angle: 0.0,
            bone_pin: None,
            show_bands: true,
            bone_vi: 0,
            key_info: RefCell::new(HashMap::new()),
            zone_cache: RefCell::new(HashMap::new()),
            band_cache: RefCell::new(HashMap::new()),
            ribbon_tab: RibbonTab::Home,
            ribbon_collapsed: false,
            panel_ctx: PanelCtx::Muscle,
            show_hema: false,
            hema_overlay: true,
            hema_t1: None,
            hema_t2: None,
            hema_t1s: None,
            hema_t2s: None,
            hema_th: hematoma::Thresholds::default(),
            hema_median: true,
            hema_scope_roi: true,
            hema_fat_thr: 30.0,
            hema_alpha: 0.55,
            hema_show_other: false,
            show_hema_table: false,
            hema_cache: RefCell::new(HashMap::new()),
            show_tissue: false,
            tissue_hu: crate::tissue::HuBreaks::default(),
            tissue_fat_thr: 50.0,
            tissue_alpha: 0.5,
            tissue_hide: Default::default(),
            tissue_cache: RefCell::new(HashMap::new()),
            show_multi: false,
            multi_overlay: false,
            multi_th: crate::multimodal::Thresholds::default(),
            multi_alpha: 0.55,
            multi_conf_alpha: true,
            multi_hide: Default::default(),
            multi_cache: RefCell::new(HashMap::new()),
            overlay_prev: (true, false, false),
            tissue_force_ask: None,
            multi_auto_radius_mm: 85.0,
            auto_job: None,
            vol3d: vol3d::Vol3d::default(),
            xr: xr::XrState::default(),
            test_xr: false,
            brain: brain::BrainState::default(),
            cta: cta::CtaState::default(),
            fusion: Default::default(),
            test_drag_step: 0,
            test_drag_start: None,
            fracture: fracture::FractureState::default(),
            spinehu: spinehu::SpineHuState::new(),
            infarct: infarct::InfarctState::default(),
            loc3d: loc3d::Loc3dState::default(),
            test_infarct: false,
            test_loc3d: false,
            inbox: None,
            focus_file: None,
            newdoc_pending: None,
            nav: nav::NavState::from_env(),
            discs: Default::default(),
            update: Default::default(),
            mem_checked: std::time::Instant::now(),
            test_brain: false,
            test_brain_manual: false,
            nii_seen: Default::default(),
            volren: volren::VolRen::default(),
            test_vr: false,
            test_3d: false,
            test_multi: 0,
            roi_saved_rev: 0,
        };
        if screenshot_mode_off(&app) {
            if let Some(st) = cc.storage {
                app.analysis_on = ANALYSIS_BUILD && eframe::get_value::<bool>(st, "analysis_on").unwrap_or(true);
                app.r2_mask_on = eframe::get_value::<bool>(st, "r2_mask_on").unwrap_or(false);
                app.r2_mask_thr = eframe::get_value::<f64>(st, "r2_mask_thr").unwrap_or(0.0);
                app.ribbon_tab = RibbonTab::from_u8(eframe::get_value::<u8>(st, "ribbon_tab").unwrap_or(0));
                app.ribbon_collapsed = eframe::get_value::<bool>(st, "ribbon_collapsed").unwrap_or(false);
                app.nav.mode = nav::NavMode::from_u8(eframe::get_value::<u8>(st, "nav_mode").unwrap_or(0));
                app.nav.order = nav::NavOrder::from_u8(eframe::get_value::<u8>(st, "nav_order").unwrap_or(0));
                app.update.auto = eframe::get_value::<bool>(st, "update_auto").unwrap_or(true);
                // the right-hand panels follow the analysis tab that was open last time
                match app.ribbon_tab {
                    RibbonTab::Hematoma => app.panel_ctx = PanelCtx::Hematoma,
                    RibbonTab::Multi => app.panel_ctx = PanelCtx::Multi,
                    RibbonTab::Brain => app.panel_ctx = PanelCtx::Brain,
                    RibbonTab::Cta => app.panel_ctx = PanelCtx::Cta,
                    RibbonTab::Fracture => app.panel_ctx = PanelCtx::Fracture,
                    RibbonTab::SpineHu => app.panel_ctx = PanelCtx::SpineHu,
                    RibbonTab::Infarct => app.panel_ctx = PanelCtx::Infarct,
                    RibbonTab::Mri3d => app.loc3d.mode = false,
                    RibbonTab::Xray => {
                        app.panel_ctx = PanelCtx::Xray;
                        app.xr.show = true;
                        app.xr.pick_pending = true;
                    }
                    _ => {}
                }
            }
        }
        if screenshot_mode_off(&app) || crate::roi_file::test_path().is_some() {
            // measurements and ROIs saved in earlier sessions
            let path = crate::roi_file::default_path();
            match crate::roi_file::load(&path) {
                Ok(images) => {
                    let n: usize = images.iter().map(|(_, a)| a.len()).sum();
                    for (k, items) in images {
                        app.annots.import(k, items);
                    }
                    app.roi_saved_rev = app.annots.rev;
                    if n > 0 {
                        app.message = format!("저장해 둔 측정·ROI {n}개를 불러왔습니다. 같은 영상을 열면 다시 보입니다.");
                    }
                }
                Err(e) => {
                    // keep the unreadable file aside instead of overwriting it
                    let _ = std::fs::copy(&path, path.with_extension("damaged.ron"));
                    app.message = format!("저장된 ROI 파일을 읽지 못했습니다 ({e}). 사본을 rois.damaged.ron 으로 남겼습니다.");
                }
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
        // .BoneQuality files (CT Bone) and .newdicom files open their own images
        let (bq, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| Self::is_bq_path(p));
        for p in bq {
            self.bq_open(&p, ctx);
        }
        let (docs, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| Self::is_newdoc_path(p));
        for p in docs {
            self.newdoc_open(&p, ctx);
        }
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
        if !same {
            v.tissue_force = false;
        }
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
        self.key_info.borrow_mut().clear();
        self.zone_cache.borrow_mut().clear();
        self.hema_cache.borrow_mut().clear();
        self.tissue_cache.borrow_mut().clear();
        self.multi_cache.borrow_mut().clear();
        self.brain_clear_cache();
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
                    let cur = v.geoms.get(v.index).copied().flatten();
                    if let Some(i) = sync_target_from(&sg, cur.as_ref(), Some(v.index), &v.geoms) {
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
            "Dicomcraft-neurospine 문제 목록\n읽은 영상 파일: {}  실패: {}  건너뜀(DICOM 아님): {}\n\n",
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
            .add_filter("NIfTI (저장한 분석 포함)", &["gz", "nii"])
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
        self.thumb_order.clear();
        // ROIs stay (they are kept between sessions and shown again when the files are reopened)
        self.save_rois();
        self.annots.selected = None;
        self.key_info.borrow_mut().clear();
        for v in &mut self.views {
            *v = View::default();
        }
        self.nav.timeline = false;
        self.nav.custom.clear();
        self.nav.tl_focus = None;
        self.nav.hits = None;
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
        // only the images that are open now: ROIs saved for other studies are left alone
        let keys: Vec<AKey> = self.annots.images().map(|(k, _)| k.clone()).filter(|k| matches!(k.0, ImgKey::Demo(_)) || self.key_info(k).is_some()).collect();
        let n = self.annots.clear_keys(&keys);
        self.message = format!("열려 있는 영상의 측정/주석 {n}개를 지웠습니다. (되돌리기: Ctrl+Z)");
    }

    /// "Save now" in the file menu.
    fn save_rois_now(&mut self) {
        let path = crate::roi_file::default_path();
        self.message = match crate::roi_file::save(&self.annots, &path) {
            Ok(n) => {
                self.roi_saved_rev = self.annots.rev;
                format!("측정·ROI {n}개를 저장했습니다: {}", path.display())
            }
            Err(e) => format!("ROI를 저장하지 못했습니다: {e}"),
        };
    }

    /// Write the ROIs to the data folder when something changed (not during the screenshot checks).
    fn save_rois(&mut self) {
        if (self.screenshot.is_some() && crate::roi_file::test_path().is_none()) || self.annots.rev == self.roi_saved_rev {
            return;
        }
        match crate::roi_file::save(&self.annots, &crate::roi_file::default_path()) {
            Ok(_) => self.roi_saved_rev = self.annots.rev,
            Err(e) => self.message = format!("ROI를 저장하지 못했습니다: {e}"),
        }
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
        if self.lib.problems_more > 0 {
            ui.label(RichText::new(format!("목록에는 처음 {}건만 두었습니다 (메모리 절약). 그 밖에 {}건 더 있습니다.", self.lib.problems.len(), self.lib.problems_more)).small().color(Color32::from_rgb(240, 200, 90)));
        }
        // only the rows on screen are laid out (a disc can give thousands)
        let rows: Vec<usize> = (0..self.lib.problems.len()).filter(|&i| !self.errors_only || self.lib.problems[i].kind == ProblemKind::Error).collect();
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
            egui::Grid::new("problems").striped(true).num_columns(3).show(ui, |ui| {
                for &i in &rows[range] {
                    let p = &self.lib.problems[i];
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
            } else if i.key_pressed(Key::X) {
                Some(Tool::Erase)
            } else if i.key_pressed(Key::C) {
                Some(Tool::Annot(AnnTool::Cobb))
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
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::T)) && !self.lib.patients.is_empty() {
            let on = !self.nav.timeline;
            self.nav_set_timeline(on);
        }
        // search: Ctrl+F to the search box, F3 / Shift+F3 through the results
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.nav.focus_search = true;
        }
        if let Some(back) = ctx.input(|i| i.key_pressed(Key::F3).then_some(i.modifiers.shift)) {
            if self.nav.query.is_empty() {
                self.nav.focus_search = true;
                self.message = "먼저 찾을 말을 쓰거나 버튼(MRI, CT, X-ray, EKG, 흉부 …)을 누르세요.".into();
            } else {
                self.search_apply(if back { search::SearchAct::Prev } else { search::SearchAct::Next });
            }
        }
        if self.analysis() && ctx.input(|i| !i.modifiers.command && i.key_pressed(Key::Q)) {
            self.show_quant = !self.show_quant;
            self.panel_ctx = PanelCtx::Muscle;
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
        // Hematoma analysis: stage colours over the T1 / T2 image
        let hema_on = self.analysis() && self.hema_overlay && self.hema_role(vi).is_some();
        if hema_on {
            self.draw_hema_overlay(ui, vi, rect);
        }
        let tissue_blocked = self.analysis() && self.show_tissue && self.tissue_blocked(vi);
        let brain_on = self.brain_overlay_on(vi);
        let bone_on = self.spinehu_overlay_on(vi);
        let tissue_blocked = tissue_blocked && !brain_on;
        let tissue_on = self.analysis() && self.show_tissue && !tissue_blocked && self.tissue_available(vi) && !brain_on;
        if brain_on {
            self.draw_brain_overlay(ui, vi, rect);
        }
        if self.cta_overlay_on(vi) {
            self.draw_cta_overlay(ui, vi, rect);
        }
        if self.fracture_overlay_on(vi) {
            self.draw_fracture_overlay(ui, vi, rect);
        }
        if self.spinehu_overlay_on(vi) {
            self.draw_spinehu_overlay(ui, vi, rect);
        }
        if self.infarct_overlay_on(vi) {
            self.draw_infarct_overlay(ui, vi, rect);
        }
        if self.loc3d_overlay_on(vi) {
            self.draw_loc3d_overlay(ui, vi, rect);
        }
        if tissue_on {
            self.draw_tissue_overlay(ui, vi, rect);
        }
        if tissue_blocked {
            self.tissue_blocked_card(ui, vi, rect);
        }
        // not over a colour map (PDFF / R2* in colour): the two colour codes would mix
        let multi_on = self.analysis() && self.multi_overlay && !color_mode && self.multi_available(vi);
        if multi_on {
            self.draw_multi_overlay(ui, vi, rect);
        }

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
        // Bone ROI: drag the yellow divider ends (A/P) to tilt the left/right split
        let mut div_drag = false;
        if self.show_bone && self.show_bands && self.analysis() && !matches!(self.tool, Tool::Annot(_) | Tool::Erase) {
            let bkey: AKey = (key.clone(), fi as u32);
            let bdims = (frame.width, frame.height);
            let idxv = self.views[vi].index;
            if let Some(div) = self.bone_divider(vi, idxv, &bkey, bdims) {
                for (hk, end) in [div.end_a, div.end_p].into_iter().enumerate() {
                    let hs = self.image_to_screen(vi, img_rect, end, frame.width, frame.height);
                    let hresp = ui.interact(Rect::from_center_size(hs, Vec2::splat(20.0)), egui::Id::new(("bonediv", vi, hk)), Sense::drag());
                    if hresp.dragged() {
                        if let Some(pp) = hresp.interact_pointer_pos().and_then(|p| self.screen_to_image(vi, img_rect, p, frame.width, frame.height)) {
                            self.set_divider_angle(vi, idxv, &bkey, bdims, pp);
                            div_drag = true;
                        }
                    }
                }
            }
        }
        if div_drag {
        } else if secondary || (primary && self.tool == Tool::WindowLevel) {
            w = (w + delta.x as f64 * wl_speed).max(1.0);
            c += delta.y as f64 * wl_speed;
            if delta != Vec2::ZERO {
                self.views[vi].wl = Some((c, w));
            }
        } else if middle || (primary && self.tool == Tool::Pan) {
            self.views[vi].pan += delta;
        } else if primary && self.tool == Tool::Zoom {
            // like a PACS: into the place where the drag started, not the middle of the pane
            let z = self.views[vi].zoom * (1.0 - delta.y * 0.01);
            let at = ui.input(|i| i.pointer.press_origin()).filter(|p| rect.contains(*p)).unwrap_or(rect.center());
            self.zoom_about(vi, rect, at, z);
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
        let dims = (frame.width, frame.height);
        let erasing = self.tool == Tool::Erase;
        let (brush_rx, brush_ry) = {
            let (rs, cs) = img.pixel_spacing.unwrap_or((1.0, 1.0));
            (self.erase_mm / cs.max(1e-3) as f32, self.erase_mm / rs.max(1e-3) as f32)
        };
        if erasing {
            let only = if self.erase_selected_only {
                self.annots.selected.as_ref().filter(|(k, _)| *k == akey).map(|(_, id)| *id)
            } else {
                None
            };
            let has_rois = self.annots.list(&akey).iter().any(|a| annot::is_area(&a.shape));
            if has_rois && resp.clicked_by(PointerButton::Primary) {
                if let Some(p) = ptr_img {
                    self.annots.begin_edit(&akey);
                    self.annots.erase(&akey, p, brush_rx, brush_ry, dims, only);
                }
            }
            if has_rois && resp.drag_started_by(PointerButton::Primary) {
                let origin = ui.input(|i| i.pointer.press_origin());
                if let Some(start) = origin.and_then(|o| self.screen_to_image(vi, img_rect, o, frame.width, frame.height)) {
                    self.annots.begin_edit(&akey);
                    self.annots.erase(&akey, start, brush_rx, brush_ry, dims, only);
                    self.views[vi].last_drag_img = Some(start);
                }
            }
            if resp.dragged_by(PointerButton::Primary) {
                if let (Some(p), Some(last)) = (ptr_img, self.views[vi].last_drag_img) {
                    // stamp the brush along the path so a quick stroke leaves no gaps
                    let step = (brush_rx.min(brush_ry) * 0.5).max(0.3);
                    let n = ((p - last).length() / step).ceil().max(1.0) as usize;
                    for s in 1..=n {
                        let q = last + (p - last) * (s as f32 / n as f32);
                        self.annots.erase(&akey, q, brush_rx, brush_ry, dims, only);
                    }
                    self.views[vi].last_drag_img = Some(p);
                }
            }
            if resp.drag_stopped() {
                self.views[vi].last_drag_img = None;
            }
        }
        let infarct_click = self.infarct.probe_mode && self.ribbon_tab == RibbonTab::Infarct && self.analysis() && resp.clicked_by(PointerButton::Primary);
        if infarct_click {
            if let Some(p) = ptr_img {
                self.infarct_probe_at(vi, p);
            }
        }
        let loc3d_click = self.loc3d.mode && self.ribbon_tab == RibbonTab::Mri3d && resp.clicked_by(PointerButton::Primary);
        if loc3d_click {
            if let Some(p) = ptr_img {
                self.loc3d_click(vi, p);
            }
        }
        let infarct_click = infarct_click || loc3d_click;
        if !infarct_click && !erasing && (resp.clicked_by(PointerButton::Primary) || resp.secondary_clicked()) {
            if let Some(p) = ptr_img {
                let primary_click = resp.clicked_by(PointerButton::Primary);
                if primary_click && angle_pending {
                    if let Some(d) = self.views[vi].draft.take() {
                        if d.tool == AnnTool::Cobb {
                            // the second Cobb line is dragged, not clicked
                            self.views[vi].draft = Some(d);
                            self.message = "Cobb 각: 둘째 종판 선을 끌어서 그리세요 (Esc 취소)".into();
                        } else {
                            // Shift: the second arm straight across / down from the vertex
                            let p = if ui.input(|i| i.modifiers.shift) { annot::snap_line(d.pts[1], p) } else { p };
                            self.annots.add(akey.clone(), Shape::Angle(d.pts[0], d.pts[1], p));
                        }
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
        if !div_drag && resp.drag_started_by(PointerButton::Primary) {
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
                    if !angle_pending && matches!(t, AnnTool::Line | AnnTool::Angle | AnnTool::Rect | AnnTool::Ellipse | AnnTool::Arrow | AnnTool::Freehand | AnnTool::Cobb) {
                        self.views[vi].draft = Some(Draft { tool: t, pts: vec![start, now], waiting: false });
                    } else if let Some(d) = self.views[vi].draft.as_mut().filter(|d| d.tool == AnnTool::Cobb && d.waiting && d.pts.len() == 2) {
                        // Cobb: the second line
                        d.pts.extend([start, now]);
                    }
                }
            }
        }
        // Shift while drawing: lines straight across / down, boxes square, ellipses round
        let shift = ui.input(|i| i.modifiers.shift);
        if !div_drag && resp.dragged_by(PointerButton::Primary) {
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
                        d.pts[1] = match d.tool {
                            AnnTool::Rect | AnnTool::Ellipse if shift => annot::snap_square(d.pts[0], p),
                            AnnTool::Line | AnnTool::Angle | AnnTool::Cobb | AnnTool::Arrow if shift => annot::snap_line(d.pts[0], p),
                            _ => p,
                        };
                    } else if d.tool == AnnTool::Cobb && d.pts.len() == 4 {
                        d.pts[3] = if shift { annot::snap_line(d.pts[2], p) } else { p };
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
                        self.add_roi(akey.clone(), Shape::Poly(d.pts));
                    }
                } else if d.waiting {
                    if d.tool == AnnTool::Cobb && d.pts.len() == 4 {
                        if (d.pts[3] - d.pts[2]).length() * scale_px > 3.0 {
                            self.annots.add(akey.clone(), Shape::Cobb(d.pts[0], d.pts[1], d.pts[2], d.pts[3]));
                            self.message = "Cobb 각을 쟀습니다. 점선 호가 잰 각입니다.".into();
                        } else {
                            d.pts.truncate(2);
                            self.views[vi].draft = Some(d);
                        }
                    } else {
                        self.views[vi].draft = Some(d);
                    }
                } else if (d.pts[1] - d.pts[0]).length() * scale_px > 3.0 {
                    let (a, b) = (d.pts[0], d.pts[1]);
                    match d.tool {
                        AnnTool::Angle => {
                            d.waiting = true;
                            self.views[vi].draft = Some(d);
                            self.message = "각도: 세 번째 점을 클릭하세요 (Esc 취소)".into();
                        }
                        AnnTool::Cobb => {
                            d.waiting = true;
                            self.views[vi].draft = Some(d);
                            self.message = "Cobb 각: 이제 아래쪽 끝 척추의 종판을 따라 둘째 선을 끄세요 (Esc 취소)".into();
                        }
                        AnnTool::Line => {
                            self.add_roi(akey.clone(), Shape::Line(a, b));
                        }
                        AnnTool::Rect => {
                            self.add_roi(akey.clone(), Shape::Rect(a, b));
                        }
                        AnnTool::Ellipse => {
                            self.add_roi(akey.clone(), Shape::Ellipse(a, b));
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
                // into the place under the mouse
                let at = resp.hover_pos().unwrap_or(rect.center());
                let z = self.views[vi].zoom * zd;
                self.zoom_about(vi, rect, at, z);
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
                // first / last image of the series, counting only images that face the same way as
                // the current one (some series carry a stray reference image of another direction)
                let cur_g = ag.get(cur).copied().flatten();
                let same_dir: Vec<usize> = (0..ag.len()).filter(|i| matches!((ag[*i], cur_g), (Some(g), Some(c)) if g.parallel_to(&c))).collect();
                if self.show_ref_bounds && same_dir.len() > 1 {
                    let dim = Color32::from_rgba_unmultiplied(90, 160, 255, 150);
                    lines.push((same_dir[0], dim, 1.0));
                    lines.push((same_dir[same_dir.len() - 1], dim, 1.0));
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
            let idx = self.views[vi].index;
            let mut n_roi = 0;
            for a in self.annots.list(&akey) {
                let mut labels = if a.tag.role == Role::Level { vec![] } else { annot::measure(&a.shape, frame, img.pixel_spacing, self.annots.cm, &unit) };
                if a.tag.role != Role::Level {
                    if let Some(l) = self.masked_roi_label(vi, &a.shape, frame, &unit) {
                        labels.insert(0, l);
                    }
                }
                if annot::is_area(&a.shape) && self.analysis() {
                    if a.tag.role == Role::Level {
                        let l = a.tag.level.map(|l| LEVELS[l as usize]).unwrap_or("?");
                        labels.insert(0, format!("레벨 {l}"));
                    } else if a.tag.role == Role::FemoralHead {
                        labels = vec![self.xr_head_label(&a.shape, img.pixel_spacing)];
                    } else if a.tag.role == Role::Bone {
                        labels = self.bone_roi_caption(&akey, a.id);
                    } else if a.tag.role == Role::Reference {
                        labels = vec!["기준 조직".into()];
                    } else if a.tag.role == Role::Hematoma {
                        labels = vec!["출혈 ROI".into()];
                        if self.hema_role(vi).is_some() {
                            if let Some(t) = self.hema_roi_label(vi, &a.shape) {
                                labels.push(t);
                            }
                        }
                    } else {
                        n_roi += 1;
                        let e = self.effective_tag(vi, idx, a, dims);
                        let t = e.text();
                        let role = if a.tag.role == Role::General { String::new() } else { format!("{} ", a.tag.role.name()) };
                        labels.insert(0, if t.is_empty() { format!("ROI {n_roi} {role}") } else { format!("ROI {n_roi} {role}· {t}") });
                        // vertebra / muscle ROIs: class + mean only, so several ROIs stay readable
                        // (full numbers are in the analysis and Bone ROI panels)
                        if a.tag.role != Role::General {
                            labels.truncate(2);
                        }
                        // automatic drafts come many at a time: one short line each
                        if a.tag.auto {
                            labels = vec![format!("자동 {}", a.tag.role.name())];
                        }
                        // radiographs: pixel means say nothing, the level is what matters
                        if self.panel_ctx == PanelCtx::Xray && a.tag.role == Role::Vertebra {
                            labels = vec![format!("척추체 {}", a.tag.level.and_then(|l| LEVELS.get(l as usize).copied()).unwrap_or("?"))];
                        }
                    }
                }
                annot::draw_with(&painter, &a.shape, self.annots.is_selected(&akey, a.id), a.tag.role.color(), &labels, &to_screen);
            }
            // ROIs drawn in other panes on the same plane (e.g. on the PDFF map) are shown here
            // too, with this image's value inside them
            if self.link_rois && self.analysis() {
                for (segs, at, label) in self.linked_rois(vi, frame, &unit) {
                    for [a, b] in segs {
                        painter.line_segment([to_screen(a), to_screen(b)], Stroke::new(1.6_f32, Color32::from_rgb(80, 230, 230)));
                    }
                    shadow_text(&painter, to_screen(at) + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, &label, 13.0, Color32::from_rgb(120, 240, 240));
                }
            }
            // Bone ROI: the near / far bands around the vertebra and the anterior / posterior split
            if self.analysis() && self.panel_ctx == PanelCtx::Xray {
                self.xr_draw(&painter, &akey, &to_screen);
            }
            if self.show_bone && self.show_bands && self.analysis() {
                self.draw_bands(&painter, vi, idx, &akey, dims, img.pixel_spacing, &to_screen);
            }
            if self.show_bone && self.analysis() {
                if let Some(g) = self.views[vi].geoms.get(idx).copied().flatten() {
                    if let Some(l) = self.level_for_plane(&g, &self.views[vi].frame_of_ref.clone()) {
                        let t = format!("레벨 {} (sagittal 레벨 박스)", LEVELS[l as usize]);
                        shadow_text(&painter, rect.center_top() + Vec2::new(0.0, 58.0), Align2::CENTER_TOP, &t, 15.0, Role::Level.color());
                    }
                }
            }
            // eraser brush
            if erasing {
                if let Some(hp) = resp.hover_pos().or(resp.interact_pointer_pos()) {
                    if let Some(ip) = self.screen_to_image(vi, img_rect, hp, frame.width, frame.height) {
                        let c = to_screen(ip);
                        let ex = (to_screen(ip + Vec2::new(brush_rx, 0.0)) - c).length();
                        let ey = (to_screen(ip + Vec2::new(0.0, brush_ry)) - c).length();
                        let pts: Vec<Pos2> = (0..40)
                            .map(|i| {
                                let t = i as f32 / 40.0 * std::f32::consts::TAU;
                                c + Vec2::new(ex * t.cos(), ey * t.sin())
                            })
                            .collect();
                        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5_f32, Color32::from_rgb(255, 120, 120))));
                    }
                }
            }
            if let Some(d) = &self.views[vi].draft {
                let (a, b) = (d.pts[0], d.pts[1]);
                let preview = match d.tool {
                    AnnTool::Angle if d.waiting => ptr_img
                        .map(|c| Shape::Angle(a, b, if ui.input(|i| i.modifiers.shift) { annot::snap_line(b, c) } else { c }))
                        .unwrap_or(Shape::Line(a, b)),
                    AnnTool::Cobb if d.pts.len() == 4 => Shape::Cobb(a, b, d.pts[2], d.pts[3]),
                    AnnTool::Angle | AnnTool::Line | AnnTool::Cobb => Shape::Line(a, b),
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
            if ui.button("⟲ 되돌리기    Ctrl+Z").clicked() {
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

        let hover_val = if hema_on || tissue_on || multi_on || brain_on || bone_on {
            let ip = resp.hover_pos().and_then(|p| self.screen_to_image(vi, img_rect, p, frame.width, frame.height));
            let extra = ip.and_then(|ip| if multi_on { self.multi_hover(vi, ip) } else if hema_on { self.hema_hover(vi, ip) } else if brain_on { self.brain_hover(vi, ip) } else if bone_on { self.spinehu_hover(vi, ip) } else { self.tissue_hover(vi, ip) });
            match (hover_val, extra) {
                (Some(a), Some(b)) => Some(format!("{a}
{b}")),
                (a, b) => a.or(b),
            }
        } else {
            hover_val
        };
        let (c2, w2) = if color_mode { (c, w) } else { self.views[vi].wl.or(img.window).unwrap_or((c, w)) };
        self.draw_overlay(&painter, vi, rect, Some((&img, c2, w2, hover_val)));
        if color_mode {
            draw_color_bar(&painter, rect, self.views[vi].cmap, c - w / 2.0, c + w / 2.0, kind);
        }
        if self.show_overlay {
            let legends = self.pane_legends(vi, color_mode, c - w / 2.0, c + w / 2.0, hema_on, tissue_on, multi_on);
            self.draw_pane_legends(&painter, rect, img_rect, color_mode, &legends);
        }
        if !img.notes.is_empty() {
            let badge = Rect::from_min_size(rect.center_top() + Vec2::new(-36.0, 4.0), Vec2::new(72.0, 20.0));
            painter.rect_filled(badge, 4.0, Color32::from_rgba_unmultiplied(120, 90, 10, 220));
            painter.text(badge.center(), Align2::CENTER_CENTER, "⚠ 주의", FontId::proportional(12.0), Color32::WHITE);
            let r = ui.interact(badge, egui::Id::new(("badge", vi)), Sense::hover());
            r.on_hover_text(img.notes.join("\n"));
        }
        draw_border(&painter, rect, is_active);
        // thick yellow box around the pane the Bone ROI report reads
        if self.analysis() && self.show_bone && vi == self.bone_vi {
            painter.rect_stroke(rect.shrink(2.0), 0.0, Stroke::new(3.5_f32, Color32::from_rgb(255, 215, 40)));
        }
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
                    ("L  G  B  E  D  T  X", "길이 · 각도 · 사각형 · 타원 · 자유 ROI · 글자 · 부분 지우기"),
                    ("C", "Cobb 각 (종판 선 두 개를 차례로 끌기, 점선 호 = 잰 각)"),
                    ("Shift + 그리기", "길이·각도·Cobb·화살표는 수평/수직(가까운 쪽), 사각형은 정사각형, 타원은 원"),
                    ("Q", "정량 분석 패널 열기/닫기"),
                    ("Delete", "선택한 측정/주석 지우기"),
                    ("Ctrl + Z", "측정/주석 되돌리기"),
                    ("Esc", "그리기 취소 / 선택 해제"),
                    ("A  /  1~6", "자동 W/L  /  W/L 프리셋"),
                    ("I  R  F", "반전 · 원래대로 · 화면에 맞춤"),
                    ("Space", "연속 재생 / 정지"),
                    ("Ctrl + O  /  Ctrl + S", "파일 열기  /  현재 화면 그림 저장"),
                    ("Ctrl + T", "타임라인 열기 / 닫기 (검사를 누르면 그 영상으로)"),
                    ("Ctrl + F", "검사 찾기 (MRI, CT, x-ray, EKG, chest, 병원, 2023 …)"),
                    ("F3  /  Shift + F3", "찾은 검사 중 다음(최근) / 이전(과거)"),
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

    /// Author, copyright and the full licence (embedded from LICENSE.txt).
    fn license_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_license;
        egui::Window::new("ⓒ 저작권 · 라이선스").open(&mut open).default_width(600.0).show(ctx, |ui| {
            ui.label(RichText::new(format!("{} {}", crate::license::APP_NAME, env!("CARGO_PKG_VERSION"))).strong().size(16.0));
            ui.label(RichText::new(format!("저작자(Author): {}", crate::license::AUTHOR)).strong());
            ui.label(crate::license::COPYRIGHT);
            ui.add_space(4.0);
            ui.label(RichText::new(crate::license::MADE_WITH).small().color(Color32::from_gray(205)));
            ui.add_space(4.0);
            ui.label(RichText::new("무료로 쓸 수 있고 소스 코드는 공개(열람 가능)되어 있으나, 오픈 소스는 아닙니다. 저작권은 저작자에게 있으며 수정·재배포는 제한됩니다.").color(Color32::from_rgb(240, 200, 120)));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                ui.label(RichText::new(crate::license::FULL).monospace().small());
            });
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
        self.show_license = open;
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
        if !annot::is_area(shape) {
            return None;
        }
        let pts = annot::roi_points(shape, (frame.width, frame.height));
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
        self.partner_at(&uid, &v.frame_of_ref, &my, kind)
    }

    /// The image of `kind` in the same study as series `uid` that lies on plane `my` (≤ 2 mm).
    fn partner_at(&self, uid: &str, my_for: &str, my: &Geom, kind: MapKind) -> Option<(ImgKey, u32, Geom)> {
        let my = *my;
        let r = self.find_series(uid)?;
        let study = self.lib.study(r)?;
        let mut best: Option<(f64, bool, ImgKey, u32, Geom)> = None;
        for s in &study.series {
            if s.kind != kind || s.uid == uid {
                continue;
            }
            let fr = s.frame_of_ref();
            if !fr.is_empty() && !my_for.is_empty() && fr != my_for {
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
    fn linked_rois(&self, vi: usize, frame: &Frame, unit: &annot::ValueUnit) -> Vec<(Vec<[Pos2; 2]>, Pos2, String)> {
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
            let mut n = 0;
            for a in self.annots.list(&kj).iter() {
                if !annot::is_area(&a.shape) || a.tag.role == Role::Level {
                    continue;
                }
                n += 1;
                let mp = |p: Pos2| quant::map_point(p, &gj, &my);
                let (segs, vals): (Vec<[Pos2; 2]>, Vec<f64>) = match &a.shape {
                    Shape::Mask(m) => {
                        let segs = m.edges().into_iter().map(|[p, q]| [mp(p), mp(q)]).collect();
                        let src = (gj.cols, gj.rows);
                        let pts: Vec<Pos2> = annot::roi_points(&a.shape, src).into_iter().map(mp).collect();
                        let vals = match &frame.pixels {
                            Pixels::Mono(v) => pts
                                .iter()
                                .filter(|p| p.x >= 0.0 && p.y >= 0.0 && p.x < frame.width as f32 && p.y < frame.height as f32)
                                .map(|p| v[p.y as usize * frame.width as usize + p.x as usize] as f64)
                                .filter(|x| x.is_finite())
                                .collect(),
                            Pixels::Rgb(_) => vec![],
                        };
                        (segs, vals)
                    }
                    s => {
                        let Some(poly) = annot::polygon_of(s) else { continue };
                        let mapped: Vec<Pos2> = poly.iter().map(|p| mp(*p)).collect();
                        let vals = quant::sample_polygon(frame, &mapped, (frame.width, frame.height), &|p| p);
                        let segs = (0..mapped.len()).map(|i| [mapped[i], mapped[(i + 1) % mapped.len()]]).collect();
                        (segs, vals)
                    }
                };
                if segs.is_empty() {
                    continue;
                }
                let at = segs.iter().flat_map(|s| s.iter()).fold(segs[0][0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m });
                let text = match quant::stats(&vals, unit.scale) {
                    _ if a.tag.auto => String::new(),
                    Some(st) => {
                        let head = if unit.label.is_empty() { "평균" } else { unit.label };
                        format!("연동 ROI {n} · {head} {}", unit.fmt(st.mean))
                    }
                    None => format!("연동 ROI {n}"),
                };
                out.push((segs, at, text));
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

    // ---------------------------------------------------------------------------------------
    // ROI classification (level / side / anterior-posterior) and the Bone ROI panel
    // ---------------------------------------------------------------------------------------

    /// New area ROI, tagged with the role chosen in the Bone ROI panel.
    fn add_roi(&mut self, k: AKey, s: Shape) {
        let mut tag = RoiTag { role: self.draw_role, ..Default::default() };
        if self.draw_role == Role::Level {
            tag.level = Some(self.next_level);
            if (self.next_level as usize) + 1 < LEVELS.len() {
                self.next_level += 1;
            }
            self.message = format!("레벨 박스 {} 를 만들었습니다. 다음 박스는 {} 입니다.", LEVELS[tag.level.unwrap_or(0) as usize], LEVELS[self.next_level as usize]);
        }
        self.annots.add_tagged(k, s, tag);
    }

    /// Checks (`--test-bone`): draw a vertebra, two muscles, a sagittal level box and one erase.
    fn place_test_bone(&mut self) {
        let (Some(k0), Some(img0), Some(k1)) = (self.views[0].current().cloned(), self.current_image(0), self.views[1].current().cloned()) else { return };
        let f = &img0.frames[0];
        let (w, h) = (f.width as f32, f.height as f32);
        let fr: Vec<f32> = std::env::var("DV_TEST_BONE")
            .ok()
            .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .filter(|v: &Vec<f32>| v.len() == 4)
            .unwrap_or(vec![0.43, 0.44, 0.57, 0.58]);
        let (a, b) = (Pos2::new(fr[0] * w, fr[1] * h), Pos2::new(fr[2] * w, fr[3] * h));
        let (vw, vh) = (b.x - a.x, b.y - a.y);
        let role = |r: Role| RoiTag { role: r, ..Default::default() };
        self.annots.add_tagged(k0.clone(), Shape::Ellipse(a, b), role(Role::Vertebra));
        // paraspinal muscles behind and to each side of the vertebra
        let my = b.y + vh * 0.55;
        for sx in [-1.0f32, 1.0] {
            let cx = (a.x + b.x) / 2.0 + sx * vw * 0.55;
            self.annots.add_tagged(k0.clone(), Shape::Ellipse(Pos2::new(cx - vw * 0.38, my - vh * 0.45), Pos2::new(cx + vw * 0.38, my + vh * 0.45)), role(Role::Muscle));
        }
        // psoas-like muscle in front, then erase a bite out of it
        let pc = Pos2::new(a.x - vw * 0.25, (a.y + b.y) / 2.0);
        let pid = self.annots.add_tagged(k0.clone(), Shape::Ellipse(pc - Vec2::new(vw * 0.3, vh * 0.35), pc + Vec2::new(vw * 0.3, vh * 0.35)), role(Role::Muscle));
        self.annots.begin_edit(&k0);
        self.annots.erase(&k0, pc + Vec2::new(vw * 0.3, 0.0), vw * 0.15, vw * 0.15, (f.width, f.height), Some(pid));
        // level box on the sagittal pane around where the axial plane cuts it
        let ga = self.views[0].geoms.get(self.views[0].index).copied().flatten();
        let gs = self.views[1].geoms.get(self.views[1].index).copied().flatten();
        if let (Some(ga), Some(gs)) = (ga, gs) {
            if let Some(((x0, y0), (x1, y1))) = gs.intersect(&ga) {
                let c = Pos2::new(((x0 + x1) / 2.0) as f32, ((y0 + y1) / 2.0) as f32);
                let mut t = role(Role::Level);
                t.level = Some(4);
                self.annots.add_tagged(k1, Shape::Rect(c - Vec2::new(22.0, 12.0), c + Vec2::new(22.0, 12.0)), t);
            }
        }
        self.annots.selected = None;
        self.show_bone = true;
        self.show_quant = true;
        self.test_bone = false;
    }

    /// "Partial erase" button and its brush settings (tool bar, analysis panel, Bone ROI panel).
    fn erase_controls(&mut self, ui: &mut egui::Ui) {
        if ui
            .selectable_label(self.tool == Tool::Erase, RichText::new("✂ 부분 지우기").color(Color32::from_rgb(255, 150, 150)))
            .on_hover_text("ROI 위를 문질러 그 부분만 지웁니다 (X). 전부 지우면 ROI가 없어집니다. 되돌리기: Ctrl+Z")
            .clicked()
        {
            self.set_tool(Tool::Erase);
        }
        if self.tool == Tool::Erase {
            ui.add(egui::DragValue::new(&mut self.erase_mm).range(0.5..=30.0).speed(0.1).prefix("반지름 ").suffix(" mm"))
                .on_hover_text("지우개 크기 (반지름, mm)");
            ui.checkbox(&mut self.erase_selected_only, "선택 ROI만")
                .on_hover_text("켜면 선택된 ROI만 지웁니다 (겹친 ROI 중 하나만 고칠 때)");
        }
    }

    /// Where image `k` lies (any series in the library), cached until the library changes.
    fn key_info(&self, k: &AKey) -> Option<KeyInfo> {
        {
            let c = self.key_info.borrow();
            if !c.is_empty() {
                return c.get(k).cloned();
            }
        }
        let mut c = self.key_info.borrow_mut();
        for r in self.lib.all_series() {
            let Some(s) = self.lib.series(r) else { continue };
            let fr = s.frame_of_ref();
            let desc = format!("{}{}", s.number.map(|n| format!("Se {n} ")).unwrap_or_default(), s.desc);
            for (i, (key, g)) in s.stack().into_iter().zip(s.stack_geoms()).enumerate() {
                c.insert(key, KeyInfo { geom: g, frame_of_ref: fr.clone(), desc: desc.clone(), index: i });
            }
        }
        c.get(k).cloned()
    }


    /// Spine level of the plane `g`: the sagittal level box this plane passes through (the one
    /// whose centre is closest to the plane when it cuts several).
    fn level_for_plane(&self, g: &Geom, my_for: &str) -> Option<u8> {
        let n = g.normal();
        let d0 = dot(g.ipp, n);
        let mut best: Option<(f64, u8)> = None;
        for (k, a) in self.annots.iter() {
            if a.tag.role != Role::Level {
                continue;
            }
            let Some(l) = a.tag.level else { continue };
            let Some(info) = self.key_info(k) else { continue };
            let Some(lg) = info.geom else { continue };
            if lg.parallel_to(g) {
                continue;
            }
            if !my_for.is_empty() && !info.frame_of_ref.is_empty() && my_for != info.frame_of_ref {
                continue;
            }
            let pts: Vec<Pos2> = match &a.shape {
                Shape::Mask(_) => annot::roi_points(&a.shape, (lg.cols, lg.rows)),
                s => annot::polygon_of(s).unwrap_or_default(),
            };
            if pts.is_empty() {
                continue;
            }
            let (mut lo, mut hi, mut sum) = (f64::MAX, f64::MIN, 0.0);
            for p in &pts {
                let s = dot(lg.to_patient(p.x as f64 - 0.5, p.y as f64 - 0.5), n) - d0;
                lo = lo.min(s);
                hi = hi.max(s);
                sum += s;
            }
            if lo <= 0.0 && hi >= 0.0 {
                let score = (sum / pts.len() as f64).abs();
                if best.map(|b| score < b.0).unwrap_or(true) {
                    best = Some((score, l));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// The vertebra ROI that slice `idx` of pane `vi` is referred to: on the same image, or
    /// else the nearest one on a parallel plane within 15 mm (any series, same frame of reference).
    fn vertebra_ref(&self, vi: usize, idx: usize) -> Option<VertRef> {
        let v = &self.views[vi];
        let key = v.stack.get(idx)?.clone();
        let my = v.geoms.get(idx).copied().flatten();
        let dims = my.map(|g| (g.cols, g.rows)).unwrap_or(v.last_dims);
        let own: Vec<Pos2> = self
            .annots
            .list(&key)
            .iter()
            .filter(|a| a.tag.role == Role::Vertebra)
            .flat_map(|a| annot::roi_points(&a.shape, dims))
            .collect();
        if !own.is_empty() {
            let c = centroid(&own);
            return Some(VertRef { com_px: c, com_pt: my.map(|g| g.to_patient(c.x as f64 - 0.5, c.y as f64 - 0.5)) });
        }
        let my = my?;
        let mut best: Option<(f64, [f64; 3])> = None;
        for (k, a) in self.annots.iter() {
            if a.tag.role != Role::Vertebra {
                continue;
            }
            let Some(info) = self.key_info(k) else { continue };
            let Some(g) = info.geom else { continue };
            if !g.parallel_to(&my) || (!v.frame_of_ref.is_empty() && !info.frame_of_ref.is_empty() && v.frame_of_ref != info.frame_of_ref) {
                continue;
            }
            let d = quant::plane_distance(&my, &g);
            if d > 15.0 || best.map(|b| d >= b.0).unwrap_or(false) {
                continue;
            }
            let pts = annot::roi_points(&a.shape, (g.cols, g.rows));
            if pts.is_empty() {
                continue;
            }
            let c = centroid(&pts);
            best = Some((d, g.to_patient(c.x as f64 - 0.5, c.y as f64 - 0.5)));
        }
        let (_, w) = best?;
        let (x, y) = my.to_pixel(w);
        Some(VertRef { com_px: Pos2::new(x as f32 + 0.5, y as f32 + 0.5), com_pt: Some(w) })
    }

    /// Level / side / anterior-posterior of ROI `a` on slice `idx` of pane `vi`: what was set by
    /// hand, otherwise worked out automatically (level from the sagittal level boxes; side and
    /// anterior/posterior from where the ROI's centre of mass lies against the vertebra's).
    fn effective_tag(&self, vi: usize, idx: usize, a: &Ann, dims: (u32, u32)) -> EffTag {
        let mut e = EffTag::default();
        let v = &self.views[vi];
        let g = v.geoms.get(idx).copied().flatten();
        e.level = match a.tag.level {
            Some(l) => Some((l, true)),
            None => {
                // a level set by hand on the vertebra ROI of this image counts for the whole slice
                let from_vert = v
                    .stack
                    .get(idx)
                    .and_then(|k| self.annots.list(k).iter().find(|x| x.tag.role == Role::Vertebra && x.tag.level.is_some()).and_then(|x| x.tag.level));
                from_vert.map(|l| (l, false)).or_else(|| g.and_then(|g| self.level_for_plane(&g, &v.frame_of_ref)).map(|l| (l, false)))
            }
        };
        if a.tag.role == Role::Level {
            return e;
        }
        e.side = a.tag.side.map(|s| (s, true));
        e.ap = a.tag.ap.map(|x| (x, true));
        if a.tag.role == Role::Vertebra || (e.side.is_some() && e.ap.is_some()) {
            return e;
        }
        let Some(vr) = self.vertebra_ref(vi, idx) else { return e };
        let pts = annot::roi_points(&a.shape, dims);
        if pts.is_empty() {
            return e;
        }
        let c = centroid(&pts);
        // DICOM patient axes: +x = patient's left, +y = posterior
        let (dx, dy) = match (g, vr.com_pt) {
            (Some(g), Some(vp)) => {
                let w = g.to_patient(c.x as f64 - 0.5, c.y as f64 - 0.5);
                (w[0] - vp[0], w[1] - vp[1])
            }
            _ => ((c.x - vr.com_px.x) as f64, (c.y - vr.com_px.y) as f64),
        };
        if e.side.is_none() {
            e.side = Some((if dx.abs() < 5.0 { Side::Mid } else if dx > 0.0 { Side::Lt } else { Side::Rt }, false));
        }
        if e.ap.is_none() {
            e.ap = Some((if dy > 0.0 { Ap::Posterior } else { Ap::Anterior }, false));
        }
        e
    }

    /// Values of `kind` (in display units, NaN where none) at pixel centres `pts` of slice `idx`
    /// of pane `vi`: from the image itself or from the same-plane image of that kind.
    fn sample_kind(&self, vi: usize, idx: usize, kind: MapKind, pts: &[Pos2]) -> Result<Vec<f64>, String> {
        let v = &self.views[vi];
        let (key, fno) = v.stack.get(idx).cloned().ok_or("영상 없음")?;
        let get = |k: &ImgKey, f: u32| -> Result<(Arc<Image>, usize), String> {
            match self.dec.get(k, false) {
                Entry::Ready(img) if !img.frames.is_empty() => {
                    let fi = (f as usize).min(img.frames.len() - 1);
                    Ok((img, fi))
                }
                Entry::Ready(_) => Err("빈 영상".into()),
                Entry::Loading => Err("불러오는 중...".into()),
                Entry::Failed(r) => Err(r),
            }
        };
        let sample = |f: &Frame, q: Pos2, sc: f64| -> f64 {
            let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
            if x < 0 || y < 0 || x >= f.width as i64 || y >= f.height as i64 {
                return f64::NAN;
            }
            match &f.pixels {
                Pixels::Mono(px) => px[y as usize * f.width as usize + x as usize] as f64 * sc,
                Pixels::Rgb(_) => f64::NAN,
            }
        };
        if kind == v.kind {
            let (img, fi) = get(&key, fno)?;
            let f = &img.frames[fi];
            let sc = v.scale_override.unwrap_or_else(|| quant::detect_scale(kind, f));
            return Ok(pts.iter().map(|p| sample(f, *p, sc)).collect());
        }
        let my = v.geoms.get(idx).copied().flatten().ok_or("위치 정보(DICOM 좌표)가 없습니다")?;
        let uid = v.series_uid.clone().ok_or("시리즈 없음")?;
        let (pk, pf, pg) = self.partner_at(&uid, &v.frame_of_ref, &my, kind).ok_or_else(|| format!("같은 위치의 {} 영상 없음", kind.name()))?;
        let (img, fi) = get(&pk, pf)?;
        let f = &img.frames[fi];
        let sc = quant::detect_scale(kind, f);
        Ok(pts.iter().map(|p| sample(f, quant::map_point(*p, &my, &pg), sc)).collect())
    }

    fn band_label(&self, b: usize) -> String {
        let e = self.band_edges;
        let cm = |mm: f64| mm / 10.0;
        match b {
            0 => format!("0–{:.1}cm", cm(e[0])),
            1 => format!("{:.1}–{:.1}cm", cm(e[0]), cm(e[1])),
            2 => format!("{:.1}–{:.1}cm", cm(e[1]), cm(e[2])),
            _ => format!("{:.1}cm+", cm(e[2])),
        }
    }

    /// `slice_zones`, kept until the ROIs or settings change (not kept while images still load).
    fn slice_zones_cached(&self, vi: usize, idx: usize) -> Result<Rc<SliceZones>, String> {
        let key = self.views[vi].stack.get(idx).cloned().ok_or("영상 없음")?;
        let v = &self.views[vi];
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (self.annots.rev, self.band_edges.map(|x| x.to_bits()), self.bone_div_angle.to_bits(), self.r2_mask_on, self.r2_threshold(vi).to_bits()).hash(&mut hs);
            (v.series_uid.clone(), v.kind.name(), v.scale_override.map(|s| s.to_bits())).hash(&mut hs);
            hs.finish()
        };
        if let Some((s, z)) = self.zone_cache.borrow().get(&key) {
            if *s == sig {
                return Ok(z.clone());
            }
        }
        let z = Rc::new(self.slice_zones(vi, idx)?);
        if !z.note.iter().any(|n| n.contains("불러오는")) {
            self.zone_cache.borrow_mut().insert(key, (sig, z.clone()));
        }
        Ok(z)
    }

    /// Zones of slice `idx` of pane `vi` with their PDFF and R2* values.
    fn slice_zones(&self, vi: usize, idx: usize) -> Result<SliceZones, String> {
        let v = &self.views[vi];
        let key = v.stack.get(idx).cloned().ok_or("영상 없음")?;
        let img = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => img,
            Entry::Failed(r) => return Err(r),
            _ => return Err("불러오는 중...".into()),
        };
        let f0 = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
        let dims = (f0.width, f0.height);
        let (w, h) = (dims.0 as usize, dims.1 as usize);
        let g = v.geoms.get(idx).copied().flatten();
        let (sx, sy) = g.map(|g| (g.col_sp, g.row_sp)).or(img.pixel_spacing.map(|(r, c)| (c, r))).unwrap_or((1.0, 1.0));
        let mut vmask = vec![false; w * h];
        let mut mmask = vec![false; w * h];
        let mut manual_level = None;
        for a in self.annots.list(&key) {
            let m = match a.tag.role {
                Role::Vertebra => {
                    manual_level = manual_level.or(a.tag.level);
                    &mut vmask
                }
                Role::Muscle => &mut mmask,
                _ => continue,
            };
            for p in annot::roi_points(&a.shape, dims) {
                m[p.y as usize * w + p.x as usize] = true;
            }
        }
        let vpts: Vec<Pos2> = (0..w * h).filter(|i| vmask[*i]).map(|i| Pos2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect();
        if vpts.is_empty() {
            return Err("이 영상에 척추뼈 ROI가 없습니다".into());
        }
        let has_muscle = mmask.iter().any(|b| *b);
        let dist = quant::distance_mm(&vmask, w, h, sx, sy);
        let com = centroid(&vpts);
        let e = self.band_edges;
        let ang = self.bone_div_angle as f64;
        let (ca, sa) = (ang.cos(), ang.sin());
        let com3 = g.map(|g| g.to_patient(com.x as f64 - 0.5, com.y as f64 - 0.5));
        // side: patient-left (0) vs right (1) of the vertebra centre, along a line tilted by the
        // user angle; done in patient coordinates so image rotation does not matter
        let side_of = |p: Pos2| -> usize {
            let (dx, dy) = match (g, com3) {
                (Some(g), Some(c)) => {
                    let q = g.to_patient(p.x as f64 - 0.5, p.y as f64 - 0.5);
                    (q[0] - c[0], q[1] - c[1])
                }
                _ => ((p.x - com.x) as f64, (p.y - com.y) as f64),
            };
            if dx * ca + dy * sa >= 0.0 { 0 } else { 1 }
        };
        // muscle pixels only (whole band to 2 cm when no muscle ROI), by side and distance band
        let mut zpts: Vec<Vec<Pos2>> = vec![vec![]; NZ];
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if vmask[i] {
                    continue;
                }
                let d = dist[i] as f64;
                let inside = if has_muscle { mmask[i] } else { d <= e[2] };
                if !inside {
                    continue;
                }
                let band = if d <= e[0] { 0 } else if d <= e[1] { 1 } else if d <= e[2] { 2 } else { 3 };
                if !has_muscle && band == 3 {
                    continue;
                }
                let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                zpts[side_of(p) * NBAND + band].push(p);
            }
        }
        let mut all: Vec<Pos2> = vpts.clone();
        for zp in &zpts {
            all.extend_from_slice(zp);
        }
        let mut note = Vec::new();
        let pd = self.sample_kind(vi, idx, MapKind::Pdff, &all);
        let r2 = self.sample_kind(vi, idx, MapKind::R2Star, &all);
        if let Err(e) = &pd {
            note.push(format!("PDFF: {e}"));
        }
        if let Err(e) = &r2 {
            note.push(format!("R2*: {e}"));
        }
        if !has_muscle {
            note.push("근육 ROI가 없어 띠 전체(2 cm까지)로 계산했습니다. 근육만 보려면 '근육 ROI'를 그리세요.".into());
        }
        let thr = self.r2_threshold(vi);
        let mask_on = self.r2_mask_on && r2.is_ok();
        let mut out = SliceZones {
            idx,
            level: manual_level.or_else(|| g.and_then(|g| self.level_for_plane(&g, &v.frame_of_ref))),
            pdff: vec![vec![]; NZ],
            r2: vec![vec![]; NZ],
            dropped: vec![0; NZ],
            area_mm2: vec![0.0; NZ],
            vert_pdff: vec![],
            vert_r2: vec![],
            note,
        };
        let extract = |rng: std::ops::Range<usize>, pv: &mut Vec<f64>, rvv: &mut Vec<f64>, dropped: &mut usize| {
            for j in rng {
                let rv = r2.as_ref().ok().map(|v| v[j]);
                if let Some(r) = rv.filter(|r| r.is_finite()) {
                    rvv.push(r);
                }
                if let Some(p) = pd.as_ref().ok().map(|v| v[j]).filter(|p| p.is_finite()) {
                    if mask_on && rv.map(|r| r > thr).unwrap_or(false) {
                        *dropped += 1;
                    } else {
                        pv.push(p);
                    }
                }
            }
        };
        let mut off = 0;
        let (mut vp, mut vr, mut dz) = (vec![], vec![], 0);
        extract(off..off + vpts.len(), &mut vp, &mut vr, &mut dz);
        out.vert_pdff = vp;
        out.vert_r2 = vr;
        off += vpts.len();
        for z in 0..NZ {
            let n = zpts[z].len();
            let (mut pv, mut rvv, mut d) = (vec![], vec![], 0);
            extract(off..off + n, &mut pv, &mut rvv, &mut d);
            out.pdff[z] = pv;
            out.r2[z] = rvv;
            out.dropped[z] = d;
            out.area_mm2[z] = n as f64 * sx * sy;
            off += n;
        }
        Ok(out)
    }

    /// Distance-band rings around the vertebra, and the user-rotatable left/right divider.
    #[allow(clippy::too_many_arguments)]
    fn draw_bands(&self, painter: &egui::Painter, vi: usize, idx: usize, akey: &AKey, dims: (u32, u32), spacing: Option<(f64, f64)>, to_screen: &dyn Fn(Pos2) -> Pos2) {
        if !self.annots.list(akey).iter().any(|a| a.tag.role == Role::Vertebra) {
            return;
        }
        let g = self.views[vi].geoms.get(idx).copied().flatten();
        let (sx, sy) = g.map(|g| (g.col_sp, g.row_sp)).or(spacing.map(|(r, c)| (c, r))).unwrap_or((1.0, 1.0));
        let edges = self.band_edges;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (self.annots.rev, edges.map(|x| x.to_bits()), dims, sx.to_bits(), sy.to_bits()).hash(&mut hs);
            hs.finish()
        };
        let cached = self.band_cache.borrow().get(akey).filter(|c| c.0 == sig).map(|c| c.1.clone());
        let bo = match cached {
            Some(b) => b,
            None => {
                let (w, h) = (dims.0 as usize, dims.1 as usize);
                let mut vmask = vec![false; w * h];
                let mut vpts = Vec::new();
                for a in self.annots.list(akey) {
                    if a.tag.role == Role::Vertebra {
                        for p in annot::roi_points(&a.shape, dims) {
                            vmask[p.y as usize * w + p.x as usize] = true;
                            vpts.push(p);
                        }
                    }
                }
                if vpts.is_empty() {
                    return;
                }
                let dist = quant::distance_mm(&vmask, w, h, sx, sy);
                let ring = |lim: f64| {
                    let pts: Vec<Pos2> = (0..w * h).filter(|i| (dist[*i] as f64) <= lim).map(|i| Pos2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect();
                    annot::Mask::from_points(&pts).edges()
                };
                let _ = &vpts;
                let b = Rc::new(BandOutline { rings: edges.iter().map(|e| ring(*e)).collect() });
                let mut c = self.band_cache.borrow_mut();
                if c.len() > 64 {
                    c.clear();
                }
                c.insert(akey.clone(), (sig, b.clone()));
                b
            }
        };
        for (ei, segs) in bo.rings.iter().enumerate() {
            let k = BAND_COLORS[ei.min(NBAND - 1)];
            let col = Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), 200);
            for [a, b] in segs.iter() {
                painter.line_segment([to_screen(*a), to_screen(*b)], Stroke::new(1.0_f32, col));
            }
        }
        if let Some(div) = self.bone_divider(vi, idx, akey, dims) {
            let col = Color32::from_rgb(255, 220, 90);
            painter.extend(egui::Shape::dashed_line(&[to_screen(div.end_a), to_screen(div.end_p)], Stroke::new(1.8_f32, col), 7.0, 5.0));
            for (e, lbl) in [(div.end_a, "앞 A"), (div.end_p, "뒤 P")] {
                let sp = to_screen(e);
                painter.circle_filled(sp, 5.5, col);
                painter.circle_stroke(sp, 5.5, Stroke::new(1.0_f32, Color32::BLACK));
                shadow_text(painter, sp + Vec2::new(9.0, 0.0), Align2::LEFT_CENTER, lbl, 12.0, col);
            }
            let c = to_screen(div.com);
            painter.line_segment([c - Vec2::new(5.0, 0.0), c + Vec2::new(5.0, 0.0)], Stroke::new(1.5_f32, col));
            painter.line_segment([c - Vec2::new(0.0, 5.0), c + Vec2::new(0.0, 5.0)], Stroke::new(1.5_f32, col));
            shadow_text(painter, to_screen(div.lt), Align2::CENTER_CENTER, "좌 Lt", 14.0, SIDE_COLORS[0]);
            shadow_text(painter, to_screen(div.rt), Align2::CENTER_CENTER, "우 Rt", 14.0, SIDE_COLORS[1]);
        }
    }

    /// The left/right divider line (anterior/posterior ends and Lt/Rt label points) in image pixels.
    fn bone_divider(&self, vi: usize, idx: usize, akey: &AKey, dims: (u32, u32)) -> Option<Divider> {
        let vpts: Vec<Pos2> = self.annots.list(akey).iter().filter(|a| a.tag.role == Role::Vertebra).flat_map(|a| annot::roi_points(&a.shape, dims)).collect();
        if vpts.is_empty() {
            return None;
        }
        let com = centroid(&vpts);
        let g = self.views[vi].geoms.get(idx).copied().flatten();
        let ang = self.bone_div_angle as f64;
        let (ca, sa) = (ang.cos(), ang.sin());
        let d = (self.band_edges[2] + 18.0).max(25.0);
        let lab = self.band_edges[2] + 11.0;
        let (end_a, end_p, lt, rt) = match g {
            Some(g) => {
                let base = g.to_patient(com.x as f64 - 0.5, com.y as f64 - 0.5);
                let map = |vx: f64, vy: f64| -> Pos2 {
                    let (x, y) = g.to_pixel([base[0] + vx, base[1] + vy, base[2]]);
                    Pos2::new(x as f32 + 0.5, y as f32 + 0.5)
                };
                // divider dir (A<->P) = (-sin, cos); side axis (patient left) = (cos, sin)
                (map(sa * d, -ca * d), map(-sa * d, ca * d), map(ca * lab, sa * lab), map(-ca * lab, -sa * lab))
            }
            None => {
                let dir = Vec2::new(-sa as f32, ca as f32);
                let ax = Vec2::new(ca as f32, sa as f32);
                (com + dir * d as f32, com - dir * d as f32, com + ax * lab as f32, com - ax * lab as f32)
            }
        };
        Some(Divider { com, end_a, end_p, lt, rt })
    }

    /// Tilt the divider so one end points at pixel `target`.
    fn set_divider_angle(&mut self, vi: usize, idx: usize, akey: &AKey, dims: (u32, u32), target: Pos2) {
        let vpts: Vec<Pos2> = self.annots.list(akey).iter().filter(|a| a.tag.role == Role::Vertebra).flat_map(|a| annot::roi_points(&a.shape, dims)).collect();
        if vpts.is_empty() {
            return;
        }
        let com = centroid(&vpts);
        let g = self.views[vi].geoms.get(idx).copied().flatten();
        let (vx, vy) = match g {
            Some(g) => {
                let b = g.to_patient(com.x as f64 - 0.5, com.y as f64 - 0.5);
                let t = g.to_patient(target.x as f64 - 0.5, target.y as f64 - 0.5);
                (t[0] - b[0], t[1] - b[1])
            }
            None => ((target.x - com.x) as f64, (target.y - com.y) as f64),
        };
        if vx.hypot(vy) < 1e-3 {
            return;
        }
        let mut th = (-vx).atan2(vy);
        while th > std::f64::consts::FRAC_PI_2 {
            th -= std::f64::consts::PI;
        }
        while th < -std::f64::consts::FRAC_PI_2 {
            th += std::f64::consts::PI;
        }
        let lim = 60f64.to_radians();
        self.bone_div_angle = th.clamp(-lim, lim) as f32;
    }

    /// Numeric value of a metric (for graphs): this image's value (R2* hiding applied) or another
    /// map's value at the same place.
    fn metric_stats(&self, a: usize, m: Metric, pts: &[Pos2], own: &Frame) -> Option<quant::Stats> {
        let kind = self.views[a].kind;
        match m {
            Metric::Own => {
                let (v, sc) = self.values_at(a, kind, pts, own)?;
                let vals: Vec<f64> = match self.r2_keep(a, pts, own) {
                    Some((keep, _)) => v.into_iter().zip(keep).filter(|(x, k)| *k && x.is_finite()).map(|(x, _)| x).collect(),
                    None => v.into_iter().filter(|x| x.is_finite()).collect(),
                };
                quant::stats(&vals, sc)
            }
            Metric::MapOf(k) => {
                let (v, sc) = self.values_at(a, k, pts, own)?;
                quant::stats(&v.into_iter().filter(|x| x.is_finite()).collect::<Vec<_>>(), sc)
            }
            _ => None,
        }
    }

    fn bone_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("▣ Bone ROI");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기").clicked() {
                    self.show_bone = false;
                }
            });
        });
        ui.label(
            RichText::new("척추뼈와 근육을 자유 ROI로 그리면, 뼈 경계에서 가까운 띠와 바깥 띠(각각 앞/뒤)의 PDFF(IDEAL IQ)·R2*를 그래프로 보여줍니다.")
                .small()
                .weak(),
        );

        // 1. drawing
        ui.separator();
        ui.label(RichText::new("1. Axial 영상에 그리기 (자유 ROI)").strong());
        ui.horizontal_wrapped(|ui| {
            for (role, label, tip) in [
                (Role::Vertebra, "▣ 척추뼈 ROI", "척추체(뼈) 둘레를 끌어서 그립니다. 띠·앞뒤 기준과 Rt/Lt 자동 분류의 기준이 됩니다."),
                (Role::Muscle, "💪 근육 ROI", "근육(척추 주위근 등)을 그립니다. 여러 개 그리면 합쳐 '근육 전체'가 됩니다."),
            ] {
                let on = self.tool == Tool::Annot(AnnTool::Freehand) && self.draw_role == role;
                if ui.selectable_label(on, RichText::new(label).color(role.color())).on_hover_text(tip).clicked() {
                    self.draw_role = role;
                    self.set_tool(Tool::Annot(AnnTool::Freehand));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            self.erase_controls(ui);
            if ui.small_button("⟲ 되돌리기").on_hover_text("Ctrl+Z").clicked() {
                self.cmd_undo();
            }
        });
        ui.label(RichText::new("슬라이스마다 ROI를 더 그리거나(추가) 부분 지우기로 깎아낼 수 있습니다. 같은 영상의 같은 종류 ROI는 합쳐서 계산합니다.").small().weak());

        // 2. level boxes
        ui.separator();
        ui.label(RichText::new("2. 레벨 박스 (Sagittal)").strong());
        ui.label(
            RichText::new("Sagittal 영상에 척추 높이마다 박스를 그리고 레벨을 정해 두면, 그 박스를 지나는 Axial 영상의 ROI가 그 레벨로 자동 분류됩니다.")
                .small()
                .weak(),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("다음 레벨");
            egui::ComboBox::from_id_salt("next_level").width(56.0).selected_text(LEVELS[self.next_level as usize]).show_ui(ui, |ui| {
                for (i, n) in LEVELS.iter().enumerate() {
                    ui.selectable_value(&mut self.next_level, i as u8, *n);
                }
            });
            let col = Role::Level.color();
            let on_box = self.tool == Tool::Annot(AnnTool::Rect) && self.draw_role == Role::Level;
            if ui.selectable_label(on_box, RichText::new("□ 레벨 박스 그리기").color(col)).on_hover_text("Sagittal 영상에서 척추 하나를 끌어서 감쌉니다. 그릴 때마다 다음 레벨로 넘어갑니다.").clicked() {
                self.draw_role = Role::Level;
                self.set_tool(Tool::Annot(AnnTool::Rect));
            }
            let on_free = self.tool == Tool::Annot(AnnTool::Freehand) && self.draw_role == Role::Level;
            if ui.selectable_label(on_free, RichText::new("✏ 자유형").color(col)).on_hover_text("레벨 영역을 자유 ROI로 그립니다").clicked() {
                self.draw_role = Role::Level;
                self.set_tool(Tool::Annot(AnnTool::Freehand));
            }
        });
        let mut boxes: Vec<(AKey, u64, RoiTag, String)> = self
            .annots
            .iter()
            .filter(|(k, a)| a.tag.role == Role::Level && self.key_info(k).is_some())
            .map(|(k, a)| (k.clone(), a.id, a.tag, self.key_info(k).map(|i| format!("{} · {}번 영상", i.desc, i.index + 1)).unwrap_or_default()))
            .collect();
        boxes.sort_by_key(|b| (b.2.level.unwrap_or(99), b.1));
        if boxes.is_empty() {
            ui.label(RichText::new("레벨 박스가 없습니다. (없으면 레벨은 ROI마다 직접 고를 수 있습니다)").small().weak());
        }
        let mut changes: Vec<(AKey, u64, RoiTag)> = Vec::new();
        let mut deletes: Vec<(AKey, u64)> = Vec::new();
        let mut goto: Option<AKey> = None;
        for (k, id, tag, where_) in &boxes {
            ui.horizontal(|ui| {
                let mut t = *tag;
                egui::ComboBox::from_id_salt(("lvbox", *id))
                    .width(52.0)
                    .selected_text(RichText::new(t.level.map(|l| LEVELS[l as usize]).unwrap_or("?")).color(Role::Level.color()))
                    .show_ui(ui, |ui| {
                        for (i, n) in LEVELS.iter().enumerate() {
                            ui.selectable_value(&mut t.level, Some(i as u8), *n);
                        }
                    });
                if ui.small_button("보기").on_hover_text("이 박스가 있는 영상으로 이동").clicked() {
                    goto = Some(k.clone());
                }
                if ui.small_button("🗑").on_hover_text("이 레벨 박스 지우기").clicked() {
                    deletes.push((k.clone(), *id));
                }
                ui.label(RichText::new(where_).small().weak());
                if t != *tag {
                    changes.push((k.clone(), *id, t));
                }
            });
        }
        for (k, id, t) in changes {
            self.annots.set_tag(&k, id, t);
        }
        for (k, id) in deletes {
            self.annots.delete(&k, id);
        }
        if let Some(k) = goto {
            let visible = self.rows * self.cols;
            if let Some((vi, i)) = (0..visible).find_map(|vi| self.views[vi].stack.iter().position(|x| *x == k).map(|i| (vi, i))) {
                self.views[vi].index = i;
                self.active = vi;
            } else {
                self.message = "그 박스가 있는 시리즈를 화면에 띄운 뒤 다시 누르세요.".into();
            }
        }

        // 3. distance bands + rotatable left/right divider
        ui.separator();
        ui.label(RichText::new("3. 거리 띠와 좌우 나눔").strong());
        ui.horizontal(|ui| {
            ui.label("띠 경계");
            for (i, name) in ["0.5cm", "1cm", "2cm"].iter().enumerate() {
                ui.add(egui::DragValue::new(&mut self.band_edges[i]).range(2.0..=80.0).speed(0.2).suffix(" mm")).on_hover_text(format!("{name} 경계"));
            }
        });
        if self.band_edges[1] <= self.band_edges[0] {
            self.band_edges[1] = self.band_edges[0] + 1.0;
        }
        if self.band_edges[2] <= self.band_edges[1] {
            self.band_edges[2] = self.band_edges[1] + 1.0;
        }
        ui.horizontal(|ui| {
            ui.label("좌우 나눔선 기울기");
            let mut deg = self.bone_div_angle.to_degrees();
            if ui.add(egui::Slider::new(&mut deg, -60.0..=60.0).suffix("\u{00b0}")).changed() {
                self.bone_div_angle = deg.to_radians();
            }
            if ui.small_button("0\u{00b0}").clicked() {
                self.bone_div_angle = 0.0;
            }
        });
        ui.checkbox(&mut self.show_bands, "영상에 띠·좌우 나눔선 표시");
        ui.label(RichText::new("영상의 노란 선 양 끝(A·P)을 마우스로 끌어 좌우를 정확히 나눌 수 있습니다. 거리는 척추뼈 ROI 경계에서 잰 실제 거리입니다.").small().weak());
        let thr_txt = format!("{:.0}", self.r2_threshold(self.bone_vi.min(3)));
        ui.checkbox(&mut self.r2_mask_on, format!("R2* 높은 픽셀(> {thr_txt} 1/s)은 PDFF에서 빼기"))
            .on_hover_text("뼈·금속 주변처럼 R2*가 높아 PDFF를 믿기 어려운 픽셀을 뺍니다.");

        // 4. which pane to analyse (thick yellow box marks it on screen)
        ui.separator();
        let visible = self.rows * self.cols;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("분석할 창").strong());
            for pi in 0..visible {
                let has = self.views[pi].stack.iter().any(|k| self.annots.list(k).iter().any(|x| x.tag.role == Role::Vertebra));
                let mut t = RichText::new(format!("창 {}", pi + 1));
                if has {
                    t = t.color(Color32::from_rgb(255, 215, 40));
                }
                if ui.add_enabled(!self.views[pi].stack.is_empty(), egui::SelectableLabel::new(self.bone_pin == Some(pi), t)).on_hover_text("이 창의 영상으로 리포트를 만듭니다 (척추뼈 ROI가 있는 창은 노란 글씨)").clicked() {
                    self.bone_pin = Some(pi);
                }
            }
            if ui.selectable_label(self.bone_pin.is_none(), "자동").on_hover_text("척추뼈 ROI가 있는 창을 자동으로 고릅니다").clicked() {
                self.bone_pin = None;
            }
        });
        let vi = match self.bone_pin {
            Some(pp) if pp < visible && !self.views[pp].stack.is_empty() => pp,
            _ => (0..visible)
                .find(|vi| self.views[*vi].stack.iter().any(|k| self.annots.list(k).iter().any(|x| x.tag.role == Role::Vertebra)))
                .unwrap_or(self.active.min(visible.saturating_sub(1))),
        };
        self.bone_vi = vi;
        ui.label(RichText::new(format!("창 {} · {}", vi + 1, self.views[vi].title)).small().color(Color32::from_rgb(255, 215, 40)));
        if self.views[vi].stack.is_empty() {
            ui.label("영상이 없습니다.");
            return;
        }
        let n_img = self.views[vi].stack.len();
        let slices: Vec<usize> = (0..n_img).filter(|i| self.annots.list(&self.views[vi].stack[*i]).iter().any(|x| x.tag.role == Role::Vertebra)).collect();
        if slices.is_empty() {
            ui.label("이 창의 시리즈에 척추뼈 ROI가 없습니다. 위 '척추뼈 ROI'로 Axial 영상에 그리세요.");
            return;
        }
        let results: Vec<Rc<SliceZones>> = slices.iter().filter_map(|i| self.slice_zones_cached(vi, *i).ok()).collect();
        if results.iter().any(|z| z.note.iter().any(|n| n.contains("불러오는"))) || results.len() < slices.len() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        let cur = self.views[vi].index;
        let lv = |l: Option<u8>| l.map(|l| LEVELS[l as usize].to_string()).unwrap_or_else(|| "레벨 미지정".into());
        let band_labels: Vec<String> = (0..NBAND).map(|b| self.band_label(b)).collect();
        let st = |v: &[f64]| quant::stats(v, 1.0).map(|s| (s.mean, s.sd, s.n));

        // --- current cut: the intuitive Lt vs Rt report
        ui.separator();
        match results.iter().find(|z| z.idx == cur) {
            Some(z) => {
                ui.label(RichText::new(format!("현재 영상 {}/{} · {}", cur + 1, n_img, lv(z.level))).size(15.0).strong().color(Color32::from_rgb(255, 215, 40)));
                for n in &z.note {
                    ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 200, 120)));
                }
                ui.label(RichText::new("근육 지방분율 PDFF(%) — 뼈에서 멀어지는 순서. 숫자가 클수록 지방이 많습니다 (초록=적음, 빨강=많음).").small().weak());
                ui.add_space(2.0);
                egui::Grid::new("hcur").spacing([6.0, 3.0]).show(ui, |ui| {
                    ui.label("");
                    for b in &band_labels {
                        ui.label(RichText::new(b).small().strong());
                    }
                    ui.end_row();
                    for side in 0..2 {
                        ui.label(RichText::new(side_name(side)).strong().color(SIDE_COLORS[side]));
                        for b in 0..NBAND {
                            match z.pdff_mean(side, b) {
                                Some(v) => {
                                    ui.label(RichText::new(format!("{v:.1}")).strong().color(Color32::BLACK).background_color(pdff_heat(v)));
                                }
                                None => {
                                    ui.label(RichText::new("–").weak());
                                }
                            }
                        }
                        ui.end_row();
                    }
                    ui.label(RichText::new("좌−우").small().strong());
                    for b in 0..NBAND {
                        match (z.pdff_mean(0, b), z.pdff_mean(1, b)) {
                            (Some(l), Some(r)) => {
                                let d = l - r;
                                let col = if d.abs() < 1.0 { Color32::GRAY } else if d > 0.0 { SIDE_COLORS[0] } else { SIDE_COLORS[1] };
                                ui.label(RichText::new(format!("{d:+.1}")).small().color(col));
                            }
                            _ => {
                                ui.label(RichText::new("–").weak().small());
                            }
                        }
                    }
                    ui.end_row();
                });
                let cats = band_labels.clone();
                let series = vec![("좌 Lt".to_string(), SIDE_COLORS[0]), ("우 Rt".to_string(), SIDE_COLORS[1])];
                let vals: Vec<Vec<Option<(f64, f64, usize)>>> = (0..NBAND).map(|b| vec![st(&z.pdff[b]), st(&z.pdff[NBAND + b])]).collect();
                bar_chart(ui, "PDFF (%) · 현재 영상 좌/우", "%", &cats, &series, &vals, None);
                let overall = |side: usize| -> Option<f64> {
                    let all: Vec<f64> = (0..NBAND).flat_map(|b| z.pdff[side * NBAND + b].clone()).collect();
                    quant::stats(&all, 1.0).map(|s| s.mean)
                };
                if let (Some(l), Some(r)) = (overall(0), overall(1)) {
                    let diff = (l - r).abs();
                    let msg = if diff < 1.5 {
                        format!("좌·우 근육 지방량이 비슷합니다 (좌 {l:.1}% · 우 {r:.1}%).")
                    } else {
                        let name = if l >= r { "좌측" } else { "우측" };
                        format!("{name} 근육에 지방이 더 많습니다 (좌 {l:.1}% vs 우 {r:.1}%, 차이 {diff:.1}%p).")
                    };
                    ui.label(RichText::new(msg).strong());
                }
                if let Some(s2) = quant::stats(&z.vert_pdff, 1.0) {
                    ui.label(RichText::new(format!("척추뼈(참고): PDFF {:.1}%", s2.mean)).small().weak());
                }
                let dropped: usize = z.dropped.iter().sum();
                if dropped > 0 {
                    ui.label(RichText::new(format!("R2* 가림으로 PDFF에서 뺀 픽셀 {dropped}개")).small().weak());
                }
                egui::CollapsingHeader::new(RichText::new("R2* (1/s) · 현재 영상 좌/우").small()).default_open(false).show(ui, |ui| {
                    let valsr: Vec<Vec<Option<(f64, f64, usize)>>> = (0..NBAND).map(|b| vec![st(&z.r2[b]), st(&z.r2[NBAND + b])]).collect();
                    bar_chart(ui, "R2* (1/s)", "1/s", &cats, &series, &valsr, None);
                });
            }
            None => {
                ui.label(RichText::new("현재 영상에는 척추뼈 ROI가 없습니다. 아래 목록에서 다른 영상을 고르거나, 이 영상에 척추뼈 ROI를 그리세요.").color(Color32::from_rgb(240, 200, 120)));
            }
        }

        // --- per slice / per level (collapsible)
        let mut jump: Option<usize> = None;
        egui::CollapsingHeader::new(RichText::new("슬라이스별 · 레벨별 요약").strong()).default_open(false).show(ui, |ui| {
            let mut by_level: std::collections::BTreeMap<u8, [Vec<f64>; 2]> = Default::default();
            for z in &results {
                let e = by_level.entry(z.level.unwrap_or(u8::MAX)).or_default();
                for b in 0..NBAND {
                    e[0].extend_from_slice(&z.pdff[b]);
                    e[1].extend_from_slice(&z.pdff[NBAND + b]);
                }
            }
            let cats: Vec<String> = by_level.keys().map(|l| if *l == u8::MAX { "미지정".into() } else { LEVELS[*l as usize].to_string() }).collect();
            let series = vec![("좌 Lt".to_string(), SIDE_COLORS[0]), ("우 Rt".to_string(), SIDE_COLORS[1])];
            let vals: Vec<Vec<Option<(f64, f64, usize)>>> = by_level.values().map(|e| vec![st(&e[0]), st(&e[1])]).collect();
            bar_chart(ui, "레벨별 근육 PDFF (%) 좌/우", "%", &cats, &series, &vals, None);
            egui::ScrollArea::horizontal().id_salt("bone_table").show(ui, |ui| {
                egui::Grid::new("bone_grid").striped(true).spacing([8.0, 3.0]).show(ui, |ui| {
                    ui.label(RichText::new("영상").small().strong());
                    ui.label(RichText::new("레벨").small().strong());
                    ui.label(RichText::new("좌 평균").small().strong().color(SIDE_COLORS[0]));
                    ui.label(RichText::new("우 평균").small().strong().color(SIDE_COLORS[1]));
                    ui.end_row();
                    for z in &results {
                        let txt = format!("{}{}", z.idx + 1, if z.idx == cur { " ◀" } else { "" });
                        if ui.small_button(txt).clicked() {
                            jump = Some(z.idx);
                        }
                        ui.label(RichText::new(lv(z.level)).small().color(Role::Level.color()));
                        let lm = quant::stats(&(0..NBAND).flat_map(|b| z.pdff[b].clone()).collect::<Vec<_>>(), 1.0).map(|s| format!("{:.1}", s.mean)).unwrap_or("–".into());
                        let rm = quant::stats(&(0..NBAND).flat_map(|b| z.pdff[NBAND + b].clone()).collect::<Vec<_>>(), 1.0).map(|s| format!("{:.1}", s.mean)).unwrap_or("–".into());
                        ui.label(RichText::new(lm).small());
                        ui.label(RichText::new(rm).small());
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(i) = jump {
            self.views[vi].index = i;
            self.active = vi;
            self.sync_from(vi);
        }

        // export
        let title = self.views[vi].title.clone();
        let edges = self.band_edges;
        let mut csv = String::from("\u{feff}series,slice,level,side,band,pixels,area_mm2,pdff_mean,pdff_sd,pdff_median,r2star_mean,r2star_sd,r2star_median,pdff_removed\n");
        let mut text = format!("{title}\nBone ROI · 거리 띠 0–{:.1}/{:.1}/{:.1} cm · 좌우 기울기 {:.0}°{}\n", edges[0] / 10.0, edges[1] / 10.0, edges[2] / 10.0, self.bone_div_angle.to_degrees(), if self.r2_mask_on { format!(" · R2*>{thr_txt} 제외") } else { String::new() });
        let f = |v: Option<quant::Stats>| -> (String, String, String) { v.map(|s| (format!("{:.2}", s.mean), format!("{:.2}", s.sd), format!("{:.2}", s.median))).unwrap_or_default() };
        for z in &results {
            text += &format!("영상 {} · {}\n", z.idx + 1, lv(z.level));
            for side in 0..2 {
                for b in 0..NBAND {
                    let zi = side * NBAND + b;
                    let (pm, ps, pmed) = f(quant::stats(&z.pdff[zi], 1.0));
                    let (rm, rs, rmed) = f(quant::stats(&z.r2[zi], 1.0));
                    let n = z.pdff[zi].len().max(z.r2[zi].len());
                    csv += &format!("\"{title}\",{},{},{},\"{}\",{n},{:.1},{pm},{ps},{pmed},{rm},{rs},{rmed},{}\n", z.idx + 1, lv(z.level), side_name(side), band_labels[b], z.area_mm2[zi], z.dropped[zi]);
                    if !pm.is_empty() {
                        text += &format!("  {} {}: PDFF {pm} ± {ps} % (n={n})\n", side_name(side), band_labels[b]);
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            if ui.button("📋 결과 복사").clicked() {
                ui.ctx().copy_text(text.clone());
                self.message = "Bone ROI 결과를 복사했습니다.".into();
                audit("Bone ROI 결과 복사,,");
            }
            if ui.button("💾 CSV 저장...").clicked() {
                if let Some(path) = rfd::FileDialog::new().set_file_name("bone-roi-결과.csv").add_filter("CSV", &["csv"]).save_file() {
                    self.message = match std::fs::write(&path, &csv) {
                        Ok(_) => format!("Bone ROI 결과를 저장했습니다: {}", path.display()),
                        Err(e) => format!("저장하지 못했습니다: {e}"),
                    };
                    audit(&format!("Bone ROI 결과 저장,{},", path.display()));
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("자동 분류(레벨·좌우)는 1차 추정입니다. 좌우 나눔선 기울기로 정확히 맞출 수 있습니다.").small().color(Color32::from_rgb(240, 200, 120)));
    }

    fn quant_panel(&mut self, ui: &mut egui::Ui) {
        let a = self.active;
        ui.horizontal(|ui| {
            ui.heading("📊 Muscle analysis");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기 (Q)").clicked() {
                    self.show_quant = false;
                }
            });
        });
        ui.label(RichText::new("정량 분석 · PDFF·R2*·HU의 ROI 수치와 그래프").small().weak());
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
        let dims = (frame.width, frame.height);
        let idx = self.views[a].index;
        let anns: Vec<Ann> = self.annots.list(&akey).iter().filter(|x| annot::is_area(&x.shape) && x.tag.role != Role::Level).cloned().collect();
        let rois: Vec<(Ann, Vec<Pos2>, EffTag)> = anns
            .into_iter()
            .map(|x| {
                let pts = annot::roi_points(&x.shape, dims);
                let e = self.effective_tag(a, idx, &x, dims);
                (x, pts, e)
            })
            .collect();
        let mut report = String::new();
        if rois.is_empty() {
            ui.label("이 영상에 ROI가 없습니다. 아래 도구로 영역을 그리면 바로 값이 나옵니다.");
        }
        ui.horizontal_wrapped(|ui| {
            for t in [AnnTool::Ellipse, AnnTool::Rect, AnnTool::Freehand] {
                if ui.selectable_label(self.tool == Tool::Annot(t) && self.draw_role == Role::General, t.label()).clicked() {
                    self.draw_role = Role::General;
                    self.set_tool(Tool::Annot(t));
                }
            }
            self.erase_controls(ui);
        });
        let spacing = img.pixel_spacing;
        let roi_title = |i: usize, x: &Ann, e: &EffTag| -> String {
            let t = e.text();
            let role = if x.tag.role == Role::General { String::new() } else { format!(" {}", x.tag.role.name()) };
            if t.is_empty() { format!("ROI {}{role}", i + 1) } else { format!("ROI {}{role} · {t}", i + 1) }
        };

        // --- summary: one row per ROI with its class, then graphs
        let chart_metrics: Vec<Metric> = metrics
            .iter()
            .filter(|(m, name, _)| matches!(m, Metric::Own | Metric::MapOf(_)) && !self.metric_off.contains(&(kind, *name)))
            .map(|(m, _, _)| *m)
            .take(2)
            .collect();
        if !rois.is_empty() && !chart_metrics.is_empty() {
            let vals: Vec<Vec<Option<quant::Stats>>> = rois.iter().map(|(_, pts, _)| chart_metrics.iter().map(|m| self.metric_stats(a, *m, pts, frame)).collect()).collect();
            egui::Grid::new("roi_summary").striped(true).spacing([8.0, 3.0]).show(ui, |ui| {
                ui.label(RichText::new("ROI").small().strong());
                ui.label(RichText::new("분류").small().strong());
                for m in &chart_metrics {
                    ui.label(RichText::new(with_unit(&metric_short(kind, *m), metric_unit(kind, *m))).small().strong());
                }
                ui.end_row();
                for (i, (x, _, e)) in rois.iter().enumerate() {
                    ui.label(RichText::new(format!("ROI {}", i + 1)).color(x.tag.role.color()));
                    let t = e.text();
                    let auto = e.level.map(|l| !l.1).unwrap_or(false) || e.side.map(|l| !l.1).unwrap_or(false) || e.ap.map(|l| !l.1).unwrap_or(false);
                    ui.label(RichText::new(if t.is_empty() { "–".into() } else { t }).small())
                        .on_hover_text(if auto { "자동 분류 포함 (아래 ROI별 칸에서 고칠 수 있습니다)" } else { "직접 지정" });
                    for s in &vals[i] {
                        ui.label(match s {
                            Some(s) => RichText::new(format!("{:.1} ± {:.1}", s.mean, s.sd)).strong(),
                            None => RichText::new("–").weak(),
                        });
                    }
                    ui.end_row();
                }
            });
            let cats: Vec<String> = rois
                .iter()
                .enumerate()
                .map(|(i, (_, _, e))| {
                    let mut s = format!("{}", i + 1);
                    if let Some((l, _)) = e.level {
                        s += &format!(" {}", LEVELS[l as usize]);
                    }
                    if let Some((sd, _)) = e.side {
                        if sd != Side::Mid {
                            s += &format!(" {}", sd.name());
                        }
                    }
                    if let Some((ap, _)) = e.ap {
                        s += if ap == Ap::Anterior { " A" } else { " P" };
                    }
                    s
                })
                .collect();
            let colors: Vec<Color32> = rois.iter().map(|(x, _, _)| x.tag.role.color()).collect();
            for (mi, m) in chart_metrics.iter().enumerate() {
                let v: Vec<Vec<Option<(f64, f64, usize)>>> = vals.iter().map(|r| vec![r[mi].map(|s| (s.mean, s.sd, s.n))]).collect();
                let name = metric_short(kind, *m);
                bar_chart(ui, &format!("{} · ROI별", with_unit(&name, metric_unit(kind, *m))), metric_unit(kind, *m), &cats, &[(name, annot::COLOR)], &v, Some(&colors));
            }
        }

        // --- muscle PDFF against the literature bands (muscle ROIs; else every general ROI)
        let pdff_metric = if kind == MapKind::Pdff {
            Some(Metric::Own)
        } else if self.partner(a, MapKind::Pdff).is_some() {
            Some(Metric::MapOf(MapKind::Pdff))
        } else {
            None
        };
        if let Some(m) = pdff_metric {
            let has_muscle = rois.iter().any(|(x, _, _)| x.tag.role == Role::Muscle);
            let graded: Vec<(String, Color32, f64)> = rois
                .iter()
                .enumerate()
                .filter(|(_, (x, _, _))| if has_muscle { x.tag.role == Role::Muscle } else { x.tag.role == Role::General })
                .filter_map(|(i, (x, pts, e))| {
                    let s = self.metric_stats(a, m, pts, frame)?;
                    let t = e.text();
                    let label = if t.is_empty() { format!("ROI {}", i + 1) } else { format!("ROI {} {t}", i + 1) };
                    Some((label, x.tag.role.color(), s.mean))
                })
                .collect();
            if !graded.is_empty() {
                fatgrade::pdff_grade_section(ui, &graded);
            }
        }

        // --- details per ROI (classification can be corrected here)
        let mut tag_changes: Vec<(u64, RoiTag)> = Vec::new();
        let mut roi_deletes: Vec<u64> = Vec::new();
        for (i, (x, pts, e)) in rois.iter().enumerate() {
            let area = annot::roi_area_px(&x.shape) * spacing.map(|(r, c)| r * c).unwrap_or(1.0);
            let area_txt = if spacing.is_some() { format!("{area:.1} mm²") } else { format!("{area:.0} 픽셀²") };
            let title = roi_title(i, x, e);
            report += &format!("{title} (면적 {area_txt}, {} 픽셀)\n", pts.len());
            egui::CollapsingHeader::new(RichText::new(format!("{title} · 면적 {area_txt}")).color(x.tag.role.color()))
                .id_salt(("roi", x.id))
                .default_open(rois.len() == 1)
                .show(ui, |ui| {
                    let mut t = x.tag;
                    if tag_editor(ui, x.id, &mut t, e) {
                        tag_changes.push((x.id, t));
                    }
                    if ui.small_button("🗑 이 ROI 지우기").clicked() {
                        roi_deletes.push(x.id);
                    }
                    for (m, name, rec) in &metrics {
                        if self.metric_off.contains(&(kind, *name)) || (self.basic_only && is_derived(*m)) {
                            continue;
                        }
                        let res = self.metric_value(a, *m, pts, frame);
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
        for (id, t) in tag_changes {
            self.annots.set_tag(&akey, id, t);
        }
        for id in roi_deletes {
            self.annots.delete(&akey, id);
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
                        let mut csv = String::from("\u{feff}series,image,roi,role,level,side,ap,metric,category,value\n");
                        for (i, (x, pts, e)) in rois.iter().enumerate() {
                            let lvl = e.level.map(|l| LEVELS[l.0 as usize]).unwrap_or("");
                            let side = e.side.map(|s| s.0.name()).unwrap_or("");
                            let ap = e.ap.map(|s| s.0.name()).unwrap_or("");
                            for (m, name, _) in &metrics {
                                if self.metric_off.contains(&(kind, *name)) || (self.basic_only && is_derived(*m)) {
                                    continue;
                                }
                                if let Ok(t) = self.metric_value(a, *m, pts, frame) {
                                    let cat = if is_derived(*m) { "분석·연구용" } else { "기본 측정" };
                                    csv += &format!(
                                        "\"{}\",\"{}\",{},{},{lvl},{side},{ap},\"{name}\",\"{cat}\",\"{}\"\n",
                                        self.views[a].title,
                                        key.label(),
                                        i + 1,
                                        x.tag.role.name(),
                                        t.replace('"', "'")
                                    );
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

    /// Zoom pane `vi` (drawn in `rect`) to `z`, keeping the image point under `at` (screen) where
    /// it is: the image grows or shrinks around the mouse, as in a PACS.
    fn zoom_about(&mut self, vi: usize, rect: Rect, at: Pos2, z: f32) {
        let v = &mut self.views[vi];
        let z = z.clamp(0.05, 40.0);
        if !(v.zoom > 0.0) || z == v.zoom {
            v.zoom = z;
            return;
        }
        let c0 = rect.center() + v.pan;
        let c1 = at + (c0 - at) * (z / v.zoom);
        v.pan = c1 - rect.center();
        v.zoom = z;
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
                bl.extend(h.lines().map(|l| l.to_string()));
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
        "컬러 맵, 정량 분석 패널, R2* 가림, 새로 계산하는 지표, 다른 시리즈 ROI 연동, Bone ROI, Multimodal muscle(자동 ROI 포함), Hematoma analysis, CT·조직 분석은 모두 '분석 모듈'에 들어 있습니다. 리본의 [보기] 탭에서 끄면 일반 PACS 뷰어(영상 표시·W/L·길이·각도·ROI 평균 등 기본 측정)로만 동작하고, 분석 모듈을 아예 빼고 만든 기본 뷰어판도 만들 수 있습니다. 인증·허가는 기본 뷰어를 대상으로 하고, 분석 모듈은 연구용 또는 별도 허가 대상으로 나누어 관리할 수 있습니다. 켜고 끈 기록은 접속 기록(audit-log)에 남습니다.",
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

/// Heat colour for a PDFF value: green (little fat) → yellow → red (a lot), scaled 0–40 %.
fn pdff_heat(v: f64) -> Color32 {
    let t = (v / 40.0).clamp(0.0, 1.0) as f32;
    let (r, g) = if t < 0.5 { ((t * 2.0 * 235.0) as u8, 200) } else { (235, (200.0 * (1.0 - (t - 0.5) * 2.0)) as u8) };
    Color32::from_rgb(r.max(80), g.max(60), 70)
}

/// Which image of a pane (its image planes in `geoms`, now showing `current`) should follow a
/// pane that moved to plane `src`: the nearest plane that is parallel to `src`, but only when the
/// image the pane is showing is itself parallel to `src`. A series can contain a stray image of
/// another direction (Siemens MPR series carry a reference image); without the second condition
/// scrolling a sagittal pane would make an axial pane jump to that one image.
#[cfg(test)]
fn sync_target(src: &Geom, current: Option<&Geom>, geoms: &[Option<Geom>]) -> Option<usize> {
    sync_target_from(src, current, None, geoms)
}

/// As `sync_target`; with several images at the same position (b0 / b1000 or echoes of one
/// series) the one nearest the current index wins, so a pane stays on its own b-value / echo.
fn sync_target_from(src: &Geom, current: Option<&Geom>, cur_index: Option<usize>, geoms: &[Option<Geom>]) -> Option<usize> {
    if !current?.parallel_to(src) {
        return None;
    }
    let n = src.normal();
    let target = src.position_along(n);
    let cand: Vec<(usize, f64)> = geoms.iter().enumerate().filter_map(|(i, g)| g.filter(|g| g.parallel_to(src)).map(|g| (i, (g.position_along(n) - target).abs()))).collect();
    let best = cand.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    cand.into_iter()
        .filter(|c| c.1 <= best + 0.05)
        .min_by_key(|c| cur_index.map(|k| c.0.abs_diff(k)).unwrap_or(c.0))
        .map(|x| x.0)
}

fn centroid(pts: &[Pos2]) -> Pos2 {
    let n = pts.len().max(1) as f32;
    let s = pts.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2());
    (s / n).to_pos2()
}

/// Short name of a metric for table headers and graphs.
fn metric_short(kind: MapKind, m: Metric) -> String {
    let k = match m {
        Metric::MapOf(k) => k,
        _ => kind,
    };
    let l = k.value_label();
    if l.is_empty() { "신호".into() } else { l.to_string() }
}

fn with_unit(name: &str, unit: &str) -> String {
    if unit.is_empty() { name.to_string() } else { format!("{name} ({unit})") }
}

fn metric_unit(kind: MapKind, m: Metric) -> &'static str {
    match m {
        Metric::MapOf(k) => k.unit(),
        _ => kind.unit(),
    }
}

/// Grouped bar chart: `cats` along the bottom, one bar per entry of `series` in each group,
/// mean with a ±SD whisker; `vals[cat][series] = (mean, sd, n)`. `cat_colors` colours bars by
/// category instead of by series. Hover a bar for its numbers.
fn bar_chart(
    ui: &mut egui::Ui,
    title: &str,
    unit: &str,
    cats: &[String],
    series: &[(String, Color32)],
    vals: &[Vec<Option<(f64, f64, usize)>>],
    cat_colors: Option<&[Color32]>,
) {
    ui.label(RichText::new(title).strong().small());
    let all: Vec<(f64, f64, usize)> = vals.iter().flatten().flatten().copied().collect();
    if all.is_empty() {
        ui.label(RichText::new("값 없음 (같은 위치의 영상이 없거나 불러오는 중)").weak().small());
        return;
    }
    // axis from 0 (or the lowest negative mean) to a round number above the highest whisker
    let (mut lo, mut hi) = (0.0f64, 0.0f64);
    for (m, s, _) in &all {
        lo = lo.min(*m);
        hi = hi.max(m + s);
    }
    if hi - lo < 1e-9 {
        hi = lo + 1.0;
    }
    let raw = (hi - lo) / 4.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|k| k * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag);
    hi = (hi / step).ceil() * step;
    lo = (lo / step).floor() * step;
    let nticks = ((hi - lo) / step).round().max(1.0) as usize;
    let width = ui.available_width().max(200.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 160.0), Sense::hover());
    let p = ui.painter_at(rect);
    let plot = Rect::from_min_max(rect.min + Vec2::new(40.0, 8.0), rect.max - Vec2::new(4.0, 30.0));
    let ymap = |v: f64| plot.bottom() - ((v.clamp(lo, hi) - lo) / (hi - lo)) as f32 * plot.height();
    let fg = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    for t in 0..=nticks {
        let v = lo + step * t as f64;
        let y = ymap(v);
        p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(0.5_f32, Color32::from_gray(60)));
        let txt = if step < 1.0 { format!("{v:.1}") } else { format!("{v:.0}") };
        p.text(Pos2::new(plot.left() - 4.0, y), Align2::RIGHT_CENTER, txt, FontId::proportional(10.0), weak);
    }
    p.text(rect.left_top(), Align2::LEFT_TOP, unit, FontId::proportional(10.0), weak);
    let base = ymap(0.0);
    p.line_segment([Pos2::new(plot.left(), base), Pos2::new(plot.right(), base)], Stroke::new(1.0_f32, Color32::from_gray(110)));
    let nc = cats.len().max(1);
    let gw = plot.width() / nc as f32;
    let ns = series.len().max(1);
    let bw = (gw * 0.82 / ns as f32).min(34.0);
    let hover = resp.hover_pos();
    let mut tip: Option<String> = None;
    for (ci, cat) in cats.iter().enumerate() {
        let gx = plot.left() + gw * (ci as f32 + 0.5);
        let x0 = gx - bw * ns as f32 / 2.0;
        for (si, (name, scol)) in series.iter().enumerate() {
            let Some(Some((m, s, n))) = vals.get(ci).and_then(|r| r.get(si)).copied() else { continue };
            let col = cat_colors.and_then(|c| c.get(ci)).copied().unwrap_or(*scol);
            let bx = x0 + bw * si as f32;
            let bar = Rect::from_two_pos(Pos2::new(bx + 1.0, base), Pos2::new(bx + bw - 1.0, ymap(m)));
            p.rect_filled(bar, 1.0, col);
            let cx = bx + bw / 2.0;
            let (y1, y2) = (ymap(m - s), ymap(m + s));
            p.line_segment([Pos2::new(cx, y1), Pos2::new(cx, y2)], Stroke::new(1.0_f32, fg));
            p.line_segment([Pos2::new(cx - 3.0, y2), Pos2::new(cx + 3.0, y2)], Stroke::new(1.0_f32, fg));
            if bw >= 20.0 {
                let txt = if m.abs() < 10.0 { format!("{m:.1}") } else { format!("{m:.0}") };
                p.text(Pos2::new(cx, y2.min(bar.top()) - 2.0), Align2::CENTER_BOTTOM, txt, FontId::proportional(9.5), fg);
            }
            if let Some(h) = hover {
                if h.x >= bx && h.x < bx + bw && h.y >= plot.top() && h.y <= plot.bottom() {
                    tip = Some(format!("{cat} · {name}\n평균 {m:.1} ± {s:.1} {unit}  (n={n})"));
                }
            }
        }
        // category label, wrapped onto two lines if long
        let label = if cat.chars().count() > 6 && gw < 70.0 { cat.replacen(' ', "\n", 1) } else { cat.clone() };
        p.text(Pos2::new(gx, plot.bottom() + 3.0), Align2::CENTER_TOP, label, FontId::proportional(10.0), fg);
    }
    if let Some(t) = tip {
        resp.on_hover_text(t);
    }
    if series.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (name, col) in series {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, *col);
                ui.label(RichText::new(name).small());
            }
        });
    }
    ui.add_space(4.0);
}

/// Combo boxes to set an ROI's role, level, side and anterior/posterior by hand ("자동" = automatic).
fn tag_editor(ui: &mut egui::Ui, salt: u64, tag: &mut RoiTag, e: &EffTag) -> bool {
    let before = *tag;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        egui::ComboBox::from_id_salt(("role", salt)).width(76.0).selected_text(RichText::new(tag.role.name()).color(tag.role.color())).show_ui(ui, |ui| {
            for r in [Role::General, Role::Vertebra, Role::Muscle, Role::Level, Role::Reference, Role::Hematoma, Role::FemoralHead] {
                ui.selectable_value(&mut tag.role, r, RichText::new(r.name()).color(r.color()));
            }
        });
        let auto_l = e.level.map(|x| LEVELS[x.0 as usize]).unwrap_or("?");
        egui::ComboBox::from_id_salt(("lvl", salt))
            .width(70.0)
            .selected_text(match tag.level {
                Some(l) => LEVELS[l as usize].to_string(),
                None => format!("자동 {auto_l}"),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut tag.level, None, "자동 (레벨 박스)");
                for (i, n) in LEVELS.iter().enumerate() {
                    ui.selectable_value(&mut tag.level, Some(i as u8), *n);
                }
            });
        if tag.role != Role::Level {
            let auto_s = e.side.map(|x| x.0.name()).unwrap_or("?");
            egui::ComboBox::from_id_salt(("side", salt))
                .width(66.0)
                .selected_text(match tag.side {
                    Some(s) => s.name().to_string(),
                    None => format!("자동 {auto_s}"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tag.side, None, "자동 (뼈 중심 기준)");
                    for s in [Side::Rt, Side::Lt, Side::Mid] {
                        ui.selectable_value(&mut tag.side, Some(s), s.name());
                    }
                });
            let auto_a = e.ap.map(|x| x.0.name()).unwrap_or("?");
            egui::ComboBox::from_id_salt(("ap", salt))
                .width(96.0)
                .selected_text(match tag.ap {
                    Some(a) => a.name().to_string(),
                    None => format!("자동 {auto_a}"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tag.ap, None, "자동 (뼈 중심 기준)");
                    for a in [Ap::Anterior, Ap::Posterior] {
                        ui.selectable_value(&mut tag.ap, Some(a), a.name());
                    }
                });
        }
    });
    *tag != before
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
    /// Test hook (DV_TEST_DRAG=1): once the first Evans marker is on screen, press on it, move
    /// 60 points left over several frames and release, through egui's own input.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // DV_TEST_NAV=...,click<n>: click the header of the n-th card on screen of the time line
        if let Some((n, step)) = self.nav.test_click {
            if self.lib.scanning == 0 && !self.lib.has_demo() && self.nav.timeline && self.frame_count > 30 {
                if let Some(r) = self.nav.tl_cards.get(n).or(self.nav.tl_cards.last()).copied() {
                    let pos = r.min + egui::Vec2::new(r.width() * 0.5, 12.0);
                    let ev = match step {
                        0 => egui::Event::PointerMoved(pos),
                        1 => egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
                        _ => egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
                    };
                    raw.events.push(ev);
                    self.nav.test_click = if step >= 2 { None } else { Some((n, step + 1)) };
                    eprintln!("test click on time line card at {pos:?} (step {step})");
                }
            } else if !self.nav.timeline && self.lib.scanning == 0 && !self.lib.has_demo() && self.frame_count > 30 {
                self.nav.test_click = None;
            }
            ctx.request_repaint();
        }
        if std::env::var("DV_TEST_DRAG").is_err() {
            return;
        }
        let Some(p0) = self.brain.marker0 else { return };
        let step = self.test_drag_step;
        let start = *self.test_drag_start.get_or_insert(p0);
        let pos = start + egui::Vec2::new(-4.0 * step.saturating_sub(2).min(15) as f32, 0.0);
        let ev = match step {
            0 => Some(egui::Event::PointerMoved(start)),
            1 => Some(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }),
            2..=17 => Some(egui::Event::PointerMoved(pos)),
            18 => Some(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }),
            _ => None,
        };
        if let Some(e) = ev {
            raw.events.push(e);
            self.test_drag_step += 1;
            ctx.request_repaint();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.screenshot.is_none() {
            eframe::set_value(storage, "recent", &self.recent);
            eframe::set_value(storage, "analysis_on", &self.analysis_on);
            eframe::set_value(storage, "r2_mask_on", &self.r2_mask_on);
            eframe::set_value(storage, "r2_mask_thr", &self.r2_mask_thr);
            eframe::set_value(storage, "ribbon_tab", &self.ribbon_tab.to_u8());
            eframe::set_value(storage, "ribbon_collapsed", &self.ribbon_collapsed);
            eframe::set_value(storage, "nav_mode", &self.nav.mode.to_u8());
            eframe::set_value(storage, "nav_order", &self.nav.order.to_u8());
            eframe::set_value(storage, "update_auto", &self.update.auto);
        }
        // has its own rule for the screenshot checks
        {
            self.save_rois();
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;

        // screenshot check: draw ~120 frames, save the window, exit
        if let Some(path) = self.screenshot.clone() {
            ctx.request_repaint();
            // wait for folders given on the command line to be read and shown
            let busy = self.lib.scanning > 0 || !self.pick.is_empty() || self.test_roi || self.test_bone || self.test_hema || self.test_auto || self.test_multi > 0 || self.auto_job.is_some() || self.test_3d || self.vol3d.busy() || self.test_xr || self.xr.pick_pending || self.fusion.busy() || self.test_vr || self.volren.busy() || self.test_brain || self.brain.busy() || self.test_brain_manual || self.fracture.busy() || self.spinehu.test || self.test_infarct || self.infarct.busy() || self.test_loc3d || self.loc3d.test_click.is_some() || self.nav.test_click.is_some();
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
        self.nav_take_inbox(ctx);
        self.bq_step();
        self.newdoc_step();

        if self.lib.poll() {
            // (a disc taken out: its decoded images go before the panes are filled again)
            let disc_out = self.discs_guard();
            self.refresh_views();
            self.nav_focus_step();
            self.nav_test_step();
            self.nifti_restore_new();
            if self.lib.scanning == 0 && !disc_out {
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
        if self.test_bone && self.pick.is_empty() && self.lib.scanning == 0 {
            self.place_test_bone();
        }
        self.auto_job_step(ctx);
        self.vol3d_step(ctx);
        self.volren_step(ctx);
        self.brain_keep_fresh();
        self.brain_step(ctx);
        self.fracture_step(ctx);
        self.infarct_step(ctx);
        if self.test_brain_manual && self.brain.run.is_some() && !self.brain.busy() {
            self.test_brain_manual = false;
            self.brain_goto_evans();
            let a = self.active;
            self.brain_manual_start(a);
            // DV_TEST_BRAIN_MULTI: a second hand-placed slice must leave the first as it is
            if std::env::var("DV_TEST_BRAIN_MULTI").is_ok() {
                let first = self.views[a].index;
                let uid = self.views[a].series_uid.clone().unwrap_or_default();
                if let Some(m) = self.brain.manual.iter_mut().find(|m| m.stack_index == first) {
                    m.p[0].0 -= 6.0;
                }
                self.brain_apply_manual();
                let other = if first > 0 { first - 1 } else { first + 1 };
                self.views[a].index = other;
                self.sync_from(a);
                self.brain_manual_start(a);
                if let Some(m) = self.brain.manual.iter_mut().find(|m| m.stack_index == other) {
                    m.p[1].0 += 4.0;
                }
                self.brain_apply_manual();
                self.views[a].index = first;
                let list: Vec<String> = self.brain.manual_of(&uid).iter().map(|m| format!("{} {:.1}", m.stack_index, m.p[0].0)).collect();
                let ev = self.brain.run.as_ref().and_then(|r| r.totals.evans.map(|e| format!("{:.4} slice {}", e.0, r.slices[e.1].stack_index))).unwrap_or_default();
                if let Ok(p) = std::env::var("DV_MULTI_LOG") {
                    let _ = std::fs::write(p, format!("manual {}\n{}\nevans {}\n", list.len(), list.join("\n"), ev));
                }
            }
            // DV_TEST_NIFTI=<path>: save the series with its results (and with
            // DV_TEST_NIFTI_REOPEN open the file again beside it)
            if let Ok(p) = std::env::var("DV_TEST_NIFTI") {
                let path = PathBuf::from(p);
                self.message = match self.export_nifti(a, &path) {
                    Ok(m) => m,
                    Err(e) => format!("NIfTI 실패: {e}"),
                };
                if let Ok(log) = std::env::var("DV_NIFTI_LOG") {
                    let _ = std::fs::write(log, &self.message);
                }
                if std::env::var("DV_TEST_NIFTI_REOPEN").is_ok() {
                    self.set_layout(1, 2);
                    self.open_paths(vec![path], ctx);
                }
            }
        }

        if self.test_brain && self.pick.is_empty() && self.lib.scanning == 0 {
            // works on the built-in head phantom too
            let a = self.active;
            // DV_TEST_SERIES: the series (description containing this text) to analyse
            if let Ok(want) = std::env::var("DV_TEST_SERIES") {
                let want = want.to_lowercase();
                if let Some(r) = self.lib.all_series().into_iter().find(|r| self.lib.series(*r).map(|s| s.desc.to_lowercase().contains(&want)).unwrap_or(false)) {
                    if self.views[a].series_uid.as_deref() != self.lib.series(r).map(|s| s.uid.as_str()) {
                        self.assign(a, r);
                        self.views[a].index = self.views[a].stack.len() / 2;
                        self.brain.note.clear();
                        self.brain_start(a);
                    }
                }
            }
            if self.views[a].current().is_some() {
                self.test_brain = false;
                self.select_tab(RibbonTab::Brain);
                if let Ok(age) = std::env::var("DV_TEST_BRAIN_AGE") {
                    self.brain.age_manual = age.parse().ok();
                }
                if std::env::var("DV_TEST_BRAIN_COG").is_ok() {
                    self.brain.mode = 1;
                }
                if std::env::var("DV_TEST_HU").is_ok() {
                    self.brain.hu_view = true;
                }
                if std::env::var("DV_TEST_COR_SRC").map(|s| s == "mpr").unwrap_or(false) {
                    self.brain.cog.src = cogpanel::CorSrc::Mpr;
                }
                self.test_brain_manual = std::env::var("DV_TEST_BRAIN_MANUAL").is_ok();
            }
        }
        if self.test_infarct && self.pick.is_empty() && self.lib.scanning == 0 && self.views[self.active].current().is_some() {
            self.test_infarct = false;
            if std::env::var("DV_TEST_INFARCT_PANES").is_ok() {
                // recognise from what the panes show (layout and series given with --layout / --pick)
                self.ribbon_tab = RibbonTab::Infarct;
                self.panel_ctx = PanelCtx::Infarct;
                self.infarct.show = true;
                self.infarct_from_panes(true);
            } else {
                self.select_tab(RibbonTab::Infarct);
                if std::env::var("DV_TEST_INFARCT_LAYOUT").is_ok() {
                    self.infarct_layout();
                }
            }
            self.infarct.test_probe = std::env::var("DV_TEST_INFARCT_PROBE").ok().and_then(|s| {
                let v: Vec<usize> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (v.len() == 3).then(|| (v[0], v[1], v[2].saturating_sub(1)))
            });
            self.infarct.probe_mode = self.infarct.test_probe.is_some();
        }
        if self.spinehu.test && self.pick.is_empty() && self.lib.scanning == 0 && self.focus_file.is_none() && self.spinehu.pending.is_none() && self.views[self.active].current().is_some() {
            // DV_TEST_BONE_INDEX: image number (1-based); DV_TEST_BONE_ROIS: "x0,y0,x1,y1;…" ellipses as
            // fractions of the image, labelled "A", "B", … (none: no ROI); DV_TEST_BONE_POINTER: "fx,fy"
            // pointer stand-in; DV_TEST_BQ_OUT: save a .BoneQuality file there
            let a = self.active;
            if self.current_image(a).is_some() {
                self.spinehu.test = false;
                self.select_tab(RibbonTab::SpineHu);
                if let Some(i) = std::env::var("DV_TEST_BONE_INDEX").ok().and_then(|s| s.parse::<usize>().ok()) {
                    self.views[a].index = i.saturating_sub(1).min(self.views[a].stack.len().saturating_sub(1));
                }
                let fr = |s: &str| -> Vec<f32> { s.split(',').filter_map(|x| x.trim().parse().ok()).collect() };
                if let (Some(k), Some(img)) = (self.views[a].current().cloned(), self.current_image(a)) {
                    let (w, h) = (img.frames[0].width as f32, img.frames[0].height as f32);
                    if let Ok(list) = std::env::var("DV_TEST_BONE_ROIS") {
                        for (n, part) in list.split(';').enumerate() {
                            let v = fr(part);
                            if v.len() == 4 {
                                let id = self.annots.add_tagged(k.clone(), Shape::Ellipse(Pos2::new(v[0] * w, v[1] * h), Pos2::new(v[2] * w, v[3] * h)), RoiTag { role: Role::Bone, ..Default::default() });
                                self.spinehu.labels.insert(id, ((b'A' + n as u8) as char).to_string());
                            }
                        }
                    }
                    self.spinehu.test_pointer = std::env::var("DV_TEST_BONE_POINTER").ok().map(|s| fr(&s)).filter(|v| v.len() == 2).map(|v| Pos2::new(v[0] * w, v[1] * h));
                }
                self.annots.selected = None;
                self.bone_rois_sync();
                for (k, id) in self.spinehu.order.clone() {
                    let r = self.bone_roi_hu(&k, id).unwrap_or_default();
                    eprintln!("bone roi {}: {:.1} ±{:.1} n {} area {:.0} mm2", self.bone_roi_name(id), r.mean, r.sd, r.n, r.area_mm2);
                }
                if let Ok(out) = std::env::var("DV_TEST_BQ_OUT") {
                    match self.bq_save(a, std::path::Path::new(&out)) {
                        Ok(n) => eprintln!("saved {out} with {n} ROIs"),
                        Err(e) => eprintln!("save failed: {e}"),
                    }
                }
            }
        }
        if self.test_loc3d && self.pick.is_empty() && self.lib.scanning == 0 && self.views[self.active].current().is_some() {
            self.test_loc3d = false;
            self.select_tab(RibbonTab::Mri3d);
            if let Ok(w) = std::env::var("DV_TEST_LOC3D_WEIGHT") {
                self.loc3d.prefer = if w.eq_ignore_ascii_case("t1") { loc3d::Weight::T1 } else { loc3d::Weight::T2 };
                self.loc3d_autopick();
            }
            self.loc3d_layout();
            self.loc3d.mode = true;
            self.loc3d.test_click = std::env::var("DV_TEST_LOC3D").ok().and_then(|s| {
                let v: Vec<f32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (v.len() == 2).then(|| (v[0], v[1]))
            });
        } else if let Some((fx, fy)) = self.loc3d.test_click {
            // after the panes have been drawn once
            if (0..4).all(|vi| self.views[vi].stack.is_empty() || self.views[vi].last_dims.0 > 0) {
                self.loc3d.test_click = None;
                self.loc3d_test_click(fx, fy);
            }
        }
        if let (Some(t), true) = (self.infarct.test_probe, self.infarct.run.is_some() && !self.infarct.busy()) {
            self.infarct.test_probe = None;
            self.infarct_test_probe(t.0, t.1, t.2);
        }
        if self.test_vr && self.pick.is_empty() && self.lib.scanning == 0 && (!self.lib.has_demo() || std::env::var("DV_TEST_CTA").is_ok()) {
            let a = self.active;
            if self.views[a].last_dims.0 > 8 || self.views[a].geoms.iter().any(|g| g.is_some()) {
                self.test_vr = false;
                self.select_tab(RibbonTab::Tissue);
                self.show_tissue = false;
                if let Some(p) = std::env::var("DV_TEST_VR").ok().and_then(|s| s.parse::<usize>().ok()) {
                    self.volren.preset = p.min(crate::volprops::PRESETS.len() - 1);
                }
                if let Ok(m) = std::env::var("DV_TEST_CTA") {
                    // CTA check: grey MIP, optionally with bone removed ("bone")
                    self.volren.force_mip = true;
                    self.volren.bone_rm = m.contains("bone");
                    self.cta_open_3d(a, false);
                } else {
                    self.volren_open(a);
                }
            }
        }
        if self.test_xr && self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() && self.xr_test() {
            self.test_xr = false;
        }
        // checks: open the 3-D view on pane 1 once its series is shown
        if self.test_3d && self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() {
            self.test_3d = false;
            self.select_tab(RibbonTab::Tissue);
            self.show_tissue = false;
            let a = self.active;
            self.vol3d_open(a);
        }
        // checks: 1 = multimodal overlay + panel, 2 = also the auto-ROI draft and the Bone ROI report,
        // 3 = the whole-series draft, then the Bone ROI report
        if self.test_multi > 0 && self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() {
            let a = self.active;
            if self.hema_t1.is_none() && self.hema_t2.is_none() {
                self.hema_autopick_all();
            }
            self.multi_overlay = true;
            if self.ribbon_tab != RibbonTab::Multi {
                self.select_tab(RibbonTab::Multi);
            }
            match self.multi_map(a) {
                Ok(m) if !m.pending => {
                    if self.test_multi == 2 {
                        self.multi_auto_segment(a);
                        self.show_bone = true;
                        self.show_quant = false;
                        self.select_tab(RibbonTab::Muscle);
                    }
                    if self.test_multi == 3 {
                        self.auto_job_start(a);
                        self.show_bone = true;
                        self.show_quant = false;
                        self.select_tab(RibbonTab::Muscle);
                    }
                    self.test_multi = 0;
                }
                _ => {}
            }
            ctx.request_repaint();
        }
        if self.test_auto && self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() {
            let a = self.active;
            self.show_tissue = true;
            self.show_bone = true;
            self.select_tab(RibbonTab::Muscle);
            self.auto_segment(a);
            // retry across frames until the PDFF partner has decoded and ROIs were created
            if let Some(k) = self.views[a].current().cloned() {
                if self.annots.list(&k).iter().any(|x| matches!(x.tag.role, Role::Vertebra | Role::Muscle)) {
                    self.test_auto = false;
                }
            }
            ctx.request_repaint();
        }
        if let Some(t) = self.start_tab.take() {
            self.select_tab(RibbonTab::from_u8(t));
        }
        if self.test_hema && self.pick.is_empty() && self.lib.scanning == 0 && !self.lib.has_demo() {
            self.test_hema = false;
            self.hema_autopick_all();
            self.hema_side_by_side(if self.hema_t1.is_some() && self.hema_t2.is_some() { 0 } else { 1 });
            self.hema_scope_roi = false;
            // DV_TEST_HEMA="hx0,hy0,hx1,hy1;rx0,ry0,rx1,ry1": hematoma and reference ellipses on
            // pane 1 as fractions of the image; the result is then limited to the hematoma ROI
            if let Ok(spec) = std::env::var("DV_TEST_HEMA") {
                let boxes: Vec<Vec<f32>> = spec.split(';').map(|b| b.split(',').filter_map(|x| x.trim().parse().ok()).collect()).collect();
                let g = self.views[0].geoms.get(self.views[0].index).copied().flatten();
                if let (Some(k), Some(g)) = (self.views[0].current().cloned(), g) {
                    let (w, h) = (g.cols as f32, g.rows as f32);
                    for (b, role) in boxes.iter().zip([Role::Hematoma, Role::Reference]) {
                        if b.len() == 4 {
                            let tag = RoiTag { role, ..Default::default() };
                            self.annots.add_tagged(k.clone(), Shape::Ellipse(Pos2::new(b[0] * w, b[1] * h), Pos2::new(b[2] * w, b[3] * h)), tag);
                        }
                    }
                    self.annots.selected = None;
                    self.hema_scope_roi = true;
                }
            }
            self.select_tab(RibbonTab::Hematoma);
            self.show_hema_table = std::env::var("DV_TEST_HEMA_TABLE").is_ok();
        }
        // (checks) DV_TEST_COBB="x1,y1,x2,y2;x3,y3,x4,y4|...": Cobb measurements on pane 1, as
        // fractions of the image, once everything is read
        {
            static COBB_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let Ok(spec) = std::env::var("DV_TEST_COBB") {
                let g = self.views[0].geoms.get(self.views[0].index).copied().flatten();
                if self.lib.scanning == 0 && !COBB_DONE.load(std::sync::atomic::Ordering::Relaxed) {
                    if let (Some(k), Some(g)) = (self.views[0].current().cloned(), g) {
                        COBB_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
                        let (w, h) = (g.cols as f32, g.rows as f32);
                        for one in spec.split('|') {
                            let v: Vec<f32> = one.split([',', ';']).filter_map(|x| x.trim().parse().ok()).collect();
                            if v.len() == 8 {
                                let p = |i: usize| Pos2::new(v[i] * w, v[i + 1] * h);
                                self.annots.add(k.clone(), Shape::Cobb(p(0), p(2), p(4), p(6)));
                            }
                        }
                        self.annots.selected = None;
                    }
                }
            }
        }
        // (checks) DV_TEST_NEWDOC_OUT=path: save pane 1 as .newdicom once everything is read
        {
            static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let Ok(out) = std::env::var("DV_TEST_NEWDOC_OUT") {
                if self.lib.scanning == 0 && self.pick.is_empty() && !self.lib.has_demo() && self.views[0].series_uid.is_some() && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let r = self.newdoc_save(0, std::path::Path::new(&out));
                    eprintln!("DV_TEST_NEWDOC_OUT: {:?}", r);
                }
            }
        }
        self.keyboard(ctx);

        egui::TopBottomPanel::top("ribbon").frame(egui::Frame::none().fill(ribbon::TAB_BG).inner_margin(egui::Margin { left: 0.0, right: 0.0, top: 4.0, bottom: 0.0 })).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.ribbon(ui, ctx);
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.lib.scanning > 0 {
                    ui.spinner();
                    let many = self.lib.sources.iter().filter(|s| s.running()).count();
                    let at_once = if many > 1 { format!(" · {many}곳 동시에") } else { String::new() };
                    ui.label(format!("읽는 중 {} / {}{at_once}", self.lib.scan_done, self.lib.scan_total));
                    if self.lib.scan_total > 0 {
                        ui.add(egui::ProgressBar::new(self.lib.scan_done as f32 / self.lib.scan_total as f32).desired_width(160.0));
                    }
                } else {
                    ui.label(&self.message);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("메모리 {} MB", self.dec.memory_used() / (1024 * 1024))).weak()).on_hover_text(format!(
                        "풀어 둔 영상이 쓰는 메모리입니다. 이 PC에서는 최대 {} MB까지 쓰고, 오래 안 본 영상부터 비웁니다 (Windows 메모리가 모자라면 더 줄입니다).\n목록(색인)은 영상 한 장에 수백 바이트만 씁니다.",
                        self.dec.budget() / (1024 * 1024)
                    ));
                    if self.analysis() {
                        ui.label(RichText::new("분석 모듈 켜짐 (연구용)").small().color(Color32::from_rgb(255, 170, 90)))
                            .on_hover_text("리본의 [보기] 탭에서 끌 수 있습니다");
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

        // right-hand panels follow the analysis chosen in the ribbon (Muscle / Hematoma)
        // only one colour overlay at a time: the one switched on last wins
        let now = (self.hema_overlay, self.show_tissue, self.multi_overlay);
        let prev = self.overlay_prev;
        if now.2 && !prev.2 {
            self.hema_overlay = false;
            self.show_tissue = false;
        } else if now.1 && !prev.1 {
            self.hema_overlay = false;
            self.multi_overlay = false;
        } else if now.0 && !prev.0 {
            self.show_tissue = false;
            self.multi_overlay = false;
        }
        self.overlay_prev = (self.hema_overlay, self.show_tissue, self.multi_overlay);
        let muscle_ctx = self.panel_ctx == PanelCtx::Muscle;
        // the 3-D view takes the whole window width unless told otherwise
        let side = !(self.volren.open && self.volren.wide);
        if side && self.show_multi && self.analysis() && self.panel_ctx == PanelCtx::Multi {
            egui::SidePanel::right("multi").resizable(true).default_width(380.0).min_width(290.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("multi_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.multi_panel(ui);
                });
            });
        }
        if side && self.fracture.show && self.analysis() && self.panel_ctx == PanelCtx::Fracture {
            egui::SidePanel::right("fracture").resizable(true).default_width(440.0).min_width(320.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("fracture_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.fracture_panel(ui);
                });
            });
        }
        if side && self.spinehu.show && self.analysis() && self.panel_ctx == PanelCtx::SpineHu {
            egui::SidePanel::right("spinehu").resizable(true).default_width(460.0).min_width(340.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("spinehu_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.spinehu_panel(ui);
                });
            });
        }
        if side && self.infarct.show && self.analysis() && self.panel_ctx == PanelCtx::Infarct {
            egui::SidePanel::right("infarct").resizable(true).default_width(440.0).min_width(320.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("infarct_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.infarct_panel(ui);
                });
            });
        }
        if side && self.cta.show && self.analysis() && self.panel_ctx == PanelCtx::Cta {
            egui::SidePanel::right("cta").resizable(true).default_width(420.0).min_width(320.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("cta_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.cta_panel(ui);
                });
            });
        }
        if side && self.brain.show && self.analysis() && self.panel_ctx == PanelCtx::Brain {
            egui::SidePanel::right("brain").resizable(true).default_width(420.0).min_width(320.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("brain_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.brain_panel(ui);
                });
            });
        }
        if side && self.xr.show && self.analysis() && self.panel_ctx == PanelCtx::Xray {
            egui::SidePanel::right("xray").resizable(true).default_width(400.0).min_width(300.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("xr_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.xr_panel(ui);
                });
            });
        }
        if side && self.show_hema && self.analysis() && self.panel_ctx == PanelCtx::Hematoma {
            egui::SidePanel::right("hema").resizable(true).default_width(380.0).min_width(290.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("hema_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.hema_panel(ui);
                });
            });
        }
        // shown first so it sits at the far right, to the right of the analysis panel
        if side && self.show_bone && self.analysis() && muscle_ctx {
            egui::SidePanel::right("bone").resizable(true).default_width(390.0).min_width(280.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("bone_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.bone_panel(ui);
                });
            });
        }
        if side && self.show_quant && self.analysis() && muscle_ctx {
            egui::SidePanel::right("quant").resizable(true).default_width(330.0).min_width(260.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.quant_panel(ui);
                });
            });
        }

        if side {
            // never more than 60 % of the window, so the images (or the time line) keep their room
            let max_w = (ctx.screen_rect().width() * 0.6).max(300.0);
            egui::SidePanel::left("series").resizable(true).default_width(260.0).max_width(max_w).show(ctx, |ui| {
                self.series_panel(ui);
            });
        }

        if self.show_tags {
            self.tags_window(ctx);
        }
        self.text_prompt_window(ctx);
        self.tissue_force_window(ctx);
        if std::env::var_os("DV_TEST_LICENSE").is_some() {
            self.show_license = true;
        }
        if std::env::var_os("DV_TEST_UPDATE").is_some() {
            self.update.status = update::Status::Found(update::Rel {
                version: "9.9.9".into(),
                url: "https://example/Dicomcraft-neurospine-Setup-9.9.9.exe".into(),
                sha256: Some("0".repeat(64)),
                notes: "- .newdicom 저장 형식\n- 측정 Shift 맞춤\n- 마우스 위치 기준 확대".into(),
                size: 12_600_000,
            });
            self.update.show = true;
        }
        self.help_window(ctx);
        self.license_window(ctx);
        if std::mem::take(&mut self.nav.test_discs) {
            self.discs_open(ctx);
        }
        self.discs_window(ctx);
        self.update_poll(ctx);
        self.update_window(ctx);
        self.search_auto_open(ctx);
        // the image cache gives memory back while Windows is short of it (slow PCs)
        if self.mem_checked.elapsed() > std::time::Duration::from_secs(2) {
            self.mem_checked = std::time::Instant::now();
            self.dec.adapt();
        }
        self.reg_window(ctx);
        if self.analysis() {
            self.vol3d_window(ctx);
            self.xr_model_window(ctx);
        }
        if self.analysis() {
            self.hema_table_window(ctx);
        }

        if self.lib.patients.is_empty() {
            self.nav.timeline = false;
        }
        egui::CentralPanel::default().frame(egui::Frame::none().fill(Color32::BLACK)).show(ctx, |ui| {
            if self.nav.timeline {
                self.timeline_view(ui);
                return;
            }
            if self.ribbon_tab == RibbonTab::CtaV2 && self.analysis() { self.fusion_view(ui); return; }
            if self.volren.open && self.analysis() {
                self.volren_ui(ui);
                return;
            }
            let mut full = ui.max_rect();
            if !self.nav.query.is_empty() && !self.lib.patients.is_empty() {
                let bar = Rect::from_min_size(full.min, Vec2::new(full.width(), 30.0));
                self.search_result_bar(ui, bar);
                full.min.y = bar.bottom() + 2.0;
            }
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
        // a background job started by a button this frame (3-D surface, whole-series auto-ROI)
        // must get its next frame even if the mouse does not move
        if self.auto_job.is_some() || self.vol3d.busy() || self.brain.busy() || self.fracture.busy() || self.infarct.busy() {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom(row: [f64; 3], col: [f64; 3], ipp: [f64; 3]) -> Geom {
        Geom { ipp, row, col, row_sp: 1.0, col_sp: 1.0, rows: 64, cols: 64 }
    }
    fn axial(z: f64) -> Geom {
        geom([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, z])
    }
    fn sagittal(x: f64) -> Geom {
        geom([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [x, 0.0, 0.0])
    }

    /// An axial series that also holds one sagittal reference image (as Siemens MPR series do).
    #[test]
    fn a_stray_image_of_another_direction_does_not_drag_the_pane() {
        let mut axl: Vec<Option<Geom>> = vec![Some(sagittal(3.0))];
        axl.extend((0..10).map(|i| Some(axial(i as f64 * 5.0))));
        // the axial pane shows an axial image; a sagittal pane scrolls: the axial pane stays
        assert_eq!(sync_target(&sagittal(20.0), axl[4].as_ref(), &axl), None);
        // another axial pane scrolls: follow to the nearest axial plane (z = 20 -> index 5)
        assert_eq!(sync_target(&axial(21.0), axl[4].as_ref(), &axl), Some(5));
        // no geometry for the shown image: stay
        assert_eq!(sync_target(&axial(21.0), None, &axl), None);
    }
}
