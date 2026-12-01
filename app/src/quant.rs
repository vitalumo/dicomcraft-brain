//! Quantitative images: MRI Dixon / GE IDEAL IQ (fat fraction = PDFF, R2*, water, fat,
//! in-phase, out-phase) and CT Hounsfield units.
//!
//! Checked on the person's GE 1.5 T study (D:\dat1\abcd\_cache\2026-11-06): the IDEAL IQ
//! "FatFrac" series (Image Type DERIVED\PRIMARY\DIXON\FAT_FRACTION) stores PDFF directly in
//! percent; it matches FAT / (WATER + FAT) x 100 of the same slice pixel for pixel (median ratio
//! 1.00, r = 0.997). R2* (DIXON\R2_STAR_MAP) is in 1/s. Siemens fat-fraction maps are often
//! stored 0..1000 (percent x 10, see README_Dixon_FF.txt), which `detect_scale` recognises.

use std::collections::BTreeMap;
use std::path::Path;

use egui::{Color32, ColorImage, Pos2};

use crate::dicom_load::{self, Frame, Geom, Pixels};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum MapKind {
    /// proton-density fat fraction map (IDEAL IQ FatFrac, Dixon FF, LiverLab, mDIXON Quant)
    Pdff,
    R2Star,
    T2Star,
    /// T1 relaxation map (MOLLI, ShMOLLI, VFA ...)
    T1Map,
    /// T2 relaxation map
    T2Map,
    /// apparent diffusion coefficient map
    Adc,
    Water,
    Fat,
    InPhase,
    OutPhase,
    Ct,
    #[default]
    Other,
}

/// Every kind, for the "set the kind by hand" menu.
pub const ALL_KINDS: &[MapKind] = &[
    MapKind::Pdff,
    MapKind::R2Star,
    MapKind::T2Star,
    MapKind::T1Map,
    MapKind::T2Map,
    MapKind::Adc,
    MapKind::Water,
    MapKind::Fat,
    MapKind::InPhase,
    MapKind::OutPhase,
    MapKind::Ct,
    MapKind::Other,
];

impl MapKind {
    pub fn name(self) -> &'static str {
        match self {
            MapKind::Pdff => "지방분율 맵 (PDFF)",
            MapKind::R2Star => "R2* 맵",
            MapKind::T2Star => "T2* 맵",
            MapKind::T1Map => "T1 맵",
            MapKind::T2Map => "T2 맵",
            MapKind::Adc => "ADC 맵 (확산)",
            MapKind::Water => "Water (물) 영상",
            MapKind::Fat => "Fat (지방) 영상",
            MapKind::InPhase => "In-phase 영상",
            MapKind::OutPhase => "Out-of-phase 영상",
            MapKind::Ct => "CT",
            MapKind::Other => "일반 영상",
        }
    }
    /// What a value in this image means, for ROI labels and the panel.
    pub fn value_label(self) -> &'static str {
        match self {
            MapKind::Pdff => "PDFF",
            MapKind::R2Star => "R2*",
            MapKind::T2Star => "T2*",
            MapKind::T1Map => "T1",
            MapKind::T2Map => "T2",
            MapKind::Adc => "ADC",
            MapKind::Ct => "HU",
            MapKind::Water | MapKind::Fat | MapKind::InPhase | MapKind::OutPhase => "신호",
            MapKind::Other => "",
        }
    }
    pub fn unit(self) -> &'static str {
        match self {
            MapKind::Pdff => "%",
            MapKind::R2Star => "1/s",
            MapKind::T2Star | MapKind::T1Map | MapKind::T2Map => "ms",
            MapKind::Adc => "×10^-3 mm²/s",
            MapKind::Ct => "HU",
            _ => "",
        }
    }
    /// A quantitative map: shown in colour automatically.
    pub fn is_map(self) -> bool {
        matches!(self, MapKind::Pdff | MapKind::R2Star | MapKind::T2Star | MapKind::T1Map | MapKind::T2Map | MapKind::Adc)
    }
    /// Colour range shown first (in display units).
    pub fn default_range(self) -> (f64, f64) {
        match self {
            MapKind::Pdff => (0.0, 100.0),
            MapKind::R2Star => (0.0, 200.0),
            MapKind::T2Star => (0.0, 50.0),
            MapKind::T1Map => (0.0, 2000.0),
            MapKind::T2Map => (0.0, 150.0),
            MapKind::Adc => (0.0, 3.0),
            _ => (0.0, 1.0),
        }
    }
    pub fn range_presets(self) -> &'static [(&'static str, f64, f64)] {
        match self {
            MapKind::Pdff => &[("0–100 % (전체)", 0.0, 100.0), ("0–50 %", 0.0, 50.0), ("0–30 % (간)", 0.0, 30.0), ("0–10 %", 0.0, 10.0)],
            MapKind::R2Star => &[("0–100 1/s", 0.0, 100.0), ("0–200 1/s", 0.0, 200.0), ("0–500 1/s (철 과부하)", 0.0, 500.0)],
            MapKind::T2Star => &[("0–20 ms", 0.0, 20.0), ("0–50 ms", 0.0, 50.0)],
            MapKind::T1Map => &[("0–1500 ms", 0.0, 1500.0), ("0–2000 ms", 0.0, 2000.0), ("0–3000 ms", 0.0, 3000.0)],
            MapKind::T2Map => &[("0–100 ms", 0.0, 100.0), ("0–150 ms", 0.0, 150.0), ("0–300 ms", 0.0, 300.0)],
            MapKind::Adc => &[("0–2", 0.0, 2.0), ("0–3", 0.0, 3.0), ("0–4", 0.0, 4.0)],
            _ => &[],
        }
    }
}

