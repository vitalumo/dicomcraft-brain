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
    /// automatic plane position and whether it came from a calcified pineal
    auto_t: Option<(u64, Option<f64>, bool)>,
    cor: Option<(u64, Rc<Coronal>, Option<CallosalAngle>)>,
    tex: Option<(u64, egui::TextureHandle)>,
    /// source of the coronal image, and the chosen slice of a coronal series (None = automatic)
    pub src: CorSrc,
    pub cor_slice: Option<usize>,
    /// native coronal: (key, image, angle, how classified) or a message
    native: Option<(u64, Result<(Rc<Coronal>, Option<CallosalAngle>, &'static str), String>)>,
    /// slice of the coronal series shown (the automatic search may move off the automatic one)
    native_i: usize,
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
        // series axes: the Evans slice, else the middle measured slice (with its index in the run)
        let axes_k: Option<(brain::Axes, usize)> = t
            .evans
            .as_ref()
            .and_then(|(_, k, _)| run.slices.get(*k).and_then(|s| s.axes).map(|a| (a, *k)))
            .or_else(|| {
                let closed: Vec<usize> = (0..run.slices.len()).filter(|k| run.slices[*k].closed && run.slices[*k].axes.is_some()).collect();
                closed.get(closed.len() / 2).and_then(|k| run.slices[*k].axes.map(|a| (a, *k)))
            });
        let axes = axes_k.map(|a| a.0);
        let run_uid = run.uid.clone();
        let ax_frame = axes_k.and_then(|(a, k)| run.slices.get(k).and_then(|s| self.cog_ax_frame(&run.uid, k, s.stack_index, a)));
        let vol = run.vol.clone();
        let run_title = run.title.clone();
        let n_slices = run.slices.len();

        // --- coronal reformat and callosal angle
        let mut ca: Option<CallosalAngle> = None;
        let mut cor: Option<Rc<Coronal>> = None;
        let mut t_auto = None;
        let mut pineal = false;
        if let (Some(v), Some(ax)) = (&vol, axes) {
            if self.brain.cog.auto_t.as_ref().map(|a| a.0) != Some(run_key) {
                self.brain.cog.auto_t = Some(match cog::pineal_t(v, ax.c, ax.ant, ax.left) {
                    Some(t) => (run_key, Some(t + cog::PC_FROM_PINEAL_MM), true),
                    None => (run_key, cog::ventricle_centre_t(v, ax.c, ax.ant), false),
                });
            }
            t_auto = self.brain.cog.auto_t.as_ref().and_then(|a| a.1);
            pineal = self.brain.cog.auto_t.as_ref().map(|a| a.2).unwrap_or(false);
            let tpos = t_auto.unwrap_or(0.0) + self.brain.cog.t_adj;
            let key = run_key ^ tpos.to_bits().rotate_left(17);
            if self.brain.cog.cor.as_ref().map(|c| c.0) != Some(key) {
                let mut c = cog::coronal(v, ax.c, ax.ant, ax.left, tpos, 80.0);
                let mut a = cog::callosal_angle(&c);
                // automatic position: when no angle can be measured there, the nearest plane
                // where one can; failing that, the nearest with flat roofs (a wide angle)
                if a.as_ref().map(|a| a.flat).unwrap_or(true) && self.brain.cog.t_adj == 0.0 {
                    let mut flat_at: Option<(cog::Coronal, CallosalAngle)> = a.clone().map(|x| (c.clone(), x));
                    for d in cog::ca_search(pineal) {
                        let c2 = cog::coronal(v, ax.c, ax.ant, ax.left, tpos + d, 80.0);
                        match cog::callosal_angle(&c2) {
                            Some(a2) if !a2.flat => {
                                c = c2;
                                a = Some(a2);
                                flat_at = None;
                                break;
                            }
                            Some(a2) if flat_at.is_none() => flat_at = Some((c2, a2)),
                            _ => {}
                        }
                    }
                    if let Some((c2, a2)) = flat_at {
                        c = c2;
                        a = Some(a2);
                    }
                }
                self.brain.cog.cor = Some((key, Rc::new(c), a));
            }
            if let Some((_, c, a)) = &self.brain.cog.cor {
                cor = Some(c.clone());
                ca = a.clone();
            }
        }
        // --- native coronal series (chosen, or the first of the study when automatic)
        let cands = self.cog_coronal_series(&run_uid);
        let chosen: Option<&CorSeries> = match &self.brain.cog.src {
            CorSrc::Mpr => None,
            CorSrc::Auto => cands.first(),
            CorSrc::Series(u) => cands.iter().find(|c| &c.uid == u),
        };
        let mut native_info: Option<(String, usize, usize, usize, f64)> = None; // label, slice, auto slice, n, t of auto
        if let (Some(cs), Some(f)) = (chosen, ax_frame) {
            // automatic slice: the plane nearest the ventricle centre (the MPR's automatic position)
            let target = {
                let ta = t_auto.unwrap_or(0.0);
                [f.c[0] + f.ant[0] * ta, f.c[1] + f.ant[1] * ta, f.c[2] + f.ant[2] * ta]
            };
            let n = cs.slices[0].1.normal();
            let auto_i = (0..cs.slices.len())
                .min_by(|a, b| {
                    let d = |i: usize| (dot(target, n) - dot(cs.slices[i].1.to_patient(0.0, 0.0), n)).abs();
                    d(*a).partial_cmp(&d(*b)).unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            let want = self.brain.cog.cor_slice.unwrap_or(auto_i).min(cs.slices.len() - 1);
            let nkey = {
                let mut hs = std::collections::hash_map::DefaultHasher::new();
                (run_key, &cs.uid, want, self.brain.cog.cor_slice.is_some(), super::brain::settings_sig(&self.brain.st)).hash(&mut hs);
                for (key, _) in &cs.slices {
                    for a in self.annots.list(key).iter().filter(|a| a.tag.role == Role::Skull) {
                        a.id.hash(&mut hs);
                    }
                }
                hs.finish()
            };
            let stale = match &self.brain.cog.native {
                Some((k, r)) => *k != nkey || matches!(r, Err(e) if e.starts_with("불러오는")),
                None => true,
            };
            if stale {
                // the chosen slice; when automatic and the roofs cannot be traced on it, the
                // nearest slice (up to 4 either side) where they can
                // up to ±16 mm in ~2 mm steps, behind first (the posterior commissure usually
                // lies behind the ventricles' centre of mass)
                let mut tries = vec![want];
                if self.brain.cog.cor_slice.is_none() && cs.slices.len() > 1 {
                    let nn = cs.slices[0].1.normal();
                    let gap = ((cs.slices[0].1.position_along(nn) - cs.slices[cs.slices.len() - 1].1.position_along(nn)).abs() / (cs.slices.len() - 1) as f64).max(0.3);
                    let step = ((2.0 / gap).round() as isize).max(1);
                    for mm in cog::ca_search(pineal) {
                        let j = want as isize + (mm / gap).round() as isize * step.signum();
                        if j >= 0 && (j as usize) < cs.slices.len() && !tries.contains(&(j as usize)) {
                            tries.push(j as usize);
                        }
                    }
                }
                let mut first: Option<Result<(Rc<Coronal>, Option<CallosalAngle>, &'static str), String>> = None;
                let mut found = None;
                let mut flat_found = None;
                for j in tries {
                    let (key, g) = cs.slices[j].clone();
                    let r = self.cog_native_coronal(&key, g, &f, vol.as_deref());
                    if matches!(&r, Err(e) if e.starts_with("불러오는")) {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                        first = Some(r.map(|_| unreachable!()));
                        break;
                    }
                    let r = r.map(|(c, how)| {
                        let a = cog::callosal_angle(&c);
                        (Rc::new(c), a, how)
                    });
                    match &r {
                        Ok((_, Some(a), _)) if !a.flat => {
                            found = Some((j, r));
                            break;
                        }
                        Ok((_, Some(_), _)) if flat_found.is_none() => {
                            flat_found = Some((j, r));
                            continue;
                        }
                        _ => {}
                    }
                    if first.is_none() {
                        self.brain.cog.native_i = j;
                        first = Some(r);
                    }
                }
                if found.is_none() && !matches!(&first, Some(Err(_))) {
                    found = flat_found;
                }
                let r = match found {
                    Some((j, r)) => {
                        self.brain.cog.native_i = j;
                        r
                    }
                    None => {
                        if first.as_ref().map(|r| r.is_err()).unwrap_or(true) {
                            self.brain.cog.native_i = want;
                        }
                        first.unwrap_or_else(|| Err("관상면 없음".into()))
                    }
                };
                self.brain.cog.native = Some((nkey, r));
            }
            let i = self.brain.cog.native_i.min(cs.slices.len() - 1);
            cor = None;
            ca = None;
            if let Some((_, Ok((c, a, _)))) = &self.brain.cog.native {
                cor = Some(c.clone());
                ca = a.clone();
            }
            native_info = Some((cs.label.clone(), i, auto_i, cs.slices.len(), 0.0));
            // check hook: a strip of coronal slices around the automatic one (ventricles tinted)
            if let Ok(p) = std::env::var("DV_COR_SWEEP") {
                let js: Vec<usize> = (0..12).map(|k| (auto_i as isize - 55 + k * 6).clamp(0, cs.slices.len() as isize - 1) as usize).collect();
                let mut tiles = Vec::new();
                let mut ok = true;
                for j in &js {
                    let (key, g) = cs.slices[*j].clone();
                    match self.cog_native_coronal(&key, g, &f, vol.as_deref()) {
                        Ok((c, _)) => {
                            let a = cog::callosal_angle(&c);
                            tiles.push((c, a));
                        }
                        Err(_) => ok = false,
                    }
                }
                if ok && !tiles.is_empty() {
                    let (tw, th) = (tiles[0].0.w as u32, tiles[0].0.h as u32);
                    let mut buf = image::RgbImage::new(tw * 4, th * 3);
                    for (n, (c, a)) in tiles.iter().enumerate() {
                        let (ox, oy) = ((n as u32 % 4) * tw, (n as u32 / 4) * th);
                        for (i, (h, k)) in c.hu.iter().zip(&c.cls).enumerate() {
                            let (x, y) = ((i % c.w) as u32, (i / c.w) as u32);
                            if x >= tw || y >= th {
                                continue;
                            }
                            let g = ((*h / 80.0).clamp(0.0, 1.0) * 255.0) as u8;
                            let px = if *k == 1 { [g / 3, g / 3, 255] } else { [g, g, g] };
                            buf.put_pixel(ox + x, oy + y, image::Rgb(px));
                        }
                        if let Some(a) = a {
                            for l in [a.right, a.left] {
                                for s in 0..=200 {
                                    let t = s as f32 / 200.0;
                                    let (x, y) = (l.0 .0 + (l.1 .0 - l.0 .0) * t, l.0 .1 + (l.1 .1 - l.0 .1) * t);
                                    if x >= 0.0 && y >= 0.0 && (x as u32) < tw && (y as u32) < th {
                                        buf.put_pixel(ox + x as u32, oy + y as u32, image::Rgb([255, 230, 0]));
                                    }
                                }
                            }
                        }
                    }
                    let _ = buf.save(&p);
                    let txt: Vec<String> = js.iter().zip(&tiles).map(|(j, (_, a))| format!("{j}: {:?}", a.as_ref().map(|a| (a.deg.round(), a.slopes.0.round(), a.slopes.1.round())))).collect();
                    let _ = std::fs::write(format!("{p}.txt"), txt.join("
"));
                } else {
                    ui.ctx().request_repaint();
                }
            }
        }
        // check hook: the coronal image used, ventricle pixels tinted, as PNG
        if let (Ok(p), Some(c)) = (std::env::var("DV_COR_DUMP"), &cor) {
            let mut buf = image::RgbImage::new(c.w as u32, c.h as u32);
            for (i, (h, k)) in c.hu.iter().zip(&c.cls).enumerate() {
                let g = ((*h / 80.0).clamp(0.0, 1.0) * 255.0) as u8;
                let px = match *k {
                    1 => [g / 3, g / 3, 255],
                    2 => [0, 180, 180],
                    _ => [g, g, g],
                };
                buf.put_pixel((i % c.w) as u32, (i / c.w) as u32, image::Rgb(px));
            }
            if let Some(a) = &ca {
                for l in [a.right, a.left] {
                    for s in 0..=100 {
                        let t = s as f32 / 100.0;
                        let (x, y) = (l.0 .0 + (l.1 .0 - l.0 .0) * t, l.0 .1 + (l.1 .1 - l.0 .1) * t);
                        if x >= 0.0 && y >= 0.0 && (x as u32) < buf.width() && (y as u32) < buf.height() {
                            buf.put_pixel(x as u32, y as u32, image::Rgb([255, 230, 0]));
                        }
                    }
                }
            }
            let _ = buf.save(&p);
            let _ = std::fs::write(format!("{p}.txt"), format!("{:?}
{}", ca.as_ref().map(|a| (a.deg, a.slopes)), native_info.as_ref().map(|n| format!("slice {} auto {} of {}", n.1, n.2, n.3)).unwrap_or("mpr".into())));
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
            value: ca.as_ref().map(|c| if c.flat { "≥ 170° (지붕 평탄)".to_string() } else { format!("{:.0}°", c.deg) }).unwrap_or("—".into()),
            status: match &ca {
                Some(c) if c.deg < 90.0 => WARN,
                Some(_) => OK,
                None => GREY,
            },
            verdict: match &ca {
                Some(c) if c.flat => "넓음: 양쪽 뇌실 지붕이 평탄·외측으로 상승 (좁은 각 아님)".into(),
                Some(c) if c.deg < 90.0 => "좁음: iNPH에서 보이는 소견".into(),
                Some(_) => "90° 이상".into(),
                None => "측정 불가: 관상면에서 양쪽 뇌실 지붕을 찾지 못했거나 값이 비정상 (30–170° 밖)".into(),
            },
            rule: "Ishii 2008 (Eur Radiol 18:2678): 후교련을 지나 AC–PC에 수직인 관상면에서 잼. 90° 기준은 흔히 인용되나 원문 미확인. 이 프로그램은 두개강 장축에 수직인 면을 쓰고, 위치는 송과체 석회가 보이면 그 5 mm 앞(후교련 근사), 없으면 뇌실 무게중심. 거기서 지붕이 안 잡히면 주변(주로 뒤쪽 30 mm까지)을 찾습니다. 90° 기준: Ishii 2008의 정상군 평균 − 2 SD. 아래 그림에서 선을 확인하세요".into(),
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
        egui::CollapsingHeader::new(RichText::new("관상면 · 뇌량각").strong()).default_open(true).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("관상면 출처");
                let cur = match &self.brain.cog.src {
                    CorSrc::Auto => match cands.first() {
                        Some(c) => format!("자동: {}", c.label),
                        None => "자동: 축상 재구성 (관상 시리즈 없음)".into(),
                    },
                    CorSrc::Mpr => "축상에서 재구성 (MPR)".into(),
                    CorSrc::Series(u) => cands.iter().find(|c| &c.uid == u).map(|c| c.label.clone()).unwrap_or("(시리즈 없음)".into()),
                };
                egui::ComboBox::from_id_salt("cog_cor_src").width(300.0).selected_text(cur).show_ui(ui, |ui| {
                    let mut pick: Option<CorSrc> = None;
                    if ui.selectable_label(self.brain.cog.src == CorSrc::Auto, "자동 (같은 검사의 관상 시리즈 우선)").clicked() {
                        pick = Some(CorSrc::Auto);
                    }
                    if ui.selectable_label(self.brain.cog.src == CorSrc::Mpr, "축상에서 재구성 (MPR)").clicked() {
                        pick = Some(CorSrc::Mpr);
                    }
                    for c in &cands {
                        let v = CorSrc::Series(c.uid.clone());
                        if ui.selectable_label(self.brain.cog.src == v, &c.label).clicked() {
                            pick = Some(v);
                        }
                    }
                    if let Some(v) = pick {
                        self.brain.cog.src = v;
                        self.brain.cog.cor_slice = None;
                        self.brain.cog.native = None;
                    }
                })
                .response
                .on_hover_text("DICOM 방향 정보(Image Orientation)로 같은 검사의 관상면 CT 시리즈를 찾습니다. 원본 관상면이 재구성보다 정확합니다.");
            });
            if let Some((label, i, auto_i, n, _)) = &native_info {
                let mut sel = *i;
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Slider::new(&mut sel, 0..=n - 1).text("슬라이스 (뒤 → 앞)")).changed() {
                        self.brain.cog.cor_slice = Some(sel);
                    }
                    if ui.small_button("자동 위치").on_hover_text("후교련 근사(송과체 석회 5 mm 앞, 없으면 뇌실 무게중심)에 가장 가까운 관상 슬라이스. 거기서 지붕이 안 잡히면 주변 슬라이스").clicked() {
                        self.brain.cog.cor_slice = None;
                    }
                    ui.checkbox(&mut self.brain.cog.tint, "뇌실·고랑 색");
                });
                let nat = self.brain.cog.native.as_ref().map(|(_, r)| r.clone());
                match nat {
                    Some(Ok((c, _, how))) => {
                        self.cog_coronal_image(ui, &c, ca.as_ref(), run_key);
                        ui.label(RichText::new(format!("원본 관상면 {label} — {}/{n}번째{} · 화소 {:.2} mm · 뇌실 판정: {how}", i + 1, if i == auto_i { " (자동)" } else { "" }, c.px)).small().weak());
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("관상면을 읽지 못했습니다: {e}")).weak());
                    }
                    None => {}
                }
                if let Some(a) = &ca {
                    ui.label(RichText::new(cog_angle_text(a)).small());
                } else {
                    ui.label(RichText::new("이 슬라이스에서 뇌량각을 재지 못했습니다 (양쪽 측뇌실 지붕이 보이는 슬라이스로 옮겨 보세요).").small().weak());
                }
                return;
            }
            if self.brain.cog.src != CorSrc::Mpr && ax_frame.is_none() && !cands.is_empty() {
                ui.label(RichText::new("축상 영상 위치 정보가 없어 관상 시리즈와 맞출 수 없어 재구성을 씁니다.").small().weak());
            }
            match (&cor, t_auto) {
                (Some(c), _) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::Slider::new(&mut self.brain.cog.t_adj, -50.0..=50.0).step_by(1.0).text("앞(+)/뒤(−) 이동").suffix(" mm"))
                            .on_hover_text("자동 위치(송과체 석회 5 mm 앞, 없으면 뇌실 무게중심 — 후교련 근사)에서 옮깁니다. 해마·측두각을 보려면 앞으로 1–2 cm");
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
                        ui.label(RichText::new(cog_angle_text(a)).small());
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
            (run_key, c.t.to_bits(), self.brain.cog.tint, c.w, c.h, c.u0.to_bits(), c.hu.get(c.hu.len() / 2).map(|v| v.to_bits())).hash(&mut hs);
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
            p.text(v + Vec2::new(0.0, -6.0), Align2::CENTER_BOTTOM, if a.flat { "≥170° (평탄)".to_string() } else { format!("{:.0}°", a.deg) }, FontId::proportional(15.0), Color32::from_rgb(255, 230, 60));
        }
        p.text(rect.left_top() + Vec2::new(4.0, 4.0), Align2::LEFT_TOP, "R", FontId::proportional(14.0), Color32::WHITE);
        p.text(rect.right_top() + Vec2::new(-4.0, 4.0), Align2::RIGHT_TOP, "L", FontId::proportional(14.0), Color32::WHITE);
        p.text(rect.left_bottom() + Vec2::new(4.0, -4.0), Align2::LEFT_BOTTOM, format!("중심에서 {:+.0} mm (앞 +)", c.t), FontId::proportional(12.0), Color32::from_rgb(200, 210, 225));
    }
}

