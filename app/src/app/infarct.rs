//! Infarct tab (analysis module): acute infarct on diffusion MRI (`crate::infarct`).
//! DWI / ADC / FLAIR are recognised from the study (names, Image Type, b-values, geometry) or
//! from what the panes of a 2×2 layout show (image content); the person can set each one in
//! the ribbon. The series are read a few images per frame, then analysed once. The result is
//! drawn over every parallel pane of the same frame of reference, and a click with the
//! "위치 확인" tool says whether that spot is restricted.

use super::*;
use crate::infarct::{self, Img, InfResult, Input, Kind, Probe, SerInfo, Verdict};

/// role of an image in the job
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Dwi,
    Adc,
    Flair,
}

struct Job {
    dwi: String,
    adc: Option<String>,
    flair: Option<String>,
    keys: Vec<(Role, ImgKey, u32, Option<Geom>, Option<f64>)>,
    next: usize,
    waited: u32,
    imgs: Vec<(Role, Img)>,
}

pub(super) struct InfRun {
    pub dwi_uid: String,
    pub adc_uid: Option<String>,
    pub flair_uid: Option<String>,
    pub adc_src: String,
    pub title: String,
    pub res: InfResult,
    pub input: Input,
    pub grid: Vec<Geom>,
    pub frame_of_ref: String,
    pub notes: Vec<String>,
}

pub(super) struct ProbeHit {
    pub p: Probe,
    /// the series of the pane that was clicked (its label shows the verdict)
    pub uid: String,
}

pub(super) struct InfarctState {
    pub show: bool,
    pub overlay: bool,
    pub alpha: f32,
    pub show_shine: bool,
    pub show_artifact: bool,
    pub dwi: Option<String>,
    pub adc: Option<String>,
    pub flair: Option<String>,
    /// calculate the ADC from b0 / high b even when an ADC series exists
    pub adc_compute: bool,
    pub use_flair: bool,
    job: Option<Job>,
    pub run: Option<InfRun>,
    pub note: String,
    pub probe_mode: bool,
    pub probe: Option<ProbeHit>,
    pub sel: Option<usize>,
    /// pane recognition waiting for images (frames left)
    pane_wait: u32,
    pane_then_run: bool,
    /// how the series were chosen
    pub how: String,
    /// checks: point (analysis grid x, y, slice) to check once the run is ready
    pub test_probe: Option<(usize, usize, usize)>,
}

impl Default for InfarctState {
    fn default() -> Self {
        InfarctState {
            show: false,
            overlay: true,
            alpha: 0.55,
            show_shine: true,
            show_artifact: false,
            dwi: None,
            adc: None,
            flair: None,
            adc_compute: false,
            use_flair: true,
            job: None,
            run: None,
            note: String::new(),
            probe_mode: false,
            probe: None,
            sel: None,
            pane_wait: 0,
            pane_then_run: false,
            how: String::new(),
            test_probe: None,
        }
    }
}

impl InfarctState {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.pane_wait > 0
    }
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.job.as_ref().map(|j| (j.next, j.keys.len()))
    }
}

fn shown(v: Verdict, st: &InfarctState) -> bool {
    match v {
        Verdict::Likely | Verdict::Suspect => true,
        Verdict::Artifact => st.show_artifact,
        Verdict::Shine => st.show_shine,
    }
}

fn col(v: Verdict) -> Color32 {
    let (r, g, b) = v.rgb();
    Color32::from_rgb(r, g, b)
}

fn rgb(c: (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// ADC gauge: the coloured normal / abnormal ranges, a marker at `adc`, a white tick at this
/// slice's normal parenchyma and a cyan tick at the opposite side. `full` adds the scale.
fn adc_gauge(painter: &egui::Painter, r: Rect, adc: f32, slice_ref: Option<f32>, contra: Option<f32>, full: bool) {
    let x_of = |v: f32| r.left() + (v.clamp(0.0, infarct::GAUGE_MAX) / infarct::GAUGE_MAX) * r.width();
    painter.rect_filled(r.expand(1.5), 2.0, Color32::from_black_alpha(170));
    for (a, b, _, c) in infarct::ADC_ZONES {
        painter.rect_filled(Rect::from_min_max(Pos2::new(x_of(a), r.top()), Pos2::new(x_of(b), r.bottom())), 0.0, rgb(c));
    }
    if let Some(v) = slice_ref.filter(|v| *v > 0.0) {
        let x = x_of(v);
        painter.line_segment([Pos2::new(x, r.top() - 2.0), Pos2::new(x, r.bottom() + 2.0)], Stroke::new(1.5_f32, Color32::WHITE));
    }
    if let Some(v) = contra.filter(|v| *v > 0.0) {
        let x = x_of(v);
        painter.line_segment([Pos2::new(x, r.top() - 2.0), Pos2::new(x, r.bottom() + 2.0)], Stroke::new(1.5_f32, Color32::from_rgb(80, 230, 255)));
    }
    let x = x_of(adc);
    let t = r.top() - 1.0;
    let tri = vec![Pos2::new(x, t + 2.0), Pos2::new(x - 6.0, t - 8.0), Pos2::new(x + 6.0, t - 8.0)];
    painter.add(egui::Shape::convex_polygon(tri, Color32::WHITE, Stroke::new(1.0_f32, Color32::BLACK)));
    painter.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], Stroke::new(2.0_f32, Color32::BLACK));
    if full {
        let font = egui::FontId::proportional(10.5);
        for v in [infarct::ADC_CORE, 1100.0, 1400.0] {
            painter.text(Pos2::new(x_of(v), r.bottom() + 2.0), Align2::CENTER_TOP, format!("{v:.0}"), font.clone(), Color32::from_rgb(190, 195, 205));
        }
        painter.text(Pos2::new(r.left(), r.bottom() + 2.0), Align2::LEFT_TOP, "0", font.clone(), Color32::from_rgb(190, 195, 205));
        painter.text(Pos2::new(r.right(), r.bottom() + 2.0), Align2::RIGHT_TOP, format!("{:.0}+", infarct::GAUGE_MAX), font, Color32::from_rgb(190, 195, 205));
    }
}

