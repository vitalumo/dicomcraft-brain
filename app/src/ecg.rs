//! ECG waveforms stored as DICOM Waveform objects (12-lead ECG 1.2.840.10008.5.1.4.1.1.9.1.1,
//! general ECG, Holter …). They hold no pixels, so before this they were dropped from the list.
//! Here the samples are read and drawn on ECG paper (25 mm/s, 10 mm/mV, 1 mm and 5 mm grid,
//! a 1 mV calibration pulse on each row) as an ordinary colour image: the ECG then shows in the
//! list, on the time line and in the search ("EKG", "심전도") like any other examination.
//!
//! A standard 12-lead record is laid out like the printout: three rows of four 2.5-second
//! columns (I aVR V1 V4 / II aVL V2 V5 / III aVF V3 V6) and a 10-second rhythm strip of II.
//! III, aVR, aVL and aVF are derived from I and II when a device stores only the eight
//! independent leads. Any other record: one full-width row per channel (first 10 seconds).

use dicom_core::Tag;
use dicom_object::InMemDicomObject;

use crate::dicom_load::{first_item, get_f64, get_int, get_str};

const SOP_CLASS: Tag = Tag(0x0008, 0x0016);
const WAVEFORM_SEQ: Tag = Tag(0x5400, 0x0100);
const N_CHANNELS: Tag = Tag(0x003A, 0x0005);
const N_SAMPLES: Tag = Tag(0x003A, 0x0010);
const SAMPLING: Tag = Tag(0x003A, 0x001A);
const GROUP_LABEL: Tag = Tag(0x003A, 0x0020);
const CHANNEL_DEFS: Tag = Tag(0x003A, 0x0200);
const CHANNEL_SOURCE: Tag = Tag(0x003A, 0x0208);
const CHANNEL_LABEL: Tag = Tag(0x003A, 0x0203);
const SENSITIVITY: Tag = Tag(0x003A, 0x0210);
const SENS_UNITS: Tag = Tag(0x003A, 0x0211);
const SENS_CORRECTION: Tag = Tag(0x003A, 0x0212);
const BASELINE: Tag = Tag(0x003A, 0x0213);
const BITS_ALLOCATED: Tag = Tag(0x5400, 0x1004);
const INTERPRETATION: Tag = Tag(0x5400, 0x1006);
const DATA: Tag = Tag(0x5400, 0x1010);
const CODE_VALUE: Tag = Tag(0x0008, 0x0100);
const CODE_MEANING: Tag = Tag(0x0008, 0x0104);

/// pixels per millimetre of ECG paper
const PX_MM: f32 = 5.0;
/// paper speed, mm per second
const SPEED: f32 = 25.0;
/// gain, mm per millivolt
const GAIN: f32 = 10.0;
const LEFT_MM: f32 = 13.0;
const RIGHT_MM: f32 = 5.0;
const TOP_MM: f32 = 4.0;
const BOTTOM_MM: f32 = 9.0;
const ROW12_MM: f32 = 30.0;
const ROW_MM: f32 = 25.0;
/// longest stretch drawn, seconds
const MAX_SECONDS: f32 = 10.0;

const STD12: [&str; 12] = ["I", "II", "III", "aVR", "aVL", "aVF", "V1", "V2", "V3", "V4", "V5", "V6"];

pub struct Lead {
    pub name: String,
    /// millivolts
    pub mv: Vec<f32>,
}

pub struct Ecg {
    /// samples per second
    pub fs: f32,
    pub leads: Vec<Lead>,
}

impl Ecg {
    pub fn seconds(&self) -> f32 {
        self.leads.first().map(|l| l.mv.len() as f32 / self.fs).unwrap_or(0.0)
    }
    /// Lead positions in the standard order, when all twelve are there.
    fn twelve(&self) -> Option<[usize; 12]> {
        let mut out = [0usize; 12];
        for (i, n) in STD12.iter().enumerate() {
            out[i] = self.leads.iter().position(|l| l.name == *n)?;
        }
        Some(out)
    }
    /// "12유도" for a standard record, else the number of channels.
    pub fn describe(&self) -> String {
        if self.twelve().is_some() {
            "심전도 12유도".into()
        } else {
            format!("심전도 {}채널", self.leads.len())
        }
    }
}

