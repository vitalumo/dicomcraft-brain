//! Saving the series of a pane as NIfTI (.nii.gz) with everything measured on it, and putting
//! the saved annotations / Evans markers back when such a file is opened again, so an earlier
//! reading can be laid beside the current one.
//!
//! Files written for `name.nii.gz`:
//! * `name.nii.gz` — the image (HU / stored values), geometry from DICOM, the program's JSON in
//!   a header extension (annotations, ROIs, CT Brain results, slice → source file).
//! * `name_brain.nii.gz` — CT Brain classes and counted hemorrhages (uint8), when the series was
//!   analysed.
//! * `name_roi.nii.gz` — area ROIs (uint8, one value per ROI), when there are any.
//! * `name.json` — the same JSON, to read or compare as text.

use super::*;
use std::path::Path;
use crate::brain::Evans;
use crate::nifti::{self, BleedOut, BrainOut, EvansOut, LabelDef, Meta, NAnn, NData, Nii, SliceRef, Source};

const BLEED_LABEL0: u32 = 10;

fn pt(p: (f32, f32)) -> [f32; 2] {
    [p.0, p.1]
}

fn evans_out(k: usize, si: usize, manual: bool, e: &Evans) -> EvansOut {
    EvansOut {
        slice: k,
        stack_index: si,
        manual,
        index: e.index(),
        horns: [pt(e.horns.a), pt(e.horns.b)],
        horns_mm: e.horns.mm,
        skull: [pt(e.skull.a), pt(e.skull.b)],
        skull_mm: e.skull.mm,
        midline: [pt(e.midline.a), pt(e.midline.b)],
        septum: e.septum.map(pt),
        shift_mm: e.shift_mm,
    }
}

fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let t = t.trim_matches('_').to_string();
    if t.is_empty() { "series".into() } else { t.chars().take(60).collect() }
}

/// `x` / `x.gz` / `x.nii` → `x.nii.gz` (keeps `.nii` when chosen)
fn nii_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    let l = s.to_lowercase();
    if l.ends_with(".nii.gz") || l.ends_with(".nii") {
        p
    } else if l.ends_with(".gz") {
        PathBuf::from(format!("{}.nii.gz", &s[..s.len() - 3]))
    } else {
        PathBuf::from(format!("{s}.nii.gz"))
    }
}

fn with_suffix(base: &Path, suffix: &str, gz: bool) -> PathBuf {
    PathBuf::from(format!("{}{}{}", base.display(), suffix, if gz { ".nii.gz" } else { ".nii" }))
}

impl ViewerApp {
    /// The decoded image of `key`, now (from the cache, else decoded here).
    fn nifti_image_now(&self, key: &ImgKey, local: &mut HashMap<ImgKey, Arc<Image>>) -> Result<Arc<Image>, String> {
        if let Some(i) = local.get(key) {
            return Ok(i.clone());
        }
        let img = match self.dec.peek(key) {
            Some(Entry::Ready(i)) => i,
            _ => match key {
                ImgKey::File(p) => Arc::new(crate::dicom_load::decode_file(p)?),
                ImgKey::Demo(k) => Arc::new(crate::phantom::image(*k, crate::library::DEMO_SLICES)),
            },
        };
        local.insert(key.clone(), img.clone());
        Ok(img)
    }

    /// File menu / ribbons: ask where, then save the series of pane `vi`.
    pub(super) fn cmd_export_nifti(&mut self, vi: usize) {
        let v = &self.views[vi];
        if v.series_uid.is_none() || v.stack.is_empty() {
            self.message = "저장할 영상이 없습니다. 시리즈를 먼저 여세요.".into();
            return;
        }
        let name = format!("{}.nii.gz", file_safe(&v.title));
        let Some(path) = rfd::FileDialog::new().set_file_name(&name).add_filter("NIfTI (gzip)", &["gz"]).add_filter("NIfTI", &["nii"]).save_file() else {
            return;
        };
        self.message = match self.export_nifti(vi, &nii_path(path)) {
            Ok(m) => m,
            Err(e) => format!("NIfTI로 저장하지 못했습니다: {e}"),
        };
    }

