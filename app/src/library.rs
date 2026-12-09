//! Patient / study / series list, folder scanning and the background decoder with its cache.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use crate::dicom_load::{self, Geom, Header, Image};
use crate::phantom;

/// Memory budget for decoded images: PacsPlus.ini [MEMORY] MAXIMUM_MEMORY=1400000 (KB).
pub const CACHE_BUDGET_BYTES: usize = 1_400_000 * 1024;
pub const MAX_FILES_PER_SCAN: usize = 200_000;
pub const DEMO_SLICES: usize = 24;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum ImgKey {
    File(PathBuf),
    Demo(usize),
}

impl ImgKey {
    pub fn label(&self) -> String {
        match self {
            ImgKey::File(p) => p.display().to_string(),
            ImgKey::Demo(k) => format!("예시 영상 {}", k + 1),
        }
    }
}

#[derive(Clone)]
pub struct Item {
    pub key: ImgKey,
    pub frames: u32,
    pub instance: Option<i64>,
    pub slice: Option<f64>,
    /// plane geometry: one entry, or one per frame
    pub geoms: Vec<Geom>,
    pub frame_of_ref: String,
    /// diffusion b-value (s/mm²) of the file, if stored
    pub b_value: Option<f64>,
}

#[derive(Clone)]
pub struct Series {
    pub uid: String,
    pub number: Option<i64>,
    pub desc: String,
    pub modality: String,
    /// what kind of quantitative image this is (PDFF map, R2*, water, CT ...)
    pub kind: crate::quant::MapKind,
    /// what automatic detection said, and why (the person can override `kind`)
    pub kind_auto: crate::quant::MapKind,
    pub kind_reason: String,
    pub field_strength: Option<f64>,
    pub items: Vec<Item>,
}

impl Series {
    pub fn stack(&self) -> Vec<(ImgKey, u32)> {
        let mut v = Vec::new();
        for it in &self.items {
            for f in 0..it.frames.max(1) {
                v.push((it.key.clone(), f));
            }
        }
        v
    }
    /// Plane geometry for every entry of `stack()`.
    pub fn stack_geoms(&self) -> Vec<Option<Geom>> {
        let mut v = Vec::new();
        for it in &self.items {
            for f in 0..it.frames.max(1) as usize {
                v.push(it.geoms.get(f).or(if it.geoms.len() == 1 { it.geoms.first() } else { None }).copied());
            }
        }
        v
    }
    /// Diffusion b-value for every entry of `stack()`.
    pub fn stack_bvals(&self) -> Vec<Option<f64>> {
        self.items.iter().flat_map(|it| std::iter::repeat(it.b_value).take(it.frames.max(1) as usize)).collect()
    }
    pub fn frame_of_ref(&self) -> String {
        self.items.first().map(|i| i.frame_of_ref.clone()).unwrap_or_default()
    }
    pub fn image_count(&self) -> usize {
        self.items.iter().map(|i| i.frames.max(1) as usize).sum()
    }
}

#[derive(Clone)]
pub struct Study {
    pub uid: String,
    pub date: String,
    pub time: String,
    pub desc: String,
    /// hospital name from the files (empty when not stored)
    pub institution: String,
    /// folder of the first file read, to tell discs / downloads apart
    pub folder: String,
    pub series: Vec<Series>,
}

#[derive(Clone)]
pub struct Patient {
    pub id: String,
    pub name: String,
    pub birth: String,
    pub sex: String,
    pub studies: Vec<Study>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    Error,
    Warning,
    Info,
}

#[derive(Clone)]
pub struct Problem {
    pub path: String,
    pub reason: String,
    pub kind: ProblemKind,
}

/// Where a series lives in the tree.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SeriesRef {
    pub patient: usize,
    pub study: usize,
    pub series: usize,
}

pub enum ScanMsg {
    Total(usize, usize),
    Header(Box<Header>),
    Problem(Problem),
    Done,
}

#[derive(Default)]
pub struct Library {
    pub patients: Vec<Patient>,
    pub problems: Vec<Problem>,
    pub known: HashSet<PathBuf>,
    pub scan_total: usize,
    pub scan_done: usize,
    pub skipped: usize,
    pub scanning: usize,
    pub ok_files: usize,
    pub failed_files: usize,
    rx: Option<Receiver<ScanMsg>>,
    tx: Option<Sender<ScanMsg>>,
    dirty: bool,
}

impl Library {
    pub fn with_demo() -> Self {
        let mut lib = Library::default();
        lib.add_demo();
        lib
    }