/// Decide what a series is, for any manufacturer, using vendor-neutral DICOM information first:
///   1. Modality (CT -> Hounsfield units).
///   2. Image Type (0008,0008) values: DICOM / vendor terms such as FAT_FRACTION, FF, PDFF,
///      R2_STAR_MAP, T2_STAR_MAP, T1_MAP, T2_MAP, ADC, WATER/W, FAT/F, IN_PHASE/IP, OUT_PHASE/OP
///      (GE IDEAL IQ, Siemens Dixon / LiverLab / DWI, Philips mDIXON).
///   3. Real World Value Mapping units (0040,9096 > 0040,08EA, UCUM codes "%", "/s", "ms",
///      "mm2/s"), which quantitative maps carry regardless of vendor, combined with a hint in
///      the description where the unit alone is ambiguous.
///   4. Series Description words in the common vendor spellings.
/// Returns the kind and the reason, so the person can see why and correct it by hand.
pub fn detect(modality: &str, desc: &str, image_type: &str, rwv_unit: &str) -> (MapKind, String) {
    if modality.trim().eq_ignore_ascii_case("CT") {
        return (MapKind::Ct, "Modality = CT".into());
    }
    let it = image_type.to_uppercase().replace(' ', "_");
    let d = desc.to_uppercase();
    let dn: String = d.chars().map(|c| if c.is_ascii_alphanumeric() || c == '*' { c } else { ' ' }).collect();
    let words: Vec<&str> = dn.split_whitespace().collect();
    let word = |w: &str| words.iter().any(|x| *x == w);
    let parts: Vec<&str> = it.split('\\').collect();
    let has = |p: &str| parts.iter().any(|x| *x == p);

    // 2. Image Type
    let by_type: &[(&[&str], MapKind)] = &[
        (&["FAT_FRACTION", "FATFRACTION", "FAT_FRAC", "FF", "PDFF", "FF_MAP"], MapKind::Pdff),
        (&["R2_STAR_MAP", "R2STAR", "R2_STAR", "R2*"], MapKind::R2Star),
        (&["T2_STAR_MAP", "T2STAR", "T2_STAR", "T2*", "T2STAR_MAP"], MapKind::T2Star),
        (&["T1_MAP", "T1MAP", "T1_MAPPING"], MapKind::T1Map),
        (&["T2_MAP", "T2MAP", "T2_MAPPING"], MapKind::T2Map),
        (&["ADC", "ADC_MAP", "APPARENT_DIFFUSION"], MapKind::Adc),
        (&["WATER", "W"], MapKind::Water),
        (&["FAT", "F"], MapKind::Fat),
        (&["IN_PHASE", "IP", "INPHASE"], MapKind::InPhase),
        (&["OUT_PHASE", "OPP_PHASE", "OP", "OUTPHASE", "OPPOSED_PHASE"], MapKind::OutPhase),
    ];
    for (terms, k) in by_type {
        if let Some(t) = terms.iter().find(|t| has(t)) {
            return (*k, format!("Image Type에 '{t}'"));
        }
    }

    // 3. Real World Value Mapping units
    let u = rwv_unit.to_lowercase();
    let unit_code = u.split('|').next().unwrap_or("").trim().to_string();
    if !unit_code.is_empty() {
        let fat_hint = d.contains("FAT") || d.contains("FF") || d.contains("DIXON");
        let k = match unit_code.as_str() {
            "%" | "pct" | "percent" if fat_hint => Some(MapKind::Pdff),
            "/s" | "s-1" | "1/s" | "hz" if d.contains("R2") => Some(MapKind::R2Star),
            "/s" | "s-1" | "1/s" | "hz" => Some(MapKind::R2Star),
            "ms" if d.contains("T2*") || d.contains("T2STAR") || d.contains("T2 STAR") => Some(MapKind::T2Star),
            "ms" if d.contains("T1") || d.contains("MOLLI") => Some(MapKind::T1Map),
            "ms" if d.contains("T2") => Some(MapKind::T2Map),
            "mm2/s" | "um2/ms" | "10-6.mm2/s" | "10^-6.mm2/s" | "10*-6.mm2/s" | "10-3.mm2/s" | "10^-3.mm2/s" => Some(MapKind::Adc),
            _ => None,
        };
        if let Some(k) = k {
            return (k, format!("값의 단위(Real World Value) '{unit_code}'"));
        }
    }

    // 4. Series Description
    let checks: &[(fn(&str, &[&str]) -> bool, MapKind)] = &[
        (
            |d, w| {
                d.contains("FATFRAC") || d.contains("FAT FRAC") || d.contains("FAT_FRAC") || d.contains("PDFF") || d.contains("FF MAP")
                    || d.contains("FF_MAP") || d.ends_with("_FF") || w.iter().any(|x| *x == "FF")
            },
            MapKind::Pdff,
        ),
        (|d, _| d.contains("R2*") || d.contains("R2STAR") || d.contains("R2 STAR") || d.contains("R2_STAR"), MapKind::R2Star),
        (|d, _| d.contains("T2*MAP") || d.contains("T2* MAP") || d.contains("T2STAR") || d.contains("T2_STAR") || d.contains("T2*_MAP"), MapKind::T2Star),
        (|d, _| d.contains("T1MAP") || d.contains("T1 MAP") || d.contains("T1_MAP") || d.contains("MOLLI"), MapKind::T1Map),
        (|d, _| d.contains("T2MAP") || d.contains("T2 MAP") || d.contains("T2_MAP"), MapKind::T2Map),
        (|d, w| d.contains("APPARENT DIFFUSION") || d.ends_with("_ADC") || w.iter().any(|x| *x == "ADC"), MapKind::Adc),
        (|d, w| d.starts_with("WATER") || d.ends_with("_W") || w.iter().any(|x| *x == "WATER"), MapKind::Water),
        (|d, w| d.starts_with("FAT:") || d.starts_with("FAT ") || d.ends_with("_F") || (w.iter().any(|x| *x == "FAT") && !d.contains("SAT")), MapKind::Fat),
        (|d, _| d.starts_with("INPHASE") || d.contains("IN PHASE") || d.contains("IN-PHASE") || d.ends_with("_IN"), MapKind::InPhase),
        (
            |d, _| d.starts_with("OUTPHASE") || d.contains("OUT PHASE") || d.contains("OPPOSED") || d.contains("OUT-PHASE") || d.ends_with("_OPP"),
            MapKind::OutPhase,
        ),
    ];
    for (f, k) in checks {
        if f(&d, &words) {
            return (*k, format!("시리즈 이름 '{}'", desc.trim()));
        }
    }
    let _ = word;
    (MapKind::Other, "정량 맵 표시가 없음".into())
}

