//! Acute hemorrhage candidates on head CT (rules only, no UI).
//!
//! Voxels inside the intracranial cavity with HU in [`dense`, `calc`) (default 44–100 HU, the
//! window used for CT hematoma planimetry) are grouped in 3-D (6-connected: four neighbours in
//! the slice, the same pixel on the slices above and below). Each group is then sorted by fixed
//! rules, in this order, and the rule that decided is kept as text:
//!
//! 1. smaller than `hem_min_ml` → too small (noise / partial volume);
//! 2. mean HU below `hem_mean_min` (50) → grey-matter–like, not counted;
//! 3. ≥ 25 % of its voxels within 1.5 mm of calcification (≥ `calc` HU, away from the skull)
//!    → calcification rim (pineal, choroid plexus, basal ganglia, falx);
//! 4. ≥ 80 % within `shell_mm` of the inner table and never deeper than `shell_mm` + 1.5 mm →
//!    bone edge (partial volume, beam hardening, dural sinus wall);
//! 5. ≥ 80 % within 4 mm of the midline and thin (in-plane radius ≤ 2 mm) → falx / sinus;
//! 6. ≥ 25 % along the inner table and deeper than that → extra-axial (epidural / subdural);
//!    thickness = the largest distance from the inner table;
//! 7. ≥ 30 % within 2 mm of ventricular CSF → intraventricular;
//! 8. thin (radius ≤ 1.5 mm) and ≥ 30 % next to sulcal / cisternal CSF → subarachnoid possible;
//! 9. otherwise → intraparenchymal.
//!
//! Volume: voxel count × voxel volume (planimetry over all slices). For comparison the bedside
//! ABC/2 is computed automatically: on the slice with the largest area, A = the largest
//! diameter (maximum Feret), B = the largest extent perpendicular to A; C = slices with
//! hemorrhage × slice spacing; also with the commonly cited area weighting.

use crate::brain::{Line, Settings, SliceSummary, HV_NEAR_CALC, HV_NEAR_EXT, HV_NEAR_VENT};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Ich,
    Ivh,
    ExtraAxial,
    Sah,
    Calc,
    Rim,
    Falx,
    Small,
    Faint,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ich => "뇌실질내 출혈 (ICH)",
            Kind::Ivh => "뇌실내 출혈 (IVH)",
            Kind::ExtraAxial => "축외 출혈 (경막외/경막하)",
            Kind::Sah => "지주막하 출혈 가능 (SAH)",
            Kind::Calc => "석회 주변 (제외)",
            Kind::Rim => "두개골 경계 음영 (제외)",
            Kind::Falx => "대뇌낫·정맥동 (제외)",
            Kind::Small => "너무 작음 (제외)",
            Kind::Faint => "음영 약함 (제외)",
        }
    }
    /// counted as hemorrhage
    pub fn counted(self) -> bool {
        matches!(self, Kind::Ich | Kind::Ivh | Kind::ExtraAxial | Kind::Sah)
    }
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Kind::Ich => (255, 40, 40),
            Kind::Ivh => (255, 90, 200),
            Kind::ExtraAxial => (255, 150, 0),
            Kind::Sah => (255, 230, 40),
            _ => (150, 150, 160),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Bleed {
    pub kind: Kind,
    pub reason: String,
    pub n: usize,
    /// voxel volume, mL
    pub ml: f64,
    pub mean_hu: f64,
    pub max_hu: f64,
    /// "좌" (patient left) / "우" / "중앙"
    pub side: &'static str,
    /// first / last position in the slice summaries
    pub k0: usize,
    pub k1: usize,
    pub n_slices: usize,
    /// position (in the summaries) of the slice with the largest area
    pub kmax: usize,
    pub max_area_mm2: f64,
    pub a: Option<Line>,
    pub b: Option<Line>,
    pub c_mm: f64,
    pub c_weighted_mm: f64,
    pub abc2_ml: f64,
    pub abc2w_ml: f64,
    /// largest distance from the inner table, mm (extra-axial thickness)
    pub thickness_mm: f64,
    /// (summary position, pixel index)
    pub vox: Vec<(usize, u32)>,
}

