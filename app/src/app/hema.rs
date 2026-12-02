//! Hematoma analysis (analysis module): the T1 and T2 images of the same slice are matched by
//! their DICOM geometry, every pixel's signal is compared with a reference tissue and looked up
//! in the stage table (`crate::hematoma`), and the result is drawn as a colour map over the
//! image and summarised for the hematoma ROI or the whole slice.

use super::*;
use crate::hematoma::{self, Class, NCLASS, STAGES};

/// Below this share (%) of the tissue in range showing a stage pattern, no age is put first.
const MIN_COVERAGE: f64 = 20.0;

/// Per-pixel result for the image shown in one pane.
pub(super) struct HemaMap {
    pub w: u32,
    pub h: u32,
    pub class: Vec<u8>,
    /// T1 and T2 signal / reference signal
    pub r1: Vec<f32>,
    pub r2: Vec<f32>,
    /// pixels the summary counts (hematoma ROIs, or the whole slice)
    pub region: Vec<bool>,
    pub region_px: usize,
    pub counts: [usize; NCLASS],
    pub ref1: f32,
    pub ref2: f32,
    pub ref_auto: bool,
    pub ref_px: usize,
    /// distance between the T1 and T2 slices, mm
    pub dist_mm: f64,
    pub other_label: String,
    pub fat_src: Option<String>,
    pub notes: Vec<String>,
    pub pixel_mm2: f64,
    pub sig: u64,
    /// an image it depends on (the fat image) was still loading: recomputed until complete
    pub pending: bool,
}

impl HemaMap {
    pub fn class_at(&self, i: usize) -> Class {
        Class::from_u8(self.class.get(i).copied().unwrap_or(0))
    }
    pub fn stage_px(&self) -> usize {
        STAGES.iter().map(|c| self.counts[*c as usize]).sum()
    }
    /// Share (%) of the range (background left out) showing a stage pattern.
    pub fn coverage(&self) -> f64 {
        let tissue = self.region_px.saturating_sub(self.counts[Class::Background as usize]);
        self.stage_px() as f64 * 100.0 / tissue.max(1) as f64
    }
    /// The stage with most pixels, its share of the stage pixels, and the runner-up.
    pub fn verdict(&self) -> Option<(Class, f64, Option<(Class, f64)>)> {
        let total = self.stage_px();
        if total == 0 {
            return None;
        }
        let mut v: Vec<(Class, usize)> = STAGES.iter().map(|c| (*c, self.counts[*c as usize])).filter(|x| x.1 > 0).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then((a.0 as u8).cmp(&(b.0 as u8))));
        let pct = |n: usize| n as f64 * 100.0 / total as f64;
        Some((v[0].0, pct(v[0].1), v.get(1).map(|x| (x.0, pct(x.1)))))
    }
}

impl ViewerApp {
    /// The T1 / T2 pair of a plane: 0 = axial, 1 = sagittal.
    pub(super) fn hema_pair(&self, plane: usize) -> (Option<String>, Option<String>) {
        if plane == 0 {
            (self.hema_t1.clone(), self.hema_t2.clone())
        } else {
            (self.hema_t1s.clone(), self.hema_t2s.clone())
        }
    }

    pub(super) fn hema_set(&mut self, plane: usize, t1: bool, uid: Option<String>) {
        match (plane, t1) {
            (0, true) => self.hema_t1 = uid,
            (0, false) => self.hema_t2 = uid,
            (_, true) => self.hema_t1s = uid,
            (_, false) => self.hema_t2s = uid,
        }
    }

    /// Pane `vi` shows a chosen series: (plane, is T1).
    pub(super) fn hema_slot(&self, vi: usize) -> Option<(usize, bool)> {
        let uid = self.views.get(vi)?.series_uid.as_deref()?;
        for plane in 0..2 {
            let (t1, t2) = self.hema_pair(plane);
            if t1.as_deref() == Some(uid) {
                return Some((plane, true));
            }
            if t2.as_deref() == Some(uid) {
                return Some((plane, false));
            }
        }
        None
    }

    /// Pane `vi` shows the chosen T1 (Some(true)) or T2 (Some(false)) series.
    pub(super) fn hema_role(&self, vi: usize) -> Option<bool> {
        self.hema_slot(vi).map(|x| x.1)
    }

    /// T1 / T2 series for pane `vi`: the pair (axial or sagittal) with an image on that pane's plane.
    pub(super) fn hema_uids_for_pane(&self, vi: usize) -> (Option<String>, Option<String>) {
        let v = &self.views[vi];
        let Some(g) = v.geoms.get(v.index).copied().flatten() else { return self.hema_pair(0) };
        let on = |u: &Option<String>| u.as_deref().map(|u| self.image_on_plane(u, &g, &v.frame_of_ref, 3.0).is_some()).unwrap_or(false);
        let pick = |a: Option<String>, b: Option<String>| if on(&a) { a } else if on(&b) { b } else { a.or(b) };
        let (a1, a2) = self.hema_pair(0);
        let (s1, s2) = self.hema_pair(1);
        (pick(a1, s1), pick(a2, s2))
    }

    /// Pane the hematoma panel reports on: the active pane if it shows T1 or T2, else the first one that does.
    pub(super) fn hema_target(&self) -> Option<usize> {
        if self.hema_role(self.active).is_some() {
            return Some(self.active);
        }
        (0..self.rows * self.cols).find(|vi| self.hema_role(*vi).is_some())
    }