pub fn classify(modality: &str, desc: &str, image_type: &str) -> MapKind {
    detect(modality, desc, image_type, "").0
}

/// Scale from stored value to display units. Fat-fraction maps stored 0..1000 (percent x 10)
/// are recognised by their 99th percentile; ADC maps stored in 10^-6 mm2/s are shown in 10^-3.
pub fn detect_scale(kind: MapKind, f: &Frame) -> f64 {
    if !matches!(kind, MapKind::Pdff | MapKind::Adc) {
        return 1.0;
    }
    let Pixels::Mono(v) = &f.pixels else { return 1.0 };
    let mut s: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).step_by((v.len() / 20_000).max(1)).collect();
    if s.is_empty() {
        return 1.0;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p99 = s[(s.len() as f64 * 0.99) as usize % s.len()];
    if kind == MapKind::Adc {
        return if p99 > 20.0 { 0.001 } else { 1.0 };
    }
    if p99 > 150.0 {
        0.1
    } else if p99 <= 1.5 && f.max <= 1.5 {
        100.0 // stored as a fraction 0..1
    } else {
        1.0
    }
}

// ---------------------------------------------------------------------------------------------
// Colour maps
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Colormap {
    /// rainbow-like (Turbo), similar to the vendor colour maps on scanner consoles
    #[default]
    Rainbow,
    /// black-red-yellow-white ("Fire", as in the Fiji workflow)
    Fire,
    Gray,
}

