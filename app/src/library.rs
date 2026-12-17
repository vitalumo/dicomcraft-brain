//! Patient / study / series list, folder scanning and the background decoder with its cache.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::dicom_load::{self, Geom, Header, Image};
use crate::phantom;

/// Largest memory budget for decoded images: PacsPlus.ini [MEMORY] MAXIMUM_MEMORY=1400000 (KB).
/// On a PC with less memory the budget is smaller (`cache_budget`), and it shrinks further
/// while Windows is short of memory (`Decoder::adapt`).
pub const CACHE_BUDGET_BYTES: usize = 1_400_000 * 1024;
/// smallest budget: a few CT series still fit
const CACHE_MIN_BYTES: usize = 160 * 1024 * 1024;
pub const MAX_FILES_PER_SCAN: usize = 200_000;
/// problems kept in the list (beyond that only counted), so a disc full of odd files cannot
/// fill the memory
const MAX_PROBLEMS: usize = 20_000;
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
    /// shared by the images of a series (one copy of the text, not one per file)
    pub frame_of_ref: Arc<str>,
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
    /// Body Part Examined of the first image (CHEST, HEAD, LSPINE ...), for the search
    pub body_part: String,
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
        self.items.first().map(|i| i.frame_of_ref.to_string()).unwrap_or_default()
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
    /// the disc or folder it was read from ("E: SNUH_20231204"), and that source's id
    pub source: String,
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

/// Messages from the reading threads; the number is the source (disc or folder) they belong to.
pub enum ScanMsg {
    /// files found so far while listing
    Found(u64, usize),
    /// files to read, files skipped (not DICOM)
    Total(u64, usize, usize),
    Header(u64, Box<Header>),
    /// a file that could not be read
    Problem(u64, Problem),
    /// a remark that is not about reading one file (not counted as a file)
    Note(Problem),
    /// bytes copied to the PC
    Copied(u64, u64),
    /// the disc was taken out or swapped (direct reading only)
    Gone(u64),
    Done(u64),
}

/// Where files are read from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SourceKind {
    Folder,
    Optical,
    Removable,
    Network,
    /// a copy of a disc kept on the PC earlier
    Stored,
}

