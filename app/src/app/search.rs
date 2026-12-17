//! Searching every opened study — from several CDs, DVDs and folders at once — by kind of
//! examination (MRI, CT, X-ray, 초음파, EKG …), part of the body (흉부, 뇌, 척추 …) or any word
//! (hospital, date, description, patient, disc); the rules are in `study_search`.
//!
//! - The search box and keyword buttons sit at the top of the list and of the time line (one
//!   search for both; Ctrl+F puts the cursor in it). Each button shows how many studies it finds.
//! - While a search is on, the list and the time line show only the studies found, with the
//!   matching series marked in yellow; a yellow bar above the images says which result is on
//!   screen.
//! - ◀ ▶ (Shift+F3 / F3) go through the results in time order, opening each result's first
//!   matching series in the pane in use (on the time line: scrolling to it). [⊞ 나란히] opens
//!   up to four results at once in a 2×2 layout, oldest top left.

use super::nav::{date_long, site_name};
use super::*;
use crate::study_search::{self, Group, Query, KEYWORDS};

pub(super) type Hits = Arc<HashMap<String, Vec<usize>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SearchAct {
    /// one result back in time
    Prev,
    /// one result forward in time
    Next,
    /// the most recent result
    Newest,
    /// (time line) show the current result in the image panes
    Open,
    /// up to four results side by side
    SideBySide,
    Clear,
    Timeline,
}

/// What the search bar shows besides the query.
pub(super) struct BarInfo {
    /// studies each keyword finds
    pub counts: Vec<usize>,
    pub n_hits: usize,
    pub n_all: usize,
    /// position of the result on screen (0-based), if one is
    pub current: Option<usize>,
}

const KIND_ON: Color32 = Color32::from_rgb(46, 120, 205);
const PART_ON: Color32 = Color32::from_rgb(34, 135, 86);
pub(super) const HIT: Color32 = Color32::from_rgb(255, 205, 70);

/// One keyword button: pressed, or how many studies it would find.
fn chip(ui: &mut egui::Ui, k: usize, on: bool, count: usize, big: bool) -> bool {
    let kw = &KEYWORDS[k];
    let fill = match (on, kw.group) {
        (true, Group::Kind) => KIND_ON,
        (true, Group::Part) => PART_ON,
        (false, _) => Color32::from_rgb(42, 47, 56),
    };
    let text = format!("{} {}", kw.label, count);
    let rt = RichText::new(text).size(if big { 13.5 } else { 12.0 }).color(if on { Color32::WHITE } else { Color32::from_gray(225) });
    let b = egui::Button::new(if on { rt.strong() } else { rt })
        .fill(fill)
        .rounding(10.0)
        .stroke(Stroke::new(1.0_f32, if on { Color32::from_white_alpha(170) } else { Color32::from_gray(75) }));
    ui.add_enabled(on || count > 0, b)
        .on_hover_text(format!("{}\n열린 검사 중 {count}건 · 누르면 켜고 끕니다 (같은 줄은 '또는', 줄끼리는 '그리고')", kw.tip))
        .on_disabled_hover_text(format!("{}\n열린 검사 중에는 없습니다", kw.tip))
        .clicked()
}

