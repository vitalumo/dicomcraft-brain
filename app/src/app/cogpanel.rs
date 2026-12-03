//! "인지기능 관련 소견" view of the CT Brain panel: one card per finding related to cognitive
//! decline (traffic light + the number behind it + the rule), the coronal reformat with the
//! callosal angle, the CSF-by-height profile (DESH), MTA visual rating and test scores typed in.
//! CT cannot diagnose dementia or its cause: the view says so and judges nothing it has no
//! verified rule for.

use super::*;
use crate::brain::{self, Pattern, Sex, Tri};
use crate::cog::{self, CallosalAngle, Coronal};

const OK: Color32 = Color32::from_rgb(90, 190, 120);
const WARN: Color32 = Color32::from_rgb(240, 170, 70);
const BAD: Color32 = Color32::from_rgb(235, 90, 80);
const GREY: Color32 = Color32::from_rgb(150, 150, 160);

#[derive(Default)]
pub(super) struct CogState {
    /// mm added to the automatic plane position (+ = anterior)
    pub t_adj: f64,
    pub mta_l: Option<u8>,
    pub mta_r: Option<u8>,
    pub mmse: Option<u8>,
    pub moca: Option<u8>,
    pub tint: bool,
    auto_t: Option<(u64, Option<f64>)>,
    cor: Option<(u64, Rc<Coronal>, Option<CallosalAngle>)>,
    tex: Option<(u64, egui::TextureHandle)>,
}

struct Card {
    title: &'static str,
    value: String,
    status: Color32,
    verdict: String,
    rule: String,
}

impl ViewerApp {
    pub(super) fn cog_panel(&mut self, ui: &mut egui::Ui, age: Option<f64>, sex: Sex) {
        ui.label(
            RichText::new("CT로는 치매나 그 원인(알츠하이머 등)을 진단할 수 없습니다. 인지저하와 관련된 구조 소견과, 치료 가능한 원인이 있는지를 모아 보여 줍니다. 연구용.")
                .small()
                .color(WARN),
        );
        let Some(run) = &self.brain.run else {
            ui.label(RichText::new("먼저 CT Brain 분석이 끝나야 합니다 (머리 CT 축상 창을 고르면 자동).").weak());
            return;
        };
        let t = run.totals.clone();
        let reading = brain::read(&t, age, sex, &self.brain.fit);
        let run_key = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (&run.uid, run.sig, run.slices.len()).hash(&mut hs);
            hs.finish()
        };
        // series axes: the Evans slice, else the middle measured slice
        let axes = t
            .evans
            .as_ref()
            .and_then(|(_, k, _)| run.slices.get(*k).and_then(|s| s.axes))
            .or_else(|| {
                let closed: Vec<&brain::SliceSummary> = run.slices.iter().filter(|s| s.closed && s.axes.is_some()).collect();
                closed.get(closed.len() / 2).and_then(|s| s.axes)
            });
        let vol = run.vol.clone();
        let run_title = run.title.clone();
        let n_slices = run.slices.len();

        // --- coronal reformat and callosal angle
        let mut ca: Option<CallosalAngle> = None;
        let mut cor: Option<Rc<Coronal>> = None;
        let mut t_auto = None;
        if let (Some(v), Some(ax)) = (&vol, axes) {
            if self.brain.cog.auto_t.as_ref().map(|a| a.0) != Some(run_key) {
                self.brain.cog.auto_t = Some((run_key, cog::ventricle_centre_t(v, ax.c, ax.ant)));
            }
            t_auto = self.brain.cog.auto_t.as_ref().and_then(|a| a.1);
            let tpos = t_auto.unwrap_or(0.0) + self.brain.cog.t_adj;
            let key = run_key ^ tpos.to_bits().rotate_left(17);
            if self.brain.cog.cor.as_ref().map(|c| c.0) != Some(key) {
                let c = Rc::new(cog::coronal(v, ax.c, ax.ant, ax.left, tpos, 80.0));
                let a = cog::callosal_angle(&c);
                self.brain.cog.cor = Some((key, c, a));
            }
            if let Some((_, c, a)) = &self.brain.cog.cor {
                cor = Some(c.clone());
                ca = a.clone();
            }
        }
        let profile = vol.as_ref().map(|v| cog::csf_profile(v)).unwrap_or_default();
        let conv = cog::band_mean(&profile, 0.8, 1.0);
        let sylv = cog::band_mean(&profile, 0.35, 0.55);

