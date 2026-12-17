//! Reading several CD·DVD·USB discs and folders at once.
//!
//! - [💿 CD·DVD 여러 장] (홈 › 열기, 파일 menu) lists the drives that have a disc in them, the
//!   discs copied to the PC earlier and any folders added; everything ticked is read at the same
//!   time, each disc on its own threads (two per CD·DVD drive, which is fastest for a spinning
//!   disc), with its own progress row at the top of the list and its own ✖ to stop it.
//! - By default each disc is copied to the PC while it is read
//!   (`%LOCALAPPDATA%\DicomViewer\discs\<label>_<serial>`): the disc can then be taken out, the
//!   next one put into the same drive, and every study stays viewable; the same disc put in
//!   again opens from its copy at once. Copies are listed (size, date) and can be deleted here.
//! - A disc read without copying is watched: once it is taken out or swapped, its studies are
//!   taken off the list (and the panes showing them emptied), so another disc's files at the
//!   same paths are never shown under its name; put back and read again, they return.
//! - Only headers are read while indexing (never pixels): memory grows by a few hundred bytes
//!   per image; images are decoded when looked at, within a cache sized to the PC.

use super::*;
use crate::drives::{self, Drive, DriveKind, Stored};
use crate::library::{ScanJob, SourceKind, SourceState};
use std::path::Path;
use std::sync::mpsc::Receiver;

#[derive(Default)]
pub(super) struct DiscUi {
    pub open: bool,
    finding: Option<Receiver<(Vec<Drive>, Vec<Stored>)>>,
    drives: Vec<(Drive, bool)>,
    stored: Vec<(Stored, bool)>,
    folders: Vec<(PathBuf, bool)>,
    /// read discs directly, without copying them to the PC
    no_copy: bool,
    /// show every finished disc or folder (else one summary line)
    pub details: bool,
    free: Option<u64>,
}

impl ViewerApp {
    /// Open the window and look for drives (in the background: a disc may take seconds to spin up).
    pub(super) fn discs_open(&mut self, ctx: &egui::Context) {
        self.discs.open = true;
        self.discs_find(ctx);
    }

    fn discs_find(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = (drives::removable_drives(), drives::stored_discs());
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        self.discs.finding = Some(rx);
        self.discs.free = drives::free_bytes(&drives::store_dir());
    }

    fn reading_now(&self, root: &Path) -> bool {
        self.lib.sources.iter().any(|s| s.running() && s.root == root)
    }

