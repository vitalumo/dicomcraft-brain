//! Tissue colour overlay (analysis module): CT images are coloured by Hounsfield unit into tissue
//! classes (`crate::tissue`); MRI images with a same-plane PDFF (IDEAL IQ) map are coloured into
//! fat vs muscle by fat fraction. Deterministic, toggleable, drawn over the image like a heat map.

use super::*;
use crate::tissue::{Tissue, NCLASS};

pub(super) struct TissueMap {
    pub w: u32,
    pub h: u32,
    pub class: Vec<u8>,
    pub counts: [usize; NCLASS],
    pub is_ct: bool,
    /// per-pixel measured value (HU for CT, PDFF % for MRI), for the hover read-out
    pub value: Vec<f32>,
    pub value_label: &'static str,
    pub value_unit: &'static str,
    pub note: Vec<String>,
    pub pixel_mm2: f64,
    pub sig: u64,
}

impl ViewerApp {
    /// Auto-ROI draft of the current image (CT: HU classes; MRI: multi-axis classes).
    pub(super) fn auto_segment(&mut self, vi: usize) -> bool {
        self.multi_auto_segment(vi)
    }

    pub(super) fn active_is_ct(&self) -> bool {
        let v = &self.views[self.active];
        v.kind == MapKind::Ct || v.modality == "CT"
    }

    fn pane_is_ct(&self, vi: usize) -> bool {
        let v = &self.views[vi];
        v.kind == MapKind::Ct || v.modality == "CT"
    }

    /// In the CT·조직 분석 tab a non-CT (MRI) pane shows no tissue colours unless the user forced it.
    pub(super) fn tissue_blocked(&self, vi: usize) -> bool {
        self.ribbon_tab == RibbonTab::Tissue && self.views[vi].current().is_some() && !self.pane_is_ct(vi) && !self.views[vi].tissue_force
    }

    fn modality_text(&self, vi: usize) -> String {
        match self.views[vi].modality.as_str() {
            "MR" => "MRI".into(),
            "" => "CT가 아닌 영상".into(),
            m => format!("{m} (CT 아님)"),
        }
    }

