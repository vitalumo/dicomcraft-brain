//! CTA tab (analysis module): CT angiography of any region — head, neck, trunk, legs.
//!
//! * 3-D: the GPU volume view (3D Slicer's ray-casting method and presets, re-implemented in
//!   `volren.rs`) opened as a grey MIP, optionally with bone removed while loading, cropped to a
//!   box drawn on a slice and a start / end slice range.
//! * Vessel cross-sections: every point annotation on the series is a measuring site; the lumen
//!   around it is outlined at half maximum (`crate::vessel`), with diameters and area. One site can
//!   be the reference: the others then get % stenosis against it.

use super::*;
use crate::vessel::{self, Lumen};

pub(super) struct CtaState {
    pub show: bool,
    /// (image, annotation id) of the reference site
    pub reference: Option<(AKey, u64)>,
    /// slab for the 3-D view: stack indices of the two ends (None = whole series)
    pub z_a: Option<usize>,
    pub z_b: Option<usize>,
    pub max_r_mm: f64,
    cache: RefCell<HashMap<(AKey, u32, u32), Option<Rc<Lumen>>>>,
}

impl Default for CtaState {
    fn default() -> Self {
        CtaState { show: true, reference: None, z_a: None, z_b: None, max_r_mm: 25.0, cache: RefCell::new(HashMap::new()) }
    }
}

/// One measuring site.
pub(super) struct Site {
    pub key: AKey,
    pub id: u64,
    pub stack_index: usize,
    pub lumen: Option<Rc<Lumen>>,
}

impl ViewerApp {
    fn cta_is_ct(&self, vi: usize) -> bool {
        let v = &self.views[vi];
        v.kind == MapKind::Ct || v.modality == "CT"
    }

