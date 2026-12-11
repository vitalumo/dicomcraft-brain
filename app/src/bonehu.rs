//! Bone quality from CT attenuation — rules only, no UI.
//!
//! HU → fracture-risk zones (`ZONES`) and the literature cut-offs with their sources
//! (`EVIDENCE`) are kept here, so the CT Bone legend, the gauges and the heat colours always agree.

/// A risk zone of the gauge: HU below `upto` (the last one is open-ended).
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub upto: f64,
    pub key: &'static str,
    pub ko: &'static str,
    /// short words for patients and families
    pub plain: &'static str,
    pub rgb: (u8, u8, u8),
}

/// Trabecular HU zones for L1 (non-contrast, 120 kVp, adults). Sources (read in the abstracts
/// or full texts):
/// * Pickhardt 2013 (Ann Intern Med 158:588): L1 ≤ 160 HU 90 % sensitive, ≤ 110 HU 91 % specific
///   for DXA osteoporosis; ≥ 160 HU balanced cut-off for normal vs low BMD.
/// * Graffy 2017 (AJR): L1 ≤ 90 HU best cut-off for moderate/severe vertebral fracture
///   (sens 87 %, spec 84 %); prevalence 32.5 % at ≤ 90 HU and 49.2 % at ≤ 50 HU.
///   Lee 2018 (JBMR): L1 ≤ 90 HU → shorter fracture-free survival.
pub const ZONES: [Zone; 5] = [
    Zone { upto: 50.0, key: "vhigh", ko: "골절 위험 매우 높음", plain: "뼈가 매우 약함 — 골절 위험 매우 높음", rgb: (190, 30, 70) },
    Zone { upto: 90.0, key: "high", ko: "골절 위험 높음 (≤ 90)", plain: "뼈가 약함 — 골절 위험 높음", rgb: (230, 60, 50) },
    Zone { upto: 110.0, key: "op", ko: "골다공증 범위 (≤ 110)", plain: "골다공증 가능성 높음", rgb: (245, 130, 45) },
    Zone { upto: 160.0, key: "low", ko: "골감소 (110–160)", plain: "뼈가 다소 약함 — 주의", rgb: (240, 205, 70) },
    Zone { upto: f64::INFINITY, key: "normal", ko: "정상 가능성 높음 (≥ 160)", plain: "뼈 상태 양호", rgb: (80, 190, 120) },
];


/// Portal-venous contrast raises L1 trabecular HU by about 11 HU (Pickhardt 2016, Osteoporos Int).
pub const CONTRAST_SHIFT: f64 = 11.0;

pub fn zone_of(hu: f64) -> usize {
    ZONES.iter().position(|z| hu < z.upto).unwrap_or(ZONES.len() - 1)
}

/// Continuous heat colour for a HU value: deep red (≤ 40) → red → orange → yellow → green →
/// teal (≥ 260). The stops sit on the zone limits so a voxel's colour matches the gauge.
pub fn heat_rgb(hu: f64) -> (u8, u8, u8) {
    const STOPS: [(f64, (f64, f64, f64)); 8] = [
        (40.0, (120.0, 0.0, 50.0)),
        (65.0, (190.0, 30.0, 70.0)),
        (90.0, (230.0, 60.0, 50.0)),
        (110.0, (245.0, 130.0, 45.0)),
        (135.0, (245.0, 175.0, 55.0)),
        (160.0, (235.0, 225.0, 75.0)),
        (200.0, (85.0, 195.0, 115.0)),
        (260.0, (60.0, 160.0, 210.0)),
    ];
    if hu <= STOPS[0].0 {
        let c = STOPS[0].1;
        return (c.0 as u8, c.1 as u8, c.2 as u8);
    }
    for w in STOPS.windows(2) {
        let ((h0, c0), (h1, c1)) = (w[0], w[1]);
        if hu <= h1 {
            let f = (hu - h0) / (h1 - h0);
            let m = |a: f64, b: f64| (a + (b - a) * f).round().clamp(0.0, 255.0) as u8;
            return (m(c0.0, c1.0), m(c0.1, c1.1), m(c0.2, c1.2));
        }
    }
    let c = STOPS[STOPS.len() - 1].1;
    (c.0 as u8, c.1 as u8, c.2 as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_and_colours() {
        assert_eq!(ZONES[zone_of(40.0)].key, "vhigh");
        assert_eq!(ZONES[zone_of(60.0)].key, "high");
        assert_eq!(ZONES[zone_of(95.0)].key, "op");
        assert_eq!(ZONES[zone_of(140.0)].key, "low");
        assert_eq!(ZONES[zone_of(200.0)].key, "normal");
        assert_eq!(heat_rgb(-500.0), heat_rgb(40.0));
        assert_eq!(heat_rgb(1000.0), heat_rgb(260.0));
    }
}

/// One HU cut-off from the literature, shown on the gauge and listed under it in the CT Bone panel.
#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    pub hu: f64,
    /// what a value at or below `hu` means
    pub ko: &'static str,
    pub src: &'static str,
    /// 0 = bone density / fracture, 1 = surgery
    pub kind: u8,
}

