//! `.BoneQuality` files (CT Bone tab): one JSON file with
//! * the image cut that was on screen (file + frame) and how it was shown (window, zoom, pan,
//!   rotation, flips),
//! * every Bone ROI in panel order with its label, shape and the HU / risk zone at saving,
//! * the DICOM file of the cut and of every image with an ROI, embedded (base64), so the file
//!   can be reopened when the original folder has moved.
//!
//! Opening one reads the original folder when it still exists (the whole series can be scrolled),
//! else the embedded files written to the program's data folder; shows the cut with the saved
//! view; puts the ROIs back (replacing Bone ROIs already on those images).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::*;
use crate::roi_file::{self, SShape};

const FORMAT: &str = "BoneQuality";
const VERSION: u32 = 1;
/// DICOM files larger than this are referenced only, not embedded
const EMBED_MAX: u64 = 40 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct BqFile {
    format: String,
    version: u32,
    app_version: String,
    saved_utc: String,
    contrast_adj: bool,
    heat_map: bool,
    cut: BqCut,
    rois: Vec<BqRoi>,
    images: Vec<BqImage>,
}

#[derive(Serialize, Deserialize)]
struct BqCut {
    path: String,
    frame: u32,
    series: String,
    /// place of the image in its series (1-based, as shown in the pane)
    image_no: usize,
    wl: Option<(f64, f64)>,
    zoom: f32,
    pan: [f32; 2],
    rotate: u8,
    flip_h: bool,
    flip_v: bool,
    invert: bool,
}

#[derive(Serialize, Deserialize)]
struct BqRoi {
    order: usize,
    label: String,
    path: String,
    frame: u32,
    shape: SShape,
    /// values at saving (contrast correction as in `contrast_adj`)
    hu_mean: Option<f64>,
    hu_sd: Option<f64>,
    pixels: usize,
    area_mm2: f64,
    risk: String,
}

#[derive(Serialize, Deserialize)]
struct BqImage {
    path: String,
    name: String,
    bytes: u64,
    /// the DICOM file, base64 (None when too large or unreadable)
    data: Option<String>,
}