    /// Lumen at image point `p` of image `key` (cached).
    pub(super) fn cta_lumen(&self, key: &AKey, p: Pos2, geom: Option<Geom>) -> Option<Rc<Lumen>> {
        let ck = (key.clone(), p.x.to_bits(), p.y.to_bits());
        if let Some(v) = self.cta.cache.borrow().get(&ck) {
            return v.clone();
        }
        let img = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => img,
            _ => return None,
        };
        let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
        let Pixels::Mono(px) = &f.pixels else { return None };
        let (sx, sy) = match geom {
            Some(g) => (g.col_sp, g.row_sp),
            None => img.pixel_spacing.map(|(r, c)| (c, r)).unwrap_or((1.0, 1.0)),
        };
        let l = vessel::measure_lumen(px, f.width as usize, f.height as usize, sx, sy, p.x, p.y, self.cta.max_r_mm).map(Rc::new);
        let mut c = self.cta.cache.borrow_mut();
        if c.len() > 400 {
            c.clear();
        }
        c.insert(ck, l.clone());
        l
    }

    /// Every point annotation on the series of pane `vi`, measured.
    pub(super) fn cta_sites(&self, vi: usize) -> Vec<Site> {
        let v = &self.views[vi];
        let mut out = Vec::new();
        for (si, key) in v.stack.iter().enumerate() {
            for a in self.annots.list(key) {
                if let Shape::Point(p) = a.shape {
                    let geom = v.geoms.get(si).copied().flatten();
                    out.push(Site { key: key.clone(), id: a.id, stack_index: si, lumen: self.cta_lumen(key, p, geom) });
                }
            }
        }
        out
    }

    pub(super) fn cta_overlay_on(&self, vi: usize) -> bool {
        self.analysis() && self.ribbon_tab == RibbonTab::Cta && self.cta_is_ct(vi)
    }

    /// Lumen outlines and minimum-diameter lines of the sites on the shown image.
    pub(super) fn draw_cta_overlay(&self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let Some(akey) = self.views[vi].current().cloned() else { return };
        let akey = &akey;
        let (iw, ih) = match self.dec.get(&akey.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => {
                let f = &img.frames[(akey.1 as usize).min(img.frames.len() - 1)];
                (f.width as u32, f.height as u32)
            }
            _ => return,
        };
        let disp = self.display_rect(vi, rect, iw, ih);
        let painter = ui.painter_at(rect);
        let painter = &painter;
        let to_screen = |p: Pos2| self.image_to_screen(vi, disp, p, iw, ih);
        let geom = self.views[vi].geoms.get(self.views[vi].index).copied().flatten();
        let refl = self.cta_reference_lumen(vi);
        for a in self.annots.list(akey) {
            let Shape::Point(p) = a.shape else { continue };
            let Some(l) = self.cta_lumen(akey, p, geom) else {
                shadow_text(painter, to_screen(p) + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, "혈관 아님 (HU < 100)", 12.0, Color32::from_rgb(240, 170, 70));
                continue;
            };
            let is_ref = self.cta.reference.as_ref() == Some(&(akey.clone(), a.id));
            let col = if is_ref { Color32::from_rgb(120, 255, 140) } else if l.open { Color32::from_rgb(240, 170, 70) } else { Color32::from_rgb(90, 220, 255) };
            for (x, y) in &l.outline {
                let c = to_screen(Pos2::new(*x, *y));
                painter.circle_filled(c, 1.2, col);
            }
            let (a0, b0) = l.min_line;
            painter.line_segment([to_screen(Pos2::new(a0.0, a0.1)), to_screen(Pos2::new(b0.0, b0.1))], Stroke::new(1.5_f32, Color32::from_rgb(255, 230, 60)));
            let mut txt = format!("최소 {:.1} · 최대 {:.1} mm\n면적 {:.1} mm²", l.min_diam_mm, l.max_diam_mm, l.area_mm2);
            if is_ref {
                txt += "\n기준";
            } else if let Some(r) = &refl {
                let (d, ar) = vessel::stenosis(&l, r);
                txt += &format!("\n협착 지름 {d:.0}% · 면적 {ar:.0}%");
            }
            if l.open {
                txt += "\n경계 불분명";
            }
            shadow_text(painter, to_screen(Pos2::new(l.centre.0, l.centre.1)) + Vec2::new(12.0, -10.0), Align2::LEFT_BOTTOM, &txt, 12.5, col);
        }
    }

    fn cta_reference_lumen(&self, vi: usize) -> Option<Rc<Lumen>> {
        let (k, id) = self.cta.reference.clone()?;
        let v = &self.views[vi];
        let si = v.stack.iter().position(|x| *x == k)?;
        let p = self.annots.list(&k).iter().find(|a| a.id == id).and_then(|a| if let Shape::Point(p) = a.shape { Some(p) } else { None })?;
        self.cta_lumen(&k, p, v.geoms.get(si).copied().flatten())
    }

    /// Open the 3-D view of pane `vi` as a CTA: grey MIP, cropped to the box ROI on the shown
    /// image (the selected rectangle / ellipse, else the last one) and the slab ends.
    pub(super) fn cta_open_3d(&mut self, vi: usize, crop: bool) {
        if !self.cta_is_ct(vi) {
            self.message = "CTA 3D는 CT 시리즈에서 쓸 수 있습니다.".into();
            return;
        }
        self.volren.force_mip = true;
        self.volren.mip_grey = true;
        self.volren_open(vi);
        self.volren.quad = self.volren.open;
        if !self.volren.open || !crop {
            return;
        }
        let r = &self.volren;
        let (sw, sh) = (r.src_px.0.max(1) as f32, r.src_px.1.max(1) as f32);
        let mut c = [0.0f32, 1.0, 0.0, 1.0, 0.0, 1.0];
        let mut what = Vec::new();
        if let Some(key) = self.views[vi].current().cloned() {
            let list = self.annots.list(&key);
            let sel = self.annots.selected.as_ref().filter(|(k, _)| *k == key).map(|(_, id)| *id);
            let boxed = list.iter().filter(|a| matches!(a.shape, Shape::Rect(..) | Shape::Ellipse(..))).find(|a| Some(a.id) == sel).or_else(|| list.iter().rev().find(|a| matches!(a.shape, Shape::Rect(..) | Shape::Ellipse(..))));
            if let Some(a) = boxed {
                if let Shape::Rect(p, q) | Shape::Ellipse(p, q) = a.shape {
                    c[0] = (p.x.min(q.x) / sw).clamp(0.0, 1.0);
                    c[1] = (p.x.max(q.x) / sw).clamp(0.0, 1.0);
                    c[2] = (p.y.min(q.y) / sh).clamp(0.0, 1.0);
                    c[3] = (p.y.max(q.y) / sh).clamp(0.0, 1.0);
                    what.push("영상 위 사각형 ROI");
                }
            }
        }
        let n = r.order.len().max(1) as f32;
        let zpos = |si: usize| r.order.iter().position(|x| *x == si);
        if let (Some(a), Some(b)) = (self.cta.z_a.and_then(zpos), self.cta.z_b.and_then(zpos)) {
            c[4] = a.min(b) as f32 / n;
            c[5] = (a.max(b) + 1) as f32 / n;
            what.push("시작·끝 영상");
        }
        if c[1] - c[0] < 0.02 || c[3] - c[2] < 0.02 || c[5] - c[4] < 0.5 / n {
            self.message = "ROI가 너무 작아 자르지 않았습니다.".into();
            return;
        }
        self.volren.crop = c;
        self.message = if what.is_empty() { "ROI가 없어 시리즈 전체를 보입니다. 단면의 ROI 테두리를 끌어 범위를 조절하세요.".into() } else { format!("CTA 3D를 {}로 잘랐습니다.", what.join(" + ")) };
    }

    pub(super) fn cta_panel(&mut self, ui: &mut egui::Ui) {
        let vi = self.active;
        ui.heading("CTA — 혈관 단면");
        ui.label(RichText::new("머리·목·몸통·다리 어디든: 혈관 위에 점을 찍으면 그 단면을 반값 경계(FWHM)로 잽니다. 연구용.").small().color(Color32::from_rgb(255, 170, 90)));
        if !self.cta_is_ct(vi) {
            ui.label(RichText::new("CT 창을 선택하세요.").color(Color32::from_rgb(240, 170, 70)));
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("• 점 찍기").on_hover_text("혈관 안을 클릭합니다 (가장 밝은 곳으로 자동으로 옮겨 갑니다)").clicked() {
                self.set_tool(Tool::Annot(AnnTool::Point));
            }
            ui.add(egui::DragValue::new(&mut self.cta.max_r_mm).speed(0.5).range(5.0..=60.0).prefix("탐색 반경 ").suffix(" mm")).on_hover_text("대동맥·동맥류처럼 큰 혈관은 늘리세요");
        });
        let sites = self.cta_sites(vi);
        if sites.is_empty() {
            ui.label(RichText::new("아직 측정한 점이 없습니다.").weak());
        }
        let refl = self.cta_reference_lumen(vi);
        let mut set_ref: Option<Option<(AKey, u64)>> = None;
        let mut goto: Option<usize> = None;
        egui::Grid::new("cta_sites").striped(true).spacing([6.0, 3.0]).show(ui, |ui| {
            for h in ["기준", "영상", "최소/최대 지름", "면적", "HU (내강/주변)", "협착"] {
                ui.label(RichText::new(h).small().strong());
            }
            ui.end_row();
            for s in &sites {
                let is_ref = self.cta.reference.as_ref() == Some(&(s.key.clone(), s.id));
                if ui.radio(is_ref, "").on_hover_text("이 단면을 정상 기준으로 (예: 목동맥은 협착 원위부의 정상 내경동맥)").clicked() {
                    set_ref = Some(if is_ref { None } else { Some((s.key.clone(), s.id)) });
                }
                if ui.link(format!("{}", s.stack_index + 1)).clicked() {
                    goto = Some(s.stack_index);
                }
                match &s.lumen {
                    Some(l) => {
                        ui.label(RichText::new(format!("{:.1} / {:.1} mm{}", l.min_diam_mm, l.max_diam_mm, if l.open { " ⚠" } else { "" })).strong()).on_hover_text(format!(
                            "면적 동등 지름 {:.1} mm\n경계 HU {:.0} (내강 {:.0}과 주변 {:.0}의 중간)\n{}{}",
                            l.eq_diam_mm,
                            l.edge_hu,
                            l.peak_hu,
                            l.background_hu,
                            if l.open { "탐색 반경에 닿음: 뼈·다른 혈관과 붙어 경계가 불분명\n" } else { "" },
                            if l.calcified_px > 0 { format!("석회 {}픽셀이 내강에 붙어 있음 (내강에서 제외)", l.calcified_px) } else { String::new() }
                        ));
                        ui.label(RichText::new(format!("{:.1} mm²", l.area_mm2)).small());
                        ui.label(RichText::new(format!("{:.0} / {:.0}", l.mean_hu, l.background_hu)).small());
                        if is_ref {
                            ui.label(RichText::new("기준").small().color(Color32::from_rgb(120, 255, 140)));
                        } else if let Some(r) = &refl {
                            let (d, a) = vessel::stenosis(l, r);
                            let c = if d >= 70.0 { Color32::from_rgb(235, 90, 80) } else if d >= 50.0 { Color32::from_rgb(240, 170, 70) } else { Color32::from_rgb(90, 190, 120) };
                            ui.label(RichText::new(format!("지름 {d:.0}% · 면적 {a:.0}%")).small().color(Color32::BLACK).background_color(c));
                        } else {
                            ui.label(RichText::new("기준 없음").small().weak());
                        }
                    }
                    None => {
                        ui.label(RichText::new("혈관 아님 (HU < 100) 또는 불러오는 중").small().weak());
                        ui.label("");
                        ui.label("");
                        ui.label("");
                    }
                }
                ui.end_row();
            }
        });
        if let Some(r) = set_ref {
            self.cta.reference = r;
        }
        if let Some(si) = goto {
            self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
            self.sync_from(vi);
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new("방법과 한계").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(
                "• 단면: 클릭 2 mm 안의 가장 밝은 곳(3×3 평균)에서 시작해, 내강 최고 HU와 바깥 1–3 mm 고리의 중앙값 사이 중간값(반값, FWHM)을 경계로 영역을 키웁니다. 경계는 4번 반복해 맞춥니다. 석회(내강보다 훨씬 밝음)는 내강이 아닙니다.\n\
• 지름: 윤곽의 최소 폭(최소 캘리퍼)과 최대 지름. 혈관이 비스듬히 잘리면 단면이 타원이 되므로, 둥근 혈관의 실제 지름은 최소 지름입니다.\n\
• 협착: (1 − 협착부 최소 지름 / 기준 최소 지름) × 100, 면적도 같은 방식. 목동맥은 NASCET 방식대로 협착 원위부의 정상 내경동맥을 기준으로 고르세요. 50% / 70% 색 구분은 흔히 쓰는 등급 경계이며 원문을 이 프로그램에서 확인하지는 않았습니다.\n\
• 한계: 축상 단면에서 잽니다(혈관에 수직인 단면이 아님 — 중심선·곡면 재구성은 아직 없음). 작은 혈관(지름 < 픽셀 3–4개)은 부분용적으로 크게 나옵니다. 스텐트·금속 주변은 맞지 않습니다.",
            ).small());
        });
        ui.horizontal(|ui| {
            if ui.button("📋 결과 복사").clicked() {
                let mut t = format!("{}\nCTA 혈관 단면 (연구용)\n", self.views[vi].title);
                for s in &sites {
                    if let Some(l) = &s.lumen {
                        t += &format!("영상 {}: 최소 {:.2} / 최대 {:.2} mm, 면적 동등 {:.2} mm, 면적 {:.1} mm², 내강 {:.0} HU, 주변 {:.0} HU", s.stack_index + 1, l.min_diam_mm, l.max_diam_mm, l.eq_diam_mm, l.area_mm2, l.mean_hu, l.background_hu);
                        if self.cta.reference.as_ref() == Some(&(s.key.clone(), s.id)) {
                            t += " (기준)";
                        } else if let Some(r) = &refl {
                            let (d, a) = vessel::stenosis(l, r);
                            t += &format!(", 협착 지름 {d:.1}% 면적 {a:.1}%");
                        }
                        t += "\n";
                    }
                }
                ui.ctx().copy_text(t);
                self.message = "CTA 측정을 복사했습니다.".into();
                audit("CTA 결과 복사,,");
            }
        });
    }
}
