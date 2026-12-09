//! Acute infarct on diffusion MRI: DWI (high b) + ADC.
//!
//! An acute infarct is bright on the high-b DWI *and* dark on the ADC map (true restricted
//! diffusion). Bright DWI with a normal or high ADC is T2 shine-through, not restriction.
//! This module works on volumes resampled onto the DWI grid:
//!
//! 1. brain mask per slice (Otsu on the smoothed DWI, largest part, holes filled, rim eroded),
//! 2. per-slice reference: median DWI and ADC of normal-looking parenchyma (ADC 400–1300),
//! 3. a symmetry axis of the head (for the opposite-side comparison),
//! 4. voxels: DWI ≥ 1.5× reference and ADC < 620 ×10⁻⁶ mm²/s are seeds; neighbours with
//!    DWI ≥ 1.25× and ADC < max(700, 0.75× reference) grow them (hysteresis, 3-D),
//! 5. each lesion is checked: ADC against the mirrored opposite side, position at the brain
//!    edge of skull-base slices (EPI susceptibility artefact), mirror-symmetric pattern,
//!    signal loss on b0, size; a score 0–100 and a verdict,
//! 6. optional FLAIR on the same planes: DWI–FLAIR mismatch (FLAIR not yet bright).
//!
//! Research use; thresholds are cited in `METHOD` with what was estimated.

use crate::dicom_load::Geom;

/// ADC threshold for the ischemic core, ×10⁻⁶ mm²/s (RAPID; Purushotham 2015).
pub const ADC_CORE: f32 = 620.0;
/// relative DWI signal for a seed / for growing
pub const RDWI_SEED: f32 = 1.5;
pub const RDWI_GROW: f32 = 1.25;
/// relative DWI signal shown as "DWI high signal" even without restriction (shine-through list)
pub const RDWI_HIGH: f32 = 1.3;
/// relative ADC (to normal parenchyma of the slice) for growing
pub const RADC_GROW: f32 = 0.75;
/// FLAIR lesion / opposite side below this: DWI–FLAIR mismatch (quantitative variants 1.10–1.20)
pub const RFLAIR_MISMATCH: f32 = 1.15;

pub const METHOD: &str = "• 확산 제한 = DWI(고 b값)에서 밝고 ADC에서 어두움. DWI만 밝고 ADC가 정상·높으면 T2 shine-through(확산 제한 아님).\n\
• 뇌 마스크: 슬라이스마다 DWI를 3×3 평균 후 Otsu, 가장 큰 덩어리, 구멍 채움, 가장자리 2 mm 깎음.\n\
• 기준값: 같은 슬라이스의 정상 실질(ADC 400–1300 ×10⁻⁶ mm²/s) DWI·ADC 중앙값.\n\
• 경색 핵심: ADC < 620 ×10⁻⁶ mm²/s (RAPID 문턱값, Purushotham 2015 Stroke) 이고 DWI ≥ 기준 1.5배인 화소를 씨앗으로, DWI ≥ 1.25배 · ADC < max(700, 기준×0.75)인 이웃으로 3D 확장 (값은 문헌 범위 안에서 정한 추정값).\n\
• 반대편 비교: 머리의 좌우 대칭축을 찾아 거울 위치 ADC와 비교 (rADC = 병변/반대편). 급성 경색은 대개 rADC < 0.75 (문헌 0.55–0.80).\n\
• 감점: 두개저 슬라이스의 뇌 가장자리(EPI 자화율 인공물), 좌우 거울 대칭 패턴, b0 신호 소실(출혈·석회·공기), 아주 작은 크기(≤ 5화소), 반대편과 ADC 차이 작음.\n\
• 판정: 점수 ≥ 70 급성 경색 가능성 높음, 45–69 의심(직접 확인), < 45 인공물 가능성.\n\
• DWI–FLAIR 불일치: FLAIR 병변/반대편 < 1.15이면 FLAIR 아직 밝지 않음 → 발병 4.5시간 이내 가능 (WAKE-UP, Thomalla 2011·2018은 눈으로 판정; 정량 문턱값은 추정).\n\
• 시기: DWI↑·ADC↓ 급성(수 시간–약 1주), ADC 가성정상화 1–2주, 이후 ADC↑ 만성.\n\
• 부피 = 화소 수 × 화소 면적 × 슬라이스 간격 (간격 포함 근사).\n\
• 한계: 연구용, 판독을 대신하지 않음. 작은 열공 경색(< 3 mm), 뇌간 병변, 움직임·금속 인공물, 출혈 동반, 종양·농양·발작 후 변화 등 다른 확산 제한 원인은 구분하지 못합니다.";

#[derive(Clone, Default)]
pub struct Vol {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    /// pixel spacing x (column), y (row), slice spacing, mm
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub data: Vec<f32>,
}

impl Vol {
    pub fn new(w: usize, h: usize, n: usize, sx: f64, sy: f64, sz: f64) -> Self {
        Vol { w, h, n, sx, sy, sz, data: vec![0.0; w * h * n] }
    }
    pub fn slice(&self, z: usize) -> &[f32] {
        &self.data[z * self.w * self.h..(z + 1) * self.w * self.h]
    }
    fn slice_mut(&mut self, z: usize) -> &mut [f32] {
        let n = self.w * self.h;
        &mut self.data[z * n..(z + 1) * n]
    }
}

pub struct Input {
    /// high-b DWI (trace)
    pub dwi: Vol,
    pub b0: Option<Vol>,
    /// ADC in ×10⁻⁶ mm²/s
    pub adc: Vol,
    pub flair: Option<Vol>,
    pub b: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// restricted diffusion (DWI high, ADC low)
    Restricted,
    /// DWI high, ADC not low
    ShineThrough,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Likely,
    Suspect,
    Artifact,
    Shine,
}

impl Verdict {
    pub fn ko(self) -> &'static str {
        match self {
            Verdict::Likely => "급성 경색 가능성 높음",
            Verdict::Suspect => "경색 의심 (확인 필요)",
            Verdict::Artifact => "인공물 가능성",
            Verdict::Shine => "DWI 고신호 · T2 shine-through (확산 제한 아님)",
        }
    }
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Verdict::Likely => (255, 50, 50),
            Verdict::Suspect => (255, 150, 40),
            Verdict::Artifact => (170, 120, 220),
            Verdict::Shine => (240, 220, 60),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Lesion {
    pub kind: Kind,
    pub voxels: usize,
    pub vol_ml: f64,
    pub z0: usize,
    pub z1: usize,
    /// slice with the most voxels
    pub peak_z: usize,
    /// area on that axial slice, mm² (the list is ranked by it)
    pub peak_area_mm2: f64,
    /// centroid on the peak slice (pixel)
    pub cx: f32,
    pub cy: f32,
    pub rdwi: f32,
    pub adc_mean: f32,
    pub adc_p10: f32,
    pub adc_contra: Option<f32>,
    pub radc: Option<f32>,
    pub rflair: Option<f32>,
    /// image left (x < axis) or right of the symmetry axis; the panel turns it into L / R
    pub img_side: i8,
    pub edge_frac: f32,
    pub base_slice: bool,
    pub symmetric: bool,
    pub b0_void: bool,
    pub score: i32,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Axis {
    /// x of the axis at row y: cx + (y − cy)·tan
    pub cx: f32,
    pub cy: f32,
    pub tan: f32,
}

impl Axis {
    pub fn x_at(&self, y: f32) -> f32 {
        self.cx + (y - self.cy) * self.tan
    }
    /// mirror image of (x, y) across the axis (small-angle: horizontal reflection about the line)
    pub fn mirror(&self, x: f32, y: f32) -> (f32, f32) {
        // exact reflection across the line through (cx, cy) with direction (tan, 1)
        let (dx, dy) = (self.tan, 1.0f32);
        let l = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / l, dy / l);
        let (px, py) = (x - self.cx, y - self.cy);
        let d = px * ux + py * uy;
        let (fx, fy) = (ux * d, uy * d);
        (self.cx + 2.0 * fx - px, self.cy + 2.0 * fy - py)
    }
}

pub struct InfResult {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub mask: Vec<bool>,
    /// lesion index + 1 per voxel (0 = none)
    pub lab: Vec<u16>,
    pub lesions: Vec<Lesion>,
    pub axis: Vec<Option<Axis>>,
    pub ref_dwi: Vec<f32>,
    pub ref_adc: Vec<f32>,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------------------------------------
// helpers
// ------------------------------------------------------------------------------------------

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = v.len() / 2;
    v.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[k]
}

fn pct(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((v.len() - 1) as f32 * p).round() as usize;
    v.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[k]
}

/// 3×3 mean, only over voxels where `m` is set (all when `m` is None).
fn smooth(s: &[f32], w: usize, h: usize, m: Option<&[bool]>) -> Vec<f32> {
    let mut o = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (mut a, mut c) = (0.0f32, 0.0f32);
            for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let i = yy * w + xx;
                    if m.map(|m| m[i]).unwrap_or(true) {
                        a += s[i];
                        c += 1.0;
                    }
                }
            }
            o[y * w + x] = if c > 0.0 { a / c } else { s[y * w + x] };
        }
    }
    o
}