pub(super) fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(super) fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub(super) fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut val = [255u8; 256];
    for (i, c) in B64.iter().enumerate() {
        val[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = val[c as usize];
        if v == 255 {
            return None;
        }
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn key_path(k: &AKey) -> Option<PathBuf> {
    match &k.0 {
        ImgKey::File(p) => Some(p.clone()),
        _ => None,
    }
}

impl ViewerApp {
    pub(super) fn bq_save_dialog(&mut self) {
        let a = self.active;
        let Some(key) = self.views[a].current().cloned() else {
            self.message = "저장할 영상이 없습니다.".into();
            return;
        };
        let name = {
            let t: String = self.views[a].title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            format!("{}-{}.BoneQuality", t.trim_matches('_').chars().take(40).collect::<String>(), self.views[a].index + 1)
        };
        let Some(path) = rfd::FileDialog::new().set_file_name(&name).add_filter("BoneQuality", &["BoneQuality"]).save_file() else { return };
        let path = if path.extension().map(|e| e.eq_ignore_ascii_case("BoneQuality")).unwrap_or(false) { path } else { path.with_extension("BoneQuality") };
        let _ = key;
        match self.bq_save(a, &path) {
            Ok(n) => self.message = format!("저장했습니다: {} (ROI {n}개)", path.display()),
            Err(e) => self.message = format!("저장하지 못했습니다: {e}"),
        }
    }

    /// Write the cut of pane `vi`, its view and every Bone ROI. Returns the number of ROIs.
    pub(super) fn bq_save(&mut self, vi: usize, path: &Path) -> Result<usize, String> {
        self.bone_rois_sync();
        let key = self.views[vi].current().cloned().ok_or("영상이 없습니다")?;
        let cut_path = key_path(&key).ok_or("파일에서 연 영상만 저장할 수 있습니다")?;
        let v = &self.views[vi];
        let cut = BqCut {
            path: cut_path.display().to_string(),
            frame: key.1,
            series: v.title.clone(),
            image_no: v.index + 1,
            wl: v.wl,
            zoom: v.zoom,
            pan: [v.pan.x, v.pan.y],
            rotate: v.rotate,
            flip_h: v.flip_h,
            flip_v: v.flip_v,
            invert: v.invert,
        };
        let shift = self.spinehu_shift();
        let mut rois = Vec::new();
        let mut files: Vec<PathBuf> = vec![cut_path.clone()];
        for (pos, (k, id)) in self.spinehu.order.clone().iter().enumerate() {
            let Some(p) = key_path(k) else { continue };
            let Some(a) = self.annots.list(k).iter().find(|a| a.id == *id) else { continue };
            let r = self.bone_roi_hu(k, *id);
            let mean = r.map(|r| r.mean - shift).filter(|m| m.is_finite());
            rois.push(BqRoi {
                order: pos + 1,
                label: self.bone_roi_name(*id),
                path: p.display().to_string(),
                frame: k.1,
                shape: roi_file::to_s(&a.shape),
                hu_mean: mean,
                hu_sd: r.map(|r| r.sd),
                pixels: r.map(|r| r.n).unwrap_or(0),
                area_mm2: r.map(|r| r.area_mm2).unwrap_or(0.0),
                risk: mean.map(|m| spinehu::risk_words(crate::bonehu::zone_of(m)).to_string()).unwrap_or_default(),
            });
            if !files.contains(&p) {
                files.push(p);
            }
        }
        let images = files
            .iter()
            .map(|p| {
                let bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                let data = if bytes > 0 && bytes <= EMBED_MAX { std::fs::read(p).ok().map(|d| b64_encode(&d)) } else { None };
                BqImage { path: p.display().to_string(), name: p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), bytes, data }
            })
            .collect();
        let f = BqFile {
            format: FORMAT.into(),
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            saved_utc: utc_now(),
            contrast_adj: self.spinehu.contrast_adj,
            heat_map: self.spinehu.overlay,
            cut,
            rois,
            images,
        };
        let n = f.rois.len();
        let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("BoneQuality.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        audit(&format!("BoneQuality 저장,{},ROI {n}개", path.display().to_string().replace(',', " ")));
        Ok(n)
    }

    pub(super) fn bq_open_dialog(&mut self, ctx: &egui::Context) {
        if let Some(p) = rfd::FileDialog::new().add_filter("BoneQuality", &["BoneQuality"]).pick_file() {
            self.bq_open(&p, ctx);
        }
    }

    pub(super) fn is_bq_path(p: &Path) -> bool {
        p.is_file() && p.extension().map(|e| e.eq_ignore_ascii_case("BoneQuality")).unwrap_or(false)
    }

    pub(super) fn bq_open(&mut self, path: &Path, ctx: &egui::Context) {
        match self.bq_load(path, ctx) {
            Ok(msg) => self.message = msg,
            Err(e) => self.message = format!("{} 를 열지 못했습니다: {e}", path.display()),
        }
    }

    fn bq_load(&mut self, path: &Path, ctx: &egui::Context) -> Result<String, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let f: BqFile = serde_json::from_str(&text).map_err(|e| format!("형식이 다릅니다 ({e})"))?;
        if f.format != FORMAT {
            return Err("BoneQuality 파일이 아닙니다".into());
        }
        // where each image is now: the original file, else the embedded copy
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let stem: String = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let dir = base.join("DicomViewer").join("BoneQuality").join(format!("{stem}-{}", f.saved_utc.replace([':', '-'], "")));
        let mut map: HashMap<String, PathBuf> = HashMap::new();
        let mut embedded = 0;
        for im in &f.images {
            let orig = PathBuf::from(&im.path);
            if orig.is_file() {
                map.insert(im.path.clone(), orig);
                continue;
            }
            let Some(data) = im.data.as_deref().and_then(b64_decode) else { continue };
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let name = if im.name.is_empty() { format!("image{}.dcm", map.len()) } else { im.name.clone() };
            let out = dir.join(name);
            std::fs::write(&out, data).map_err(|e| e.to_string())?;
            map.insert(im.path.clone(), out);
            embedded += 1;
        }
        let cut_path = map.get(&f.cut.path).cloned().ok_or("영상 파일이 없고 파일 안에도 들어 있지 않습니다")?;
        // ROIs: replace the Bone ROIs already on those images
        let mut keys: Vec<AKey> = Vec::new();
        for r in &f.rois {
            if let Some(p) = map.get(&r.path) {
                let k: AKey = (ImgKey::File(p.clone()), r.frame);
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        for k in &keys {
            let ids: Vec<u64> = self.annots.list(k).iter().filter(|a| a.tag.role == Role::Bone).map(|a| a.id).collect();
            for id in ids {
                self.annots.delete(k, id);
            }
        }
        self.bone_rois_sync();
        let mut rois = f.rois.iter().collect::<Vec<_>>();
        rois.sort_by_key(|r| r.order);
        let mut new_order: Vec<(AKey, u64)> = Vec::new();
        for r in rois {
            let Some(p) = map.get(&r.path) else { continue };
            let Some(shape) = roi_file::from_s(r.shape.clone()) else { continue };
            let k: AKey = (ImgKey::File(p.clone()), r.frame);
            let id = self.annots.add_tagged(k.clone(), shape, RoiTag { role: Role::Bone, ..Default::default() });
            self.spinehu.labels.insert(id, r.label.clone());
            new_order.push((k, id));
        }
        self.annots.selected = None;
        // the loaded ROIs first, in their saved order, then any others
        self.bone_rois_sync();
        self.spinehu.order.retain(|x| !new_order.contains(x));
        new_order.extend(self.spinehu.order.drain(..));
        self.spinehu.order = new_order;
        self.spinehu.contrast_adj = f.contrast_adj;
        self.spinehu.overlay = f.heat_map;
        self.spinehu.reset_textures();
        // read the series (the original folder when it is there) and show the cut
        let folder = PathBuf::from(&f.cut.path).parent().map(|d| d.to_path_buf()).filter(|d| d.is_dir() && cut_path == PathBuf::from(&f.cut.path));
        let open: Vec<PathBuf> = match folder {
            Some(d) => vec![d],
            None => {
                let mut v: Vec<PathBuf> = map.values().cloned().collect();
                v.sort();
                v.dedup();
                v
            }
        };
        self.focus_file = Some(cut_path.clone());
        self.spinehu.pending = Some(spinehu::PendingView {
            key: (ImgKey::File(cut_path), f.cut.frame),
            wl: f.cut.wl,
            zoom: f.cut.zoom,
            pan: Vec2::new(f.cut.pan[0], f.cut.pan[1]),
            rotate: f.cut.rotate,
            flip_h: f.cut.flip_h,
            flip_v: f.cut.flip_v,
            invert: f.cut.invert,
            tries: 0,
        });
        self.open_paths(open, ctx);
        self.select_tab(RibbonTab::SpineHu);
        self.spinehu.show = true;
        self.panel_ctx = PanelCtx::SpineHu;
        audit(&format!("BoneQuality 열기,{},ROI {}개", path.display().to_string().replace(',', " "), f.rois.len()));
        Ok(format!(
            "{} 를 열었습니다 — ROI {}개, 저장 {}{}",
            path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            f.rois.len(),
            f.saved_utc,
            if embedded > 0 { format!(" (원본 폴더가 없어 파일 안의 영상 {embedded}장을 씀)") } else { String::new() }
        ))
    }

    /// Once the cut of a reopened file is on screen, put its view back.
    pub(super) fn bq_step(&mut self) {
        let Some(pv) = &mut self.spinehu.pending else { return };
        pv.tries += 1;
        if pv.tries > 60 * 120 {
            self.spinehu.pending = None;
            return;
        }
        if self.focus_file.is_some() {
            return;
        }
        let a = self.active;
        let Some(i) = self.views[a].stack.iter().position(|k| *k == pv.key) else {
            if self.lib.scanning == 0 && pv.tries > 600 {
                self.spinehu.pending = None;
            }
            return;
        };
        let pv = self.spinehu.pending.take().unwrap();
        let v = &mut self.views[a];
        v.index = i;
        v.wl = pv.wl;
        v.zoom = pv.zoom;
        v.pan = pv.pan;
        v.rotate = pv.rotate;
        v.flip_h = pv.flip_h;
        v.flip_v = pv.flip_v;
        v.invert = pv.invert;
        v.tex_sig = None;
        self.sync_from(a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for n in 0..20usize {
            let d: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&d)).unwrap(), d);
        }
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
    }
}
