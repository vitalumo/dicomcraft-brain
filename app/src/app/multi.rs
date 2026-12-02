//! Multimodal muscle analysis (analysis module): the IDEAL IQ fat fraction (PDFF), R2*, and the
//! T1 / T2 images of the same plane are matched by DICOM geometry and combined per pixel by the
//! fixed rule in `crate::multimodal`. Self-contained: it reads the images through the shared
//! samplers and adds its own overlay, panel and auto-ROI draft; the single-axis PDFF, tissue and
//! hematoma analyses are not changed by it.

use super::*;
use crate::multimodal::{self as mm, Class, Inputs, NCLASS};

/// The four axes, in display order.
pub(super) const AXES: [&str; 4] = ["PDFF", "R2*", "T1", "T2"];

pub(super) struct MultiMap {
    pub w: u32,
    pub h: u32,
    pub class: Vec<u8>,
    pub conf: Vec<f32>,
    /// per-pixel inputs as classified (PDFF %, R2* 1/s, T1 and T2 ÷ muscle-level reference)
    pub axis: [Option<Vec<f32>>; 4],
    /// which series supplied each axis (None = not available)
    pub source: [Option<String>; 4],
    pub counts: [usize; NCLASS],
    /// muscle pixels (lean + fatty): PDFF values, for the muscle-quality summary
    pub muscle_pdff: Vec<f64>,
    /// the same inside the muscle ROIs of this image, when there are any
    pub roi: Option<RoiMuscle>,
    pub ref_how: String,
    pub bone_r2: f32,
    pub note: Vec<String>,
    pub pixel_mm2: f64,
    pub pending: bool,
    pub sig: u64,
}

/// What lies inside the muscle ROIs (drawn or automatic) of one image.
pub(super) struct RoiMuscle {
    pub n_roi: usize,
    /// PDFF of every tissue pixel in the ROIs (fat streaks inside a muscle count as its fat)
    pub pdff: Vec<f64>,
    pub lean: usize,
    pub fatty: usize,
    pub fat: usize,
    pub other: usize,
}

impl RoiMuscle {
    pub fn total(&self) -> usize {
        self.lean + self.fatty + self.fat + self.other
    }
    /// Share (%) of the muscle ROI that is fat or fat-infiltrated muscle.
    pub fn fatty_share(&self) -> f64 {
        (self.fatty + self.fat) as f64 * 100.0 / self.total().max(1) as f64
    }
}

impl MultiMap {
    pub fn class_at(&self, i: usize) -> Class {
        Class::from_u8(self.class.get(i).copied().unwrap_or(0))
    }
    pub fn n_axes(&self) -> usize {
        self.source.iter().filter(|s| s.is_some()).count()
    }
    /// Share (%) of muscle that is fat-infiltrated (fatty ÷ (lean + fatty)).
    pub fn fatty_share(&self) -> Option<f64> {
        let (f, m) = (self.counts[Class::FattyMuscle as usize], self.counts[Class::Muscle as usize]);
        (f + m > 0).then(|| f as f64 * 100.0 / (f + m) as f64)
    }
}

/// An automatic ROI draft: pixel indices of the vertebra (None when a hand-drawn vertebra ROI
/// was used as the centre) and of each muscle region, and how the vertebra was found.
pub(super) struct Draft {
    pub vert: Option<Vec<usize>>,
    pub muscles: Vec<Vec<usize>>,
    pub how: &'static str,
    /// the vertebra centre the muscles were searched around (image pixels)
    pub centre: Pos2,
}

