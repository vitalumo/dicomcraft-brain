//! CT Bone tab (analysis module): bone quality from CT attenuation, chosen by the reader.
//! Nothing is recognised automatically as a vertebra. The tab shows
//! * at the mouse pointer, on any CT image (axial, sagittal, coronal), the local HU and whether it
//!   falls in a high or low fracture-risk zone;
//! * a heat map of the cancellous bone of every bone on the image (`crate::bonemap`, each image on
//!   its own, can be turned off);
//! * Bone ROIs the reader draws (freehand or ellipse), listed in the panel in an order the reader
//!   sets, each with a label, its HU and risk zone;
//! * the HU gauge with every literature cut-off and its source (`bonehu::EVIDENCE`);
//! * saving the image cut, the view and the ROIs to a `.BoneQuality` file (`bonefile.rs`).

use super::*;
use crate::bonehu::{self, EVIDENCE, ZONES};
use crate::bonemap::{self, SliceBone};

const GAUGE_MAX: f64 = 300.0;
/// radius of the circle read at the mouse pointer, mm
const POINTER_MM: f64 = 1.5;

/// HU of one Bone ROI (voxels > 600 HU and < −200 HU left out and counted).
#[derive(Clone, Copy, Debug, Default)]
pub struct RoiHu {
    pub mean: f64,
    pub sd: f64,
    pub n: usize,
    pub area_mm2: f64,
    pub hi_out: usize,
    pub lo_out: usize,
}

/// What the mouse pointer reads.
#[derive(Clone, Copy, Debug)]
pub struct PointerHu {
    pub hu: f64,
    /// inside the cancellous bone found by the heat map
    pub in_bone: bool,
    pub frame: u64,
}

/// View to restore once the image of a reopened `.BoneQuality` file is shown.
pub struct PendingView {
    pub key: AKey,
    pub wl: Option<(f64, f64)>,
    pub zoom: f32,
    pub pan: Vec2,
    pub rotate: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    pub invert: bool,
    pub tries: u32,
}

#[derive(Default)]
pub struct SpineHuState {
    pub show: bool,
    /// heat map on the images
    pub overlay: bool,
    /// heat map opacity on the images, 0–1
    pub alpha: f32,
    /// subtract the contrast effect (Pickhardt 2016: +11 HU) on an enhanced scan (set by the reader)
    pub contrast_adj: bool,
    pub test: bool,
    /// Bone ROIs in the order of the panel, and their labels (by annotation id)
    pub order: Vec<(AKey, u64)>,
    pub labels: HashMap<u64, String>,
    pub pointer: Option<PointerHu>,
    pub pending: Option<PendingView>,
    /// checks: image point used as the mouse pointer when the mouse is not over the pane
    pub test_pointer: Option<Pos2>,
    /// per image: the cancellous bone found on it
    cache: RefCell<HashMap<AKey, Rc<SliceBone>>>,
    /// per ROI: (annotation revision, value)
    stats: RefCell<HashMap<u64, (u64, RoiHu)>>,
    /// per pane: heat texture and its signature
    tex: HashMap<usize, (u64, egui::TextureHandle)>,
}

impl SpineHuState {
    pub fn new() -> SpineHuState {
        SpineHuState { alpha: 0.6, overlay: true, ..Default::default() }
    }
    pub fn reset_textures(&mut self) {
        self.tex.clear();
    }
}