impl Colormap {
    pub fn name(self) -> &'static str {
        match self {
            Colormap::Rainbow => "무지개 (Turbo)",
            Colormap::Fire => "불꽃 (Fire)",
            Colormap::Gray => "흑백",
        }
    }
    pub fn color(self, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Colormap::Gray => {
                let g = (t * 255.0) as u8;
                Color32::from_gray(g)
            }
            Colormap::Fire => {
                let r = (t * 3.0).min(1.0);
                let g = (t * 3.0 - 1.0).clamp(0.0, 1.0);
                let b = (t * 3.0 - 2.0).clamp(0.0, 1.0);
                Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
            }
            Colormap::Rainbow => {
                // Turbo colour map, polynomial approximation (Mikhailov 2019)
                let t = t as f64;
                let r = 0.13572138 + t * (4.61539260 + t * (-42.66032258 + t * (132.13108234 + t * (-152.94239396 + t * 59.28637943))));
                let g = 0.09140261 + t * (2.19418839 + t * (4.84296658 + t * (-14.18503333 + t * (4.27729857 + t * 2.82956604))));
                let b = 0.10667330 + t * (12.64194608 + t * (-60.58204836 + t * (110.36276771 + t * (-89.90310912 + t * 27.34824973))));
                Color32::from_rgb((r.clamp(0.0, 1.0) * 255.0) as u8, (g.clamp(0.0, 1.0) * 255.0) as u8, (b.clamp(0.0, 1.0) * 255.0) as u8)
            }
        }
    }
}

/// Grey background for the colour overlay, already resampled onto the map's pixel grid.
pub struct Underlay {
    pub values: Vec<f32>,
    pub center: f64,
    pub width: f64,
    /// pixels whose underlay value is below this are shown without colour (air / noise)
    pub mask_below: f32,
}

/// Colour picture of a quantitative map. `scale` converts stored values to display units,
/// `lo..hi` is the colour range. With an underlay, colour is blended over it with `alpha`.
/// `hide` marks pixels left without colour (e.g. R2* too high for a trustworthy PDFF): they show
/// the grey anatomy, or a dark hatch when there is no underlay.
pub fn render_map(
    f: &Frame,
    scale: f64,
    lo: f64,
    hi: f64,
    cmap: Colormap,
    under: Option<&Underlay>,
    alpha: f32,
    hide: Option<&[bool]>,
) -> ColorImage {
    let size = [f.width as usize, f.height as usize];
    let n = size[0] * size[1];
    let mut pixels = Vec::with_capacity(n);
    let Pixels::Mono(v) = &f.pixels else {
        return ColorImage::new(size, Color32::BLACK);
    };
    let span = (hi - lo).max(1e-9);
    for i in 0..n {
        let x = v.get(i).copied().unwrap_or(0.0) as f64 * scale;
        let t = ((x - lo) / span) as f32;
        let col = cmap.color(t);
        if hide.and_then(|h| h.get(i)).copied().unwrap_or(false) {
            let (x, y) = (i % size[0], i / size[0]);
            let hatch = if ((x + y) / 3) % 2 == 0 { 70 } else { 40 };
            let px = match under {
                Some(u) => {
                    let b = u.values.get(i).copied().unwrap_or(0.0);
                    let g = crate::render::window_value(b, u.center as f32, u.width as f32);
                    Color32::from_gray(((g as u16 + hatch as u16) / 2) as u8)
                }
                None => Color32::from_gray(hatch),
            };
            pixels.push(px);
            continue;
        }
        match under {
            Some(u) => {
                let b = u.values.get(i).copied().unwrap_or(0.0);
                let g = crate::render::window_value(b, u.center as f32, u.width as f32);
                let base = Color32::from_gray(g);
                if b < u.mask_below || !x.is_finite() {
                    pixels.push(base);
                } else {
                    pixels.push(lerp(base, col, alpha));
                }
            }
            None => pixels.push(col),
        }
    }
    ColorImage { size, pixels }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

// ---------------------------------------------------------------------------------------------
// Geometry between series and ROI statistics
// ---------------------------------------------------------------------------------------------

/// Map a point from one image's pixel coordinates (pixel i spans i..i+1) to another image's.
pub fn map_point(p: Pos2, from: &Geom, to: &Geom) -> Pos2 {
    let w = from.to_patient(p.x as f64 - 0.5, p.y as f64 - 0.5);
    let (x, y) = to.to_pixel(w);
    Pos2::new((x + 0.5) as f32, (y + 0.5) as f32)
}

/// Distance between two parallel planes along the first one's normal (mm).
pub fn plane_distance(a: &Geom, b: &Geom) -> f64 {
    let n = a.normal();
    (a.position_along(n) - b.position_along(n)).abs()
}

/// Sample `f` at the centres of the pixels of `onto` inside the polygon (given in `onto`'s
/// pixel coordinates); `map` converts each such pixel centre into `f`'s pixel coordinates.
pub fn sample_polygon(f: &Frame, poly: &[Pos2], onto: (u32, u32), map: &dyn Fn(Pos2) -> Pos2) -> Vec<f64> {
    let Pixels::Mono(v) = &f.pixels else {
        if let Pixels::Rgb(c) = &f.pixels {
            return raster(poly, onto)
                .into_iter()
                .filter_map(|p| {
                    let q = map(p);
                    idx(f, q).map(|i| (c[i * 3] as f64 + c[i * 3 + 1] as f64 + c[i * 3 + 2] as f64) / 3.0)
                })
                .collect();
        }
        return vec![];
    };
    raster(poly, onto)
        .into_iter()
        .filter_map(|p| idx(f, map(p)).map(|i| v[i] as f64))
        .filter(|x| x.is_finite())
        .collect()
}

fn idx(f: &Frame, p: Pos2) -> Option<usize> {
    let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
    (x >= 0 && y >= 0 && x < f.width as i64 && y < f.height as i64).then(|| y as usize * f.width as usize + x as usize)
}

/// Centres of the pixels (of a w x h grid) that lie inside the polygon.
pub fn raster(poly: &[Pos2], (w, h): (u32, u32)) -> Vec<Pos2> {
    if poly.len() < 3 {
        return vec![];
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in poly {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let (ix0, ix1) = ((x0.floor() as i64).max(0), (x1.ceil() as i64).min(w as i64));
    let (iy0, iy1) = ((y0.floor() as i64).max(0), (y1.ceil() as i64).min(h as i64));
    let mut out = Vec::new();
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            let c = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
            if inside(poly, c) {
                out.push(c);
            }
        }
    }
    out
}

pub fn inside(poly: &[Pos2], p: Pos2) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
        j = i;
    }
    c
}