impl Bleed {
    /// planimetry minus ABC/2, relative to planimetry, %
    pub fn abc_diff_pct(&self) -> f64 {
        (self.abc2_ml - self.ml) / self.ml.max(1e-9) * 100.0
    }
}

fn find(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}

fn union(p: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(p, a), find(p, b));
    if ra != rb {
        p[ra.max(rb)] = ra.min(rb);
    }
}

/// Group, sort and measure. `w` = image width (pixels), `sx` / `sy` pixel spacing, `dz` slice
/// spacing (mm). Slices next to each other in `sl` are neighbours in space.
/// [`find_bleeds`] with the blood thresholds raised by how far this scan's parenchyma median
/// (`pref`, see [`crate::brain::parenchyma_ref`]) lies above the typical 33 HU. Never lowered:
/// a darker scan keeps the fixed thresholds. Returns the bleeds and the shift, HU.
pub fn find_bleeds_ref(sl: &[SliceSummary], w: usize, sx: f64, sy: f64, dz: f64, s: &Settings, pref: Option<f64>) -> (Vec<Bleed>, f64) {
    let shift = pref.map(|p| (p - crate::brain::PARENCHYMA_TYPICAL).clamp(0.0, 20.0)).unwrap_or(0.0);
    // each slice's own parenchyma median: beam hardening between the petrous bones raises the
    // whole posterior fossa by 10–20 HU, so blood there must stand out against that slice
    // (a hematoma is a small part of a slice's parenchyma and barely moves its median)
    let slice_shift: Vec<f64> = sl
        .iter()
        .map(|x| crate::brain::slice_shift(&x.hist).map(|d| d.max(shift)).unwrap_or(shift))
        .collect();
    if slice_shift.iter().all(|d| *d < 1.0) {
        return (find_bleeds(sl, w, sx, sy, dz, s), 0.0);
    }
    let mut s2 = *s;
    s2.dense += shift;
    s2.hem_mean_min += shift;
    let sl2: Vec<SliceSummary> = sl
        .iter()
        .zip(&slice_shift)
        .map(|(x, d)| SliceSummary { hem: x.hem.iter().filter(|v| v.hu as f64 >= s.dense + d).copied().collect(), hist: Vec::new(), ..x.clone() })
        .collect();
    (find_bleeds(&sl2, w, sx, sy, dz, &s2), shift)
}

