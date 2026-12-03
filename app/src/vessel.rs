//! CT angiography (any body region: head, neck, trunk, legs) — rules only, no UI.
//!
//! * `bone_mask_slice`: bone to hide in the 3-D vessel view. Cortex = HU ≥ `cortex_hu`
//!   (default 700: cortical bone is far above a contrast-filled lumen, which is usually
//!   200–600 HU). Marrow enclosed by cortex is filled only for holes of `min_hole_cm2` to
//!   `max_hole_cm2` (default 1–40 cm²): vertebral bodies and long-bone shafts are filled, while the
//!   transverse foramina (vertebral artery, < 1 cm²) and the cranial cavity (≫ 40 cm²) are not.
//!   The mask is widened by `grow_mm` to take the partial-volume halo. A vessel running within
//!   that distance of bone is cut there — that is the known limit of threshold bone removal
//!   without a non-contrast (subtraction) or dual-energy scan.
//! * `measure_lumen`: cross-section of the lumen around a clicked point, edge at half maximum
//!   (FWHM: halfway between the lumen's peak HU and the surrounding tissue), the usual way to
//!   size a vessel on CTA independent of the display window. Calcified plaque (much brighter
//!   than the lumen) is not lumen. Reported: area, area-equivalent diameter, minimum and
//!   maximum diameter (minimum / maximum caliper of the outline). On an oblique cut the outline
//!   is an ellipse; the minimum diameter is then still the true diameter of a round vessel.
//! * `stenosis`: % diameter and % area reduction against a reference cross-section (for the
//!   carotid the NASCET convention: the normal distal internal carotid as the reference).

/// Pixels of bone to hide (true = bone).
pub fn bone_mask_slice(hu: &[f32], w: usize, h: usize, sx: f64, sy: f64, cortex_hu: f32, min_hole_cm2: f64, max_hole_cm2: f64, grow_mm: f64) -> Vec<bool> {
    let n = w * h;
    let mut bone: Vec<bool> = hu.iter().map(|v| *v >= cortex_hu).collect();
    if !bone.iter().any(|b| *b) {
        return bone;
    }
    // enclosed holes: flood the non-bone pixels from the border, the rest are holes
    let mut outside = vec![false; n];
    let mut stack = Vec::new();
    for i in (0..w).chain((h - 1) * w..n).chain((0..h).map(|y| y * w)).chain((0..h).map(|y| y * w + w - 1)) {
        if !bone[i] && !outside[i] {
            outside[i] = true;
            stack.push(i);
        }
    }
    while let Some(i) = stack.pop() {
        for j in nb4(i, w, h) {
            if !bone[j] && !outside[j] {
                outside[j] = true;
                stack.push(j);
            }
        }
    }
    let px_cm2 = sx * sy / 100.0;
    let mut seen = vec![false; n];
    for s in 0..n {
        if bone[s] || outside[s] || seen[s] {
            continue;
        }
        let mut region = vec![s];
        seen[s] = true;
        let mut k = 0;
        while k < region.len() {
            let i = region[k];
            k += 1;
            for j in nb4(i, w, h) {
                if !bone[j] && !outside[j] && !seen[j] {
                    seen[j] = true;
                    region.push(j);
                }
            }
        }
        let a = region.len() as f64 * px_cm2;
        if a >= min_hole_cm2 && a <= max_hole_cm2 {
            for i in region {
                bone[i] = true;
            }
        }
    }
    if grow_mm > 0.0 {
        let d = crate::quant::distance_mm(&bone, w, h, sx, sy);
        bone = d.iter().map(|v| (*v as f64) <= grow_mm).collect();
    }
    bone
}

fn nb4(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten()
}

#[derive(Clone, Debug)]
pub struct Lumen {
    /// lumen centre (brightest point near the click), image pixel
    pub centre: (f32, f32),
    pub peak_hu: f64,
    pub background_hu: f64,
    /// half-maximum edge, HU
    pub edge_hu: f64,
    pub mean_hu: f64,
    pub area_mm2: f64,
    pub eq_diam_mm: f64,
    pub min_diam_mm: f64,
    pub max_diam_mm: f64,
    /// minimum-diameter line, image pixels
    pub min_line: ((f32, f32), (f32, f32)),
    /// outline pixels (image pixel centres)
    pub outline: Vec<(f32, f32)>,
    /// the region reached the search limit: edge unclear (touching bone / another vessel)
    pub open: bool,
    /// calcified pixels (> calcium limit) touching the lumen
    pub calcified_px: usize,
}