pub fn otsu(vals: &[f32]) -> f32 {
    let mut v: Vec<f32> = vals.iter().copied().filter(|x| x.is_finite() && *x > 0.0).collect();
    if v.len() < 16 {
        return 0.0;
    }
    let hi = pct(&mut v, 0.995).max(1e-6);
    const B: usize = 256;
    let mut hist = [0f64; B];
    for x in &v {
        hist[((x / hi * (B - 1) as f32).clamp(0.0, (B - 1) as f32)) as usize] += 1.0;
    }
    let total: f64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, c)| i as f64 * c).sum();
    let (mut wb, mut sb, mut best, mut bt) = (0.0, 0.0, -1.0, 0usize);
    for (t, c) in hist.iter().enumerate() {
        wb += c;
        if wb == 0.0 {
            continue;
        }
        let wf = total - wb;
        if wf == 0.0 {
            break;
        }
        sb += t as f64 * c;
        let (mb, mf) = (sb / wb, (sum - sb) / wf);
        let between = wb * wf * (mb - mf) * (mb - mf);
        if between > best {
            best = between;
            bt = t;
        }
    }
    (bt as f32 + 0.5) / (B - 1) as f32 * hi
}

/// Largest 4-connected component of `m`, holes filled.
fn largest_filled(m: &[bool], w: usize, h: usize) -> Vec<bool> {
    parts_filled(m, w, h, 1.1, &|_| true)
}

/// 4-connected components of `m` holes filled: the largest one, and the others at least
/// `min_frac` of its size for which `accept(pixels)` holds (all must pass `accept`).
fn parts_filled(m: &[bool], w: usize, h: usize, min_frac: f32, accept: &dyn Fn(&[usize]) -> bool) -> Vec<bool> {
    let mut lab = vec![0u32; w * h];
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut cur = 0u32;
    let mut stack = Vec::new();
    for s in 0..w * h {
        if !m[s] || lab[s] != 0 {
            continue;
        }
        cur += 1;
        let mut px = Vec::new();
        lab[s] = cur;
        stack.push(s);
        while let Some(i) = stack.pop() {
            px.push(i);
            let (x, y) = (i % w, i / w);
            let mut push = |j: usize| {
                if m[j] && lab[j] == 0 {
                    lab[j] = cur;
                    stack.push(j);
                }
            };
            if x > 0 {
                push(i - 1);
            }
            if x + 1 < w {
                push(i + 1);
            }
            if y > 0 {
                push(i - w);
            }
            if y + 1 < h {
                push(i + w);
            }
        }
        parts.push(px);
    }
    let big = parts.iter().map(|p| p.len()).max().unwrap_or(0);
    let mut keep = vec![false; w * h];
    let mut first = true;
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|k| std::cmp::Reverse(parts[*k].len()));
    for k in order {
        let p = &parts[k];
        let take = if first { true } else { p.len() as f32 >= big as f32 * min_frac };
        if !take || !accept(p) {
            if first {
                first = false;
            }
            continue;
        }
        first = false;
        for i in p {
            keep[*i] = true;
        }
    }
    // fill holes: flood the outside from the border
    let mut out = vec![false; w * h];
    let mut st: Vec<usize> = Vec::new();
    for x in 0..w {
        for y in [0, h - 1] {
            let i = y * w + x;
            if !keep[i] && !out[i] {
                out[i] = true;
                st.push(i);
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let i = y * w + x;
            if !keep[i] && !out[i] {
                out[i] = true;
                st.push(i);
            }
        }
    }
    while let Some(i) = st.pop() {
        let (x, y) = (i % w, i / w);
        let mut go = |j: usize| {
            if !keep[j] && !out[j] {
                out[j] = true;
                st.push(j);
            }
        };
        if x > 0 {
            go(i - 1);
        }
        if x + 1 < w {
            go(i + 1);
        }
        if y > 0 {
            go(i - w);
        }
        if y + 1 < h {
            go(i + w);
        }
    }
    out.iter().map(|o| !o).collect()
}

/// Distance (in pixels, chessboard, capped) to the outside of `m`.
fn edge_dist(m: &[bool], w: usize, h: usize, cap: u16) -> Vec<u16> {
    let mut d: Vec<u16> = m.iter().map(|v| if *v { cap } else { 0 }).collect();
    for _ in 0..cap {
        let prev = d.clone();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if prev[i] == 0 {
                    continue;
                }
                let mut mn = prev[i];
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    mn = 1.min(mn);
                } else {
                    for j in [i - 1, i + 1, i - w, i + w, i - w - 1, i - w + 1, i + w - 1, i + w + 1] {
                        mn = mn.min(prev[j] + 1);
                    }
                }
                d[i] = mn;
            }
        }
    }
    d
}

// ------------------------------------------------------------------------------------------
// units, ADC, resampling
// ------------------------------------------------------------------------------------------

/// Factor that turns stored ADC values into ×10⁻⁶ mm²/s, from the brain median.
pub fn adc_unit_factor(adc: &Vol, mask_hint: Option<&[bool]>) -> f64 {
    let mut v: Vec<f32> = adc.data.iter().enumerate().filter(|(i, x)| **x > 0.0 && x.is_finite() && mask_hint.map(|m| m[*i]).unwrap_or(true)).map(|(_, x)| *x).collect();
    if v.len() < 100 {
        return 1.0;
    }
    let m = median(&mut v) as f64;
    if m > 150.0 {
        1.0
    } else if m > 0.15 {
        1000.0
    } else if m > 1.5e-4 {
        1e6
    } else {
        1.0
    }
}

/// ADC from b0 and the high-b image: ln(S0/Sb)/b, ×10⁻⁶ mm²/s.
pub fn compute_adc(b0: &Vol, dwi: &Vol, b: f64) -> Vol {
    let mut o = Vol { data: vec![0.0; dwi.data.len()], ..dwi.clone() };
    let bb = b.max(1.0) as f32;
    for (i, out) in o.data.iter_mut().enumerate() {
        let (s0, sb) = (b0.data[i], dwi.data[i]);
        *out = if s0 > 1.0 && sb > 0.5 { ((s0 / sb).ln() / bb * 1e6).clamp(0.0, 5000.0) } else { 0.0 };
    }
    o
}

/// One source image with its plane.
pub struct Src<'a> {
    pub geom: Geom,
    pub w: usize,
    pub h: usize,
    pub px: &'a [f32],
}

/// Resample `src` images onto the planes `dst` (w × h each), box-averaging the source pixels
/// that fall in each destination pixel. Planes farther than `max_d` mm are left at 0.
pub fn resample(src: &[Src], dst: &[Geom], w: usize, h: usize, max_d: f64) -> (Vol, usize) {
    let (sx, sy) = dst.first().map(|g| (g.col_sp, g.row_sp)).unwrap_or((1.0, 1.0));
    let mut out = Vol::new(w, h, dst.len(), sx, sy, 1.0);
    let mut hit = 0;
    for (z, g) in dst.iter().enumerate() {
        let n = g.normal();
        let best = src
            .iter()
            .filter(|s| s.geom.parallel_to(g))
            .map(|s| (s, (s.geom.position_along(n) - g.position_along(n)).abs()))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let Some((s, d)) = best else { continue };
        if d > max_d || s.px.len() < s.w * s.h {
            continue;
        }
        hit += 1;
        let same = s.w == w && s.h == h && {
            let (a, b) = (s.geom.to_patient(0.0, 0.0), g.to_patient(0.0, 0.0));
            let (c, e) = (s.geom.to_patient(w as f64 - 1.0, h as f64 - 1.0), g.to_patient(w as f64 - 1.0, h as f64 - 1.0));
            let dd = |p: [f64; 3], q: [f64; 3]| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
            dd(a, b) < 0.5 + d && dd(c, e) < 0.5 + d
        };
        let sl = out.slice_mut(z);
        if same {
            sl.copy_from_slice(&s.px[..w * h]);
            continue;
        }
        // how many source pixels per destination pixel (each way)
        let kx = (g.col_sp / s.geom.col_sp).max(1.0);
        let ky = (g.row_sp / s.geom.row_sp).max(1.0);
        let steps = (kx.max(ky).ceil() as usize).clamp(1, 6);
        for y in 0..h {
            for x in 0..w {
                let (mut a, mut c) = (0.0f32, 0.0f32);
                for j in 0..steps {
                    for i in 0..steps {
                        let fx = x as f64 - 0.5 + (i as f64 + 0.5) / steps as f64;
                        let fy = y as f64 - 0.5 + (j as f64 + 0.5) / steps as f64;
                        let (u, v) = s.geom.to_pixel(g.to_patient(fx, fy));
                        let (u, v) = (u.round(), v.round());
                        if u >= 0.0 && v >= 0.0 && (u as usize) < s.w && (v as usize) < s.h {
                            a += s.px[v as usize * s.w + u as usize];
                            c += 1.0;
                        }
                    }
                }
                sl[y * w + x] = if c > 0.0 { a / c } else { 0.0 };
            }
        }
    }
    (out, hit)
}

// ------------------------------------------------------------------------------------------
// analysis
// ------------------------------------------------------------------------------------------

