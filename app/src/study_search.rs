//! Finding studies among everything opened (several CDs, DVDs, folders): kinds of examination
//! (MRI, CT, X-ray, 초음파, EKG …) and parts of the body (흉부, 뇌, 척추 …), picked from buttons
//! or typed in Korean or English, plus free text (hospital, date, description, patient, disc).
//!
//! - Buttons of one row are alternatives (CT or MRI); the rows and every typed word must all
//!   hold (CT or MRI, and 흉부, and "2023").
//! - A typed word that names a keyword ("mri", "엠알", "x-ray", "엑스레이", "ekg", "심전도",
//!   "chest", "흉부" …) counts as that keyword; "cxr", "ccta", "심초음파" stand for two at once;
//!   "흉부ct" is read as 흉부 + CT. Any other word is looked for as plain text.
//! - A keyword is found in the series' modality and Body Part Examined, and as a whole word in
//!   the series and study descriptions ("CT" does not match "SECTION"); Korean words anywhere.
//! - Matching is by series: a study matches when at least one of its series meets every
//!   condition (words found in the study's own description count for all its series).
//!
//! Pure functions over the library's types, so they are tested without a window.

use crate::library::{Patient, Study};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// kind of examination
    Kind,
    /// part of the body
    Part,
}

pub struct Keyword {
    pub label: &'static str,
    pub tip: &'static str,
    pub group: Group,
    /// DICOM modalities (0008,0060)
    modalities: &'static [&'static str],
    /// Body Part Examined values (0018,0015)
    parts: &'static [&'static str],
    /// words in descriptions: ASCII ones as whole words, Korean ones anywhere (upper case)
    words: &'static [&'static str],
    /// what a person may type for it (lower case)
    aliases: &'static [&'static str],
}

