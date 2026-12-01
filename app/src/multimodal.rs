//! Multi-axis muscle tissue classification from MRI: fat fraction (IDEAL IQ PDFF), R2*, and the
//! relative T1 / T2 signal (each ÷ the slice's muscle-level median) are combined per pixel by a
//! fixed rule, so the same inputs always give the same class and a confidence. This is a separate,
//! self-contained classifier; it does not change the single-axis PDFF/tissue/hematoma analyses.
//!
//! Axes and what each adds (any may be missing — the rule degrades gracefully):
//!   PDFF %   fat fraction        → fat vs fatty-muscle vs lean muscle (the main axis)
//!   R2* 1/s  signal decay        → cortical bone / mineral / iron (very high), excludes it from muscle
//!   T1 ratio fat is bright       → confirms fat; contradiction lowers confidence
//!   T2 ratio fluid is bright     → oedema / fluid when PDFF is low
//!
//! Reference signal levels (relative, muscle ≈ 1.0) and HU-free: all thresholds are estimated.

use egui::Color32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Class {
    /// air / noise (decided by the caller from the base image signal)
    Background = 0,
    /// fat: subcutaneous fat or fatty marrow (PDFF high)
    Fat = 1,
    /// muscle with fat infiltration (intermediate PDFF)
    FattyMuscle = 2,
    /// lean muscle (low PDFF)
    Muscle = 3,
    /// oedema / fluid / CSF (T2 high, PDFF low)
    Fluid = 4,
    /// cortical bone / mineral / iron (R2* very high, PDFF low)
    Bone = 5,
    /// the axes disagree (e.g. high PDFF but dark on T1)
    Uncertain = 6,
}

pub const ALL: [Class; 7] = [Class::Background, Class::Fat, Class::FattyMuscle, Class::Muscle, Class::Fluid, Class::Bone, Class::Uncertain];
pub const NCLASS: usize = 7;

impl Class {
    pub fn from_u8(v: u8) -> Class {
        ALL.get(v as usize).copied().unwrap_or(Class::Background)
    }
    pub fn name(self) -> &'static str {
        match self {
            Class::Background => "배경",
            Class::Fat => "지방",
            Class::FattyMuscle => "지방섞인근육",
            Class::Muscle => "정상근육",
            Class::Fluid => "부종·액체",
            Class::Bone => "뼈·광물질",
            Class::Uncertain => "불확실",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Class::Background => Color32::from_rgb(30, 30, 40),
            Class::Fat => Color32::from_rgb(245, 220, 90),
            Class::FattyMuscle => Color32::from_rgb(240, 150, 70),
            Class::Muscle => Color32::from_rgb(210, 70, 70),
            Class::Fluid => Color32::from_rgb(70, 190, 230),
            Class::Bone => Color32::from_rgb(235, 235, 245),
            Class::Uncertain => Color32::from_rgb(150, 150, 150),
        }
    }
    /// Counts as muscle for the muscle-quality summary.
    pub fn is_muscle(self) -> bool {
        matches!(self, Class::Muscle | Class::FattyMuscle)
    }
    pub fn shown(self) -> bool {
        self != Class::Background
    }
}

/// Per-pixel inputs (display units); any axis may be `None` when that series is absent.
#[derive(Clone, Copy, Default)]
pub struct Inputs {
    pub pdff: Option<f32>,
    pub r2: Option<f32>,
    /// T1 signal ÷ slice muscle-level median
    pub t1: Option<f32>,
    /// T2 signal ÷ slice muscle-level median
    pub t2: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub fat_pdff: f32,
    pub fatty_pdff: f32,
    pub bone_r2: f32,
    pub fluid_t2: f32,
    pub fluid_pdff: f32,
    /// T1 this much below muscle while PDFF says fat → contradiction
    pub t1_fat_min: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds { fat_pdff: 50.0, fatty_pdff: 10.0, bone_r2: 150.0, fluid_t2: 1.6, fluid_pdff: 15.0, t1_fat_min: 0.8 }
    }
}

impl Thresholds {
    pub fn sanitize(&mut self) {
        self.fatty_pdff = self.fatty_pdff.clamp(2.0, 45.0);
        self.fat_pdff = self.fat_pdff.clamp(self.fatty_pdff + 1.0, 95.0);
        self.bone_r2 = self.bone_r2.clamp(40.0, 1000.0);
        self.fluid_t2 = self.fluid_t2.clamp(1.1, 4.0);
        self.fluid_pdff = self.fluid_pdff.clamp(2.0, 40.0);
    }
}

