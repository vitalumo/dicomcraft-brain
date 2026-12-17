//! Robust DICOM reading.
//!
//! The original viewer (see MECHANICS.md) hides failures: files under 2048 bytes, missing files
//! and files its loader rejects are silently replaced by a placeholder image, and compressed
//! frames are round-tripped through a temporary file. Here every step has a fallback and every
//! failure comes back as a readable reason instead of a placeholder or a crash.

use std::borrow::Cow;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use dicom_core::header::Header as _;
use dicom_core::value::Value as DicomValue;
use dicom_core::{DataDictionary, Tag, VR};
use dicom_dictionary_std::{tags, StandardDataDictionary};
use dicom_encoding::transfer_syntax::TransferSyntaxIndex;
use dicom_object::file::ReadPreamble;
use dicom_object::{DefaultDicomObject, FileMetaTableBuilder, InMemDicomObject, OpenFileOptions};
use dicom_pixeldata::PixelDecoder;
use dicom_transfer_syntax_registry::TransferSyntaxRegistry;

/// Size below which the original program refuses a file and shows `default.dcm` instead
/// (FUN_0045b250 @ 0x45b250 compares the file size with 0x800). We read such files anyway.
pub const ORIGINAL_MIN_FILE_SIZE: u64 = 0x800;

/// Summary of one file, read without its pixels. Used to build the patient / study / series list.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub path: PathBuf,
    pub patient_name: String,
    pub patient_id: String,
    pub birth_date: String,
    pub sex: String,
    pub study_uid: String,
    pub study_date: String,
    pub study_time: String,
    pub study_desc: String,
    /// hospital that made the study (0008,0080)
    pub institution: String,
    pub modality: String,
    pub series_uid: String,
    pub series_number: Option<i64>,
    pub series_desc: String,
    pub instance_number: Option<i64>,
    pub slice_location: Option<f64>,
    pub frames: u32,
    pub geoms: Vec<Geom>,
    pub frame_of_ref: String,
    pub image_type: String,
    /// Body Part Examined (0018,0015): CHEST, HEAD, LSPINE ...
    pub body_part: String,
    /// Real World Value Mapping unit "code|meaning" (0040,9096 > 0040,08EA), if any
    pub rwv_unit: String,
    pub manufacturer: String,
    pub field_strength: Option<f64>,
    pub echo_time: Option<f64>,
    /// diffusion b-value of this image (s/mm²), from the standard or a vendor tag
    pub b_value: Option<f64>,
    pub rows: u32,
    pub cols: u32,
    pub transfer_syntax: String,
    pub notes: Vec<String>,
}

/// The pixels of one frame, after the modality transform (slope / intercept) for grey images.
pub enum Pixels {
    Mono(Vec<f32>),
    Rgb(Vec<u8>),
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub min: f32,
    pub max: f32,
    /// Decoded from an incomplete (cut-off) stream.
    pub partial: bool,
}

/// One row of the tag list.
#[derive(Clone)]
pub struct TagRow {
    pub depth: usize,
    pub tag: String,
    pub vr: String,
    pub name: String,
    pub value: String,
}

/// A fully decoded file.
pub struct Image {
    pub frames: Vec<Frame>,
    pub monochrome1: bool,
    pub is_color: bool,
    /// Window centre / width stored in the file (first pair), if any.
    pub window: Option<(f64, f64)>,
    pub window_explanations: Vec<(f64, f64, String)>,
    pub pixel_spacing: Option<(f64, f64)>,
    pub slice_thickness: Option<f64>,
    pub slice_location: Option<f64>,
    pub photometric: String,
    pub bits_stored: u16,
    pub transfer_syntax: String,
    pub notes: Vec<String>,
    pub tags: Vec<TagRow>,
    pub approx_bytes: usize,
}

pub type LoadResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------------------------
// Opening a file
// ---------------------------------------------------------------------------------------------

fn ts_by_uid(uid: &str) -> Option<&'static dicom_encoding::TransferSyntax> {
    TransferSyntaxRegistry.get(uid)
}

pub fn ts_name(uid: &str) -> String {
    let uid = uid.trim_end_matches(['\0', ' ']);
    let known = match uid {
        "1.2.840.10008.1.2" => "Implicit VR Little Endian",
        "1.2.840.10008.1.2.1" => "Explicit VR Little Endian",
        "1.2.840.10008.1.2.1.99" => "Deflated Explicit VR Little Endian",
        "1.2.840.10008.1.2.2" => "Explicit VR Big Endian",
        "1.2.840.10008.1.2.4.50" => "JPEG Baseline (8-bit)",
        "1.2.840.10008.1.2.4.51" => "JPEG Extended (12-bit)",
        "1.2.840.10008.1.2.4.57" => "JPEG Lossless",
        "1.2.840.10008.1.2.4.70" => "JPEG Lossless SV1",
        "1.2.840.10008.1.2.4.80" => "JPEG-LS Lossless",
        "1.2.840.10008.1.2.4.81" => "JPEG-LS Near-Lossless",
        "1.2.840.10008.1.2.4.90" => "JPEG 2000 Lossless",
        "1.2.840.10008.1.2.4.91" => "JPEG 2000",
        "1.2.840.10008.1.2.5" => "RLE Lossless",
        _ => "",
    };
    if known.is_empty() {
        uid.to_string()
    } else {
        format!("{known} ({uid})")
    }
}

fn friendly_open_error(_path: &Path, e: &str) -> String {
    let lower = e.to_lowercase();
    let why = if lower.contains("meta") || lower.contains("magic") || lower.contains("preamble") {
        "DICOM 파일이 아니거나 앞부분이 심하게 손상된 파일입니다."
    } else if lower.contains("unexpected end") || lower.contains("eof") || lower.contains("fill whole buffer") {
        "파일이 중간에 잘려 있습니다 (전송이나 복사가 끝까지 되지 않았을 수 있음)."
    } else {
        "DICOM 형식으로 읽을 수 없습니다."
    };
    format!("{why} (상세: {e})")
}

