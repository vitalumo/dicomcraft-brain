//! Fracture tab (analysis module): vertebral compression fractures on CT (`crate::spine`).
//! The axial series is read into a volume a few slices per frame, then analysed once: a curved
//! sagittal reformat with the three heights of every vertebral body and its Genant-style grade.

use super::*;
use crate::spine::{self, SVol, SpineResult};

const GRADE_COL: [Color32; 4] = [Color32::from_rgb(90, 190, 120), Color32::from_rgb(240, 210, 80), Color32::from_rgb(240, 150, 60), Color32::from_rgb(235, 80, 70)];
pub(super) const SPINE_LEVELS: [&str; 25] = ["C1", "C2", "C3", "C4", "C5", "C6", "C7", "T1", "T2", "T3", "T4", "T5", "T6", "T7", "T8", "T9", "T10", "T11", "T12", "L1", "L2", "L3", "L4", "L5", "S1"];

struct SpineJob {
    vi: usize,
    uid: String,
    title: String,
    order: Vec<usize>,
    next: usize,
    waited: u32,
    vol: Option<SVol>,
    dz: f64,
    up: f64,
    post: (f64, f64),
    lat: (f64, f64),
    /// full-resolution pixel spacing (column, row)
    sp: (f64, f64),
    contrast: Option<String>,
    kvp: Option<f64>,
}

pub(super) struct SpineRun {
    pub uid: String,
    pub title: String,
    pub res: SpineResult,
    /// stack index of each volume slice
    pub order: Vec<usize>,
    /// full-resolution pixel spacing and the in-plane reduction of the volume
    pub sp: (f64, f64),
    pub stride: usize,
    /// image directions of the patient's back and left (unit vectors in image x, y)
    pub post: (f64, f64),
    pub lat: (f64, f64),
    /// cancellous bone HU of every body (`crate::bonehu`)
    pub bone: Vec<crate::bonehu::VertHu>,
    /// contrast agent named in the file (0018,0010) or the series name, and the tube voltage
    pub contrast: Option<String>,
    pub kvp: Option<f64>,
}

#[derive(Default)]
pub(super) struct FractureState {
    pub show: bool,
    pub overlay: bool,
    job: Option<SpineJob>,
    pub run: Option<SpineRun>,
    pub note: String,
    /// level name index of the top vertebra found (None = numbered V1, V2, …)
    pub top_level: Option<usize>,
    pub sel: Option<usize>,
    tex: Option<(u64, egui::TextureHandle)>,
}

impl FractureState {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    /// slices read and in all, while a job runs
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.job.as_ref().map(|j| (j.next, j.order.len()))
    }
}

impl ViewerApp {
    pub(super) fn fracture_name(&self, k: usize) -> String {
        match self.fracture.top_level {
            Some(t) => SPINE_LEVELS.get(t + k).map(|s| s.to_string()).unwrap_or(format!("V{}", k + 1)),
            None => format!("V{}", k + 1),
        }
    }