impl ViewerApp {
    // --------------------------------------------------------------------------------------
    // series
    // --------------------------------------------------------------------------------------

    /// All image series of the study shown in the active pane (or any pane).
    pub(super) fn infarct_series_list(&self) -> Vec<SerInfo> {
        let uid = std::iter::once(self.active).chain(0..self.views.len()).filter_map(|vi| self.views.get(vi).and_then(|v| v.series_uid.clone())).next();
        let Some(r) = uid.and_then(|u| self.find_series(&u)) else { return vec![] };
        let Some(study) = self.lib.study(r) else { return vec![] };
        study
            .series
            .iter()
            .filter(|s| s.modality == "MR" || s.modality.is_empty())
            .map(|s| SerInfo {
                uid: s.uid.clone(),
                desc: format!("{}{}", s.number.map(|n| format!("Se {n} ")).unwrap_or_default(), s.desc),
                image_type: String::new(),
                is_adc_kind: s.kind == MapKind::Adc,
                geom: s.stack_geoms().into_iter().flatten().next(),
                bvals: s.stack_bvals(),
            })
            .collect()
    }

    pub(super) fn infarct_autopick(&mut self) {
        let list = self.infarct_series_list();
        if list.is_empty() {
            self.message = "열린 MRI 검사가 없습니다.".into();
            return;
        }
        let p = infarct::pick(&list);
        self.infarct.dwi = p.dwi.clone();
        self.infarct.adc = p.adc.clone();
        self.infarct.flair = p.flair.clone();
        self.infarct.how = "자동 인식 (이름·Image Type·b값·위치)".into();
        self.message = match (&p.dwi, &p.adc) {
            (Some(d), Some(a)) => format!("DWI: {} · ADC: {}{}", self.series_label(d), self.series_label(a), p.flair.as_deref().map(|f| format!(" · FLAIR: {}", self.series_label(f))).unwrap_or_default()),
            (Some(d), None) => format!("DWI: {} — ADC 시리즈가 없어 b0·고 b값에서 계산합니다 (b0가 있으면).", self.series_label(d)),
            _ => "DWI·ADC를 이름으로 찾지 못했습니다. 2×2 창에 DWI·ADC를 띄우고 [창에서 인식]을 누르거나, 리본에서 직접 지정하세요.".into(),
        };
    }

    /// Stack index of a high-b image near the middle (for an interleaved b0 / b1000 series).
    fn infarct_high_b_index(&self, uid: &str) -> Option<usize> {
        let s = self.lib.series(self.find_series(uid)?)?;
        let b = s.stack_bvals();
        let bmax = b.iter().flatten().fold(0.0f64, |a, x| a.max(*x));
        let idx: Vec<usize> = (0..b.len()).filter(|i| bmax < 300.0 || b[*i].map(|v| (v - bmax).abs() < 1.0).unwrap_or(false)).collect();
        idx.get(idx.len() / 2).copied()
    }

