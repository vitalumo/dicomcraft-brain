//! Cancellous bone of one CT image, any plane (axial, sagittal, coronal, oblique) — rules only.
//!
//! Every image is read on its own; no volume and no reformat is needed. Steps:
//! 1. cortex = pixels ≥ 200 HU (osteoporotic endplates on a reformat are ~ 220–250 HU), closed with a 1.5 mm disc (bridges thin, broken osteoporotic cortex
//!    but not a disc space or a joint);
//! 2. holes of the closed cortex (not reachable from the image edge), and points that rays find
//!    walled in by one bone (a ring with a gap), are the bone insides. A hole is
//!    dropped (counts as outside) when it is a space *between* bones rather than inside one:
//!    mostly gas (sinus), fatty (median < 0 HU: yellow marrow, the sacral canal), wider than 35 mm
//!    inscribed radius (brain, chest, pelvic cavity), a thin band (< 3 mm wide and over 8 times
//!    as long: a narrow disc or joint space), brain-like (> 6 cm², mostly 10–55 HU), or
//!    soft (median < 40 HU) and walled by more than 5 mm of bone (spinal canal, skull);
//! 3. bone = closed cortex + kept holes; a connected piece is kept when its rim (outer 1.5 mm) is
//!    at least 20 HU brighter than the median of its inside (a cortex — a contrast-filled vessel or bowel has a
//!    darker rim);
//! 4. coloured = inside the bone at least 2 mm from its edge, not next to a pixel ≥ 800 HU (cortex,
//!    partial volume), local mean (about 1.5 mm, at least 3×3 pixels) in −200…600 HU.

