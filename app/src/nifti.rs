//! NIfTI-1 (.nii / .nii.gz) for saving a series with its analysis results and reading it back.
//!
//! Written: the image volume (int16 when every value is a whole number in range, else float32),
//! sform + qform in RAS from the DICOM geometry (LPS), and one header extension (code 6,
//! "comment") holding the program's JSON: where each slice came from, every annotation / ROI,
//! the CT Brain results (Evans lines automatic and hand-placed, volumes, hemorrhages) and the
//! label meanings. Label volumes (brain classes, ROIs) are written as uint8 files beside it.
//! Read: any 3-D NIfTI-1 (or the first volume of a 4-D one) in uint8 / int8 / int16 / uint16 /
//! int32 / uint32 / float32 / float64, little- or big-endian, gzip or not; the JSON is used when
//! it is ours.

use std::io::{Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::dicom_load::{Frame, Geom, Header, Image, Pixels, TagRow};

/// NIFTI_ECODE_COMMENT: free text, here the program's JSON.
const ECODE_JSON: i32 = 6;
pub const FORMAT: &str = "DicomViewer analysis";

pub enum NData {
    U8(Vec<u8>),
    I16(Vec<i16>),
    F32(Vec<f32>),
}

pub struct Nii {
    pub dims: [usize; 3],
    /// mm along i, j, k
    pub pixdim: [f64; 3],
    /// voxel (i, j, k) → RAS mm: rows x, y, z of the affine
    pub affine: [[f64; 4]; 3],
    pub data: NData,
    pub descrip: String,
    pub json: Option<String>,
    pub datatype_name: String,
    pub notes: Vec<String>,
}

pub fn is_nifti(path: &Path) -> bool {
    let n = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    n.ends_with(".nii") || n.ends_with(".nii.gz")
}

/// "a/b/name.nii.gz" → "a/b/name"
pub fn strip_ext(path: &Path) -> std::path::PathBuf {
    let s = path.to_string_lossy().to_string();
    let l = s.to_lowercase();
    for e in [".nii.gz", ".nii", ".gz"] {
        if l.ends_with(e) {
            return std::path::PathBuf::from(&s[..s.len() - e.len()]);
        }
    }
    path.to_path_buf()
}

// ---------------------------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------------------------

fn lps_ras(v: [f64; 3]) -> [f64; 3] {
    [-v[0], -v[1], v[2]]
}

fn len3(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Affine (RAS) of a stack whose first slice is `g` and whose slices are `step` apart (LPS mm,
/// from one slice position to the next — not necessarily along the normal, so a gantry tilt is
/// kept).
pub fn affine_from_geom(g: &Geom, step: [f64; 3]) -> [[f64; 4]; 3] {
    let ci = lps_ras([g.row[0] * g.col_sp, g.row[1] * g.col_sp, g.row[2] * g.col_sp]);
    let cj = lps_ras([g.col[0] * g.row_sp, g.col[1] * g.row_sp, g.col[2] * g.row_sp]);
    let ck = lps_ras(step);
    let o = lps_ras(g.ipp);
    let mut a = [[0.0; 4]; 3];
    for r in 0..3 {
        a[r] = [ci[r], cj[r], ck[r], o[r]];
    }
    a
}

/// Plane geometry of every slice k of a volume (LPS, as the DICOM code expects).
pub fn geoms_from_affine(a: &[[f64; 4]; 3], dims: [usize; 3]) -> Vec<Geom> {
    let col = |c: usize| [a[0][c], a[1][c], a[2][c]];
    let (ci, cj, ck) = (col(0), col(1), col(2));
    let (si, sj) = (len3(ci).max(1e-9), len3(cj).max(1e-9));
    let row = lps_ras([ci[0] / si, ci[1] / si, ci[2] / si]);
    let cdir = lps_ras([cj[0] / sj, cj[1] / sj, cj[2] / sj]);
    (0..dims[2])
        .map(|k| {
            let o = [a[0][3] + ck[0] * k as f64, a[1][3] + ck[1] * k as f64, a[2][3] + ck[2] * k as f64];
            Geom { ipp: lps_ras(o), row, col: cdir, row_sp: sj, col_sp: si, rows: dims[1] as u32, cols: dims[0] as u32 }
        })
        .collect()
}

/// qform quaternion (b, c, d), qfac and pixdim of an affine, when its columns are orthogonal.
fn quatern(a: &[[f64; 4]; 3]) -> Option<([f64; 3], f64, [f64; 3])> {
    let col = |c: usize| [a[0][c], a[1][c], a[2][c]];
    let mut cs = [col(0), col(1), col(2)];
    let mut dx = [0.0; 3];
    for i in 0..3 {
        dx[i] = len3(cs[i]);
        if dx[i] < 1e-9 {
            return None;
        }
        for r in 0..3 {
            cs[i][r] /= dx[i];
        }
    }
    let d = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    if d(cs[0], cs[1]).abs() > 1e-3 || d(cs[0], cs[2]).abs() > 1e-3 || d(cs[1], cs[2]).abs() > 1e-3 {
        return None;
    }
    // r[i][j]: row i, column j
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = cs[j][i];
        }
    }
    let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
    let mut qfac = 1.0;
    if det < 0.0 {
        qfac = -1.0;
        for row in r.iter_mut() {
            row[2] = -row[2];
        }
    }
    let a0 = r[0][0] + r[1][1] + r[2][2] + 1.0;
    let (mut qa, mut b, mut c, mut dd);
    if a0 > 0.5 {
        qa = 0.5 * a0.sqrt();
        b = 0.25 * (r[2][1] - r[1][2]) / qa;
        c = 0.25 * (r[0][2] - r[2][0]) / qa;
        dd = 0.25 * (r[1][0] - r[0][1]) / qa;
    } else {
        let xd = 1.0 + r[0][0] - (r[1][1] + r[2][2]);
        let yd = 1.0 + r[1][1] - (r[0][0] + r[2][2]);
        let zd = 1.0 + r[2][2] - (r[0][0] + r[1][1]);
        if xd > 1.0 {
            b = 0.5 * xd.sqrt();
            c = 0.25 * (r[0][1] + r[1][0]) / b;
            dd = 0.25 * (r[0][2] + r[2][0]) / b;
            qa = 0.25 * (r[2][1] - r[1][2]) / b;
        } else if yd > 1.0 {
            c = 0.5 * yd.sqrt();
            b = 0.25 * (r[0][1] + r[1][0]) / c;
            dd = 0.25 * (r[1][2] + r[2][1]) / c;
            qa = 0.25 * (r[0][2] - r[2][0]) / c;
        } else {
            dd = 0.5 * zd.sqrt();
            b = 0.25 * (r[0][2] + r[2][0]) / dd;
            c = 0.25 * (r[1][2] + r[2][1]) / dd;
            qa = 0.25 * (r[1][0] - r[0][1]) / dd;
        }
        if qa < 0.0 {
            b = -b;
            c = -c;
            dd = -dd;
            qa = -qa;
        }
    }
    let _ = qa;
    Some(([b, c, dd], qfac, dx))
}

fn affine_from_quatern(q: [f64; 3], off: [f64; 3], qfac: f64, dx: [f64; 3]) -> [[f64; 4]; 3] {
    let (b, c, d) = (q[0], q[1], q[2]);
    let a = (1.0 - (b * b + c * c + d * d)).max(0.0).sqrt();
    let r = [
        [a * a + b * b - c * c - d * d, 2.0 * (b * c - a * d), 2.0 * (b * d + a * c)],
        [2.0 * (b * c + a * d), a * a + c * c - b * b - d * d, 2.0 * (c * d - a * b)],
        [2.0 * (b * d - a * c), 2.0 * (c * d + a * b), a * a + d * d - c * c - b * b],
    ];
    let qf = if qfac < 0.0 { -1.0 } else { 1.0 };
    let mut m = [[0.0; 4]; 3];
    for i in 0..3 {
        m[i] = [r[i][0] * dx[0], r[i][1] * dx[1], r[i][2] * dx[2] * qf, off[i]];
    }
    m
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

fn put_i16(h: &mut [u8], at: usize, v: i16) {
    h[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_i32(h: &mut [u8], at: usize, v: i32) {
    h[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_f32(h: &mut [u8], at: usize, v: f32) {
    h[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_str(h: &mut [u8], at: usize, n: usize, s: &str) {
    let b = s.as_bytes();
    // cut on a character boundary, keep a terminating zero
    let mut l = b.len().min(n - 1);
    while l > 0 && !s.is_char_boundary(l) {
        l -= 1;
    }
    h[at..at + l].copy_from_slice(&b[..l]);
}

/// The whole file (uncompressed).
pub fn encode(n: &Nii) -> Result<Vec<u8>, String> {
    let nvox = n.dims[0] * n.dims[1] * n.dims[2];
    let (dt, bitpix, len) = match &n.data {
        NData::U8(v) => (2i16, 8i16, v.len()),
        NData::I16(v) => (4, 16, v.len()),
        NData::F32(v) => (16, 32, v.len()),
    };
    if len != nvox {
        return Err(format!("자료 크기가 맞지 않습니다 ({len} ≠ {nvox})"));
    }
    let mut h = vec![0u8; 348];
    put_i32(&mut h, 0, 348);
    h[38] = b'r';
    let dim = [3i16, n.dims[0] as i16, n.dims[1] as i16, n.dims[2] as i16, 1, 1, 1, 1];
    if n.dims.iter().any(|d| *d == 0 || *d > i16::MAX as usize) {
        return Err("영상 크기가 NIfTI-1 범위를 벗어납니다".into());
    }
    for (i, d) in dim.iter().enumerate() {
        put_i16(&mut h, 40 + 2 * i, *d);
    }
    put_i16(&mut h, 70, dt);
    put_i16(&mut h, 72, bitpix);
    let q = quatern(&n.affine);
    let mut pd = [1.0f32; 8];
    pd[0] = q.map(|x| x.1 as f32).unwrap_or(1.0);
    for i in 0..3 {
        pd[1 + i] = n.pixdim[i] as f32;
    }
    for (i, p) in pd.iter().enumerate() {
        put_f32(&mut h, 76 + 4 * i, *p);
    }
    put_f32(&mut h, 112, 1.0);
    put_f32(&mut h, 116, 0.0);
    h[123] = 2; // mm
    put_str(&mut h, 148, 80, &n.descrip);
    if let Some((qv, _, _)) = q {
        put_i16(&mut h, 252, 1); // scanner anatomical
        for i in 0..3 {
            put_f32(&mut h, 256 + 4 * i, qv[i] as f32);
            put_f32(&mut h, 268 + 4 * i, n.affine[i][3] as f32);
        }
    }
    put_i16(&mut h, 254, 1);
    for r in 0..3 {
        for c in 0..4 {
            put_f32(&mut h, 280 + 16 * r + 4 * c, n.affine[r][c] as f32);
        }
    }
    h[344..348].copy_from_slice(b"n+1\0");
    let mut ext = Vec::new();
    if let Some(j) = &n.json {
        let body = j.as_bytes();
        let esize = (8 + body.len() + 15) / 16 * 16;
        ext.extend_from_slice(&(esize as i32).to_le_bytes());
        ext.extend_from_slice(&ECODE_JSON.to_le_bytes());
        ext.extend_from_slice(body);
        ext.resize(esize, 0);
    }
    let vox_offset = 352 + ext.len();
    put_f32(&mut h, 108, vox_offset as f32);
    let mut out = h;
    out.extend_from_slice(&[if ext.is_empty() { 0 } else { 1 }, 0, 0, 0]);
    out.extend_from_slice(&ext);
    match &n.data {
        NData::U8(v) => out.extend_from_slice(v),
        NData::I16(v) => v.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
        NData::F32(v) => v.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
    }
    Ok(out)
}

/// Write `.nii` or (by the name) `.nii.gz`, through a temporary file.
pub fn write(path: &Path, n: &Nii) -> Result<(), String> {
    let bytes = encode(n)?;
    let gz = path.to_string_lossy().to_lowercase().ends_with(".gz");
    let tmp = path.with_extension("tmp");
    {
        let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut w = std::io::BufWriter::new(f);
        if gz {
            let mut e = flate2::write::GzEncoder::new(w, flate2::Compression::new(6));
            e.write_all(&bytes).map_err(|e| e.to_string())?;
            w = e.finish().map_err(|e| e.to_string())?;
        } else {
            w.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        w.flush().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Values that are all whole numbers within int16 are stored as int16 (CT HU), else float32.
pub fn best_data(v: Vec<f32>) -> NData {
    if v.iter().all(|x| x.is_finite() && x.fract() == 0.0 && *x >= i16::MIN as f32 && *x <= i16::MAX as f32) {
        NData::I16(v.iter().map(|x| *x as i16).collect())
    } else {
        NData::F32(v)
    }
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

fn open_reader(path: &Path) -> Result<Box<dyn Read>, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 2];
    let gz = f.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b];
    drop(f);
    let f = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    Ok(if gz { Box::new(flate2::read::GzDecoder::new(f)) } else { Box::new(f) })
}

struct Rd<'a> {
    b: &'a [u8],
    be: bool,
}

impl Rd<'_> {
    fn i16(&self, at: usize) -> i16 {
        let a = [self.b[at], self.b[at + 1]];
        if self.be { i16::from_be_bytes(a) } else { i16::from_le_bytes(a) }
    }
    fn i32(&self, at: usize) -> i32 {
        let a = [self.b[at], self.b[at + 1], self.b[at + 2], self.b[at + 3]];
        if self.be { i32::from_be_bytes(a) } else { i32::from_le_bytes(a) }
    }
    fn f32(&self, at: usize) -> f32 {
        f32::from_bits(self.i32(at) as u32)
    }
}

/// Read a file; `with_data = false` stops after the header and the extensions.
pub fn read(path: &Path, with_data: bool) -> Result<Nii, String> {
    let mut r = open_reader(path)?;
    let mut h = vec![0u8; 348];
    r.read_exact(&mut h).map_err(|_| "NIfTI 머리가 짧습니다".to_string())?;
    let be = match (i32::from_le_bytes([h[0], h[1], h[2], h[3]]), i32::from_be_bytes([h[0], h[1], h[2], h[3]])) {
        (348, _) => false,
        (_, 348) => true,
        _ => return Err("NIfTI-1 파일이 아닙니다 (NIfTI-2는 아직 읽지 않습니다)".into()),
    };
    let rd = Rd { b: &h, be };
    if &h[344..347] != b"n+1" && &h[344..347] != b"ni1" {
        return Err("NIfTI-1 표시(magic)가 없습니다".into());
    }
    if &h[344..347] == b"ni1" {
        return Err("머리와 자료가 나뉜 .hdr/.img 형식은 읽지 않습니다".into());
    }
    let nd = rd.i16(40).clamp(1, 7) as usize;
    let mut dims = [1usize; 3];
    for i in 0..3.min(nd) {
        dims[i] = rd.i16(42 + 2 * i).max(1) as usize;
    }
    let mut notes = Vec::new();
    let mut extra = 1usize;
    for i in 3..nd {
        extra *= rd.i16(42 + 2 * i).max(1) as usize;
    }
    if extra > 1 {
        notes.push(format!("{}차원 자료 중 첫 번째 3차원 부피만 읽었습니다", nd));
    }
    let dt = rd.i16(70);
    let pixdim = [rd.f32(80).abs() as f64, rd.f32(84).abs() as f64, rd.f32(88).abs() as f64].map(|v| if v > 0.0 && v.is_finite() { v } else { 1.0 });
    let vox_offset = rd.f32(108).max(352.0) as usize;
    let (mut slope, inter) = (rd.f32(112), rd.f32(116));
    if slope == 0.0 || !slope.is_finite() {
        slope = 1.0;
    }
    let descrip = String::from_utf8_lossy(&h[148..228]).trim_end_matches('\0').to_string();
    let (qcode, scode) = (rd.i16(252), rd.i16(254));
    let affine = if scode > 0 {
        let mut a = [[0.0; 4]; 3];
        for (ri, row) in a.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = rd.f32(280 + 16 * ri + 4 * c) as f64;
            }
        }
        a
    } else if qcode > 0 {
        let q = [rd.f32(256) as f64, rd.f32(260) as f64, rd.f32(264) as f64];
        let off = [rd.f32(268) as f64, rd.f32(272) as f64, rd.f32(276) as f64];
        affine_from_quatern(q, off, rd.f32(76) as f64, pixdim)
    } else {
        notes.push("방향 정보(qform/sform)가 없어 축 그대로 놓았습니다".into());
        [[-pixdim[0], 0.0, 0.0, 0.0], [0.0, -pixdim[1], 0.0, 0.0], [0.0, 0.0, pixdim[2], 0.0]]
    };
    // extensions
    let mut json = None;
    let mut pos = 348usize;
    let mut ext4 = [0u8; 4];
    if vox_offset >= 352 && r.read_exact(&mut ext4).is_ok() {
        pos += 4;
        if ext4[0] != 0 {
            while pos + 8 <= vox_offset {
                let mut eh = [0u8; 8];
                if r.read_exact(&mut eh).is_err() {
                    break;
                }
                let e = Rd { b: &eh, be };
                let (esize, ecode) = (e.i32(0) as usize, e.i32(4));
                if esize < 8 || pos + esize > vox_offset {
                    break;
                }
                let mut body = vec![0u8; esize - 8];
                r.read_exact(&mut body).map_err(|e| e.to_string())?;
                pos += esize;
                if ecode == ECODE_JSON && json.is_none() {
                    let t = String::from_utf8_lossy(&body).trim_end_matches('\0').to_string();
                    if t.trim_start().starts_with('{') {
                        json = Some(t);
                    }
                }
            }
        }
    }
    let (dtname, bytes): (&str, usize) = match dt {
        2 => ("uint8", 1),
        4 => ("int16", 2),
        8 => ("int32", 4),
        16 => ("float32", 4),
        64 => ("float64", 8),
        256 => ("int8", 1),
        512 => ("uint16", 2),
        768 => ("uint32", 4),
        _ => return Err(format!("지원하지 않는 자료형입니다 (datatype {dt})")),
    };
    let nvox = dims[0] * dims[1] * dims[2];
    if nvox > 1_500_000_000 / bytes.max(1) {
        return Err("영상이 너무 큽니다".into());
    }
    let mut nii = Nii { dims, pixdim, affine, data: NData::F32(Vec::new()), descrip, json, datatype_name: dtname.into(), notes };
    if !with_data {
        return Ok(nii);
    }
    // skip to the data
    if vox_offset > pos {
        std::io::copy(&mut (&mut r).take((vox_offset - pos) as u64), &mut std::io::sink()).map_err(|e| e.to_string())?;
    }
    let mut raw = vec![0u8; nvox * bytes];
    r.read_exact(&mut raw).map_err(|_| "자료가 머리에 적힌 크기보다 짧습니다".to_string())?;
    let c = |i: usize| -> f64 {
        let s = &raw[i * bytes..(i + 1) * bytes];
        let mut a = [0u8; 8];
        a[..bytes].copy_from_slice(s);
        if be {
            a[..bytes].reverse();
        }
        match dt {
            2 => s[0] as f64,
            256 => s[0] as i8 as f64,
            4 => i16::from_le_bytes([a[0], a[1]]) as f64,
            512 => u16::from_le_bytes([a[0], a[1]]) as f64,
            8 => i32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            768 => u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            16 => f32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            _ => f64::from_le_bytes(a),
        }
    };
    let v: Vec<f32> = (0..nvox).map(|i| (c(i) * slope as f64 + inter as f64) as f32).map(|x| if x.is_finite() { x } else { 0.0 }).collect();
    nii.data = NData::F32(v);
    Ok(nii)
}

// ---------------------------------------------------------------------------------------------
// The program's JSON (header extension and the .json beside the files)
// ---------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Source {
    pub series_uid: String,
    pub series_desc: String,
    pub series_number: Option<i64>,
    pub modality: String,
    pub patient_id: String,
    pub patient_name: String,
    pub patient_sex: String,
    pub birth_date: String,
    pub study_uid: String,
    pub study_date: String,
    pub study_time: String,
    pub study_desc: String,
    pub frame_of_ref: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct SliceRef {
    /// slice in the NIfTI volume
    pub k: usize,
    /// position in the viewer's stack of the source series
    pub stack_index: usize,
    pub file: String,
    pub frame: u32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct NAnn {
    /// slice k of the volume; points are pixel (column, row)
    pub slice: usize,
    pub shape: crate::roi_file::SShape,
    pub tag: crate::roi_file::STag,
    pub role: String,
    #[serde(default)]
    pub length_mm: Option<f64>,
    #[serde(default)]
    pub area_mm2: Option<f64>,
    /// value of this ROI in the ROI label file
    #[serde(default)]
    pub label: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct EvansOut {
    pub slice: usize,
    pub stack_index: usize,
    pub manual: bool,
    pub index: f64,
    pub horns: [[f32; 2]; 2],
    pub horns_mm: f64,
    pub skull: [[f32; 2]; 2],
    pub skull_mm: f64,
    pub midline: [[f32; 2]; 2],
    pub septum: Option<[f32; 2]>,
    pub shift_mm: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BleedOut {
    pub number: usize,
    pub kind: String,
    pub counted: bool,
    pub ml: f64,
    pub abc2_ml: f64,
    pub mean_hu: f64,
    pub max_hu: f64,
    pub side: String,
    pub first_slice: usize,
    pub last_slice: usize,
    pub label: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BrainOut {
    pub evans_index: Option<f64>,
    pub evans_slice: Option<usize>,
    pub evans_manual: bool,
    pub shift_mm: Option<f64>,
    pub shift_slice: Option<usize>,
    pub icv_ml: f64,
    pub brain_ml: f64,
    pub vent_ml: f64,
    pub ext_csf_ml: f64,
    pub dense_ml: f64,
    pub bpf: f64,
    pub slices_measured: usize,
    /// every slice with an Evans measurement (automatic, or hand-placed where `manual`)
    pub evans: Vec<EvansOut>,
    pub bleeds: Vec<BleedOut>,
    pub label_file: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct LabelDef {
    pub value: u32,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Meta {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    pub saved_unix: u64,
    /// "image", "brain_labels" or "roi_labels"
    pub kind: String,
    pub source: Source,
    #[serde(default)]
    pub window: Option<[f64; 2]>,
    #[serde(default)]
    pub slices: Vec<SliceRef>,
    #[serde(default)]
    pub annotations: Vec<NAnn>,
    #[serde(default)]
    pub brain: Option<BrainOut>,
    #[serde(default)]
    pub labels: Vec<LabelDef>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Meta {
    pub fn parse(s: &str) -> Option<Meta> {
        serde_json::from_str::<Meta>(s).ok().filter(|m| m.format == FORMAT)
    }
}

/// Our JSON of a NIfTI file, if it carries one.
pub fn read_meta(path: &Path) -> Option<Meta> {
    read(path, false).ok()?.json.as_deref().and_then(Meta::parse)
}

// ---------------------------------------------------------------------------------------------
// As a series of the viewer
// ---------------------------------------------------------------------------------------------

/// Series uid given to a NIfTI file in the library.
pub fn series_uid(path: &Path) -> String {
    format!("nifti:{}", path.display())
}

pub fn header(path: &Path) -> Result<Header, String> {
    let n = read(path, false)?;
    let meta = n.json.as_deref().and_then(Meta::parse);
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut h = Header { path: path.to_path_buf(), ..Default::default() };
    h.series_uid = series_uid(path);
    h.frames = n.dims[2] as u32;
    h.rows = n.dims[1] as u32;
    h.cols = n.dims[0] as u32;
    h.geoms = geoms_from_affine(&n.affine, n.dims);
    h.transfer_syntax = format!("NIfTI-1 {}", n.datatype_name);
    h.notes = n.notes.clone();
    h.image_type = "DERIVED\\NIFTI".into();
    match meta {
        Some(m) => {
            let s = &m.source;
            h.patient_name = s.patient_name.clone();
            h.patient_id = s.patient_id.clone();
            h.birth_date = s.birth_date.clone();
            h.sex = s.patient_sex.clone();
            h.study_uid = s.study_uid.clone();
            h.study_date = s.study_date.clone();
            h.study_time = s.study_time.clone();
            h.study_desc = s.study_desc.clone();
            h.frame_of_ref = s.frame_of_ref.clone();
            h.modality = if m.kind == "image" { s.modality.clone() } else { "SEG".into() };
            h.series_number = s.series_number.map(|x| x + 9000);
            h.series_desc = format!("NIfTI {} — {}", name, s.series_desc);
        }
        None => {
            h.study_uid = format!("nifti-folder:{}", path.parent().map(|p| p.display().to_string()).unwrap_or_default());
            h.modality = "OT".into();
            h.series_desc = format!("NIfTI {name}");
            h.frame_of_ref = format!("nifti:{}", path.display());
        }
    }
    Ok(h)
}

pub fn image(path: &Path) -> Result<Image, String> {
    let n = read(path, true)?;
    let meta = n.json.as_deref().and_then(Meta::parse);
    let NData::F32(v) = &n.data else { return Err("내부 오류".into()) };
    let (nx, ny) = (n.dims[0], n.dims[1]);
    let plane = nx * ny;
    let mut frames = Vec::with_capacity(n.dims[2]);
    for k in 0..n.dims[2] {
        let px: Vec<f32> = v[k * plane..(k + 1) * plane].to_vec();
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for p in &px {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        if px.is_empty() {
            lo = 0.0;
            hi = 0.0;
        }
        frames.push(Frame { width: nx as u32, height: ny as u32, pixels: Pixels::Mono(px), min: lo, max: hi, partial: false });
    }
    let window = meta.as_ref().and_then(|m| m.window).map(|w| (w[0], w[1])).or_else(|| {
        if meta.as_ref().map(|m| m.kind != "image").unwrap_or(false) {
            let mx = frames.iter().map(|f| f.max).fold(1.0f32, f32::max) as f64;
            Some((mx / 2.0, mx + 1.0))
        } else {
            None
        }
    });
    let mut tags = vec![
        TagRow { depth: 0, tag: "NIfTI".into(), vr: "".into(), name: "파일".into(), value: path.display().to_string() },
        TagRow { depth: 0, tag: "dim".into(), vr: "".into(), name: "크기".into(), value: format!("{} × {} × {}", n.dims[0], n.dims[1], n.dims[2]) },
        TagRow { depth: 0, tag: "pixdim".into(), vr: "".into(), name: "간격 mm".into(), value: format!("{:.3} × {:.3} × {:.3}", n.pixdim[0], n.pixdim[1], n.pixdim[2]) },
        TagRow { depth: 0, tag: "datatype".into(), vr: "".into(), name: "자료형".into(), value: n.datatype_name.clone() },
        TagRow { depth: 0, tag: "descrip".into(), vr: "".into(), name: "설명".into(), value: n.descrip.clone() },
    ];
    for (i, row) in n.affine.iter().enumerate() {
        tags.push(TagRow { depth: 0, tag: format!("srow_{}", ["x", "y", "z"][i]), vr: "".into(), name: "RAS 변환".into(), value: format!("{:.4} {:.4} {:.4} {:.4}", row[0], row[1], row[2], row[3]) });
    }
    if let Some(m) = &meta {
        tags.push(TagRow { depth: 0, tag: "ext".into(), vr: "".into(), name: "분석 정보".into(), value: format!("{} v{} · 주석 {}개 · 뇌 분석 {}", m.kind, m.version, m.annotations.len(), if m.brain.is_some() { "있음" } else { "없음" }) });
    }
    Ok(Image {
        approx_bytes: v.len() * 4,
        frames,
        monochrome1: false,
        is_color: false,
        window,
        window_explanations: window.map(|w| vec![(w.0, w.1, "저장 당시".into())]).unwrap_or_default(),
        pixel_spacing: Some((n.pixdim[1], n.pixdim[0])),
        slice_thickness: Some(n.pixdim[2]),
        slice_location: None,
        photometric: "MONOCHROME2".into(),
        bits_stored: 16,
        transfer_syntax: format!("NIfTI-1 {}", n.datatype_name),
        notes: n.notes,
        tags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tilted_geom() -> Geom {
        // oblique axial: rotated 10° about the patient's left-right axis
        let t = 10f64.to_radians();
        Geom { ipp: [-120.0, -100.0, 35.0], row: [1.0, 0.0, 0.0], col: [0.0, t.cos(), -t.sin()], row_sp: 0.8, col_sp: 0.7, rows: 5, cols: 4 }
    }

    #[test]
    fn geometry_survives_affine() {
        let g = tilted_geom();
        let n = g.row;
        let nn = [n[1] * g.col[2] - n[2] * g.col[1], n[2] * g.col[0] - n[0] * g.col[2], n[0] * g.col[1] - n[1] * g.col[0]];
        let step = [nn[0] * 2.5, nn[1] * 2.5, nn[2] * 2.5];
        let a = affine_from_geom(&g, step);
        let gs = geoms_from_affine(&a, [4, 5, 3]);
        for k in 0..3 {
            let want = [g.ipp[0] + step[0] * k as f64, g.ipp[1] + step[1] * k as f64, g.ipp[2] + step[2] * k as f64];
            for i in 0..3 {
                assert!((gs[k].ipp[i] - want[i]).abs() < 1e-9);
                assert!((gs[k].row[i] - g.row[i]).abs() < 1e-9);
                assert!((gs[k].col[i] - g.col[i]).abs() < 1e-9);
            }
            assert!((gs[k].row_sp - 0.8).abs() < 1e-9 && (gs[k].col_sp - 0.7).abs() < 1e-9);
        }
        // the qform gives the same affine as the sform
        let (q, qfac, dx) = quatern(&a).expect("orthogonal");
        let b = affine_from_quatern(q, [a[0][3], a[1][3], a[2][3]], qfac, dx);
        for r in 0..3 {
            for c in 0..4 {
                assert!((a[r][c] - b[r][c]).abs() < 1e-6, "{r} {c}: {} vs {}", a[r][c], b[r][c]);
            }
        }
    }

    #[test]
    fn write_and_read_back_gz_with_json() {
        let g = tilted_geom();
        let a = affine_from_geom(&g, [0.0, 0.0, 3.0]);
        let vals: Vec<f32> = (0..4 * 5 * 3).map(|i| i as f32 - 20.0).collect();
        let meta = Meta { format: FORMAT.into(), version: 1, kind: "image".into(), source: Source { modality: "CT".into(), study_uid: "1.2.3".into(), ..Default::default() }, window: Some([40.0, 80.0]), ..Default::default() };
        let n = Nii { dims: [4, 5, 3], pixdim: [0.7, 0.8, 3.0], affine: a, data: best_data(vals.clone()), descrip: "검사 test".into(), json: Some(serde_json::to_string(&meta).unwrap()), datatype_name: String::new(), notes: vec![] };
        assert!(matches!(n.data, NData::I16(_)));
        let dir = std::env::temp_dir();
        for name in [format!("dv-nii-{}.nii.gz", std::process::id()), format!("dv-nii-{}.nii", std::process::id())] {
            let p = dir.join(name);
            write(&p, &n).unwrap();
            let back = read(&p, true).unwrap();
            assert_eq!(back.dims, [4, 5, 3]);
            let NData::F32(v) = &back.data else { panic!() };
            assert_eq!(v, &vals);
            let m = Meta::parse(back.json.as_deref().unwrap()).unwrap();
            assert_eq!(m.source.study_uid, "1.2.3");
            assert_eq!(m.window, Some([40.0, 80.0]));
            let h = header(&p).unwrap();
            assert_eq!((h.frames, h.rows, h.cols, h.modality.as_str()), (3, 5, 4, "CT"));
            let img = image(&p).unwrap();
            assert_eq!(img.frames.len(), 3);
            assert_eq!(img.window, Some((40.0, 80.0)));
            let _ = std::fs::remove_file(&p);
        }
        assert_eq!(strip_ext(Path::new("C:/a/b.nii.gz")), std::path::PathBuf::from("C:/a/b"));
    }
}