/// Open a DICOM file, with fallbacks for files without a preamble, without a file meta header,
/// and files cut short. `with_pixels = false` stops before the pixel data (fast header read).
pub fn open_any(path: &Path, with_pixels: bool) -> LoadResult<(DefaultDicomObject, Vec<String>)> {
    let mut notes = Vec::new();
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("파일이 없습니다: {}", path.display()),
        std::io::ErrorKind::PermissionDenied => {
            format!("파일을 열 권한이 없습니다(다른 프로그램이 사용 중일 수 있음): {}", path.display())
        }
        _ => format!("파일을 열 수 없습니다: {} ({e})", path.display()),
    })?;
    if meta.is_dir() {
        return Err(format!("폴더입니다(파일이 아님): {}", path.display()));
    }
    if meta.len() == 0 {
        return Err("빈 파일입니다 (0 바이트). 전송이 중간에 끊긴 파일일 수 있습니다.".into());
    }
    if meta.len() < ORIGINAL_MIN_FILE_SIZE {
        notes.push(format!(
            "작은 파일({} 바이트). 원본 프로그램은 2048 바이트 미만 파일을 대체 그림으로 바꿔 보여줍니다.",
            meta.len()
        ));
    }

    // 1) Normal path: preamble auto-detected, file meta header present.
    let mut opts = OpenFileOptions::new().read_preamble(ReadPreamble::Auto);
    if !with_pixels {
        opts = opts.read_until(tags::PIXEL_DATA);
    }
    let first_err = match catch_unwind(AssertUnwindSafe(|| opts.open_file(path))) {
        Ok(Ok(obj)) => return Ok((obj, notes)),
        Ok(Err(e)) => e.to_string(),
        Err(_) => "읽는 중 내부 오류(panic)".to_string(),
    };

    // 2) Read the bytes and try the fallbacks ourselves.
    let bytes = std::fs::read(path).map_err(|e| format!("파일을 읽을 수 없습니다: {e}"))?;

    // 2a) header-less data set (old ACR-NEMA style or a raw dump), with or without a preamble.
    let mut offsets = vec![0usize];
    if bytes.len() > 132 && &bytes[128..132] == b"DICM" {
        offsets.push(132);
    }
    for &off in &offsets {
        for uid in ["1.2.840.10008.1.2", "1.2.840.10008.1.2.1"] {
            let Some(ts) = ts_by_uid(uid) else { continue };
            let res = catch_unwind(AssertUnwindSafe(|| {
                InMemDicomObject::read_dataset_with_ts(&bytes[off..], ts)
            }));
            if let Ok(Ok(obj)) = res {
                if obj.element_opt(tags::ROWS).ok().flatten().is_some()
                    || obj.element_opt(tags::SOP_INSTANCE_UID).ok().flatten().is_some()
                {
                    if let Ok(file) = wrap_with_meta(obj, uid) {
                        notes.push(format!(
                            "파일 머리 정보(메타 헤더)가 없거나 손상되어 '{}' 방식으로 추정해 읽었습니다.",
                            ts_name(uid)
                        ));
                        return Ok((file, notes));
                    }
                }
            }
        }
    }

    // 2b) The file is cut short or damaged after the header: read the header only, then
    //     take whatever pixel bytes are left in the file.
    if with_pixels {
        let opts = OpenFileOptions::new()
            .read_preamble(ReadPreamble::Auto)
            .read_until(tags::PIXEL_DATA);
        if let Ok(Ok(mut obj)) = catch_unwind(AssertUnwindSafe(|| opts.open_file(path))) {
            if let Some(tail) = raw_native_pixel_tail(&bytes) {
                let elem = dicom_object::mem::InMemElement::new(
                    tags::PIXEL_DATA,
                    VR::OW,
                    dicom_core::PrimitiveValue::U8(tail.into()),
                );
                obj.put(elem);
                notes.push(
                    "파일 끝부분이 잘렸거나 손상되었습니다. 남아 있는 영상 데이터만 표시합니다.".into(),
                );
                return Ok((obj, notes));
            }
        }
    }

    Err(friendly_open_error(path, &first_err))
}

fn wrap_with_meta(obj: InMemDicomObject, ts_uid: &str) -> LoadResult<DefaultDicomObject> {
    let sop_class = get_str(&obj, tags::SOP_CLASS_UID)
        .unwrap_or_else(|| "1.2.840.10008.5.1.4.1.1.7".to_string());
    let sop_inst = get_str(&obj, tags::SOP_INSTANCE_UID).unwrap_or_else(|| "2.25.1".to_string());
    obj.with_meta(
        FileMetaTableBuilder::new()
            .media_storage_sop_class_uid(sop_class)
            .media_storage_sop_instance_uid(sop_inst)
            .transfer_syntax(ts_uid),
    )
    .map_err(|e| e.to_string())
}

/// Find the last (7FE0,0010) native pixel data element in the raw bytes and return what follows.
fn raw_native_pixel_tail(bytes: &[u8]) -> Option<Vec<u8>> {
    let pat = [0xE0u8, 0x7F, 0x10, 0x00];
    let pos = bytes.windows(4).rposition(|w| w == pat)?;
    let after = &bytes[pos + 4..];
    // explicit VR: "OW"/"OB" + 2 reserved + u32 length; implicit: u32 length
    let (len, start) = if after.len() >= 8 && (&after[0..2] == b"OW" || &after[0..2] == b"OB") {
        (u32::from_le_bytes([after[4], after[5], after[6], after[7]]), 8)
    } else if after.len() >= 4 {
        (u32::from_le_bytes([after[0], after[1], after[2], after[3]]), 4)
    } else {
        return None;
    };
    if len == 0xFFFF_FFFF {
        return None; // encapsulated; handled by the normal path
    }
    let data = &after[start..];
    let take = (len as usize).min(data.len());
    if take == 0 {
        return None;
    }
    Some(data[..take].to_vec())
}

// ---------------------------------------------------------------------------------------------
// Attribute helpers (never fail; return None when missing or malformed)
// ---------------------------------------------------------------------------------------------

