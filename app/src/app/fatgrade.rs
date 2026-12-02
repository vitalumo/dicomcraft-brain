//! Muscle fat fraction (PDFF) read against reference bands from the literature, drawn as one
//! horizontal scale with a marker per ROI so the grade is visible at a glance.
//!
//! The bands are a simplified synthesis for paraspinal / skeletal muscle, not a single paper's
//! cut-offs: normal values rise with age and differ by muscle and level, so they are a guide only.

use super::*;

pub(super) struct Band {
    pub lo: f64,
    pub hi: f64,
    pub en: &'static str,
    pub ko: &'static str,
    pub meaning: &'static str,
    pub color: Color32,
}

pub(super) const BANDS: [Band; 5] = [
    Band { lo: 0.0, hi: 10.0, en: "Normal / minimal", ko: "정상·최소", meaning: "젊은 성인의 정상 근육에서 흔한 범위", color: Color32::from_rgb(70, 170, 100) },
    Band { lo: 10.0, hi: 20.0, en: "Mild", ko: "경도", meaning: "중년 이후 정상인에서도 흔함 (나이·레벨에 따라 증가)", color: Color32::from_rgb(190, 200, 70) },
    Band { lo: 20.0, hi: 30.0, en: "Moderate", ko: "중등도", meaning: "만성 요통·근감소증·근력 저하와의 연관이 보고된 범위", color: Color32::from_rgb(235, 165, 60) },
    Band { lo: 30.0, hi: 50.0, en: "Marked", ko: "고도", meaning: "뚜렷한 지방 변성 — 근육 기능 저하 가능성이 높음", color: Color32::from_rgb(220, 90, 60) },
    Band { lo: 50.0, hi: 100.0, en: "Severe (fat ≥ muscle)", ko: "중증", meaning: "지방이 근육 이상 — Goutallier 3–4단계에 해당", color: Color32::from_rgb(150, 40, 60) },
];

pub(super) const REFS: &str = "참고 문헌(구간은 여러 연구를 단순화한 참고값):\n\
 • Crawford RJ et al., AJNR 2016 — 건강인 요추 주위근 지방분율은 나이·레벨에 따라 증가\n\
 • Teichtahl AJ et al., Spine J 2015 — 주위근 지방 침윤과 요통·장애의 연관\n\
 • Goutallier D et al., Clin Orthop 1994 — 지방 = 근육(3단계), 지방 > 근육(4단계)\n\
진단 기준이 아니며, 같은 환자의 좌우·레벨 비교와 추적 관찰에 쓰는 것이 가장 믿을 만합니다.";

pub(super) fn band_of(v: f64) -> &'static Band {
    BANDS.iter().find(|b| v < b.hi).unwrap_or(&BANDS[BANDS.len() - 1])
}

/// The scale with one marker per ROI: (label, ROI colour, mean PDFF %).
pub(super) fn pdff_grade_section(ui: &mut egui::Ui, rois: &[(String, Color32, f64)]) {
    ui.separator();
    ui.label(RichText::new("근육 지방분율 해석 (문헌 기준 참고 구간)").strong()).on_hover_text(REFS);
    ui.label(RichText::new("Muscle PDFF grade — each marker is one ROI's mean").small().weak());

    // the scale: 0–60 % (values above are pinned to the right end)
    let max = 60.0;
    let width = ui.available_width().max(220.0);
    let rows = rois.len().min(12);
    let h = 34.0 + 16.0 * rows as f32 + 18.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
    let p = ui.painter_at(rect);
    let bar = Rect::from_min_size(rect.min + Vec2::new(4.0, 16.0), Vec2::new(width - 8.0, 16.0));
    let x_of = |v: f64| bar.left() + (v.clamp(0.0, max) / max) as f32 * bar.width();
    let weak = ui.visuals().weak_text_color();
    for b in &BANDS {
        let r = Rect::from_min_max(Pos2::new(x_of(b.lo), bar.top()), Pos2::new(x_of(b.hi.min(max)), bar.bottom()));
        p.rect_filled(r, 0.0, b.color);
        if r.width() > 34.0 {
            p.text(Pos2::new(r.center().x, bar.top() - 2.0), Align2::CENTER_BOTTOM, b.en.split(' ').next().unwrap_or(""), FontId::proportional(10.0), weak);
        }
    }
    for t in [0.0, 10.0, 20.0, 30.0, 50.0] {
        let x = x_of(t);
        p.line_segment([Pos2::new(x, bar.bottom()), Pos2::new(x, bar.bottom() + 3.0)], Stroke::new(1.0_f32, weak));
        p.text(Pos2::new(x, bar.bottom() + 3.0), Align2::CENTER_TOP, format!("{t:.0}"), FontId::proportional(9.0), weak);
    }
    p.text(Pos2::new(bar.right(), bar.bottom() + 3.0), Align2::RIGHT_TOP, "60+ %", FontId::proportional(9.0), weak);
    // markers: a line through the scale and a labelled dot on its own row below
    let mut tip: Option<String> = None;
    for (i, (label, col, v)) in rois.iter().take(rows).enumerate() {
        let x = x_of(*v);
        p.line_segment([Pos2::new(x, bar.top() - 2.0), Pos2::new(x, bar.bottom() + 2.0)], Stroke::new(2.5_f32, Color32::BLACK));
        p.line_segment([Pos2::new(x, bar.top() - 2.0), Pos2::new(x, bar.bottom() + 2.0)], Stroke::new(1.2_f32, *col));
        let y = bar.bottom() + 20.0 + 16.0 * i as f32;
        p.line_segment([Pos2::new(x, bar.bottom() + 2.0), Pos2::new(x, y)], Stroke::new(0.5_f32, Color32::from_gray(90)));
        p.circle_filled(Pos2::new(x, y), 4.5, *col);
        let b = band_of(*v);
        let txt = format!("{label}  {v:.1}% · {}", b.en);
        let right = x > bar.center().x;
        let (pos, al) = if right { (Pos2::new(x - 8.0, y), Align2::RIGHT_CENTER) } else { (Pos2::new(x + 8.0, y), Align2::LEFT_CENTER) };
        p.text(pos, al, txt, FontId::proportional(10.5), ui.visuals().text_color());
        if let Some(hp) = resp.hover_pos() {
            if (hp.y - y).abs() < 8.0 {
                tip = Some(format!("{label}: PDFF {v:.1}% → {} ({})\n{}", b.ko, b.en, b.meaning));
            }
        }
    }
    if let Some(t) = tip {
        resp.on_hover_text(t);
    }

    // one line per ROI in words
    for (label, col, v) in rois {
        let b = band_of(*v);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(label).color(*col).strong());
            ui.label(RichText::new(format!("{v:.1}%")).strong().color(Color32::BLACK).background_color(b.color));
            ui.label(RichText::new(format!("{} — {}", b.ko, b.meaning)).small());
        });
    }

    egui::CollapsingHeader::new(RichText::new("구간 기준과 문헌").small()).default_open(false).show(ui, |ui| {
        egui::Grid::new("pdff_bands").striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
            for b in &BANDS {
                let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, b.color);
                let range = if b.hi >= 100.0 { format!("≥ {:.0}%", b.lo) } else { format!("{:.0}–{:.0}%", b.lo, b.hi) };
                ui.label(RichText::new(range).small().strong());
                ui.label(RichText::new(format!("{} ({})", b.ko, b.en)).small());
                ui.label(RichText::new(b.meaning).small().weak());
                ui.end_row();
            }
        });
        ui.label(RichText::new(REFS).small().weak());
    });
}