    pub(super) fn series_label(&self, uid: &str) -> String {
        self.find_series(uid)
            .and_then(|r| self.lib.series(r))
            .map(|s| format!("{}{}", s.number.map(|n| format!("Se {n} ")).unwrap_or_default(), if s.desc.is_empty() { &s.modality } else { &s.desc }))
            .unwrap_or_else(|| "(없음)".into())
    }

    /// Series of the active pane's study, for the T1 / T2 choice.
    pub(super) fn study_series(&self) -> Vec<(String, String, Option<Geom>)> {
        let uid = (0..self.views.len())
            .map(|i| if i == 0 { self.active } else { i - 1 })
            .filter_map(|vi| self.views.get(vi).and_then(|v| v.series_uid.clone()))
            .next();
        let Some(r) = uid.and_then(|u| self.find_series(&u)) else { return vec![] };
        let Some(study) = self.lib.study(r) else { return vec![] };
        study
            .series
            .iter()
            .filter(|s| s.modality == "MR" || s.modality.is_empty())
            .map(|s| {
                let label = format!("{}{}", s.number.map(|n| format!("Se {n} ")).unwrap_or_default(), s.desc);
                (s.uid.clone(), label, s.stack_geoms().into_iter().flatten().next())
            })
            .collect()
    }

    /// Choose the axial and the sagittal T1 / T2 pairs.
    pub(super) fn hema_autopick_all(&mut self) {
        self.hema_autopick(0);
        let m0 = self.message.clone();
        self.hema_autopick(1);
        self.message = format!("Axial — {m0}  ·  Sagittal — {}", self.message);
    }

    /// Choose T1 and T2 series of one plane (0 = axial, 1 = sagittal) from descriptions and DICOM direction.
    pub(super) fn hema_autopick(&mut self, plane: usize) {
        let list = self.study_series();
        // the image normal points along z for axial, along x for sagittal
        let axis = if plane == 0 { 2 } else { 0 };
        let my: Option<Geom> = list.iter().filter_map(|x| x.2).find(|g| {
            let n = g.normal();
            let a = n[axis].abs();
            a >= n[0].abs() && a >= n[1].abs() && a >= n[2].abs()
        });
        let pname: [&str; 2] = if plane == 0 { ["ax", "tra"] } else { ["sag", "sag"] };
        let score = |desc: &str, g: &Option<Geom>, want: &str| -> Option<i32> {
            let d = desc.to_lowercase();
            if !d.contains(want) {
                return None;
            }
            // maps and Dixon component images are not T1 / T2-weighted images
            for bad in ["map", "fatfrac", "r2*", "t2*", "water:", "fat:", "inphase", "outphase", "pasted", "localizer", "local "] {
                if d.contains(bad) {
                    return None;
                }
            }
            let mut s = 0;
            match (g, my) {
                (Some(g), Some(m)) if g.parallel_to(&m) => s += 4,
                // a series of the other plane is not a candidate
                (Some(_), Some(_)) => return None,
                _ => {}
            }
            if pname.iter().any(|p| d.contains(p)) {
                s += 2;
            }
            for weak in ["stir", "flair", "flex", "fs", "fat sat", "c-t", "t-l"] {
                if d.contains(weak) {
                    s -= 2;
                }
            }
            Some(s)
        };
        let best = |want: &str, other: Option<&Option<Geom>>| -> Option<(String, Option<Geom>)> {
            list.iter()
                .filter_map(|(u, l, g)| {
                    let mut s = score(l, g, want)?;
                    if let (Some(Some(o)), Some(g)) = (other, g) {
                        if g.parallel_to(o) {
                            s += 3;
                        }
                    }
                    Some((s, u.clone(), *g))
                })
                .max_by_key(|x| x.0)
                .map(|x| (x.1, x.2))
        };
        let t1 = best("t1", None);
        let t2 = best("t2", t1.as_ref().map(|x| &x.1));
        self.hema_set(plane, true, t1.map(|x| x.0));
        self.hema_set(plane, false, t2.map(|x| x.0));
        self.message = match self.hema_pair(plane) {
            (Some(a), Some(b)) => format!("T1: {} · T2: {} 를 골랐습니다.", self.series_label(&a), self.series_label(&b)),
            _ => format!("{} T1 또는 T2 시리즈를 찾지 못했습니다. 리본에서 직접 고르세요.", if plane == 0 { "Axial" } else { "Sagittal" }),
        };
    }

    /// Show the T1 series of a plane in pane 1 and its T2 series in pane 2, on the same slice.
    pub(super) fn hema_side_by_side(&mut self, plane: usize) {
        let (Some(t1), Some(t2)) = self.hema_pair(plane) else {
            self.message = format!("먼저 {} T1과 T2 영상을 고르세요.", if plane == 0 { "Axial" } else { "Sagittal" });
            return;
        };
        let (Some(r1), Some(r2)) = (self.find_series(&t1), self.find_series(&t2)) else { return };
        if self.rows * self.cols < 2 {
            self.set_layout(1, 2);
        }
        let keep = if self.views[0].series_uid.as_deref() == Some(t1.as_str()) { Some(self.views[0].index) } else { None };
        self.assign(0, r1);
        self.assign(1, r2);
        self.views[0].index = keep.unwrap_or(self.views[0].stack.len() / 2);
        self.active = 0;
        self.match_slice(0, 1);
        self.hema_overlay = true;
    }