fn find_axis(img: &[f32], mask: &[bool], w: usize, h: usize, tan: Option<f32>) -> Option<(Axis, f32)> {
    let (mut sx, mut sy, mut c) = (0.0f64, 0.0f64, 0.0f64);
    let (mut y0, mut y1) = (h, 0);
    for y in 0..h {
        for x in 0..w {
            if mask[y * w + x] {
                sx += x as f64;
                sy += y as f64;
                c += 1.0;
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    if c < 200.0 {
        return None;
    }
    let (mx, my) = ((sx / c) as f32, (sy / c) as f32);
    let tans: Vec<f32> = match tan {
        Some(t) => vec![t],
        None => (-8..=8).map(|k| (k as f32 * 1.5f32).to_radians().tan()).collect(),
    };
    let span = (w as f32 * 0.06).max(4.0);
    let mut best: Option<(Axis, f32)> = None;
    let step = 2usize;
    for t in tans {
        let mut dx = -span;
        while dx <= span {
            let ax = Axis { cx: mx + dx, cy: my, tan: t };
            let (mut e, mut n) = (0.0f32, 0.0f32);
            for y in (y0..=y1).step_by(step) {
                for x in (0..w).step_by(step) {
                    let i = y * w + x;
                    if !mask[i] {
                        continue;
                    }
                    let (u, v) = ax.mirror(x as f32, y as f32);
                    let (u, v) = (u.round() as isize, v.round() as isize);
                    if u < 0 || v < 0 || u as usize >= w || v as usize >= h {
                        e += 1.0;
                        n += 1.0;
                        continue;
                    }
                    let j = v as usize * w + u as usize;
                    if !mask[j] {
                        e += 1.0;
                    } else {
                        let d = img[i] - img[j];
                        e += (d * d).min(1.0) * 0.5;
                    }
                    n += 1.0;
                }
            }
            let cost = e / n.max(1.0);
            if best.as_ref().map(|b| cost < b.1).unwrap_or(true) {
                best = Some((ax, cost));
            }
            dx += 0.5;
        }
    }
    best
}

pub fn analyze(inp: &Input) -> Result<InfResult, String> {
    let d = &inp.dwi;
    let (w, h, n) = (d.w, d.h, d.n);
    if w < 32 || h < 32 || n == 0 {
        return Err("DWI 영상이 너무 작습니다.".into());
    }
    if inp.adc.data.len() != d.data.len() {
        return Err("ADC가 DWI와 크기가 다릅니다.".into());
    }
    let np = w * h;
    let mut notes = Vec::new();
    let px_area = d.sx * d.sy;
    let mut mask = vec![false; np * n];
    let mut sm_dwi = vec![0.0f32; np * n];
    let mut sm_adc = vec![0.0f32; np * n];
    let mut area = vec![0usize; n];
    // 1. masks. Brain parenchyma is the brightest large tissue of a b ≥ 500 image, so the
    // threshold comes from the whole volume: slices below the brain (face, neck) then have
    // almost nothing above it. A slice also needs parenchyma-range ADC in most of its mask.
    let sms: Vec<Vec<f32>> = (0..n).map(|z| smooth(d.slice(z), w, h, None)).collect();
    let t_vol = {
        let all: Vec<f32> = sms.iter().flat_map(|s| s.iter().copied()).collect();
        otsu(&all)
    };
    let mut slice_note = Vec::new();
    for z in 0..n {
        let s = d.slice(z);
        let sm = &sms[z];
        let t = otsu(sm).max(t_vol * 0.4);
        if t <= 0.0 {
            continue;
        }
        let m0: Vec<bool> = sm.iter().map(|v| *v > t * 0.55).collect();
        // several parts at the skull base (temporal lobes, cerebellum): keep each part that is
        // mostly parenchyma by ADC (eyes, sinuses and face soft tissue are not)
        let adc_z = inp.adc.slice(z);
        let par_ok = |p: &[usize]| p.iter().filter(|i| (450.0..1250.0).contains(&adc_z[**i])).count() as f32 >= 0.5 * p.len() as f32;
        let m1 = parts_filled(&m0, w, h, 0.08, &par_ok);
        let ed = edge_dist(&m1, w, h, 3);
        let er = (2.0 / d.sx.max(0.3)).round().max(1.0) as u16;
        let m: Vec<bool> = ed.iter().map(|e| *e > er).collect();
        let a = m.iter().filter(|v| **v).count();
        if (a as f64) * px_area < 1500.0 {
            continue;
        }
        let adc_s = inp.adc.slice(z);
        let par = (0..np).filter(|i| m[*i] && (450.0..1250.0).contains(&adc_s[*i])).count();
        if (par as f32) < 0.45 * a as f32 {
            slice_note.push(z + 1);
            continue;
        }
        area[z] = a;
        mask[z * np..(z + 1) * np].copy_from_slice(&m);
        sm_dwi[z * np..(z + 1) * np].copy_from_slice(&smooth(s, w, h, Some(&m)));
        sm_adc[z * np..(z + 1) * np].copy_from_slice(&smooth(inp.adc.slice(z), w, h, Some(&m)));
    }
    // the brain is one blob: from the largest slice outwards, stop at the first slice without
    // brain or where the area jumps up again (face / scalp joined in, or a dark vertex slice)
    if let Some(zc) = (0..n).max_by_key(|z| area[*z]) {
        for dir in [-1i32, 1] {
            let mut prev = area[zc];
            let mut cut = false;
            let mut z = zc as i32 + dir;
            while z >= 0 && z < n as i32 {
                let zu = z as usize;
                if !cut && (area[zu] == 0 || area[zu] as f64 > prev as f64 * 1.35 + 300.0) {
                    cut = true;
                }
                if cut {
                    if area[zu] > 0 {
                        slice_note.push(zu + 1);
                        area[zu] = 0;
                        mask[zu * np..(zu + 1) * np].iter_mut().for_each(|m| *m = false);
                    }
                } else {
                    prev = area[zu];
                }
                z += dir;
            }
        }
        slice_note.sort_unstable();
    }
    // every slice left out (no brain, too little, not parenchyma, outside the blob), as ranges
    let _ = &slice_note;
    let out_z: Vec<usize> = (0..n).filter(|z| area[*z] == 0).collect();
    if !out_z.is_empty() && out_z.len() < n {
        let mut parts: Vec<String> = Vec::new();
        let mut k = 0;
        while k < out_z.len() {
            let mut e = k;
            while e + 1 < out_z.len() && out_z[e + 1] == out_z[e] + 1 {
                e += 1;
            }
            parts.push(if e == k { format!("{}", out_z[k] + 1) } else { format!("{}–{}", out_z[k] + 1, out_z[e] + 1) });
            k = e + 1;
        }
        notes.push(format!("슬라이스 {}: 뇌가 없거나 적어(두개저 아래·정수리 끝) 분석에서 뺐습니다.", parts.join(", ")));
    }
    let max_area = area.iter().copied().max().unwrap_or(0);
    if max_area == 0 {
        return Err("뇌를 찾지 못했습니다 (DWI 신호가 너무 약하거나 머리 영상이 아님).".into());
    }
    // 2. references
    let mut ref_dwi = vec![0.0f32; n];
    let mut ref_adc = vec![0.0f32; n];
    let (mut gd, mut ga) = (Vec::new(), Vec::new());
    for z in 0..n {
        if area[z] == 0 {
            continue;
        }
        let (mut vd, mut va) = (Vec::new(), Vec::new());
        for i in 0..np {
            let k = z * np + i;
            if mask[k] && (400.0..1300.0).contains(&sm_adc[k]) {
                vd.push(sm_dwi[k]);
                va.push(sm_adc[k]);
            }
        }
        if vd.len() >= 300 {
            ref_dwi[z] = median(&mut vd);
            ref_adc[z] = median(&mut va);
            gd.push(ref_dwi[z]);
            ga.push(ref_adc[z]);
        }
    }
    if gd.is_empty() {
        return Err("정상 뇌 실질(ADC 400–1300)을 찾지 못했습니다. ADC 단위나 영상 지정을 확인하세요.".into());
    }
    let (gdm, gam) = (median(&mut gd.clone()), median(&mut ga.clone()));
    if !(500.0..=1300.0).contains(&gam) {
        notes.push(format!("정상 실질 ADC 중앙값 {gam:.0} ×10⁻⁶ mm²/s — 보통 700–900입니다. ADC 영상·단위를 확인하세요."));
    }
    for z in 0..n {
        if area[z] > 0 && ref_dwi[z] == 0.0 {
            ref_dwi[z] = gdm;
            ref_adc[z] = gam;
        }
    }
    // 3. symmetry axis: common tilt from the big slices, centre per slice
    let mut tans = Vec::new();
    for z in 0..n {
        if area[z] as f64 >= max_area as f64 * 0.6 && ref_dwi[z] > 0.0 {
            let img: Vec<f32> = sm_dwi[z * np..(z + 1) * np].iter().map(|v| v / ref_dwi[z]).collect();
            if let Some((a, _)) = find_axis(&img, &mask[z * np..(z + 1) * np], w, h, None) {
                tans.push(a.tan);
            }
        }
    }
    let tan = if tans.is_empty() { 0.0 } else { median(&mut tans) };
    let mut axis = vec![None; n];
    for z in 0..n {
        if area[z] == 0 || ref_dwi[z] == 0.0 {
            continue;
        }
        let img: Vec<f32> = sm_dwi[z * np..(z + 1) * np].iter().map(|v| v / ref_dwi[z]).collect();
        axis[z] = find_axis(&img, &mask[z * np..(z + 1) * np], w, h, Some(tan)).map(|a| a.0);
    }
    // 4. voxel classes
    // 1 seed, 2 grow, 3 shine
    let mut cls = vec![0u8; np * n];
    for z in 0..n {
        if area[z] == 0 {
            continue;
        }
        let (rd, ra) = (ref_dwi[z].max(1e-6), ref_adc[z].max(1.0));
        for i in 0..np {
            let k = z * np + i;
            if !mask[k] {
                continue;
            }
            let (dv, av) = (sm_dwi[k] / rd, sm_adc[k]);
            if av <= 30.0 {
                continue;
            }
            if dv >= RDWI_SEED && av < ADC_CORE {
                cls[k] = 1;
            } else if dv >= RDWI_GROW && av < ADC_CORE.max(700.0).max(RADC_GROW * ra) {
                cls[k] = 2;
            } else if dv >= RDWI_HIGH && av < 3000.0 {
                // bright on DWI but ADC not low enough for restriction: listed and coloured
                // as DWI high signal / T2 shine-through
                cls[k] = 3;
            }
        }
    }
    // 5. 3-D components: in-plane 8-neighbours, 3×3 on the slices above and below
    let mut lab = vec![0u16; np * n];
    let mut lesions: Vec<Lesion> = Vec::new();
    let mut comp_id = vec![0u32; np * n];
    let mut next = 0u32;
    let b0_ref: Option<Vec<f32>> = inp.b0.as_ref().map(|b0| {
        (0..n)
            .map(|z| {
                let mut v: Vec<f32> = (0..np).filter(|i| mask[z * np + i] && (400.0..1300.0).contains(&sm_adc[z * np + i])).map(|i| b0.data[z * np + i]).collect();
                median(&mut v)
            })
            .collect()
    });
    let vox_ml = d.sx * d.sy * d.sz / 1000.0;
    for start in 0..np * n {
        if comp_id[start] != 0 || cls[start] == 0 {
            continue;
        }
        let want_shine = cls[start] == 3;
        next += 1;
        let mut members = Vec::new();
        let mut st = vec![start];
        comp_id[start] = next;
        while let Some(k) = st.pop() {
            members.push(k);
            let z = k / np;
            let (x, y) = ((k % np) % w, (k % np) / w);
            for dz in -1i32..=1 {
                let zz = z as i32 + dz;
                if zz < 0 || zz >= n as i32 {
                    continue;
                }
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 || (dx == 0 && dy == 0 && dz == 0) {
                            continue;
                        }
                        let j = zz as usize * np + yy as usize * w + xx as usize;
                        let c = cls[j];
                        if comp_id[j] == 0 && c != 0 && ((c == 3) == want_shine) {
                            comp_id[j] = next;
                            st.push(j);
                        }
                    }
                }
            }
        }
        let seeds = members.iter().filter(|k| cls[**k] == 1).count();
        if want_shine {
            if members.len() < 12 {
                continue;
            }
        } else if seeds < 3 || members.len() < 5 {
            continue;
        }
        // statistics
        let mut per_z = vec![0usize; n];
        let (mut sd, mut sa) = (0.0f64, 0.0f64);
        let mut adcs = Vec::with_capacity(members.len());
        let (mut edge_n, mut contra_s, mut contra_n, mut sym_n, mut sym_t) = (0usize, 0.0f64, 0usize, 0usize, 0usize);
        let (mut b0s, mut b0n) = (0.0f64, 0usize);
        let (mut side_s, mut side_n) = (0.0f32, 0.0f32);
        let mut edges: Vec<Option<Vec<u16>>> = vec![None; n];
        for k in &members {
            let z = k / np;
            let i = k % np;
            let (x, y) = (i % w, i / w);
            per_z[z] += 1;
            sd += (sm_dwi[*k] / ref_dwi[z].max(1e-6)) as f64;
            sa += sm_adc[*k] as f64;
            adcs.push(sm_adc[*k]);
            let ed = edges[z].get_or_insert_with(|| edge_dist(&mask[z * np..(z + 1) * np], w, h, 8));
            let edge_px = (4.0 / d.sx.max(0.3)).round() as u16;
            if ed[i] <= edge_px.max(2) {
                edge_n += 1;
            }
            if let Some(ax) = axis[z] {
                side_s += (x as f32 - ax.x_at(y as f32)).signum();
                side_n += 1.0;
                let (u, v) = ax.mirror(x as f32, y as f32);
                let (u, v) = (u.round() as isize, v.round() as isize);
                if u >= 0 && v >= 0 && (u as usize) < w && (v as usize) < h {
                    let j = z * np + v as usize * w + u as usize;
                    if mask[j] {
                        contra_s += sm_adc[j] as f64;
                        contra_n += 1;
                        sym_t += 1;
                        if cls[j] == 1 || cls[j] == 2 {
                            sym_n += 1;
                        }
                    }
                }
            }
            if let (Some(b0), Some(r)) = (&inp.b0, &b0_ref) {
                if r[z] > 0.0 {
                    b0s += (b0.data[*k] / r[z]) as f64;
                    b0n += 1;
                }
            }
        }
        let m = members.len();
        let z0 = per_z.iter().position(|c| *c > 0).unwrap_or(0);
        let z1 = n - 1 - per_z.iter().rev().position(|c| *c > 0).unwrap_or(0);
        let peak_z = (0..n).max_by_key(|z| per_z[*z]).unwrap_or(z0);
        let (mut pcx, mut pcy, mut pc) = (0.0f32, 0.0f32, 0.0f32);
        for k in &members {
            if k / np == peak_z {
                pcx += ((k % np) % w) as f32;
                pcy += ((k % np) / w) as f32;
                pc += 1.0;
            }
        }
        let adc_mean = (sa / m as f64) as f32;
        let adc_p10 = pct(&mut adcs, 0.1);
        let adc_contra = (contra_n * 2 >= m).then(|| (contra_s / contra_n as f64) as f32);
        let radc = adc_contra.map(|c| adc_mean / c.max(1.0));
        let edge_frac = edge_n as f32 / m as f32;
        let base_slice = (z0..=z1).all(|z| (area[z] as f64) < max_area as f64 * 0.55);
        let symmetric = sym_t > 0 && sym_n as f32 >= 0.3 * sym_t as f32 && !want_shine;
        let b0_void = b0n > 0 && (b0s / b0n as f64) < 0.5;
        let rflair = inp.flair.as_ref().and_then(|f| {
            let (mut a, mut an, mut c, mut cn) = (0.0f64, 0usize, 0.0f64, 0usize);
            for k in &members {
                let z = k / np;
                let i = k % np;
                if f.data[*k] <= 0.0 {
                    continue;
                }
                a += f.data[*k] as f64;
                an += 1;
                if let Some(ax) = axis[z] {
                    let (u, v) = ax.mirror((i % w) as f32, (i / w) as f32);
                    let (u, v) = (u.round() as isize, v.round() as isize);
                    if u >= 0 && v >= 0 && (u as usize) < w && (v as usize) < h {
                        let j = z * np + v as usize * w + u as usize;
                        if f.data[j] > 0.0 {
                            c += f.data[j] as f64;
                            cn += 1;
                        }
                    }
                }
            }
            (an * 2 >= m && cn * 2 >= m).then(|| ((a / an as f64) / (c / cn as f64).max(1e-6)) as f32)
        });
        // score
        let mut score = 100i32;
        let mut reasons = Vec::new();
        let (kind, verdict);
        if want_shine {
            kind = Kind::ShineThrough;
            verdict = Verdict::Shine;
            score = 0;
            reasons.push(format!("DWI는 밝지만 ADC {adc_mean:.0}로 낮지 않음 → 확산 제한 아님 (만성·아급성 병변, 부종 등)"));
        } else {
            kind = Kind::Restricted;
            if adc_mean >= ADC_CORE {
                score -= 15;
                reasons.push(format!("평균 ADC {adc_mean:.0} ≥ 620 (약한 제한)"));
            }
            match radc {
                Some(r) if r >= 0.9 => {
                    score -= 55;
                    reasons.push(format!("반대편 ADC와 비슷함 (rADC {r:.2})"));
                }
                Some(r) if r >= 0.8 => {
                    score -= 25;
                    reasons.push(format!("반대편 대비 ADC 감소 작음 (rADC {r:.2})"));
                }
                Some(_) => {}
                None => {
                    score -= 10;
                    reasons.push("반대편 비교 불가".into());
                }
            }
            if base_slice && edge_frac > 0.4 {
                score -= 35;
                reasons.push("두개저 슬라이스의 뇌 가장자리 — 자화율 인공물 흔한 곳".into());
            } else if edge_frac > 0.6 {
                score -= 15;
                reasons.push("대부분 뇌 가장자리에 있음".into());
            }
            if symmetric {
                score -= 20;
                reasons.push("좌우 같은 위치에도 있음 (대칭 인공물·정상 변이 가능, 양측 경색도 가능)".into());
            }
            if b0_void {
                score -= 30;
                reasons.push("b0 신호 소실 (출혈·석회·공기 — ADC 신뢰 낮음)".into());
            }
            if m <= 8 && z0 == z1 {
                score -= 15;
                reasons.push("아주 작음 (한 슬라이스, ≤ 8화소)".into());
            }
            verdict = if score >= 70 {
                Verdict::Likely
            } else if score >= 45 {
                Verdict::Suspect
            } else {
                Verdict::Artifact
            };
        }
        let li = lesions.len() as u16 + 1;
        for k in &members {
            lab[*k] = li;
        }
        lesions.push(Lesion {
            kind,
            voxels: m,
            vol_ml: m as f64 * vox_ml,
            z0,
            z1,
            peak_z,
            peak_area_mm2: per_z[peak_z] as f64 * d.sx * d.sy,
            cx: pcx / pc.max(1.0),
            cy: pcy / pc.max(1.0),
            rdwi: (sd / m as f64) as f32,
            adc_mean,
            adc_p10,
            adc_contra,
            radc,
            rflair,
            img_side: if side_n == 0.0 { 0 } else if side_s / side_n > 0.3 { 1 } else if side_s / side_n < -0.3 { -1 } else { 0 },
            edge_frac,
            base_slice,
            symmetric,
            b0_void,
            score: score.clamp(0, 100),
            verdict,
            reasons,
        });
    }
    // largest extent on one axial cut first (labels follow); ties: restriction, score, volume
    let mut order: Vec<usize> = (0..lesions.len()).collect();
    order.sort_by(|a, b| {
        let (la, lb) = (&lesions[*a], &lesions[*b]);
        lb.peak_area_mm2
            .total_cmp(&la.peak_area_mm2)
            .then((lb.kind == Kind::Restricted).cmp(&(la.kind == Kind::Restricted)))
            .then(lb.score.cmp(&la.score))
            .then(lb.voxels.cmp(&la.voxels))
    });
    let mut remap = vec![0u16; lesions.len() + 1];
    for (new, old) in order.iter().enumerate() {
        remap[*old + 1] = new as u16 + 1;
    }
    for l in lab.iter_mut() {
        *l = remap[*l as usize];
    }
    let lesions: Vec<Lesion> = order.into_iter().map(|i| lesions[i].clone()).collect();
    if inp.b0.is_none() {
        notes.push("b0 영상이 없어 신호 소실(출혈·석회) 검사는 하지 않았습니다.".into());
    }
    Ok(InfResult { w, h, n, sx: d.sx, sy: d.sy, sz: d.sz, mask, lab, lesions, axis, ref_dwi, ref_adc, notes })
}

// ------------------------------------------------------------------------------------------
// ADC gauge (normal / abnormal ranges, for the point check)
// ------------------------------------------------------------------------------------------

/// Gauge scale, ×10⁻⁶ mm²/s; values above are drawn at the right end.
pub const GAUGE_MAX: f32 = 2400.0;

/// ADC ranges of adult brain, ×10⁻⁶ mm²/s: (from, to, label, colour). Normal parenchyma
/// is about 700–1100 (white matter ~700–800, grey matter ~800–1000); below 620 is the
/// ischaemic core (RAPID), 620–700 a borderline band; above ~1400 fast diffusion
/// (chronic infarct / encephalomalacia, vasogenic oedema), CSF ~3000.
pub const ADC_ZONES: [(f32, f32, &str, (u8, u8, u8)); 5] = [
    (0.0, ADC_CORE, "확산 제한 (급성 경색 핵심)", (225, 45, 45)),
    (ADC_CORE, 700.0, "경계 (약한 제한)", (245, 150, 40)),
    (700.0, 1100.0, "정상 뇌 실질", (60, 190, 90)),
    (1100.0, 1400.0, "약간 증가 (부종·신경교증)", (150, 200, 230)),
    (1400.0, GAUGE_MAX, "증가 (만성 경색·연화·부종·뇌척수액)", (70, 120, 230)),
];

/// The range an ADC value falls in: (label, colour).
pub fn adc_zone(adc: f32) -> (&'static str, (u8, u8, u8)) {
    for z in ADC_ZONES {
        if adc < z.1 {
            return (z.2, z.3);
        }
    }
    let z = ADC_ZONES[ADC_ZONES.len() - 1];
    (z.2, z.3)
}

// ------------------------------------------------------------------------------------------
// point check
// ------------------------------------------------------------------------------------------

pub struct Probe {
    pub x: usize,
    pub y: usize,
    pub z: usize,
    pub rdwi: f32,
    pub adc: f32,
    pub radc_ref: f32,
    pub adc_contra: Option<f32>,
    pub radc_contra: Option<f32>,
    pub b0_ratio: Option<f32>,
    pub rflair: Option<f32>,
    pub lesion: Option<usize>,
    pub verdict: String,
    pub detail: String,
    /// 0 normal, 1 restricted, 2 shine, 3 uncertain
    pub level: u8,
}

fn mean_box(v: &[f32], w: usize, h: usize, x: usize, y: usize, r: usize, m: Option<&[bool]>) -> Option<f32> {
    let (mut a, mut c) = (0.0f32, 0.0f32);
    for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
        for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
            let i = yy * w + xx;
            if m.map(|m| m[i]).unwrap_or(true) && v[i] > 0.0 {
                a += v[i];
                c += 1.0;
            }
        }
    }
    (c > 0.0).then(|| a / c)
}