    /// Recognise DWI and ADC among the series shown in the panes (2×2): headers first, then the
    /// image content (DWI b ≥ 500: CSF dark; ADC: CSF bright and values in an ADC range, on
    /// the DWI's own grid).
    pub(super) fn infarct_from_panes(&mut self, then_run: bool) {
        let n = self.rows * self.cols;
        let mut uids: Vec<String> = Vec::new();
        for vi in 0..n.min(self.views.len()) {
            if let Some(u) = self.views[vi].series_uid.clone() {
                if !uids.contains(&u) {
                    uids.push(u);
                }
            }
        }
        if uids.is_empty() {
            self.infarct.note = "창에 시리즈가 없습니다. 2×2 창에 DWI와 ADC를 띄우세요.".into();
            return;
        }
        let all = self.infarct_series_list();
        let list: Vec<SerInfo> = all.into_iter().filter(|s| uids.contains(&s.uid)).collect();
        let mut p = infarct::pick(&list);
        if std::env::var("DV_TEST_INFARCT_CONTENT_ONLY").is_ok() {
            // checks: as if no name or header helped
            p = infarct::Picks::default();
        }
        // content of one image of each pane series
        let mut stats: Vec<(String, Option<(f32, f32)>, Option<Geom>)> = Vec::new();
        let mut waiting = false;
        for s in &list {
            let Some(r) = self.find_series(&s.uid) else { continue };
            let Some(ser) = self.lib.series(r) else { continue };
            let stack = ser.stack();
            let i = self.infarct_high_b_index(&s.uid).unwrap_or(stack.len() / 2);
            let Some(key) = stack.get(i) else { continue };
            let st = match self.dec.get(&key.0, true) {
                Entry::Ready(img) if !img.frames.is_empty() => {
                    let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
                    match &f.pixels {
                        Pixels::Mono(px) => infarct::content_stats(px, f.width as usize, f.height as usize),
                        _ => None,
                    }
                }
                Entry::Loading => {
                    waiting = true;
                    None
                }
                _ => None,
            };
            stats.push((s.uid.clone(), st, s.geom));
        }
        if waiting && self.infarct.pane_wait == 0 {
            self.infarct.pane_wait = 400;
            self.infarct.pane_then_run = then_run;
            self.infarct.note = "창의 영상을 읽는 중…".into();
            return;
        }
        if waiting {
            return;
        }
        self.infarct.pane_wait = 0;
        let mut why = Vec::new();
        // the ADC is made from the DWI, so the two share their grid exactly: a CSF-dark series
        // and a CSF-bright series in ADC units on the same grid are the pair (T1 is CSF-dark too,
        // but has no such partner)
        let same = |a: &Option<Geom>, b: &Option<Geom>| match (a, b) {
            (Some(a), Some(b)) => a.parallel_to(b) && a.rows == b.rows && a.cols == b.cols && (a.col_sp - b.col_sp).abs() < 0.05,
            _ => false,
        };
        if p.dwi.is_none() || p.adc.is_none() {
            let dark = |s: &Option<(f32, f32)>| s.map(|s| s.0 < 1.3).unwrap_or(false);
            let bright = |s: &Option<(f32, f32)>| s.map(|s| s.0 >= 1.4 && infarct::adc_units_plausible(s.1)).unwrap_or(false);
            let mut pair: Option<(String, String, f32)> = None;
            for d in &stats {
                if !dark(&d.1) || p.dwi.as_ref().map(|u| u != &d.0).unwrap_or(false) {
                    continue;
                }
                for a in &stats {
                    if a.0 == d.0 || !bright(&a.1) || !same(&d.2, &a.2) || p.adc.as_ref().map(|u| u != &a.0).unwrap_or(false) {
                        continue;
                    }
                    let r = d.1.unwrap().0;
                    if pair.as_ref().map(|x| r < x.2).unwrap_or(true) {
                        pair = Some((d.0.clone(), a.0.clone(), r));
                    }
                }
            }
            if let Some((d, a, _)) = pair {
                if p.dwi.is_none() {
                    why.push(format!("DWI = {} (영상 내용: 뇌척수액이 어둡고 ADC와 같은 격자)", self.series_label(&d)));
                }
                if p.adc.is_none() {
                    why.push(format!("ADC = {} (영상 내용: 뇌척수액이 밝고 DWI와 같은 격자)", self.series_label(&a)));
                }
                p.dwi = Some(d);
                p.adc = Some(a);
            }
        }
        if p.dwi.is_none() {
            // CSF dark relative to the head median
            // EPI diffusion is a small matrix (≤ 256); a T1 is usually finer
            let key = |s: &(String, Option<(f32, f32)>, Option<Geom>)| (s.2.map(|g| g.cols > 256).unwrap_or(false), (s.1.unwrap().0 * 1000.0) as i64);
            p.dwi = stats.iter().filter(|(u, s, _)| Some(u) != p.adc.as_ref() && s.map(|s| s.0 < 1.3).unwrap_or(false)).min_by_key(|s| key(s)).map(|x| x.0.clone());
            if let Some(d) = &p.dwi {
                why.push(format!("DWI = {} (영상 내용: 뇌척수액이 어두움 — T1이 아닌지 확인하세요)", self.series_label(d)));
            }
        }
        if p.adc.is_none() {
            let dg = p.dwi.as_ref().and_then(|d| stats.iter().find(|x| &x.0 == d)).and_then(|x| x.2);
            p.adc = stats
                .iter()
                .filter(|(u, s, _)| Some(u) != p.dwi.as_ref() && s.map(|s| s.0 >= 1.4 && infarct::adc_units_plausible(s.1)).unwrap_or(false))
                .max_by_key(|(_, _, g)| match (g, dg) {
                    (Some(g), Some(d)) if g.parallel_to(&d) && g.rows == d.rows && g.cols == d.cols => 2,
                    (Some(g), Some(d)) if g.parallel_to(&d) => 1,
                    _ => 0,
                })
                .map(|x| x.0.clone());
            if let Some(a) = &p.adc {
                why.push(format!("ADC = {} (영상 내용: 뇌척수액이 밝고 값이 ADC 범위)", self.series_label(a)));
            }
        }
        if p.dwi.is_none() {
            self.infarct.note = "창에서 DWI를 찾지 못했습니다 (b ≥ 500 확산 영상에서 뇌척수액이 어두워야 합니다). 리본의 [DWI ▾]에서 지정하세요.".into();
            return;
        }
        self.infarct.dwi = p.dwi.clone();
        self.infarct.adc = p.adc.clone();
        if p.flair.is_some() {
            self.infarct.flair = p.flair.clone();
        }
        self.infarct.how = if why.is_empty() { "창의 시리즈에서 인식 (머리글)".into() } else { format!("창의 시리즈에서 인식 — {}", why.join(" · ")) };
        self.infarct.note.clear();
        self.message = self.infarct.how.clone();
        if then_run {
            self.infarct_start();
        }
    }

    /// DWI | ADC on top, FLAIR | b0 (or the DWI again) below, all on the same slice.
    pub(super) fn infarct_layout(&mut self) {
        let Some(d) = self.infarct.dwi.clone() else {
            self.message = "먼저 DWI를 지정하세요.".into();
            return;
        };
        self.set_layout(2, 2);
        let panes: [Option<String>; 4] = [Some(d.clone()), self.infarct.adc.clone().or(Some(d.clone())), self.infarct.flair.clone(), Some(d.clone())];
        for (vi, u) in panes.iter().enumerate() {
            if let Some(r) = u.as_ref().and_then(|u| self.find_series(u)) {
                self.assign(vi, r);
            }
        }
        if let Some(i) = self.infarct_high_b_index(&d) {
            self.views[0].index = i;
        }
        // pane 4: b0 of the DWI series if it has one
        if let Some(s) = self.find_series(&d).and_then(|r| self.lib.series(r)) {
            let b = s.stack_bvals();
            let g0 = self.views[0].geoms.get(self.views[0].index).copied().flatten();
            let best = (0..b.len()).filter(|i| b[*i].map(|v| v < 50.0).unwrap_or(false)).min_by(|x, y| {
                let dist = |i: usize| match (g0, self.views[3].geoms.get(i).copied().flatten()) {
                    (Some(a), Some(c)) => quant::plane_distance(&a, &c),
                    _ => 1e9,
                };
                dist(*x).partial_cmp(&dist(*y)).unwrap_or(std::cmp::Ordering::Equal)
            });
            if let Some(i) = best {
                self.views[3].index = i;
            }
        }
        for vi in 1..3 {
            if self.views[vi].series_uid.is_some() {
                self.match_slice(0, vi);
            }
        }
        // ADC in grey (the usual way to read it; the overlay colours stay readable)
        if self.views[1].kind == MapKind::Adc {
            self.views[1].color_on = false;
            self.views[1].tex_sig = None;
        }
        self.active = 0;
        self.infarct.overlay = true;
    }

