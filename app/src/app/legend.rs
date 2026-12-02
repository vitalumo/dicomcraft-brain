//! On-pane legend: every colour layer drawn over an image says in English what it is and what
//! each colour means, so a heat map is never shown without its key.

use super::*;

fn tissue_en(t: crate::tissue::Tissue) -> &'static str {
    use crate::tissue::Tissue::*;
    match t {
        Air => "Air",
        Fat => "Fat",
        Fluid => "Fluid / CSF",
        Muscle => "Muscle / soft tissue",
        Disc => "Disc",
        Bone => "Bone",
        Metal => "Metal / contrast",
    }
}

fn multi_en(c: crate::multimodal::Class) -> &'static str {
    use crate::multimodal::Class::*;
    match c {
        Background => "Background",
        Fat => "Fat",
        FattyMuscle => "Fat-infiltrated muscle",
        Muscle => "Lean muscle",
        Fluid => "Edema / fluid",
        Bone => "Bone / mineral",
        Uncertain => "Uncertain (axes disagree)",
    }
}

/// One legend: a title, an optional second line, and colour swatches.
pub(super) struct Legend {
    pub title: String,
    pub sub: String,
    pub items: Vec<(Color32, String)>,
}

impl ViewerApp {
    /// Legends for the colour layers shown on pane `vi` this frame.
    pub(super) fn pane_legends(&self, vi: usize, color_mode: bool, lo: f64, hi: f64, hema_on: bool, tissue_on: bool, multi_on: bool) -> Vec<Legend> {
        let v = &self.views[vi];
        let mut out = Vec::new();
        if color_mode {
            let (title, low, high) = match v.kind {
                MapKind::Pdff => ("PDFF map — proton density fat fraction", "low fat", "high fat"),
                MapKind::R2Star => ("R2* map — iron / bone / susceptibility", "low R2*", "high R2*"),
                MapKind::T2Star => ("T2* map", "short T2*", "long T2*"),
                MapKind::T1Map => ("T1 map (relaxation time)", "short T1", "long T1"),
                MapKind::T2Map => ("T2 map (relaxation time)", "short T2", "long T2"),
                MapKind::Adc => ("ADC map (diffusion)", "restricted", "free"),
                _ => ("Quantitative map", "low", "high"),
            };
            let cm = v.cmap;
            let u = v.kind.unit();
            out.push(Legend {
                title: title.into(),
                sub: format!("Colour = measured value per pixel ({lo:.0}–{hi:.0} {u})"),
                items: vec![(cm.color(0.05), format!("{low} (~{lo:.0} {u})")), (cm.color(0.5), format!("middle (~{:.0} {u})", (lo + hi) / 2.0)), (cm.color(0.95), format!("{high} (~{hi:.0} {u})"))],
            });
        }
        if tissue_on {
            if let Ok(m) = self.tissue_map(vi) {
                let items = crate::tissue::ALL
                    .iter()
                    .filter(|t| t.shown() && !self.tissue_hide.contains(&(**t as u8)) && (m.is_ct || m.counts[**t as usize] > 0))
                    .map(|t| (t.color(), tissue_en(*t).to_string()))
                    .collect();
                out.push(if m.is_ct {
                    Legend { title: "CT tissue classes".into(), sub: "Each pixel classified by its Hounsfield unit (HU)".into(), items }
                } else {
                    Legend {
                        title: "Fat vs muscle (MRI, from PDFF)".into(),
                        sub: format!("PDFF ≥ {:.0}% = fat, below = muscle. Not a CT result.", self.tissue_fat_thr),
                        items,
                    }
                });
            }
        }
        if multi_on {
            let items = crate::multimodal::ALL
                .iter()
                .filter(|c| c.shown() && !self.multi_hide.contains(&(**c as u8)))
                .map(|c| (c.color(), multi_en(*c).to_string()))
                .collect();
            out.push(Legend {
                title: "Multimodal tissue classes".into(),
                sub: "Rule-based from PDFF + R2* + T1 + T2 at this location (research use)".into(),
                items,
            });
        }
        if hema_on {
            use crate::hematoma::Class;
            let mut items: Vec<(Color32, String)> = crate::hematoma::STAGES.iter().map(|c| (c.color(), c.english().to_string())).collect();
            if self.hema_show_other {
                for c in [Class::Fluid, Class::Indeterminate] {
                    items.push((c.color(), c.english().to_string()));
                }
            }
            out.push(Legend {
                title: "Hematoma age (MRI signal pattern)".into(),
                sub: "T1 / T2 signal vs. reference muscle, looked up per pixel".into(),
                items,
            });
        }
        out
    }

    /// Draw the legends at the left middle of the pane (the corners hold the patient / W-L text).
    pub(super) fn draw_pane_legends(&self, painter: &egui::Painter, rect: Rect, legends: &[Legend]) {
        if legends.is_empty() || rect.width() < 220.0 || rect.height() < 200.0 {
            return;
        }
        let font = FontId::proportional(11.0);
        let tfont = FontId::proportional(12.0);
        let line = 15.0;
        let pad = 6.0;
        let width = (rect.width() * 0.42).clamp(170.0, 280.0);
        let total: f32 = legends.iter().map(|l| pad * 2.0 + line * (2 + l.items.len()) as f32 + 4.0).sum::<f32>() + 6.0 * (legends.len() - 1) as f32;
        let mut y = (rect.center().y - total / 2.0).max(rect.top() + 70.0);
        for l in legends {
            let h = pad * 2.0 + line * (2 + l.items.len()) as f32;
            let r = Rect::from_min_size(Pos2::new(rect.left() + 8.0, y), Vec2::new(width, h));
            if r.bottom() > rect.bottom() - 60.0 {
                break;
            }
            painter.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(12, 14, 18, 200));
            painter.rect_stroke(r, 4.0, Stroke::new(1.0_f32, Color32::from_gray(90)));
            let mut p = r.min + Vec2::new(pad, pad);
            let clip = painter.with_clip_rect(r.shrink(2.0));
            clip.text(p, Align2::LEFT_TOP, &l.title, tfont.clone(), Color32::from_rgb(255, 225, 150));
            p.y += line;
            clip.text(p, Align2::LEFT_TOP, &l.sub, font.clone(), Color32::from_gray(185));
            p.y += line + 2.0;
            for (c, name) in &l.items {
                let sw = Rect::from_min_size(Pos2::new(p.x, p.y + 2.0), Vec2::new(11.0, 11.0));
                clip.rect_filled(sw, 2.0, *c);
                clip.text(Pos2::new(p.x + 16.0, p.y), Align2::LEFT_TOP, name, font.clone(), Color32::from_gray(235));
                p.y += line;
            }
            y += h + 6.0;
        }
    }
}