impl SourceKind {
    pub fn icon(self) -> &'static str {
        match self {
            SourceKind::Optical => "💿",
            SourceKind::Removable => "💾",
            SourceKind::Network => "🖧",
            SourceKind::Folder => "📁",
            SourceKind::Stored => "📂",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            SourceKind::Optical => "CD·DVD",
            SourceKind::Removable => "USB·외장",
            SourceKind::Network => "네트워크",
            SourceKind::Folder => "폴더",
            SourceKind::Stored => "PC에 복사해 둔 디스크",
        }
    }
    /// Threads reading headers at once. A CD or DVD drive is slowest when made to jump between
    /// files, so two; elsewhere as many as the PC has cores, shared with the other sources being
    /// read at the same time.
    fn readers(self, others: usize) -> usize {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        match self {
            SourceKind::Optical => 2,
            SourceKind::Removable => 3.min(cores).max(1),
            SourceKind::Network => 4,
            SourceKind::Folder | SourceKind::Stored => (cores / (others + 1)).clamp(1, 6),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SourceState {
    Listing,
    Reading,
    Done,
    Stopped,
}

/// One disc or folder being read (or read): its progress, shown at the top of the list.
pub struct Source {
    pub id: u64,
    pub label: String,
    pub root: PathBuf,
    pub kind: SourceKind,
    /// files are copied to the PC while read
    pub copying: bool,
    pub state: SourceState,
    pub found: usize,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub images: usize,
    pub studies: HashSet<String>,
    pub copied_bytes: u64,
    pub started: Instant,
    pub took: Option<Duration>,
    /// read straight from a disc that was then taken out or swapped: its studies were taken
    /// off the list (`removed` of them), since the files at those paths are no longer its own
    pub gone: bool,
    pub removed: usize,
    /// stop reading
    cancel: Arc<AtomicBool>,
    /// stop watching the disc (only when the list is closed: a disc whose reading was stopped
    /// is still read from when its images are looked at)
    unwatch: Arc<AtomicBool>,
}

impl Source {
    pub fn running(&self) -> bool {
        matches!(self.state, SourceState::Listing | SourceState::Reading)
    }
    pub fn elapsed(&self) -> Duration {
        self.took.unwrap_or_else(|| self.started.elapsed())
    }
}

/// What to read as one source.
#[derive(Clone, Debug)]
pub struct ScanJob {
    pub paths: Vec<PathBuf>,
    pub label: String,
    pub kind: SourceKind,
    /// copy the files here while reading and show the copies (a disc can then be taken out)
    pub copy_to: Option<PathBuf>,
    /// volume serial number, to notice a swapped disc when it is read directly
    pub serial: Option<u32>,
}

impl ScanJob {
    /// One job per folder or disc; files picked one by one are grouped by their folder.
    pub fn for_paths(paths: Vec<PathBuf>) -> Vec<ScanJob> {
        let mut jobs: Vec<ScanJob> = Vec::new();
        let mut by_dir: HashMap<PathBuf, usize> = HashMap::new();
        for p in paths {
            if p.is_file() {
                let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
                if let Some(&j) = by_dir.get(&dir) {
                    jobs[j].paths.push(p);
                    continue;
                }
                by_dir.insert(dir.clone(), jobs.len());
                let mut j = ScanJob::folder(&dir);
                j.paths = vec![p];
                jobs.push(j);
            } else {
                jobs.push(ScanJob::folder(&p));
            }
        }
        jobs
    }

    /// A folder (or a whole drive), named and typed from where it is.
    pub fn folder(p: &Path) -> ScanJob {
        let dk = crate::drives::kind_of(p);
        let kind = match dk {
            crate::drives::DriveKind::Optical => SourceKind::Optical,
            crate::drives::DriveKind::Removable => SourceKind::Removable,
            crate::drives::DriveKind::Network => SourceKind::Network,
            _ if p.starts_with(crate::drives::store_dir()) => SourceKind::Stored,
            _ => SourceKind::Folder,
        };
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let (mut label, mut serial) = (if name.is_empty() { p.display().to_string() } else { name }, None);
        if matches!(kind, SourceKind::Optical | SourceKind::Removable) {
            if let Some(root) = crate::drives::drive_root(p) {
                if let Some((vl, sn)) = crate::drives::volume(&root) {
                    let letter = root.trim_end_matches('\\').to_string();
                    let at_root = p.parent().is_none();
                    label = match (vl.is_empty(), at_root) {
                        (true, true) => letter,
                        (false, true) => format!("{letter} {vl}"),
                        (_, false) => format!("{letter} {label}"),
                    };
                    serial = Some(sn);
                }
            }
        }
        ScanJob { paths: vec![p.to_path_buf()], label, kind, copy_to: None, serial }
    }
}

static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// A file's place in the "already read" set: a 64-bit hash of its path instead of a second copy
/// of the path (a few bytes per file instead of a hundred, for discs with 100 000 images).
fn path_key(p: &Path) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut h);
    h.finish()
}