/// Measure the lumen around `(x, y)` (image pixel). `max_r_mm` limits the search.
pub fn measure_lumen(hu: &[f32], w: usize, h: usize, sx: f64, sy: f64, x: f32, y: f32, max_r_mm: f64) -> Option<Lumen> {
    let at = |i: usize, j: usize| hu[j * w + i] as f64;
    let (cx, cy) = (x.floor() as i64, y.floor() as i64);
    if cx < 0 || cy < 0 || cx >= w as i64 || cy >= h as i64 {
        return None;
    }
    // snap to the brightest (3×3 mean) point within 2 mm, below calcium
    let r2 = (2.0 / sx.min(sy)).ceil() as i64;
    let mean3 = |i: i64, j: i64| -> f64 {
        let (mut s, mut n) = (0.0f64, 0.0f64);
        for dj in -1..=1 {
            for di in -1..=1 {
                let (a, b) = (i + di, j + dj);
                if a >= 0 && b >= 0 && (a as usize) < w && (b as usize) < h {
                    s += at(a as usize, b as usize);
                    n += 1.0;
                }
            }
        }
        s / n.max(1.0)
    };
    let mut best = (cx, cy, f64::MIN);
    for j in cy - r2..=cy + r2 {
        for i in cx - r2..=cx + r2 {
            if i < 0 || j < 0 || i >= w as i64 || j >= h as i64 {
                continue;
            }
            if (((i - cx) as f64 * sx).powi(2) + ((j - cy) as f64 * sy).powi(2)).sqrt() > 2.0 {
                continue;
            }
            let m = mean3(i, j);
            if m < 900.0 && m > best.2 {
                best = (i, j, m);
            }
        }
    }
    let (px, py, peak) = best;
    if peak < 100.0 {
        return None; // not an enhanced vessel
    }
    let calc_limit = (peak * 1.5).max(peak + 200.0);
    let max_r = max_r_mm;
    let grow = |thr: f64| -> (Vec<usize>, bool) {
        let s = py as usize * w + px as usize;
        let mut inr = vec![false; w * h];
        let mut out = vec![s];
        inr[s] = true;
        let mut open = false;
        let mut k = 0;
        while k < out.len() {
            let i = out[k];
            k += 1;
            for j in nb4(i, w, h) {
                if inr[j] {
                    continue;
                }
                let v = hu[j] as f64;
                if v >= thr && v < calc_limit {
                    let (dx, dy) = ((j % w) as f64 - px as f64, (j / w) as f64 - py as f64);
                    if ((dx * sx).powi(2) + (dy * sy).powi(2)).sqrt() > max_r {
                        open = true;
                        continue;
                    }
                    inr[j] = true;
                    out.push(j);
                }
            }
        }
        (out, open)
    };
    // background: median of the ring 1–3 mm outside the current region (calcium and other
    // bright structures left out), iterated with the half-maximum edge
    let mut thr = ((peak + 40.0) / 2.0).max(100.0);
    let mut bg = 40.0;
    let mut open = false;
    for _ in 0..4 {
        let (region, o) = grow(thr);
        open = o;
        let mut mask = vec![false; w * h];
        for i in &region {
            mask[*i] = true;
        }
        let d = crate::quant::distance_mm(&mask, w, h, sx, sy);
        let mut ring: Vec<f64> = (0..w * h).filter(|i| (1.0..=3.0).contains(&(d[*i] as f64)) && (hu[*i] as f64) < thr).map(|i| hu[i] as f64).collect();
        if ring.is_empty() {
            break;
        }
        ring.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        bg = ring[ring.len() / 2];
        let nt = (peak + bg) / 2.0;
        if (nt - thr).abs() < 1.0 {
            thr = nt;
            break;
        }
        thr = nt;
    }
    let (region, o) = grow(thr);
    open |= o;
    if region.is_empty() {
        return None;
    }
    let mut mask = vec![false; w * h];
    for i in &region {
        mask[*i] = true;
    }
    let area = region.len() as f64 * sx * sy;
    let mean_hu = region.iter().map(|i| hu[*i] as f64).sum::<f64>() / region.len() as f64;
    let mut outline = Vec::new();
    let mut calcified = 0;
    for i in &region {
        let mut edge = false;
        for j in nb4(*i, w, h) {
            if !mask[j] {
                edge = true;
                if hu[j] as f64 >= calc_limit {
                    calcified += 1;
                }
            }
        }
        if edge || (i % w == 0) || (i % w == w - 1) || (i / w == 0) || (i / w == h - 1) {
            outline.push(((i % w) as f32 + 0.5, (i / w) as f32 + 0.5));
        }
    }
    // calipers on the convex hull of the pixel corners (mm)
    let mut corners = Vec::with_capacity(outline.len() * 4);
    for (x, y) in &outline {
        for (dx, dy) in [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            corners.push((((x + dx) as f64) * sx, ((y + dy) as f64) * sy));
        }
    }
    let hull = hull(&corners);
    let (min_d, max_d, min_line) = calipers(&hull);
    let to_px = |p: (f64, f64)| ((p.0 / sx) as f32, (p.1 / sy) as f32);
    Some(Lumen {
        centre: (px as f32 + 0.5, py as f32 + 0.5),
        peak_hu: peak,
        background_hu: bg,
        edge_hu: thr,
        mean_hu,
        area_mm2: area,
        eq_diam_mm: 2.0 * (area / std::f64::consts::PI).sqrt(),
        min_diam_mm: min_d,
        max_diam_mm: max_d,
        min_line: (to_px(min_line.0), to_px(min_line.1)),
        outline,
        open,
        calcified_px: calcified,
    })
}