    // --------------------------------------------------------------------------------------
    // run
    // --------------------------------------------------------------------------------------

    pub(super) fn infarct_start(&mut self) {
        let Some(dwi) = self.infarct.dwi.clone() else {
            self.infarct.note = "DWI 시리즈를 지정하세요 (리본의 DWI ▾ 또는 [자동 인식]).".into();
            return;
        };
        let adc = if self.infarct.adc_compute { None } else { self.infarct.adc.clone() };
        let flair = if self.infarct.use_flair { self.infarct.flair.clone() } else { None };
        let mut keys = Vec::new();
        for (role, uid) in [(Role::Dwi, Some(&dwi)), (Role::Adc, adc.as_ref()), (Role::Flair, flair.as_ref())] {
            let Some(uid) = uid else { continue };
            let Some(s) = self.find_series(uid).and_then(|r| self.lib.series(r)) else { continue };
            for ((k, g), b) in s.stack().into_iter().zip(s.stack_geoms()).zip(s.stack_bvals()) {
                keys.push((role, k.0, k.1, g, b));
            }
        }
        audit(&format!("경색 분석 시작,{},", self.series_label(&dwi).replace(',', " ")));
        self.infarct.note.clear();
        self.infarct.sel = None;
        self.infarct.probe = None;
        self.infarct.job = Some(Job { dwi, adc, flair, keys, next: 0, waited: 0, imgs: Vec::new() });
    }

    pub(super) fn infarct_step(&mut self, ctx: &egui::Context) {
        if self.infarct.pane_wait > 0 {
            self.infarct.pane_wait -= 1;
            let then = self.infarct.pane_then_run;
            if self.infarct.pane_wait == 0 {
                self.infarct.note = "창의 영상을 읽지 못했습니다.".into();
            } else {
                self.infarct_from_panes(then);
                ctx.request_repaint_after(std::time::Duration::from_millis(20));
            }
        }
        let Some(mut job) = self.infarct.job.take() else { return };
        let t0 = std::time::Instant::now();
        for k in job.next..(job.next + 8).min(job.keys.len()) {
            let _ = self.dec.get(&job.keys[k].1, false);
        }
        while job.next < job.keys.len() {
            let (role, key, fr, g, b) = job.keys[job.next].clone();
            match self.dec.get(&key, true) {
                Entry::Ready(img) if !img.frames.is_empty() => {
                    let f = &img.frames[(fr as usize).min(img.frames.len() - 1)];
                    if let (Pixels::Mono(px), Some(g)) = (&f.pixels, g) {
                        job.imgs.push((role, Img { geom: g, b, w: f.width as usize, h: f.height as usize, px: px.clone() }));
                    }
                    job.next += 1;
                    job.waited = 0;
                }
                Entry::Ready(_) | Entry::Failed(_) => job.next += 1,
                Entry::Loading => {
                    job.waited += 1;
                    if job.waited > 3000 {
                        self.infarct.note = "영상을 불러오지 못해 멈췄습니다.".into();
                        return;
                    }
                    break;
                }
            }
            if t0.elapsed() > std::time::Duration::from_millis(25) {
                break;
            }
        }
        if job.next < job.keys.len() {
            self.infarct.job = Some(job);
            ctx.request_repaint_after(std::time::Duration::from_millis(5));
            return;
        }
        let mut d = Vec::new();
        let mut a = Vec::new();
        let mut f = Vec::new();
        for (r, i) in job.imgs.drain(..) {
            match r {
                Role::Dwi => d.push(i),
                Role::Adc => a.push(i),
                Role::Flair => f.push(i),
            }
        }
        let mut built = match infarct::build(d, (!a.is_empty()).then_some(a), (!f.is_empty()).then_some(f)) {
            Ok(b) => b,
            Err(e) => {
                self.infarct.note = e;
                self.infarct.run = None;
                return;
            }
        };
        // checks only (environment variable): synthetic lesion on the real anatomy
        for t in infarct::inject_from_env(&mut built.input) {
            built.notes.push(format!("시험용 가짜 병변: {}", t.trim()));
        }
        let fr = self.find_series(&job.dwi).and_then(|r| self.lib.series(r)).map(|s| s.frame_of_ref()).unwrap_or_default();
        match infarct::analyze(&built.input) {
            Ok(res) => {
                let nl = res.lesions.iter().filter(|l| l.verdict == Verdict::Likely).count();
                let ns = res.lesions.iter().filter(|l| l.verdict == Verdict::Suspect).count();
                audit(&format!("경색 분석 완료,{},가능성 높음 {nl} / 의심 {ns}", self.series_label(&job.dwi).replace(',', " ")));
                let mut notes = built.notes;
                notes.extend(res.notes.iter().cloned());
                self.infarct.run = Some(InfRun {
                    title: self.series_label(&job.dwi),
                    dwi_uid: job.dwi,
                    adc_uid: job.adc,
                    flair_uid: built.input.flair.as_ref().and(job.flair),
                    adc_src: built.adc_src,
                    res,
                    input: built.input,
                    grid: built.grid,
                    frame_of_ref: fr,
                    notes,
                });
                self.infarct.show = true;
            }
            Err(e) => {
                self.infarct.note = e;
                self.infarct.run = None;
            }
        }
        ctx.request_repaint();
    }

    // --------------------------------------------------------------------------------------
    // panes
    // --------------------------------------------------------------------------------------

