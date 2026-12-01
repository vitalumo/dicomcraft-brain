//! 3-D view of chosen tissues of a CT series (analysis module).
//!
//! Memory use is kept small on purpose: the volume is never held. The series is walked slice by
//! slice with only three reduced slices in memory, and just the *surface* voxels of the chosen
//! tissue classes are kept — 10 bytes each (position in 0.1 mm as i16 × 3, normal as i8 × 3, class).
//! The picture is drawn by a small software renderer (rotate, depth buffer, shaded splats) into a
//! texture that is redrawn only when the view changes.

use super::*;
use crate::tissue::{HuBreaks, Tissue, NCLASS};

/// Never keep more surface points than this (30 MB); the sampling step is raised instead.
const MAX_POINTS: usize = 3_000_000;

pub(super) struct Cloud {
    /// patient coordinates relative to the cloud centre, 0.1 mm
    pos: Vec<[i16; 3]>,
    nrm: Vec<[i8; 3]>,
    cls: Vec<u8>,
    radius_mm: f32,
    /// distance between neighbouring samples, mm (splat size)
    step_mm: f32,
    pub counts: [usize; NCLASS],
}

impl Cloud {
    pub fn len(&self) -> usize {
        self.pos.len()
    }
    pub fn bytes(&self) -> usize {
        self.pos.len() * 10
    }
}

/// One slice reduced by the sampling stride, classified.
struct Slab {
    hu: Vec<f32>,
    on: Vec<bool>,
    cls: Vec<u8>,
    geom: Option<Geom>,
}

struct VolJob {
    keys: Vec<AKey>,
    geoms: Vec<Option<Geom>>,
    spacing: (f64, f64, f64),
    stride: usize,
    dims: (usize, usize),
    next_i: usize,
    prev: Option<Slab>,
    cur: Option<Slab>,
    next: Option<Slab>,
    pos: Vec<[f32; 3]>,
    nrm: Vec<[i8; 3]>,
    cls: Vec<u8>,
    waited: u32,
}

pub(super) struct Vol3d {
    pub open: bool,
    pub sel: [bool; NCLASS],
    /// 0 fast, 1 normal, 2 fine
    pub quality: u8,
    /// keep only the body (the largest connected non-air region of each slice): drops the couch
    pub body_only: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    cloud: Option<Cloud>,
    job: Option<VolJob>,
    tex: Option<TextureHandle>,
    tex_sig: u64,
    cloud_no: u64,
    /// what the cloud (or the running job) was made from
    built: Option<(String, [bool; NCLASS], u8, [u64; 6])>,
    title: String,
    note: String,
}

impl Default for Vol3d {
    fn default() -> Self {
        let mut sel = [false; NCLASS];
        sel[Tissue::Bone as usize] = true;
        Vol3d { open: false, sel, quality: 1, body_only: true, yaw: 0.5, pitch: -0.25, zoom: 1.0, cloud: None, job: None, tex: None, tex_sig: 0, cloud_no: 0, built: None, title: String::new(), note: String::new() }
    }
}

impl Vol3d {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.job.as_ref().map(|j| (j.next_i, j.keys.len()))
    }
}

fn hu_bits(h: &HuBreaks) -> [u64; 6] {
    [h.air_fat, h.fat_fluid, h.fluid_muscle, h.muscle_disc, h.disc_bone, h.bone_metal].map(|x| x.to_bits())
}

/// The largest 4-connected region of `tissue` pixels (the patient's body in a CT slice; the couch
/// and anything else separated from it by air is left out).
fn largest_region(tissue: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut label = vec![0u32; w * h];
    let (mut best, mut best_n, mut next) = (0u32, 0usize, 0u32);
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !tissue[start] || label[start] != 0 {
            continue;
        }
        next += 1;
        let mut n = 0;
        stack.push(start);
        label[start] = next;
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = (i % w, i / w);
            for j in [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
                if tissue[j] && label[j] == 0 {
                    label[j] = next;
                    stack.push(j);
                }
            }
        }
        if n > best_n {
            best_n = n;
            best = next;
        }
    }
    label.iter().map(|l| *l == best && best != 0).collect()
}