pub(crate) fn get_str(obj: &InMemDicomObject, tag: Tag) -> Option<String> {
    let e = obj.element_opt(tag).ok().flatten()?;
    let s = e.to_str().ok()?;
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn get_f64s(obj: &InMemDicomObject, tag: Tag) -> Vec<f64> {
    let Some(e) = obj.element_opt(tag).ok().flatten() else {
        return vec![];
    };
    if let Ok(v) = e.to_multi_float64() {
        return v.into_iter().filter(|x| x.is_finite()).collect();
    }
    // Some writers put odd separators or spaces in DS values; parse leniently.
    e.to_str()
        .map(|s| {
            s.split(['\\', ',', ' '])
                .filter_map(|p| p.trim().trim_matches('\0').parse::<f64>().ok())
                .filter(|x| x.is_finite())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn get_f64(obj: &InMemDicomObject, tag: Tag) -> Option<f64> {
    get_f64s(obj, tag).into_iter().next()
}

/// Diffusion b-value: (0018,9087), else GE (0043,1039) first value (newer GE software adds
/// 10^9), Siemens (0019,100C), Philips (2001,1003).
fn b_value(o: &InMemDicomObject) -> Option<f64> {
    let ok = |v: f64| (v.is_finite() && (0.0..=20_000.0).contains(&v)).then_some(v);
    if let Some(v) = get_f64(o, tags::DIFFUSION_B_VALUE).and_then(ok) {
        return Some(v);
    }
    if let Some(v) = get_f64(o, Tag(0x0043, 0x1039)) {
        let v = if v >= 1e9 { v - 1e9 } else if v >= 1e5 { v % 1e5 } else { v };
        if let Some(v) = ok(v) {
            return Some(v);
        }
    }
    get_f64(o, Tag(0x0019, 0x100C)).and_then(ok).or_else(|| get_f64(o, Tag(0x2001, 0x1003)).and_then(ok))
}

pub(crate) fn get_int(obj: &InMemDicomObject, tag: Tag) -> Option<i64> {
    let e = obj.element_opt(tag).ok().flatten()?;
    if let Ok(v) = e.to_int::<i64>() {
        return Some(v);
    }
    get_f64(obj, tag).map(|f| f.round() as i64)
}

fn person_name(s: &str) -> String {
    // "Family^Given^Middle^Prefix^Suffix=Ideographic=Phonetic" -> readable
    let groups: Vec<&str> = s.split('=').collect();
    let pick = groups
        .iter()
        .rev()
        .find(|g| !g.trim().is_empty() && g.chars().any(|c| !c.is_ascii()))
        .or_else(|| groups.first())
        .copied()
        .unwrap_or("");
    let parts: Vec<&str> = pick.split('^').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    parts.join(" ")
}

pub fn read_header(path: &Path) -> LoadResult<Header> {
    if crate::nifti::is_nifti(path) {
        return crate::nifti::header(path);
    }
    let (obj, notes) = open_any(path, false)?;
    let ts = obj.meta().transfer_syntax().trim_end_matches(['\0', ' ']).to_string();
    let o: &InMemDicomObject = &obj;
    let rows = get_int(o, tags::ROWS).unwrap_or(0).max(0) as u32;
    let cols = get_int(o, tags::COLUMNS).unwrap_or(0).max(0) as u32;
    let sop_class = get_str(o, tags::SOP_CLASS_UID).unwrap_or_default();
    let is_dir = obj.meta().media_storage_sop_class_uid().starts_with("1.2.840.10008.1.3.10");
    if is_dir {
        return Err("DICOMDIR(목록) 파일입니다. 영상은 같은 폴더의 다른 파일에 있습니다.".into());
    }
    let mut notes = notes;
    // an ECG waveform has no pixels: it is drawn on ECG paper when shown (ecg.rs)
    let ecg = crate::ecg::is_waveform(o, rows).then(|| crate::ecg::read(o));
    let (rows, cols) = match &ecg {
        Some(Ok(e)) => {
            let (w, h) = crate::ecg::size(e);
            (h, w)
        }
        Some(Err(e)) => {
            notes.push(format!("심전도 파형을 읽지 못했습니다: {e}"));
            (rows, cols)
        }
        None => (rows, cols),
    };
    let has_pixels = rows > 0 && cols > 0;
    if !has_pixels {
        let kind = if ecg.is_some() {
            "심전도 파형"
        } else if sop_class.starts_with("1.2.840.10008.5.1.4.1.1.88") {
            "판독 보고서(SR)"
        } else if sop_class.starts_with("1.2.840.10008.5.1.4.1.1.11") {
            "표시 상태(Presentation State)"
        } else {
            "영상 없는 DICOM 객체"
        };
        notes.push(format!("{kind}입니다 - 표시할 영상이 없습니다."));
    }
    Ok(Header {
        path: path.to_path_buf(),
        patient_name: get_str(o, tags::PATIENT_NAME).map(|s| person_name(&s)).unwrap_or_default(),
        patient_id: get_str(o, tags::PATIENT_ID).unwrap_or_default(),
        birth_date: get_str(o, tags::PATIENT_BIRTH_DATE).unwrap_or_default(),
        sex: get_str(o, tags::PATIENT_SEX).unwrap_or_default(),
        study_uid: get_str(o, tags::STUDY_INSTANCE_UID).unwrap_or_default(),
        study_date: get_str(o, tags::STUDY_DATE).unwrap_or_default(),
        study_time: get_str(o, tags::STUDY_TIME).unwrap_or_default(),
        study_desc: get_str(o, tags::STUDY_DESCRIPTION).unwrap_or_default(),
        institution: get_str(o, tags::INSTITUTION_NAME).map(|s| s.trim().to_string()).unwrap_or_default(),
        modality: get_str(o, tags::MODALITY).unwrap_or_default(),
        series_uid: get_str(o, tags::SERIES_INSTANCE_UID).unwrap_or_default(),
        series_number: get_int(o, tags::SERIES_NUMBER),
        series_desc: get_str(o, tags::SERIES_DESCRIPTION)
            .or_else(|| match &ecg {
                Some(Ok(e)) => Some(e.describe()),
                _ => None,
            })
            .unwrap_or_default(),
        instance_number: get_int(o, tags::INSTANCE_NUMBER),
        slice_location: get_f64(o, tags::SLICE_LOCATION)
            .or_else(|| get_f64s(o, tags::IMAGE_POSITION_PATIENT).get(2).copied()),
        frames: if has_pixels {
            get_int(o, tags::NUMBER_OF_FRAMES).unwrap_or(1).clamp(1, 100_000) as u32
        } else {
            0
        },
        geoms: if has_pixels { read_geoms(o, rows, cols) } else { vec![] },
        frame_of_ref: get_str(o, tags::FRAME_OF_REFERENCE_UID).unwrap_or_default(),
        image_type: get_str(o, tags::IMAGE_TYPE).unwrap_or_default(),
        body_part: get_str(o, tags::BODY_PART_EXAMINED).unwrap_or_default(),
        rwv_unit: rwv_unit(o),
        manufacturer: get_str(o, tags::MANUFACTURER).unwrap_or_default(),
        field_strength: get_f64(o, tags::MAGNETIC_FIELD_STRENGTH),
        echo_time: get_f64(o, tags::ECHO_TIME),
        b_value: b_value(o),
        rows,
        cols,
        transfer_syntax: ts,
        notes,
    })
}

// ---------------------------------------------------------------------------------------------
// Image plane geometry (for cross-reference lines and position sync)
// ---------------------------------------------------------------------------------------------

/// Where an image lies in patient space: Image Position (0020,0032), Image Orientation
/// (0020,0037) and Pixel Spacing (0028,0030).
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    pub ipp: [f64; 3],
    /// direction of increasing column index (along a row)
    pub row: [f64; 3],
    /// direction of increasing row index (down a column)
    pub col: [f64; 3],
    /// distance between rows (vertical pixel size), mm
    pub row_sp: f64,
    /// distance between columns (horizontal pixel size), mm
    pub col_sp: f64,
    pub rows: u32,
    pub cols: u32,
}

pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = dot(a, a).sqrt();
    (l > 1e-9).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

impl Geom {
    pub fn normal(&self) -> [f64; 3] {
        normalize(cross(self.row, self.col)).unwrap_or([0.0, 0.0, 1.0])
    }
    /// Pixel position (x = column, y = row, pixel centres at integers) -> patient space.
    pub fn to_patient(&self, x: f64, y: f64) -> [f64; 3] {
        let mut p = self.ipp;
        for k in 0..3 {
            p[k] += self.row[k] * x * self.col_sp + self.col[k] * y * self.row_sp;
        }
        p
    }
    pub fn to_pixel(&self, p: [f64; 3]) -> (f64, f64) {
        let d = [p[0] - self.ipp[0], p[1] - self.ipp[1], p[2] - self.ipp[2]];
        (dot(d, self.row) / self.col_sp, dot(d, self.col) / self.row_sp)
    }
    /// Signed position of this plane along `n`.
    pub fn position_along(&self, n: [f64; 3]) -> f64 {
        dot(self.to_patient((self.cols as f64 - 1.0) / 2.0, (self.rows as f64 - 1.0) / 2.0), n)
    }
    pub fn parallel_to(&self, other: &Geom) -> bool {
        dot(self.normal(), other.normal()).abs() > 0.95
    }
    /// Where the plane of `other` cuts this image: a segment in this image's pixel coordinates.
    pub fn intersect(&self, other: &Geom) -> Option<((f64, f64), (f64, f64))> {
        if self.parallel_to(other) {
            return None;
        }
        let n = other.normal();
        let d0 = dot(other.ipp, n);
        let (w, h) = (self.cols as f64 - 0.5, self.rows as f64 - 0.5);
        let corners = [(-0.5, -0.5), (w, -0.5), (w, h), (-0.5, h)];
        let dist: Vec<f64> = corners.iter().map(|&(x, y)| dot(self.to_patient(x, y), n) - d0).collect();
        let mut pts = Vec::new();
        for i in 0..4 {
            let j = (i + 1) % 4;
            let (a, b) = (dist[i], dist[j]);
            if (a <= 0.0 && b > 0.0) || (a > 0.0 && b <= 0.0) {
                let t = a / (a - b);
                let (x0, y0) = corners[i];
                let (x1, y1) = corners[j];
                pts.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
            }
        }
        if pts.len() >= 2 {
            Some((pts[0], pts[1]))
        } else {
            None
        }
    }
}

/// Units of the Real World Value Mapping (top level, or the shared functional groups of an
/// enhanced multi-frame image), as "code value|code meaning".
fn rwv_unit(o: &InMemDicomObject) -> String {
    let from = |x: &InMemDicomObject| -> Option<String> {
        let m = first_item(x, Tag(0x0040, 0x9096))?;
        let u = first_item(m, Tag(0x0040, 0x08EA))?;
        Some(format!("{}|{}", get_str(u, Tag(0x0008, 0x0100)).unwrap_or_default(), get_str(u, Tag(0x0008, 0x0104)).unwrap_or_default()))
    };
    from(o)
        .or_else(|| first_item(o, Tag(0x5200, 0x9229)).and_then(from))
        .or_else(|| first_item(o, Tag(0x5200, 0x9230)).and_then(from))
        .unwrap_or_default()
}

pub(crate) fn first_item(o: &InMemDicomObject, seq: Tag) -> Option<&InMemDicomObject> {
    o.element_opt(seq).ok().flatten()?.value().items()?.first()
}

fn geom_parts(o: &InMemDicomObject) -> (Option<[f64; 3]>, Option<([f64; 3], [f64; 3])>, Option<(f64, f64)>) {
    let ipp = get_f64s(o, tags::IMAGE_POSITION_PATIENT);
    let iop = get_f64s(o, tags::IMAGE_ORIENTATION_PATIENT);
    let ps = get_f64s(o, tags::PIXEL_SPACING);
    let ipp = (ipp.len() >= 3).then(|| [ipp[0], ipp[1], ipp[2]]);
    let iop = if iop.len() >= 6 {
        match (normalize([iop[0], iop[1], iop[2]]), normalize([iop[3], iop[4], iop[5]])) {
            (Some(r), Some(c)) => Some((r, c)),
            _ => None,
        }
    } else {
        None
    };
    let ps = (ps.len() >= 2 && ps[0] > 0.0 && ps[1] > 0.0).then(|| (ps[0], ps[1]));
    (ipp, iop, ps)
}

/// One geometry for a single-frame image, or one per frame for an enhanced multi-frame image.
fn read_geoms(o: &InMemDicomObject, rows: u32, cols: u32) -> Vec<Geom> {
    let make = |ipp: Option<[f64; 3]>, iop: Option<([f64; 3], [f64; 3])>, ps: Option<(f64, f64)>| -> Option<Geom> {
        let (row, col) = iop?;
        let (row_sp, col_sp) = ps.unwrap_or((1.0, 1.0));
        Some(Geom { ipp: ipp?, row, col, row_sp, col_sp, rows, cols })
    };
    let (ipp, iop, ps) = geom_parts(o);
    // enhanced multi-frame: shared (5200,9229) and per-frame (5200,9230) functional groups
    let shared = first_item(o, Tag(0x5200, 0x9229));
    let sh_iop = shared.and_then(|s| first_item(s, Tag(0x0020, 0x9116))).and_then(|x| geom_parts(x).1);
    let sh_ps = shared.and_then(|s| first_item(s, Tag(0x0028, 0x9110))).and_then(|x| geom_parts(x).2);
    if let Some(items) = o.element_opt(Tag(0x5200, 0x9230)).ok().flatten().and_then(|e| e.value().items()) {
        let v: Vec<Geom> = items
            .iter()
            .filter_map(|it| {
                let p = first_item(it, Tag(0x0020, 0x9113)).and_then(|x| geom_parts(x).0);
                let r = first_item(it, Tag(0x0020, 0x9116)).and_then(|x| geom_parts(x).1).or(sh_iop).or(iop);
                let s = first_item(it, Tag(0x0028, 0x9110)).and_then(|x| geom_parts(x).2).or(sh_ps).or(ps);
                make(p.or(ipp), r, s)
            })
            .collect();
        if !v.is_empty() {
            return v;
        }
    }
    make(ipp, iop.or(sh_iop), ps.or(sh_ps)).into_iter().collect()
}

// ---------------------------------------------------------------------------------------------
// Tag list
// ---------------------------------------------------------------------------------------------

fn tag_rows(obj: &InMemDicomObject, depth: usize, out: &mut Vec<TagRow>) {
    for e in obj.iter() {
        if out.len() > 5000 {
            return;
        }
        let tag = e.tag();
        let name = StandardDataDictionary
            .by_tag(tag)
            .map(|d| d.alias.to_string())
            .unwrap_or_else(|| if tag.group() % 2 == 1 { "(사설 태그)".into() } else { "".into() });
        let value = match e.value() {
            DicomValue::Primitive(p) => {
                if tag == tags::PIXEL_DATA {
                    format!("<영상 데이터 {} 바이트>", p.calculate_byte_len())
                } else if matches!(e.vr(), VR::OB | VR::OW | VR::UN | VR::OF | VR::OD | VR::OL) {
                    format!("<이진 데이터 {} 바이트>", p.calculate_byte_len())
                } else {
                    let s = p.to_str();
                    let s: String = s.chars().filter(|c| !c.is_control()).take(200).collect();
                    s
                }
            }
            DicomValue::Sequence(seq) => format!("<시퀀스 {} 항목>", seq.items().len()),
            DicomValue::PixelSequence(ps) => format!("<압축 영상 조각 {}개>", ps.fragments().len()),
        };
        out.push(TagRow {
            depth,
            tag: format!("({:04X},{:04X})", tag.group(), tag.element()),
            vr: e.vr().to_string().to_string(),
            name,
            value,
        });
        if let DicomValue::Sequence(seq) = e.value() {
            if depth < 4 {
                for (i, item) in seq.items().iter().enumerate().take(50) {
                    out.push(TagRow {
                        depth: depth + 1,
                        tag: format!("항목 {}", i + 1),
                        vr: String::new(),
                        name: String::new(),
                        value: String::new(),
                    });
                    tag_rows(item, depth + 2, out);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Pixel decoding
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Params {
    rows: u32,
    cols: u32,
    frames: u32,
    spp: u16,
    bits_alloc: u16,
    bits_stored: u16,
    high_bit: u16,
    signed: bool,
    photometric: String,
    planar: u16,
    slope: f64,
    intercept: f64,
}

fn read_params(o: &InMemDicomObject, pixel_len: Option<usize>, notes: &mut Vec<String>) -> LoadResult<Params> {
    let rows = get_int(o, tags::ROWS).unwrap_or(0);
    let cols = get_int(o, tags::COLUMNS).unwrap_or(0);
    if rows <= 0 || cols <= 0 {
        return Err("영상 크기(Rows/Columns) 정보가 없습니다 - 영상이 들어있지 않은 DICOM 파일입니다.".into());
    }
    if rows > 65535 || cols > 65535 {
        return Err(format!("영상 크기가 비정상입니다 ({cols} x {rows})."));
    }
    let (rows, cols) = (rows as u32, cols as u32);
    let mut spp = get_int(o, tags::SAMPLES_PER_PIXEL).unwrap_or(0).clamp(0, 4) as u16;
    let mut photometric = get_str(o, tags::PHOTOMETRIC_INTERPRETATION)
        .unwrap_or_default()
        .to_uppercase()
        .replace(' ', "");
    if spp == 0 {
        spp = if photometric.starts_with("RGB") || photometric.starts_with("YBR") { 3 } else { 1 };
        notes.push("Samples per Pixel 값이 없어 추정했습니다.".into());
    }
    if photometric.is_empty() {
        photometric = if spp == 3 { "RGB".into() } else { "MONOCHROME2".into() };
        notes.push(format!("Photometric Interpretation 값이 없어 {photometric}로 가정했습니다."));
    }
    let frames = get_int(o, tags::NUMBER_OF_FRAMES).unwrap_or(1).clamp(1, 100_000) as u32;
    let mut bits_alloc = get_int(o, tags::BITS_ALLOCATED).unwrap_or(0) as u16;
    if !matches!(bits_alloc, 1 | 8 | 16 | 32) {
        let px = rows as usize * cols as usize * spp as usize * frames as usize;
        let guess = match pixel_len {
            Some(len) if px > 0 && len >= px * 4 => 32,
            Some(len) if px > 0 && len >= px * 2 => 16,
            Some(len) if px > 0 && len >= px => 8,
            _ => 16,
        };
        notes.push(format!(
            "Bits Allocated 값({bits_alloc})이 비정상이어서 {guess}로 추정했습니다."
        ));
        bits_alloc = guess;
    }
    let mut bits_stored = get_int(o, tags::BITS_STORED).unwrap_or(bits_alloc as i64) as u16;
    if bits_stored == 0 || bits_stored > bits_alloc {
        bits_stored = bits_alloc;
    }
    let mut high_bit = get_int(o, tags::HIGH_BIT).unwrap_or(bits_stored as i64 - 1) as u16;
    if high_bit >= bits_alloc || high_bit + 1 < bits_stored {
        high_bit = bits_stored - 1;
    }
    let signed = get_int(o, tags::PIXEL_REPRESENTATION).unwrap_or(0) == 1;
    let planar = get_int(o, tags::PLANAR_CONFIGURATION).unwrap_or(0).clamp(0, 1) as u16;
    let mut slope = get_f64(o, tags::RESCALE_SLOPE).unwrap_or(1.0);
    if slope == 0.0 || !slope.is_finite() {
        slope = 1.0;
    }
    let intercept = get_f64(o, tags::RESCALE_INTERCEPT).unwrap_or(0.0);
    Ok(Params {
        rows,
        cols,
        frames,
        spp,
        bits_alloc,
        bits_stored,
        high_bit,
        signed,
        photometric,
        planar,
        slope,
        intercept,
    })
}

/// Decode a whole file.
pub fn decode_file(path: &Path) -> LoadResult<Image> {
    if crate::nifti::is_nifti(path) {
        return crate::nifti::image(path);
    }
    let res = catch_unwind(AssertUnwindSafe(|| decode_file_inner(path)));
    match res {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("영상 해석 중 내부 오류가 발생했지만 프로그램은 계속 동작합니다. ({msg})"))
        }
    }
}

fn decode_file_inner(path: &Path) -> LoadResult<Image> {
    let (obj, mut notes) = open_any(path, true)?;
    let ts_uid = obj.meta().transfer_syntax().trim_end_matches(['\0', ' ']).to_string();
    let o: &InMemDicomObject = &obj;

    let mut tags_out = Vec::new();
    tag_rows(o, 0, &mut tags_out);

    if crate::ecg::is_waveform(o, get_int(o, tags::ROWS).unwrap_or(0).max(0) as u32) {
        let e = crate::ecg::read(o)?;
        let (w, h, rgb) = crate::ecg::render(&e);
        // (the paper itself says 25 mm/s, 10 mm/mV, Hz and seconds: a note only when cut short)
        if e.seconds() > 10.5 {
            notes.push(format!("{} 기록 {:.0}초 중 처음 10초만 그렸습니다 ({:.0} Hz).", e.describe(), e.seconds(), e.fs));
        }
        let bytes = rgb.len();
        return Ok(Image {
            frames: vec![Frame { width: w, height: h, pixels: Pixels::Rgb(rgb), min: 0.0, max: 255.0, partial: false }],
            monochrome1: false,
            is_color: true,
            window: None,
            window_explanations: vec![],
            pixel_spacing: None,
            slice_thickness: None,
            slice_location: None,
            photometric: "RGB".into(),
            bits_stored: 8,
            transfer_syntax: ts_uid,
            notes,
            tags: tags_out,
            approx_bytes: bytes,
        });
    }

    let pixel_elem = o
        .element_opt(tags::PIXEL_DATA)
        .ok()
        .flatten()
        .or_else(|| o.element_opt(Tag(0x7FE0, 0x0008)).ok().flatten())
        .or_else(|| o.element_opt(Tag(0x7FE0, 0x0009)).ok().flatten());
    let Some(pixel_elem) = pixel_elem else {
        let has_size = get_int(o, tags::ROWS).unwrap_or(0) > 0;
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        return Err(if has_size {
            format!(
                "영상 정보는 있지만 영상 데이터 부분이 없습니다. 파일이 잘린 것 같습니다({len} 바이트). 원본 서버에서 다시 받아 보세요."
            )
        } else {
            "영상 데이터(Pixel Data)가 없는 파일입니다 - 보고서나 설정 정보만 담긴 DICOM일 수 있습니다.".into()
        });
    };

    let native_len = match pixel_elem.value() {
        DicomValue::Primitive(p) => Some(p.calculate_byte_len()),
        _ => None,
    };
    let mut p = read_params(o, native_len, &mut notes)?;

    let mut frames: Vec<Frame> = Vec::new();
    match pixel_elem.value() {
        DicomValue::Primitive(prim) => {
            let bytes: Cow<[u8]> = prim.to_bytes();
            // float pixel data
            if pixel_elem.tag() != tags::PIXEL_DATA {
                notes.push("부동소수점 영상 데이터입니다.".into());
                let floats: Vec<f32> = if pixel_elem.tag() == Tag(0x7FE0, 0x0009) {
                    bytes.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap()) as f32).collect()
                } else {
                    bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
                };
                let n = (p.rows * p.cols) as usize;
                for fi in 0..p.frames as usize {
                    let start = fi * n;
                    if start >= floats.len() {
                        break;
                    }
                    let mut v: Vec<f32> = floats[start..(start + n).min(floats.len())].to_vec();
                    v.resize(n, 0.0);
                    frames.push(mono_frame(p.cols, p.rows, v));
                }
            } else {
                decode_native(&bytes, &mut p, &mut notes, &mut frames)?;
            }
        }
        DicomValue::PixelSequence(seq) => {
            decode_encapsulated(&obj, &ts_uid, seq.fragments(), seq.offset_table(), &mut p, &mut notes, &mut frames)?;
        }
        DicomValue::Sequence(_) => {
            return Err("영상 데이터 형식이 잘못되었습니다(시퀀스로 기록됨).".into());
        }
    }
    if frames.is_empty() {
        return Err("영상 프레임을 하나도 읽지 못했습니다.".into());
    }
    if p.photometric.starts_with("PALETTE") {
        apply_palette(o, &mut frames, &mut notes);
    }
    if frames.iter().any(|f| f.partial) {
        notes.push("압축 영상의 끝부분이 잘려 있어, 받은 부분까지만 표시합니다 (아래쪽이 비어 보일 수 있음).".into());
    }

    let centers = get_f64s(o, tags::WINDOW_CENTER);
    let widths = get_f64s(o, tags::WINDOW_WIDTH);
    let expl: Vec<String> = get_str(o, tags::WINDOW_CENTER_WIDTH_EXPLANATION)
        .map(|s| s.split('\\').map(|x| x.trim().to_string()).collect())
        .unwrap_or_default();
    let mut window_explanations = Vec::new();
    for (i, (c, w)) in centers.iter().zip(widths.iter()).enumerate() {
        if *w > 0.0 {
            window_explanations.push((*c, *w, expl.get(i).cloned().unwrap_or_default()));
        }
    }
    let window = window_explanations.first().map(|(c, w, _)| (*c, *w));
    let ps = get_f64s(o, tags::PIXEL_SPACING);
    let ps = if ps.len() >= 2 && ps[0] > 0.0 && ps[1] > 0.0 {
        Some((ps[0], ps[1]))
    } else {
        let ips = get_f64s(o, tags::IMAGER_PIXEL_SPACING);
        if ips.len() >= 2 && ips[0] > 0.0 && ips[1] > 0.0 {
            Some((ips[0], ips[1]))
        } else {
            None
        }
    };
    let approx_bytes = frames
        .iter()
        .map(|f| match &f.pixels {
            Pixels::Mono(v) => v.len() * 4,
            Pixels::Rgb(v) => v.len(),
        })
        .sum();
    let is_color = frames.iter().any(|f| matches!(f.pixels, Pixels::Rgb(_)));
    Ok(Image {
        frames,
        monochrome1: p.photometric == "MONOCHROME1",
        is_color,
        window,
        window_explanations,
        pixel_spacing: ps,
        slice_thickness: get_f64(o, tags::SLICE_THICKNESS),
        slice_location: get_f64(o, tags::SLICE_LOCATION),
        photometric: p.photometric.clone(),
        bits_stored: p.bits_stored,
        transfer_syntax: ts_uid,
        notes,
        tags: tags_out,
        approx_bytes,
    })
}

fn mono_frame(w: u32, h: u32, v: Vec<f32>) -> Frame {
    let (mut min, mut max) = (f32::MAX, f32::MIN);
    for &x in &v {
        if x.is_finite() {
            min = min.min(x);
            max = max.max(x);
        }
    }
    if min > max {
        min = 0.0;
        max = 1.0;
    }
    Frame { width: w, height: h, pixels: Pixels::Mono(v), min, max, partial: false }
}

fn frame_bytes(p: &Params) -> usize {
    let px = p.rows as usize * p.cols as usize * p.spp as usize;
    if p.bits_alloc == 1 {
        px.div_ceil(8)
    } else if p.photometric == "YBR_FULL_422" && p.spp == 3 && p.bits_alloc == 8 {
        p.rows as usize * p.cols as usize * 2
    } else {
        px * (p.bits_alloc as usize / 8)
    }
}

fn decode_native(bytes: &[u8], p: &mut Params, notes: &mut Vec<String>, frames: &mut Vec<Frame>) -> LoadResult<()> {
    let fsize = frame_bytes(p);
    if fsize == 0 {
        return Err("영상 크기 계산이 0입니다.".into());
    }
    let available = bytes.len() / fsize;
    let mut nframes = p.frames as usize;
    if available < nframes {
        let partial = bytes.len() % fsize != 0;
        if available == 0 {
            notes.push(format!(
                "영상 데이터가 예상보다 짧습니다({} / {} 바이트). 빈 부분은 검게 표시합니다.",
                bytes.len(),
                fsize
            ));
            nframes = 1;
        } else {
            notes.push(format!(
                "프레임 수({})보다 데이터가 적어 {}개 프레임만 표시합니다.",
                p.frames,
                available + partial as usize
            ));
            nframes = available + partial as usize;
        }
    }
    for fi in 0..nframes {
        let start = fi * fsize;
        let end = (start + fsize).min(bytes.len());
        let mut chunk: Cow<[u8]> = Cow::Borrowed(if start < bytes.len() { &bytes[start..end] } else { &[] });
        if chunk.len() < fsize {
            let mut v = chunk.into_owned();
            v.resize(fsize, 0);
            chunk = Cow::Owned(v);
        }
        frames.push(convert_frame(&chunk, p)?);
    }
    p.frames = nframes as u32;
    Ok(())
}

/// Turn one frame's raw sample bytes (little endian, native layout) into a displayable frame.
fn convert_frame(data: &[u8], p: &Params) -> LoadResult<Frame> {
    let (w, h) = (p.cols, p.rows);
    let n = w as usize * h as usize;
    let photo = p.photometric.as_str();

    if p.spp >= 3 {
        let mut rgb = vec![0u8; n * 3];
        let bps = (p.bits_alloc as usize / 8).max(1);
        let sample = |i: usize| -> u8 {
            if bps == 1 {
                *data.get(i).unwrap_or(&0)
            } else {
                let lo = *data.get(i * bps).unwrap_or(&0) as u16;
                let hi = *data.get(i * bps + 1).unwrap_or(&0) as u16;
                let v = lo | (hi << 8);
                let shift = p.bits_stored.saturating_sub(8);
                (v >> shift).min(255) as u8
            }
        };
        if photo == "YBR_FULL_422" && bps == 1 && data.len() >= n * 2 {
            // native 4:2:2: Y1 Y2 Cb Cr for every two pixels
            for pair in 0..n / 2 {
                let b = pair * 4;
                let (y1, y2, cb, cr) = (data[b], data[b + 1], data[b + 2], data[b + 3]);
                for (k, y) in [y1, y2].into_iter().enumerate() {
                    let (r, g, bl) = ybr_to_rgb(y, cb, cr);
                    let o = (pair * 2 + k) * 3;
                    rgb[o] = r;
                    rgb[o + 1] = g;
                    rgb[o + 2] = bl;
                }
            }
        } else {
            for i in 0..n {
                let (a, b, c) = if p.planar == 1 {
                    (sample(i), sample(n + i), sample(2 * n + i))
                } else {
                    (sample(i * p.spp as usize), sample(i * p.spp as usize + 1), sample(i * p.spp as usize + 2))
                };
                let (r, g, bl) = if photo.starts_with("YBR_FULL") {
                    ybr_to_rgb(a, b, c)
                } else {
                    (a, b, c)
                };
                rgb[i * 3] = r;
                rgb[i * 3 + 1] = g;
                rgb[i * 3 + 2] = bl;
            }
        }
        return Ok(Frame { width: w, height: h, pixels: Pixels::Rgb(rgb), min: 0.0, max: 255.0, partial: false });
    }

    // grey
    let mut out = Vec::with_capacity(n);
    let shift = (p.high_bit + 1).saturating_sub(p.bits_stored) as u32;
    let mask: u64 = if p.bits_stored >= 32 { u32::MAX as u64 } else { (1u64 << p.bits_stored) - 1 };
    let sign_bit: u64 = 1u64 << (p.bits_stored.max(1) - 1);
    for i in 0..n {
        let raw: u64 = match p.bits_alloc {
            1 => ((data.get(i / 8).copied().unwrap_or(0) >> (i % 8)) & 1) as u64,
            8 => data.get(i).copied().unwrap_or(0) as u64,
            16 => {
                let b = i * 2;
                (data.get(b).copied().unwrap_or(0) as u64) | ((data.get(b + 1).copied().unwrap_or(0) as u64) << 8)
            }
            _ => {
                let b = i * 4;
                let mut v = 0u64;
                for k in 0..4 {
                    v |= (data.get(b + k).copied().unwrap_or(0) as u64) << (8 * k);
                }
                v
            }
        };
        let v = if p.bits_alloc == 1 { raw } else { (raw >> shift) & mask };
        let sv: i64 = if p.signed && p.bits_alloc != 1 && (v & sign_bit) != 0 {
            v as i64 - (1i64 << p.bits_stored)
        } else {
            v as i64
        };
        out.push((sv as f64 * p.slope + p.intercept) as f32);
    }
    Ok(mono_frame(w, h, out))
}

/// PALETTE COLOR: map stored values through the red / green / blue lookup tables.
fn apply_palette(o: &InMemDicomObject, frames: &mut [Frame], notes: &mut Vec<String>) {
    let read_lut = |desc_tag: Tag, data_tag: Tag| -> Option<(i64, i64, Vec<u16>)> {
        let d = get_f64s(o, desc_tag);
        if d.len() < 3 {
            return None;
        }
        let entries = if d[0] <= 0.0 { 65536 } else { d[0] as i64 };
        let first = d[1] as i64;
        let bits = d[2] as i64;
        let e = o.element_opt(data_tag).ok().flatten()?;
        let bytes = e.to_bytes().ok()?;
        let vals: Vec<u16> = if bytes.len() as i64 == entries {
            bytes.iter().map(|b| *b as u16).collect()
        } else {
            bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
        };
        let vals = if bits > 8 {
            vals.into_iter().map(|v| v >> 8).collect()
        } else {
            vals.into_iter().map(|v| if v > 255 { v >> 8 } else { v }).collect()
        };
        Some((entries, first, vals))
    };
    let (Some(r), Some(g), Some(b)) = (
        read_lut(Tag(0x0028, 0x1101), Tag(0x0028, 0x1201)),
        read_lut(Tag(0x0028, 0x1102), Tag(0x0028, 0x1202)),
        read_lut(Tag(0x0028, 0x1103), Tag(0x0028, 0x1203)),
    ) else {
        notes.push("팔레트 컬러 영상인데 색상표가 없어 흑백으로 표시합니다.".into());
        return;
    };
    let look = |lut: &(i64, i64, Vec<u16>), v: f32| -> u8 {
        let idx = (v as i64 - lut.1).clamp(0, lut.2.len().max(1) as i64 - 1) as usize;
        lut.2.get(idx).copied().unwrap_or(0).min(255) as u8
    };
    for f in frames.iter_mut() {
        if let Pixels::Mono(v) = &f.pixels {
            let mut rgb = Vec::with_capacity(v.len() * 3);
            for &x in v {
                rgb.extend_from_slice(&[look(&r, x), look(&g, x), look(&b, x)]);
            }
            f.pixels = Pixels::Rgb(rgb);
            f.min = 0.0;
            f.max = 255.0;
        }
    }
}

fn ybr_to_rgb(y: u8, cb: u8, cr: u8) -> (u8, u8, u8) {
    let y = y as f32;
    let cb = cb as f32 - 128.0;
    let cr = cr as f32 - 128.0;
    let r = y + 1.402 * cr;
    let g = y - 0.344_136 * cb - 0.714_136 * cr;
    let b = y + 1.772 * cb;
    (r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8)
}

/// Group encapsulated fragments into frames.
fn group_fragments<'a>(frags: &'a [Vec<u8>], offsets: &[u32], frames: u32) -> Vec<Vec<&'a [u8]>> {
    let nonempty: Vec<&[u8]> = frags.iter().map(|f| f.as_slice()).collect();
    if frames <= 1 {
        return vec![nonempty];
    }
    if nonempty.len() == frames as usize {
        return nonempty.into_iter().map(|f| vec![f]).collect();
    }
    if offsets.len() == frames as usize && offsets.first() == Some(&0) {
        // offsets count each fragment as 8 bytes of item header + its length
        let mut starts = Vec::with_capacity(nonempty.len());
        let mut pos = 0u64;
        for f in &nonempty {
            starts.push(pos);
            pos += 8 + f.len() as u64;
        }
        let mut out: Vec<Vec<&[u8]>> = vec![Vec::new(); frames as usize];
        let mut ok = true;
        for (i, s) in starts.iter().enumerate() {
            let fi = offsets.iter().rposition(|&o| o as u64 <= *s).unwrap_or(0);
            if fi >= out.len() {
                ok = false;
                break;
            }
            out[fi].push(nonempty[i]);
        }
        if ok && out.iter().all(|g| !g.is_empty()) {
            return out;
        }
    }
    // Split at fragments that start a new codestream (JPEG SOI or JPEG 2000 SOC).
    let mut out: Vec<Vec<&[u8]>> = Vec::new();
    for f in nonempty {
        let starts_stream = f.len() >= 2 && ((f[0] == 0xFF && f[1] == 0xD8) || (f[0] == 0xFF && f[1] == 0x4F));
        if starts_stream || out.is_empty() {
            out.push(vec![f]);
        } else {
            out.last_mut().unwrap().push(f);
        }
    }
    out
}

fn decode_encapsulated(
    obj: &DefaultDicomObject,
    ts_uid: &str,
    frags: &[Vec<u8>],
    offsets: &[u32],
    p: &mut Params,
    notes: &mut Vec<String>,
    frames_out: &mut Vec<Frame>,
) -> LoadResult<()> {
    // Look at the data itself too: a file whose header names the wrong transfer syntax (or has
    // no header at all) still starts its fragments with the codec's own marker.
    let first = frags.iter().find(|f| !f.is_empty()).map(|f| f.as_slice()).unwrap_or(&[]);
    let sniff_jpeg = first.len() > 3 && first[0] == 0xFF && first[1] == 0xD8 && first[2] == 0xFF && first[3] != 0xF7;
    let sniff_jls = first.len() > 3 && first[0] == 0xFF && first[1] == 0xD8 && first[2] == 0xFF && first[3] == 0xF7;
    let is_jpeg = matches!(
        ts_uid,
        "1.2.840.10008.1.2.4.50" | "1.2.840.10008.1.2.4.51" | "1.2.840.10008.1.2.4.57" | "1.2.840.10008.1.2.4.70"
    ) || sniff_jpeg;
    let is_rle = ts_uid == "1.2.840.10008.1.2.5"
        || (!sniff_jpeg && first.len() >= 64 && u32::from_le_bytes([first[0], first[1], first[2], first[3]]) as usize == p.spp as usize * (p.bits_alloc as usize / 8).max(1) && first[4..8] == [64, 0, 0, 0]);
    let is_jls = ts_uid.starts_with("1.2.840.10008.1.2.4.8") || sniff_jls;
    let declared_encapsulated = !matches!(
        ts_uid,
        "1.2.840.10008.1.2" | "1.2.840.10008.1.2.1" | "1.2.840.10008.1.2.2" | "1.2.840.10008.1.2.1.99"
    );
    if !declared_encapsulated && (is_jpeg || is_rle || is_jls) {
        notes.push(format!(
            "파일 머리에는 '{}'로 적혀 있지만 실제 영상은 압축되어 있어 내용에 맞춰 읽었습니다.",
            ts_name(ts_uid)
        ));
    }
    let groups = group_fragments(frags, offsets, p.frames);
    if groups.len() < p.frames as usize {
        notes.push(format!(
            "압축 영상 조각이 프레임 수({})보다 적어 {}개만 표시합니다.",
            p.frames,
            groups.len()
        ));
    }
    let nframes = groups.len().min(p.frames.max(1) as usize).max(1);
    let mut last_err = String::new();
    let mut used_library = 0usize;
    let mut used_own = 0usize;
    for fi in 0..nframes {
        // 1) our own decoders for JPEG / RLE (handle odd files the library refuses)
        let own: Option<LoadResult<Frame>> = if is_jpeg {
            let data: Vec<u8> = groups.get(fi).map(|g| g.concat()).unwrap_or_default();
            Some(decode_jpeg_frame(&data, p))
        } else if is_rle {
            let data: Vec<u8> = groups.get(fi).map(|g| g.concat()).unwrap_or_default();
            Some(decode_rle_frame(&data, p).and_then(|raw| convert_frame(&raw, &native_params(p))))
        } else {
            None
        };
        match own {
            Some(Ok(f)) => {
                frames_out.push(f);
                used_own += 1;
                continue;
            }
            Some(Err(e)) => last_err = e,
            None => {}
        }
        // 2) the dicom-rs decoders (JPEG 2000 and everything else they support)
        // (skipped when the header doesn't declare compression: the library would hand back
        //  the compressed bytes as if they were pixels)
        let lib = if declared_encapsulated {
            Some(catch_unwind(AssertUnwindSafe(|| obj.decode_pixel_data_frame(fi as u32))))
        } else {
            None
        };
        if let Some(lib) = lib { match lib {
            Ok(Ok(dec)) => {
                let mut q = p.clone();
                q.rows = dec.rows();
                q.cols = dec.columns();
                q.spp = dec.samples_per_pixel();
                q.bits_alloc = dec.bits_allocated();
                q.bits_stored = dec.bits_stored().min(q.bits_alloc).max(1);
                q.high_bit = dec.high_bit().min(q.bits_alloc - 1);
                q.planar = 0;
                if q.spp == 3 {
                    q.photometric = "RGB".into();
                }
                let data = dec.frame_data(0).map(|d| d.to_vec()).unwrap_or_else(|_| dec.data().to_vec());
                match convert_frame(&data, &q) {
                    Ok(f) => {
                        frames_out.push(f);
                        used_library += 1;
                    }
                    Err(e) => last_err = e,
                }
            }
            Ok(Err(e)) => {
                if last_err.is_empty() {
                    last_err = e.to_string();
                }
            }
            Err(_) => last_err = "압축 해제 중 내부 오류(panic)".into(),
        } }
        if frames_out.len() <= fi {
            // keep frame numbering stable: a black frame plus a note
            notes.push(format!("{}번째 프레임을 풀 수 없어 검게 표시합니다: {}", fi + 1, last_err));
            frames_out.push(mono_frame(p.cols, p.rows, vec![0.0; p.rows as usize * p.cols as usize]));
        }
    }
    if used_library + used_own == 0 {
        let hint = if is_jls {
            "JPEG-LS 압축은 이 뷰어에서 아직 풀 수 없습니다."
        } else {
            "이 압축 방식을 풀 수 없습니다."
        };
        frames_out.clear();
        return Err(format!("{hint} 전송 구문: {}. 상세: {}", ts_name(ts_uid), last_err));
    }
    p.frames = frames_out.len() as u32;
    Ok(())
}

fn native_params(p: &Params) -> Params {
    let mut q = p.clone();
    q.planar = 0;
    if q.spp == 3 && q.photometric == "YBR_FULL_422" {
        q.photometric = "YBR_FULL".into();
    }
    q
}

fn decode_jpeg_frame(data: &[u8], p: &Params) -> LoadResult<Frame> {
    if data.is_empty() {
        return Err("빈 압축 조각".into());
    }
    // Some writers pad fragments or put junk before SOI.
    let start = data.windows(2).position(|w| w == [0xFF, 0xD8]).unwrap_or(0);
    let data = &data[start..];
    match decode_jpeg_bytes(data, p) {
        Ok(f) => Ok(f),
        Err(e) => {
            // A file cut short loses the end of the compressed stream. Pad it and close the
            // stream so the part that did arrive can still be shown.
            let mut padded = data.to_vec();
            while padded.last() == Some(&0) {
                padded.pop();
            }
            if padded.ends_with(&[0xFF, 0xD9]) {
                return Err(e);
            }
            padded.extend(std::iter::repeat(0u8).take(data.len().max(4096)));
            padded.extend_from_slice(&[0xFF, 0xD9]);
            match decode_jpeg_bytes(&padded, p) {
                Ok(mut f) => {
                    f.partial = true;
                    Ok(f)
                }
                Err(_) => Err(e),
            }
        }
    }
}

fn decode_jpeg_bytes(data: &[u8], p: &Params) -> LoadResult<Frame> {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let mut dec = jpeg_decoder::Decoder::new(data);
        if p.spp == 3 && p.photometric == "RGB" {
            // RGB stored without colour transform: decoding as YCbCr would give wrong colours
            dec.set_color_transform(jpeg_decoder::ColorTransform::RGB);
        }
        let px = dec.decode().map_err(|e| e.to_string())?;
        let info = dec.info().ok_or_else(|| "JPEG 정보 없음".to_string())?;
        Ok::<_, String>((px, info))
    }));
    let (px, info) = match res {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(format!("JPEG 해제 실패: {e}")),
        Err(_) => return Err("JPEG 해제 중 내부 오류".into()),
    };
    let (w, h) = (info.width as u32, info.height as u32);
    let mut q = p.clone();
    q.rows = h;
    q.cols = w;
    q.planar = 0;
    match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => {
            q.spp = 1;
            q.bits_alloc = 8;
            q.bits_stored = q.bits_stored.min(8);
            q.high_bit = q.bits_stored - 1;
        }
        jpeg_decoder::PixelFormat::L16 => {
            q.spp = 1;
            q.bits_alloc = 16;
            q.bits_stored = q.bits_stored.clamp(1, 16);
            q.high_bit = q.bits_stored - 1;
        }
        jpeg_decoder::PixelFormat::RGB24 => {
            q.spp = 3;
            q.bits_alloc = 8;
            q.bits_stored = 8;
            q.high_bit = 7;
            q.photometric = "RGB".into();
        }
        jpeg_decoder::PixelFormat::CMYK32 => return Err("CMYK JPEG는 지원하지 않습니다".into()),
    }
    convert_frame(&px, &q)
}