/// Short words on the fracture risk of a zone.
pub(super) fn risk_words(z: usize) -> &'static str {
    ["골절 위험 매우 높음", "골절 위험 높음", "골절 위험 높음 (골다공증 범위)", "골절 위험 중간 (골감소)", "골절 위험 낮음"][z.min(4)]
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
    pub(super) fn spinehu_shift(&self) -> f64 {
        if self.spinehu.contrast_adj {
            bonehu::CONTRAST_SHIFT
        } else {
            0.0
        }
    }

    /// The CT Bone overlay (pointer readout, heat map, ROI captions) is on every CT pane while the
    /// tab is open.
    pub(super) fn spinehu_overlay_on(&self, vi: usize) -> bool {
        let v = &self.views[vi];
        self.analysis() && self.ribbon_tab == RibbonTab::SpineHu && (v.kind == MapKind::Ct || v.modality == "CT")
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
        let sp = self.pane_mm(vi, &img);
        let r = Rc::new(bonemap::slice_bone(px, f.width as usize, f.height as usize, sp));
        let mut c = self.spinehu.cache.borrow_mut();
        if c.len() > 48 {
            c.clear();
        }
        c.insert(key, r.clone());
        Some(r)
    }

    /// Mean pixel size (mm) of the image in pane `vi`.
    fn pane_mm(&self, vi: usize, img: &Image) -> f64 {
        match self.views[vi].geoms.get(self.views[vi].index).copied().flatten() {
            Some(g) if g.col_sp > 0.0 && g.row_sp > 0.0 => (g.col_sp + g.row_sp) / 2.0,
            _ => img.pixel_spacing.map(|(a, b)| (a + b) / 2.0).filter(|s| *s > 0.0).unwrap_or(0.7),
        }
    }

    pub(super) fn spinehu_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let sb = self.bone_slice(vi)?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= sb.w as i64 || y >= sb.h as i64 {
            return None;
        }
        let k = sb.comp[y as usize * sb.w + x as usize] as usize;
        if k == 0 {
            return None;
        }
        let m = sb.bones[k - 1].mean - self.spinehu_shift();
        Some(format!("이 뼈(자동 영역) 평균 {m:.0} HU — {}", ZONES[bonehu::zone_of(m)].ko))
    }

    // ------------------------------------------------------------------------------------------
    // Bone ROIs
    // ------------------------------------------------------------------------------------------

    /// Bone ROIs in panel order: the order kept, ROIs gone dropped, new ones added at the end.
    pub(super) fn bone_rois_sync(&mut self) {
        let mut all: Vec<(AKey, u64)> = self.annots.iter().filter(|(_, a)| a.tag.role == Role::Bone).map(|(k, a)| (k.clone(), a.id)).collect();
        all.sort_by_key(|x| x.1);
        self.spinehu.order.retain(|x| all.contains(x));
        for x in all {
            if !self.spinehu.order.contains(&x) {
                self.spinehu.order.push(x);
            }
        }
        let ids: Vec<u64> = self.spinehu.order.iter().map(|x| x.1).collect();
        self.spinehu.labels.retain(|id, _| ids.contains(id));
    }

    /// Label of a Bone ROI: the reader's text, else "ROI n" by its place in the panel.
    pub(super) fn bone_roi_name(&self, id: u64) -> String {
        match self.spinehu.labels.get(&id).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => format!("ROI {}", self.spinehu.order.iter().position(|x| x.1 == id).map(|p| p + 1).unwrap_or(0)),
        }
    }

    /// HU of a Bone ROI (contrast correction not applied). None while its image loads.
    pub(super) fn bone_roi_hu(&self, k: &AKey, id: u64) -> Option<RoiHu> {
        let rev = self.annots.rev;
        if let Some((r, v)) = self.spinehu.stats.borrow().get(&id) {
            if *r == rev {
                return Some(*v);
            }
        }
        let a = self.annots.list(k).iter().find(|a| a.id == id)?;
        let Entry::Ready(img) = self.dec.get(&k.0, false) else { return None };
        let f = img.frames.get((k.1 as usize).min(img.frames.len().checked_sub(1)?))?;
        let Pixels::Mono(px) = &f.pixels else { return None };
        let pts = annot::roi_points(&a.shape, (f.width, f.height));
        let (mut s, mut s2, mut n, mut hi, mut lo) = (0f64, 0f64, 0usize, 0usize, 0usize);
        for p in &pts {
            let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
            if x < 0 || y < 0 || x >= f.width as i64 || y >= f.height as i64 {
                continue;
            }
            let v = px[y as usize * f.width as usize + x as usize] as f64;
            if v > 600.0 {
                hi += 1;
            } else if v < -200.0 {
                lo += 1;
            } else {
                s += v;
                s2 += v * v;
                n += 1;
            }
        }
        let (sx, sy) = img.pixel_spacing.unwrap_or((1.0, 1.0));
        let mean = if n > 0 { s / n as f64 } else { f64::NAN };
        let sd = if n > 1 { ((s2 / n as f64) - mean * mean).max(0.0).sqrt() } else { 0.0 };
        let r = RoiHu { mean, sd, n, area_mm2: pts.len() as f64 * sx * sy, hi_out: hi, lo_out: lo };
        self.spinehu.stats.borrow_mut().insert(id, (rev, r));
        Some(r)
    }

    /// Caption drawn with a Bone ROI on the image.
    pub(super) fn bone_roi_caption(&self, k: &AKey, id: u64) -> Vec<String> {
        let name = self.bone_roi_name(id);
        match self.bone_roi_hu(k, id) {
            Some(r) if r.mean.is_finite() => {
                let v = r.mean - self.spinehu_shift();
                vec![format!("{name}  {v:.0} HU"), risk_words(bonehu::zone_of(v)).to_string()]
            }
            Some(_) => vec![name, "측정 화소 없음".into()],
            None => vec![name],
        }
    }

    /// Show the image of an ROI in the pane that holds its series.
    fn bone_roi_goto(&mut self, k: &AKey) {
        let visible = self.rows * self.cols;
        if let Some((vi, i)) = (0..visible).find_map(|vi| self.views[vi].stack.iter().position(|x| x == k).map(|i| (vi, i))) {
            self.views[vi].index = i;
            self.active = vi;
            self.sync_from(vi);
        } else {
            self.message = "그 ROI가 있는 시리즈를 화면에 띄운 뒤 다시 누르세요.".into();
        }
    }

    pub(super) fn bone_roi_draw_buttons(&mut self, ui: &mut egui::Ui) {
        for (tool, label, tip) in [
            (AnnTool::Freehand, "✏ 자유형 Bone ROI", "뼈 속 해면골을 끌어서 둘러쌉니다"),
            (AnnTool::Ellipse, "○ 타원 Bone ROI", "끌어서 타원 ROI를 그립니다 (문헌의 척추체 ROI처럼 피질은 빼고)"),
        ] {
            let on = self.tool == Tool::Annot(tool) && self.draw_role == Role::Bone;
            if ui.selectable_label(on, RichText::new(label).color(Role::Bone.color())).on_hover_text(tip).clicked() {
                self.draw_role = Role::Bone;
                self.set_tool(Tool::Annot(tool));
            }
        }
    }

    // ------------------------------------------------------------------------------------------
    // On the image
    // ------------------------------------------------------------------------------------------

    /// HU around image point `ip` of pane `vi` (mean in a 1.5 mm circle) and the circle's radius in
    /// image pixels.
    fn pointer_hu(&self, vi: usize, ip: Pos2) -> Option<(f64, f64)> {
        let key = self.views[vi].current()?.clone();
        let Entry::Ready(img) = self.dec.get(&key.0, false) else { return None };
        let f = img.frames.get((key.1 as usize).min(img.frames.len().checked_sub(1)?))?;
        let Pixels::Mono(px) = &f.pixels else { return None };
        let (w, h) = (f.width as i64, f.height as i64);
        let r = (POINTER_MM / self.pane_mm(vi, &img)).max(0.5);
        let (cx, cy) = (ip.x as f64, ip.y as f64);
        let (mut s, mut n) = (0f64, 0usize);
        for y in (cy - r).floor() as i64..=(cy + r).ceil() as i64 {
            for x in (cx - r).floor() as i64..=(cx + r).ceil() as i64 {
                if x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if dx * dx + dy * dy <= r * r {
                    s += px[(y * w + x) as usize] as f64;
                    n += 1;
                }
            }
        }
        (n > 0).then(|| (s / n as f64, r))
    }

    /// The pointer readout, the heat map of the cancellous bone, and a small gauge in the pane.
    pub(super) fn draw_spinehu_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let painter = ui.painter_at(rect);
        let shift = self.spinehu_shift();
        let sb = self.bone_slice(vi);
        if sb.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
        let (iw, ih) = match &sb {
            Some(s) => (s.w as u32, s.h as u32),
            None => return,
        };
        let disp = self.display_rect(vi, rect, iw, ih);
        let sb = sb.unwrap();
        // heat map
        if self.spinehu.overlay {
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
        }
        // gauge marks: the pointer and the Bone ROIs of this image
        let mut marks: Vec<(f64, String)> = Vec::new();
        if let Some(key) = self.views[vi].current().cloned() {
            let ids: Vec<u64> = self.spinehu.order.iter().filter(|x| x.0 == key).map(|x| x.1).collect();
            for id in ids {
                if let Some(r) = self.bone_roi_hu(&key, id).filter(|r| r.mean.is_finite()) {
                    marks.push((r.mean - shift, String::new()));
                }
            }
        }
        // pointer readout
        let hover = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p)).or_else(|| self.spinehu.test_pointer.map(|ip| self.image_to_screen(vi, disp, ip, iw, ih)));
        if let Some(p) = hover {
            if let Some(ip) = self.screen_to_image(vi, disp, p, iw, ih).filter(|ip| ip.x >= 0.0 && ip.y >= 0.0 && ip.x < iw as f32 && ip.y < ih as f32) {
                if let Some((hu, r_img)) = self.pointer_hu(vi, ip) {
                    let v = hu - shift;
                    let (x, y) = (ip.x as usize, ip.y as usize);
                    let in_bone = sb.comp.get(y * sb.w + x).map(|c| *c != 0).unwrap_or(false);
                    self.spinehu.pointer = Some(PointerHu { hu: v, in_bone, frame: self.frame_count });
                    let z = bonehu::zone_of(v);
                    let zc = c32(ZONES[z].rgb);
                    let edge = self.image_to_screen(vi, disp, ip + Vec2::new(r_img as f32, 0.0), iw, ih);
                    let rad = (edge - p).length().max(2.0);
                    painter.circle_stroke(p, rad, Stroke::new(2.5_f32, Color32::BLACK));
                    painter.circle_stroke(p, rad, Stroke::new(1.5_f32, zc));
                    let lines: Vec<(String, f32, Color32)> = vec![
                        (format!("{v:.0} HU"), 18.0, zc),
                        (risk_words(z).to_string(), 13.0, zc),
                        (if in_bone { ZONES[z].ko.to_string() } else { "자동 뼈 영역 밖 — 해면골 위인지 확인".to_string() }, 11.0, if in_bone { Color32::from_gray(220) } else { Color32::from_rgb(240, 190, 90) }),
                    ];
                    let mut at = p + Vec2::new(rad + 10.0, rad + 6.0);
                    if at.x > rect.right() - 200.0 {
                        at.x = p.x - rad - 210.0;
                    }
                    if at.y > rect.bottom() - 80.0 {
                        at.y = p.y - rad - 70.0;
                    }
                    let bg = Rect::from_min_size(at - Vec2::new(4.0, 3.0), Vec2::new(206.0, 62.0));
                    painter.rect_filled(bg, 4.0, Color32::from_black_alpha(185));
                    painter.rect_stroke(bg, 4.0, Stroke::new(1.0_f32, zc));
                    let mut yy = at.y;
                    for (t, size, col) in lines {
                        painter.text(Pos2::new(at.x, yy), Align2::LEFT_TOP, t, FontId::proportional(size), col);
                        yy += size + 3.0;
                    }
                    marks.insert(0, (v, String::new()));
                    ui.ctx().request_repaint();
                }
            }
        }
        // small gauge at the bottom centre (the corners hold the pane's text)
        let w = (rect.width() * 0.42).clamp(160.0, 300.0);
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
    }

    // ------------------------------------------------------------------------------------------
    // Panel
    // ------------------------------------------------------------------------------------------

    pub(super) fn spinehu_panel(&mut self, ui: &mut egui::Ui) {
        self.bone_rois_sync();
        let shift = self.spinehu_shift();
        ui.heading("CT Bone — 뼈 골질 (HU) · 골절 위험");
        ui.label(RichText::new("마우스를 올린 곳, 또는 직접 그린 Bone ROI의 해면골 CT 값(HU)이 문헌 기준으로 골절 위험이 높은지 낮은지를 보여 줍니다. 척추뼈를 자동으로 찾지 않습니다. 위험 띠는 척추(L1) 연구 기준이라 다른 뼈에서는 참고용입니다. 연구용 — DXA 골밀도 검사와 판독을 대신하지 않습니다.").small().color(Color32::from_rgb(255, 170, 90)));
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut self.spinehu.contrast_adj, "조영 증강 CT: −11 HU 보정").on_hover_text("조영제는 해면골 HU를 약 +11 HU 올립니다 (Pickhardt 2016). 조영 CT일 때 켜세요.").changed() {
                self.spinehu.tex.clear();
            }
            ui.checkbox(&mut self.spinehu.overlay, "영상에 열지도");
            ui.add(egui::Slider::new(&mut self.spinehu.alpha, 0.15..=1.0).show_value(false)).on_hover_text("열지도 진하기");
        });

        // 1. the pointer
        ui.add_space(4.0);
        let ptr = self.spinehu.pointer.filter(|p| self.frame_count.saturating_sub(p.frame) < 3);
        egui::Frame::none()
            .fill(ptr.map(|p| c32(ZONES[bonehu::zone_of(p.hu)].rgb).gamma_multiply(0.16)).unwrap_or(Color32::from_gray(35)))
            .stroke(Stroke::new(1.5_f32, ptr.map(|p| c32(ZONES[bonehu::zone_of(p.hu)].rgb)).unwrap_or(Color32::from_gray(80))))
            .rounding(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("마우스 위치 (지름 {:.0} mm 평균)", POINTER_MM * 2.0)).small().color(Color32::from_gray(200)));
                match ptr {
                    Some(p) => {
                        let z = bonehu::zone_of(p.hu);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:.0} HU", p.hu)).size(30.0).strong().color(c32(ZONES[z].rgb)));
                            ui.vertical(|ui| {
                                ui.label(RichText::new(risk_words(z)).size(16.0).strong());
                                ui.label(RichText::new(ZONES[z].ko).small());
                            });
                        });
                        if !p.in_bone {
                            ui.label(RichText::new("자동 뼈 영역 밖입니다 — 해면골 위에 올렸는지 확인하세요.").small().color(Color32::from_rgb(240, 190, 90)));
                        }
                    }
                    None => {
                        ui.label(RichText::new("CT 영상(축상·시상·관상 어디든) 위에 마우스를 올리면 그곳의 HU와 골절 위험이 여기와 영상에 나옵니다.").weak());
                    }
                }
            });

        // 2. the gauge with every cut-off and its source
        ui.add_space(6.0);
        ui.label(RichText::new("HU 게이지와 근거").strong());
        let rois: Vec<(AKey, u64)> = self.spinehu.order.clone();
        let w = ui.available_width();
        evidence_gauge(ui, w, ptr.map(|p| p.hu), &self.roi_marks(&rois, shift));
        let cur = ptr.map(|p| p.hu);
        for (i, e) in EVIDENCE.iter().enumerate() {
            let below = cur.map(|v| v <= e.hu).unwrap_or(false);
            let col = if e.kind == 1 { Color32::from_rgb(120, 180, 255) } else { c32(ZONES[bonehu::zone_of(e.hu - 0.01)].rgb) };
            ui.horizontal_top(|ui| {
                ui.add_sized([18.0, 14.0], egui::Label::new(RichText::new(format!("{}", i + 1)).small().color(col)));
                ui.add_sized([34.0, 14.0], egui::Label::new(RichText::new(format!("{:.0}", e.hu)).small().strong().color(col)));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let t = RichText::new(e.ko).small();
                    ui.add(egui::Label::new(if below { t.strong().color(Color32::WHITE) } else { t.color(Color32::from_gray(190)) }).wrap());
                    ui.add(egui::Label::new(RichText::new(e.src).small().weak()).wrap());
                });
            });
            ui.add_space(2.0);
        }
        ui.label(RichText::new("게이지 위 숫자 = 표의 번호. 파란 눈금 = 수술(나사·케이지·PJK) 기준. 마우스 값이 그 기준 이하이면 그 줄이 밝게 표시됩니다.").small().weak());

        // 3. Bone ROIs
        ui.add_space(6.0);
        ui.separator();
        ui.label(RichText::new("Bone ROI").strong());
        ui.horizontal_wrapped(|ui| {
            self.bone_roi_draw_buttons(ui);
            self.erase_controls(ui);
            if ui.small_button("⟲ 되돌리기").on_hover_text("Ctrl+Z").clicked() {
                self.cmd_undo();
            }
        });
        if rois.is_empty() {
            ui.label(RichText::new("ROI가 없습니다. 위 버튼으로 영상의 해면골에 ROI를 그리세요. 영상마다 여러 개 그릴 수 있습니다.").small().weak());
        }
        let mut swap: Option<(usize, usize)> = None;
        let mut delete: Option<(AKey, u64)> = None;
        let mut goto: Option<AKey> = None;
        for (pos, (k, id)) in rois.iter().enumerate() {
            let hu = self.bone_roi_hu(k, *id);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(pos > 0, egui::Button::new("▲").small()).on_hover_text("위로").clicked() {
                    swap = Some((pos, pos - 1));
                }
                if ui.add_enabled(pos + 1 < rois.len(), egui::Button::new("▼").small()).on_hover_text("아래로").clicked() {
                    swap = Some((pos, pos + 1));
                }
                let mut name = self.spinehu.labels.get(id).cloned().unwrap_or_default();
                let hint = format!("ROI {}", pos + 1);
                if ui.add(egui::TextEdit::singleline(&mut name).desired_width(90.0).hint_text(hint)).on_hover_text("이름 (예: L1, 대퇴골 경부)").changed() {
                    self.spinehu.labels.insert(*id, name);
                }
                match hu {
                    Some(r) if r.mean.is_finite() => {
                        let v = r.mean - shift;
                        let z = bonehu::zone_of(v);
                        ui.label(RichText::new(format!("{v:.0} ±{:.0}", r.sd)).small().strong().color(c32(ZONES[z].rgb))).on_hover_text(format!(
                            "화소 {}개, 면적 {:.0} mm²{}{}",
                            r.n,
                            r.area_mm2,
                            if r.hi_out > 0 { format!(", 600 HU 넘는 화소 {}개 제외(피질·경화·금속)", r.hi_out) } else { String::new() },
                            if r.lo_out > 0 { format!(", −200 HU 미만 {}개 제외(가스)", r.lo_out) } else { String::new() }
                        ));
                        gauge(ui, 80.0, &[(v, String::new())], false);
                        ui.label(RichText::new(risk_words(z)).small().color(c32(ZONES[z].rgb)));
                    }
                    Some(_) => {
                        ui.label(RichText::new("측정 화소 없음").small().weak());
                    }
                    None => {
                        ui.label(RichText::new("영상 읽는 중…").small().weak());
                    }
                }
                if ui.small_button("보기").on_hover_text("이 ROI가 있는 영상으로").clicked() {
                    goto = Some(k.clone());
                }
                if ui.small_button("🗑").on_hover_text("이 ROI 지우기").clicked() {
                    delete = Some((k.clone(), *id));
                }
            });
        }
        if let Some((a, b)) = swap {
            self.spinehu.order.swap(a, b);
        }
        if let Some((k, id)) = delete {
            self.annots.delete(&k, id);
            self.bone_rois_sync();
        }
        if let Some(k) = goto {
            self.bone_roi_goto(&k);
        }

        // 4. file
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("💾 .BoneQuality 저장").on_hover_text("지금 창의 영상(cut)·보기 상태·Bone ROI(이름·순서·값)와 그 DICOM 파일을 한 파일에 저장").clicked() {
                self.bq_save_dialog();
            }
            if ui.button("📂 열기").on_hover_text(".BoneQuality 파일을 열어 같은 영상·ROI를 다시 봅니다").clicked() {
                self.bq_open_dialog(ui.ctx());
            }
            if ui.button("📋 결과 복사").clicked() {
                let mut t = format!("CT 뼈 해면골 HU (연구용){}\n순서\t이름\tHU\tSD\t판정\n", if shift > 0.0 { " — 조영 −11 HU 보정" } else { "" });
                for (pos, (k, id)) in rois.iter().enumerate() {
                    let r = self.bone_roi_hu(k, *id).unwrap_or_default();
                    let v = r.mean - shift;
                    t += &format!("{}\t{}\t{:.0}\t{:.0}\t{}\n", pos + 1, self.bone_roi_name(*id), v, r.sd, if v.is_finite() { risk_words(bonehu::zone_of(v)) } else { "측정 안 됨" });
                }
                ui.ctx().copy_text(t);
                self.message = "Bone ROI 결과를 복사했습니다.".into();
                audit("뼈 골질 ROI 결과 복사,,");
            }
        });

        egui::CollapsingHeader::new("방법 · 한계").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(
                "• 마우스 값: 마우스 아래 지름 3 mm 원 안 화소의 평균 HU.\n\
• Bone ROI 값: ROI 안 화소의 평균 ± 표준편차. 600 HU 넘는 화소(피질·골섬·경화·시멘트·금속)와 −200 HU 미만(가스)은 빼고 셉니다. 문헌처럼 피질과 척추체 뒤쪽 정맥총은 피해서 그리세요 (Pickhardt 2013: 가운데 한 장, 타원 ROI; ROI 크기 50–200 mm²에서 값 차이 거의 없음, Romme 2012).\n\
• 영상 위 열지도: 보이는 영상 한 장씩 따로 (축상·시상·관상 모두, 재구성 없음). 200 HU 넘는 피질로 둘러싸인 안쪽을 뼈 속으로 보고, 뼈 사이 공간(척추관·두개강·골반강, 가스·지방이 대부분인 곳)은 뺍니다. 가장자리 2 mm 안쪽만, 화소마다 약 1.5 mm 평균 HU를 같은 색 띠로 칠합니다. 척추뼈를 찾는 것은 아닙니다.\n\
• 나이: L1 HU는 해마다 약 2.5 HU 줄어듭니다 (30세 미만 평균 226, 90세 이상 89 HU; Jang 2019 Radiology).\n\
• 조영제: 문맥기 조영으로 약 +11 HU (Pickhardt 2016 Osteoporos Int) — 조영 CT면 위 보정을 켜세요.\n\
• 한계: HU는 장비·관전압(기준값 대부분 120 kVp)·재구성 커널·보정 상태에 따라 달라지며 정량 CT(QCT)·DXA가 아닙니다. 압박골절·경화·종양·시멘트·금속이 있는 곳은 값이 올라갑니다. 열지도는 석회화된 혈관벽 고리 안, 아주 좁아진 디스크·관절 틈을 칠할 수 있고, 피질이 조각난 뼈는 일부만 칠할 수 있습니다.",
            ).small());
        });
    }

    /// Gauge marks of the Bone ROIs (their panel numbers).
    fn roi_marks(&self, rois: &[(AKey, u64)], shift: f64) -> Vec<(f64, String)> {
        rois.iter()
            .enumerate()
            .filter_map(|(pos, (k, id))| self.bone_roi_hu(k, *id).filter(|r| r.mean.is_finite()).map(|r| (r.mean - shift, format!("{}", pos + 1))))
            .collect()
    }
}

