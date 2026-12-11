//! CT Bone tab (analysis module): bone quality from CT attenuation.
//! On every CT image shown (axial, sagittal, coronal — each image read on its own,
//! `crate::bonemap`) the cancellous bone of every bone is painted with the HU heat colours.
//! The vertebral bodies are also measured the clinical way: the spine is found once
//! (`crate::spine`, shared with the Fracture tab) and the cancellous HU of every body comes from
//! `crate::bonehu`. Shown as a colour gauge (fracture risk zones from the literature), a heat map
//! over the curved sagittal reformat, and a table with the surgical (PJK, cage, screw) thresholds.

use super::*;
use crate::bonehu::{self, VertHu, SURG_FLAGS, ZONES};
use crate::bonemap::{self, SliceBone};

const GAUGE_MAX: f64 = 300.0;

#[derive(Default)]
pub struct SpineHuState {
    pub show: bool,
    pub overlay: bool,
    /// heat map opacity on the images, 0–1
    pub alpha: f32,
    /// subtract the contrast effect (Pickhardt 2016: +11 HU) when the scan is enhanced
    pub contrast_adj: bool,
    pub sel: Option<usize>,
    /// index of the body chosen as the upper instrumented vertebra (PJK check)
    pub uiv: Option<usize>,
    pub test: bool,
    sag_tex: Option<(u64, egui::TextureHandle, egui::TextureHandle)>,
    /// per image: the cancellous bone found on it
    cache: RefCell<HashMap<AKey, Rc<SliceBone>>>,
    /// per pane: heat texture and its signature
    tex: HashMap<usize, (u64, egui::TextureHandle)>,
}

impl SpineHuState {
    pub fn new() -> SpineHuState {
        SpineHuState { alpha: 0.6, overlay: true, ..Default::default() }
    }
    pub fn reset_textures(&mut self) {
        self.sag_tex = None;
        self.tex.clear();
        self.sel = None;
        self.uiv = None;
    }
}