    /// The analysis slice lying on pane `vi`'s current plane.
    fn infarct_slice_of(&self, vi: usize) -> Option<(usize, Geom)> {
        let run = self.infarct.run.as_ref()?;
        let v = &self.views[vi];
        if !run.frame_of_ref.is_empty() && !v.frame_of_ref.is_empty() && run.frame_of_ref != v.frame_of_ref {
            return None;
        }
        let g = v.geoms.get(v.index).copied().flatten()?;
        let n = run.grid.first()?.normal();
        let (z, d) = run
            .grid
            .iter()
            .enumerate()
            .filter(|(_, x)| x.parallel_to(&g))
            .map(|(z, x)| (z, (x.position_along(n) - g.position_along(n)).abs()))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
        (d <= (run.res.sz / 2.0).max(2.0)).then_some((z, g))
    }

    pub(super) fn infarct_overlay_on(&self, vi: usize) -> bool {
        self.analysis() && self.ribbon_tab == RibbonTab::Infarct && self.infarct.overlay && self.infarct.run.is_some() && self.views[vi].series_uid.is_some()
    }

    pub(super) fn draw_infarct_overlay(&self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let Some(run) = &self.infarct.run else { return };
        let Some(key) = self.views[vi].current() else { return };
        let (iw, ih) = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => {
                let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
                (f.width as u32, f.height as u32)
            }
            _ => return,
        };
        let disp = self.display_rect(vi, rect, iw, ih);
        let painter = ui.painter_at(rect);
        let Some((z, g)) = self.infarct_slice_of(vi) else {
            shadow_text(&painter, rect.left_bottom() + Vec2::new(8.0, -46.0), Align2::LEFT_BOTTOM, "경색 분석: 이 면은 분석한 DWI와 맞지 않음", 12.0, Color32::from_rgb(160, 170, 185));
            return;
        };
        let res = &run.res;
        let gz = run.grid[z];
        let (w, h, np) = (res.w, res.h, res.w * res.h);
        let to_screen = |x: f64, y: f64| {
            let (u, v) = g.to_pixel(gz.to_patient(x, y));
            self.image_to_screen(vi, disp, Pos2::new(u as f32, v as f32), iw, ih)
        };
        let a = (self.infarct.alpha.clamp(0.05, 1.0) * 255.0) as u8;
        let mut mesh = Mesh::default();
        let mut count = 0usize;
        for y in 0..h {
            for x in 0..w {
                let l = res.lab[z * np + y * w + x];
                if l == 0 {
                    continue;
                }
                let les = &res.lesions[l as usize - 1];
                if !shown(les.verdict, &self.infarct) {
                    continue;
                }
                let (r, gg, b) = les.verdict.rgb();
                let selected = self.infarct.sel == Some(l as usize - 1);
                let c = Color32::from_rgba_unmultiplied(r, gg, b, if selected { a.saturating_add(60) } else { a });
                let base = mesh.vertices.len() as u32;
                for (dx, dy) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
                    mesh.vertices.push(egui::epaint::Vertex { pos: to_screen(x as f64 + dx, y as f64 + dy), uv: egui::epaint::WHITE_UV, color: c });
                }
                mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                count += 1;
            }
        }
        if count > 0 {
            painter.add(egui::Shape::mesh(mesh));
        }
        // labels of the lesions whose largest slice this is
        for (k, l) in res.lesions.iter().enumerate() {
            if l.peak_z != z || !shown(l.verdict, &self.infarct) {
                continue;
            }
            let p = to_screen(l.cx as f64, l.cy as f64);
            let txt = if l.kind == Kind::Restricted { format!("#{} {} {}점\n{:.2} mL · ADC {:.0}", k + 1, l.verdict.ko(), l.score, l.vol_ml, l.adc_mean) } else { format!("#{} shine-through", k + 1) };
            // keep the label inside the pane
            let (at, al) = if p.x > rect.center().x { (p + Vec2::new(-12.0, -10.0), Align2::RIGHT_BOTTOM) } else { (p + Vec2::new(12.0, -10.0), Align2::LEFT_BOTTOM) };
            shadow_text(&painter, at, al, &txt, 12.5, col(l.verdict));
        }
        // probe marker
        if let Some(ph) = &self.infarct.probe {
            if ph.p.z == z {
                let p = to_screen(ph.p.x as f64, ph.p.y as f64);
                let c = match ph.p.level {
                    1 => Color32::from_rgb(255, 60, 60),
                    2 => Color32::from_rgb(240, 220, 60),
                    0 => Color32::from_rgb(90, 220, 120),
                    _ => Color32::from_rgb(170, 180, 200),
                };
                painter.circle_stroke(p, 9.0, Stroke::new(2.0_f32, c));
                painter.line_segment([p - Vec2::new(15.0, 0.0), p - Vec2::new(5.0, 0.0)], Stroke::new(1.5_f32, c));
                painter.line_segment([p + Vec2::new(5.0, 0.0), p + Vec2::new(15.0, 0.0)], Stroke::new(1.5_f32, c));
                painter.line_segment([p - Vec2::new(0.0, 15.0), p - Vec2::new(0.0, 5.0)], Stroke::new(1.5_f32, c));
                painter.line_segment([p + Vec2::new(0.0, 5.0), p + Vec2::new(0.0, 15.0)], Stroke::new(1.5_f32, c));
                let here = self.views[vi].series_uid.as_deref() == Some(ph.uid.as_str());
                if here {
                    shadow_text(&painter, p + Vec2::new(14.0, 14.0), Align2::LEFT_TOP, &ph.p.verdict, 13.0, c);
                }
                // ADC gauge beside the marker, on every pane that shows it
                if ph.p.adc > 0.0 {
                    let gw = 150.0f32.min(rect.width() * 0.45);
                    let mut top = p + Vec2::new(14.0, if here { 44.0 } else { 22.0 });
                    top.x = top.x.min(rect.right() - gw - 8.0);
                    top.y = top.y.min(rect.bottom() - 70.0);
                    let gr = Rect::from_min_size(top, Vec2::new(gw, 8.0));
                    adc_gauge(&painter, gr, ph.p.adc, Some(res.ref_adc[z]).filter(|v| *v > 0.0), ph.p.adc_contra, false);
                    let (zl, zc) = infarct::adc_zone(ph.p.adc);
                    shadow_text(&painter, gr.left_bottom() + Vec2::new(0.0, 3.0), Align2::LEFT_TOP, &format!("ADC {:.0} · {zl}", ph.p.adc), 11.5, rgb(zc));
                }
            }
        }
        let nl = res.lesions.iter().filter(|l| l.verdict == Verdict::Likely).count();
        let ns = res.lesions.iter().filter(|l| l.verdict == Verdict::Suspect).count();
        let analysed = res.ref_dwi[z] > 0.0;
        let nsh = res.lesions.iter().filter(|l| l.verdict == Verdict::Shine).count();
        let shine_txt = if nsh > 0 { format!(" · DWI 고신호(shine-through) {nsh}") } else { String::new() };
        let head = if !analysed {
            format!("경색 분석 · 슬라이스 {}/{} — 분석에서 뺀 면 (두개저 아래·정수리 끝)", z + 1, res.n)
        } else if nl + ns == 0 {
            format!("경색 분석 · 슬라이스 {}/{} — 시리즈 전체에 확산 제한 병변 없음{shine_txt}", z + 1, res.n)
        } else {
            format!("경색 분석 · 슬라이스 {}/{} — 가능성 높음 {nl} · 의심 {ns}{shine_txt}", z + 1, res.n)
        };
        shadow_text(&painter, rect.left_bottom() + Vec2::new(8.0, -46.0), Align2::LEFT_BOTTOM, &head, 12.5, if nl > 0 { Color32::from_rgb(255, 110, 100) } else { Color32::from_rgb(150, 220, 160) });
        if self.infarct.probe_mode {
            shadow_text(&painter, rect.left_top() + Vec2::new(8.0, 64.0), Align2::LEFT_TOP, "⌖ 위치 확인: 영상을 누르세요", 12.5, Color32::from_rgb(255, 230, 120));
        }
    }

    /// A click (pane image pixel `p`) with the "위치 확인" tool.
    pub(super) fn infarct_probe_at(&mut self, vi: usize, p: Pos2) {
        let Some((z, g)) = self.infarct_slice_of(vi) else {
            self.message = "이 창의 면은 분석한 DWI와 맞지 않습니다 (같은 검사의 축상 영상에서 누르세요).".into();
            return;
        };
        let Some(run) = &self.infarct.run else { return };
        let (u, v) = run.grid[z].to_pixel(g.to_patient(p.x as f64, p.y as f64));
        if u < 0.0 || v < 0.0 {
            return;
        }
        let Some(pr) = infarct::probe(&run.input, &run.res, u.round() as usize, v.round() as usize, z) else { return };
        audit(&format!("경색 위치 확인,{},{}", self.views[vi].title.replace(',', " "), pr.verdict.replace(',', " ")));
        self.message = format!("위치 확인: {}", pr.verdict);
        self.infarct.sel = pr.lesion;
        self.infarct.probe = Some(ProbeHit { p: pr, uid: self.views[vi].series_uid.clone().unwrap_or_default() });
        self.infarct.show = true;
        self.panel_ctx = PanelCtx::Infarct;
    }

    /// Checks: point check at an analysis-grid voxel, panes moved to that slice.
    pub(super) fn infarct_test_probe(&mut self, x: usize, y: usize, z: usize) {
        let Some(run) = &self.infarct.run else { return };
        let Some(pr) = infarct::probe(&run.input, &run.res, x, y, z) else { return };
        let uid = run.dwi_uid.clone();
        self.infarct.sel = pr.lesion;
        self.infarct.probe = Some(ProbeHit { p: pr, uid });
        self.infarct_goto(z);
    }

    /// Patient side of a lesion from the image direction of the grid.
    fn infarct_side(&self, l: &infarct::Lesion) -> &'static str {
        let Some(run) = &self.infarct.run else { return "" };
        if l.img_side == 0 {
            return "정중선";
        }
        // the row direction's x (LPS: + = patient left)
        let rx = run.grid.first().map(|g| g.row[0]).unwrap_or(1.0);
        if (l.img_side as f64) * rx > 0.0 {
            "좌측"
        } else {
            "우측"
        }
    }

    /// Show analysis slice `z` in the active pane (nearest parallel image).
    fn infarct_goto(&mut self, z: usize) {
        let Some(run) = &self.infarct.run else { return };
        let Some(gz) = run.grid.get(z).copied() else { return };
        let vi = self.active;
        let best = self.views[vi]
            .geoms
            .iter()
            .enumerate()
            .filter_map(|(i, x)| x.filter(|x| x.parallel_to(&gz)).map(|x| (i, quant::plane_distance(&gz, &x))))
            .filter(|(i, _)| {
                // an interleaved DWI series: prefer its high-b images
                self.views[vi].series_uid.as_deref() != Some(run.dwi_uid.as_str()) || run.input.b <= 0.0 || {
                    let b = self.find_series(&run.dwi_uid).and_then(|r| self.lib.series(r)).map(|s| s.stack_bvals()).unwrap_or_default();
                    b.get(*i).copied().flatten().map(|v| (v - run.input.b).abs() < 1.0).unwrap_or(true)
                }
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((i, _)) = best {
            self.views[vi].index = i;
            self.sync_from(vi);
        }
    }

    // --------------------------------------------------------------------------------------
    // panel
    // --------------------------------------------------------------------------------------

    pub(super) fn infarct_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("급성 경색 (DWI + ADC)");
        ui.label(RichText::new("DWI에서 밝고 ADC에서 어두운 곳(확산 제한)을 찾아 진짜 경색인지 점수로 판정합니다. 연구용 — 판독을 대신하지 않습니다.").small().color(Color32::from_rgb(255, 170, 90)));
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.infarct.busy(), egui::Button::new("↻ 분석 실행")).clicked() {
                self.infarct_start();
            }
            ui.checkbox(&mut self.infarct.overlay, "영상에 표시");
            if ui.selectable_label(self.infarct.probe_mode, "⌖ 위치 확인").on_hover_text("켜고 영상을 누르면 그 위치가 확산 제한(경색)인지 알려 줍니다").clicked() {
                self.infarct.probe_mode = !self.infarct.probe_mode;
            }
        });
        let lab = |u: &Option<String>| u.as_deref().map(|u| self.series_label(u)).unwrap_or_else(|| "(없음)".into());
        egui::Grid::new("inf_src").num_columns(2).spacing([6.0, 1.0]).show(ui, |ui| {
            ui.label(RichText::new("DWI").small().strong());
            ui.label(RichText::new(lab(&self.infarct.dwi)).small());
            ui.end_row();
            ui.label(RichText::new("ADC").small().strong());
            ui.label(RichText::new(if self.infarct.adc_compute || self.infarct.adc.is_none() { "b0·고 b값에서 계산".to_string() } else { lab(&self.infarct.adc) }).small());
            ui.end_row();
            ui.label(RichText::new("FLAIR").small().strong());
            ui.label(RichText::new(if self.infarct.use_flair { lab(&self.infarct.flair) } else { "쓰지 않음".into() }).small());
            ui.end_row();
        });
        if !self.infarct.how.is_empty() {
            ui.label(RichText::new(&self.infarct.how).small().weak());
        }
        if let Some((a, b)) = self.infarct.progress() {
            ui.add(egui::ProgressBar::new(a as f32 / b.max(1) as f32).text(format!("읽는 중 {a} / {b}장")));
        }
        if !self.infarct.note.is_empty() {
            ui.label(RichText::new(&self.infarct.note).color(Color32::from_rgb(240, 170, 70)));
        }
        // point check
        if let Some(ph) = &self.infarct.probe {
            let p = &ph.p;
            let slice_ref = self.infarct.run.as_ref().and_then(|r| r.res.ref_adc.get(p.z).copied()).filter(|v| *v > 0.0);
            let c = match p.level {
                1 => Color32::from_rgb(255, 80, 70),
                2 => Color32::from_rgb(240, 220, 60),
                0 => Color32::from_rgb(90, 220, 120),
                _ => Color32::from_rgb(170, 180, 200),
            };
            egui::Frame::none().fill(c.gamma_multiply(0.16)).stroke(Stroke::new(1.0_f32, c)).rounding(6.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("⌖ 위치 확인 — 슬라이스 {}", p.z + 1)).small().weak());
                ui.label(RichText::new(&p.verdict).strong().size(14.5).color(c));
                ui.label(RichText::new(format!(
                    "DWI {:.2}배 (같은 슬라이스 정상 실질 대비)\nADC {:.0} ×10⁻⁶ mm²/s (정상 실질 대비 {:.2}){}{}{}",
                    p.rdwi,
                    p.adc,
                    p.radc_ref,
                    p.adc_contra.map(|c| format!("\n반대편 ADC {c:.0} → 비 {:.2}", p.radc_contra.unwrap_or(0.0))).unwrap_or_default(),
                    p.b0_ratio.map(|b| format!("\nb0 {b:.2}배")).unwrap_or_default(),
                    p.rflair.map(|f| format!("\nFLAIR 반대편 대비 {f:.2}")).unwrap_or_default(),
                )).small());
                if p.adc > 0.0 {
                    let (zl, zc) = infarct::adc_zone(p.adc);
                    ui.add_space(10.0);
                    let (gr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(320.0), 26.0), egui::Sense::hover());
                    let bar = Rect::from_min_size(gr.min + Vec2::new(4.0, 2.0), Vec2::new(gr.width() - 8.0, 10.0));
                    adc_gauge(ui.painter(), bar, p.adc, slice_ref, p.adc_contra, true);
                    ui.label(RichText::new(format!("ADC {:.0} → {zl}", p.adc)).strong().color(rgb(zc)));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (_, _, l, c) in infarct::ADC_ZONES {
                            ui.label(RichText::new(format!("■ {l}")).small().color(rgb(c)));
                        }
                    });
                    ui.label(RichText::new("▼ 누른 곳 · 흰 눈금 = 이 슬라이스 정상 실질 · 하늘색 눈금 = 반대편 (×10⁻⁶ mm²/s)").small().weak());
                }
                ui.label(RichText::new(&p.detail).small());
                if let Some(l) = p.lesion {
                    ui.label(RichText::new(format!("→ 병변 #{} 안", l + 1)).small().strong());
                }
            });
        }
        let Some(run) = &self.infarct.run else {
            ui.label(RichText::new("검사를 열면 DWI·ADC를 자동으로 찾습니다. 못 찾으면 2×2 창에 DWI·ADC를 띄우고 리본의 [창에서 인식]을 누르세요.").weak());
            return;
        };
        let res = &run.res;
        let lesions = res.lesions.clone();
        let notes = run.notes.clone();
        let adc_src = run.adc_src.clone();
        let flair_on = run.input.flair.is_some();
        let nl = lesions.iter().filter(|l| l.verdict == Verdict::Likely).count();
        let ns = lesions.iter().filter(|l| l.verdict == Verdict::Suspect).count();
        let vol: f64 = lesions.iter().filter(|l| matches!(l.verdict, Verdict::Likely | Verdict::Suspect)).map(|l| l.vol_ml).sum::<f64>() + 0.0;
        let analysed: Vec<usize> = (0..res.n).filter(|z| res.ref_dwi[*z] > 0.0).collect();
        let (c, head) = if nl > 0 {
            (Color32::from_rgb(255, 80, 70), format!("급성 경색 가능성 높음 {nl}곳{}", if ns > 0 { format!(" · 의심 {ns}곳") } else { String::new() }))
        } else if ns > 0 {
            (Color32::from_rgb(255, 150, 40), format!("경색 의심 {ns}곳 — 직접 확인 필요"))
        } else {
            (Color32::from_rgb(90, 200, 120), "확산 제한 병변 없음".to_string())
        };
        let nsh = lesions.iter().filter(|l| l.verdict == Verdict::Shine).count();
        let head = if nsh > 0 { format!("{head}\nDWI 고신호 · shine-through {nsh}곳 (확산 제한 아님)") } else { head };
        egui::Frame::none().fill(c.gamma_multiply(0.18)).stroke(Stroke::new(1.0_f32, c)).rounding(6.0).inner_margin(6.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&head).strong().size(15.0));
            ui.label(RichText::new(format!(
                "합계 {vol:.2} mL · 분석한 슬라이스 {}–{} / {} · ADC: {adc_src}",
                analysed.first().map(|z| z + 1).unwrap_or(0),
                analysed.last().map(|z| z + 1).unwrap_or(0),
                res.n
            )).small());
        });
        for n in &notes {
            ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 170, 70)));
        }
        let mut goto: Option<(usize, usize)> = None;
        if !lesions.is_empty() {
            ui.label(RichText::new("축상면 한 단면에서 가장 넓은 크기 순 (경색 의심·shine-through 함께)").small().weak());
            egui::Grid::new("inf_tab").striped(true).spacing([6.0, 2.0]).show(ui, |ui| {
                for h in ["#", "판정", "단면 mm²", "점수", "mL", "위치", "ADC", "rADC", if flair_on { "FLAIR" } else { "" }] {
                    ui.label(RichText::new(h).small().strong());
                }
                ui.end_row();
                for (k, l) in lesions.iter().enumerate() {
                    if !shown(l.verdict, &self.infarct) {
                        continue;
                    }
                    let sel = self.infarct.sel == Some(k);
                    if ui.selectable_label(sel, format!("#{}", k + 1)).on_hover_text("그 병변이 가장 큰 슬라이스로").clicked() {
                        goto = Some((k, l.peak_z));
                    }
                    ui.label(RichText::new(l.verdict.ko()).small().color(col(l.verdict))).on_hover_text(if l.reasons.is_empty() { "감점 없음".to_string() } else { l.reasons.join("\n") });
                    ui.label(RichText::new(format!("{:.0}", l.peak_area_mm2)).small()).on_hover_text(format!("슬라이스 {}에서 가장 넓음 (축상면 단면적, 이 값 순서로 나열)", l.peak_z + 1));
                    ui.label(RichText::new(if l.kind == Kind::Restricted { l.score.to_string() } else { "–".into() }).small());
                    ui.label(RichText::new(format!("{:.2}", l.vol_ml)).small());
                    ui.label(RichText::new(format!("{} · {}", self.infarct_side(l), if l.z0 == l.z1 { format!("{}", l.z0 + 1) } else { format!("{}–{}", l.z0 + 1, l.z1 + 1) })).small());
                    ui.label(RichText::new(format!("{:.0}", l.adc_mean)).small().color(rgb(infarct::adc_zone(l.adc_mean).1))).on_hover_text(format!("평균 {:.0}, 하위 10% {:.0}, 반대편 {} ×10⁻⁶ mm²/s; DWI {:.2}배", l.adc_mean, l.adc_p10, l.adc_contra.map(|c| format!("{c:.0}")).unwrap_or("–".into()), l.rdwi));
                    ui.label(RichText::new(l.radc.map(|r| format!("{r:.2}")).unwrap_or("–".into())).small());
                    if flair_on {
                        let t = l.rflair.map(|r| format!("{r:.2}{}", if l.kind == Kind::Restricted && r < infarct::RFLAIR_MISMATCH { " 불일치" } else { "" })).unwrap_or("–".into());
                        ui.label(RichText::new(t).small()).on_hover_text("FLAIR 병변/반대편. 1.15 미만 = DWI–FLAIR 불일치 (발병 4.5시간 이내 가능)");
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        }
        let hidden = lesions.iter().filter(|l| !shown(l.verdict, &self.infarct)).count();
        if hidden > 0 {
            ui.label(RichText::new(format!("숨긴 항목 {hidden}개 (인공물 가능성·shine-through) — 리본 [표시]에서 켤 수 있습니다.")).small().weak());
        }
        if let Some((k, z)) = goto {
            self.infarct.sel = Some(k);
            self.infarct_goto(z);
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new("방법 · 기준 · 한계").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(infarct::METHOD).small());
        });
        if ui.button("📋 결과 복사").clicked() {
            let run = self.infarct.run.as_ref().unwrap();
            let adc = match &run.adc_uid {
                Some(u) if run.adc_src.starts_with("ADC 시리즈") => self.series_label(u),
                _ => run.adc_src.clone(),
            };
            let src = format!("ADC: {adc}{}", run.flair_uid.as_deref().map(|u| format!(" · FLAIR: {}", self.series_label(u))).unwrap_or_default());
            let mut t = format!("{}\n급성 경색 DWI+ADC 자동 판정 (연구용)\n{}\n{}\n#\t판정\t단면mm²\t점수\tmL\t위치\t슬라이스\tADC\trADC\trFLAIR\t감점\n", run.title, src, head);
            for (k, l) in lesions.iter().enumerate() {
                t += &format!(
                    "{}\t{}\t{:.0}\t{}\t{:.2}\t{}\t{}–{}\t{:.0}\t{}\t{}\t{}\n",
                    k + 1,
                    l.verdict.ko(),
                    l.peak_area_mm2,
                    l.score,
                    l.vol_ml,
                    self.infarct_side(l),
                    l.z0 + 1,
                    l.z1 + 1,
                    l.adc_mean,
                    l.radc.map(|r| format!("{r:.2}")).unwrap_or("-".into()),
                    l.rflair.map(|r| format!("{r:.2}")).unwrap_or("-".into()),
                    l.reasons.join("; ")
                );
            }
            ui.ctx().copy_text(t);
            self.message = "경색 분석 결과를 복사했습니다.".into();
            audit("경색 결과 복사,,");
        }
    }
}