#[derive(Default)]
pub struct Library {
    pub patients: Vec<Patient>,
    pub problems: Vec<Problem>,
    /// problems beyond `MAX_PROBLEMS`, only counted
    pub problems_more: usize,
    known: HashSet<u64>,
    pub scan_total: usize,
    pub scan_done: usize,
    pub skipped: usize,
    pub scanning: usize,
    pub ok_files: usize,
    pub failed_files: usize,
    /// every disc or folder read since the last "모두 닫기"
    pub sources: Vec<Source>,
    /// changes whenever the list changes (for caches built from it)
    pub generation: u64,
    rx: Option<Receiver<ScanMsg>>,
    tx: Option<Sender<ScanMsg>>,
    dirty: bool,
    /// studies to sort again (patient, study uid); patients whose studies changed
    resort: HashSet<(usize, String)>,
    resort_patients: HashSet<usize>,
    /// where the last file went (patient, study, series): the next one usually goes there too
    last: Option<(usize, usize, usize)>,
    /// a disc read directly was taken out: what to tell the reader
    gone_news: Option<String>,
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
                frame_of_ref: Arc::from("demo"),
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
                    frame_of_ref: Arc::from("demo"),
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
                body_part: "HEAD".into(),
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
                source: String::new(),
                series: vec![Series {
                    uid: "demo-1".into(),
                    number: Some(1),
                    desc: "예시 머리 영상".into(),
                    modality: "CT".into(),
                    kind: crate::quant::MapKind::Ct,
                    kind_auto: crate::quant::MapKind::Ct,
                    kind_reason: "예시 영상 (CT)".into(),
                    field_strength: None,
                    body_part: "HEAD".into(),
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
        self.last = None;
        self.resort.clear();
        self.resort_patients.clear();
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    pub fn clear(&mut self) {
        for s in &self.sources {
            s.cancel.store(true, Ordering::Relaxed);
            s.unwatch.store(true, Ordering::Relaxed);
        }
        *self = Library::default();
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    pub fn source(&self, id: u64) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    /// Stop reading one disc or folder (what was read so far stays).
    pub fn stop_source(&mut self, id: u64) {
        if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
            s.cancel.store(true, Ordering::Relaxed);
            if s.running() {
                s.state = SourceState::Stopped;
            }
        }
    }

    /// A disc read directly was taken out since the last call: the message for the reader.
    pub fn take_gone_news(&mut self) -> Option<String> {
        self.gone_news.take()
    }

    /// A disc read directly was taken out or swapped: take its images off the list (another
    /// disc's files at the same paths must never be shown under its studies), and forget that
    /// they were read, so the disc can be read again when put back.
    fn drop_source_files(&mut self, id: u64) {
        let Some(s) = self.sources.iter_mut().find(|s| s.id == id) else { return };
        if s.gone {
            return;
        }
        s.cancel.store(true, Ordering::Relaxed);
        let (copying, unfinished) = (s.copying, s.running());
        if unfinished {
            s.state = SourceState::Stopped;
        }
        let root = s.root.clone();
        let known = &mut self.known;
        let mut removed = 0;
        for p in &mut self.patients {
            for st in &mut p.studies {
                for r in &mut st.series {
                    r.items.retain(|it| match &it.key {
                        ImgKey::File(f) if f.starts_with(&root) => {
                            known.remove(&path_key(f));
                            false
                        }
                        _ => true,
                    });
                }
                st.series.retain(|r| !r.items.is_empty());
            }
            let before = p.studies.len();
            p.studies.retain(|st| !st.series.is_empty());
            removed += before - p.studies.len();
        }
        self.patients.retain(|p| !p.studies.is_empty());
        self.last = None;
        self.resort.clear();
        self.resort_patients.clear();
        if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
            s.removed = removed;
            // copied discs: only the files that could not be copied were read from the disc
            s.gone = !copying || removed > 0;
            self.gone_news = if !copying {
                Some(format!(
                    "'{}' 디스크가 빠졌거나 바뀌어, 그 디스크에서 바로 읽은 검사 {removed}건을 목록에서 뺐습니다. 다시 넣고 읽으면 돌아옵니다. ([CD·DVD 여러 장]에서 'PC에 복사하면서 읽기'를 켜면 디스크를 빼도 계속 볼 수 있습니다)",
                    s.label
                ))
            } else if unfinished || removed > 0 {
                Some(format!(
                    "'{}' 디스크가 다 읽기 전에 빠졌습니다. PC에 복사한 검사는 계속 볼 수 있습니다. 디스크를 다시 넣고 읽으면 나머지만 이어서 읽습니다.",
                    s.label
                ))
            } else {
                None
            };
        }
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

    /// Start reading files and folders in the background: one source per folder or disc.
    pub fn scan(&mut self, paths: Vec<PathBuf>, ctx: egui::Context) {
        self.scan_jobs(ScanJob::for_paths(paths), ctx);
    }

    /// Read several discs or folders at the same time, each on its own threads with its own
    /// progress. Only the headers are read (never the pixels); images are decoded when shown.
    pub fn scan_jobs(&mut self, jobs: Vec<ScanJob>, ctx: egui::Context) {
        if jobs.is_empty() {
            return;
        }
        if self.tx.is_none() {
            let (tx, rx) = channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        let known = Arc::new(self.known.clone());
        let busy = self.sources.iter().filter(|s| s.running() && !matches!(s.kind, SourceKind::Optical | SourceKind::Network)).count();
        let n_local = jobs.iter().filter(|j| !matches!(j.kind, SourceKind::Optical | SourceKind::Network)).count();
        for job in jobs {
            let id = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed);
            let cancel = Arc::new(AtomicBool::new(false));
            let unwatch = Arc::new(AtomicBool::new(false));
            self.sources.push(Source {
                id,
                label: job.label.clone(),
                root: job.paths.first().cloned().unwrap_or_default(),
                kind: job.kind,
                copying: job.copy_to.is_some(),
                state: SourceState::Listing,
                found: 0,
                total: 0,
                done: 0,
                failed: 0,
                images: 0,
                studies: HashSet::new(),
                copied_bytes: 0,
                started: Instant::now(),
                took: None,
                gone: false,
                removed: 0,
                cancel: cancel.clone(),
                unwatch: unwatch.clone(),
            });
            self.scanning += 1;
            let readers = job.kind.readers(busy + n_local.saturating_sub(1));
            let (tx, ctx, known) = (self.tx.clone().unwrap(), ctx.clone(), known.clone());
            std::thread::spawn(move || run_job(id, job, readers, known, (cancel, unwatch), tx, ctx));
        }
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
                ScanMsg::Found(id, n) => {
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        s.found = n;
                    }
                }
                ScanMsg::Total(id, n, skipped) => {
                    self.scan_total += n;
                    self.skipped += skipped;
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        s.total = n;
                        s.found = s.found.max(n);
                        if s.state == SourceState::Listing {
                            s.state = SourceState::Reading;
                        }
                    }
                }
                ScanMsg::Header(id, h) => {
                    self.scan_done += 1;
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        s.done += 1;
                    }
                    self.insert(*h, id);
                }
                ScanMsg::Problem(id, p) => {
                    if !p.path.is_empty() {
                        self.scan_done += 1;
                    }
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        if !p.path.is_empty() {
                            s.done += 1;
                        }
                        if p.kind == ProblemKind::Error {
                            s.failed += 1;
                        }
                    }
                    if p.kind == ProblemKind::Error {
                        self.failed_files += 1;
                    }
                    self.add_problem(p);
                }
                ScanMsg::Note(p) => self.add_problem(p),
                ScanMsg::Copied(id, b) => {
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        s.copied_bytes += b;
                    }
                }
                ScanMsg::Gone(id) => self.drop_source_files(id),
                ScanMsg::Done(id) => {
                    self.scanning = self.scanning.saturating_sub(1);
                    if let Some(s) = self.sources.iter_mut().find(|s| s.id == id) {
                        if s.state != SourceState::Stopped {
                            s.state = SourceState::Done;
                        }
                        s.took = Some(s.started.elapsed());
                    }
                }
            }
        }
        if self.dirty {
            self.sort();
            self.dirty = false;
        }
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn add_problem(&mut self, p: Problem) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(p);
        } else {
            self.problems_more += 1;
        }
    }

    fn insert(&mut self, h: Header, src: u64) {
        if !self.known.insert(path_key(&h.path)) {
            return;
        }
        for n in &h.notes {
            self.add_problem(Problem { path: h.path.display().to_string(), reason: n.clone(), kind: ProblemKind::Warning });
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
        let source_label = self.source(src).map(|s| s.label.clone()).unwrap_or_default();
        if let Some(s) = self.sources.iter_mut().find(|s| s.id == src) {
            s.images += h.frames.max(1) as usize;
            if !s.studies.contains(&study_uid) {
                s.studies.insert(study_uid.clone());
            }
        }
        // most files belong where the one before went
        let same_patient = |p: &Patient| p.id == pid && (p.name == h.patient_name || h.patient_name.is_empty());
        let hit = self.last.filter(|&(pi, si, ri)| {
            self.patients.get(pi).is_some_and(|p| {
                same_patient(p) && p.studies.get(si).is_some_and(|st| st.uid == study_uid && st.series.get(ri).is_some_and(|r| r.uid == series_uid))
            })
        });
        let (pi, si, ri) = match hit {
            Some(x) => x,
            None => {
                let pi = match self.patients.iter().position(same_patient) {
                    Some(i) => i,
                    None => {
                        self.patients.push(Patient {
                            id: pid.clone(),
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
                            uid: study_uid.clone(),
                            date: h.study_date.clone(),
                            time: h.study_time.clone(),
                            desc: h.study_desc.clone(),
                            institution: h.institution.clone(),
                            folder: folder.clone(),
                            source: source_label,
                            series: vec![],
                        });
                        self.resort_patients.insert(pi);
                        p.studies.len() - 1
                    }
                };
                let s = &mut p.studies[si];
                let ri = match s.series.iter().position(|r| r.uid == series_uid) {
                    Some(i) => i,
                    None => {
                        let (kind, why) = crate::quant::detect(&h.modality, &h.series_desc, &h.image_type, &h.rwv_unit);
                        s.series.push(Series {
                            uid: series_uid.clone(),
                            number: h.series_number,
                            desc: h.series_desc.clone(),
                            modality: h.modality.clone(),
                            kind,
                            kind_auto: kind,
                            kind_reason: why,
                            field_strength: h.field_strength,
                            body_part: h.body_part.clone(),
                            items: vec![],
                        });
                        s.series.len() - 1
                    }
                };
                (pi, si, ri)
            }
        };
        let s = &mut self.patients[pi].studies[si];
        if s.institution.is_empty() && !h.institution.is_empty() {
            s.institution = h.institution.clone();
        }
        let ser = &mut s.series[ri];
        if ser.body_part.is_empty() && !h.body_part.is_empty() {
            ser.body_part = h.body_part.clone();
        }
        // one shared copy of the frame-of-reference text per series
        let fr: Arc<str> = match ser.items.last() {
            Some(it) if *it.frame_of_ref == *h.frame_of_ref => it.frame_of_ref.clone(),
            _ => Arc::from(h.frame_of_ref.as_str()),
        };
        let mut path = h.path;
        path.shrink_to_fit();
        ser.items.push(Item {
            key: ImgKey::File(path),
            frames: h.frames.max(1),
            instance: h.instance_number,
            slice: h.slice_location,
            geoms: h.geoms,
            frame_of_ref: fr,
            b_value: h.b_value,
        });
        let uid = s.uid.clone();
        self.resort.insert((pi, uid));
        self.last = Some((pi, si, ri));
        self.dirty = true;
    }

    /// Sort what changed since the last time (not the whole list: with 100 000 images read
    /// a few at a time that would cost more than the reading).
    fn sort(&mut self) {
        let resort = std::mem::take(&mut self.resort);
        for (pi, uid) in &resort {
            let Some(s) = self.patients.get_mut(*pi).and_then(|p| p.studies.iter_mut().find(|s| &s.uid == uid)) else { continue };
            s.series.sort_by_key(|r| r.number.unwrap_or(i64::MAX));
            for r in &mut s.series {
                r.items.sort_by(|a, b| {
                    let ka = (a.instance.unwrap_or(i64::MAX), a.slice.unwrap_or(0.0));
                    let kb = (b.instance.unwrap_or(i64::MAX), b.slice.unwrap_or(0.0));
                    ka.0.cmp(&kb.0).then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal)).then_with(|| key_cmp(&a.key, &b.key))
                });
            }
        }
        for pi in std::mem::take(&mut self.resort_patients) {
            if let Some(p) = self.patients.get_mut(pi) {
                p.studies.sort_by(|a, b| (b.date.as_str(), b.time.as_str()).cmp(&(a.date.as_str(), a.time.as_str())));
            }
        }
        // positions may have moved
        self.last = None;
    }
}