/// The search box, the keyword buttons and the results row. `wide`: the time line's version
/// (one line of buttons, longer labels); else the list's (buttons that find something only).
pub(super) fn search_bar(ui: &mut egui::Ui, q: &mut Query, focus: &mut bool, info: &BarInfo, wide: bool) -> Option<SearchAct> {
    let mut act = None;
    let chips = |ui: &mut egui::Ui, q: &mut Query, group: Group| {
        for k in (0..KEYWORDS.len()).filter(|&k| KEYWORDS[k].group == group) {
            let on = q.has(k);
            let n = info.counts.get(k).copied().unwrap_or(0);
            if !wide && !on && n == 0 {
                continue;
            }
            if chip(ui, k, on, n, wide) {
                q.toggle(k);
            }
        }
    };
    let search_box = |ui: &mut egui::Ui, q: &mut Query, w: f32, focus: &mut bool| -> bool {
        let te = egui::TextEdit::singleline(&mut q.text).hint_text("🔍 검색: MRI, CT, x-ray, EKG, chest, 병원, 2023 …").desired_width(w);
        let r = ui.add(te).on_hover_text(
            "검사 종류(MRI, CT, x-ray, 초음파, EKG …), 부위(chest·흉부, brain·뇌, spine·척추 …), 병원 이름, 날짜(2023, 2023-05), 검사 설명, 디스크 이름으로 찾습니다.\n한글·영어 모두 됩니다 (엠알, 엑스레이, 심전도, 흉부ct …). 띄어 쓴 낱말은 모두 맞아야 합니다.\nEnter: 가장 최근 결과로 · F3 / Shift+F3: 다음 / 이전 결과 · Ctrl+F: 여기로",
        );
        if std::mem::take(focus) {
            r.request_focus();
        }
        r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !q.is_empty()
    };
    let clear = |ui: &mut egui::Ui, q: &Query| ui.add_enabled(!q.is_empty(), egui::Button::new("✖")).on_hover_text("검색을 지우고 모든 검사를 봅니다").clicked();
    if wide {
        ui.horizontal_wrapped(|ui| {
            if search_box(ui, q, 290.0, focus) {
                act = Some(SearchAct::Newest);
            }
            if clear(ui, q) {
                act = Some(SearchAct::Clear);
            }
            ui.add_space(8.0);
            ui.label(RichText::new("종류").small().color(Color32::from_gray(160)));
            chips(ui, q, Group::Kind);
            ui.add_space(6.0);
            ui.label(RichText::new("부위").small().color(Color32::from_gray(160)));
            chips(ui, q, Group::Part);
        });
    } else {
        // the box takes what the ✖ leaves (a box sized from the panel would widen the panel)
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if clear(ui, q) {
                    act = Some(SearchAct::Clear);
                }
                if search_box(ui, q, ui.available_width(), focus) {
                    act = Some(SearchAct::Newest);
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
            chips(ui, q, Group::Kind);
            chips(ui, q, Group::Part);
        });
    }
    // what the typed words were taken for
    let toks = study_search::tokens(&q.text);
    if !toks.is_empty() {
        let said: Vec<String> = toks
            .iter()
            .map(|(t, ks)| {
                if ks.is_empty() {
                    format!("\"{t}\" 글자")
                } else {
                    format!("{t} → {}", ks.iter().map(|k| KEYWORDS[*k].label).collect::<Vec<_>>().join("+"))
                }
            })
            .collect();
        ui.label(RichText::new(format!("알아들은 말: {}", said.join(" · "))).small().color(Color32::from_gray(150)));
    }
    if !q.is_empty() {
        ui.horizontal_wrapped(|ui| {
            if info.n_hits == 0 {
                ui.label(RichText::new(format!("맞는 검사가 없습니다 (전체 {}건)", info.n_all)).strong().color(Color32::from_rgb(255, 150, 90)));
                return;
            }
            ui.label(RichText::new(format!("🔎 {}건", info.n_hits)).strong().color(HIT));
            ui.label(RichText::new(format!("/ 전체 {}건", info.n_all)).color(Color32::from_gray(170)));
            let (prev, next) = if wide { ("◀ 이전 (과거)", "다음 (최근) ▶") } else { ("◀", "▶") };
            if ui.button(prev).on_hover_text("결과에서 한 검사 앞 (더 오래된 쪽) · Shift+F3").clicked() {
                act = Some(SearchAct::Prev);
            }
            let pos = info.current.map(|c| format!("{}/{}", c + 1, info.n_hits)).unwrap_or_else(|| format!("-/{}", info.n_hits));
            ui.label(RichText::new(pos).monospace());
            if ui.button(next).on_hover_text("결과에서 한 검사 뒤 (더 최근 쪽) · F3").clicked() {
                act = Some(SearchAct::Next);
            }
            if ui.button(if wide { "⊞ 4건 나란히" } else { "⊞" }).on_hover_text("결과를 최대 4건까지 한 화면(2×2)에 나란히 엽니다. 왼쪽 위가 가장 오래된 검사").clicked() {
                act = Some(SearchAct::SideBySide);
            }
            if wide {
                let b = egui::Button::new(RichText::new("▶ 영상으로 보기").strong().color(Color32::BLACK)).fill(HIT);
                if ui.add(b).on_hover_text("지금 고른 결과(없으면 가장 최근 결과)를 영상으로 엽니다. 이어서 F3 / Shift+F3로 결과만 넘겨 봅니다").clicked() {
                    act = Some(SearchAct::Open);
                }
            }
        });
    }
    act
}