/// Surface voxels of the selected classes in slab `cur` (its neighbours above and below may be
/// missing at the ends of the stack: the surface is closed there).
#[allow(clippy::too_many_arguments)]
fn surface_of(
    cur: &Slab,
    prev: Option<&Slab>,
    next: Option<&Slab>,
    (w, h): (usize, usize),
    stride: usize,
    spacing: (f64, f64, f64),
    k: usize,
    pos: &mut Vec<[f32; 3]>,
    nrm: &mut Vec<[i8; 3]>,
    cls: &mut Vec<u8>,
) {
    let (sx, sy, sz) = (spacing.0 * stride as f64, spacing.1 * stride as f64, spacing.2);
    // image axes in patient space (identity axes when the files carry no geometry)
    let (row, col, nor) = match &cur.geom {
        Some(g) => (g.row, g.col, g.normal()),
        None => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    };
    let at = |s: &Slab, x: usize, y: usize| s.hu[y * w + x];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !cur.on[i] {
                continue;
            }
            let inside = x > 0
                && x + 1 < w
                && y > 0
                && y + 1 < h
                && cur.on[i - 1]
                && cur.on[i + 1]
                && cur.on[i - w]
                && cur.on[i + w]
                && prev.map(|s| s.on[i]).unwrap_or(false)
                && next.map(|s| s.on[i]).unwrap_or(false);
            if inside {
                continue;
            }
            // density gradient (per mm) → outward normal = towards lower density
            let (x0, x1, y0, y1) = (x.saturating_sub(1), (x + 1).min(w - 1), y.saturating_sub(1), (y + 1).min(h - 1));
            let gx = (at(cur, x1, y) - at(cur, x0, y)) as f64 / ((x1 - x0).max(1) as f64 * sx);
            let gy = (at(cur, x, y1) - at(cur, x, y0)) as f64 / ((y1 - y0).max(1) as f64 * sy);
            let gz = match (prev, next) {
                (Some(p), Some(n)) => (n.hu[i] - p.hu[i]) as f64 / (2.0 * sz),
                (Some(p), None) => (cur.hu[i] - p.hu[i]) as f64 / sz,
                (None, Some(n)) => (n.hu[i] - cur.hu[i]) as f64 / sz,
                (None, None) => 0.0,
            };
            let mut n = [0.0f64; 3];
            for a in 0..3 {
                n[a] = -(gx * row[a] + gy * col[a] + gz * nor[a]);
            }
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let n8 = if len > 1e-9 { [(n[0] / len * 127.0) as i8, (n[1] / len * 127.0) as i8, (n[2] / len * 127.0) as i8] } else { [0, 0, 127] };
            let p = match &cur.geom {
                Some(g) => g.to_patient((x * stride) as f64, (y * stride) as f64),
                None => [x as f64 * sx, y as f64 * sy, k as f64 * sz],
            };
            pos.push([p[0] as f32, p[1] as f32, p[2] as f32]);
            nrm.push(n8);
            cls.push(cur.cls[i]);
        }
    }
}

/// Centre the points and pack them.
pub(super) fn pack(pos: Vec<[f32; 3]>, nrm: Vec<[i8; 3]>, cls: Vec<u8>, step_mm: f32) -> Cloud {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &pos {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a]);
        }
    }
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let mut radius = 1.0f32;
    let mut counts = [0usize; NCLASS];
    let packed: Vec<[i16; 3]> = pos
        .iter()
        .map(|p| {
            let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
            radius = radius.max((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt());
            d.map(|v| (v * 10.0).clamp(-32760.0, 32760.0) as i16)
        })
        .collect();
    for c in &cls {
        counts[(*c as usize).min(NCLASS - 1)] += 1;
    }
    Cloud { pos: packed, nrm, cls, radius_mm: radius, step_mm, counts }
}

