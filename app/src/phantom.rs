//! A synthetic head-like phantom (made-up data, no patient) so the viewer has something to show
//! before any file is opened, and for the screenshot check.

use crate::dicom_load::{Frame, Image, Pixels, TagRow};

fn ellipse(x: f32, y: f32, cx: f32, cy: f32, a: f32, b: f32, ang: f32) -> bool {
    let (s, c) = ang.to_radians().sin_cos();
    let dx = x - cx;
    let dy = y - cy;
    let u = dx * c + dy * s;
    let v = -dx * s + dy * c;
    (u * u) / (a * a) + (v * v) / (b * b) <= 1.0
}

/// Value at pixel (i, j) of a 256² axial slice at height fraction `t` (0..1); `k` seeds the noise.
fn value(i: usize, j: usize, t: f32, k: usize) -> f32 {
    let size = 256usize;
    {
        {
            let x = (i as f32 / size as f32) * 2.0 - 1.0;
            let y = (j as f32 / size as f32) * 2.0 - 1.0;
            let scale = 1.0 - (t - 0.5).abs() * 0.5;
            let mut val = -1000.0;
            if ellipse(x, y, 0.0, 0.0, 0.69 * scale, 0.92 * scale, 0.0) {
                val = 900.0; // skull
            }
            if ellipse(x, y, 0.0, -0.0184, 0.6624 * scale, 0.874 * scale, 0.0) {
                val = 35.0; // brain
            }
            // ventricles: from 20 % of the height up to a roof that falls ~38° towards the
            // sides from beside the midline (so a coronal view has a callosal angle, ~105°)
            // (the two bodies lie beside a 3 mm septum)
            let roof = 0.72 - 0.75 * (x.abs() - 0.03).max(0.0);
            let in_vent = t >= 0.2 && t <= roof && x.abs() >= 0.013;
            if in_vent && ellipse(x, y, 0.14, 0.0, 0.11 * scale, 0.31 * scale, -18.0) {
                val = 8.0; // ventricles
            }
            if in_vent && ellipse(x, y, -0.16, 0.0, 0.15 * scale, 0.41 * scale, 18.0) {
                val = 8.0;
            }
            if ellipse(x, y, 0.0, 0.35, 0.21, 0.25, 0.0) {
                val = 45.0;
            }
            if ellipse(x, y, 0.0, 0.1, 0.046, 0.046, 0.0) {
                val = 60.0;
            }
            if ellipse(x, y, -0.08, -0.605, 0.046, 0.023, 0.0) {
                val = 70.0 + 30.0 * t;
            }
            if ellipse(x, y, 0.06, -0.605, 0.023, 0.046, 0.0) {
                val = 70.0;
            }
            // gentle texture so it does not look flat
            let mut hsh = (i as u32).wrapping_mul(0x9E37_79B9) ^ (j as u32).wrapping_mul(0x85EB_CA6B) ^ (k as u32).wrapping_mul(0xC2B2_AE35);
            hsh ^= hsh >> 15;
            hsh = hsh.wrapping_mul(0x2C1B_3C6D);
            hsh ^= hsh >> 12;
            let noise = ((hsh % 1000) as f32 / 1000.0 - 0.5) * 6.0;
            val + if val > -900.0 { noise } else { 0.0 }
        }
    }
}

/// Values in Hounsfield-like units; slice `k` of `n` changes the inner structures a little.
pub fn slice(k: usize, n: usize) -> Frame {
    let size = 256usize;
    let t = k as f32 / n.max(1) as f32; // 0..1
    let mut v = vec![-1000.0f32; size * size];
    for j in 0..size {
        for i in 0..size {
            v[j * size + i] = value(i, j, t, k);
        }
    }
    frame(v, size, size)
}

/// Coronal test slices of the same phantom (axial slices 5 mm apart, 0.9 mm pixels): slice `c`
/// is axial row `4c`; rows go from the top slice down, 0.9 mm apart.
pub const COR_SLICES: usize = 64;
pub fn coronal_rows(n: usize) -> usize {
    (((n - 1) as f64 * 5.0) / 0.9).floor() as usize + 1
}
pub fn coronal(c: usize, n: usize) -> Frame {
    let size = 256usize;
    let rows = coronal_rows(n);
    let j = (c * 4).min(size - 1);
    let mut v = vec![-1000.0f32; size * rows];
    for r in 0..rows {
        let z = (n - 1) as f32 * 5.0 - r as f32 * 0.9;
        let kf = z / 5.0;
        for i in 0..size {
            v[r * size + i] = value(i, j, kf / n as f32, kf.round() as usize);
        }
    }
    frame(v, size, rows)
}

fn frame(v: Vec<f32>, w: usize, h: usize) -> Frame {
    let (mut min, mut max) = (f32::MAX, f32::MIN);
    for &x in &v {
        min = min.min(x);
        max = max.max(x);
    }
    Frame { width: w as u32, height: h as u32, pixels: Pixels::Mono(v), min, max, partial: false }
}

pub fn image(k: usize, n: usize) -> Image {
    Image {
        frames: vec![if k >= 1000 { coronal(k - 1000, n) } else { slice(k, n) }],
        monochrome1: false,
        is_color: false,
        window: Some((40.0, 120.0)),
        window_explanations: vec![(40.0, 120.0, "BRAIN".into())],
        pixel_spacing: Some((0.9, 0.9)),
        slice_thickness: Some(5.0),
        slice_location: Some(k as f64 * 5.0),
        photometric: "MONOCHROME2".into(),
        bits_stored: 12,
        transfer_syntax: "예시 영상".into(),
        notes: vec![],
        tags: vec![TagRow {
            depth: 0,
            tag: "-".into(),
            vr: "".into(),
            name: "예시 영상".into(),
            value: "실제 파일이 아닌, 프로그램이 만든 연습용 영상입니다".into(),
        }],
        approx_bytes: 256 * 256 * 4,
    }
}
