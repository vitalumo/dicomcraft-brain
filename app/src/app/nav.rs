//! Left panel: the list of what is open.
//!
//! Two ways to look at it. "날짜·병원별" (the default) puts every study on one time line,
//! newest first, grouped by year, whatever patient ID each hospital gave: everything opened
//! together is read as one person's record. Hospitals get a colour each, and can be filtered,
//! as can the kind of study (CT, MR ...). "환자별" is the plain patient / study / series tree.
//! When the names, IDs or birth dates in the files differ, a warning says so.

use super::*;
use crate::library::{Series, Study};

#[derive(Default)]
pub(super) struct NavState {
    /// show the patient / study / series tree instead of the time line
    pub tree: bool,
    /// only this hospital (Some("") = studies without a hospital name)
    pub site: Option<String>,
    /// only studies containing this modality
    pub modality: Option<String>,
}

/// What a click in the list asks for.
enum Act {
    Show(SeriesRef),
    Kind(SeriesRef, MapKind),
    Compare(SeriesRef),
}

/// Colours that stay readable on the dark panel, one per hospital.
const SITE_COLORS: [(u8, u8, u8); 8] = [
    (110, 190, 255),
    (255, 185, 90),
    (140, 220, 140),
    (235, 140, 210),
    (240, 225, 110),
    (150, 160, 255),
    (110, 220, 210),
    (240, 130, 120),
];

fn site_color(i: usize) -> Color32 {
    let (r, g, b) = SITE_COLORS[i % SITE_COLORS.len()];
    Color32::from_rgb(r, g, b)
}

fn site_name(s: &str) -> &str {
    if s.is_empty() {
        "병원 정보 없음"
    } else {
        s
    }
}

/// Days since 1970-01-01 of a DICOM date (YYYYMMDD).
fn days(d: &str) -> Option<i64> {
    let d = d.trim();
    if d.len() != 8 || !d.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (y, m, dd): (i64, i64, i64) = (d[0..4].parse().ok()?, d[4..6].parse().ok()?, d[6..8].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&dd) {
        return None;
    }
    // civil-to-days (H. Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Time between two studies, e.g. "3주", "5개월", "2년 1개월".
fn gap_text(newer: &str, older: &str) -> Option<String> {
    let n = days(newer)? - days(older)?;
    if n <= 0 {
        return None;
    }
    Some(if n < 14 {
        format!("{n}일")
    } else if n < 61 {
        format!("{}주", n / 7)
    } else if n < 365 {
        format!("{}개월", (n as f64 / 30.44).round() as i64)
    } else {
        let months = (n as f64 / 30.44).round() as i64;
        let (y, m) = (months / 12, months % 12);
        if m == 0 {
            format!("{y}년")
        } else {
            format!("{y}년 {m}개월")
        }
    })
}

fn weekday(d: &str) -> &'static str {
    match days(d) {
        // 1970-01-01 was a Thursday
        Some(n) => ["목", "금", "토", "일", "월", "화", "수"][n.rem_euclid(7) as usize],
        None => "",
    }
}

