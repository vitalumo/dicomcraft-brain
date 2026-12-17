use super::*;
use crate::library::Series;
use std::sync::mpsc::{Receiver, TryRecvError};

const PHASE: [&str; 3] = ["CTA 동맥기", "CT 정맥기", "조영 전"];
#[derive(Default)]
pub(super) struct Fusion {
    progress: Arc<std::sync::atomic::AtomicUsize>,
    patient: Option<(String, String)>,
    selected: [String; 3],
    pending: Option<Receiver<Result<Maps, String>>>,
    result: Option<Maps>,
    status: String,
    slice: usize,
    textures: Vec<TextureHandle>,
    enlarged: Option<usize>,
    show_branches: bool,
    signature: Option<(usize, bool, bool, bool)>,
    artery: bool,
    vein: bool,
}

struct Volume {
    files: Vec<(PathBuf, usize)>,
    planes: Vec<(f64, Geom, Vec<i16>)>,
    normal: [f64; 3],
    stride: usize,
    spacing: f64,
}

impl Volume {
    fn read(series: &Series) -> Result<Self, String> {
        let mut frames = Vec::new();
        for item in &series.items {
            for i in 0..item.frames.max(1) as usize {
                let g = item.geoms.get(i).ok_or("프레임별 위치 정보가 없습니다.")?;
                if g.rows < 2 || g.cols < 2 || !(g.row_sp > 0.0 && g.col_sp > 0.0) {
                    return Err("영상 격자가 올바르지 않습니다.".into());
                }
                frames.push((*g, &item.key, i));
            }
        }
        if frames.len() < 3 {
            return Err("각 시리즈에 단면 3장 이상이 필요합니다.".into());
        }
        let first = frames[0].0;
        let normal = first.normal();
        if frames.iter().any(|(g, _, _)| {
            dot(g.normal(), normal) < 0.9999 || g.rows != first.rows || g.cols != first.cols
        }) {
            return Err("서로 다른 단면 방향 또는 크기가 섞인 시리즈입니다.".into());
        }
        frames.sort_by(|a, b| {
            a.0.position_along(normal)
                .total_cmp(&b.0.position_along(normal))
        });
        let mut gaps: Vec<_> = frames
            .windows(2)
            .map(|s| s[1].0.position_along(normal) - s[0].0.position_along(normal))
            .collect();
        if gaps.iter().any(|d| !d.is_finite() || *d < 0.05) {
            return Err("중복 위치 또는 잘못된 단면 위치가 있습니다.".into());
        }
        gaps.sort_by(f64::total_cmp);

        let spacing = gaps[gaps.len() / 2];
        let stride = (first.cols.max(first.rows) as usize).div_ceil(128);
        let mut planes = Vec::new();
        let mut files = Vec::new();
        let mut cached = None;
        for (g, key, index) in frames {
            let ImgKey::File(path) = key else {
                return Err("DICOM 파일을 선택하세요.".into());
            };
            files.push((path.clone(), index));
            if cached.as_ref().map(|(p, _)| p) != Some(path) {
                cached = Some((
                    path.clone(),
                    crate::dicom_load::decode_file(path).map_err(|e| e.to_string())?,
                ));
            }
            let f = cached
                .as_ref()
                .unwrap()
                .1
                .frames
                .get(index)
                .ok_or("프레임 누락")?;
            let Pixels::Mono(pixels) = &f.pixels else {
                return Err("회색조 CT가 필요합니다.".into());
            };
            if f.partial || f.width != g.cols || f.height != g.rows {
                return Err("영상 크기 불일치 또는 불완전한 프레임".into());
            }
            let mut data = Vec::new();
            let width = g.cols as usize;
            for rows in pixels.chunks(width * stride) {
                for x in (0..width).step_by(stride) {
                    let end = (x + stride).min(width);
                    let sum: f32 = rows
                        .chunks_exact(width)
                        .map(|row| row[x..end].iter().sum::<f32>())
                        .sum();
                    data.push((sum / ((end - x) * (rows.len() / width)) as f32).round() as i16);
                }
            }
            planes.push((g.position_along(normal), g, data));
        }
        Ok(Self {
            files,
            planes,
            normal,
            stride,
            spacing,
        })
    }
    fn sample(&self, p: [f64; 3]) -> Option<i16> {
        let z = dot(p, self.normal);
        let k = self.planes.partition_point(|s| s.0 < z);
        let mut k = k.min(self.planes.len() - 1);
        if k > 0 && (self.planes[k - 1].0 - z).abs() < (self.planes[k].0 - z).abs() {
            k -= 1;
        }
        let (loc, g, data) = &self.planes[k];
        if (loc - z).abs() > self.spacing * 0.55 {
            return None;
        }
        let (x, y) = g.to_pixel(p);
        if x < 0.0 || y < 0.0 || x > f64::from(g.cols - 1) || y > f64::from(g.rows - 1) {
            return None;
        }
        let w = (g.cols as usize).div_ceil(self.stride);
        let h = (g.rows as usize).div_ceil(self.stride);
        let ix = (x as usize / self.stride).min(w - 1);
        let iy = (y as usize / self.stride).min(h - 1);
        data.get(iy * w + ix).copied()
    }
}

