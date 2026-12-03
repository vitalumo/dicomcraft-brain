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

    /// Draw the legends where they cover least: in the empty margin beside the image (the
    /// right one, or the left when a colour bar is on the right), clear of the corner text; when
    /// neither margin is wide enough, a compact form (title and swatches) in the lower-left
    /// corner above the W/L text.
    pub(super) fn draw_pane_legends(&self, painter: &egui::Painter, rect: Rect, img: Rect, color_bar: bool, legends: &[Legend]) {
        if legends.is_empty() || rect.width() < 220.0 || rect.height() < 200.0 {
            return;
        }
        let font = FontId::proportional(11.0);
        let tfont = FontId::proportional(12.0);
        let line = 15.0;
        let pad = 6.0;
        let text_w = |t: &str, f: &FontId| painter.layout_no_wrap(t.to_string(), f.clone(), Color32::WHITE).size().x;
        let need = |compact: bool| -> f32 {
            legends
                .iter()
                .map(|l| {
                    let mut w = text_w(&l.title, &tfont);
                    if !compact {
                        w = w.max(text_w(&l.sub, &font));
                    }
                    for (_, n) in &l.items {
                        w = w.max(16.0 + text_w(n, &font));
                    }
                    w + pad * 2.0
                })
                .fold(0.0, f32::max)
                .min(300.0)
        };
        let height = |compact: bool| -> f32 {
            legends.iter().map(|l| pad * 2.0 + line * (if compact { 1 } else { 2 } + l.items.len()) as f32 + 4.0).sum::<f32>() + 6.0 * (legends.len() - 1) as f32
        };
        // margins beside the image, inside the pane
        let img = img.intersect(rect);
        let free_r = (rect.right() - if color_bar { 70.0 } else { 0.0 }) - img.right();
        let free_l = img.left() - rect.left();
        let (top, bottom) = (rect.top() + 70.0, rect.bottom() - 60.0);
        let full = need(false);
        let (x, compact, y0) = if !color_bar && free_r >= full + 12.0 {
            (img.right() + 6.0, false, None)
        } else if free_l >= full + 12.0 {
            (rect.left() + 6.0, false, None)
        } else if free_r >= full + 12.0 {
            (img.right() + 6.0, false, None)
        } else {
            // compact, lower-left corner above the W/L lines
            (rect.left() + 6.0, true, Some(bottom - height(true)))
        };
        let width = need(compact);
        let total = height(compact);
        let mut y = y0.unwrap_or_else(|| (rect.center().y - total / 2.0).max(top)).max(top);
        for l in legends {
            let h = pad * 2.0 + line * (if compact { 1 } else { 2 } + l.items.len()) as f32;
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, h));
            if r.bottom() > bottom + 0.5 {
                break;
            }
            painter.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(12, 14, 18, if compact { 170 } else { 200 }));
            painter.rect_stroke(r, 4.0, Stroke::new(1.0_f32, Color32::from_gray(90)));
            let mut p = r.min + Vec2::new(pad, pad);
            let clip = painter.with_clip_rect(r.shrink(2.0));
            clip.text(p, Align2::LEFT_TOP, &l.title, tfont.clone(), Color32::from_rgb(255, 225, 150));
            p.y += line;
            if !compact {
                clip.text(p, Align2::LEFT_TOP, &l.sub, font.clone(), Color32::from_gray(185));
                p.y += line + 2.0;
            }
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