/// Is the voxel (x, y) of slice z (and its 3×3 neighbourhood) restricted?
pub fn probe(inp: &Input, res: &InfResult, x: usize, y: usize, z: usize) -> Option<Probe> {
    let (w, h, n) = (res.w, res.h, res.n);
    if x >= w || y >= h || z >= n {
        return None;
    }
    let np = w * h;
    let i = y * w + x;
    let in_brain = res.mask[z * np + i];
    let dwi = mean_box(inp.dwi.slice(z), w, h, x, y, 1, None).unwrap_or(0.0);
    let adc = mean_box(inp.adc.slice(z), w, h, x, y, 1, None).unwrap_or(0.0);
    let rd = res.ref_dwi[z];
    let ra = res.ref_adc[z];
    let rdwi = if rd > 0.0 { dwi / rd } else { 0.0 };
    let radc_ref = if ra > 0.0 { adc / ra } else { 0.0 };
    let (mut adc_contra, mut radc_contra, mut rflair) = (None, None, None);
    if let Some(ax) = res.axis[z] {
        let (u, v) = ax.mirror(x as f32, y as f32);
        if u >= 0.0 && v >= 0.0 && (u.round() as usize) < w && (v.round() as usize) < h {
            let (u, v) = (u.round() as usize, v.round() as usize);
            adc_contra = mean_box(inp.adc.slice(z), w, h, u, v, 2, Some(&res.mask[z * np..(z + 1) * np]));
            radc_contra = adc_contra.map(|c| adc / c.max(1.0));
            if let Some(f) = &inp.flair {
                let a = mean_box(f.slice(z), w, h, x, y, 1, None);
                let b = mean_box(f.slice(z), w, h, u, v, 2, None);
                if let (Some(a), Some(b)) = (a, b) {
                    rflair = Some(a / b.max(1e-6));
                }
            }
        }
    }
    let b0_ratio = inp.b0.as_ref().and_then(|b0| {
        let mut vals: Vec<f32> = (0..np).filter(|k| res.mask[z * np + k] && (400.0..1300.0).contains(&inp.adc.data[z * np + k])).map(|k| b0.data[z * np + k]).collect();
        let r = median(&mut vals);
        let v = mean_box(b0.slice(z), w, h, x, y, 1, None)?;
        (r > 0.0).then(|| v / r)
    });
    let lesion = match res.lab[z * np + i] {
        0 => None,
        l => Some(l as usize - 1),
    };
    let dwi_high = rdwi >= RDWI_GROW;
    // low = below the core threshold, or clearly below this slice's normal parenchyma; the
    // opposite side only confirms (it may be CSF with a much higher ADC)
    let adc_low = adc < ADC_CORE || radc_ref < RADC_GROW || (radc_ref < 0.9 && radc_contra.map(|r| r < 0.8).unwrap_or(false));
    let adc_high = adc > 1.3 * ra.max(1.0);
    let (verdict, level, mut detail) = if !in_brain {
        ("뇌 밖이거나 뇌 가장자리 — 판정하지 않음".to_string(), 3u8, "마스크 밖 (두피·뼈·공기 또는 가장자리 2 mm).".to_string())
    } else if b0_ratio.map(|b| b < 0.5).unwrap_or(false) {
        ("신호 소실 — 출혈·석회·공기 가능, ADC 신뢰 낮음".into(), 3, "b0가 주변 실질의 절반 미만입니다. T2*/SWI로 확인하세요.".into())
    } else if dwi_high && adc_low {
        let strong = rdwi >= RDWI_SEED && adc < ADC_CORE;
        (
            if strong { "확산 제한 — 급성 경색에 맞음".into() } else { "약한 확산 제한 — 급성 경색 가능 (경계부·초기·소량)".into() },
            1,
            "DWI 밝음 + ADC 낮음 = 진짜 확산 제한. 시기: 수 시간–약 1주 (ADC 가성정상화 1–2주).".into(),
        )
    } else if dwi_high && !adc_low {
        ("T2 shine-through — 확산 제한 아님".into(), 2, "DWI는 밝지만 ADC가 낮지 않습니다: 아급성 후기·만성 병변, 혈관성 부종, 탈수초 등.".into())
    } else if adc_low && !dwi_high {
        ("ADC만 낮음 — 경색 근거 부족".into(), 3, "DWI가 밝지 않은 낮은 ADC는 잡음·인공물·T2 어두운 조직(출혈, 철분)일 수 있습니다.".into())
    } else if adc_high {
        ("ADC 증가 — 급성 경색 아님 (만성 경색·연화, 부종, 뇌척수액)".into(), 0, "확산이 오히려 빠릅니다.".into())
    } else {
        ("정상 범위 — 확산 제한 없음".into(), 0, "DWI·ADC 모두 같은 슬라이스 정상 실질과 비슷합니다.".into())
    };
    if level == 1 {
        if let Some(r) = rflair {
            if r < RFLAIR_MISMATCH {
                detail += &format!(" FLAIR 반대편 대비 {r:.2} — DWI–FLAIR 불일치: 발병 4.5시간 이내일 수 있음.");
            } else {
                detail += &format!(" FLAIR 반대편 대비 {r:.2} — FLAIR도 밝음: 대개 4.5시간 이상 경과.");
            }
        }
    }
    Some(Probe { x, y, z, rdwi, adc, radc_ref, adc_contra, radc_contra, b0_ratio, rflair, lesion, verdict, detail, level })
}

