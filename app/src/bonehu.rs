//! Bone quality from CT attenuation — rules only, no UI.
//!
//! Uses the vertebral bodies found by `crate::spine::analyze` (centre line, discs, walls,
//! endplates). For every body, the cancellous (trabecular) bone is sampled the way the clinical
//! papers do it: an elliptical ROI on axial slices, inside the cortex, at three heights
//! (30 %, 50 % and 70 % between the endplates — Yoshie 2023 and Schreiber 2011 used below the upper endplate,
//! the middle and above the lower endplate; Pickhardt 2013 one mid-body axial slice). The ROI is
//! as large as the body allows minus a cortical margin, and is moved slightly forward so the
//! basivertebral venous plexus at the back of the body stays out. Voxels above 600 HU (bone
//! islands, sclerosis, cement, metal) and below −200 HU (gas / vacuum) are left out and counted.
//!
//! HU → category limits are kept in one table (`ZONES`) with their sources, so the UI legend,
//! the gauges and the heat colours always agree.

use crate::spine::{SVol, SpineResult};

/// One elliptical ROI on one axial slice.
#[derive(Clone, Copy, Debug, Default)]
pub struct Roi {
    /// row of the curved reformat (head → feet) and the volume slice it lies on
    pub row: usize,
    pub slice: usize,
    /// centre, image mm (same frame as `SpineResult::centre`)
    pub cx: f64,
    pub cy: f64,
    /// semi-axes, mm, along the front–back (`post`) and left–right (`lat`) directions
    pub a_ap: f64,
    pub a_lat: f64,
    pub mean: f64,
    pub n: usize,
}

#[derive(Clone, Debug, Default)]
pub struct VertHu {
    /// mean HU of the cancellous bone over the three ROIs
    pub mean: f64,
    pub sd: f64,
    pub n: usize,
    /// voxels left out: > 600 HU (sclerosis / cement / metal) and < −200 HU (gas)
    pub hi_out: usize,
    pub lo_out: usize,
    pub rois: [Roi; 3],
    /// body width (left–right, mm) and depth (front–back, mm) at mid-height
    pub width: f64,
    pub depth: f64,
    /// body interior (cortex excluded) for the heat map: AP centre offset from the centre line
    /// and semi-axes, mm; rows of the upper and lower endplate (middle column)
    pub t_mid: f64,
    pub in_ap: f64,
    pub in_lat: f64,
    pub end_rows: (f64, f64),
    /// the ROI is small (< 40 voxels) or the three slices disagree by > max(50 HU, 25 %)
    pub unreliable: bool,
}

/// A risk zone of the gauge: HU below `upto` (the last one is open-ended).
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub upto: f64,
    pub key: &'static str,
    pub ko: &'static str,
    /// short words for patients and families
    pub plain: &'static str,
    pub rgb: (u8, u8, u8),
}

/// Trabecular HU zones for L1 (non-contrast, 120 kVp, adults). Sources (read in the abstracts
/// or full texts):
/// * Pickhardt 2013 (Ann Intern Med 158:588): L1 ≤ 160 HU 90 % sensitive, ≤ 110 HU 91 % specific
///   for DXA osteoporosis; ≥ 160 HU balanced cut-off for normal vs low BMD.
/// * Graffy 2017 (AJR): L1 ≤ 90 HU best cut-off for moderate/severe vertebral fracture
///   (sens 87 %, spec 84 %); prevalence 32.5 % at ≤ 90 HU and 49.2 % at ≤ 50 HU.
///   Lee 2018 (JBMR): L1 ≤ 90 HU → shorter fracture-free survival.
pub const ZONES: [Zone; 5] = [
    Zone { upto: 50.0, key: "vhigh", ko: "골절 위험 매우 높음", plain: "뼈가 매우 약함 — 골절 위험 매우 높음", rgb: (190, 30, 70) },
    Zone { upto: 90.0, key: "high", ko: "골절 위험 높음 (≤ 90)", plain: "뼈가 약함 — 골절 위험 높음", rgb: (230, 60, 50) },
    Zone { upto: 110.0, key: "op", ko: "골다공증 범위 (≤ 110)", plain: "골다공증 가능성 높음", rgb: (245, 130, 45) },
    Zone { upto: 160.0, key: "low", ko: "골감소 (110–160)", plain: "뼈가 다소 약함 — 주의", rgb: (240, 205, 70) },
    Zone { upto: f64::INFINITY, key: "normal", ko: "정상 가능성 높음 (≥ 160)", plain: "뼈 상태 양호", rgb: (80, 190, 120) },
];