/// DICOM RLE Lossless (PS3.5 Annex G).
fn decode_rle_frame(data: &[u8], p: &Params) -> LoadResult<Vec<u8>> {
    if data.len() < 64 {
        return Err("RLE 머리 정보가 너무 짧습니다".into());
    }
    let rd = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
    let nseg = rd(0);
    let bps = (p.bits_alloc as usize / 8).max(1);
    let spp = p.spp as usize;
    if nseg == 0 || nseg > 15 || nseg != bps * spp {
        return Err(format!("RLE 세그먼트 수({nseg})가 맞지 않습니다"));
    }
    let n = p.rows as usize * p.cols as usize;
    let mut out = vec![0u8; n * bps * spp];
    for s in 0..nseg {
        let start = rd(4 + s * 4);
        let end = if s + 1 < nseg { rd(4 + (s + 1) * 4) } else { data.len() };
        if start > data.len() || end > data.len() || start > end {
            return Err("RLE 세그먼트 위치가 잘못되었습니다".into());
        }
        let seg = packbits(&data[start..end], n);
        let sample = s / bps;
        let byte_in_sample = bps - 1 - (s % bps); // segments are most significant byte first
        for (i, b) in seg.into_iter().enumerate().take(n) {
            out[(i * spp + sample) * bps + byte_in_sample] = b;
        }
    }
    Ok(out)
}