pub fn find_bleeds(sl: &[SliceSummary], w: usize, sx: f64, sy: f64, dz: f64, s: &Settings) -> Vec<Bleed> {
    // global voxel numbering
    let mut base = Vec::with_capacity(sl.len() + 1);
    let mut total = 0usize;
    for x in sl {
        base.push(total);
        total += if x.closed { x.hem.len() } else { 0 };
    }
    base.push(total);
    if total == 0 {
        return Vec::new();
    }
    let maps: Vec<std::collections::HashMap<u32, usize>> = sl
        .iter()
        .enumerate()
        .map(|(k, x)| if x.closed { x.hem.iter().enumerate().map(|(j, v)| (v.idx, base[k] + j)).collect() } else { Default::default() })
        .collect();
    let mut parent: Vec<usize> = (0..total).collect();
    for (k, x) in sl.iter().enumerate() {
        if !x.closed {
            continue;
        }
        for (j, v) in x.hem.iter().enumerate() {
            let g = base[k] + j;
            let i = v.idx as usize;
            // right and down in the slice
            if (i + 1) % w != 0 {
                if let Some(o) = maps[k].get(&(v.idx + 1)) {
                    union(&mut parent, g, *o);
                }
            }
            if let Some(o) = maps[k].get(&(v.idx + w as u32)) {
                union(&mut parent, g, *o);
            }
            // the next slice
            if k + 1 < sl.len() {
                if let Some(o) = maps[k + 1].get(&v.idx) {
                    union(&mut parent, g, *o);
                }
            }
        }
    }
    // collect groups
    let mut groups: std::collections::BTreeMap<usize, Vec<(usize, usize)>> = std::collections::BTreeMap::new();
    for (k, x) in sl.iter().enumerate() {
        if !x.closed {
            continue;
        }
        for j in 0..x.hem.len() {
            let r = find(&mut parent, base[k] + j);
            groups.entry(r).or_default().push((k, j));
        }
    }
    let vox_ml = sx * sy * dz / 1000.0;
    let pw = (sx + sy) / 2.0;
    let mut out = Vec::new();
    for (_, g) in groups {
        let n = g.len();
        let ml = n as f64 * vox_ml;
        let (mut shu, mut mhu, mut su) = (0.0, f64::MIN, 0.0);
        let (mut n_shell, mut n_mid, mut n_vent, mut n_ext, mut n_calc) = (0usize, 0usize, 0usize, 0usize, 0usize);
        let (mut max_depth, mut max_rad) = (0.0f64, 0.0f64);
        let mut per_slice: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
        let mut depths: Vec<u16> = Vec::with_capacity(g.len());
        let mut n_base = 0usize;
        for (k, j) in &g {
            if sl[*k].closing.expect.is_some() {
                n_base += 1;
            }
            let v = sl[*k].hem[*j];
            shu += v.hu as f64;
            mhu = mhu.max(v.hu as f64);
            su += v.u as f64 / 10.0;
            let depth = v.depth as f64 / 10.0;
            depths.push(v.depth);
            if depth <= s.shell_mm {
                n_shell += 1;
            }
            if (v.u as f64 / 10.0).abs() <= 4.0 {
                n_mid += 1;
            }
            if v.flags & HV_NEAR_VENT != 0 {
                n_vent += 1;
            }
            if v.flags & HV_NEAR_EXT != 0 {
                n_ext += 1;
            }
            if v.flags & HV_NEAR_CALC != 0 {
                n_calc += 1;
            }
            max_depth = max_depth.max(depth);
            max_rad = max_rad.max(v.rad as f64 / 10.0);
            *per_slice.entry(*k).or_default() += 1;
        }
        let nf = n as f64;
        let mean_hu = shu / nf;
        let mean_u = su / nf;
        let f = |c: usize| c as f64 / nf;
        // depth below which 90 % of the voxels lie: a rim of bone partial volume / beam
        // hardening along the whole convexity is thin almost everywhere, though a few voxels
        // where it touches cortex or a vein reach deeper
        depths.sort_unstable();
        let p90_depth = depths[(depths.len() * 9 / 10).min(depths.len() - 1)] as f64 / 10.0;
        let (kind, reason) = if ml < s.hem_min_ml {
            (Kind::Small, format!("{ml:.2} mL < {:.2} mL", s.hem_min_ml))
        } else if mean_hu < s.hem_mean_min {
            (Kind::Faint, format!("평균 {mean_hu:.0} HU < {:.0} HU", s.hem_mean_min))
        } else if f(n_calc) >= 0.25 {
            (Kind::Calc, format!("{:.0}%가 석회(≥ {:.0} HU) 1.5 mm 안", f(n_calc) * 100.0, s.calc))
        } else if (f(n_shell) >= 0.8 && max_depth <= s.shell_mm + 1.5) || (f(n_shell) >= 0.5 && p90_depth <= s.shell_mm + 1.5) {
            (Kind::Rim, format!("{:.0}%가 두개골 안쪽 면 {:.1} mm 안, 90%가 깊이 {p90_depth:.1} mm 안 (최대 {max_depth:.1} mm)", f(n_shell) * 100.0, s.shell_mm))
        } else if f(n_base) >= 0.5 && f(n_shell) >= 0.4 && p90_depth <= 8.0 {
            // skull-base slices (their bone ring had to be closed): beam hardening from the
            // petrous and occipital bone lines the posterior fossa with a hyperdense band
            (Kind::Rim, format!("{:.0}%가 두개저 영상, {:.0}%가 두개골 안쪽 면 {:.1} mm 안, 90%가 깊이 {p90_depth:.1} mm 안 — 빔 경화 가능 (후두와 경막하 출혈이면 직접 확인)", f(n_base) * 100.0, f(n_shell) * 100.0, s.shell_mm))
        } else if f(n_mid) >= 0.8 && max_rad <= 2.0 {
            (Kind::Falx, format!("{:.0}%가 중심선 4 mm 안, 두께 반경 {max_rad:.1} mm", f(n_mid) * 100.0))
        } else if f(n_shell) >= 0.25 {
            (Kind::ExtraAxial, format!("{:.0}%가 두개골 안쪽 면을 따라 있음, 두께 {max_depth:.1} mm (90%가 {p90_depth:.1} mm 안, 두개저 영상 {:.0}%)", f(n_shell) * 100.0, f(n_base) * 100.0))
        } else if f(n_vent) >= 0.3 {
            (Kind::Ivh, format!("{:.0}%가 뇌실 CSF 2 mm 안", f(n_vent) * 100.0))
        } else if max_rad <= 1.5 && f(n_ext) >= 0.3 {
            (Kind::Sah, format!("얇음(반경 {max_rad:.1} mm), {:.0}%가 고랑·수조 CSF 옆", f(n_ext) * 100.0))
        } else {
            (Kind::Ich, format!("뇌 실질 안, 평균 {mean_hu:.0} HU"))
        };
        let side = if mean_u > 3.0 {
            "좌"
        } else if mean_u < -3.0 {
            "우"
        } else {
            "중앙"
        };
        let (kmax, nmax) = per_slice.iter().max_by_key(|(_, c)| **c).map(|(k, c)| (*k, *c)).unwrap_or((0, 0));
        let k0 = *per_slice.keys().next().unwrap_or(&0);
        let k1 = *per_slice.keys().next_back().unwrap_or(&0);
        let max_area_mm2 = nmax as f64 * sx * sy;
        // A and B on the largest slice
        let pts: Vec<(f64, f64)> = g.iter().filter(|(k, _)| *k == kmax).map(|(k, j)| {
            let i = sl[*k].hem[*j].idx as usize;
            ((i % w) as f64 * sx, (i / w) as f64 * sy)
        }).collect();
        let (a, b) = ab_lines(&pts, sx, sy, pw);
        let c_mm = per_slice.len() as f64 * dz;
        let c_weighted_mm = per_slice.values().map(|c| {
            let fr = *c as f64 / nmax.max(1) as f64;
            if fr >= 0.75 {
                1.0
            } else if fr >= 0.25 {
                0.5
            } else {
                0.0
            }
        }).sum::<f64>() * dz;
        let (al, bl) = (a.map(|l| l.mm).unwrap_or(0.0), b.map(|l| l.mm).unwrap_or(0.0));
        out.push(Bleed {
            kind,
            reason,
            n,
            ml,
            mean_hu,
            max_hu: mhu,
            side,
            k0,
            k1,
            n_slices: per_slice.len(),
            kmax,
            max_area_mm2,
            a,
            b,
            c_mm,
            c_weighted_mm,
            abc2_ml: al * bl * c_mm / 2.0 / 1000.0,
            abc2w_ml: al * bl * c_weighted_mm / 2.0 / 1000.0,
            thickness_mm: max_depth + pw / 2.0,
            vox: g.iter().map(|(k, j)| (*k, sl[*k].hem[*j].idx)).collect(),
        });
    }
    // counted first, largest first
    out.sort_by(|x, y| y.kind.counted().cmp(&x.kind.counted()).then(y.ml.partial_cmp(&x.ml).unwrap_or(std::cmp::Ordering::Equal)));
    out
}

