//! Imaging findings related to cognitive decline on head CT — rules only, no UI.
//!
//! Head CT is acquired axial; the measures that are defined on coronal images are taken on a
//! coronal reformat (MPR) of the series:
//! * `Vol`: the axial slices stacked into a volume (HU and the CT Brain classes, reduced in-plane
//!   to ≤ 256 pixels), filled while CT Brain walks the series.
//! * `coronal`: a plane perpendicular to the cavity's antero-posterior axis (the long axis CT Brain
//!   finds on every slice) at a chosen distance from the cavity centre. The callosal angle is
//!   defined on the coronal plane perpendicular to the AC–PC line through the posterior commissure
//!   (Ishii 2008); the cavity axis is only close to AC–PC (typically within ~10°), and the
//!   default position — the ventricles' centre of mass along the AP axis — only approximates the
//!   posterior commissure. Both are shown and adjustable.
//! * `callosal_angle`: lines fitted to the roofs of the two lateral ventricles (their upper
//!   boundary over the medial half of each ventricle); the angle between them, opening downwards.
//! * `csf_profile`: sulcal CSF share per height of the cavity — in the DESH pattern of iNPH the
//!   high-convexity sulci are tight while the Sylvian fissures are wide. Shown, not judged (no
//!   validated CT cut-off).
//! * MTA (medial temporal lobe atrophy, Scheltens 0–4) is a visual rating; `mta_cutoff` gives the
//!   age-specific CT cut-offs reported by Claus et al. 2017.

use crate::brain::BClass;

#[derive(Clone, Debug, Default)]
pub struct Vol {
    pub w: usize,
    pub h: usize,
    pub d: usize,
    /// voxel size, mm (in-plane after the reduction, slice spacing)
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    /// in-plane reduction of the source slices
    pub stride: usize,
    /// +1: the slice index increases towards the head's top, −1: towards the feet
    pub up: f64,
    pub hu: Vec<i16>,
    pub cls: Vec<u8>,
    /// slices filled
    pub have: Vec<bool>,
}

impl Vol {
    pub fn new(src_w: usize, src_h: usize, d: usize, sx: f64, sy: f64, sz: f64, up: f64) -> Vol {
        let stride = src_w.max(src_h).div_ceil(256).max(1);
        let (w, h) = (src_w.div_ceil(stride), src_h.div_ceil(stride));
        Vol { w, h, d, sx: sx * stride as f64, sy: sy * stride as f64, sz, stride, up: if up < 0.0 { -1.0 } else { 1.0 }, hu: vec![-1024; w * h * d], cls: vec![0; w * h * d], have: vec![false; d] }
    }

    /// Fill slice `z` from a full-resolution slice (HU and classes, `sw` × `sh`).
    pub fn put(&mut self, z: usize, hu: &[f32], cls: &[u8], sw: usize, sh: usize) {
        if z >= self.d || hu.len() < sw * sh || cls.len() < sw * sh {
            return;
        }
        let st = self.stride;
        let base = z * self.w * self.h;
        for y in 0..self.h {
            for x in 0..self.w {
                let (mut s, mut n) = (0.0f32, 0.0f32);
                let mut counts = [0u16; 8];
                for dy in 0..st {
                    for dx in 0..st {
                        let (ix, iy) = (x * st + dx, y * st + dy);
                        if ix < sw && iy < sh {
                            s += hu[iy * sw + ix];
                            n += 1.0;
                            counts[(cls[iy * sw + ix] as usize).min(7)] += 1;
                        }
                    }
                }
                let i = base + y * self.w + x;
                self.hu[i] = if n > 0.0 { (s / n).round().clamp(-1024.0, 3071.0) as i16 } else { -1024 };
                // majority class, but a ventricle / sulcus voxel wins a tie with brain
                let mut best = 0;
                for c in 1..8 {
                    if counts[c] > counts[best] || (counts[c] == counts[best] && counts[c] > 0 && (c == 1 || c == 2)) {
                        best = c;
                    }
                }
                self.cls[i] = best as u8;
            }
        }
        self.have[z] = true;
    }

    pub fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        (z * self.h + y) * self.w + x
    }
}

/// A coronal reformat: u = patient left (+, image right: radiological convention), v = up.
#[derive(Clone, Debug, Default)]
pub struct Coronal {
    pub w: usize,
    pub h: usize,
    /// pixel size, mm (square)
    pub px: f64,
    /// distance of the plane from the cavity centre along the anterior axis, mm
    pub t: f64,
    pub hu: Vec<f32>,
    pub cls: Vec<u8>,
    /// u (mm) of column 0 (the plane is centred on the cavity centre, u = 0)
    pub u0: f64,
}

impl Coronal {
    pub fn u_of(&self, col: f64) -> f64 {
        self.u0 + col * self.px
    }
}

