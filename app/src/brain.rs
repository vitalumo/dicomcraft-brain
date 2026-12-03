//! CT brain analysis (rules only, no UI): intracranial cavity, CSF and brain parenchyma from
//! Hounsfield units, ventricles vs. extraventricular (sulcal / cisternal) CSF, an automatic
//! Evans index without landmarks, series volumes, literature reference values and a rule-based
//! reading that states every rule it used.
//!
//! Everything is deterministic: the same slices and settings always give the same numbers.
//! Nothing here is learned or guessed from a model; each step is a fixed threshold or geometry.
//!
//! Per axial slice:
//! 1. optional 3×3 median filter (CT noise in brain is a few HU; CSF and brain differ by ~20–30 HU);
//! 2. bone = HU ≥ `bone` (default 300). The bone mask is widened by one pixel to close hairline
//!    gaps, everything reachable from the image border without crossing it is "outside";
//! 3. intracranial cavity = the largest enclosed region (≥ 10 cm², soft-tissue median HU), grown
//!    back by the one pixel. A slice without a closed skull ring (skull base, foramen magnum,
//!    craniectomy) gets no cavity and is not counted — reported as such;
//! 4. inside the cavity: CSF = [`csf_lo`, `csf_hi`) HU, brain = [`csf_hi`, `dense`), hyperdense
//!    (blood / calcification possible) = [`dense`, `calc`), ≥ `calc` = calcification / bone,
//!    < `csf_lo` = fat / air (not brain, not CSF);
//! 5. CSF connected regions that come within `edge_mm` of the inner table (or are smaller than
//!    20 mm²) are extraventricular (sulci, fissures, cisterns); the others are ventricles;
//! 6. Evans index: the cavity's long axis (second moments) is the anterior–posterior axis, its
//!    sign taken from the DICOM orientation. Frontal horn width = the largest left–right extent of
//!    ventricle pixels (with pixels on both sides of the midline) in the anterior half of the
//!    ventricles; inner skull diameter = the largest left–right extent of the cavity, same slice,
//!    same direction. The series value is the slice with the widest frontal horns; both lines are
//!    returned so they can be drawn on the image and checked by eye.

pub const NB: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum BClass {
    Outside = 0,
    /// CSF in the ventricles
    Vent = 1,
    /// CSF in sulci / fissures / cisterns
    Ext = 2,
    Brain = 3,
    /// hyperdense parenchyma: acute blood or calcification possible
    Dense = 4,
    /// calcification / bone inside the cavity
    Calc = 5,
    /// fat / air inside the cavity
    Other = 6,
}

/// Continuous HU view inside the cavity: one hue (red) whose brightness and opacity follow a
/// logistic curve centred at 52 HU, so the 20–40 HU of brain stays a faint dark veil and the
/// 55–90 HU of clotted blood stands out bright. Below 18 HU (CSF, oedema, fat, air): nothing.
/// Above 100 HU (calcification, bone): a neutral grey so it is not read as blood.
pub const HU_RAMP_LO: f32 = 18.0;
pub const HU_RAMP_HI: f32 = 90.0;
pub fn blood_ramp(hu: f32) -> Option<(u8, u8, u8, u8)> {
    if hu < HU_RAMP_LO {
        return None;
    }
    if hu > 100.0 {
        return Some((200, 200, 205, 150));
    }
    let s = |h: f32| 1.0 / (1.0 + (-(h - 52.0) / 6.0).exp());
    let e = ((s(hu.min(HU_RAMP_HI)) - s(HU_RAMP_LO)) / (s(HU_RAMP_HI) - s(HU_RAMP_LO))).clamp(0.0, 1.0);
    // dark red → saturated red → light red: one hue, rising lightness
    let (r, g, b) = if e < 0.7 {
        let t = e / 0.7;
        (70.0 + 185.0 * t, 8.0 + 22.0 * t, 14.0 + 16.0 * t)
    } else {
        let t = (e - 0.7) / 0.3;
        (255.0, 30.0 + 180.0 * t, 30.0 + 160.0 * t)
    };
    // the veil over brain stays faint (alpha ~25 at 35 HU), blood nearly opaque
    Some((r as u8, g as u8, b as u8, (20.0 + 230.0 * e.powf(1.3)) as u8))
}

/// How far a slice's parenchyma median lies above the typical 33 HU (0–25 HU), from its
/// histogram; `None` when the slice has too little parenchyma to tell.
pub fn slice_shift(hist: &[u32]) -> Option<f64> {
    let n: u64 = hist.iter().map(|c| *c as u64).sum();
    if n < 2000 {
        return None;
    }
    let mut c = 0u64;
    for (i, k) in hist.iter().enumerate() {
        c += *k as u64;
        if c * 2 >= n {
            return Some((i as f64 + 0.5 - PARENCHYMA_TYPICAL).clamp(0.0, 25.0));
        }
    }
    None
}

pub const ALL: [BClass; NB] = [BClass::Outside, BClass::Vent, BClass::Ext, BClass::Brain, BClass::Dense, BClass::Calc, BClass::Other];

impl BClass {
    pub fn from_u8(v: u8) -> BClass {
        ALL.get(v as usize).copied().unwrap_or(BClass::Outside)
    }
    pub fn name(self) -> &'static str {
        match self {
            BClass::Outside => "두개강 밖",
            BClass::Vent => "뇌실 CSF",
            BClass::Ext => "뇌고랑·수조 CSF",
            BClass::Brain => "뇌 실질",
            BClass::Dense => "고음영 (출혈·석회 가능)",
            BClass::Calc => "석회·뼈",
            BClass::Other => "지방·공기",
        }
    }
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            BClass::Outside => (0, 0, 0),
            BClass::Vent => (40, 110, 255),
            BClass::Ext => (60, 220, 230),
            BClass::Brain => (235, 150, 170),
            BClass::Dense => (255, 140, 30),
            BClass::Calc => (245, 245, 250),
            BClass::Other => (250, 230, 80),
        }
    }
}

pub const HIST_N: usize = 128;

/// This scan's parenchyma reference: the median HU of brain + hyperdense voxels over all
/// closed slices. Scanners, kV and reconstruction shift brain HU by up to ~10 HU (dual-energy
/// mixed images, beam hardening near the skull base), so fixed blood thresholds misfire; this
/// lets them follow the scan. The mix of grey (~37–41 HU) and white matter (~25–32 HU) usually
/// gives 30–36 HU.
pub fn parenchyma_ref(sl: &[SliceSummary]) -> Option<f64> {
    let mut h = vec![0u64; HIST_N];
    for s in sl.iter().filter(|s| s.closed) {
        for (a, b) in h.iter_mut().zip(&s.hist) {
            *a += *b as u64;
        }
    }
    let n: u64 = h.iter().sum();
    if n < 1000 {
        return None;
    }
    let mut c = 0;
    for (i, k) in h.iter().enumerate() {
        c += k;
        if c * 2 >= n {
            return Some(i as f64 + 0.5);
        }
    }
    None
}

/// Percentiles (0–1) of the parenchyma histogram over all closed slices.
pub fn parenchyma_pct(sl: &[SliceSummary], ps: &[f64]) -> Vec<f64> {
    let mut h = vec![0u64; HIST_N];
    for s in sl.iter().filter(|s| s.closed) {
        for (a, b) in h.iter_mut().zip(&s.hist) {
            *a += *b as u64;
        }
    }
    let n: u64 = h.iter().sum::<u64>().max(1);
    ps.iter()
        .map(|p| {
            let mut c = 0;
            for (i, k) in h.iter().enumerate() {
                c += k;
                if c as f64 >= *p * n as f64 {
                    return i as f64 + 0.5;
                }
            }
            HIST_N as f64
        })
        .collect()
}

/// Typical parenchyma median the default thresholds were set against, HU.
pub const PARENCHYMA_TYPICAL: f64 = 33.0;