/// Software renderer: rotate about the body's long axis (`yaw`) and tilt (`pitch`), orthographic
/// projection, depth buffer, splats shaded by the surface normal. `lod` > 1 draws every lod-th point.
pub(super) fn render_cloud(c: &Cloud, yaw: f32, pitch: f32, zoom: f32, size: usize, lod: usize) -> ColorImage {
    let n = size * size;
    let mut rgb = vec![Color32::from_rgb(12, 14, 18); n];
    let mut zbuf = vec![f32::MAX; n];
    let scale = size as f32 * 0.46 / c.radius_mm.max(1.0) * zoom;
    let (cy_, sy_) = (yaw.cos(), yaw.sin());
    let (cp, sp) = (pitch.cos(), pitch.sin());
    // patient x = left, y = posterior, z = head. View from the front: screen x = +x, up = +z, depth = y.
    let rot = |v: [f32; 3]| -> [f32; 3] {
        let (x1, y1) = (v[0] * cy_ - v[1] * sy_, v[0] * sy_ + v[1] * cy_);
        [x1, y1 * cp - v[2] * sp, y1 * sp + v[2] * cp]
    };
    let light = {
        let l = [0.35f32, -0.80, 0.48];
        let len = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
        [l[0] / len, l[1] / len, l[2] / len]
    };
    let half = size as f32 / 2.0;
    let splat = ((c.step_mm * scale * lod as f32).ceil() as i32).clamp(1, 5);
    let colors: Vec<Color32> = crate::tissue::ALL.iter().map(|t| t.color()).collect();
    let lod = lod.max(1);
    let mut i = 0;
    while i < c.pos.len() {
        let p = c.pos[i];
        let r = rot([p[0] as f32 * 0.1, p[1] as f32 * 0.1, p[2] as f32 * 0.1]);
        let (px, py) = ((half + r[0] * scale) as i32, (half - r[2] * scale) as i32);
        if px >= 0 && py >= 0 && (px as usize) < size && (py as usize) < size {
            let nn = c.nrm[i];
            let nr = rot([nn[0] as f32 / 127.0, nn[1] as f32 / 127.0, nn[2] as f32 / 127.0]);
            let d = (nr[0] * light[0] + nr[1] * light[1] + nr[2] * light[2]).abs();
            let shade = 0.22 + 0.78 * d;
            let k = colors[(c.cls[i] as usize).min(colors.len() - 1)];
            let col = Color32::from_rgb((k.r() as f32 * shade) as u8, (k.g() as f32 * shade) as u8, (k.b() as f32 * shade) as u8);
            for dy in 0..splat {
                for dx in 0..splat {
                    let (qx, qy) = (px + dx, py + dy);
                    if (qx as usize) < size && (qy as usize) < size {
                        let j = qy as usize * size + qx as usize;
                        if r[1] < zbuf[j] {
                            zbuf[j] = r[1];
                            rgb[j] = col;
                        }
                    }
                }
            }
        }
        i += lod;
    }
    ColorImage { size: [size, size], pixels: rgb }
}

impl ViewerApp {
    /// Open the 3-D window on the CT series of pane `vi` (builds the surface in the background).
    pub(super) fn vol3d_open(&mut self, vi: usize) {
        let v = &self.views[vi];
        if !(v.kind == MapKind::Ct || v.modality == "CT") {
            self.message = "3D 보기는 CT 시리즈에서 쓸 수 있습니다. CT 창을 선택한 뒤 누르세요.".into();
            return;
        }
        self.vol3d.open = true;
        self.vol3d_start(vi);
    }