    /// Read the axial CT series of pane `vi` and analyse it.
    pub(super) fn fracture_start(&mut self, vi: usize) {
        let v = &self.views[vi];
        if !(v.kind == MapKind::Ct || v.modality == "CT") {
            self.fracture.note = "CT 시리즈를 고른 창에서 실행하세요.".into();
            return;
        }
        let Some(uid) = v.series_uid.clone() else { return };
        let Some(cur) = v.geoms.get(v.index).copied().flatten() else {
            self.fracture.note = "영상 위치 정보(DICOM geometry)가 없어 3D로 쌓을 수 없습니다.".into();
            return;
        };
        let n = cur.normal();
        let it = v.title.to_ascii_uppercase();
        if it.contains("CURVED") || it.contains("CPR") {
            self.fracture.note = "곡면(curved) 재구성 시리즈입니다. 영상마다 기울기가 달라 3D로 쌓을 수 없습니다 — 원본 축상(axial) 시리즈를 고르세요.".into();
            return;
        }
        if n[2].abs() < 0.8 {
            self.fracture.note = "축상(axial) 시리즈가 필요합니다. 이 시리즈는 시상·관상면입니다.".into();
            return;
        }
        let mut order: Vec<usize> = (0..v.stack.len()).filter(|i| v.geoms.get(*i).copied().flatten().map(|g| g.parallel_to(&cur) && g.rows == cur.rows && g.cols == cur.cols).unwrap_or(false)).collect();
        order.sort_by(|a, b| {
            let (pa, pb) = (v.geoms[*a].map(|g| g.position_along(n)).unwrap_or(0.0), v.geoms[*b].map(|g| g.position_along(n)).unwrap_or(0.0));
            pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
        });
        order.dedup_by(|a, b| match (v.geoms[*a], v.geoms[*b]) {
            (Some(ga), Some(gb)) => (ga.position_along(n) - gb.position_along(n)).abs() < 0.05,
            _ => false,
        });
        if order.len() < 20 {
            self.fracture.note = "연속된 축상 영상이 너무 적습니다 (20장 이상 필요).".into();
            return;
        }
        let mut d: Vec<f64> = order.windows(2).filter_map(|w| Some((v.geoms[w[1]]?.position_along(n) - v.geoms[w[0]]?.position_along(n)).abs())).filter(|d| *d > 1e-3).collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let dz = d.get(d.len() / 2).copied().unwrap_or(1.0);
        if dz > 5.5 {
            self.fracture.note = format!("슬라이스 간격이 {dz:.1} mm로 너무 큽니다 (척추 높이를 재려면 ≤ 3 mm 권장, 최대 5 mm).");
            return;
        }
        // image x / y directions in the patient (L, P, S): posterior and left in image terms
        let norm = |a: f64, b: f64| {
            let l = (a * a + b * b).sqrt().max(1e-9);
            (a / l, b / l)
        };
        let post = norm(cur.row[1], cur.col[1]);
        let lat = norm(cur.row[0], cur.col[0]);
        let up = if n[2] < 0.0 { -1.0 } else { 1.0 };
        let (contrast, kvp) = ct_contrast_kvp(self, vi);
        let v = &self.views[vi];
        audit(&format!("척추 골절 분석 시작,{},", v.title.replace(',', " ")));
        self.fracture.note.clear();
        self.fracture.sel = None;
        self.fracture.job = Some(SpineJob { vi, uid, title: v.title.clone(), order, next: 0, waited: 0, vol: None, dz, up, post, lat, sp: (cur.col_sp, cur.row_sp), contrast, kvp });
    }

