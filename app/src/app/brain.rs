//! CT Brain tab (analysis module): brain volume, ventricles / Evans index, midline shift,
//! hydrocephalus vs. atrophy reading, acute hemorrhage candidates with voxel volume and ABC/2,
//! compared live with literature reference values built into the program (graphs work offline).
//! Rules are in `crate::brain` and `crate::bleed`; this file runs them over the series in the
//! background, colours the current slice and draws the panel.

use super::*;
use crate::bleed::{self, Bleed};
use crate::brain::{self, BClass, Closing, Evans, Orient, Pattern, Settings, Sex, SliceResult, SliceSummary, Totals, Tri};

/// Widening steps tried on slices whose skull ring is open (foramina, posterior fossa), mm.
const CLOSE_STEPS: [f64; 3] = [3.0, 5.0, 8.0];

struct BrainJob {
    vi: usize,
    uid: String,
    title: String,
    sig: u64,
    /// stack indices of the axial images, in order along the normal
    order: Vec<usize>,
    dz: f64,
    next: usize,
    waited: u32,
    out: Vec<SliceSummary>,
    /// grid of the series (width, column / row spacing)
    grid: Option<(usize, usize, f64, f64)>,
    /// second pass: positions still to try with a closed ring, and the direction
    pass2: Vec<(usize, isize)>,
    in_pass2: bool,
    /// the slices stacked into a volume (for the coronal reformat of the cognition view)
    vol: Option<crate::cog::Vol>,
    /// +1 when the slice order runs towards the top of the head
    up: f64,
}

pub(super) struct BrainRun {
    pub uid: String,
    pub title: String,
    pub sig: u64,
    pub slices: Vec<SliceSummary>,
    pub totals: Totals,
    pub bleeds: Vec<Bleed>,
    /// stack index → (pixel, bleed number) of every grouped voxel, for the overlay
    pub bleed_px: HashMap<usize, Vec<(u32, u16)>>,
    pub grid: (usize, usize, f64, f64),
    pub vol: Option<Rc<crate::cog::Vol>>,
    /// midsagittal plane from the cavity's mirror symmetry (the ideal midline of every slice)
    pub msp: Option<crate::cog::Plane>,
    /// totals as measured automatically (`totals` holds the manual Evans / midline when set)
    pub auto_totals: Totals,
    /// this scan's parenchyma median HU, and how far the blood thresholds were raised for it
    pub pref: Option<f64>,
    pub hu_shift: f64,
}

impl BrainRun {
    /// closing used for the slice at this stack index (the overlay must use the same)
    pub fn closing_of(&self, stack_index: usize) -> Closing {
        self.slices.iter().find(|s| s.stack_index == stack_index).map(|s| s.closing).unwrap_or_default()
    }
}

pub(super) struct BrainState {
    /// screen position of the first Evans marker last drawn (test hook)
    pub marker0: Option<Pos2>,
    pub show: bool,
    pub overlay: bool,
    pub lines: bool,
    pub show_bleed: bool,
    pub show_excluded: bool,
    /// continuous HU view (one-hue blood ramp) instead of the class colours
    pub hu_view: bool,
    pub go_done: bool,
    pub alpha: f32,
    pub st: Settings,
    pub hide: std::collections::HashSet<u8>,
    /// age / sex typed in the panel (else from the DICOM header)
    pub age_manual: Option<f64>,
    pub sex_manual: Option<Sex>,
    job: Option<BrainJob>,
    pub run: Option<BrainRun>,
    pub note: String,
    cache: RefCell<HashMap<AKey, (u64, Rc<SliceResult>)>>,
    pub fit: brain::BpfFit,
    /// 0 = volumes / hemorrhage, 1 = findings related to cognition
    pub mode: u8,
    pub cog: super::cogpanel::CogState,
    /// Evans lines / midline / septum placed by hand, one entry per (series, slice): editing a
    /// second slice never resets the first, and a run of another series keeps them
    pub manual: Vec<ManualEvans>,
    /// series uid → stack index of the hand-placed slice chosen as the series' Evans value
    /// (else the hand-placed slice with the largest index)
    pub manual_rep: HashMap<String, usize>,
    /// the markers can be dragged
    pub edit: bool,
}

/// Hand-placed Evans measurement on one slice, image pixels: frontal horns a/b, inner skull a/b,
/// midline a/b, septum.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ManualEvans {
    pub uid: String,
    pub stack_index: usize,
    pub p: [(f32, f32); 7],
}

pub(super) const MARKER_NAMES: [&str; 7] = ["전각 오른쪽 끝", "전각 왼쪽 끝", "두개 안쪽 오른쪽", "두개 안쪽 왼쪽", "중심선 앞", "중심선 뒤", "투명중격"];

impl Default for BrainState {
    fn default() -> Self {
        BrainState {
            marker0: None,
            show: true,
            overlay: true,
            lines: true,
            show_bleed: true,
            hu_view: false,
            go_done: false,
            show_excluded: false,
            alpha: 0.45,
            st: Settings::default(),
            // brain parenchyma and the raw hyperdense class are not painted: the grouped
            // hemorrhages are drawn instead
            hide: [BClass::Brain as u8, BClass::Dense as u8].into_iter().collect(),
            age_manual: None,
            sex_manual: None,
            job: None,
            run: None,
            note: String::new(),
            cache: RefCell::new(HashMap::new()),
            fit: brain::bpf_fit(),
            mode: 0,
            cog: Default::default(),
            manual: Vec::new(),
            manual_rep: HashMap::new(),
            edit: false,
        }
    }
}

impl BrainState {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn manual_at(&self, uid: &str, stack_index: usize) -> Option<&ManualEvans> {
        self.manual.iter().find(|m| m.uid == uid && m.stack_index == stack_index)
    }
    fn manual_at_mut(&mut self, uid: &str, stack_index: usize) -> Option<&mut ManualEvans> {
        self.manual.iter_mut().find(|m| m.uid == uid && m.stack_index == stack_index)
    }
    /// hand-placed slices of one series, in slice order
    pub fn manual_of(&self, uid: &str) -> Vec<ManualEvans> {
        let mut v: Vec<ManualEvans> = self.manual.iter().filter(|m| m.uid == uid).cloned().collect();
        v.sort_by_key(|m| m.stack_index);
        v
    }
}

pub(super) fn settings_sig(s: &Settings) -> u64 {
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    s.sig().hash(&mut hs);
    hs.finish()
}

const OK: Color32 = Color32::from_rgb(90, 190, 120);
const WARN: Color32 = Color32::from_rgb(240, 170, 70);
const BAD: Color32 = Color32::from_rgb(235, 90, 80);
const GREY: Color32 = Color32::from_rgb(150, 150, 160);

impl ViewerApp {
    fn pane_is_ct_brain(&self, vi: usize) -> bool {
        let v = &self.views[vi];
        v.kind == MapKind::Ct || v.modality == "CT"
    }

    /// Patient anterior and left in image pixel axes, from the DICOM orientation (LPS: patient
    /// anterior = −y, patient left = +x).
    fn brain_orient(g: Option<Geom>) -> Option<Orient> {
        let g = g?;
        let ant = (-g.row[1], -g.col[1]);
        let left = (g.row[0], g.col[0]);
        ((ant.0 * ant.0 + ant.1 * ant.1).sqrt() > 0.5 && (left.0 * left.0 + left.1 * left.1).sqrt() > 0.5).then_some(Orient { ant, left })
    }

    /// Settings plus every inner-skull outline drawn on the series of pane `vi`: a new outline
    /// starts the analysis again.
    fn brain_run_sig(&self, vi: usize) -> u64 {
        let mut hs = std::collections::hash_map::DefaultHasher::new();
        settings_sig(&self.brain.st).hash(&mut hs);
        for k in &self.views[vi].stack {
            for a in self.annots.list(k).iter().filter(|a| a.tag.role == Role::Skull) {
                a.id.hash(&mut hs);
                format!("{:?}", a.shape).hash(&mut hs);
            }
        }
        hs.finish()
    }