/// L1–L4 HU equivalent to a DXA T-score of −2.5 (Zou 2019, Eur Spine J), by lumbar level.
pub fn op_cut_for_level(name: &str) -> Option<f64> {
    match name {
        "L1" => Some(110.0),
        "L2" => Some(100.0),
        "L3" => Some(85.0),
        "L4" => Some(80.0),
        _ => None,
    }
}

/// Portal-venous contrast raises L1 trabecular HU by about 11 HU (Pickhardt 2016, Osteoporos Int).
pub const CONTRAST_SHIFT: f64 = 11.0;

pub fn zone_of(hu: f64) -> usize {
    ZONES.iter().position(|z| hu < z.upto).unwrap_or(ZONES.len() - 1)
}

/// Continuous heat colour for a HU value: deep red (≤ 40) → red → orange → yellow → green →
/// teal (≥ 260). The stops sit on the zone limits so a voxel's colour matches the gauge.
pub fn heat_rgb(hu: f64) -> (u8, u8, u8) {
    const STOPS: [(f64, (f64, f64, f64)); 8] = [
        (40.0, (120.0, 0.0, 50.0)),
        (65.0, (190.0, 30.0, 70.0)),
        (90.0, (230.0, 60.0, 50.0)),
        (110.0, (245.0, 130.0, 45.0)),
        (135.0, (245.0, 175.0, 55.0)),
        (160.0, (235.0, 225.0, 75.0)),
        (200.0, (85.0, 195.0, 115.0)),
        (260.0, (60.0, 160.0, 210.0)),
    ];
    if hu <= STOPS[0].0 {
        let c = STOPS[0].1;
        return (c.0 as u8, c.1 as u8, c.2 as u8);
    }
    for w in STOPS.windows(2) {
        let ((h0, c0), (h1, c1)) = (w[0], w[1]);
        if hu <= h1 {
            let f = (hu - h0) / (h1 - h0);
            let m = |a: f64, b: f64| (a + (b - a) * f).round().clamp(0.0, 255.0) as u8;
            return (m(c0.0, c1.0), m(c0.1, c1.1), m(c0.2, c1.2));
        }
    }
    let c = STOPS[STOPS.len() - 1].1;
    (c.0 as u8, c.1 as u8, c.2 as u8)
}

/// Surgical / fixation thresholds (trabecular HU of the level concerned).
#[derive(Clone, Copy, Debug)]
pub struct Flag {
    pub below: f64,
    pub ko: &'static str,
    pub src: &'static str,
}

pub const SURG_FLAGS: [Flag; 3] = [
    Flag { below: 120.0, ko: "PJK·PJF 위험 ↑ (상위 고정 척추 UIV로 쓸 때)", src: "Yao 2021 Spine: UIV < 120 HU → bony PJK OR 5.7 · Mikula 2021: 최적 122 HU, PJK/PJF 63 % (<110) / 27 % (110–160) / 12 % (>160) · Yoshie 2023 Medicina: UIV 122.8 HU, <110 HU면 수술 전 3개월 이상 골형성 치료 권고" },
    Flag { below: 135.0, ko: "케이지 침강 위험 ↑", src: "Mi 2017 Clin Spine Surg (TLIF): 132 HU · Xi 2020 Neurosurg Focus (LLIF): 135 HU · Ran 2022 Spine J (OLIF): 115–125 HU" },
    Flag { below: 110.0, ko: "척추경 나사 풀림 위험 ↑", src: "Zou 2020 Eur Spine J: 풀림 107 vs 130 HU · Bredow 2016: 116 vs 133 HU (기준값은 연구마다 110–130 HU)" },
];

/// Bilinear HU of the reduced volume at image mm (x, y) on slice z; −1024 outside.
pub fn vol_at(v: &SVol, z: usize, xm: f64, ym: f64) -> f64 {
    let (xf, yf) = (xm / v.sx - 0.5, ym / v.sy - 0.5);
    if z >= v.d || xf < 0.0 || yf < 0.0 || xf > (v.w - 1) as f64 || yf > (v.h - 1) as f64 {
        return -1024.0;
    }
    let (x0, y0) = (xf.floor() as usize, yf.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(v.w - 1), (y0 + 1).min(v.h - 1));
    let (fx, fy) = (xf - x0 as f64, yf - y0 as f64);
    let base = z * v.w * v.h;
    let g = |x: usize, y: usize| v.hu[base + y * v.w + x] as f64;
    (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy) + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
}