/// The large gauge of the panel: zones, every literature cut-off as a numbered tick (blue =
/// surgery), the pointer (white triangle) and the Bone ROIs (numbered pins under the bar).
fn evidence_gauge(ui: &mut egui::Ui, width: f32, pointer: Option<f64>, rois: &[(f64, String)]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 118.0), Sense::hover());
    let p = ui.painter_at(rect.expand(2.0));
    let bar = Rect::from_min_size(rect.min + Vec2::new(0.0, 40.0), Vec2::new(width, 26.0));
    let x_of = |hu: f64| bar.left() + (hu.clamp(0.0, GAUGE_MAX) / GAUGE_MAX) as f32 * bar.width();
    let n = (bar.width() / 2.0).ceil() as usize;
    for i in 0..n {
        let x0 = bar.left() + i as f32 * 2.0;
        let hu = ((x0 + 1.0 - bar.left()) / bar.width()) as f64 * GAUGE_MAX;
        p.rect_filled(Rect::from_min_max(Pos2::new(x0, bar.top()), Pos2::new((x0 + 2.0).min(bar.right()), bar.bottom())), 0.0, c32(bonehu::heat_rgb(hu)));
    }
    p.rect_stroke(bar, 3.0, Stroke::new(1.0_f32, Color32::from_gray(20)));
    // numbered ticks above the bar, in two rows so close numbers do not overlap
    let mut last_x = [f32::MIN; 2];
    for (i, e) in EVIDENCE.iter().enumerate() {
        let x = x_of(e.hu);
        let col = if e.kind == 1 { Color32::from_rgb(120, 180, 255) } else { Color32::from_gray(235) };
        let row = if x - last_x[0] > 16.0 { 0 } else { 1 };
        last_x[row] = x;
        let ty = bar.top() - 4.0 - row as f32 * 15.0;
        p.line_segment([Pos2::new(x, ty), Pos2::new(x, bar.bottom())], Stroke::new(if e.kind == 1 { 1.5_f32 } else { 1.2_f32 }, col));
        p.text(Pos2::new(x, ty - 1.0), Align2::CENTER_BOTTOM, format!("{}", i + 1), FontId::proportional(10.5), col);
    }
    // zone words and limits under the bar
    let mut lo = 0.0;
    for (i, z) in ZONES.iter().enumerate() {
        let hi = z.upto.min(GAUGE_MAX);
        let words = ["매우 높음", "높음", "골다공증", "골감소", "정상"][i];
        p.text(Pos2::new((x_of(lo) + x_of(hi)) / 2.0, bar.bottom() + 3.0), Align2::CENTER_TOP, words, FontId::proportional(10.5), c32(z.rgb));
        if i + 1 < ZONES.len() {
            p.text(Pos2::new(x_of(hi), bar.bottom() + 17.0), Align2::CENTER_TOP, format!("{:.0}", z.upto), FontId::proportional(9.5), Color32::from_gray(170));
        }
        lo = hi;
    }
    p.text(Pos2::new(bar.right(), bar.bottom() + 17.0), Align2::RIGHT_TOP, "HU", FontId::proportional(9.5), Color32::from_gray(160));
    // ROI pins under the bar
    for (v, label) in rois {
        if !v.is_finite() {
            continue;
        }
        let x = x_of(*v);
        let tip = Pos2::new(x, bar.bottom() - 2.0);
        p.add(egui::Shape::convex_polygon(vec![tip, tip + Vec2::new(-5.0, 9.0), tip + Vec2::new(5.0, 9.0)], Role::Bone.color(), Stroke::new(1.0_f32, Color32::BLACK)));
        p.text(Pos2::new(x, bar.bottom() + 30.0), Align2::CENTER_TOP, label, FontId::proportional(11.0), Role::Bone.color());
    }
    // the pointer
    if let Some(v) = pointer.filter(|v| v.is_finite()) {
        let x = x_of(v);
        p.line_segment([Pos2::new(x, bar.top()), Pos2::new(x, bar.bottom())], Stroke::new(3.0_f32, Color32::WHITE));
        p.line_segment([Pos2::new(x, bar.top()), Pos2::new(x, bar.bottom())], Stroke::new(1.0_f32, Color32::BLACK));
        p.text(Pos2::new(x, bar.bottom() + 44.0), Align2::CENTER_TOP, format!("▲ {v:.0}"), FontId::proportional(12.0), Color32::WHITE);
    }
}