    pub fn add_demo(&mut self) {
        let items = (0..DEMO_SLICES)
            .map(|k| Item {
                key: ImgKey::Demo(k),
                frames: 1,
                instance: Some(k as i64 + 1),
                slice: Some(k as f64 * 5.0),
                geoms: vec![Geom {
                    ipp: [-115.2, -115.2, k as f64 * 5.0],
                    row: [1.0, 0.0, 0.0],
                    col: [0.0, 1.0, 0.0],
                    row_sp: 0.9,
                    col_sp: 0.9,
                    rows: 256,
                    cols: 256,
                }],
                frame_of_ref: "demo".into(),
                b_value: None,
            })
            .collect();
        // test only (DV_TEST_DEMO_COR): a coronal series of the same phantom
        let mut extra = Vec::new();
        if std::env::var("DV_TEST_DEMO_COR").is_ok() {
            let rows = crate::phantom::coronal_rows(DEMO_SLICES) as u32;
            let citems = (0..crate::phantom::COR_SLICES)
                .map(|c| Item {
                    key: ImgKey::Demo(1000 + c),
                    frames: 1,
                    instance: Some(c as i64 + 1),
                    slice: None,
                    geoms: vec![Geom {
                        ipp: [-115.2, -115.2 + (c * 4) as f64 * 0.9, (DEMO_SLICES - 1) as f64 * 5.0],
                        row: [1.0, 0.0, 0.0],
                        col: [0.0, 0.0, -1.0],
                        row_sp: 0.9,
                        col_sp: 0.9,
                        rows,
                        cols: 256,
                    }],
                    frame_of_ref: "demo".into(),
                    b_value: None,
                })
                .collect();
            extra.push(Series {
                uid: "demo-cor".into(),
                number: Some(2),
                desc: "예시 관상면 (시험용)".into(),
                modality: "CT".into(),
                kind: crate::quant::MapKind::Ct,
                kind_auto: crate::quant::MapKind::Ct,
                kind_reason: "예시 영상 (CT)".into(),
                field_strength: None,
                items: citems,
            });
        }
        self.patients.push(Patient {
            id: "DEMO".into(),
            name: "예시 환자 (연습용)".into(),
            birth: "".into(),
            sex: "".into(),
            studies: vec![Study {
                uid: "demo".into(),
                date: "".into(),
                time: "".into(),
                desc: "예시 검사".into(),
                institution: String::new(),
                folder: String::new(),
                series: vec![Series {
                    uid: "demo-1".into(),
                    number: Some(1),
                    desc: "예시 머리 영상".into(),
                    modality: "CT".into(),
                    kind: crate::quant::MapKind::Ct,
                    kind_auto: crate::quant::MapKind::Ct,
                    kind_reason: "예시 영상 (CT)".into(),
                    field_strength: None,
                    items,
                }]
                .into_iter()
                .chain(extra)
                .collect(),
            }],
        });
    }

    pub fn has_demo(&self) -> bool {
        self.patients.iter().any(|p| p.id == "DEMO")
    }

    pub fn remove_demo(&mut self) {
        self.patients.retain(|p| p.id != "DEMO");
    }

    pub fn clear(&mut self) {
        *self = Library::default();
    }

    pub fn series_mut(&mut self, r: SeriesRef) -> Option<&mut Series> {
        self.patients.get_mut(r.patient)?.studies.get_mut(r.study)?.series.get_mut(r.series)
    }

    pub fn series(&self, r: SeriesRef) -> Option<&Series> {
        self.patients.get(r.patient)?.studies.get(r.study)?.series.get(r.series)
    }

    pub fn study(&self, r: SeriesRef) -> Option<&Study> {
        self.patients.get(r.patient)?.studies.get(r.study)
    }

    pub fn patient(&self, r: SeriesRef) -> Option<&Patient> {
        self.patients.get(r.patient)
    }

    pub fn all_series(&self) -> Vec<SeriesRef> {
        let mut v = Vec::new();
        for (pi, p) in self.patients.iter().enumerate() {
            for (si, s) in p.studies.iter().enumerate() {
                for (ri, _) in s.series.iter().enumerate() {
                    v.push(SeriesRef { patient: pi, study: si, series: ri });
                }
            }
        }
        v
    }