/// HU boundaries (ascending) and the CSF-location rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub csf_lo: f64,
    pub csf_hi: f64,
    /// lower bound of acute blood (also the hyperdense class), HU
    pub dense: f64,
    /// upper bound of acute blood = calcification from here, HU
    pub calc: f64,
    pub bone: f64,
    /// CSF regions coming this close to the inner table are extraventricular, mm
    pub edge_mm: f64,
    pub median: bool,
    /// hemorrhage candidates smaller than this are dropped, mL
    pub hem_min_ml: f64,
    /// a candidate whose mean HU is below this is not counted as blood, HU
    pub hem_mean_min: f64,
    /// shell along the inner table (bone partial volume / beam hardening), mm
    pub shell_mm: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { csf_lo: -10.0, csf_hi: 15.0, dense: 44.0, calc: 100.0, bone: 300.0, edge_mm: 10.0, median: true, hem_min_ml: 0.1, hem_mean_min: 50.0, shell_mm: 2.0 }
    }
}

impl Settings {
    pub fn sanitize(&mut self) {
        let mut s = [self.csf_lo, self.csf_hi, self.dense, self.calc, self.bone];
        for i in 1..s.len() {
            if s[i] <= s[i - 1] {
                s[i] = s[i - 1] + 1.0;
            }
        }
        [self.csf_lo, self.csf_hi, self.dense, self.calc, self.bone] = s;
        self.edge_mm = self.edge_mm.clamp(2.0, 30.0);
        self.hem_min_ml = self.hem_min_ml.clamp(0.0, 10.0);
        self.shell_mm = self.shell_mm.clamp(0.5, 6.0);
    }
    pub fn sig(&self) -> [u64; 10] {
        [
            self.csf_lo.to_bits(),
            self.csf_hi.to_bits(),
            self.dense.to_bits(),
            self.calc.to_bits(),
            self.bone.to_bits(),
            self.edge_mm.to_bits(),
            self.median as u64,
            self.hem_min_ml.to_bits(),
            self.hem_mean_min.to_bits(),
            self.shell_mm.to_bits(),
        ]
    }
}

/// Patient directions in image pixel axes (x = column, y = row), from the DICOM orientation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orient {
    pub ant: (f64, f64),
    pub left: (f64, f64),
}

impl Default for Orient {
    /// a standard axial image: anterior up, patient left on the image right
    fn default() -> Self {
        Orient { ant: (0.0, -1.0), left: (1.0, 0.0) }
    }
}

/// How hard the skull ring is closed and what the cavity should look like (from a neighbour).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Closing {
    /// bone is widened by this much before the enclosed region is looked for, mm (0 = one pixel)
    pub close_mm: f64,
    /// (centre x mm, centre y mm, area mm²) of the neighbouring slice's cavity
    pub expect: Option<(f64, f64, f64)>,
}

/// A measured line on the image, pixel coordinates (x = column, y = row).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub a: (f32, f32),
    pub b: (f32, f32),
    pub mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Evans {
    pub horns: Line,
    pub skull: Line,
    /// septum pellucidum (the gap between the frontal horns), image pixel
    pub septum: Option<(f32, f32)>,
    /// septum distance from the ideal midline, mm; + = towards the patient's left
    pub shift_mm: Option<f64>,
    /// the ideal midline across the cavity (skull long axis through its centre)
    pub midline: Line,
}

impl Evans {
    pub fn index(&self) -> f64 {
        self.horns.mm / self.skull.mm.max(1e-9)
    }
}

/// Cavity axes of one slice, mm space: centre, anterior unit vector, patient-left unit vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub c: (f64, f64),
    pub ant: (f64, f64),
    pub left: (f64, f64),
}

impl Axes {
    /// (anterior, left) coordinates of a pixel, mm
    pub fn tu(&self, x: f64, y: f64, sx: f64, sy: f64) -> (f64, f64) {
        let (dx, dy) = (x * sx - self.c.0, y * sy - self.c.1);
        (dx * self.ant.0 + dy * self.ant.1, dx * self.left.0 + dy * self.left.1)
    }
    pub fn px(&self, t: f64, u: f64, sx: f64, sy: f64) -> (f32, f32) {
        let (px, py) = (self.c.0 + t * self.ant.0 + u * self.left.0, self.c.1 + t * self.ant.1 + u * self.left.1);
        ((px / sx) as f32 + 0.5, (py / sy) as f32 + 0.5)
    }
}

/// One hemorrhage-candidate voxel (HU in [dense, calc) inside the cavity). Kept per slice
/// without the image, for the 3-D grouping in `crate::bleed`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HemVox {
    pub idx: u32,
    pub hu: i16,
    /// distance from the inner table, 0.1 mm
    pub depth: u16,
    /// radius of the largest disc of candidate pixels around it (in-plane thickness / 2), 0.1 mm
    pub rad: u16,
    /// left coordinate (mm × 10) from the ideal midline; + = patient left
    pub u: i16,
    pub flags: u8,
}

pub const HV_NEAR_VENT: u8 = 1;
pub const HV_NEAR_EXT: u8 = 2;
pub const HV_NEAR_CALC: u8 = 4;

pub struct SliceResult {
    pub w: usize,
    pub h: usize,
    pub class: Vec<u8>,
    /// a closed skull ring was found (the cavity is measured)
    pub closed: bool,
    pub counts: [usize; NB],
    pub px_mm2: f64,
    pub sx: f64,
    pub sy: f64,
    pub axes: Option<Axes>,
    pub evans: Option<Evans>,
    /// periventricular rim (brain pixels 0–5 mm from the ventricles): HU sum, count;
    /// reference band 10–20 mm from the ventricles: HU sum, count
    pub peri: Option<(f64, usize, f64, usize)>,
    pub hem: Vec<HemVox>,
    pub closing: Closing,
    pub note: Option<&'static str>,
    /// histogram of parenchyma HU (brain + hyperdense classes), 1-HU bins from 0 HU
    pub hist: Vec<u32>,
}

impl SliceResult {
    pub fn mm2(&self, c: BClass) -> f64 {
        self.counts[c as usize] as f64 * self.px_mm2
    }
    pub fn cavity_mm2(&self) -> f64 {
        (1..NB).map(|i| self.counts[i]).sum::<usize>() as f64 * self.px_mm2
    }
    /// (centre x mm, centre y mm, area mm²) of the cavity, for the neighbouring slice
    pub fn expect(&self) -> Option<(f64, f64, f64)> {
        let a = self.axes?;
        self.closed.then(|| (a.c.0, a.c.1, self.cavity_mm2()))
    }
}

fn median3(hu: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = hu.to_vec();
    let mut win = [0f32; 9];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let mut k = 0;
            for dy in 0..3 {
                for dx in 0..3 {
                    win[k] = hu[(y + dy - 1) * w + x + dx - 1];
                    k += 1;
                }
            }
            win.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            out[y * w + x] = win[4];
        }
    }
    out
}

pub(crate) fn neighbours(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten()
}

/// 4-connected components of `on`; returns (label per pixel, 0 = none; sizes indexed by label).
fn components(on: &[bool], w: usize, h: usize) -> (Vec<u32>, Vec<usize>) {
    let mut label = vec![0u32; w * h];
    let mut sizes = vec![0usize];
    let mut stack = Vec::new();
    for s in 0..w * h {
        if !on[s] || label[s] != 0 {
            continue;
        }
        let l = sizes.len() as u32;
        sizes.push(0);
        label[s] = l;
        stack.push(s);
        while let Some(i) = stack.pop() {
            sizes[l as usize] += 1;
            for j in neighbours(i, w, h) {
                if on[j] && label[j] == 0 {
                    label[j] = l;
                    stack.push(j);
                }
            }
        }
    }
    (label, sizes)
}

