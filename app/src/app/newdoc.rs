//! `.newdicom` — one file that holds a whole image series together with everything measured or
//! drawn on it (any modality: spine CT, MRI, brain CT/MRI, X-ray …), so a reading can be saved
//! and opened again later with its measurements in place.
//!
//! The file is a ZIP container, chosen so it is:
//!   * extensible — new entries can be added in later versions and old readers ignore what they
//!     do not know;
//!   * memory-light — the entry list (central directory) sits at the end of the file, so the
//!     contents can be listed and `manifest.json` read without loading the images;
//!   * partly readable — any one entry is decompressed on its own, on demand.
//!
//! Layout inside the file:
//!   manifest.json     small: format, author, patient/study/series, view, the image list, and
//!                     every annotation (shape + classification). Read first to look inside.
//!   images/NNNN_name  the original DICOM files of the series, in display order (full fidelity).
//!   preview.png       a thumbnail of the image that was on screen.
//!
//! Opening extracts the images to the program's data folder and reads them as an ordinary series,
//! then puts the annotations and the saved view back. The author and licence are written into the
//! manifest of every file (see `crate::license`); altering or stripping them is not permitted.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, ZipArchive};

use super::*;
use crate::roi_file::{self, STag, SShape};
use super::bonefile::utc_now;

const FORMAT: &str = "NEWDICOM";
const VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const PREVIEW: &str = "preview.png";

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    app_version: String,
    saved_utc: String,
    /// authorship, embedded in every file
    author: String,
    copyright: String,
    notice: String,
    source: crate::nifti::Source,
    view: DocView,
    images: Vec<DocImage>,
    annotations: Vec<DocAnn>,
    /// free-form room for future analysis results; old readers ignore it
    #[serde(default)]
    analysis: serde_json::Value,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct DocView {
    wl: Option<(f64, f64)>,
    zoom: f32,
    pan: [f32; 2],
    rotate: u8,
    flip_h: bool,
    flip_v: bool,
    invert: bool,
    /// the image that was on screen: index into `images`, and its frame
    cur_image: usize,
    cur_frame: u32,
}

#[derive(Serialize, Deserialize)]
struct DocImage {
    /// path inside the archive
    entry: String,
    /// the original file path (for information)
    orig: String,
    /// number of frames in the file
    frames: u32,
}

#[derive(Serialize, Deserialize)]
struct DocAnn {
    /// index into `images`
    image: usize,
    frame: u32,
    shape: SShape,
    tag: STag,
    /// role name, for reading the JSON by eye
    role: String,
    #[serde(default)]
    length_mm: Option<f64>,
    #[serde(default)]
    area_mm2: Option<f64>,
}

/// View to restore once a reopened series is on screen.
pub(super) struct NewdocPending {
    pub key: AKey,
    view: DocView,
    pub tries: u32,
}

fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    let t = t.trim_matches('_').to_string();
    if t.is_empty() { "image.dcm".into() } else { t.chars().take(72).collect() }
}

fn opts() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