    /// Every study of every patient, newest first: everything opened is read as one person's
    /// record, so studies from several hospitals and dates line up on one time line.
    pub fn timeline(&self) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self.patients.iter().enumerate().flat_map(|(pi, p)| (0..p.studies.len()).map(move |si| (pi, si))).collect();
        v.sort_by(|a, b| {
            let sa = &self.patients[a.0].studies[a.1];
            let sb = &self.patients[b.0].studies[b.1];
            (sb.date.as_str(), sb.time.as_str()).cmp(&(sa.date.as_str(), sa.time.as_str())).then(a.cmp(b))
        });
        v
    }

    /// Distinct hospital names, in order of first appearance on the time line ("" = not stored).
    pub fn institutions(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (pi, si) in self.timeline() {
            let n = &self.patients[pi].studies[si].institution;
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        out
    }

    /// Modalities of a study (CT, MR ...), in series order, without repeats.
    pub fn study_modalities(s: &Study) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &s.series {
            if !r.modality.is_empty() && !out.contains(&r.modality) {
                out.push(r.modality.clone());
            }
        }
        out
    }

    /// Start scanning files and folders in the background.
    pub fn scan(&mut self, paths: Vec<PathBuf>, ctx: egui::Context) {
        if self.tx.is_none() {
            let (tx, rx) = channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        let tx = self.tx.clone().unwrap();
        self.scanning += 1;
        let known = self.known.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            let mut skipped = 0usize;
            for p in &paths {
                if !p.exists() {
                    let _ = tx.send(ScanMsg::Problem(Problem {
                        path: p.display().to_string(),
                        reason: "경로가 없습니다 (삭제되었거나 네트워크 드라이브가 끊겼을 수 있음)".into(),
                        kind: ProblemKind::Error,
                    }));
                    continue;
                }
                dicom_load::collect_files(p, &mut files, &mut skipped, MAX_FILES_PER_SCAN);
            }
            files.retain(|f| !known.contains(f));
            if files.len() >= MAX_FILES_PER_SCAN {
                let _ = tx.send(ScanMsg::Problem(Problem {
                    path: String::new(),
                    reason: format!("파일이 너무 많아 처음 {MAX_FILES_PER_SCAN}개만 읽었습니다."),
                    kind: ProblemKind::Warning,
                }));
            }
            let _ = tx.send(ScanMsg::Total(files.len(), skipped));
            ctx.request_repaint();
            let files = Arc::new(files);
            let next = Arc::new(Mutex::new(0usize));
            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 6);
            let mut handles = Vec::new();
            for _ in 0..threads {
                let files = files.clone();
                let next = next.clone();
                let tx = tx.clone();
                let ctx = ctx.clone();
                handles.push(std::thread::spawn(move || loop {
                    let i = {
                        let mut n = next.lock().unwrap_or_else(|e| e.into_inner());
                        let i = *n;
                        *n += 1;
                        i
                    };
                    let Some(path) = files.get(i) else { break };
                    let res = std::panic::catch_unwind(|| dicom_load::read_header(path));
                    let msg = match res {
                        Ok(Ok(h)) => ScanMsg::Header(Box::new(h)),
                        Ok(Err(e)) => ScanMsg::Problem(Problem { path: path.display().to_string(), reason: e, kind: ProblemKind::Error }),
                        Err(_) => ScanMsg::Problem(Problem {
                            path: path.display().to_string(),
                            reason: "머리 정보를 읽다가 내부 오류가 났습니다".into(),
                            kind: ProblemKind::Error,
                        }),
                    };
                    if tx.send(msg).is_err() {
                        break;
                    }
                    if i % 32 == 0 {
                        ctx.request_repaint();
                    }
                }));
            }
            for h in handles {
                let _ = h.join();
            }
            let _ = tx.send(ScanMsg::Done);
            ctx.request_repaint();
        });
    }

    /// Take scan results. Returns true when something changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut msgs = Vec::new();
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
            if msgs.len() > 5000 {
                break;
            }
        }
        if msgs.is_empty() {
            return false;
        }
        for m in msgs {
            match m {
                ScanMsg::Total(n, skipped) => {
                    self.scan_total += n;
                    self.skipped += skipped;
                }
                ScanMsg::Header(h) => {
                    self.scan_done += 1;
                    self.insert(*h);
                }
                ScanMsg::Problem(p) => {
                    if !p.path.is_empty() {
                        self.scan_done += 1;
                    }
                    if p.kind == ProblemKind::Error {
                        self.failed_files += 1;
                    }
                    self.problems.push(p);
                }
                ScanMsg::Done => {
                    self.scanning = self.scanning.saturating_sub(1);
                }
            }
        }
        if self.dirty {
            self.sort();
            self.dirty = false;
        }
        true
    }

    fn insert(&mut self, h: Header) {
        if !self.known.insert(h.path.clone()) {
            return;
        }
        for n in &h.notes {
            self.problems.push(Problem { path: h.path.display().to_string(), reason: n.clone(), kind: ProblemKind::Warning });
        }
        if h.frames == 0 {
            // no image inside (report, presentation state...): listed as information only
            return;
        }
        self.ok_files += 1;
        if self.has_demo() {
            self.remove_demo();
        }
        let folder = h.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let pid = if h.patient_id.is_empty() && h.patient_name.is_empty() { "(환자 정보 없음)".to_string() } else { h.patient_id.clone() };
        let study_uid = if h.study_uid.is_empty() { format!("folder:{folder}") } else { h.study_uid.clone() };
        let series_uid = if h.series_uid.is_empty() {
            format!("folder:{folder}:{}", h.series_number.unwrap_or(0))
        } else {
            h.series_uid.clone()
        };
        let pi = match self.patients.iter().position(|p| p.id == pid && (p.name == h.patient_name || h.patient_name.is_empty())) {
            Some(i) => i,
            None => {
                self.patients.push(Patient {
                    id: pid,
                    name: h.patient_name.clone(),
                    birth: h.birth_date.clone(),
                    sex: h.sex.clone(),
                    studies: vec![],
                });
                self.patients.len() - 1
            }
        };
        let p = &mut self.patients[pi];
        let si = match p.studies.iter().position(|s| s.uid == study_uid) {
            Some(i) => i,
            None => {
                p.studies.push(Study {
                    uid: study_uid,
                    date: h.study_date.clone(),
                    time: h.study_time.clone(),
                    desc: h.study_desc.clone(),
                    institution: h.institution.clone(),
                    folder: folder.clone(),
                    series: vec![],
                });
                p.studies.len() - 1
            }
        };
        let s = &mut p.studies[si];
        if s.institution.is_empty() && !h.institution.is_empty() {
            s.institution = h.institution.clone();
        }
        let ri = match s.series.iter().position(|r| r.uid == series_uid) {
            Some(i) => i,
            None => {
                let (kind, why) = crate::quant::detect(&h.modality, &h.series_desc, &h.image_type, &h.rwv_unit);
                s.series.push(Series {
                    uid: series_uid,
                    number: h.series_number,
                    desc: h.series_desc.clone(),
                    modality: h.modality.clone(),
                    kind,
                    kind_auto: kind,
                    kind_reason: why,
                    field_strength: h.field_strength,
                    items: vec![],
                });
                s.series.len() - 1
            }
        };
        s.series[ri].items.push(Item {
            key: ImgKey::File(h.path.clone()),
            frames: h.frames.max(1),
            instance: h.instance_number,
            slice: h.slice_location,
            geoms: h.geoms.clone(),
            frame_of_ref: h.frame_of_ref.clone(),
            b_value: h.b_value,
        });
        self.dirty = true;
    }

    fn sort(&mut self) {
        for p in &mut self.patients {
            p.studies.sort_by(|a, b| (b.date.as_str(), b.time.as_str()).cmp(&(a.date.as_str(), a.time.as_str())));
            for s in &mut p.studies {
                s.series.sort_by_key(|r| r.number.unwrap_or(i64::MAX));
                for r in &mut s.series {
                    r.items.sort_by(|a, b| {
                        let ka = (a.instance.unwrap_or(i64::MAX), a.slice.unwrap_or(0.0));
                        let kb = (b.instance.unwrap_or(i64::MAX), b.slice.unwrap_or(0.0));
                        ka.0.cmp(&kb.0)
                            .then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
                            .then_with(|| a.key.label().cmp(&b.key.label()))
                    });
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Background decoder with an LRU cache
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
pub enum Entry {
    Loading,
    Ready(Arc<Image>),
    Failed(String),
}

struct CacheItem {
    entry: Entry,
    last_use: u64,
    bytes: usize,
}

#[derive(Default)]
struct State {
    queue: VecDeque<ImgKey>,
    queued: HashSet<ImgKey>,
    cache: HashMap<ImgKey, CacheItem>,
    tick: u64,
    total_bytes: usize,
    stop: bool,
}

pub struct Decoder {
    state: Arc<(Mutex<State>, Condvar)>,
}

impl Decoder {
    pub fn new(ctx: egui::Context) -> Self {
        let state: Arc<(Mutex<State>, Condvar)> = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        for _ in 0..workers {
            let st = state.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let key = {
                    let (lock, cv) = &*st;
                    let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if s.stop {
                            return;
                        }
                        if let Some(k) = s.queue.pop_front() {
                            s.queued.remove(&k);
                            break k;
                        }
                        s = cv.wait(s).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let result = match &key {
                    ImgKey::File(p) => dicom_load::decode_file(p),
                    ImgKey::Demo(k) => Ok(phantom::image(*k, DEMO_SLICES)),
                };
                let (entry, bytes) = match result {
                    Ok(img) => {
                        let b = img.approx_bytes;
                        (Entry::Ready(Arc::new(img)), b)
                    }
                    Err(e) => (Entry::Failed(e), 0),
                };
                {
                    let (lock, _) = &*st;
                    let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
                    s.tick += 1;
                    let tick = s.tick;
                    s.total_bytes += bytes;
                    if let Some(old) = s.cache.insert(key, CacheItem { entry, last_use: tick, bytes }) {
                        s.total_bytes -= old.bytes;
                    }
                    evict(&mut s);
                }
                ctx.request_repaint();
            });
        }
        Decoder { state }
    }

    /// Get an image; asks for it to be decoded when it isn't there yet.
    pub fn get(&self, key: &ImgKey, urgent: bool) -> Entry {
        let (lock, cv) = &*self.state;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.tick += 1;
        let tick = s.tick;
        if let Some(c) = s.cache.get_mut(key) {
            c.last_use = tick;
            return c.entry.clone();
        }
        if s.queued.contains(key) {
            if urgent {
                if let Some(pos) = s.queue.iter().position(|k| k == key) {
                    let k = s.queue.remove(pos).unwrap();
                    s.queue.push_front(k);
                }
            }
            return Entry::Loading;
        }
        s.queued.insert(key.clone());
        if urgent {
            s.queue.push_front(key.clone());
        } else {
            s.queue.push_back(key.clone());
            while s.queue.len() > 256 {
                if let Some(k) = s.queue.pop_back() {
                    s.queued.remove(&k);
                }
            }
        }
        cv.notify_one();
        Entry::Loading
    }

    pub fn peek(&self, key: &ImgKey) -> Option<Entry> {
        let (lock, _) = &*self.state;
        let s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.cache.get(key).map(|c| c.entry.clone())
    }

    /// Drop a failed (or any) entry so the next `get` tries again.
    pub fn forget(&self, key: &ImgKey) {
        let (lock, _) = &*self.state;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = s.cache.remove(key) {
            s.total_bytes -= old.bytes;
        }
    }

    pub fn clear(&self) {
        let (lock, _) = &*self.state;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.cache.clear();
        s.queue.clear();
        s.queued.clear();
        s.total_bytes = 0;
    }

    pub fn memory_used(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock().map(|s| s.total_bytes).unwrap_or(0)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let (lock, cv) = &*self.state;
        if let Ok(mut s) = lock.lock() {
            s.stop = true;
        }
        cv.notify_all();
    }
}

fn evict(s: &mut State) {
    while s.total_bytes > CACHE_BUDGET_BYTES && s.cache.len() > 4 {
        let Some(oldest) = s
            .cache
            .iter()
            .filter(|(_, c)| c.bytes > 0)
            .min_by_key(|(_, c)| c.last_use)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        if let Some(old) = s.cache.remove(&oldest) {
            s.total_bytes -= old.bytes;
        }
    }
}

/// Decode every file under `root` once and report what happened (command line `--scan`).
pub fn scan_report(root: &Path) -> String {
    let mut files = Vec::new();
    let mut skipped = 0;
    dicom_load::collect_files(root, &mut files, &mut skipped, MAX_FILES_PER_SCAN);
    let mut ok = 0;
    let mut failed = Vec::new();
    let mut warned = Vec::new();
    let mut by_ts: HashMap<String, usize> = HashMap::new();
    for f in &files {
        match dicom_load::decode_file(f) {
            Ok(img) => {
                ok += 1;
                *by_ts.entry(dicom_load::ts_name(&img.transfer_syntax)).or_default() += 1;
                for n in img.notes {
                    warned.push(format!("{}: {}", f.display(), n));
                }
            }
            Err(e) => failed.push(format!("{}: {}", f.display(), e)),
        }
    }
    let mut out = format!(
        "검사한 파일 {}개, 성공 {}개, 실패 {}개, DICOM이 아니어서 건너뜀 {}개\n",
        files.len(),
        ok,
        failed.len(),
        skipped
    );
    let mut ts: Vec<_> = by_ts.into_iter().collect();
    ts.sort();
    for (k, v) in ts {
        out += &format!("  {k}: {v}개\n");
    }
    for f in failed {
        out += &format!("[실패] {f}\n");
    }
    for w in warned {
        out += &format!("[주의] {w}\n");
    }
    out
}