fn dilate(m: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut o = m.to_vec();
    for i in 0..w * h {
        if m[i] {
            for j in neighbours(i, w, h) {
                o[j] = true;
            }
        }
    }
    o
}

/// Widen by `r_mm` (Euclidean disc).
fn dilate_mm(m: &[bool], w: usize, h: usize, sx: f64, sy: f64, r_mm: f64) -> Vec<bool> {
    let d = crate::quant::distance_mm(m, w, h, sx, sy);
    d.iter().map(|v| (*v as f64) <= r_mm).collect()
}

fn unit(v: (f64, f64)) -> (f64, f64) {
    let l = (v.0 * v.0 + v.1 * v.1).sqrt().max(1e-12);
    (v.0 / l, v.1 / l)
}

/// Analyse one axial slice. `hu` is row-major w×h, `sx` / `sy` the column / row spacing (mm).
pub fn analyze_slice(hu_in: &[f32], w: usize, h: usize, sx: f64, sy: f64, orient: Option<Orient>, s: &Settings, closing: Closing) -> SliceResult {
    let n = w * h;
    let px_mm2 = sx * sy;
    let mut r = SliceResult { w, h, class: vec![0; n], closed: false, counts: [0; NB], px_mm2, sx, sy, axes: None, evans: None, peri: None, hem: Vec::new(), closing, note: None, hist: Vec::new() };
    if n == 0 || hu_in.len() < n {
        r.note = Some("영상 크기가 맞지 않습니다");
        return r;
    }
    let hu = if s.median { median3(hu_in, w, h) } else { hu_in[..n].to_vec() };
    let bone: Vec<bool> = hu.iter().map(|v| *v as f64 >= s.bone).collect();
    let pxm = sx.min(sy);
    let barrier = if closing.close_mm > pxm * 1.5 { dilate_mm(&bone, w, h, sx, sy, closing.close_mm) } else { dilate(&bone, w, h) };
    // outside: flood from the border through non-barrier pixels
    let mut outside = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let seed = |i: usize, outside: &mut Vec<bool>, stack: &mut Vec<usize>| {
        if !barrier[i] && !outside[i] {
            outside[i] = true;
            stack.push(i);
        }
    };
    for x in 0..w {
        seed(x, &mut outside, &mut stack);
        seed((h - 1) * w + x, &mut outside, &mut stack);
    }
    for y in 0..h {
        seed(y * w, &mut outside, &mut stack);
        seed(y * w + w - 1, &mut outside, &mut stack);
    }
    while let Some(i) = stack.pop() {
        for j in neighbours(i, w, h) {
            if !barrier[j] && !outside[j] {
                outside[j] = true;
                stack.push(j);
            }
        }
    }
    let enclosed: Vec<bool> = (0..n).map(|i| !outside[i] && !barrier[i]).collect();
    let (label, sizes) = components(&enclosed, w, h);
    // the largest enclosed soft-tissue region (sinus air / orbits rejected); with an expected
    // cavity from the neighbouring slice it must also lie where that one was and not be larger
    let mut order: Vec<usize> = (1..sizes.len()).collect();
    order.sort_by(|a, b| sizes[*b].cmp(&sizes[*a]));
    let mut cav_label = 0u32;
    for l in order.into_iter().take(6) {
        if sizes[l] as f64 * px_mm2 < 1000.0 {
            break;
        }
        let px: Vec<usize> = (0..n).filter(|i| label[*i] == l as u32).collect();
        let mut v: Vec<f32> = px.iter().map(|i| hu[*i]).collect();
        let mid = v.len() / 2;
        v.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = v[mid] as f64;
        if !(med > s.csf_lo && med < s.calc) {
            continue;
        }
        if let Some((ex, ey, ea)) = closing.expect {
            let (mut cx, mut cy) = (0.0, 0.0);
            for i in &px {
                cx += (i % w) as f64 * sx;
                cy += (i / w) as f64 * sy;
            }
            let k = px.len() as f64;
            let (cx, cy) = (cx / k, cy / k);
            let area = k * px_mm2;
            if ((cx - ex).powi(2) + (cy - ey).powi(2)).sqrt() > 30.0 || area > ea * 1.3 {
                continue;
            }
        }
        cav_label = l as u32;
        break;
    }
    if cav_label == 0 {
        r.note = Some("닫힌 두개골 고리가 없음 (두개저·정수리·영상 범위 밖)");
        return r;
    }
    let core: Vec<bool> = label.iter().map(|l| *l == cav_label).collect();
    // grow back what the widened bone took: geodesically, only through non-bone pixels that are
    // not outside, and no further than the widening (so it cannot leak through a foramen)
    let cavity: Vec<bool> = if closing.close_mm > pxm * 1.5 {
        let steps = (closing.close_mm / pxm).ceil() as usize + 1;
        let mut cur = core.clone();
        for _ in 0..steps {
            let g = dilate(&cur, w, h);
            cur = (0..n).map(|i| g[i] && !bone[i] && !outside[i]).collect();
        }
        cur
    } else {
        let g = dilate(&core, w, h);
        (0..n).map(|i| g[i] && !bone[i] && !outside[i]).collect()
    };
    r.closed = true;

    // HU classes
    let mut csf = vec![false; n];
    let mut calc = vec![false; n];
    for i in 0..n {
        if !cavity[i] {
            continue;
        }
        let v = hu[i] as f64;
        let c = if v < s.csf_lo {
            BClass::Other
        } else if v < s.csf_hi {
            csf[i] = true;
            BClass::Ext
        } else if v < s.dense {
            BClass::Brain
        } else if v < s.calc {
            BClass::Dense
        } else {
            calc[i] = true;
            BClass::Calc
        };
        r.class[i] = c as u8;
        if matches!(c, BClass::Brain | BClass::Dense) && (0.0..HIST_N as f64).contains(&v) {
            if r.hist.is_empty() {
                r.hist = vec![0; HIST_N];
            }
            r.hist[v as usize] += 1;
        }
    }
    // ventricles: CSF regions that stay away from the inner table
    let not_cavity: Vec<bool> = cavity.iter().map(|c| !c).collect();
    let edge_d = crate::quant::distance_mm(&not_cavity, w, h, sx, sy);
    let (clab, csizes) = components(&csf, w, h);
    let mut touches = vec![false; csizes.len()];
    for i in 0..n {
        if clab[i] != 0 && (edge_d[i] as f64) <= s.edge_mm {
            touches[clab[i] as usize] = true;
        }
    }
    let min_px = (20.0 / px_mm2).ceil() as usize;
    let mut vent = vec![false; n];
    for i in 0..n {
        let l = clab[i] as usize;
        if l != 0 && !touches[l] && csizes[l] >= min_px {
            vent[i] = true;
            r.class[i] = BClass::Vent as u8;
        }
    }
    for c in &r.class {
        r.counts[*c as usize] += 1;
    }

    // axes and Evans index / midline shift
    let o = orient.unwrap_or_default();
    r.axes = axes_of(&cavity, w, h, sx, sy, o);
    if let Some(ax) = r.axes {
        r.evans = evans_of(&cavity, &vent, w, h, sx, sy, &ax);
    }

    // periventricular density: rim 0–5 mm vs 10–20 mm from the ventricles, brain pixels only
    let any_vent = vent.iter().any(|v| *v);
    let vd = if any_vent { Some(crate::quant::distance_mm(&vent, w, h, sx, sy)) } else { None };
    if let Some(vd) = &vd {
        let (mut s1, mut n1, mut s2, mut n2) = (0.0, 0usize, 0.0, 0usize);
        for i in 0..n {
            if r.class[i] != BClass::Brain as u8 || (edge_d[i] as f64) <= s.edge_mm {
                continue;
            }
            let d = vd[i] as f64;
            if d > 0.0 && d <= 5.0 {
                s1 += hu[i] as f64;
                n1 += 1;
            } else if (10.0..=20.0).contains(&d) {
                s2 += hu[i] as f64;
                n2 += 1;
            }
        }
        if n1 > 0 && n2 > 0 {
            r.peri = Some((s1, n1, s2, n2));
        }
    }

    // hemorrhage candidates: per-voxel features for the 3-D grouping
    let cand: Vec<bool> = (0..n).map(|i| r.class[i] == BClass::Dense as u8).collect();
    if cand.iter().any(|c| *c) {
        let not_cand: Vec<bool> = cand.iter().map(|c| !c).collect();
        let rad = crate::quant::distance_mm(&not_cand, w, h, sx, sy);
        let ext: Vec<bool> = (0..n).map(|i| r.class[i] == BClass::Ext as u8).collect();
        let near = |m: &[bool], mm: f64| -> Vec<bool> { dilate_mm(m, w, h, sx, sy, mm) };
        let near_vent = if any_vent { near(&vent, 2.0) } else { vec![false; n] };
        let near_ext = near(&ext, 1.5);
        // calcification away from the skull (pineal, choroid plexus, basal ganglia, falx)
        let calc_in: Vec<bool> = (0..n).map(|i| calc[i] && (edge_d[i] as f64) > s.shell_mm).collect();
        let near_calc = near(&calc_in, 1.5);
        for i in 0..n {
            if !cand[i] {
                continue;
            }
            let u = r.axes.map(|a| a.tu((i % w) as f64, (i / w) as f64, sx, sy).1).unwrap_or(0.0);
            let mut flags = 0;
            if near_vent[i] {
                flags |= HV_NEAR_VENT;
            }
            if near_ext[i] {
                flags |= HV_NEAR_EXT;
            }
            if near_calc[i] {
                flags |= HV_NEAR_CALC;
            }
            r.hem.push(HemVox {
                idx: i as u32,
                hu: hu[i].round().clamp(-32000.0, 32000.0) as i16,
                depth: ((edge_d[i] as f64) * 10.0).round().clamp(0.0, 65000.0) as u16,
                rad: ((rad[i] as f64) * 10.0).round().clamp(0.0, 65000.0) as u16,
                u: (u * 10.0).round().clamp(-32000.0, 32000.0) as i16,
                flags,
            });
        }
    }
    r
}