    fn vol3d_start(&mut self, vi: usize) {
        let v = &self.views[vi];
        let Some(uid) = v.series_uid.clone() else { return };
        let cur = v.geoms.get(v.index).copied().flatten();
        // the images facing the same way as the one shown, in order along the stack
        let mut order: Vec<usize> = (0..v.stack.len())
            .filter(|i| match (cur, v.geoms.get(*i).copied().flatten()) {
                (Some(c), Some(g)) => g.parallel_to(&c) && g.rows == c.rows && g.cols == c.cols,
                (None, _) => true,
                _ => false,
            })
            .collect();
        if let Some(c) = cur {
            let n = c.normal();
            order.sort_by(|a, b| {
                let (pa, pb) = (v.geoms[*a].map(|g| g.position_along(n)).unwrap_or(0.0), v.geoms[*b].map(|g| g.position_along(n)).unwrap_or(0.0));
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        if order.len() < 3 {
            self.vol3d.note = "3D로 만들 만큼 영상이 없습니다 (같은 방향 영상 3장 이상 필요).".into();
            return;
        }
        let (dims, sp_xy) = match cur {
            Some(c) => ((c.cols as usize, c.rows as usize), (c.col_sp, c.row_sp)),
            None => ((v.last_dims.0 as usize, v.last_dims.1 as usize), (1.0, 1.0)),
        };
        // slice distance from the geometry (median of neighbours), else 1 mm
        let dz = match cur {
            Some(c) => {
                let n = c.normal();
                let mut d: Vec<f64> = order.windows(2).filter_map(|w| Some((v.geoms[w[1]]?.position_along(n) - v.geoms[w[0]]?.position_along(n)).abs())).filter(|d| *d > 1e-3).collect();
                d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                d.get(d.len() / 2).copied().unwrap_or(1.0)
            }
            None => 1.0,
        };
        // in-plane step: quality sets the sample grid (≈ 192 / 288 / 512 across)
        let target = [192usize, 288, 512][self.vol3d.quality.min(2) as usize];
        let stride = (dims.0.max(dims.1) as f64 / target as f64).ceil().max(1.0) as usize;
        let keys: Vec<AKey> = order.iter().map(|i| v.stack[*i].clone()).collect();
        let geoms: Vec<Option<Geom>> = order.iter().map(|i| v.geoms.get(*i).copied().flatten()).collect();
        self.vol3d.title = v.title.clone();
        self.vol3d.built = Some((uid, self.vol3d.sel, self.vol3d.quality, hu_bits(&self.tissue_hu)));
        self.vol3d.note.clear();
        self.vol3d.job = Some(VolJob { keys, geoms, spacing: (sp_xy.0, sp_xy.1, dz), stride, dims: (dims.0.div_ceil(stride), dims.1.div_ceil(stride)), next_i: 0, prev: None, cur: None, next: None, pos: Vec::new(), nrm: Vec::new(), cls: Vec::new(), waited: 0 });
    }

    /// Reduced, classified copy of one slice; None while it is still being read.
    fn vol3d_slab(&self, key: &AKey, geom: Option<Geom>, stride: usize, dims: (usize, usize)) -> Result<Option<Slab>, String> {
        let img = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => img,
            Entry::Ready(_) => return Err("빈 영상".into()),
            Entry::Loading => return Ok(None),
            Entry::Failed(r) => return Err(r),
        };
        let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
        let Pixels::Mono(px) = &f.pixels else { return Err("컬러 영상".into()) };
        let (fw, fh) = (f.width as usize, f.height as usize);
        let (w, h) = dims;
        let hu_th = self.tissue_hu;
        let sel = self.vol3d.sel;
        let mut hu = Vec::with_capacity(w * h);
        let mut on = Vec::with_capacity(w * h);
        let mut cls = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = ((x * stride).min(fw.saturating_sub(1)), (y * stride).min(fh.saturating_sub(1)));
                let v = if sx < fw && sy < fh { px[sy * fw + sx] } else { -1000.0 };
                let t = hu_th.classify(v as f64);
                hu.push(v);
                on.push(t != Tissue::Air && sel[t as usize]);
                cls.push(t as u8);
            }
        }
        if self.vol3d.body_only {
            let tissue: Vec<bool> = cls.iter().map(|c| *c != Tissue::Air as u8).collect();
            let body = largest_region(&tissue, w, h);
            for (o, b) in on.iter_mut().zip(body) {
                *o = *o && b;
            }
        }
        Ok(Some(Slab { hu, on, cls, geom }))
    }