        // --- cards
        let mut cards: Vec<Card> = Vec::new();
        let expected = age.map(|a| self.brain.fit.at(a));
        cards.push(Card {
            title: "전체 뇌 위축",
            value: format!("BPF {:.3}{}", t.bpf, expected.map(|e| format!(" (나이 기대 {e:.3})")).unwrap_or_default()),
            status: match reading.atrophy {
                Tri::Yes => WARN,
                Tri::No => OK,
                Tri::Unknown => GREY,
            },
            verdict: match reading.atrophy {
                Tri::Yes => "나이에 비해 뇌 부피 적음".into(),
                Tri::No => "나이 기준 범위 안".into(),
                Tri::Unknown => "판정 불가 (나이 모름 등)".into(),
            },
            rule: "BPF가 Vågberg 2017 정상군 연구 평균을 이은 곡선 − 2 SD 아래면 위축 (CT Brain과 같은 규칙)".into(),
        });
        let (cut, cut_src) = brain::evans_cutoff(age, sex);
        cards.push(Card {
            title: "뇌실 확대 (Evans index)",
            value: t.evans.as_ref().map(|(e, _, _)| format!("{e:.3} (기준 {cut:.2})")).unwrap_or("—".into()),
            status: match reading.ventriculomegaly {
                Tri::Yes => WARN,
                Tri::No => OK,
                Tri::Unknown => GREY,
            },
            verdict: match reading.ventriculomegaly {
                Tri::Yes => "뇌실 확대".into(),
                Tri::No => "기준 이하".into(),
                Tri::Unknown => "측정 안 됨".into(),
            },
            rule: format!("Evans index > {cut:.2} ({cut_src})"),
        });
        cards.push(Card {
            title: "뇌량각 (수두증 · iNPH)",
            value: ca.as_ref().map(|c| format!("{:.0}°", c.deg)).unwrap_or("—".into()),
            status: match &ca {
                Some(c) if c.deg < 90.0 => WARN,
                Some(_) => OK,
                None => GREY,
            },
            verdict: match &ca {
                Some(c) if c.deg < 90.0 => "좁음: iNPH에서 보이는 소견".into(),
                Some(_) => "90° 이상".into(),
                None => "측정 불가: 관상면에서 양쪽 뇌실 지붕을 찾지 못했거나 값이 비정상 (30–170° 밖)".into(),
            },
            rule: "Ishii 2008 (Eur Radiol 18:2678): 후교련을 지나 AC–PC에 수직인 관상면에서 잼. 90° 기준은 흔히 인용되나 원문 미확인. 이 프로그램은 두개강 장축에 수직인 면, 뇌실 무게중심 위치로 근사 — 아래 그림에서 선을 확인하세요".into(),
        });
        let mta = match (self.brain.cog.mta_l, self.brain.cog.mta_r) {
            (Some(l), Some(r)) => Some((l as f64 + r as f64) / 2.0),
            _ => None,
        };
        cards.push(Card {
            title: "내측두엽 위축 (MTA)",
            value: match (self.brain.cog.mta_l, self.brain.cog.mta_r) {
                (Some(l), Some(r)) => format!("좌 {l} · 우 {r} (평균 {:.1})", (l + r) as f64 / 2.0),
                _ => "아래에서 직접 평가".into(),
            },
            status: match (mta, age) {
                (Some(m), Some(a)) if m >= cog::mta_cutoff(a) => BAD,
                (Some(_), Some(_)) => OK,
                _ => GREY,
            },
            verdict: match (mta, age) {
                (Some(m), Some(a)) if m >= cog::mta_cutoff(a) => format!("나이 기준({:.1}) 이상: 알츠하이머형 위축과 관련", cog::mta_cutoff(a)),
                (Some(_), Some(a)) => format!("나이 기준({:.1}) 미만", cog::mta_cutoff(a)),
                (Some(_), None) => "나이를 입력하면 판정".into(),
                _ => "육안 평가 필요 (자동 아님)".into(),
            },
            rule: "Scheltens 0–4 육안 척도, 좌우 평균. CT 나이별 기준: 65세 미만 ≥ 1.0, 65–74 ≥ 1.5, 75세 이상 ≥ 2.0 (Claus 2017, 기억 클리닉 CT)".into(),
        });
        cards.push(Card {
            title: "백질 변화 (소혈관 질환)",
            value: t.peri_delta.map(|d| format!("뇌실 주위 ΔHU {d:+.1}")).unwrap_or("—".into()),
            status: GREY,
            verdict: "참고값 (판정 안 함)".into(),
            rule: "뇌실 주위 띠의 HU − 10–20 mm 바깥 띠의 HU. 음수일수록 뇌실 주위가 어두움(백질 저음영 가능). 검증된 CT 기준값이 없어 판정에 쓰지 않음 — 육안 척도(ARWMC, Wahlund 2001)로 확인하세요".into(),
        });
        let counted: Vec<&crate::bleed::Bleed> = run.bleeds.iter().filter(|b| b.kind.counted()).collect();
        let shift = t.shift.map(|s| s.0.abs()).unwrap_or(0.0);
        let mut found = Vec::new();
        if !counted.is_empty() {
            found.push(format!("고음영 출혈 후보 {}개 ({:.1} mL)", counted.len(), counted.iter().map(|b| b.ml).sum::<f64>()));
        }
        if shift > 5.0 {
            found.push(format!("중심선 이동 {shift:.1} mm"));
        }
        if reading.pattern == Pattern::Hydro {
            found.push("뇌실 확대에 비해 뇌 부피 정상 (수두증 양상)".into());
        }
        cards.push(Card {
            title: "치료 가능한 원인",
            value: if found.is_empty() { "자동으로 찾은 것 없음".into() } else { found.join(" · ") },
            status: if found.is_empty() { OK } else { BAD },
            verdict: if found.is_empty() { "만성 경막하혈종(뇌와 비슷하거나 어두움)은 자동으로 놓칠 수 있음".into() } else { "확인 필요".into() },
            rule: "급성 출혈(44–100 HU 덩어리 규칙), 중심선 이동 > 5 mm, 수두증 양상(Evans 기준 초과 + BPF 정상)".into(),
        });