impl ViewerApp {
    pub(super) fn series_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("환자 / 검사");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.selectable_label(self.nav.tree, "환자별").on_hover_text("환자 → 검사 → 시리즈 목록").clicked() {
                    self.nav.tree = true;
                }
                if ui
                    .selectable_label(!self.nav.tree, "날짜·병원별")
                    .on_hover_text("함께 연 모든 영상을 한 환자의 기록으로 보고, 검사를 날짜순(최근 위)으로 병원별 색으로 보여줍니다")
                    .clicked()
                {
                    self.nav.tree = false;
                }
            });
        });
        if self.lib.patients.is_empty() {
            ui.add_space(8.0);
            ui.label("열린 영상이 없습니다.");
        }
        if self.lib.has_demo() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("파일이나 폴더를 이 창으로 끌어다 놓거나\n위의 [폴더 열기]를 누르세요.\n탐색기에서 폴더·파일을 오른쪽 클릭 → [DICOM 뷰어로 열기]도 됩니다.\n아래는 연습용 예시 영상입니다.")
                    .color(Color32::from_rgb(170, 190, 210)),
            );
        }
        ui.separator();
        let mut act: Option<Act> = None;
        let mut want_thumbs: Vec<(String, ImgKey)> = Vec::new();
        if self.nav.tree || self.lib.has_demo() {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.nav_tree(ui, &mut act, &mut want_thumbs);
            });
        } else {
            self.nav_timeline(ui, &mut act, &mut want_thumbs);
        }
        match act {
            Some(Act::Show(r)) => {
                let a = self.active;
                self.assign(a, r);
            }
            Some(Act::Compare(r)) => self.nav_compare(r),
            Some(Act::Kind(r, k)) => {
                let uid = self.lib.series(r).map(|s| s.uid.clone());
                if let Some(s) = self.lib.series_mut(r) {
                    s.kind = k;
                }
                self.message = format!("시리즈 영상 종류를 '{}'(으)로 지정했습니다.", k.name());
                for vi in 0..self.views.len() {
                    if self.views[vi].series_uid.is_some() && self.views[vi].series_uid == uid {
                        self.assign(vi, r);
                    }
                }
            }
            None => {}
        }
        // thumbnails: build the ones whose image is ready, ask for the rest
        for (uid, key) in want_thumbs.into_iter().take(6) {
            match self.dec.get(&key, false) {
                Entry::Ready(img) => {
                    if let Some(f) = img.frames.get(img.frames.len() / 2) {
                        let (c, w) = img.window.unwrap_or_else(|| render::auto_window(f));
                        let ci = render::thumbnail(f, c, w, img.monochrome1, 96);
                        let tex = ui.ctx().load_texture(format!("thumb-{uid}"), ci, TextureOptions::LINEAR);
                        self.thumbs.insert(uid, tex);
                        if img.approx_bytes > 16 * 1024 * 1024 && !self.views.iter().any(|v|v.current().is_some_and(|k|k.0==key)) { self.dec.forget(&key); }
                    }
                }
                Entry::Failed(_) => {
                    let ci = ColorImage::new([8, 8], Color32::from_rgb(120, 40, 40));
                    let tex = ui.ctx().load_texture(format!("thumb-{uid}"), ci, TextureOptions::NEAREST);
                    self.thumbs.insert(uid, tex);
                }
                Entry::Loading => {}
            }
        }
    }

    /// Show a series in a second pane beside the one in use, to compare two dates.
    fn nav_compare(&mut self, r: SeriesRef) {
        if self.rows * self.cols < 2 {
            self.rows = 1;
            self.cols = 2;
        }
        let target = if self.active == 0 { 1 } else { 0 };
        self.assign(target, r);
        let n = self.views[target].stack.len();
        self.views[target].index = n / 2;
        let a = self.active;
        self.sync_from(a);
        if let (Some(st), Some(se)) = (self.lib.study(r), self.lib.series(r)) {
            self.message = format!("비교: {} {} 을(를) {}번 칸에 열었습니다.", fmt_date(&st.date), if se.desc.is_empty() { &se.modality } else { &se.desc }, target + 1);
        }
    }

    fn nav_tree(&self, ui: &mut egui::Ui, act: &mut Option<Act>, want: &mut Vec<(String, ImgKey)>) {
        for (pi, p) in self.lib.patients.iter().enumerate() {
            let head = format!(
                "{}  {}{}",
                if p.name.is_empty() { "(이름 없음)" } else { &p.name },
                p.id,
                if p.sex.is_empty() { String::new() } else { format!("  {}", p.sex) }
            );
            egui::CollapsingHeader::new(RichText::new(head).strong()).id_salt(("pat", pi)).default_open(true).show(ui, |ui| {
                for (si, s) in p.studies.iter().enumerate() {
                    let shead = format!(
                        "{}  {}{}",
                        fmt_date(&s.date),
                        if s.desc.is_empty() { "검사" } else { &s.desc },
                        if s.institution.is_empty() { String::new() } else { format!("  · {}", s.institution) }
                    );
                    egui::CollapsingHeader::new(shead).id_salt(("study", pi, si)).default_open(true).show(ui, |ui| {
                        for (ri, r) in s.series.iter().enumerate() {
                            self.series_card(ui, r, SeriesRef { patient: pi, study: si, series: ri }, act, want);
                        }
                    });
                }
            });
        }
    }

    fn nav_timeline(&mut self, ui: &mut egui::Ui, act: &mut Option<Act>, want: &mut Vec<(String, ImgKey)>) {
        let line = self.lib.timeline();
        let sites = self.lib.institutions();
        let study = |&(pi, si): &(usize, usize)| -> &Study { &self.lib.patients[pi].studies[si] };

        // --- who: everything is read as one person; say so when the files disagree
        let mut ids: Vec<(String, String, String)> = Vec::new();
        for p in &self.lib.patients {
            let k = (p.name.clone(), p.id.clone(), p.birth.clone());
            if !ids.contains(&k) {
                ids.push(k);
            }
        }
        if let Some(p) = self.lib.patients.first() {
            let mut head = if p.name.is_empty() { "(이름 없음)".to_string() } else { p.name.clone() };
            if !p.sex.is_empty() {
                head += &format!("  {}", p.sex);
            }
            if !p.birth.is_empty() {
                head += &format!("  {}", fmt_date(&p.birth));
            }
            ui.label(RichText::new(head).strong().size(15.0));
        }
        if ids.len() > 1 {
            let mut births: Vec<&str> = ids.iter().map(|k| k.2.as_str()).filter(|b| !b.is_empty()).collect();
            births.dedup();
            let names: std::collections::BTreeSet<&str> = ids.iter().map(|k| k.0.as_str()).filter(|n| !n.is_empty()).collect();
            let serious = births.len() > 1 || names.len() > 1;
            let (fill, txt) = if serious {
                (Color32::from_rgb(120, 30, 30), "환자 이름 또는 생년월일이 서로 다른 자료가 섞여 있습니다. 같은 사람의 영상인지 꼭 확인하세요.")
            } else {
                (Color32::from_rgb(90, 70, 20), "병원마다 등록번호가 달라 환자 번호가 여러 개입니다. 함께 연 영상을 한 환자 자료로 보고 같이 보여줍니다.")
            };
            let list: Vec<String> = ids
                .iter()
                .map(|(n, i, b)| format!("{}  {}  {}", if n.is_empty() { "(이름 없음)" } else { n }, if i.is_empty() { "-" } else { i }, fmt_date(b)))
                .collect();
            egui::Frame::none().fill(fill).rounding(4.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("⚠ {txt}")).color(Color32::WHITE).small());
            })
            .response
            .on_hover_text(format!("파일에 적힌 환자 정보 (이름 · 번호 · 생년월일):\n{}", list.join("\n")));
        }

        // --- summary and filters
        let dates: Vec<&str> = line.iter().map(|k| study(k).date.as_str()).filter(|d| !d.is_empty()).collect();
        let span = match (dates.last(), dates.first()) {
            (Some(a), Some(b)) if a != b => format!(" · {} ~ {}", fmt_date(a), fmt_date(b)),
            (Some(a), _) => format!(" · {}", fmt_date(a)),
            _ => String::new(),
        };
        let named = sites.iter().filter(|s| !s.is_empty()).count();
        ui.label(RichText::new(format!("검사 {}건{span} · 병원 {}곳", line.len(), named.max(if sites.is_empty() { 0 } else { 1 }))).small().weak());

        let mut mods: Vec<String> = Vec::new();
        for k in &line {
            for m in Library::study_modalities(study(k)) {
                if !mods.contains(&m) {
                    mods.push(m);
                }
            }
        }
        mods.sort();
        let count_site = |s: &str| line.iter().filter(|k| study(k).institution == s).count();
        let mut site = self.nav.site.clone();
        let mut modality = self.nav.modality.clone();
        ui.horizontal_wrapped(|ui| {
            if sites.len() > 1 {
                egui::ComboBox::from_id_salt("nav-site")
                    .width(130.0)
                    .selected_text(match &site {
                        None => "병원: 전체".to_string(),
                        Some(s) => site_name(s).to_string(),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut site, None, format!("전체 ({})", line.len()));
                        for (i, s) in sites.iter().enumerate() {
                            let t = RichText::new(format!("● {} ({})", site_name(s), count_site(s))).color(site_color(i));
                            ui.selectable_value(&mut site, Some(s.clone()), t);
                        }
                    });
            }
            if mods.len() > 1 {
                egui::ComboBox::from_id_salt("nav-mod")
                    .width(80.0)
                    .selected_text(modality.clone().unwrap_or_else(|| "종류: 전체".into()))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut modality, None, "전체");
                        for m in &mods {
                            ui.selectable_value(&mut modality, Some(m.clone()), m);
                        }
                    });
            }
        });
        // a filter left over from files that were closed
        if site.as_ref().is_some_and(|s| !sites.contains(s)) {
            site = None;
        }
        if modality.as_ref().is_some_and(|m| !mods.contains(m)) {
            modality = None;
        }
        ui.separator();

        let active_uid = self.views[self.active].series_uid.clone();
        let newest = line.first().copied();
        let shown: Vec<(usize, usize)> = line
            .iter()
            .copied()
            .filter(|k| site.as_ref().map_or(true, |s| &study(k).institution == s))
            .filter(|k| modality.as_ref().map_or(true, |m| Library::study_modalities(study(k)).contains(m)))
            .collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut year = String::new();
            let mut prev: Option<&Study> = None;
            for k in &shown {
                let (pi, si) = *k;
                let s = study(k);
                let y = s.date.get(0..4).unwrap_or("").to_string();
                if y != year {
                    year = y;
                    ui.add_space(4.0);
                    ui.label(RichText::new(if year.is_empty() { "날짜 없음".to_string() } else { format!("{year}년") }).strong().color(Color32::from_gray(200)));
                } else if let Some(gap) = prev.and_then(|p| gap_text(&p.date, &s.date)) {
                    ui.label(RichText::new(format!("   ↕ {gap}")).small().color(Color32::from_gray(120)));
                }
                prev = Some(s);
                let ci = sites.iter().position(|x| x == &s.institution).unwrap_or(0);
                let col = site_color(ci);
                let mods = Library::study_modalities(s);
                let mut job = egui::text::LayoutJob::default();
                let font = FontId::proportional(13.0);
                let small = FontId::proportional(11.5);
                let fmt = |f: &FontId, c: Color32| egui::TextFormat { font_id: f.clone(), color: c, ..Default::default() };
                let date = if s.date.len() == 8 { format!("{} ({})", fmt_date(&s.date), weekday(&s.date)) } else { fmt_date(&s.date) };
                job.append(&date, 0.0, fmt(&font, Color32::from_gray(235)));
                job.append(&format!("  {}", mods.join("·")), 0.0, fmt(&font, Color32::from_rgb(160, 200, 255)));
                job.append(&format!("\n● {}", site_name(&s.institution)), 0.0, fmt(&small, col));
                if !s.desc.is_empty() {
                    job.append(&format!("  {}", s.desc), 0.0, fmt(&small, Color32::from_gray(185)));
                }
                job.append(&format!("  ({})", s.series.len()), 0.0, fmt(&small, Color32::from_gray(140)));
                let has_active = s.series.iter().any(|r| active_uid.as_deref() == Some(r.uid.as_str()));
                let open_default = has_active || Some(*k) == newest;
                let p = &self.lib.patients[pi];
                let tip = format!(
                    "{} {}\n환자: {} {}\n폴더: {}",
                    fmt_date(&s.date),
                    fmt_time(&s.time),
                    if p.name.is_empty() { "(이름 없음)" } else { &p.name },
                    p.id,
                    s.folder
                );
                egui::Frame::none()
                    .stroke(Stroke::new(if has_active { 1.5_f32 } else { 1.0 }, if has_active { col } else { col.gamma_multiply(0.45) }))
                    .rounding(4.0)
                    .inner_margin(egui::Margin { left: 4.0, right: 2.0, top: 2.0, bottom: 2.0 })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let h = egui::CollapsingHeader::new(job).id_salt(("tl-study", &s.uid)).default_open(open_default).show(ui, |ui| {
                            for (ri, r) in s.series.iter().enumerate() {
                                self.series_card(ui, r, SeriesRef { patient: pi, study: si, series: ri }, act, want);
                            }
                        });
                        h.header_response.on_hover_text(tip);
                    });
                ui.add_space(2.0);
            }
            if shown.is_empty() && !line.is_empty() {
                ui.label(RichText::new("고른 조건에 맞는 검사가 없습니다.").weak());
            }
        });
        self.nav.site = site;
        self.nav.modality = modality;
    }

    /// One series in the list: thumbnail, number, description, image count.
    fn series_card(&self, ui: &mut egui::Ui, r: &Series, this: SeriesRef, act: &mut Option<Act>, want: &mut Vec<(String, ImgKey)>) {
        let analysis_on = self.analysis();
        let sel = self.views[self.active].series_uid.as_deref() == Some(r.uid.as_str());
        // series that open as a colour map (PDFF, R2*, T2*) stand out in light orange
        let is_map = analysis_on && r.kind.is_map();
        let (fill, text, sub) = match (is_map, sel) {
            (true, false) => (Color32::from_rgb(255, 214, 168), Color32::from_rgb(45, 30, 15), Color32::from_rgb(110, 70, 30)),
            (true, true) => (Color32::from_rgb(244, 168, 92), Color32::from_rgb(30, 18, 5), Color32::from_rgb(80, 45, 10)),
            (false, true) => (Color32::from_rgb(38, 70, 110), Color32::from_gray(235), Color32::from_gray(170)),
            (false, false) => (Color32::from_rgb(36, 40, 47), Color32::from_gray(220), Color32::from_gray(150)),
        };
        let frame = egui::Frame::none()
            .fill(fill)
            .stroke(if sel { Stroke::new(2.0_f32, Color32::from_rgb(70, 150, 240)) } else { Stroke::NONE })
            .rounding(4.0)
            .inner_margin(4.0);
        let resp = frame
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let size = Vec2::splat(56.0);
                    if let Some(t) = self.thumbs.get(&r.uid) {
                        let ts = t.size_vec2();
                        let s = (56.0 / ts.x.max(ts.y)).min(1.0);
                        ui.add_sized(size, egui::Image::new((t.id(), ts * s)));
                    } else {
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, Color32::from_rgb(20, 22, 26));
                        if let Some(mid) = r.items.get(r.items.len() / 2) {
                            let large = mid.geoms.first().is_some_and(|g| u64::from(g.rows)*u64::from(g.cols)>4_000_000);
                            if self.ribbon_tab == RibbonTab::CtaV2 && large {
                                ui.painter().text(rect.center(),Align2::CENTER_CENTER,"HD",FontId::proportional(14.0),Color32::GRAY);
                            } else {
                                want.push((r.uid.clone(), mid.key.clone()));
                            }
                        }
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}{}", r.number.map(|n| format!("Se {n} ")).unwrap_or_default(), r.modality)).strong().color(text));
                            if is_map {
                                let badge = egui::Frame::none().fill(Color32::from_rgb(214, 96, 20)).rounding(3.0).inner_margin(egui::Margin::symmetric(4.0, 0.0));
                                badge.show(ui, |ui| {
                                    ui.label(RichText::new(format!("컬러 {}", r.kind.value_label())).small().strong().color(Color32::WHITE));
                                });
                            }
                        });
                        if !r.desc.is_empty() {
                            ui.label(RichText::new(&r.desc).small().color(text));
                        }
                        ui.label(RichText::new(format!("{}장", r.image_count())).small().color(sub));
                    });
                });
            })
            .response;
        let resp = ui.interact(resp.rect, egui::Id::new(("series", this.patient, this.study, this.series)), Sense::click());
        if resp.clicked() {
            *act = Some(Act::Show(this));
        }
        let tip = format!(
            "{}\n영상 종류: {} (판별 근거: {}){}\n오른쪽 클릭: 옆 칸에 열어 비교 · 영상 종류 직접 지정",
            if is_map { "누르면 선택된 화면 칸에 컬러 맵으로 표시합니다 (정량 분석 패널이 함께 열림)" } else { "누르면 선택된 화면 칸에 표시합니다" },
            r.kind.name(),
            r.kind_reason,
            if r.kind != r.kind_auto { " · 직접 지정함" } else { "" }
        );
        resp.clone().context_menu(|ui| {
            if ui.button("⊟ 옆 칸에 열기 (다른 날짜와 비교)").clicked() {
                *act = Some(Act::Compare(this));
                ui.close_menu();
            }
            ui.separator();
            ui.label(RichText::new("영상 종류 지정").strong());
            ui.label(RichText::new(format!("자동 판별: {} ({})", r.kind_auto.name(), r.kind_reason)).small().weak());
            for k in quant::ALL_KINDS {
                if ui.radio(r.kind == *k, k.name()).clicked() {
                    *act = Some(Act::Kind(this, *k));
                    ui.close_menu();
                }
            }
            if r.kind != r.kind_auto && ui.button("자동 판별로 되돌리기").clicked() {
                *act = Some(Act::Kind(this, r.kind_auto));
                ui.close_menu();
            }
        });
        resp.on_hover_text(tip);
        ui.add_space(3.0);
    }

    /// Paths handed over by copies started from Explorer, and the file to show first.
    pub(super) fn nav_take_inbox(&mut self, ctx: &egui::Context) {
        let Some(ib) = &self.inbox else { return };
        let reqs = ib.take();
        if reqs.is_empty() {
            return;
        }
        let mut paths = Vec::new();
        for r in reqs {
            paths.extend(r.paths);
            if r.focus.is_some() {
                self.focus_file = r.focus;
            }
        }
        if self.lib.has_demo() {
            self.lib.remove_demo();
        }
        let n = paths.len();
        self.open_paths(paths, ctx);
        self.nav.tree = false;
        self.message = format!("탐색기에서 {n}개 경로를 더 열었습니다. 함께 연 영상은 한 환자 자료로 날짜·병원별로 보여줍니다.");
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Once the clicked file has been read, show its series at that image.
    pub(super) fn nav_focus_step(&mut self) {
        let Some(f) = self.focus_file.clone() else { return };
        let key = ImgKey::File(f);
        let hit = self.lib.all_series().into_iter().find(|r| self.lib.series(*r).is_some_and(|s| s.items.iter().any(|it| it.key == key)));
        match hit {
            Some(r) => {
                let a = self.active;
                self.assign(a, r);
                if let Some(i) = self.views[a].stack.iter().position(|k| k.0 == key) {
                    self.views[a].index = i;
                }
                self.sync_from(a);
                if self.lib.scanning == 0 {
                    self.focus_file = None;
                }
            }
            None if self.lib.scanning == 0 => self.focus_file = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_and_weekdays() {
        assert_eq!(days("19700101"), Some(0));
        assert_eq!(days("20000301"), Some(11_017));
        assert_eq!(days("2024"), None);
        assert_eq!(gap_text("20261204", "20261201").as_deref(), Some("3일"));
        assert_eq!(gap_text("20261204", "20261023").as_deref(), Some("6주"));
        assert_eq!(gap_text("20261204", "20260604").as_deref(), Some("6개월"));
        assert_eq!(gap_text("20261204", "20241104").as_deref(), Some("2년 1개월"));
        assert_eq!(gap_text("20261204", "20261204"), None);
        assert_eq!(weekday("20261204"), "금");
        assert_eq!(weekday("20261209"), "수");
    }
}