fn hull(pts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut p: Vec<(f64, f64)> = pts.to_vec();
    p.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lo: Vec<(f64, f64)> = Vec::new();
    for q in &p {
        while lo.len() >= 2 && cross(lo[lo.len() - 2], lo[lo.len() - 1], *q) <= 0.0 {
            lo.pop();
        }
        lo.push(*q);
    }
    let mut up: Vec<(f64, f64)> = Vec::new();
    for q in p.iter().rev() {
        while up.len() >= 2 && cross(up[up.len() - 2], up[up.len() - 1], *q) <= 0.0 {
            up.pop();
        }
        up.push(*q);
    }
    lo.pop();
    up.pop();
    lo.extend(up);
    lo
}

/// Minimum width (over hull edge directions) and maximum diameter of a convex polygon, and the
/// minimum-width line (through the middle).
fn calipers(h: &[(f64, f64)]) -> (f64, f64, ((f64, f64), (f64, f64))) {
    if h.len() < 3 {
        return (0.0, 0.0, ((0.0, 0.0), (0.0, 0.0)));
    }
    let mut maxd: f64 = 0.0;
    for i in 0..h.len() {
        for j in i + 1..h.len() {
            maxd = maxd.max((h[i].0 - h[j].0).hypot(h[i].1 - h[j].1));
        }
    }
    let cx = h.iter().map(|p| p.0).sum::<f64>() / h.len() as f64;
    let cy = h.iter().map(|p| p.1).sum::<f64>() / h.len() as f64;
    let mut best = (f64::MAX, (0.0, 0.0));
    for i in 0..h.len() {
        let (a, b) = (h[i], h[(i + 1) % h.len()]);
        let l = (b.0 - a.0).hypot(b.1 - a.1);
        if l < 1e-9 {
            continue;
        }
        let nrm = (-(b.1 - a.1) / l, (b.0 - a.0) / l);
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for p in h {
            let d = p.0 * nrm.0 + p.1 * nrm.1;
            lo = lo.min(d);
            hi = hi.max(d);
        }
        if hi - lo < best.0 {
            best = (hi - lo, nrm);
        }
    }
    let (wd, n) = best;
    let line = ((cx - n.0 * wd / 2.0, cy - n.1 * wd / 2.0), (cx + n.0 * wd / 2.0, cy + n.1 * wd / 2.0));
    (wd, maxd, line)
}

