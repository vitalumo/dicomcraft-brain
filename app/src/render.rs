//! Window / level and colour output.

use crate::dicom_load::{Frame, Pixels};
use egui::{Color32, ColorImage};

/// DICOM linear VOI function (PS3.3 C.11.2.1.2.1).
#[inline]
pub fn window_value(x: f32, center: f32, width: f32) -> u8 {
    let w = width.max(1.0);
    let c = center - 0.5;
    let half = (w - 1.0) / 2.0;
    if x <= c - half {
        0
    } else if x > c + half {
        255
    } else {
        (((x - c) / (w - 1.0).max(1e-6) + 0.5) * 255.0).clamp(0.0, 255.0) as u8
    }
}

/// Default window when the file has none: full range of the frame ("Auto W/L").
pub fn auto_window(f: &Frame) -> (f64, f64) {
    let (min, max) = (f.min as f64, f.max as f64);
    let width = (max - min).max(1.0);
    (min + width / 2.0, width)
}

/// A robust auto window that ignores the outer 1% of pixels (helps with padding values).
pub fn auto_window_percentile(f: &Frame) -> (f64, f64) {
    let Pixels::Mono(v) = &f.pixels else { return (127.5, 255.0) };
    if v.is_empty() {
        return (0.0, 1.0);
    }
    let bins = 1024usize;
    let (min, max) = (f.min, f.max);
    let span = (max - min).max(1e-6);
    let mut hist = vec![0u32; bins];
    let step = (v.len() / 200_000).max(1);
    let mut total = 0u32;
    for x in v.iter().step_by(step) {
        let b = (((x - min) / span) * (bins - 1) as f32) as usize;
        hist[b.min(bins - 1)] += 1;
        total += 1;
    }
    let lo_target = total / 100;
    let hi_target = total - total / 100;
    let (mut acc, mut lo, mut hi) = (0u32, 0usize, bins - 1);
    let mut found_lo = false;
    for (i, h) in hist.iter().enumerate() {
        acc += h;
        if !found_lo && acc > lo_target {
            lo = i;
            found_lo = true;
        }
        if acc >= hi_target {
            hi = i;
            break;
        }
    }
    let lo_v = min as f64 + lo as f64 / (bins - 1) as f64 * span as f64;
    let hi_v = min as f64 + hi as f64 / (bins - 1) as f64 * span as f64;
    let w = (hi_v - lo_v).max(1.0);
    (lo_v + w / 2.0, w)
}

pub fn render(f: &Frame, center: f64, width: f64, invert: bool) -> ColorImage {
    let size = [f.width as usize, f.height as usize];
    let n = size[0] * size[1];
    let mut pixels = Vec::with_capacity(n);
    match &f.pixels {
        Pixels::Mono(v) => {
            let (c, w) = (center as f32, width as f32);
            for i in 0..n {
                let mut g = window_value(*v.get(i).unwrap_or(&0.0), c, w);
                if invert {
                    g = 255 - g;
                }
                pixels.push(Color32::from_gray(g));
            }
        }
        Pixels::Rgb(v) => {
            // colour images: window applies as a linear stretch around 0..255
            let identity = (center - 127.5).abs() < 0.01 && (width - 255.0).abs() < 0.01;
            for i in 0..n {
                let mut px = [v.get(i * 3).copied().unwrap_or(0), v.get(i * 3 + 1).copied().unwrap_or(0), v.get(i * 3 + 2).copied().unwrap_or(0)];
                if !identity {
                    for ch in px.iter_mut() {
                        *ch = window_value(*ch as f32, center as f32, width as f32);
                    }
                }
                if invert {
                    for ch in px.iter_mut() {
                        *ch = 255 - *ch;
                    }
                }
                pixels.push(Color32::from_rgb(px[0], px[1], px[2]));
            }
        }
    }
    ColorImage { size, pixels }
}

/// Small thumbnail (nearest neighbour), longest side `max`.
pub fn thumbnail(f: &Frame, center: f64, width: f64, invert: bool, max: usize) -> ColorImage {
    let (w, h) = (f.width as usize, f.height as usize);
    let scale = (max as f32 / w.max(h) as f32).min(1.0);
    let tw = ((w as f32 * scale) as usize).max(1);
    let th = ((h as f32 * scale) as usize).max(1);
    let mut pixels = Vec::with_capacity(tw * th);
    for y in 0..th {
        for x in 0..tw {
            let sx = (x * w / tw).min(w - 1);
            let sy = (y * h / th).min(h - 1);
            let i = sy * w + sx;
            let c = match &f.pixels {
                Pixels::Mono(v) => {
                    let mut g = window_value(v[i], center as f32, width as f32);
                    if invert {
                        g = 255 - g;
                    }
                    Color32::from_gray(g)
                }
                Pixels::Rgb(v) => Color32::from_rgb(v[i * 3], v[i * 3 + 1], v[i * 3 + 2]),
            };
            pixels.push(c);
        }
    }
    ColorImage { size: [tw, th], pixels }
}