/// Exact Euclidean distance (mm) from every pixel of a w x h grid to the nearest pixel where
/// `mask` is true (0 inside). `sx` / `sy` = column / row spacing in mm.
/// Felzenszwalb & Huttenlocher's separable squared-distance transform.
pub fn distance_mm(mask: &[bool], w: usize, h: usize, sx: f64, sy: f64) -> Vec<f32> {
    const BIG: f64 = 1e20;
    fn dt1d(f: &[f64], s: f64, out: &mut [f64]) {
        let n = f.len();
        if n == 0 {
            return;
        }
        let mut v = vec![0usize; n];
        let mut z = vec![0f64; n + 1];
        let mut k = 0usize;
        z[0] = f64::NEG_INFINITY;
        z[1] = f64::INFINITY;
        for q in 1..n {
            let xq = q as f64 * s;
            loop {
                let p = v[k];
                let xp = p as f64 * s;
                let sv = ((f[q] + xq * xq) - (f[p] + xp * xp)) / (2.0 * (xq - xp));
                if sv <= z[k] {
                    k -= 1;
                } else {
                    k += 1;
                    v[k] = q;
                    z[k] = sv;
                    z[k + 1] = f64::INFINITY;
                    break;
                }
            }
        }
        k = 0;
        for (q, o) in out.iter_mut().enumerate() {
            let xq = q as f64 * s;
            while z[k + 1] < xq {
                k += 1;
            }
            let xp = v[k] as f64 * s;
            *o = (xq - xp) * (xq - xp) + f[v[k]];
        }
    }
    let mut g: Vec<f64> = mask.iter().map(|m| if *m { 0.0 } else { BIG }).collect();
    let mut col = vec![0.0; h];
    let mut res = vec![0.0; h];
    for x in 0..w {
        for y in 0..h {
            col[y] = g[y * w + x];
        }
        dt1d(&col, sy, &mut res);
        for y in 0..h {
            g[y * w + x] = res[y];
        }
    }
    let mut row = vec![0.0; w];
    for y in 0..h {
        dt1d(&g[y * w..(y + 1) * w], sx, &mut row);
        g[y * w..(y + 1) * w].copy_from_slice(&row);
    }
    g.into_iter().map(|d| if d >= BIG / 2.0 { f32::INFINITY } else { d.sqrt() as f32 }).collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub median: f64,
    pub min: f64,
    pub max: f64,
}