/// Cavity axes: the long axis (second moments) = anterior–posterior, sign and fallback from the
/// DICOM orientation; patient left perpendicular to it, on the side the orientation says.
fn axes_of(cavity: &[bool], w: usize, h: usize, sx: f64, sy: f64, o: Orient) -> Option<Axes> {
    let (mut n, mut mx, mut my) = (0.0f64, 0.0, 0.0);
    for y in 0..h {
        for x in 0..w {
            if cavity[y * w + x] {
                n += 1.0;
                mx += x as f64 * sx;
                my += y as f64 * sy;
            }
        }
    }
    if n < 10.0 {
        return None;
    }
    let (cx, cy) = (mx / n, my / n);
    let (mut sxx, mut syy, mut sxy) = (0.0f64, 0.0, 0.0);
    for y in 0..h {
        for x in 0..w {
            if cavity[y * w + x] {
                let (dx, dy) = (x as f64 * sx - cx, y as f64 * sy - cy);
                sxx += dx * dx;
                syy += dy * dy;
                sxy += dx * dy;
            }
        }
    }
    let (sxx, syy, sxy) = (sxx / n, syy / n, sxy / n);
    let tr = sxx + syy;
    let det = sxx * syy - sxy * sxy;
    let disc = (tr * tr / 4.0 - det).max(0.0).sqrt();
    let (l1, l2) = (tr / 2.0 + disc, tr / 2.0 - disc);
    let geo = unit((o.ant.0 * sx, o.ant.1 * sy));
    let mut a = if l2 > 0.0 && (l1 / l2).sqrt() > 1.04 {
        let v = if sxy.abs() > 1e-12 { (l1 - syy, sxy) } else if sxx >= syy { (1.0, 0.0) } else { (0.0, 1.0) };
        unit(v)
    } else {
        geo
    };
    if a.0 * geo.0 + a.1 * geo.1 < 0.0 {
        a = (-a.0, -a.1);
    }
    // a long axis far (> 35°) from the orientation's anterior is not the AP axis
    if a.0 * geo.0 + a.1 * geo.1 < 0.82 {
        a = geo;
    }
    let mut left = (-a.1, a.0);
    let gl = unit((o.left.0 * sx, o.left.1 * sy));
    if left.0 * gl.0 + left.1 * gl.1 < 0.0 {
        left = (-left.0, -left.1);
    }
    Some(Axes { c: (cx, cy), ant: a, left })
}

/// The Evans index lines and the septum / midline shift of one slice, or None.
fn evans_of(cavity: &[bool], vent: &[bool], w: usize, h: usize, sx: f64, sy: f64, ax: &Axes) -> Option<Evans> {
    if !vent.iter().any(|v| *v) {
        return None;
    }
    let pw = (sx + sy) / 2.0;
    let tu = |i: usize| ax.tu((i % w) as f64, (i / w) as f64, sx, sy);
    // per 1 mm band of t: the u values (left coordinate) present
    let bands = |mask: &dyn Fn(usize) -> bool, tmin: f64| -> std::collections::BTreeMap<i64, Vec<f64>> {
        let mut b: std::collections::BTreeMap<i64, Vec<f64>> = std::collections::BTreeMap::new();
        for i in 0..w * h {
            if mask(i) {
                let (t, u) = tu(i);
                if t >= tmin {
                    b.entry(t.round() as i64).or_default().push(u);
                }
            }
        }
        b
    };
    let widest = |b: &std::collections::BTreeMap<i64, Vec<f64>>| -> Option<(i64, f64, f64)> {
        b.iter()
            .filter_map(|(t, us)| {
                let lo = us.iter().cloned().fold(f64::MAX, f64::min);
                let hi = us.iter().cloned().fold(f64::MIN, f64::max);
                (lo < 0.0 && hi > 0.0).then_some((*t, lo, hi))
            })
            .max_by(|a, b| (a.2 - a.1).partial_cmp(&(b.2 - b.1)).unwrap_or(std::cmp::Ordering::Equal))
    };
    // ventricles: anterior half = in front of the ventricle centroid
    let (mut vn, mut vt) = (0.0f64, 0.0f64);
    for i in 0..w * h {
        if vent[i] {
            vn += 1.0;
            vt += tu(i).0;
        }
    }
    let vt = vt / vn.max(1.0);
    let vb = bands(&|i| vent[i], vt);
    let (ht, hlo, hhi) = widest(&vb)?;
    let cb = bands(&|i| cavity[i], f64::MIN);
    let (st, slo, shi) = widest(&cb)?;
    // septum: the gap between the two horns on the horn band (± 2 mm bands pooled)
    let mut us: Vec<f64> = (ht - 2..=ht + 2).filter_map(|t| vb.get(&t)).flatten().cloned().collect();
    us.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut septum = None;
    let mut best_gap = 0.0;
    for k in 1..us.len() {
        let gap = us[k] - us[k - 1];
        let mid = (us[k] + us[k - 1]) / 2.0;
        // a real gap (> 1.5 pixels), between horns on both sides, nearest the middle
        if gap > 1.5 * pw && us[k - 1] > hlo + 2.0 && us[k] < hhi - 2.0 && (septum.is_none() || mid.abs() < f64::abs(septum.unwrap_or(0.0))) {
            septum = Some(mid);
            best_gap = gap;
        }
    }
    let _ = best_gap;
    // ideal midline: the long axis, from the front to the back of the cavity
    let tmin = cb.keys().next().copied().unwrap_or(0) as f64;
    let tmax = cb.keys().next_back().copied().unwrap_or(0) as f64;
    Some(Evans {
        horns: Line { a: ax.px(ht as f64, hlo - pw / 2.0, sx, sy), b: ax.px(ht as f64, hhi + pw / 2.0, sx, sy), mm: hhi - hlo + pw },
        skull: Line { a: ax.px(st as f64, slo - pw / 2.0, sx, sy), b: ax.px(st as f64, shi + pw / 2.0, sx, sy), mm: shi - slo + pw },
        septum: septum.map(|u| ax.px(ht as f64, u, sx, sy)),
        shift_mm: septum,
        midline: Line { a: ax.px(tmax, 0.0, sx, sy), b: ax.px(tmin, 0.0, sx, sy), mm: tmax - tmin },
    })
}