        // overall line
        let n_flag = cards.iter().filter(|c| c.status == WARN || c.status == BAD).count();
        let n_grey = cards.iter().filter(|c| c.status == GREY).count();
        ui.label(RichText::new(format!("이상 소견 {n_flag}개 · 미평가 {n_grey}개 / {}개 항목", cards.len())).strong().size(15.0));
        ui.add_space(4.0);
        for c in &cards {
            egui::Frame::none().fill(c.status.gamma_multiply(0.14)).stroke(Stroke::new(1.0_f32, c.status.gamma_multiply(0.7))).rounding(6.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.5, c.status);
                    ui.label(RichText::new(c.title).strong());
                    if c.value.chars().count() <= 26 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(&c.value).strong().color(Color32::WHITE));
                        });
                    }
                });
                if c.value.chars().count() > 26 {
                    ui.label(RichText::new(&c.value).strong().color(Color32::WHITE));
                }
                ui.label(RichText::new(&c.verdict).small().color(c.status)).on_hover_text(&c.rule);
            });
            ui.add_space(3.0);
        }
        ui.label(RichText::new("각 줄 설명에 마우스를 올리면 판정 규칙과 출처가 보입니다.").small().weak());

        // --- coronal view
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new("관상면 재구성 (MPR) · 뇌량각").strong()).default_open(true).show(ui, |ui| {
            match (&cor, t_auto) {
                (Some(c), _) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::Slider::new(&mut self.brain.cog.t_adj, -50.0..=50.0).step_by(1.0).text("앞(+)/뒤(−) 이동").suffix(" mm"))
                            .on_hover_text("자동 위치(뇌실 무게중심, 후교련 근사)에서 옮깁니다. 해마·측두각을 보려면 앞으로 1–2 cm");
                        if ui.small_button("자동 위치").clicked() {
                            self.brain.cog.t_adj = 0.0;
                        }
                        ui.checkbox(&mut self.brain.cog.tint, "뇌실·고랑 색");
                    });
                    self.cog_coronal_image(ui, c, ca.as_ref(), run_key);
                    ui.label(
                        RichText::new(format!(
                            "축상 영상 {}장을 쌓아 다시 자른 면 (화소 {:.2} mm, 슬라이스 간격 {:.1} mm). 슬라이스가 두꺼우면(≥ 3 mm) 위아래가 계단처럼 보이고 뇌량각이 덜 정확합니다.",
                            n_slices,
                            c.px,
                            t.dz_mm
                        ))
                        .small()
                        .weak(),
                    );
                    if let Some(a) = &ca {
                        ui.label(RichText::new(format!("뇌량각 {:.0}° = 180° − 우측 지붕 기울기 {:.0}° − 좌측 {:.0}°", a.deg, a.slopes.0, a.slopes.1)).small());
                    }
                }
                (None, _) if vol.is_none() => {
                    ui.label(RichText::new("볼륨이 없습니다. [↻ 다시 계산]을 누르세요 (이 기능이 생기기 전 결과).").weak());
                }
                _ => {
                    ui.label(RichText::new("두개강 축을 찾지 못해 관상면을 만들 수 없습니다.").weak());
                }
            }
        });

        // --- MTA rating
        egui::CollapsingHeader::new(RichText::new("내측두엽 위축 (MTA) 육안 평가").strong()).default_open(true).show(ui, |ui| {
            ui.label(RichText::new("관상면을 해마 높이로 옮겨(보통 자동 위치보다 1–2 cm 앞) 측두각·맥락막열·해마를 보고 고르세요.").small());
            for (name, slot) in [("우측", 0usize), ("좌측", 1)] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).strong());
                    let cur = if slot == 0 { self.brain.cog.mta_r } else { self.brain.cog.mta_l };
                    for g in 0..=4u8 {
                        if ui.selectable_label(cur == Some(g), format!(" {g} ")).on_hover_text(cog::MTA_GRADES[g as usize]).clicked() {
                            let v = if cur == Some(g) { None } else { Some(g) };
                            if slot == 0 {
                                self.brain.cog.mta_r = v;
                            } else {
                                self.brain.cog.mta_l = v;
                            }
                        }
                    }
                });
            }
            for g in cog::MTA_GRADES {
                ui.label(RichText::new(g).small().weak());
            }
        });

        // --- CSF by height (DESH)
        egui::CollapsingHeader::new(RichText::new("높이별 고랑·뇌실 CSF (DESH 참고)").strong()).default_open(false).show(ui, |ui| {
            if profile.is_empty() {
                ui.label(RichText::new("볼륨이 없어 그릴 수 없습니다.").weak());
            } else {
                cog_profile_chart(ui, &profile);
                ui.label(
                    RichText::new(format!(
                        "윗부분(높이 80–100%) 고랑 비율 {} · 실비우스 높이(35–55%) {}",
                        conv.map(|v| format!("{:.1}%", v * 100.0)).unwrap_or("—".into()),
                        sylv.map(|v| format!("{:.1}%", v * 100.0)).unwrap_or("—".into())
                    ))
                    .small(),
                );
                ui.label(
                    RichText::new("DESH(iNPH): 정수리 쪽 고랑은 좁고 실비우스열은 넓은 불균형. 이 그래프는 보기용이며 판정에 쓰지 않습니다 (검증된 CT 기준값 없음). 높이는 측정된 두개강 맨 아래 영상 기준.")
                        .small()
                        .weak(),
                );
            }
        });

        // --- scores typed in
        egui::CollapsingHeader::new(RichText::new("인지검사 점수 (입력, 참고용)").strong()).default_open(false).show(ui, |ui| {
            for (name, slot) in [("MMSE", 0usize), ("MoCA", 1)] {
                ui.horizontal(|ui| {
                    let cur = if slot == 0 { self.brain.cog.mmse } else { self.brain.cog.moca };
                    let mut on = cur.is_some();
                    let mut v = cur.unwrap_or(30) as f64;
                    ui.checkbox(&mut on, name);
                    if on {
                        ui.add(egui::DragValue::new(&mut v).range(0.0..=30.0).speed(0.2).suffix(" / 30"));
                    }
                    let nv = on.then_some(v.round() as u8);
                    if slot == 0 {
                        self.brain.cog.mmse = nv;
                    } else {
                        self.brain.cog.moca = nv;
                    }
                });
            }
            ui.label(RichText::new("점수만 기록해 영상 소견과 함께 봅니다. 검사 문항은 저작권이 있어 넣지 않았고, 점수 판정 기준은 학력·나이에 따라 달라 이 프로그램은 판정하지 않습니다.").small().weak());
        });

        ui.add_space(4.0);
        if ui.button("📋 요약 복사").clicked() {
            let mut s = format!("{run_title}\n인지기능 관련 CT 소견 (연구용, 진단 아님)\n");
            for c in &cards {
                s += &format!("- {}: {} — {}\n", c.title, c.value, c.verdict);
            }
            if let Some(m) = self.brain.cog.mmse {
                s += &format!("- MMSE {m}/30 (입력)\n");
            }
            if let Some(m) = self.brain.cog.moca {
                s += &format!("- MoCA {m}/30 (입력)\n");
            }
            ui.ctx().copy_text(s);
            self.message = "인지기능 요약을 복사했습니다.".into();
            audit("CT 인지기능 요약 복사,,");
        }
    }

    fn cog_coronal_image(&mut self, ui: &mut egui::Ui, c: &Coronal, ca: Option<&CallosalAngle>, run_key: u64) {
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (run_key, c.t.to_bits(), self.brain.cog.tint).hash(&mut hs);
            hs.finish()
        };
        if self.brain.cog.tex.as_ref().map(|t| t.0) != Some(sig) {
            let tint = self.brain.cog.tint;
            let pixels: Vec<Color32> = c
                .hu
                .iter()
                .zip(&c.cls)
                .map(|(h, k)| {
                    // brain window 40 / 80
                    let g = (((*h - 0.0) / 80.0).clamp(0.0, 1.0) * 255.0) as u8;
                    let base = Color32::from_gray(g);
                    if tint && *k == brain::BClass::Vent as u8 {
                        Color32::from_rgb(g / 2, g / 2 + 60, 200)
                    } else if tint && *k == brain::BClass::Ext as u8 {
                        Color32::from_rgb(200, g / 2 + 70, g / 3)
                    } else {
                        base
                    }
                })
                .collect();
            let img = ColorImage { size: [c.w, c.h], pixels };
            let tex = ui.ctx().load_texture("cog-coronal", img, TextureOptions::LINEAR);
            self.brain.cog.tex = Some((sig, tex));
        }
        let Some((_, tex)) = &self.brain.cog.tex else { return };
        let wmax = ui.available_width().min(460.0);
        let size = Vec2::new(wmax, wmax * c.h as f32 / c.w.max(1) as f32);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter_at(rect);
        p.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        let to = |q: (f32, f32)| Pos2::new(rect.left() + q.0 / c.w as f32 * rect.width(), rect.top() + q.1 / c.h as f32 * rect.height());
        // midline
        let mx = to(((0.0 - c.u0) as f32 / c.px as f32, 0.0)).x;
        p.line_segment([Pos2::new(mx, rect.top()), Pos2::new(mx, rect.bottom())], Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(90, 220, 255, 90)));
        if let Some(a) = ca {
            for (l, col) in [(a.right, Color32::from_rgb(255, 230, 60)), (a.left, Color32::from_rgb(120, 255, 140))] {
                let (s, e) = (to(l.0), to(l.1));
                p.line_segment([s, e], Stroke::new(3.0_f32, Color32::BLACK));
                p.line_segment([s, e], Stroke::new(1.6_f32, col));
            }
            let v = to(a.right.0);
            p.text(v + Vec2::new(0.0, -6.0), Align2::CENTER_BOTTOM, format!("{:.0}°", a.deg), FontId::proportional(15.0), Color32::from_rgb(255, 230, 60));
        }
        p.text(rect.left_top() + Vec2::new(4.0, 4.0), Align2::LEFT_TOP, "R", FontId::proportional(14.0), Color32::WHITE);
        p.text(rect.right_top() + Vec2::new(-4.0, 4.0), Align2::RIGHT_TOP, "L", FontId::proportional(14.0), Color32::WHITE);
        p.text(rect.left_bottom() + Vec2::new(4.0, -4.0), Align2::LEFT_BOTTOM, format!("중심에서 {:+.0} mm (앞 +)", c.t), FontId::proportional(12.0), Color32::from_rgb(200, 210, 225));
    }
}