/// Half-width of the body from `p` along ±`lat` on slice z: walk out until two steps in a row
/// fall below `thr` after the cortex (the brightest run) has been passed.
fn half_width(v: &SVol, z: usize, p: (f64, f64), post: (f64, f64), lat: (f64, f64), dir: f64, thr: f64) -> Option<f64> {
    let step = v.sx.min(v.sy).max(0.3);
    let mut t = 0.0;
    let mut below = 0;
    let mut last_in = 0.0;
    while t <= 35.0 {
        // average across ± 2 mm front–back to steady the noise
        let mut s = 0.0;
        for q in [-2.0, 0.0, 2.0] {
            s += vol_at(v, z, p.0 + t * dir * lat.0 + q * post.0, p.1 + t * dir * lat.1 + q * post.1);
        }
        if s / 3.0 < thr {
            below += 1;
            if below >= 2 {
                return (last_in > 8.0).then_some(last_in + step / 2.0);
            }
        } else {
            below = 0;
            last_in = t;
        }
        t += step;
    }
    None
}

/// Sample the cancellous bone of every vertebral body of `res`.
pub fn measure(v: &SVol, res: &SpineResult, post: (f64, f64), lat: (f64, f64)) -> Vec<VertHu> {
    let n = res.row_slice.len();
    let mut out = Vec::with_capacity(res.verts.len());
    for vt in &res.verts {
        let depth = (vt.t_post - vt.t_ant).max(10.0);
        let (u, d) = vt.edges[1];
        let (u, d) = if d - u >= 3.0 { (u, d) } else { (vt.disc_rows.0, vt.disc_rows.1) };
        // body interior: 2 mm in from the walls; ROI: 0.7 of the half-depth, centred 45 % back
        let t_mid = vt.t_ant + 0.5 * depth;
        let t_roi = vt.t_ant + 0.45 * depth;
        let a_ap = (0.5 * depth * 0.68).max(3.0);
        let rm = (((u + d) / 2.0).round() as usize).min(n - 1);
        let zm = res.row_slice[rm];
        let cm = res.centre[rm];
        let pm = (cm.0 + t_mid * post.0, cm.1 + t_mid * post.1);
        let thr = ((vt.body_hu + 30.0) / 2.0).max(60.0);
        let width = match (half_width(v, zm, pm, post, lat, -1.0, thr), half_width(v, zm, pm, post, lat, 1.0, thr)) {
            (Some(a), Some(b)) if (20.0..=75.0).contains(&(a + b)) => a + b,
            _ => depth * 1.3,
        };
        let a_lat = (0.5 * width * 0.68).max(3.0);
        let mut rois = [Roi::default(); 3];
        let mut all: Vec<f64> = Vec::new();
        let (mut hi_out, mut lo_out) = (0, 0);
        for (k, f) in [0.3, 0.5, 0.7].iter().enumerate() {
            let r = ((u + (d - u) * f).round() as usize).min(n - 1);
            let z = res.row_slice[r];
            let c = res.centre[r];
            let (cx, cy) = (c.0 + t_roi * post.0, c.1 + t_roi * post.1);
            let mut s = 0.0;
            let mut m = 0usize;
            // voxel centres of the reduced volume inside the ellipse
            let rad = a_ap.max(a_lat) + v.sx.max(v.sy);
            let (x0, x1) = (((cx - rad) / v.sx).floor().max(0.0) as usize, (((cx + rad) / v.sx).ceil() as usize).min(v.w));
            let (y0, y1) = (((cy - rad) / v.sy).floor().max(0.0) as usize, (((cy + rad) / v.sy).ceil() as usize).min(v.h));
            if z < v.d && v.have[z] {
                for y in y0..y1 {
                    for x in x0..x1 {
                        let (dx, dy) = ((x as f64 + 0.5) * v.sx - cx, (y as f64 + 0.5) * v.sy - cy);
                        let (ta, tl) = (dx * post.0 + dy * post.1, dx * lat.0 + dy * lat.1);
                        if (ta / a_ap).powi(2) + (tl / a_lat).powi(2) > 1.0 {
                            continue;
                        }
                        let hu = v.hu[(z * v.h + y) * v.w + x] as f64;
                        if hu > 600.0 {
                            hi_out += 1;
                        } else if hu < -200.0 {
                            lo_out += 1;
                        } else {
                            s += hu;
                            m += 1;
                            all.push(hu);
                        }
                    }
                }
            }
            rois[k] = Roi { row: r, slice: z, cx, cy, a_ap, a_lat, mean: if m > 0 { s / m as f64 } else { f64::NAN }, n: m };
        }
        let nn = all.len();
        let mean = if nn > 0 { all.iter().sum::<f64>() / nn as f64 } else { f64::NAN };
        let sd = if nn > 1 { (all.iter().map(|h| (h - mean).powi(2)).sum::<f64>() / (nn - 1) as f64).sqrt() } else { 0.0 };
        let means: Vec<f64> = rois.iter().filter(|r| r.n > 0).map(|r| r.mean).collect();
        let spread = means.iter().cloned().fold(f64::MIN, f64::max) - means.iter().cloned().fold(f64::MAX, f64::min);
        // not bone at all (the ROI fell on fat, bowel gas or the canal: sacrum, a miss): no value
        let mean = if mean.is_finite() && mean < 0.0 { f64::NAN } else { mean };
        out.push(VertHu {
            mean,
            sd,
            n: nn,
            hi_out,
            lo_out,
            rois,
            width,
            depth,
            t_mid,
            in_ap: (0.5 * depth - 2.0).max(3.0),
            in_lat: (0.5 * width - 2.0).max(3.0),
            end_rows: (u, d),
            unreliable: nn < 40 || means.len() < 3 || spread > 50.0_f64.max(0.25 * mean),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 mm voxels: a trunk with 5 vertebral bodies (24 mm high, 8 mm discs), 2 mm cortex of
    /// 450 HU and cancellous bone of 70, 100, 140, 180, 220 HU from the top down.
    fn phantom() -> SVol {
        let (w, h) = (160usize, 160usize);
        let (vh, dh) = (24.0, 8.0);
        let cancel = [70.0, 100.0, 140.0, 180.0, 220.0];
        let d = (cancel.len() as f64 * (vh + dh) + 20.0) as usize;
        let mut v = SVol::new(w, h, d, 1.0, 1.0, 1.0, 1.0, 320);
        for z in 0..d {
            let depth_from_top = (d - 1 - z) as f64 + 0.5 - 10.0;
            let mut img = vec![-1000.0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
                    let i = y * w + x;
                    if ((fx - 80.0) / 70.0).powi(2) + ((fy - 80.0) / 60.0).powi(2) <= 1.0 {
                        img[i] = 40.0;
                    }
                    if (66.0..94.0).contains(&fx) && (108.0..130.0).contains(&fy) {
                        img[i] = if (72.0..88.0).contains(&fx) && (110.0..124.0).contains(&fy) { 20.0 } else { 500.0 };
                    }
                    if (62.0..98.0).contains(&fx) && (80.0..110.0).contains(&fy) && depth_from_top >= 0.0 {
                        let k = (depth_from_top / (vh + dh)).floor();
                        let local = depth_from_top - k * (vh + dh);
                        if (k as usize) < cancel.len() && local >= dh {
                            let edge = (local - dh).min(dh + vh - local).min(fx - 62.0).min(98.0 - fx).min(fy - 80.0).min(110.0 - fy);
                            img[i] = if edge < 2.0 { 450.0 } else { cancel[k as usize] as f32 };
                        } else {
                            img[i] = 60.0;
                        }
                    }
                }
            }
            v.put(z, &img, w, h);
        }
        v
    }

    #[test]
    fn cancellous_hu_per_body() {
        let v = phantom();
        let res = crate::spine::analyze(&v, (0.0, 1.0), (1.0, 0.0), 180.0).unwrap();
        let m = measure(&v, &res, (0.0, 1.0), (1.0, 0.0));
        for (vt, hu) in res.verts.iter().zip(&m) {
            eprintln!("rows {:?} mean {:.1} sd {:.1} n {} width {:.1} depth {:.1} hi {} rois {:?}", vt.disc_rows, hu.mean, hu.sd, hu.n, hu.width, hu.depth, hu.hi_out, hu.rois.iter().map(|r| r.mean as i32).collect::<Vec<_>>());
        }
        assert!(m.len() >= 3, "{} bodies", m.len());
        // every measured body sits on one of the phantom values, without cortex in the ROI
        for hu in &m {
            let near = [70.0, 100.0, 140.0, 180.0, 220.0].iter().map(|c| (hu.mean - c).abs()).fold(f64::MAX, f64::min);
            assert!(near < 6.0, "mean {:.1}", hu.mean);
            assert_eq!(hu.hi_out, 0);
            assert!((hu.width - 36.0).abs() < 5.0, "width {:.1}", hu.width);
        }
    }

    #[test]
    fn zones_and_colours() {
        assert_eq!(ZONES[zone_of(40.0)].key, "vhigh");
        assert_eq!(ZONES[zone_of(60.0)].key, "high");
        assert_eq!(ZONES[zone_of(95.0)].key, "op");
        assert_eq!(ZONES[zone_of(140.0)].key, "low");
        assert_eq!(ZONES[zone_of(200.0)].key, "normal");
        assert_eq!(heat_rgb(-500.0), heat_rgb(40.0));
        assert_eq!(heat_rgb(1000.0), heat_rgb(260.0));
    }
}