/// Offsets (mm, + = anterior) tried from the automatic coronal plane when the roofs cannot be
/// traced there. Mostly behind: the posterior commissure lies behind the ventricles' centre of
/// mass, and in front of it the frontal horns' roofs rise laterally (no callosal angle).
pub const CA_SEARCH_MM: [f64; 14] = [-3.0, 3.0, -6.0, -9.0, 6.0, -12.0, -15.0, 9.0, -18.0, -21.0, 12.0, -24.0, -27.0, -30.0];

/// The offsets to try: with a calcified pineal the plane is anchored, so only ±9 mm.
pub fn ca_search(pineal: bool) -> Vec<f64> {
    CA_SEARCH_MM.iter().copied().filter(|d| !pineal || d.abs() <= 9.0).collect()
}

/// HU halfway between ventricular CSF (~5–10) and brain (~30–35): the edge of a ventricle
/// between two axial slices of the reformat.
const VENT_EDGE_HU: f64 = 20.0;

/// Mean over a (2r+1)² box (edges: the part inside the image).
pub fn box_mean(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = v[y * w + a..=y * w + b].iter().sum::<f32>() / (b - a + 1) as f32;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).map(|yy| tmp[yy * w + x]).sum::<f32>() / (b - a + 1) as f32;
        }
    }
    out
}

/// Morphological closing of a mask with a (2r+1)² box: fills holes and notches up to ~2r
/// pixels, so a roof traced on noisy CSF pixels follows the ventricle wall.
fn close_mask(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let pass = |src: &[bool], any: bool| -> Vec<bool> {
        let mut t = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
                let s = &src[y * w + a..=y * w + b];
                t[y * w + x] = if any { s.iter().any(|v| *v) } else { s.iter().all(|v| *v) };
            }
        }
        let mut o = vec![false; w * h];
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
            for x in 0..w {
                o[y * w + x] = if any { (a..=b).any(|yy| t[yy * w + x]) } else { (a..=b).all(|yy| t[yy * w + x]) };
            }
        }
        o
    };
    pass(&pass(m, true), false)
}

/// 4-connected components of `mask` (w × h), pixel indices.
fn components(mask: &[bool], w: usize, h: usize) -> Vec<Vec<usize>> {
    let mut lab = vec![false; w * h];
    let mut out = Vec::new();
    for s in 0..w * h {
        if !mask[s] || lab[s] {
            continue;
        }
        let mut c = vec![s];
        lab[s] = true;
        let mut k = 0;
        while k < c.len() {
            let i = c[k];
            k += 1;
            let (x, y) = (i % w, i / w);
            for j in [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
                if mask[j] && !lab[j] {
                    lab[j] = true;
                    c.push(j);
                }
            }
        }
        out.push(c);
    }
    out
}

/// Coronal plane through `c + t·ant` (mm, in-plane axes of CT Brain), half-width `half_mm`.
pub fn coronal(v: &Vol, c: (f64, f64), ant: (f64, f64), left: (f64, f64), t: f64, half_mm: f64) -> Coronal {
    let px = v.sx.min(v.sy).max(0.3);
    let w = ((2.0 * half_mm) / px).round().max(8.0) as usize;
    let height_mm = v.d as f64 * v.sz;
    let h = (height_mm / px).round().max(8.0) as usize;
    let mut out = Coronal { w, h, px, t, hu: vec![-1024.0; w * h], cls: vec![0; w * h], u0: -half_mm + px / 2.0 };
    if v.d == 0 {
        return out;
    }
    for row in 0..h {
        // height above the lowest slice, mm
        let hmm = (h - 1 - row) as f64 * px + px / 2.0;
        let zf = if v.up > 0.0 { hmm / v.sz - 0.5 } else { v.d as f64 - 0.5 - hmm / v.sz };
        if zf < -0.5 || zf > v.d as f64 - 0.5 {
            continue;
        }
        let z0 = zf.floor().clamp(0.0, (v.d - 1) as f64) as usize;
        let z1 = (z0 + 1).min(v.d - 1);
        let fz = (zf - z0 as f64).clamp(0.0, 1.0);
        let zn = if fz < 0.5 { z0 } else { z1 };
        for col in 0..w {
            let u = out.u_of(col as f64);
            let (xm, ym) = (c.0 + t * ant.0 + u * left.0, c.1 + t * ant.1 + u * left.1);
            // mm → reduced voxel index (pixel centres at (i + 0.5) · size in the source grid)
            let xf = xm / v.sx - 0.5;
            let yf = ym / v.sy - 0.5;
            if xf < -0.5 || yf < -0.5 || xf > v.w as f64 - 0.5 || yf > v.h as f64 - 0.5 {
                continue;
            }
            let (xn, yn) = (xf.round().clamp(0.0, (v.w - 1) as f64) as usize, yf.round().clamp(0.0, (v.h - 1) as f64) as usize);
            let o = row * w + col;
            // HU: bilinear in-plane, linear between slices (only filled slices)
            let x0 = xf.floor().clamp(0.0, (v.w - 1) as f64) as usize;
            let y0 = yf.floor().clamp(0.0, (v.h - 1) as f64) as usize;
            let (x1, y1) = ((x0 + 1).min(v.w - 1), (y0 + 1).min(v.h - 1));
            let (fx, fy) = ((xf - x0 as f64).clamp(0.0, 1.0), (yf - y0 as f64).clamp(0.0, 1.0));
            let plane = |z: usize| -> f64 {
                let g = |x: usize, y: usize| v.hu[v.idx(x, y, z)] as f64;
                (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy) + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
            };
            let val = match (v.have[z0], v.have[z1]) {
                (true, true) => plane(z0) * (1.0 - fz) + plane(z1) * fz,
                (true, false) => plane(z0),
                (false, true) => plane(z1),
                _ => continue,
            };
            out.hu[o] = val as f32;
            // classes: the nearest slice, except at a ventricle's edge between two slices, where
            // the HU interpolated between them decides. Thick slices would otherwise give a
            // staircase roof, flat over each slice, and no callosal angle.
            let vent = BClass::Vent as u8;
            let c_at = |z: usize| if v.have[z] { v.cls[v.idx(xn, yn, z)] } else { 0 };
            let (c0, c1, cn) = (c_at(z0), c_at(z1), c_at(zn));
            out.cls[o] = if (c0 == vent || c1 == vent) && c0 != 0 && c1 != 0 && z0 != z1 {
                if val <= VENT_EDGE_HU {
                    vent
                } else if cn == vent {
                    BClass::Brain as u8
                } else {
                    cn
                }
            } else {
                cn
            };
        }
    }
    out
}

