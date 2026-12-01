//! Hemorrhage age from T1- and T2-weighted signal: a fixed rule table, applied pixel by pixel.
//!
//! Each pixel's T1 and T2 signal is divided by the signal of a reference tissue (normal muscle
//! drawn by the user, or the slice median) and graded hyper / iso / hypo. The pair of grades is
//! looked up in the classic table of blood breakdown products (Bradley, Radiology 1993;
//! Osborn's Brain): the same input always gives the same answer, nothing is learnt or random.
//!
//! | stage           | age (brain ICH) | haemoglobin           | T1          | T2    |
//! |-----------------|-----------------|-----------------------|-------------|-------|
//! | hyperacute      | < 24 h          | oxy-Hb, in cells      | iso / hypo  | hyper |
//! | acute           | 1–3 d           | deoxy-Hb, in cells    | iso / hypo  | hypo  |
//! | early subacute  | 3–7 d           | met-Hb, in cells      | hyper       | hypo  |
//! | late subacute   | 1–4 wk          | met-Hb, free          | hyper       | hyper |
//! | chronic         | > 4 wk          | hemosiderin / ferritin| hypo        | hypo  |
//!
//! Known look-alikes (reported with the result): hyperacute = fluid / oedema pattern,
//! late subacute = fat pattern (fat is excluded when a Dixon / IDEAL IQ image of the same plane
//! exists), chronic = cortical bone / tendon / air. Acute and chronic are told apart only by how
//! low T1 is (mildly vs markedly), so their border is the least certain.

use egui::Color32;

/// T1 grade against the reference tissue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum T1Grade {
    Hyper,
    Iso,
    /// slightly low ("grey" in the stage chart: hyperacute / acute)
    MildHypo,
    /// markedly low ("black": chronic hemosiderin, fluid)
    MarkedHypo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum T2Grade {
    Hyper,
    Iso,
    Hypo,
}

impl T1Grade {
    pub fn name(self) -> &'static str {
        match self {
            T1Grade::Hyper => "높음",
            T1Grade::Iso => "같음",
            T1Grade::MildHypo => "약간 낮음",
            T1Grade::MarkedHypo => "매우 낮음",
        }
    }
}

impl T2Grade {
    pub fn name(self) -> &'static str {
        match self {
            T2Grade::Hyper => "높음",
            T2Grade::Iso => "같음",
            T2Grade::Hypo => "낮음",
        }
    }
}

/// Result for one pixel. The numbering is stable (stored per pixel as u8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Class {
    /// air / noise: no signal on either image
    Background = 0,
    /// fat (Dixon / IDEAL IQ fat fraction above the cut-off)
    Fat = 1,
    /// close to the reference tissue on both images
    Normal = 2,
    /// a combination the table does not cover
    Indeterminate = 3,
    /// T1 markedly low, T2 high: fluid, oedema, chronic cavity
    Fluid = 4,
    Hyperacute = 5,
    Acute = 6,
    EarlySubacute = 7,
    LateSubacute = 8,
    Chronic = 9,
}

pub const NCLASS: usize = 10;

pub const ALL: [Class; NCLASS] = [
    Class::Background,
    Class::Fat,
    Class::Normal,
    Class::Indeterminate,
    Class::Fluid,
    Class::Hyperacute,
    Class::Acute,
    Class::EarlySubacute,
    Class::LateSubacute,
    Class::Chronic,
];

/// The five hemorrhage stages, youngest first.
pub const STAGES: [Class; 5] = [Class::Hyperacute, Class::Acute, Class::EarlySubacute, Class::LateSubacute, Class::Chronic];