/// Order of two images with the same number and position (no text built for it).
fn key_cmp(a: &ImgKey, b: &ImgKey) -> std::cmp::Ordering {
    match (a, b) {
        (ImgKey::File(x), ImgKey::File(y)) => x.cmp(y),
        (ImgKey::Demo(x), ImgKey::Demo(y)) => x.cmp(y),
        (ImgKey::File(_), ImgKey::Demo(_)) => std::cmp::Ordering::Less,
        (ImgKey::Demo(_), ImgKey::File(_)) => std::cmp::Ordering::Greater,
    }
}

/// Read one disc or folder: list the files, then read their headers on a few threads (copying
/// each file to the PC first when asked). Runs below normal priority so the window stays quick
/// on a slow PC.
fn run_job(id: u64, job: ScanJob, readers: usize, known: Arc<HashSet<u64>>, (cancel, unwatch): (Arc<AtomicBool>, Arc<AtomicBool>), tx: Sender<ScanMsg>, ctx: egui::Context) {
    crate::drives::lower_thread_priority();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut skipped = 0usize;
    let mut last = Instant::now();
    for p in &job.paths {
        if !p.exists() {
            let _ = tx.send(ScanMsg::Problem(id, Problem {
                path: p.display().to_string(),
                reason: "경로가 없습니다 (삭제되었거나, 디스크를 뺐거나, 네트워크 드라이브가 끊겼을 수 있음)".into(),
                kind: ProblemKind::Error,
            }));
            continue;
        }
        dicom_load::collect_files_with(p, &mut files, &mut skipped, MAX_FILES_PER_SCAN, &mut |n| {
            if last.elapsed() > Duration::from_millis(150) {
                let _ = tx.send(ScanMsg::Found(id, n));
                ctx.request_repaint();
                last = Instant::now();
            }
            !cancel.load(Ordering::Relaxed)
        });
    }
    let root = job.paths.first().cloned().unwrap_or_default();
    files.retain(|f| !known.contains(&path_key(&target_of(&job, &root, f))));
    if files.len() >= MAX_FILES_PER_SCAN {
        let _ = tx.send(ScanMsg::Note(Problem {
            path: String::new(),
            reason: format!("{}: 파일이 너무 많아 처음 {MAX_FILES_PER_SCAN}개만 읽었습니다.", job.label),
            kind: ProblemKind::Warning,
        }));
    }
    let _ = tx.send(ScanMsg::Total(id, files.len(), skipped));
    ctx.request_repaint();
    // a disc: notice when it is taken out or swapped, so images read straight from it (all of
    // them, or those that could not be copied) are never mixed up with the next disc's files at
    // the same paths. Opening the tray is noticed within a second, long before another disc
    // can be read.
    if let Some(serial) = job.serial {
        if let Some(drive) = crate::drives::drive_root(&root) {
            let (tx, unwatch, ctx) = (tx.clone(), unwatch.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                if unwatch.load(Ordering::Relaxed) {
                    return;
                }
                if crate::drives::volume(&drive).map(|v| v.1) != Some(serial) {
                    let _ = tx.send(ScanMsg::Gone(id));
                    ctx.request_repaint();
                    return;
                }
            });
        }
    }
    let files = Arc::new(files);
    let next = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..readers.max(1) {
        let (files, next, tx, ctx, cancel, job, root) = (files.clone(), next.clone(), tx.clone(), ctx.clone(), cancel.clone(), job.clone(), root.clone());
        handles.push(std::thread::spawn(move || {
            crate::drives::lower_thread_priority();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(i) else { break };
                let mut read_from = path.clone();
                if job.copy_to.is_some() {
                    let to = target_of(&job, &root, path);
                    match crate::drives::copy_file(path, &to) {
                        Ok(n) => {
                            read_from = to;
                            if n > 0 {
                                let _ = tx.send(ScanMsg::Copied(id, n));
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(ScanMsg::Note(Problem {
                                path: path.display().to_string(),
                                reason: format!("PC로 복사하지 못해 디스크에서 바로 읽습니다 ({e}). 디스크를 빼면 이 영상은 볼 수 없습니다."),
                                kind: ProblemKind::Warning,
                            }));
                        }
                    }
                }
                let res = std::panic::catch_unwind(|| dicom_load::read_header(&read_from));
                let msg = match res {
                    Ok(Ok(h)) => ScanMsg::Header(id, Box::new(h)),
                    Ok(Err(e)) => ScanMsg::Problem(id, Problem { path: read_from.display().to_string(), reason: e, kind: ProblemKind::Error }),
                    Err(_) => ScanMsg::Problem(id, Problem {
                        path: read_from.display().to_string(),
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
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    let _ = tx.send(ScanMsg::Done(id));
    ctx.request_repaint();
}

/// Where a file of a job is read from: its copy on the PC when the disc is copied.
fn target_of(job: &ScanJob, root: &Path, f: &Path) -> PathBuf {
    match &job.copy_to {
        Some(dest) => dest.join(f.strip_prefix(root).unwrap_or_else(|_| Path::new(f.file_name().unwrap_or_default()))),
        None => f.to_path_buf(),
    }
}

/// Memory budget for decoded images on this PC: an eighth of its memory, between 160 MB and
/// the original program's 1.4 GB.
pub fn cache_budget() -> usize {
    static B: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *B.get_or_init(|| match crate::drives::memory() {
        Some((total, _)) => ((total / 8) as usize).clamp(CACHE_MIN_BYTES, CACHE_BUDGET_BYTES),
        None => CACHE_BUDGET_BYTES,
    })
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
    /// bytes allowed now (smaller while Windows is short of memory)
    budget: usize,
    stop: bool,
}

pub struct Decoder {
    state: Arc<(Mutex<State>, Condvar)>,
}

impl Decoder {
    pub fn new(ctx: egui::Context) -> Self {
        let state: Arc<(Mutex<State>, Condvar)> = Arc::new((Mutex::new(State { budget: cache_budget(), ..State::default() }), Condvar::new()));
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

    /// Bytes the cache may use now.
    pub fn budget(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock().map(|s| s.budget).unwrap_or(0)
    }

    /// Follow the PC's free memory (call every few seconds): when less than about a tenth is
    /// free, give some back by keeping fewer decoded images; when there is room again, go back
    /// to the normal budget.
    pub fn adapt(&self) {
        let Some((total, avail)) = crate::drives::memory() else { return };
        let (lock, _) = &*self.state;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        let full = cache_budget();
        let low = total / 10;
        s.budget = if avail < low {
            // short of memory: shrink by what is missing, never below the minimum
            s.total_bytes.saturating_sub((low - avail) as usize).clamp(CACHE_MIN_BYTES.min(full), full)
        } else if avail > total / 5 {
            full
        } else {
            s.budget
        };
        evict(&mut s);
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
    while s.total_bytes > s.budget && s.cache.len() > 4 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::tags;
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    fn tiny_dicom(path: &Path, study: &str, series: &str, sop: &str) {
        let s = |t, vr, v: &str| DataElement::new(t, vr, PrimitiveValue::from(v));
        let u = |t, v: u16| DataElement::new(t, VR::US, PrimitiveValue::from(v));
        let obj = InMemDicomObject::from_element_iter([
            s(tags::SOP_CLASS_UID, VR::UI, "1.2.840.10008.5.1.4.1.1.2"),
            s(tags::SOP_INSTANCE_UID, VR::UI, sop),
            s(tags::STUDY_DATE, VR::DA, "20240102"),
            s(tags::MODALITY, VR::CS, "CT"),
            s(tags::INSTITUTION_NAME, VR::LO, "TEST HOSPITAL"),
            s(tags::PATIENT_NAME, VR::PN, "TEST^COPY"),
            s(tags::PATIENT_ID, VR::LO, "T1"),
            s(tags::STUDY_INSTANCE_UID, VR::UI, study),
            s(tags::SERIES_INSTANCE_UID, VR::UI, series),
            u(tags::SAMPLES_PER_PIXEL, 1),
            s(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2"),
            u(tags::ROWS, 2),
            u(tags::COLUMNS, 2),
            u(tags::BITS_ALLOCATED, 16),
            u(tags::BITS_STORED, 12),
            u(tags::HIGH_BIT, 11),
            u(tags::PIXEL_REPRESENTATION, 0),
            DataElement::new(tags::PIXEL_DATA, VR::OW, PrimitiveValue::U8(vec![1u8, 0, 2, 0, 3, 0, 4, 0].into())),
        ]);
        let f = obj
            .with_meta(FileMetaTableBuilder::new().media_storage_sop_class_uid("1.2.840.10008.5.1.4.1.1.2").media_storage_sop_instance_uid(sop).transfer_syntax("1.2.840.10008.1.2.1"))
            .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        f.write_to_file(path).unwrap();
    }

    fn wait(lib: &mut Library) {
        let t = Instant::now();
        while lib.scanning > 0 && t.elapsed() < Duration::from_secs(20) {
            lib.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        lib.poll();
        assert_eq!(lib.scanning, 0, "reading did not finish");
    }

    /// A "disc" copied to the PC while read: the list shows the copies; reading it again skips
    /// what was read; a disc taken out drops only what was read straight from it.
    #[test]
    fn disc_copied_while_read() {
        let base = std::env::temp_dir().join(format!("dv-lib-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (disc, store) = (base.join("disc"), base.join("store"));
        tiny_dicom(&disc.join("DICOM").join("IM1"), "2.25.11", "2.25.12", "2.25.13");
        tiny_dicom(&disc.join("DICOM").join("IM2"), "2.25.11", "2.25.12", "2.25.14");
        let job = || ScanJob { paths: vec![disc.clone()], label: "TEST DISC".into(), kind: SourceKind::Removable, copy_to: Some(store.clone()), serial: None };
        let mut lib = Library::default();
        lib.scan_jobs(vec![job()], egui::Context::default());
        wait(&mut lib);
        let s = &lib.sources[0];
        assert_eq!((s.total, s.images, s.failed, s.studies.len()), (2, 2, 0, 1));
        assert!(s.copied_bytes > 0);
        assert!(store.join("DICOM").join("IM1").is_file() && store.join("DICOM").join("IM2").is_file());
        let st = &lib.patients[0].studies[0];
        assert_eq!(st.source, "TEST DISC");
        for it in &st.series[0].items {
            let ImgKey::File(f) = &it.key else { panic!("not a file") };
            assert!(f.starts_with(&store), "{} is not the copy", f.display());
        }
        // the same disc again: nothing new to read
        lib.scan_jobs(vec![job()], egui::Context::default());
        wait(&mut lib);
        assert_eq!(lib.sources[1].total, 0);
        assert_eq!(lib.patients[0].studies[0].series[0].items.len(), 2);
        // taken out: everything was copied, so nothing leaves the list and nothing is said
        let id = lib.sources[0].id;
        lib.drop_source_files(id);
        assert!(lib.take_gone_news().is_none());
        assert!(!lib.sources[0].gone);
        assert_eq!(lib.patients[0].studies[0].series[0].items.len(), 2);

        // read straight from the disc (no copy), then taken out: its study leaves the list
        let mut lib = Library::default();
        lib.scan_jobs(vec![ScanJob { copy_to: None, ..job() }], egui::Context::default());
        wait(&mut lib);
        assert_eq!(lib.patients.len(), 1);
        let id = lib.sources[0].id;
        lib.drop_source_files(id);
        assert!(lib.patients.is_empty());
        assert!(lib.sources[0].gone && lib.sources[0].removed == 1);
        assert!(lib.take_gone_news().is_some_and(|m| m.contains("TEST DISC")));
        // put back and read again: it returns
        lib.scan_jobs(vec![ScanJob { copy_to: None, ..job() }], egui::Context::default());
        wait(&mut lib);
        assert_eq!(lib.patients.len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