// ------------------------------------------------------------------------------------------
// series recognition
// ------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct SerInfo {
    pub uid: String,
    pub desc: String,
    pub image_type: String,
    pub is_adc_kind: bool,
    pub geom: Option<Geom>,
    pub bvals: Vec<Option<f64>>,
}

#[derive(Clone, Default, Debug)]
pub struct Picks {
    pub dwi: Option<String>,
    pub adc: Option<String>,
    pub flair: Option<String>,
    pub why: Vec<String>,
}

fn same_grid(a: &Option<Geom>, b: &Option<Geom>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.parallel_to(b) && a.rows == b.rows && a.cols == b.cols && (a.col_sp - b.col_sp).abs() < 0.05,
        _ => false,
    }
}

fn is_axial(g: &Option<Geom>) -> bool {
    g.map(|g| g.normal()[2].abs() > 0.7).unwrap_or(true)
}

/// Which series is the DWI, which the ADC (and an axial FLAIR) — from descriptions, Image
/// Type, b-values and geometry. `None` where nothing fits; the person then picks.
pub fn pick(list: &[SerInfo]) -> Picks {
    let mut p = Picks::default();
    let low = |s: &str| s.to_lowercase();
    let adc_like = |s: &SerInfo| {
        let d = low(&s.desc);
        let t = low(&s.image_type);
        let bad = ["eadc", "exp", "fa ", "colfa", "tensor", "trace"].iter().any(|b| d.contains(b)) || t.contains("exp");
        !bad && (s.is_adc_kind || t.contains("adc") || d.contains("adc") || d.contains("apparent diff"))
    };
    // ADC candidates
    let adcs: Vec<&SerInfo> = list.iter().filter(|s| adc_like(s)).collect();
    // DWI candidates
    let mut best: Option<(i32, &SerInfo)> = None;
    for s in list {
        if adc_like(s) {
            continue;
        }
        let d = low(&s.desc);
        let t = low(&s.image_type);
        if ["eadc", "exp", "colfa", " fa", "fa map", "tensor"].iter().any(|b| d.contains(b)) || t.contains("exp") || t.contains("\\fa") {
            continue;
        }
        let bmax = s.bvals.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
        let has_b0 = s.bvals.iter().flatten().any(|b| *b < 50.0);
        let mut sc = 0;
        let named = ["dwi", "diff", "trace", "b1000", "b 1000", "b-1000", "b=1000", "ep2d_d", "dw ", "isotropic"].iter().any(|k| d.contains(k)) || t.contains("diffusion");
        if named {
            sc += 4;
        }
        if bmax >= 500.0 {
            sc += 5;
            if has_b0 {
                sc += 1;
            }
        }
        if sc == 0 {
            continue;
        }
        if is_axial(&s.geom) {
            sc += 2;
        }
        if adcs.iter().any(|a| same_grid(&a.geom, &s.geom)) {
            sc += 3;
        }
        if best.map(|b| sc > b.0).unwrap_or(true) {
            best = Some((sc, s));
        }
    }
    if let Some((_, s)) = best {
        p.dwi = Some(s.uid.clone());
        p.why.push(format!("DWI: {} (이름·b값)", s.desc));
        // the ADC on the same grid first
        let a = adcs.iter().find(|a| same_grid(&a.geom, &s.geom)).or_else(|| adcs.iter().find(|a| a.geom.zip(s.geom).map(|(x, y)| x.parallel_to(&y)).unwrap_or(false))).or(adcs.first());
        if let Some(a) = a {
            p.adc = Some(a.uid.clone());
            p.why.push(format!("ADC: {}", a.desc));
        }
    } else if let Some(a) = adcs.first() {
        p.adc = Some(a.uid.clone());
        p.why.push(format!("ADC: {}", a.desc));
    }
    // axial FLAIR parallel to the DWI, pre-contrast first
    let dg = p.dwi.as_ref().and_then(|u| list.iter().find(|s| &s.uid == u)).and_then(|s| s.geom);
    let mut fb: Option<(i32, &SerInfo)> = None;
    for s in list {
        let d = low(&s.desc);
        if !d.contains("flair") {
            continue;
        }
        let mut sc = 0;
        if let (Some(a), Some(b)) = (dg, s.geom) {
            if !a.parallel_to(&b) {
                continue;
            }
            sc += 3;
        } else if is_axial(&s.geom) {
            sc += 2;
        }
        if ["ce", "+c", "gd", "post", "contrast", "c+"].iter().any(|k| d.split(|c: char| !c.is_alphanumeric() && c != '+').any(|w| w == *k)) {
            sc -= 3;
        }
        if fb.map(|b| sc > b.0).unwrap_or(true) {
            fb = Some((sc, s));
        }
    }
    p.flair = fb.map(|x| x.1.uid.clone());
    p
}

