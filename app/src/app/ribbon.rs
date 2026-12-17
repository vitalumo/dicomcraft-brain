//! Office-style ribbon: a row of tabs (with the blue "파일" tab that opens the file menu) over a
//! band of labelled groups. Large buttons for the main commands, small ones stacked three high.
//! Double-click a tab (or the ▴ button) to fold the band away.

use super::*;
use crate::hematoma::Class;
use crate::infarct::Verdict;
use egui::{PopupCloseBehavior, Ui};

pub(super) const ACCENT: Color32 = Color32::from_rgb(64, 140, 230);
pub(super) const TAB_BG: Color32 = Color32::from_rgb(22, 24, 28);
const BODY_BG: Color32 = Color32::from_rgb(38, 42, 48);
const SEP: Color32 = Color32::from_rgb(64, 68, 76);
const CONTENT_H: f32 = 62.0;
const CAPTION_H: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RibbonTab {
    Home,
    Measure,
    Muscle,
    Hematoma,
    Tissue,
    View,
    /// PDFF + R2* + T1 + T2 together (added last so stored tab numbers keep their meaning)
    Multi,
    /// standing spine radiographs (AP + lateral)
    Xray,
    /// head CT: brain volume, ventricles, atrophy
    Brain,
    /// CT angiography of any region
    Cta,
    /// vertebral compression fractures on CT
    Fracture,
    /// acute infarct on diffusion MRI (DWI + ADC)
    Infarct,
    /// MRI axial / coronal / sagittal side by side, one 3-D point marked on all
    Mri3d,
    /// CT bone: cancellous bone HU heat map on every CT image, vertebral bodies measured, fracture / fixation risk
    SpineHu,
    CtaV2,
}

impl RibbonTab {
    pub fn label(self) -> &'static str {
        match self {
            RibbonTab::Home => "홈",
            RibbonTab::Measure => "측정",
            RibbonTab::Muscle => "Muscle analysis",
            RibbonTab::Hematoma => "Hematoma analysis",
            RibbonTab::Tissue => "CT·조직 분석",
            RibbonTab::Multi => "Multimodal muscle",
            RibbonTab::Xray => "Spine X-ray",
            RibbonTab::Brain => "CT Brain",
            RibbonTab::Cta => "CTA",
            RibbonTab::CtaV2 => "CTAv2",
            RibbonTab::Fracture => "Fracture",
            RibbonTab::Infarct => "Infarct (DWI)",
            RibbonTab::Mri3d => "3D",
            RibbonTab::SpineHu => "CT Bone",
            RibbonTab::View => "보기",
        }
    }
    pub fn to_u8(self) -> u8 {
        self as u8
    }
    pub fn from_u8(v: u8) -> RibbonTab {
        [RibbonTab::Home, RibbonTab::Measure, RibbonTab::Muscle, RibbonTab::Hematoma, RibbonTab::Tissue, RibbonTab::View, RibbonTab::Multi, RibbonTab::Xray, RibbonTab::Brain, RibbonTab::Cta, RibbonTab::Fracture, RibbonTab::Infarct, RibbonTab::Mri3d, RibbonTab::SpineHu, RibbonTab::CtaV2].get(v as usize).copied().unwrap_or(RibbonTab::Home)
    }
    fn is_analysis(self) -> bool {
        matches!(self, RibbonTab::Muscle | RibbonTab::Hematoma | RibbonTab::Tissue | RibbonTab::Multi | RibbonTab::Xray | RibbonTab::Brain | RibbonTab::Cta | RibbonTab::CtaV2 | RibbonTab::Fracture | RibbonTab::Infarct | RibbonTab::SpineHu)
    }
}

/// Which analysis the right-hand panels belong to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PanelCtx {
    Muscle,
    Hematoma,
    Multi,
    Xray,
    Brain,
    Cta,
    Fracture,
    Infarct,
    SpineHu,

}

// ------------------------------------------------------------------------------------------
// Widgets
// ------------------------------------------------------------------------------------------

fn text_w(ui: &Ui, s: &str, size: f32) -> f32 {
    ui.fonts(|f| f.layout_no_wrap(s.to_string(), FontId::proportional(size), Color32::WHITE).size().x)
}

/// Large button: icon above a label (one or two lines, split with '\n').
fn big(ui: &mut Ui, icon: &str, label: &str, on: bool, tip: &str) -> egui::Response {
    big_ex(ui, icon, label, on, true, tip)
}

/// A label ending in " ▾" marks a drop-down: the marker is drawn as a small triangle
/// (the ▾ glyph is not in the proportional fonts).
fn split_drop(label: &str) -> (&str, bool) {
    match label.strip_suffix(" ▾") {
        Some(l) => (l, true),
        None => (label, false),
    }
}

fn drop_mark(p: &egui::Painter, at: Pos2, col: Color32) {
    p.add(egui::Shape::convex_polygon(vec![at + Vec2::new(-3.5, -1.5), at + Vec2::new(3.5, -1.5), at + Vec2::new(0.0, 2.5)], col, Stroke::NONE));
}

fn big_ex(ui: &mut Ui, icon: &str, label: &str, on: bool, enabled: bool, tip: &str) -> egui::Response {
    let (label, drop) = split_drop(label);
    let lw = label.lines().map(|l| text_w(ui, l, 12.0)).fold(0.0, f32::max) + if drop { 12.0 } else { 0.0 };
    let w = (lw + 14.0).max(50.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, CONTENT_H), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let fg = if enabled { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    if on {
        p.rect(rect.shrink(1.0), 4.0, ACCENT.gamma_multiply(0.28), Stroke::new(1.0_f32, ACCENT));
    } else if enabled && resp.hovered() {
        p.rect_filled(rect.shrink(1.0), 4.0, Color32::from_white_alpha(16));
    }
    let icon_size = if icon.chars().count() > 1 && icon.is_ascii() { 17.0 } else { 22.0 };
    p.text(rect.center_top() + Vec2::new(0.0, 19.0), Align2::CENTER_CENTER, icon, FontId::proportional(icon_size), if on { Color32::WHITE } else { fg });
    let shift = if drop { -6.0 } else { 0.0 };
    for (i, l) in label.lines().enumerate() {
        let c = rect.center_top() + Vec2::new(shift, 40.0 + i as f32 * 13.0);
        p.text(c, Align2::CENTER_CENTER, l, FontId::proportional(12.0), fg);
        if drop && i + 1 == label.lines().count() {
            drop_mark(p, c + Vec2::new(text_w(ui, l, 12.0) / 2.0 + 8.0, 0.0), fg);
        }
    }
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Small button: icon and label on one row.
fn small(ui: &mut Ui, icon: &str, label: &str, on: bool, tip: &str) -> egui::Response {
    let (label, drop) = split_drop(label);
    let w = text_w(ui, label, 12.0) + if icon.is_empty() { 12.0 } else { 30.0 } + if drop { 12.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::click());
    let p = ui.painter();
    let fg = ui.visuals().text_color();
    if on {
        p.rect(rect, 3.0, ACCENT.gamma_multiply(0.28), Stroke::new(1.0_f32, ACCENT));
    } else if resp.hovered() {
        p.rect_filled(rect, 3.0, Color32::from_white_alpha(16));
    }
    let mut x = rect.left() + 6.0;
    if !icon.is_empty() {
        p.text(Pos2::new(x + 8.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(14.0), fg);
        x += 20.0;
    }
    p.text(Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.0), fg);
    if drop {
        drop_mark(p, Pos2::new(rect.right() - 9.0, rect.center().y), fg);
    }
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Icon of the Cobb button: two endplate lines closing in, the measured angle as a dashed arc.
fn cobb_icon(ui: &Ui, rect: Rect, on: bool) {
    let p = ui.painter();
    let col = if on { Color32::WHITE } else { ui.visuals().text_color() };
    let c = rect.center_top() + Vec2::new(0.0, 19.0);
    let s = Stroke::new(1.6_f32, col);
    p.line_segment([c + Vec2::new(-12.0, -8.0), c + Vec2::new(6.0, -3.0)], s);
    p.line_segment([c + Vec2::new(-12.0, 8.0), c + Vec2::new(6.0, 3.0)], s);
    let x = c + Vec2::new(17.0, 0.0);
    let arc: Vec<Pos2> = (0..=8).map(|i| x + Vec2::angled(std::f32::consts::PI + (i as f32 / 8.0 - 0.5) * 0.55) * 9.0).collect();
    p.extend(egui::Shape::dashed_line(&arc, Stroke::new(1.2_f32, col.gamma_multiply(0.7)), 2.5, 2.0));
}

/// A button that opens a drop-down below it.
fn dropdown<R>(ui: &mut Ui, id: &str, resp: egui::Response, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let pid = ui.make_persistent_id(("ribbon-pop", id));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(pid));
    }
    egui::popup_below_widget(ui, pid, &resp, PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(200.0);
        add(ui)
    })
}

fn close_popup(ui: &mut Ui) {
    ui.memory_mut(|m| m.close_popup());
}

/// A column of small widgets (up to three rows), top-aligned.
fn column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        add(ui);
    });
}

/// A labelled group of the ribbon, followed by a separator line.
fn group(ui: &mut Ui, caption: &str, add: impl FnOnce(&mut Ui)) {
    let cw = text_w(ui, caption, 11.0) + 8.0;
    let r = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let c = ui
                .horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.set_min_height(CONTENT_H);
                    add(ui);
                })
                .response
                .rect;
            let (cap, _) = ui.allocate_exact_size(Vec2::new(c.width().max(cw), CAPTION_H), Sense::hover());
            ui.painter().text(cap.center(), Align2::CENTER_CENTER, caption, FontId::proportional(11.0), ui.visuals().weak_text_color());
        })
        .response
        .rect;
    ui.add_space(6.0);
    let x = ui.cursor().min.x;
    ui.painter().line_segment([Pos2::new(x, r.top() + 4.0), Pos2::new(x, r.bottom() - 2.0)], Stroke::new(1.0_f32, SEP));
    ui.add_space(7.0);
}

/// A tab of the tab row.
fn tab(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let w = text_w(ui, label, 13.0) + 26.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(Rect::from_min_max(rect.min + Vec2::new(0.0, 3.0), rect.max), egui::Rounding { nw: 4.0, ne: 4.0, sw: 0.0, se: 0.0 }, BODY_BG);
    } else if resp.hovered() {
        p.rect_filled(rect.shrink2(Vec2::new(0.0, 3.0)), 4.0, Color32::from_white_alpha(12));
    }
    let col = if selected { Color32::WHITE } else { ui.visuals().text_color() };
    p.text(rect.center() + Vec2::new(0.0, 1.0), Align2::CENTER_CENTER, label, FontId::proportional(13.0), col);
    if selected {
        let tw = text_w(ui, label, 13.0);
        let y = rect.bottom() - 3.0;
        p.line_segment([Pos2::new(rect.center().x - tw / 2.0, y), Pos2::new(rect.center().x + tw / 2.0, y)], Stroke::new(2.5_f32, ACCENT));
    }
    resp
}