// ------------------------------------------------------------------------------------------
// Series totals
// ------------------------------------------------------------------------------------------

/// What is kept of one slice after the series walk (no pixels).
#[derive(Clone, Debug, Default)]
pub struct SliceSummary {
    /// index in the pane's stack
    pub stack_index: usize,
    pub closed: bool,
    pub mm2: [f64; NB],
    pub evans: Option<Evans>,
    pub peri: Option<(f64, usize, f64, usize)>,
    pub hem: Vec<HemVox>,
    pub closing: Closing,
    pub expect: Option<(f64, f64, f64)>,
    pub axes: Option<Axes>,
    pub hist: Vec<u32>,
}

impl SliceSummary {
    pub fn of(stack_index: usize, r: &SliceResult) -> SliceSummary {
        let mut mm2 = [0.0; NB];
        for (i, m) in mm2.iter_mut().enumerate() {
            *m = r.counts[i] as f64 * r.px_mm2;
        }
        SliceSummary { stack_index, closed: r.closed, mm2, evans: r.evans, peri: r.peri, hem: r.hem.clone(), closing: r.closing, expect: r.expect(), axes: r.axes, hist: r.hist.clone() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    pub n_slices: usize,
    pub n_closed: usize,
    /// slices whose skull ring needed closing (posterior fossa / foramina)
    pub n_closed_extra: usize,
    /// distance between the first and last measured slice + one slice, mm
    pub extent_mm: f64,
    pub dz_mm: f64,
    /// intracranial (cavity) volume, mL
    pub icv: f64,
    pub brain: f64,
    pub vent: f64,
    pub ext: f64,
    pub dense: f64,
    /// brain parenchymal fraction = (brain + hyperdense) / cavity
    pub bpf: f64,
    /// best Evans index: (index, slice position in the summaries, lines)
    pub evans: Option<(f64, usize, Evans)>,
    /// midline shift on the Evans slice, mm (+ = to the patient's left)
    pub shift: Option<(f64, usize)>,
    /// periventricular HU minus the 10–20 mm band, HU (negative = rim darker)
    pub peri_delta: Option<f64>,
}

/// Add up the slices. `dz` = slice spacing (mm).
pub fn totals(sl: &[SliceSummary], dz: f64) -> Totals {
    let mut t = Totals { n_slices: sl.len(), dz_mm: dz, ..Default::default() };
    let ml = |mm2: f64| mm2 * dz / 1000.0;
    let (mut first, mut last) = (None, None);
    let (mut s1, mut n1, mut s2, mut n2) = (0.0, 0usize, 0.0, 0usize);
    for (k, s) in sl.iter().enumerate() {
        if !s.closed {
            continue;
        }
        t.n_closed += 1;
        if s.closing.expect.is_some() {
            t.n_closed_extra += 1;
        }
        first.get_or_insert(k);
        last = Some(k);
        let cav: f64 = s.mm2[1..].iter().sum();
        t.icv += ml(cav);
        t.brain += ml(s.mm2[BClass::Brain as usize]);
        t.dense += ml(s.mm2[BClass::Dense as usize]);
        t.vent += ml(s.mm2[BClass::Vent as usize]);
        t.ext += ml(s.mm2[BClass::Ext as usize]);
        if let Some(e) = s.evans {
            let better = match &t.evans {
                Some((_, _, b)) => e.horns.mm > b.horns.mm,
                None => true,
            };
            if better && e.skull.mm > 0.0 {
                t.evans = Some((e.index(), k, e));
            }
        }
        if let Some((a, na, b, nb)) = s.peri {
            s1 += a;
            n1 += na;
            s2 += b;
            n2 += nb;
        }
    }
    if let (Some(a), Some(b)) = (first, last) {
        t.extent_mm = (b - a + 1) as f64 * dz;
    }
    if t.icv > 0.0 {
        t.bpf = (t.brain + t.dense) / t.icv;
    }
    if n1 > 0 && n2 > 0 {
        t.peri_delta = Some(s1 / n1 as f64 - s2 / n2 as f64);
    }
    if let Some((_, k, e)) = t.evans {
        if let Some(m) = e.shift_mm {
            t.shift = Some((m, k));
        }
    }
    t
}

// ------------------------------------------------------------------------------------------
// Literature reference values (kept in the program: works offline)
// ------------------------------------------------------------------------------------------

/// Evans WA. Arch Neurol Psychiatry 1942;47:931–937; used as "> 0.3" in the iNPH guidelines
/// (Relkin N et al., Neurosurgery 2005;57(3 Suppl):S4–16).
pub const EVANS_CLASSIC: f64 = 0.30;

/// Brix MK et al., Eur J Radiol 2017 (doi 10.1016/j.ejrad.2017.07.013): 97.5th percentile of
/// healthy elderly (MRI), 5-year age bands: (age from, age to, men, women).
pub const BRIX_2017: [(f64, f64, f64, f64); 4] = [(65.0, 69.0, 0.34, 0.32), (70.0, 74.0, 0.36, 0.33), (75.0, 79.0, 0.37, 0.34), (80.0, 84.0, 0.37, 0.36)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sex {
    M,
    F,
    Unknown,
}

impl Sex {
    pub fn from_dicom(s: &str) -> Sex {
        match s.trim().to_ascii_uppercase().as_str() {
            "M" => Sex::M,
            "F" => Sex::F,
            _ => Sex::Unknown,
        }
    }
    pub fn ko(self) -> &'static str {
        match self {
            Sex::M => "남",
            Sex::F => "여",
            Sex::Unknown => "성별 모름",
        }
    }
}

/// The Evans index cut-off for this person and where it comes from.
pub fn evans_cutoff(age: Option<f64>, sex: Sex) -> (f64, &'static str) {
    if let Some(a) = age {
        for (lo, hi, m, f) in BRIX_2017 {
            if a >= lo && a < hi + 1.0 {
                return match sex {
                    Sex::M => (m, "Brix 2017 (나이·성별 97.5 백분위)"),
                    Sex::F => (f, "Brix 2017 (나이·성별 97.5 백분위)"),
                    // sex unknown: the lower (women's) value, so enlargement is not missed
                    Sex::Unknown => (f.min(m), "Brix 2017 (성별 모름: 낮은 쪽 값)"),
                };
            }
        }
    }
    (EVANS_CLASSIC, "Evans 1942 · iNPH 지침 (> 0.30)")
}

/// One healthy-population mean from the systematic review of brain parenchymal fraction
/// (Vågberg M, Granåsen G, Svenningsson A. PLoS One 2017;12:e0170018, Table 1): rows with
/// BPF = BPV / ICV that the review kept in its pooled analysis (rows it excluded — Freesurfer,
/// BPV/BSC, supratentorial-only, median-reported — are left out here too).
pub struct BpfStudy {
    pub author: &'static str,
    pub n: u32,
    pub age: f64,
    pub bpf: f64,
    pub method: &'static str,
}

macro_rules! st {
    ($a:expr, $n:expr, $age:expr, $b:expr, $m:expr) => {
        BpfStudy { author: $a, n: $n, age: $age, bpf: $b, method: $m }
    };
}

pub const BPF_STUDIES: &[BpfStudy] = &[
    st!("Abe", 42, 48.0, 0.832, "SPM"),
    st!("Bagnato", 12, 41.5, 0.850, "Other"),
    st!("Baltruschat", 15, 30.5, 0.860, "SPM"),
    st!("Benedict", 16, 38.3, 0.884, "Other"),
    st!("Bermel", 17, 35.6, 0.877, "Other"),
    st!("Blatter 1", 20, 21.3, 0.936, "Other"),
    st!("Blatter 2", 24, 30.7, 0.928, "Other"),
    st!("Blatter 3", 22, 40.7, 0.918, "Other"),
    st!("Blatter 4", 24, 50.4, 0.913, "Other"),
    st!("Blatter 5", 15, 59.8, 0.890, "Other"),
    st!("Blatter 6", 24, 23.2, 0.946, "Other"),
    st!("Blatter 7", 19, 30.9, 0.927, "Other"),
    st!("Blatter 8", 16, 41.1, 0.910, "Other"),
    st!("Blatter 9", 15, 51.1, 0.911, "Other"),
    st!("Blatter 10", 15, 60.6, 0.877, "Other"),
    st!("Calabrese", 40, 36.2, 0.854, "Other"),
    st!("Carone", 39, 39.4, 0.826, "SPM"),
    st!("Chen 1", 1, 33.0, 0.871, "Other"),
    st!("Chen 2", 1, 33.0, 0.894, "Other"),
    st!("Ciarmiello", 54, 36.8, 0.900, "Other"),
    st!("Cohen", 19, 35.2, 0.892, "Other"),
    st!("Cruz-Gomez", 18, 31.1, 0.860, "SPM"),
    st!("Davies a", 19, 34.0, 0.849, "SPM"),
    st!("Davies b", 17, 35.9, 0.835, "SPM"),
    st!("De Andrade", 10, 40.8, 0.840, "Other"),
    st!("Delano-Wood", 20, 78.3, 0.802, "Other"),
    st!("Dell'Oglio", 30, 43.9, 0.846, "SPM"),
    st!("Engström", 19, 48.8, 0.899, "SyMap"),
    st!("Enzinger", 201, 59.8, 0.800, "SIENAX"),
    st!("Fisniku", 25, 41.7, 0.800, "SPM"),
    st!("Garcia-Lazaro 1", 21, 25.7, 0.740, "SPM"),
    st!("Garcia-Lazaro 2", 10, 70.2, 0.678, "SPM"),
    st!("Ge 1", 32, 33.0, 0.891, "Other"),
    st!("Ge 2", 22, 67.0, 0.816, "Other"),
    st!("Glodzik", 102, 72.4, 0.746, "Other"),
    st!("Good", 10, 60.0, 0.788, "VBM"),
    st!("Good 1", 200, 33.5, 0.740, "VBM"),
    st!("Good 2", 265, 30.9, 0.764, "VBM"),
    st!("Gordon-Lipkin", 15, 33.0, 0.782, "SIENAX"),
    st!("Guttmann 1", 10, 23.3, 0.929, "Other"),
    st!("Guttmann 2", 9, 45.6, 0.901, "Other"),
    st!("Guttmann 3", 8, 55.0, 0.894, "Other"),
    st!("Guttmann 4", 23, 66.0, 0.877, "Other"),
    st!("Guttmann 5", 22, 73.5, 0.866, "Other"),
    st!("Harris", 57, 31.5, 0.935, "Other"),
    st!("Henkel", 15, 36.0, 0.837, "SPM"),
    st!("Horsefield 1", 1, 21.0, 0.893, "Other"),
    st!("Horsefield 2", 1, 41.0, 0.875, "Other"),
    st!("Houtchens", 16, 46.5, 0.883, "Other"),
    st!("Hsu", 893, 65.8, 0.809, "VBM"),
    st!("Janssen", 40, 50.7, 0.827, "VBM"),
    st!("Kassubek a", 22, 59.0, 0.803, "SPM"),
    st!("Kassubek b", 70, 42.7, 0.828, "SPM"),
    st!("Kearney", 28, 41.4, 0.823, "SPM"),
    st!("Klawiter", 21, 44.0, 0.846, "SPM"),
    st!("Knutson 1", 38, 29.4, 0.832, "Other"),
    st!("Knutson 2", 48, 31.4, 0.825, "Other"),
    st!("Kruggel 1", 254, 27.3, 0.877, "Other"),
    st!("Kruggel 2", 248, 30.0, 0.873, "Other"),
    st!("Leigh", 5, 34.8, 0.882, "Other"),
    st!("Lemaitre 1", 331, 69.5, 0.734, "VBM"),
    st!("Lemaitre 2", 331, 69.6, 0.747, "VBM"),
    st!("Liptak", 29, 46.2, 0.870, "Other"),
    st!("Liu", 35, 32.2, 0.860, "SPM"),
    st!("Lukas", 3, 32.0, 0.863, "Other"),
    st!("Marquis", 60, 80.7, 0.787, "Other"),
    st!("Matsumae 1", 12, 35.0, 0.930, "Other"),
    st!("Matsumae 2", 15, 50.0, 0.910, "Other"),
    st!("Matsumae 3", 22, 72.0, 0.850, "Other"),
    st!("Metzler-Baddeley", 39, 67.6, 0.692, "SPM"),
    st!("Mezzapesa", 9, 51.8, 0.849, "SIENAX"),
    st!("Minnerop", 13, 53.5, 0.660, "VBM"),
    st!("Mitchell 1", 290, 76.0, 0.710, "Other"),
    st!("Mitchell 2", 378, 75.0, 0.750, "Other"),
    st!("Moriya", 19, 29.7, 0.790, "VBM"),
    st!("Moscufo", 33, 82.0, 0.714, "Other"),
    st!("Oliveira", 10, 40.8, 0.840, "Other"),
    st!("Pardini", 22, 44.4, 0.840, "Other"),
    st!("Peinemann", 25, 42.9, 0.824, "VBM"),
    st!("Quarantelli", 54, 38.5, 0.909, "Other"),
    st!("Reinhard", 26, 52.0, 0.820, "SIENAX"),
    st!("Riello 1", 71, 58.9, 0.807, "VBM"),
    st!("Riello 2", 158, 57.2, 0.828, "VBM"),
    st!("Sanfilipo", 18, 36.2, 0.882, "SPM"),
    st!("Sharma", 17, 35.9, 0.880, "SPM"),
    st!("Smith", 67, 71.2, 0.809, "Other"),
    st!("Stosic", 49, 44.0, 0.829, "SPM"),
    st!("Tavazzi", 38, 33.3, 0.848, "SIENAX"),
    st!("Tiberio", 10, 37.1, 0.836, "SPM"),
    st!("Torelli", 14, 57.6, 0.853, "Other"),
    st!("Tovar-Moll", 24, 41.9, 0.840, "SIENAX"),
    st!("Traboulsee", 63, 39.6, 0.850, "SPM"),
    st!("Uçar", 10, 31.5, 0.856, "Other"),
    st!("Warntjes", 20, 48.0, 0.885, "SyMap"),
    st!("West", 10, 24.4, 0.909, "SyMap"),
    st!("Wuerfel", 30, 37.8, 0.870, "SIENAX"),
    st!("Yaldizli", 27, 41.7, 0.771, "Other"),
    st!("Yamasue", 76, 41.7, 0.747, "VBM"),
    st!("Zimmerman", 20, 35.7, 0.723, "VBM"),
    st!("Zito", 15, 37.2, 0.820, "VBM"),
    st!("Zivadinov", 19, 30.4, 0.845, "SIENAX"),
];

/// Quadratic BPF(age) curve fitted here to the study means above (weighted by √n), and the
/// weighted SD of the study means around it. The review fitted a similar weighted model but
/// did not print its coefficients, so this fit is this program's, not the paper's; the spread
/// is between study means (methods differ by up to 0.17 BPF), not a person-level normal range.
#[derive(Clone, Copy, Debug)]
pub struct BpfFit {
    pub c: [f64; 3],
    pub sd: f64,
}

impl BpfFit {
    pub fn at(&self, age: f64) -> f64 {
        let a = (age - 50.0) / 10.0;
        self.c[0] + self.c[1] * a + self.c[2] * a * a
    }
}

pub fn bpf_fit() -> BpfFit {
    // normal equations for y = c0 + c1 a + c2 a², a = (age − 50) / 10
    let mut m = [[0.0f64; 4]; 3];
    for s in BPF_STUDIES {
        let wgt = (s.n.max(1) as f64).sqrt();
        let a = (s.age - 50.0) / 10.0;
        let x = [1.0, a, a * a];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += wgt * x[i] * x[j];
            }
            m[i][3] += wgt * x[i] * s.bpf;
        }
    }
    // Gauss–Jordan
    for col in 0..3 {
        let p = (col..3).max_by(|a, b| m[*a][col].abs().partial_cmp(&m[*b][col].abs()).unwrap()).unwrap();
        m.swap(col, p);
        let d = m[col][col];
        for k in col..4 {
            m[col][k] /= d;
        }
        for r in 0..3 {
            if r != col {
                let f = m[r][col];
                for k in col..4 {
                    m[r][k] -= f * m[col][k];
                }
            }
        }
    }
    let c = [m[0][3], m[1][3], m[2][3]];
    let fit = BpfFit { c, sd: 0.0 };
    let (mut ss, mut sw) = (0.0, 0.0);
    for s in BPF_STUDIES {
        let wgt = (s.n.max(1) as f64).sqrt();
        let r = s.bpf - fit.at(s.age);
        ss += wgt * r * r;
        sw += wgt;
    }
    BpfFit { c, sd: (ss / sw.max(1e-9)).sqrt() }
}