    /// Outline drawn with the "두개 안쪽 경계" role on this image: the slice's HU with the outline
    /// burnt in as bone (2 pixels wide) and everything outside it set to air, so the ordinary
    /// analysis takes the inside as the intracranial cavity.
    fn brain_drawn_skull(&self, key: &AKey, w: usize, h: usize, px: &[f32]) -> Option<Vec<f32>> {
        let poly: Vec<Pos2> = self.annots.list(key).iter().rev().find_map(|a| {
            if a.tag.role != Role::Skull {
                return None;
            }
            match &a.shape {
                Shape::Poly(p) if p.len() >= 3 => Some(p.clone()),
                Shape::Ellipse(p, q) => {
                    let (c, rx, ry) = (Pos2::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0), (q.x - p.x).abs() / 2.0, (q.y - p.y).abs() / 2.0);
                    Some((0..72).map(|k| {
                        let t = k as f32 / 72.0 * std::f32::consts::TAU;
                        Pos2::new(c.x + rx * t.cos(), c.y + ry * t.sin())
                    }).collect())
                }
                _ => None,
            }
        })?;
        let inside = |x: f32, y: f32| -> bool {
            let mut c = false;
            let n = poly.len();
            let mut j = n - 1;
            for i in 0..n {
                let (a, b) = (poly[i], poly[j]);
                if (a.y > y) != (b.y > y) && x < (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x {
                    c = !c;
                }
                j = i;
            }
            c
        };
        let mut out = vec![-1000.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                if inside(x as f32 + 0.5, y as f32 + 0.5) {
                    out[y * w + x] = px[y * w + x];
                }
            }
        }
        // the outline itself as bone
        let n = poly.len();
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            let steps = (a.distance(b) * 2.0).ceil().max(1.0) as usize;
            for k in 0..=steps {
                let p = a + (b - a) * (k as f32 / steps as f32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (x, y) = (p.x.floor() as i64 + dx, p.y.floor() as i64 + dy);
                        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                            out[y as usize * w + x as usize] = 1000.0;
                        }
                    }
                }
            }
        }
        Some(out)
    }

    /// The analysis of one image (cached), or a message.
    pub(super) fn brain_slice(&self, key: &AKey, geom: Option<Geom>, closing: Closing) -> Result<Rc<SliceResult>, String> {
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (settings_sig(&self.brain.st), closing.close_mm.to_bits(), closing.expect.map(|e| [e.0.to_bits(), e.1.to_bits(), e.2.to_bits()])).hash(&mut hs);
            // a drawn inner-skull outline changes the result
            for a in self.annots.list(key).iter().filter(|a| a.tag.role == Role::Skull) {
                a.id.hash(&mut hs);
                format!("{:?}", a.shape).hash(&mut hs);
            }
            hs.finish()
        };
        if let Some((s, r)) = self.brain.cache.borrow().get(key) {
            if *s == sig {
                return Ok(r.clone());
            }
        }
        let img = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => img,
            Entry::Ready(_) => return Err("빈 영상".into()),
            Entry::Loading => return Err("불러오는 중...".into()),
            Entry::Failed(r) => return Err(r),
        };
        let r = Rc::new(self.brain_slice_img(key, &img, geom, closing)?);
        let mut c = self.brain.cache.borrow_mut();
        if c.len() > 16 {
            c.clear();
        }
        c.insert(key.clone(), (sig, r.clone()));
        Ok(r)
    }

    /// One slice analysed from a decoded image (no cache), with a drawn skull outline if any.
    pub(super) fn brain_slice_img(&self, key: &AKey, img: &Image, geom: Option<Geom>, closing: Closing) -> Result<SliceResult, String> {
        if img.frames.is_empty() {
            return Err("빈 영상".into());
        }
        let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
        let Pixels::Mono(px) = &f.pixels else { return Err("컬러 영상은 분석하지 않습니다".into()) };
        let (sx, sy) = match geom {
            Some(g) => (g.col_sp, g.row_sp),
            None => img.pixel_spacing.map(|(r, c)| (c, r)).unwrap_or((1.0, 1.0)),
        };
        let (fw, fh) = (f.width as usize, f.height as usize);
        let drawn = self.brain_drawn_skull(key, fw, fh, px);
        let src: &[f32] = drawn.as_deref().unwrap_or(px);
        Ok(brain::analyze_slice(src, fw, fh, sx, sy, Self::brain_orient(geom), &self.brain.st, closing))
    }

    /// The slice shown in pane `vi`, analysed the way the series run analysed it.
    fn brain_current(&self, vi: usize) -> Option<Result<Rc<SliceResult>, String>> {
        let key = self.views[vi].current()?.clone();
        let idx = self.views[vi].index;
        let geom = self.views[vi].geoms.get(idx).copied().flatten();
        let closing = match &self.brain.run {
            Some(r) if self.views[vi].series_uid.as_deref() == Some(r.uid.as_str()) => r.closing_of(idx),
            _ => Closing::default(),
        };
        Some(self.brain_slice(&key, geom, closing))
    }

    /// Start (or restart) the series walk on the CT series of pane `vi`.
    pub(super) fn brain_start(&mut self, vi: usize) {
        if !self.pane_is_ct_brain(vi) {
            self.brain.note = "CT 시리즈를 고른 창에서 실행하세요 (지금 창은 CT가 아닙니다).".into();
            return;
        }
        let v = &self.views[vi];
        let Some(uid) = v.series_uid.clone() else { return };
        let cur = v.geoms.get(v.index).copied().flatten();
        if let Some(c) = cur {
            if c.normal()[2].abs() < 0.8 {
                self.brain.note = "축상(axial) 영상이 필요합니다. 이 시리즈는 시상·관상면입니다.".into();
                return;
            }
        }
        let mut order: Vec<usize> = (0..v.stack.len())
            .filter(|i| match (cur, v.geoms.get(*i).copied().flatten()) {
                (Some(c), Some(g)) => g.parallel_to(&c) && g.rows == c.rows && g.cols == c.cols,
                (None, _) => true,
                _ => false,
            })
            .collect();
        let mut dz = 5.0;
        let up = cur.map(|c| if c.normal()[2] < 0.0 { -1.0 } else { 1.0 }).unwrap_or(1.0);
        if let Some(c) = cur {
            let n = c.normal();
            order.sort_by(|a, b| {
                let (pa, pb) = (v.geoms[*a].map(|g| g.position_along(n)).unwrap_or(0.0), v.geoms[*b].map(|g| g.position_along(n)).unwrap_or(0.0));
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            });
            // two images at one position (e.g. two reconstructions): keep one
            order.dedup_by(|a, b| match (v.geoms[*a], v.geoms[*b]) {
                (Some(ga), Some(gb)) => (ga.position_along(n) - gb.position_along(n)).abs() < 0.05,
                _ => false,
            });
            let mut d: Vec<f64> = order.windows(2).filter_map(|w| Some((v.geoms[w[1]]?.position_along(n) - v.geoms[w[0]]?.position_along(n)).abs())).filter(|d| *d > 1e-3).collect();
            d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            if let Some(m) = d.get(d.len() / 2) {
                dz = *m;
            }
        } else if let Some(img) = &v.last_image {
            dz = img.slice_thickness.unwrap_or(5.0);
        }
        if order.is_empty() {
            self.brain.note = "분석할 영상이 없습니다.".into();
            return;
        }
        let sig = self.brain_run_sig(vi);
        self.brain.note.clear();
        audit(&format!("CT Brain 분석 시작,{},", v.title.replace(',', " ")));
        self.brain.job = Some(BrainJob { vi, uid, title: v.title.clone(), sig, order, dz, next: 0, waited: 0, out: Vec::new(), grid: None, pass2: Vec::new(), in_pass2: false, vol: None, up });
    }

    /// One slice of the job; Ok(true) = done, Ok(false) = wait for the image.
    fn brain_job_slice(&mut self, job: &mut BrainJob, pos: usize, closing: Closing) -> Result<Option<Rc<SliceResult>>, String> {
        let si = job.order[pos];
        let (key, geom) = {
            let v = &self.views[job.vi];
            (v.stack[si].clone(), v.geoms.get(si).copied().flatten())
        };
        match self.brain_slice(&key, geom, closing) {
            Ok(r) => {
                if job.grid.is_none() {
                    job.grid = Some((r.w, r.h, r.sx, r.sy));
                }
                job.waited = 0;
                Ok(Some(r))
            }
            Err(e) if e.contains("불러오는") => {
                let _ = self.dec.get(&key.0, true);
                job.waited += 1;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Fit the midsagittal plane to the stacked cavity and redraw every slice's ideal midline and
    /// septum shift from it (one plane for the whole head instead of one axis per slice, which
    /// a tilted head or an asymmetric slice can turn).
    fn brain_fit_midline(&mut self, job: &mut BrainJob) -> Option<crate::cog::Plane> {
        let v = job.vol.as_ref()?;
        let (_, _, sx, sy) = job.grid?;
        // start: the mean of the slices' left axes, through their centres
        let axes: Vec<brain::Axes> = job.out.iter().filter(|s| s.closed).filter_map(|s| s.axes).collect();
        if axes.len() < 3 {
            return None;
        }
        let (lx, ly) = axes.iter().fold((0.0, 0.0), |a, x| (a.0 + x.left.0, a.1 + x.left.1));
        let l = (lx * lx + ly * ly).sqrt().max(1e-9);
        let (lx, ly) = (lx / l, ly / l);
        // axes mm (pixel index × spacing) → volume mm (+ half a pixel)
        let d0 = axes.iter().map(|a| lx * (a.c.0 + 0.5 * sx) + ly * (a.c.1 + 0.5 * sy)).sum::<f64>() / axes.len() as f64;
        let plane = crate::cog::midsagittal(v, [lx, ly, 0.0], d0)?;
        let dz = job.dz;
        for (k, s) in job.out.iter_mut().enumerate() {
            let Some(e) = s.evans.as_mut() else { continue };
            let zmm = (k as f64 + 0.5) * dz;
            let Some(((px, py), (dx, dy))) = plane.line_on(zmm) else { continue };
            // keep the old line's length: project its ends onto the new line (pixels = volume mm / spacing)
            let proj = |q: (f32, f32)| {
                let (qx, qy) = (q.0 as f64 * sx, q.1 as f64 * sy);
                let t = (qx - px) * dx + (qy - py) * dy;
                (((px + dx * t) / sx) as f32, ((py + dy * t) / sy) as f32)
            };
            e.midline.a = proj(e.midline.a);
            e.midline.b = proj(e.midline.b);
            if let Some(sp) = e.septum {
                e.shift_mm = Some(plane.signed_mm(sp.0 as f64 * sx, sp.1 as f64 * sy, zmm));
            }
        }
        Some(plane)
    }

    /// Evans / midline: hand adjustment, candidate slices, the midsagittal plane.
    fn brain_evans_tools(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.brain.run else { return };
        let vi = self.active;
        let idx = self.views[vi].index;
        let manual = self.brain.manual_at(&run.uid, idx).cloned();
        let manual_all: Vec<(usize, f64, f64)> = {
            let mut v = Vec::new();
            for m in self.brain.manual_of(&run.uid) {
                if let Some(s) = run.slices.iter().find(|s| s.stack_index == m.stack_index) {
                    let e = Self::manual_evans(&m, run.grid.2, run.grid.3, s.axes.map(|a| a.left).unwrap_or((1.0, 0.0)));
                    v.push((m.stack_index, e.index(), e.shift_mm.unwrap_or(0.0)));
                }
            }
            v
        };
        let rep_slice = run.totals.evans.map(|(_, k, _)| run.slices[k].stack_index);
        let uid = run.uid.clone();
        // the 5 slices with the largest automatic Evans index
        let mut cand: Vec<(f64, usize, f64)> = run.slices.iter().filter_map(|s| s.evans.map(|e| (e.index(), s.stack_index, e.shift_mm.unwrap_or(0.0)))).collect();
        cand.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        cand.truncate(5);
        let msp = run.msp;
        let mut goto = None;
        let mut start = false;
        let mut clear = false;
        let mut remove: Option<usize> = None;
        let mut pin: Option<usize> = None;
        egui::Frame::none().fill(Color32::from_rgb(24, 28, 36)).rounding(5.0).inner_margin(6.0).show(ui, |ui| {
            ui.label(RichText::new("Evans · 중심선 확인/수정").strong());
            ui.horizontal_wrapped(|ui| {
                match &manual {
                    Some(m) => {
                        ui.label(RichText::new(format!("수동 측정: {}번 영상", m.stack_index + 1)).color(Color32::from_rgb(255, 230, 60)));
                        ui.checkbox(&mut self.brain.edit, "마커 이동").on_hover_text("영상 위 7개 점(전각 양끝, 두개 안쪽 양끝, 중심선 앞뒤, 투명중격)을 끌어 옮깁니다");
                        if ui.small_button("이 영상 자동선으로 다시").on_hover_text("이 영상의 마커만 자동 선 위치로 되돌립니다 (다른 영상의 수동 측정은 그대로)").clicked() {
                            start = true;
                        }
                        if ui.small_button("이 영상 수동 측정 삭제").clicked() {
                            remove = Some(m.stack_index);
                        }
                    }
                    None => {
                        if ui.button("✋ 이 영상에서 직접 조정").on_hover_text("지금 보이는 영상의 자동 측정선을 출발점으로, 마커를 끌어 고칩니다. 고친 값이 Evans index와 중심선 이동을 대신합니다. 다른 영상에서 고친 값은 그대로 남습니다").clicked() {
                            start = true;
                        }
                    }
                }
                if !manual_all.is_empty() && ui.small_button("모두 자동으로 되돌리기").on_hover_text("이 시리즈의 수동 측정을 모두 지웁니다").clicked() {
                    clear = true;
                }
            });
            if !manual_all.is_empty() {
                ui.label(RichText::new(format!("수동 측정 영상 {}장 — ★ = 시리즈 Evans 값으로 쓰는 영상 (지정하지 않으면 가장 큰 값)", manual_all.len())).small());
                for (si, ei, sh) in &manual_all {
                    ui.horizontal(|ui| {
                        let star = rep_slice == Some(*si);
                        if ui.selectable_label(*si == idx, RichText::new(format!("{}{}번  Evans {:.3} · 중심선 {:+.1} mm", if star { "★ " } else { "" }, si + 1, ei, sh)).small()).on_hover_text("그 영상으로 이동").clicked() {
                            goto = Some(*si);
                        }
                        if !star && ui.small_button("대표로").on_hover_text("이 영상의 값을 시리즈 Evans index로 씁니다").clicked() {
                            pin = Some(*si);
                        }
                        if ui.small_button("✖").on_hover_text("이 영상의 수동 측정만 지웁니다").clicked() {
                            remove = Some(*si);
                        }
                    });
                }
            }
            if !cand.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("자동 Evans 큰 순:").small());
                    for (ei, si, _) in &cand {
                        if ui.selectable_label(*si == idx, RichText::new(format!("{}번 {:.3}", si + 1, ei)).small()).on_hover_text("그 영상으로 이동 — 전각(frontal horn)이 맞게 잡혔는지 확인").clicked() {
                            goto = Some(*si);
                        }
                    }
                });
                ui.label(RichText::new("Evans index는 전각(앞뿔)의 최대 폭입니다. 몸통·뒤뿔을 잡았거나 다른 높이면 맞는 영상으로 가서 [직접 조정]하세요.").small().weak());
            }
            match msp {
                Some(p) => {
                    let tilt = p.n[2].asin().to_degrees();
                    ui.label(
                        RichText::new(format!(
                            "중심선: 두개강 좌우 대칭면(3D)에서 — 대칭 일치 {:.1}% (슬라이스별 장축 {:.1}%), 면 기울기 {:+.1}°",
                            p.score * 100.0,
                            p.start_score * 100.0,
                            tilt
                        ))
                        .small(),
                    )
                    .on_hover_text("두개강(두개골 안쪽)을 어떤 면에 비춰 겹치는 비율이 가장 큰 면을 머리 전체에서 하나 찾습니다. 뇌가 밀려도 두개골은 그대로이므로 '원래 중심선' 기준이 됩니다. 두개골 자체가 비대칭이면 틀릴 수 있어 직접 조정할 수 있습니다.");
                }
                None => {
                    ui.label(RichText::new("중심선: 슬라이스별 두개강 장축 (대칭면을 구하지 못함 — 다시 계산 필요할 수 있음)").small().weak());
                }
            }
        });
        if let Some(si) = goto {
            self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
            self.sync_from(vi);
        }
        if clear {
            self.brain_manual_clear();
        } else if let Some(si) = remove {
            self.brain_manual_remove(&uid, si);
        } else if let Some(si) = pin {
            self.brain.manual_rep.insert(uid.clone(), si);
            self.brain_apply_manual();
        } else if start {
            self.brain_manual_start(vi);
        }
        ui.add_space(4.0);
    }

    /// Start hand placement on the shown slice, from its automatic lines.
    pub(super) fn brain_manual_start(&mut self, vi: usize) {
        let Some(run) = &self.brain.run else { return };
        if self.views[vi].series_uid.as_deref() != Some(run.uid.as_str()) {
            self.brain.note = "결과와 같은 시리즈의 창에서 하세요.".into();
            return;
        }
        let idx = self.views[vi].index;
        let auto = run.slices.iter().find(|s| s.stack_index == idx).and_then(|s| s.evans);
        let (w, h) = (run.grid.0 as f32, run.grid.1 as f32);
        let p = match auto {
            Some(e) => [e.horns.a, e.horns.b, e.skull.a, e.skull.b, e.midline.a, e.midline.b, e.septum.unwrap_or(((e.horns.a.0 + e.horns.b.0) / 2.0, (e.horns.a.1 + e.horns.b.1) / 2.0))],
            None => {
                let (cx, cy) = (w / 2.0, h / 2.0);
                [(cx - w * 0.12, cy - h * 0.12), (cx + w * 0.12, cy - h * 0.12), (cx - w * 0.35, cy), (cx + w * 0.35, cy), (cx, cy - h * 0.4), (cx, cy + h * 0.4), (cx, cy - h * 0.12)]
            }
        };
        let uid = run.uid.clone();
        match self.brain.manual_at_mut(&uid, idx) {
            Some(m) => m.p = p,
            None => self.brain.manual.push(ManualEvans { uid, stack_index: idx, p }),
        }
        self.brain.edit = true;
        self.brain.lines = true;
        self.brain_apply_manual();
        audit(&format!("CT Brain Evans 수동 측정 시작,{},", idx + 1));
    }

    /// Remove every hand-placed slice of the shown run's series.
    pub(super) fn brain_manual_clear(&mut self) {
        self.brain.edit = false;
        if let Some(run) = self.brain.run.as_mut() {
            let uid = run.uid.clone();
            self.brain.manual.retain(|m| m.uid != uid);
            self.brain.manual_rep.remove(&uid);
            run.totals = run.auto_totals.clone();
        }
    }

    /// Remove the hand placement of one slice; the others stay.
    pub(super) fn brain_manual_remove(&mut self, uid: &str, stack_index: usize) {
        self.brain.manual.retain(|m| !(m.uid == uid && m.stack_index == stack_index));
        if self.brain.manual_rep.get(uid) == Some(&stack_index) {
            self.brain.manual_rep.remove(uid);
        }
        self.brain_apply_manual();
    }

    /// The Evans structure of the hand-placed markers.
    pub(super) fn manual_evans(m: &ManualEvans, sx: f64, sy: f64, left: (f64, f64)) -> Evans {
        let mm = |a: (f32, f32), b: (f32, f32)| (((a.0 - b.0) as f64 * sx).powi(2) + ((a.1 - b.1) as f64 * sy).powi(2)).sqrt();
        let p = &m.p;
        // septum distance from the midline, + towards the patient's left
        let (ax, ay) = (p[4].0 as f64 * sx, p[4].1 as f64 * sy);
        let (bx, by) = (p[5].0 as f64 * sx, p[5].1 as f64 * sy);
        let l = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt().max(1e-9);
        let (mut nx, mut ny) = (-(by - ay) / l, (bx - ax) / l);
        if nx * left.0 + ny * left.1 < 0.0 {
            nx = -nx;
            ny = -ny;
        }
        let shift = (p[6].0 as f64 * sx - ax) * nx + (p[6].1 as f64 * sy - ay) * ny;
        Evans {
            horns: brain::Line { a: p[0], b: p[1], mm: mm(p[0], p[1]) },
            skull: brain::Line { a: p[2], b: p[3], mm: mm(p[2], p[3]) },
            septum: Some(p[6]),
            shift_mm: Some(shift),
            midline: brain::Line { a: p[4], b: p[5], mm: mm(p[4], p[5]) },
        }
    }

    /// Put the hand-placed measurements of the run's series into the totals: the Evans index of
    /// the chosen slice (else the largest hand-placed index) and the largest hand-placed midline
    /// shift. Without any, the automatic totals.
    pub(super) fn brain_apply_manual(&mut self) {
        let Some(run) = self.brain.run.as_ref() else { return };
        let ms = self.brain.manual_of(&run.uid);
        let rep = self.brain.manual_rep.get(&run.uid).copied();
        let run = self.brain.run.as_mut().unwrap();
        let mut t = run.auto_totals.clone();
        let mut evs: Vec<(usize, Evans)> = Vec::new();
        for m in &ms {
            if let Some(k) = run.slices.iter().position(|s| s.stack_index == m.stack_index) {
                let left = run.slices[k].axes.map(|a| a.left).unwrap_or((1.0, 0.0));
                let e = Self::manual_evans(m, run.grid.2, run.grid.3, left);
                if e.skull.mm > 1.0 {
                    evs.push((k, e));
                }
            }
        }
        let chosen = rep.and_then(|si| evs.iter().find(|(k, _)| run.slices[*k].stack_index == si)).or_else(|| evs.iter().max_by(|a, b| a.1.index().partial_cmp(&b.1.index()).unwrap_or(std::cmp::Ordering::Equal)));
        if let Some((k, e)) = chosen {
            t.evans = Some((e.index(), *k, *e));
        }
        if let Some((k, s)) = evs.iter().filter_map(|(k, e)| e.shift_mm.map(|s| (*k, s))).max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap_or(std::cmp::Ordering::Equal)) {
            t.shift = Some((s, k));
        }
        run.totals = t;
    }

    /// Copy one analysed slice (HU and classes) into the job's volume.
    fn brain_vol_put(&self, job: &mut BrainJob, pos: usize, r: &SliceResult) {
        let si = job.order[pos];
        let Some(key) = self.views[job.vi].stack.get(si) else { return };
        let Entry::Ready(img) = self.dec.get(&key.0, false) else { return };
        let Some(f) = img.frames.get((key.1 as usize).min(img.frames.len().saturating_sub(1))) else { return };
        let Pixels::Mono(px) = &f.pixels else { return };
        if f.width as usize != r.w || f.height as usize != r.h {
            return;
        }
        let vol = job.vol.get_or_insert_with(|| crate::cog::Vol::new(r.w, r.h, job.order.len(), r.sx, r.sy, job.dz, job.up));
        if vol.w * vol.stride >= r.w && vol.h * vol.stride >= r.h {
            vol.put(pos, px, &r.class, r.w, r.h);
        }
    }

    /// A few slices per frame (≤ 25 ms), so the window stays usable.
    /// Pass 1: every slice with the ordinary one-pixel closing. Pass 2: from each measured
    /// slice outwards, open-ring neighbours are retried with a wider closing that must match the
    /// neighbour's cavity (position, not larger) — this reaches the posterior fossa without
    /// leaking through the foramen magnum or into the orbits.
    pub(super) fn brain_step(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.brain.job.take() else { return };
        if job.vi >= self.views.len() || self.views[job.vi].series_uid.as_deref() != Some(job.uid.as_str()) {
            self.brain.note = "창의 시리즈가 바뀌어 분석을 멈췄습니다.".into();
            return;
        }
        let t0 = std::time::Instant::now();
        let n = job.order.len();
        while !job.in_pass2 && job.next < n {
            let pos = job.next;
            match self.brain_job_slice(&mut job, pos, Closing::default()) {
                Ok(Some(r)) => {
                    self.brain_vol_put(&mut job, pos, &r);
                    job.out.push(SliceSummary::of(job.order[pos], &r));
                    job.next += 1;
                }
                Ok(None) => {
                    if job.waited > 3000 {
                        self.brain.note = format!("{}번째 영상을 불러오지 못해 멈췄습니다.", pos + 1);
                        return;
                    }
                    self.brain.job = Some(job);
                    ctx.request_repaint_after(std::time::Duration::from_millis(10));
                    return;
                }
                Err(_) => {
                    job.out.push(SliceSummary { stack_index: job.order[pos], ..Default::default() });
                    job.next += 1;
                }
            }
            if t0.elapsed() > std::time::Duration::from_millis(25) {
                self.brain.job = Some(job);
                ctx.request_repaint_after(std::time::Duration::from_millis(5));
                return;
            }
        }
        if !job.in_pass2 {
            job.in_pass2 = true;
            // the ends of each measured run, going outwards
            for k in 0..job.out.len() {
                if !job.out[k].closed {
                    continue;
                }
                if k > 0 && !job.out[k - 1].closed {
                    job.pass2.push((k - 1, -1));
                }
                if k + 1 < job.out.len() && !job.out[k + 1].closed {
                    job.pass2.push((k + 1, 1));
                }
            }
        }
        while let Some((k, dir)) = job.pass2.last().copied() {
            if job.out[k].closed {
                job.pass2.pop();
                continue;
            }
            let from = (k as isize - dir) as usize;
            let expect = job.out[from].expect;
            let mut got = None;
            for c in CLOSE_STEPS {
                match self.brain_job_slice(&mut job, k, Closing { close_mm: c, expect }) {
                    Ok(Some(r)) if r.closed => {
                        got = Some(r);
                        break;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        if job.waited > 3000 {
                            job.pass2.pop();
                            break;
                        }
                        self.brain.job = Some(job);
                        ctx.request_repaint_after(std::time::Duration::from_millis(10));
                        return;
                    }
                    Err(_) => break,
                }
            }
            job.pass2.pop();
            if let Some(r) = got {
                self.brain_vol_put(&mut job, k, &r);
                job.out[k] = SliceSummary::of(job.order[k], &r);
                let nk = k as isize + dir;
                if nk >= 0 && (nk as usize) < job.out.len() && !job.out[nk as usize].closed {
                    job.pass2.push((nk as usize, dir));
                }
            }
            if t0.elapsed() > std::time::Duration::from_millis(25) {
                self.brain.job = Some(job);
                ctx.request_repaint_after(std::time::Duration::from_millis(5));
                return;
            }
        }
        // done: midsagittal plane, totals and hemorrhage grouping
        let msp = self.brain_fit_midline(&mut job);
        let totals = brain::totals(&job.out, job.dz);
        if totals.n_closed == 0 {
            self.brain.note = "두개골로 둘러싸인 뇌를 찾지 못했습니다. 머리 CT인지, 뼈가 영상에 들어 있는지 확인하세요.".into();
        }
        let grid = job.grid.unwrap_or((0, 0, 1.0, 1.0));
        let pref = brain::parenchyma_ref(&job.out);
        let (bleeds, hu_shift) = if grid.0 > 0 { bleed::find_bleeds_ref(&job.out, grid.0, grid.2, grid.3, job.dz, &self.brain.st, pref) } else { (Vec::new(), 0.0) };
        if std::env::var("DV_PREF_LOG").is_ok() {
            eprintln!("PREF {pref:?} shift {hu_shift} pct {:?}", brain::parenchyma_pct(&job.out, &[0.1, 0.25, 0.5, 0.75, 0.9, 0.97, 0.99, 0.999]));
        }
        let mut bleed_px: HashMap<usize, Vec<(u32, u16)>> = HashMap::new();
        for (bi, b) in bleeds.iter().enumerate() {
            for (k, idx) in &b.vox {
                bleed_px.entry(job.out[*k].stack_index).or_default().push((*idx, bi as u16));
            }
        }
        let nb = bleeds.iter().filter(|b| b.kind.counted()).count();
        if nb > 0 {
            audit(&format!("CT Brain 출혈 후보 {nb}개,{},", job.title.replace(',', " ")));
        }
        let vol = job.vol.take().map(Rc::new);
        // hand-placed slices are kept per series: a run of another series (or a re-run after
        // a settings change) must not throw them away
        self.brain.run = Some(BrainRun { uid: job.uid, title: job.title, sig: job.sig, slices: job.out, auto_totals: totals.clone(), totals, bleeds, bleed_px, grid, vol, msp, pref, hu_shift });
        self.brain_apply_manual();
        ctx.request_repaint();
    }

    /// Restart when the settings or the active CT series changed while the panel is open.
    pub(super) fn brain_keep_fresh(&mut self) {
        if !(self.analysis() && self.panel_ctx == PanelCtx::Brain) || self.brain.job.is_some() {
            return;
        }
        let vi = self.active;
        if !self.pane_is_ct_brain(vi) {
            return;
        }
        let uid = self.views[vi].series_uid.clone();
        let sig = self.brain_run_sig(vi);
        let stale = match &self.brain.run {
            Some(r) => Some(&r.uid) != uid.as_ref() || r.sig != sig,
            None => self.brain.note.is_empty(),
        };
        if stale && uid.is_some() {
            self.brain_start(vi);
        }
    }

    fn brain_patient(&self) -> (Option<f64>, Sex, String) {
        let mut src = String::new();
        let (mut age, mut sex) = (None, Sex::Unknown);
        if let Some(r) = self.brain.run.as_ref().and_then(|r| self.find_series(&r.uid)) {
            if let (Some(p), Some(s)) = (self.lib.patient(r), self.lib.study(r)) {
                age = brain::age_years(&p.birth, &s.date);
                sex = Sex::from_dicom(&p.sex);
                if age.is_some() {
                    src = "DICOM 생년월일·검사일".into();
                }
            }
        }
        if let Some(a) = self.brain.age_manual {
            age = Some(a);
            src = "직접 입력".into();
        }
        if let Some(s) = self.brain.sex_manual {
            sex = s;
        }
        (age, sex, src)
    }

    // --------------------------------------------------------------------------------------
    // On the image
    // --------------------------------------------------------------------------------------

    pub(super) fn brain_overlay_on(&self, vi: usize) -> bool {
        self.analysis() && self.panel_ctx == PanelCtx::Brain && self.ribbon_tab == RibbonTab::Brain && self.brain.overlay && self.pane_is_ct_brain(vi)
    }

    pub(super) fn draw_brain_overlay(&mut self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let Some(key) = self.views[vi].current().cloned() else { return };
        let idx = self.views[vi].index;
        let r = match self.brain_current(vi) {
            Some(Ok(r)) => r,
            Some(Err(e)) => {
                if e.contains("불러오는") {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                }
                return;
            }
            None => return,
        };
        // grouped hemorrhage voxels of this slice (only when the run is of this series)
        let run_here = self.brain.run.as_ref().filter(|run| self.views[vi].series_uid.as_deref() == Some(run.uid.as_str()));
        let bpx: Vec<(u32, u16)> = run_here.and_then(|run| run.bleed_px.get(&idx).cloned()).unwrap_or_default();
        let kinds: Vec<bleed::Kind> = run_here.map(|run| run.bleeds.iter().map(|b| b.kind).collect()).unwrap_or_default();
        let tsig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (r.as_ref() as *const SliceResult as usize, &key, self.brain.alpha.to_bits(), self.brain.hide.iter().collect::<Vec<_>>(), self.brain.show_bleed, self.brain.show_excluded, bpx.len(), run_here.map(|x| x.sig), self.brain.hu_view).hash(&mut hs);
            hs.finish()
        };
        if self.views[vi].tissue_tex_sig != tsig || self.views[vi].tissue_tex.is_none() {
            let a = (self.brain.alpha.clamp(0.0, 1.0) * 255.0) as u8;
            let mut pixels: Vec<Color32> = r
                .class
                .iter()
                .map(|c| {
                    if *c == 0 || self.brain.hide.contains(c) {
                        Color32::TRANSPARENT
                    } else {
                        let (rr, g, b) = BClass::from_u8(*c).rgb();
                        Color32::from_rgba_unmultiplied(rr, g, b, a)
                    }
                })
                .collect();
            // the ramp follows this slice's parenchyma (as the hemorrhage thresholds do)
            let hu_shift = brain::slice_shift(&r.hist).unwrap_or(0.0).max(run_here.map(|x| x.hu_shift).unwrap_or(0.0));
            if self.brain.hu_view {
                // HU of this slice, smoothed 3×3 (a 1 mm slice's noise would speckle the ramp)
                if let Entry::Ready(img) = self.dec.get(&key.0, false) {
                    if let Some(f) = img.frames.get((key.1 as usize).min(img.frames.len().saturating_sub(1))) {
                        if let Pixels::Mono(px) = &f.pixels {
                            if px.len() == r.w * r.h {
                                let (w, h) = (r.w, r.h);
                                let k = |x: usize, y: usize| r.class[y * w + x];
                                for y in 0..h {
                                    for x in 0..w {
                                        let i = y * w + x;
                                        let c = k(x, y);
                                        if c == 0 || c == BClass::Other as u8 {
                                            pixels[i] = Color32::TRANSPARENT;
                                            continue;
                                        }
                                        let (mut s, mut n) = (0.0f32, 0.0f32);
                                        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                                            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                                                if k(xx, yy) != 0 {
                                                    s += px[yy * w + xx];
                                                    n += 1.0;
                                                }
                                            }
                                        }
                                        let hu = if c == BClass::Calc as u8 { px[i] } else { s / n.max(1.0) - hu_shift as f32 };
                                        pixels[i] = match brain::blood_ramp(hu) {
                                            Some((rr, g, b, al)) => Color32::from_rgba_unmultiplied(rr, g, b, ((al as f32) * (0.4 + 0.6 * self.brain.alpha.clamp(0.0, 1.0))) as u8),
                                            None => Color32::TRANSPARENT,
                                        };
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if self.brain.show_bleed && !self.brain.hu_view {
                for (p, bi) in &bpx {
                    let Some(k) = kinds.get(*bi as usize) else { continue };
                    if !k.counted() && !self.brain.show_excluded {
                        continue;
                    }
                    let (rr, g, b) = k.rgb();
                    let al = if k.counted() { a.max(170) } else { a / 2 };
                    if let Some(px) = pixels.get_mut(*p as usize) {
                        *px = Color32::from_rgba_unmultiplied(rr, g, b, al);
                    }
                }
            }
            let ci = ColorImage { size: [r.w, r.h], pixels };
            match &mut self.views[vi].tissue_tex {
                Some(tx) => tx.set(ci, TextureOptions::NEAREST),
                None => self.views[vi].tissue_tex = Some(ui.ctx().load_texture(format!("brain-{vi}"), ci, TextureOptions::NEAREST)),
            }
            self.views[vi].tissue_tex_sig = tsig;
        }
        let Some(tex) = &self.views[vi].tissue_tex else { return };
        let disp = self.display_rect(vi, rect, r.w as u32, r.h as u32);
        let painter = ui.painter_at(rect);
        let mut mesh = Mesh::with_texture(tex.id());
        for d in [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)] {
            let pos = Pos2::new(disp.min.x + d.x * disp.width(), disp.min.y + d.y * disp.height());
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: self.display_to_uv(vi, d), color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
        let to = |p: (f32, f32)| self.image_to_screen(vi, disp, Pos2::new(p.0, p.1), r.w as u32, r.h as u32);
        let line = |l: &brain::Line, c: Color32| {
            let (a, b) = (to(l.a), to(l.b));
            painter.line_segment([a, b], Stroke::new(3.0_f32, Color32::BLACK));
            painter.line_segment([a, b], Stroke::new(1.6_f32, c));
            for p in [a, b] {
                painter.circle_filled(p, 3.0, c);
            }
        };
        // Evans index lines, ideal midline and septum
        let manual_here = run_here.and_then(|run| self.brain.manual_at(&run.uid, idx)).cloned();
        let ev = match (&manual_here, run_here) {
            (Some(m), Some(run)) => {
                let left = run.slices.iter().find(|s| s.stack_index == idx).and_then(|s| s.axes).map(|a| a.left).unwrap_or((1.0, 0.0));
                Some(Self::manual_evans(m, run.grid.2, run.grid.3, left))
            }
            // the series result carries the midline of the midsagittal plane
            (None, Some(run)) => run.slices.iter().find(|s| s.stack_index == idx).and_then(|s| s.evans).or(r.evans),
            _ => r.evans,
        };
        if self.brain.lines {
            if let Some(e) = ev {
                let best = run_here.and_then(|run| run.totals.evans.map(|(_, k, _)| run.slices[k].stack_index)) == Some(idx);
                let (hc, sc, mc) = (Color32::from_rgb(255, 230, 60), Color32::from_rgb(120, 255, 140), Color32::from_rgb(90, 220, 255));
                line(&e.horns, hc);
                line(&e.skull, sc);
                // ideal midline, dashed
                let (ma, mb) = (to(e.midline.a), to(e.midline.b));
                let len = ma.distance(mb).max(1.0);
                let mut t = 0.0;
                while t < len {
                    let p0 = ma + (mb - ma) * (t / len);
                    let p1 = ma + (mb - ma) * ((t + 6.0).min(len) / len);
                    painter.line_segment([p0, p1], Stroke::new(1.2_f32, mc));
                    t += 11.0;
                }
                let mut txt = format!("FH {:.1} mm / 두개 {:.1} mm\nEvans {:.3}{}", e.horns.mm, e.skull.mm, e.index(), if best { "  ★ 시리즈 최대" } else { "" });
                if let (Some(sp), Some(m)) = (e.septum, e.shift_mm) {
                    let p = to(sp);
                    painter.circle_stroke(p, 5.0, Stroke::new(2.0_f32, mc));
                    txt += &format!("\n중심선 이동 {:.1} mm {}", m.abs(), if m.abs() < 0.5 { "" } else if m > 0.0 { "(환자 좌측으로)" } else { "(환자 우측으로)" });
                }
                if manual_here.is_some() {
                    txt += "\n(수동 측정)";
                }
                shadow_text(&painter, to(e.horns.b) + Vec2::new(8.0, -6.0), Align2::LEFT_BOTTOM, &txt, 13.0, hc);
            }
        }
        // draggable markers (applied at the end of this function). The automatic lines can be
        // dragged too: the first drag turns them into a hand-placed measurement of this slice.
        let mut moved: Option<(usize, (f32, f32))> = None;
        let mut from_auto = false;
        let mut marker0: Option<Pos2> = None;
        let markers: Option<([(f32, f32); 7], bool, bool)> = match (&manual_here, ev) {
            (Some(m), _) => Some((m.p, self.brain.edit, false)),
            (None, Some(e)) if run_here.is_some() => {
                let sep = e.septum.unwrap_or(((e.horns.a.0 + e.horns.b.0) / 2.0, (e.horns.a.1 + e.horns.b.1) / 2.0));
                Some(([e.horns.a, e.horns.b, e.skull.a, e.skull.b, e.midline.a, e.midline.b, sep], true, true))
            }
            _ => None,
        };
        if let (Some((pts, editable, auto)), true) = (markers, self.brain.lines) {
            let mut log = String::new();
            for (i, q) in pts.iter().enumerate() {
                let sp = to(*q);
                let col = match i {
                    0 | 1 => Color32::from_rgb(255, 230, 60),
                    2 | 3 => Color32::from_rgb(120, 255, 140),
                    _ => Color32::from_rgb(90, 220, 255),
                };
                if editable {
                    let resp = ui.interact(Rect::from_center_size(sp, Vec2::splat(20.0)), ui.id().with(("evans-marker", vi, i)), Sense::drag());
                    let hot = resp.hovered() || resp.dragged();
                    if hot {
                        ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                    }
                    if resp.dragged() {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            if let Some(ip) = self.screen_to_image(vi, disp, pos, r.w as u32, r.h as u32) {
                                moved = Some((i, (ip.x, ip.y)));
                                from_auto = auto;
                            }
                        }
                    }
                    let _ = resp.on_hover_text(if auto { format!("{} — 끌어서 고치면 수동 측정이 됩니다", MARKER_NAMES[i]) } else { MARKER_NAMES[i].to_string() });
                    let rad = if hot { 7.0 } else if auto { 4.5 } else { 5.5 };
                    painter.circle_filled(sp, rad, Color32::BLACK);
                    painter.circle_stroke(sp, rad, Stroke::new(2.0_f32, col));
                } else {
                    painter.circle_filled(sp, 3.0, col);
                }
                log += &format!("{i} {:.1} {:.1} {:.2} {:.2} {}
", sp.x, sp.y, q.0, q.1, if moved.map(|m| m.0) == Some(i) { "DRAG" } else { "" });
            }
            marker0 = Some(to(pts[0]));
            if let Ok(path) = std::env::var("DV_MARKER_LOG") {
                let ptr = ui.input(|i| (i.pointer.hover_pos(), i.pointer.primary_down()));
                let hov = ui.ctx().dragged_id().map(|d| format!("{d:?}")).unwrap_or_default();
                let _ = std::fs::write(path, format!("{} ptr {:?} down {} dragged_id {}
{}", if auto { "auto" } else { "manual" }, ptr.0, ptr.1, hov, log));
            }
        }
        if self.brain.hu_view {
            let hu_shift = brain::slice_shift(&r.hist).unwrap_or(0.0).max(run_here.map(|x| x.hu_shift).unwrap_or(0.0));
            self.draw_hu_bar(&painter, rect, hu_shift as f32);
            // counted hemorrhages: kind and mean HU beside the largest slice's A line
            if let Some(run) = run_here {
                for b in run.bleeds.iter().filter(|b| b.kind.counted() && run.slices[b.kmax].stack_index == idx) {
                    if let Some(a) = &b.a {
                        let p = to(a.a);
                        let (rr, g, bb) = b.kind.rgb();
                        painter.text(p + Vec2::new(1.0, -5.0), Align2::LEFT_BOTTOM, format!("{} · 평균 {:.0} HU", b.kind.name(), b.mean_hu), FontId::proportional(12.0), Color32::BLACK);
                        painter.text(p + Vec2::new(0.0, -6.0), Align2::LEFT_BOTTOM, format!("{} · 평균 {:.0} HU", b.kind.name(), b.mean_hu), FontId::proportional(12.0), Color32::from_rgb(rr, g, bb));
                    }
                }
            }
        }
        // A and B of each hemorrhage on its largest slice
        if self.brain.show_bleed {
            if let Some(run) = run_here {
                for (bi, b) in run.bleeds.iter().enumerate() {
                    if !b.kind.counted() || run.slices[b.kmax].stack_index != idx {
                        continue;
                    }
                    let (rr, g, bb) = b.kind.rgb();
                    let c = Color32::from_rgb(rr, g, bb);
                    if let Some(a) = &b.a {
                        line(a, Color32::WHITE);
                    }
                    if let Some(l) = &b.b {
                        line(l, Color32::from_rgb(200, 200, 255));
                    }
                    if let Some(a) = &b.a {
                        let txt = format!("#{} {}\n{:.1} mL · ABC/2 {:.1} mL\nA {:.1} · B {:.1} · C {:.0} mm", bi + 1, b.kind.name(), b.ml, b.abc2_ml, a.mm, b.b.map(|l| l.mm).unwrap_or(0.0), b.c_mm);
                        shadow_text(&painter, to(a.b) + Vec2::new(8.0, 4.0), Align2::LEFT_TOP, &txt, 13.0, c);
                    }
                }
            }
        }
        if !r.closed {
            shadow_text(&painter, rect.left_top() + Vec2::new(10.0, 40.0), Align2::LEFT_TOP, &format!("CT Brain: {} — 리본 [✏ 두개 경계 그리기]로 두개골 안쪽을 따라 그리면 측정합니다", r.note.unwrap_or("측정 안 함")), 13.0, WARN);
        } else if r.closing.expect.is_some() {
            shadow_text(&painter, rect.left_top() + Vec2::new(10.0, 40.0), Align2::LEFT_TOP, &format!("CT Brain: 열린 두개골 고리를 {:.0} mm 닫아 측정 (옆 영상 기준)", r.closing.close_mm), 12.0, Color32::from_rgb(180, 210, 255));
        }
        self.brain.marker0 = marker0;
        if let Some((i, q)) = moved {
            if from_auto {
                // a new hand-placed slice; those already placed on other slices stay
                self.brain_manual_start(vi);
            }
            let uid = self.brain.run.as_ref().map(|r| r.uid.clone()).unwrap_or_default();
            if let Some(mm) = self.brain.manual_at_mut(&uid, idx) {
                mm.p[i] = q;
            }
            self.brain_apply_manual();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn brain_hover(&self, vi: usize, ip: Pos2) -> Option<String> {
        let r = self.brain_current(vi)?.ok()?;
        let (x, y) = (ip.x.floor() as i64, ip.y.floor() as i64);
        if x < 0 || y < 0 || x >= r.w as i64 || y >= r.h as i64 {
            return None;
        }
        let i = y as usize * r.w + x as usize;
        let idx = self.views[vi].index;
        if let Some(run) = self.brain.run.as_ref().filter(|run| self.views[vi].series_uid.as_deref() == Some(run.uid.as_str())) {
            if let Some(v) = run.bleed_px.get(&idx) {
                if let Some((_, bi)) = v.iter().find(|(p, _)| *p as usize == i) {
                    let b = &run.bleeds[*bi as usize];
                    return Some(format!("#{} {} · {:.1} mL ({})", bi + 1, b.kind.name(), b.ml, b.reason));
                }
            }
        }
        Some(format!("뇌 분석: {}", BClass::from_u8(r.class[i]).name()))
    }

    pub(super) fn brain_goto_evans(&mut self) {
        let Some(run) = &self.brain.run else { return };
        let Some((_, k, _)) = run.totals.evans else { return };
        let si = run.slices[k].stack_index;
        let uid = run.uid.clone();
        if let Some(vi) = (0..self.rows * self.cols).find(|v| self.views[*v].series_uid.as_deref() == Some(uid.as_str())) {
            self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
            self.active = vi;
            self.sync_from(vi);
        }
    }

    // --------------------------------------------------------------------------------------
    // Panel
    // --------------------------------------------------------------------------------------

    pub(super) fn brain_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("CT Brain analysis");
        ui.label(RichText::new("뇌 부피 · 뇌실(수두증) · 위축 · 출혈 — 연구용, 판독을 대신하지 않음").small().color(Color32::from_rgb(255, 170, 90)));
        ui.separator();
        // progress / run
        if let Some(j) = &self.brain.job {
            ui.add(egui::ProgressBar::new(j.next as f32 / j.order.len().max(1) as f32).text(format!("분석 중 {} / {}장", j.next, j.order.len())));
        }
        if !self.brain.note.is_empty() {
            ui.label(RichText::new(&self.brain.note).color(WARN));
        }
        ui.horizontal(|ui| {
            if ui.button("↻ 다시 계산").on_hover_text("지금 고른 CT 창의 시리즈 전체를 다시 분석합니다").clicked() {
                let a = self.active;
                self.brain_start(a);
            }
            if self.brain.run.as_ref().map(|r| r.totals.evans.is_some()).unwrap_or(false) && ui.button("Evans 최대 영상으로").clicked() {
                self.brain_goto_evans();
            }
        });
        self.brain_evans_tools(ui);
        // patient
        let (age, sex, src) = self.brain_patient();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("환자").strong());
            let mut manual = self.brain.age_manual.is_some();
            let mut a = self.brain.age_manual.or(age).unwrap_or(65.0);
            ui.label(match age {
                Some(a) => format!("{a:.0}세 ({src})"),
                None => "나이 모름".into(),
            });
            if ui.checkbox(&mut manual, "나이 입력").changed() {
                self.brain.age_manual = manual.then_some(a);
            }
            if manual && ui.add(egui::DragValue::new(&mut a).range(1.0..=110.0).speed(0.5).suffix("세")).changed() {
                self.brain.age_manual = Some(a);
            }
            egui::ComboBox::from_id_salt("brain_sex").width(80.0).selected_text(sex.ko()).show_ui(ui, |ui| {
                for s in [Sex::M, Sex::F, Sex::Unknown] {
                    if ui.selectable_label(sex == s, s.ko()).clicked() {
                        self.brain.sex_manual = Some(s);
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.brain.mode, 0, RichText::new("뇌 부피 · 출혈").strong());
            ui.selectable_value(&mut self.brain.mode, 1, RichText::new("인지기능 관련 소견").strong()).on_hover_text("치매·인지저하와 관련된 CT 소견을 한눈에: 위축, 수두증(뇌량각), 내측두엽, 백질, 치료 가능한 원인");
        });
        ui.separator();
        if self.brain.mode == 1 {
            self.cog_panel(ui, age, sex);
            return;
        }
        let Some(run) = &self.brain.run else {
            ui.label(RichText::new("머리 CT(축상) 창을 고르면 자동으로 분석합니다.").weak());
            return;
        };
        let t = run.totals.clone();
        let title = run.title.clone();
        let slices = run.slices.clone();
        let bleeds = run.bleeds.clone();
        let fit = self.brain.fit;
        let reading = brain::read(&t, age, sex, &fit);
        ui.label(RichText::new(&title).small().weak());

        // headline
        let col = match reading.pattern {
            Pattern::Normal => OK,
            Pattern::Hydro => BAD,
            Pattern::Both | Pattern::Atrophy => WARN,
            Pattern::Unknown => GREY,
        };
        egui::Frame::none().fill(col.gamma_multiply(0.22)).stroke(Stroke::new(1.0_f32, col)).rounding(5.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(reading.pattern.headline()).strong().size(15.0).color(Color32::WHITE));
            ui.horizontal_wrapped(|ui| {
                for (name, v) in [("뇌실 확대", reading.ventriculomegaly), ("뇌 위축", reading.atrophy)] {
                    let (txt, c) = match v {
                        Tri::Yes => ("있음", BAD),
                        Tri::No => ("없음", OK),
                        Tri::Unknown => ("판단 불가", GREY),
                    };
                    ui.label(RichText::new(format!("{name}: {txt}")).color(Color32::BLACK).background_color(c));
                }
            });
        });

        // key numbers
        ui.add_space(4.0);
        egui::Grid::new("brain_nums").striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String, tip: &str| {
                ui.label(RichText::new(k).small()).on_hover_text(tip);
                ui.label(RichText::new(v).strong());
                ui.end_row();
            };
            row(ui, "두개강 부피 (ICV)", format!("{:.0} mL", t.icv), "닫힌 두개골 고리 안의 부피 (뇌 + CSF + 기타)");
            row(ui, "뇌 실질 부피", format!("{:.0} mL", t.brain + t.dense), "CSF 경계 이상, 석회 경계 미만 HU (고음영 포함)");
            row(ui, "BPF (뇌/두개강)", format!("{:.3}", t.bpf), "Brain parenchymal fraction: 머리 크기에 따른 차이를 없앤 위축 지표");
            row(ui, "뇌실 CSF", format!("{:.1} mL", t.vent), "두개골 안쪽 면에서 떨어진 CSF 덩어리");
            row(ui, "뇌고랑·수조 CSF", format!("{:.1} mL", t.ext), "두개골 안쪽 면 가까이에 닿는 CSF");
            let hem: f64 = bleeds.iter().filter(|b| b.kind.counted()).map(|b| b.ml).sum();
            row(ui, "출혈 의심 (합계)", format!("{hem:.1} mL"), "3D로 묶은 고음영 덩어리 중 규칙을 통과한 것의 복셀 부피 합 (아래 '급성 출혈 자동 확인')");
            match t.evans {
                Some((ei, k, e)) => row(ui, "Evans index", format!("{ei:.3}  (전각 {:.1} / 두개 {:.1} mm, {}번 영상)", e.horns.mm, e.skull.mm, slices[k].stack_index + 1), "전각 최대 폭 / 같은 영상의 두개 내경 최대 폭 — 영상 위 노란·초록 선으로 확인"),
                None => row(ui, "Evans index", "전각을 찾지 못함".into(), ""),
            }
            row(ui, "측정 영상", format!("{} / {}장 (그중 고리 닫기 {}장) · 범위 {:.0} mm · 간격 {:.1} mm", t.n_closed, t.n_slices, t.n_closed_extra, t.extent_mm, t.dz_mm), "닫힌 두개골 고리가 있는 영상만 부피에 넣습니다. 열린 고리(후두와·구멍)는 옆 영상의 두개강과 위치·크기가 맞을 때만 뼈를 3–8 mm 넓혀 닫아 측정합니다");
            match t.shift {
                Some((m, _)) => row(ui, "중심선 이동 (투명중격)", format!("{:.1} mm {}", m.abs(), if m.abs() < 0.5 { "" } else if m > 0.0 { "환자 좌측으로" } else { "환자 우측으로" }), "Evans 영상에서 투명중격(두 전각 사이)이 두개강 긴 축(이상적 중심선)에서 떨어진 거리"),
                None => row(ui, "중심선 이동", "투명중격을 찾지 못함".into(), "전각이 한쪽만 보이거나 붙어 있으면 측정하지 않습니다"),
            }
        });

        // hemorrhage
        ui.separator();
        self.brain_bleed_section(ui, &bleeds, &slices, &t);
        // graphs
        ui.separator();
        self.brain_evans_chart(ui, &t, age, sex);
        ui.separator();
        brain_bpf_chart(ui, &t, age, &fit);
        ui.separator();
        brain_composition(ui, &t);
        ui.separator();
        self.brain_profile(ui, &slices);

        // rules
        ui.separator();
        ui.label(RichText::new("판정에 쓴 규칙").strong());
        egui::Grid::new("brain_rules").striped(true).spacing([8.0, 3.0]).show(ui, |ui| {
            for (rule, inp, res) in &reading.rules {
                ui.label(RichText::new(rule).small());
                ui.label(RichText::new(inp).small().weak());
                ui.label(RichText::new(res).small().strong());
                ui.end_row();
            }
        });
        for c in &reading.cautions {
            ui.label(RichText::new(format!("• {c}")).small().color(Color32::from_rgb(230, 200, 140)));
        }

        // settings
        egui::CollapsingHeader::new("HU 경계와 설정").default_open(false).show(ui, |ui| {
            let s = &mut self.brain.st;
            egui::Grid::new("brain_set").spacing([8.0, 2.0]).show(ui, |ui| {
                for (label, v, tip) in [
                    ("CSF 하한", &mut s.csf_lo, "이보다 낮으면 지방·공기"),
                    ("CSF 상한 = 뇌 하한", &mut s.csf_hi, "CSF 0–15 HU, 뇌 실질 20–45 HU 사이의 경계 (부분용적 때문에 조정 가능)"),
                    ("고음영 ≥", &mut s.dense, "급성 출혈 ~50–90 HU"),
                    ("석회 ≥", &mut s.calc, ""),
                    ("뼈 ≥", &mut s.bone, "두개골 고리를 찾는 경계"),
                ] {
                    ui.label(RichText::new(label).small()).on_hover_text(tip);
                    ui.add(egui::DragValue::new(v).speed(1.0).suffix(" HU"));
                    ui.end_row();
                }
                ui.label(RichText::new("뇌실 판정 거리").small()).on_hover_text("두개골 안쪽 면에서 이 거리 안에 닿는 CSF는 뇌고랑·수조로 봅니다");
                ui.add(egui::DragValue::new(&mut s.edge_mm).speed(0.5).range(2.0..=30.0).suffix(" mm"));
                ui.end_row();
            });
            ui.checkbox(&mut s.median, "3×3 중앙값 필터 (잡음 줄이기)");
            ui.label(RichText::new("출혈 후보").small().strong());
            egui::Grid::new("brain_set_hem").spacing([8.0, 2.0]).show(ui, |ui| {
                ui.label(RichText::new("최소 부피").small());
                ui.add(egui::DragValue::new(&mut s.hem_min_ml).speed(0.01).range(0.0..=10.0).suffix(" mL"));
                ui.end_row();
                ui.label(RichText::new("평균 HU 최소").small()).on_hover_text("후보 덩어리의 평균 HU가 이보다 낮으면 회백질 같은 음영으로 보고 빼냅니다");
                ui.add(egui::DragValue::new(&mut s.hem_mean_min).speed(0.5).suffix(" HU"));
                ui.end_row();
                ui.label(RichText::new("두개골 경계 띠").small()).on_hover_text("두개골 안쪽 면에서 이 거리 안은 뼈 부분용적·빔 경화가 섞이는 곳");
                ui.add(egui::DragValue::new(&mut s.shell_mm).speed(0.1).range(0.5..=6.0).suffix(" mm"));
                ui.end_row();
            });
            s.sanitize();
            if ui.button("기본값").clicked() {
                *s = Settings::default();
            }
            ui.label(RichText::new("값을 바꾸면 시리즈 전체를 자동으로 다시 계산합니다.").small().weak());
        });
        egui::CollapsingHeader::new("방법과 문헌").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(METHOD).small());
            ui.add_space(4.0);
            ui.label(RichText::new(REFS).small().weak());
        });

        // copy / csv
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("📋 결과 복사").clicked() {
                let mut s = format!("{title}\nCT Brain analysis (연구용)\n{}\n", reading.pattern.headline());
                s += &format!("ICV {:.0} mL · 뇌 {:.0} mL · BPF {:.3} · 뇌실 CSF {:.1} mL · 뇌고랑·수조 CSF {:.1} mL\n", t.icv, t.brain + t.dense, t.bpf, t.vent, t.ext);
                if let Some((ei, k, e)) = t.evans {
                    s += &format!("Evans index {ei:.3} (전각 {:.1} mm / 두개 {:.1} mm, 영상 {})\n", e.horns.mm, e.skull.mm, slices[k].stack_index + 1);
                }
                for (r, i, o) in &reading.rules {
                    s += &format!("  {r}: {i} → {o}\n");
                }
                if let Some((m, _)) = t.shift {
                    s += &format!("중심선 이동 {:.1} mm ({})\n", m.abs(), if m > 0.0 { "환자 좌측으로" } else { "환자 우측으로" });
                }
                for (i, b) in bleeds.iter().enumerate().filter(|(_, b)| b.kind.counted()) {
                    s += &format!("출혈 #{} {} {}: {:.2} mL (복셀), ABC/2 {:.2} mL, A {:.1} B {:.1} C {:.0} mm, 두께 {:.1} mm, 평균 {:.0} HU — {}\n", i + 1, b.kind.name(), b.side, b.ml, b.abc2_ml, b.a.map(|l| l.mm).unwrap_or(0.0), b.b.map(|l| l.mm).unwrap_or(0.0), b.c_mm, b.thickness_mm, b.mean_hu, b.reason);
                }
                ui.ctx().copy_text(s);
                self.message = "CT Brain 결과를 복사했습니다.".into();
                audit("CT Brain 결과 복사,,");
            }
            if ui.button("💾 CSV 저장...").clicked() {
                if let Some(path) = rfd::FileDialog::new().set_file_name("ct-brain-결과.csv").add_filter("CSV", &["csv"]).save_file() {
                    let mut csv = String::from("\u{feff}series,slice,closed,cavity_mm2,brain_mm2,dense_mm2,vent_csf_mm2,ext_csf_mm2,frontal_horn_mm,skull_inner_mm,evans\n");
                    for s in &slices {
                        let cav: f64 = s.mm2[1..].iter().sum();
                        let (fh, sk, ei) = match s.evans {
                            Some(e) => (format!("{:.1}", e.horns.mm), format!("{:.1}", e.skull.mm), format!("{:.4}", e.index())),
                            None => Default::default(),
                        };
                        csv += &format!(
                            "\"{title}\",{},{},{cav:.1},{:.1},{:.1},{:.1},{:.1},{fh},{sk},{ei}\n",
                            s.stack_index + 1,
                            s.closed as u8,
                            s.mm2[BClass::Brain as usize],
                            s.mm2[BClass::Dense as usize],
                            s.mm2[BClass::Vent as usize],
                            s.mm2[BClass::Ext as usize]
                        );
                    }
                    csv += &format!("\"{title}\",total,,ICV_mL={:.1},brain_mL={:.1},BPF={:.4},vent_mL={:.2},ext_mL={:.2},,,\n", t.icv, t.brain + t.dense, t.bpf, t.vent, t.ext);
                    csv += "\nbleed,kind,counted,side,voxels,voxel_mL,abc2_mL,abc2_weighted_mL,A_mm,B_mm,C_mm,C_weighted_mm,max_area_mm2,thickness_mm,mean_HU,max_HU,first_slice,last_slice,rule\n";
                    for (i, b) in bleeds.iter().enumerate() {
                        csv += &format!(
                            "{},{},{},{},{},{:.3},{:.3},{:.3},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.0},{},{},\"{}\"\n",
                            i + 1,
                            b.kind.name(),
                            b.kind.counted() as u8,
                            b.side,
                            b.n,
                            b.ml,
                            b.abc2_ml,
                            b.abc2w_ml,
                            b.a.map(|l| l.mm).unwrap_or(0.0),
                            b.b.map(|l| l.mm).unwrap_or(0.0),
                            b.c_mm,
                            b.c_weighted_mm,
                            b.max_area_mm2,
                            b.thickness_mm,
                            b.mean_hu,
                            b.max_hu,
                            slices[b.k0].stack_index + 1,
                            slices[b.k1].stack_index + 1,
                            b.reason.replace('"', "'")
                        );
                    }
                    match std::fs::write(&path, csv) {
                        Ok(_) => {
                            self.message = format!("저장했습니다: {}", path.display());
                            audit("CT Brain CSV 저장,,");
                        }
                        Err(e) => self.message = format!("저장하지 못했습니다: {e}"),
                    }
                }
            }
        });
    }

    fn brain_evans_chart(&mut self, ui: &mut egui::Ui, t: &Totals, age: Option<f64>, sex: Sex) {
        ui.label(RichText::new("Evans index — 나이별 문헌 기준과 비교").strong());
        let (cut, src) = brain::evans_cutoff(age, sex);
        ui.label(RichText::new(format!("이 환자 기준: {cut:.2} ({src})")).small().weak());
        let ch = Chart::new(ui, 150.0, (20.0, 90.0), (0.15, 0.50));
        let p = &ch.painter;
        ch.grid(ui, &[20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0], &[0.2, 0.3, 0.4, 0.5], |v| format!("{v:.1}"));
        // classic 0.30
        ch.dashed_h(0.30, Color32::from_rgb(230, 120, 90));
        p.text(ch.at(21.0, 0.30) + Vec2::new(0.0, -2.0), Align2::LEFT_BOTTOM, "0.30 (Evans 1942 · iNPH 지침)", FontId::proportional(10.0), Color32::from_rgb(230, 140, 110));
        // Brix 2017 steps
        for (i, (lo, hi, m, f)) in brain::BRIX_2017.iter().enumerate() {
            for (v, c) in [(*m, Color32::from_rgb(100, 160, 255)), (*f, Color32::from_rgb(255, 120, 170))] {
                p.line_segment([ch.at(*lo, v), ch.at(*hi + 1.0, v)], Stroke::new(2.0_f32, c));
            }
            if i == 0 {
                p.text(ch.at(*lo, *m) + Vec2::new(-2.0, -2.0), Align2::RIGHT_BOTTOM, "Brix 2017 남", FontId::proportional(9.5), Color32::from_rgb(100, 160, 255));
                p.text(ch.at(*lo, *f) + Vec2::new(-2.0, 2.0), Align2::RIGHT_TOP, "여", FontId::proportional(9.5), Color32::from_rgb(255, 120, 170));
            }
        }
        // patient
        if let Some((ei, _, _)) = t.evans {
            let c = if ei > cut { BAD } else { OK };
            match age {
                Some(a) => {
                    let pt = ch.at(a.clamp(20.0, 90.0), ei.clamp(0.15, 0.50));
                    p.circle_filled(pt, 6.0, Color32::BLACK);
                    p.circle_filled(pt, 4.5, c);
                    p.text(pt + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, format!("이 환자 {ei:.3}"), FontId::proportional(11.0), Color32::WHITE);
                }
                None => {
                    ch.dashed_h(ei.clamp(0.15, 0.50), c);
                    p.text(ch.at(89.0, ei.clamp(0.15, 0.50)), Align2::RIGHT_BOTTOM, format!("이 환자 {ei:.3} (나이 모름)"), FontId::proportional(11.0), c);
                }
            }
        }
        ch.axis_labels(ui, "나이 (세)", "EI");
    }

    fn brain_goto_slice(&mut self, k: usize) {
        let Some(run) = &self.brain.run else { return };
        let Some(si) = run.slices.get(k).map(|s| s.stack_index) else { return };
        let uid = run.uid.clone();
        if let Some(vi) = (0..self.rows * self.cols).find(|v| self.views[*v].series_uid.as_deref() == Some(uid.as_str())) {
            self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
            self.active = vi;
            self.sync_from(vi);
        }
    }

    fn brain_bleed_section(&mut self, ui: &mut egui::Ui, bleeds: &[Bleed], slices: &[SliceSummary], t: &Totals) {
        let counted: Vec<(usize, &Bleed)> = bleeds.iter().enumerate().filter(|(_, b)| b.kind.counted()).collect();
        let excluded = bleeds.len() - counted.len();
        ui.horizontal(|ui| {
            ui.label(RichText::new("급성 출혈 자동 확인").strong());
            ui.checkbox(&mut self.brain.show_bleed, "영상에 표시");
            ui.checkbox(&mut self.brain.show_excluded, format!("제외된 {excluded}개도"));
        });
        ui.label(RichText::new(format!("{:.0}–{:.0} HU 덩어리를 3D로 묶고, 석회·두개골 경계·대뇌낫·회백질 음영을 규칙으로 뺍니다. 부피 = 복셀 수 × 복셀 부피.", self.brain.st.dense, self.brain.st.calc)).small().weak());
        if counted.is_empty() {
            egui::Frame::none().fill(OK.gamma_multiply(0.18)).rounding(4.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("출혈로 볼 덩어리가 없습니다 (제외된 후보 {excluded}개)")).strong());
                ui.label(RichText::new("작은 출혈(최소 부피 미만), 등음영 아급성 출혈, 얇은 SAH는 놓칠 수 있습니다.").small().weak());
            });
        } else {
            let total: f64 = counted.iter().map(|(_, b)| b.ml).sum();
            egui::Frame::none().fill(BAD.gamma_multiply(0.22)).stroke(Stroke::new(1.0_f32, BAD)).rounding(4.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("출혈 의심 {}개 · 합계 {total:.1} mL", counted.len())).strong().size(14.0).color(Color32::WHITE));
            });
            egui::Grid::new("bleeds").striped(true).spacing([6.0, 3.0]).show(ui, |ui| {
                for h in ["#", "종류 (판정 규칙)", "부피", "ABC/2", "A×B×C mm", ""] {
                    ui.label(RichText::new(h).small().strong());
                }
                ui.end_row();
                for (i, b) in &counted {
                    let (r, g, bb) = b.kind.rgb();
                    ui.label(RichText::new(format!("{}", i + 1)).color(Color32::from_rgb(r, g, bb)).strong());
                    ui.label(RichText::new(format!("{} · {}", b.kind.name(), b.side)).small().color(Color32::from_rgb(r, g, bb))).on_hover_text(format!("{}\n평균 {:.0} HU, 최대 {:.0} HU, {}장 ({}–{}번 영상)", b.reason, b.mean_hu, b.max_hu, b.n_slices, slices[b.k0].stack_index + 1, slices[b.k1].stack_index + 1));
                    ui.label(RichText::new(format!("{:.1} mL", b.ml)).strong());
                    ui.label(RichText::new(format!("{:.1} mL ({:+.0}%)", b.abc2_ml, b.abc_diff_pct())).small());
                    ui.label(RichText::new(format!("{:.1}×{:.1}×{:.0}", b.a.map(|l| l.mm).unwrap_or(0.0), b.b.map(|l| l.mm).unwrap_or(0.0), b.c_mm)).small());
                    // check hook: jump once to bleed n (1-based) and log its rule
                    let hook = std::env::var("DV_GO_BLEED").ok().and_then(|s| s.parse::<usize>().ok()) == Some(i + 1) && !self.brain.go_done;
                    if hook {
                        self.brain.go_done = true;
                        eprintln!("BLEED {} {} {:.1} mL mean {:.0} max {:.0} | {}", i + 1, b.kind.name(), b.ml, b.mean_hu, b.max_hu, b.reason);
                    }
                    if ui.small_button("보기").on_hover_text("가장 넓은 영상으로 이동 (A·B 선 표시)").clicked() || hook {
                        self.brain_goto_slice(b.kmax);
                    }
                    ui.end_row();
                }
            });
            // guideline checks, each with its source
            ui.add_space(3.0);
            ui.label(RichText::new("지침 기준과 비교").small().strong());
            for (i, b) in &counted {
                let mut checks: Vec<(String, bool, &bleed::Threshold)> = Vec::new();
                match b.kind {
                    bleed::Kind::ExtraAxial => checks.push((format!("#{} 두께 {:.1} mm", i + 1, b.thickness_mm), b.thickness_mm > bleed::THRESHOLDS[0].value, &bleed::THRESHOLDS[0])),
                    bleed::Kind::Ich => checks.push((format!("#{} 부피 {:.1} mL", i + 1, b.ml), b.ml >= bleed::THRESHOLDS[2].value, &bleed::THRESHOLDS[2])),
                    _ => {}
                }
                for (txt, over, th) in checks {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{txt} {} {} {}", if over { ">" } else { "≤" }, th.value, th.unit)).small().color(Color32::BLACK).background_color(if over { BAD } else { OK }));
                        ui.label(RichText::new(th.source).small().weak());
                    });
                }
            }
            if let Some((m, _)) = t.shift {
                let th = &bleed::THRESHOLDS[1];
                let over = m.abs() > th.value;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("중심선 이동 {:.1} mm {} {} mm", m.abs(), if over { ">" } else { "≤" }, th.value)).small().color(Color32::BLACK).background_color(if over { BAD } else { OK }));
                    ui.label(RichText::new(th.source).small().weak());
                });
            }
            // voxel vs ABC/2 bars
            ui.add_space(3.0);
            ui.label(RichText::new("정밀 부피(복셀) vs 공식 ABC/2").small().strong());
            let maxv = counted.iter().map(|(_, b)| b.ml.max(b.abc2_ml).max(b.abc2w_ml)).fold(30.0f64, f64::max) * 1.1;
            let wdt = ui.available_width().max(220.0);
            let rowh = 30.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(wdt, rowh * counted.len() as f32 + 16.0), Sense::hover());
            let p = ui.painter_at(rect);
            let x0 = rect.left() + 28.0;
            let xw = rect.width() - 36.0;
            let xs = |v: f64| x0 + (v / maxv) as f32 * xw;
            let line30 = xs(30.0);
            p.line_segment([Pos2::new(line30, rect.top()), Pos2::new(line30, rect.bottom() - 14.0)], Stroke::new(1.0_f32, Color32::from_rgb(230, 120, 90)));
            p.text(Pos2::new(line30, rect.bottom() - 12.0), Align2::CENTER_TOP, "30 mL", FontId::proportional(9.5), Color32::from_rgb(230, 140, 110));
            for (row, (i, b)) in counted.iter().enumerate() {
                let y = rect.top() + row as f32 * rowh;
                let (r, g, bb) = b.kind.rgb();
                p.text(Pos2::new(rect.left() + 2.0, y + 12.0), Align2::LEFT_CENTER, format!("#{}", i + 1), FontId::proportional(11.0), Color32::from_rgb(r, g, bb));
                for (j, (v, c, lab)) in [(b.ml, Color32::from_rgb(r, g, bb), "복셀"), (b.abc2_ml, Color32::from_rgb(180, 180, 200), "ABC/2"), (b.abc2w_ml, Color32::from_rgb(120, 120, 150), "가중")].into_iter().enumerate() {
                    let yy = y + 2.0 + j as f32 * 8.5;
                    p.rect_filled(Rect::from_min_max(Pos2::new(x0, yy), Pos2::new(xs(v), yy + 7.0)), 1.0, c);
                    p.text(Pos2::new(xs(v) + 3.0, yy + 3.5), Align2::LEFT_CENTER, format!("{lab} {v:.1}"), FontId::proportional(9.0), ui.visuals().text_color());
                }
            }
            egui::CollapsingHeader::new(RichText::new("ABC/2 계산 방법").small()).default_open(false).show(ui, |ui| {
                ui.label(RichText::new("A = 출혈 면적이 가장 큰 영상에서 가장 긴 지름(최대 Feret), B = 같은 영상에서 A에 수직인 가장 긴 폭, C = 출혈이 보이는 영상 수 × 영상 간격. 부피 ≈ A·B·C / 2 (타원체 근사, Kothari 1996). '가중'은 흔히 인용되는 방식(가장 큰 영상 면적의 75% 이상 = 1장, 25–75% = 0.5장, 25% 미만 = 0)으로 — 원문을 확인하지 못해 참고로만 보입니다. 모양이 불규칙하거나 축외 출혈(초승달 모양)에서는 ABC/2가 실제와 크게 다를 수 있으므로 복셀 부피가 기준입니다.").small());
            });
        }
        if excluded > 0 {
            egui::CollapsingHeader::new(RichText::new(format!("제외된 후보 {excluded}개 (이유)")).small()).default_open(false).show(ui, |ui| {
                for (i, b) in bleeds.iter().enumerate().filter(|(_, b)| !b.kind.counted()).take(40) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("#{} {} · {:.2} mL", i + 1, b.kind.name(), b.ml)).small());
                        ui.label(RichText::new(&b.reason).small().weak());
                        if ui.small_button("보기").clicked() {
                            self.brain.show_excluded = true;
                            self.brain_goto_slice(b.kmax);
                        }
                    });
                }
            });
        }
        ui.label(RichText::new("조영 CT에서는 혈관·조영 증강이 같은 HU라 출혈로 잡힐 수 있습니다. 비조영 CT에서 쓰세요.").small().color(Color32::from_rgb(230, 200, 140)));
        if let Some(run) = self.brain.run.as_ref() {
            if let Some(p) = run.pref {
                ui.label(RichText::new(format!("이 검사 뇌 실질 중앙값 {p:.1} HU (보통 30–36){}", if run.hu_shift >= 1.0 { format!(" → 출혈 기준을 {:.0} HU 올림. 두개저 영상은 그 영상의 실질 기준으로 더 올림(빔 경화)", run.hu_shift) } else { String::new() })).small().weak());
            }
        }
        egui::CollapsingHeader::new(RichText::new("HU 범위 · 감별 참고 (문헌)").small().strong()).id_salt("brain-lit").show(ui, |ui| {
            for (head, body) in BRAIN_LIT {
                ui.label(RichText::new(*head).small().strong().color(Color32::from_rgb(255, 170, 150)));
                ui.label(RichText::new(*body).small());
                ui.add_space(3.0);
            }
        });
    }

    fn brain_profile(&mut self, ui: &mut egui::Ui, slices: &[SliceSummary]) {
        ui.label(RichText::new("영상별 면적 (아래→위) · 클릭하면 그 영상으로").strong());
        if slices.is_empty() {
            return;
        }
        let maxa = slices.iter().map(|s| s.mm2[1..].iter().sum::<f64>()).fold(1.0, f64::max) / 100.0;
        let ch = Chart::new(ui, 110.0, (0.0, slices.len() as f64), (0.0, maxa));
        let p = &ch.painter;
        let cur = self.views[self.active].index;
        for (k, s) in slices.iter().enumerate() {
            let mut y0 = 0.0;
            for c in [BClass::Brain, BClass::Dense, BClass::Ext, BClass::Vent] {
                let v = s.mm2[c as usize] / 100.0;
                let (r, g, b) = c.rgb();
                let rect = Rect::from_two_pos(ch.at(k as f64 + 0.1, y0), ch.at(k as f64 + 0.9, y0 + v));
                p.rect_filled(rect, 0.0, Color32::from_rgb(r, g, b).gamma_multiply(if s.closed { 1.0 } else { 0.3 }));
                y0 += v;
            }
            if s.stack_index == cur {
                p.rect_stroke(Rect::from_two_pos(ch.at(k as f64, 0.0), ch.at(k as f64 + 1.0, maxa)), 0.0, Stroke::new(1.5_f32, Color32::WHITE));
            }
            if s.evans.is_some() {
                p.circle_filled(ch.at(k as f64 + 0.5, maxa * 0.97), 2.0, Color32::from_rgb(255, 230, 60));
            }
        }
        ch.axis_labels(ui, "영상 순서", "cm²");
        if let Some(pos) = ch.resp.interact_pointer_pos() {
            if ch.resp.clicked() {
                let k = ((pos.x - ch.plot.left()) / ch.plot.width() * slices.len() as f32).floor() as usize;
                if let Some(s) = slices.get(k) {
                    if let Some(uid) = self.brain.run.as_ref().map(|r| r.uid.clone()) {
                        if let Some(vi) = (0..self.rows * self.cols).find(|v| self.views[*v].series_uid.as_deref() == Some(uid.as_str())) {
                            self.views[vi].index = s.stack_index.min(self.views[vi].stack.len().saturating_sub(1));
                            self.sync_from(vi);
                        }
                    }
                }
            }
        }
        legend_line(ui, &[BClass::Brain, BClass::Dense, BClass::Ext, BClass::Vent]);
    }
}