/// The head's midsagittal plane: points p (mm, voxel centres at (i + 0.5) · size) with n·p = d.
/// `n` is a unit vector towards the patient's left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub n: [f64; 3],
    pub d: f64,
    /// share of the sampled cavity voxels whose mirror image is cavity too (0–1)
    pub score: f64,
    /// the same for the starting plane (per-slice long axes)
    pub start_score: f64,
}

impl Plane {
    /// The plane's line on slice `z` (index), in the slice's mm space: a point and a unit
    /// direction (None when the plane is parallel to the slices).
    pub fn line_on(&self, z_mm: f64) -> Option<((f64, f64), (f64, f64))> {
        let (nx, ny, nz) = (self.n[0], self.n[1], self.n[2]);
        let q = nx * nx + ny * ny;
        if q < 1e-6 {
            return None;
        }
        let k = (self.d - nz * z_mm) / q;
        let l = q.sqrt();
        Some(((nx * k, ny * k), (-ny / l, nx / l)))
    }
    /// Signed in-plane distance (mm) of a point of slice `z_mm` from the plane's line; + = left.
    pub fn signed_mm(&self, x: f64, y: f64, z_mm: f64) -> f64 {
        let (nx, ny, nz) = (self.n[0], self.n[1], self.n[2]);
        let l = (nx * nx + ny * ny).sqrt().max(1e-9);
        (nx * x + ny * y + nz * z_mm - self.d) / l
    }
}

fn mirror_score(v: &Vol, n: [f64; 3], d: f64, samples: &[(usize, usize, usize)]) -> f64 {
    let (mut hit, mut tot) = (0usize, 0usize);
    for &(x, y, z) in samples {
        let p = [(x as f64 + 0.5) * v.sx, (y as f64 + 0.5) * v.sy, (z as f64 + 0.5) * v.sz];
        let e = n[0] * p[0] + n[1] * p[1] + n[2] * p[2] - d;
        let q = [p[0] - 2.0 * e * n[0], p[1] - 2.0 * e * n[1], p[2] - 2.0 * e * n[2]];
        let (xi, yi, zi) = ((q[0] / v.sx - 0.5).round(), (q[1] / v.sy - 0.5).round(), (q[2] / v.sz - 0.5).round());
        if xi < 0.0 || yi < 0.0 || zi < 0.0 || xi >= v.w as f64 || yi >= v.h as f64 || zi >= v.d as f64 {
            tot += 1;
            continue;
        }
        let zi = zi as usize;
        if !v.have[zi] {
            continue; // the mirror point is on a slice that was not measured: no evidence
        }
        tot += 1;
        if v.cls[v.idx(xi as usize, yi as usize, zi)] != 0 {
            hit += 1;
        }
    }
    if tot == 0 {
        0.0
    } else {
        hit as f64 / tot as f64
    }
}