impl ViewerApp {
    /// Study UID → its matching series, while a search is on. Kept until the query or the list
    /// changes (while discs are still being read, at most three times a second).
    pub(super) fn search_hits(&mut self) -> Option<Hits> {
        if self.nav.query.is_empty() {
            return None;
        }
        let gen = self.lib.generation;
        if let Some((q, g, when, h)) = &self.nav.hits {
            let fresh = *g == gen || (self.lib.scanning > 0 && when.elapsed() < std::time::Duration::from_millis(300));
            if *q == self.nav.query && fresh {
                return Some(h.clone());
            }
        }
        let new_query = self.nav.hits.as_ref().map_or(true, |(q, ..)| *q != self.nav.query);
        let mut m = HashMap::new();
        for p in &self.lib.patients {
            for s in &p.studies {
                let v = study_search::matching_series(&self.nav.query, p, s);
                if !v.is_empty() {
                    m.insert(s.uid.clone(), v);
                }
            }
        }
        let h = Arc::new(m);
        self.nav.hits = Some((self.nav.query.clone(), gen, std::time::Instant::now(), h.clone()));
        if new_query {
            self.nav.expand_hits = true;
        }
        Some(h)
    }

    /// How many studies each keyword finds (for the buttons).
    pub(super) fn search_counts(&mut self) -> Vec<usize> {
        let gen = self.lib.generation;
        if let Some((g, when, c)) = &self.nav.kw_counts {
            if *g == gen || (self.lib.scanning > 0 && when.elapsed() < std::time::Duration::from_millis(700)) {
                return c.clone();
            }
        }
        let c: Vec<usize> = (0..KEYWORDS.len())
            .map(|k| self.lib.patients.iter().flat_map(|p| &p.studies).filter(|s| study_search::keyword_hits(k, s).contains(&true)).count())
            .collect();
        self.nav.kw_counts = Some((gen, std::time::Instant::now(), c.clone()));
        c
    }

    /// The studies found, in time order (oldest first, undated last) — the order of the time
    /// line; the hospital filter applies too.
    pub(super) fn search_results(&mut self) -> Vec<(usize, usize)> {
        let Some(h) = self.search_hits() else { return vec![] };
        let site = self.nav.site.clone();
        let study = |k: &(usize, usize)| &self.lib.patients[k.0].studies[k.1];
        let (mut v, undated): (Vec<_>, Vec<_>) = self
            .lib
            .timeline()
            .into_iter()
            .filter(|k| h.contains_key(&study(k).uid) && site.as_ref().map_or(true, |x| &study(k).institution == x))
            .partition(|k| !study(k).date.trim().is_empty());
        v.reverse();
        v.extend(undated);
        v
    }

    /// Which result is on screen: the one picked on the time line, else the study of the pane
    /// in use.
    pub(super) fn search_current(&self, res: &[(usize, usize)]) -> Option<usize> {
        let study = |k: &(usize, usize)| &self.lib.patients[k.0].studies[k.1];
        if self.nav.timeline {
            if let Some(u) = &self.nav.tl_focus {
                return res.iter().position(|k| &study(k).uid == u);
            }
        }
        let uid = self.views[self.active].series_uid.as_ref()?;
        res.iter().position(|k| study(k).series.iter().any(|s| &s.uid == uid))
    }

