//! Vertebral compression fractures on CT — rules only, no UI.
//!
//! 1. Centre line of the vertebral bodies: on every axial slice, the largest bone component
//!    (HU ≥ `bone_hu`) within 35 mm of the body's left–right centre and behind its centre; when it
//!    is a whole vertebra (≥ 25 mm front to back), its front 40 % is the body. Disc levels and
//!    misses are filled in along the spine and the line is smoothed (median, then mean, ± 5 mm).
//! 2. Curved sagittal reformat along that line (a 6 mm thick slab, mean), anterior on the left.
//! 3. Discs: minima of the mean HU along the body's middle (± 8 mm) — at least 25 HU below the
//!    brighter of the two sides within 25 mm, at least 15 mm apart. A vertebral body = between
//!    two discs (15–60 mm).
//! 4. Walls at mid-height: from the body's middle forwards and backwards until the HU falls
//!    below halfway between the body and 30 HU (soft tissue / spinal canal). Heights at 15 %,
//!    50 % and 85 % of the depth (Ha, Hm, Hp): the run of rows above halfway between the body's
//!    and the neighbouring discs' HU, edges interpolated.
//! 5. Deformity: shape = 1 − min(Ha, Hm, Hp) / max(Ha, Hm, Hp) (wedge / biconcave / posterior),
//!    crush = 1 − max(H) / the median of the neighbours' max(H) (up to two on each side).
//!    Grade by height loss (Genant 1993 semiquantitative grades as given in reviews: < 20 % none,
//!    20–25 % grade 1, 25–40 % grade 2, ≥ 40 % grade 3; the original's area criterion is left
//!    out, as most users now do). Genant's method is visual; applying its limits to measured
//!    heights is a morphometric approximation and is said so in the UI.

#[derive(Clone, Debug, Default)]
pub struct SVol {
    pub w: usize,
    pub h: usize,
    pub d: usize,
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub stride: usize,
    /// +1: slice index increases towards the head
    pub up: f64,
    pub hu: Vec<i16>,
    pub have: Vec<bool>,
}