/// Content check of one middle image (for series the names do not explain, e.g. the panes
/// of a 2×2 layout): (CSF bright?, median of the head). DWI b≥500: CSF dark; ADC / b0 /
/// T2: CSF bright.
pub fn content_stats(px: &[f32], w: usize, h: usize) -> Option<(f32, f32)> {
    if w < 32 || h < 32 || px.len() < w * h {
        return None;
    }
    let sm = smooth(px, w, h, None);
    let t = otsu(&sm);
    if t <= 0.0 {
        return None;
    }
    let m = largest_filled(&sm.iter().map(|v| *v > t * 0.5).collect::<Vec<_>>(), w, h);
    let mut all: Vec<f32> = (0..w * h).filter(|i| m[*i]).map(|i| sm[i]).collect();
    if all.len() < 200 {
        return None;
    }
    let med = median(&mut all);
    // centre box: ventricles
    let (mut sx, mut sy, mut c) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..w * h {
        if m[i] {
            sx += (i % w) as f32;
            sy += (i / w) as f32;
            c += 1.0;
        }
    }
    let (cx, cy) = (sx / c, sy / c);
    let r = (c.sqrt() * 0.18) as isize;
    let mut cen = Vec::new();
    for y in (cy as isize - r).max(0)..(cy as isize + r).min(h as isize) {
        for x in (cx as isize - r).max(0)..(cx as isize + r).min(w as isize) {
            let i = y as usize * w + x as usize;
            if m[i] {
                cen.push(sm[i]);
            }
        }
    }
    let p95 = pct(&mut cen, 0.95);
    Some((p95 / med.max(1e-9), med))
}

/// Does a head median look like an ADC in any common unit?
pub fn adc_units_plausible(med: f32) -> bool {
    (300.0..=2000.0).contains(&med) || (0.3..=2.0).contains(&med) || (3e-4..=2e-3).contains(&med)
}


// ------------------------------------------------------------------------------------------
// building the input from decoded images (used by the viewer and the command-line report)
// ------------------------------------------------------------------------------------------