    /// Bar info for the list or the time line.
    pub(super) fn search_info(&mut self) -> BarInfo {
        let counts = self.search_counts();
        let res = self.search_results();
        let n_all = self.lib.patients.iter().map(|p| p.studies.len()).sum();
        BarInfo { counts, n_hits: res.len(), n_all, current: self.search_current(&res) }
    }

    pub(super) fn search_apply(&mut self, act: SearchAct) {
        match act {
            SearchAct::Clear => {
                self.nav.query.clear();
                self.nav.tl_focus = None;
                self.message = "검색을 지웠습니다. 모든 검사를 봅니다.".into();
            }
            SearchAct::Timeline => self.nav_set_timeline(true),
            SearchAct::SideBySide => self.search_side_by_side(),
            SearchAct::Prev | SearchAct::Next | SearchAct::Newest | SearchAct::Open => {
                let res = self.search_results();
                if res.is_empty() {
                    self.message = format!("'{}'에 맞는 검사가 없습니다.", self.nav.query.summary());
                    return;
                }
                let newest = res.iter().rposition(|k| !self.lib.patients[k.0].studies[k.1].date.trim().is_empty()).unwrap_or(res.len() - 1);
                let cur = self.search_current(&res);
                let i = match (act, cur) {
                    (SearchAct::Newest, _) | (_, None) => newest,
                    (SearchAct::Next, Some(c)) => {
                        if c + 1 >= res.len() {
                            self.message = format!("마지막(가장 최근) 결과입니다 ({}/{}).", c + 1, res.len());
                            return;
                        }
                        c + 1
                    }
                    (SearchAct::Prev, Some(c)) => {
                        if c == 0 {
                            self.message = format!("첫(가장 오래된) 결과입니다 (1/{}).", res.len());
                            return;
                        }
                        c - 1
                    }
                    (_, Some(c)) => c,
                };
                if act == SearchAct::Open {
                    self.nav.timeline = false;
                }
                self.search_go(&res, i);
            }
        }
    }

    /// The search rested for a moment (no typing, a button pressed): if the image on screen is
    /// not one of the results, open the newest result, so a search shows its answer at once.
    /// (On the time line the cards are already filtered: nothing to open.)
    pub(super) fn search_auto_open(&mut self, ctx: &egui::Context) {
        let Some(t) = self.nav.query_changed else { return };
        let wait = std::time::Duration::from_millis(600);
        if t.elapsed() < wait {
            ctx.request_repaint_after(wait - t.elapsed());
            return;
        }
        self.nav.query_changed = None;
        if self.nav.timeline || self.nav.query.is_empty() {
            return;
        }
        let res = self.search_results();
        if res.is_empty() && self.lib.scanning > 0 {
            // discs still being read: the answer may come in a moment
            self.nav.query_changed = Some(std::time::Instant::now());
        } else if !res.is_empty() && self.search_current(&res).is_none() {
            self.search_apply(SearchAct::Newest);
        }
    }

    /// Show result `i`: on the time line scroll to it, else open its first matching series in
    /// the pane in use.
    fn search_go(&mut self, res: &[(usize, usize)], i: usize) {
        let k = res[i];
        let first = self.nav.hits.as_ref().and_then(|(.., h)| h.get(&self.lib.patients[k.0].studies[k.1].uid).and_then(|v| v.first().copied())).unwrap_or(0);
        let st = &self.lib.patients[k.0].studies[k.1];
        let uid = st.uid.clone();
        let what = format!("{} · {} · {}", date_long(&st.date), site_name(&st.institution), if st.desc.is_empty() { "(검사 이름 없음)" } else { &st.desc });
        if self.nav.timeline {
            self.nav.tl_focus = Some(uid);
            self.nav.tl_scroll = true;
            self.message = format!("검색 결과 {}/{}: {what}", i + 1, res.len());
        } else {
            let a = self.active;
            self.assign(a, SeriesRef { patient: k.0, study: k.1, series: first });
            self.nav.reveal = Some(uid);
            self.message = format!("검색 결과 {}/{}: {what}  (F3 다음 · Shift+F3 이전)", i + 1, res.len());
        }
    }