/// Age in years from DICOM dates (YYYYMMDD).
pub fn age_years(birth: &str, at: &str) -> Option<f64> {
    let p = |s: &str| -> Option<(i32, u32, u32)> {
        let s = s.trim();
        if s.len() < 8 || !s[..8].bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((s[0..4].parse().ok()?, s[4..6].parse().ok()?, s[6..8].parse().ok()?))
    };
    let (by, bm, bd) = p(birth)?;
    let (ay, am, ad) = p(at)?;
    let mut y = ay - by;
    if (am, ad) < (bm, bd) {
        y -= 1;
    }
    let frac = ((am as f64 - 1.0) * 30.44 + ad as f64 - ((bm as f64 - 1.0) * 30.44 + bd as f64)).rem_euclid(365.25) / 365.25;
    (0..=130).contains(&y).then(|| y as f64 + frac)
}

// ------------------------------------------------------------------------------------------
// Reading: fixed rules, each one shown with its inputs
// ------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tri {
    Yes,
    No,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pattern {
    Normal,
    /// ventricles enlarged, brain volume within the reference band
    Hydro,
    /// ventricles enlarged and brain volume low
    Both,
    /// brain volume low, ventricles not enlarged
    Atrophy,
    Unknown,
}

impl Pattern {
    pub fn headline(self) -> &'static str {
        match self {
            Pattern::Normal => "뇌실 크기·뇌 부피 모두 참고 범위 안",
            Pattern::Hydro => "수두증 패턴 의심 — 뇌실 확대가 뇌 부피 감소로 설명되지 않음",
            Pattern::Both => "뇌실 확대 + 뇌 부피 감소 — 위축에 따른 확대(ex vacuo)와 수두증 구분 필요",
            Pattern::Atrophy => "뇌 위축 의심 — 뇌실 확대는 없음",
            Pattern::Unknown => "판단할 자료가 부족합니다",
        }
    }
}