    /// A few slices of the surface build per frame.
    pub(super) fn vol3d_step(&mut self, ctx: &egui::Context) {
        if !self.vol3d.open {
            // closing the window frees the points and the texture
            if self.vol3d.cloud.is_some() || self.vol3d.job.is_some() || self.vol3d.tex.is_some() {
                self.vol3d.cloud = None;
                self.vol3d.job = None;
                self.vol3d.tex = None;
                self.vol3d.built = None;
            }
            return;
        }
        let Some(mut job) = self.vol3d.job.take() else { return };
        let started = std::time::Instant::now();
        let n = job.keys.len();
        loop {
            if job.cur.is_none() {
                if job.next_i >= n {
                    break;
                }
                match self.vol3d_slab(&job.keys[job.next_i], job.geoms[job.next_i], job.stride, job.dims) {
                    Ok(Some(s)) => job.cur = Some(s),
                    Ok(None) => {
                        job.waited += 1;
                        break;
                    }
                    Err(e) => {
                        self.vol3d.note = format!("{}번째 영상을 읽지 못해 멈췄습니다: {e}", job.next_i + 1);
                        self.vol3d.job = None;
                        return;
                    }
                }
            }
            if job.next.is_none() && job.next_i + 1 < n {
                match self.vol3d_slab(&job.keys[job.next_i + 1], job.geoms[job.next_i + 1], job.stride, job.dims) {
                    Ok(Some(s)) => job.next = Some(s),
                    Ok(None) => {
                        job.waited += 1;
                        break;
                    }
                    Err(_) => {} // an unreadable slice ends the surface there
                }
            }
            let cur = job.cur.take().unwrap();
            surface_of(&cur, job.prev.as_ref(), job.next.as_ref(), job.dims, job.stride, job.spacing, job.next_i, &mut job.pos, &mut job.nrm, &mut job.cls);
            job.prev = Some(cur);
            job.cur = job.next.take();
            job.next_i += 1;
            job.waited = 0;
            if job.pos.len() > MAX_POINTS {
                // too many points for the memory budget: start again one step coarser
                let (keys, geoms, spacing, stride) = (job.keys, job.geoms, job.spacing, job.stride + 1);
                let full = (job.dims.0 * job.stride, job.dims.1 * job.stride);
                self.vol3d.note = format!("표면 점이 많아 간격을 {stride}칸으로 넓혀 다시 만듭니다 (메모리 절약).");
                self.vol3d.job = Some(VolJob { keys, geoms, spacing, stride, dims: (full.0.div_ceil(stride), full.1.div_ceil(stride)), next_i: 0, prev: None, cur: None, next: None, pos: Vec::new(), nrm: Vec::new(), cls: Vec::new(), waited: 0 });
                ctx.request_repaint();
                return;
            }
            if job.next_i >= n {
                break;
            }
            if started.elapsed() > std::time::Duration::from_millis(25) {
                break;
            }
        }
        if job.next_i >= n {
            let step = (job.spacing.0 * job.stride as f64).max(job.spacing.2) as f32;
            if job.pos.is_empty() {
                self.vol3d.note = "고른 조직이 이 시리즈에 없습니다. 다른 조직을 골라 보세요.".into();
                self.vol3d.cloud = None;
            } else {
                self.vol3d.cloud = Some(pack(job.pos, job.nrm, job.cls, step));
            }
            self.vol3d.cloud_no += 1;
            self.vol3d.job = None;
            ctx.request_repaint();
            return;
        }
        if job.waited > 2000 {
            self.vol3d.note = "영상을 불러오지 못해 멈췄습니다.".into();
            return;
        }
        self.vol3d.job = Some(job);
        ctx.request_repaint_after(std::time::Duration::from_millis(20));
    }