fn packbits(src: &[u8], want: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(want);
    let mut i = 0;
    while i < src.len() && out.len() < want {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let cnt = n as usize + 1;
            let end = (i + cnt).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            let cnt = (-(n as i32)) as usize + 1;
            if let Some(&b) = src.get(i) {
                out.extend(std::iter::repeat(b).take(cnt));
            }
            i += 1;
        }
    }
    out.resize(want, 0);
    out
}

// ---------------------------------------------------------------------------------------------
// Folder scanning
// ---------------------------------------------------------------------------------------------

/// Is this file worth trying as DICOM? (Skips obvious non-DICOM files in a folder.)
pub fn looks_like_dicom(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if name == "dicomdir" {
        return false;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if matches!(
        ext.as_str(),
        "txt" | "ini" | "log" | "xml" | "htm" | "html" | "exe" | "dll" | "jpg" | "jpeg" | "png" | "bmp" | "pdf"
            | "db" | "zip" | "inf" | "cfg" | "lnk" | "avi" | "mp4" | "rtf" | "json" | "csv" | "mdb" | "ldb"
    ) {
        return false;
    }
    if matches!(ext.as_str(), "dcm" | "dicom" | "dic" | "ima" | "") {
        return true;
    }
    // other extensions: check for the DICM marker
    if let Ok(mut f) = std::fs::File::open(path) {
        use std::io::Read;
        let mut buf = [0u8; 132];
        if f.read_exact(&mut buf).is_ok() && &buf[128..132] == b"DICM" {
            return true;
        }
    }
    false
}

pub fn collect_files(root: &Path, out: &mut Vec<PathBuf>, skipped: &mut usize, limit: usize) {
    collect_files_with(root, out, skipped, limit, &mut |_| true);
}

/// `collect_files`, telling `on_dir` how many files were found after every folder; it returns
/// false to stop.
pub fn collect_files_with(root: &Path, out: &mut Vec<PathBuf>, skipped: &mut usize, limit: usize, on_dir: &mut dyn FnMut(usize) -> bool) {
    if root.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if !on_dir(out.len()) {
            return;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries {
            if out.len() >= limit {
                return;
            }
            if p.is_dir() {
                stack.push(p);
            } else if looks_like_dicom(&p) || crate::nifti::is_nifti(&p) {
                out.push(p);
            } else {
                *skipped += 1;
            }
        }
    }
}