/// Midsagittal plane by mirror symmetry of the intracranial cavity (the skull's inner table is
/// the reference for the "ideal midline"; brain shifted by a mass does not move it). Starts from
/// `n0`, `d0` and refines the in-plane angle, the tilt out of the slice plane and the offset by
/// coordinate search (4° → 0.25°, 4 mm → 0.25 mm).
pub fn midsagittal(v: &Vol, n0: [f64; 3], d0: f64) -> Option<Plane> {
    let step = if v.w * v.h > 128 * 128 { 2 } else { 1 };
    let mut samples = Vec::new();
    for z in 0..v.d {
        if !v.have[z] {
            continue;
        }
        for y in (0..v.h).step_by(step) {
            for x in (0..v.w).step_by(step) {
                if v.cls[v.idx(x, y, z)] != 0 {
                    samples.push((x, y, z));
                }
            }
        }
    }
    if samples.len() < 500 {
        return None;
    }
    let l = (n0[0] * n0[0] + n0[1] * n0[1] + n0[2] * n0[2]).sqrt().max(1e-9);
    let n0 = [n0[0] / l, n0[1] / l, n0[2] / l];
    let mut th = n0[1].atan2(n0[0]);
    let mut ph = n0[2].clamp(-1.0, 1.0).asin();
    // rotations pivot about the cavity's centre of mass: d = n·c + s
    let m = samples.len() as f64;
    let c = samples.iter().fold([0.0; 3], |a, &(x, y, z)| [a[0] + (x as f64 + 0.5) * v.sx / m, a[1] + (y as f64 + 0.5) * v.sy / m, a[2] + (z as f64 + 0.5) * v.sz / m]);
    let nof = |th: f64, ph: f64| [ph.cos() * th.cos(), ph.cos() * th.sin(), ph.sin()];
    let dot = |n: [f64; 3]| n[0] * c[0] + n[1] * c[1] + n[2] * c[2];
    let mut sft = d0 / l - dot(nof(th, ph));
    let score = |th: f64, ph: f64, sft: f64| {
        let n = nof(th, ph);
        mirror_score(v, n, dot(n) + sft, &samples)
    };
    let start = score(th, ph, sft);
    let mut best = start;
    for (ang, off) in [(4.0f64, 4.0f64), (2.0, 2.0), (1.0, 1.0), (0.5, 0.5), (0.25, 0.25)] {
        let a = ang.to_radians();
        for _ in 0..12 {
            let mut moved = false;
            for (dth, dph, dd) in [(a, 0.0, 0.0), (-a, 0.0, 0.0), (0.0, a, 0.0), (0.0, -a, 0.0), (0.0, 0.0, off), (0.0, 0.0, -off)] {
                let (t2, p2, s2) = (th + dth, (ph + dph).clamp(-0.35, 0.35), sft + dd);
                let sc = score(t2, p2, s2);
                if sc > best + 1e-6 {
                    best = sc;
                    th = t2;
                    ph = p2;
                    sft = s2;
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }
    let n = nof(th, ph);
    Some(Plane { n, d: dot(n) + sft, score: best, start_score: start })
}

/// AP position (mm from the cavity centre, + = anterior) of a calcified pineal gland: voxels
/// ≥ 120 HU classed as calcification inside the cavity, within 5 mm of the midline, in the middle
/// of the cavity's height and from 45 mm behind to 10 mm in front of its centre (choroid plexus
/// calcifications lie ≥ 10 mm off the midline). The posterior commissure lies just in front of
/// and below the pineal, so the callosal-angle plane is taken a few mm in front of it.
pub fn pineal_t(v: &Vol, c: (f64, f64), ant: (f64, f64), left: (f64, f64)) -> Option<f64> {
    let filled: Vec<usize> = (0..v.d).filter(|z| v.have[*z] && v.cls[z * v.w * v.h..(z + 1) * v.w * v.h].iter().any(|k| *k != 0)).collect();
    let (z0, z1) = (*filled.first()?, *filled.last()?);
    let span = (z1 - z0).max(1) as f64;
    let mut ts = Vec::new();
    for z in z0..=z1 {
        let f = (z - z0) as f64 / span;
        let f = if v.up > 0.0 { f } else { 1.0 - f };
        if !(0.25..=0.75).contains(&f) || !v.have[z] {
            continue;
        }
        for y in 0..v.h {
            for x in 0..v.w {
                let i = v.idx(x, y, z);
                if v.cls[i] != BClass::Calc as u8 || v.hu[i] < 120 {
                    continue;
                }
                let (dx, dy) = ((x as f64 + 0.5) * v.sx - c.0, (y as f64 + 0.5) * v.sy - c.1);
                let (u, t) = (dx * left.0 + dy * left.1, dx * ant.0 + dy * ant.1);
                if u.abs() <= 5.0 && (-45.0..=10.0).contains(&t) {
                    ts.push(t);
                }
            }
        }
    }
    if ts.len() < 2 {
        return None;
    }
    ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(ts[ts.len() / 2])
}

/// mm in front of the pineal calcification where the posterior commissure is taken to lie.
pub const PC_FROM_PINEAL_MM: f64 = 5.0;

/// Default plane position: the ventricles' centre of mass along the anterior axis (mm from the
/// cavity centre).
pub fn ventricle_centre_t(v: &Vol, c: (f64, f64), ant: (f64, f64)) -> Option<f64> {
    let (mut s, mut n) = (0.0, 0.0);
    for z in 0..v.d {
        if !v.have[z] {
            continue;
        }
        for y in 0..v.h {
            for x in 0..v.w {
                if v.cls[v.idx(x, y, z)] == BClass::Vent as u8 {
                    let (xm, ym) = ((x as f64 + 0.5) * v.sx, (y as f64 + 0.5) * v.sy);
                    s += (xm - c.0) * ant.0 + (ym - c.1) * ant.1;
                    n += 1.0;
                }
            }
        }
    }
    (n > 0.0).then(|| s / n)
}

#[derive(Clone, Debug)]
pub struct CallosalAngle {
    pub deg: f64,
    /// roof lines (image pixels of the coronal image): right ventricle, left ventricle
    pub right: ((f32, f32), (f32, f32)),
    pub left: ((f32, f32), (f32, f32)),
    /// roof slope below the horizontal, degrees (right, left)
    pub slopes: (f64, f64),
    /// both roofs flat or rising towards the side: a wide angle (≥ 170°) with no vertex to
    /// measure; `deg` is then 180
    pub flat: bool,
}

/// Callosal angle on a coronal image (see the module notes).
pub fn callosal_angle(cor: &Coronal) -> Option<CallosalAngle> {
    let (w, h) = (cor.w, cor.h);
    let min_px = (30.0 / (cor.px * cor.px)).ceil() as usize;
    // each side on its own half of the image (a body joined to the third ventricle or to the
    // other side across a thin septum is cut at the midline); of the pieces on a side, the
    // lateral ventricle body is the highest one of a reasonable size (temporal horns and the
    // third ventricle lie lower)
    // ventricle pixels closed over ~2 mm (noise holes, a ragged wall on thin noisy slices)
    let vent: Vec<bool> = cor.cls.iter().map(|c| *c == BClass::Vent as u8).collect();
    let vent = close_mask(&vent, w, h, ((1.0 / cor.px).round() as usize).max(1));
    let side = |left: bool| -> Option<Vec<usize>> {
        let mask: Vec<bool> = (0..w * h)
            .map(|i| {
                let u = cor.u_of((i % w) as f64 + 0.5);
                vent[i] && (u > 0.0) == left && u.abs() >= cor.px * 0.5
            })
            .collect();
        let comps: Vec<Vec<usize>> = components(&mask, w, h).into_iter().filter(|c| c.len() >= min_px).collect();
        let big = comps.iter().map(|c| c.len()).max()?;
        comps.into_iter().filter(|c| c.len() * 4 >= big).min_by_key(|c| c.iter().map(|i| i / w).min().unwrap_or(h))
    };
    let (rc, lc) = (side(false)?, side(true)?);
    let fit = |c: &[usize]| -> Option<(f64, f64, f64, f64)> {
        // per column: the highest row (smallest y)
        let mut top: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
        for i in c {
            let (x, y) = (i % w, i / w);
            let e = top.entry(x).or_insert(y);
            if y < *e {
                *e = y;
            }
        }
        // |u| (distance from the midline) and height, mm, medial → lateral
        let mut pts: Vec<(f64, f64)> = top.iter().map(|(x, y)| (cor.u_of(*x as f64 + 0.5).abs(), (h - *y) as f64 * cor.px)).collect();
        pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let (umin, umax) = (pts.first()?.0, pts.last()?.0);
        // the bodies lie beside the septum; further out (trigones, temporal horns) the two roofs
        // do not meet at the midline and give no callosal angle
        if umin > 8.0 {
            return None;
        }
        // the roof's apex: the ventricle's highest column (the most medial of equals). On the
        // plane of the callosal angle it lies beside the septum; when it lies further out (frontal
        // horns pointing up, trigones) there is no callosal angle on this plane
        let apex = (0..pts.len()).fold(None, |m: Option<usize>, i| match m {
            Some(j) if pts[j].1 >= pts[i].1 => Some(j),
            _ => Some(i),
        })?;
        if pts[apex].0 > 8.0 {
            return None;
        }
        let lim = umin + (umax - umin) * 0.7;
        let seg: Vec<(f64, f64)> = pts[apex..].iter().copied().take_while(|p| p.0 <= lim).collect();
        // the lateral end of each flat step: on a reformat of thick slices (and on any roof
        // shallower than 45° in pixels) the roof passes through these corners, not the steps
        let mut sel: Vec<(f64, f64)> = Vec::new();
        for i in 0..seg.len() {
            let last = i + 1 == seg.len();
            if last || (seg[i + 1].1 - seg[i].1).abs() > cor.px * 0.5 {
                if !last || sel.len() < 2 {
                    sel.push(seg[i]);
                }
            }
        }
        // a roof falling in one step: the apex and that step's corner
        if sel.len() < 2 && seg.len() >= 2 {
            sel = vec![seg[0], *seg.last()?];
        }
        if sel.len() < 2 || sel[sel.len() - 1].0 - sel[0].0 < 3.0 {
            return None;
        }
        let n = sel.len() as f64;
        let mx = sel.iter().map(|p| p.0).sum::<f64>() / n;
        let my = sel.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = sel.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let sxy: f64 = sel.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        if sxx < 1e-9 {
            return None;
        }
        let slope = sxy / sxx;
        Some((slope, my - slope * mx, seg[0].0, sel[sel.len() - 1].0))
    };
    // a side whose ventricle reaches the septum but whose roof does not fall towards the side
    // (flat or rising): the angle is wide — the opposite of the narrow iNPH angle — but has no
    // vertex to measure; returns the height at the septum and the width, mm
    let flat = |c: &[usize]| -> Option<(f64, f64)> {
        let mut top: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
        for i in c {
            let e = top.entry(i % w).or_insert(i / w);
            *e = (*e).min(i / w);
        }
        let mut pts: Vec<(f64, f64)> = top.iter().map(|(x, y)| (cor.u_of(*x as f64 + 0.5).abs(), (h - *y) as f64 * cor.px)).collect();
        pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let (umin, umax) = (pts.first()?.0, pts.last()?.0);
        if umin > 6.0 || umax - umin < 6.0 {
            return None;
        }
        // medial roof height (median of the first 3 mm) against the highest roof
        let med: Vec<f64> = pts.iter().filter(|p| p.0 <= umin + 3.0).map(|p| p.1).collect();
        let hmed = med[med.len() / 2];
        let hmax = pts.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        (hmax >= hmed - cor.px).then_some((hmed, umax))
    };
    let to_px = |u: f64, hmm: f64| -> (f32, f32) { (((u - cor.u0) / cor.px) as f32, (h as f64 - hmm / cor.px) as f32) };
    let (fr, fl) = (fit(&rc), fit(&lc));
    if let (Some((sr, br, r0, r1)), Some((sl, bl, l0, l1))) = (fr, fl) {
        let ar = (-sr).atan().to_degrees();
        let al = (-sl).atan().to_degrees();
        let deg = 180.0 - ar - al;
        if (-10.0..=85.0).contains(&ar) && (-10.0..=85.0).contains(&al) && (30.0..=170.0).contains(&deg) {
            // lines in image pixels: from the midline (|u| = 0) out to the end of the fitted part
            let right = (to_px(0.0, br), to_px(-r1.max(r0), br + sr * r1.max(r0)));
            let left = (to_px(0.0, bl), to_px(l1.max(l0), bl + sl * l1.max(l0)));
            return Some(CallosalAngle { deg, right, left, slopes: (ar, al), flat: false });
        }
    }
    // both roofs flat or rising (a nearly flat fitted roof counts as flat)
    let nearly_flat = |f: Option<(f64, f64, f64, f64)>| f.map(|x| (-x.0).atan().to_degrees() < 10.0).unwrap_or(false);
    let (qr, ql) = (flat(&rc), flat(&lc));
    if (qr.is_some() || nearly_flat(fr)) && (ql.is_some() || nearly_flat(fl)) {
        let (hr, ur) = qr.or_else(|| fr.map(|x| (x.1, x.3)))?;
        let (hl, ul) = ql.or_else(|| fl.map(|x| (x.1, x.3)))?;
        let right = (to_px(0.0, hr), to_px(-ur * 0.6, hr));
        let left = (to_px(0.0, hl), to_px(ul * 0.6, hl));
        return Some(CallosalAngle { deg: 180.0, right, left, slopes: (0.0, 0.0), flat: true });
    }
    None
}

/// Sulcal-CSF and ventricle share of the cavity per height: (height fraction 0 = lowest measured
/// slice, 1 = top), sulcal share, ventricle share. Filled slices with a cavity only.
pub fn csf_profile(v: &Vol) -> Vec<(f64, f64, f64)> {
    let mut rows = Vec::new();
    for z in 0..v.d {
        if !v.have[z] {
            continue;
        }
        let (mut cav, mut ext, mut ven) = (0usize, 0usize, 0usize);
        for i in z * v.w * v.h..(z + 1) * v.w * v.h {
            let c = v.cls[i];
            if c != 0 {
                cav += 1;
            }
            if c == BClass::Ext as u8 {
                ext += 1;
            }
            if c == BClass::Vent as u8 {
                ven += 1;
            }
        }
        if cav as f64 * v.sx * v.sy >= 1000.0 {
            rows.push((z, ext as f64 / cav as f64, ven as f64 / cav as f64));
        }
    }
    if rows.len() < 2 {
        return Vec::new();
    }
    let (zlo, zhi) = (rows.first().unwrap().0 as f64, rows.last().unwrap().0 as f64);
    rows.iter()
        .map(|(z, e, vn)| {
            let f = (*z as f64 - zlo) / (zhi - zlo).max(1.0);
            (if v.up > 0.0 { f } else { 1.0 - f }, *e, *vn)
        })
        .collect()
}

/// Mean sulcal share in a height band (fractions).
pub fn band_mean(p: &[(f64, f64, f64)], lo: f64, hi: f64) -> Option<f64> {
    let s: Vec<f64> = p.iter().filter(|r| r.0 >= lo && r.0 <= hi).map(|r| r.1).collect();
    (!s.is_empty()).then(|| s.iter().sum::<f64>() / s.len() as f64)
}

/// Age-specific CT cut-offs for the MTA score (mean of left and right) reported by Claus et al.
/// 2017 (memory clinic, CT): < 65 y ≥ 1.0, 65–74 ≥ 1.5, 75–84 ≥ 2.0, ≥ 85 ≥ 2.0.
pub fn mta_cutoff(age: f64) -> f64 {
    if age < 65.0 {
        1.0
    } else if age < 75.0 {
        1.5
    } else {
        2.0
    }
}

/// The classic Scheltens description of each MTA grade.
pub const MTA_GRADES: [&str; 5] = [
    "0: 맥락막열·측두각·해마 정상",
    "1: 맥락막열만 넓어짐",
    "2: 측두각도 넓어짐, 해마 높이 약간 줄어듦",
    "3: 해마 높이 중등도로 줄어듦",
    "4: 해마 높이 심하게 줄어듦",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Coronal image with two ventricle wedges whose roofs fall `slope_deg` below the horizontal.
    fn wedges(slope_deg: f64) -> Coronal {
        let (w, h, px) = (200usize, 160usize, 0.5f64);
        let mut c = Coronal { w, h, px, t: 0.0, hu: vec![30.0; w * h], cls: vec![BClass::Brain as u8; w * h], u0: -50.0 + px / 2.0 };
        let k = slope_deg.to_radians().tan();
        for row in 0..h {
            for col in 0..w {
                let u = c.u_of(col as f64 + 0.5);
                let hm = (h - row) as f64 * px;
                let a = u.abs();
                // septum 2 mm wide; each ventricle 2–22 mm from the midline, floor at 40 mm,
                // roof falling from 60 mm at the septum
                if (2.0..=22.0).contains(&a) && hm >= 40.0 && hm <= 60.0 - k * a {
                    c.cls[row * w + col] = BClass::Vent as u8;
                }
            }
        }
        c
    }

    #[test]
    fn callosal_angle_from_roof_slopes() {
        for (s, want) in [(30.0, 120.0), (50.0, 80.0)] {
            let ca = callosal_angle(&wedges(s)).unwrap();
            assert!((ca.deg - want).abs() < 4.0, "slope {s}: {}", ca.deg);
        }
    }

    #[test]
    fn coronal_reformat_of_a_stacked_volume() {
        // 1 mm pixels, 2 mm slices, 40 slices up; a ventricle box at 20–40 mm left-right of …
        let (sw, sh, d) = (100usize, 100usize, 40usize);
        let mut v = Vol::new(sw, sh, d, 1.0, 1.0, 2.0, 1.0);
        for z in 0..d {
            let mut hu = vec![30.0f32; sw * sh];
            let mut cls = vec![BClass::Brain as u8; sw * sh];
            for y in 0..sh {
                for x in 0..sw {
                    // a vertical rod 10 × 10 mm at x 60–70, y 45–55, from slice 10 to 29
                    if (60..70).contains(&x) && (45..55).contains(&y) && (10..30).contains(&z) {
                        hu[y * sw + x] = 5.0;
                        cls[y * sw + x] = BClass::Vent as u8;
                    }
                }
            }
            v.put(z, &hu, &cls, sw, sh);
        }
        // axes: centre (50, 50) mm, anterior = −y, left = +x
        let cor = coronal(&v, (50.0, 50.0), (0.0, -1.0), (1.0, 0.0), 0.0, 45.0);
        let n: usize = cor.cls.iter().filter(|c| **c == BClass::Vent as u8).count();
        // 10 mm wide × 40 mm high = 400 mm² at 1 mm pixels
        assert!((n as f64 - 400.0).abs() < 60.0, "area {n}");
        // the rod lies at u = +10..+20 mm (patient left = image right)
        let cols: Vec<usize> = (0..cor.w * cor.h).filter(|i| cor.cls[*i] == BClass::Vent as u8).map(|i| i % cor.w).collect();
        let mu = cols.iter().map(|c| cor.u_of(*c as f64 + 0.5)).sum::<f64>() / cols.len() as f64;
        assert!((mu - 15.0).abs() < 1.5, "u {mu}");
        assert!((ventricle_centre_t(&v, (50.0, 50.0), (0.0, -1.0)).unwrap() - 0.0).abs() < 1.0);
        let p = csf_profile(&v);
        assert!(!p.is_empty() && p.iter().all(|r| r.0 >= 0.0 && r.0 <= 1.0));
    }

    #[test]
    fn mta_cutoffs() {
        assert_eq!(mta_cutoff(60.0), 1.0);
        assert_eq!(mta_cutoff(70.0), 1.5);
        assert_eq!(mta_cutoff(80.0), 2.0);
        assert_eq!(mta_cutoff(90.0), 2.0);
    }
    #[test]
    fn midsagittal_plane_of_a_tilted_head() {
        // an ellipsoidal cavity (semi-axes 60 left-right, 80 front-back, 50 up-down mm) whose
        // symmetry plane is rotated 8° in the slices and offset 5 mm; 1 mm voxels, 2 mm slices
        let (sw, sh, d) = (200usize, 200usize, 60usize);
        let mut v = Vol::new(sw, sh, d, 1.0, 1.0, 2.0, 1.0);
        let th = 8f64.to_radians();
        let (cx, cy, cz) = (105.0, 100.0, 60.0);
        for z in 0..d {
            let mut cls = vec![0u8; sw * sh];
            let hu = vec![30.0f32; sw * sh];
            for y in 0..sh {
                for x in 0..sw {
                    let (dx, dy, dz) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy, (z as f64 + 0.5) * 2.0 - cz);
                    let (u, t) = (dx * th.cos() + dy * th.sin(), -dx * th.sin() + dy * th.cos());
                    // a little asymmetric content inside must not matter: only the cavity counts
                    if (u / 60.0).powi(2) + (t / 80.0).powi(2) + (dz / 50.0).powi(2) <= 1.0 {
                        cls[y * sw + x] = if u > 20.0 && t > 0.0 { BClass::Vent as u8 } else { BClass::Brain as u8 };
                    }
                }
            }
            v.put(z, &hu, &cls, sw, sh);
        }
        // start from the unrotated axis through the wrong centre
        let p = midsagittal(&v, [1.0, 0.0, 0.0], 100.0).unwrap();
        let ang = p.n[1].atan2(p.n[0]).to_degrees();
        assert!((ang - 8.0).abs() < 1.0, "angle {ang}");
        assert!(p.score > 0.97 && p.score > p.start_score, "{} {}", p.score, p.start_score);
        // the plane passes through the true centre
        assert!(p.signed_mm(cx, cy, cz).abs() < 1.0, "offset {}", p.signed_mm(cx, cy, cz));
    }

    /// Axial volume (1 mm pixels, 5 mm slices) with lateral ventricle bodies whose roofs fall
    /// `slope` degrees below the horizontal from the septum, a third ventricle joined to them
    /// below and larger temporal horns lower down.
    fn ventricle_volume(slope: f64) -> Vol {
        let (sw, sh, d) = (200usize, 200usize, 24usize);
        let mut v = Vol::new(sw, sh, d, 1.0, 1.0, 5.0, 1.0);
        let k = slope.to_radians().tan();
        for z in 0..d {
            let hm = (z as f64 + 0.5) * 5.0;
            let mut hu = vec![32.0f32; sw * sh];
            let mut cls = vec![BClass::Brain as u8; sw * sh];
            for y in 0..sh {
                for x in 0..sw {
                    let a = (x as f64 + 0.5 - 100.0).abs();
                    let ap = (y as f64 + 0.5 - 100.0).abs();
                    let body = (2.0..=24.0).contains(&a) && ap <= 15.0 && hm >= 40.0 && hm <= 80.0 - k * a;
                    let third = a < 3.0 && ap <= 10.0 && (25.0..=45.0).contains(&hm);
                    let temporal = (28.0..=48.0).contains(&a) && ap <= 12.0 && (10.0..=35.0).contains(&hm);
                    if body || third || temporal {
                        hu[y * sw + x] = 7.0;
                        cls[y * sw + x] = BClass::Vent as u8;
                    }
                }
            }
            v.put(z, &hu, &cls, sw, sh);
        }
        v
    }

    #[test]
    fn callosal_angle_on_a_reformat_of_thick_axial_slices() {
        for (s, want) in [(35.0, 110.0), (55.0, 70.0)] {
            let v = ventricle_volume(s);
            let cor = coronal(&v, (100.0, 100.0), (0.0, -1.0), (1.0, 0.0), 0.0, 80.0);
            let ca = callosal_angle(&cor).unwrap_or_else(|| panic!("slope {s}: not measured"));
            assert!((ca.deg - want).abs() < 8.0, "slope {s}: {:.1}° (roofs {:.1} / {:.1})", ca.deg, ca.slopes.0, ca.slopes.1);
        }
    }

    #[test]
    fn implausible_roofs_are_not_measured() {
        // roofs rising towards the sides (slope −30°): no vertex — reported as a wide, flat
        // angle, never as a number
        let ca = callosal_angle(&wedges(-30.0)).expect("flat result");
        assert!(ca.flat && ca.deg >= 170.0);
        // measured roofs are not flat
        assert!(!callosal_angle(&wedges(30.0)).unwrap().flat);
    }

}
