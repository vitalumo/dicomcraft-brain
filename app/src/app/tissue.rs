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
    /// Multimodal draft: from the tissue map, propose an editable vertebra ROI (central fatty
    /// marrow blob) and muscle ROIs (muscle components), so the user need not draw them by hand.
    /// Deterministic, and only a starting draft to be checked and corrected.
    pub(super) fn auto_segment(&mut self, vi: usize) {
        let m = match self.tissue_map(vi) {
            Ok(m) => m,
            Err(e) => {
                self.message = format!("자동 ROI: {e}");
                return;
            }
        };
        let Some(key) = self.views[vi].current().cloned() else { return };
        let (w, h) = (m.w as usize, m.h as usize);
        let pixel_mm2 = m.pixel_mm2.max(1e-6);
        let min_area = (80.0 / pixel_mm2).max(30.0) as usize; // ~0.8 cm²
        let class = m.class.clone();
        // connected components (4-neighbour) of pixels matching `is`
        let cc = |is: &dyn Fn(usize) -> bool| -> Vec<Vec<usize>> {
            let mut seen = vec![false; w * h];
            let mut out = Vec::new();
            let mut stack = Vec::new();
            for start in 0..w * h {
                if seen[start] || !is(start) {
                    continue;
                }
                let mut comp = Vec::new();
                stack.push(start);
                seen[start] = true;
                while let Some(i) = stack.pop() {
                    comp.push(i);
                    let (x, y) = (i % w, i / w);
                    let mut nb = [usize::MAX; 4];
                    if x > 0 {
                        nb[0] = i - 1;
                    }
                    if x + 1 < w {
                        nb[1] = i + 1;
                    }
                    if y > 0 {
                        nb[2] = i - w;
                    }
                    if y + 1 < h {
                        nb[3] = i + w;
                    }
                    for &j in &nb {
                        if j != usize::MAX && !seen[j] && is(j) {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
                out.push(comp);
            }
            out
        };
        use crate::tissue::Tissue;
        let to_pts = |comp: &[usize]| -> Vec<Pos2> { comp.iter().map(|i| Pos2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect() };
        let muscle = cc(&|i| Tissue::from_u8(class[i]) == Tissue::Muscle);
        let fat = cc(&|i| Tissue::from_u8(class[i]) == Tissue::Fat);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let mut added = 0;
        // vertebra = the largest fatty (marrow) blob near the image centre
        let central = fat
            .iter()
            .filter(|c| c.len() >= min_area)
            .filter(|c| {
                let p = super::centroid(&to_pts(c));
                (p.x - cx).abs() < w as f32 * 0.22 && (p.y - cy).abs() < h as f32 * 0.32
            })
            .max_by_key(|c| c.len());
        if let Some(c) = central {
            self.annots.add_tagged(key.clone(), Shape::Mask(annot::Mask::from_points(&to_pts(c))), RoiTag { role: Role::Vertebra, ..Default::default() });
            added += 1;
        }
        for c in &muscle {
            if c.len() >= min_area {
                self.annots.add_tagged(key.clone(), Shape::Mask(annot::Mask::from_points(&to_pts(c))), RoiTag { role: Role::Muscle, ..Default::default() });
                added += 1;
            }
        }
        self.annots.selected = None;
        self.message = if added == 0 {
            "자동 ROI: 뚜렷한 근육·척추뼈 영역을 찾지 못했습니다. PDFF 기준이나 영상을 확인하세요.".into()
        } else {
            format!("자동 ROI 초안 {added}개를 만들었습니다. 영상에서 검토·수정한 뒤 Bone ROI 결과를 보세요. (되돌리기: Ctrl+Z)")
        };
        audit(&format!("Multimodal 자동 ROI,{added},"));
    }

    pub(super) fn active_is_ct(&self) -> bool {
        let v = &self.views[self.active];
        v.kind == MapKind::Ct || v.modality == "CT"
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