/// Is this object a waveform (and not an image that happens to carry one)?
pub fn is_waveform(o: &InMemDicomObject, rows: u32) -> bool {
    let sop = get_str(o, SOP_CLASS).unwrap_or_default();
    sop.starts_with("1.2.840.10008.5.1.4.1.1.9.") || (rows == 0 && o.element_opt(WAVEFORM_SEQ).ok().flatten().is_some())
}

/// Read the samples of the rhythm group (else the largest group).
pub fn read(o: &InMemDicomObject) -> Result<Ecg, String> {
    let groups = o
        .element_opt(WAVEFORM_SEQ)
        .ok()
        .flatten()
        .and_then(|e| e.value().items())
        .ok_or("파형 정보(Waveform Sequence)가 없습니다")?;
    let size = |g: &InMemDicomObject| get_int(g, N_CHANNELS).unwrap_or(0).max(0) * get_int(g, N_SAMPLES).unwrap_or(0).max(0);
    let rhythm = |g: &InMemDicomObject| get_str(g, GROUP_LABEL).unwrap_or_default().to_uppercase().contains("RHYTHM");
    let g = groups.iter().max_by_key(|g| (rhythm(g), size(g))).ok_or("파형 묶음이 비어 있습니다")?;
    let mut ecg = read_group(g)?;
    derive_limb_leads(&mut ecg.leads);
    Ok(ecg)
}

fn read_group(g: &InMemDicomObject) -> Result<Ecg, String> {
    let nch = get_int(g, N_CHANNELS).unwrap_or(0);
    let ns = get_int(g, N_SAMPLES).unwrap_or(0);
    let fs = get_f64(g, SAMPLING).unwrap_or(0.0) as f32;
    if !(1..=256).contains(&nch) || ns <= 0 || !(fs > 0.0 && fs.is_finite()) {
        return Err(format!("파형 크기 정보가 비정상입니다 (채널 {nch}, 샘플 {ns}, {fs} Hz)"));
    }
    let (nch, ns) = (nch as usize, ns as usize);
    let bits = get_int(g, BITS_ALLOCATED).unwrap_or(16);
    let interp = get_str(g, INTERPRETATION).unwrap_or_else(|| "SS".into()).to_uppercase();
    let data = g.element_opt(DATA).ok().flatten().ok_or("파형 데이터(5400,1010)가 없습니다")?;
    let bytes = match data.value() {
        dicom_core::DicomValue::Primitive(p) => p.to_bytes().into_owned(),
        _ => return Err("파형 데이터 형식이 잘못되었습니다".into()),
    };
    let sample: Box<dyn Fn(usize) -> Option<f32>> = match (bits, interp.as_str()) {
        (16, "US") => Box::new(|i| bytes.get(2 * i..2 * i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as f32)),
        (16, _) => Box::new(|i| bytes.get(2 * i..2 * i + 2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32)),
        (8, "UB") => Box::new(|i| bytes.get(i).map(|b| *b as f32)),
        (8, "SB") => Box::new(|i| bytes.get(i).map(|b| *b as i8 as f32)),
        (32, _) => Box::new(|i| bytes.get(4 * i..4 * i + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32)),
        _ => return Err(format!("지원하지 않는 파형 부호화입니다 ({bits}비트, {interp})")),
    };
    let defs: &[InMemDicomObject] = g.element_opt(CHANNEL_DEFS).ok().flatten().and_then(|e| e.value().items()).unwrap_or(&[]);
    let mut leads = Vec::with_capacity(nch);
    for c in 0..nch {
        let def = defs.get(c);
        let meaning = def.and_then(|d| first_item(d, CHANNEL_SOURCE)).and_then(|s| get_str(s, CODE_MEANING)).unwrap_or_default();
        let label = def.and_then(|d| get_str(d, CHANNEL_LABEL)).unwrap_or_default();
        let mut name = short_name(&meaning, &label);
        if name.is_empty() {
            name = format!("CH{}", c + 1);
        }
        let sens = def.and_then(|d| get_f64(d, SENSITIVITY)).filter(|v| *v != 0.0 && v.is_finite()).unwrap_or(1.0);
        let corr = def.and_then(|d| get_f64(d, SENS_CORRECTION)).filter(|v| *v != 0.0 && v.is_finite()).unwrap_or(1.0);
        let base = def.and_then(|d| get_f64(d, BASELINE)).filter(|v| v.is_finite()).unwrap_or(0.0);
        let unit = def.and_then(|d| first_item(d, SENS_UNITS)).and_then(|u| get_str(u, CODE_VALUE)).unwrap_or_default();
        let to_mv = match unit.trim() {
            "mV" | "MV" => 1.0,
            "V" => 1000.0,
            "nV" => 1e-6,
            // uV and anything unstated: microvolts, by far the usual
            _ => 1e-3,
        };
        let k = (sens * corr * to_mv) as f32;
        let mv: Vec<f32> = (0..ns).map(|s| sample(s * nch + c).map(|v| (v + base as f32) * k).unwrap_or(0.0)).collect();
        leads.push(Lead { name, mv });
    }
    Ok(Ecg { fs, leads })
}