fn shifted(p: [f64; 3], d: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| p[i] + d[i])
}

// Fit a single patient-space translation with a clipped HU residual on structural samples.
fn register(reference: &Volume, moving: &Volume) -> Result<[f64; 3], String> {
    let mut points = Vec::new();
    let offset = (reference.stride - 1) as f64 * 0.5;
    for (_, g, data) in reference
        .planes
        .iter()
        .step_by((reference.planes.len() / 16).max(1))
    {
        let w = (g.cols as usize).div_ceil(reference.stride);
        for y in (1..data.len() / w).step_by(7) {
            for x in (1..w).step_by(7) {
                let v = data[y * w + x];
                if v > -650 && (v as i32 - data[y * w + x - 1] as i32).abs() > 25 {
                    points.push((
                        g.to_patient(
                            (x * reference.stride) as f64 + offset,
                            (y * reference.stride) as f64 + offset,
                        ),
                        v,
                    ));
                }
            }
        }
    }
    let cost = |d| {
        let mut sum = 0.0;
        let mut n = 0;
        for &(p, v) in &points {
            if let Some(u) = moving.sample(shifted(p, d)) {
                sum += ((i32::from(v) - i32::from(u)).abs().min(180)) as f64;
                n += 1;
            } else {
                sum += 180.0;
            }
        }
        if n < 24 || n * 3 < points.len() {
            f64::INFINITY
        } else {
            sum / points.len() as f64
        }
    };
    let mut best = [0.0; 3];
    let mut score = cost(best);
    for step in [8.0, 4.0, 2.0, 1.0] {
        for start in [best, [0.0; 3]] {
            for x in -1..=1 {
                for y in -1..=1 {
                    for z in -1..=1 {
                        let d = shifted(start, [x as f64 * step, y as f64 * step, z as f64 * step]);
                        let s = cost(d);
                        if s < score {
                            score = s;
                            best = d;
                        }
                    }
                }
            }
        }
    }
    if !score.is_finite() {
        return Err("공통 해부 구조가 부족해 정합할 수 없습니다.".into());
    }
    Ok(best)
}

struct Maps {
    branches: Vec<(usize, u8)>,
    dims: [usize; 3],
    spacing: [f32; 3],
    masks: Vec<Vec<u8>>,
    projections: [Vec<[u8; 2]>; 2],
    shifts: [[f64; 3]; 2],
    sources: [Volume; 3],
}
// The registration grid is small. Only the two bracketing source frames
// per phase are needed to resample a full resolution slice.
#[derive(Default)]
struct Reader {
    recent: std::collections::VecDeque<(PathBuf, Image)>,
}
impl Reader {
    fn prepare(&mut self, volume: &Volume, k: usize) -> Result<(), String> {
        if volume.files.is_empty() {
            return Ok(());
        }
        let path = &volume.files[k].0;
        if let Some(pos) = self.recent.iter().position(|(p, _)| p == path) {
            let entry = self.recent.remove(pos).unwrap();
            self.recent.push_front(entry);
        } else {
            if self.recent.len() == 2 {
                self.recent.pop_back();
            }
            self.recent
                .push_front((path.clone(), crate::dicom_load::decode_file(path)?));
        }
        Ok(())
    }
    fn pixels(&self, vol: &Volume, k: usize) -> Result<Vec<i16>, String> {
        if vol.files.is_empty() {
            return Ok(vol.planes[k].2.clone());
        }
        let (path, index) = &vol.files[k];
        let frame = self
            .recent
            .iter()
            .find(|(p, _)| p == path)
            .and_then(|(_, img)| img.frames.get(*index))
            .ok_or("CT frame missing")?;
        let g = vol.planes[k].1;
        if frame.partial || frame.width != g.cols || frame.height != g.rows {
            return Err("CT frame changed".into());
        }
        let Pixels::Mono(px) = &frame.pixels else {
            return Err("Monochrome CT required".into());
        };
        Ok(px.iter().map(|v| v.round() as i16).collect())
    }
}