/// A = the largest diameter (maximum Feret, edge to edge), B = the largest extent perpendicular
/// to A, measured across 1 mm bands along A. Points are pixel positions in mm.
fn ab_lines(pts: &[(f64, f64)], sx: f64, sy: f64, pw: f64) -> (Option<Line>, Option<Line>) {
    if pts.is_empty() {
        return (None, None);
    }
    // the outline is enough for the Feret diameter: points on the convex hull
    let hull = convex_hull(pts);
    let (mut best, mut pa, mut pb) = (-1.0f64, pts[0], pts[0]);
    for i in 0..hull.len() {
        for j in i + 1..hull.len() {
            let d = (hull[i].0 - hull[j].0).hypot(hull[i].1 - hull[j].1);
            if d > best {
                best = d;
                pa = hull[i];
                pb = hull[j];
            }
        }
    }
    let to_px = |p: (f64, f64)| ((p.0 / sx) as f32 + 0.5, (p.1 / sy) as f32 + 0.5);
    let len = best.max(0.0);
    let dir = if len > 1e-9 { ((pb.0 - pa.0) / len, (pb.1 - pa.1) / len) } else { (1.0, 0.0) };
    let a = Line { a: to_px((pa.0 - dir.0 * pw / 2.0, pa.1 - dir.1 * pw / 2.0)), b: to_px((pb.0 + dir.0 * pw / 2.0, pb.1 + dir.1 * pw / 2.0)), mm: len + pw };
    // B: per 1 mm band along A, extent across
    let perp = (-dir.1, dir.0);
    let mut bands: std::collections::BTreeMap<i64, (f64, f64)> = std::collections::BTreeMap::new();
    for p in pts {
        let (dx, dy) = (p.0 - pa.0, p.1 - pa.1);
        let (t, u) = (dx * dir.0 + dy * dir.1, dx * perp.0 + dy * perp.1);
        let e = bands.entry(t.round() as i64).or_insert((f64::MAX, f64::MIN));
        e.0 = e.0.min(u);
        e.1 = e.1.max(u);
    }
    let b = bands.into_iter().max_by(|x, y| (x.1 .1 - x.1 .0).partial_cmp(&(y.1 .1 - y.1 .0)).unwrap_or(std::cmp::Ordering::Equal)).map(|(t, (lo, hi))| {
        let at = |u: f64| (pa.0 + dir.0 * t as f64 + perp.0 * u, pa.1 + dir.1 * t as f64 + perp.1 * u);
        Line { a: to_px(at(lo - pw / 2.0)), b: to_px(at(hi + pw / 2.0)), mm: hi - lo + pw }
    });
    (Some(a), b)
}