impl ViewerApp {
    /// Colour bar of the continuous HU view, left edge of the pane, with the literature ranges.
    fn draw_hu_bar(&self, p: &egui::Painter, rect: Rect, shift: f32) {
        if rect.height() < 260.0 || rect.width() < 300.0 {
            return;
        }
        let (lo, hi) = (0.0f32, 110.0f32);
        let bar = Rect::from_min_size(Pos2::new(rect.left() + 12.0, rect.center().y - 120.0), Vec2::new(14.0, 240.0));
        let y_of = |hu: f32| bar.bottom() - (hu - lo) / (hi - lo) * bar.height();
        p.rect_filled(bar.expand(3.0), 3.0, Color32::from_black_alpha(170));
        let n = 120;
        for k in 0..n {
            let h0 = lo + (hi - lo) * k as f32 / n as f32;
            let h1 = lo + (hi - lo) * (k + 1) as f32 / n as f32;
            let c = match brain::blood_ramp((h0 + h1) / 2.0) {
                Some((r, g, b, a)) => {
                    // over the bar's black backing, as on brain grey (~35 HU) it reads lighter
                    let f = a as f32 / 255.0;
                    let m = |v: u8| (v as f32 * f + 90.0 * (1.0 - f)) as u8;
                    Color32::from_rgb(m(r), m(g), m(b))
                }
                None => Color32::from_gray(25),
            };
            p.rect_filled(Rect::from_x_y_ranges(bar.x_range(), y_of(h1)..=y_of(h0)), 0.0, c);
        }
        let f = FontId::proportional(11.0);
        let txt = |y: f32, s: &str, c: Color32| {
            let pos = Pos2::new(bar.right() + 8.0, y);
            p.text(pos + Vec2::new(1.0, 1.0), Align2::LEFT_CENTER, s, f.clone(), Color32::BLACK);
            p.text(pos, Align2::LEFT_CENTER, s, f.clone(), c);
        };
        // bracket per range
        let span = |a: f32, b: f32, label: &str, c: Color32| {
            let x = bar.right() + 4.0;
            p.line_segment([Pos2::new(x, y_of(a)), Pos2::new(x, y_of(b))], Stroke::new(2.0_f32, c));
            txt((y_of(a) + y_of(b)) / 2.0, label, c);
        };
        let grey = Color32::from_gray(215);
        p.text(Pos2::new(bar.left() - 2.0, bar.top() - 8.0), Align2::LEFT_BOTTOM, "HU 연속 보기 (뇌 실질 기준)", FontId::proportional(12.0), Color32::WHITE);
        // labels in this slice's HU: typical ranges moved by the slice's parenchyma offset
        let d = shift.round();
        let lab = |a: f32, b: f32, what: &str| format!("{:.0}–{:.0} {what}", a + d, b + d);
        span(0.0, 15.0, "0–15 뇌척수액·부종 (보정 안 함)", grey);
        span(20.0, 30.0, &lab(20.0, 30.0, "백질"), grey);
        span(30.0, 42.0, &lab(30.0, 42.0, "회백질"), grey);
        span(42.0, 55.0, &lab(42.0, 55.0, "경계: 빈혈·초급성·얇은 축외"), Color32::from_rgb(255, 150, 120));
        span(55.0, 90.0, &lab(55.0, 90.0, "급성 혈종 (축내=축외)"), Color32::from_rgb(255, 90, 80));
        span(100.0, 110.0, ">100 석회·뼈 (회색)", grey);
        if d >= 1.0 {
            p.text(Pos2::new(bar.left() - 2.0, bar.bottom() + 8.0), Align2::LEFT_TOP, format!("뇌 실질 +{d:.0} HU 보정
(장비·kV·빔 경화)"), FontId::proportional(11.0), Color32::from_rgb(230, 200, 140));
        }
    }
}

/// Literature notes shown under the hemorrhage check (what HU can and cannot tell).
const BRAIN_LIT: &[(&str, &str)] = &[
    ("혈액의 HU", "응고된 급성 혈종 50–80 HU(대개 60–80). HU는 헤마토크릿에 거의 직선 비례 — 혈색소가 주로 X선을 흡수 (New & Aronow, Radiology 1976;121:635). 초급성(응고 전, 수 시간 이내) 혈액은 40–60 HU로 낮고 소용돌이(swirl) 모양. 혈색소 < 8–10 g/dL 빈혈이면 급성 혈종이 뇌와 같은 음영(등음영)일 수 있음."),
    ("축내(뇌실질) vs 축외 출혈", "HU로는 구분되지 않음 — 같은 혈액. 구분은 위치·모양: 경막외 = 양볼록, 봉합선을 넘지 않음 / 경막하 = 초승달, 봉합선은 넘고 대뇌낫·천막은 못 넘음 / 지주막하 = 고랑·수조 / 뇌실질 = 실질 안, 주위 부종(저음영). 이 프로그램도 위치 규칙으로 나눔. 얇은 축외 혈종은 두개골과 부분용적으로 섞여 40–55 HU로 낮거나 뼈 쪽은 높게 보임."),
    ("시간에 따른 변화 (경막하)", "급성(~3일) 고음영 → 아급성(~1–3주) 뇌와 등음영 → 만성(3주~) 저음영. 등음영 시기는 HU만으로 놓치기 쉬움 — 중심선 이동·고랑 소실·회백질 경계 밀림을 봄."),
    ("고혈압 환자", "고혈압성 뇌출혈의 전형 위치: 조가비핵(가장 흔함)·시상·교뇌·소뇌, 그리고 뇌실 내 파급. 고혈압성 과관류(PRES, 가역성 후두부 뇌병증)는 혈관성 부종 = 두정·후두엽 피질하 백질의 양측 저음영(수 HU 낮음). 비조영 CT 민감도가 낮아 MRI FLAIR가 표준; 이 '급성 출혈 자동 확인'은 PRES를 판정하지 않음 (PRES의 출혈 합병 ~15%는 출혈로 잡힐 수 있음)."),
    ("투석 환자", "① 빈혈 → 급성 혈액 HU 저하, 등음영 경막하 혈종 위험 ② 경막하 혈종 발생 위험이 일반인보다 높음(헤파린·혈소판 기능 저하) ③ 뇌 위축이 나이보다 큼 ④ 투석 불균형 증후군·저나트륨 교정 등에서 뇌부종 ⑤ 혈관·기저핵 석회(> 100 HU, 출혈 아님). 이 프로그램은 '투석 상태'를 판정하지 않음 — 빈혈이면 출혈 기준(≥ 44 HU)을 낮춰 보고 직접 확인하세요."),
    ("교모종(glioma) 구분", "비조영 CT로는 신뢰성 있게 구분 불가. 저등급: 경계 흐린 저음영(백질과 비슷하거나 낮음), 석회 가능(희소돌기아교종). 고등급/교모세포종: 불균질, 중심 괴사(저음영), 주변 손가락 모양 혈관성 부종, 종괴 효과, 뇌량을 넘는 나비 모양, 종양 내 출혈. 확인은 조영 CT/MRI. 이 프로그램은 종양 내 출혈만 '출혈'로 잡을 수 있음."),
    ("뇌실 주위 저음영의 감별", "HU는 모두 비슷(백질보다 수–10 HU 낮음) — 모양·대칭·뇌실 모양으로 구분.
• 정상압수두증(iNPH): 뇌실 확대(Evans > 0.3), 뇌량각 < 90°, 실비우스열 넓고 고위 원개부 고랑 좁음(DESH); 뇌실 주위 저음영은 얇고 매끈한 대칭 테(특히 전각 끝 'capping').
• 급성/중증 폐쇄성 수두증: 뇌실막 경유(transependymal) 부종 = 뇌실 둘레 매끈하고 두꺼운 '후광', 측두각 풍선 확장, 전각 둥글어짐, 고랑 소실.
• 소혈관질환(백질 고신호 / leukoaraiosis): 불규칙·조각난 저음영이 깊은 백질로 퍼짐, 뇌실은 정상 또는 위축에 따른 확대(Fazekas 등급).
• 교모세포종 R/O: 비대칭, 종괴 효과, 뇌실 벽 침윤·뇌량 침범, 불규칙 경계 — 조영 MRI 필요.
이 프로그램의 '백질 변화' 항목은 뇌실 주위 0–5 mm와 10–20 mm 띠의 HU 차이만 잼."),
];

fn legend_line(ui: &mut egui::Ui, cs: &[BClass]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for c in cs {
            let (r, g, b) = c.rgb();
            let (rc, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(rc, 2.0, Color32::from_rgb(r, g, b));
            ui.label(RichText::new(c.name()).small());
        }
    });
}

/// A small x-y chart area.
struct Chart {
    painter: egui::Painter,
    plot: Rect,
    xr: (f64, f64),
    yr: (f64, f64),
    resp: egui::Response,
}

impl Chart {
    fn new(ui: &mut egui::Ui, h: f32, xr: (f64, f64), yr: (f64, f64)) -> Chart {
        let w = ui.available_width().max(240.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h + 22.0), Sense::click());
        let plot = Rect::from_min_max(rect.min + Vec2::new(34.0, 6.0), rect.max - Vec2::new(8.0, 22.0));
        let painter = ui.painter_at(rect);
        painter.rect_filled(plot, 2.0, Color32::from_rgb(20, 22, 26));
        Chart { painter, plot, xr, yr, resp }
    }
    fn at(&self, x: f64, y: f64) -> Pos2 {
        let fx = ((x - self.xr.0) / (self.xr.1 - self.xr.0)) as f32;
        let fy = ((y - self.yr.0) / (self.yr.1 - self.yr.0)) as f32;
        Pos2::new(self.plot.left() + fx * self.plot.width(), self.plot.bottom() - fy * self.plot.height())
    }
    fn grid(&self, ui: &egui::Ui, xs: &[f64], ys: &[f64], fy: impl Fn(f64) -> String) {
        let weak = ui.visuals().weak_text_color();
        for x in xs {
            let a = self.at(*x, self.yr.0);
            self.painter.line_segment([a, Pos2::new(a.x, self.plot.top())], Stroke::new(0.5_f32, Color32::from_gray(45)));
            self.painter.text(a + Vec2::new(0.0, 2.0), Align2::CENTER_TOP, format!("{x:.0}"), FontId::proportional(9.5), weak);
        }
        for y in ys {
            let a = self.at(self.xr.0, *y);
            self.painter.line_segment([a, Pos2::new(self.plot.right(), a.y)], Stroke::new(0.5_f32, Color32::from_gray(45)));
            self.painter.text(a - Vec2::new(3.0, 0.0), Align2::RIGHT_CENTER, fy(*y), FontId::proportional(9.5), weak);
        }
    }
    fn dashed_h(&self, y: f64, c: Color32) {
        let (a, b) = (self.at(self.xr.0, y), self.at(self.xr.1, y));
        let mut x = a.x;
        while x < b.x {
            self.painter.line_segment([Pos2::new(x, a.y), Pos2::new((x + 5.0).min(b.x), a.y)], Stroke::new(1.3_f32, c));
            x += 9.0;
        }
    }
    fn axis_labels(&self, ui: &egui::Ui, x: &str, y: &str) {
        let weak = ui.visuals().weak_text_color();
        self.painter.text(Pos2::new(self.plot.right(), self.plot.bottom() + 12.0), Align2::RIGHT_TOP, x, FontId::proportional(9.5), weak);
        self.painter.text(self.plot.left_top() + Vec2::new(-30.0, -4.0), Align2::LEFT_TOP, y, FontId::proportional(9.5), weak);
    }
}

fn method_color(m: &str) -> Color32 {
    match m {
        "SIENAX" => Color32::from_rgb(110, 170, 255),
        "SPM" => Color32::from_rgb(120, 210, 140),
        "VBM" => Color32::from_rgb(230, 180, 90),
        "SyMap" => Color32::from_rgb(200, 130, 230),
        _ => Color32::from_rgb(170, 170, 180),
    }
}

fn brain_bpf_chart(ui: &mut egui::Ui, t: &Totals, age: Option<f64>, fit: &brain::BpfFit) {
    ui.label(RichText::new("뇌 실질 비율(BPF) — 건강인 연구 평균과 비교").strong());
    ui.label(RichText::new(format!("점 = 문헌의 건강인 집단 평균 {}개 (Vågberg 2017 표 1, MRI) · 선 = 그 점들의 2차 곡선 · 띠 = ±2SD (연구 평균 간 흩어짐)", brain::BPF_STUDIES.len())).small().weak());
    let ch = Chart::new(ui, 170.0, (20.0, 90.0), (0.60, 1.00));
    let p = &ch.painter;
    ch.grid(ui, &[20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0], &[0.6, 0.7, 0.8, 0.9, 1.0], |v| format!("{v:.1}"));
    // band and curve
    let mut upper = Vec::new();
    let mut lower = Vec::new();
    let mut mid = Vec::new();
    let mut a: f64 = 20.0;
    while a <= 90.0 {
        let m = fit.at(a.clamp(21.0, 83.0));
        upper.push(ch.at(a, (m + 2.0 * fit.sd).min(1.0)));
        lower.push(ch.at(a, (m - 2.0 * fit.sd).max(0.6)));
        mid.push(ch.at(a, m));
        a += 2.0;
    }
    for i in 0..mid.len() - 1 {
        let quad = vec![upper[i], upper[i + 1], lower[i + 1], lower[i]];
        p.add(egui::Shape::convex_polygon(quad, Color32::from_rgba_unmultiplied(90, 160, 120, 40), Stroke::NONE));
    }
    p.add(egui::Shape::line(mid, Stroke::new(1.8_f32, Color32::from_rgb(120, 220, 150))));
    p.add(egui::Shape::line(lower, Stroke::new(1.0_f32, Color32::from_rgb(90, 160, 120))));
    // study points
    let hover = ch.resp.hover_pos();
    let mut tip: Option<String> = None;
    for s in brain::BPF_STUDIES {
        let pt = ch.at(s.age, s.bpf);
        let r = (1.5 + (s.n as f32).sqrt() * 0.18).min(5.0);
        p.circle_filled(pt, r, method_color(s.method).gamma_multiply(0.85));
        if let Some(h) = hover {
            if h.distance(pt) < r + 2.0 {
                tip = Some(format!("{} · {} · n={} · {:.1}세 · BPF {:.3}", s.author, s.method, s.n, s.age, s.bpf));
            }
        }
    }
    // patient
    if t.bpf > 0.0 {
        let lower_now = age.map(|a| fit.at(a.clamp(21.0, 83.0)) - 2.0 * fit.sd);
        let c = match lower_now {
            Some(l) if t.bpf < l => BAD,
            Some(_) => OK,
            None => GREY,
        };
        match age {
            Some(a) => {
                let pt = ch.at(a.clamp(20.0, 90.0), t.bpf.clamp(0.6, 1.0));
                p.circle_filled(pt, 7.0, Color32::BLACK);
                p.circle_filled(pt, 5.5, c);
                p.text(pt + Vec2::new(9.0, 0.0), Align2::LEFT_CENTER, format!("이 환자 {:.3}", t.bpf), FontId::proportional(11.0), Color32::WHITE);
            }
            None => {
                ch.dashed_h(t.bpf.clamp(0.6, 1.0), c);
                p.text(ch.at(89.0, t.bpf.clamp(0.6, 1.0)), Align2::RIGHT_BOTTOM, format!("이 환자 {:.3} (나이 모름)", t.bpf), FontId::proportional(11.0), c);
            }
        }
    }
    ch.axis_labels(ui, "나이 (세)", "BPF");
    if let Some(tt) = tip {
        ch.resp.on_hover_text(tt);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for m in ["SIENAX", "SPM", "VBM", "SyMap", "Other"] {
            let (rc, _) = ui.allocate_exact_size(Vec2::new(9.0, 9.0), Sense::hover());
            ui.painter().circle_filled(rc.center(), 4.0, method_color(m));
            ui.label(RichText::new(m).small());
        }
    });
}

