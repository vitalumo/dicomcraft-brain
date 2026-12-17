//! Keeping measurements and ROIs between sessions: everything in the annotation store is written
//! to one small text file (RON) in the program's data folder and read back at start, so ROIs
//! drawn on a study are there again when the same files are opened later.
//!
//! Images are identified by file path + frame number. The file holds shapes and their
//! classification only — no pixel data, no patient details beyond the paths themselves.

use std::path::{Path, PathBuf};

use egui::{Pos2, Vec2};
use serde::{Deserialize, Serialize};

use crate::annot::{AKey, Ap, Mask, Role, RoiTag, Shape, Side, Store};
use crate::library::ImgKey;

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone)]
pub(crate) enum SShape {
    Line([f32; 4]),
    Angle([f32; 6]),
    Rect([f32; 4]),
    Ellipse([f32; 4]),
    Arrow([f32; 4]),
    Text([f32; 2], String),
    Point([f32; 2]),
    Poly(Vec<[f32; 2]>),
    /// `runs`: lengths of alternating runs of unset / set pixels, row by row, starting with unset
    Mask { x0: i32, y0: i32, w: u32, h: u32, off: [f32; 2], runs: Vec<u32> },
    /// Cobb angle: two lines (appended last, so older files read as before)
    Cobb([f32; 8]),
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct STag {
    role: u8,
    level: Option<u8>,
    side: Option<u8>,
    ap: Option<u8>,
    auto: bool,
}

#[derive(Serialize, Deserialize)]
struct SAnn {
    shape: SShape,
    tag: STag,
}

#[derive(Serialize, Deserialize)]
struct SImage {
    path: String,
    frame: u32,
    anns: Vec<SAnn>,
}

#[derive(Serialize, Deserialize)]
struct SFile {
    version: u32,
    images: Vec<SImage>,
}

// new roles are appended so the numbers in files already saved keep their meaning
const ROLES: [Role; 10] = [Role::General, Role::Vertebra, Role::Muscle, Role::Level, Role::Reference, Role::Hematoma, Role::FemoralHead, Role::Endplate, Role::Skull, Role::Bone];
const SIDES: [Side; 3] = [Side::Rt, Side::Lt, Side::Mid];
const APS: [Ap; 2] = [Ap::Anterior, Ap::Posterior];

fn p2(p: Pos2) -> [f32; 2] {
    [p.x, p.y]
}
fn p4(a: Pos2, b: Pos2) -> [f32; 4] {
    [a.x, a.y, b.x, b.y]
}
fn pt(v: &[f32], i: usize) -> Pos2 {
    Pos2::new(v[i], v[i + 1])
}

pub(crate) fn to_s(shape: &Shape) -> SShape {
    match shape {
        Shape::Line(a, b) => SShape::Line(p4(*a, *b)),
        Shape::Angle(a, b, c) => SShape::Angle([a.x, a.y, b.x, b.y, c.x, c.y]),
        Shape::Rect(a, b) => SShape::Rect(p4(*a, *b)),
        Shape::Ellipse(a, b) => SShape::Ellipse(p4(*a, *b)),
        Shape::Arrow(a, b) => SShape::Arrow(p4(*a, *b)),
        Shape::Cobb(a, b, c, d) => SShape::Cobb([a.x, a.y, b.x, b.y, c.x, c.y, d.x, d.y]),
        Shape::Text(a, t) => SShape::Text(p2(*a), t.clone()),
        Shape::Point(a) => SShape::Point(p2(*a)),
        Shape::Poly(v) => SShape::Poly(v.iter().map(|p| p2(*p)).collect()),
        Shape::Mask(m) => {
            let mut runs = Vec::new();
            let (mut cur, mut len) = (false, 0u32);
            for b in &m.bits {
                if *b == cur {
                    len += 1;
                } else {
                    runs.push(len);
                    cur = *b;
                    len = 1;
                }
            }
            runs.push(len);
            SShape::Mask { x0: m.x0, y0: m.y0, w: m.w, h: m.h, off: [m.off.x, m.off.y], runs }
        }
    }
}

pub(crate) fn from_s(s: SShape) -> Option<Shape> {
    Some(match s {
        SShape::Line(v) => Shape::Line(pt(&v, 0), pt(&v, 2)),
        SShape::Angle(v) => Shape::Angle(pt(&v, 0), pt(&v, 2), pt(&v, 4)),
        SShape::Rect(v) => Shape::Rect(pt(&v, 0), pt(&v, 2)),
        SShape::Ellipse(v) => Shape::Ellipse(pt(&v, 0), pt(&v, 2)),
        SShape::Arrow(v) => Shape::Arrow(pt(&v, 0), pt(&v, 2)),
        SShape::Cobb(v) => Shape::Cobb(pt(&v, 0), pt(&v, 2), pt(&v, 4), pt(&v, 6)),
        SShape::Text(a, t) => Shape::Text(Pos2::new(a[0], a[1]), t),
        SShape::Point(a) => Shape::Point(Pos2::new(a[0], a[1])),
        SShape::Poly(v) => Shape::Poly(v.iter().map(|a| Pos2::new(a[0], a[1])).collect()),
        SShape::Mask { x0, y0, w, h, off, runs } => {
            let n = (w as usize).checked_mul(h as usize)?;
            // refuse a damaged file rather than build a wrong or huge mask
            if n > 64_000_000 || runs.iter().map(|r| *r as usize).sum::<usize>() != n {
                return None;
            }
            let mut bits = Vec::with_capacity(n);
            let mut cur = false;
            for r in runs {
                bits.extend(std::iter::repeat(cur).take(r as usize));
                cur = !cur;
            }
            Shape::Mask(Mask { x0, y0, w, h, bits, off: Vec2::new(off[0], off[1]) })
        }
    })
}

pub(crate) fn tag_to_s(t: &RoiTag) -> STag {
    STag {
        role: ROLES.iter().position(|r| *r == t.role).unwrap_or(0) as u8,
        level: t.level,
        side: t.side.and_then(|s| SIDES.iter().position(|x| *x == s)).map(|i| i as u8),
        ap: t.ap.and_then(|s| APS.iter().position(|x| *x == s)).map(|i| i as u8),
        auto: t.auto,
    }
}

pub(crate) fn tag_from_s(t: &STag) -> RoiTag {
    RoiTag {
        role: ROLES.get(t.role as usize).copied().unwrap_or_default(),
        level: t.level.filter(|l| (*l as usize) < crate::annot::LEVELS.len()),
        side: t.side.and_then(|i| SIDES.get(i as usize).copied()),
        ap: t.ap.and_then(|i| APS.get(i as usize).copied()),
        auto: t.auto,
    }
}

/// Where the ROIs are kept: `%LOCALAPPDATA%\DicomViewer\rois.ron`.
pub fn default_path() -> PathBuf {
    if let Some(p) = test_path() {
        return p;
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("DicomViewer").join("rois.ron")
}

/// Set by the checks to use a file of their own (and to load / save during a screenshot run).
pub fn test_path() -> Option<PathBuf> {
    std::env::var_os("DV_ROI_FILE").map(PathBuf::from)
}

/// Write every annotation of file-based images. Returns how many were written.
/// Written to a temporary file first and renamed, so a crash cannot leave half a file.
pub fn save(store: &Store, path: &Path) -> Result<usize, String> {
    let mut images = Vec::new();
    let mut n = 0;
    for (key, anns) in store.images() {
        let ImgKey::File(p) = &key.0 else { continue };
        if anns.is_empty() {
            continue;
        }
        n += anns.len();
        images.push(SImage { path: p.to_string_lossy().into_owned(), frame: key.1, anns: anns.iter().map(|a| SAnn { shape: to_s(&a.shape), tag: tag_to_s(&a.tag) }).collect() });
    }
    images.sort_by(|a, b| (&a.path, a.frame).cmp(&(&b.path, b.frame)));
    let text = ron::ser::to_string(&SFile { version: VERSION, images }).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("ron.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(n)
}

/// Read a saved file. A missing file is simply "nothing saved yet".
pub fn load(path: &Path) -> Result<Vec<(AKey, Vec<(Shape, RoiTag)>)>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.to_string()),
    };
    let file: SFile = ron::from_str(&text).map_err(|e| e.to_string())?;
    if file.version > VERSION {
        return Err(format!("더 새로운 버전({})에서 저장한 파일입니다", file.version));
    }
    Ok(file
        .images
        .into_iter()
        .map(|im| {
            let key: AKey = (ImgKey::File(PathBuf::from(im.path)), im.frame);
            let anns = im.anns.into_iter().filter_map(|a| from_s(a.shape).map(|s| (s, tag_from_s(&a.tag)))).collect();
            (key, anns)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rois_survive_save_and_load() {
        let mut store = Store::default();
        let k1: AKey = (ImgKey::File(PathBuf::from("C:/study/a.dcm")), 0);
        let k2: AKey = (ImgKey::File(PathBuf::from("C:/study/b.dcm")), 3);
        store.add(k1.clone(), Shape::Line(Pos2::new(1.0, 2.0), Pos2::new(30.0, 4.5)));
        store.add_tagged(k1.clone(), Shape::Poly(vec![Pos2::new(0.0, 0.0), Pos2::new(9.0, 0.0), Pos2::new(9.0, 9.0)]), RoiTag { role: Role::Muscle, side: Some(Side::Lt), ap: Some(Ap::Posterior), ..Default::default() });
        // a rectangle with a bite erased: stored as a pixel mask
        store.add_tagged(k2.clone(), Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(10.0, 10.0)), RoiTag { role: Role::Vertebra, level: Some(4), auto: true, ..Default::default() });
        store.erase(&k2, Pos2::new(5.0, 5.0), 2.0, 2.0, (32, 32), None);
        store.add(k2.clone(), Shape::Text(Pos2::new(3.0, 3.0), "메모 \"L4\"".into()));
        // the practice image is not a file: never written
        store.add((ImgKey::Demo(0), 0), Shape::Point(Pos2::new(1.0, 1.0)));

        let path = std::env::temp_dir().join(format!("dv-roi-test-{}.ron", std::process::id()));
        assert_eq!(save(&store, &path).unwrap(), 4);
        let back = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.len(), 2);
        let mut restored = Store::default();
        for (k, items) in back {
            restored.import(k, items);
        }
        assert_eq!(restored.list(&k1).len(), 2);
        assert_eq!(restored.list(&k1)[1].tag.side, Some(Side::Lt));
        assert_eq!(restored.list(&k1)[1].tag.role, Role::Muscle);
        let (orig, got) = (&store.list(&k2)[0], &restored.list(&k2)[0]);
        assert!(got.tag.auto && got.tag.level == Some(4) && got.tag.role == Role::Vertebra);
        match (&orig.shape, &got.shape) {
            (Shape::Mask(a), Shape::Mask(b)) => assert_eq!(a, b),
            _ => panic!("mask expected"),
        }
        assert!(matches!(&restored.list(&k2)[1].shape, Shape::Text(_, t) if t == "메모 \"L4\""));
    }

    #[test]
    fn missing_or_damaged_file_is_not_fatal() {
        let dir = std::env::temp_dir();
        assert!(load(&dir.join("dv-no-such-file.ron")).unwrap().is_empty());
        let bad = dir.join(format!("dv-roi-bad-{}.ron", std::process::id()));
        std::fs::write(&bad, "this is not a roi file").unwrap();
        assert!(load(&bad).is_err());
        let _ = std::fs::remove_file(&bad);
    }
}