    /// Put pane `dst` on the slice closest to pane `src`'s plane (parallel images only).
    pub(super) fn match_slice(&mut self, src: usize, dst: usize) {
        let Some(g) = self.views[src].geoms.get(self.views[src].index).copied().flatten() else { return };
        let best = self.views[dst]
            .geoms
            .iter()
            .enumerate()
            .filter_map(|(i, x)| x.filter(|x| x.parallel_to(&g)).map(|x| (i, quant::plane_distance(&g, &x))))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((i, _)) = best {
            self.views[dst].index = i;
        }
    }

    /// The image of series `uid` lying on plane `my` (parallel, ≤ `max_d` mm).
    pub(super) fn image_on_plane(&self, uid: &str, my: &Geom, my_for: &str, max_d: f64) -> Option<(AKey, Geom, f64)> {
        let s = self.lib.series(self.find_series(uid)?)?;
        let fr = s.frame_of_ref();
        if !fr.is_empty() && !my_for.is_empty() && fr != my_for {
            return None;
        }
        let stack = s.stack();
        let mut best: Option<(usize, Geom, f64)> = None;
        for (i, g) in s.stack_geoms().into_iter().enumerate() {
            let Some(g) = g else { continue };
            if !g.parallel_to(my) {
                continue;
            }
            let d = quant::plane_distance(my, &g);
            if best.as_ref().map(|b| d < b.2).unwrap_or(true) {
                best = Some((i, g, d));
            }
        }
        let (i, g, d) = best?;
        (d <= max_d).then(|| (stack[i].clone(), g, d))
    }

    pub(super) fn ready_frame(&self, k: &AKey) -> Result<(Arc<Image>, usize), String> {
        match self.dec.get(&k.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => {
                let fi = (k.1 as usize).min(img.frames.len() - 1);
                Ok((img, fi))
            }
            Entry::Ready(_) => Err("빈 영상".into()),
            Entry::Loading => Err("불러오는 중...".into()),
            Entry::Failed(r) => Err(r),
        }
    }

    /// Pixels of the ROIs with `role` drawn on the base image or on the matching other image.
    fn role_mask(&self, role: Role, base: (&AKey, &Geom), other: (&AKey, &Geom), dims: (u32, u32)) -> (Vec<bool>, usize) {
        let (w, h) = (dims.0 as usize, dims.1 as usize);
        let mut m = vec![false; w * h];
        for a in self.annots.list(base.0).iter().filter(|a| a.tag.role == role) {
            for p in annot::roi_points(&a.shape, dims) {
                m[p.y as usize * w + p.x as usize] = true;
            }
        }
        let (ok, og) = other;
        let mp = |p: Pos2| quant::map_point(p, og, base.1);
        for a in self.annots.list(ok).iter().filter(|a| a.tag.role == role) {
            let pts: Vec<Pos2> = match &a.shape {
                Shape::Mask(_) => annot::roi_points(&a.shape, (og.cols, og.rows)).into_iter().map(mp).collect(),
                s => match annot::polygon_of(s) {
                    Some(poly) => quant::raster(&poly.into_iter().map(mp).collect::<Vec<_>>(), dims),
                    None => vec![],
                },
            };
            for p in pts {
                if p.x >= 0.0 && p.y >= 0.0 && (p.x as usize) < w && (p.y as usize) < h {
                    m[p.y as usize * w + p.x as usize] = true;
                }
            }
        }
        let n = m.iter().filter(|b| **b).count();
        (m, n)
    }

    /// Fat fraction (%) of the same plane from a PDFF map, or from Dixon water + fat images.
    /// Err = a source exists but is still loading.
    fn fat_fraction_on(&self, uid: &str, my_for: &str, g: &Geom, dims: (u32, u32)) -> Result<Option<(Vec<f32>, String)>, ()> {
        let (w, h) = dims;
        let centres = || (0..h).flat_map(move |y| (0..w).map(move |x| Pos2::new(x as f32 + 0.5, y as f32 + 0.5)));
        let sample = |f: &Frame, q: Pos2| -> f32 {
            let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
            match &f.pixels {
                Pixels::Mono(v) if x >= 0 && y >= 0 && x < f.width as i64 && y < f.height as i64 => v[y as usize * f.width as usize + x as usize],
                _ => f32::NAN,
            }
        };
        if let Some((k, f, pg)) = self.partner_at(uid, my_for, g, MapKind::Pdff) {
            let (img, fi) = self.ready_frame(&(k, f)).map_err(|_| ())?;
            let fr = &img.frames[fi];
            let sc = quant::detect_scale(MapKind::Pdff, fr) as f32;
            return Ok(Some((centres().map(|p| sample(fr, quant::map_point(p, g, &pg)) * sc).collect(), "PDFF (IDEAL IQ)".into())));
        }
        if let (Some((wk, wf, wg)), Some((fk, ff, fg))) = (self.partner_at(uid, my_for, g, MapKind::Water), self.partner_at(uid, my_for, g, MapKind::Fat)) {
            let (wi, wfi) = self.ready_frame(&(wk, wf)).map_err(|_| ())?;
            let (fi_, ffi) = self.ready_frame(&(fk, ff)).map_err(|_| ())?;
            let (wfr, ffr) = (&wi.frames[wfi], &fi_.frames[ffi]);
            let v = centres()
                .map(|p| {
                    let a = sample(wfr, quant::map_point(p, g, &wg));
                    let b = sample(ffr, quant::map_point(p, g, &fg));
                    if a + b > 1.0 { b / (a + b) * 100.0 } else { f32::NAN }
                })
                .collect();
            return Ok(Some((v, "Dixon Water/Fat".into())));
        }
        Ok(None)
    }