pub fn stats(vals: &[f64], scale: f64) -> Option<Stats> {
    if vals.is_empty() {
        return None;
    }
    let mut v: Vec<f64> = vals.iter().map(|x| x * scale).collect();
    let n = v.len();
    let mean = v.iter().sum::<f64>() / n as f64;
    let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    Some(Stats { n, mean, sd, median, min: v[0], max: v[n - 1] })
}

/// How far PDFF in a region can be trusted given its mean R2*. R2* is a decay rate: the higher
/// it is, the faster the signal vanishes and the less reliable the fat fraction. Cut-offs are
/// estimated guide values for 1.5 T (100 / 200 1/s), scaled with field strength (R2* grows
/// roughly in proportion to B0, so about double at 3 T).
pub fn r2star_reliability(r2: f64, b0: f64) -> String {
    let k = (b0 / 1.5).clamp(0.5, 3.0);
    let (ok, warn) = (100.0 * k, 200.0 * k);
    if r2 < ok {
        format!("✔ R2* 낮음 → PDFF 신뢰도 양호 (기준 {ok:.0} 1/s 미만, {b0:.1}T)")
    } else if r2 < warn {
        format!("△ R2* 다소 높음 → PDFF 해석 주의 (철·뼈 영향 가능, {ok:.0}–{warn:.0} 1/s)")
    } else {
        format!("✖ R2* 높음 → PDFF 신뢰 낮음 ({warn:.0} 1/s 이상: 철 과부하·뼈·자화율 인공물 확인)")
    }
}

/// R2* above which PDFF is hidden by the "R2* 높은 곳 가리기" option when no value was set:
/// the "low reliability" cut-off of `r2star_reliability` (200 1/s at 1.5 T, scaled with B0).
pub fn default_r2_mask_threshold(b0: f64) -> f64 {
    200.0 * (b0 / 1.5).clamp(0.5, 3.0)
}

/// Liver iron concentration from R2* at 1.5 T (Wood et al., Blood 2005):
/// LIC [mg Fe/g dry weight] = 0.0254 x R2* + 0.202. Not valid at other field strengths.
pub fn lic_from_r2star_15t(r2: f64) -> f64 {
    0.0254 * r2 + 0.202
}