impl SVol {
    pub fn new(src_w: usize, src_h: usize, d: usize, sx: f64, sy: f64, sz: f64, up: f64, max_px: usize) -> SVol {
        let stride = src_w.max(src_h).div_ceil(max_px.max(64)).max(1);
        let (w, h) = (src_w.div_ceil(stride), src_h.div_ceil(stride));
        SVol { w, h, d, sx: sx * stride as f64, sy: sy * stride as f64, sz, stride, up: if up < 0.0 { -1.0 } else { 1.0 }, hu: vec![-1024; w * h * d], have: vec![false; d] }
    }
    pub fn put(&mut self, z: usize, hu: &[f32], sw: usize, sh: usize) {
        if z >= self.d || hu.len() < sw * sh {
            return;
        }
        let st = self.stride;
        for y in 0..self.h {
            for x in 0..self.w {
                let (mut s, mut n) = (0.0f32, 0.0f32);
                for dy in 0..st {
                    for dx in 0..st {
                        let (ix, iy) = (x * st + dx, y * st + dy);
                        if ix < sw && iy < sh {
                            s += hu[iy * sw + ix];
                            n += 1.0;
                        }
                    }
                }
                self.hu[(z * self.h + y) * self.w + x] = if n > 0.0 { (s / n).round().clamp(-1024.0, 3071.0) as i16 } else { -1024 };
            }
        }
        self.have[z] = true;
    }
    fn slice(&self, z: usize) -> &[i16] {
        &self.hu[z * self.w * self.h..(z + 1) * self.w * self.h]
    }
    /// Bilinear HU at (x, y) mm of slice z (voxel centres at (i + 0.5) · size).
    fn at_mm(&self, z: usize, xm: f64, ym: f64) -> f64 {
        let (xf, yf) = (xm / self.sx - 0.5, ym / self.sy - 0.5);
        if xf < 0.0 || yf < 0.0 || xf > (self.w - 1) as f64 || yf > (self.h - 1) as f64 {
            return -1024.0;
        }
        let (x0, y0) = (xf.floor() as usize, yf.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (xf - x0 as f64, yf - y0 as f64);
        let s = self.slice(z);
        let g = |x: usize, y: usize| s[y * self.w + x] as f64;
        (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy) + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deform {
    None,
    Wedge,
    Biconcave,
    /// posterior height lowest
    Posterior,
    Crush,
}

impl Deform {
    pub fn ko(self) -> &'static str {
        match self {
            Deform::None => "—",
            Deform::Wedge => "쐐기형 (앞 높이 감소)",
            Deform::Biconcave => "양오목형 (가운데 감소)",
            Deform::Posterior => "뒤 높이 감소",
            Deform::Crush => "압궤형 (전체 감소)",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Vertebra {
    /// rows of the reformat: the two disc centres around it
    pub disc_rows: (f64, f64),
    /// AP position (mm, reformat coordinate) of the walls and the three height columns
    pub t_ant: f64,
    pub t_post: f64,
    pub cols: [f64; 3],
    /// upper and lower edge (rows, fractional) of each column
    pub edges: [(f64, f64); 3],
    /// Ha, Hm, Hp, mm
    pub h: [f64; 3],
    pub body_hu: f64,
    pub disc_hu: f64,
    pub low_contrast: bool,
    /// median of the neighbours' max height, mm
    pub h_ref: Option<f64>,
    /// height loss, 0–1
    pub deform: f64,
    pub kind: Deform,
    pub grade: u8,
    /// the slice of its middle row
    pub mid_slice: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SpineResult {
    /// curved sagittal reformat: rows top (head) → bottom, columns anterior → posterior
    pub sag: Vec<f32>,
    pub sag_w: usize,
    pub sag_h: usize,
    /// column size, mm; row size = `row_mm`
    pub col_mm: f64,
    pub row_mm: f64,
    /// AP coordinate (mm, + = posterior, 0 = the centre line) of column 0
    pub t0: f64,
    /// slice index of each row
    pub row_slice: Vec<usize>,
    /// centre line per row, image mm of the reduced volume (x, y)
    pub centre: Vec<(f64, f64)>,
    /// rows where the centre line was found directly (not filled in)
    pub found: Vec<bool>,
    pub discs: Vec<f64>,
    pub verts: Vec<Vertebra>,
    pub notes: Vec<String>,
}

impl SpineResult {
    pub fn col_of(&self, t: f64) -> f64 {
        (t - self.t0) / self.col_mm
    }
}

pub fn grade_of(loss: f64) -> u8 {
    if loss >= 0.40 {
        3
    } else if loss >= 0.25 {
        2
    } else if loss >= 0.20 {
        1
    } else {
        0
    }
}

fn largest_component(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut lab = vec![0u32; w * h];
    let mut best: (usize, u32) = (0, 0);
    let mut id = 0u32;
    let mut stack = Vec::new();
    for s in 0..w * h {
        if !mask[s] || lab[s] != 0 {
            continue;
        }
        id += 1;
        let mut n = 0;
        lab[s] = id;
        stack.push(s);
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = (i % w, i / w);
            for j in [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
                if mask[j] && lab[j] == 0 {
                    lab[j] = id;
                    stack.push(j);
                }
            }
        }
        if n > best.0 {
            best = (n, id);
        }
    }
    lab.iter().map(|l| *l == best.1 && best.1 != 0).collect()
}

/// Vertebral-body centre on one slice, mm (reduced-volume image space).
fn body_centre(v: &SVol, z: usize, post: (f64, f64), lat: (f64, f64), bone_hu: f64) -> Option<(f64, f64)> {
    let (w, h) = (v.w, v.h);
    let s = v.slice(z);
    let body = largest_component(&s.iter().map(|x| *x as f64 > -300.0).collect::<Vec<_>>(), w, h);
    let (mut n, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for i in 0..w * h {
        if body[i] {
            n += 1.0;
            cx += (i % w) as f64 + 0.5;
            cy += (i / w) as f64 + 0.5;
        }
    }
    if n < 100.0 {
        return None;
    }
    let (cx, cy) = (cx / n * v.sx, cy / n * v.sy);
    let pr = |x: f64, y: f64| ((x - cx) * post.0 + (y - cy) * post.1, (x - cx) * lat.0 + (y - cy) * lat.1);
    // bone near the left–right centre, behind the body's centre − 20 mm
    let mask: Vec<bool> = (0..w * h)
        .map(|i| {
            if !body[i] || (s[i] as f64) < bone_hu {
                return false;
            }
            let (p, l) = pr(((i % w) as f64 + 0.5) * v.sx, ((i / w) as f64 + 0.5) * v.sy);
            l.abs() <= 35.0 && p >= -20.0
        })
        .collect();
    let comp = largest_component(&mask, w, h);
    let pts: Vec<(f64, f64, f64, f64)> = (0..w * h)
        .filter(|i| comp[*i])
        .map(|i| {
            let (x, y) = (((i % w) as f64 + 0.5) * v.sx, ((i / w) as f64 + 0.5) * v.sy);
            let (p, l) = pr(x, y);
            (x, y, p, l)
        })
        .collect();
    if (pts.len() as f64) * v.sx * v.sy < 100.0 {
        return None;
    }
    let pmin = pts.iter().map(|q| q.2).fold(f64::MAX, f64::min);
    let pmax = pts.iter().map(|q| q.2).fold(f64::MIN, f64::max);
    if pmax - pmin < 25.0 {
        return None;
    }
    let cut = pmin + 0.4 * (pmax - pmin);
    let front: Vec<&(f64, f64, f64, f64)> = pts.iter().filter(|q| q.2 <= cut).collect();
    if front.is_empty() {
        return None;
    }
    let m = front.len() as f64;
    Some((front.iter().map(|q| q.0).sum::<f64>() / m, front.iter().map(|q| q.1).sum::<f64>() / m))
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

/// The analysis. `post` / `lat`: unit vectors of the patient's posterior / left in image (x, y).
pub fn analyze(v: &SVol, post: (f64, f64), lat: (f64, f64), bone_hu: f64) -> Result<SpineResult, String> {
    if v.d < 10 {
        return Err("영상이 너무 적습니다 (척추 분석은 연속된 축상 영상이 필요).".into());
    }
    // rows top → bottom
    let row_slice: Vec<usize> = (0..v.d).map(|r| if v.up > 0.0 { v.d - 1 - r } else { r }).filter(|z| v.have[*z]).collect();
    let n = row_slice.len();
    let mut raw: Vec<Option<(f64, f64)>> = row_slice.iter().map(|z| body_centre(v, *z, post, lat, bone_hu)).collect();
    let found: Vec<bool> = raw.iter().map(|c| c.is_some()).collect();
    let nf = found.iter().filter(|f| **f).count();
    if nf < 5 {
        return Err("척추체를 찾지 못했습니다. 척추가 들어 있는 몸통 CT(축상)인지 확인하세요.".into());
    }
    // reject jumps: farther than 15 mm from the median of the found centres within ± 20 mm
    let k = (20.0 / v.sz).ceil() as usize;
    let snapshot = raw.clone();
    for i in 0..n {
        let Some(c) = snapshot[i] else { continue };
        let mut xs: Vec<f64> = Vec::new();
        let mut ys: Vec<f64> = Vec::new();
        for j in i.saturating_sub(k)..(i + k + 1).min(n) {
            if let Some(q) = snapshot[j] {
                xs.push(q.0);
                ys.push(q.1);
            }
        }
        let (mx, my) = (median(&mut xs), median(&mut ys));
        if ((c.0 - mx).powi(2) + (c.1 - my).powi(2)).sqrt() > 15.0 {
            raw[i] = None;
        }
    }
    // fill in (linear between found rows, constant at the ends)
    let idx: Vec<usize> = (0..n).filter(|i| raw[*i].is_some()).collect();
    if idx.len() < 5 {
        return Err("척추체 중심선이 이어지지 않습니다.".into());
    }
    let mut cen: Vec<(f64, f64)> = vec![(0.0, 0.0); n];
    for i in 0..n {
        let a = idx.iter().rev().find(|j| **j <= i).copied();
        let b = idx.iter().find(|j| **j >= i).copied();
        cen[i] = match (a, b) {
            (Some(a), Some(b)) if a != b => {
                let (pa, pb) = (raw[a].unwrap(), raw[b].unwrap());
                let f = (i - a) as f64 / (b - a) as f64;
                (pa.0 + (pb.0 - pa.0) * f, pa.1 + (pb.1 - pa.1) * f)
            }
            (Some(a), _) => raw[a].unwrap(),
            (_, Some(b)) => raw[b].unwrap(),
            _ => (0.0, 0.0),
        };
    }
    // smooth: median then mean over ± 5 mm (left–right) and ± 15 mm (front–back: the curvature
    // of the spine changes slowly, while a collapsed body shifts the centre of its front part)
    let k = ((5.0 / v.sz).round() as usize).max(1);
    let kap = ((15.0 / v.sz).round() as usize).max(1);
    // split into the post (front–back) and lat (left–right) components, smooth each
    let comp = |c: (f64, f64)| (c.0 * post.0 + c.1 * post.1, c.0 * lat.0 + c.1 * lat.1);
    let pl: Vec<(f64, f64)> = cen.iter().map(|c| comp(*c)).collect();
    let smooth = |vals: &[f64], k: usize| -> Vec<f64> {
        let med: Vec<f64> = (0..n)
            .map(|i| {
                let mut w: Vec<f64> = vals[i.saturating_sub(k)..(i + k + 1).min(n)].to_vec();
                median(&mut w)
            })
            .collect();
        (0..n)
            .map(|i| {
                let r = i.saturating_sub(k)..(i + k + 1).min(n);
                let m = r.len() as f64;
                med[r].iter().sum::<f64>() / m
            })
            .collect()
    };
    let ps_ = smooth(&pl.iter().map(|q| q.0).collect::<Vec<_>>(), kap);
    let ls_ = smooth(&pl.iter().map(|q| q.1).collect::<Vec<_>>(), k);
    // back to image mm (post and lat are orthonormal)
    let cen: Vec<(f64, f64)> = (0..n).map(|i| (ps_[i] * post.0 + ls_[i] * lat.0, ps_[i] * post.1 + ls_[i] * lat.1)).collect();

    // curved sagittal reformat: t from −55 (anterior) to +35 mm
    let col_mm = v.sx.min(v.sy);
    let t0 = -55.0;
    let sag_w = (90.0 / col_mm).round() as usize;
    let mut sag = vec![-1024.0f32; sag_w * n];
    for r in 0..n {
        let z = row_slice[r];
        for c in 0..sag_w {
            let t = t0 + (c as f64 + 0.5) * col_mm;
            let mut s = 0.0;
            for l in [-3.0, -1.5, 0.0, 1.5, 3.0] {
                let (x, y) = (cen[r].0 + t * post.0 + l * lat.0, cen[r].1 + t * post.1 + l * lat.1);
                s += v.at_mm(z, x, y);
            }
            sag[r * sag_w + c] = (s / 5.0) as f32;
        }
    }
    let mut notes: Vec<String> = Vec::new();
    let at = |r: usize, t: f64| -> f64 {
        let c = (t - t0) / col_mm;
        let c0 = c.floor().clamp(0.0, (sag_w - 1) as f64) as usize;
        let c1 = (c0 + 1).min(sag_w - 1);
        let f = (c - c0 as f64).clamp(0.0, 1.0);
        sag[r * sag_w + c0] as f64 * (1.0 - f) + sag[r * sag_w + c1] as f64 * f
    };
    // mean HU of a column band (t ± half) on row r
    let band = |r: usize, t: f64, half: f64| -> f64 {
        let mut s = 0.0f64;
        let mut m = 0.0f64;
        let mut q = t - half;
        while q <= t + half + 1e-9 {
            s += at(r, q);
            m += 1.0;
            q += col_mm;
        }
        s / m.max(1.0)
    };
    // profile along the body middle, smoothed (σ 1.5 mm)
    let prof: Vec<f64> = (0..n).map(|r| band(r, 0.0, 8.0)).collect();
    let sig = (1.5 / v.sz).max(0.5);
    let kr = (3.0 * sig).ceil() as isize;
    let ps: Vec<f64> = (0..n as isize)
        .map(|i| {
            let (mut s, mut wsum) = (0.0, 0.0);
            for d in -kr..=kr {
                let j = (i + d).clamp(0, n as isize - 1) as usize;
                let wt = (-(d as f64).powi(2) / (2.0 * sig * sig)).exp();
                s += prof[j] * wt;
                wsum += wt;
            }
            s / wsum
        })
        .collect();
    // discs
    let win = (6.0 / v.sz).round().max(1.0) as usize;
    let side = (25.0 / v.sz).round().max(2.0) as usize;
    let mut cand: Vec<(usize, f64)> = Vec::new();
    for i in 1..n.saturating_sub(1) {
        let lo = i.saturating_sub(win);
        let hi = (i + win + 1).min(n);
        if ps[lo..hi].iter().any(|x| *x < ps[i]) {
            continue;
        }
        let lmax = ps[i.saturating_sub(side)..=i].iter().cloned().fold(f64::MIN, f64::max);
        let rmax = ps[i..(i + side + 1).min(n)].iter().cloned().fold(f64::MIN, f64::max);
        if lmax.min(rmax) - ps[i] >= 25.0 && i > win && i + win < n {
            cand.push((i, ps[i]));
        }
    }
    let sep = (15.0 / v.sz).round() as usize;
    let mut discs: Vec<(usize, f64)> = Vec::new();
    for c in cand {
        match discs.last_mut() {
            Some(l) if c.0 - l.0 < sep => {
                if c.1 < l.1 {
                    *l = c;
                }
            }
            _ => discs.push(c),
        }
    }
    let disc_rows: Vec<f64> = discs.iter().map(|d| d.0 as f64).collect();
    let mut verts: Vec<Vertebra> = Vec::new();
    if discs.len() < 2 {
        notes.push("디스크(척추체 사이)를 2개 이상 찾지 못했습니다. 척추 범위가 짧거나 대비가 낮습니다.".into());
    }
    // vertebral bodies
    for pair in discs.windows(2) {
        let ((r0, p0), (r1, p1)) = (pair[0], pair[1]);
        let len_mm = (r1 - r0) as f64 * v.sz;
        if !(15.0..=60.0).contains(&len_mm) {
            continue;
        }
        let l = r1 - r0;
        let (c0, c1) = (r0 + l / 4, r1 - l / 4);
        let mut core: Vec<f64> = Vec::new();
        for r in c0..=c1 {
            let mut q = -8.0;
            while q <= 8.0 {
                core.push(at(r, q));
                q += col_mm;
            }
        }
        let body_hu = median(&mut core);
        let disc_hu = (p0 + p1) / 2.0;
        let thr = (body_hu + disc_hu) / 2.0;
        let rm = (r0 + r1) / 2;
        // walls at mid-height (rows rm ± 2 averaged)
        let wall_thr = (body_hu + 30.0) / 2.0;
        let mid = |t: f64| -> f64 {
            let rr = rm.saturating_sub(2)..(rm + 3).min(n);
            let m = rr.len() as f64;
            rr.map(|r| at(r, t)).sum::<f64>() / m
        };
        let walk = |dir: f64, limit: f64| -> Option<f64> {
            let mut t = 0.0f64;
            let mut below = 0;
            let mut last_above = 0.0f64;
            while t.abs() <= limit {
                if mid(t) < wall_thr {
                    below += 1;
                    if below >= 2 {
                        return Some(last_above + dir * col_mm / 2.0);
                    }
                } else {
                    below = 0;
                    last_above = t;
                }
                t += dir * col_mm;
            }
            None
        };
        let (ta, tp) = match (walk(-1.0, 40.0), walk(1.0, 30.0)) {
            (Some(a), Some(p)) if (15.0..=60.0).contains(&(p - a)) => (a, p),
            _ => (-15.0, 15.0),
        };
        let depth = tp - ta;
        let cols = [ta + 0.15 * depth, ta + 0.5 * depth, ta + 0.85 * depth];
        let mut edges = [(0.0, 0.0); 3];
        let mut hh = [0.0; 3];
        let lim_up = r0 as f64 - 0.3 * l as f64;
        let lim_dn = r1 as f64 + 0.3 * l as f64;
        for (k, t) in cols.iter().enumerate() {
            let val = |r: usize| band(r, *t, 1.5);
            // upward from the middle
            let edge = |dir: isize| -> f64 {
                let mut r = rm as isize;
                let mut prev = val(rm);
                loop {
                    let nr = r + dir;
                    if nr < 0 || nr >= n as isize || (nr as f64) < lim_up || (nr as f64) > lim_dn {
                        return r as f64;
                    }
                    let cur = val(nr as usize);
                    let nxt = {
                        let n2 = nr + dir;
                        if n2 >= 0 && (n2 as usize) < n { val(n2 as usize) } else { cur }
                    };
                    if cur < thr && nxt < thr {
                        // interpolate the crossing between r and nr
                        let f = if (prev - cur).abs() > 1e-9 { ((prev - thr) / (prev - cur)).clamp(0.0, 1.0) } else { 0.5 };
                        return r as f64 + dir as f64 * f;
                    }
                    prev = cur;
                    r = nr;
                }
            };
            let (u, d) = (edge(-1), edge(1));
            edges[k] = (u, d);
            hh[k] = (d - u) * v.sz;
        }
        verts.push(Vertebra {
            disc_rows: (r0 as f64, r1 as f64),
            t_ant: ta,
            t_post: tp,
            cols,
            edges,
            h: hh,
            body_hu,
            disc_hu,
            low_contrast: body_hu - disc_hu < 25.0,
            h_ref: None,
            deform: 0.0,
            kind: Deform::None,
            grade: 0,
            mid_slice: row_slice[rm],
        });
    }
    // deformity and grade
    let maxh: Vec<f64> = verts.iter().map(|v| v.h.iter().cloned().fold(0.0, f64::max)).collect();
    for i in 0..verts.len() {
        let hv = verts[i].h;
        let mx = maxh[i].max(1e-9);
        let mn = hv.iter().cloned().fold(f64::MAX, f64::min);
        let shape = 1.0 - mn / mx;
        let kmin = (0..3).min_by(|a, b| hv[*a].partial_cmp(&hv[*b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0);
        let mut nb: Vec<f64> = Vec::new();
        for j in [i as isize - 2, i as isize - 1, i as isize + 1, i as isize + 2] {
            if j >= 0 && (j as usize) < verts.len() {
                nb.push(maxh[j as usize]);
            }
        }
        let h_ref = (nb.len() >= 2).then(|| median(&mut nb));
        let crush = h_ref.map(|r| 1.0 - mx / r).unwrap_or(0.0);
        let (loss, kind) = if crush >= shape && crush >= 0.20 {
            (crush, Deform::Crush)
        } else if shape >= 0.20 {
            (shape, [Deform::Wedge, Deform::Biconcave, Deform::Posterior][kmin])
        } else {
            (shape.max(crush), Deform::None)
        };
        let vt = &mut verts[i];
        vt.h_ref = h_ref;
        vt.deform = loss.max(0.0);
        vt.grade = grade_of(loss);
        vt.kind = if vt.grade == 0 { Deform::None } else { kind };
    }
    if verts.iter().any(|v| v.low_contrast) {
        notes.push("일부 척추체는 디스크와의 HU 차이가 25 HU 미만이라 높이가 부정확할 수 있습니다 (골다공증·잡음).".into());
    }
    Ok(SpineResult { sag, sag_w, sag_h: n, col_mm, row_mm: v.sz, t0, row_slice, centre: cen, found, discs: disc_rows, verts, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 mm voxels, 1 mm slices: a trunk with a column of 6 vertebral bodies (25 mm high, 8 mm
    /// discs), posterior elements around a canal, and body 4 wedged (front 14 mm, back 25 mm).
    fn phantom() -> SVol {
        let (w, h) = (160usize, 160usize);
        let n_v = 6;
        let (vh, dh) = (25.0, 8.0);
        let d = (n_v as f64 * (vh + dh) + 20.0) as usize;
        let mut v = SVol::new(w, h, d, 1.0, 1.0, 1.0, 1.0, 320);
        for z in 0..d {
            // height from the top of the column (z grows upwards: top = last slice)
            let depth_from_top = (d - 1 - z) as f64 + 0.5 - 10.0;
            let mut img = vec![-1000.0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
                    let i = y * w + x;
                    if ((fx - 80.0) / 70.0).powi(2) + ((fy - 80.0) / 60.0).powi(2) <= 1.0 {
                        img[i] = 40.0;
                    }
                    // canal right behind the body (x 72–88, y 110–124), pedicles beside it and the
                    // lamina behind it (continuous in z)
                    if (66.0..94.0).contains(&fx) && (108.0..130.0).contains(&fy) {
                        img[i] = if (72.0..88.0).contains(&fx) && (110.0..124.0).contains(&fy) { 20.0 } else { 500.0 };
                    }
                    // body region: x 62–98, y 80–110 (front = small y)
                    if (62.0..98.0).contains(&fx) && (80.0..110.0).contains(&fy) && depth_from_top >= 0.0 {
                        let k = (depth_from_top / (vh + dh)).floor();
                        let local = depth_from_top - k * (vh + dh);
                        if k < n_v as f64 {
                            // body k occupies local in [dh, dh + vh) (disc above it)
                            let mut top = dh;
                            if k as usize == 3 {
                                // wedge: the upper endplate drops towards the front
                                let frac = (fy - 80.0) / 30.0; // 0 front, 1 back
                                top = dh + (vh - 14.0) * (1.0 - frac);
                            }
                            if local >= top && local < dh + vh {
                                let edge = (local - top).min(dh + vh - local);
                                img[i] = if edge < 1.5 { 400.0 } else { 230.0 };
                            } else {
                                img[i] = 90.0;
                            }
                        } else {
                            img[i] = 90.0;
                        }
                    }
                }
            }
            v.put(z, &img, w, h);
        }
        v
    }

    #[test]
    fn finds_bodies_heights_and_the_wedge() {
        let v = phantom();
        let r = analyze(&v, (0.0, 1.0), (1.0, 0.0), 180.0).unwrap();
        for vt in &r.verts {
            eprintln!("discs {:?} h {:?} edges {:?} cols {:?} walls {} {} grade {} deform {:.2} body {:.0} disc {:.0}", vt.disc_rows, vt.h, vt.edges, vt.cols, vt.t_ant, vt.t_post, vt.grade, vt.deform, vt.body_hu, vt.disc_hu);
        }
        assert!(r.verts.len() >= 4, "vertebrae {} discs {:?} notes {:?}", r.verts.len(), r.discs, r.notes);
        let wedge: Vec<&Vertebra> = r.verts.iter().filter(|v| v.grade > 0).collect();
        assert_eq!(wedge.len(), 1, "{:?}", r.verts.iter().map(|v| (v.h, v.grade)).collect::<Vec<_>>());
        assert_eq!(wedge[0].kind, Deform::Wedge);
        assert!(wedge[0].h[2] > wedge[0].h[0] + 6.0, "{:?} cols {:?} walls {} {}", wedge[0].h, wedge[0].cols, wedge[0].t_ant, wedge[0].t_post);
        for vt in r.verts.iter().filter(|v| v.grade == 0) {
            for hh in vt.h {
                assert!((hh - 25.0).abs() < 2.5, "normal height {hh}");
            }
        }
    }

    #[test]
    fn grades() {
        assert_eq!(grade_of(0.1), 0);
        assert_eq!(grade_of(0.22), 1);
        assert_eq!(grade_of(0.3), 2);
        assert_eq!(grade_of(0.45), 3);
    }
}