impl ViewerApp {
    pub(super) fn ribbon(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if self.ribbon_tab.is_analysis() && !self.analysis() {
            self.ribbon_tab = RibbonTab::Home;
        }
        // --- tab row
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(4.0);
            let file = egui::Button::new(RichText::new("파일").color(Color32::WHITE).strong()).fill(ACCENT).min_size(Vec2::new(58.0, 24.0));
            egui::menu::menu_custom_button(ui, file, |ui| {
                ui.set_min_width(240.0);
                self.file_menu(ui, ctx);
            });
            ui.add_space(6.0);
            let tabs: Vec<RibbonTab> = [RibbonTab::Home, RibbonTab::Measure, RibbonTab::Muscle, RibbonTab::Multi, RibbonTab::Hematoma, RibbonTab::Tissue, RibbonTab::Brain, RibbonTab::SpineHu, RibbonTab::Infarct, RibbonTab::Cta, RibbonTab::CtaV2, RibbonTab::Fracture, RibbonTab::Xray, RibbonTab::Mri3d, RibbonTab::View]
                .into_iter()
                .filter(|t| !t.is_analysis() || self.analysis())
                .collect();
            for t in tabs {
                let r = tab(ui, t.label(), self.ribbon_tab == t && !self.ribbon_collapsed);
                let r = match t {
                    RibbonTab::Muscle => r.on_hover_text("지방분율(PDFF)·R2*, 척추뼈·근육 ROI, Bone ROI"),
                    RibbonTab::Hematoma => r.on_hover_text("T1·T2로 출혈 시기를 픽셀마다 판정해 색으로 표시"),
                    RibbonTab::Fracture => r.on_hover_text("CT 척추 압박골절: 척추체 앞·가운데·뒤 높이를 자동으로 재어 Genant 등급으로 표시"),
                    RibbonTab::Cta => r.on_hover_text("CT 혈관조영: 머리·목·몸통·다리 어디든 ROI로 잘라 MIP/3D로 보고, 혈관 단면 지름·협착을 잽니다"),
                    RibbonTab::Mri3d => r.on_hover_text("MRI/CT 축상·관상·시상과 Scout를 배치하고, 한 곳을 누르면 나머지 창이 같은 3D 위치로 이동해 마커로 표시"),
                    RibbonTab::Infarct => r.on_hover_text("뇌 MRI 확산 강조 영상(DWI)과 ADC로 급성 경색(확산 제한)을 자동으로 찾고, 누른 위치가 경색인지 판정"),
                    RibbonTab::SpineHu => r.on_hover_text("CT 뼈 골질: 마우스를 올린 곳이나 그린 Bone ROI의 해면골 HU가 골절 위험이 높은지 낮은지 문헌 기준(근거 표기)으로 보여 주고, .BoneQuality 파일로 저장·다시 보기 (척추 자동 인식 없음)"),
                    RibbonTab::Brain => r.on_hover_text("머리 CT: 뇌 부피·BPF, 뇌실(Evans index 자동), 수두증·위축을 문헌 기준과 비교"),
                    RibbonTab::Xray => r.on_hover_text("서서 찍은 AP·Lateral X-ray: 골두·척추체 측정, 골반 지표, 3D 모형"),
                    RibbonTab::Multi => r.on_hover_text("PDFF·R2*·T1·T2를 함께 써서 근육·지방·부종·뼈를 자동 분류하고 ROI 초안을 만듭니다"),
                    _ => r,
                };
                if r.double_clicked() {
                    self.ribbon_collapsed = !self.ribbon_collapsed;
                } else if r.clicked() {
                    if self.ribbon_tab == t && !self.ribbon_collapsed {
                        // same tab again: nothing
                    } else {
                        self.ribbon_collapsed = false;
                    }
                    self.select_tab(t);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                let arrow = if self.ribbon_collapsed { "⏷" } else { "⏶" };
                if ui.small_button(arrow).on_hover_text("리본 접기/펴기 (탭을 두 번 눌러도 됩니다)").clicked() {
                    self.ribbon_collapsed = !self.ribbon_collapsed;
                }
                if ui.small_button("?").on_hover_text("마우스·단축키 안내 (F1)").clicked() {
                    self.show_help = true;
                }
                if self.analysis() {
                    ui.label(RichText::new("분석 모듈 · 연구용").small().color(Color32::from_rgb(255, 170, 90)));
                }
            });
        });
        if self.ribbon_collapsed {
            return;
        }
        // --- band
        egui::Frame::none().fill(BODY_BG).inner_margin(egui::Margin { left: 8.0, right: 8.0, top: 5.0, bottom: 3.0 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("ribbon-scroll").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    match self.ribbon_tab {
                        RibbonTab::Home => self.ribbon_home(ui, ctx),
                        RibbonTab::Measure => self.ribbon_measure(ui),
                        RibbonTab::Muscle => self.ribbon_muscle(ui),
                        RibbonTab::Hematoma => self.ribbon_hema(ui),
                        RibbonTab::Tissue => self.ribbon_tissue(ui),
                        RibbonTab::Multi => self.ribbon_multi(ui),
                        RibbonTab::Xray => self.ribbon_xray(ui),
                        RibbonTab::Brain => self.ribbon_brain(ui),
                        RibbonTab::Cta => self.ribbon_cta(ui),
                        RibbonTab::CtaV2 => self.fusion_controls(ui),
                        RibbonTab::Fracture => self.ribbon_fracture(ui),
                        RibbonTab::SpineHu => self.ribbon_spinehu(ui),
                        RibbonTab::Infarct => self.ribbon_infarct(ui),
                        RibbonTab::Mri3d => self.ribbon_mri3d(ui),
                        RibbonTab::View => self.ribbon_view(ui),
                    }
                });
            });
        });
    }

    pub(super) fn select_tab(&mut self, t: RibbonTab) {
        self.ribbon_tab = t;
        match t {
            RibbonTab::Muscle => self.panel_ctx = PanelCtx::Muscle,
            RibbonTab::Hematoma => {
                self.panel_ctx = PanelCtx::Hematoma;
                if (self.hema_t1.is_none() || self.hema_t2.is_none()) && (self.hema_t1s.is_none() || self.hema_t2s.is_none()) {
                    self.hema_autopick_all();
                }
                self.show_hema = true;
                self.hema_overlay = true;
            }
            RibbonTab::Tissue => self.show_tissue = true,
            RibbonTab::Fracture => {
                self.panel_ctx = PanelCtx::Fracture;
                self.fracture.show = true;
                self.fracture.overlay = true;
                self.show_tissue = false;
                self.hema_overlay = false;
                self.multi_overlay = false;
            }
            RibbonTab::SpineHu => {
                self.panel_ctx = PanelCtx::SpineHu;
                self.spinehu.show = true;
                self.show_tissue = false;
                self.hema_overlay = false;
                self.multi_overlay = false;
            }
            RibbonTab::Mri3d => {
                if self.loc3d.ax.is_none() && self.loc3d.cor.is_none() && self.loc3d.sag.is_none() {
                    self.loc3d_autopick();
                }
            }
            RibbonTab::Infarct => {
                self.panel_ctx = PanelCtx::Infarct;
                self.infarct.show = true;
                self.infarct.overlay = true;
                self.show_tissue = false;
                self.hema_overlay = false;
                self.multi_overlay = false;
                if self.infarct.dwi.is_none() {
                    self.infarct_autopick();
                }
                if self.infarct.run.is_none() && !self.infarct.busy() && self.infarct.dwi.is_some() {
                    self.infarct_start();
                }
            }
            RibbonTab::Cta => {
                self.panel_ctx = PanelCtx::Cta;
                self.cta.show = true;
                self.show_tissue = false;
                self.hema_overlay = false;
                self.multi_overlay = false;
            }
            RibbonTab::Brain => {
                self.panel_ctx = PanelCtx::Brain;
                self.brain.show = true;
                // its own colours replace the other overlays while this tab is open
                self.show_tissue = false;
                self.hema_overlay = false;
                self.multi_overlay = false;
            }
            RibbonTab::Xray => {
                self.panel_ctx = PanelCtx::Xray;
                self.xr.show = true;
                if self.xr.ap.is_none() || self.xr.lat.is_none() {
                    self.xr_autopick();
                }
            }
            RibbonTab::Multi => {
                self.panel_ctx = PanelCtx::Multi;
                if self.hema_t1.is_none() && self.hema_t2.is_none() {
                    self.hema_autopick_all();
                }
                self.show_multi = true;
                self.multi_overlay = true;
            }
            _ => {}
        }
    }

    fn file_menu(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if ui.button("📄 파일 열기...    Ctrl+O").clicked() {
            ui.close_menu();
            self.cmd_open_files(ctx);
        }
        if ui.button("📁 폴더 열기...").clicked() {
            ui.close_menu();
            self.cmd_open_folder(ctx);
        }
        if ui.button("💿 CD·DVD·USB 여러 장 읽기...").clicked() {
            ui.close_menu();
            self.discs_open(ctx);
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
        if ui.button("💽 newdicom(.newdicom)으로 저장 — 영상 + 모든 측정·주석...").on_hover_text("지금 창의 시리즈 전체를 측정·주석과 함께 한 파일(.newdicom)로 저장합니다. 어느 검사(척추 CT·MRI·뇌·X-ray …)든 담을 수 있고, 다시 열면 영상과 측정이 그대로 보입니다").clicked() {
            ui.close_menu();
            self.newdoc_save_dialog(self.active);
        }
        if ui.button("💽 newdicom 파일 열기...").clicked() {
            ui.close_menu();
            if let Some(p) = rfd::FileDialog::new().add_filter("newdicom", &["newdicom"]).pick_file() {
                self.newdoc_open(&p, ctx);
            }
        }
        if ui.button("🧠 NIfTI(.nii.gz)로 저장 — 영상 + 측정·분석 결과...").on_hover_text("지금 창의 시리즈를 영상, 측정·ROI, 분석 결과(뇌 분석 등)와 함께 저장합니다. 파일 열기로 다시 열면 주석이 함께 보입니다").clicked() {
            ui.close_menu();
            self.cmd_export_nifti(self.active);
        }
        if ui.button("💾 측정·ROI 지금 저장").on_hover_text("측정·ROI는 자동으로도 저장되어(약 30초마다, 끝낼 때) 같은 영상을 다시 열면 보입니다").clicked() {
            ui.close_menu();
            self.save_rois_now();
        }
        ui.separator();
        if ui.button("✖ 모두 닫기").clicked() {
            ui.close_menu();
            self.cmd_close_all();
        }
        if ui.button("끝내기").clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // --------------------------------------------------------------------------------------
    // 홈
    // --------------------------------------------------------------------------------------
    fn ribbon_home(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        group(ui, "열기", |ui| {
            if big(ui, "📄", "파일", false, "DICOM 파일 열기 (Ctrl+O)").clicked() {
                self.cmd_open_files(ctx);
            }
            if big(ui, "📁", "폴더", false, "폴더 안의 모든 DICOM (하위 폴더 포함)").clicked() {
                self.cmd_open_folder(ctx);
            }
            if big(
                ui,
                "💿",
                "CD·DVD",
                self.discs.open,
                "CD·DVD·USB 여러 장(과 폴더)을 동시에 읽습니다.\n디스크마다 따로 진행을 보여주고, PC에 복사해 두어 디스크를 빼거나 바꿔 넣어도 계속 볼 수 있습니다.",
            )
            .clicked()
            {
                self.discs_open(ctx);
            }
            if let Some(dir) = pacsplus_image_dir() {
                if big(ui, "🏥", "PACSPLUS", false, &format!("원본 프로그램이 받아 둔 영상 폴더:\n{}", dir.display())).clicked() {
                    self.open_paths(vec![dir], ctx);
                }
            }
            column(ui, |ui| {
                let r = small(ui, "🕘", "최근 폴더 ▾", false, "");
                let mut pick = None;
                dropdown(ui, "recent", r, |ui| {
                    if self.recent.is_empty() {
                        ui.label("최근에 연 폴더가 없습니다");
                    }
                    for r in &self.recent {
                        if ui.button(r).clicked() {
                            pick = Some(PathBuf::from(r));
                        }
                    }
                });
                if let Some(p) = pick {
                    close_popup(ui);
                    self.open_paths(vec![p], ctx);
                }
                if small(ui, "🖼", "화면 저장", false, "현재 창을 PNG로 저장 (Ctrl+S)").clicked() {
                    self.cmd_export_view(ctx);
                }
                if small(ui, "✖", "모두 닫기", false, "").clicked() {
                    self.cmd_close_all();
                }
            });
        });
        group(ui, "목록", |ui| {
            let on = self.nav.timeline;
            if big_ex(
                ui,
                "📅",
                "타임라인",
                on,
                !self.lib.patients.is_empty(),
                "열린 모든 검사를 날짜순 타임라인으로 크게 봅니다.\n병원마다 다른 색 줄에, 같은 날짜는 같은 열에 놓입니다.\n검사나 시리즈 사진을 누르면 그 영상으로 돌아갑니다. (Ctrl+T, 닫기: Esc)",
            )
            .clicked()
            {
                self.nav_set_timeline(!on);
            }
            let searching = !self.nav.query.is_empty();
            if big_ex(
                ui,
                "🔍",
                "검사 찾기",
                searching,
                !self.lib.patients.is_empty(),
                "열린 모든 검사에서 MRI, CT, X-ray, 초음파, EKG, 흉부(chest), 뇌, 척추 … 를 찾아 그 검사만 봅니다.\n병원 이름, 날짜(2023), 검사 설명, 디스크 이름으로도 찾습니다. (Ctrl+F, 결과 넘기기 F3 / Shift+F3)",
            )
            .clicked()
            {
                self.nav.focus_search = true;
            }
        });
        group(ui, "저장", |ui| {
            let has = !self.views[self.active].stack.is_empty();
            if big_ex(ui, "💽", "newdicom
저장", false, has, "지금 창의 시리즈 전체를 측정·주석과 함께 한 파일(.newdicom)로 저장합니다.
어느 검사(척추 CT·MRI·뇌 CT·MRI·X-ray …)든 담을 수 있고, 다시 열면 영상과 측정이 그대로 보입니다.
ZIP 기반이라 확장성이 높고, 열지 않아도 안을 들여다볼 수 있으며 메모리를 적게 씁니다.").clicked() {
                self.newdoc_save_dialog(self.active);
            }
            if big_ex(ui, "💾", "NIfTI
저장", false, has, "지금 창의 시리즈를 .nii.gz로 저장합니다: 영상(HU 등 원래 값, 위치 정보) + 모든 측정·ROI·주석 + 분석 결과(CT Brain Evans·부피·출혈 등) + 라벨 영상(_brain, _roi) + 같은 내용의 .json.
[파일] 열기로 다시 열면 주석과 Evans 선이 함께 보여, 지금 결과와 나란히 비교할 수 있습니다.").clicked() {
                self.cmd_export_nifti(self.active);
            }
        });
        group(ui, "화면 배치", |ui| {
            for pair in [[("1×1", 1, 1), ("2×1", 2, 1)], [("1×2", 1, 2), ("2×2", 2, 2)]] {
                column(ui, |ui| {
                    for (l, r, c) in pair {
                        if small(ui, "", l, self.rows == r && self.cols == c, &format!("화면 {r} × {c}")).clicked() {
                            self.set_layout(r, c);
                        }
                    }
                });
            }
        });
        group(ui, "마우스 도구", |ui| {
            for (t, icon, label, tip) in [
                (Tool::WindowLevel, "◐", "밝기/대비", "끌어서 밝기/대비 조절 (W) · 오른쪽 버튼 끌기는 언제나 W/L"),
                (Tool::Pan, "✋", "이동", "끌어서 영상 이동 (P) · 가운데 버튼은 언제나 이동"),
                (Tool::Zoom, "🔍", "확대", "위아래로 끌어 확대/축소 (Z) · Ctrl+휠"),
                (Tool::Scroll, "↕", "넘기기", "위아래로 끌어 영상 넘기기 · 휠"),
                (Tool::Magnify, "🔎", "돋보기", "누르고 있는 동안 크게 봅니다 (M)"),
                (Tool::Select, "↖", "선택", "측정/주석을 골라 옮기고 Delete로 지웁니다 (S)"),
            ] {
                if big(ui, icon, label, self.tool == t, tip).clicked() {
                    self.set_tool(t);
                }
            }
        });
        let a = self.active;
        group(ui, "영상", |ui| {
            column(ui, |ui| {
                if small(ui, "◐", "자동 W/L", false, "A").clicked() {
                    self.cmd_auto_wl();
                }
                let r = small(ui, "▤", "프리셋 ▾", false, "");
                let mut choice: Option<Option<(f64, f64)>> = None;
                let img = self.current_image(a);
                dropdown(ui, "presets", r, |ui| {
                    if ui.button("파일에 저장된 값").clicked() {
                        choice = Some(None);
                    }
                    if let Some(img) = &img {
                        for (c, w, e) in &img.window_explanations {
                            let label = if e.is_empty() { format!("파일: {w:.0} / {c:.0}") } else { format!("파일 {e}: {w:.0} / {c:.0}") };
                            if ui.button(label).clicked() {
                                choice = Some(Some((*c, *w)));
                            }
                        }
                    }
                    for (i, (name, c, w)) in PRESETS.iter().enumerate() {
                        if ui.button(format!("{} {name}  ({w:.0} / {c:.0})", i + 1)).clicked() {
                            choice = Some(Some((*c, *w)));
                        }
                    }
                });
                if let Some(c) = choice {
                    self.views[a].wl = c;
                    close_popup(ui);
                }
                if small(ui, "◑", "반전", self.views[a].invert, "흑백 반전 (I)").clicked() {
                    self.views[a].invert = !self.views[a].invert;
                }
            });
            column(ui, |ui| {
                if small(ui, "↻", "90° 회전", false, "").clicked() {
                    self.views[a].rotate = (self.views[a].rotate + 1) % 4;
                }
                if small(ui, "⇔", "좌우 뒤집기", self.views[a].flip_h, "").clicked() {
                    self.views[a].flip_h = !self.views[a].flip_h;
                }
                if small(ui, "↕", "상하 뒤집기", self.views[a].flip_v, "").clicked() {
                    self.views[a].flip_v = !self.views[a].flip_v;
                }
            });
            column(ui, |ui| {
                if small(ui, "⛶", "화면 맞춤", false, "F").clicked() {
                    self.cmd_fit();
                }
                if small(ui, "", "1:1 실제 크기", false, "").clicked() {
                    self.cmd_one_to_one(ctx);
                }
                if small(ui, "⟲", "원래대로", false, "R").clicked() {
                    self.views[a].reset_view();
                }
            });
        });
        group(ui, "재생", |ui| {
            let playing = self.views[a].playing;
            if big(ui, if playing { "⏸" } else { "▶" }, if playing { "멈춤" } else { "재생" }, playing, "연속 재생 (Space)").clicked() {
                self.views[a].playing = !playing;
            }
            column(ui, |ui| {
                ui.add_space(18.0);
                ui.add(egui::DragValue::new(&mut self.cine_fps).range(1.0..=60.0).suffix(" fps").speed(0.2));
            });
        });
        group(ui, "동기화", |ui| {
            column(ui, |ui| {
                ui.checkbox(&mut self.sync_scroll, "위치").on_hover_text("같은 방향(예: Axial끼리)의 다른 창을 같은 위치로 함께 넘깁니다");
                ui.checkbox(&mut self.sync_wl, "밝기/대비");
                ui.checkbox(&mut self.sync_zoom, "확대/이동");
            });
            column(ui, |ui| {
                ui.checkbox(&mut self.show_refs, "참조선").on_hover_text("선택된 창의 현재 위치를 다른 방향 영상 위에 선으로 표시");
            });
        });
    }

    // --------------------------------------------------------------------------------------
    // 측정
    // --------------------------------------------------------------------------------------
    fn ribbon_measure(&mut self, ui: &mut Ui) {
        group(ui, "측정", |ui| {
            for (t, icon, label) in [
                (AnnTool::Line, "📏", "길이"),
                (AnnTool::Angle, "∠", "각도"),
                (AnnTool::Cobb, "", "Cobb 각"),
                (AnnTool::Rect, "□", "사각형"),
                (AnnTool::Ellipse, "○", "타원"),
                (AnnTool::Freehand, "✏", "자유 ROI"),
            ] {
                let on = self.tool == Tool::Annot(t) && self.draw_role == Role::General;
                let r = big(ui, icon, label, on, t.tip());
                if t == AnnTool::Cobb {
                    cobb_icon(ui, r.rect, on);
                }
                if r.clicked() {
                    self.draw_role = Role::General;
                    self.set_tool(Tool::Annot(t));
                }
            }
            column(ui, |ui| {
                for (t, icon, label) in [(AnnTool::Arrow, "↗", "화살표"), (AnnTool::Text, "T", "글자"), (AnnTool::Point, "•", "점 값")] {
                    if small(ui, icon, label, self.tool == Tool::Annot(t), t.tip()).clicked() {
                        self.draw_role = Role::General;
                        self.set_tool(Tool::Annot(t));
                    }
                }
            });
        });
        group(ui, "편집", |ui| {
            if big(ui, "↖", "선택", self.tool == Tool::Select, "측정/주석을 골라 옮깁니다 (S)").clicked() {
                self.set_tool(Tool::Select);
            }
            if big(ui, "✂", "부분 지우기", self.tool == Tool::Erase, "ROI 위를 문질러 일부만 지웁니다 (X)").clicked() {
                self.set_tool(Tool::Erase);
            }
            let r = big(ui, "🗑", "지우기 ▾", false, "측정/주석 지우기");
            let mut act = 0;
            let has_sel = self.annots.has_selection();
            dropdown(ui, "delete", r, |ui| {
                if ui.add_enabled(has_sel, egui::Button::new("선택 항목 지우기 (Delete)")).clicked() {
                    act = 1;
                }
                if ui.button("현재 영상 모두 지우기").clicked() {
                    act = 2;
                }
                if ui.button("현재 시리즈 모두 지우기").clicked() {
                    act = 3;
                }
                if ui.button("전체 지우기").clicked() {
                    act = 4;
                }
            });
            match act {
                1 => self.cmd_delete_selected(),
                2 => self.cmd_delete_image(),
                3 => self.cmd_delete_series(),
                4 => self.cmd_delete_all(),
                _ => {}
            }
            if act != 0 {
                close_popup(ui);
            }
            column(ui, |ui| {
                if small(ui, "⟲", "되돌리기", false, "Ctrl+Z").clicked() {
                    self.cmd_undo();
                }
                if small(ui, "⎘", "시리즈 전체에 복사", false, "선택 항목을 시리즈의 모든 영상에 복사").clicked() {
                    self.cmd_duplicate();
                }
                if self.tool == Tool::Erase {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut self.erase_mm).range(0.5..=30.0).speed(0.1).prefix("지우개 ").suffix(" mm"));
                        ui.checkbox(&mut self.erase_selected_only, "선택만");
                    });
                }
            });
        });
        group(ui, "단위", |ui| {
            column(ui, |ui| {
                ui.radio_value(&mut self.annots.cm, false, "mm");
                ui.radio_value(&mut self.annots.cm, true, "cm");
            });
        });
    }

    // --------------------------------------------------------------------------------------
    // Muscle analysis
    // --------------------------------------------------------------------------------------
    fn ribbon_muscle(&mut self, ui: &mut Ui) {
        group(ui, "자동 (T1·PDFF)", |ui| {
            let avail = self.tissue_available(self.active);
            if big_ex(ui, "✨", "자동 ROI\n초안", false, avail, "현재 영상에서 지방·근육을 분석해 척추뼈·근육 ROI 초안을 자동으로 만듭니다. 그린 뒤 검토·수정하세요 (되돌리기 Ctrl+Z).").clicked() {
                let a = self.active;
                self.auto_segment(a);
                self.panel_ctx = PanelCtx::Muscle;
                self.show_bone = true;
            }
            column(ui, |ui| {
                if small(ui, "▦", "시리즈 전체", self.auto_job.is_some(), "이 창 시리즈의 모든 영상에 자동 ROI 초안을 만듭니다").clicked() && self.auto_job.is_none() {
                    let a = self.active;
                    self.auto_job_start(a);
                    self.panel_ctx = PanelCtx::Muscle;
                    self.show_bone = true;
                }
                if small(ui, "🎨", "지방/근육 색칠", self.show_tissue, "T1·PDFF로 지방·근육을 색으로 봅니다").clicked() {
                    self.show_tissue = !self.show_tissue;
                }
                ui.label(RichText::new(if avail { "사용 가능" } else { "PDFF 필요" }).small().weak());
            });
        });
        group(ui, "패널", |ui| {
            if big(ui, "📊", "정량 분석", self.show_quant, "PDFF·R2*·HU 등 ROI 수치와 그래프 (Q)").clicked() {
                self.show_quant = !self.show_quant;
                self.panel_ctx = PanelCtx::Muscle;
            }
            if big(ui, "▣", "Bone ROI", self.show_bone, "척추뼈·근육 ROI와 뼈 주변 띠(앞/뒤)의 PDFF·R2* 그래프").clicked() {
                self.show_bone = !self.show_bone;
                self.panel_ctx = PanelCtx::Muscle;
            }
        });
        group(ui, "ROI 그리기", |ui| {
            for (role, tool, icon, label, tip) in [
                (Role::Vertebra, AnnTool::Freehand, "▣", "척추뼈", "척추체 둘레를 자유 ROI로 그립니다 (Axial)"),
                (Role::Muscle, AnnTool::Freehand, "💪", "근육", "근육을 자유 ROI로 그립니다 (여러 개면 합침)"),
                (Role::Level, AnnTool::Rect, "□", "레벨 박스", "Sagittal에서 척추 높이마다 박스 (L1–L5)"),
            ] {
                let on = self.tool == Tool::Annot(tool) && self.draw_role == role;
                if big(ui, icon, label, on, tip).clicked() {
                    self.draw_role = role;
                    self.set_tool(Tool::Annot(tool));
                    self.panel_ctx = PanelCtx::Muscle;
                }
            }
            if big(ui, "✂", "부분 지우기", self.tool == Tool::Erase, "ROI 일부만 지우기 (X)").clicked() {
                self.set_tool(Tool::Erase);
            }
            column(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("다음 레벨").small());
                    egui::ComboBox::from_id_salt("rb_next_level").width(52.0).selected_text(LEVELS[self.next_level as usize]).show_ui(ui, |ui| {
                        for (i, n) in LEVELS.iter().enumerate() {
                            ui.selectable_value(&mut self.next_level, i as u8, *n);
                        }
                    });
                });
                if self.tool == Tool::Erase {
                    ui.add(egui::DragValue::new(&mut self.erase_mm).range(0.5..=30.0).speed(0.1).prefix("지우개 ").suffix(" mm"));
                }
            });
        });
        let a = self.active;
        group(ui, "지방 맵", |ui| {
            column(ui, |ui| {
                let is_map = self.views[a].kind.is_map();
                ui.add_enabled(is_map, egui::Checkbox::new(&mut self.views[a].color_on, "컬러로 보기")).on_hover_text("선택된 창이 PDFF·R2* 등 맵일 때");
                let before = self.r2_mask_on;
                let label = format!("R2* > {:.0} 가리기", self.r2_threshold(a));
                ui.checkbox(&mut self.r2_mask_on, label)
                    .on_hover_text("R2*가 높아 PDFF를 믿기 어려운 픽셀을 색에서 빼고 ROI 계산에서도 뺍니다");
                if before != self.r2_mask_on {
                    audit(&format!("R2* 가림 {},,", if self.r2_mask_on { "켜기" } else { "끄기" }));
                }
                ui.checkbox(&mut self.link_rois, "ROI 연동").on_hover_text("ROI를 같은 위치의 다른 시리즈에도 표시");
            });
        });
        group(ui, "거리 띠 · 좌우", |ui| {
            column(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("경계").small());
                    for i in 0..3 {
                        ui.add(egui::DragValue::new(&mut self.band_edges[i]).range(2.0..=80.0).speed(0.2).suffix("mm"));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("기울기").small());
                    let mut deg = self.bone_div_angle.to_degrees();
                    if ui.add(egui::DragValue::new(&mut deg).range(-60.0..=60.0).speed(0.5).suffix("°")).changed() {
                        self.bone_div_angle = deg.to_radians();
                    }
                });
                ui.checkbox(&mut self.show_bands, "띠·좌우선 표시");
            });
            if self.band_edges[1] <= self.band_edges[0] {
                self.band_edges[1] = self.band_edges[0] + 1.0;
            }
            if self.band_edges[2] <= self.band_edges[1] {
                self.band_edges[2] = self.band_edges[1] + 1.0;
            }
        });
    }

    // --------------------------------------------------------------------------------------
    // Hematoma analysis
    // --------------------------------------------------------------------------------------
    fn ribbon_hema(&mut self, ui: &mut Ui) {
        let list = self.study_series();
        for plane in 0..2usize {
            let (pname, pkey) = if plane == 0 { ("Axial", "ax") } else { ("Sagittal", "sag") };
            group(ui, &format!("{pname} 영상"), |ui| {
                let (c1, c2) = self.hema_pair(plane);
                for which in [true, false] {
                    let (icon, label) = if which { ("T1", "T1 영상 ▾") } else { ("T2", "T2 영상 ▾") };
                    let cur = if which { c1.clone() } else { c2.clone() };
                    let tip = cur.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "고르지 않음".into());
                    let r = big(ui, icon, label, cur.is_some(), &format!("{pname}: {tip}"));
                    let mut pick: Option<Option<String>> = None;
                    dropdown(ui, &format!("{pkey}{}", if which { "t1" } else { "t2" }), r, |ui| {
                        ui.label(RichText::new(format!("{pname} {}", if which { "T1 강조 영상" } else { "T2 강조 영상" })).strong());
                        if list.is_empty() {
                            ui.label("열린 검사가 없습니다");
                        }
                        if ui.selectable_label(cur.is_none(), "쓰지 않음").clicked() {
                            pick = Some(None);
                        }
                        for (u, l, _) in &list {
                            if ui.selectable_label(cur.as_deref() == Some(u.as_str()), l).clicked() {
                                pick = Some(Some(u.clone()));
                            }
                        }
                    });
                    if let Some(u) = pick {
                        self.hema_set(plane, which, u);
                        close_popup(ui);
                    }
                }
                column(ui, |ui| {
                    if small(ui, "★", "자동 선택", false, &format!("검사에서 {pname} T1·T2 시리즈를 이름과 방향으로 고릅니다")).clicked() {
                        self.hema_autopick(plane);
                    }
                    if small(ui, "⇔", "나란히 보기", false, &format!("{pname} T1은 왼쪽, T2는 오른쪽 창에 같은 위치로")).clicked() {
                        self.hema_side_by_side(plane);
                    }
                    let t1 = c1.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "T1 ?".into());
                    let t2 = c2.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "T2 ?".into());
                    ui.label(RichText::new(format!("{t1} · {t2}")).small().weak());
                });
            });
        }
        group(ui, "기준 조직", |ui| {
            let on = self.tool == Tool::Annot(AnnTool::Ellipse) && self.draw_role == Role::Reference;
            if big(ui, "◎", "정상 근육", on, "T1·T2 신호를 비교할 정상 근육에 타원을 그립니다 (없으면 영상 중앙값)").clicked() {
                self.draw_role = Role::Reference;
                self.set_tool(Tool::Annot(AnnTool::Ellipse));
                self.panel_ctx = PanelCtx::Hematoma;
            }
        });
        group(ui, "범위", |ui| {
            let on = self.tool == Tool::Annot(AnnTool::Freehand) && self.draw_role == Role::Hematoma;
            if big(ui, "✏", "출혈 ROI", on, "판정할 부위를 자유 ROI로 둘러쌉니다").clicked() {
                self.draw_role = Role::Hematoma;
                self.set_tool(Tool::Annot(AnnTool::Freehand));
                self.panel_ctx = PanelCtx::Hematoma;
            }
            if big(ui, "✂", "부분 지우기", self.tool == Tool::Erase, "ROI 일부만 지우기 (X)").clicked() {
                self.set_tool(Tool::Erase);
            }
            column(ui, |ui| {
                ui.radio_value(&mut self.hema_scope_roi, true, "출혈 ROI 안");
                ui.radio_value(&mut self.hema_scope_roi, false, "영상 전체");
            });
        });
        group(ui, "표시", |ui| {
            if big(ui, "▦", "히트맵", self.hema_overlay, "단계별 색을 T1·T2 영상 위에 겹쳐 봅니다").clicked() {
                self.hema_overlay = !self.hema_overlay;
            }
            column(ui, |ui| {
                ui.add(egui::Slider::new(&mut self.hema_alpha, 0.15..=1.0).text("진하기").show_value(false));
                ui.checkbox(&mut self.hema_show_other, "액체·판정 보류도 표시");
                ui.checkbox(&mut self.hema_median, "잡음 줄이기");
            });
        });
        group(ui, "결과", |ui| {
            if big(ui, "📋", "결과 패널", self.show_hema && self.panel_ctx == PanelCtx::Hematoma, "단계별 면적·비율과 추정 시기").clicked() {
                if self.panel_ctx == PanelCtx::Hematoma {
                    self.show_hema = !self.show_hema;
                } else {
                    self.show_hema = true;
                }
                self.panel_ctx = PanelCtx::Hematoma;
            }
            if big(ui, "≡", "기준표", self.show_hema_table, "단계별 T1·T2 패턴과 판정 규칙, 참고 자료 검증").clicked() {
                self.show_hema_table = !self.show_hema_table;
            }
        });
        // legend
        group(ui, "색 범례", |ui| {
            for pair in [[Class::Hyperacute, Class::Acute], [Class::EarlySubacute, Class::LateSubacute]] {
                column(ui, |ui| {
                    for c in pair {
                        legend_row(ui, c);
                    }
                });
            }
            column(ui, |ui| {
                legend_row(ui, Class::Chronic);
                if self.hema_show_other {
                    legend_row(ui, Class::Fluid);
                }
            });
        });
    }

    // --------------------------------------------------------------------------------------
    // Multimodal muscle (PDFF + R2* + T1 + T2)
    // --------------------------------------------------------------------------------------
    fn ribbon_multi(&mut self, ui: &mut Ui) {
        let vi = self.active;
        let avail = self.multi_available(vi);
        let map = if avail { self.multi_map(vi).ok() } else { None };
        group(ui, "사용 축", |ui| {
            // which of the four axes are available on this plane
            for pair in [[0usize, 1], [2, 3]] {
                column(ui, |ui| {
                    for k in pair {
                        let src = map.as_ref().and_then(|m| m.source[k].clone());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let (mark, col) = if src.is_some() { ("✔", Color32::from_rgb(120, 220, 140)) } else { ("–", ui.visuals().weak_text_color()) };
                            ui.label(RichText::new(mark).color(col));
                            let l = ui.label(RichText::new(super::multi::AXES[k]).strong());
                            l.on_hover_text(src.unwrap_or_else(|| "이 위치에 해당 영상이 없습니다".into()));
                        });
                    }
                });
            }
            let list = self.study_series();
            column(ui, |ui| {
                for which in [true, false] {
                    let cur = if which { self.hema_t1.clone() } else { self.hema_t2.clone() };
                    let name = cur.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "고르지 않음".into());
                    let r = small(ui, "", &format!("{} 영상 ▾", if which { "T1" } else { "T2" }), cur.is_some(), &name);
                    let mut pick: Option<Option<String>> = None;
                    dropdown(ui, if which { "mt1" } else { "mt2" }, r, |ui| {
                        if ui.selectable_label(cur.is_none(), "쓰지 않음").clicked() {
                            pick = Some(None);
                        }
                        for (u, l, _) in &list {
                            if ui.selectable_label(cur.as_deref() == Some(u.as_str()), l).clicked() {
                                pick = Some(Some(u.clone()));
                            }
                        }
                    });
                    if let Some(u) = pick {
                        if which {
                            self.hema_t1 = u;
                        } else {
                            self.hema_t2 = u;
                        }
                        close_popup(ui);
                    }
                }
                if small(ui, "★", "T1·T2 자동 선택", false, "검사에서 Axial·Sagittal T1·T2 시리즈를 이름과 방향으로 고릅니다").clicked() {
                    self.hema_autopick_all();
                }
            });
        });
        group(ui, "표시", |ui| {
            if big_ex(ui, "▦", "다축 색칠", self.multi_overlay, avail, "네 축을 함께 판정한 조직 색을 영상 위에 겹쳐 봅니다 (켜고 끄기)").clicked() {
                self.multi_overlay = !self.multi_overlay;
            }
            column(ui, |ui| {
                ui.add(egui::Slider::new(&mut self.multi_alpha, 0.15..=1.0).text("진하기").show_value(false));
                ui.checkbox(&mut self.multi_conf_alpha, "불확실한 곳 흐리게").on_hover_text("축이 적거나 서로 맞지 않아 신뢰도가 낮은 픽셀을 옅게 그립니다");
                if !avail {
                    ui.label(RichText::new("같은 위치 PDFF 필요").small().color(Color32::from_rgb(240, 200, 120)));
                }
            });
        });
        group(ui, "자동", |ui| {
            if big_ex(ui, "▣", "자동 ROI", false, avail, "이 영상에서 척추뼈·근육 ROI 초안을 자동으로 만듭니다 (다시 누르면 초안만 교체, 되돌리기 한 번)").clicked() {
                self.multi_auto_segment(vi);
            }
            let running = self.auto_job.is_some();
            if big_ex(ui, "▦", if running { "멈추기" } else { "시리즈\n전체" }, running, avail || running, "이 창 시리즈의 모든 영상에 자동 ROI 초안을 만듭니다 (진행 중에는 눌러서 멈춤)").clicked() {
                if running {
                    self.auto_job = None;
                    self.message = "시리즈 전체 자동 ROI를 멈췄습니다. 만든 초안은 남아 있습니다.".into();
                } else {
                    self.auto_job_start(vi);
                }
            }
            column(ui, |ui| {
                if small(ui, "🗑", "초안 지우기", false, "이 시리즈의 자동 ROI 초안만 지웁니다 (직접 그린 ROI는 유지)").clicked() {
                    self.clear_auto_series(vi);
                }
                if let Some(job) = &self.auto_job {
                    ui.label(RichText::new(format!("{} / {}장", job.done.min(job.total), job.total)).small().color(Color32::from_rgb(255, 215, 40)));
                }
            });
            if big(ui, "📊", "Bone ROI\n리포트", false, "만든 ROI로 좌/우·거리별 근육 지방 리포트를 엽니다").clicked() {
                self.show_bone = true;
                self.panel_ctx = PanelCtx::Muscle;
                self.ribbon_tab = RibbonTab::Muscle;
            }
        });
        group(ui, "결과", |ui| {
            if big(ui, "📋", "결과 패널", self.show_multi && self.panel_ctx == PanelCtx::Multi, "근육 상태 요약, 조직별 면적, 기준값").clicked() {
                if self.panel_ctx == PanelCtx::Multi {
                    self.show_multi = !self.show_multi;
                } else {
                    self.show_multi = true;
                }
                self.panel_ctx = PanelCtx::Multi;
            }
            if let Some(m) = &map {
                column(ui, |ui| {
                    let roi = m.roi.as_ref().filter(|r| r.total() > 0);
                    match (m.fatty_share(), crate::quant::stats(&m.muscle_pdff, 1.0)) {
                        _ if roi.is_some() => {
                            let r = roi.unwrap();
                            if let Some(st) = crate::quant::stats(&r.pdff, 1.0) {
                                ui.label(RichText::new(format!("근육 ROI PDFF {:.1}%", st.mean)).strong());
                            }
                            ui.label(RichText::new(format!("지방·지방섞임 {:.0}%", r.fatty_share())).small());
                        }
                        (Some(share), Some(st)) => {
                            ui.label(RichText::new(format!("연부조직 PDFF {:.1}%", st.mean)).strong());
                            ui.label(RichText::new(format!("지방섞임 {share:.0}%")).small());
                        }
                        _ => {
                            ui.label(RichText::new("근육 없음").small().weak());
                        }
                    }
                    ui.label(RichText::new(format!("축 {} / 4", m.n_axes())).small().weak());
                });
            }
        });
        group(ui, "색 범례 (끄려면 클릭)", |ui| {
            use crate::multimodal::Class as M;
            for pair in [[M::Muscle, M::FattyMuscle], [M::Fat, M::Fluid], [M::Bone, M::Uncertain]] {
                column(ui, |ui| {
                    for c in pair {
                        let hidden = self.multi_hide.contains(&(c as u8));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                            ui.painter().rect_filled(r, 2.0, if hidden { Color32::from_gray(60) } else { c.color() });
                            if ui.selectable_label(!hidden, RichText::new(c.name()).small()).clicked() {
                                if hidden {
                                    self.multi_hide.remove(&(c as u8));
                                } else {
                                    self.multi_hide.insert(c as u8);
                                }
                            }
                        });
                    }
                });
            }
        });
    }

    // --------------------------------------------------------------------------------------
    // CT · 조직 분석
    // --------------------------------------------------------------------------------------
    fn ribbon_xray(&mut self, ui: &mut Ui) {
        group(ui, "영상", |ui| {
            if big(ui, "🖼", "AP · Lateral\n나란히", false, "이 검사의 X-ray 두 장을 나란히 놓고 AP / Lateral을 태그로 구분합니다").clicked() {
                self.xr_side_by_side();
            }
            column(ui, |ui| {
                let cur = self.views[self.active].current().cloned();
                if small(ui, "", "이 창 = AP", cur.is_some() && self.xr.ap == cur, "지금 고른 창의 영상을 AP로 씁니다").clicked() {
                    self.xr.ap = cur.clone();
                }
                if small(ui, "", "이 창 = Lateral", cur.is_some() && self.xr.lat == cur, "지금 고른 창의 영상을 Lateral로 씁니다").clicked() {
                    self.xr.lat = cur;
                }
            });
        });
        group(ui, "그리기", |ui| {
            for (role, tool, icon, label, tip) in [
                (Role::FemoralHead, AnnTool::Ellipse, "⭕", "골두 (원)", "골두 둘레에 맞춰 끌어 그립니다. 그린 모양에 원을 맞춰 중심과 지름을 구합니다."),
                (Role::Vertebra, AnnTool::Freehand, "✏", "척추체", "척추체 둘레를 자유 ROI로 그립니다. AP와 Lateral에 같은 레벨로 그리면 3D 모형이 됩니다."),
                (Role::Endplate, AnnTool::Line, "📏", "S1 상연", "Lateral에서 천골 윗면을 따라 선을 긋습니다 (PI·PT·SS)."),
            ] {
                let on = self.tool == Tool::Annot(tool) && self.draw_role == role;
                if big(ui, icon, label, on, tip).clicked() {
                    self.draw_role = role;
                    self.set_tool(Tool::Annot(tool));
                }
            }
            column(ui, |ui| {
                ui.label(RichText::new("다음 레벨").small().weak());
                egui::ComboBox::from_id_salt("xr_rb_level").width(56.0).selected_text(LEVELS[self.next_level as usize]).show_ui(ui, |ui| {
                    for (i, n) in LEVELS.iter().enumerate() {
                        ui.selectable_value(&mut self.next_level, i as u8, *n);
                    }
                });
            });
        });
        group(ui, "결과", |ui| {
            if big(ui, "📋", "결과 패널", self.xr.show && self.panel_ctx == PanelCtx::Xray, "촬영 방향 단서, 골반 지표, 척추 각도").clicked() {
                self.xr.show = !(self.xr.show && self.panel_ctx == PanelCtx::Xray);
                self.panel_ctx = PanelCtx::Xray;
            }
            if big(ui, "◆", "3D 모형", self.xr.model_open, "AP와 Lateral에 그린 척추체·골두로 입체 모형을 만듭니다").clicked() {
                self.xr.model_open = !self.xr.model_open;
            }
        });
    }

    fn ribbon_fracture(&mut self, ui: &mut Ui) {
        let vi = self.active;
        let ct = self.active_is_ct();
        group(ui, "척추 압박골절", |ui| {
            if big_ex(ui, "▤", "척추 분석\n실행", self.fracture.busy(), ct, "지금 창의 축상 CT 시리즈를 3D로 읽어 척추체 높이를 자동으로 잽니다 (슬라이스 ≤ 3 mm 권장)").clicked() {
                self.fracture_start(vi);
            }
            if big(ui, "📋", "결과 패널", self.fracture.show && self.panel_ctx == PanelCtx::Fracture, "곡면 시상면, 척추체별 높이·등급").clicked() {
                self.fracture.show = !(self.fracture.show && self.panel_ctx == PanelCtx::Fracture);
                self.panel_ctx = PanelCtx::Fracture;
            }
            column(ui, |ui| {
                ui.checkbox(&mut self.fracture.overlay, "축상 영상에 표시");
                if !ct {
                    ui.label(RichText::new("CT 창을 선택").small().weak());
                }
            });
        });
        if let Some(run) = &self.fracture.run {
            let ng = run.res.verts.iter().filter(|v| v.grade > 0).count();
            let worst = run.res.verts.iter().map(|v| v.grade).max().unwrap_or(0);
            group(ui, "요약", |ui| {
                column(ui, |ui| {
                    ui.label(RichText::new(format!("척추체 {}개", run.res.verts.len())).small());
                    ui.label(RichText::new(if ng == 0 { "20% 이상 감소 없음".to_string() } else { format!("압박 의심 {ng}개 (최고 {worst}등급)") }).small().strong());
                });
            });
        }
        group(ui, "다른 골절", |ui| {
            column(ui, |ui| {
                ui.label(RichText::new("좌우 대칭 비교 · 피질 끊김\n· 템플릿 정합: 다음 단계").small().weak());
            });
        });
    }

    fn ribbon_spinehu(&mut self, ui: &mut Ui) {
        let ct = self.active_is_ct();
        group(ui, "Bone ROI", |ui| {
            for (tool, icon, label, tip) in [
                (AnnTool::Freehand, "✏", "자유형\nROI", "뼈 속 해면골을 끌어서 둘러쌉니다 (영상마다 여러 개)"),
                (AnnTool::Ellipse, "○", "타원\nROI", "끌어서 타원 ROI (피질·뒤쪽 정맥총은 빼고)"),
            ] {
                let on = self.tool == Tool::Annot(tool) && self.draw_role == Role::Bone;
                if big(ui, icon, label, on, tip).clicked() {
                    self.draw_role = Role::Bone;
                    self.set_tool(Tool::Annot(tool));
                    self.panel_ctx = PanelCtx::SpineHu;
                    self.spinehu.show = true;
                }
            }
            if big(ui, "✂", "부분 지우기", self.tool == Tool::Erase, "ROI 일부만 지우기 (X)").clicked() {
                self.set_tool(Tool::Erase);
            }
            column(ui, |ui| {
                if small(ui, "⟲", "되돌리기", false, "Ctrl+Z").clicked() {
                    self.cmd_undo();
                }
                ui.label(RichText::new(format!("ROI {}개", self.spinehu.order.len())).small().weak());
            });
        });
        group(ui, "표시", |ui| {
            column(ui, |ui| {
                ui.checkbox(&mut self.spinehu.overlay, "영상에 열지도 (모든 면)");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("진하기").small());
                    ui.add(egui::Slider::new(&mut self.spinehu.alpha, 0.15..=1.0).show_value(false));
                });
                if ui.checkbox(&mut self.spinehu.contrast_adj, "조영 CT −11 HU").on_hover_text("조영제는 해면골 HU를 약 +11 HU 올립니다 (Pickhardt 2016)").changed() {
                    self.spinehu.reset_textures();
                }
            });
        });
        group(ui, "파일", |ui| {
            if big_ex(ui, "💾", "저장\n.BoneQuality", false, ct, "지금 창의 영상(cut)·보기 상태·Bone ROI(이름·순서·값)와 그 DICOM 파일을 한 파일에 저장").clicked() {
                self.bq_save_dialog();
            }
            if big(ui, "📂", "열기", false, ".BoneQuality 파일을 열어 같은 영상·ROI를 다시 봅니다").clicked() {
                let ctx = ui.ctx().clone();
                self.bq_open_dialog(&ctx);
            }
            if big(ui, "📋", "결과 패널", self.spinehu.show && self.panel_ctx == PanelCtx::SpineHu, "마우스 위치 HU, 게이지와 근거, Bone ROI 목록").clicked() {
                self.spinehu.show = !(self.spinehu.show && self.panel_ctx == PanelCtx::SpineHu);
                self.panel_ctx = PanelCtx::SpineHu;
            }
        });
        group(ui, "마우스 위치 골절 위험", |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                match self.spinehu.pointer.filter(|p| self.frame_count.saturating_sub(p.frame) < 3) {
                    Some(p) => {
                        let z = crate::bonehu::zone_of(p.hu);
                        let c = crate::bonehu::ZONES[z].rgb;
                        ui.label(RichText::new(format!("{:.0} HU — {}", p.hu, spinehu::risk_words(z))).small().strong().color(Color32::from_rgb(c.0, c.1, c.2)));
                        spinehu::gauge(ui, 280.0, &[(p.hu, String::new())], false);
                    }
                    None => {
                        ui.label(RichText::new(if ct { "CT 영상 위에 마우스를 올리세요" } else { "CT 창을 선택" }).small().weak());
                        spinehu::gauge(ui, 280.0, &[], false);
                    }
                }
                ui.label(RichText::new("<50 매우 높음 · <90 높음 · ≤110 골다공증 · <160 골감소 · ≥160 정상").small().weak());
            });
        });
    }

    // --------------------------------------------------------------------------------------
    // Infarct (DWI + ADC)
    // --------------------------------------------------------------------------------------
    fn ribbon_mri3d(&mut self, ui: &mut Ui) {
        use super::loc3d::{lps_text, Plane, Weight};
        let list = self.loc3d_candidates();
        group(ui, "영상 지정", |ui| {
            for which in 0..4usize {
                let plane = [Some(Plane::Ax), Some(Plane::Cor), Some(Plane::Sag), None][which];
                let cur = match which {
                    0 => self.loc3d.ax.clone(),
                    1 => self.loc3d.cor.clone(),
                    2 => self.loc3d.sag.clone(),
                    _ => self.loc3d.extra.clone(),
                };
                let (icon, label) = match plane {
                    Some(p) => (p.short(), format!("{} ▾", p.short())),
                    None => ("4", "창 4 ▾".to_string()),
                };
                let title = match plane {
                    Some(p) => format!("창 {} — {}", which + 1, p.ko()),
                    None => "창 4 — 아무 시리즈 (선택)".to_string(),
                };
                let tip = cur.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "고르지 않음".into());
                let r = big(ui, icon, &label, cur.is_some(), &format!("{title}: {tip}"));
                let mut pick: Option<Option<String>> = None;
                dropdown(ui, &format!("loc3d{which}"), r, |ui| {
                    ui.label(RichText::new(&title).strong());
                    if ui.selectable_label(cur.is_none(), "고르지 않음").clicked() {
                        pick = Some(None);
                    }
                    ui.separator();
                    if list.is_empty() {
                        ui.label("열린 MRI/CT 검사가 없습니다");
                    }
                    // this plane first (T1 / T2 / FLAIR tags), then the rest of the study
                    let mut shown = Vec::new();
                    for c in list.iter().filter(|c| plane.is_none() || c.plane == plane) {
                        let t = format!("{}{}{}{}", if c.weight.tag().is_empty() { String::new() } else { format!("[{}] ", c.weight.tag()) }, c.label, if c.post { "  (조영 후)" } else { "" }, format!("  · {}장", c.images));
                        if ui.selectable_label(cur.as_deref() == Some(c.uid.as_str()), t).clicked() {
                            pick = Some(Some(c.uid.clone()));
                        }
                        shown.push(c.uid.clone());
                    }
                    if plane.is_some() {
                        ui.separator();
                        ui.label(RichText::new("다른 방향·기타 시리즈").small().weak());
                        for c in list.iter().filter(|c| !shown.contains(&c.uid)) {
                            let t = format!("{}  ({})", c.label, c.plane.map(|p| p.short()).unwrap_or("여러 방향"));
                            if ui.selectable_label(cur.as_deref() == Some(c.uid.as_str()), RichText::new(t).weak()).clicked() {
                                pick = Some(Some(c.uid.clone()));
                            }
                        }
                    }
                });
                if let Some(u) = pick {
                    match which {
                        0 => self.loc3d.ax = u.clone(),
                        1 => self.loc3d.cor = u.clone(),
                        2 => self.loc3d.sag = u.clone(),
                        _ => self.loc3d.extra = u.clone(),
                    }
                    // Update the assigned pane in any layout, including currently hidden panes.
                    {
                        if let Some(r) = u.as_ref().and_then(|u| self.find_series(u)) {
                            self.assign(which, r);
                            let n = self.views[which].stack.len();
                            self.views[which].index = n / 2;
                            self.loc3d_follow();
                        } else {
                            self.views[which] = View::default();
                        }
                    }
                    close_popup(ui);
                }
            }
            column(ui, |ui| {
                for (w, name) in [(Weight::T2, "T2 우선"), (Weight::T1, "T1 우선")] {
                    if list.iter().all(|c| c.ct) { break; }
                    if ui.radio(self.loc3d.prefer == w, name).on_hover_text("자동 인식이 축상·관상·시상마다 이 강조 영상을 먼저 고릅니다").clicked() && self.loc3d.prefer != w {
                        self.loc3d.prefer = w;
                        self.loc3d_autopick();
                        self.loc3d_layout_size(self.rows, self.cols);
                    }
                }
                if small(ui, "★", "자동 인식", false, "MRI/CT 검사에서 영상 방향으로 AX·COR·SAG를 찾고, CT는 창 4에 Scout를 우선 배치합니다").clicked() {
                    self.loc3d_autopick();
                }
            });
        });
        group(ui, "화면 배치", |ui| {
            for pair in [[("1×1", 1, 1), ("2×1", 2, 1)], [("1×2", 1, 2), ("2×2", 2, 2)]] {
                column(ui, |ui| {
                    for (label, rows, cols) in pair {
                        if small(ui, "", label, self.rows == rows && self.cols == cols, "AX | COR / SAG | 창 4 (CT: Scout 우선)").clicked() {
                            self.loc3d_layout_size(rows, cols);
                        }
                    }
                });
            }
        });
        group(ui, "3D 위치", |ui| {
            if big(ui, "⌖", "3D 위치", self.loc3d.mode, "켜고 영상을 누르면 그 점의 3D 좌표로 나머지 창이 이동하고, 모든 창에 마커로 표시합니다").clicked() {
                self.loc3d.mode = !self.loc3d.mode;
            }
            column(ui, |ui| {
                ui.checkbox(&mut self.loc3d.cross, "십자선");
                if small(ui, "✕", "지우기", false, "표시한 3D 위치를 지웁니다").clicked() {
                    self.loc3d.point = None;
                    self.loc3d.src = None;
                }
            });
        });
        group(ui, "현재 위치", |ui| {
            column(ui, |ui| match self.loc3d.point {
                Some(p) => {
                    ui.label(RichText::new(lps_text(p)).strong());
                    ui.label(RichText::new("R/L·A/P·S/I = 환자 기준 (DICOM 좌표, mm)").small().weak());
                }
                None => {
                    ui.label(RichText::new("아직 없음").weak());
                    ui.label(RichText::new("[3D 위치]를 켜고 영상을 누르세요").small().weak());
                }
            });
        });
    }

    fn ribbon_infarct(&mut self, ui: &mut Ui) {
        let list = self.infarct_series_list();
        group(ui, "영상 지정", |ui| {
            for which in 0..3usize {
                let (icon, label, title) = match which {
                    0 => ("DWI", "DWI ▾", "확산 강조 영상 (b ≥ 500, b0 함께 있어도 됨)"),
                    1 => ("ADC", "ADC ▾", "ADC 맵"),
                    _ => ("FL", "FLAIR ▾", "축상 FLAIR (DWI–FLAIR 불일치, 선택)"),
                };
                let cur = match which {
                    0 => self.infarct.dwi.clone(),
                    1 => self.infarct.adc.clone(),
                    _ => self.infarct.flair.clone(),
                };
                let on = match which {
                    1 => cur.is_some() && !self.infarct.adc_compute,
                    2 => cur.is_some() && self.infarct.use_flair,
                    _ => cur.is_some(),
                };
                let tip = match which {
                    1 if self.infarct.adc_compute || cur.is_none() => "b0·고 b값에서 계산".to_string(),
                    2 if !self.infarct.use_flair => "쓰지 않음".to_string(),
                    _ => cur.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "고르지 않음".into()),
                };
                let r = big(ui, icon, label, on, &format!("{title}: {tip}"));
                // Some(None) = none / compute, Some(Some(uid)) = series
                let mut pick: Option<Option<String>> = None;
                let mut from_pane: Option<usize> = None;
                dropdown(ui, &format!("inf{which}"), r, |ui| {
                    ui.label(RichText::new(title).strong());
                    let none_label = match which {
                        0 => "고르지 않음",
                        1 => "ADC 계산 (DWI의 b0·고 b값에서)",
                        _ => "쓰지 않음",
                    };
                    let none_on = match which {
                        1 => self.infarct.adc_compute || cur.is_none(),
                        2 => !self.infarct.use_flair || cur.is_none(),
                        _ => cur.is_none(),
                    };
                    if ui.selectable_label(none_on, none_label).clicked() {
                        pick = Some(None);
                    }
                    ui.separator();
                    ui.label(RichText::new("창에 띄운 영상").small().weak());
                    for vi in 0..(self.rows * self.cols).min(self.views.len()) {
                        if let Some(u) = &self.views[vi].series_uid {
                            if ui.button(format!("창 {} — {}", vi + 1, self.series_label(u))).clicked() {
                                from_pane = Some(vi);
                            }
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("검사의 시리즈").small().weak());
                    if list.is_empty() {
                        ui.label("열린 MRI 검사가 없습니다");
                    }
                    for s in &list {
                        let b = s.bvals.iter().flatten().fold(0.0f64, |a, x| a.max(*x));
                        let t = if b >= 300.0 { format!("{}  (b{:.0})", s.desc, b) } else { s.desc.clone() };
                        if ui.selectable_label(on && cur.as_deref() == Some(s.uid.as_str()), t).clicked() {
                            pick = Some(Some(s.uid.clone()));
                        }
                    }
                });
                if let Some(vi) = from_pane {
                    pick = Some(self.views[vi].series_uid.clone());
                }
                if let Some(u) = pick {
                    match which {
                        0 => self.infarct.dwi = u,
                        1 => {
                            self.infarct.adc_compute = u.is_none();
                            if u.is_some() {
                                self.infarct.adc = u;
                            }
                        }
                        _ => {
                            self.infarct.use_flair = u.is_some();
                            if u.is_some() {
                                self.infarct.flair = u;
                            }
                        }
                    }
                    self.infarct.how = "직접 지정".into();
                    self.infarct.run = None;
                    close_popup(ui);
                }
            }
            column(ui, |ui| {
                if small(ui, "★", "자동 인식", false, "검사에서 DWI·ADC·FLAIR를 이름·Image Type·b값·위치로 찾습니다").clicked() {
                    self.infarct.adc_compute = false;
                    self.infarct.use_flair = true;
                    self.infarct_autopick();
                    self.infarct.run = None;
                }
                if small(ui, "▦", "창에서 인식", false, "2×2 창에 띄운 영상 중 DWI·ADC를 머리글과 영상 내용으로 알아내 바로 분석합니다").clicked() {
                    self.infarct.adc_compute = false;
                    self.infarct_from_panes(true);
                }
                if small(ui, "⊞", "2×2 배치", false, "DWI | ADC / FLAIR | b0 를 같은 위치로 나란히").clicked() {
                    self.infarct_layout();
                }
            });
        });
        group(ui, "분석", |ui| {
            if big_ex(ui, "◉", "경색 분석\n실행", self.infarct.busy(), self.infarct.dwi.is_some() && !self.infarct.busy(), "지정한 DWI·ADC 전체를 읽어 확산 제한(급성 경색)을 찾고 병변마다 판정합니다").clicked() {
                self.infarct_start();
            }
            if big(ui, "⌖", "위치 확인", self.infarct.probe_mode, "켜고 영상(DWI·ADC·FLAIR 어느 창이든)을 누르면 그 위치가 확산 제한인지 판정합니다").clicked() {
                self.infarct.probe_mode = !self.infarct.probe_mode;
                if self.infarct.probe_mode && self.infarct.run.is_none() && !self.infarct.busy() {
                    self.infarct_start();
                }
            }
            if big(ui, "📋", "결과 패널", self.infarct.show && self.panel_ctx == PanelCtx::Infarct, "병변 목록·점수·위치 확인 결과·방법").clicked() {
                self.infarct.show = !(self.infarct.show && self.panel_ctx == PanelCtx::Infarct);
                self.panel_ctx = PanelCtx::Infarct;
            }
        });
        group(ui, "표시", |ui| {
            column(ui, |ui| {
                ui.checkbox(&mut self.infarct.overlay, "영상에 색 표시");
                ui.add(egui::Slider::new(&mut self.infarct.alpha, 0.15..=1.0).text("진하기").show_value(false));
            });
            column(ui, |ui| {
                ui.checkbox(&mut self.infarct.show_artifact, "인공물 가능성도");
                ui.checkbox(&mut self.infarct.show_shine, "T2 shine-through");
                ui.checkbox(&mut self.infarct.use_flair, "FLAIR 비교");
            });
        });
        if let Some(run) = &self.infarct.run {
            let nl = run.res.lesions.iter().filter(|l| l.verdict == Verdict::Likely).count();
            let ns = run.res.lesions.iter().filter(|l| l.verdict == Verdict::Suspect).count();
            group(ui, "요약", |ui| {
                column(ui, |ui| {
                    ui.label(RichText::new(if nl + ns == 0 { "확산 제한 병변 없음".to_string() } else { format!("가능성 높음 {nl} · 의심 {ns}") }).small().strong());
                    ui.label(RichText::new(format!("ADC: {}", run.adc_src)).small().weak());
                });
            });
        } else if let Some((a, b)) = self.infarct.progress() {
            group(ui, "요약", |ui| {
                column(ui, |ui| {
                    ui.label(RichText::new(format!("읽는 중 {a}/{b}")).small());
                });
            });
        }
        group(ui, "색 범례", |ui| {
            column(ui, |ui| {
                for v in [Verdict::Likely, Verdict::Suspect] {
                    let (r, g, b) = v.rgb();
                    ui.label(RichText::new(format!("■ {}", v.ko())).small().color(Color32::from_rgb(r, g, b)));
                }
            });
            column(ui, |ui| {
                for v in [Verdict::Artifact, Verdict::Shine] {
                    let (r, g, b) = v.rgb();
                    ui.label(RichText::new(format!("■ {}", v.ko())).small().color(Color32::from_rgb(r, g, b)));
                }
            });
        });
    }

    fn ribbon_cta(&mut self, ui: &mut Ui) {
        let vi = self.active;
        let ct = self.active_is_ct();
        group(ui, "3D 혈관", |ui| {
            if big_ex(ui, "혈", "MIP 3D\n(전체)", false, ct, "시리즈 전체를 흑백 최대 밝기 투영(MIP)으로 돌려 봅니다").clicked() {
                self.cta_open_3d(vi, false);
            }
            if big_ex(ui, "✂", "ROI만\n3D로", false, ct, "영상에 그린 사각형(또는 타원) ROI와 시작·끝 영상 사이만 잘라 봅니다. 머리·목·다리 어디든").clicked() {
                self.cta_open_3d(vi, true);
            }
            column(ui, |ui| {
                ui.checkbox(&mut self.volren.bone_rm, "뼈 제거").on_hover_text("피질골(≥ 700 HU)과 그 안 골수를 지운 뒤 3D로 엽니다. 뼈에 바짝 붙은 혈관(예: 두개저 내경동맥, 추골동맥)은 함께 잘릴 수 있습니다");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("MIP 창").small());
                    ui.add(egui::DragValue::new(&mut self.volren.mip_wl.0).speed(5.0).suffix(""));
                    ui.add(egui::DragValue::new(&mut self.volren.mip_wl.1).speed(5.0).range(10.0..=4000.0));
                });
            });
        });
        group(ui, "ROI 범위", |ui| {
            if big_ex(ui, "□", "사각형\nROI 그리기", matches!(self.tool, Tool::Annot(AnnTool::Rect)), ct, "보고 싶은 혈관 둘레에 사각형을 그립니다 (가로·세로 범위)").clicked() {
                self.set_tool(Tool::Annot(AnnTool::Rect));
            }
            column(ui, |ui| {
                let idx = self.views[vi].index;
                ui.horizontal(|ui| {
                    if ui.small_button("시작 = 지금 영상").clicked() {
                        self.cta.z_a = Some(idx);
                    }
                    ui.label(RichText::new(self.cta.z_a.map(|z| format!("{}", z + 1)).unwrap_or("—".into())).small());
                });
                ui.horizontal(|ui| {
                    if ui.small_button("끝 = 지금 영상").clicked() {
                        self.cta.z_b = Some(idx);
                    }
                    ui.label(RichText::new(self.cta.z_b.map(|z| format!("{}", z + 1)).unwrap_or("—".into())).small());
                });
                if ui.small_button("범위 해제").clicked() {
                    self.cta.z_a = None;
                    self.cta.z_b = None;
                }
            });
        });
        group(ui, "혈관 단면", |ui| {
            if big_ex(ui, "•", "점 찍어\n지름 재기", matches!(self.tool, Tool::Annot(AnnTool::Point)), ct, "혈관 안을 클릭하면 단면 윤곽(반값 경계)과 최소·최대 지름, 면적을 보입니다").clicked() {
                self.set_tool(Tool::Annot(AnnTool::Point));
            }
            if big(ui, "📋", "결과 패널", self.cta.show && self.panel_ctx == PanelCtx::Cta, "측정한 단면 목록, 기준 대비 협착률").clicked() {
                self.cta.show = !(self.cta.show && self.panel_ctx == PanelCtx::Cta);
                self.panel_ctx = PanelCtx::Cta;
            }
        });
        group(ui, "혈관 창", |ui| {
            column(ui, |ui| {
                for (name, c, w) in [("CTA (300/800)", 300.0, 800.0), ("석회 (400/1500)", 400.0, 1500.0), ("연부 (40/400)", 40.0, 400.0)] {
                    if ui.small_button(name).on_hover_text("영상 창과 MIP 창을 함께 바꿉니다").clicked() {
                        self.volren.mip_wl = (c, w);
                        let a = self.active;
                        self.views[a].wl = Some((c as f64, w as f64));
                    }
                }
            });
        });
        if !ct {
            column(ui, |ui| {
                ui.label(RichText::new("CT 창을 선택").small().weak());
            });
        }
    }

    fn ribbon_brain(&mut self, ui: &mut Ui) {
        let vi = self.active;
        let ct = self.active_is_ct();
        group(ui, "분석", |ui| {
            if big_ex(ui, "뇌", "뇌 분석\n실행", self.brain.busy(), ct, "지금 창의 머리 CT 시리즈 전체에서 두개강·뇌·CSF 부피와 Evans index를 구합니다 (자동, 표식 없음)").clicked() {
                self.brain_start(vi);
            }
            if big(ui, "📋", "결과 패널", self.brain.show && self.panel_ctx == PanelCtx::Brain, "수치, 문헌 기준 그래프, 판정 규칙").clicked() {
                self.brain.show = !(self.brain.show && self.panel_ctx == PanelCtx::Brain);
                self.panel_ctx = PanelCtx::Brain;
            }
            let on = self.tool == Tool::Annot(AnnTool::Freehand) && self.draw_role == Role::Skull;
            if big_ex(ui, "✏", "두개 경계
그리기", on, ct, "두개골 고리가 열려(두개저·수술 부위) 측정이 안 되는 영상에서, 두개골 안쪽을 따라 자유 ROI로 그립니다. 그린 선을 두개골로 보고 그 안을 두개강으로 다시 분석합니다 (지우면 원래대로).").clicked() {
                self.draw_role = Role::Skull;
                self.set_tool(Tool::Annot(AnnTool::Freehand));
            }
            if !ct {
                column(ui, |ui| {
                    ui.label(RichText::new("CT 창을 선택").small().weak());
                });
            }
        });
        group(ui, "영상 위 표시", |ui| {
            column(ui, |ui| {
                ui.checkbox(&mut self.brain.overlay, "구역 색칠");
                ui.checkbox(&mut self.brain.lines, "Evans 측정선");
                ui.checkbox(&mut self.brain.hu_view, "HU 연속 보기 (출혈)")
                    .on_hover_text("두개강 안을 HU에 따라 한 색(빨강)의 밝기로 칠합니다. 뇌(20–40 HU)는 어두운 막, 응고된 급성 혈액(55–90 HU)은 밝게 — 경계(40–55 HU)는 빈혈·초급성 출혈·얇은 축외 혈종에서 보입니다. 축내/축외는 HU가 아니라 위치·모양으로 구분됩니다.");
                ui.add(egui::Slider::new(&mut self.brain.alpha, 0.15..=1.0).text("진하기").show_value(false));
            });
            column(ui, |ui| {
                for c in [crate::brain::BClass::Vent, crate::brain::BClass::Ext, crate::brain::BClass::Brain] {
                    let mut on = !self.brain.hide.contains(&(c as u8));
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        let (cr, cg, cb) = c.rgb();
                        ui.painter().rect_filled(r, 2.0, Color32::from_rgb(cr, cg, cb));
                        if ui.checkbox(&mut on, RichText::new(c.name()).small()).changed() {
                            if on {
                                self.brain.hide.remove(&(c as u8));
                            } else {
                                self.brain.hide.insert(c as u8);
                            }
                        }
                    });
                }
            });
        });
        group(ui, "저장", |ui| {
            let has = self.brain.run.as_ref().map(|r| self.views[vi].series_uid.as_deref() == Some(r.uid.as_str())).unwrap_or(false);
            if big_ex(ui, "💾", "결과 NIfTI
저장", false, ct, if has { "영상 + 뇌 분석 결과(자동·수동 Evans 마커, 중심선, 부피, 출혈) + 측정·ROI를 .nii.gz로 저장합니다. 구역(뇌실·CSF·뇌·출혈)은 _brain.nii.gz 라벨 영상으로 따로 저장됩니다. 다시 열면 저장 당시 표시가 보입니다." } else { "뇌 분석을 먼저 실행하면 결과도 함께 저장됩니다 (지금은 영상과 측정·ROI만)" }).clicked() {
                self.cmd_export_nifti(vi);
            }
        });
        group(ui, "이동", |ui| {
            let has = self.brain.run.as_ref().map(|r| r.totals.evans.is_some()).unwrap_or(false);
            if big_ex(ui, "📏", "Evans 최대\n영상으로", false, has, "전각이 가장 넓은 영상으로 갑니다 (측정선 확인)").clicked() {
                self.brain_goto_evans();
            }
        });
        if let Some(run) = &self.brain.run {
            let t = &run.totals;
            group(ui, "요약", |ui| {
                column(ui, |ui| {
                    ui.label(RichText::new(format!("ICV {:.0} mL · 뇌 {:.0} mL", t.icv, t.brain + t.dense)).small());
                    ui.label(RichText::new(format!("BPF {:.3}", t.bpf)).small().strong());
                    ui.label(RichText::new(match t.evans { Some((ei, _, _)) => format!("Evans index {ei:.3}"), None => "Evans index —".into() }).small().strong());
                });
            });
        }
    }

    fn ribbon_tissue(&mut self, ui: &mut Ui) {
        let vi = self.active;
        let blocked = self.tissue_blocked(vi);
        let avail = self.analysis() && self.tissue_available(vi) && !blocked;
        group(ui, "조직 색칠", |ui| {
            if big_ex(ui, "🎨", "조직 색칠", self.show_tissue, avail, "CT는 HU로, MRI는 PDFF로 조직을 자동으로 색칠합니다 (켜고 끄기)").clicked() {
                self.show_tissue = !self.show_tissue;
            }
            column(ui, |ui| {
                ui.add(egui::Slider::new(&mut self.tissue_alpha, 0.15..=1.0).text("진하기").show_value(false));
                if blocked {
                    ui.label(RichText::new(if self.views[vi].modality == "MR" { "이 영상은 MRI입니다 · 표시 안 함" } else { "CT가 아닌 영상 · 표시 안 함" }).small().color(Color32::from_rgb(240, 200, 120)));
                    if ui.small_button("강제 보기…").on_hover_text("확인 창에서 '강제 보기'를 누르면 이 창에 색칠을 표시합니다").clicked() {
                        self.tissue_force_ask = Some(vi);
                    }
                } else if !avail {
                    ui.label(RichText::new("CT 또는 같은 위치 PDFF 필요").small().color(Color32::from_rgb(240, 200, 120)));
                } else {
                    ui.label(RichText::new(if self.active_is_ct() { "CT: HU 기준" } else { "MRI: PDFF 기준 (지방/근육)" }).small().weak());
                }
            });
        });
        group(ui, "조직 (끄려면 클릭)", |ui| {
            if avail {
                egui::ScrollArea::vertical().id_salt("tissuelegend").max_height(CONTENT_H + CAPTION_H).show(ui, |ui| {
                    self.tissue_legend(ui, vi);
                });
            } else {
                ui.label(RichText::new("—").weak());
            }
        });
        group(ui, "3D", |ui| {
            let ct = self.active_is_ct();
            if big_ex(ui, "✨", "볼륨 3D\n(큰 화면)", self.volren.open, ct, "CT를 통째로 입체로 그립니다: 매끄러운 음영, 프리셋(뼈·혈관·근육…), 돌리기·확대·자르기. 그래픽 카드로 계산합니다.").clicked() {
                if self.volren.open {
                    self.volren_close(ui.ctx());
                } else {
                    let a = self.active;
                    // the ordinary 3-D view: colour presets, bone kept (the CTA tab sets its own)
                    self.volren.force_mip = false;
                    self.volren.bone_rm = false;
                    self.volren_open(a);
                }
            }
            if big_ex(ui, "◆", "표면 3D", self.vol3d.open, ct, "고른 조직(기본: 뼈)의 표면만 작은 창에 그립니다. 그래픽 카드 없이도 동작합니다.").clicked() {
                if self.vol3d.open {
                    self.vol3d.open = false;
                } else {
                    let a = self.active;
                    self.vol3d_open(a);
                }
            }
            if !ct {
                column(ui, |ui| {
                    ui.label(RichText::new("CT 창을 선택").small().weak());
                });
            }
        });
        if self.active_is_ct() {
            group(ui, "HU 경계", |ui| {
                column(ui, |ui| {
                    let h = &mut self.tissue_hu;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("지방<").small());
                        ui.add(egui::DragValue::new(&mut h.fat_fluid).speed(1.0).suffix("HU"));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("근육<").small());
                        ui.add(egui::DragValue::new(&mut h.muscle_disc).speed(1.0).suffix("HU"));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("뼈≥").small());
                        ui.add(egui::DragValue::new(&mut h.disc_bone).speed(1.0).suffix("HU"));
                    });
                });
                self.tissue_hu.sanitize();
            });
        } else if avail {
            group(ui, "지방 기준", |ui| {
                column(ui, |ui| {
                    ui.add(egui::Slider::new(&mut self.tissue_fat_thr, 10.0..=90.0).text("PDFF ≥ 지방").suffix("%"));
                    ui.label(RichText::new("PDFF가 이 값 이상이면 지방, 아니면 근육").small().weak());
                });
            });
        }
    }

    // --------------------------------------------------------------------------------------
    // 보기
    // --------------------------------------------------------------------------------------
    fn ribbon_view(&mut self, ui: &mut Ui) {
        group(ui, "영상 위 표시", |ui| {
            column(ui, |ui| {
                ui.checkbox(&mut self.show_overlay, "환자/영상 정보");
                ui.checkbox(&mut self.show_annots, "측정/주석");
            });
            column(ui, |ui| {
                ui.checkbox(&mut self.show_refs, "참조선: 현재 위치");
                ui.checkbox(&mut self.show_ref_bounds, "참조선: 처음/끝");
            });
        });
        group(ui, "창", |ui| {
            if big(ui, "🏷", "DICOM 태그", self.show_tags, "").clicked() {
                self.show_tags = !self.show_tags;
            }
            let n_err = self.lib.problems.iter().filter(|p| p.kind == ProblemKind::Error).count();
            let label = if n_err > 0 { format!("문제 {n_err}") } else { format!("문제 ({})", self.lib.problems.len()) };
            if big(ui, if n_err > 0 { "⚠" } else { "ⓘ" }, &label, self.show_problems, "읽지 못한 파일과 이유").clicked() {
                self.show_problems = !self.show_problems;
            }
        });
        if ANALYSIS_BUILD {
            group(ui, "분석 모듈", |ui| {
                column(ui, |ui| {
                    let before = self.analysis_on;
                    ui.checkbox(&mut self.analysis_on, "분석 모듈 사용 (연구용)")
                        .on_hover_text("끄면 일반 PACS 뷰어로만 동작합니다 (Muscle·Hematoma analysis 숨김)");
                    if before != self.analysis_on {
                        audit(&format!("분석 모듈 {},,", if self.analysis_on { "켜기" } else { "끄기" }));
                        for v in &mut self.views {
                            v.tex_sig = None;
                        }
                    }
                });
            });
        }
        group(ui, "도움말", |ui| {
            if big(ui, "⌨", "단축키", self.show_help, "마우스·단축키 안내 (F1)").clicked() {
                self.show_help = true;
            }
            if big(ui, "ⓘ", "허가·인증", self.show_reg, "이 프로그램의 지표와 의료기기 허가·인증의 관계").clicked() {
                self.show_reg = true;
            }
            if big(ui, "ⓒ", "라이선스", self.show_license, "저작자·저작권·사용 허가 (윤선진 / Seon-Jin Yoon)").clicked() {
                self.show_license = true;
            }
        });
    }
}

fn legend_row(ui: &mut Ui, c: Class) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, c.color());
        ui.label(RichText::new(format!("{} {}", c.name(), c.age())).small()).on_hover_text(c.look_alike());
    });
}
