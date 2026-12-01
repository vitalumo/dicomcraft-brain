//! Tissue classes from CT Hounsfield units (HU): fixed thresholds applied pixel by pixel, so the
//! same image always colours the same way. Spine-focused labels (air, fat, fluid/CSF, muscle,
//! disc, bone, metal). HU cannot fully separate muscle / disc / skin — they overlap in the
//! 20–130 HU soft-tissue range — so the muscle/disc split is an adjustable guide, and skin is
//! soft tissue at the body surface (shown as muscle). Reference HU ranges: air ≈ −1000, fat ≈
//! −120 to −30, CSF/water ≈ 0–15, muscle ≈ 35–55, intervertebral disc ≈ 70–120, cancellous bone
//! ≈ 100–300, cortical bone > 300, metal/contrast ≫ 1000 (Hounsfield; standard radiology values).

use egui::Color32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Tissue {
    Air = 0,
    Fat = 1,
    /// CSF / water / simple fluid
    Fluid = 2,
    /// muscle / skin / other soft tissue
    Muscle = 3,
    /// intervertebral disc (upper soft-tissue HU)
    Disc = 4,
    Bone = 5,
    /// metal / contrast / very dense
    Metal = 6,
}

pub const ALL: [Tissue; 7] = [Tissue::Air, Tissue::Fat, Tissue::Fluid, Tissue::Muscle, Tissue::Disc, Tissue::Bone, Tissue::Metal];
pub const NCLASS: usize = 7;

impl Tissue {
    pub fn from_u8(v: u8) -> Tissue {
        ALL.get(v as usize).copied().unwrap_or(Tissue::Air)
    }
    pub fn name(self) -> &'static str {
        match self {
            Tissue::Air => "공기",
            Tissue::Fat => "지방",
            Tissue::Fluid => "액체·CSF",
            Tissue::Muscle => "근육·연부조직",
            Tissue::Disc => "디스크",
            Tissue::Bone => "뼈",
            Tissue::Metal => "금속·조영제",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Tissue::Air => Color32::from_rgb(30, 30, 40),
            Tissue::Fat => Color32::from_rgb(245, 220, 90),
            Tissue::Fluid => Color32::from_rgb(70, 190, 230),
            Tissue::Muscle => Color32::from_rgb(210, 70, 70),
            Tissue::Disc => Color32::from_rgb(90, 210, 120),
            Tissue::Bone => Color32::from_rgb(235, 235, 245),
            Tissue::Metal => Color32::from_rgb(220, 80, 220),
        }
    }
    /// Is this drawn over the image (air is left clear).
    pub fn shown(self) -> bool {
        self != Tissue::Air
    }
}

/// HU cut-offs between the classes (ascending). Adjustable; defaults are standard radiology values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HuBreaks {
    pub air_fat: f64,
    pub fat_fluid: f64,
    pub fluid_muscle: f64,
    pub muscle_disc: f64,
    pub disc_bone: f64,
    pub bone_metal: f64,
}

impl Default for HuBreaks {
    fn default() -> Self {
        HuBreaks { air_fat: -300.0, fat_fluid: -30.0, fluid_muscle: 18.0, muscle_disc: 60.0, disc_bone: 130.0, bone_metal: 1000.0 }
    }
}

impl HuBreaks {
    pub fn sanitize(&mut self) {
        let b = [self.air_fat, self.fat_fluid, self.fluid_muscle, self.muscle_disc, self.disc_bone, self.bone_metal];
        let mut s = b;
        for i in 1..s.len() {
            if s[i] <= s[i - 1] {
                s[i] = s[i - 1] + 1.0;
            }
        }
        [self.air_fat, self.fat_fluid, self.fluid_muscle, self.muscle_disc, self.disc_bone, self.bone_metal] = s;
    }
    pub fn classify(&self, hu: f64) -> Tissue {
        if !hu.is_finite() {
            Tissue::Air
        } else if hu < self.air_fat {
            Tissue::Air
        } else if hu < self.fat_fluid {
            Tissue::Fat
        } else if hu < self.fluid_muscle {
            Tissue::Fluid
        } else if hu < self.muscle_disc {
            Tissue::Muscle
        } else if hu < self.disc_bone {
            Tissue::Disc
        } else if hu < self.bone_metal {
            Tissue::Bone
        } else {
            Tissue::Metal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hu_classes() {
        let b = HuBreaks::default();
        assert_eq!(b.classify(-1000.0), Tissue::Air);
        assert_eq!(b.classify(-90.0), Tissue::Fat);
        assert_eq!(b.classify(5.0), Tissue::Fluid);
        assert_eq!(b.classify(45.0), Tissue::Muscle);
        assert_eq!(b.classify(90.0), Tissue::Disc);
        assert_eq!(b.classify(400.0), Tissue::Bone);
        assert_eq!(b.classify(3000.0), Tissue::Metal);
        assert_eq!(b.classify(f64::NAN), Tissue::Air);
        let mut bad = HuBreaks { air_fat: 100.0, fat_fluid: 50.0, fluid_muscle: 0.0, muscle_disc: -10.0, disc_bone: -20.0, bone_metal: -30.0 };
        bad.sanitize();
        assert!(bad.air_fat < bad.fat_fluid && bad.fat_fluid < bad.fluid_muscle && bad.disc_bone < bad.bone_metal);
    }
}