/// Guidance shown in the panel for each kind of image (answers "is R2* needed?", "what do
/// water / fat / in- / out-phase add?").
pub fn guidance(kind: MapKind) -> &'static [&'static str] {
    match kind {
        MapKind::Pdff => &[
            "IDEAL IQ의 FatFrac은 이미 R2*(T2*) 보정과 다중 지방 피크 모델이 들어간 PDFF입니다. 같은 IDEAL IQ의 Water/Fat로 F/(W+F)를 다시 계산하면 거의 같은 값이 나옵니다(이 검사: 비율 1.00, r=0.997) → 재분석은 품질 확인용으로만 필요합니다.",
            "R2*는 '낮을수록 좋은' 값입니다. R2*는 신호가 사라지는 속도(1/s)라서, 높으면(철 침착, 뼈 주변, 금속·공기 경계) 신호가 빨리 없어져 PDFF가 부정확해집니다. 낮으면 PDFF를 믿을 수 있습니다.",
            "참고 구간(1.5T, 추정치·3T는 약 2배): 100 1/s 미만 양호 · 100–200 주의 · 200 이상 PDFF 신뢰 낮음. 뼈(골수)는 소주골 때문에 원래 높게 나옵니다. 간에서는 R2* 자체가 철 과부하 지표입니다.",
            "ROI는 혈관·경계·인공물을 피하고, 여러 슬라이스(예: L4/L5 다열근 양측)에서 평균·중앙값을 보세요. 배경(공기)의 지방분율은 잡음이라 의미가 없습니다.",
        ],
        MapKind::R2Star => &[
            "R2*(1/T2*, 1/s)는 조직의 철·자화율을 반영합니다. 간 R2*는 철 과부하 평가에 쓰이고, 1.5T에서는 Wood 식으로 간 철 농도(LIC)를 추정할 수 있습니다(3T에서는 다른 보정식 필요).",
            "R2*가 매우 높은 곳은 신호가 빨리 사라져 PDFF 오차가 커집니다. 뼈(골수)는 소주골 때문에 R2*가 원래 높습니다.",
        ],
        MapKind::Water | MapKind::Fat => &[
            "Water/Fat 영상의 값은 상대 신호(단위 없음)라 그 자체로 비교하기 어렵습니다. 같은 위치의 Water와 Fat가 함께 있으면 신호 지방분율 F/(W+F)를 계산합니다.",
            "IDEAL IQ의 Water/Fat로 계산하면 PDFF와 거의 같고, T2 FLEX(FSE Dixon)의 Water/Fat로 계산하면 T2 가중치가 섞인 '신호 지방분율'이라 PDFF보다 높게 나오는 경향이 있습니다(지방의 T2가 더 김).",
            "Fat-only 영상은 지방 침윤의 분포를, Water-only 영상은 부종(STIR처럼)을 보는 데 유용합니다.",
        ],
        MapKind::InPhase | MapKind::OutPhase => &[
            "In/Out-phase로 지방분율 = (IP − OP) / (2 × IP) 를 계산합니다. 지방이 50% 이하일 때만 맞고, T2* 보정이 없어 철이 있으면 틀어집니다.",
            "Out-phase에서 신호가 떨어지면(신호 소실) 같은 화소에 물과 지방이 함께 있다는 뜻입니다(예: 부신 선종, 지방간). In-phase에서 신호가 떨어지면 철 침착을 의심합니다(T2* 효과, IP의 TE가 더 긴 경우).",
        ],
        MapKind::Ct => &[
            "CT 값은 Hounsfield Unit(HU)입니다: 물 0, 공기 −1000, 지방 약 −100 ~ −50, 근육 약 +40, 뼈 +400 이상.",
            "간 지방: 간 HU < 40 이거나 간−비장 차이 < −10 HU이면 지방간을 시사합니다(비조영 CT).",
        ],
        MapKind::T2Star => &["T2* (ms) = 1000 / R2*. 짧을수록 철이나 자화율 효과가 큽니다(심근 T2* < 20 ms: 철 과부하)."],
        MapKind::T1Map => &[
            "T1 맵(ms)은 조직의 T1 이완시간입니다. 심근 섬유화·부종, 간 섬유화 평가에 쓰이며, 정상값은 장비·자장(1.5T/3T)·시퀀스(MOLLI 등)마다 달라 같은 조건의 기준값과 비교해야 합니다.",
        ],
        MapKind::T2Map => &["T2 맵(ms)은 부종·염증, 연골 변성 평가에 쓰입니다. 정상값은 장비·시퀀스마다 달라 같은 조건의 기준과 비교하세요."],
        MapKind::Adc => &[
            "ADC(겉보기 확산계수, ×10^-3 mm²/s)는 물 분자의 움직임 정도입니다. 낮으면 확산 제한(세포 밀집 종양, 급성 경색, 농양)을 시사합니다.",
            "b값과 장비에 따라 값이 다르며, 저장값이 ×10^-6 mm²/s이면 자동으로 ×0.001 배율을 적용합니다.",
        ],
        MapKind::Other => &["이 영상은 정량 단위가 없는 일반 신호 영상입니다. ROI 값은 상대적인 신호 크기로만 보세요."],
    }
}

// ---------------------------------------------------------------------------------------------
// Command-line report of every series (used to study the data)
// ---------------------------------------------------------------------------------------------