pub const KEYWORDS: &[Keyword] = &[
    Keyword {
        label: "MRI",
        tip: "MR 영상 (자기공명). 입력: mri, mr, 엠알, 자기공명",
        group: Group::Kind,
        modalities: &["MR"],
        parts: &[],
        words: &["MRI", "MR", "MRA", "MRCP", "자기공명"],
        aliases: &["mri", "mr", "mra", "mrcp", "엠알", "엠알아이", "자기공명", "자기공명영상"],
    },
    Keyword {
        label: "CT",
        tip: "CT 영상. 입력: ct, cta, 씨티, 전산화단층",
        group: Group::Kind,
        modalities: &["CT"],
        parts: &[],
        words: &["CT", "CTA", "HRCT", "LDCT", "CCTA"],
        aliases: &["ct", "cta", "씨티", "시티", "전산화단층", "컴퓨터단층", "hrct", "ldct", "ccta"],
    },
    Keyword {
        label: "X-ray",
        tip: "단순(일반) 방사선 촬영 CR·DX. 입력: x-ray, xray, 엑스레이, 단순촬영, cxr",
        group: Group::Kind,
        modalities: &["CR", "DX", "RG", "PX", "DR", "IO"],
        parts: &[],
        words: &["X-RAY", "XRAY", "X RAY", "RADIOGRAPH", "RADIOGRAPHY", "일반촬영", "단순촬영", "엑스레이", "방사선촬영"],
        aliases: &["x-ray", "xray", "x선", "엑스레이", "엑스선", "단순촬영", "일반촬영", "cr", "dx", "xr", "방사선", "방사선촬영", "radiograph", "cxr"],
    },
    Keyword {
        label: "초음파",
        tip: "초음파 (US). 입력: us, 초음파, sono, echo, 심초음파",
        group: Group::Kind,
        modalities: &["US", "IVUS"],
        parts: &[],
        words: &["US", "USG", "ULTRASOUND", "SONO", "SONOGRAPHY", "DOPPLER", "ECHOCARDIOGRAPHY", "초음파"],
        aliases: &["us", "usg", "초음파", "소노", "sono", "ultrasound", "echo", "에코", "doppler", "도플러", "심초음파"],
    },
    Keyword {
        label: "EKG",
        tip: "심전도 (ECG 파형, 심전도 그림). 입력: ekg, ecg, 심전도, holter",
        group: Group::Kind,
        modalities: &["ECG", "HD"],
        parts: &[],
        words: &["ECG", "EKG", "ELECTROCARDIOGRAM", "ELECTROCARDIOGRAPHY", "HOLTER", "12LEAD", "12-LEAD", "12 LEAD", "심전도", "홀터"],
        aliases: &["ekg", "ecg", "심전도", "holter", "홀터", "12lead", "12-lead"],
    },
    Keyword {
        label: "유방촬영",
        tip: "유방 X선 촬영 (MG). 입력: mammo, 유방촬영",
        group: Group::Kind,
        modalities: &["MG"],
        parts: &[],
        words: &["MAMMO", "MAMMOGRAPHY", "MAMMOGRAM", "유방촬영"],
        aliases: &["mammo", "mammography", "mammogram", "mg", "유방촬영", "맘모"],
    },
    Keyword {
        label: "혈관조영",
        tip: "혈관조영·투시 (XA, RF). 입력: angio, 혈관조영, 투시",
        group: Group::Kind,
        modalities: &["XA", "RF"],
        parts: &[],
        words: &["ANGIO", "ANGIOGRAPHY", "FLUORO", "FLUOROSCOPY", "혈관조영", "조영술", "투시"],
        aliases: &["angio", "angiography", "xa", "rf", "혈관조영", "조영술", "투시", "fluoro", "fluoroscopy"],
    },
    Keyword {
        label: "PET·핵의학",
        tip: "PET, 핵의학 (PT, NM). 입력: pet, 핵의학, spect, 뼈스캔",
        group: Group::Kind,
        modalities: &["PT", "NM"],
        parts: &[],
        words: &["PET", "SPECT", "SCINTIGRAPHY", "BONE SCAN", "핵의학", "신티"],
        aliases: &["pet", "pet-ct", "petct", "nm", "핵의학", "spect", "뼈스캔", "bonescan", "신티", "scintigraphy"],
    },
    Keyword {
        label: "골밀도",
        tip: "골밀도 (BMD, DEXA). 입력: bmd, dexa, 골밀도",
        group: Group::Kind,
        modalities: &["BMD"],
        parts: &[],
        words: &["BMD", "DEXA", "DXA", "DENSITOMETRY", "BONE DENSITY", "골밀도"],
        aliases: &["bmd", "dexa", "dxa", "골밀도", "골다공증"],
    },
    Keyword {
        label: "흉부",
        tip: "흉부·폐 (Chest). 입력: chest, 흉부, 가슴, 폐, lung, cxr",
        group: Group::Part,
        modalities: &[],
        parts: &["CHEST", "THORAX", "LUNG", "RIB", "RIBS", "STERNUM"],
        words: &["CHEST", "THORAX", "LUNG", "LUNGS", "PULMONARY", "CXR", "흉부", "가슴", "흉곽"],
        aliases: &["chest", "흉부", "가슴", "폐", "lung", "lungs", "thorax", "cxr", "흉곽", "hrct", "ldct"],
    },
    Keyword {
        label: "뇌·머리",
        tip: "뇌·머리 (Brain, Head). 입력: brain, head, 뇌, 머리, 두부",
        group: Group::Part,
        modalities: &[],
        parts: &["HEAD", "BRAIN", "SKULL"],
        words: &["BRAIN", "HEAD", "SKULL", "CEREBRAL", "CRANIAL", "뇌", "두부", "머리", "두개"],
        aliases: &["brain", "head", "뇌", "머리", "두부", "skull", "두개", "두개골"],
    },
    Keyword {
        label: "척추",
        tip: "척추 (Spine: 경추·흉추·요추). 입력: spine, 척추, 요추, l-spine, lumbar, 허리",
        group: Group::Part,
        modalities: &[],
        parts: &["SPINE", "CSPINE", "TSPINE", "LSPINE", "SSPINE", "COCCYX", "WHOLESPINE"],
        words: &["SPINE", "CSPINE", "TSPINE", "LSPINE", "LUMBAR", "CERVICAL", "SACRUM", "COCCYX", "L-S", "척추", "요추", "경추", "흉추", "천추", "미추", "척수"],
        aliases: &["spine", "척추", "요추", "경추", "흉추", "천추", "l-spine", "c-spine", "t-spine", "lspine", "cspine", "tspine", "lumbar", "cervical", "척수", "허리"],
    },
    Keyword {
        label: "복부",
        tip: "복부 (Abdomen: 간·신장·췌장). 입력: abdomen, abd, 복부, 배, liver, 간",
        group: Group::Part,
        modalities: &[],
        parts: &["ABDOMEN", "ABD", "LIVER", "KIDNEY", "PANCREAS", "GALLBLADDER", "STOMACH", "BOWEL", "ABDOMENPELVIS"],
        words: &["ABDOMEN", "ABD", "ABDOMINAL", "LIVER", "KIDNEY", "KIDNEYS", "RENAL", "PANCREAS", "GALLBLADDER", "MRCP", "복부", "췌장", "담낭"],
        aliases: &["abdomen", "abd", "복부", "배", "liver", "간", "kidney", "신장", "콩팥", "pancreas", "췌장", "담낭", "mrcp"],
    },
    Keyword {
        label: "골반·고관절",
        tip: "골반·고관절 (Pelvis, Hip). 입력: pelvis, hip, 골반, 고관절",
        group: Group::Part,
        modalities: &[],
        parts: &["PELVIS", "HIP"],
        words: &["PELVIS", "PELVIC", "HIP", "HIPS", "골반", "고관절"],
        aliases: &["pelvis", "pelvic", "hip", "골반", "고관절", "엉덩이"],
    },
    Keyword {
        label: "팔다리",
        tip: "팔·다리·관절 (무릎, 어깨, 손목, 발목 …). 입력: knee, 무릎, shoulder, 어깨, 관절",
        group: Group::Part,
        modalities: &[],
        parts: &["KNEE", "SHOULDER", "ELBOW", "WRIST", "HAND", "ANKLE", "FOOT", "LEG", "ARM", "EXTREMITY", "FEMUR", "TIBIA", "HUMERUS", "FOREARM", "FINGER", "TOE", "CLAVICLE"],
        words: &[
            "KNEE", "SHOULDER", "ELBOW", "WRIST", "HAND", "HANDS", "ANKLE", "FOOT", "FEET", "LEG", "ARM", "FEMUR", "TIBIA", "FIBULA", "HUMERUS", "FOREARM", "FINGER", "TOE",
            "CLAVICLE", "무릎", "어깨", "팔꿈치", "손목", "손가락", "발목", "발가락", "대퇴", "정강",
        ],
        aliases: &["knee", "shoulder", "elbow", "wrist", "hand", "ankle", "foot", "무릎", "어깨", "팔꿈치", "손목", "손", "발목", "발", "팔", "다리", "관절", "extremity"],
    },
    Keyword {
        label: "심장",
        tip: "심장 (Heart, Cardiac, 관상동맥). 입력: heart, cardiac, 심장, coronary, ccta, 심초음파",
        group: Group::Part,
        modalities: &[],
        parts: &["HEART", "CARDIAC", "CORONARY"],
        words: &["HEART", "CARDIAC", "CORONARY", "CCTA", "ECHOCARDIOGRAPHY", "심장", "관상동맥", "심초음파"],
        aliases: &["heart", "cardiac", "심장", "coronary", "관상동맥", "ccta", "심초음파"],
    },
];

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Query {
    /// buttons pressed in the kind row (indices into KEYWORDS)
    pub kinds: Vec<usize>,
    /// buttons pressed in the body-part row
    pub parts: Vec<usize>,
    pub text: String,
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.parts.is_empty() && self.text.trim().is_empty()
    }
    pub fn has(&self, k: usize) -> bool {
        self.kinds.contains(&k) || self.parts.contains(&k)
    }
    /// Press or release a button.
    pub fn toggle(&mut self, k: usize) {
        let v = match KEYWORDS[k].group {
            Group::Kind => &mut self.kinds,
            Group::Part => &mut self.parts,
        };
        match v.iter().position(|x| *x == k) {
            Some(i) => {
                v.remove(i);
            }
            None => v.push(k),
        }
    }
    pub fn clear(&mut self) {
        *self = Query::default();
    }
    /// "CT 또는 MRI · 흉부 · \"2023\""
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for v in [&self.kinds, &self.parts] {
            if !v.is_empty() {
                parts.push(v.iter().map(|k| KEYWORDS[*k].label).collect::<Vec<_>>().join(" 또는 "));
            }
        }
        if !self.text.trim().is_empty() {
            parts.push(format!("\"{}\"", self.text.trim()));
        }
        parts.join(" · ")
    }
}