pub struct Verdict {
    pub class: Class,
    /// 0..1
    pub confidence: f32,
}

/// Classify one foreground pixel. The caller decides Background from the base-image signal.
pub fn classify(inp: &Inputs, th: &Thresholds) -> Verdict {
    // 1. cortical bone / mineral: very fast decay and little fat
    if let Some(r2) = inp.r2 {
        if r2 > th.bone_r2 && inp.pdff.map(|p| p < 30.0).unwrap_or(true) {
            let conf = if inp.pdff.map(|p| p < 10.0).unwrap_or(false) { 0.9 } else { 0.7 };
            return Verdict { class: Class::Bone, confidence: conf };
        }
    }
    // 2. fluid / oedema: bright on T2, not fatty, not mineral
    if let Some(t2) = inp.t2 {
        if t2 > th.fluid_t2 && inp.pdff.map(|p| p < th.fluid_pdff).unwrap_or(true) && inp.r2.map(|r| r < th.bone_r2).unwrap_or(true) {
            return Verdict { class: Class::Fluid, confidence: if inp.pdff.is_some() { 0.8 } else { 0.5 } };
        }
    }
    // 3. fat fraction axis (main)
    if let Some(p) = inp.pdff {
        let base = if p >= th.fat_pdff {
            Class::Fat
        } else if p >= th.fatty_pdff {
            Class::FattyMuscle
        } else {
            Class::Muscle
        };
        // confidence from agreement with T1 (fat should be bright on T1)
        let mut conf = 0.85f32;
        if base == Class::Fat {
            if let Some(t1) = inp.t1 {
                if t1 < th.t1_fat_min {
                    return Verdict { class: Class::Uncertain, confidence: 0.4 };
                }
                conf = 0.95;
            }
        }
        if base == Class::Muscle {
            if let Some(t1) = inp.t1 {
                if t1 > 1.6 {
                    // bright on T1 but PDFF low: methaemoglobin / proteinaceous — not plain muscle
                    return Verdict { class: Class::Uncertain, confidence: 0.4 };
                }
            }
        }
        return Verdict { class: base, confidence: conf };
    }
    // 4. no PDFF: fall back to T1 / T2 only
    match (inp.t1, inp.t2) {
        (Some(t1), _) if t1 > 1.5 => Verdict { class: Class::Fat, confidence: 0.4 },
        (_, Some(t2)) if t2 > th.fluid_t2 => Verdict { class: Class::Fluid, confidence: 0.4 },
        (Some(_), _) | (_, Some(_)) => Verdict { class: Class::Muscle, confidence: 0.3 },
        _ => Verdict { class: Class::Uncertain, confidence: 0.0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inp(pdff: Option<f32>, r2: Option<f32>, t1: Option<f32>, t2: Option<f32>) -> Inputs {
        Inputs { pdff, r2, t1, t2 }
    }

    #[test]
    fn multiaxis_rules() {
        let th = Thresholds::default();
        assert_eq!(classify(&inp(Some(70.0), Some(40.0), Some(1.4), None), &th).class, Class::Fat);
        assert_eq!(classify(&inp(Some(25.0), Some(40.0), None, None), &th).class, Class::FattyMuscle);
        assert_eq!(classify(&inp(Some(4.0), Some(40.0), Some(1.0), Some(1.0)), &th).class, Class::Muscle);
        // R2* very high + low fat = bone, regardless of a muscle-ish PDFF
        assert_eq!(classify(&inp(Some(5.0), Some(300.0), None, None), &th).class, Class::Bone);
        // high T2, low fat = fluid
        assert_eq!(classify(&inp(Some(3.0), Some(20.0), Some(0.9), Some(2.2)), &th).class, Class::Fluid);
        // PDFF says fat but T1 dark -> uncertain
        assert_eq!(classify(&inp(Some(70.0), Some(30.0), Some(0.5), None), &th).class, Class::Uncertain);
        // no pdff, bright T1 -> fat (low confidence)
        let v = classify(&inp(None, None, Some(1.8), Some(1.0)), &th);
        assert_eq!(v.class, Class::Fat);
        assert!(v.confidence < 0.6);
        assert_eq!(classify(&inp(None, None, None, None), &th).class, Class::Uncertain);
    }
}