fn brain_composition(ui: &mut egui::Ui, t: &Totals) {
    ui.label(RichText::new("두개강 구성").strong());
    let parts = [(BClass::Brain, t.brain), (BClass::Dense, t.dense), (BClass::Ext, t.ext), (BClass::Vent, t.vent)];
    let total = t.icv.max(1e-9);
    let w = ui.available_width().max(200.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
    let p = ui.painter_at(rect);
    let mut x = rect.left();
    let mut tip = String::new();
    for (c, v) in parts {
        let dw = (v / total) as f32 * rect.width();
        let (r, g, b) = c.rgb();
        let rr = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(x + dw, rect.bottom()));
        p.rect_filled(rr, 0.0, Color32::from_rgb(r, g, b));
        if dw > 46.0 {
            p.text(rr.center(), Align2::CENTER_CENTER, format!("{:.0}%", v / total * 100.0), FontId::proportional(10.0), Color32::BLACK);
        }
        tip += &format!("{}: {:.1} mL ({:.1}%)\n", c.name(), v, v / total * 100.0);
        x += dw;
    }
    resp.on_hover_text(tip.trim_end().to_string());
    legend_line(ui, &[BClass::Brain, BClass::Dense, BClass::Ext, BClass::Vent]);
}

const METHOD: &str = "자동·결정적 방법 (학습 모델 없음, 같은 입력 → 같은 결과)\n\
1) 영상마다 3×3 중앙값 필터 후 HU ≥ 뼈 경계를 두개골로 봅니다.\n\
2) 영상 가장자리에서 두개골을 넘지 않고 닿을 수 있는 곳 = 바깥. 두개골로 완전히 둘러싸인 가장 큰 연부조직 덩어리 = 두개강 (두개골이 '항아리'처럼 뇌를 감싸는 성질). 고리가 열린 영상(두개저·대후두공)은 부피에서 뺍니다.\n\
3) 두개강 안을 HU로 나눕니다: CSF / 뇌 실질 / 고음영 / 석회 / 지방·공기.\n\
4) CSF 덩어리 중 두개골 안쪽 면에서 '뇌실 판정 거리' 안에 닿지 않고 20 mm² 이상인 것 = 뇌실, 나머지 = 뇌고랑·수조.\n\
5) Evans index: 두개강의 긴 축(2차 모멘트)을 앞뒤 축으로 삼아 머리 돌아감을 보정하고, 뇌실 앞쪽 절반에서 좌우 양쪽에 걸친 최대 폭(전각)을 같은 영상·같은 방향의 두개 내경 최대 폭으로 나눕니다. 표식(landmark)을 찍지 않으며, 측정선은 영상 위에 그려 눈으로 확인할 수 있습니다.\n\
한계: 부분용적(얇은 뇌고랑은 뇌로 셈), 빔 경화, 두개골 결손·수술 후, 큰 출혈·종괴, 소아(전각·두개 비율이 다름)에서는 값이 틀릴 수 있습니다. 회백질/백질은 CT 대조가 낮아 나누지 않습니다.";