/// % diameter stenosis (from minimum diameters) and % area stenosis against a reference.
pub fn stenosis(site: &Lumen, reference: &Lumen) -> (f64, f64) {
    let d = (1.0 - site.min_diam_mm / reference.min_diam_mm.max(1e-9)) * 100.0;
    let a = (1.0 - site.area_mm2 / reference.area_mm2.max(1e-9)) * 100.0;
    (d, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.5 mm pixels, soft tissue 40 HU, a vessel of 350 HU with a 1-pixel blurred edge.
    fn vessel(w: usize, rx: f64, ry: f64) -> Vec<f32> {
        let c = w as f64 / 2.0;
        (0..w * w)
            .map(|i| {
                let (x, y) = ((i % w) as f64 + 0.5 - c, (i / w) as f64 + 0.5 - c);
                // signed distance (pixels) from the ellipse edge, approximately
                let r = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
                let d = (1.0 - r) * rx.min(ry);
                let t = (d + 0.5).clamp(0.0, 1.0); // partial volume over one pixel
                (40.0 + t * 310.0) as f32
            })
            .collect()
    }

    #[test]
    fn round_vessel_diameter() {
        let w = 80;
        let img = vessel(w, 8.0, 8.0); // radius 8 px = 4 mm
        let l = measure_lumen(&img, w, w, 0.5, 0.5, 41.0, 39.0, 20.0).unwrap();
        assert!((l.eq_diam_mm - 8.0).abs() < 0.6, "eq {}", l.eq_diam_mm);
        assert!((l.min_diam_mm - 8.0).abs() < 0.8, "min {}", l.min_diam_mm);
        assert!((l.background_hu - 40.0).abs() < 5.0);
        assert!(!l.open);
    }

    #[test]
    fn oblique_cut_keeps_minimum_diameter() {
        let w = 100;
        let img = vessel(w, 16.0, 8.0); // a 4 mm vessel cut at 60°: ellipse 8 × 4 mm radii
        let l = measure_lumen(&img, w, w, 0.5, 0.5, 50.0, 50.0, 30.0).unwrap();
        assert!((l.min_diam_mm - 8.0).abs() < 0.8, "min {}", l.min_diam_mm);
        assert!((l.max_diam_mm - 16.0).abs() < 1.2, "max {}", l.max_diam_mm);
    }

    #[test]
    fn calcium_is_not_lumen_and_stenosis() {
        let w = 80;
        let mut img = vessel(w, 8.0, 8.0);
        // calcified plaque filling the right third of the lumen
        for y in 0..w {
            for x in 0..w {
                let (dx, dy) = (x as f64 + 0.5 - 40.0, y as f64 + 0.5 - 40.0);
                if dx > 3.0 && (dx * dx + dy * dy).sqrt() <= 8.0 {
                    img[y * w + x] = 1100.0;
                }
            }
        }
        let l = measure_lumen(&img, w, w, 0.5, 0.5, 37.0, 40.0, 20.0).unwrap();
        assert!(l.calcified_px > 0);
        let r = measure_lumen(&vessel(w, 8.0, 8.0), w, w, 0.5, 0.5, 40.0, 40.0, 20.0).unwrap();
        let (d, a) = stenosis(&l, &r);
        assert!(d > 10.0 && a > 20.0, "d {d} a {a}");
    }

    #[test]
    fn bone_marrow_filled_foramen_kept() {
        // 1 mm pixels: a vertebral body ring (cortex 1000, marrow 250, 30 mm wide) and a small
        // bony ring around a 6 mm foramen holding a 350 HU artery
        let w = 120;
        let mut img = vec![40.0f32; w * w];
        for y in 0..w {
            for x in 0..w {
                let (dx, dy) = (x as f64 - 40.0, y as f64 - 60.0);
                let r = (dx * dx + dy * dy).sqrt();
                if r <= 15.0 {
                    img[y * w + x] = if r >= 13.0 { 1000.0 } else { 250.0 };
                }
                let (fx, fy) = (x as f64 - 90.0, y as f64 - 60.0);
                let rf = (fx * fx + fy * fy).sqrt();
                if rf <= 5.0 {
                    img[y * w + x] = if rf >= 3.5 { 1000.0 } else { 350.0 };
                }
            }
        }
        let m = bone_mask_slice(&img, w, w, 1.0, 1.0, 700.0, 1.0, 40.0, 0.0);
        assert!(m[60 * w + 40], "marrow filled");
        assert!(!m[60 * w + 90], "artery in the foramen kept");
        assert!(!m[10 * w + 10]);
    }
}