/// One decoded image.
pub struct Img {
    pub geom: Geom,
    pub b: Option<f64>,
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

pub struct Built {
    pub input: Input,
    /// plane of every slice of the analysis grid (the high-b DWI images)
    pub grid: Vec<Geom>,
    pub notes: Vec<String>,
    /// where the ADC came from
    pub adc_src: String,
}

fn mean_of(v: &[f32]) -> f32 {
    v.iter().sum::<f32>() / v.len().max(1) as f32
}

/// Split the DWI series into high-b and b0 images (by b-value, else by brightness at the same
/// position), resample ADC / FLAIR onto the high-b planes, compute the ADC if there is none.
pub fn build(dwi: Vec<Img>, adc: Option<Vec<Img>>, flair: Option<Vec<Img>>) -> Result<Built, String> {
    let mut notes = Vec::new();
    if dwi.is_empty() {
        return Err("DWI 영상이 없습니다.".into());
    }
    let n0 = dwi[0].geom.normal();
    let pos = |g: &Geom| g.position_along(n0);
    let has_b = dwi.iter().filter(|i| i.b.is_some()).count() * 2 > dwi.len();
    let mut high: Vec<&Img> = Vec::new();
    let mut low: Vec<&Img> = Vec::new();
    let mut b = 1000.0;
    if has_b {
        let bmax = dwi.iter().filter_map(|i| i.b).fold(0.0f64, f64::max);
        if bmax < 300.0 {
            return Err(format!("이 시리즈의 가장 높은 b값이 {bmax:.0}입니다 (확산 강조 영상은 b ≥ 500 필요)."));
        }
        b = bmax;
        for i in &dwi {
            match i.b {
                Some(v) if (v - bmax).abs() < 1.0 => high.push(i),
                Some(v) if v < 50.0 => low.push(i),
                _ => {}
            }
        }
        let others: Vec<f64> = {
            let mut o: Vec<f64> = dwi.iter().filter_map(|i| i.b).filter(|v| *v >= 50.0 && (v - bmax).abs() >= 1.0).collect();
            o.dedup_by(|a, b| (*a - *b).abs() < 1.0);
            o
        };
        if !others.is_empty() {
            notes.push(format!("b값 {:.0} 영상은 쓰지 않았습니다 (b0와 b{bmax:.0}만 사용).", others[0]));
        }
    } else {
        // group by position; at a position with two images the brighter one is b0
        let mut idx: Vec<usize> = (0..dwi.len()).collect();
        idx.sort_by(|a, c| pos(&dwi[*a].geom).partial_cmp(&pos(&dwi[*c].geom)).unwrap_or(std::cmp::Ordering::Equal));
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for i in idx {
            match groups.last_mut() {
                Some(g) if (pos(&dwi[g[0]].geom) - pos(&dwi[i].geom)).abs() < 0.1 => g.push(i),
                _ => groups.push(vec![i]),
            }
        }
        let two = groups.iter().filter(|g| g.len() >= 2).count() * 2 > groups.len();
        for g in &groups {
            if two && g.len() >= 2 {
                let mut gg = g.clone();
                gg.sort_by(|a, c| mean_of(&dwi[*c].px).partial_cmp(&mean_of(&dwi[*a].px)).unwrap_or(std::cmp::Ordering::Equal));
                low.push(&dwi[gg[0]]);
                high.push(&dwi[*gg.last().unwrap()]);
            } else {
                high.push(&dwi[g[0]]);
            }
        }
        notes.push(if two { "b값 태그가 없어 같은 위치의 밝은 영상을 b0, 어두운 영상을 고 b값으로 보았습니다 (b = 1000 가정).".into() } else { "b값 태그가 없어 모든 영상을 고 b값(b = 1000 가정)으로 보았습니다.".into() });
    }
    high.sort_by(|a, c| pos(&a.geom).partial_cmp(&pos(&c.geom)).unwrap_or(std::cmp::Ordering::Equal));
    high.dedup_by(|a, c| (pos(&a.geom) - pos(&c.geom)).abs() < 0.1);
    if high.len() < 3 {
        return Err("고 b값 DWI 영상이 3장 미만입니다.".into());
    }
    let (w, h) = (high[0].w, high[0].h);
    high.retain(|i| i.w == w && i.h == h);
    let grid: Vec<Geom> = high.iter().map(|i| i.geom).collect();
    let mut d: Vec<f64> = grid.windows(2).map(|p| (pos(&p[1]) - pos(&p[0])).abs()).collect();
    d.sort_by(|a, c| a.partial_cmp(c).unwrap_or(std::cmp::Ordering::Equal));
    let sz = d.get(d.len() / 2).copied().unwrap_or(5.0).max(0.5);
    let mut dv = Vol::new(w, h, high.len(), grid[0].col_sp, grid[0].row_sp, sz);
    for (z, i) in high.iter().enumerate() {
        dv.slice_mut(z).copy_from_slice(&i.px[..w * h]);
    }
    let max_d = (sz / 2.0).max(1.5);
    let b0 = if low.is_empty() {
        None
    } else {
        let src: Vec<Src> = low.iter().map(|i| Src { geom: i.geom, w: i.w, h: i.h, px: &i.px }).collect();
        let (mut v, hit) = resample(&src, &grid, w, h, max_d);
        v.sz = sz;
        (hit * 2 >= grid.len()).then_some(v)
    };
    let adc_src;
    let adc_vol = match adc {
        Some(a) if !a.is_empty() => {
            let src: Vec<Src> = a.iter().map(|i| Src { geom: i.geom, w: i.w, h: i.h, px: &i.px }).collect();
            let (mut v, hit) = resample(&src, &grid, w, h, max_d);
            if hit * 2 < grid.len() {
                return Err(format!("ADC 영상이 DWI와 같은 위치에 {hit}/{}장뿐입니다. 같은 검사의 축상 ADC인지 확인하세요.", grid.len()));
            }
            if hit < grid.len() {
                notes.push(format!("ADC가 없는 DWI 슬라이스 {}장은 분석에서 빠집니다.", grid.len() - hit));
            }
            let f = adc_unit_factor(&v, None);
            if f != 1.0 {
                for x in v.data.iter_mut() {
                    *x *= f as f32;
                }
                notes.push(format!("ADC 값에 ×{f:.0}을 곱해 ×10⁻⁶ mm²/s로 맞췄습니다."));
            }
            v.sz = sz;
            adc_src = "ADC 시리즈".into();
            v
        }
        _ => {
            let Some(b0) = &b0 else {
                return Err("ADC 시리즈가 없고 DWI에 b0 영상도 없어 ADC를 구할 수 없습니다. 리본에서 ADC를 지정하세요.".into());
            };
            adc_src = format!("b0·b{b:.0}에서 계산 (ln(S0/Sb)/b)");
            compute_adc(b0, &dv, b)
        }
    };
    let flair_vol = flair.and_then(|f| {
        let src: Vec<Src> = f.iter().map(|i| Src { geom: i.geom, w: i.w, h: i.h, px: &i.px }).collect();
        let (mut v, hit) = resample(&src, &grid, w, h, max_d.max(2.5));
        v.sz = sz;
        if hit * 2 < grid.len() {
            notes.push("FLAIR가 DWI와 같은 면에 충분히 없어 DWI–FLAIR 비교는 하지 않았습니다.".into());
            None
        } else {
            Some(v)
        }
    });
    Ok(Built { input: Input { dwi: dv, b0, adc: adc_vol, flair: flair_vol, b }, grid, notes, adc_src })
}

/// Command line: `--infarct-report <folder>` — pick, analyse and print, without a window.
pub fn report(root: &std::path::Path) -> String {
    use crate::dicom_load::{self, Pixels};
    let mut files = Vec::new();
    let mut skipped = 0;
    dicom_load::collect_files(root, &mut files, &mut skipped, 200_000);
    let mut heads: Vec<dicom_load::Header> = files.iter().filter_map(|f| dicom_load::read_header(f).ok()).filter(|h| h.rows > 0).collect();
    heads.sort_by_key(|h| (h.series_number.unwrap_or(0), h.instance_number.unwrap_or(0)));
    let mut uids: Vec<String> = Vec::new();
    for h in &heads {
        if !uids.contains(&h.series_uid) {
            uids.push(h.series_uid.clone());
        }
    }
    let list: Vec<SerInfo> = uids
        .iter()
        .map(|u| {
            let hs: Vec<&dicom_load::Header> = heads.iter().filter(|h| &h.series_uid == u).collect();
            let h0 = hs[0];
            let kind = crate::quant::detect(&h0.modality, &h0.series_desc, &h0.image_type, &h0.rwv_unit).0;
            SerInfo { uid: u.clone(), desc: h0.series_desc.clone(), image_type: h0.image_type.clone(), is_adc_kind: kind == crate::quant::MapKind::Adc, geom: h0.geoms.first().copied(), bvals: hs.iter().map(|h| h.b_value).collect() }
        })
        .collect();
    let p = pick(&list);
    let mut out = format!("series {}  picks: {:?}\n", list.len(), p.why);
    if std::env::var("DV_INFARCT_CONTENT").is_ok() {
        // what the pane recognition would see: CSF/median ratio and head median of a middle image
        for s in &list {
            let hs: Vec<&dicom_load::Header> = heads.iter().filter(|h| h.series_uid == s.uid).collect();
            let bmax = hs.iter().filter_map(|h| h.b_value).fold(0.0f64, f64::max);
            let hb: Vec<&&dicom_load::Header> = hs.iter().filter(|h| bmax < 300.0 || h.b_value.map(|b| (b - bmax).abs() < 1.0).unwrap_or(false)).collect();
            let Some(h) = hb.get(hb.len() / 2) else { continue };
            let st = dicom_load::decode_file(&h.path).ok().and_then(|img| {
                let f = img.frames.first()?;
                match &f.pixels {
                    Pixels::Mono(px) => content_stats(px, f.width as usize, f.height as usize),
                    _ => None,
                }
            });
            out += &format!("content {:<28} {:?}  adc-units {}\n", s.desc, st.map(|x| ((x.0 * 100.0).round() / 100.0, x.1.round())), st.map(|x| adc_units_plausible(x.1)).unwrap_or(false));
        }
    }
    let load =|u: &Option<String>| -> Option<Vec<Img>> {
        let u = u.as_ref()?;
        let mut v = Vec::new();
        for h in heads.iter().filter(|h| &h.series_uid == u) {
            let Ok(img) = dicom_load::decode_file(&h.path) else { continue };
            for (k, f) in img.frames.iter().enumerate() {
                let Some(g) = h.geoms.get(k).or(h.geoms.first()).copied() else { continue };
                if let Pixels::Mono(px) = &f.pixels {
                    v.push(Img { geom: g, b: h.b_value, w: f.width as usize, h: f.height as usize, px: px.clone() });
                }
            }
        }
        Some(v)
    };
    let Some(dwi) = load(&p.dwi) else {
        return out + "DWI 시리즈를 찾지 못했습니다.";
    };
    let mut built = match build(dwi, load(&p.adc), load(&p.flair)) {
        Ok(b) => b,
        Err(e) => return out + &e,
    };
    for t in inject_from_env(&mut built.input) {
        out += &t;
    }
    out += &format!("grid {}x{}x{}  sz {:.1} mm  ADC: {}  FLAIR: {}\n", built.input.dwi.w, built.input.dwi.h, built.input.dwi.n, built.input.dwi.sz, built.adc_src, built.input.flair.is_some());
    for nt in &built.notes {
        out += &format!("note: {nt}\n");
    }
    match analyze(&built.input) {
        Ok(r) => {
            for nt in &r.notes {
                out += &format!("note: {nt}\n");
            }
            let refs: Vec<String> = (0..r.n).map(|z| format!("{:.0}", r.ref_adc[z])).collect();
            out += &format!("ref ADC per slice: {}\n", refs.join(" "));
            let areas: Vec<String> = (0..r.n).map(|z| format!("{:.0}", r.mask[z * r.w * r.h..(z + 1) * r.w * r.h].iter().filter(|m| **m).count() as f64 * r.sx * r.sy / 100.0)).collect();
            out += &format!("brain cm2 per slice: {}\n", areas.join(" "));
            out += &format!("lesions {}\n", r.lesions.len());
            for (k, l) in r.lesions.iter().enumerate() {
                out += &format!(
                    "#{} {:?} {} score {} | {:.0} mm2 on cut | {} vox {:.2} mL slices {}-{} peak {} at ({:.0},{:.0}) side {} | rDWI {:.2} ADC {:.0} p10 {:.0} contra {:?} rADC {:?} rFLAIR {:?} edge {:.2} base {} sym {} void {} | {}\n",
                    k + 1, l.kind, l.verdict.ko(), l.score, l.peak_area_mm2, l.voxels, l.vol_ml, l.z0 + 1, l.z1 + 1, l.peak_z + 1, l.cx, l.cy, l.img_side, l.rdwi, l.adc_mean, l.adc_p10, l.adc_contra.map(|v| v.round()), l.radc.map(|v| (v * 100.0).round() / 100.0), l.rflair.map(|v| (v * 100.0).round() / 100.0), l.edge_frac, l.base_slice, l.symmetric, l.b0_void, l.reasons.join("; ")
                );
            }
            if let Ok(spec) = std::env::var("DV_PROBE") {
                // x,y,z (z counted from 1)
                let v: Vec<usize> = spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() == 3 {
                    if let Some(pr) = probe(&built.input, &r, v[0], v[1], v[2].saturating_sub(1)) {
                        out += &format!("probe ({},{},{}): {} | DWI×{:.2} ADC {:.0} contra {:?} {}\n", v[0], v[1], v[2], pr.verdict, pr.rdwi, pr.adc, pr.adc_contra.map(|x| x.round()), pr.detail);
                    }
                }
            }
            if let Ok(dir) = std::env::var("DV_INFARCT_PNG") {
                let _ = save_pngs(&built.input, &r, std::path::Path::new(&dir));
            }
        }
        Err(e) => out += &format!("error: {e}\n"),
    }
    out
}

/// Checks only — sensitivity on real anatomy: `DV_INFARCT_INJECT="x,y,z,r[;…]"` (z from 1)
/// makes a synthetic infarct (DWI ×1.8, ADC ×0.5, FLAIR unchanged) of radius r pixels on
/// slices z and z+1 of the analysis grid. Returns a line per lesion made.
pub fn inject_from_env(inp: &mut Input) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(spec) = std::env::var("DV_INFARCT_INJECT") else { return out };
    for part in spec.split(';') {
        let v: Vec<f32> = part.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if v.len() != 4 {
            continue;
        }
        let (cx, cy, z0, rr) = (v[0], v[1], v[2] as usize, v[3]);
        let (w, h, n) = (inp.dwi.w, inp.dwi.h, inp.dwi.n);
        for z in z0.saturating_sub(1)..(z0 + 1).min(n) {
            for y in 0..h {
                for x in 0..w {
                    if ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() <= rr {
                        let i = (z * h + y) * w + x;
                        inp.dwi.data[i] *= 1.8;
                        inp.adc.data[i] *= 0.5;
                    }
                }
            }
        }
        out.push(format!("injected synthetic lesion at ({cx},{cy}) slices {}-{} r {rr}
", z0, (z0 + 1).min(n)));
    }
    out
}

/// Check images: DWI | ADC per slice with the lesions outlined (command-line report only).
fn save_pngs(inp: &Input, r: &InfResult, dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let (w, h, np) = (r.w, r.h, r.w * r.h);
    let mut dmax: Vec<f32> = inp.dwi.data.clone();
    let dhi = pct(&mut dmax, 0.995).max(1.0);
    for z in 0..r.n {
        let mut img = image::RgbImage::new((w * 2) as u32, h as u32);
        for y in 0..h {
            for x in 0..w {
                let i = z * np + y * w + x;
                let g1 = ((inp.dwi.data[i] / dhi).clamp(0.0, 1.0) * 255.0) as u8;
                let g2 = ((inp.adc.data[i] / 2500.0).clamp(0.0, 1.0) * 255.0) as u8;
                let mut c1 = [g1, g1, g1];
                let mut c2 = [g2, g2, g2];
                let l = r.lab[i];
                if r.mask[i] && [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                    xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 || !r.mask[z * np + yy as usize * w + xx as usize]
                }) {
                    c1 = [0, 150, 70];
                }
                if l > 0 {
                    let edge = [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 || r.lab[z * np + yy as usize * w + xx as usize] != l
                    });
                    if edge {
                        let (a, b, c) = r.lesions[l as usize - 1].verdict.rgb();
                        c1 = [a, b, c];
                        c2 = [a, b, c];
                    }
                }
                if let Some(ax) = r.axis[z] {
                    if (x as f32 - ax.x_at(y as f32)).abs() < 0.5 && y % 4 == 0 {
                        c1 = [60, 200, 255];
                    }
                }
                img.put_pixel(x as u32, y as u32, image::Rgb(c1));
                img.put_pixel((x + w) as u32, y as u32, image::Rgb(c2));
            }
        }
        img.save(dir.join(format!("slice_{:02}.png", z + 1))).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phantom(lesion: bool, shine: bool) -> Input {
        let (w, h, n) = (96usize, 96usize, 6usize);
        let mut dwi = Vol::new(w, h, n, 2.0, 2.0, 5.0);
        let mut adc = Vol::new(w, h, n, 2.0, 2.0, 5.0);
        let mut b0 = Vol::new(w, h, n, 2.0, 2.0, 5.0);
        for z in 0..n {
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = (x as f32 - 48.0, y as f32 - 48.0);
                    let r = (dx * dx / 1600.0 + dy * dy / 1900.0).sqrt();
                    let i = (z * h + y) * w + x;
                    let noise = (((x * 7 + y * 13 + z * 3) % 11) as f32 - 5.0) * 0.01;
                    if r < 1.0 {
                        let ventricle = dx.abs() < 6.0 && dy.abs() < 10.0 && dx.abs() > 1.5;
                        let (d, a, s0) = if ventricle { (60.0, 3000.0, 900.0) } else { (200.0 * (1.0 + noise), 800.0 * (1.0 - noise), 400.0) };
                        dwi.data[i] = d;
                        adc.data[i] = a;
                        b0.data[i] = s0;
                    }
                }
            }
        }
        // lesion in the right image half on slices 2–3, shine in the left on slice 3
        for z in 2..4 {
            for y in 40..50 {
                for x in 62..70 {
                    let i = (z * h + y) * w + x;
                    if lesion {
                        dwi.data[i] = 420.0;
                        adc.data[i] = 420.0;
                    }
                }
                for x in 24..32 {
                    let i = (z * h + y) * w + x;
                    if shine && z == 3 {
                        dwi.data[i] = 400.0;
                        adc.data[i] = 1300.0;
                    }
                }
            }
        }
        Input { dwi, b0: Some(b0), adc, flair: None, b: 1000.0 }
    }

    #[test]
    fn finds_restricted_and_shine() {
        let inp = phantom(true, true);
        let r = analyze(&inp).unwrap();
        let restricted: Vec<_> = r.lesions.iter().filter(|l| l.kind == Kind::Restricted).collect();
        assert_eq!(restricted.len(), 1, "{:?}", r.lesions);
        let l = restricted[0];
        assert_eq!(l.verdict, Verdict::Likely, "{:?}", l);
        assert_eq!((l.z0, l.z1), (2, 3));
        assert!(l.radc.unwrap() < 0.7);
        assert_eq!(l.img_side, 1);
        assert!(r.lesions.iter().any(|l| l.kind == Kind::ShineThrough));
        // the point check agrees
        let p = probe(&inp, &r, 66, 45, 2).unwrap();
        assert_eq!(p.level, 1, "{}", p.verdict);
        let p = probe(&inp, &r, 28, 45, 3).unwrap();
        assert_eq!(p.level, 2, "{}", p.verdict);
        let p = probe(&inp, &r, 30, 60, 1).unwrap();
        assert_eq!(p.level, 0, "{}", p.verdict);
    }

    #[test]
    fn normal_brain_has_no_lesion() {
        let inp = phantom(false, false);
        let r = analyze(&inp).unwrap();
        assert!(r.lesions.is_empty(), "{:?}", r.lesions);
        let a = r.axis[3].unwrap();
        assert!((a.x_at(48.0) - 48.0).abs() < 2.0, "{a:?}");
    }

    #[test]
    fn computed_adc() {
        let mut b0 = Vol::new(1, 1, 1, 1.0, 1.0, 1.0);
        let mut d = b0.clone();
        b0.data[0] = 1000.0;
        d.data[0] = 1000.0 * (-1000.0f32 * 0.8e-3).exp();
        let a = compute_adc(&b0, &d, 1000.0);
        assert!((a.data[0] - 800.0).abs() < 1.0);
    }

    #[test]
    fn picks_ge_names() {
        let g = Some(Geom { ipp: [0.0; 3], row: [1.0, 0.0, 0.0], col: [0.0, 1.0, 0.0], row_sp: 0.94, col_sp: 0.94, rows: 256, cols: 256 });
        let s = |u: &str, d: &str, t: &str, adc: bool, b: Vec<Option<f64>>| SerInfo { uid: u.into(), desc: d.into(), image_type: t.into(), is_adc_kind: adc, geom: g, bvals: b };
        let list = vec![
            s("1", "AXL T2 FLAIR", "ORIGINAL", false, vec![None]),
            s("2", "Ax DWI ALL b1000", "ORIGINAL\\PRIMARY\\OTHER", false, vec![Some(1000.0), Some(0.0)]),
            s("3", "ADC (10^-6 mm?s)", "DERIVED\\PRIMARY\\DIFFUSION\\ADC", true, vec![Some(1000.0)]),
            s("4", "AXL T2 FLAIR  CE", "ORIGINAL", false, vec![None]),
        ];
        let p = pick(&list);
        assert_eq!(p.dwi.as_deref(), Some("2"));
        assert_eq!(p.adc.as_deref(), Some("3"));
        assert_eq!(p.flair.as_deref(), Some("1"));
    }
}