const REFS: &str = "• Evans WA. An encephalographic ratio for estimating ventricular enlargement and cerebral atrophy. Arch Neurol Psychiatry 1942;47:931–937 — EI > 0.30\n\
• Relkin N et al. Diagnosing idiopathic normal-pressure hydrocephalus. Neurosurgery 2005;57(3 Suppl):S4–16 — 뇌실 확대 기준 EI > 0.3\n\
• Brix MK et al. The Evans' Index revisited: new cut-off levels for use in radiological assessment of ventricular enlargement in the elderly. Eur J Radiol 2017 (doi:10.1016/j.ejrad.2017.07.013) — 65–84세 남/여 97.5 백분위: 0.34/0.32, 0.36/0.33, 0.37/0.34, 0.37/0.36. 건강인의 29%가 EI ≥ 0.30\n\
• Vågberg M, Granåsen G, Svenningsson A. Brain parenchymal fraction in healthy adults — a systematic review of the literature. PLoS One 2017;12:e0170018 — 표 1의 건강인 집단 평균(BPV/ICV, 통합 분석에 포함된 행). 논문은 회귀 계수를 싣지 않아, 곡선은 이 프로그램이 같은 점으로 계산한 것입니다. 방법 간 차이가 BPF 0.038–0.17로 커서 개인 판정보다 추세 비교용입니다.\n\
• Cauley KA, Hu Y, Fielden SW. Aging and the brain: a quantitative study of clinical CT images. AJNR 2020;41:809–814 — 정상 소견 임상 두부 CT 354건(18–101세)에서 CT로 구한 BPF가 나이와 강하게 관련(R² 남 0.908, 여 0.950). 본문 계수를 확인하지 못해 그래프에는 쓰지 않았습니다.";