/// Bone measured on one image.
#[derive(Clone, Debug, Default)]
pub struct BoneHu {
    /// mean HU of the bone's core (≥ 4 mm in from its edge, or all coloured pixels when the core is
    /// small) and the number of coloured pixels
    pub mean: f64,
    pub n: usize,
    pub area_mm2: f64,
    /// image pixel at the top of the coloured area (for the label)
    pub top: (f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct SliceBone {
    pub w: usize,
    pub h: usize,
    /// bone number (1-based, into `bones`) of every coloured pixel, 0 elsewhere
    pub comp: Vec<u16>,
    /// local mean HU (about 1.5 mm) of every coloured pixel (NaN elsewhere)
    pub hu: Vec<f32>,
    pub bones: Vec<BoneHu>,
}

pub const CORTEX_HU: f32 = 200.0;
const DENSE_HU: f32 = 800.0;
const SQ2: f32 = std::f32::consts::SQRT_2;

/// Chamfer distance (pixels, 1 / √2 steps) from every pixel to the nearest `feature` pixel.
/// `edge`: the space beyond the image counts as feature.
fn chamfer(w: usize, h: usize, feature: impl Fn(usize) -> bool, edge: bool) -> Vec<f32> {
    let big = (w + h) as f32 * 2.0;
    let mut d: Vec<f32> = (0..w * h).map(|i| if feature(i) { 0.0 } else { big }).collect();
    let out = if edge { 0.0 } else { big };
    let get = |d: &[f32], x: isize, y: isize| if x < 0 || y < 0 || x >= w as isize || y >= h as isize { out } else { d[y as usize * w + x as usize] };
    for y in 0..h as isize {
        for x in 0..w as isize {
            let i = y as usize * w + x as usize;
            if d[i] == 0.0 {
                continue;
            }
            let m = (get(&d, x - 1, y) + 1.0).min(get(&d, x, y - 1) + 1.0).min(get(&d, x - 1, y - 1) + SQ2).min(get(&d, x + 1, y - 1) + SQ2);
            if m < d[i] {
                d[i] = m;
            }
        }
    }
    for y in (0..h as isize).rev() {
        for x in (0..w as isize).rev() {
            let i = y as usize * w + x as usize;
            if d[i] == 0.0 {
                continue;
            }
            let m = (get(&d, x + 1, y) + 1.0).min(get(&d, x, y + 1) + 1.0).min(get(&d, x + 1, y + 1) + SQ2).min(get(&d, x - 1, y + 1) + SQ2);
            if m < d[i] {
                d[i] = m;
            }
        }
    }
    d
}

/// 4-connected labels (1-based) of the pixels where `on` is true; returns (labels, count).
fn label(w: usize, h: usize, on: impl Fn(usize) -> bool) -> (Vec<u32>, usize) {
    let mut lab = vec![0u32; w * h];
    let mut n = 0usize;
    let mut stack = Vec::new();
    for s in 0..w * h {
        if lab[s] != 0 || !on(s) {
            continue;
        }
        n += 1;
        lab[s] = n as u32;
        stack.push(s);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let mut push = |j: usize| {
                if lab[j] == 0 && on(j) {
                    lab[j] = n as u32;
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
    }
    (lab, n)
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    let m = v.len() / 2;
    v.select_nth_unstable_by(m, |a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[m]
}

/// Cancellous bone of one CT image (`px` in HU, row-major `w`×`h`, square-ish pixels `sp` mm).
pub fn slice_bone(px: &[f32], w: usize, h: usize, sp: f64) -> SliceBone {
    let n = w * h;
    let mut out = SliceBone { w, h, comp: vec![0; n], hu: vec![f32::NAN; n], bones: Vec::new() };
    if px.len() != n || w < 8 || h < 8 || !(sp > 0.0) {
        return out;
    }
    let spf = sp as f32;
    let px_of = |mm: f64| (mm / sp) as f32;
    // 1. cortex, closed
    let r = px_of(1.5).max(1.0);
    let d1 = chamfer(w, h, |i| px[i] >= CORTEX_HU, false);
    let d2 = chamfer(w, h, |i| d1[i] > r, false);
    let closed: Vec<bool> = (0..n).map(|i| d2[i] > r).collect();
    if !closed.iter().any(|c| *c) {
        return out;
    }
    // 2. holes: not closed and not reachable from the edge
    let mut reach = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    for x in 0..w {
        stack.push(x);
        stack.push((h - 1) * w + x);
    }
    for y in 0..h {
        stack.push(y * w);
        stack.push(y * w + w - 1);
    }
    while let Some(i) = stack.pop() {
        if reach[i] || closed[i] {
            continue;
        }
        reach[i] = true;
        let (x, y) = (i % w, i / w);
        if x > 0 {
            stack.push(i - 1);
        }
        if x + 1 < w {
            stack.push(i + 1);
        }
        if y > 0 {
            stack.push(i - w);
        }
        if y + 1 < h {
            stack.push(i + w);
        }
    }
    // 2b. inside by rays: a cortex ring with a gap (the basivertebral foramen at the back of a
    // vertebral body, a thin broken osteoporotic wall) does not make a hole, so a point also counts
    // as inside when ≥ 13 of 16 rays (≤ 40 mm) hit cortex and ≥ 75 % of the hits are one bone.
    // Between two bones (a disc between two bodies, the spinal canal off the pedicles) the hits
    // split. Bones are told apart on the cortex closed with 2 mm; pieces < 5 mm² (dense
    // trabeculae inside a body) are passed through. Tested on a 1.5 mm grid.
    let r3 = px_of(2.0).max(1.0);
    let e1 = chamfer(w, h, |i| closed[i], false);
    let e2 = chamfer(w, h, |i| e1[i] > r3, false);
    let (cl, ncl) = label(w, h, |i| e2[i] > r3 || closed[i]);
    let mut csize = vec![0usize; ncl + 1];
    for l in &cl {
        csize[*l as usize] += 1;
    }
    let big: Vec<bool> = csize.iter().map(|c| *c as f64 * sp * sp >= 5.0).collect();
    let cell = (px_of(1.5).round() as usize).max(1);
    let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut enc = vec![false; gw * gh];
    let (reach_mm, step) = (px_of(40.0), px_of(0.5).max(0.7));
    let dirs: Vec<(f32, f32)> = (0..16).map(|k| (k as f32 * std::f32::consts::TAU / 16.0).sin_cos()).map(|(s, c)| (c, s)).collect();
    for gy in 0..gh {
        for gx in 0..gw {
            let (x0, y0) = ((gx * cell + cell / 2).min(w - 1), (gy * cell + cell / 2).min(h - 1));
            let i0 = y0 * w + x0;
            if closed[i0] || !reach[i0] || d1[i0] * spf > 25.0 {
                continue;
            }
            let mut hits: Vec<u32> = Vec::with_capacity(16);
            let mut miss = 0;
            for (dx, dy) in &dirs {
                let mut t = step;
                let mut hit = None;
                while t <= reach_mm {
                    let (x, y) = ((x0 as f32 + dx * t).round(), (y0 as f32 + dy * t).round());
                    if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                        break;
                    }
                    let j = y as usize * w + x as usize;
                    if closed[j] && big[cl[j] as usize] {
                        hit = Some(cl[j]);
                        break;
                    }
                    t += step;
                }
                match hit {
                    Some(c) => hits.push(c),
                    None => {
                        miss += 1;
                        if miss > 3 {
                            break;
                        }
                    }
                }
            }
            if miss > 3 || hits.len() < 13 {
                continue;
            }
            hits.sort_unstable();
            let (mut best, mut run) = (0usize, 0usize);
            for k in 0..hits.len() {
                run = if k > 0 && hits[k] == hits[k - 1] { run + 1 } else { 1 };
                best = best.max(run);
            }
            enc[gy * gw + gx] = best * 4 >= hits.len() * 3;
        }
    }
    let inside = |i: usize| !closed[i] && (!reach[i] || enc[(i / w / cell) * gw + (i % w) / cell]);
    let (hl, nh) = label(w, h, inside);
    // whole bone with every hole, for the wall thickness
    let full = |i: usize| closed[i] || hl[i] != 0;
    let din = chamfer(w, h, |i| hl[i] == 0, true);
    let mut keep = vec![true; nh + 1];
    if nh > 0 {
        let mut vals: Vec<Vec<f32>> = vec![Vec::new(); nh + 1];
        let mut inscr = vec![0f32; nh + 1];
        let mut cen = vec![(0f64, 0f64); nh + 1];
        for i in 0..n {
            let l = hl[i] as usize;
            if l != 0 {
                vals[l].push(px[i]);
                inscr[l] = inscr[l].max(din[i]);
                cen[l].0 += (i % w) as f64;
                cen[l].1 += (i / w) as f64;
            }
        }
        // boundary pixels of each hole
        let mut edge: Vec<Vec<usize>> = vec![Vec::new(); nh + 1];
        for i in 0..n {
            let l = hl[i];
            if l == 0 {
                continue;
            }
            let (x, y) = (i % w, i / w);
            let b = (x > 0 && hl[i - 1] != l) || (x + 1 < w && hl[i + 1] != l) || (y > 0 && hl[i - w] != l) || (y + 1 < h && hl[i + w] != l);
            if b {
                edge[l as usize].push(i);
            }
        }
        let cap = px_of(15.0);
        for l in 1..=nh {
            let v = &mut vals[l];
            let cnt = v.len();
            let area = cnt as f64 * sp * sp;
            let air = v.iter().filter(|x| **x < -200.0).count() as f64 / cnt as f64;
            let brainish = v.iter().filter(|x| (10.0..=55.0).contains(*x)).count() as f64 / cnt as f64;
            let med = median(v);
            let ins_mm = inscr[l] as f64 * sp;
            // a thin band (a narrow disc or joint space between two bones): long for its width
            let band = ins_mm < 3.0 && area > 8.0 * std::f64::consts::PI * ins_mm * ins_mm && area > 40.0;
            if air > 0.3 || med < 0.0 || ins_mm > 35.0 || (area > 600.0 && brainish > 0.6) || band {
                keep[l] = false;
                continue;
            }
            if med < 40.0 {
                // wall thickness: from the boundary straight out (away from the centre) through bone
                let (cx, cy) = (cen[l].0 / cnt as f64, cen[l].1 / cnt as f64);
                let step = (edge[l].len() / 256).max(1);
                let mut th: Vec<f32> = Vec::new();
                for &b in edge[l].iter().step_by(step) {
                    let (bx, by) = ((b % w) as f32, (b / w) as f32);
                    let (dx, dy) = (bx - cx as f32, by - cy as f32);
                    let len = (dx * dx + dy * dy).sqrt();
                    if len < 0.5 {
                        continue;
                    }
                    let (ux, uy) = (dx / len, dy / len);
                    let mut t = 0.0f32;
                    let mut start: Option<f32> = None;
                    let thick = loop {
                        t += 0.5;
                        let (x, y) = ((bx + ux * t).round(), (by + uy * t).round());
                        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                            break cap;
                        }
                        let j = y as usize * w + x as usize;
                        if hl[j] == l as u32 {
                            continue;
                        }
                        let s = *start.get_or_insert(t);
                        if !full(j) {
                            break t - s;
                        }
                        if t - s >= cap {
                            break cap;
                        }
                    };
                    th.push(thick);
                }
                if median(&mut th) * spf > 5.0 {
                    keep[l] = false;
                }
            }
        }
    }
    // 3. bone pieces
    let bone: Vec<bool> = (0..n).map(|i| closed[i] || (hl[i] != 0 && keep[hl[i] as usize])).collect();
    let dout = chamfer(w, h, |i| !bone[i], true);
    let ddense = chamfer(w, h, |i| px[i] >= DENSE_HU, false);
    let (bl, nb) = label(w, h, |i| bone[i]);
    let (rim_mm, in_mm) = (1.5f32, 2.0f32);
    // local mean over about 1.5 mm (at least 3×3 pixels) against the pixel noise
    let kr = ((0.75 / sp).round() as usize).max(1);
    let mut integ = vec![0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0f64;
        for x in 0..w {
            row += px[y * w + x] as f64;
            integ[(y + 1) * (w + 1) + x + 1] = integ[y * (w + 1) + x + 1] + row;
        }
    }
    let mean3 = |i: usize| {
        let (x, y) = (i % w, i / w);
        let (xa, xb, ya, yb) = (x.saturating_sub(kr), (x + kr + 1).min(w), y.saturating_sub(kr), (y + kr + 1).min(h));
        let s = integ[yb * (w + 1) + xb] - integ[ya * (w + 1) + xb] - integ[yb * (w + 1) + xa] + integ[ya * (w + 1) + xa];
        (s / ((xb - xa) * (yb - ya)) as f64) as f32
    };
    // per piece: rim sum, rim count, inside count (and the inside values)
    let mut rs = vec![(0f64, 0usize, 0usize); nb + 1];
    let mut inv: Vec<Vec<f32>> = vec![Vec::new(); nb + 1];
    let mut cand: Vec<(usize, f32)> = Vec::new();
    for i in 0..n {
        let l = bl[i] as usize;
        if l == 0 {
            continue;
        }
        let dmm = dout[i] * spf;
        if dmm < rim_mm {
            rs[l].0 += px[i] as f64;
            rs[l].1 += 1;
        } else if dmm >= in_mm {
            rs[l].2 += 1;
            inv[l].push(px[i]);
            if ddense[i] >= 1.5 {
                let m = mean3(i);
                if (-200.0..600.0).contains(&m) {
                    cand.push((i, m));
                }
            }
        }
    }
    let min_px = (10.0 / (sp * sp)).ceil() as usize;
    let mut idx = vec![0u16; nb + 1];
    for l in 1..=nb {
        let (r_s, r_n, i_n) = rs[l];
        if r_n == 0 || i_n < min_px {
            continue;
        }
        if r_s / r_n as f64 - median(&mut inv[l]) as f64 >= 20.0 && out.bones.len() < u16::MAX as usize - 1 {
            out.bones.push(BoneHu { top: (f32::MAX, f32::MAX), ..Default::default() });
            idx[l] = out.bones.len() as u16;
        }
    }
    // the value of a bone: its core (≥ 4 mm in from the edge, away from the bright subcortical
    // bone) when the core holds ≥ 30 % of the coloured pixels, else all of them
    let mut sums = vec![0f64; out.bones.len() + 1];
    let mut core = vec![(0f64, 0usize); out.bones.len() + 1];
    for (i, m) in cand {
        let k = idx[bl[i] as usize];
        if k == 0 {
            continue;
        }
        out.comp[i] = k;
        out.hu[i] = m;
        sums[k as usize] += px[i] as f64;
        if dout[i] * spf >= 2.0 * in_mm {
            core[k as usize].0 += px[i] as f64;
            core[k as usize].1 += 1;
        }
        let b = &mut out.bones[k as usize - 1];
        b.n += 1;
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        if y < b.top.1 {
            b.top = (x, y);
        }
    }
    for (k, b) in out.bones.iter_mut().enumerate() {
        if b.n > 0 {
            let (cs, cn) = core[k + 1];
            b.mean = if cn * 10 >= b.n * 3 { cs / cn as f64 } else { sums[k + 1] / b.n as f64 };
            b.area_mm2 = b.n as f64 * sp * sp;
        } else {
            b.mean = f64::NAN;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ring of cortex around 120 HU marrow is coloured; muscle beside it and a disc space between
    /// two "bodies" are not; a fat-filled ring is not.
    #[test]
    fn ring_marrow_coloured() {
        let (w, h) = (120usize, 80usize);
        let mut px = vec![40.0f32; w * h];
        let ring = |px: &mut Vec<f32>, cx: f32, cy: f32, r: f32, fill: f32| {
            for y in 0..h {
                for x in 0..w {
                    let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                    if d < r - 2.0 {
                        px[y * w + x] = fill;
                    } else if d < r {
                        px[y * w + x] = 900.0;
                    }
                }
            }
        };
        ring(&mut px, 30.0, 40.0, 20.0, 120.0);
        ring(&mut px, 85.0, 40.0, 15.0, -90.0);
        let s = slice_bone(&px, w, h, 1.0);
        assert_eq!(s.bones.len(), 1, "{:?}", s.bones);
        assert!((s.bones[0].mean - 120.0).abs() < 1.0);
        assert!(s.comp[40 * w + 30] != 0);
        assert!(s.comp[40 * w + 85] == 0);
        assert!(s.comp[5 * w + 5] == 0);
    }

    /// Manual check on a real cut: DV_BONE_RAW=<file of f32 HU> DV_BONE_W=<width> DV_BONE_SP=<mm>
    /// writes <file>.ppm with the heat map over the grey image.
    #[test]
    #[ignore]
    fn raw_cut() {
        let Ok(p) = std::env::var("DV_BONE_RAW") else { return };
        let w: usize = std::env::var("DV_BONE_W").unwrap().parse().unwrap();
        let sp: f64 = std::env::var("DV_BONE_SP").unwrap().parse().unwrap();
        let b = std::fs::read(&p).unwrap();
        let px: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let h = px.len() / w;
        let t = std::time::Instant::now();
        let s = slice_bone(&px, w, h, sp);
        eprintln!("{} ms, {} bones", t.elapsed().as_millis(), s.bones.len());
        for b in s.bones.iter().filter(|b| b.area_mm2 > 150.0) {
            eprintln!("  {:.0} HU  {:.0} mm²  top {:?}", b.mean, b.area_mm2, b.top);
        }
        let mut img = Vec::with_capacity(w * h * 3);
        for i in 0..w * h {
            let g = (((px[i] + 160.0) / 400.0).clamp(0.0, 1.0) * 255.0) as u8;
            let c = if s.comp[i] != 0 {
                let (r, gg, bb) = crate::bonehu::heat_rgb(s.hu[i] as f64);
                [((r as u16 * 3 + g as u16) / 4) as u8, ((gg as u16 * 3 + g as u16) / 4) as u8, ((bb as u16 * 3 + g as u16) / 4) as u8]
            } else {
                [g, g, g]
            };
            img.extend_from_slice(&c);
        }
        std::fs::write(format!("{p}.ppm"), [format!("P6 {w} {h} 255\n").into_bytes(), img].concat()).unwrap();
    }
}