    /// Write the image, label volumes and JSON of the series of pane `vi`. Returns the message.
    pub(super) fn export_nifti(&self, vi: usize, path: &Path) -> Result<String, String> {
        let v = &self.views[vi];
        let uid = v.series_uid.clone().ok_or("시리즈가 없습니다")?;
        let gz = path.to_string_lossy().to_lowercase().ends_with(".gz");
        let base = nifti::strip_ext(path);
        let mut notes: Vec<String> = Vec::new();
        // slices: parallel to the shown one, same size, in order along the normal
        let reference = v.geoms.get(v.index).copied().flatten().or_else(|| v.geoms.iter().flatten().next().copied());
        let mut order: Vec<usize> = (0..v.stack.len())
            .filter(|i| match (reference, v.geoms.get(*i).copied().flatten()) {
                (Some(c), Some(g)) => g.parallel_to(&c) && g.rows == c.rows && g.cols == c.cols,
                (None, _) => true,
                _ => false,
            })
            .collect();
        if order.len() < v.stack.len() {
            notes.push(format!("방향이나 크기가 다른 영상 {}장은 넣지 않았습니다", v.stack.len() - order.len()));
        }
        if let Some(c) = reference {
            let n = c.normal();
            let pos = |i: &usize| v.geoms[*i].map(|g| g.position_along(n)).unwrap_or(0.0);
            order.sort_by(|a, b| pos(a).partial_cmp(&pos(b)).unwrap_or(std::cmp::Ordering::Equal));
            let before = order.len();
            order.dedup_by(|a, b| (pos(a) - pos(b)).abs() < 0.05);
            if order.len() < before {
                notes.push(format!("같은 위치의 영상 {}장은 하나만 넣었습니다", before - order.len()));
            }
        }
        if order.is_empty() {
            return Err("저장할 영상이 없습니다".into());
        }
        // pixels
        let mut local = HashMap::new();
        let mut data: Vec<f32> = Vec::new();
        let mut dims: Option<(usize, usize)> = None;
        let mut kept = Vec::new();
        let mut first_img: Option<Arc<Image>> = None;
        for si in &order {
            let key = &v.stack[*si];
            let img = self.nifti_image_now(&key.0, &mut local)?;
            let Some(f) = img.frames.get(key.1 as usize) else { continue };
            let Pixels::Mono(px) = &f.pixels else { return Err("컬러 영상은 NIfTI로 저장하지 않습니다".into()) };
            let wh = (f.width as usize, f.height as usize);
            if *dims.get_or_insert(wh) != wh {
                notes.push(format!("{}번 영상은 크기가 달라 뺐습니다", si + 1));
                continue;
            }
            data.extend_from_slice(px);
            kept.push(*si);
            first_img.get_or_insert(img.clone());
        }
        let order = kept;
        let (nx, ny) = dims.ok_or("영상을 읽지 못했습니다")?;
        let nz = order.len();
        let first_img = first_img.unwrap();
        // geometry
        let geom0 = v.geoms.get(order[0]).copied().flatten();
        let (g0, step) = match geom0 {
            Some(g) => {
                let step = match (nz > 1).then(|| v.geoms.get(order[nz - 1]).copied().flatten()).flatten() {
                    Some(gl) => [0, 1, 2].map(|i| (gl.ipp[i] - g.ipp[i]) / (nz - 1) as f64),
                    None => {
                        let n = g.normal();
                        let t = first_img.slice_thickness.unwrap_or(1.0);
                        [n[0] * t, n[1] * t, n[2] * t]
                    }
                };
                if nz > 2 {
                    let n = g.normal();
                    let d: Vec<f64> = order.windows(2).filter_map(|w| Some(v.geoms[w[1]]?.position_along(n) - v.geoms[w[0]]?.position_along(n))).collect();
                    let mean = d.iter().sum::<f64>() / d.len().max(1) as f64;
                    if d.iter().any(|x| (x - mean).abs() > 0.1 * mean.abs() + 0.01) {
                        notes.push(format!("슬라이스 간격이 고르지 않습니다 (평균 {mean:.2} mm로 저장 — 위치가 조금 어긋날 수 있음)"));
                    }
                }
                (g, step)
            }
            None => {
                let (rs, cs) = first_img.pixel_spacing.unwrap_or((1.0, 1.0));
                notes.push("영상 위치 정보가 없어 축 방향 그대로 저장했습니다".into());
                (Geom { ipp: [0.0; 3], row: [1.0, 0.0, 0.0], col: [0.0, 1.0, 0.0], row_sp: rs, col_sp: cs, rows: ny as u32, cols: nx as u32 }, [0.0, 0.0, first_img.slice_thickness.unwrap_or(1.0)])
            }
        };
        let affine = nifti::affine_from_geom(&g0, step);
        let pixdim = [g0.col_sp, g0.row_sp, (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt().max(1e-3)];
        // where it came from
        let sref = self.lib.all_series().into_iter().find(|r| self.lib.series(*r).map(|s| s.uid == uid).unwrap_or(false));
        let mut source = Source { series_uid: uid.clone(), modality: v.modality.clone(), frame_of_ref: v.frame_of_ref.clone(), ..Default::default() };
        if let Some(r) = sref {
            if let Some(s) = self.lib.series(r) {
                source.series_desc = s.desc.clone();
                source.series_number = s.number;
            }
            if let Some(st) = self.lib.study(r) {
                source.study_uid = st.uid.clone();
                source.study_date = st.date.clone();
                source.study_time = st.time.clone();
                source.study_desc = st.desc.clone();
            }
            if let Some(p) = self.lib.patient(r) {
                source.patient_id = p.id.clone();
                source.patient_name = p.name.clone();
                source.patient_sex = p.sex.clone();
                source.birth_date = p.birth.clone();
            }
        }
        let slices: Vec<SliceRef> = order
            .iter()
            .enumerate()
            .map(|(k, si)| {
                let key = &v.stack[*si];
                SliceRef { k, stack_index: *si, file: key.0.label(), frame: key.1 }
            })
            .collect();
        let k_of = |si: usize| order.iter().position(|x| *x == si);
        // annotations and the ROI label volume
        let mut anns = Vec::new();
        let mut roi_lab = vec![0u8; nx * ny * nz];
        let mut roi_defs = Vec::new();
        let mut next_label = 1u32;
        for (k, si) in order.iter().enumerate() {
            let key = &v.stack[*si];
            let (sx, sy) = v.geoms.get(*si).copied().flatten().map(|g| (g.col_sp, g.row_sp)).or(first_img.pixel_spacing.map(|(r, c)| (c, r))).unwrap_or((1.0, 1.0));
            for a in self.annots.list(key) {
                let length_mm = match &a.shape {
                    Shape::Line(p, q) | Shape::Arrow(p, q) => Some((((p.x - q.x) as f64 * sx).powi(2) + ((p.y - q.y) as f64 * sy).powi(2)).sqrt()),
                    _ => None,
                };
                let mut area_mm2 = None;
                let mut label = None;
                if annot::is_area(&a.shape) {
                    area_mm2 = Some(annot::roi_area_px(&a.shape) * sx * sy);
                    if next_label <= 255 {
                        for p in annot::roi_points(&a.shape, (nx as u32, ny as u32)) {
                            let (x, y) = (p.x.floor() as usize, p.y.floor() as usize);
                            if x < nx && y < ny {
                                roi_lab[k * nx * ny + y * nx + x] = next_label as u8;
                            }
                        }
                        roi_defs.push(LabelDef { value: next_label, name: format!("{} · 영상 {}", a.tag.role.name(), k + 1) });
                        label = Some(next_label);
                        next_label += 1;
                    } else if next_label == 256 {
                        notes.push("ROI가 255개를 넘어 나머지는 ROI 라벨 파일에 넣지 못했습니다 (주석 정보에는 있음)".into());
                        next_label += 1;
                    }
                }
                anns.push(NAnn { slice: k, shape: crate::roi_file::to_s(&a.shape), tag: crate::roi_file::tag_to_s(&a.tag), role: a.tag.role.name().to_string(), length_mm, area_mm2, label });
            }
        }
        // CT Brain
        let mut brain_out = None;
        let mut brain_lab: Option<Vec<u8>> = None;
        let mut brain_defs = Vec::new();
        if let Some(run) = self.brain.run.as_ref().filter(|r| r.uid == uid) {
            let t = &run.totals;
            let rep_si = t.evans.map(|(_, k, _)| run.slices[k].stack_index);
            let mut evans = Vec::new();
            for s in &run.slices {
                let Some(k) = k_of(s.stack_index) else { continue };
                let left = s.axes.map(|a| a.left).unwrap_or((1.0, 0.0));
                match self.brain.manual_at(&uid, s.stack_index) {
                    Some(m) => evans.push(evans_out(k, s.stack_index, true, &Self::manual_evans(m, run.grid.2, run.grid.3, left))),
                    None => {
                        if let Some(e) = &s.evans {
                            evans.push(evans_out(k, s.stack_index, false, e));
                        }
                    }
                }
            }
            let mut bleeds = Vec::new();
            for (bi, b) in run.bleeds.iter().enumerate() {
                let counted = b.kind.counted();
                bleeds.push(BleedOut {
                    number: bi + 1,
                    kind: b.kind.name().to_string(),
                    counted,
                    ml: b.ml,
                    abc2_ml: b.abc2_ml,
                    mean_hu: b.mean_hu,
                    max_hu: b.max_hu,
                    side: b.side.to_string(),
                    first_slice: k_of(run.slices[b.k0].stack_index).unwrap_or(0),
                    last_slice: k_of(run.slices[b.k1].stack_index).unwrap_or(0),
                    label: (counted && BLEED_LABEL0 + (bi as u32) < 256).then_some(BLEED_LABEL0 + bi as u32),
                });
            }
            // class volume: every analysed slice, analysed again the way the run did it
            let mut lab = vec![0u8; nx * ny * nz];
            let mut n_lab = 0;
            for s in &run.slices {
                let Some(k) = k_of(s.stack_index) else { continue };
                let key = &v.stack[s.stack_index];
                let img = self.nifti_image_now(&key.0, &mut local)?;
                let geom = v.geoms.get(s.stack_index).copied().flatten();
                let Ok(r) = self.brain_slice_img(key, &img, geom, run.closing_of(s.stack_index)) else { continue };
                if r.w != nx || r.h != ny {
                    continue;
                }
                n_lab += 1;
                lab[k * nx * ny..(k + 1) * nx * ny].copy_from_slice(&r.class);
                if let Some(px) = run.bleed_px.get(&s.stack_index) {
                    for (i, bi) in px {
                        if let Some(l) = bleeds.get(*bi as usize).and_then(|b| b.label) {
                            if (*i as usize) < nx * ny {
                                lab[k * nx * ny + *i as usize] = l as u8;
                            }
                        }
                    }
                }
            }
            for c in crate::brain::ALL.iter().skip(1) {
                brain_defs.push(LabelDef { value: *c as u32, name: c.name().to_string() });
            }
            for b in &bleeds {
                if let Some(l) = b.label {
                    brain_defs.push(LabelDef { value: l, name: format!("출혈 #{} {}", b.number, b.kind) });
                }
            }
            if n_lab > 0 {
                brain_lab = Some(lab);
            }
            brain_out = Some(BrainOut {
                evans_index: t.evans.map(|e| e.0),
                evans_slice: rep_si.and_then(k_of),
                evans_manual: rep_si.map(|si| self.brain.manual_at(&uid, si).is_some()).unwrap_or(false),
                shift_mm: t.shift.map(|s| s.0),
                shift_slice: t.shift.and_then(|s| k_of(run.slices[s.1].stack_index)),
                icv_ml: t.icv,
                brain_ml: t.brain,
                vent_ml: t.vent,
                ext_csf_ml: t.ext,
                dense_ml: t.dense,
                bpf: t.bpf,
                slices_measured: t.n_closed,
                evans,
                bleeds,
                label_file: brain_lab.is_some().then(|| with_suffix(&base, "_brain", gz).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()),
            });
        }
        let window = v.wl.or(first_img.window).map(|(c, w)| [c, w]);
        let fname = |p: &Path| p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let roi_path = with_suffix(&base, "_roi", gz);
        let brain_path = with_suffix(&base, "_brain", gz);
        let json_path = PathBuf::from(format!("{}.json", base.display()));
        let mut files = vec![fname(path)];
        if brain_lab.is_some() {
            files.push(fname(&brain_path));
        }
        if !roi_defs.is_empty() {
            files.push(fname(&roi_path));
        }
        files.push(fname(&json_path));
        let saved_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let meta = Meta {
            format: nifti::FORMAT.into(),
            version: 1,
            app_version: env!("CARGO_PKG_VERSION").into(),
            saved_unix,
            kind: "image".into(),
            source: source.clone(),
            window,
            slices: slices.clone(),
            annotations: anns,
            brain: brain_out,
            labels: Vec::new(),
            files: files.clone(),
            notes: notes.clone(),
        };
        let descrip = format!("DicomViewer {} {}", env!("CARGO_PKG_VERSION"), source.series_desc);
        let json = serde_json::to_string(&meta).map_err(|e| e.to_string())?;
        nifti::write(path, &Nii { dims: [nx, ny, nz], pixdim, affine, data: nifti::best_data(data), descrip: descrip.clone(), json: Some(json), datatype_name: String::new(), notes: vec![] })?;
        let label_meta = |kind: &str, labels: Vec<LabelDef>| Meta { format: nifti::FORMAT.into(), version: 1, app_version: env!("CARGO_PKG_VERSION").into(), saved_unix, kind: kind.into(), source: source.clone(), window: None, slices: slices.clone(), labels, files: files.clone(), ..Default::default() };
        let mut parts = vec![format!("영상 {nz}장")];
        if let Some(lab) = brain_lab {
            let j = serde_json::to_string(&label_meta("brain_labels", brain_defs)).map_err(|e| e.to_string())?;
            nifti::write(&brain_path, &Nii { dims: [nx, ny, nz], pixdim, affine, data: NData::U8(lab), descrip: "CT Brain classes".into(), json: Some(j), datatype_name: String::new(), notes: vec![] })?;
            parts.push("뇌 분석 라벨".into());
        }
        if !roi_defs.is_empty() {
            let n = roi_defs.len();
            let j = serde_json::to_string(&label_meta("roi_labels", roi_defs)).map_err(|e| e.to_string())?;
            nifti::write(&roi_path, &Nii { dims: [nx, ny, nz], pixdim, affine, data: NData::U8(roi_lab), descrip: "ROIs".into(), json: Some(j), datatype_name: String::new(), notes: vec![] })?;
            parts.push(format!("ROI 라벨 {n}개"));
        }
        std::fs::write(&json_path, serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        parts.push(format!("주석 {}개", meta.annotations.len()));
        if meta.brain.is_some() {
            parts.push("CT Brain 결과".into());
        }
        audit(&format!("NIfTI 저장,{},", path.display().to_string().replace(',', " ")));
        Ok(format!("NIfTI로 저장했습니다 ({}): {}{}", parts.join(" · "), files.join(", "), if notes.is_empty() { String::new() } else { format!(" — {}", notes.join("; ")) }))
    }

    /// Put back the annotations and hand-placed Evans of NIfTI files the library has just read
    /// (once per file; not when the file's images already carry annotations, e.g. from the
    /// saved ROI file).
    pub(super) fn nifti_restore_new(&mut self) {
        let mut found = Vec::new();
        for r in self.lib.all_series() {
            let Some(s) = self.lib.series(r) else { continue };
            for it in &s.items {
                if let ImgKey::File(p) = &it.key {
                    if nifti::is_nifti(p) && !self.nii_seen.contains(p) {
                        found.push((p.clone(), s.uid.clone()));
                    }
                }
            }
        }
        let mut msgs = Vec::new();
        for (p, uid) in found {
            self.nii_seen.insert(p.clone());
            let Some(meta) = nifti::read_meta(&p) else { continue };
            if meta.kind != "image" {
                continue;
            }
            let key = |k: usize| -> AKey { (ImgKey::File(p.clone()), k as u32) };
            let already = meta.slices.iter().any(|s| !self.annots.list(&key(s.k)).is_empty());
            let mut n = 0;
            if !already {
                let mut by: HashMap<usize, Vec<(Shape, RoiTag)>> = HashMap::new();
                for a in &meta.annotations {
                    if let Some(s) = crate::roi_file::from_s(a.shape.clone()) {
                        by.entry(a.slice).or_default().push((s, crate::roi_file::tag_from_s(&a.tag)));
                        n += 1;
                    }
                }
                // saved Evans lines as plain measurements, visible without running the analysis
                if let Some(b) = &meta.brain {
                    for e in b.evans.iter().filter(|e| e.manual || Some(e.slice) == b.evans_slice) {
                        let p2 = |q: [f32; 2]| Pos2::new(q[0], q[1]);
                        let v = by.entry(e.slice).or_default();
                        v.push((Shape::Line(p2(e.horns[0]), p2(e.horns[1])), RoiTag::default()));
                        v.push((Shape::Line(p2(e.skull[0]), p2(e.skull[1])), RoiTag::default()));
                        let txt = format!("저장본 Evans {:.3}{}{}", e.index, if e.manual { " (수동)" } else { " (자동)" }, e.shift_mm.map(|s| format!(" · 중심선 {s:+.1} mm")).unwrap_or_default());
                        v.push((Shape::Text(Pos2::new(e.skull[0][0].min(e.skull[1][0]), e.horns[0][1].min(e.horns[1][1]) - 14.0), txt), RoiTag::default()));
                        n += 3;
                    }
                }
                for (k, items) in by {
                    self.annots.import(key(k), items);
                }
            }
            // hand-placed Evans: editable again once CT Brain runs on this file
            let mut nm = 0;
            if let Some(b) = &meta.brain {
                for e in b.evans.iter().filter(|e| e.manual) {
                    if self.brain.manual_at(&uid, e.slice).is_none() {
                        let q = |a: [f32; 2]| (a[0], a[1]);
                        let sep = e.septum.map(q).unwrap_or(((e.horns[0][0] + e.horns[1][0]) / 2.0, (e.horns[0][1] + e.horns[1][1]) / 2.0));
                        self.brain.manual.push(brain::ManualEvans { uid: uid.clone(), stack_index: e.slice, p: [q(e.horns[0]), q(e.horns[1]), q(e.skull[0]), q(e.skull[1]), q(e.midline[0]), q(e.midline[1]), sep] });
                        nm += 1;
                    }
                }
                if let (true, Some(k)) = (b.evans_manual, b.evans_slice) {
                    self.brain.manual_rep.entry(uid.clone()).or_insert(k);
                }
            }
            let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            msgs.push(format!("{name}: 주석 {n}개{}", if nm > 0 { format!(", 수동 Evans {nm}장") } else { String::new() }));
        }
        if !msgs.is_empty() {
            self.message = format!("저장해 둔 NIfTI 분석 정보를 불러왔습니다 — {}. 원본과 나란히 보려면 화면 배치 2×1.", msgs.join(" / "));
        }
    }
}