    /// Up to four results at once, ending at the one on screen (else the newest): 1×2 or 2×2,
    /// oldest top left, the pane in use on the newest.
    fn search_side_by_side(&mut self) {
        let res = self.search_results();
        if res.is_empty() {
            self.message = format!("'{}'에 맞는 검사가 없습니다.", self.nav.query.summary());
            return;
        }
        let newest = res.iter().rposition(|k| !self.lib.patients[k.0].studies[k.1].date.trim().is_empty()).unwrap_or(res.len() - 1);
        let cur = self.search_current(&res).unwrap_or(newest);
        let start = (cur + 1).saturating_sub(4);
        let pick: Vec<(usize, usize)> = res[start..=cur].to_vec();
        let (r, c) = match pick.len() {
            1 => (1, 1),
            2 => (1, 2),
            _ => (2, 2),
        };
        self.nav.timeline = false;
        self.set_layout(r, c);
        for (vi, k) in pick.iter().enumerate() {
            let uid = self.lib.patients[k.0].studies[k.1].uid.clone();
            let first = self.nav.hits.as_ref().and_then(|(.., h)| h.get(&uid).and_then(|v| v.first().copied())).unwrap_or(0);
            self.assign(vi, SeriesRef { patient: k.0, study: k.1, series: first });
        }
        self.active = pick.len() - 1;
        let k = pick[pick.len() - 1];
        self.nav.reveal = Some(self.lib.patients[k.0].studies[k.1].uid.clone());
        self.message = format!(
            "검색 결과 {}–{} / {}건을 한 화면에 나란히 열었습니다 (왼쪽 위가 가장 오래된 검사, 파란 테두리가 가장 최근).",
            start + 1,
            cur + 1,
            res.len()
        );
    }

    /// Yellow bar above the image panes while a search is on: the query, which result is on
    /// screen, and the buttons to go on.
    pub(super) fn search_result_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let res = self.search_results();
        let cur = self.search_current(&res);
        let mut act = None;
        ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(46, 40, 16));
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, HIT.gamma_multiply(0.6)));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(8.0, 3.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(format!("🔍 {}", self.nav.query.summary())).strong().color(HIT));
                if res.is_empty() {
                    ui.label(RichText::new("맞는 검사가 없습니다").color(Color32::from_rgb(255, 150, 90)));
                } else {
                    let pos = cur.map(|c| (c + 1).to_string()).unwrap_or_else(|| "-".into());
                    ui.label(RichText::new(format!("결과 {pos}/{}", res.len())).strong().color(Color32::WHITE));
                    if let Some(c) = cur {
                        let st = &self.lib.patients[res[c].0].studies[res[c].1];
                        ui.label(RichText::new(format!("{} · {}", date_long(&st.date), site_name(&st.institution))).color(Color32::from_gray(220)));
                    } else {
                        ui.label(RichText::new("(지금 화면은 결과가 아님)").small().color(Color32::from_gray(170)));
                    }
                    if ui.button("◀ 이전 (과거)").on_hover_text("Shift+F3").clicked() {
                        act = Some(SearchAct::Prev);
                    }
                    if ui.button("다음 (최근) ▶").on_hover_text("F3").clicked() {
                        act = Some(SearchAct::Next);
                    }
                    if ui.button("⊞ 4건 나란히").on_hover_text("지금 결과와 그 앞의 결과를 최대 4건까지 2×2로 나란히 엽니다").clicked() {
                        act = Some(SearchAct::SideBySide);
                    }
                    if ui.button("📅 타임라인").on_hover_text("결과만 타임라인으로 봅니다 (Ctrl+T)").clicked() {
                        act = Some(SearchAct::Timeline);
                    }
                }
                if ui.button("✖ 검색 끄기").clicked() {
                    act = Some(SearchAct::Clear);
                }
            });
        });
        if let Some(a) = act {
            self.search_apply(a);
        }
    }
}