/// Andrew's monotone chain.
fn convex_hull(pts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut p: Vec<(f64, f64)> = pts.to_vec();
    p.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<(f64, f64)> = Vec::new();
    for q in &p {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], *q) <= 0.0 {
            lower.pop();
        }
        lower.push(*q);
    }
    let mut upper: Vec<(f64, f64)> = Vec::new();
    for q in p.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], *q) <= 0.0 {
            upper.pop();
        }
        upper.push(*q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Guideline thresholds for the panel. `verified` = checked against the source text.
pub struct Threshold {
    pub what: &'static str,
    pub value: f64,
    pub unit: &'static str,
    pub source: &'static str,
    pub verified: bool,
}

pub const THRESHOLDS: [Threshold; 3] = [
    Threshold { what: "급성 경막하 출혈 두께", value: 10.0, unit: "mm", source: "Bullock MR et al., Neurosurgery 2006;58:S2-16–S2-24 (수술 권고: 두께 > 10 mm 또는 중심선 이동 > 5 mm)", verified: true },
    Threshold { what: "중심선 이동", value: 5.0, unit: "mm", source: "Bullock MR et al., Neurosurgery 2006;58:S2-16–S2-24", verified: true },
    Threshold { what: "뇌실질내 출혈 부피", value: 30.0, unit: "mL", source: "ICH score의 부피 항목 (Hemphill 2001) — 원문 미확인", verified: false },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::{analyze_slice, Closing, Settings, SliceSummary};

    const W: usize = 180;

    /// 1 mm voxels. Skull ellipse, brain 32 HU, small ventricles; `extra` paints blood.
    fn volume(nz: usize, extra: &dyn Fn(f64, f64, f64) -> Option<f32>) -> Vec<Vec<f32>> {
        let (cx, cy) = (90.0f64, 90.0f64);
        (0..nz)
            .map(|z| {
                let mut v = vec![-1000.0f32; W * W];
                for y in 0..W {
                    for x in 0..W {
                        let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                        let i = y * W + x;
                        if (dx / 72.0).powi(2) + (dy / 84.0).powi(2) <= 1.0 {
                            v[i] = 1200.0;
                        }
                        if (dx / 66.0).powi(2) + (dy / 78.0).powi(2) <= 1.0 {
                            v[i] = 32.0;
                            if dx.abs() >= 3.0 && dx.abs() < 10.0 && (-20.0..5.0).contains(&dy) {
                                v[i] = 6.0;
                            }
                            if let Some(b) = extra(dx, dy, z as f64) {
                                v[i] = b;
                            }
                        }
                    }
                }
                v
            })
            .collect()
    }

    fn run(vol: &[Vec<f32>]) -> Vec<Bleed> {
        let s = Settings::default();
        let sl: Vec<SliceSummary> = vol.iter().enumerate().map(|(k, v)| SliceSummary::of(k, &analyze_slice(v, W, W, 1.0, 1.0, None, &s, Closing::default()))).collect();
        find_bleeds(&sl, W, 1.0, 1.0, 1.0, &s)
    }

    #[test]
    fn sphere_ich_volume_and_abc() {
        // ball of radius 12 mm, 65 HU, centred right-posterior in the parenchyma
        let r = 12.0;
        let vol = volume(40, &|dx, dy, z| (((dx + 35.0).powi(2) + (dy - 30.0).powi(2) + (z - 20.0).powi(2)).sqrt() <= r).then_some(65.0));
        let b = run(&vol);
        let ich: Vec<&Bleed> = b.iter().filter(|x| x.kind.counted()).collect();
        assert_eq!(ich.len(), 1, "{:?}", b.iter().map(|x| (x.kind, x.ml, x.reason.clone())).collect::<Vec<_>>());
        let x = ich[0];
        assert_eq!(x.kind, Kind::Ich);
        let truth = 4.0 / 3.0 * std::f64::consts::PI * r.powi(3) / 1000.0; // 7.24 mL
        assert!((x.ml - truth).abs() / truth < 0.08, "voxel {} vs {truth}", x.ml);
        // a sphere is the ellipsoid ABC/2 assumes
        assert!((x.abc2_ml - truth).abs() / truth < 0.15, "abc/2 {} vs {truth}", x.abc2_ml);
        let (a, bb) = (x.a.unwrap().mm, x.b.unwrap().mm);
        assert!((a - 25.0).abs() < 2.0 && (bb - 25.0).abs() < 2.5, "A {a} B {bb}");
        // image right = patient right for the default orientation
        assert_eq!(x.side, "우");
    }

    fn run_ref(vol: &[Vec<f32>]) -> Vec<Bleed> {
        let s = Settings::default();
        let sl: Vec<SliceSummary> = vol.iter().enumerate().map(|(k, v)| SliceSummary::of(k, &analyze_slice(v, W, W, 1.0, 1.0, None, &s, Closing::default()))).collect();
        find_bleeds_ref(&sl, W, 1.0, 1.0, 1.0, &s, crate::brain::parenchyma_ref(&sl)).0
    }

    #[test]
    fn hot_slices_are_not_blood_but_blood_on_them_is() {
        // slices 0–7 read 22 HU hot everywhere (beam hardening at the skull base): brain 54 HU
        let hot = |z: f64| z < 8.0;
        let vol = volume(24, &|dx, dy, z| {
            let ball = ((dx + 30.0).powi(2) + (dy - 20.0).powi(2) + (z - 4.0).powi(2)).sqrt() <= 6.0;
            if ball {
                Some(if hot(z) { 90.0 } else { 68.0 })
            } else if hot(z) && !(dx.abs() >= 3.0 && dx.abs() < 10.0 && (-20.0..5.0).contains(&dy)) {
                Some(54.0)
            } else {
                None
            }
        });
        // fixed thresholds: the hot slices' whole parenchyma becomes "blood"
        let fixed: f64 = run(&vol).iter().filter(|b| b.kind.counted()).map(|b| b.ml).sum();
        assert!(fixed > 20.0, "fixed {fixed}");
        // slice-relative thresholds: only the ball (0.9 mL)
        let b = run_ref(&vol);
        let counted: Vec<&Bleed> = b.iter().filter(|b| b.kind.counted()).collect();
        assert_eq!(counted.len(), 1, "{:?}", counted.iter().map(|x| (x.kind, x.ml)).collect::<Vec<_>>());
        assert!(counted[0].ml > 0.5 && counted[0].ml < 1.2, "{}", counted[0].ml);
        // a normal scan is unchanged
        let normal = volume(20, &|dx, dy, z| (((dx + 35.0).powi(2) + (dy - 30.0).powi(2) + (z - 10.0).powi(2)).sqrt() <= 8.0).then_some(65.0));
        let (a, b): (f64, f64) = (run(&normal).iter().filter(|x| x.kind.counted()).map(|x| x.ml).sum(), run_ref(&normal).iter().filter(|x| x.kind.counted()).map(|x| x.ml).sum());
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    #[test]
    fn blood_ramp_is_one_hue_and_rises() {
        let at = |h: f32| crate::brain::blood_ramp(h);
        assert!(at(10.0).is_none(), "CSF stays clear");
        let (brain, blood) = (at(35.0).unwrap(), at(65.0).unwrap());
        assert!(brain.3 < 50 && blood.3 > 180, "brain veil {} blood {}", brain.3, blood.3);
        let mut last = 0u16;
        for h in 18..=90 {
            let c = at(h as f32).unwrap();
            let l = c.0 as u16 + c.1 as u16 + c.2 as u16;
            assert!(l >= last, "lightness falls at {h} HU");
            assert!(c.0 >= c.1 && c.0 >= c.2, "red hue at {h} HU");
            last = l;
        }
    }

    #[test]
    fn crescent_is_extra_axial_with_thickness() {
        // 8 mm thick crescent along the left inner table, 70 HU
        let vol = volume(30, &|dx, dy, z| {
            let e = (dx / 66.0).powi(2) + (dy / 78.0).powi(2);
            let inner = ((dx + 8.0) / 66.0).powi(2) + (dy / 78.0).powi(2);
            (dx > 20.0 && e <= 1.0 && inner > 1.0 && (5.0..25.0).contains(&z)).then_some(70.0)
        });
        let b = run(&vol);
        let x = b.iter().find(|x| x.kind.counted()).unwrap_or_else(|| panic!("{:?}", b.iter().map(|x| (x.kind, x.ml, x.reason.clone(), x.thickness_mm)).collect::<Vec<_>>()));
        assert_eq!(x.kind, Kind::ExtraAxial, "{}", x.reason);
        assert!((x.thickness_mm - 8.0).abs() < 1.6, "thickness {}", x.thickness_mm);
        assert_eq!(x.side, "좌");
    }

    #[test]
    fn calcification_and_grey_matter_not_counted() {
        // pineal-like calcification with a dense rim, and a faint 46 HU patch
        let vol = volume(20, &|dx, dy, z| {
            let d = (dx.powi(2) + (dy - 20.0).powi(2) + (z - 10.0).powi(2)).sqrt();
            if d <= 2.5 {
                Some(250.0)
            } else if d <= 4.0 {
                Some(70.0)
            } else if ((dx - 30.0).powi(2) + (dy + 30.0).powi(2)).sqrt() <= 6.0 && (5.0..15.0).contains(&z) {
                Some(46.0)
            } else {
                None
            }
        });
        let b = run(&vol);
        assert!(b.iter().all(|x| !x.kind.counted()), "{:?}", b.iter().map(|x| (x.kind, x.ml, x.reason.clone())).collect::<Vec<_>>());
        assert!(b.iter().any(|x| x.kind == Kind::Calc));
        assert!(b.iter().any(|x| x.kind == Kind::Faint));
    }

    #[test]
    fn hull_and_feret() {
        let pts: Vec<(f64, f64)> = (0..10).flat_map(|x| (0..4).map(move |y| (x as f64, y as f64))).collect();
        let (a, b) = ab_lines(&pts, 1.0, 1.0, 1.0);
        let a = a.unwrap();
        assert!((a.mm - (81.0f64 + 9.0).sqrt() - 1.0).abs() < 1e-6);
        assert!(b.unwrap().mm >= 3.0);
    }
}