/// Sorted by HU. Trabecular HU, mostly L1, non-contrast, 120 kVp.
pub const EVIDENCE: [Evidence; 11] = [
    Evidence { hu: 50.0, ko: "≤ 50: 중등도 이상 척추 골절 유병률 49 %", src: "Graffy 2017 AJR 209:491", kind: 0 },
    Evidence { hu: 80.0, ko: "L4 ≤ 80: 골다공증 (T ≤ −2.5 해당, L4 기준)", src: "Zou 2019 Eur Spine J 28:1758 (L1 110 · L2 100 · L3 85 · L4 80)", kind: 0 },
    Evidence { hu: 90.0, ko: "≤ 90: 골절 위험 높음 — 중등도 이상 척추 골절 최적 경계 (민감도 87 %, 특이도 84 %), 골절 없는 기간 짧음", src: "Graffy 2017 AJR · Lee 2018 JBMR 33:860", kind: 0 },
    Evidence { hu: 110.0, ko: "≤ 110: 골다공증 범위 (특이도 91 %)", src: "Pickhardt 2013 Ann Intern Med 158:588 · Zou 2019 (L1 110)", kind: 0 },
    Evidence { hu: 110.0, ko: "< 110: 척추경 나사 풀림 위험 ↑ (연구마다 110–130)", src: "Zou 2020 Eur Spine J (107 vs 130) · Bredow 2016 (116 vs 133)", kind: 1 },
    Evidence { hu: 114.9, ko: "UIV+1 < 114.9: PJK 위험 ↑; UIV·UIV+1 < 110이면 수술 전 3개월 이상 골형성 치료 권고", src: "Yoshie 2023 Medicina 59:1086 (PMC10305565)", kind: 1 },
    Evidence { hu: 120.0, ko: "UIV < 120: bony PJK 위험 5.7배 (최적 경계 122–122.8)", src: "Yao 2021 Spine · Mikula 2021 Oper Neurosurg · Yoshie 2023", kind: 1 },
    Evidence { hu: 132.0, ko: "< 132–135: 케이지 침강 위험 ↑ (TLIF 132, LLIF 135, OLIF 115–125)", src: "Mi 2017 Clin Spine Surg · Xi 2020 Neurosurg Focus · Ran 2022 Spine J", kind: 1 },
    Evidence { hu: 135.0, ko: "135: 골다공증 선별의 민감도·특이도 균형점", src: "Pickhardt 2013 Ann Intern Med", kind: 0 },
    Evidence { hu: 160.0, ko: "≤ 160: 골감소 이하 가능 (민감도 90 %); 넘으면 정상 가능성 높음", src: "Pickhardt 2013 Ann Intern Med", kind: 0 },
    Evidence { hu: 200.0, ko: "> 200: 골다공증 아님 (음성예측도 99 %)", src: "Pickhardt 2013 Ann Intern Med", kind: 0 },
];
