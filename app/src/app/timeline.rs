//! Time line of every study in the image area: [📅 타임라인] in the list header, on the ribbon
//! (홈 › 목록) or Ctrl+T.
//!
//! Oldest study on the left, newest on the right (it opens scrolled to the newest). One lane per
//! hospital on its own background colour (the same colours as the list); one column per study
//! date, so studies of the same day line up across lanes. The space between two columns grows a
//! little with the time between them, and that time is written on the date axis. Each study is a
//! card: date, weekday, kinds of image, description, one thumbnail per series. A click on a
//! thumbnail shows that series, a click elsewhere on the card the study's first series, in the
//! pane in use; the time line closes and the list opens at that study. Right-click: show beside
//! the pane in use (compare). Esc or [◀ 영상으로 돌아가기] closes it. The list's filters apply.

use super::nav::{date_long, days, gap_text, shade, site_name, site_pal};
use super::*;
use crate::library::Study;

const LABEL_W: f32 = 158.0;
const AXIS_H: f32 = 60.0;
const CARD_W: f32 = 232.0;
const THUMB: f32 = 50.0;
const THUMB_GAP: f32 = 5.0;
/// one row of thumbnails, so the whole time line usually fits in height; the last one says
/// "+n" when there are more series
const THUMB_COLS: usize = 4;
const MAX_THUMBS: usize = 4;
const LANE_PAD: f32 = 14.0;
const STACK_GAP: f32 = 10.0;
const CARD_HEAD: f32 = 50.0;
const CARD_FOOT: f32 = 24.0;

fn card_h(n_series: usize) -> f32 {
    let rows = n_series.clamp(1, MAX_THUMBS).div_ceil(THUMB_COLS);
    CARD_HEAD + rows as f32 * (THUMB + THUMB_GAP) - THUMB_GAP + CARD_FOOT
}

/// Text cut to `max_w` (and `rows` lines) with "…".
fn fit(ui: &egui::Ui, text: &str, size: f32, color: Color32, max_w: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, max_w);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    job.wrap.overflow_character = Some('…');
    ui.fonts(|f| f.layout_job(job))
}

/// Space before a column: grows with the time since the column before.
fn gap_before(prev: &str, this: &str) -> f32 {
    match (days(prev), days(this)) {
        (Some(a), Some(b)) => 44.0 + (((b - a).max(0) as f32).ln_1p() * 9.0).clamp(0.0, 72.0),
        _ => 80.0,
    }
}

enum TlAct {
    Open(SeriesRef),
    Compare(SeriesRef),
    /// close and show this study in the list
    List(String),
    Close,
    ClearFilters,
    Search(super::search::SearchAct),
}

struct Placed {
    k: (usize, usize),
    lane: usize,
    col: usize,
    /// top, from the top of the lane
    y: f32,
    h: f32,
}

impl ViewerApp {
    pub(super) fn nav_set_timeline(&mut self, on: bool) {
        self.nav.timeline = on;
        if on {
            self.nav.tl_fresh = true;
        }
    }