    pub(super) fn discs_window(&mut self, ctx: &egui::Context) {
        if !self.discs.open {
            return;
        }
        if let Some(rx) = &self.discs.finding {
            if let Ok((d, st)) = rx.try_recv() {
                let was: Vec<(PathBuf, bool)> = self.discs.drives.iter().map(|(d, on)| (d.root.clone(), *on)).collect();
                self.discs.drives = d.into_iter().map(|d| {
                    let on = was.iter().find(|w| w.0 == d.root).map_or(true, |w| w.1);
                    (d, on)
                }).collect();
                self.discs.stored = st.into_iter().map(|s| (s, false)).collect();
                self.discs.finding = None;
            }
        }
        let mut open = true;
        let (mut start, mut refind, mut add, mut remove): (bool, bool, bool, Option<PathBuf>) = (false, false, false, None);
        let finding = self.discs.finding.is_some();
        let reading: Vec<PathBuf> = self.lib.sources.iter().filter(|s| s.running()).map(|s| s.root.clone()).collect();
        let d = &mut self.discs;
        egui::Window::new("💿 CD·DVD·USB 여러 장 한꺼번에 읽기")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(600.0)
            .show(ctx, |ui| {
                ui.label("고른 디스크와 폴더를 동시에, 디스크마다 따로 읽습니다. 읽는 동안에도 목록·타임라인·검색을 쓸 수 있습니다.");
                ui.label(RichText::new("영상의 머리 정보만 읽어 목록을 만들고, 영상 자체는 볼 때만 읽어 느린 PC에서도 메모리를 적게 씁니다.").small().weak());
                ui.add_space(6.0);
                ui.label(RichText::new("넣어 둔 디스크").strong().size(15.0));
                if finding {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("CD·DVD 드라이브와 USB를 찾는 중… (디스크가 돌기 시작하는 데 몇 초 걸릴 수 있습니다)");
                    });
                } else if d.drives.is_empty() {
                    ui.label(RichText::new("디스크가 든 CD·DVD 드라이브나 USB가 없습니다. 디스크를 넣고 [🔄 다시 찾기]를 누르세요.").color(Color32::from_rgb(240, 200, 110)));
                }
                for (dr, on) in &mut d.drives {
                    let busy = reading.contains(&dr.root);
                    ui.horizontal(|ui| {
                        ui.add_enabled(!busy, egui::Checkbox::new(on, ""));
                        let icon = if dr.kind == DriveKind::Optical { "💿" } else { "💾" };
                        ui.label(RichText::new(format!("{icon} {}", dr.name())).strong().size(14.0));
                        let kind = if dr.kind == DriveKind::Optical { "CD·DVD" } else { "USB·외장" };
                        let dd = if dr.dicomdir { " · DICOMDIR 있음" } else { "" };
                        ui.label(RichText::new(format!("{kind}{dd}")).small().color(Color32::from_gray(170)));
                        if busy {
                            ui.label(RichText::new("읽는 중").small().color(Color32::from_rgb(120, 190, 255)));
                        }
                    });
                }
                if !d.stored.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("PC에 복사해 둔 디스크").strong().size(15.0)).on_hover_text(format!("복사 위치: {}", drives::store_dir().display()));
                    egui::ScrollArea::vertical().id_salt("stored").max_height(150.0).show(ui, |ui| {
                        for (st, on) in &mut d.stored {
                            let busy = reading.contains(&st.dir);
                            ui.horizontal(|ui| {
                                ui.add_enabled(!busy, egui::Checkbox::new(on, ""));
                                ui.label(RichText::new(format!("📂 {}", st.label)).strong());
                                ui.label(RichText::new(format!("{} · {} · 파일 {}개", st.date, drives::size_text(st.bytes), st.files)).small().color(Color32::from_gray(170)));
                                if ui.add_enabled(!busy, egui::Button::new("🗑").small()).on_hover_text("이 복사본을 PC에서 지웁니다 (디스크는 그대로)").clicked() {
                                    remove = Some(st.dir.clone());
                                }
                            });
                        }
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("폴더").strong().size(15.0));
                    if ui.button("📁 폴더 추가…").on_hover_text("디스크를 복사해 둔 폴더, 다운로드 폴더 등. 여러 개를 한꺼번에 고를 수 있습니다").clicked() {
                        add = true;
                    }
                });
                for (f, on) in &mut d.folders {
                    ui.horizontal(|ui| {
                        ui.checkbox(on, "");
                        ui.add(egui::Label::new(f.display().to_string()).truncate());
                    });
                }
                ui.separator();
                let mut copy = !d.no_copy;
                ui.checkbox(&mut copy, RichText::new("디스크를 PC에 복사하면서 읽기 (권장)").strong()).on_hover_text(format!(
                    "복사 위치: {}\n같은 디스크를 다시 넣으면 복사본으로 바로 엽니다.",
                    drives::store_dir().display()
                ));
                d.no_copy = !copy;
                if copy {
                    let free = d.free.map(|f| format!(" · 남은 공간 {}", drives::size_text(f))).unwrap_or_default();
                    ui.label(RichText::new(format!("디스크를 빼거나 다음 디스크로 바꿔 넣어도 계속 볼 수 있습니다{free}")).small().color(Color32::from_gray(170)));
                    if d.free.is_some_and(|f| f < 2 * 1024 * 1024 * 1024) {
                        ui.label(RichText::new("⚠ PC의 남은 공간이 2 GB보다 적습니다. 복사하지 못한 파일은 디스크에서 바로 읽습니다.").color(Color32::from_rgb(255, 170, 90)));
                    }
                } else {
                    ui.label(RichText::new("⚠ 복사하지 않으면, 디스크를 뺀 뒤에는 그 디스크의 영상을 볼 수 없습니다 (목록에 '디스크가 빠짐'으로 남음).").color(Color32::from_rgb(255, 170, 90)));
                }
                ui.add_space(4.0);
                let n = d.drives.iter().filter(|(x, on)| *on && !reading.contains(&x.root)).count()
                    + d.stored.iter().filter(|(_, on)| *on).count()
                    + d.folders.iter().filter(|(_, on)| *on).count();
                ui.horizontal(|ui| {
                    let b = egui::Button::new(RichText::new(format!("▶ 고른 {n}곳 동시에 읽기")).strong().size(15.0).color(Color32::WHITE))
                        .fill(Color32::from_rgb(46, 120, 205))
                        .min_size(Vec2::new(0.0, 30.0));
                    if ui.add_enabled(n > 0, b).clicked() {
                        start = true;
                    }
                    if ui.add_enabled(!finding, egui::Button::new("🔄 다시 찾기")).on_hover_text("디스크를 새로 넣었거나 바꿨을 때").clicked() {
                        refind = true;
                    }
                });
            });
        if !open {
            self.discs.open = false;
        }
        if refind {
            self.discs_find(ctx);
        }
        if add {
            if let Some(dirs) = rfd::FileDialog::new().set_title("함께 읽을 폴더 (여러 개 고를 수 있음)").pick_folders() {
                for p in dirs {
                    if !self.discs.folders.iter().any(|(f, _)| *f == p) {
                        self.discs.folders.push((p, true));
                    }
                }
            }
        }
        if let Some(dir) = remove {
            match drives::remove_stored(&dir) {
                Ok(()) => {
                    self.discs.stored.retain(|(s, _)| s.dir != dir);
                    self.message = "디스크 복사본을 지웠습니다.".into();
                }
                Err(e) => self.message = format!("복사본을 지우지 못했습니다: {e}"),
            }
            self.discs.free = drives::free_bytes(&drives::store_dir());
        }
        if start {
            self.discs_start(ctx);
        }
    }

    fn discs_start(&mut self, ctx: &egui::Context) {
        let mut jobs = Vec::new();
        let copy = !self.discs.no_copy;
        for (d, on) in &self.discs.drives {
            if !*on || self.reading_now(&d.root) {
                continue;
            }
            let label = d.name();
            let copy_to = copy.then(|| {
                let dir = drives::store_dir().join(drives::store_name(&d.label, d.serial));
                drives::write_store_info(&dir, &label);
                dir
            });
            let kind = if d.kind == DriveKind::Optical { SourceKind::Optical } else { SourceKind::Removable };
            jobs.push(ScanJob { paths: vec![d.root.clone()], label, kind, copy_to, serial: Some(d.serial) });
        }
        for (s, on) in &self.discs.stored {
            if *on && !self.reading_now(&s.dir) {
                jobs.push(ScanJob { paths: vec![s.dir.clone()], label: format!("{} (복사본)", s.label), kind: SourceKind::Stored, copy_to: None, serial: None });
            }
        }
        let folders: Vec<PathBuf> = self.discs.folders.iter().filter(|(_, on)| *on).map(|(f, _)| f.clone()).collect();
        for f in &folders {
            let s = f.display().to_string();
            self.recent.retain(|r| r != &s);
            self.recent.insert(0, s);
            self.recent.truncate(10);
        }
        jobs.extend(ScanJob::for_paths(folders));
        let n = jobs.len();
        self.lib.scan_jobs(jobs, ctx.clone());
        self.discs.open = false;
        self.discs.folders.clear();
        self.message = format!("{n}곳을 동시에 읽는 중입니다. 목록 위에서 곳마다 진행을 봅니다.");
    }

    /// One row per disc or folder at the top of the list: progress while reading, then one
    /// summary line (▸ for the details).
    pub(super) fn sources_panel(&mut self, ui: &mut egui::Ui) {
        if self.lib.sources.is_empty() {
            return;
        }
        let running = self.lib.sources.iter().filter(|s| s.running()).count();
        let gone = self.lib.sources.iter().filter(|s| s.gone).count();
        let mut stop: Option<u64> = None;
        let mut toggle = false;
        egui::Frame::none()
            .fill(Color32::from_rgb(24, 30, 40))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(60, 80, 110)))
            .rounding(6.0)
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let studies: usize = self.lib.sources.iter().map(|s| s.studies.len()).sum();
                let images: usize = self.lib.sources.iter().map(|s| s.images).sum();
                if running == 0 && !self.discs.details && gone == 0 {
                    ui.horizontal(|ui| {
                        let n = self.lib.sources.len();
                        ui.label(RichText::new(format!("✔ {n}곳 읽음 · 검사 {studies}건 · 영상 {images}장")).small().color(Color32::from_rgb(150, 210, 160)));
                        if ui.small_button("▼").on_hover_text("디스크·폴더마다 자세히").clicked() {
                            toggle = true;
                        }
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    let head = if running > 0 { format!("읽는 중 {running}곳 (동시에)") } else { "읽은 곳".to_string() };
                    ui.label(RichText::new(head).strong().color(Color32::from_rgb(150, 200, 255)));
                    if running == 0 && ui.small_button("▲").on_hover_text("접기").clicked() {
                        toggle = true;
                    }
                });
                for s in self.lib.sources.iter().rev() {
                    ui.horizontal(|ui| {
                        let st = match (s.gone, s.state) {
                            (true, _) => "⚠",
                            (_, SourceState::Done) => "✔",
                            (_, SourceState::Stopped) => "⏹",
                            _ => s.kind.icon(),
                        };
                        ui.label(RichText::new(st).color(if s.gone { Color32::from_rgb(255, 150, 90) } else { Color32::WHITE }));
                        let w = (ui.available_width() - if s.running() { 28.0 } else { 0.0 }).max(40.0);
                        ui.allocate_ui_with_layout(Vec2::new(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&s.label).strong()).truncate())
                                .on_hover_text(format!("{} · {}\n{}", s.kind.name(), if s.copying { "PC에 복사하면서 읽음" } else { "바로 읽음" }, s.root.display()));
                        });
                        if s.running() && ui.small_button("✖").on_hover_text("이 디스크·폴더 읽기를 멈춥니다 (읽은 것은 남음)").clicked() {
                            stop = Some(s.id);
                        }
                    });
                    if s.running() {
                        let (frac, text) = match s.state {
                            SourceState::Listing => (0.0, format!("파일 찾는 중 {}", s.found)),
                            _ => (if s.total > 0 { s.done as f32 / s.total as f32 } else { 0.0 }, format!("{} / {}", s.done, s.total)),
                        };
                        ui.add(egui::ProgressBar::new(frac).text(text).desired_height(14.0).animate(s.state == SourceState::Listing));
                    }
                    let mut sub = format!("검사 {}건 · 영상 {}장", s.studies.len(), s.images);
                    if s.copied_bytes > 0 {
                        sub += &format!(" · 복사 {}", drives::size_text(s.copied_bytes));
                    }
                    if s.failed > 0 {
                        sub += &format!(" · 실패 {}", s.failed);
                    }
                    sub += &format!(" · {:.0}초", s.elapsed().as_secs_f32());
                    if s.state == SourceState::Stopped {
                        sub += " · 멈춤";
                    }
                    if s.gone {
                        sub = format!("디스크가 빠짐 — 검사 {}건을 목록에서 뺐음 (다시 넣고 읽으면 돌아옴)", s.removed);
                    }
                    ui.label(RichText::new(sub).small().color(if s.gone { Color32::from_rgb(255, 170, 110) } else { Color32::from_gray(165) }));
                }
            });
        ui.add_space(4.0);
        if toggle {
            self.discs.details = !self.discs.details;
        }
        if let Some(id) = stop {
            self.lib.stop_source(id);
            self.message = "읽기를 멈췄습니다. 그때까지 읽은 검사는 남습니다.".into();
        }
    }

    /// After a disc read without copying was taken out (its studies already off the list and
    /// the panes showing them emptied): drop every decoded image and thumbnail, since the next
    /// disc may have files at the same paths, and say what happened.
    pub(super) fn discs_guard(&mut self) -> bool {
        let Some(news) = self.lib.take_gone_news() else { return false };
        self.dec.clear();
        self.thumbs.clear();
        self.thumb_order.clear();
        self.message = news;
        true
    }
}