/// "Lead I (Einthoven)" -> "I", "Lead aVR" -> "aVR", "V1" -> "V1".
fn short_name(meaning: &str, label: &str) -> String {
    let src = if meaning.trim().is_empty() { label } else { meaning };
    let mut t = src.trim();
    if t.len() > 5 && t[..5].eq_ignore_ascii_case("lead ") {
        t = t[5..].trim();
    }
    let tok = t.split(|c: char| c.is_whitespace() || c == '(' || c == ',').next().unwrap_or("");
    let up = tok.to_ascii_uppercase();
    match up.as_str() {
        "AVR" => "aVR".into(),
        "AVL" => "aVL".into(),
        "AVF" => "aVF".into(),
        _ => up.chars().take(8).collect(),
    }
}

/// III, aVR, aVL, aVF from I and II (Einthoven / Goldberger), when the device left them out.
fn derive_limb_leads(leads: &mut Vec<Lead>) {
    let find = |l: &Vec<Lead>, n: &str| l.iter().position(|x| x.name == n);
    let (Some(i1), Some(i2)) = (find(leads, "I"), find(leads, "II")) else { return };
    let (a, b) = (leads[i1].mv.clone(), leads[i2].mv.clone());
    let n = a.len().min(b.len());
    for name in ["III", "aVR", "aVL", "aVF"] {
        if find(leads, name).is_none() {
            let mv = (0..n)
                .map(|k| {
                    let (i, ii) = (a[k], b[k]);
                    match name {
                        "III" => ii - i,
                        "aVR" => -(i + ii) / 2.0,
                        "aVL" => i - ii / 2.0,
                        _ => ii - i / 2.0,
                    }
                })
                .collect();
            leads.push(Lead { name: name.into(), mv });
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

struct Layout {
    w: u32,
    h: u32,
    secs: f32,
    /// rows: (row height in mm, segments: (lead, start s, end s, x of the start in mm))
    rows: Vec<(f32, Vec<(usize, f32, f32, f32)>)>,
}

fn layout(e: &Ecg) -> Layout {
    let secs = e.seconds().clamp(0.5, MAX_SECONDS);
    let mut rows = Vec::new();
    if let Some(ix) = e.twelve() {
        let q = secs / 4.0;
        for r in 0..3 {
            let segs = (0..4).map(|c| (ix[r + 3 * c], q * c as f32, q * (c + 1) as f32, LEFT_MM + q * c as f32 * SPEED)).collect();
            rows.push((ROW12_MM, segs));
        }
        rows.push((ROW12_MM, vec![(ix[1], 0.0, secs, LEFT_MM)]));
    } else {
        for i in 0..e.leads.len().min(24) {
            rows.push((ROW_MM, vec![(i, 0.0, secs, LEFT_MM)]));
        }
    }
    let w_mm = LEFT_MM + secs * SPEED + RIGHT_MM;
    let h_mm = TOP_MM + rows.iter().map(|r| r.0).sum::<f32>() + BOTTOM_MM;
    Layout { w: (w_mm * PX_MM).round() as u32, h: (h_mm * PX_MM).round() as u32, secs, rows }
}

/// Size of the drawn image (width, height).
pub fn size(e: &Ecg) -> (u32, u32) {
    let l = layout(e);
    (l.w, l.h)
}

const PAPER: [u8; 3] = [255, 251, 246];
const MINOR: [u8; 3] = [246, 214, 212];
const MAJOR: [u8; 3] = [232, 150, 150];
const INK: [u8; 3] = [18, 18, 22];
const TEXT: [u8; 3] = [60, 40, 40];

struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Canvas {
    fn put(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            let i = ((y * self.w + x) * 3) as usize;
            self.px[i..i + 3].copy_from_slice(&c);
        }
    }
    fn vspan(&mut self, x: i32, y0: i32, y1: i32, c: [u8; 3]) {
        for y in y0.min(y1)..=y0.max(y1) {
            self.put(x, y, c);
        }
    }
    /// A trace: for every pixel column the span between the samples in it, 2 px thick.
    fn trace(&mut self, pts: &[(f32, f32)], c: [u8; 3]) {
        for w in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let (xa, xb) = (x0.round() as i32, x1.round() as i32);
            if xa == xb {
                self.vspan(xa, y0.round() as i32, y1.round() as i32, c);
                self.vspan(xa + 1, y0.round() as i32, y1.round() as i32, c);
            } else {
                for x in xa.min(xb)..=xa.max(xb) {
                    let t = (x as f32 - x0) / (x1 - x0);
                    let y = y0 + (y1 - y0) * t.clamp(0.0, 1.0);
                    let yn = y0 + (y1 - y0) * ((x as f32 + 1.0 - x0) / (x1 - x0)).clamp(0.0, 1.0);
                    self.vspan(x, y.round() as i32, yn.round() as i32, c);
                    self.vspan(x, y.round() as i32 + 1, yn.round() as i32 + 1, c);
                }
            }
        }
    }
    fn text(&mut self, x: i32, y: i32, s: &str, scale: i32, c: [u8; 3]) {
        let mut cx = x;
        for ch in s.chars() {
            if let Some(g) = glyph(ch) {
                for (row, bits) in g.iter().enumerate() {
                    for col in 0..5 {
                        if bits & (0x10 >> col) != 0 {
                            for dy in 0..scale {
                                for dx in 0..scale {
                                    self.put(cx + col * scale + dx, y + row as i32 * scale + dy, c);
                                }
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    }
}

/// Draw the record on ECG paper: (width, height, RGB bytes).
pub fn render(e: &Ecg) -> (u32, u32, Vec<u8>) {
    let l = layout(e);
    let mut cv = Canvas { w: l.w as i32, h: l.h as i32, px: PAPER.iter().copied().cycle().take(l.w as usize * l.h as usize * 3).collect() };
    let mm = |v: f32| (v * PX_MM).round() as i32;
    // grid: 1 mm, then 5 mm on top
    for pass in 0..2 {
        let (step, c) = if pass == 0 { (1, MINOR) } else { (5, MAJOR) };
        let (wm, hm) = ((l.w as f32 / PX_MM) as i32, (l.h as f32 / PX_MM) as i32);
        for k in (0..=wm).step_by(step) {
            cv.vspan(mm(k as f32), 0, cv.h - 1, c);
        }
        for k in (0..=hm).step_by(step) {
            for x in 0..cv.w {
                cv.put(x, mm(k as f32), c);
            }
        }
    }
    let mut top = TOP_MM;
    for (row_mm, segs) in &l.rows {
        // baseline a little below the middle: most of a QRS points up
        let base = top + row_mm * 0.58;
        let y = |mv: f32| (base - mv.clamp(-3.0, 3.5) * GAIN) * PX_MM;
        // 1 mV calibration pulse, 0.2 s wide
        let cal = [(2.0, 0.0), (4.0, 0.0), (4.0, 1.0), (9.0, 1.0), (9.0, 0.0), (11.0, 0.0)];
        let pts: Vec<(f32, f32)> = cal.iter().map(|(x, v)| (x * PX_MM, y(*v))).collect();
        cv.trace(&pts, INK);
        for (si, &(lead, t0, t1, x0)) in segs.iter().enumerate() {
            let mv = &e.leads[lead].mv;
            let (a, b) = ((t0 * e.fs) as usize, ((t1 * e.fs) as usize).min(mv.len()));
            if a < b {
                let pts: Vec<(f32, f32)> = (a..b).map(|k| ((x0 + (k - a) as f32 / e.fs * SPEED) * PX_MM, y(mv[k]))).collect();
                cv.trace(&pts, INK);
            }
            cv.text(mm(x0 + 1.0), mm(top + 1.5), &e.leads[lead].name, 2, TEXT);
            if si > 0 {
                // short mark where one lead gives way to the next
                let x = mm(x0);
                cv.vspan(x, mm(base - 4.0), mm(base + 4.0), INK);
                cv.vspan(x + 1, mm(base - 4.0), mm(base + 4.0), INK);
            }
        }
        top += row_mm;
    }
    let foot = format!("25mm/s  10mm/mV  {}Hz  {:.1}s", e.fs.round(), l.secs);
    cv.text(mm(LEFT_MM), mm(top + 2.5), &foot, 2, TEXT);
    (l.w, l.h, cv.px)
}

/// 5×7 letters for the lead names and the scale line.
fn glyph(c: char) -> Option<[u8; 7]> {
    let g: [u8; 7] = match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        's' => [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '/' => [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        ' ' => [0; 7],
        c if c.is_ascii_lowercase() => return glyph(c.to_ascii_uppercase()),
        _ => return None,
    };
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ecg(names: &[&str], secs: f32) -> Ecg {
        let fs = 500.0;
        let n = (secs * fs) as usize;
        let leads = names
            .iter()
            .enumerate()
            .map(|(i, nm)| Lead { name: nm.to_string(), mv: (0..n).map(|k| ((k as f32 / fs) * 6.0 + i as f32).sin()).collect() })
            .collect();
        Ecg { fs, leads }
    }

    #[test]
    fn names_and_derived_leads() {
        assert_eq!(short_name("Lead I (Einthoven)", ""), "I");
        assert_eq!(short_name("Lead aVR", ""), "aVR");
        assert_eq!(short_name("", "V1"), "V1");
        assert_eq!(short_name("lead avf", ""), "aVF");
        let mut e = ecg(&["I", "II", "V1", "V2", "V3", "V4", "V5", "V6"], 10.0);
        derive_limb_leads(&mut e.leads);
        assert!(e.twelve().is_some());
        let get = |n: &str| e.leads.iter().find(|l| l.name == n).unwrap().mv[100];
        assert!((get("III") - (get("II") - get("I"))).abs() < 1e-6);
        assert!((get("aVR") + (get("I") + get("II")) / 2.0).abs() < 1e-6);
        assert_eq!(e.describe(), "심전도 12유도");
    }

    #[test]
    fn drawn_size_and_ink() {
        let mut e = ecg(&["I", "II", "V1", "V2", "V3", "V4", "V5", "V6"], 10.0);
        derive_limb_leads(&mut e.leads);
        let (w, h, px) = render(&e);
        assert_eq!((w, h), size(&e));
        // 10 s at 25 mm/s and 5 px/mm, plus margins; 4 rows of 30 mm
        assert_eq!(w, ((LEFT_MM + 250.0 + RIGHT_MM) * PX_MM) as u32);
        assert_eq!(h, ((TOP_MM + 4.0 * ROW12_MM + BOTTOM_MM) * PX_MM) as u32);
        assert_eq!(px.len(), (w * h * 3) as usize);
        let ink = px.chunks(3).filter(|c| c == &INK).count();
        assert!(ink > 5_000, "traces drawn: {ink}");
        // a short single-channel record: one row, as long as the record
        let e = ecg(&["RESP"], 4.0);
        let (w, _, _) = render(&e);
        assert_eq!(w, ((LEFT_MM + 100.0 + RIGHT_MM) * PX_MM) as u32);
    }
}