pub fn series_report(root: &Path) -> String {
    let mut files = Vec::new();
    let mut skipped = 0;
    dicom_load::collect_files(root, &mut files, &mut skipped, 200_000);
    let mut by_series: BTreeMap<String, Vec<dicom_load::Header>> = BTreeMap::new();
    for f in &files {
        if let Ok(h) = dicom_load::read_header(f) {
            by_series.entry(format!("{:>6} {}", h.series_number.unwrap_or(-1), h.series_uid)).or_default().push(h);
        }
    }
    let mut out = String::new();
    for (_, mut hs) in by_series {
        hs.sort_by_key(|h| h.instance_number.unwrap_or(0));
        let h = &hs[hs.len() / 2];
        let (kind, why) = detect(&h.modality, &h.series_desc, &h.image_type, &h.rwv_unit);
        let stats = dicom_load::decode_file(&h.path).ok().map(|img| {
            let f = &img.frames[img.frames.len() / 2];
            match &f.pixels {
                Pixels::Mono(_) => format!("min {:.1} max {:.1} scale {}", f.min, f.max, detect_scale(kind, f)),
                Pixels::Rgb(_) => "RGB".to_string(),
            }
        });
        out += &format!(
            "Se {:?} {} -> {:?} ({why}) | type {} | {} | {}x{} n={} | B0 {:?} TE {:?} | {}\n",
            h.series_number,
            h.series_desc,
            kind,
            h.image_type,
            h.manufacturer,
            h.cols,
            h.rows,
            hs.len(),
            h.field_strength,
            h.echo_time,
            stats.unwrap_or_default()
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_ge_ideal_iq_and_dixon() {
        assert_eq!(classify("MR", "FatFrac: AXL IDEAL IQ", "DERIVED\\PRIMARY\\DIXON\\FAT_FRACTION"), MapKind::Pdff);
        assert_eq!(classify("MR", "R2*: AXL IDEAL IQ", "DERIVED\\PRIMARY\\DIXON\\R2_STAR_MAP"), MapKind::R2Star);
        assert_eq!(classify("MR", "WATER: AXL IDEAL IQ", "DERIVED\\PRIMARY\\DIXON\\WATER"), MapKind::Water);
        assert_eq!(classify("MR", "FAT: L T2 AXL FLEX", "DERIVED\\PRIMARY\\DIXON\\FAT"), MapKind::Fat);
        assert_eq!(classify("MR", "InPhase: L T2 Sag FLEX", "ORIGINAL\\PRIMARY\\OTHER\\NONE"), MapKind::InPhase);
        assert_eq!(classify("MR", "OutPhase: L T2 Sag FLEX", "ORIGINAL\\PRIMARY\\OTHER\\NONE"), MapKind::OutPhase);
        assert_eq!(classify("MR", "t1_vibe_dixon_tra_FF", "DERIVED\\PRIMARY\\DIXON\\FF"), MapKind::Pdff);
        assert_eq!(classify("MR", "AXL T2", "ORIGINAL\\PRIMARY\\OTHER"), MapKind::Other);
        assert_eq!(classify("CT", "Abdomen", "ORIGINAL"), MapKind::Ct);
    }

    #[test]
    fn classify_other_vendors_and_units() {
        // Siemens diffusion ADC, LiverLab, Philips mDIXON, T1 mapping, units only
        assert_eq!(classify("MR", "ep2d_diff_b50_800_ADC", "DERIVED\\PRIMARY\\DIFFUSION\\ADC\\ND"), MapKind::Adc);
        assert_eq!(classify("MR", "LiverLab FatFraction", "DERIVED\\PRIMARY\\OTHER"), MapKind::Pdff);
        assert_eq!(classify("MR", "mDIXON W", "DERIVED\\PRIMARY\\W\\W"), MapKind::Water);
        assert_eq!(classify("MR", "MOLLI 5(3)3 T1 map", "DERIVED\\PRIMARY\\OTHER"), MapKind::T1Map);
        assert_eq!(classify("MR", "T2 FS AX", "ORIGINAL\\PRIMARY\\M\\ND"), MapKind::Other);
        assert_eq!(classify("MR", "T1 FAT SAT AX", "ORIGINAL\\PRIMARY\\M"), MapKind::Other);
        assert_eq!(detect("MR", "liver quant", "DERIVED", "/s|per second").0, MapKind::R2Star);
        assert_eq!(detect("MR", "dixon quant", "DERIVED", "%|percent").0, MapKind::Pdff);
        assert_eq!(detect("MR", "diffusion", "DERIVED", "mm2/s|square millimeter per second").0, MapKind::Adc);
    }

    #[test]
    fn polygon_stats() {
        let sq = [Pos2::new(0.0, 0.0), Pos2::new(4.0, 0.0), Pos2::new(4.0, 4.0), Pos2::new(0.0, 4.0)];
        assert_eq!(raster(&sq, (10, 10)).len(), 16);
        let s = stats(&[1.0, 2.0, 3.0, 10.0], 1.0).unwrap();
        assert_eq!(s.median, 2.5);
        assert!((s.mean - 4.0).abs() < 1e-9);
        assert!((lic_from_r2star_15t(100.0) - 2.742).abs() < 1e-6);
        assert!(r2star_reliability(53.0, 1.5).starts_with("✔"));
        assert!(r2star_reliability(150.0, 1.5).starts_with("△"));
        assert!(r2star_reliability(250.0, 1.5).starts_with("✖"));
        assert!(r2star_reliability(150.0, 3.0).starts_with("✔"));
    }

    #[test]
    fn distance_transform_mm() {
        let (w, h) = (9usize, 7usize);
        let mut m = vec![false; w * h];
        m[3 * w + 4] = true;
        let d = distance_mm(&m, w, h, 2.0, 1.0);
        assert_eq!(d[3 * w + 4], 0.0);
        assert!((d[3 * w + 7] - 6.0).abs() < 1e-5); // 3 columns x 2 mm
        assert!((d[w + 4] - 2.0).abs() < 1e-5); // 2 rows x 1 mm
        assert!((d[0] - (64.0f32 + 9.0).sqrt()).abs() < 1e-4);
        assert!(distance_mm(&vec![false; 4], 2, 2, 1.0, 1.0)[0].is_infinite());
    }
}