    /// Card over a pane blocked by `tissue_blocked`: "이 영상은 MRI입니다" + 강제 보기.
    pub(super) fn tissue_blocked_card(&mut self, ui: &mut egui::Ui, vi: usize, rect: Rect) {
        let card = Rect::from_center_size(rect.center(), Vec2::new((rect.width() - 40.0).clamp(200.0, 420.0), 120.0_f32.min(rect.height() - 20.0)));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(card));
        let what = self.modality_text(vi);
        egui::Frame::none()
            .fill(Color32::from_rgba_unmultiplied(30, 34, 40, 235))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(240, 200, 120)))
            .rounding(6.0)
            .inner_margin(12.0)
            .show(&mut child, |ui| {
                ui.set_width(card.width() - 24.0);
                ui.label(RichText::new(format!("이 영상은 {what}입니다")).size(17.0).strong().color(Color32::from_rgb(255, 215, 140)));
                ui.add_space(2.0);
                ui.label(RichText::new("CT 조직 분석(HU) 결과를 표시하지 않습니다.").color(Color32::WHITE));
                ui.add_space(6.0);
                if ui.button("강제 보기…").clicked() {
                    self.tissue_force_ask = Some(vi);
                }
            });
    }

    /// Confirmation popup for 강제 보기; only "보기" here turns the colours on for that pane.
    pub(super) fn tissue_force_window(&mut self, ctx: &egui::Context) {
        let Some(vi) = self.tissue_force_ask else { return };
        if vi >= self.views.len() {
            self.tissue_force_ask = None;
            return;
        }
        let what = self.modality_text(vi);
        let avail = self.tissue_available(vi);
        let mut close = false;
        egui::Window::new("CT 조직 분석 강제 보기")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.label(RichText::new(format!("이 영상은 {what}입니다.")).strong().color(Color32::from_rgb(255, 215, 140)));
                ui.label("CT 조직 분석은 CT의 HU 값으로 조직을 나누는 기능입니다. 이 영상에서는 같은 위치 PDFF(IDEAL IQ)로 지방·근육만 나눈 참고용 색칠이 표시되며, CT 결과와 같은 의미가 아닙니다.");
                if !avail {
                    ui.label(RichText::new("같은 위치 PDFF 영상이 없어 강제로 켜도 색칠할 수 없습니다.").small().color(Color32::from_rgb(240, 160, 120)));
                }
                ui.add_space(6.0);
                ui.label("그래도 보시겠습니까?");
                ui.horizontal(|ui| {
                    if ui.button("강제 보기").clicked() {
                        self.views[vi].tissue_force = true;
                        close = true;
                    }
                    if ui.button("취소").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            });
        if close {
            self.tissue_force_ask = None;
        }
    }

    /// Does pane `vi` support a tissue overlay (CT, or MRI with a PDFF map on the same plane)?
    pub(super) fn tissue_available(&self, vi: usize) -> bool {
        let k = self.views[vi].kind;
        k == MapKind::Ct || self.views[vi].modality == "CT" || k == MapKind::Pdff || self.partner(vi, MapKind::Pdff).is_some()
    }

    pub(super) fn tissue_map(&self, vi: usize) -> Result<Rc<TissueMap>, String> {
        let v = &self.views[vi];
        let key = v.current().cloned().ok_or("영상 없음")?;
        let is_ct = v.kind == MapKind::Ct || v.modality == "CT";
        let hu = self.tissue_hu;
        let fat_thr = self.tissue_fat_thr;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            let hub = [hu.air_fat, hu.fat_fluid, hu.fluid_muscle, hu.muscle_disc, hu.disc_bone, hu.bone_metal].map(|x| x.to_bits());
            (&key, is_ct, hub, fat_thr.to_bits()).hash(&mut hs);
            hs.finish()
        };
        if let Some((s, m)) = self.tissue_cache.borrow().get(&key) {
            if *s == sig {
                return Ok(m.clone());
            }
        }
        let (img, fi) = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => (img.clone(), (key.1 as usize).min(img.frames.len() - 1)),
            Entry::Failed(r) => return Err(r),
            _ => return Err("불러오는 중...".into()),
        };
        let frame = &img.frames[fi];
        let Pixels::Mono(px) = &frame.pixels else {
            return Err("컬러 영상은 조직 분석을 하지 않습니다".into());
        };
        let (w, h) = (frame.width, frame.height);
        let n = (w * h) as usize;
        let mut class = vec![Tissue::Air as u8; n];
        let mut counts = [0usize; NCLASS];
        let mut value = vec![f32::NAN; n];
        let mut note = Vec::new();
        let g = v.geoms.get(v.index).copied().flatten();
        let pixel_mm2 = g.map(|g| g.row_sp * g.col_sp).or(img.pixel_spacing.map(|(r, c)| r * c)).unwrap_or(1.0);
        let (value_label, value_unit): (&str, &str);

        if is_ct {
            value_label = "HU";
            value_unit = "HU";
            for i in 0..n {
                let huv = px[i] as f64;
                value[i] = huv as f32;
                let t = hu.classify(huv);
                class[i] = t as u8;
                counts[t as usize] += 1;
            }
        } else {
            value_label = "PDFF";
            value_unit = "%";
            // PDFF of the same plane: this image if it is a PDFF map, else the partner IDEAL IQ map
            let pdff: Vec<f64> = if v.kind == MapKind::Pdff {
                let sc = v.scale_override.unwrap_or_else(|| quant::detect_scale(MapKind::Pdff, frame));
                px.iter().map(|x| *x as f64 * sc).collect()
            } else {
                let pts: Vec<Pos2> = (0..h).flat_map(|y| (0..w).map(move |x| Pos2::new(x as f32 + 0.5, y as f32 + 0.5))).collect();
                self.sample_kind(vi, v.index, MapKind::Pdff, &pts).map_err(|e| format!("PDFF(IDEAL IQ) 영상이 필요합니다: {e}"))?
            };
            // background: low signal on the shown image
            let step = (n / 40_000).max(1);
            let mut s: Vec<f32> = px.iter().step_by(step).copied().collect();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let p99 = s.get((s.len() as f64 * 0.99) as usize).copied().unwrap_or(1.0).max(1.0);
            let bg = p99 * 0.06;
            for i in 0..n {
                if (px[i] <= bg && !(v.kind == MapKind::Pdff)) || !pdff[i].is_finite() {
                    continue;
                }
                value[i] = pdff[i] as f32;
                let t = if pdff[i] >= fat_thr as f64 { Tissue::Fat } else { Tissue::Muscle };
                class[i] = t as u8;
                counts[t as usize] += 1;
            }
            note.push("MRI: 같은 위치 PDFF(IDEAL IQ)로 지방·근육만 나눕니다. 디스크·CSF·뼈 구분은 CT(HU)에서 더 정확합니다.".into());
        }
        let m = Rc::new(TissueMap { w, h, class, counts, is_ct, value, value_label, value_unit, note, pixel_mm2, sig });
        let mut c = self.tissue_cache.borrow_mut();
        if c.len() > 24 {
            c.clear();
        }
        c.insert(key, (sig, m.clone()));
        Ok(m)
    }

    pub(super) fn draw_tissue_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let m = match self.tissue_map(vi) {
            Ok(m) => m,
            Err(e) => {
                if e.contains("불러오는") {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                }
                return;
            }
        };
        let tsig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (m.sig, self.tissue_alpha.to_bits(), self.tissue_hide.iter().collect::<Vec<_>>()).hash(&mut hs);
            hs.finish()
        };
        if self.views[vi].tissue_tex_sig != tsig || self.views[vi].tissue_tex.is_none() {
            let a = (self.tissue_alpha.clamp(0.0, 1.0) * 255.0) as u8;
            let pixels: Vec<Color32> = m
                .class
                .iter()
                .map(|c| {
                    let t = Tissue::from_u8(*c);
                    if t.shown() && !self.tissue_hide.contains(&(*c)) {
                        let k = t.color();
                        Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), a)
                    } else {
                        Color32::TRANSPARENT
                    }
                })
                .collect();
            let ci = ColorImage { size: [m.w as usize, m.h as usize], pixels };
            match &mut self.views[vi].tissue_tex {
                Some(tx) => tx.set(ci, TextureOptions::NEAREST),
                None => self.views[vi].tissue_tex = Some(ui.ctx().load_texture(format!("tissue-{vi}"), ci, TextureOptions::NEAREST)),
            }
            self.views[vi].tissue_tex_sig = tsig;
        }
        let Some(tex) = &self.views[vi].tissue_tex else { return };
        let disp = self.display_rect(vi, rect, m.w, m.h);
        let painter = ui.painter_at(rect);
        let mut mesh = Mesh::with_texture(tex.id());
        for d in [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)] {
            let pos = Pos2::new(disp.min.x + d.x * disp.width(), disp.min.y + d.y * disp.height());
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: self.display_to_uv(vi, d), color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
    }

    pub(super) fn tissue_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let m = self.tissue_map(vi).ok()?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= m.w as i64 || y >= m.h as i64 {
            return None;
        }
        let i = y as usize * m.w as usize + x as usize;
        let t = Tissue::from_u8(m.class[i]);
        if !m.value[i].is_finite() {
            return Some("조직: 배경".into());
        }
        Some(format!("{} {:.0} {} → {}", m.value_label, m.value[i], m.value_unit, t.name()))
    }

    /// Legend + per-class area; also the toggles to hide a class. Shown in the ribbon's Tissue tab.
    pub(super) fn tissue_legend(&mut self, ui: &mut egui::Ui, vi: usize) {
        let m = match self.tissue_map(vi) {
            Ok(m) => m,
            Err(e) => {
                ui.label(RichText::new(e).small().color(Color32::from_rgb(240, 200, 120)));
                return;
            }
        };
        for n in &m.note {
            ui.label(RichText::new(n).small().weak());
        }
        for t in crate::tissue::ALL {
            if !t.shown() {
                continue;
            }
            let n = m.counts[t as usize];
            if m.is_ct || n > 0 {
                let mut hidden = self.tissue_hide.contains(&(t as u8));
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, t.color());
                    if ui.selectable_label(!hidden, RichText::new(format!("{} · {:.0} mm²", t.name(), n as f64 * m.pixel_mm2)).small()).clicked() {
                        hidden = !hidden;
                        if hidden {
                            self.tissue_hide.insert(t as u8);
                        } else {
                            self.tissue_hide.remove(&(t as u8));
                        }
                    }
                });
            }
        }
    }
}