impl ViewerApp {
    pub(super) fn brain_clear_cache(&self) {
        self.brain.cache.borrow_mut().clear();
    }
}

#[cfg(test)]
mod marker_tests {
    use eframe::egui::{self, Event, PointerButton, Pos2, RawInput, Rect, Sense, Vec2};

    /// The pane registers a click-and-drag area over the whole image first; a marker registered
    /// later on top of it must receive the drag (egui hit test: top-most drag widget wins).
    #[test]
    fn marker_on_top_of_the_pane_gets_the_drag() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let marker_at = Pos2::new(300.0, 300.0);
        let mut pane_dragged = false;
        let mut marker_moves = 0;
        let frame = |events: Vec<Event>, pane_dragged: &mut bool, marker_moves: &mut i32| {
            let input = RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pane = ui.interact(screen, egui::Id::new("pane"), Sense::click_and_drag());
                    if pane.dragged() {
                        *pane_dragged = true;
                    }
                    let m = ui.interact(Rect::from_center_size(marker_at, Vec2::splat(20.0)), ui.id().with(("evans-marker", 0usize, 0usize)), Sense::drag());
                    if m.dragged() && m.interact_pointer_pos().is_some() {
                        *marker_moves += 1;
                    }
                });
            });
        };
        frame(vec![], &mut pane_dragged, &mut marker_moves);
        frame(vec![Event::PointerMoved(marker_at)], &mut pane_dragged, &mut marker_moves);
        frame(vec![Event::PointerButton { pos: marker_at, button: PointerButton::Primary, pressed: true, modifiers: Default::default() }], &mut pane_dragged, &mut marker_moves);
        for k in 1..8 {
            frame(vec![Event::PointerMoved(marker_at + Vec2::new(-3.0 * k as f32, -2.0 * k as f32))], &mut pane_dragged, &mut marker_moves);
        }
        frame(vec![Event::PointerButton { pos: marker_at + Vec2::new(-21.0, -14.0), button: PointerButton::Primary, pressed: false, modifiers: Default::default() }], &mut pane_dragged, &mut marker_moves);
        assert!(marker_moves > 0, "the marker never got the drag");
        assert!(!pane_dragged, "the pane got the drag too");
    }
}