/// Write the archive: the manifest, each image (name, bytes), and an optional preview PNG.
fn write_archive(path: &Path, manifest: &Manifest, images: &[(String, Vec<u8>)], preview: Option<Vec<u8>>) -> Result<(), String> {
    let tmp = path.with_extension("newdicom.part");
    {
        let file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zw = ZipWriter::new(file);
        zw.start_file(MANIFEST, opts()).map_err(|e| e.to_string())?;
        zw.write_all(serde_json::to_string_pretty(manifest).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
        if let Some(png) = preview {
            zw.start_file(PREVIEW, opts()).map_err(|e| e.to_string())?;
            zw.write_all(&png).map_err(|e| e.to_string())?;
        }
        for (name, bytes) in images {
            zw.start_file(name.clone(), opts()).map_err(|e| e.to_string())?;
            zw.write_all(bytes).map_err(|e| e.to_string())?;
        }
        zw.finish().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Read only the manifest — the archive's images are not touched (the "look inside" path).
fn read_manifest(path: &Path) -> Result<Manifest, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|e| format!(".newdicom(ZIP) 형식이 아닙니다: {e}"))?;
    let mut buf = String::new();
    zip.by_name(MANIFEST).map_err(|e| format!("manifest.json 이 없습니다: {e}"))?.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let m: Manifest = serde_json::from_str(&buf).map_err(|e| format!("manifest 형식이 다릅니다: {e}"))?;
    if m.format != FORMAT {
        return Err("newdicom 파일이 아닙니다".into());
    }
    Ok(m)
}

fn png_bytes(ci: &ColorImage) -> Option<Vec<u8>> {
    let (w, h) = (ci.size[0] as u32, ci.size[1] as u32);
    if w == 0 || h == 0 {
        return None;
    }
    let mut raw = Vec::with_capacity((w * h * 4) as usize);
    for p in &ci.pixels {
        raw.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
    }
    let img = image::RgbaImage::from_raw(w, h, raw)?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

impl ViewerApp {
    pub(super) fn is_newdoc_path(p: &Path) -> bool {
        p.extension().map(|e| e.eq_ignore_ascii_case("newdicom")).unwrap_or(false)
    }

    pub(super) fn newdoc_save_dialog(&mut self, vi: usize) {
        if self.views[vi].series_uid.is_none() || self.views[vi].stack.is_empty() {
            self.message = "저장할 영상이 없습니다. 시리즈를 먼저 여세요.".into();
            return;
        }
        let name = format!("{}.newdicom", file_safe(&self.views[vi].title));
        let Some(path) = rfd::FileDialog::new().set_file_name(&name).add_filter("newdicom", &["newdicom"]).save_file() else {
            return;
        };
        let path = if Self::is_newdoc_path(&path) { path } else { path.with_extension("newdicom") };
        self.message = match self.newdoc_save(vi, &path) {
            Ok(m) => m,
            Err(e) => format!("newdicom으로 저장하지 못했습니다: {e}"),
        };
    }

    /// Save the series of pane `vi`, with every annotation and the current view, as `.newdicom`.
    pub(super) fn newdoc_save(&mut self, vi: usize, path: &Path) -> Result<String, String> {
        let uid = self.views[vi].series_uid.clone().ok_or("시리즈가 없습니다")?;
        // unique source files, in display order
        let mut files: Vec<PathBuf> = Vec::new();
        for (k, _) in &self.views[vi].stack {
            match k {
                ImgKey::File(p) => {
                    if !files.contains(p) {
                        files.push(p.clone());
                    }
                }
                ImgKey::Demo(_) => return Err("파일에서 연 영상만 저장할 수 있습니다 (예시 영상은 저장할 수 없습니다)".into()),
            }
        }
        if files.is_empty() {
            return Err("저장할 영상 파일이 없습니다".into());
        }
        let file_index = |p: &Path| files.iter().position(|f| f == p).unwrap_or(0);
        // read each image's bytes
        let mut images: Vec<(String, Vec<u8>)> = Vec::new();
        let mut docimages: Vec<DocImage> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        for (i, p) in files.iter().enumerate() {
            let bytes = std::fs::read(p).map_err(|e| format!("{} 를 읽지 못했습니다: {e}", p.display()))?;
            let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| format!("image{i}.dcm"));
            let entry = format!("images/{:04}_{}", i, file_safe(&name));
            let frames = self.views[vi].stack.iter().filter(|(k, _)| matches!(k, ImgKey::File(q) if q == p)).count().max(1) as u32;
            docimages.push(DocImage { entry: entry.clone(), orig: p.display().to_string(), frames });
            images.push((entry, bytes));
        }
        // annotations on every (file, frame) of the stack
        let mut anns: Vec<DocAnn> = Vec::new();
        for (si, (k, frame)) in self.views[vi].stack.clone().iter().enumerate() {
            let ImgKey::File(p) = k else { continue };
            let (sx, sy) = self.views[vi].geoms.get(si).copied().flatten().map(|g| (g.col_sp, g.row_sp)).unwrap_or((1.0, 1.0));
            for a in self.annots.list(&(k.clone(), *frame)) {
                let (length_mm, area_mm2) = measure_dims(&a.shape, sx, sy);
                anns.push(DocAnn {
                    image: file_index(p),
                    frame: *frame,
                    shape: roi_file::to_s(&a.shape),
                    tag: roi_file::tag_to_s(&a.tag),
                    role: a.tag.role.name().to_string(),
                    length_mm,
                    area_mm2,
                });
            }
        }
        // where it came from
        let sref = self.lib.all_series().into_iter().find(|r| self.lib.series(*r).map(|s| s.uid == uid).unwrap_or(false));
        let mut source = crate::nifti::Source { series_uid: uid.clone(), modality: self.views[vi].modality.clone(), frame_of_ref: self.views[vi].frame_of_ref.clone(), ..Default::default() };
        if let Some(r) = sref {
            if let Some(s) = self.lib.series(r) {
                source.series_desc = s.desc.clone();
                source.series_number = s.number;
            }
            if let Some(st) = self.lib.study(r) {
                source.study_uid = st.uid.clone();
                source.study_date = st.date.clone();
                source.study_time = st.time.clone();
                source.study_desc = st.desc.clone();
            }
            if let Some(p) = self.lib.patient(r) {
                source.patient_id = p.id.clone();
                source.patient_name = p.name.clone();
                source.patient_sex = p.sex.clone();
                source.birth_date = p.birth.clone();
            }
        }
        // current view
        let v = &self.views[vi];
        let (cur_image, cur_frame) = v.stack.get(v.index).map(|(k, f)| (match k { ImgKey::File(p) => file_index(p), _ => 0 }, *f)).unwrap_or((0, 0));
        let view = DocView {
            wl: v.wl,
            zoom: v.zoom,
            pan: [v.pan.x, v.pan.y],
            rotate: v.rotate,
            flip_h: v.flip_h,
            flip_v: v.flip_v,
            invert: v.invert,
            cur_image,
            cur_frame,
        };
        // preview of the image on screen
        let preview = self.newdoc_preview(vi);
        if preview.is_none() {
            notes.push("미리보기 그림을 만들지 못했습니다".into());
        }
        let n_ann = anns.len();
        let manifest = Manifest {
            format: FORMAT.into(),
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            saved_utc: utc_now(),
            author: crate::license::AUTHOR.into(),
            copyright: crate::license::COPYRIGHT.into(),
            notice: "Proprietary. No reverse engineering or modification. See LICENSE.".into(),
            source,
            view,
            images: docimages,
            annotations: anns,
            analysis: serde_json::Value::Null,
            notes,
        };
        write_archive(path, &manifest, &images, preview)?;
        audit(&format!("newdicom 저장,{},영상 {}장 · 주석 {n_ann}개", path.display().to_string().replace(',', " "), files.len()));
        Ok(format!("newdicom으로 저장했습니다: 영상 {}장 · 측정/주석 {n_ann}개 — {}", files.len(), path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))
    }

    fn newdoc_preview(&mut self, vi: usize) -> Option<Vec<u8>> {
        let key = self.views[vi].current().cloned()?;
        let img = match self.dec.peek(&key.0) {
            Some(Entry::Ready(i)) => i,
            _ => match &key.0 {
                ImgKey::File(p) => std::sync::Arc::new(crate::dicom_load::decode_file(p).ok()?),
                ImgKey::Demo(_) => return None,
            },
        };
        let f = img.frames.get(key.1 as usize)?;
        let (c, w) = self.views[vi].wl.or(img.window).unwrap_or_else(|| crate::render::auto_window(f));
        png_bytes(&crate::render::thumbnail(f, c, w, img.monochrome1 ^ self.views[vi].invert, 256))
    }

    pub(super) fn newdoc_open(&mut self, path: &Path, ctx: &egui::Context) {
        match self.newdoc_load(path, ctx) {
            Ok(m) => self.message = m,
            Err(e) => self.message = format!("{} 를 열지 못했습니다: {e}", path.display()),
        }
    }

    fn newdoc_load(&mut self, path: &Path, ctx: &egui::Context) -> Result<String, String> {
        let m = read_manifest(path)?;
        // extract the images next to the program's data
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let stem = file_safe(&path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
        let dir = base.join("DicomViewer").join("newdicom").join(format!("{stem}-{}", m.saved_utc.replace([':', '-', ' '], "")));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
        let mut paths: Vec<PathBuf> = Vec::with_capacity(m.images.len());
        for im in &m.images {
            let name = Path::new(&im.entry).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "image.dcm".into());
            let out = dir.join(&name);
            if !out.is_file() {
                let mut entry = zip.by_name(&im.entry).map_err(|e| format!("{} 를 꺼내지 못했습니다: {e}", im.entry))?;
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                std::fs::write(&out, &bytes).map_err(|e| e.to_string())?;
            }
            paths.push(out);
        }
        if paths.is_empty() {
            return Err("파일 안에 영상이 없습니다".into());
        }
        // put the annotations back on the extracted images
        let mut restored = 0;
        for a in &m.annotations {
            let Some(p) = paths.get(a.image) else { continue };
            let Some(shape) = roi_file::from_s(a.shape.clone()) else { continue };
            let k: AKey = (ImgKey::File(p.clone()), a.frame);
            // do not pile duplicates if the same file is reopened
            let exists = self.annots.list(&k).iter().any(|e| same_shape(&e.shape, &shape));
            if !exists {
                self.annots.add_tagged(k, shape, roi_file::tag_from_s(&a.tag));
                restored += 1;
            }
        }
        self.annots.selected = None;
        // show the series and restore the view
        let cur = paths.get(m.view.cur_image).cloned().unwrap_or_else(|| paths[0].clone());
        self.focus_file = Some(cur.clone());
        self.newdoc_pending = Some(NewdocPending { key: (ImgKey::File(cur), m.view.cur_frame), view: m.view, tries: 0 });
        self.open_paths(vec![dir], ctx);
        audit(&format!("newdicom 열기,{},영상 {}장 · 주석 {restored}개", path.display().to_string().replace(',', " "), paths.len()));
        let who = if m.source.study_date.is_empty() { String::new() } else { format!(" · {}", m.source.study_date) };
        Ok(format!(
            "{} 를 열었습니다 — 영상 {}장, 측정/주석 {restored}개, 저장 {}{who}",
            path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            paths.len(),
            m.saved_utc
        ))
    }

    /// Once the saved image is on screen, put the view back (called each frame while pending).
    pub(super) fn newdoc_step(&mut self) {
        let Some(pv) = &mut self.newdoc_pending else { return };
        pv.tries += 1;
        if pv.tries > 60 * 120 {
            self.newdoc_pending = None;
            return;
        }
        if self.focus_file.is_some() {
            return; // the normal focus logic is still bringing the series in
        }
        let a = self.active;
        let Some(i) = self.views[a].stack.iter().position(|k| *k == pv.key) else {
            if self.lib.scanning == 0 && pv.tries > 600 {
                self.newdoc_pending = None;
            }
            return;
        };
        let pv = self.newdoc_pending.take().unwrap();
        let v = &mut self.views[a];
        v.index = i;
        v.wl = pv.view.wl;
        v.zoom = pv.view.zoom.max(0.05);
        v.pan = Vec2::new(pv.view.pan[0], pv.view.pan[1]);
        v.rotate = pv.view.rotate;
        v.flip_h = pv.view.flip_h;
        v.flip_v = pv.view.flip_v;
        v.invert = pv.view.invert;
        v.tex_sig = None;
        self.sync_from(a);
    }
}

/// Length (line / arrow) or area (box / ellipse / freehand) of a shape, in mm, if it has one.
fn measure_dims(shape: &Shape, sx: f64, sy: f64) -> (Option<f64>, Option<f64>) {
    match shape {
        Shape::Line(p, q) | Shape::Arrow(p, q) => {
            let d = (((p.x - q.x) as f64 * sx).powi(2) + ((p.y - q.y) as f64 * sy).powi(2)).sqrt();
            (Some(d), None)
        }
        _ if annot::is_area(shape) => (None, Some(annot::roi_area_px(shape) * sx * sy)),
        _ => (None, None),
    }
}

/// Rough equality, to avoid re-adding the same annotation when a file is reopened.
fn same_shape(a: &Shape, b: &Shape) -> bool {
    serde_json::to_string(&roi_file::to_s(a)).ok() == serde_json::to_string(&roi_file::to_s(b)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            format: FORMAT.into(),
            version: VERSION,
            app_version: "test".into(),
            saved_utc: "2026-12-17T00:00:00Z".into(),
            author: crate::license::AUTHOR.into(),
            copyright: crate::license::COPYRIGHT.into(),
            notice: "n".into(),
            source: crate::nifti::Source { series_uid: "2.25.1".into(), modality: "CT".into(), ..Default::default() },
            view: DocView { zoom: 2.0, cur_image: 1, cur_frame: 0, ..Default::default() },
            images: vec![
                DocImage { entry: "images/0000_a.dcm".into(), orig: "x/a.dcm".into(), frames: 1 },
                DocImage { entry: "images/0001_b.dcm".into(), orig: "x/b.dcm".into(), frames: 1 },
            ],
            annotations: vec![DocAnn { image: 1, frame: 0, shape: roi_file::to_s(&Shape::Rect(Pos2::new(1.0, 2.0), Pos2::new(5.0, 7.0))), tag: roi_file::tag_to_s(&Default::default()), role: "일반".into(), length_mm: None, area_mm2: Some(20.0) }],
            analysis: serde_json::Value::Null,
            notes: vec![],
        }
    }

    #[test]
    fn archive_round_trip_and_peek() {
        let dir = std::env::temp_dir().join(format!("dv-newdoc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("case.newdicom");
        let images = vec![("images/0000_a.dcm".to_string(), b"DICM-A-xxxxxxxx".to_vec()), ("images/0001_b.dcm".to_string(), b"DICM-B-yyyyyyyy".to_vec())];
        write_archive(&path, &manifest(), &images, Some(vec![1, 2, 3])).unwrap();

        // peek: read only the manifest, images not extracted
        let m = read_manifest(&path).unwrap();
        assert_eq!(m.format, FORMAT);
        assert_eq!(m.images.len(), 2);
        assert_eq!(m.annotations.len(), 1);
        assert_eq!(m.view.cur_image, 1);
        assert_eq!(m.author, crate::license::AUTHOR);

        // the entry list is available without decompressing the images
        let file = std::fs::File::open(&path).unwrap();
        let mut zip = ZipArchive::new(file).unwrap();
        let names: Vec<String> = zip.file_names().filter_map(|r| r.ok()).map(|s| s.to_string()).collect();
        assert!(names.contains(&MANIFEST.to_string()));
        assert!(names.contains(&PREVIEW.to_string()));
        assert!(names.iter().any(|n| n == "images/0001_b.dcm"));
        // one image read back on its own
        let mut buf = Vec::new();
        zip.by_name("images/0001_b.dcm").unwrap().read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"DICM-B-yyyyyyyy");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_other_zip() {
        let dir = std::env::temp_dir().join(format!("dv-newdoc2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plain.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut zw = ZipWriter::new(file);
        zw.start_file("hello.txt", opts()).unwrap();
        zw.write_all(b"not a newdicom").unwrap();
        zw.finish().unwrap();
        assert!(read_manifest(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