fn c32((r, g, b): (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// The colour gauge: the HU scale 0–300 painted with the heat colours, the zone limits marked,
/// and the value(s) as pointers. `big` adds the zone words under the bar.
pub(super) fn gauge(ui: &mut egui::Ui, width: f32, marks: &[(f64, String)], big: bool) -> egui::Response {
    let (h, _, _, _) = gauge_dims(marks, big);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
    let p = ui.painter_at(rect.expand(2.0));
    gauge_paint(&p, rect, marks, big);
    resp
}

/// total height, bar height, space above the bar, space below
fn gauge_dims(marks: &[(f64, String)], big: bool) -> (f32, f32, f32, f32) {
    let bar_h = if big { 26.0 } else { 10.0 };
    let top_pad = if marks.is_empty() { 2.0 } else if big { 22.0 } else { 2.0 };
    let bottom = if big { 34.0 } else { 0.0 };
    (top_pad + bar_h + bottom, bar_h, top_pad, bottom)
}

pub(super) fn gauge_paint(p: &egui::Painter, rect: Rect, marks: &[(f64, String)], big: bool) {
    let (_, bar_h, top_pad, _) = gauge_dims(marks, big);
    let width = rect.width();
    let bar = Rect::from_min_size(rect.min + Vec2::new(0.0, top_pad), Vec2::new(width, bar_h));
    let x_of = |hu: f64| bar.left() + (hu.clamp(0.0, GAUGE_MAX) / GAUGE_MAX) as f32 * bar.width();
    // gradient as thin strips
    let n = (bar.width() / 2.0).ceil() as usize;
    for i in 0..n {
        let x0 = bar.left() + i as f32 * 2.0;
        let hu = ((x0 + 1.0 - bar.left()) / bar.width()) as f64 * GAUGE_MAX;
        p.rect_filled(Rect::from_min_max(Pos2::new(x0, bar.top()), Pos2::new((x0 + 2.0).min(bar.right()), bar.bottom())), 0.0, c32(bonehu::heat_rgb(hu)));
    }
    p.rect_stroke(bar, 3.0, Stroke::new(1.0_f32, Color32::from_gray(20)));
    for z in ZONES.iter().take(ZONES.len() - 1) {
        let x = x_of(z.upto);
        p.line_segment([Pos2::new(x, bar.top() - 1.0), Pos2::new(x, bar.bottom() + 1.0)], Stroke::new(if big { 2.0_f32 } else { 1.0_f32 }, Color32::from_gray(15)));
        if big {
            p.text(Pos2::new(x, bar.bottom() + 2.0), Align2::CENTER_TOP, format!("{:.0}", z.upto), FontId::proportional(10.0), Color32::from_gray(200));
        }
    }
    if big {
        // zone words, centred in each zone
        let mut lo = 0.0;
        for (i, z) in ZONES.iter().enumerate() {
            let hi = z.upto.min(GAUGE_MAX);
            let words = ["매우\n높음", "높음", "골다공증", "골감소", "정상"][i];
            p.text(Pos2::new((x_of(lo) + x_of(hi)) / 2.0, bar.bottom() + 14.0), Align2::CENTER_TOP, words, FontId::proportional(10.5), c32(z.rgb));
            lo = hi;
        }
        p.text(Pos2::new(bar.right(), bar.bottom() + 2.0), Align2::RIGHT_TOP, "HU", FontId::proportional(10.0), Color32::from_gray(160));
    }
    for (hu, label) in marks {
        if !hu.is_finite() {
            continue;
        }
        let x = x_of(*hu);
        let col = c32(ZONES[bonehu::zone_of(*hu)].rgb);
        let tip = Pos2::new(x, bar.top() + if big { 4.0 } else { 0.0 });
        let h = if big { 9.0 } else { 6.0 };
        p.add(egui::Shape::convex_polygon(vec![tip, tip + Vec2::new(-h * 0.8, -h * 1.3), tip + Vec2::new(h * 0.8, -h * 1.3)], Color32::WHITE, Stroke::new(1.0_f32, Color32::BLACK)));
        p.line_segment([Pos2::new(x, bar.top()), Pos2::new(x, bar.bottom())], Stroke::new(2.0_f32, Color32::WHITE));
        p.line_segment([Pos2::new(x, bar.top()), Pos2::new(x, bar.bottom())], Stroke::new(1.0_f32, Color32::BLACK));
        if big && !label.is_empty() {
            let al = if x < bar.left() + 60.0 { Align2::LEFT_BOTTOM } else if x > bar.right() - 60.0 { Align2::RIGHT_BOTTOM } else { Align2::CENTER_BOTTOM };
            shadow_text(p, Pos2::new(x, tip.y - h * 1.3 - 1.0), al, label, 13.0, col);
        }
    }
}

impl ViewerApp {
    /// HU of body k as shown (contrast-adjusted when asked).
    pub(super) fn spinehu_value(&self, k: usize) -> f64 {
        let Some(run) = &self.fracture.run else { return f64::NAN };
        let Some(b) = run.bone.get(k) else { return f64::NAN };
        b.mean - self.spinehu_shift()
    }

    fn spinehu_shift(&self) -> f64 {
        match &self.fracture.run {
            Some(r) if self.spinehu.contrast_adj && r.contrast.is_some() => bonehu::CONTRAST_SHIFT,
            _ => 0.0,
        }
    }

    /// The level the summary uses: L1 when the levels are named and L1 was measured (the
    /// screening level of the papers), else the lowest body.
    pub(super) fn spinehu_reference(&self) -> Option<(usize, String)> {
        let run = self.fracture.run.as_ref()?;
        let n = run.bone.len();
        if n == 0 {
            return None;
        }
        if self.fracture.top_level.is_some() {
            if let Some(k) = (0..n).find(|k| self.fracture_name(*k) == "L1" && run.bone[*k].mean.is_finite()) {
                return Some((k, "L1 (선별 기준 레벨)".into()));
            }
        }
        let ok = |k: &usize| run.bone[*k].mean.is_finite() && !run.bone[*k].unreliable;
        let pool: Vec<usize> = if (0..n).any(|k| ok(&k)) { (0..n).filter(ok).collect() } else { (0..n).filter(|k| run.bone[*k].mean.is_finite()).collect() };
        let k = pool.into_iter().min_by(|a, b| run.bone[*a].mean.partial_cmp(&run.bone[*b].mean).unwrap_or(std::cmp::Ordering::Equal))?;
        Some((k, format!("가장 낮은 척추체 ({})", self.fracture_name(k))))
    }

    pub(super) fn spinehu_start(&mut self) {
        let vi = self.active;
        let uid = self.views[vi].series_uid.clone();
        let have = self.fracture.run.as_ref().map(|r| Some(r.uid.clone()) == uid).unwrap_or(false);
        // the vertebral run needs an axial stack; a sagittal / coronal pane still gets the heat map
        let v = &self.views[vi];
        let axial = v.geoms.get(v.index).copied().flatten().map(|g| g.normal()[2].abs() >= 0.8).unwrap_or(false);
        let t = v.title.to_ascii_uppercase();
        if !axial || t.contains("CURVED") || t.contains("CPR") {
            return;
        }
        if !have && !self.fracture.busy() {
            self.fracture_start(vi);
        }
    }

    /// The heat map is drawn on every CT pane (any plane) while the CT Bone tab is open.
    pub(super) fn spinehu_overlay_on(&self, vi: usize) -> bool {
        let v = &self.views[vi];
        self.analysis() && self.ribbon_tab == RibbonTab::SpineHu && self.spinehu.overlay && (v.kind == MapKind::Ct || v.modality == "CT")
    }

    /// The run of the vertebral analysis when it is of the series of pane `vi`.
    fn spinehu_run_here(&self, vi: usize) -> bool {
        self.fracture.run.as_ref().map(|r| self.views[vi].series_uid.as_deref() == Some(r.uid.as_str())).unwrap_or(false)
    }

    /// Cancellous bone of the image shown in pane `vi`, read from that image alone
    /// (`crate::bonemap`), cached per image. None while the image loads.
    pub(super) fn bone_slice(&self, vi: usize) -> Option<Rc<SliceBone>> {
        let key = self.views[vi].current()?.clone();
        if let Some(r) = self.spinehu.cache.borrow().get(&key) {
            return Some(r.clone());
        }
        let Entry::Ready(img) = self.dec.get(&key.0, false) else { return None };
        let f = img.frames.get((key.1 as usize).min(img.frames.len().checked_sub(1)?))?;
        let Pixels::Mono(px) = &f.pixels else { return None };
        let sp = match self.views[vi].geoms.get(self.views[vi].index).copied().flatten() {
            Some(g) if g.col_sp > 0.0 && g.row_sp > 0.0 => (g.col_sp + g.row_sp) / 2.0,
            _ => 0.7,
        };
        let r = Rc::new(bonemap::slice_bone(px, f.width as usize, f.height as usize, sp));
        let mut c = self.spinehu.cache.borrow_mut();
        if c.len() > 48 {
            c.clear();
        }
        c.insert(key, r.clone());
        Some(r)
    }

    pub(super) fn spinehu_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let sb = self.bone_slice(vi)?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= sb.w as i64 || y >= sb.h as i64 {
            return None;
        }
        let i = y as usize * sb.w + x as usize;
        let k = sb.comp[i] as usize;
        if k == 0 {
            return None;
        }
        let shift = self.spinehu_shift();
        let v = sb.hu[i] as f64 - shift;
        let m = sb.bones[k - 1].mean - shift;
        Some(format!("해면골 {v:.0} HU (1.5 mm 평균) · 이 뼈 평균 {m:.0} HU — {}", ZONES[bonehu::zone_of(m)].ko))
    }

    /// Heat map of the cancellous bone of every bone on the shown image (any plane, the image read
    /// on its own), the mean HU of each large bone, a small gauge in the pane; on the axial slices
    /// of the analysed spine series also the measured ROI of the vertebral body.
    pub(super) fn draw_spinehu_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let painter = ui.painter_at(rect);
        let corner_gauge = |marks: Vec<(f64, String)>| {
            let w = (rect.width() * 0.42).clamp(160.0, 300.0);
            // bottom centre: the corners hold the pane's text
            let r = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, rect.bottom() - 54.0), Vec2::new(w, 46.0));
            painter.rect_filled(r.expand(4.0), 4.0, Color32::from_black_alpha(170));
            painter.text(r.left_top(), Align2::LEFT_TOP, "해면골 HU · 골절 위험 (척추 L1 기준)", FontId::proportional(11.0), Color32::from_gray(220));
            gauge_paint(&painter, Rect::from_min_size(r.min + Vec2::new(0.0, 16.0), Vec2::new(w, 14.0)), &marks, false);
            let mut lo = 0.0;
            for (i, z) in ZONES.iter().enumerate() {
                let hi = z.upto.min(GAUGE_MAX);
                let x = r.left() + (((lo + hi) / 2.0) / GAUGE_MAX) as f32 * w;
                painter.text(Pos2::new(x, r.bottom() - 4.0), Align2::CENTER_BOTTOM, ["<50", "<90", "<110", "<160", "≥160"][i], FontId::proportional(9.5), c32(z.rgb));
                lo = hi;
            }
        };
        let Some(sb) = self.bone_slice(vi) else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            corner_gauge(vec![]);
            return;
        };
        let shift = self.spinehu_shift();
        let alpha = (self.spinehu.alpha.clamp(0.0, 1.0) * 255.0) as u8;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (Rc::as_ptr(&sb) as usize, alpha, shift.to_bits()).hash(&mut hs);
            hs.finish()
        };
        if self.spinehu.tex.get(&vi).map(|t| t.0) != Some(sig) {
            let pixels: Vec<Color32> = sb
                .comp
                .iter()
                .zip(&sb.hu)
                .map(|(k, hu)| {
                    if *k == 0 {
                        Color32::TRANSPARENT
                    } else {
                        let (r, g, b) = bonehu::heat_rgb(*hu as f64 - shift);
                        Color32::from_rgba_unmultiplied(r, g, b, alpha)
                    }
                })
                .collect();
            let ci = ColorImage { size: [sb.w, sb.h], pixels };
            match self.spinehu.tex.get_mut(&vi) {
                Some(t) => {
                    t.1.set(ci, TextureOptions::NEAREST);
                    t.0 = sig;
                }
                None => {
                    let t = ui.ctx().load_texture(format!("bonehu-{vi}"), ci, TextureOptions::NEAREST);
                    self.spinehu.tex.insert(vi, (sig, t));
                }
            }
        }
        let (iw, ih) = (sb.w as u32, sb.h as u32);
        let disp = self.display_rect(vi, rect, iw, ih);
        if let Some((_, tex)) = self.spinehu.tex.get(&vi) {
            // a mesh so rotation / flips of the pane carry over
            let mut mesh = egui::Mesh::with_texture(tex.id());
            for d in [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)] {
                let pos = Pos2::new(disp.min.x + d.x * disp.width(), disp.min.y + d.y * disp.height());
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: self.display_to_uv(vi, d), color: Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        }
        let to_s = |ip: Pos2| self.image_to_screen(vi, disp, ip, iw, ih);
        // the vertebral body of the spine analysis on this axial slice, if any
        let mut skip: Option<u16> = None;
        let mut marks: Vec<(f64, String)> = Vec::new();
        if self.spinehu_run_here(vi) {
            if let Some(run) = &self.fracture.run {
                let idx = self.views[vi].index;
                let row = run.order.iter().position(|s| *s == idx).and_then(|z| run.res.row_slice.iter().position(|r| *r == z));
                let k = row.and_then(|row| run.bone.iter().position(|b| row as f64 >= b.end_rows.0 && row as f64 <= b.end_rows.1).map(|k| (row, k)));
                if let Some((row, k)) = k {
                    let b: VertHu = run.bone[k].clone();
                    let (post, lat, sp) = (run.post, run.lat, run.sp);
                    let c = run.res.centre[row];
                    // ROI ellipse: solid on the three measured slices, dotted elsewhere
                    let roi = b.rois.iter().min_by_key(|r| (r.row as isize - row as isize).abs()).copied().unwrap_or_default();
                    let on_roi = b.rois.iter().any(|r| r.row == row);
                    let (cx, cy) = (c.0 + (roi.cx - run.res.centre[roi.row].0), c.1 + (roi.cy - run.res.centre[roi.row].1));
                    let (pcx, pcy) = ((cx / sp.0) as usize, (cy / sp.1) as usize);
                    if pcx < sb.w && pcy < sb.h {
                        skip = Some(sb.comp[pcy * sb.w + pcx]).filter(|k| *k != 0);
                    }
                    let pts: Vec<Pos2> = (0..48)
                        .map(|i| {
                            let t = i as f64 / 48.0 * std::f64::consts::TAU;
                            let (ea, el) = (roi.a_ap * t.cos(), roi.a_lat * t.sin());
                            let (x, y) = (cx + ea * post.0 + el * lat.0, cy + ea * post.1 + el * lat.1);
                            to_s(Pos2::new((x / sp.0) as f32, (y / sp.1) as f32))
                        })
                        .collect();
                    if on_roi {
                        painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.8_f32, Color32::WHITE)));
                    } else {
                        for i in (0..pts.len()).step_by(2) {
                            painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], Stroke::new(1.0_f32, Color32::from_white_alpha(170)));
                        }
                    }
                    let v = b.mean - shift;
                    if v.is_finite() {
                        let zc = c32(ZONES[bonehu::zone_of(v)].rgb);
                        let top = pts.iter().fold(Pos2::new(f32::MAX, f32::MAX), |a, p| if p.y < a.y { *p } else { a });
                        let name = self.fracture_name(k);
                        shadow_text(&painter, top + Vec2::new(0.0, -10.0), Align2::CENTER_BOTTOM, &format!("{name}  {v:.0} HU"), 15.0, zc);
                        shadow_text(&painter, top + Vec2::new(0.0, -28.0), Align2::CENTER_BOTTOM, ZONES[bonehu::zone_of(v)].plain, 12.0, zc);
                        if on_roi {
                            shadow_text(&painter, pts[0] + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, &format!("ROI {:.0} HU", roi.mean - shift), 11.0, Color32::WHITE);
                        }
                        marks.push((v, name));
                    }
                }
            }
        }
        // mean HU of every large bone on this image, largest first
        let mut order: Vec<usize> = (0..sb.bones.len()).filter(|k| sb.bones[*k].area_mm2 >= 150.0 && sb.bones[*k].mean.is_finite() && skip != Some(*k as u16 + 1)).collect();
        order.sort_by(|a, b| sb.bones[*b].area_mm2.partial_cmp(&sb.bones[*a].area_mm2).unwrap_or(std::cmp::Ordering::Equal));
        let mut placed: Vec<Rect> = Vec::new();
        for k in order.into_iter().take(10) {
            let b = &sb.bones[k];
            let v = b.mean - shift;
            let p = to_s(Pos2::new(b.top.0 + 0.5, b.top.1)) + Vec2::new(0.0, -6.0);
            let r = Rect::from_center_size(p - Vec2::new(0.0, 7.0), Vec2::new(64.0, 15.0));
            if placed.iter().any(|q| q.intersects(r)) || !rect.contains(p) {
                continue;
            }
            placed.push(r);
            shadow_text(&painter, p, Align2::CENTER_BOTTOM, &format!("{v:.0} HU"), 12.5, c32(ZONES[bonehu::zone_of(v)].rgb));
        }
        if marks.is_empty() {
            if let Some(b) = sb.bones.iter().filter(|b| b.mean.is_finite()).max_by(|a, b| a.area_mm2.partial_cmp(&b.area_mm2).unwrap_or(std::cmp::Ordering::Equal)) {
                marks.push((b.mean - shift, String::new()));
            }
        }
        corner_gauge(marks);
    }

    pub(super) fn spinehu_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("CT Bone — 뼈 골질 (HU) · 골절 위험");
        ui.label(RichText::new("뼈 속 해면골(cancellous bone)의 CT 값(HU)으로 골밀도와 골절·수술 후 합병증 위험을 문헌 기준에 맞춰 색으로 보여 줍니다. 열지도는 보이는 모든 CT 영상(축상·시상·관상)에서 그 영상 한 장만으로 모든 뼈에 칠합니다. 위험 띠는 척추(L1) 연구 기준이라 다른 뼈에서는 참고용입니다. 연구용 — DXA 골밀도 검사와 판독을 대신하지 않습니다.").small().color(Color32::from_rgb(255, 170, 90)));
        ui.horizontal(|ui| {
            if ui.button("↻ 척추체 분석").on_hover_text("지금 창의 축상 CT 시리즈 전체를 읽어 척추체를 찾고 레벨별 해면골 HU를 잽니다 (열지도는 분석 없이도 모든 영상에 나옵니다)").clicked() {
                let a = self.active;
                self.fracture_start(a);
            }
            ui.checkbox(&mut self.spinehu.overlay, "영상에 열지도");
        });
        ui.horizontal(|ui| {
            ui.label("열지도 진하기");
            if ui.add(egui::Slider::new(&mut self.spinehu.alpha, 0.15..=1.0).show_value(false)).changed() {
                self.spinehu.sag_tex = None;
            }
        });
        if let Some((a, n)) = self.fracture.progress() {
            ui.add(egui::ProgressBar::new(a as f32 / n.max(1) as f32).text(format!("읽는 중 {a} / {n}장")));
        }
        if !self.fracture.note.is_empty() {
            ui.label(RichText::new(&self.fracture.note).color(Color32::from_rgb(240, 170, 70)));
        }
        let Some(run) = &self.fracture.run else {
            ui.label(RichText::new("열지도는 지금 보이는 모든 CT 영상에 바로 나옵니다. 척추체 레벨별 값·수술 위험은 척추가 들어 있는 축상 CT(슬라이스 ≤ 3 mm 권장, 가능하면 조영제 없이 120 kVp)를 고르고 [척추체 분석]을 누르세요.").weak());
            return;
        };
        let res = run.res.clone();
        let bone = run.bone.clone();
        let order = run.order.clone();
        let title = run.title.clone();
        let contrast = run.contrast.clone();
        let kvp = run.kvp;
        ui.label(RichText::new(&title).small().weak());
        // level names (shared with the Fracture tab)
        ui.horizontal(|ui| {
            ui.label("맨 위 척추체 =");
            let cur = self.fracture.top_level.map(|t| fracture::SPINE_LEVELS[t]).unwrap_or("번호만 (V1, V2…)");
            egui::ComboBox::from_id_salt("spinehu_top").width(130.0).selected_text(cur).show_ui(ui, |ui| {
                if ui.selectable_label(self.fracture.top_level.is_none(), "번호만 (V1, V2…)").clicked() {
                    self.fracture.top_level = None;
                }
                for (i, n) in fracture::SPINE_LEVELS.iter().enumerate() {
                    if ui.selectable_label(self.fracture.top_level == Some(i), *n).clicked() {
                        self.fracture.top_level = Some(i);
                    }
                }
            });
        })
        .response
        .on_hover_text("레벨은 자동으로 세지 않습니다. 맨 위로 잡힌 척추체가 어느 레벨인지 영상에서 확인해 고르면, L1 값(선별 기준)과 레벨별 기준(Zou 2019)이 붙습니다.");
        // scan conditions
        if let Some(cn) = &contrast {
            ui.label(RichText::new(format!("⚠ 조영 증강 CT로 보입니다 ({cn}). 조영제는 해면골 HU를 약 +11 HU 올립니다 (Pickhardt 2016).")).small().color(Color32::from_rgb(240, 190, 80)));
            if ui.checkbox(&mut self.spinehu.contrast_adj, "−11 HU 보정해서 보기").changed() {
                self.spinehu.sag_tex = None;
                self.spinehu.tex.clear();
            }
        }
        match kvp {
            Some(k) if (k - 120.0).abs() > 5.0 => {
                ui.label(RichText::new(format!("⚠ 관전압 {k:.0} kVp — 기준값은 대부분 120 kVp 연구입니다. 값이 달라질 수 있습니다.")).small().color(Color32::from_rgb(240, 190, 80)));
            }
            Some(k) => {
                ui.label(RichText::new(format!("관전압 {k:.0} kVp (문헌 조건과 같음)")).small().weak());
            }
            None => {}
        }
        // summary card with the big gauge
        if let Some((rk, rlabel)) = self.spinehu_reference() {
            let v = self.spinehu_value(rk);
            let z = ZONES[bonehu::zone_of(v)];
            egui::Frame::none().fill(c32(z.rgb).gamma_multiply(0.16)).stroke(Stroke::new(1.5_f32, c32(z.rgb))).rounding(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(rlabel).small().color(Color32::from_gray(200)));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{v:.0} HU")).size(30.0).strong().color(c32(z.rgb)));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(z.plain).size(16.0).strong());
                        ui.label(RichText::new(z.ko).small());
                    });
                });
                let mut marks: Vec<(f64, String)> = vec![(v, format!("{} {v:.0}", self.fracture_name(rk)))];
                let others: Vec<f64> = (0..bone.len()).filter(|k| *k != rk).map(|k| self.spinehu_value(k)).filter(|x| x.is_finite()).collect();
                if !others.is_empty() {
                    let mean = others.iter().sum::<f64>() / others.len() as f64;
                    marks.push((mean, String::new()));
                }
                ui.add_space(4.0);
                let w = ui.available_width();
                gauge(ui, w, &marks[..1], true);
                if !others.is_empty() {
                    let lo = others.iter().cloned().fold(f64::MAX, f64::min);
                    let hi = others.iter().cloned().fold(f64::MIN, f64::max);
                    ui.label(RichText::new(format!("다른 척추체 {}개: {lo:.0}–{hi:.0} HU", others.len())).small().weak());
                }
                if let Some(cut) = bonehu::op_cut_for_level(&self.fracture_name(rk)) {
                    ui.label(RichText::new(format!("레벨별 골다공증 기준 (Zou 2019): {} ≤ {cut:.0} HU → {}", self.fracture_name(rk), if v <= cut { "해당" } else { "해당 안 됨" })).small());
                }
            });
        }
        for n in &res.notes {
            ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 170, 70)));
        }
        let mut goto: Option<usize> = None;
        ui.add_space(4.0);
        self.spinehu_sag(ui, &res, &bone, &order, &mut goto);
        // table
        ui.add_space(4.0);
        egui::Grid::new("spinehu_tab").striped(true).spacing([6.0, 3.0]).show(ui, |ui| {
            for h in ["레벨", "HU (±SD)", "위험 띠", "판정", "수술"] {
                ui.label(RichText::new(h).small().strong());
            }
            ui.end_row();
            for (k, b) in bone.iter().enumerate() {
                let v = b.mean - self.spinehu_shift();
                let sel = self.spinehu.sel == Some(k);
                let name = self.fracture_name(k);
                if ui.selectable_label(sel, &name).on_hover_text("그 척추체 가운데 축상 영상으로").clicked() {
                    self.spinehu.sel = Some(k);
                    goto = order.get(b.rois[1].slice).copied();
                }
                if !v.is_finite() {
                    ui.label("—");
                    ui.label("");
                    ui.label("측정 안 됨");
                    ui.label("");
                    ui.end_row();
                    continue;
                }
                let z = ZONES[bonehu::zone_of(v)];
                ui.label(RichText::new(format!("{v:.0} ±{:.0}{}", b.sd, if b.unreliable { " ⚠" } else { "" })).small().strong().color(c32(z.rgb))).on_hover_text(format!(
                    "세 높이(30·50·70%) ROI: {} HU\n화소 {}개{}{}\n척추체 폭 {:.0} mm, 깊이 {:.0} mm{}",
                    b.rois.iter().map(|r| format!("{:.0}", r.mean - self.spinehu_shift())).collect::<Vec<_>>().join(" / "),
                    b.n,
                    if b.hi_out > 0 { format!(", 600 HU 넘는 화소 {}개 제외(경화·시멘트·금속)", b.hi_out) } else { String::new() },
                    if b.lo_out > 0 { format!(", 가스 {}개 제외", b.lo_out) } else { String::new() },
                    b.width,
                    b.depth,
                    if b.unreliable { "\n⚠ ROI가 작거나 세 높이 값 차이가 40 HU 넘음 — 골절·경화·수술 부위일 수 있음" } else { "" }
                ));
                gauge(ui, 110.0, &[(v, String::new())], false);
                ui.label(RichText::new(z.ko).small().color(c32(z.rgb)));
                let flags: Vec<String> = SURG_FLAGS.iter().filter(|f| v < f.below).map(|f| format!("{} — {}", f.ko, f.src)).collect();
                let short = SURG_FLAGS.iter().map(|f| if v < f.below { "●" } else { "○" }).collect::<String>();
                ui.label(RichText::new(short).small().color(if flags.is_empty() { Color32::from_gray(150) } else { Color32::from_rgb(240, 150, 70) })).on_hover_text(if flags.is_empty() { "PJK·케이지 침강·나사 풀림 기준 모두 넘음".to_string() } else { format!("기준 미만:\n• {}", flags.join("\n• ")) });
                ui.end_row();
            }
        });
        ui.label(RichText::new("수술 칸: ● = 기준 미만. 순서대로 PJK/PJF(UIV <120) · 케이지 침강(<135) · 나사 풀림(<110).").small().weak());
        if let Some(si) = goto {
            let vi = self.active;
            if self.fracture.run.as_ref().map(|r| self.views[vi].series_uid.as_deref() == Some(r.uid.as_str())).unwrap_or(false) {
                self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
                self.sync_from(vi);
            }
        }
        // PJK check for a planned upper instrumented vertebra
        ui.add_space(6.0);
        egui::CollapsingHeader::new("수술 계획: 상위 고정 척추(UIV) PJK 위험").default_open(true).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("UIV =");
                let cur = self.spinehu.uiv.map(|k| self.fracture_name(k)).unwrap_or("고르기".into());
                egui::ComboBox::from_id_salt("spinehu_uiv").width(90.0).selected_text(cur).show_ui(ui, |ui| {
                    for k in 0..bone.len() {
                        if ui.selectable_label(self.spinehu.uiv == Some(k), self.fracture_name(k)).clicked() {
                            self.spinehu.uiv = Some(k);
                        }
                    }
                });
            });
            if let Some(u) = self.spinehu.uiv {
                let vu = self.spinehu_value(u);
                // UIV+1 = the body above (rows run head → feet, so the previous index)
                let up = u.checked_sub(1).map(|k| (k, self.spinehu_value(k)));
                let line = |ui: &mut egui::Ui, name: String, v: f64, cut: f64| {
                    let bad = v < cut;
                    ui.label(RichText::new(format!("{name}: {v:.0} HU — 기준 {cut:.0} HU {}", if bad { "미만 ⚠" } else { "이상" })).color(if bad { Color32::from_rgb(240, 110, 70) } else { Color32::from_rgb(110, 200, 130) }));
                };
                line(ui, format!("UIV {}", self.fracture_name(u)), vu, 122.8);
                if let Some((k, v)) = up {
                    line(ui, format!("UIV+1 {}", self.fracture_name(k)), v, 114.9);
                }
                let worst = up.map(|x| x.1).unwrap_or(f64::MAX).min(vu);
                let msg = if worst < 110.0 {
                    "UIV 또는 UIV+1이 110 HU 미만: 수술을 미루고 3개월 이상 골형성 촉진 치료 후 재평가 권고 (Yoshie 2023)."
                } else if vu < 120.0 {
                    "UIV가 120 HU 미만: 수술 전 골다공증 치료 권고 (Yoshie 2023), bony PJK 위험 약 5.7배 (Yao 2021)."
                } else {
                    "PJK 관련 HU 기준은 넘습니다 (다른 위험 요인 — 시상면 정렬, 나이, 근육 — 은 따로 봐야 합니다)."
                };
                ui.label(RichText::new(msg).small());
                ui.label(RichText::new("기준값 122.8 / 114.9 HU: Yoshie 2023 (Medicina 59:1086, PMC10305565), ROC로 얻은 UIV·UIV+1 경계값. Mikula 2021: UIV <110 HU에서 PJK/PJF 63 %, 110–160 27 %, >160 12 %.").small().weak());
            }
        });
        egui::CollapsingHeader::new("방법 · 기준 · 문헌").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(
                "측정\n\
• 척추체: Fracture 탭과 같은 자동 검출 (중심선·디스크·앞뒤 벽·종판).\n\
• ROI: 축상 영상에서 해면골 안쪽 타원 (척추체 깊이·폭의 약 70 %, 피질 제외, 뒤쪽 정맥총을 피하려 앞쪽으로 약간 이동), 종판 사이 30·50·70 % 높이 세 장의 평균 — Yoshie 2023·Schreiber 2011 방식. Pickhardt 2013은 가운데 한 장. ROI 크기 50–200 mm²에서 값 차이 거의 없음 (Romme 2012).\n\
• 600 HU 넘는 화소(골섬·경화·시멘트·금속)와 −200 HU 미만(가스)은 뺍니다.\n\
• 영상 위 열지도: 보이는 영상 한 장씩 따로 (축상·시상·관상 모두, 재구성 없음). 200 HU 넘는 피질을 1.5 mm로 닫아 둘러싸인 안쪽, 또는 16방향 중 13방향 이상이 40 mm 안에서 한 뼈의 피질에 닿는 곳(척추체 뒤벽 정맥 구멍처럼 틈이 있어도)을 뼈 속으로 보고, 뼈 사이 공간(척추관·두개강·골반강, 가스·지방이 대부분인 곳)은 뺍니다. 뼈 가장자리 2 mm 안쪽, 800 HU 넘는 피질 바로 옆은 빼고, 화소마다 약 1.5 mm 평균 HU를 같은 색 띠로 칠합니다. 큰 뼈에는 평균 HU(가장자리 4 mm 안쪽 중심부)를 적습니다.\n\
• 시상면 그림(패널)은 척추 중심선 따라 6 mm 두께 평균.\n\n\
위험 띠 (L1, 조영제 없음, 120 kVp)\n\
• ≥ 160 HU 정상 가능성 높음 · 110–160 골감소 · ≤ 110 골다공증 (Pickhardt 2013 Ann Intern Med 158:588 — ≤160 민감도 90 %, ≤110 특이도 91 %, 135 균형점; 200 HU 넘으면 음성예측도 99 %).\n\
• ≤ 90 HU 골절 위험 높음 (Graffy 2017 AJR: 중등도 이상 척추 골절의 최적 경계, 민감도 87 %·특이도 84 %; Lee 2018 JBMR: ≤90 HU면 골절 없는 기간 짧음). ≤ 50 HU에서 골절 유병률 49 %.\n\
• 레벨별 골다공증 경계 (Zou 2019 Eur Spine J, T-score −2.5 해당): L1 110, L2 100, L3 85, L4 80 HU.\n\
• 나이: L1 HU는 해마다 약 2.5 HU 줄어듭니다 (30세 미만 평균 226, 90세 이상 89 HU; Jang 2019 Radiology).\n\
• 조영제: 문맥기 조영으로 약 +11 HU (Pickhardt 2016 Osteoporos Int).\n\n\
수술 관련\n\
• PJK/PJF: UIV <120 HU bony PJK OR 5.7 (Yao 2021 Spine); 최적 122 HU (Mikula 2021 Oper Neurosurg); UIV 122.8·UIV+1 114.9 HU, <110 HU면 수술 연기·골형성 치료 (Yoshie 2023 Medicina).\n\
• 케이지 침강: 132 HU (Mi 2017, TLIF), 135 HU (Xi 2020, LLIF), 115–125 HU (Ran 2022, OLIF).\n\
• 척추경 나사 풀림: 풀림군 107 vs 130 HU (Zou 2020), 116 vs 133 HU (Bredow 2016); 연구마다 110–130 HU.\n\n\
한계\n\
• 위험 띠는 척추(L1) 해면골 연구 기준입니다. 대퇴골·골반 등 다른 뼈는 정상값이 달라 색은 참고용입니다. 석회화된 혈관벽 고리 안(조영제 없는 혈액), 아주 좁아진 디스크·관절 틈(두 뼈가 맞닿은 곳)은 뼈처럼 칠해질 수 있고, 피질이 조각난 뼈는 일부만 칠해질 수 있습니다.\n\
• HU는 장비·관전압·재구성 커널·보정 상태에 따라 달라지며(대부분 120 kVp 연구), 정량 CT(QCT)·DXA가 아닙니다. 압박골절·경화·종양·시멘트·금속이 있는 척추체는 값이 올라가 믿을 수 없습니다 (표에 ⚠). 레벨 이름은 자동이 아닙니다.",
            ).small());
        });
        if ui.button("📋 결과 복사").clicked() {
            let mut t = format!("{title}\nCT 척추 해면골 HU (연구용){}\n레벨\tHU\tSD\t판정\n", if self.spinehu_shift() > 0.0 { " — 조영 −11 HU 보정" } else { "" });
            for (k, b) in bone.iter().enumerate() {
                let v = b.mean - self.spinehu_shift();
                t += &format!("{}\t{:.0}\t{:.0}\t{}\n", self.fracture_name(k), v, b.sd, if v.is_finite() { ZONES[bonehu::zone_of(v)].ko } else { "측정 안 됨" });
            }
            ui.ctx().copy_text(t);
            self.message = "척추 HU 결과를 복사했습니다.".into();
            audit("척추 HU 결과 복사,,");
        }
    }

    fn spinehu_sag(&mut self, ui: &mut egui::Ui, res: &crate::spine::SpineResult, bone: &[VertHu], order: &[usize], goto: &mut Option<usize>) {
        let shift = self.spinehu_shift();
        let alpha = (self.spinehu.alpha.clamp(0.0, 1.0) * 255.0) as u8;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (res.sag_w, res.sag_h, res.sag.len(), res.sag.get(res.sag.len() / 2).map(|v| v.to_bits()), bone.len(), shift.to_bits(), alpha).hash(&mut hs);
            hs.finish()
        };
        if self.spinehu.sag_tex.as_ref().map(|t| t.0) != Some(sig) {
            let (w, h) = (res.sag_w, res.sag_h);
            let base: Vec<Color32> = res.sag.iter().map(|v| Color32::from_gray((((*v + 500.0) / 1800.0).clamp(0.0, 1.0) * 255.0) as u8)).collect();
            let mut heat = vec![Color32::TRANSPARENT; w * h];
            for b in bone {
                let r0 = (b.end_rows.0 + 1.5 / res.row_mm).ceil().max(0.0) as usize;
                let r1 = ((b.end_rows.1 - 1.5 / res.row_mm).floor().max(0.0) as usize).min(h.saturating_sub(1));
                let ta = b.t_mid - b.in_ap;
                let tp = b.t_mid + b.in_ap;
                let c0 = res.col_of(ta).ceil().max(0.0) as usize;
                let c1 = (res.col_of(tp).floor().max(0.0) as usize).min(w.saturating_sub(1));
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        let (mut s, mut m) = (0.0f32, 0.0f32);
                        for rr in r.saturating_sub(1)..(r + 2).min(h) {
                            for cc in c.saturating_sub(1)..(c + 2).min(w) {
                                s += res.sag[rr * w + cc];
                                m += 1.0;
                            }
                        }
                        let hu = (s / m) as f64 - shift;
                        if (-200.0..=600.0).contains(&hu) {
                            let (r_, g_, b_) = bonehu::heat_rgb(hu);
                            heat[r * w + c] = Color32::from_rgba_unmultiplied(r_, g_, b_, alpha);
                        }
                    }
                }
            }
            let t1 = ui.ctx().load_texture("spinehu-sag", ColorImage { size: [w, h], pixels: base }, TextureOptions::LINEAR);
            let t2 = ui.ctx().load_texture("spinehu-sag-heat", ColorImage { size: [w, h], pixels: heat }, TextureOptions::LINEAR);
            self.spinehu.sag_tex = Some((sig, t1, t2));
        }
        let Some((t1, t2)) = self.spinehu.sag_tex.as_ref().map(|t| (t.1.id(), t.2.id())) else { return };
        let (pw, ph) = (res.sag_w as f64 * res.col_mm, res.sag_h as f64 * res.row_mm);
        let max_w = (ui.available_width() - 150.0).clamp(120.0, 260.0) as f64;
        let s = (max_w / pw).min(640.0 / ph);
        let size = Vec2::new((pw * s) as f32, (ph * s) as f32);
        ui.horizontal_top(|ui| {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            let p = ui.painter_at(rect.expand2(Vec2::new(140.0, 0.0)));
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            p.image(t1, rect, uv, Color32::WHITE);
            p.image(t2, rect, uv, Color32::WHITE);
            let to = |col: f64, row: f64| Pos2::new(rect.left() + (col / res.sag_w as f64) as f32 * rect.width(), rect.top() + (row / res.sag_h as f64) as f32 * rect.height());
            let mut last_y = f32::MIN;
            for (k, b) in bone.iter().enumerate() {
                let v = b.mean - shift;
                if !v.is_finite() {
                    continue;
                }
                let col = c32(ZONES[bonehu::zone_of(v)].rgb);
                let mid = (b.end_rows.0 + b.end_rows.1) / 2.0;
                let y = to(0.0, mid).y.max(last_y + 15.0);
                last_y = y;
                if self.spinehu.sel == Some(k) {
                    p.rect_stroke(Rect::from_min_max(to(res.col_of(b.t_mid - b.depth / 2.0), b.end_rows.0), to(res.col_of(b.t_mid + b.depth / 2.0), b.end_rows.1)), 2.0, Stroke::new(2.0_f32, Color32::WHITE));
                }
                // label to the right of the picture: level, HU, a swatch
                let x = rect.right() + 6.0;
                p.rect_filled(Rect::from_min_size(Pos2::new(x, y - 7.0), Vec2::new(12.0, 14.0)), 2.0, col);
                p.text(Pos2::new(x + 17.0, y), Align2::LEFT_CENTER, format!("{} {:.0}{}", self.fracture_name(k), v, if b.unreliable { "⚠" } else { "" }), FontId::proportional(12.5), col);
                p.line_segment([to(res.col_of(b.t_mid + b.in_ap), mid), Pos2::new(x - 1.0, y)], Stroke::new(0.8_f32, col.gamma_multiply(0.7)));
            }
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let row = ((pos.y - rect.top()) / rect.height() * res.sag_h as f32) as f64;
                    if let Some(k) = bone.iter().position(|b| row >= b.end_rows.0 - 3.0 && row <= b.end_rows.1 + 3.0) {
                        self.spinehu.sel = Some(k);
                        *goto = order.get(bone[k].rois[1].slice).copied();
                    }
                }
            }
            ui.allocate_exact_size(Vec2::new(130.0, size.y), Sense::hover());
        });
        ui.label(RichText::new("곡면 시상면 (앞 = 왼쪽) 위 해면골 열지도. 색 = 아래 위험 띠와 같은 HU 색. 누르면 그 척추체 축상 영상으로 갑니다.").small().weak());
    }
}