fn aligned_slice(
    vol: &Volume,
    reader: &mut Reader,
    g: Geom,
    shift: [f64; 3],
) -> Result<Vec<i16>, String> {
    let z = g.position_along(vol.normal) + dot(shift, vol.normal);
    let k = vol.planes.partition_point(|s| s.0 < z);
    let lo = k.saturating_sub(1);
    let hi = k.min(vol.planes.len() - 1);
    let size = g.rows as usize * g.cols as usize;
    let mut result = vec![i16::MIN; size];
    let z0 = vol.planes[lo].0;
    let z1 = vol.planes[hi].0;
    if (z - z0).abs().min((z - z1).abs()) > vol.spacing * 0.55 {
        return Ok(result);
    }
    let weight = if hi == lo {
        0.0
    } else {
        ((z - z0) / (z1 - z0)) as f32
    };
    let mut planes = Vec::new();
    for index in lo..=hi {
        reader.prepare(vol, index)?;
        let src = vol.planes[index].1;
        let data = reader.pixels(vol, index)?;
        let at = |x, y| src.to_pixel(shifted(g.to_patient(x, y), shift));
        let (x0, y0) = at(0., 0.);
        let (xx, yx) = at(1., 0.);
        let (xy, yy) = at(0., 1.);
        let w = src.cols as usize;
        let h = src.rows as usize;
        planes.push(move |x: f64, y: f64| -> Option<f32> {
            let u = x0 + x * (xx - x0) + y * (xy - x0);
            let v = y0 + x * (yx - y0) + y * (yy - y0);
            if u < -0.0001 || v < -0.0001 || u > w as f64 - 0.9999 || v > h as f64 - 0.9999 {
                return None;
            }
            let a = (u as usize).min(w - 2);
            let b = (v as usize).min(h - 2);
            let dx = (u - a as f64) as f32;
            let dy = (v - b as f64) as f32;
            let row = |i: usize| data[i] as f32 * (1. - dx) + data[i + 1] as f32 * dx;
            Some(row(b * w + a) * (1. - dy) + row((b + 1) * w + a) * dy)
        });
    }
    for (i, out) in result.iter_mut().enumerate() {
        let x = (i % g.cols as usize) as f64;
        let y = (i / g.cols as usize) as f64;
        if let Some(v) = planes[0](x, y) {
            if weight < 0.00001 {
                *out = v.round() as i16;
            } else if let Some(next) = planes[1](x, y) {
                *out = (v * (1. - weight) + next * weight).round() as i16;
            }
        }
    }
    Ok(result)
}

impl Maps {
    fn slice_data(&self, z: usize, readers: &mut [Reader; 3]) -> Result<[Vec<i16>; 3], String> {
        let [a, v, p] = &self.sources;
        readers[0].prepare(a, z)?;
        let g = a.planes[z].1;
        Ok([
            readers[0].pixels(a, z)?,
            aligned_slice(v, &mut readers[1], g, self.shifts[0])?,
            aligned_slice(p, &mut readers[2], g, self.shifts[1])?,
        ])
    }
    fn mask(&self, z: usize) -> Vec<u8> {
        use std::io::Read;
        let mut out = vec![0; self.dims[0] * self.dims[1]];
        flate2::read::DeflateDecoder::new(&self.masks[z][..])
            .read_exact(&mut out)
            .expect("internal mask");
        out
    }
}