/// What drafting one image came to.
pub(super) enum DraftStep {
    /// an image it needs is still being read
    Wait,
    Failed(String),
    Made { rois: usize, muscles: usize, how: &'static str, centre: Pos2, with_vertebra: bool },
}

/// "Whole series" auto-ROI: one image per step, a few steps per frame, so the window stays usable.
pub(super) struct AutoJob {
    pub vi: usize,
    pub uid: String,
    pub total: usize,
    /// slices still to do, in order (first the whole stack, then retries of slices where no
    /// vertebra was found, using the centre of the nearest slice that had one)
    pub queue: std::collections::VecDeque<(usize, bool)>,
    pub done: usize,
    pub slices: usize,
    pub rois: usize,
    pub muscle_only: usize,
    pub centres: Vec<Option<Pos2>>,
    pub no_vertebra: Vec<usize>,
    pub skipped: Vec<(usize, String)>,
    pub waited: u32,
    pub retried: bool,
}

/// Deterministic ROI draft from per-pixel classes.
/// Vertebra, in this order: the hand-drawn vertebra ROI (`manual`, its centre) → a compact
/// `marrow` blob near the image centre with a plausible cross-section (`vert_cm2`) → a compact
/// central region of `void` pixels (no signal: cortical / sclerotic bone or metal) → none (error:
/// a huge or border-touching blob is surrounding fat, not a vertebra).
/// Muscle: `muscle` pixels within `radius_mm` of the vertebra centre, specks removed by a 3 x 3
/// majority filter, components ≥ 1 cm², the largest eight.
#[allow(clippy::too_many_arguments)]
pub(super) fn draft_rois(
    (w, h): (usize, usize),
    pixel_mm2: f64,
    radius_mm: f32,
    vert_cm2: (f64, f64),
    marrow: &dyn Fn(usize) -> bool,
    void: Option<&dyn Fn(usize) -> bool>,
    muscle: &dyn Fn(usize) -> bool,
    manual: Option<Pos2>,
) -> Result<Draft, String> {
    let pixel_mm2 = pixel_mm2.max(1e-6);
    let px_mm = pixel_mm2.sqrt() as f32;
    let smooth = |f: &dyn Fn(usize) -> bool| -> Vec<bool> {
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                let mut n = 0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (xx, yy) = (x + dx, y + dy);
                        if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h && f(yy as usize * w + xx as usize) {
                            n += 1;
                        }
                    }
                }
                n >= 5
            })
            .collect()
    };
    let components = |mask: &[bool]| -> Vec<Vec<usize>> {
        let mut seen = vec![false; w * h];
        let mut out = Vec::new();
        let mut stack = Vec::new();
        for start in 0..w * h {
            if seen[start] || !mask[start] {
                continue;
            }
            let mut comp = Vec::new();
            stack.push(start);
            seen[start] = true;
            while let Some(i) = stack.pop() {
                comp.push(i);
                let (x, y) = (i % w, i / w);
                for j in [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
                    if !seen[j] && mask[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
            out.push(comp);
        }
        out
    };
    let com = |c: &[usize]| -> Pos2 {
        let (mut sx, mut sy) = (0.0f64, 0.0f64);
        for i in c {
            sx += (i % w) as f64 + 0.5;
            sy += (i / w) as f64 + 0.5;
        }
        Pos2::new((sx / c.len().max(1) as f64) as f32, (sy / c.len().max(1) as f64) as f32)
    };
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    // a vertebra-like blob: plausible area, near the centre, compact, not running off the image
    let vertebra_like = |c: &Vec<usize>, cm2: (f64, f64), min_fill: f32| -> bool {
        let area = c.len() as f64 * pixel_mm2 / 100.0;
        if area < cm2.0 || area > cm2.1 {
            return false;
        }
        let p = com(c);
        if (p.x - cx).abs() > w as f32 * 0.22 || (p.y - cy).abs() > h as f32 * 0.32 {
            return false;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for i in c {
            x0 = x0.min(i % w);
            x1 = x1.max(i % w);
            y0 = y0.min(i / w);
            y1 = y1.max(i / w);
        }
        if x0 == 0 || y0 == 0 || x1 + 1 >= w || y1 + 1 >= h {
            return false;
        }
        c.len() as f32 / (((x1 - x0 + 1) * (y1 - y0 + 1)) as f32) >= min_fill
    };
    let (vert, vcom, how): (Option<Vec<usize>>, Pos2, &'static str) = if let Some(c) = manual {
        (None, c, "그려 둔 ROI 사용")
    } else if let Some(c) = components(&smooth(marrow)).into_iter().filter(|c| vertebra_like(c, vert_cm2, 0.4)).max_by_key(|c| c.len()) {
        let p = com(&c);
        (Some(c), p, "자동(골수·뼈 덩어리)")
    } else if let Some(c) = void.and_then(|v| {
        components(&smooth(v))
            .into_iter()
            .filter(|c| vertebra_like(c, (vert_cm2.0, vert_cm2.1 * 1.5), 0.35))
            .min_by(|a, b| {
                let (da, db) = ((com(a) - Pos2::new(cx, cy)).length(), (com(b) - Pos2::new(cx, cy)).length());
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
    }) {
        let p = com(&c);
        (Some(c), p, "자동(신호 없는 중앙 영역: 경화·금속 가능)")
    } else {
        return Err("척추뼈를 자동으로 찾지 못했습니다. '척추뼈 ROI'를 직접 그린 뒤 다시 누르면 그 주변 근육을 자동으로 만듭니다.".into());
    };
    let radius_px = radius_mm / px_mm;
    let mut mmask = smooth(muscle);
    if let Some(v) = &vert {
        for i in v {
            mmask[*i] = false;
        }
    }
    for (i, on) in mmask.iter_mut().enumerate() {
        if *on && (Pos2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) - vcom).length() > radius_px {
            *on = false;
        }
    }
    let min_area = (100.0 / pixel_mm2).max(30.0) as usize;
    let mut muscles: Vec<Vec<usize>> = components(&mmask).into_iter().filter(|c| c.len() >= min_area).collect();
    muscles.sort_by_key(|c| std::cmp::Reverse(c.len()));
    muscles.truncate(8);
    Ok(Draft { vert, muscles, how, centre: vcom })
}

/// One axis sampled on the pane's pixel grid.
enum Axis {
    Ready(Vec<f32>, String),
    Loading,
    Missing,
}

impl ViewerApp {
    /// Multimodal analysis needs at least the fat-fraction axis on this plane.
    pub(super) fn multi_available(&self, vi: usize) -> bool {
        self.views[vi].kind == MapKind::Pdff || self.partner(vi, MapKind::Pdff).is_some()
    }

    /// A map axis (PDFF, R2*) on pane `vi`'s grid, in display units.
    fn multi_map_axis(&self, vi: usize, kind: MapKind, pts: &[Pos2]) -> Axis {
        let v = &self.views[vi];
        let label = if v.kind == kind {
            v.title.clone()
        } else {
            match self.partner(vi, kind) {
                Some((k, f, _)) => self.key_info(&(k, f)).map(|i| i.desc).unwrap_or_else(|| kind.name().to_string()),
                None => return Axis::Missing,
            }
        };
        match self.sample_kind(vi, v.index, kind, pts) {
            Ok(vals) => Axis::Ready(vals.into_iter().map(|x| x as f32).collect(), label),
            Err(e) if e.contains("불러오는") => Axis::Loading,
            Err(_) => Axis::Missing,
        }
    }

    /// The raw signal of series `uid` (a T1 or T2 image) on pane `vi`'s grid.
    fn multi_signal_axis(&self, vi: usize, uid: Option<&str>, pts: &[Pos2]) -> Axis {
        let Some(uid) = uid else { return Axis::Missing };
        let v = &self.views[vi];
        let Some(g) = v.geoms.get(v.index).copied().flatten() else { return Axis::Missing };
        let Some((k, pg, _)) = self.image_on_plane(uid, &g, &v.frame_of_ref, 3.0) else { return Axis::Missing };
        let (img, fi) = match self.ready_frame(&k) {
            Ok(x) => x,
            Err(e) if e.contains("불러오는") => return Axis::Loading,
            Err(_) => return Axis::Missing,
        };
        let f = &img.frames[fi];
        let Pixels::Mono(px) = &f.pixels else { return Axis::Missing };
        let vals = pts
            .iter()
            .map(|p| {
                let q = quant::map_point(*p, &g, &pg);
                let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
                if x >= 0 && y >= 0 && x < f.width as i64 && y < f.height as i64 { px[y as usize * f.width as usize + x as usize] } else { f32::NAN }
            })
            .collect();
        Axis::Ready(vals, self.series_label(uid))
    }

    /// The multi-axis class map of the image in pane `vi` (cached until inputs or settings change).
    pub(super) fn multi_map(&self, vi: usize) -> Result<Rc<MultiMap>, String> {
        let v = &self.views[vi];
        let key = v.current().cloned().ok_or("영상 없음")?;
        if !self.multi_available(vi) {
            return Err("같은 위치의 지방분율(IDEAL IQ PDFF) 영상이 필요합니다".into());
        }
        let th = self.multi_th;
        let b0 = v.field_strength.unwrap_or(1.5);
        // R2* grows roughly with field strength: scale the bone cut-off like the R2* hiding does
        let bone_r2 = th.bone_r2 * (b0 / 1.5).clamp(0.5, 3.0) as f32;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (&key, self.annots.rev, &self.hema_t1, &self.hema_t2, &self.hema_t1s, &self.hema_t2s, v.scale_override.map(|s| s.to_bits())).hash(&mut hs);
            [th.fat_pdff, th.fatty_pdff, bone_r2, th.fluid_t2, th.fluid_pdff, th.t1_fat_min].map(|x| x.to_bits()).hash(&mut hs);
            hs.finish()
        };
        if let Some((s, m)) = self.multi_cache.borrow().get(&key) {
            if *s == sig {
                return Ok(m.clone());
            }
        }
        let (img, fi) = self.ready_frame(&key)?;
        let frame = &img.frames[fi];
        let (w, h) = (frame.width, frame.height);
        let (wu, n) = (w as usize, (w * h) as usize);
        let pts: Vec<Pos2> = (0..n).map(|i| Pos2::new((i % wu) as f32 + 0.5, (i / wu) as f32 + 0.5)).collect();
        let mut pending = false;
        let mut source: [Option<String>; 4] = Default::default();
        let mut take = |a: Axis, slot: usize, source: &mut [Option<String>; 4]| -> Option<Vec<f32>> {
            match a {
                Axis::Ready(vals, label) => {
                    source[slot] = Some(label);
                    Some(vals)
                }
                Axis::Loading => {
                    pending = true;
                    None
                }
                Axis::Missing => None,
            }
        };
        let pdff = take(self.multi_map_axis(vi, MapKind::Pdff, &pts), 0, &mut source);
        let r2 = take(self.multi_map_axis(vi, MapKind::R2Star, &pts), 1, &mut source);
        let (t1u, t2u) = self.hema_uids_for_pane(vi);
        let t1_raw = take(self.multi_signal_axis(vi, t1u.as_deref(), &pts), 2, &mut source);
        let t2_raw = take(self.multi_signal_axis(vi, t2u.as_deref(), &pts), 3, &mut source);
        let mut note = Vec::new();

        // --- foreground: an anatomical signal above 6 % of its bright end
        let own_signal: Option<Vec<f32>> = match (&frame.pixels, v.kind.is_map()) {
            (Pixels::Mono(px), false) => Some(px.clone()),
            _ => None,
        };
        let water = if t1_raw.is_none() && t2_raw.is_none() && own_signal.is_none() {
            match self.sample_kind(vi, v.index, MapKind::Water, &pts) {
                Ok(x) => Some(x.into_iter().map(|x| x as f32).collect::<Vec<f32>>()),
                Err(e) => {
                    pending |= e.contains("불러오는");
                    None
                }
            }
        } else {
            None
        };
        let anat: Option<&Vec<f32>> = t1_raw.as_ref().or(t2_raw.as_ref()).or(own_signal.as_ref()).or(water.as_ref());
        let step = (n / 40_000).max(1);
        let fg: Vec<bool> = match anat {
            Some(a) => {
                let p99 = crate::hematoma::quantile(&a.iter().step_by(step).copied().collect::<Vec<_>>(), 0.99);
                let cut = p99 * 0.06;
                a.iter().map(|x| x.is_finite() && *x > cut).collect()
            }
            None => {
                note.push("배경을 가릴 해부학 영상(T1·T2·Water)이 없어 영상 전체를 분류했습니다.".into());
                vec![true; n]
            }
        };

        // --- T1 / T2 as ratios to a muscle-level reference:
        // the 기준 조직 ROI if drawn here, else the pixels PDFF marks as lean tissue (< 20 %), else all
        let ref_mask: Option<Vec<bool>> = {
            let mut m = vec![false; n];
            let mut any = false;
            for a in self.annots.list(&key).iter().filter(|a| a.tag.role == Role::Reference) {
                for p in annot::roi_points(&a.shape, (w, h)) {
                    m[p.y as usize * wu + p.x as usize] = true;
                    any = true;
                }
            }
            any.then_some(m)
        };
        let ref_how = if ref_mask.is_some() {
            "기준 조직 ROI"
        } else if pdff.is_some() {
            "PDFF 20% 미만 조직(자동)"
        } else {
            "영상 전체 중앙값(자동)"
        }
        .to_string();
        let ratio = |raw: &Option<Vec<f32>>| -> Option<Vec<f32>> {
            let raw = raw.as_ref()?;
            let in_ref = |i: usize| -> bool {
                match (&ref_mask, &pdff) {
                    (Some(m), _) => m[i] && fg[i],
                    (None, Some(p)) => fg[i] && p[i].is_finite() && p[i] < 20.0,
                    (None, None) => fg[i],
                }
            };
            let sample: Vec<f32> = (0..n).step_by(if ref_mask.is_some() { 1 } else { step }).filter(|i| in_ref(*i)).map(|i| raw[i]).collect();
            let r = crate::hematoma::quantile(&sample, 0.5);
            (r.is_finite() && r > 0.0).then(|| raw.iter().map(|x| x / r).collect())
        };
        let t1 = ratio(&t1_raw);
        let t2 = ratio(&t2_raw);
        if t1_raw.is_some() && t1.is_none() {
            source[2] = None;
        }
        if t2_raw.is_some() && t2.is_none() {
            source[3] = None;
        }

        // --- classify
        let mut cth = th;
        cth.bone_r2 = bone_r2;
        let mut class = vec![Class::Background as u8; n];
        let mut conf = vec![0.0f32; n];
        let mut counts = [0usize; NCLASS];
        let mut muscle_pdff = Vec::new();
        let get = |a: &Option<Vec<f32>>, i: usize| a.as_ref().map(|v| v[i]).filter(|x| x.is_finite());
        for i in 0..n {
            if !fg[i] {
                counts[Class::Background as usize] += 1;
                continue;
            }
            let inp = Inputs { pdff: get(&pdff, i), r2: get(&r2, i), t1: get(&t1, i), t2: get(&t2, i) };
            let vd = mm::classify(&inp, &cth);
            class[i] = vd.class as u8;
            conf[i] = vd.confidence;
            counts[vd.class as usize] += 1;
            if vd.class.is_muscle() {
                if let Some(p) = inp.pdff {
                    muscle_pdff.push(p as f64);
                }
            }
        }
        // inside the muscle ROIs (if any): that is muscle proper, not every soft tissue of the slice
        let roi = {
            let rois: Vec<&Ann> = self.annots.list(&key).iter().filter(|a| a.tag.role == Role::Muscle).collect();
            if rois.is_empty() {
                None
            } else {
                let mut mask = vec![false; n];
                for a in &rois {
                    for p in annot::roi_points(&a.shape, (w, h)) {
                        mask[p.y as usize * wu + p.x as usize] = true;
                    }
                }
                let mut r = RoiMuscle { n_roi: rois.len(), pdff: Vec::new(), lean: 0, fatty: 0, fat: 0, other: 0 };
                for i in (0..n).filter(|i| mask[*i]) {
                    match Class::from_u8(class[i]) {
                        Class::Background => continue,
                        Class::Muscle => r.lean += 1,
                        Class::FattyMuscle => r.fatty += 1,
                        Class::Fat => r.fat += 1,
                        _ => r.other += 1,
                    }
                    if let Some(p) = get(&pdff, i) {
                        r.pdff.push(p as f64);
                    }
                }
                Some(r)
            }
        };
        let missing: Vec<&str> = (0..4).filter(|i| source[*i].is_none()).map(|i| AXES[i]).collect();
        if !missing.is_empty() && !pending {
            note.push(format!("{} 축이 없어 나머지 축으로만 판정했습니다.", missing.join("·")));
        }
        let g = v.geoms.get(v.index).copied().flatten();
        let pixel_mm2 = g.map(|g| g.row_sp * g.col_sp).or(img.pixel_spacing.map(|(r, c)| r * c)).unwrap_or(1.0);
        let m = Rc::new(MultiMap { w, h, class, conf, axis: [pdff, r2, t1, t2], source, counts, muscle_pdff, roi, ref_how, bone_r2, note, pixel_mm2, pending, sig });
        if !pending {
            let mut c = self.multi_cache.borrow_mut();
            if c.len() > 16 {
                c.clear();
            }
            c.insert(key, (sig, m.clone()));
        }
        Ok(m)
    }

    pub(super) fn draw_multi_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let m = match self.multi_map(vi) {
            Ok(m) => m,
            Err(e) => {
                if e.contains("불러오는") {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                }
                return;
            }
        };
        if m.pending {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
        let tsig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            let mut hide: Vec<u8> = self.multi_hide.iter().copied().collect();
            hide.sort();
            (m.sig, m.pending, self.multi_alpha.to_bits(), self.multi_conf_alpha, hide).hash(&mut hs);
            hs.finish()
        };
        if self.views[vi].multi_tex_sig != tsig || self.views[vi].multi_tex.is_none() {
            let base = self.multi_alpha.clamp(0.0, 1.0) * 255.0;
            let pixels: Vec<Color32> = (0..m.class.len())
                .map(|i| {
                    let c = m.class_at(i);
                    if !c.shown() || self.multi_hide.contains(&(c as u8)) {
                        return Color32::TRANSPARENT;
                    }
                    // less certain pixels are drawn fainter
                    let a = if self.multi_conf_alpha { base * (0.35 + 0.65 * m.conf[i]) } else { base };
                    let k = c.color();
                    Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), a as u8)
                })
                .collect();
            let ci = ColorImage { size: [m.w as usize, m.h as usize], pixels };
            match &mut self.views[vi].multi_tex {
                Some(tx) => tx.set(ci, TextureOptions::NEAREST),
                None => self.views[vi].multi_tex = Some(ui.ctx().load_texture(format!("multi-{vi}"), ci, TextureOptions::NEAREST)),
            }
            self.views[vi].multi_tex_sig = tsig;
        }
        let Some(tex) = &self.views[vi].multi_tex else { return };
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

    pub(super) fn multi_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let m = self.multi_map(vi).ok()?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= m.w as i64 || y >= m.h as i64 {
            return None;
        }
        let i = y as usize * m.w as usize + x as usize;
        let c = m.class_at(i);
        if c == Class::Background {
            return Some("다축 분석: 배경".into());
        }
        let val = |k: usize| m.axis[k].as_ref().map(|v| v[i]).filter(|x| x.is_finite());
        let mut parts = Vec::new();
        if let Some(p) = val(0) {
            parts.push(format!("PDFF {p:.0}%"));
        }
        if let Some(r) = val(1) {
            parts.push(format!("R2* {r:.0}"));
        }
        if let Some(t) = val(2) {
            parts.push(format!("T1 ×{t:.2}"));
        }
        if let Some(t) = val(3) {
            parts.push(format!("T2 ×{t:.2}"));
        }
        Some(format!("{} → {} (신뢰 {:.0}%)", parts.join(" · "), c.name(), m.conf[i] * 100.0))
    }

    /// Draft the vertebra and muscle ROIs of the image now shown in pane `vi` and store them as
    /// automatic ROIs (replacing that image's previous draft, one undo step). MRI uses the
    /// multi-axis classes, CT the HU tissue classes. A hand-drawn vertebra ROI is kept and used as
    /// the centre; `hint` (a neighbouring slice's vertebra centre) is used when none is found.
    pub(super) fn draft_current(&mut self, vi: usize, hint: Option<Pos2>) -> DraftStep {
        let Some(key) = self.views[vi].current().cloned() else { return DraftStep::Failed("영상 없음".into()) };
        let is_ct = self.views[vi].kind == MapKind::Ct || self.views[vi].modality == "CT";
        let radius = self.multi_auto_radius_mm;
        let loading = |e: &str| e.contains("불러오는");
        let (w, draft) = if is_ct {
            use crate::tissue::Tissue;
            let m = match self.tissue_map(vi) {
                Ok(m) => m,
                Err(e) if loading(&e) => return DraftStep::Wait,
                Err(e) => return DraftStep::Failed(e),
            };
            let manual = self.manual_vertebra(&key, (m.w, m.h));
            let run = |centre: Option<Pos2>| {
                draft_rois((m.w as usize, m.h as usize), m.pixel_mm2, radius, (4.0, 45.0), &|i| Tissue::from_u8(m.class[i]) == Tissue::Bone, None, &|i| Tissue::from_u8(m.class[i]) == Tissue::Muscle, centre)
            };
            let d = match (run(manual), manual, hint) {
                (Err(_), None, Some(h)) => run(Some(h)),
                (d, _, _) => d,
            };
            (m.w as usize, d)
        } else {
            let m = match self.multi_map(vi) {
                Ok(m) if !m.pending => m,
                Ok(_) => return DraftStep::Wait,
                Err(e) if loading(&e) => return DraftStep::Wait,
                Err(e) => return DraftStep::Failed(e),
            };
            let manual = self.manual_vertebra(&key, (m.w, m.h));
            let run = |centre: Option<Pos2>| {
                draft_rois(
                    (m.w as usize, m.h as usize),
                    m.pixel_mm2,
                    radius,
                    (4.0, 30.0),
                    &|i| m.class_at(i) == Class::Fat,
                    Some(&|i| matches!(m.class_at(i), Class::Background | Class::Bone)),
                    &|i| m.class_at(i).is_muscle(),
                    centre,
                )
            };
            let d = match (run(manual), manual, hint) {
                (Err(_), None, Some(h)) => run(Some(h)),
                (d, _, _) => d,
            };
            (m.w as usize, d)
        };
        let d = match draft {
            Ok(d) => d,
            Err(e) => return DraftStep::Failed(e),
        };
        let to_pts = |comp: &[usize]| -> Vec<Pos2> { comp.iter().map(|i| Pos2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect() };
        let mut items: Vec<(Shape, RoiTag)> = Vec::new();
        if let Some(c) = &d.vert {
            items.push((Shape::Mask(annot::Mask::from_points(&to_pts(c))), RoiTag { role: Role::Vertebra, auto: true, ..Default::default() }));
        }
        for c in &d.muscles {
            items.push((Shape::Mask(annot::Mask::from_points(&to_pts(c))), RoiTag { role: Role::Muscle, auto: true, ..Default::default() }));
        }
        if items.is_empty() {
            return DraftStep::Failed("척추뼈 주변에서 근육 영역을 찾지 못했습니다".into());
        }
        // a vertebra ROI exists on this image if the draft made one or the user drew one
        let with_vertebra = d.vert.is_some() || self.annots.list(&key).iter().any(|a| a.tag.role == Role::Vertebra && !a.tag.auto);
        let rois = self.annots.replace_auto(&key, &|a| a.tag.auto, items);
        DraftStep::Made { rois, muscles: d.muscles.len(), how: d.how, centre: d.centre, with_vertebra }
    }

    /// Auto-ROI draft for the current image of pane `vi` (button in the ribbon and the panel).
    pub(super) fn multi_auto_segment(&mut self, vi: usize) -> bool {
        match self.draft_current(vi, None) {
            DraftStep::Wait => {
                self.message = "자동 ROI: 영상을 불러오는 중입니다. 잠시 뒤 다시 누르세요.".into();
                false
            }
            DraftStep::Failed(e) => {
                self.message = format!("자동 ROI: {e}");
                false
            }
            DraftStep::Made { rois, muscles, how, .. } => {
                self.message = format!("자동 ROI 초안 {rois}개 · 척추뼈: {how} · 근육 {muscles}개. 검토·수정한 뒤 Bone ROI 결과를 보세요 (되돌리기 Ctrl+Z 한 번).");
                audit(&format!("자동 ROI,{rois},"));
                true
            }
        }
    }

    /// Centre of mass of the vertebra ROI(s) the user drew on image `key` (automatic drafts not counted).
    pub(super) fn manual_vertebra(&self, key: &AKey, dims: (u32, u32)) -> Option<Pos2> {
        let pts: Vec<Pos2> = self.annots.list(key).iter().filter(|a| a.tag.role == Role::Vertebra && !a.tag.auto).flat_map(|a| annot::roi_points(&a.shape, dims)).collect();
        (!pts.is_empty()).then(|| centroid(&pts))
    }

    /// Start drafting every image of the series in pane `vi`.
    pub(super) fn auto_job_start(&mut self, vi: usize) {
        let v = &self.views[vi];
        if v.stack.is_empty() {
            return;
        }
        let total = v.stack.len();
        self.auto_job = Some(AutoJob {
            vi,
            uid: v.series_uid.clone().unwrap_or_default(),
            total,
            queue: (0..total).map(|i| (i, false)).collect(),
            done: 0,
            slices: 0,
            rois: 0,
            muscle_only: 0,
            centres: vec![None; total],
            no_vertebra: Vec::new(),
            skipped: Vec::new(),
            waited: 0,
            retried: false,
        });
        self.message = format!("시리즈 전체 자동 ROI를 시작합니다 ({total}장)...");
    }

    /// One frame's worth of the "whole series" job.
    pub(super) fn auto_job_step(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.auto_job.take() else { return };
        let vi = job.vi;
        if vi >= self.views.len() || self.views[vi].series_uid.as_deref() != Some(job.uid.as_str()) || self.views[vi].stack.len() != job.total {
            self.message = "시리즈 전체 자동 ROI: 창의 시리즈가 바뀌어 멈췄습니다.".into();
            return;
        }
        let started = std::time::Instant::now();
        loop {
            let Some(&(i, retry)) = job.queue.front() else {
                // first pass over: slices without a vertebra get the centre of the nearest slice that had one
                if !job.retried {
                    job.retried = true;
                    let need = std::mem::take(&mut job.no_vertebra);
                    for i in need {
                        if job.centres.iter().any(|c| c.is_some()) {
                            job.queue.push_back((i, true));
                        } else {
                            job.skipped.push((i, "척추뼈를 찾지 못했습니다".into()));
                        }
                    }
                    if !job.queue.is_empty() {
                        continue;
                    }
                }
                let mut msg = format!("시리즈 전체 자동 ROI 완료: {}장 중 {}장에 ROI {}개.", job.total, job.slices, job.rois);
                if job.muscle_only > 0 {
                    msg += &format!(" 그중 {}장은 척추뼈를 못 찾아 근육만 만들었습니다(Bone ROI 리포트에는 척추뼈 ROI가 있는 장만 나옵니다).", job.muscle_only);
                }
                if !job.skipped.is_empty() {
                    let first = &job.skipped[0];
                    msg += &format!(" 건너뜀 {}장 (예: {}번 — {}).", job.skipped.len(), first.0 + 1, first.1);
                }
                msg += " 초안이니 검토·수정하세요.";
                self.message = msg;
                audit(&format!("시리즈 전체 자동 ROI,{},{}", job.slices, job.rois));
                return;
            };
            let hint = if retry {
                // nearest slice (by index) whose vertebra centre is known
                (0..job.total).filter_map(|j| job.centres[j].map(|c| ((j as i64 - i as i64).abs(), c))).min_by_key(|x| x.0).map(|x| x.1)
            } else {
                None
            };
            let keep = self.views[vi].index;
            self.views[vi].index = i;
            let step = self.draft_current(vi, hint);
            self.views[vi].index = keep;
            match step {
                DraftStep::Wait => {
                    job.waited += 1;
                    if job.waited > 1200 {
                        job.skipped.push((i, "영상을 불러오지 못했습니다".into()));
                        job.queue.pop_front();
                        job.done += 1;
                        job.waited = 0;
                    }
                    break;
                }
                DraftStep::Failed(e) => {
                    job.queue.pop_front();
                    job.waited = 0;
                    if !retry && e.contains("척추뼈를 자동으로 찾지 못했습니다") {
                        job.no_vertebra.push(i);
                    } else {
                        job.skipped.push((i, e));
                        job.done += 1;
                    }
                }
                DraftStep::Made { rois, centre, with_vertebra, .. } => {
                    job.queue.pop_front();
                    job.waited = 0;
                    job.done += 1;
                    job.slices += 1;
                    job.rois += rois;
                    if with_vertebra {
                        job.centres[i] = Some(centre);
                    } else {
                        job.muscle_only += 1;
                    }
                }
            }
            if started.elapsed() > std::time::Duration::from_millis(30) {
                break;
            }
        }
        self.message = format!("시리즈 전체 자동 ROI: {} / {}장 처리 중...", job.done.min(job.total), job.total);
        self.auto_job = Some(job);
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }

    /// Remove the automatic drafts of every image of the series in pane `vi` (hand-drawn ROIs stay).
    pub(super) fn clear_auto_series(&mut self, vi: usize) {
        let keys = self.views[vi].stack.clone();
        let mut n = 0;
        for k in &keys {
            let c = self.annots.list(k).iter().filter(|a| a.tag.auto).count();
            if c > 0 {
                self.annots.replace_auto(k, &|a| a.tag.auto, Vec::new());
                n += c;
            }
        }
        self.message = if n > 0 { format!("이 시리즈의 자동 ROI 초안 {n}개를 지웠습니다. 직접 그린 ROI는 그대로입니다.") } else { "이 시리즈에는 자동 ROI 초안이 없습니다.".into() };
    }

    /// Buttons and progress of the "whole series" job (panel).
    pub(super) fn auto_job_ui(&mut self, ui: &mut egui::Ui, vi: usize) {
        match self.auto_job.as_ref().map(|j| (j.done.min(j.total), j.total)) {
            Some((done, total)) => {
                let frac = done as f32 / total.max(1) as f32;
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(frac).desired_width(170.0).text(format!("{done} / {total}장")));
                    if ui.button("취소").clicked() {
                        self.auto_job = None;
                        self.message = "시리즈 전체 자동 ROI를 멈췄습니다. 만든 초안은 남아 있습니다.".into();
                    }
                });
            }
            None => {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("▦ 시리즈 전체 자동 만들기").on_hover_text("이 창 시리즈의 모든 영상에 척추뼈·근육 ROI 초안을 만듭니다 (영상마다 초안만 교체, 직접 그린 ROI는 유지)").clicked() {
                        self.auto_job_start(vi);
                    }
                    if ui.button("초안 모두 지우기").on_hover_text("이 시리즈의 자동 ROI 초안만 지웁니다").clicked() {
                        self.clear_auto_series(vi);
                    }
                });
            }
        }
    }

    pub(super) fn multi_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("▦ Multimodal muscle");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기").clicked() {
                    self.show_multi = false;
                }
            });
        });
        ui.label(RichText::new("같은 위치의 PDFF·R2*·T1·T2를 함께 읽어 픽셀마다 조직을 정해진 규칙으로 분류합니다.").small().weak());
        let vi = self.active;
        ui.separator();
        ui.label(RichText::new(format!("창 {} · {}", vi + 1, self.views[vi].title)).small().color(Color32::from_rgb(170, 200, 230)));
        let m = match self.multi_map(vi) {
            Ok(m) => m,
            Err(e) => {
                ui.label(RichText::new(e).color(Color32::from_rgb(240, 200, 120)));
                ui.label(RichText::new("IDEAL IQ(FatFrac) 영상이 있는 위치의 Axial 창을 고르세요.").small().weak());
                return;
            }
        };
        if m.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("영상을 불러오는 중...");
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }

        // 1. axes
        ui.label(RichText::new(format!("1. 사용한 축 ({} / 4)", m.n_axes())).strong());
        egui::Grid::new("multi_axes").num_columns(3).spacing([8.0, 2.0]).show(ui, |ui| {
            for (i, name) in AXES.iter().enumerate() {
                match &m.source[i] {
                    Some(s) => {
                        ui.label(RichText::new("✔").color(Color32::from_rgb(120, 220, 140)));
                        ui.label(RichText::new(*name).strong());
                        ui.label(RichText::new(s).small());
                    }
                    None => {
                        ui.label(RichText::new("–").weak());
                        ui.label(RichText::new(*name).weak());
                        ui.label(RichText::new("없음").small().weak());
                    }
                }
                ui.end_row();
            }
        });
        ui.label(RichText::new(format!("T1·T2 기준: {} · 뼈 R2* 기준 {:.0} 1/s", m.ref_how, m.bone_r2)).small().weak());
        for n in &m.note {
            ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 200, 120)));
        }

        // 2. muscle quality (the layperson line first)
        ui.separator();
        ui.label(RichText::new("2. 근육 상태 (이 영상)").strong());
        let lean = m.counts[Class::Muscle as usize];
        let fatty = m.counts[Class::FattyMuscle as usize];
        if let Some(r) = m.roi.as_ref().filter(|r| r.total() > 0) {
            let st = quant::stats(&r.pdff, 1.0);
            ui.label(RichText::new(format!("근육 ROI {}개 안 · {:.1} cm²", r.n_roi, r.total() as f64 * m.pixel_mm2 / 100.0)).small().color(Role::Muscle.color()));
            if let Some(st) = st {
                ui.label(RichText::new(format!("근육 평균 지방분율 {:.1}%", st.mean)).size(17.0).strong().color(pdff_heat(st.mean)));
            }
            let t = r.total().max(1) as f32;
            ui.label(format!(
                "근육의 {:.0}%가 지방이거나 지방이 섞인 부분입니다 (정상 {:.0}% · 지방섞임 {:.0}% · 지방 {:.0}%).",
                r.fatty_share(),
                r.lean as f32 * 100.0 / t,
                r.fatty as f32 * 100.0 / t,
                r.fat as f32 * 100.0 / t
            ));
            let (rc, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
            let mut x = rc.left();
            for (cnt, c) in [(r.lean, Class::Muscle), (r.fatty, Class::FattyMuscle), (r.fat, Class::Fat), (r.other, Class::Uncertain)] {
                let wd = rc.width() * cnt as f32 / t;
                ui.painter().rect_filled(Rect::from_min_size(Pos2::new(x, rc.top()), Vec2::new(wd, rc.height())), 0.0, c.color());
                x += wd;
            }
            resp.on_hover_text("빨강 = 정상근육 · 주황 = 지방섞인근육 · 노랑 = 지방 · 회색 = 그 밖");
        } else {
            ui.label(RichText::new("근육 ROI가 없어 영상 전체의 연부조직(장기 포함)으로 계산했습니다. 아래 '자동 만들기'나 근육 ROI를 그리면 근육만 계산합니다.").small().color(Color32::from_rgb(240, 200, 120)));
        }
        match (m.fatty_share(), quant::stats(&m.muscle_pdff, 1.0)) {
            _ if m.roi.as_ref().map(|r| r.total() > 0).unwrap_or(false) => {}
            (Some(share), Some(st)) => {
                ui.label(RichText::new(format!("연부조직 평균 지방분율 {:.1}%", st.mean)).size(17.0).strong().color(pdff_heat(st.mean)));
                ui.label(format!("연부조직의 {share:.0}%가 지방이 섞인 조직입니다 (정상근육 {:.0} cm² · 지방섞인근육 {:.0} cm²).", lean as f64 * m.pixel_mm2 / 100.0, fatty as f64 * m.pixel_mm2 / 100.0));
                // lean vs fatty bar
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
                let split = r.left() + r.width() * (1.0 - share as f32 / 100.0);
                ui.painter().rect_filled(Rect::from_min_max(r.min, Pos2::new(split, r.bottom())), 0.0, Class::Muscle.color());
                ui.painter().rect_filled(Rect::from_min_max(Pos2::new(split, r.top()), r.max), 0.0, Class::FattyMuscle.color());
            }
            _ => {
                ui.label(RichText::new("이 영상에서 근육으로 분류된 곳이 없습니다.").weak());
            }
        }

        // 3. class table
        ui.separator();
        ui.label(RichText::new("3. 조직별 면적").strong());
        let tissue_px: usize = mm::ALL.iter().filter(|c| c.shown()).map(|c| m.counts[*c as usize]).sum();
        egui::Grid::new("multi_tbl").striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
            for t in ["", "조직", "면적", "%"] {
                ui.label(RichText::new(t).small().strong());
            }
            ui.end_row();
            for c in mm::ALL {
                if !c.shown() {
                    continue;
                }
                let n = m.counts[c as usize];
                let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, c.color());
                ui.label(RichText::new(c.name()).small());
                ui.label(RichText::new(format!("{:.1} cm²", n as f64 * m.pixel_mm2 / 100.0)).small());
                ui.label(RichText::new(format!("{:.1}", n as f64 * 100.0 / tissue_px.max(1) as f64)).small());
                ui.end_row();
            }
        });
        ui.label(RichText::new("영상 위에 마우스를 올리면 그 픽셀의 PDFF·R2*·T1·T2와 판정, 신뢰도가 보입니다.").small().weak());

        // 4. auto ROI -> Bone ROI
        ui.separator();
        ui.label(RichText::new("4. 자동 ROI").strong());
        ui.horizontal_wrapped(|ui| {
            if ui.button("▣ 척추뼈·근육 ROI 자동 만들기").on_hover_text("이 영상의 분류 결과로 척추뼈·근육 ROI 초안을 만듭니다 (다시 누르면 초안만 교체)").clicked() {
                self.multi_auto_segment(vi);
            }
            if ui.button("Bone ROI 리포트 열기").on_hover_text("만든 ROI로 좌/우·거리별 근육 지방 리포트를 봅니다").clicked() {
                self.show_bone = true;
                self.panel_ctx = PanelCtx::Muscle;
                self.ribbon_tab = RibbonTab::Muscle;
            }
        });
        self.auto_job_ui(ui, vi);
        ui.horizontal(|ui| {
            ui.label("근육을 찾는 반경");
            ui.add(egui::DragValue::new(&mut self.multi_auto_radius_mm).range(30.0..=200.0).speed(1.0).suffix(" mm")).on_hover_text("척추뼈 중심에서 이 거리 안의 근육만 자동 ROI로 만듭니다 (복벽·장기를 빼기 위함)");
        });
        ui.label(RichText::new("자동 ROI는 초안입니다. 혈관·장기가 섞일 수 있으니 부분 지우기·다시 그리기로 고친 뒤 수치를 쓰세요.").small().color(Color32::from_rgb(240, 200, 120)));

        // export
        let title = self.views[vi].title.clone();
        let slice = self.views[vi].index + 1;
        ui.horizontal(|ui| {
            if ui.button("📋 결과 복사").clicked() {
                let mut t = format!("{title} · 영상 {slice}\nMultimodal muscle (축: {})\n", (0..4).filter(|i| m.source[*i].is_some()).map(|i| AXES[i]).collect::<Vec<_>>().join(", "));
                if let (Some(share), Some(st)) = (m.fatty_share(), quant::stats(&m.muscle_pdff, 1.0)) {
                    t += &format!("근육 평균 PDFF {:.1} ± {:.1} % · 지방섞인근육 비율 {share:.0}%\n", st.mean, st.sd);
                }
                for c in mm::ALL {
                    if c.shown() {
                        t += &format!("  {}: {:.1} cm²\n", c.name(), m.counts[c as usize] as f64 * m.pixel_mm2 / 100.0);
                    }
                }
                ui.ctx().copy_text(t);
                self.message = "다축 분석 결과를 복사했습니다.".into();
                audit("다축 분석 결과 복사,,");
            }
            if ui.button("💾 CSV 저장...").clicked() {
                if let Some(path) = rfd::FileDialog::new().set_file_name("multimodal-결과.csv").add_filter("CSV", &["csv"]).save_file() {
                    let mut csv = String::from("\u{feff}series,slice,class,pixels,area_cm2,pct_of_tissue,muscle_pdff_mean,muscle_pdff_sd,fatty_muscle_share_pct,axes\n");
                    let st = quant::stats(&m.muscle_pdff, 1.0);
                    let axes = (0..4).filter(|i| m.source[*i].is_some()).map(|i| AXES[i]).collect::<Vec<_>>().join("+");
                    for c in mm::ALL {
                        if !c.shown() {
                            continue;
                        }
                        let n = m.counts[c as usize];
                        csv += &format!(
                            "\"{title}\",{slice},{},{n},{:.2},{:.2},{},{},{},{axes}\n",
                            c.name(),
                            n as f64 * m.pixel_mm2 / 100.0,
                            n as f64 * 100.0 / tissue_px.max(1) as f64,
                            st.map(|s| format!("{:.2}", s.mean)).unwrap_or_default(),
                            st.map(|s| format!("{:.2}", s.sd)).unwrap_or_default(),
                            m.fatty_share().map(|s| format!("{s:.1}")).unwrap_or_default()
                        );
                    }
                    self.message = match std::fs::write(&path, csv) {
                        Ok(_) => format!("다축 분석 결과를 저장했습니다: {}", path.display()),
                        Err(e) => format!("저장하지 못했습니다: {e}"),
                    };
                    audit(&format!("다축 분석 결과 저장,{},", path.display()));
                }
            }
        });

        // settings
        ui.separator();
        egui::CollapsingHeader::new(RichText::new("판정 기준값").strong()).default_open(false).show(ui, |ui| {
            let th = &mut self.multi_th;
            egui::Grid::new("multi_th").num_columns(2).show(ui, |ui| {
                ui.label("지방: PDFF ≥");
                ui.add(egui::DragValue::new(&mut th.fat_pdff).speed(0.5).suffix(" %"));
                ui.end_row();
                ui.label("지방섞인근육: PDFF ≥");
                ui.add(egui::DragValue::new(&mut th.fatty_pdff).speed(0.5).suffix(" %"));
                ui.end_row();
                ui.label("뼈·광물질: R2* > (1.5T 기준)");
                ui.add(egui::DragValue::new(&mut th.bone_r2).speed(1.0).suffix(" 1/s"));
                ui.end_row();
                ui.label("부종·액체: T2 비율 >");
                ui.add(egui::DragValue::new(&mut th.fluid_t2).speed(0.01));
                ui.end_row();
                ui.label("부종·액체: PDFF <");
                ui.add(egui::DragValue::new(&mut th.fluid_pdff).speed(0.5).suffix(" %"));
                ui.end_row();
            });
            th.sanitize();
            if ui.small_button("기본값으로").clicked() {
                self.multi_th = mm::Thresholds::default();
            }
            ui.label(RichText::new("기본값은 추정치입니다. 같은 입력에는 항상 같은 결과가 나옵니다. 뼈 R2* 기준은 자기장 세기에 비례해 자동 조정됩니다.").small().weak());
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new("신호 패턴에 따른 참고 분류이며 진단이 아닙니다. 축이 서로 맞지 않는 곳은 '불확실'로 표시합니다.")
                .small()
                .color(Color32::from_rgb(240, 200, 120)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 x 100 image, 1 mm pixels. `kind`: 0 nothing, 1 marrow, 2 muscle, 3 void.
    fn scene(marrow_r: f32) -> Vec<u8> {
        let mut v = vec![0u8; 100 * 100];
        for y in 0..100 {
            for x in 0..100 {
                let d = |cx: f32, cy: f32| ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let i = y * 100 + x;
                // surrounding fat: a ring that runs off the image (must never be taken for a vertebra)
                if d(50.0, 50.0) > 44.0 {
                    v[i] = 1;
                }
                if d(50.0, 50.0) <= marrow_r {
                    v[i] = 1;
                }
                // one muscle next to the vertebra, one far away near the body wall
                if d(50.0, 72.0) <= 7.0 || d(12.0, 50.0) <= 7.0 {
                    v[i] = 2;
                }
            }
        }
        v
    }

    fn run(v: &[u8], manual: Option<Pos2>, void: bool) -> Result<Draft, String> {
        let is_void = |i: usize| v[i] == 3;
        draft_rois((100, 100), 1.0, 30.0, (4.0, 30.0), &|i| v[i] == 1, if void { Some(&is_void) } else { None }, &|i| v[i] == 2, manual)
    }

    #[test]
    fn vertebra_is_the_compact_central_blob_not_the_surrounding_fat() {
        let v = scene(14.0); // ~6 cm² marrow
        let d = run(&v, None, false).unwrap();
        let vert = d.vert.expect("vertebra");
        let area = vert.len() as f64 / 100.0;
        assert!(area > 4.0 && area < 8.0, "{area}");
        // only the muscle within 30 mm of the vertebra centre is kept
        assert_eq!(d.muscles.len(), 1);
        assert!(d.muscles[0].iter().all(|i| (i / 100) > 60));
    }

    #[test]
    fn no_vertebra_means_no_guess() {
        // no central marrow at all: the border-touching fat ring must not be used
        let v = scene(0.0);
        assert!(run(&v, None, false).is_err());
        // a hand-drawn vertebra centre makes the muscles available again
        let d = run(&v, Some(Pos2::new(50.0, 50.0)), false).unwrap();
        assert!(d.vert.is_none());
        assert_eq!(d.muscles.len(), 1);
    }

    #[test]
    fn signal_void_is_the_fallback() {
        let mut v = scene(0.0);
        for y in 40..60 {
            for x in 38..62 {
                v[y * 100 + x] = 3; // 4.8 cm² block without signal (metal / sclerosis)
            }
        }
        assert!(run(&v, None, false).is_err());
        let d = run(&v, None, true).unwrap();
        assert!(d.vert.is_some());
        assert!(d.how.contains("신호 없는"));
    }
}