/// Typed text as people write it: "x ray" / "X-Ray" -> "x-ray", "pet ct" -> "pet-ct".
fn normalize(text: &str) -> String {
    let mut t = text.to_lowercase();
    for (a, b) in [("x ray", "x-ray"), ("x선 ", "x선 "), ("pet ct", "pet-ct"), ("12 lead", "12lead"), ("l spine", "l-spine"), ("c spine", "c-spine"), ("t spine", "t-spine")] {
        t = t.replace(a, b);
    }
    t
}

fn aliases_of(t: &str) -> Vec<usize> {
    KEYWORDS.iter().enumerate().filter(|(_, k)| k.aliases.contains(&t)).map(|(i, _)| i).collect()
}

/// The typed text split into words, each with the keywords it was understood as (empty: looked
/// for as plain text).
pub fn tokens(text: &str) -> Vec<(String, Vec<usize>)> {
    normalize(text)
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '+' | '/' | '|'))
        .filter(|t| !t.is_empty())
        .map(|t| {
            let mut ks = aliases_of(t);
            if ks.is_empty() {
                // two keywords written together: "흉부ct", "brainmri"
                for (i, _) in t.char_indices().skip(1) {
                    let (a, b) = (aliases_of(&t[..i]), aliases_of(&t[i..]));
                    if !a.is_empty() && !b.is_empty() {
                        ks = a.into_iter().chain(b).collect();
                        break;
                    }
                }
            }
            ks.dedup();
            (t.to_string(), ks)
        })
        .collect()
}