impl Class {
    pub fn from_u8(v: u8) -> Class {
        ALL.get(v as usize).copied().unwrap_or(Class::Background)
    }
    pub fn is_stage(self) -> bool {
        STAGES.contains(&self)
    }
    pub fn name(self) -> &'static str {
        match self {
            Class::Background => "배경 (신호 없음)",
            Class::Fat => "지방",
            Class::Normal => "기준 조직과 비슷",
            Class::Indeterminate => "판정 보류",
            Class::Fluid => "액체·부종·만성 공동",
            Class::Hyperacute => "초급성",
            Class::Acute => "급성",
            Class::EarlySubacute => "초기 아급성",
            Class::LateSubacute => "후기 아급성",
            Class::Chronic => "만성",
        }
    }
    pub fn english(self) -> &'static str {
        match self {
            Class::Background => "Background",
            Class::Fat => "Fat",
            Class::Normal => "Normal-like",
            Class::Indeterminate => "Indeterminate",
            Class::Fluid => "Fluid / edema",
            Class::Hyperacute => "Hyperacute",
            Class::Acute => "Acute",
            Class::EarlySubacute => "Early subacute",
            Class::LateSubacute => "Late subacute",
            Class::Chronic => "Chronic",
        }
    }
    /// Typical age (brain hemorrhage; elsewhere the timing is less reliable).
    pub fn age(self) -> &'static str {
        match self {
            Class::Hyperacute => "24시간 이내",
            Class::Acute => "1–3일",
            Class::EarlySubacute => "3–7일",
            Class::LateSubacute => "1–4주",
            Class::Chronic => "4주 이상",
            _ => "",
        }
    }
    pub fn hemoglobin(self) -> &'static str {
        match self {
            Class::Hyperacute => "옥시헤모글로빈 (적혈구 안)",
            Class::Acute => "디옥시헤모글로빈 (적혈구 안)",
            Class::EarlySubacute => "메트헤모글로빈 (적혈구 안)",
            Class::LateSubacute => "메트헤모글로빈 (적혈구 밖)",
            Class::Chronic => "헤모시데린·페리틴",
            _ => "",
        }
    }
    /// Expected pattern as in the stage chart: (T1, T2, FLAIR).
    pub fn pattern(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Class::Hyperacute => ("등~저", "고", "고"),
            Class::Acute => ("등~저", "저", "저"),
            Class::EarlySubacute => ("고", "저", "저"),
            Class::LateSubacute => ("고", "고", "고"),
            Class::Chronic => ("저", "저", "저"),
            Class::Fluid => ("매우 저", "고", "-"),
            _ => ("", "", ""),
        }
    }
    /// What else gives the same signal pattern.
    pub fn look_alike(self) -> &'static str {
        match self {
            Class::Hyperacute => "부종·액체와 신호가 같습니다",
            Class::Acute => "만성(헤모시데린)과는 T1이 얼마나 낮은지로만 구별됩니다",
            Class::EarlySubacute => "",
            Class::LateSubacute => "지방과 신호가 같습니다 (Dixon·IDEAL IQ가 있으면 지방은 자동 제외)",
            Class::Chronic => "뼈 겉질·힘줄·공기·석회화와 신호가 같습니다",
            Class::Fluid => "출혈 단계가 아닙니다 (뇌척수액·부종·만성 공동)",
            _ => "",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Class::Hyperacute => Color32::from_rgb(255, 70, 70),
            Class::Acute => Color32::from_rgb(200, 60, 200),
            Class::EarlySubacute => Color32::from_rgb(255, 150, 40),
            Class::LateSubacute => Color32::from_rgb(255, 230, 70),
            Class::Chronic => Color32::from_rgb(60, 150, 255),
            Class::Fluid => Color32::from_rgb(90, 210, 200),
            Class::Indeterminate => Color32::from_rgb(150, 150, 150),
            Class::Normal => Color32::from_rgb(110, 110, 110),
            Class::Fat => Color32::from_rgb(200, 190, 140),
            Class::Background => Color32::from_rgb(40, 40, 40),
        }
    }
}

/// Cut-offs on (pixel signal / reference tissue signal). Estimated defaults, adjustable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    /// T1 at or above this = high
    pub t1_hyper: f32,
    /// T1 below this = low (mildly)
    pub t1_iso_low: f32,
    /// T1 below this = markedly low
    pub t1_marked: f32,
    /// T2 at or above this = high
    pub t2_hyper: f32,
    /// T2 below this = low
    pub t2_hypo: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds { t1_hyper: 1.25, t1_iso_low: 0.80, t1_marked: 0.50, t2_hyper: 1.25, t2_hypo: 0.80 }
    }
}

impl Thresholds {
    /// Keep the cut-offs in a sensible order after editing.
    pub fn sanitize(&mut self) {
        self.t1_marked = self.t1_marked.clamp(0.05, 0.95);
        self.t1_iso_low = self.t1_iso_low.clamp(self.t1_marked + 0.01, 0.99);
        self.t1_hyper = self.t1_hyper.clamp(1.01, 5.0);
        self.t2_hypo = self.t2_hypo.clamp(0.05, 0.99);
        self.t2_hyper = self.t2_hyper.clamp(1.01, 5.0);
    }
    pub fn t1(&self, r: f32) -> T1Grade {
        if r >= self.t1_hyper {
            T1Grade::Hyper
        } else if r >= self.t1_iso_low {
            T1Grade::Iso
        } else if r >= self.t1_marked {
            T1Grade::MildHypo
        } else {
            T1Grade::MarkedHypo
        }
    }
    pub fn t2(&self, r: f32) -> T2Grade {
        if r >= self.t2_hyper {
            T2Grade::Hyper
        } else if r >= self.t2_hypo {
            T2Grade::Iso
        } else {
            T2Grade::Hypo
        }
    }
}