/// Sulcal (orange) and ventricle (blue) share of the cavity against height (bottom → top).
fn cog_profile_chart(ui: &mut egui::Ui, p: &[(f64, f64, f64)]) {
    let w = ui.available_width().min(460.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 170.0), Sense::hover());
    let pt = ui.painter_at(rect);
    pt.rect_filled(rect, 4.0, Color32::from_rgb(20, 22, 28));
    let plot = Rect::from_min_max(rect.min + Vec2::new(36.0, 8.0), rect.max - Vec2::new(8.0, 20.0));
    let xmax = p.iter().map(|r| r.1.max(r.2)).fold(0.05f64, f64::max) * 1.1;
    let to = |share: f64, hf: f64| Pos2::new(plot.left() + (share / xmax) as f32 * plot.width(), plot.bottom() - hf as f32 * plot.height());
    for (lo, hi, name) in [(0.8, 1.0, "정수리"), (0.35, 0.55, "실비우스 높이")] {
        let r = Rect::from_min_max(to(0.0, hi), Pos2::new(plot.right(), to(0.0, lo).y));
        pt.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 14));
        pt.text(r.right_top() + Vec2::new(-4.0, 2.0), Align2::RIGHT_TOP, name, FontId::proportional(11.0), GREY);
    }
    for (k, col) in [(1usize, Color32::from_rgb(240, 160, 60)), (2, Color32::from_rgb(90, 170, 255))] {
        let pts: Vec<Pos2> = p.iter().map(|r| to(if k == 1 { r.1 } else { r.2 }, r.0)).collect();
        pt.add(egui::Shape::line(pts, Stroke::new(1.8_f32, col)));
    }
    pt.line_segment([plot.left_bottom(), plot.left_top()], Stroke::new(1.0_f32, GREY));
    pt.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0_f32, GREY));
    pt.text(plot.left_top() + Vec2::new(-4.0, 0.0), Align2::RIGHT_TOP, "위", FontId::proportional(11.0), GREY);
    pt.text(plot.left_bottom() + Vec2::new(-4.0, 0.0), Align2::RIGHT_BOTTOM, "아래", FontId::proportional(11.0), GREY);
    pt.text(plot.right_bottom() + Vec2::new(0.0, 3.0), Align2::RIGHT_TOP, format!("두개강 대비 비율 (최대 {:.0}%)", xmax * 100.0), FontId::proportional(11.0), GREY);
    pt.text(plot.left_bottom() + Vec2::new(4.0, 3.0), Align2::LEFT_TOP, "— 고랑(주황)  — 뇌실(파랑)", FontId::proportional(11.0), GREY);
}