/// Does `hay` (upper case) contain `w`: as a whole word when `w` is ASCII ("CT" in "CT CHEST",
/// "흉부CT", "L-SPINE" but not in "SECTION"), anywhere when it is Korean.
fn has_word(hay: &str, w: &str) -> bool {
    if !w.is_ascii() {
        return hay.contains(w);
    }
    let hb = hay.as_bytes();
    let mut from = 0;
    while let Some(pos) = hay[from..].find(w) {
        let (i, j) = (from + pos, from + pos + w.len());
        let before = i == 0 || !hb[i - 1].is_ascii_alphanumeric();
        let after = j >= hb.len() || !hb[j].is_ascii_alphanumeric();
        if before && after {
            return true;
        }
        from = i + 1;
    }
    false
}

/// Series of a study that a keyword finds (all of them when the study's description has it).
pub fn keyword_hits(k: usize, s: &Study) -> Vec<bool> {
    let kw = &KEYWORDS[k];
    let n = s.series.len();
    let desc = s.desc.to_uppercase();
    if kw.words.iter().any(|w| has_word(&desc, w)) {
        return vec![true; n];
    }
    s.series
        .iter()
        .map(|r| {
            let m = r.modality.trim().to_uppercase();
            let bp = r.body_part.trim().to_uppercase();
            let d = r.desc.to_uppercase();
            kw.modalities.contains(&m.as_str())
                || (!bp.is_empty() && (kw.parts.contains(&bp.as_str()) || kw.words.iter().any(|w| has_word(&bp, w))))
                || kw.words.iter().any(|w| has_word(&d, w))
        })
        .collect()
}

/// Series a plain word finds: everything when the study (description, hospital, date, disc,
/// patient) has it, else the series whose description, modality or body part has it.
fn text_hits(t: &str, p: &Patient, s: &Study) -> Vec<bool> {
    let n = s.series.len();
    let t = t.to_uppercase();
    let d = s.date.trim();
    let dates = if d.len() == 8 { vec![format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]), format!("{}.{}.{}", &d[0..4], &d[4..6], &d[6..8])] } else { vec![] };
    let study_level = [s.desc.as_str(), s.institution.as_str(), s.source.as_str(), p.name.as_str(), p.id.as_str(), d]
        .iter()
        .map(|x| x.to_uppercase())
        .chain(dates)
        .any(|x| x.contains(&t));
    if study_level {
        return vec![true; n];
    }
    s.series
        .iter()
        .map(|r| [r.desc.as_str(), r.modality.as_str(), r.body_part.as_str()].iter().any(|x| x.to_uppercase().contains(&t)))
        .collect()
}

fn union(n: usize, sets: impl Iterator<Item = Vec<bool>>) -> Vec<bool> {
    let mut out = vec![false; n];
    for v in sets {
        for (o, x) in out.iter_mut().zip(v) {
            *o |= x;
        }
    }
    out
}