/// The rule table (T1 grade, T2 grade) -> class.
pub fn rule(t1: T1Grade, t2: T2Grade) -> Class {
    use T1Grade as A;
    use T2Grade as B;
    match (t1, t2) {
        (A::Iso | A::MildHypo, B::Hyper) => Class::Hyperacute,
        (A::Iso | A::MildHypo, B::Hypo) => Class::Acute,
        (A::Hyper, B::Hypo) => Class::EarlySubacute,
        (A::Hyper, B::Hyper) => Class::LateSubacute,
        (A::MarkedHypo, B::Hypo) => Class::Chronic,
        (A::MarkedHypo, B::Hyper) => Class::Fluid,
        (A::Iso, B::Iso) => Class::Normal,
        (A::Hyper | A::MildHypo | A::MarkedHypo, B::Iso) => Class::Indeterminate,
    }
}

/// Classify one pixel from its signal ratios to the reference tissue.
pub fn classify(r1: f32, r2: f32, th: &Thresholds) -> Class {
    if !r1.is_finite() || !r2.is_finite() {
        return Class::Background;
    }
    rule(th.t1(r1), th.t2(r2))
}

/// 3 x 3 median filter (edges use the pixels that exist); removes single-pixel noise so the map
/// is not speckled, and is itself deterministic.
pub fn median3(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; v.len()];
    let mut buf = [0.0f32; 9];
    for y in 0..h {
        for x in 0..w {
            let mut n = 0;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                    if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                        let s = v[yy as usize * w + xx as usize];
                        if s.is_finite() {
                            buf[n] = s;
                            n += 1;
                        }
                    }
                }
            }
            out[y * w + x] = if n == 0 {
                f32::NAN
            } else {
                let b = &mut buf[..n];
                b.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                b[n / 2]
            };
        }
    }
    out
}

/// q-th quantile (0..1) of the finite values; NaN when there are none.
pub fn quantile(v: &[f32], q: f64) -> f32 {
    let mut s: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return f32::NAN;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    s[((s.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule table reproduces the stage chart (T1 / T2 columns).
    #[test]
    fn table_matches_stage_chart() {
        let th = Thresholds::default();
        // grey T1, white T2
        assert_eq!(classify(0.9, 2.0, &th), Class::Hyperacute);
        assert_eq!(classify(0.6, 2.0, &th), Class::Hyperacute);
        // grey T1, black T2
        assert_eq!(classify(0.9, 0.4, &th), Class::Acute);
        assert_eq!(classify(0.6, 0.4, &th), Class::Acute);
        // white T1, black T2
        assert_eq!(classify(1.8, 0.4, &th), Class::EarlySubacute);
        // white T1, white T2
        assert_eq!(classify(1.8, 2.0, &th), Class::LateSubacute);
        // black T1, black T2
        assert_eq!(classify(0.3, 0.4, &th), Class::Chronic);
        // not a stage
        assert_eq!(classify(0.3, 2.0, &th), Class::Fluid);
        assert_eq!(classify(1.0, 1.0, &th), Class::Normal);
        assert_eq!(classify(1.8, 1.0, &th), Class::Indeterminate);
        assert_eq!(classify(f32::NAN, 1.0, &th), Class::Background);
        // every grade pair has exactly one answer, and stages come out in age order
        for (i, c) in STAGES.iter().enumerate() {
            assert_eq!(Class::from_u8(*c as u8), *c);
            assert_eq!(*c as usize, 5 + i);
        }
    }

    #[test]
    fn thresholds_edges() {
        let th = Thresholds::default();
        assert_eq!(th.t1(1.25), T1Grade::Hyper);
        assert_eq!(th.t1(0.80), T1Grade::Iso);
        assert_eq!(th.t1(0.50), T1Grade::MildHypo);
        assert_eq!(th.t1(0.49), T1Grade::MarkedHypo);
        assert_eq!(th.t2(0.79), T2Grade::Hypo);
        let mut bad = Thresholds { t1_hyper: 0.5, t1_iso_low: 0.2, t1_marked: 0.9, t2_hyper: 0.1, t2_hypo: 3.0 };
        bad.sanitize();
        assert!(bad.t1_marked < bad.t1_iso_low && bad.t1_iso_low < 1.0 && bad.t1_hyper > 1.0);
        assert!(bad.t2_hypo < 1.0 && bad.t2_hyper > 1.0);
    }

    #[test]
    fn median_removes_speck() {
        let mut v = vec![1.0f32; 25];
        v[12] = 100.0;
        let m = median3(&v, 5, 5);
        assert_eq!(m[12], 1.0);
        assert_eq!(quantile(&[3.0, 1.0, 2.0], 0.5), 2.0);
    }
}