    pub(super) fn vol3d_window(&mut self, ctx: &egui::Context) {
        if !self.vol3d.open {
            return;
        }
        let mut open = true;
        let mut rebuild = false;
        egui::Window::new("3D 조직 보기").open(&mut open).default_size([560.0, 680.0]).min_width(360.0).resizable(true).show(ctx, |ui| {
            ui.label(RichText::new(&self.vol3d.title).small().weak());
            // tissues
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("보일 조직").strong());
                for t in crate::tissue::ALL {
                    if t == Tissue::Air {
                        continue;
                    }
                    let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, t.color());
                    if ui.checkbox(&mut self.vol3d.sel[t as usize], t.name()).changed() {
                        rebuild = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("정밀도");
                for (q, name) in [(0u8, "빠름"), (1, "보통"), (2, "정밀")] {
                    if ui.selectable_label(self.vol3d.quality == q, name).clicked() && self.vol3d.quality != q {
                        self.vol3d.quality = q;
                        rebuild = true;
                    }
                }
                ui.separator();
                for (name, yaw, pitch) in [("앞", 0.0f32, 0.0f32), ("뒤", std::f32::consts::PI, 0.0), ("왼쪽", -std::f32::consts::FRAC_PI_2, 0.0), ("오른쪽", std::f32::consts::FRAC_PI_2, 0.0), ("위", 0.0, -std::f32::consts::FRAC_PI_2)] {
                    if ui.small_button(name).clicked() {
                        self.vol3d.yaw = yaw;
                        self.vol3d.pitch = pitch;
                    }
                }
                if ui.small_button("맞춤").clicked() {
                    self.vol3d.zoom = 1.0;
                }
                ui.separator();
                if ui.checkbox(&mut self.vol3d.body_only, "침대 제거").on_hover_text("영상마다 가장 큰 덩어리(몸통)만 남깁니다. 몸과 떨어진 CT 침대·튜브 등이 빠집니다.").changed() {
                    rebuild = true;
                }
            });
            if let Some((done, total)) = self.vol3d.progress() {
                ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).text(format!("표면 만드는 중 {done} / {total}장")));
            }
            if !self.vol3d.note.is_empty() {
                ui.label(RichText::new(&self.vol3d.note).small().color(Color32::from_rgb(240, 200, 120)));
            }
            // picture
            let side = ui.available_width().min(ui.available_height() - 22.0).clamp(220.0, 1000.0);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
            ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(12, 14, 18));
            if resp.dragged() {
                let d = resp.drag_delta();
                self.vol3d.yaw += d.x * 0.01;
                self.vol3d.pitch = (self.vol3d.pitch - d.y * 0.01).clamp(-1.6, 1.6);
            }
            if resp.hovered() {
                let dy = ui.input(|i| i.raw_scroll_delta.y);
                if dy != 0.0 {
                    self.vol3d.zoom = (self.vol3d.zoom * (1.0 + dy * 0.0015)).clamp(0.3, 8.0);
                }
            }
            if let Some(c) = &self.vol3d.cloud {
                // drawn at up to 720 px; while turning, every second point for a quick response
                let res = (side as usize).clamp(220, 720);
                let lod = if resp.dragged() && c.len() > 600_000 { 2 } else { 1 };
                let sig = {
                    let mut hs = std::collections::hash_map::DefaultHasher::new();
                    (self.vol3d.cloud_no, self.vol3d.yaw.to_bits(), self.vol3d.pitch.to_bits(), self.vol3d.zoom.to_bits(), res, lod).hash(&mut hs);
                    hs.finish()
                };
                if self.vol3d.tex_sig != sig || self.vol3d.tex.is_none() {
                    let img = render_cloud(c, self.vol3d.yaw, self.vol3d.pitch, self.vol3d.zoom, res, lod);
                    match &mut self.vol3d.tex {
                        Some(t) => t.set(img, TextureOptions::LINEAR),
                        None => self.vol3d.tex = Some(ui.ctx().load_texture("vol3d", img, TextureOptions::LINEAR)),
                    }
                    self.vol3d.tex_sig = sig;
                }
                if let Some(t) = &self.vol3d.tex {
                    ui.painter().image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                ui.label(RichText::new(format!("끌어서 돌리기 · 휠로 확대 · 표면 점 {}개 · 메모리 약 {:.0} MB", c.len(), c.bytes() as f64 / 1_048_576.0)).small().weak());
            } else if self.vol3d.job.is_none() {
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "조직을 고르면 3D 표면을 만듭니다", FontId::proportional(14.0), Color32::GRAY);
            }
        });
        if rebuild {
            // rebuild from the same series with the new choice
            if let Some((uid, ..)) = self.vol3d.built.clone() {
                let visible = self.rows * self.cols;
                match (0..visible).find(|vi| self.views[*vi].series_uid.as_deref() == Some(uid.as_str())) {
                    Some(vi) => {
                        self.vol3d.cloud = None;
                        self.vol3d_start(vi);
                    }
                    None => self.vol3d.note = "그 CT 시리즈가 화면에 없어 다시 만들 수 없습니다. 창에 띄운 뒤 다시 누르세요.".into(),
                }
            }
        }
        if !open {
            self.vol3d.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 9 x 9 x 9 block of "bone" in the middle of a 15 x 15 x 15 grid: only its shell is kept.
    #[test]
    fn only_the_surface_is_kept_and_the_nearer_point_wins() {
        let (w, h, n) = (15usize, 15usize, 15usize);
        let slab = |k: usize| -> Slab {
            let mut hu = vec![-1000.0f32; w * h];
            let mut on = vec![false; w * h];
            for y in 3..12 {
                for x in 3..12 {
                    if (3..12).contains(&k) {
                        hu[y * w + x] = 500.0;
                        on[y * w + x] = true;
                    }
                }
            }
            Slab { hu, on, cls: vec![Tissue::Bone as u8; w * h], geom: None }
        };
        let slabs: Vec<Slab> = (0..n).map(slab).collect();
        let (mut pos, mut nrm, mut cls) = (Vec::new(), Vec::new(), Vec::new());
        for k in 0..n {
            surface_of(&slabs[k], k.checked_sub(1).map(|i| &slabs[i]), slabs.get(k + 1), (w, h), 1, (1.0, 1.0, 1.0), k, &mut pos, &mut nrm, &mut cls);
        }
        // shell of a 9^3 cube = 9^3 - 7^3 voxels
        assert_eq!(pos.len(), 729 - 343);
        let cloud = pack(pos, nrm, cls, 1.0);
        assert_eq!(cloud.bytes(), cloud.len() * 10);
        assert!(cloud.radius_mm > 6.0 && cloud.radius_mm < 8.0);
        let img = render_cloud(&cloud, 0.0, 0.0, 1.0, 64, 1);
        let lit = img.pixels.iter().filter(|p| **p != Color32::from_rgb(12, 14, 18)).count();
        assert!(lit > 300, "{lit}");
        // the same view from the other side is drawn too (two-sided shading, depth buffer)
        let back = render_cloud(&cloud, std::f32::consts::PI, 0.0, 1.0, 64, 1);
        assert!(back.pixels.iter().filter(|p| **p != Color32::from_rgb(12, 14, 18)).count() > 300);
    }

    #[test]
    fn the_couch_is_not_part_of_the_body() {
        // 12 x 8: a 6 x 4 body, an air gap, then a couch line along the bottom
        let (w, h) = (12usize, 8usize);
        let mut t = vec![false; w * h];
        for y in 1..5 {
            for x in 3..9 {
                t[y * w + x] = true;
            }
        }
        for x in 0..w {
            t[7 * w + x] = true;
        }
        let body = largest_region(&t, w, h);
        assert_eq!(body.iter().filter(|b| **b).count(), 24);
        assert!(!body[7 * w + 5]);
        assert!(largest_region(&vec![false; 4], 2, 2).iter().all(|b| !b));
    }
}