fn cog_angle_text(a: &CallosalAngle) -> String {
    if a.flat {
        "뇌량각: 양쪽 뇌실 지붕이 중심선에서 바깥으로 수평이거나 올라감 — 꼭짓점이 없어 숫자로 재지 않음, 170° 이상(넓음)으로 봄. iNPH의 좁은 각(< 90°)과 반대 소견".into()
    } else {
        format!("뇌량각 {:.0}° = 180° − 우측 지붕 기울기 {:.0}° − 좌측 {:.0}°", a.deg, a.slopes.0, a.slopes.1)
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

/// Where the coronal image of the cognition view comes from.
#[derive(Clone, PartialEq, Default, Debug)]
pub(super) enum CorSrc {
    /// a coronal series of the same study if there is one, else the reformat
    #[default]
    Auto,
    Mpr,
    Series(String),
}

/// A coronal CT series of the study: its slices sorted back → front.
pub(super) struct CorSeries {
    pub uid: String,
    pub label: String,
    pub slices: Vec<(AKey, Geom)>,
}

/// The axial frame of the run in patient space: cavity centre, anterior and left unit vectors,
/// the Evans (or middle) slice's geometry and its index in the run.
#[derive(Clone, Copy)]
pub(super) struct AxFrame {
    pub c: [f64; 3],
    pub ant: [f64; 3],
    pub g: Geom,
    pub k: usize,
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    let l = dot(a, a).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

impl ViewerApp {
    /// Coronal CT series (plane normal within ~37° of anterior–posterior) of the study that holds
    /// series `uid`; if that study has none, of the same patient.
    pub(super) fn cog_coronal_series(&self, uid: &str) -> Vec<CorSeries> {
        let mut out = Vec::new();
        for p in &self.lib.patients {
            let Some(si) = p.studies.iter().position(|s| s.series.iter().any(|r| r.uid == uid)) else { continue };
            for pass in 0..2 {
                for (k, st) in p.studies.iter().enumerate() {
                    if (pass == 0) != (k == si) {
                        continue;
                    }
                    for r in &st.series {
                        if r.uid == uid || !(r.modality == "CT" || r.kind == MapKind::Ct) {
                            continue;
                        }
                        let stack = r.stack();
                        let geoms = r.stack_geoms();
                        let Some(g0) = geoms.iter().flatten().copied().find(|g| g.normal()[1].abs() > 0.8) else { continue };
                        let n = g0.normal();
                        let mut sl: Vec<(AKey, Geom)> = stack.into_iter().zip(geoms).filter_map(|(k, g)| g.filter(|g| g.parallel_to(&g0) && g.rows == g0.rows && g.cols == g0.cols).map(|g| (k, g))).collect();
                        // back → front: LPS +y is posterior
                        sl.sort_by(|a, b| b.1.position_along([0.0, 1.0, 0.0]).partial_cmp(&a.1.position_along([0.0, 1.0, 0.0])).unwrap_or(std::cmp::Ordering::Equal));
                        sl.dedup_by(|a, b| (a.1.position_along(n) - b.1.position_along(n)).abs() < 0.05);
                        if sl.len() < 3 {
                            continue;
                        }
                        let gap = (sl[0].1.position_along(n) - sl[sl.len() - 1].1.position_along(n)).abs() / (sl.len() - 1) as f64;
                        let label = format!(
                            "{}#{} {} ({}장, 화소 {:.2} mm, 간격 {:.1} mm)",
                            if k == si { "" } else { "다른 검사 " },
                            r.number.map(|n| n.to_string()).unwrap_or("-".into()),
                            r.desc,
                            sl.len(),
                            g0.col_sp.min(g0.row_sp),
                            gap
                        );
                        out.push(CorSeries { uid: r.uid.clone(), label, slices: sl });
                    }
                }
                if !out.is_empty() {
                    break;
                }
            }
            break;
        }
        out
    }

    /// The run's axial frame in patient space, from the series geometry of slice `k`.
    pub(super) fn cog_ax_frame(&self, uid: &str, k: usize, stack_index: usize, ax: brain::Axes) -> Option<AxFrame> {
        let s = self.lib.patients.iter().flat_map(|p| &p.studies).flat_map(|s| &s.series).find(|s| s.uid == uid)?;
        let g = s.stack_geoms().get(stack_index).copied().flatten()?;
        let c = g.to_patient(ax.c.0 / g.col_sp, ax.c.1 / g.row_sp);
        let ant = unit([g.row[0] * ax.ant.0 + g.col[0] * ax.ant.1, g.row[1] * ax.ant.0 + g.col[1] * ax.ant.1, g.row[2] * ax.ant.0 + g.col[2] * ax.ant.1]);
        Some(AxFrame { c, ant, g, k })
    }

    /// One native coronal slice as a `Coronal`: square pixels, patient right on the left, head
    /// up, u = 0 on the midline of the axial analysis. Classes: the slice's own analysis when its
    /// skull ring is closed (or an outline is drawn on it); otherwise CSF of this slice inside the
    /// ventricles of the axial volume (widened by one slice spacing).
    pub(super) fn cog_native_coronal(&self, key: &AKey, g: Geom, f: &AxFrame, vol: Option<&cog::Vol>) -> Result<(Coronal, &'static str), String> {
        let img = match self.dec.get(&key.0, true) {
            Entry::Ready(img) if !img.frames.is_empty() => img,
            Entry::Ready(_) => return Err("빈 영상".into()),
            Entry::Loading => return Err("불러오는 중...".into()),
            Entry::Failed(r) => return Err(r),
        };
        let fr = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
        let Pixels::Mono(px) = &fr.pixels else { return Err("컬러 영상".into()) };
        let (w0, h0) = (fr.width as usize, fr.height as usize);
        let (sx, sy) = (g.col_sp, g.row_sp);
        let own = self.brain_slice(key, Some(g), brain::Closing { close_mm: 0.0, expect: None }).ok().filter(|r| r.closed && r.w == w0 && r.h == h0 && r.class.iter().any(|c| *c == brain::BClass::Vent as u8));
        let p = sx.min(sy).max(0.3);
        let (w, h) = (((w0 as f64 * sx) / p).round() as usize, ((h0 as f64 * sy) / p).round() as usize);
        let flipx = g.row[0] < 0.0;
        let flipy = g.col[2] > 0.0;
        let src = |col: usize, row: usize| -> (usize, usize) {
            let x = (((col as f64 + 0.5) * p / sx) as usize).min(w0 - 1);
            let y = (((row as f64 + 0.5) * p / sy) as usize).min(h0 - 1);
            (if flipx { w0 - 1 - x } else { x }, if flipy { h0 - 1 - y } else { y })
        };
        let mut hu = vec![-1024.0f32; w * h];
        let mut cls = vec![0u8; w * h];
        for row in 0..h {
            for col in 0..w {
                let (x, y) = src(col, row);
                hu[row * w + col] = px[y * w0 + x];
                if let Some(r) = &own {
                    cls[row * w + col] = r.class[y * w0 + x];
                }
            }
        }
        let how;
        if own.is_some() {
            how = "이 관상면 자체 분석";
            // the slice analysis thresholds single noisy pixels: within 2 mm of its ventricles,
            // CSF is judged again on HU averaged over ~1.5 mm
            let (lo, hi) = (self.brain.st.csf_lo as f32, self.brain.st.csf_hi as f32);
            let sm = cog::box_mean(&hu, w, h, ((0.75 / p).round() as usize).max(1));
            let vent: Vec<bool> = cls.iter().map(|c| *c == brain::BClass::Vent as u8).collect();
            let near = crate::quant::distance_mm(&vent, w, h, p, p);
            for i in 0..w * h {
                if near[i] <= 2.0 && cls[i] != 0 {
                    let csf = sm[i] >= lo && sm[i] < hi;
                    if csf {
                        cls[i] = brain::BClass::Vent as u8;
                    } else if cls[i] == brain::BClass::Vent as u8 {
                        cls[i] = brain::BClass::Brain as u8;
                    }
                }
            }
        } else {
            how = "이 관상면 CSF × 축상 뇌실";
            let v = vol.ok_or("볼륨 없음")?;
            let n_ax = f.g.normal();
            let n_head = if n_ax[2] >= 0.0 { n_ax } else { [-n_ax[0], -n_ax[1], -n_ax[2]] };
            let ipp_k = f.g.to_patient(0.0, 0.0);
            let mut ax_vent = vec![false; w * h];
            let mut ax_in = vec![false; w * h];
            for row in 0..h {
                for col in 0..w {
                    let (x, y) = src(col, row);
                    let pt = g.to_patient(x as f64, y as f64);
                    let (ix, iy) = f.g.to_pixel(pt);
                    let zf = f.k as f64 + v.up * dot(sub(pt, ipp_k), n_head) / v.sz;
                    let (xf, yf) = (ix * f.g.col_sp / v.sx - 0.5, iy * f.g.row_sp / v.sy - 0.5);
                    if xf < -0.5 || yf < -0.5 || zf < -0.5 || xf > v.w as f64 - 0.5 || yf > v.h as f64 - 0.5 || zf > v.d as f64 - 0.5 {
                        continue;
                    }
                    let (xn, yn, zn) = (xf.round().max(0.0) as usize, yf.round().max(0.0) as usize, zf.round().max(0.0) as usize);
                    let (xn, yn, zn) = (xn.min(v.w - 1), yn.min(v.h - 1), zn.min(v.d - 1));
                    if !v.have[zn] {
                        continue;
                    }
                    let c = v.cls[v.idx(xn, yn, zn)];
                    ax_vent[row * w + col] = c == brain::BClass::Vent as u8;
                    ax_in[row * w + col] = c != brain::BClass::Outside as u8 && c != 0;
                }
            }
            let near = crate::quant::distance_mm(&ax_vent, w, h, p, p);
            let rad = v.sz.max(3.0) as f32;
            let (lo, hi) = (self.brain.st.csf_lo as f32, self.brain.st.csf_hi as f32);
            // thin coronal slices are noisy: CSF is judged on HU averaged over ~1.5 mm
            let sm = cog::box_mean(&hu, w, h, ((0.75 / p).round() as usize).max(1));
            for i in 0..w * h {
                let csf = sm[i] >= lo && sm[i] < hi;
                cls[i] = if csf && near[i] <= rad {
                    brain::BClass::Vent as u8
                } else if csf && ax_in[i] {
                    brain::BClass::Ext as u8
                } else if ax_in[i] {
                    brain::BClass::Brain as u8
                } else {
                    0
                };
            }
        }
        // midline: the axial cavity centre projected onto this slice
        let (mx, _) = g.to_pixel(f.c);
        let mxo = if flipx { w0 as f64 - 1.0 - mx } else { mx };
        let xe = (mxo + 0.5) * sx / p;
        let t = dot(sub(g.to_patient((w0 as f64 - 1.0) / 2.0, (h0 as f64 - 1.0) / 2.0), f.c), f.ant);
        Ok((Coronal { w, h, px: p, t, hu, cls, u0: -xe * p }, how))
    }
}