    /// Read slices (≤ 25 ms per frame); analyse when all are in.
    pub(super) fn fracture_step(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.fracture.job.take() else { return };
        if job.vi >= self.views.len() || self.views[job.vi].series_uid.as_deref() != Some(job.uid.as_str()) {
            self.fracture.note = "창의 시리즈가 바뀌어 분석을 멈췄습니다.".into();
            return;
        }
        let t0 = std::time::Instant::now();
        for k in job.next..(job.next + 8).min(job.order.len()) {
            let key = &self.views[job.vi].stack[job.order[k]];
            let _ = self.dec.get(&key.0, false);
        }
        while job.next < job.order.len() {
            let key = self.views[job.vi].stack[job.order[job.next]].clone();
            match self.dec.get(&key.0, true) {
                Entry::Ready(img) if !img.frames.is_empty() => {
                    let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
                    if let Pixels::Mono(px) = &f.pixels {
                        let (w, h) = (f.width as usize, f.height as usize);
                        let vol = job.vol.get_or_insert_with(|| SVol::new(w, h, job.order.len(), job.sp.0, job.sp.1, job.dz, job.up, 320));
                        if vol.w * vol.stride >= w && vol.h * vol.stride >= h {
                            vol.put(job.next, px, w, h);
                        }
                    }
                    job.next += 1;
                    job.waited = 0;
                }
                Entry::Ready(_) | Entry::Failed(_) => job.next += 1,
                Entry::Loading => {
                    job.waited += 1;
                    if job.waited > 3000 {
                        self.fracture.note = "영상을 불러오지 못해 멈췄습니다.".into();
                        return;
                    }
                    break;
                }
            }
            if t0.elapsed() > std::time::Duration::from_millis(25) {
                break;
            }
        }
        if job.next < job.order.len() {
            self.fracture.job = Some(job);
            ctx.request_repaint_after(std::time::Duration::from_millis(5));
            return;
        }
        let Some(vol) = job.vol.take() else {
            self.fracture.note = "영상을 읽지 못했습니다.".into();
            return;
        };
        match spine::analyze(&vol, job.post, job.lat, 180.0) {
            Ok(res) => {
                let ng = res.verts.iter().filter(|v| v.grade > 0).count();
                audit(&format!("척추 골절 분석 완료,{},{}개 척추체 / 등급≥1 {}개", job.title.replace(',', " "), res.verts.len(), ng));
                let bone = crate::bonehu::measure(&vol, &res, job.post, job.lat);
                self.fracture.run = Some(SpineRun { uid: job.uid, title: job.title, res, order: job.order, sp: job.sp, stride: vol.stride, post: job.post, lat: job.lat, bone, contrast: job.contrast, kvp: job.kvp });
                self.fracture.tex = None;
                self.spinehu.reset_textures();
            }
            Err(e) => {
                self.fracture.note = e;
                self.fracture.run = None;
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn fracture_overlay_on(&self, vi: usize) -> bool {
        self.analysis() && self.ribbon_tab == RibbonTab::Fracture && self.fracture.overlay && self.fracture.run.as_ref().map(|r| self.views[vi].series_uid.as_deref() == Some(r.uid.as_str())).unwrap_or(false)
    }

    /// The centre-line point and the vertebra of the shown slice.
    pub(super) fn draw_fracture_overlay(&self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let Some(run) = &self.fracture.run else { return };
        let idx = self.views[vi].index;
        let Some(z) = run.order.iter().position(|s| *s == idx) else { return };
        let Some(row) = run.res.row_slice.iter().position(|r| *r == z) else { return };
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
        let c = run.res.centre[row];
        let ip = Pos2::new((c.0 / run.sp.0) as f32, (c.1 / run.sp.1) as f32);
        let sp = self.image_to_screen(vi, disp, ip, iw, ih);
        let r = row as f64;
        let vert = run.res.verts.iter().enumerate().find(|(_, v)| r >= v.disc_rows.0 && r <= v.disc_rows.1);
        let (txt, col) = match vert {
            Some((k, v)) => (format!("{} · {}", self.fracture_name(k), if v.grade == 0 { "정상 범위".to_string() } else { format!("{}등급 {}", v.grade, v.kind.ko()) }), GRADE_COL[v.grade.min(3) as usize]),
            None => ("척추체 사이 (디스크) 또는 범위 밖".into(), Color32::from_rgb(160, 170, 185)),
        };
        painter.circle_stroke(sp, 7.0, Stroke::new(2.0_f32, col));
        painter.line_segment([sp - Vec2::new(12.0, 0.0), sp + Vec2::new(12.0, 0.0)], Stroke::new(1.0_f32, col));
        painter.line_segment([sp - Vec2::new(0.0, 12.0), sp + Vec2::new(0.0, 12.0)], Stroke::new(1.0_f32, col));
        shadow_text(&painter, sp + Vec2::new(14.0, -10.0), Align2::LEFT_BOTTOM, &txt, 13.0, col);
    }

    pub(super) fn fracture_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("척추 압박골절 (CT)");
        ui.label(RichText::new("척추체 앞·가운데·뒤 높이를 자동으로 재어 Genant 등급 기준으로 표시합니다. 연구용 — 판독을 대신하지 않습니다.").small().color(Color32::from_rgb(255, 170, 90)));
        ui.horizontal(|ui| {
            if ui.button("↻ 분석 실행").on_hover_text("지금 창의 축상 CT 시리즈 전체를 읽어 분석합니다").clicked() {
                let a = self.active;
                self.fracture_start(a);
            }
            ui.checkbox(&mut self.fracture.overlay, "축상 영상에 표시");
        });
        if let Some(j) = &self.fracture.job {
            ui.add(egui::ProgressBar::new(j.next as f32 / j.order.len().max(1) as f32).text(format!("읽는 중 {} / {}장", j.next, j.order.len())));
        }
        if !self.fracture.note.is_empty() {
            ui.label(RichText::new(&self.fracture.note).color(Color32::from_rgb(240, 170, 70)));
        }
        let Some(run) = &self.fracture.run else {
            ui.label(RichText::new("척추가 들어 있는 몸통 CT(축상, 슬라이스 ≤ 3 mm 권장)를 고르고 [분석 실행]을 누르세요.").weak());
            return;
        };
        let res = run.res.clone();
        let title = run.title.clone();
        let order = run.order.clone();
        ui.label(RichText::new(&title).small().weak());
        // level names
        ui.horizontal(|ui| {
            ui.label("맨 위 척추체 =");
            let cur = self.fracture.top_level.map(|t| SPINE_LEVELS[t]).unwrap_or("번호만 (V1, V2…)");
            egui::ComboBox::from_id_salt("spine_top").width(130.0).selected_text(cur).show_ui(ui, |ui| {
                if ui.selectable_label(self.fracture.top_level.is_none(), "번호만 (V1, V2…)").clicked() {
                    self.fracture.top_level = None;
                }
                for (i, n) in SPINE_LEVELS.iter().enumerate() {
                    if ui.selectable_label(self.fracture.top_level == Some(i), *n).clicked() {
                        self.fracture.top_level = Some(i);
                    }
                }
            });
        })
        .response
        .on_hover_text("레벨은 자동으로 세지 않습니다 (갈비뼈·천골 확인 필요). 맨 위로 잡힌 척추체가 어느 레벨인지 영상에서 확인해 고르면 아래가 차례로 붙습니다.");
        let ng = res.verts.iter().filter(|v| v.grade > 0).count();
        let worst = res.verts.iter().map(|v| v.grade).max().unwrap_or(0);
        egui::Frame::none().fill(GRADE_COL[worst as usize].gamma_multiply(0.18)).stroke(Stroke::new(1.0_f32, GRADE_COL[worst as usize])).rounding(6.0).inner_margin(6.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(if ng == 0 { format!("척추체 {}개 — 높이 감소 20% 이상 없음", res.verts.len()) } else { format!("척추체 {}개 중 {}개 압박 의심 (최고 {}등급)", res.verts.len(), ng, worst) }).strong().size(15.0));
        });
        for n in &res.notes {
            ui.label(RichText::new(n).small().color(Color32::from_rgb(240, 170, 70)));
        }
        // sagittal image
        let mut goto: Option<usize> = None;
        self.fracture_sag(ui, &res, &mut goto);
        // table
        egui::Grid::new("spine_tab").striped(true).spacing([6.0, 2.0]).show(ui, |ui| {
            for h in ["레벨", "앞/가운데/뒤 (mm)", "감소", "등급", "모양", "HU"] {
                ui.label(RichText::new(h).small().strong());
            }
            ui.end_row();
            for (k, v) in res.verts.iter().enumerate() {
                let sel = self.fracture.sel == Some(k);
                if ui.selectable_label(sel, self.fracture_name(k)).on_hover_text("그 척추체 가운데 축상 영상으로").clicked() {
                    self.fracture.sel = Some(k);
                    goto = order.get(v.mid_slice).copied();
                }
                ui.label(RichText::new(format!("{:.1} / {:.1} / {:.1}", v.h[0], v.h[1], v.h[2])).small()).on_hover_text(match v.h_ref {
                    Some(r) => format!("이웃 척추체 최대 높이의 중앙값 {r:.1} mm"),
                    None => "이웃 척추체가 2개 미만이라 압궤형 비교 안 함".into(),
                });
                ui.label(RichText::new(format!("{:.0}%", v.deform * 100.0)).small());
                ui.label(RichText::new(if v.grade == 0 { " 0 ".to_string() } else { format!(" {} ", v.grade) }).small().strong().color(Color32::BLACK).background_color(GRADE_COL[v.grade.min(3) as usize]));
                ui.label(RichText::new(v.kind.ko()).small());
                ui.label(RichText::new(format!("{:.0}{}", v.body_hu, if v.low_contrast { " ⚠" } else { "" })).small()).on_hover_text(format!("척추체 가운데 HU {:.0}, 이웃 디스크 {:.0}{}", v.body_hu, v.disc_hu, if v.low_contrast { " — 대비가 낮아 높이가 부정확할 수 있음" } else { "" }));
                ui.end_row();
            }
        });
        if let Some(si) = goto {
            let vi = self.active;
            if self.views[vi].series_uid.as_deref() == Some(run_uid(&self.fracture)) {
                self.views[vi].index = si.min(self.views[vi].stack.len().saturating_sub(1));
                self.sync_from(vi);
            }
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new("방법 · 기준 · 한계").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(
                "• 중심선: 각 축상 영상에서 몸 좌우 중앙 35 mm 안, 뒤쪽의 가장 큰 뼈(≥ 180 HU) 덩어리 앞 40%를 척추체로 보고, 디스크 높이는 앞뒤 영상으로 채워 매끄럽게 합니다.\n\
• 곡면 시상면: 중심선을 따라 6 mm 두께 평균으로 다시 자른 면 (앞이 왼쪽).\n\
• 디스크: 척추체 가운데(±8 mm) HU가 양옆보다 25 HU 이상 낮은 곳 (15 mm 이상 간격). 두 디스크 사이 = 척추체 (15–60 mm).\n\
• 높이: 앞벽·뒷벽 사이 15%·50%·85% 위치에서, 척추체와 디스크 HU의 중간값을 넘는 세로 길이.\n\
• 감소율: 모양 = 1 − 최소/최대(앞·가운데·뒤), 압궤 = 1 − 최대/이웃 척추체 최대 높이(위아래 2개씩)의 중앙값.\n\
• 등급 (Genant 1993 반정량법, 여러 리뷰에 인용된 높이 기준; 원문은 확인 못함): 20% 미만 0, 20–25% 1등급, 25–40% 2등급, 40% 이상 3등급. 원문의 면적 기준은 요즘 대부분 쓰지 않아 뺐습니다. Genant 방법은 원래 눈으로 보는 판정이며, 잰 높이에 기준을 적용한 것은 근사입니다.\n\
• 한계: 레벨 이름은 자동이 아님. 흉추 중간(T6–T9)의 정상 앞쪽 쐐기, 쉬모를 결절, 퇴행성 변형, 수술 금속, 측만이 심한 경우 틀릴 수 있습니다. 급성/만성(골수 부종)은 CT로 구분할 수 없습니다 (MRI 필요).",
            ).small());
        });
        if ui.button("📋 결과 복사").clicked() {
            let mut t = format!("{title}\n척추 압박골절 CT 자동 측정 (연구용)\n레벨\t앞\t가운데\t뒤\t감소%\t등급\t모양\n");
            for (k, v) in res.verts.iter().enumerate() {
                t += &format!("{}\t{:.1}\t{:.1}\t{:.1}\t{:.0}\t{}\t{}\n", self.fracture_name(k), v.h[0], v.h[1], v.h[2], v.deform * 100.0, v.grade, v.kind.ko());
            }
            ui.ctx().copy_text(t);
            self.message = "척추 측정을 복사했습니다.".into();
            audit("척추 골절 결과 복사,,");
        }
    }

    fn fracture_sag(&mut self, ui: &mut egui::Ui, res: &SpineResult, goto: &mut Option<usize>) {
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (res.sag_w, res.sag_h, res.sag.len(), res.sag.first().map(|v| v.to_bits()), res.sag.get(res.sag.len() / 2).map(|v| v.to_bits())).hash(&mut hs);
            hs.finish()
        };
        if self.fracture.tex.as_ref().map(|t| t.0) != Some(sig) {
            // bone window 400 / 1800
            let pixels: Vec<Color32> = res.sag.iter().map(|v| Color32::from_gray((((*v + 500.0) / 1800.0).clamp(0.0, 1.0) * 255.0) as u8)).collect();
            let tex = ui.ctx().load_texture("spine-sag", ColorImage { size: [res.sag_w, res.sag_h], pixels }, TextureOptions::LINEAR);
            self.fracture.tex = Some((sig, tex));
        }
        let Some((_, tex)) = &self.fracture.tex else { return };
        // physical aspect: columns col_mm wide, rows row_mm high
        let (pw, ph) = (res.sag_w as f64 * res.col_mm, res.sag_h as f64 * res.row_mm);
        let max_w = ui.available_width().min(300.0) as f64;
        let max_h = 620.0f64;
        let s = (max_w / pw).min(max_h / ph);
        let size = Vec2::new((pw * s) as f32, (ph * s) as f32);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter_at(rect);
        p.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        let to = |col: f64, row: f64| Pos2::new(rect.left() + (col / res.sag_w as f64) as f32 * rect.width(), rect.top() + (row / res.sag_h as f64) as f32 * rect.height());
        for d in &res.discs {
            p.line_segment([to(0.0, *d + 0.5), to(res.sag_w as f64 * 0.12, *d + 0.5)], Stroke::new(1.0_f32, Color32::from_rgb(120, 170, 255)));
        }
        for (k, v) in res.verts.iter().enumerate() {
            let col = GRADE_COL[v.grade.min(3) as usize];
            let sel = self.fracture.sel == Some(k);
            for (j, t) in v.cols.iter().enumerate() {
                let c = res.col_of(*t);
                let (a, b) = (to(c, v.edges[j].0 + 0.5), to(c, v.edges[j].1 + 0.5));
                p.line_segment([a, b], Stroke::new(if sel { 2.5_f32 } else { 1.6_f32 }, col));
                for q in [a, b] {
                    p.line_segment([q - Vec2::new(3.0, 0.0), q + Vec2::new(3.0, 0.0)], Stroke::new(1.2_f32, col));
                }
            }
            let mid = (v.disc_rows.0 + v.disc_rows.1) / 2.0;
            let lab = if v.grade == 0 { self.fracture_name(k) } else { format!("{} {}", self.fracture_name(k), v.grade) };
            shadow_text(&p, to(res.col_of(v.t_post) + 2.0, mid), Align2::LEFT_CENTER, &lab, 12.0, col);
        }
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let row = ((pos.y - rect.top()) / rect.height() * res.sag_h as f32) as f64;
                if let Some(k) = res.verts.iter().position(|v| row >= v.disc_rows.0 && row <= v.disc_rows.1) {
                    self.fracture.sel = Some(k);
                    if let Some(run) = &self.fracture.run {
                        *goto = run.order.get(res.verts[k].mid_slice).copied();
                    }
                }
            }
        }
        ui.label(RichText::new("곡면 시상면 (앞 = 왼쪽). 세 선 = 앞·가운데·뒤 높이, 색 = 등급. 그림이나 표를 누르면 그 척추체 축상 영상으로 갑니다.").small().weak());
    }
}