/// Which series of the study match (empty: the study does not). With no query, all of them.
pub fn matching_series(q: &Query, p: &Patient, s: &Study) -> Vec<usize> {
    let n = s.series.len();
    let mut keep = vec![true; n];
    let mut and = |v: Vec<bool>| {
        for (k, x) in keep.iter_mut().zip(v) {
            *k &= x;
        }
    };
    if !q.kinds.is_empty() {
        and(union(n, q.kinds.iter().map(|&k| keyword_hits(k, s))));
    }
    if !q.parts.is_empty() {
        and(union(n, q.parts.iter().map(|&k| keyword_hits(k, s))));
    }
    for (t, ks) in tokens(&q.text) {
        if ks.is_empty() {
            and(text_hits(&t, p, s));
        } else {
            for k in ks {
                and(keyword_hits(k, s));
            }
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Series;
    use crate::quant::MapKind;

    fn series(modality: &str, desc: &str, part: &str) -> Series {
        Series {
            uid: format!("{modality}-{desc}"),
            number: Some(1),
            desc: desc.into(),
            modality: modality.into(),
            kind: MapKind::Other,
            kind_auto: MapKind::Other,
            kind_reason: String::new(),
            field_strength: None,
            body_part: part.into(),
            items: vec![],
        }
    }
    fn study(desc: &str, date: &str, site: &str, series: Vec<Series>) -> Study {
        Study {
            uid: format!("{desc}{date}"),
            date: date.into(),
            time: String::new(),
            desc: desc.into(),
            institution: site.into(),
            folder: String::new(),
            source: "E: SNUH_DISC".into(),
            series,
        }
    }
    fn k(label: &str) -> usize {
        KEYWORDS.iter().position(|x| x.label == label).unwrap()
    }

    #[test]
    fn words_and_aliases() {
        assert!(has_word("CT CHEST", "CT"));
        assert!(has_word("흉부CT", "CT"));
        assert!(has_word("L-SPINE AP", "SPINE"));
        assert!(!has_word("CROSS SECTION", "CT"));
        assert!(!has_word("CTA HEAD", "CT"));
        assert!(has_word("뇌혈관 MRA", "뇌"));
        let t = tokens("X ray 흉부CT, ekg");
        assert_eq!(t[0].1, vec![k("X-ray")]);
        assert_eq!(t[1].1, vec![k("흉부"), k("CT")]);
        assert_eq!(t[2].1, vec![k("EKG")]);
        // one word, two keywords
        assert_eq!(tokens("cxr")[0].1, vec![k("X-ray"), k("흉부")]);
        assert_eq!(tokens("심초음파")[0].1, vec![k("초음파"), k("심장")]);
        assert!(tokens("서울대")[0].1.is_empty());
    }

    #[test]
    fn studies_found_by_series() {
        let p = Patient { id: "123".into(), name: "TEST^PATIENT".into(), birth: String::new(), sex: String::new(), studies: vec![] };
        let chest_ct = study("CT CHEST", "20230501", "서울대병원", vec![series("CT", "AX 5mm", ""), series("SR", "Dose Report", "")]);
        let brain_mr = study("Brain MRI", "20240102", "아산병원", vec![series("MR", "T2 AX", "HEAD"), series("MR", "DWI", "BRAIN")]);
        let cxr = study("", "20220310", "", vec![series("CR", "CHEST PA", "CHEST"), series("CR", "L-SPINE LAT", "LSPINE")]);
        let ekg = study("", "20230501", "", vec![series("ECG", "심전도 12유도", "")]);
        let mut q = Query::default();
        let hits = |q: &Query, s: &Study| matching_series(q, &p, s);
        assert_eq!(hits(&q, &cxr), vec![0, 1], "no query: everything");
        q.toggle(k("X-ray"));
        assert!(hits(&q, &chest_ct).is_empty());
        assert_eq!(hits(&q, &cxr), vec![0, 1]);
        q.toggle(k("흉부"));
        assert_eq!(hits(&q, &cxr), vec![0], "X-ray and chest: only the chest film");
        q.toggle(k("CT"));
        assert_eq!(hits(&q, &chest_ct), vec![0, 1], "CT or X-ray, chest (study description)");
        assert!(hits(&q, &brain_mr).is_empty());
        q.clear();
        q.text = "엠알 뇌".into();
        assert_eq!(hits(&q, &brain_mr), vec![0, 1]);
        q.text = "ekg".into();
        assert_eq!(hits(&q, &ekg), vec![0]);
        assert!(hits(&q, &chest_ct).is_empty());
        q.text = "서울대 2023-05".into();
        assert_eq!(hits(&q, &chest_ct), vec![0, 1]);
        assert!(hits(&q, &brain_mr).is_empty());
        q.text = "dwi".into();
        assert_eq!(hits(&q, &brain_mr), vec![1], "plain word: only that series");
        q.text = "snuh_disc".into();
        assert_eq!(hits(&q, &brain_mr).len(), 2, "the disc label");
        assert_eq!(Query { kinds: vec![k("CT"), k("MRI")], parts: vec![k("흉부")], text: "2023".into() }.summary(), "CT 또는 MRI · 흉부 · \"2023\"");
    }
}