    /// The stage map of the image in pane `vi` (cached until ROIs or settings change).
    pub(super) fn hema_map(&self, vi: usize) -> Result<Rc<HemaMap>, String> {
        let (plane, base_is_t1) = self.hema_slot(vi).ok_or("이 창은 T1·T2로 고른 시리즈가 아닙니다")?;
        let v = &self.views[vi];
        let key = v.current().cloned().ok_or("영상 없음")?;
        let g = v.geoms.get(v.index).copied().flatten().ok_or("영상에 위치 정보(DICOM 좌표)가 없어 T1·T2를 맞출 수 없습니다")?;
        let (p1, p2) = self.hema_pair(plane);
        let other_uid = if base_is_t1 { p2 } else { p1 }.ok_or("T1과 T2 영상을 모두 고르세요")?;
        let uid = v.series_uid.clone().unwrap_or_default();
        let (okey, og, dist) = self
            .image_on_plane(&other_uid, &g, &v.frame_of_ref, 3.0)
            .ok_or_else(|| format!("같은 위치(3 mm 이내)의 {} 영상이 없습니다", if base_is_t1 { "T2" } else { "T1" }))?;
        let th = self.hema_th;
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (self.annots.rev, &key, &okey, self.hema_median, self.hema_scope_roi, self.hema_fat_thr.to_bits()).hash(&mut hs);
            [th.t1_hyper, th.t1_iso_low, th.t1_marked, th.t2_hyper, th.t2_hypo].map(|x| x.to_bits()).hash(&mut hs);
            hs.finish()
        };
        if let Some((s, m)) = self.hema_cache.borrow().get(&key) {
            if *s == sig {
                return Ok(m.clone());
            }
        }
        let (bimg, bfi) = self.ready_frame(&key)?;
        let (oimg, ofi) = self.ready_frame(&okey)?;
        let (bf, of) = (&bimg.frames[bfi], &oimg.frames[ofi]);
        let (Pixels::Mono(bv), Pixels::Mono(ov)) = (&bf.pixels, &of.pixels) else {
            return Err("컬러 영상은 분석할 수 없습니다".into());
        };
        let (w, h) = (bf.width, bf.height);
        let (wu, hu) = (w as usize, h as usize);
        let n = wu * hu;
        let mut base: Vec<f32> = bv.clone();
        let mut oth: Vec<f32> = (0..n)
            .map(|i| {
                let p = Pos2::new((i % wu) as f32 + 0.5, (i / wu) as f32 + 0.5);
                let q = quant::map_point(p, &g, &og);
                let (x, y) = (q.x.floor() as i64, q.y.floor() as i64);
                if x >= 0 && y >= 0 && x < of.width as i64 && y < of.height as i64 { ov[y as usize * of.width as usize + x as usize] } else { f32::NAN }
            })
            .collect();
        if self.hema_median {
            base = hematoma::median3(&base, wu, hu);
            oth = hematoma::median3(&oth, wu, hu);
        }
        let (t1, t2) = if base_is_t1 { (base, oth) } else { (oth, base) };
        // background: below 5 % of the bright end on either image
        let step = (n / 40_000).max(1);
        let q99 = |v: &[f32]| hematoma::quantile(&v.iter().step_by(step).copied().collect::<Vec<_>>(), 0.99);
        let (n1, n2) = (q99(&t1) * 0.05, q99(&t2) * 0.05);
        let fg: Vec<bool> = (0..n).map(|i| t1[i].is_finite() && t2[i].is_finite() && t1[i] > n1 && t2[i] > n2).collect();
        let mut notes = Vec::new();
        // reference tissue
        let (refm, ref_px) = self.role_mask(Role::Reference, (&key, &g), (&okey, &og), (w, h));
        let pick = |m: &dyn Fn(usize) -> bool, v: &[f32]| -> f32 {
            let s: Vec<f32> = (0..n).step_by(if ref_px >= 5 { 1 } else { step }).filter(|i| m(*i)).map(|i| v[i]).collect();
            hematoma::quantile(&s, 0.5)
        };
        let ref_auto = ref_px < 5;
        let (ref1, ref2) = if ref_auto {
            notes.push("기준 조직 ROI가 없어 영상 전체 중앙값을 기준으로 썼습니다. 정상 근육에 '기준 조직' ROI를 그리면 더 정확합니다.".into());
            (pick(&|i| fg[i], &t1), pick(&|i| fg[i], &t2))
        } else {
            (pick(&|i| refm[i] && fg[i], &t1), pick(&|i| refm[i] && fg[i], &t2))
        };
        if !(ref1 > 0.0 && ref2 > 0.0) {
            return Err("기준 조직의 신호가 없습니다 (기준 ROI를 신호가 있는 정상 조직에 그리세요)".into());
        }
        // region
        let (region, region_px) = if self.hema_scope_roi {
            let (m, c) = self.role_mask(Role::Hematoma, (&key, &g), (&okey, &og), (w, h));
            if c == 0 {
                notes.push("출혈 ROI가 없습니다. 리본의 '출혈 ROI'로 범위를 그리거나 '영상 전체'를 고르세요.".into());
            }
            (m, c)
        } else {
            let c = fg.iter().filter(|b| **b).count();
            (fg.clone(), c)
        };
        // fat (the look-alike of late subacute blood)
        let mut pending = false;
        let fat = match self.fat_fraction_on(&uid, &v.frame_of_ref, &g, (w, h)) {
            Ok(f) => f,
            Err(()) => {
                pending = true;
                None
            }
        };
        if fat.is_none() && !pending {
            notes.push("같은 위치의 Dixon·IDEAL IQ 영상이 없어 지방을 빼지 못했습니다. 지방은 '후기 아급성'과 신호가 같습니다.".into());
        }
        let mut class = vec![0u8; n];
        let mut r1v = vec![f32::NAN; n];
        let mut r2v = vec![f32::NAN; n];
        let mut counts = [0usize; NCLASS];
        for i in 0..n {
            let c = if !fg[i] {
                Class::Background
            } else {
                r1v[i] = t1[i] / ref1;
                r2v[i] = t2[i] / ref2;
                if fat.as_ref().map(|(f, _)| f[i] > self.hema_fat_thr).unwrap_or(false) {
                    Class::Fat
                } else {
                    hematoma::classify(r1v[i], r2v[i], &th)
                }
            };
            class[i] = c as u8;
            if region[i] {
                counts[c as usize] += 1;
            }
        }
        let pixel_mm2 = g.row_sp * g.col_sp;
        let m = Rc::new(HemaMap {
            w,
            h,
            class,
            r1: r1v,
            r2: r2v,
            region,
            region_px,
            counts,
            ref1,
            ref2,
            ref_auto,
            ref_px,
            dist_mm: dist,
            other_label: self.series_label(&other_uid),
            fat_src: fat.map(|f| f.1),
            notes,
            pixel_mm2,
            sig,
            pending,
        });
        if !pending {
            let mut c = self.hema_cache.borrow_mut();
            if c.len() > 32 {
                c.clear();
            }
            c.insert(key, (sig, m.clone()));
        }
        Ok(m)
    }

    /// Colour map over pane `vi`'s image (stages; optionally fluid / indeterminate too).
    pub(super) fn draw_hema_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let m = match self.hema_map(vi) {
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
            (m.sig, m.pending, self.hema_alpha.to_bits(), self.hema_show_other).hash(&mut hs);
            hs.finish()
        };
        if self.views[vi].hema_tex_sig != tsig || self.views[vi].hema_tex.is_none() {
            let a = (self.hema_alpha.clamp(0.0, 1.0) * 255.0) as u8;
            let pixels: Vec<Color32> = (0..m.class.len())
                .map(|i| {
                    let c = m.class_at(i);
                    let show = m.region[i] && (c.is_stage() || (self.hema_show_other && matches!(c, Class::Fluid | Class::Indeterminate)));
                    if show {
                        let k = c.color();
                        Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), a)
                    } else {
                        Color32::TRANSPARENT
                    }
                })
                .collect();
            let ci = ColorImage { size: [m.w as usize, m.h as usize], pixels };
            match &mut self.views[vi].hema_tex {
                Some(t) => t.set(ci, TextureOptions::NEAREST),
                None => self.views[vi].hema_tex = Some(ui.ctx().load_texture(format!("hema-{vi}"), ci, TextureOptions::NEAREST)),
            }
            self.views[vi].hema_tex_sig = tsig;
        }
        let Some(tex) = &self.views[vi].hema_tex else { return };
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

    /// Text for the pixel under the mouse.
    pub(super) fn hema_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let m = self.hema_map(vi).ok()?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= m.w as i64 || y >= m.h as i64 {
            return None;
        }
        let i = y as usize * m.w as usize + x as usize;
        let c = m.class_at(i);
        if c == Class::Background {
            return Some("출혈 분석: 배경".into());
        }
        let th = self.hema_th;
        let age = if c.is_stage() { format!(" ({})", c.age()) } else { String::new() };
        Some(format!(
            "T1 ×{:.2} ({}) · T2 ×{:.2} ({}) → {}{age}",
            m.r1[i],
            th.t1(m.r1[i]).name(),
            m.r2[i],
            th.t2(m.r2[i]).name(),
            c.name()
        ))
    }

    /// Main stage inside one ROI (for its label on the image).
    pub(super) fn hema_roi_label(&self, vi: usize, shape: &Shape) -> Option<String> {
        let m = self.hema_map(vi).ok()?;
        let mut cnt = [0usize; NCLASS];
        for p in annot::roi_points(shape, (m.w, m.h)) {
            cnt[m.class[p.y as usize * m.w as usize + p.x as usize] as usize] += 1;
        }
        let total: usize = STAGES.iter().map(|c| cnt[*c as usize]).sum();
        let best = STAGES.iter().copied().max_by_key(|c| cnt[*c as usize])?;
        if total == 0 {
            return Some("출혈 신호 패턴 없음".into());
        }
        let tissue: usize = cnt.iter().sum::<usize>() - cnt[Class::Background as usize];
        let cov = total as f64 * 100.0 / tissue.max(1) as f64;
        if cov < MIN_COVERAGE {
            return Some(format!("출혈 패턴 적음 ({cov:.0}%)"));
        }
        Some(format!("{} ({}) {:.0}%", best.name(), best.age(), cnt[best as usize] as f64 * 100.0 / total as f64))
    }

    pub(super) fn hema_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("● Hematoma analysis");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기").clicked() {
                    self.show_hema = false;
                }
            });
        });
        ui.label(RichText::new("같은 위치의 T1·T2 신호를 기준 조직과 비교해, 픽셀마다 출혈 시기를 정해진 표로 판정합니다.").small().weak());

        // 1. images
        ui.separator();
        ui.label(RichText::new("1. 영상").strong());
        let lab = |u: Option<String>| u.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "고르지 않음".into());
        let rows: Vec<(&str, String, String)> = (0..2)
            .map(|p| {
                let (a, b) = self.hema_pair(p);
                (if p == 0 { "Axial" } else { "Sagittal" }, lab(a), lab(b))
            })
            .collect();
        egui::Grid::new("hema_imgs").num_columns(3).spacing([8.0, 2.0]).show(ui, |ui| {
            ui.label("");
            ui.label(RichText::new("T1").strong());
            ui.label(RichText::new("T2").strong());
            ui.end_row();
            for (n, a, b) in rows {
                ui.label(RichText::new(n).strong());
                ui.label(a);
                ui.label(b);
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("자동 선택").clicked() {
                self.hema_autopick_all();
            }
            if ui.button("⇔ Axial 나란히").on_hover_text("Axial T1을 왼쪽, T2를 오른쪽 창에 같은 위치로 띄웁니다").clicked() {
                self.hema_side_by_side(0);
            }
            if ui.button("⇔ Sag 나란히").on_hover_text("Sagittal T1을 왼쪽, T2를 오른쪽 창에 같은 위치로 띄웁니다").clicked() {
                self.hema_side_by_side(1);
            }
        });

        let Some(vi) = self.hema_target() else {
            ui.add_space(6.0);
            ui.label("T1 또는 T2 시리즈를 화면에 띄우면 결과가 나옵니다. ('나란히 보기')");
            return;
        };
        let res = self.hema_map(vi);

        // 2. reference
        ui.separator();
        ui.label(RichText::new("2. 기준 조직").strong());
        ui.horizontal_wrapped(|ui| {
            let on = self.tool == Tool::Annot(AnnTool::Ellipse) && self.draw_role == Role::Reference;
            if ui.selectable_label(on, RichText::new("◎ 정상 근육 ROI 그리기").color(Role::Reference.color())).clicked() {
                self.draw_role = Role::Reference;
                self.set_tool(Tool::Annot(AnnTool::Ellipse));
            }
        });
        if let Ok(m) = &res {
            let src = if m.ref_auto { "자동 (영상 전체 중앙값)".to_string() } else { format!("기준 조직 ROI ({} 픽셀)", m.ref_px) };
            ui.label(RichText::new(format!("{src} · T1 {:.0} · T2 {:.0}", m.ref1, m.ref2)).small());
        }

        // 3. scope
        ui.separator();
        ui.label(RichText::new("3. 범위").strong());
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.hema_scope_roi, true, "출혈 ROI 안");
            ui.radio_value(&mut self.hema_scope_roi, false, "영상 전체");
            let on = self.tool == Tool::Annot(AnnTool::Freehand) && self.draw_role == Role::Hematoma;
            if ui.selectable_label(on, RichText::new("✏ 출혈 ROI 그리기").color(Role::Hematoma.color())).clicked() {
                self.draw_role = Role::Hematoma;
                self.set_tool(Tool::Annot(AnnTool::Freehand));
            }
        });

        // 4. result
        ui.separator();
        let v = &self.views[vi];
        ui.label(RichText::new(format!("4. 결과 · 창 {} · {} · {}/{}", vi + 1, if self.hema_role(vi) == Some(true) { "T1" } else { "T2" }, v.index + 1, v.stack.len())).strong());
        let m = match res {
            Ok(m) => m,
            Err(e) => {
                ui.label(RichText::new(e).color(Color32::from_rgb(240, 200, 120)));
                return;
            }
        };
        ui.label(RichText::new(format!("짝 영상: {} (거리 {:.1} mm)", m.other_label, m.dist_mm)).small().weak());
        for n in &m.notes {
            ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 200, 120)));
        }
        if let Some(src) = &m.fat_src {
            ui.label(RichText::new(format!("지방 제외: {src}, 지방분율 > {:.0}%", self.hema_fat_thr)).small().weak());
        }
        let stage_px = m.stage_px();
        let cov = m.coverage();
        match m.verdict() {
            Some((c, pct, _)) if cov < MIN_COVERAGE => {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("출혈 신호 패턴이 적습니다 (범위의 {cov:.0}%)")).size(16.0).strong());
                ui.label(RichText::new(format!("그중 가장 많은 것: {} ({}) {pct:.0}% · 지방·잡음·경계의 신호일 수 있습니다", c.name(), c.age())).small().weak());
            }
            Some((c, pct, second)) => {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    ui.painter().rect_filled(r, 3.0, c.color());
                    ui.label(RichText::new(format!("{} · {}", c.name(), c.age())).size(18.0).strong().color(c.color()));
                });
                ui.label(format!("출혈 신호 픽셀의 {pct:.0}% · 범위의 {cov:.0}%가 출혈 패턴"));
                ui.label(RichText::new(format!("{} · {}", c.english(), c.hemoglobin())).small().weak());
                if let Some((c2, p2)) = second {
                    if p2 >= 25.0 {
                        ui.label(
                            RichText::new(format!("{} {p2:.0}%도 섞여 있습니다 (가장자리와 중심의 시기 차이 또는 재출혈 가능)", c2.name()))
                                .small()
                                .color(Color32::from_rgb(240, 200, 120)),
                        );
                    }
                }
                if !c.look_alike().is_empty() {
                    ui.label(RichText::new(format!("주의: {}", c.look_alike())).small().weak());
                }
            }
            None => {
                ui.label(RichText::new("이 범위에는 출혈 단계에 맞는 신호 패턴이 없습니다.").strong());
            }
        }
        // stacked bar of the stages
        if stage_px > 0 {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
            let mut x = r.left();
            let mut tip = None;
            for c in STAGES {
                let n = m.counts[c as usize];
                if n == 0 {
                    continue;
                }
                let wdt = r.width() * n as f32 / stage_px as f32;
                let seg = Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(wdt, r.height()));
                ui.painter().rect_filled(seg, 0.0, c.color());
                if resp.hover_pos().map(|p| seg.contains(p)).unwrap_or(false) {
                    tip = Some(format!("{} ({}) {:.1}%", c.name(), c.age(), n as f64 * 100.0 / stage_px as f64));
                }
                x += wdt;
            }
            if let Some(t) = tip {
                resp.on_hover_text(t);
            }
        }
        // table
        ui.add_space(4.0);
        egui::Grid::new("hema_tbl").striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
            for t in ["", "단계", "시기", "면적", "범위의 %"] {
                ui.label(RichText::new(t).small().strong());
            }
            ui.end_row();
            for c in STAGES.iter().copied().chain([Class::Fluid, Class::Indeterminate, Class::Normal, Class::Fat]) {
                let n = m.counts[c as usize];
                if !c.is_stage() && n == 0 {
                    continue;
                }
                let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, c.color());
                ui.label(RichText::new(c.name()).small()).on_hover_text(c.look_alike());
                ui.label(RichText::new(c.age()).small());
                ui.label(RichText::new(format!("{:.0} mm²", n as f64 * m.pixel_mm2)).small());
                ui.label(RichText::new(format!("{:.1}", n as f64 * 100.0 / m.region_px.max(1) as f64)).small());
                ui.end_row();
            }
        });
        ui.label(RichText::new(format!("범위 {:.0} mm² ({} 픽셀) · 영상 위에 마우스를 올리면 그 픽셀의 T1·T2 비율과 판정이 보입니다.", m.region_px as f64 * m.pixel_mm2, m.region_px)).small().weak());

        // export
        let title = self.views[vi].title.clone();
        let slice = self.views[vi].index + 1;
        ui.horizontal(|ui| {
            if ui.button("📋 결과 복사").clicked() {
                let mut t = format!("{title} · 영상 {slice}\nHematoma analysis (T1·T2 신호 비율, 기준 조직 T1 {:.0} / T2 {:.0}{})\n", m.ref1, m.ref2, if m.ref_auto { ", 자동" } else { "" });
                if let Some((c, pct, _)) = m.verdict() {
                    t += &format!("가장 많은 단계: {} ({}) {pct:.0}% · 출혈 패턴은 범위의 {cov:.0}%\n", c.name(), c.age());
                }
                for c in hematoma::ALL {
                    let n = m.counts[c as usize];
                    if n > 0 && c != Class::Background {
                        t += &format!("  {}: {:.0} mm² ({:.1}%)\n", c.name(), n as f64 * m.pixel_mm2, n as f64 * 100.0 / m.region_px.max(1) as f64);
                    }
                }
                ui.ctx().copy_text(t);
                self.message = "출혈 분석 결과를 복사했습니다.".into();
                audit("출혈 분석 결과 복사,,");
            }
            if ui.button("💾 CSV 저장...").clicked() {
                if let Some(path) = rfd::FileDialog::new().set_file_name("hematoma-결과.csv").add_filter("CSV", &["csv"]).save_file() {
                    let mut csv = String::from("\u{feff}series,slice,class,class_en,age,pixels,area_mm2,pct_of_region,pct_of_stage_pixels,ref_t1,ref_t2,ref_auto\n");
                    for c in hematoma::ALL {
                        let n = m.counts[c as usize];
                        let ps = if c.is_stage() && stage_px > 0 { format!("{:.2}", n as f64 * 100.0 / stage_px as f64) } else { String::new() };
                        csv += &format!(
                            "\"{title}\",{slice},{},{},{},{n},{:.1},{:.2},{ps},{:.1},{:.1},{}\n",
                            c.name(),
                            c.english(),
                            c.age(),
                            n as f64 * m.pixel_mm2,
                            n as f64 * 100.0 / m.region_px.max(1) as f64,
                            m.ref1,
                            m.ref2,
                            m.ref_auto
                        );
                    }
                    self.message = match std::fs::write(&path, csv) {
                        Ok(_) => format!("출혈 분석 결과를 저장했습니다: {}", path.display()),
                        Err(e) => format!("저장하지 못했습니다: {e}"),
                    };
                    audit(&format!("출혈 분석 결과 저장,{},", path.display()));
                }
            }
        });

        // settings
        ui.separator();
        egui::CollapsingHeader::new(RichText::new("판정 기준값 (기준 조직 대비 신호 비율)").strong()).default_open(false).show(ui, |ui| {
            let th = &mut self.hema_th;
            egui::Grid::new("hema_th").num_columns(2).show(ui, |ui| {
                ui.label("T1 높음 ≥");
                ui.add(egui::DragValue::new(&mut th.t1_hyper).speed(0.01).range(1.01..=5.0));
                ui.end_row();
                ui.label("T1 낮음 <");
                ui.add(egui::DragValue::new(&mut th.t1_iso_low).speed(0.01).range(0.05..=0.99));
                ui.end_row();
                ui.label("T1 매우 낮음 <");
                ui.add(egui::DragValue::new(&mut th.t1_marked).speed(0.01).range(0.05..=0.95));
                ui.end_row();
                ui.label("T2 높음 ≥");
                ui.add(egui::DragValue::new(&mut th.t2_hyper).speed(0.01).range(1.01..=5.0));
                ui.end_row();
                ui.label("T2 낮음 <");
                ui.add(egui::DragValue::new(&mut th.t2_hypo).speed(0.01).range(0.05..=0.99));
                ui.end_row();
                ui.label("지방 제외 (지방분율 >)");
                ui.add(egui::DragValue::new(&mut self.hema_fat_thr).speed(0.5).range(10.0..=100.0).suffix(" %"));
                ui.end_row();
            });
            th.sanitize();
            ui.checkbox(&mut self.hema_median, "잡음 줄이기 (3×3 중앙값)");
            if ui.small_button("기본값으로").clicked() {
                self.hema_th = hematoma::Thresholds::default();
                self.hema_fat_thr = 30.0;
            }
            ui.label(RichText::new("기본값은 추정치입니다. 같은 입력에는 항상 같은 결과가 나옵니다.").small().weak());
        });
        if ui.button("≡ 단계 기준표 보기").clicked() {
            self.show_hema_table = true;
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("신호 패턴에 따른 참고 분류이며 진단이 아닙니다. 시기 범위는 뇌내출혈 기준이고, 자기장 세기·시퀀스·혈종 크기·부위에 따라 달라집니다.")
                .small()
                .color(Color32::from_rgb(240, 200, 120)),
        );
    }

    /// Window with the stage table and how the reference chart was checked.
    pub(super) fn hema_table_window(&mut self, ctx: &egui::Context) {
        if !self.show_hema_table {
            return;
        }
        let mut open = true;
        egui::Window::new("출혈 시기 판정 기준표").open(&mut open).default_width(760.0).show(ctx, |ui| {
            egui::Grid::new("stage_tbl").striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                for t in ["", "단계", "시기 (뇌)", "헤모글로빈", "T1", "T2", "FLAIR", "이 프로그램의 판정", "비슷한 신호"] {
                    ui.label(RichText::new(t).strong());
                }
                ui.end_row();
                let th = self.hema_th;
                let rule_txt = |c: Class| -> String {
                    match c {
                        Class::Hyperacute => format!("T1 {:.2}–{:.2}, T2 ≥ {:.2}", th.t1_marked, th.t1_hyper, th.t2_hyper),
                        Class::Acute => format!("T1 {:.2}–{:.2}, T2 < {:.2}", th.t1_marked, th.t1_hyper, th.t2_hypo),
                        Class::EarlySubacute => format!("T1 ≥ {:.2}, T2 < {:.2}", th.t1_hyper, th.t2_hypo),
                        Class::LateSubacute => format!("T1 ≥ {:.2}, T2 ≥ {:.2}", th.t1_hyper, th.t2_hyper),
                        Class::Chronic => format!("T1 < {:.2}, T2 < {:.2}", th.t1_marked, th.t2_hypo),
                        Class::Fluid => format!("T1 < {:.2}, T2 ≥ {:.2}", th.t1_marked, th.t2_hyper),
                        _ => String::new(),
                    }
                };
                for c in STAGES.iter().copied().chain([Class::Fluid]) {
                    let (a, b, f) = c.pattern();
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, c.color());
                    ui.label(RichText::new(format!("{} ({})", c.name(), c.english())).strong());
                    ui.label(c.age());
                    ui.label(c.hemoglobin());
                    ui.label(a);
                    ui.label(b);
                    ui.label(f);
                    ui.label(rule_txt(c));
                    ui.label(RichText::new(c.look_alike()).small());
                    ui.end_row();
                }
            });
            ui.label(RichText::new("비율 = 픽셀 신호 ÷ 기준 조직(정상 근육) 신호. 표에 없는 조합(T2가 기준과 비슷 등)은 '판정 보류'입니다.").small());
            ui.separator();
            ui.label(RichText::new("참고 자료 검증 (theneuroradiologist 'Intracerebral hemorrhage: stages on MRI')").strong());
            for l in [
                "• T1·T2·FLAIR 패턴 5단계 모두 표준 문헌(Bradley, Radiology 1993; Osborn's Brain)과 일치합니다.",
                "• 시기 경계는 문헌마다 다릅니다: 후기 아급성은 보통 1–2주(한 달까지), 만성은 2주 이후로도 씁니다. 표의 '1–4주', '4주 이상'은 넓게 잡은 값입니다.",
                "• 만성은 헤모시데린 가장자리(T1·T2 저신호)를 나타낸 것이며, 만성 공동 중심은 액체처럼 T2 고신호일 수 있습니다 (이 프로그램은 '액체·부종·만성 공동'으로 따로 표시).",
                "• 뇌내출혈 기준입니다. 근육·경막외 등 다른 부위 혈종도 같은 순서로 변하지만 시기는 덜 정확합니다.",
                "• 3T에서는 저신호가 더 강하고, FSE T2는 GRE보다 디옥시헤모글로빈의 저신호가 약해 급성이 덜 어둡게 보일 수 있습니다.",
                "• 큰 혈종은 가장자리부터 변해 한 혈종 안에 여러 단계가 함께 보일 수 있습니다.",
            ] {
                ui.label(RichText::new(l).small());
            }
        });
        self.show_hema_table = open;
    }
}