pub struct Reading {
    pub ventriculomegaly: Tri,
    pub atrophy: Tri,
    pub pattern: Pattern,
    /// (rule, inputs, result) lines
    pub rules: Vec<(String, String, String)>,
    pub cautions: Vec<String>,
}

pub fn read(t: &Totals, age: Option<f64>, sex: Sex, fit: &BpfFit) -> Reading {
    let mut rules = Vec::new();
    let mut cautions = Vec::new();
    let yn = |b: bool| if b { "예" } else { "아니오" }.to_string();
    // ventricles
    let (cut, src) = evans_cutoff(age, sex);
    let vm = match &t.evans {
        Some((ei, _, _)) => {
            let v = *ei > cut;
            rules.push((format!("뇌실 확대: Evans index > {cut:.2}"), format!("EI {ei:.3} · 기준 {src}"), yn(v)));
            if v { Tri::Yes } else { Tri::No }
        }
        None => {
            rules.push(("뇌실 확대: Evans index".into(), "뇌실(전각)을 찾지 못함".into(), "판단 불가".into()));
            Tri::Unknown
        }
    };
    // brain volume
    let at = match age {
        Some(a) if t.icv > 0.0 && t.n_closed >= 3 => {
            let ref_mean = fit.at(a.clamp(18.0, 90.0));
            let lower = ref_mean - 2.0 * fit.sd;
            let v = t.bpf < lower;
            rules.push((
                "뇌 위축: BPF < 문헌 연구평균 곡선 − 2SD".into(),
                format!("BPF {:.3} · {a:.0}세 곡선 {ref_mean:.3}, 하한 {lower:.3}", t.bpf),
                yn(v),
            ));
            if a < 18.0 || a > 90.0 {
                cautions.push("문헌 자료는 21–83세 연구 평균입니다. 이 나이는 범위 밖이라 끝값으로 비교했습니다.".into());
            }
            if v { Tri::Yes } else { Tri::No }
        }
        _ => {
            rules.push(("뇌 위축: BPF 나이 비교".into(), if age.is_none() { "나이를 모름 (패널에서 입력)".into() } else { "두개강을 충분히 측정하지 못함".into() }, "판단 불가".into()));
            Tri::Unknown
        }
    };
    let pattern = match (vm, at) {
        (Tri::Yes, Tri::No) => Pattern::Hydro,
        (Tri::Yes, Tri::Yes) => Pattern::Both,
        (Tri::No, Tri::Yes) => Pattern::Atrophy,
        (Tri::No, Tri::No) => Pattern::Normal,
        _ => Pattern::Unknown,
    };
    rules.push(("결론 표".into(), "뇌실 확대 × 뇌 위축".into(), match pattern {
        Pattern::Hydro => "확대 + 부피 정상 → 수두증 패턴",
        Pattern::Both => "확대 + 부피 감소 → 구분 필요",
        Pattern::Atrophy => "확대 없음 + 부피 감소 → 위축",
        Pattern::Normal => "둘 다 아님 → 참고 범위 안",
        Pattern::Unknown => "한쪽 이상 판단 불가",
    }
    .into()));
    // observations without validated cut-offs: shown, not used in the verdict
    let csf = t.vent + t.ext;
    if csf > 0.0 {
        rules.push(("(참고) 뇌실 CSF 비율 = 뇌실 / 전체 CSF".into(), format!("{:.0}% (뇌실 {:.1} mL, 고랑·수조 {:.1} mL)", t.vent / csf * 100.0, t.vent, t.ext), "기준값 없음 · 판정에 쓰지 않음".into()));
    }
    if let Some(d) = t.peri_delta {
        rules.push(("(참고) 뇌실 주위 0–5 mm − 10–20 mm 평균 HU".into(), format!("{d:+.1} HU"), "기준값 없음 · 판정에 쓰지 않음".into()));
    }
    if t.extent_mm > 0.0 && t.extent_mm < 90.0 {
        cautions.push(format!("측정된 두개강 범위가 {:.0} mm로 짧습니다. 머리 전체가 찍히지 않았다면 부피·BPF가 맞지 않습니다.", t.extent_mm));
    }
    if t.n_slices > t.n_closed {
        cautions.push(format!("{}장 중 {}장은 닫힌 두개골 고리가 없어 부피에서 빠졌습니다 (주로 두개저·후두와). 두개강 부피가 실제보다 작게 나옵니다.", t.n_slices, t.n_slices - t.n_closed));
    }
    cautions.push("BPF 참고값은 MRI 연구 평균입니다. CT의 HU 경계로 구한 BPF는 방법이 달라 수치가 다를 수 있으니, 같은 장비·설정의 추적 비교가 가장 믿을 만합니다.".into());
    cautions.push("수두증은 임상(보행·인지·배뇨)과 뇌량각, 고위 볼록면 고랑 좁아짐(DESH) 등을 함께 봐야 합니다. 이 결과는 판독을 대신하지 않습니다.".into());
    Reading { ventriculomegaly: vm, atrophy: at, pattern, rules, cautions }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 mm pixels, 220 × 220: scalp-free skull ellipse (LR semi-axis 70, AP 85 inner),
    /// 4 mm peripheral CSF, brain 32 HU, two rectangular ventricles 14 × 40 mm.
    fn phantom(vent_half_gap: usize, vent_w: usize) -> Vec<f32> {
        let (w, h) = (220usize, 220usize);
        let (cx, cy) = (110.0f64, 110.0f64);
        let mut v = vec![-1000.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                let r_in = (dx / 70.0).powi(2) + (dy / 85.0).powi(2);
                let r_out = (dx / 77.0).powi(2) + (dy / 92.0).powi(2);
                let r_csf = (dx / 66.0).powi(2) + (dy / 81.0).powi(2);
                let i = y * w + x;
                if r_out <= 1.0 {
                    v[i] = 1200.0;
                }
                if r_in <= 1.0 {
                    v[i] = if r_csf <= 1.0 { 32.0 } else { 5.0 };
                }
                let ax = dx.abs() as usize;
                if ax >= vent_half_gap && ax < vent_half_gap + vent_w && (-30.0..10.0).contains(&dy) {
                    v[i] = 6.0;
                }
            }
        }
        v
    }

    #[test]
    fn slice_classes_and_evans() {
        let s = Settings::default();
        let img = phantom(4, 14);
        let r = analyze_slice(&img, 220, 220, 1.0, 1.0, None, &s, Closing::default());
        assert!(r.closed);
        let vent = r.mm2(BClass::Vent);
        assert!((vent - 2.0 * 14.0 * 40.0).abs() < 120.0, "vent {vent}");
        assert!(r.mm2(BClass::Ext) > 1500.0);
        let e = r.evans.expect("evans");
        // frontal horns: from x = −18 to +18 (36 mm), inner skull 140 mm
        assert!((e.horns.mm - 36.0).abs() <= 2.0, "horns {}", e.horns.mm);
        assert!((e.skull.mm - 141.0).abs() <= 3.0, "skull {}", e.skull.mm);
        assert!((e.index() - 36.0 / 141.0).abs() < 0.02);
        // the horn line lies in the anterior half (image top = anterior), y ≤ centre − ...
        assert!(e.horns.a.1 < 110.0);
    }

    #[test]
    fn open_skull_is_not_measured() {
        let s = Settings::default();
        let mut img = phantom(4, 14);
        // cut the skull ring at the back
        for y in 195..220 {
            for x in 105..116 {
                img[y * 220 + x] = 30.0;
            }
        }
        let r = analyze_slice(&img, 220, 220, 1.0, 1.0, None, &s, Closing::default());
        assert!(!r.closed);
        assert_eq!(r.cavity_mm2(), 0.0);
        // a 10 mm gap closes with 6 mm widening when the neighbouring slice's cavity is known,
        // and the grown-back cavity does not leak out through the gap
        let full = analyze_slice(&phantom(4, 14), 220, 220, 1.0, 1.0, None, &s, Closing::default());
        let c = analyze_slice(&img, 220, 220, 1.0, 1.0, None, &s, Closing { close_mm: 6.0, expect: full.expect() });
        assert!(c.closed);
        let (a, b) = (c.cavity_mm2(), full.cavity_mm2());
        assert!(a > b * 0.95 && a < b * 1.03, "{a} vs {b}");
    }

    #[test]
    fn enlarged_ventricles_raise_evans() {
        let s = Settings::default();
        let small = analyze_slice(&phantom(4, 10), 220, 220, 1.0, 1.0, None, &s, Closing::default()).evans.unwrap().index();
        let large = analyze_slice(&phantom(6, 20), 220, 220, 1.0, 1.0, None, &s, Closing::default()).evans.unwrap().index();
        assert!(large > small + 0.05, "{small} {large}");
    }

    #[test]
    fn rotated_head_uses_long_axis() {
        // rotate the phantom 15° about its centre: the Evans index must stay about the same
        let s = Settings::default();
        let src = phantom(4, 14);
        let (w, h) = (220usize, 220usize);
        let (c, sn) = (15f64.to_radians().cos(), 15f64.to_radians().sin());
        let mut rot = vec![-1000.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 - 110.0, y as f64 - 110.0);
                let (sx, sy) = (c * dx + sn * dy + 110.0, -sn * dx + c * dy + 110.0);
                let (ix, iy) = (sx.round() as i64, sy.round() as i64);
                if ix >= 0 && iy >= 0 && (ix as usize) < w && (iy as usize) < h {
                    rot[y * w + x] = src[iy as usize * w + ix as usize];
                }
            }
        }
        let a = analyze_slice(&src, w, h, 1.0, 1.0, None, &s, Closing::default()).evans.unwrap().index();
        let b = analyze_slice(&rot, w, h, 1.0, 1.0, None, &s, Closing::default()).evans.unwrap().index();
        assert!((a - b).abs() < 0.02, "{a} {b}");
    }

    #[test]
    fn totals_and_reading() {
        let s = Settings::default();
        let r = analyze_slice(&phantom(4, 14), 220, 220, 1.0, 1.0, None, &s, Closing::default());
        let sl: Vec<SliceSummary> = (0..20).map(|k| SliceSummary::of(k, &r)).collect();
        let t = totals(&sl, 5.0);
        assert_eq!(t.n_closed, 20);
        assert!((t.extent_mm - 100.0).abs() < 1e-9);
        assert!(t.bpf > 0.7 && t.bpf < 0.95, "bpf {}", t.bpf);
        let fit = bpf_fit();
        let rd = read(&t, Some(40.0), Sex::F, &fit);
        assert_eq!(rd.ventriculomegaly, Tri::No);
        // without an age the volume rule cannot be used
        let rd2 = read(&t, None, Sex::Unknown, &fit);
        assert_eq!(rd2.atrophy, Tri::Unknown);
        assert_eq!(rd2.pattern, Pattern::Unknown);
    }

    #[test]
    fn cutoffs_and_reference() {
        assert_eq!(evans_cutoff(Some(72.0), Sex::M).0, 0.36);
        assert_eq!(evans_cutoff(Some(72.0), Sex::F).0, 0.33);
        assert_eq!(evans_cutoff(Some(84.5), Sex::F).0, 0.36);
        assert_eq!(evans_cutoff(Some(50.0), Sex::M).0, 0.30);
        assert_eq!(evans_cutoff(None, Sex::M).0, 0.30);
        let f = bpf_fit();
        // the study means fall with age, and the fit follows them
        assert!(f.at(25.0) > f.at(75.0) + 0.04, "{} {}", f.at(25.0), f.at(75.0));
        assert!(f.sd > 0.01 && f.sd < 0.08, "sd {}", f.sd);
        assert_eq!(age_years("19500615", "20201203").map(|a| a.floor()), Some(70.0));
        assert_eq!(age_years("19500615", "20200601").map(|a| a.floor()), Some(69.0));
        assert_eq!(age_years("", "20200601"), None);
    }
}