    /// The time line, in place of the image panes.
    pub(super) fn timeline_view(&mut self, ui: &mut egui::Ui) {
        let info = self.search_info();
        let hits = self.search_hits();
        let mut q = self.nav.query.clone();
        let mut focus = self.nav.focus_search;
        let tl_scroll = std::mem::take(&mut self.nav.tl_scroll);
        let sites = self.lib.institutions();
        let study = |k: &(usize, usize)| -> &Study { &self.lib.patients[k.0].studies[k.1] };
        // oldest first, studies without a date at the end; the list's filters apply
        let (mut line, undated): (Vec<_>, Vec<_>) = self.lib.timeline().into_iter().partition(|k| !study(k).date.trim().is_empty());
        line.reverse();
        line.extend(undated);
        let all_n = line.len();
        let site_f = self.nav.site.clone();
        let searching = hits.is_some();
        let shown: Vec<(usize, usize)> = line
            .into_iter()
            .filter(|k| site_f.as_ref().map_or(true, |s| &study(k).institution == s))
            .filter(|k| hits.as_ref().map_or(true, |h| h.contains_key(&study(k).uid)))
            .collect();

        // --- layout: columns (dates), lanes (hospitals), cards
        let mut cols: Vec<String> = Vec::new();
        for k in &shown {
            let d = study(k).date.trim().to_string();
            if !cols.contains(&d) {
                cols.push(d);
            }
        }
        let lanes: Vec<String> = sites.iter().filter(|s| shown.iter().any(|k| &study(k).institution == *s)).cloned().collect();
        let mut col_x = Vec::with_capacity(cols.len());
        let mut x = LABEL_W + 28.0;
        for (i, d) in cols.iter().enumerate() {
            if i > 0 {
                x += gap_before(&cols[i - 1], d);
            }
            col_x.push(x);
            x += CARD_W;
        }
        let total_w = x + 48.0;
        let mut placed: Vec<Placed> = Vec::new();
        let mut lane_h = vec![0.0_f32; lanes.len()];
        for (li, lane) in lanes.iter().enumerate() {
            let mut tallest = 0.0_f32;
            for (ci, c) in cols.iter().enumerate() {
                let mut y = LANE_PAD;
                for k in shown.iter().filter(|k| &study(k).institution == lane && study(k).date.trim() == c) {
                    let h = card_h(study(k).series.len());
                    placed.push(Placed { k: *k, lane: li, col: ci, y, h });
                    y += h + STACK_GAP;
                }
                tallest = tallest.max(y - STACK_GAP + LANE_PAD);
            }
            lane_h[li] = tallest.max(LANE_PAD * 2.0 + card_h(1)).max(110.0);
        }
        let mut lane_top = Vec::with_capacity(lanes.len());
        let mut y = AXIS_H;
        for h in &lane_h {
            lane_top.push(y);
            y += h;
        }
        let total_h = y + 18.0;

        let mut act: Option<TlAct> = None;
        let mut want: Vec<(String, ImgKey)> = Vec::new();
        let mut cards_seen: Vec<Rect> = Vec::new();
        let active_uid = self.views[self.active].series_uid.clone();
        let analysis = self.analysis();

        // --- top bar
        egui::TopBottomPanel::top("tl-bar")
            .frame(egui::Frame::none().fill(Color32::from_rgb(28, 32, 39)).inner_margin(egui::Margin::symmetric(10.0, 8.0)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let back = egui::Button::new(RichText::new("◀  영상으로 돌아가기").strong().size(14.0).color(Color32::WHITE))
                        .fill(Color32::from_rgb(46, 120, 205))
                        .rounding(5.0)
                        .min_size(Vec2::new(0.0, 30.0));
                    if ui.add(back).on_hover_text("타임라인을 닫습니다 (Esc, Ctrl+T)").clicked() {
                        act = Some(TlAct::Close);
                    }
                    ui.add_space(12.0);
                    ui.label(RichText::new("📅 타임라인").size(19.0).strong().color(Color32::WHITE));
                    ui.add_space(10.0);
                    if let Some(p) = self.lib.patients.first() {
                        let mut who = if p.name.is_empty() { "(이름 없음)".to_string() } else { p.name.clone() };
                        if !p.birth.is_empty() {
                            who += &format!("  {}", fmt_date(&p.birth));
                        }
                        ui.label(RichText::new(who).size(15.0).strong().color(Color32::from_gray(225)));
                    }
                    let dated: Vec<&String> = cols.iter().filter(|d| days(d).is_some()).collect();
                    let span = match (dated.first(), dated.last()) {
                        (Some(a), Some(b)) if a != b => format!(" · {} ~ {} ({})", fmt_date(a), fmt_date(b), gap_text(b, a).unwrap_or_default()),
                        (Some(a), _) => format!(" · {}", fmt_date(a)),
                        _ => String::new(),
                    };
                    let named = lanes.iter().filter(|s| !s.is_empty()).count();
                    ui.label(RichText::new(format!("검사 {}건{span} · 병원 {}곳", shown.len(), named.max(usize::from(!lanes.is_empty())))).color(Color32::from_gray(190)));
                    if site_f.is_some() || searching {
                        let what: Vec<String> = site_f.iter().map(|s| site_name(s).to_string()).chain(searching.then(|| q.summary())).collect();
                        ui.label(RichText::new(format!("걸러 보는 중: {} (전체 {all_n}건)", what.join(" · "))).color(Color32::from_rgb(255, 200, 110)));
                        if ui.small_button("모두 보기").clicked() {
                            act = Some(TlAct::ClearFilters);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.available_width() > 230.0 {
                            ui.label(RichText::new("← 오래된 검사   최신 검사 →\n카드: 첫 시리즈 열기 · 사진: 그 시리즈 열기").small().color(Color32::from_gray(150)));
                        }
                    });
                });
                ui.add_space(4.0);
                if let Some(a) = super::search::search_bar(ui, &mut q, &mut focus, &info, true) {
                    act = Some(TlAct::Search(a));
                }
            });

        // --- the time line
        egui::CentralPanel::default().frame(egui::Frame::none().fill(Color32::from_rgb(16, 18, 22))).show_inside(ui, |ui| {
            if shown.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(if searching { "찾는 검사가 없습니다. 다른 낱말이나 버튼으로 찾아 보세요." } else { "고른 조건에 맞는 검사가 없습니다." }).size(16.0));
                    if ui.button("모두 보기").clicked() {
                        act = Some(TlAct::ClearFilters);
                    }
                });
                return;
            }
            let avail = ui.available_size();
            // when every lane fits in height, the mouse wheel scrolls sideways
            if total_h <= avail.y + 1.0 && ui.rect_contains_pointer(ui.max_rect()) {
                ui.ctx().input_mut(|i| {
                    let d = i.smooth_scroll_delta;
                    if d.x == 0.0 && d.y != 0.0 {
                        i.smooth_scroll_delta = Vec2::new(d.y, 0.0);
                    }
                });
            }
            // opens at the newest study, and stays there while files are still being read
            let mut sa = egui::ScrollArea::both().id_salt("timeline-scroll").auto_shrink([false, false]).stick_to_right(true);
            if self.nav.tl_fresh {
                sa = sa.horizontal_scroll_offset((total_w - avail.x).max(0.0)).vertical_scroll_offset(0.0);
            }
            sa.show_viewport(ui, |ui, vp| {
                ui.set_min_size(Vec2::new(total_w, total_h));
                let o = ui.max_rect().min;
                let vis = Rect::from_min_size(o + vp.min.to_vec2(), vp.size());
                let p = ui.painter().clone();
                let at = |x: f32, y: f32| o + Vec2::new(x, y);
                let right = o.x + total_w.max(vp.max.x);

                // lanes
                for (li, lane) in lanes.iter().enumerate() {
                    let (accent, bg) = site_pal(&sites, lane);
                    let r = Rect::from_min_max(at(0.0, lane_top[li]), Pos2::new(right, o.y + lane_top[li] + lane_h[li]));
                    p.rect_filled(r, 0.0, bg);
                    p.hline(r.x_range(), r.bottom() - 1.0, Stroke::new(2.0_f32, shade(accent, 0.45)));
                }
                let bottom = o.y + lane_top.last().copied().unwrap_or(AXIS_H) + lane_h.last().copied().unwrap_or(0.0);
                // a faint band under each date, and a line where the year changes
                for (ci, c) in cols.iter().enumerate() {
                    let band = Rect::from_min_max(at(col_x[ci] - 6.0, AXIS_H), Pos2::new(o.x + col_x[ci] + CARD_W + 6.0, bottom));
                    p.rect_filled(band, 0.0, Color32::from_white_alpha(7));
                    if ci > 0 && cols[ci - 1].get(0..4) != c.get(0..4) {
                        let xm = o.x + (col_x[ci - 1] + CARD_W + col_x[ci]) / 2.0;
                        p.vline(xm, egui::Rangef::new(o.y + AXIS_H, bottom), Stroke::new(1.5_f32, Color32::from_white_alpha(70)));
                    }
                }

                // cards
                for pl in &placed {
                    let r = Rect::from_min_size(at(col_x[pl.col], lane_top[pl.lane] + pl.y), Vec2::new(CARD_W, pl.h));
                    let s = study(&pl.k);
                    let focused = self.nav.tl_focus.as_deref() == Some(s.uid.as_str());
                    if focused && tl_scroll {
                        ui.scroll_to_rect(r.expand(30.0), Some(egui::Align::Center));
                    }
                    if !r.intersects(vis) {
                        continue;
                    }
                    let found: Option<&Vec<usize>> = hits.as_ref().and_then(|h| h.get(&s.uid));
                    let (accent, bg) = site_pal(&sites, &lanes[pl.lane]);
                    let has_active = s.series.iter().any(|x| active_uid.as_deref() == Some(x.uid.as_str()));
                    let card = ui.interact(r, ui.id().with(("tl-card", pl.k.0, &s.uid)), Sense::click());
                    let hover = ui.rect_contains_pointer(r) && !ui.rect_contains_pointer(Rect::from_min_size(vis.min, Vec2::new(LABEL_W, vis.height())));
                    let fill = if hover { shade(bg, 0.8) } else { shade(bg, 0.55) };
                    let stroke = if has_active {
                        Stroke::new(3.0_f32, Color32::from_rgb(90, 170, 255))
                    } else if hover {
                        Stroke::new(2.0_f32, Color32::WHITE)
                    } else {
                        Stroke::new(1.2_f32, accent.gamma_multiply(0.75))
                    };
                    p.rect(r, 7.0, fill, stroke);
                    if focused {
                        p.rect_stroke(r.expand(3.0), 9.0, Stroke::new(3.5_f32, super::search::HIT));
                    }
                    // modality chips, right
                    let mut cx = r.right() - 8.0;
                    for m in Library::study_modalities(s).iter().rev() {
                        let g = fit(ui, m, 11.5, Color32::from_rgb(12, 16, 24), 60.0, 1);
                        let w = g.size().x + 10.0;
                        let chip = Rect::from_min_size(Pos2::new(cx - w, r.top() + 9.0), Vec2::new(w, 17.0));
                        p.rect_filled(chip, 4.0, accent);
                        p.galley(chip.min + Vec2::new(5.0, (17.0 - g.size().y) / 2.0), g, Color32::BLACK);
                        cx -= w + 4.0;
                    }
                    let date = fit(ui, &date_long(&s.date), 15.0, Color32::WHITE, (cx - r.left() - 12.0).max(40.0), 1);
                    p.galley(r.min + Vec2::new(9.0, 8.0), date, Color32::WHITE);
                    let desc = if s.desc.is_empty() { "(검사 이름 없음)".to_string() } else { s.desc.clone() };
                    p.galley(r.min + Vec2::new(9.0, 30.0), fit(ui, &desc, 12.0, Color32::from_gray(210), CARD_W - 18.0, 1), Color32::WHITE);
                    // thumbnails: while searching, the series found come first
                    let n = s.series.len();
                    let mut order: Vec<usize> = (0..n).collect();
                    if let Some(v) = found {
                        order.sort_by_key(|i| !v.contains(i));
                    }
                    for (i, &si) in order.iter().take(MAX_THUMBS).enumerate() {
                        let ser = &s.series[si];
                        let is_hit = found.is_some_and(|v| v.contains(&si));
                        let (row, col) = (i / THUMB_COLS, i % THUMB_COLS);
                        let tr = Rect::from_min_size(
                            r.min + Vec2::new(9.0 + col as f32 * (THUMB + THUMB_GAP), CARD_HEAD + row as f32 * (THUMB + THUMB_GAP)),
                            Vec2::splat(THUMB),
                        );
                        p.rect_filled(tr, 3.0, Color32::from_rgb(6, 7, 9));
                        if let Some(t) = self.nav_thumb(ser, &mut want) {
                            let ts = t.size_vec2();
                            let ir = Rect::from_center_size(tr.center(), ts * (THUMB / ts.x.max(ts.y)));
                            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        } else if self.ribbon_tab == RibbonTab::CtaV2 && ViewerApp::nav_is_large(ser) {
                            p.text(tr.center(), Align2::CENTER_CENTER, "HD", FontId::proportional(13.0), Color32::GRAY);
                        }
                        let more = n > MAX_THUMBS && i == MAX_THUMBS - 1;
                        let tid = ui.id().with(("tl-thumb", pl.k.0, &s.uid, i));
                        let tresp = ui.interact(tr, tid, Sense::click());
                        if more {
                            p.rect_filled(tr, 3.0, Color32::from_black_alpha(175));
                            p.text(tr.center(), Align2::CENTER_CENTER, format!("+{}", n - (MAX_THUMBS - 1)), FontId::proportional(17.0), Color32::WHITE);
                            if tresp.clicked() {
                                act = Some(TlAct::List(s.uid.clone()));
                            }
                            tresp.on_hover_text(format!("시리즈 {}개 더 있습니다.\n누르면 왼쪽 목록에서 이 검사의 시리즈를 모두 봅니다.", n - (MAX_THUMBS - 1)));
                        } else {
                            if let Some(num) = ser.number {
                                let g = fit(ui, &num.to_string(), 10.5, Color32::WHITE, THUMB, 1);
                                let br = Rect::from_min_size(Pos2::new(tr.left() + 2.0, tr.bottom() - g.size().y - 3.0), g.size() + Vec2::new(6.0, 2.0));
                                p.rect_filled(br, 2.0, Color32::from_black_alpha(170));
                                p.galley(br.min + Vec2::new(3.0, 1.0), g, Color32::WHITE);
                            }
                            if analysis && ser.kind.is_map() {
                                let c = tr.right_top();
                                p.add(egui::Shape::convex_polygon(
                                    vec![c, c + Vec2::new(0.0, 13.0), c + Vec2::new(-13.0, 0.0)],
                                    Color32::from_rgb(240, 130, 40),
                                    Stroke::NONE,
                                ));
                            }
                            if searching && !is_hit {
                                p.rect_filled(tr, 3.0, Color32::from_black_alpha(140));
                            }
                            if is_hit {
                                p.rect_stroke(tr, 3.0, Stroke::new(2.0_f32, super::search::HIT));
                            }
                            if active_uid.as_deref() == Some(ser.uid.as_str()) {
                                p.rect_stroke(tr, 3.0, Stroke::new(2.5_f32, Color32::from_rgb(90, 170, 255)));
                            }
                            if tresp.hovered() {
                                p.rect_stroke(tr.expand(1.0), 3.0, Stroke::new(2.0_f32, Color32::WHITE));
                            }
                            let sref = SeriesRef { patient: pl.k.0, study: pl.k.1, series: si };
                            if tresp.clicked() {
                                act = Some(TlAct::Open(sref));
                            }
                            let name = if ser.desc.is_empty() { ser.modality.clone() } else { ser.desc.clone() };
                            tresp
                                .on_hover_text(format!(
                                    "{}{}\n{} · {}장\n누르면 이 시리즈를 엽니다 · 오른쪽 클릭: 옆 칸에 열어 비교",
                                    ser.number.map(|num| format!("Se {num}  ")).unwrap_or_default(),
                                    name,
                                    ser.modality,
                                    ser.image_count()
                                ))
                                .context_menu(|ui| {
                                    if ui.button("이 칸에 열기").clicked() {
                                        act = Some(TlAct::Open(sref));
                                        ui.close_menu();
                                    }
                                    if ui.button("⊟ 옆 칸에 열기 (다른 날짜와 비교)").clicked() {
                                        act = Some(TlAct::Compare(sref));
                                        ui.close_menu();
                                    }
                                });
                        }
                    }
                    let images: usize = s.series.iter().map(|x| x.image_count()).sum();
                    let foot = if let Some(v) = found {
                        format!("찾은 시리즈 {}개 / {n}개 · 영상 {images}장", v.len())
                    } else {
                        format!("시리즈 {n}개 · 영상 {images}장")
                    };
                    p.galley(Pos2::new(r.left() + 9.0, r.bottom() - 19.0), fit(ui, &foot, 11.0, Color32::from_gray(175), CARD_W - 18.0, 1), Color32::WHITE);
                    let first = found.and_then(|v| v.first().copied()).unwrap_or(0);
                    if card.clicked() && n > 0 {
                        act = Some(TlAct::Open(SeriesRef { patient: pl.k.0, study: pl.k.1, series: first }));
                    }
                    let tip = format!(
                        "{} {}\n병원: {}\n{}{}\n누르면 이 검사의 {} 시리즈를 엽니다 · 사진을 누르면 그 시리즈",
                        fmt_date(&s.date),
                        fmt_time(&s.time),
                        site_name(&s.institution),
                        desc,
                        if s.source.is_empty() { String::new() } else { format!("\n읽은 곳: {}", s.source) },
                        if found.is_some() { "찾은" } else { "첫" }
                    );
                    let uid = s.uid.clone();
                    card.on_hover_text(tip).context_menu(|ui| {
                        if ui.add_enabled(n > 0, egui::Button::new("이 검사 열기")).clicked() {
                            act = Some(TlAct::Open(SeriesRef { patient: pl.k.0, study: pl.k.1, series: first }));
                            ui.close_menu();
                        }
                        if ui.button("왼쪽 목록에서 이 검사 보기").clicked() {
                            act = Some(TlAct::List(uid.clone()));
                            ui.close_menu();
                        }
                    });
                    // (checks) where a simulated click can land: the card's header, when on screen
                    let head = r.min + Vec2::new(CARD_W * 0.5, 12.0);
                    if vis.shrink(4.0).contains(head) && head.x > vis.left() + LABEL_W {
                        cards_seen.push(r);
                    }
                }

                // lane names, fixed at the left edge
                for (li, lane) in lanes.iter().enumerate() {
                    let (accent, bg) = site_pal(&sites, lane);
                    let lr = Rect::from_min_size(Pos2::new(vis.left(), o.y + lane_top[li]), Vec2::new(LABEL_W, lane_h[li]));
                    if !lr.intersects(vis) {
                        continue;
                    }
                    p.rect_filled(lr, 0.0, shade(bg, 1.3));
                    p.rect_filled(Rect::from_min_size(lr.min, Vec2::new(7.0, lr.height() - 2.0)), 0.0, accent);
                    p.vline(lr.right(), lr.y_range(), Stroke::new(1.0_f32, Color32::from_white_alpha(50)));
                    let g = fit(ui, site_name(lane), 14.5, Color32::WHITE, LABEL_W - 24.0, 3);
                    let gh = g.size().y;
                    p.galley(lr.min + Vec2::new(15.0, 12.0), g, Color32::WHITE);
                    let ks: Vec<&(usize, usize)> = shown.iter().filter(|k| &study(k).institution == lane).collect();
                    let mut ds: Vec<&str> = ks.iter().map(|k| study(k).date.as_str()).filter(|d| days(d).is_some()).collect();
                    ds.sort();
                    let span = match (ds.first(), ds.last()) {
                        (Some(a), Some(b)) if a != b => format!("\n{} ~\n{}", fmt_date(a), fmt_date(b)),
                        (Some(a), _) => format!("\n{}", fmt_date(a)),
                        _ => String::new(),
                    };
                    let sub = fit(ui, &format!("검사 {}건{span}", ks.len()), 11.5, shade(accent, 1.1), LABEL_W - 24.0, 4);
                    p.galley(lr.min + Vec2::new(15.0, 18.0 + gh), sub, Color32::WHITE);
                    ui.interact(lr, ui.id().with(("tl-lane", li)), Sense::click()).on_hover_text(format!("{} · 검사 {}건", site_name(lane), ks.len()));
                }

                // date axis, fixed at the top
                let ax = Rect::from_min_size(vis.min, Vec2::new(vis.width(), AXIS_H));
                p.rect_filled(ax, 0.0, Color32::from_rgb(24, 27, 33));
                let mut ci = 0;
                let mut band_i = 0;
                while ci < cols.len() {
                    let y = cols[ci].get(0..4).unwrap_or("").to_string();
                    let mut cj = ci;
                    while cj + 1 < cols.len() && cols[cj + 1].get(0..4).unwrap_or("") == y {
                        cj += 1;
                    }
                    let band = Rect::from_min_max(
                        Pos2::new(o.x + col_x[ci] - 8.0, ax.top() + 6.0),
                        Pos2::new(o.x + col_x[cj] + CARD_W + 8.0, ax.top() + 27.0),
                    );
                    let fill = if band_i % 2 == 0 { Color32::from_rgb(52, 60, 74) } else { Color32::from_rgb(40, 46, 58) };
                    p.rect_filled(band, 4.0, fill);
                    let label = if days(&cols[ci]).is_some() || (y.len() == 4 && y.chars().all(|c| c.is_ascii_digit())) { format!("{y}년") } else { "날짜 없음".to_string() };
                    let tx = band.left().max(ax.left() + LABEL_W) + 8.0;
                    if tx + 40.0 < band.right() {
                        p.text(Pos2::new(tx, band.center().y), Align2::LEFT_CENTER, label, FontId::proportional(14.0), Color32::WHITE);
                    }
                    band_i += 1;
                    ci = cj + 1;
                }
                for (ci, c) in cols.iter().enumerate() {
                    let cxm = o.x + col_x[ci] + CARD_W / 2.0;
                    p.text(Pos2::new(cxm, ax.top() + 44.0), Align2::CENTER_CENTER, date_long(c), FontId::proportional(13.0), Color32::from_gray(235));
                    p.vline(cxm, egui::Rangef::new(ax.bottom() - 6.0, ax.bottom()), Stroke::new(1.5_f32, Color32::from_gray(140)));
                    if ci > 0 {
                        if let Some(g) = gap_text(c, &cols[ci - 1]) {
                            let xm = o.x + (col_x[ci - 1] + CARD_W + col_x[ci]) / 2.0;
                            p.text(Pos2::new(xm, ax.top() + 44.0), Align2::CENTER_CENTER, format!("↔ {g}"), FontId::proportional(11.5), Color32::from_rgb(150, 190, 235));
                        }
                    }
                }
                p.hline(ax.x_range(), ax.bottom(), Stroke::new(1.0_f32, Color32::from_gray(80)));
                ui.interact(ax, ui.id().with("tl-axis"), Sense::click());
                // corner
                let corner = Rect::from_min_size(vis.min, Vec2::new(LABEL_W, AXIS_H));
                p.rect_filled(corner, 0.0, Color32::from_rgb(24, 27, 33));
                p.text(corner.left_center() + Vec2::new(14.0, -9.0), Align2::LEFT_CENTER, "병원 ↓", FontId::proportional(12.0), Color32::from_gray(160));
                p.text(corner.left_center() + Vec2::new(14.0, 11.0), Align2::LEFT_CENTER, "날짜 →", FontId::proportional(12.0), Color32::from_gray(160));
                p.vline(corner.right(), corner.y_range(), Stroke::new(1.0_f32, Color32::from_white_alpha(50)));
                ui.interact(corner, ui.id().with("tl-corner"), Sense::click());
            });
        });
        if self.lib.scanning == 0 {
            self.nav.tl_fresh = false;
        }
        self.nav.tl_cards = cards_seen;
        self.nav.focus_search = focus;
        if q != self.nav.query {
            self.nav.query = q;
            self.nav.query_changed = Some(std::time::Instant::now());
            ui.ctx().request_repaint();
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) && !ui.ctx().wants_keyboard_input() {
            act = act.or(Some(TlAct::Close));
        }
        self.nav_thumbs(ui.ctx(), want);
        match act {
            Some(TlAct::Close) => self.nav.timeline = false,
            Some(TlAct::ClearFilters) => {
                self.nav.site = None;
                self.nav.query.clear();
            }
            Some(TlAct::Search(a)) => self.search_apply(a),
            Some(TlAct::List(uid)) => {
                self.nav.timeline = false;
                self.nav.reveal = Some(uid);
            }
            Some(TlAct::Open(r)) => {
                self.nav.timeline = false;
                let a = self.active;
                self.assign(a, r);
                self.tl_say(r, "타임라인에서 열었습니다");
            }
            Some(TlAct::Compare(r)) => {
                self.nav.timeline = false;
                self.nav_compare(r);
                self.tl_say(r, "옆 칸에 열었습니다 (비교)");
            }
            None => {}
        }
    }

    /// After a click on the time line: the list opens at that study, and the status bar says
    /// what is on screen.
    fn tl_say(&mut self, r: SeriesRef, what: &str) {
        let (Some(st), Some(se)) = (self.lib.study(r), self.lib.series(r)) else { return };
        self.nav.reveal = Some(st.uid.clone());
        self.message = format!(
            "{what}: {} · {} · {}",
            date_long(&st.date),
            site_name(&st.institution),
            if se.desc.is_empty() { se.modality.clone() } else { se.desc.clone() }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_heights_and_gaps() {
        assert_eq!(card_h(0), card_h(1));
        assert_eq!(card_h(MAX_THUMBS), card_h(1));
        assert_eq!(card_h(20), card_h(MAX_THUMBS));
        // a longer time between two studies never gives a smaller space
        let a = gap_before("20260101", "20260108");
        let b = gap_before("20260101", "20260601");
        let c = gap_before("20200101", "20260601");
        assert!(a < b && b <= c);
        assert!(gap_before("20260101", "") > 0.0);
    }
}