fn run_uid(f: &FractureState) -> &str {
    f.run.as_ref().map(|r| r.uid.as_str()).unwrap_or("")
}

/// Contrast agent (0018,0010) or a contrast word in the series name, and kVp (0018,0060), from the
/// image shown in pane `vi`.
fn ct_contrast_kvp(app: &ViewerApp, vi: usize) -> (Option<String>, Option<f64>) {
    let v = &app.views[vi];
    let mut contrast = None;
    let mut kvp = None;
    if let Some(key) = v.current() {
        if let Entry::Ready(img) = app.dec.get(&key.0, false) {
            for t in &img.tags {
                let val = t.value.trim().trim_matches('\0').trim();
                if t.tag == "(0018,0010)" && !val.is_empty() && !matches!(val.to_ascii_lowercase().as_str(), "none" | "no" | "n/a" | "-") {
                    contrast = Some(val.to_string());
                }
                if t.tag == "(0018,0060)" {
                    kvp = val.parse::<f64>().ok();
                }
            }
        }
    }
    if contrast.is_none() {
        let d = v.title.to_ascii_lowercase();
        // the series name decides over the study name: "PRE", "non-contrast", "NCE" are plain scans
        let plain = ["pre ", " pre", "pre_", "non", "nce", "plain", "unenh", "w/o"].iter().any(|w| d.contains(w));
        if !plain && ["(ce)", " ce ", "_ce", "c+", "enhance", "contrast", "portal", "arterial", "venous", "cta", "angio"].iter().any(|w| d.contains(w)) {
            contrast = Some(format!("시리즈 이름: {}", v.title));
        }
    }
    (contrast, kvp)
}