fn analyze(
    series: [Series; 3],
    progress: &Arc<std::sync::atomic::AtomicUsize>,
) -> Result<Maps, String> {
    let [a, v, p] = series;
    let sources = [Volume::read(&a)?, Volume::read(&v)?, Volume::read(&p)?];
    fuse_volumes(sources, Some(progress))
}
fn fuse_volumes(
    mut sources: [Volume; 3],
    progress: Option<&Arc<std::sync::atomic::AtomicUsize>>,
) -> Result<Maps, String> {
    use std::io::Write;
    let [a, v, pre] = &sources;
    if [v, pre]
        .iter()
        .any(|s| dot(a.normal, s.normal).abs() < 0.999999)
    {
        return Err("세 시리즈의 단면이 평행해야 합니다.".into());
    }
    let shifts = [register(a, v)?, register(a, pre)?];
    let g = a.planes[0].1;
    let (w, h, d) = (g.cols as usize, g.rows as usize, a.planes.len());
    let spacing = [g.col_sp as f32, g.row_sp as f32, a.spacing as f32];
    for source in &mut sources {
        if !source.files.is_empty() {
            for plane in &mut source.planes {
                plane.2 = Vec::new();
            }
        }
    }
    let mut maps = Maps {
        sources,
        dims: [w, h, d],
        spacing,
        shifts,
        branches: Vec::new(),
        masks: Vec::new(),
        projections: [vec![[0; 2]; w * d], vec![[0; 2]; h * d]],
    };
    let mut readers = Default::default();
    let mut covered = false;
    let mut pair = vec![0; 2 * w * h];
    let mut window = std::collections::VecDeque::new();
    for z in 0..d {
        if let Some(progress) = progress {
            if Arc::strong_count(progress) == 1 {
                return Err("분석 취소".into());
            }
            progress.store(1 + z * 99 / d, std::sync::atomic::Ordering::Relaxed);
        }
        let [arterial, venous, base] = maps.slice_data(z, &mut readers)?;
        let mut raw = vec![0; w * h];
        for i in 0..w * h {
            if venous[i] == i16::MIN || base[i] == i16::MIN {
                continue;
            }
            covered = true;
            let (a, v, p) = (arterial[i] as i32, venous[i] as i32, base[i] as i32);
            if !(-100..=180).contains(&p) || a.max(v) > 700 || a.max(v) < 105 {
                continue;
            }
            raw[i] = if a - p >= 70 && a - v >= 25 {
                1
            } else if v - p >= 70 && v - a >= 25 {
                2
            } else {
                0
            };
        }
        // Keep three native slices so isolated phase differences do not dominate the MIP.
        window.push_back((raw, arterial, venous, base));
        if z == 0 {
            continue;
        }
        let last = if z + 1 == d { z } else { z - 1 };
        for z in z - 1..=last {
            if z + 1 == d && window.len() == 3 {
                window.pop_front();
            }
            let mid = if z == 0 { 0 } else { 1 };
            let (raw, arterial, venous, base) = &window[mid];
            let mask = &mut pair[w * h..];
            mask.fill(0);
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let i = y * w + x;
                    let c = raw[i];
                    if c == 0 {
                        continue;
                    }
                    let support = [i - w, i, i + w]
                        .iter()
                        .map(|&j| raw[j - 1..=j + 1].iter().filter(|&&v| v == c).count())
                        .sum::<usize>();
                    if support < 5 {
                        continue;
                    }
                    let mut adjacent = false;
                    for (k, (other, _, _, _)) in window.iter().enumerate() {
                        if k == mid {
                            continue;
                        }
                        let matching = [i - w, i, i + w]
                            .iter()
                            .map(|&j| other[j - 1..=j + 1].iter().filter(|&&v| v == c).count())
                            .sum::<usize>();
                        if matching >= 3 {
                            adjacent = true;
                            break;
                        }
                    }
                    if !adjacent {
                        continue;
                    }
                    if [i - w, i, i + w]
                        .iter()
                        .any(|&j| base[j - 1..=j + 1].iter().any(|&hu| hu > 260))
                    {
                        continue;
                    }
                    mask[i] = c;
                    let channel = c as usize - 1;
                    let hu = if c == 1 { arterial[i] } else { venous[i] };
                    let strength = ((hu as i32 - base[i] as i32) / 2).clamp(1, 255) as u8;
                    for (axis, ix) in [(0, (d - 1 - z) * w + x), (1, (d - 1 - z) * h + y)] {
                        let peak = &mut maps.projections[axis][ix][channel];
                        *peak = (*peak).max(strength);
                    }
                }
            }
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(mask).map_err(|e| e.to_string())?;
            maps.masks
                .push(encoder.finish().map_err(|e| e.to_string())?);
            if z > 0 {
                maps.branches.extend(
                    branch_sites(&pair, [w, h, 2])
                        .into_iter()
                        .map(|(i, c)| (i + (z - 1) * w * h, c)),
                );
            }
            pair.copy_within(w * h.., 0);
        }
        if window.len() == 3 {
            window.pop_front();
        }
    }
    if !covered {
        return Err("세 시리즈에 공통으로 포함된 단면이 없습니다.".into());
    }
    Ok(maps)
}
// Track 4-connected cross-sections between adjacent slices. A split or merge
// requires overlap with two distinct sections of the same phase class.
fn branch_sites(classes: &[u8], [w, h, d]: [usize; 3]) -> Vec<(usize, u8)> {
    let mut sites = Vec::new();
    let mut prev = vec![0usize; w * h];
    let mut previous_centers = Vec::new();
    for z in 0..d {
        let plane = &classes[z * w * h..(z + 1) * w * h];
        let mut labels = vec![0usize; w * h];
        let mut centers = Vec::new();
        let mut outgoing = vec![0usize; previous_centers.len()];
        for seed in 0..plane.len() {
            if plane[seed] == 0 || labels[seed] != 0 {
                continue;
            }
            let id = centers.len() + 1;
            let mut queue = vec![seed];
            labels[seed] = id;
            let mut head = 0;
            let mut links = std::collections::HashMap::<usize, usize>::new();
            while head < queue.len() {
                let i = queue[head];
                head += 1;
                if prev[i] > 0 && z > 0 && classes[(z - 1) * w * h + i] == plane[seed] {
                    *links.entry(prev[i] - 1).or_default() += 1;
                }
                for next in [
                    (i % w > 0).then(|| i - 1),
                    (i % w + 1 < w).then(|| i + 1),
                    (i >= w).then(|| i - w),
                    (i + w < plane.len()).then(|| i + w),
                ]
                .into_iter()
                .flatten()
                {
                    if labels[next] == 0 && plane[next] == plane[seed] {
                        labels[next] = id;
                        queue.push(next);
                    }
                }
            }
            let x = queue.iter().map(|i| i % w).sum::<usize>() / queue.len();
            let y = queue.iter().map(|i| i / w).sum::<usize>() / queue.len();
            let center = *queue
                .iter()
                .min_by_key(|&&i| (i % w).abs_diff(x).pow(2) + (i / w).abs_diff(y).pow(2))
                .unwrap();
            let site = (z * w * h + center, plane[seed]);
            centers.push(site);
            links.retain(|_, area| *area >= 2);
            if links.len() >= 2 {
                sites.push(site);
            }
            for index in links.keys() {
                outgoing[*index] += 1;
            }
        }
        for (i, count) in outgoing.into_iter().enumerate() {
            if count >= 2 {
                sites.push(previous_centers[i]);
            }
        }
        prev = labels;
        previous_centers = centers;
    }
    sites
}
impl Fusion {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

impl ViewerApp {
    pub(super) fn fusion_controls(&mut self, ui: &mut egui::Ui) {
        let active = self.views[self.active]
            .series_uid
            .as_deref()
            .and_then(|u| self.find_series(u));
        let Some(r) = active else {
            self.fusion = Fusion::default();
            ui.label("환자의 CT 시리즈를 여세요.");
            return;
        };
        let Some(patient) = self.lib.patient(r) else {
            return;
        };
        if patient.id.trim().is_empty() || patient.id.starts_with('(') {
            self.fusion = Fusion::default();
            ui.label("환자 ID를 확인할 수 없습니다.");
            return;
        }
        let identity = Some((patient.id.clone(), patient.birth.clone()));
        if self.lib.scanning > 0 {
            ui.label("시리즈 목록을 읽고 있습니다.");
            return;
        }
        let options: Vec<_> = self
            .lib
            .all_series()
            .into_iter()
            .filter(|s| s.patient == r.patient)
            .filter_map(|s| {
                self.lib.series(s).filter(|v| v.modality == "CT").map(|v| {
                    (
                        s,
                        v.uid.clone(),
                        format!(
                            "{} · {}",
                            self.lib.study(s).map_or("", |st| st.date.as_str()),
                            v.desc
                        ),
                        v.desc.to_lowercase(),
                    )
                })
            })
            .collect();
        let new_patient = self.fusion.patient != identity;
        if new_patient {
            self.fusion = Fusion {
                patient: identity,
                artery: true,
                vein: true,
                ..Default::default()
            };
            for (i, terms) in [
                &["arterial", "cta", "artery", "angio"][..],
                &["venogram", "venous", "veno", "ctv"][..],
                &[
                    "pre",
                    "noncontrast",
                    "non-contrast",
                    "unenhanced",
                    "조영 전",
                ][..],
            ]
            .iter()
            .enumerate()
            {
                let mut candidates = options.iter().filter(|(s, _, _, desc)| {
                    s.study == r.study && terms.iter().any(|t| desc.contains(t))
                });
                if let Some((_, uid, _, _)) = candidates.next() {
                    if candidates.next().is_none() {
                        self.fusion.selected[i] = uid.clone();
                    }
                }
            }
        }
        let auto = new_patient
            && self.lib.scanning == 0
            && self.fusion.selected.iter().all(|u| !u.is_empty());
        let before = self.fusion.selected.clone();
        ui.vertical(|ui| {
            ui.add_enabled_ui(self.fusion.pending.is_none(), |ui| {
                ui.horizontal(|ui| {
                    for (i, label) in PHASE.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.label(*label);
                            let current = options
                                .iter()
                                .find(|s| s.1 == self.fusion.selected[i])
                                .map_or("선택", |s| s.2.as_str());
                            egui::ComboBox::from_id_salt(("phase", i))
                                .width(155.0)
                                .selected_text(current)
                                .show_ui(ui, |ui| {
                                    for (_, uid, title, _) in &options {
                                        ui.selectable_value(
                                            &mut self.fusion.selected[i],
                                            uid.clone(),
                                            title,
                                        );
                                    }
                                });
                        });
                    }
                })
            });
            if before != self.fusion.selected {
                self.fusion.pending = None;
                self.fusion.result = None;
                self.fusion.textures.clear();
                self.fusion.status.clear();
            }
            if ui
                .add_enabled(
                    self.fusion.pending.is_none(),
                    egui::Button::new("자동 정합 및 혈관 분석"),
                )
                .clicked()
                || auto
            {
                let selected = &self.fusion.selected;
                let inputs: Vec<_> = selected
                    .iter()
                    .filter_map(|u| {
                        options
                            .iter()
                            .find(|s| s.1 == *u)
                            .and_then(|s| self.lib.series(s.0))
                            .cloned()
                    })
                    .collect();
                if inputs.len() != 3
                    || selected[0] == selected[1]
                    || selected[1] == selected[2]
                    || selected[0] == selected[2]
                {
                    self.fusion.status = "서로 다른 세 시리즈를 선택하세요.".into();
                    return;
                }
                let frame = inputs[0].frame_of_ref();
                if frame.is_empty()
                    || inputs
                        .iter()
                        .any(|s| s.items.iter().any(|i| *i.frame_of_ref != *frame))
                {
                    self.fusion.status = "공통 DICOM Frame of Reference가 필요합니다.".into();
                    return;
                }
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                let series = inputs.try_into().ok().unwrap();
                self.fusion.progress = Default::default();
                let progress = self.fusion.progress.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(analyze(series, &progress));
                    ctx.request_repaint();
                });
                self.fusion.enlarged = None;
                self.fusion.textures.clear();
                self.fusion.pending = Some(rx);
                self.fusion.result = None;
                self.fusion.signature = None;
                self.fusion.status = "영상 읽기 및 3차원 평행이동 정합 중…".into();
            }
        });
    }

    pub(super) fn fusion_view(&mut self, ui: &mut egui::Ui) {
        let current = self.views[self.active]
            .series_uid
            .as_deref()
            .and_then(|u| self.find_series(u))
            .and_then(|r| self.lib.patient(r))
            .map(|p| (p.id.clone(), p.birth.clone()));
        if current != self.fusion.patient {
            self.fusion = Fusion::default();
        }
        let f = &mut self.fusion;
        if let Some(rx) = &f.pending {
            match rx.try_recv() {
                Ok(Ok(m)) => {
                    f.slice = m.dims[2] / 2;
                    f.result = Some(m);
                    f.signature = None;
                    f.status.clear();
                    f.pending = None;
                }
                Ok(Err(e)) => {
                    f.status = e;
                    f.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    f.status = "분석 작업이 중단되었습니다.".into();
                    f.pending = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if f.pending.is_some() {
            let percent = f.progress.load(std::sync::atomic::Ordering::Relaxed);
            if percent > 0 {
                ui.add(
                    egui::ProgressBar::new(percent as f32 / 100.)
                        .show_percentage()
                        .text("원본 단면 유합"),
                );
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(300));
        }
        if !f.status.is_empty() {
            ui.label(&f.status);
        }
        let Some(m) = &f.result else {
            ui.label("동맥기·정맥기·조영 전 CT를 지정한 뒤 분석을 실행하세요.");
            return;
        };
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let wheel = ui.input(|input| input.raw_scroll_delta.y);
            if wheel != 0.0 {
                f.slice = f
                    .slice
                    .saturating_add_signed(wheel.signum() as isize)
                    .min(m.dims[2] - 1);
            }
        }
        ui.horizontal(|ui| {
            ui.label("더블클릭 확대·복귀");
            ui.checkbox(&mut f.show_branches, "분기·합류");
            ui.add(egui::Slider::new(&mut f.slice, 0..=m.dims[2] - 1).text("단면"));
            ui.checkbox(&mut f.artery, "빨강 · 동맥 후보");
            ui.checkbox(&mut f.vein, "파랑 · 정맥 후보");
        });
        ui.label(format!(
            "정합 이동량 (LPS mm)   정맥기 {:.1?}   조영 전 {:.1?}",
            m.shifts[0], m.shifts[1]
        ));
        ui.label("탐색용 후보 · 조영 전 −100~180 HU, 조영 증가 ≥70 HU, 시기 차이 ≥25 HU, 3×3 내 5픽셀 이상과 인접 단면 연속성 적용. 105~700 HU 범위에서 고밀도 경계 제외. 노랑은 인접 단면의 분리·합류 후보입니다.");
        let [w, h, d] = m.dims;
        let sig = (f.slice, f.artery, f.vein, f.show_branches);
        if f.signature != Some(sig) {
            let paint = |c| match c {
                1 if f.artery => Some(Color32::from_rgb(255, 75, 52)),
                2 if f.vein => Some(Color32::from_rgb(55, 152, 255)),
                _ => None,
            };
            let gray = |v: i16| {
                Color32::from_gray(((f32::from(v) + 100.0) * 255.0 / 550.0).clamp(0.0, 255.0) as u8)
            };
            let mask = m.mask(f.slice);
            let channels = match m.slice_data(f.slice, &mut Default::default()) {
                Ok(data) => data,
                Err(e) => {
                    ui.label(e);
                    return;
                }
            };
            let mut images = Vec::new();
            for channel in 0..4 {
                let pixels = (0..w * h)
                    .map(|i| {
                        if channel == 3 {
                            paint(mask[i]).unwrap_or(gray(channels[0][i]))
                        } else {
                            gray(channels[channel][i])
                        }
                    })
                    .collect();
                images.push(ColorImage {
                    size: [w, h],
                    pixels,
                });
            }
            for side in [false, true] {
                let cols = if side { h } else { w };
                let mut img = ColorImage::new([cols, d], Color32::BLACK);
                for (pixel, &[a, v]) in img.pixels.iter_mut().zip(&m.projections[side as usize]) {
                    let a = if f.artery { a } else { 0 };
                    let v = if f.vein { v } else { 0 };
                    let intensity =
                        |value: u8| ((value as f32 / 145.).powf(0.82) * 255.).min(255.) as u8;
                    let (r, b) = (intensity(a), intensity(v));
                    *pixel = Color32::from_rgb(
                        r.saturating_add(b / 6),
                        r / 4 + b / 2,
                        b.saturating_add(r / 6),
                    );
                }
                images.push(img);
            }
            for &(i, c) in &m.branches {
                if !f.show_branches || paint(c).is_none() {
                    continue;
                }
                let (x, y, z) = (i % w, i / w % h, i / (w * h));
                for (panel, col, row) in [(3, x, y), (4, x, d - 1 - z), (5, y, d - 1 - z)] {
                    if panel == 3 && z != f.slice {
                        continue;
                    }
                    let image = &mut images[panel];
                    let [width, height] = image.size;
                    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        if let (Some(a), Some(b)) =
                            (col.checked_add_signed(dx), row.checked_add_signed(dy))
                        {
                            if a < width && b < height {
                                image.pixels[b * width + a] = Color32::GOLD;
                            }
                        }
                    }
                }
            }
            f.textures = images
                .into_iter()
                .enumerate()
                .map(|(i, img)| {
                    ui.ctx()
                        .load_texture(format!("phase-fusion-{i}"), img, TextureOptions::LINEAR)
                })
                .collect();
            f.signature = Some(sig);
        }
        let full = ui.available_rect_before_wrap();
        let cell = Vec2::new(full.width() / 3.0, full.height() / 2.0);
        for (i, title) in [
            "CTA 동맥기",
            "정합된 정맥기",
            "정합된 조영 전",
            "동정맥 후보 단면",
            "혈관 주행 · 영상 세로축 투영",
            "혈관 주행 · 영상 가로축 투영",
        ]
        .iter()
        .enumerate()
        {
            if f.enlarged.is_some_and(|id| id != i) {
                continue;
            }
            let rect = if f.enlarged.is_some() {
                full.shrink(3.0)
            } else {
                Rect::from_min_size(
                    full.min + Vec2::new((i % 3) as f32 * cell.x, (i / 3) as f32 * cell.y),
                    cell,
                )
                .shrink(3.0)
            };
            if ui
                .interact(rect, ui.id().with(("fusion-panel", i)), Sense::click())
                .double_clicked()
            {
                f.enlarged = if f.enlarged.is_some() { None } else { Some(i) };
                ui.ctx().request_repaint();
            }
            let extent = match i {
                4 => [w as f32 * m.spacing[0], d as f32 * m.spacing[2]],
                5 => [h as f32 * m.spacing[1], d as f32 * m.spacing[2]],
                _ => [w as f32 * m.spacing[0], h as f32 * m.spacing[1]],
            };
            let size = Vec2::new(extent[0], extent[1]);
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            ui.painter().image(
                f.textures[i].id(),
                Rect::from_center_size(rect.center(), size * scale),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            ui.painter().text(
                rect.min,
                Align2::LEFT_TOP,
                *title,
                FontId::proportional(14.0),
                Color32::WHITE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_phases_align_and_separate_two_vessels() {
        let make = |phase, offset: f64| {
            let planes = (0..12)
                .map(|z| {
                    let g = Geom {
                        ipp: [offset, 0.0, z as f64],
                        row: [1., 0., 0.],
                        col: [0., 1., 0.],
                        col_sp: 1.,
                        row_sp: 1.,
                        cols: 64,
                        rows: 64,
                    };
                    let values = (0u64..4096)
                        .map(|i| {
                            let (x, y) = (i % 64, i / 64);
                            if (20..24).contains(&x) && (24..29).contains(&y) {
                                [350, 130, 40][phase]
                            } else if (40..45).contains(&x) && (24..29).contains(&y) {
                                [100, 300, 40][phase]
                            } else {
                                (((x * 73856093_u64 ^ y * 19349663 ^ z * 83492791) % 299) as i16)
                                    - 40
                            }
                        })
                        .collect();
                    (z as f64, g, values)
                })
                .collect();
            Volume {
                files: Vec::new(),
                planes,
                normal: [0., 0., 1.],
                stride: 1,
                spacing: 1.,
            }
        };
        let maps = fuse_volumes([make(0, 0.), make(1, 2.), make(2, -2.)], None).unwrap();
        assert_eq!(maps.shifts, [[2., 0., 0.], [-2., 0., 0.]]);
        assert_eq!(maps.mask(6)[26 * 64 + 22], 1);
        assert_eq!(maps.mask(6)[26 * 64 + 42], 2);
        assert_eq!(maps.mask(6)[26 * 64 + 32], 0);
    }
    #[test]
    fn split_requires_overlapping_sections_of_same_phase() {
        let mut voxels = vec![0; 7 * 3 * 2];
        for x in 1..6 {
            voxels[7 + x] = 1;
        }
        for x in [1, 2, 4, 5] {
            voxels[21 + 7 + x] = 1;
        }
        assert_eq!(branch_sites(&voxels, [7, 3, 2]), vec![(10, 1)]);
        voxels[21 + 7 + 4] = 2;
        voxels[21 + 7 + 5] = 2;
        assert!(branch_sites(&voxels, [7, 3, 2]).is_empty());
    }
}
