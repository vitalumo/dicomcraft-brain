//! Spine X-ray analysis (analysis module): the user outlines the femoral heads and vertebral bodies
//! on a standing AP and a lateral radiograph of the same patient and draws the S1 endplate; from
//! those the program reports what the head sizes say about the projection (`crate::xray`),
//! spinopelvic angles, vertebra tilts, and assembles a schematic 3-D model from the two views.
//! Self-contained: it only reads the annotations and the image tags.

use super::*;
use crate::tissue::Tissue;
use crate::xray::{self, BodyPose, Circle};

/// What the tags of one radiograph say.
#[derive(Clone, Default)]
pub(super) struct XrInfo {
    pub view: String,
    pub orient: Vec<String>,
    pub sid: Option<f64>,
    pub maker: String,
    pub desc: String,
}

impl XrInfo {
    /// Frontal (true), lateral (false) or unknown, from the view tag, else Patient Orientation.
    pub fn frontal(&self) -> Option<bool> {
        let v = self.view.to_uppercase();
        if v.contains("LAT") || v == "LL" || v == "RL" {
            return Some(false);
        }
        if v == "AP" || v == "PA" {
            return Some(true);
        }
        match self.orient.first().map(|s| s.as_str()) {
            Some("L") | Some("R") => Some(true),
            Some("A") | Some("P") => Some(false),
            _ => {
                let d = self.desc.to_uppercase();
                if d.contains("LAT") {
                    Some(false)
                } else if d.contains("AP") || d.contains("PA") {
                    Some(true)
                } else {
                    None
                }
            }
        }
    }
}

/// Measurements read from the ROIs of one radiograph (mm at the detector, y down).
#[derive(Default)]
pub(super) struct XrMeas {
    pub heads: Vec<Circle>,
    pub bodies: Vec<(Option<u8>, BodyPose)>,
    pub s1: Option<((f64, f64), (f64, f64))>,
}

pub(super) struct XrState {
    pub show: bool,
    pub ap: Option<AKey>,
    pub lat: Option<AKey>,
    /// source–detector distance typed by the user, mm (0 = use the tag)
    pub sid_mm: f32,
    pub pick_pending: bool,
    pub model_open: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    cloud: Option<vol3d::Cloud>,
    cloud_sig: u64,
    tex: Option<TextureHandle>,
    tex_sig: u64,
    model_note: String,
}

impl Default for XrState {
    fn default() -> Self {
        XrState { show: false, ap: None, lat: None, sid_mm: 0.0, pick_pending: false, model_open: false, yaw: 0.6, pitch: -0.2, zoom: 1.0, cloud: None, cloud_sig: 0, tex: None, tex_sig: 0, model_note: String::new() }
    }
}

fn deg(v: f64) -> String {
    format!("{v:.1}°")
}

impl ViewerApp {
    fn xr_tag(img: &Image, tag: &str) -> Option<String> {
        img.tags.iter().find(|t| t.depth == 0 && t.tag == tag).map(|t| t.value.trim().to_string()).filter(|v| !v.is_empty())
    }

    pub(super) fn xr_info(&self, key: &AKey) -> Option<XrInfo> {
        let Entry::Ready(img) = self.dec.get(&key.0, false) else { return None };
        let desc = self.key_info(key).map(|i| i.desc).unwrap_or_default();
        Some(XrInfo {
            view: Self::xr_tag(&img, "(0018,5101)").unwrap_or_default(),
            orient: Self::xr_tag(&img, "(0020,0020)").map(|s| s.split('\\').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default(),
            sid: Self::xr_tag(&img, "(0018,1110)").and_then(|s| s.parse::<f64>().ok()).filter(|v| *v > 100.0),
            maker: Self::xr_tag(&img, "(0008,0070)").unwrap_or_default(),
            desc: format!("{desc} {}", Self::xr_tag(&img, "(0008,103E)").unwrap_or_default()),
        })
    }

    fn xr_spacing(&self, key: &AKey) -> (f64, f64) {
        match self.dec.get(&key.0, false) {
            Entry::Ready(img) => img.pixel_spacing.map(|(r, c)| (c, r)).unwrap_or((1.0, 1.0)),
            _ => (1.0, 1.0),
        }
    }

    /// Circle fitted to a femoral-head outline, in mm.
    fn xr_circle(shape: &Shape, sp: (f64, f64)) -> Option<Circle> {
        let pts: Vec<(f64, f64)> = match shape {
            Shape::Mask(m) => m.edges().iter().map(|e| (e[0].x as f64 * sp.0, e[0].y as f64 * sp.1)).collect(),
            s => annot::polygon_of(s)?.iter().map(|p| (p.x as f64 * sp.0, p.y as f64 * sp.1)).collect(),
        };
        xray::fit_circle(&pts)
    }

    /// Label of a femoral-head ROI on the image.
    pub(super) fn xr_head_label(&self, shape: &Shape, spacing: Option<(f64, f64)>) -> String {
        let sp = spacing.map(|(r, c)| (c, r)).unwrap_or((1.0, 1.0));
        match Self::xr_circle(shape, sp) {
            Some(c) => format!("골두 지름 {:.1} {}", c.r * 2.0, if spacing.is_some() { "mm" } else { "px" }),
            None => "골두".into(),
        }
    }

    pub(super) fn xr_measure(&self, key: &AKey) -> XrMeas {
        let mut m = XrMeas::default();
        let sp = self.xr_spacing(key);
        let dims = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => (img.frames[0].width, img.frames[0].height),
            _ => (u32::MAX / 4, u32::MAX / 4),
        };
        for a in self.annots.list(key) {
            match a.tag.role {
                Role::FemoralHead => {
                    if let Some(c) = Self::xr_circle(&a.shape, sp) {
                        m.heads.push(c);
                    }
                }
                Role::Vertebra => {
                    let pts: Vec<(f64, f64)> = annot::roi_points(&a.shape, dims).iter().map(|p| (p.x as f64 * sp.0, p.y as f64 * sp.1)).collect();
                    if let Some(b) = xray::body_pose(&pts) {
                        m.bodies.push((a.tag.level, b));
                    }
                }
                Role::Endplate => {
                    if let Shape::Line(p, q) = &a.shape {
                        m.s1 = Some(((p.x as f64 * sp.0, p.y as f64 * sp.1), (q.x as f64 * sp.0, q.y as f64 * sp.1)));
                    }
                }
                _ => {}
            }
        }
        // top to bottom
        m.bodies.sort_by(|a, b| a.1.cy.partial_cmp(&b.1.cy).unwrap_or(std::cmp::Ordering::Equal));
        m.heads.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        m
    }

    /// Name the AP and lateral images among the panes on screen from their tags.
    pub(super) fn xr_autopick(&mut self) {
        let visible = self.rows * self.cols;
        let (mut ap, mut lat, mut waiting) = (None, None, false);
        for vi in 0..visible {
            let v = &self.views[vi];
            if !matches!(v.modality.as_str(), "CR" | "DX" | "RG" | "XA" | "RF") {
                continue;
            }
            let Some(k) = v.current().cloned() else { continue };
            match self.xr_info(&k) {
                None => waiting = true,
                Some(info) => match info.frontal() {
                    Some(true) if ap.is_none() => ap = Some(k),
                    Some(false) if lat.is_none() => lat = Some(k),
                    _ => {}
                },
            }
        }
        self.xr.pick_pending = waiting && (ap.is_none() || lat.is_none());
        if ap.is_some() {
            self.xr.ap = ap;
        }
        if lat.is_some() {
            self.xr.lat = lat;
        }
        if !self.xr.pick_pending {
            self.message = match (&self.xr.ap, &self.xr.lat) {
                (Some(_), Some(_)) => "AP와 Lateral 영상을 태그로 찾았습니다.".into(),
                (Some(_), None) => "AP 영상만 찾았습니다. Lateral 영상을 창에 띄우고 [이 창 = Lateral]을 누르세요.".into(),
                (None, Some(_)) => "Lateral 영상만 찾았습니다. AP 영상을 창에 띄우고 [이 창 = AP]를 누르세요.".into(),
                _ => "화면에서 X-ray(CR/DX) 영상을 찾지 못했습니다. 창을 고르고 [이 창 = AP / Lateral]을 누르세요.".into(),
            };
        }
    }

    /// Two panes, the first two radiographs of the study side by side, then name them from the tags.
    pub(super) fn xr_side_by_side(&mut self) {
        let a = self.active;
        let Some(r) = self.views[a].series_uid.clone().and_then(|u| self.find_series(&u)) else {
            self.message = "먼저 X-ray 검사를 여세요.".into();
            return;
        };
        let Some(study) = self.lib.study(r) else { return };
        // every radiograph of the study: (series, index in its stack)
        let mut imgs: Vec<(String, usize)> = Vec::new();
        for s in &study.series {
            if matches!(s.modality.as_str(), "CR" | "DX" | "RG") {
                for i in 0..s.stack().len() {
                    imgs.push((s.uid.clone(), i));
                }
            }
        }
        if imgs.len() < 2 {
            self.message = "이 검사에는 X-ray 영상이 2장 이상 없습니다.".into();
            return;
        }
        if self.rows * self.cols < 2 {
            self.set_layout(1, 2);
        }
        for (vi, (uid, i)) in imgs.into_iter().take(2).enumerate() {
            if let Some(r) = self.find_series(&uid) {
                self.assign(vi, r);
                self.views[vi].index = i.min(self.views[vi].stack.len().saturating_sub(1));
            }
        }
        self.xr.pick_pending = true;
    }

    /// Fitted circles, hip axis, vertebra axes: drawn over the radiographs chosen as AP / lateral.
    pub(super) fn xr_draw(&self, painter: &egui::Painter, akey: &AKey, to_screen: &dyn Fn(Pos2) -> Pos2) {
        let is_ap = self.xr.ap.as_ref() == Some(akey);
        let is_lat = self.xr.lat.as_ref() == Some(akey);
        if !is_ap && !is_lat {
            return;
        }
        let sp = self.xr_spacing(akey);
        let m = self.xr_measure(akey);
        let px = |x: f64, y: f64| to_screen(Pos2::new((x / sp.0) as f32, (y / sp.1) as f32));
        let cyan = Color32::from_rgb(90, 220, 255);
        for c in &m.heads {
            let pts: Vec<Pos2> = (0..64).map(|i| i as f64 / 64.0 * std::f64::consts::TAU).map(|t| px(c.x + c.r * t.cos(), c.y + c.r * t.sin())).collect();
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5_f32, cyan)));
            let ctr = px(c.x, c.y);
            painter.line_segment([ctr - Vec2::new(5.0, 0.0), ctr + Vec2::new(5.0, 0.0)], Stroke::new(1.2_f32, cyan));
            painter.line_segment([ctr - Vec2::new(0.0, 5.0), ctr + Vec2::new(0.0, 5.0)], Stroke::new(1.2_f32, cyan));
        }
        if m.heads.len() == 2 {
            let (a, b) = (m.heads[0], m.heads[1]);
            painter.line_segment([px(a.x, a.y), px(b.x, b.y)], Stroke::new(1.2_f32, Color32::from_rgb(255, 215, 40)));
            let mid = ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            painter.circle_filled(px(mid.0, mid.1), 3.5, Color32::from_rgb(255, 215, 40));
            if is_lat {
                if let Some((p, q)) = m.s1 {
                    let s = ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
                    painter.extend(egui::Shape::dashed_line(&[px(mid.0, mid.1), px(s.0, s.1)], Stroke::new(1.2_f32, Color32::from_rgb(255, 120, 220)), 6.0, 4.0));
                }
            }
        }
        for (_, b) in &m.bodies {
            let t = b.tilt.to_radians();
            let (dx, dy) = (b.along / 2.0 * t.cos(), b.along / 2.0 * t.sin());
            painter.line_segment([px(b.cx - dx, b.cy - dy), px(b.cx + dx, b.cy + dy)], Stroke::new(1.3_f32, Color32::from_rgb(255, 215, 40)));
        }
        let tag = if is_ap { "AP" } else { "Lateral" };
        let r = painter.clip_rect();
        shadow_text(painter, r.center_top() + Vec2::new(0.0, 58.0), Align2::CENTER_TOP, &format!("Spine X-ray · {tag}"), 15.0, cyan);
    }

    pub(super) fn xr_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("○ Spine X-ray");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("패널 닫기").clicked() {
                    self.xr.show = false;
                }
            });
        });
        ui.label(RichText::new("서서 찍은 AP·Lateral X-ray에 골두(원)와 척추체를 그리면, 촬영 방향 단서·골반 지표·척추 각도와 3D 모형을 만듭니다.").small().weak());
        if self.xr.pick_pending {
            self.xr_autopick();
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }

        // 1. images
        ui.separator();
        ui.label(RichText::new("1. 영상").strong());
        let a = self.active;
        let cur = self.views[a].current().cloned();
        let info = |k: &Option<AKey>, me: &Self| -> (String, Option<XrInfo>) {
            match k {
                None => ("고르지 않음".into(), None),
                Some(k) => {
                    let i = me.xr_info(k);
                    let name = me.key_info(k).map(|x| format!("{} · {}번", x.desc, x.index + 1)).unwrap_or_else(|| k.0.label());
                    (name, i)
                }
            }
        };
        let (ap_name, ap_info) = info(&self.xr.ap, self);
        let (lat_name, lat_info) = info(&self.xr.lat, self);
        egui::Grid::new("xr_imgs").num_columns(2).spacing([8.0, 2.0]).show(ui, |ui| {
            ui.label(RichText::new("AP").strong());
            ui.label(RichText::new(&ap_name).small());
            ui.end_row();
            ui.label(RichText::new("Lateral").strong());
            ui.label(RichText::new(&lat_name).small());
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("이 창 = AP").clicked() {
                self.xr.ap = cur.clone();
            }
            if ui.button("이 창 = Lateral").clicked() {
                self.xr.lat = cur.clone();
            }
            if ui.button("자동 찾기").on_hover_text("화면의 X-ray를 촬영 방향 태그로 구분합니다").clicked() {
                self.xr_autopick();
            }
            if ui.button("⇔ 나란히 보기").clicked() {
                self.xr_side_by_side();
            }
        });
        let tag_line = |name: &str, i: &Option<XrInfo>| -> String {
            match i {
                None => format!("{name}: –"),
                Some(i) => format!(
                    "{name} 태그: 방향 '{}' · 환자 방향 '{}' · 촬영 거리 {}",
                    if i.view.is_empty() { "없음" } else { &i.view },
                    if i.orient.is_empty() { "없음".to_string() } else { i.orient.join("\\") },
                    i.sid.map(|s| format!("{s:.0} mm")).unwrap_or_else(|| "없음".into())
                ),
            }
        };
        ui.label(RichText::new(tag_line("AP", &ap_info)).small().weak());
        ui.label(RichText::new(tag_line("Lateral", &lat_info)).small().weak());
        let eos = lat_info.as_ref().map(|i| i.maker.to_uppercase().contains("EOS")).unwrap_or(false) || ap_info.as_ref().map(|i| i.maker.to_uppercase().contains("EOS")).unwrap_or(false);
        if eos {
            ui.label(RichText::new("EOS 영상입니다: 좁은 부채꼴 빔으로 훑어 찍어 위아래로는 확대가 없고 좌우로만 확대됩니다. 아래 골두 크기 비율 해석은 일반 X-ray(원뿔 빔) 기준이라 EOS에는 그대로 맞지 않습니다.").small().color(Color32::from_rgb(240, 200, 120)));
        }

        // 2. drawing
        ui.separator();
        ui.label(RichText::new("2. 그리기").strong());
        ui.horizontal_wrapped(|ui| {
            for (role, tool, label, tip) in [
                (Role::FemoralHead, AnnTool::Ellipse, "○ 골두 (원)", "골두 둘레에 맞춰 타원을 끕니다. 그린 모양에 원을 맞춰 중심과 지름을 구합니다 (자유 ROI로 그려도 됩니다)."),
                (Role::Vertebra, AnnTool::Freehand, "✏ 척추체", "척추체 둘레를 자유 ROI로 그립니다. 그릴 때마다 '다음 레벨'이 붙습니다."),
                (Role::Endplate, AnnTool::Line, "📏 S1 상연", "Lateral에서 천골(S1) 윗면을 따라 선을 긋습니다 (PI·PT·SS 계산)."),
            ] {
                let on = self.tool == Tool::Annot(tool) && self.draw_role == role;
                if ui.selectable_label(on, RichText::new(label).color(role.color())).on_hover_text(tip).clicked() {
                    self.draw_role = role;
                    self.set_tool(Tool::Annot(tool));
                }
            }
            ui.label("다음 레벨");
            egui::ComboBox::from_id_salt("xr_next_level").width(56.0).selected_text(LEVELS[self.next_level as usize]).show_ui(ui, |ui| {
                for (i, n) in LEVELS.iter().enumerate() {
                    ui.selectable_value(&mut self.next_level, i as u8, *n);
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            self.erase_controls(ui);
        });

        let (Some(apk), Some(latk)) = (self.xr.ap.clone(), self.xr.lat.clone()) else {
            ui.add_space(6.0);
            ui.label("AP와 Lateral 영상을 모두 고르면 결과가 나옵니다.");
            return;
        };
        let ap = self.xr_measure(&apk);
        let lat = self.xr_measure(&latk);

        // 3. femoral heads and what they say about the projection
        ui.separator();
        ui.label(RichText::new("3. 골두와 촬영 방향").strong());
        let flipped = ap_info.as_ref().and_then(|i| i.orient.first().cloned()).map(|o| o == "R").unwrap_or(false);
        let mut d_over_r = None;
        let mut ap_ratio_rl = None;
        if ap.heads.len() == 2 {
            // standard display: the patient's right is on the image left (unless the tag says otherwise)
            let (r, l) = if flipped { (ap.heads[1], ap.heads[0]) } else { (ap.heads[0], ap.heads[1]) };
            let d = (r.x - l.x).hypot(r.y - l.y);
            let obliq = (l.y - r.y).atan2((l.x - r.x).abs()).to_degrees();
            d_over_r = Some(d / ((r.r + l.r) / 2.0));
            ap_ratio_rl = Some(r.r / l.r);
            ui.label(format!("AP: 우 지름 {:.1} mm · 좌 지름 {:.1} mm · 중심 간 거리 {:.1} mm", r.r * 2.0, l.r * 2.0, d));
            let higher = if obliq.abs() < 0.5 { "양쪽 높이 같음".to_string() } else { format!("{} 골두가 {:.1} mm 높음", if obliq > 0.0 { "우측" } else { "좌측" }, (l.y - r.y).abs()) };
            ui.label(RichText::new(format!("골반 기울기(관상면) {} · {higher}", deg(obliq.abs()))).small());
            if !ap_info.as_ref().map(|i| !i.orient.is_empty()).unwrap_or(false) {
                ui.label(RichText::new("좌우는 '영상 왼쪽 = 환자 오른쪽'(표준 표시)으로 가정했습니다.").small().weak());
            }
        } else {
            ui.label(RichText::new(format!("AP 영상에 골두 2개를 그리세요 (지금 {}개).", ap.heads.len())).color(Color32::from_rgb(240, 200, 120)));
        }
        let mut hip_axis = None;
        if lat.heads.len() == 2 {
            let lh = xray::lateral_heads(lat.heads[0], lat.heads[1]);
            hip_axis = Some(lh.axis);
            ui.label(format!("Lateral: 큰 골두 지름 {:.1} mm · 작은 골두 지름 {:.1} mm · 크기 비율 {:.3}", lh.tube.r * 2.0, lh.detector.r * 2.0, lh.ratio));
            ui.label(RichText::new("큰 쪽이 X선관(tube) 쪽, 작은 쪽이 검출기(필름) 쪽 골두입니다.").strong());
            // SID: tag, else typed
            let tag_sid = lat_info.as_ref().and_then(|i| i.sid);
            ui.horizontal(|ui| {
                ui.label("촬영 거리(SID)");
                match tag_sid {
                    Some(s) => {
                        ui.label(format!("{s:.0} mm (태그)"));
                    }
                    None => {
                        ui.add(egui::DragValue::new(&mut self.xr.sid_mm).range(0.0..=3000.0).speed(5.0).suffix(" mm")).on_hover_text("영상에 촬영 거리 태그가 없습니다. 촬영실 기준값(예: 1100, 1800, 2000 mm)을 넣으면 AP와의 일치 여부를 계산합니다.");
                        if self.xr.sid_mm <= 0.0 {
                            ui.label(RichText::new("태그 없음 — 값을 넣으세요").small().color(Color32::from_rgb(240, 200, 120)));
                        }
                    }
                }
            });
            let sid = tag_sid.or((self.xr.sid_mm > 100.0).then_some(self.xr.sid_mm as f64));
            let mut expected = None;
            if let (Some(sid), Some(dr), false) = (sid, d_over_r, eos) {
                let e = xray::expected_ratio(dr, lh.tube.r, sid);
                expected = Some(e);
                let rot = xray::rotation_from_ratio(lh.ratio, e);
                let ok = (lh.ratio - e).abs() / (e - 1.0).max(1e-6) < 0.25;
                ui.label(format!("AP에서 예상되는 비율 {e:.3} (두 골두 크기가 같다고 볼 때) → 측정 {:.3}: {}", lh.ratio, if ok { "잘 맞습니다" } else { "차이가 큽니다" }));
                match rot {
                    Some(r) if r > 8.0 => {
                        ui.label(RichText::new(format!("비율이 예상보다 작습니다: Lateral 촬영 때 골반이 약 {} 돌아가 있었을 수 있습니다 (또는 골두를 그린 오차).", deg(r))).small());
                    }
                    None => {
                        ui.label(RichText::new("비율이 예상보다 큽니다: 촬영 거리 값이나 골두 윤곽을 확인하세요.").small().color(Color32::from_rgb(240, 200, 120)));
                    }
                    _ => {}
                }
            }
            // which side: tag first, then a known size asymmetry
            ui.add_space(2.0);
            let view = lat_info.as_ref().map(|i| i.view.to_uppercase()).unwrap_or_default();
            let verdict: (String, &str) = if eos {
                ("EOS는 두 장을 동시에 찍으며 좌우는 '환자 방향' 태그로 정해집니다. 크기 비율로 추정하지 않습니다.".into(), "태그 기준")
            } else if view == "LL" || view.contains("LEFT LAT") {
                ("촬영 방향 태그: 왼쪽 옆구리가 검출기 쪽(Left lateral) → 작은 골두 = 좌측, 큰 골두 = 우측".into(), "태그 기준")
            } else if view == "RL" || view.contains("RIGHT LAT") {
                ("촬영 방향 태그: 오른쪽 옆구리가 검출기 쪽(Right lateral) → 작은 골두 = 우측, 큰 골두 = 좌측".into(), "태그 기준")
            } else {
                match (ap_ratio_rl, expected) {
                    (Some(k), Some(e)) if (k.ln()).abs() > 0.04 => {
                        // right head on the tube side would show e·k, left head on the tube side e/k
                        let (h_r, h_l) = (e * k, e / k);
                        let (dr_, dl_) = ((lh.ratio.ln() - h_r.ln()).abs(), (lh.ratio.ln() - h_l.ln()).abs());
                        if (dr_ - dl_).abs() > 0.02 {
                            let right_tube = dr_ < dl_;
                            (
                                format!(
                                    "AP에서 {} 골두가 {:.0}% 더 큽니다. 이 차이까지 넣으면 큰 골두 = {} (X선관 쪽), 즉 환자의 {}이 검출기 쪽에서 찍힌 것으로 보입니다.",
                                    if k > 1.0 { "우측" } else { "좌측" },
                                    (k.max(1.0 / k) - 1.0) * 100.0,
                                    if right_tube { "우측" } else { "좌측" },
                                    if right_tube { "왼쪽" } else { "오른쪽" }
                                ),
                                "추정 (신뢰 낮음)",
                            )
                        } else {
                            ("AP의 좌우 골두 크기 차이로는 어느 쪽인지 가려지지 않습니다.".into(), "판별 불가")
                        }
                    }
                    _ => ("골두 크기만으로는 큰 골두가 '환자의 오른쪽'인지 '왼쪽'인지 이름 붙일 수 없습니다. 두 골두의 실제 크기가 같으면 좌우를 바꿔 찍어도 똑같은 그림이 나오기 때문입니다.".into(), "판별 불가"),
                }
            };
            ui.label(RichText::new(format!("좌우 판별 [{}]", verdict.1)).strong().color(if verdict.1 == "판별 불가" { Color32::from_rgb(240, 200, 120) } else { Color32::from_rgb(120, 220, 140) }));
            ui.label(RichText::new(verdict.0).small());
            if verdict.1 == "판별 불가" {
                ui.label(RichText::new("가려내려면: 촬영 방향 태그(LL/RL)나 필름의 R/L 표지, 한쪽에만 있는 구조(인공관절·나사), AP에서 뚜렷한 좌우 골두 크기 차이가 필요합니다.").small().weak());
            }
        } else {
            ui.label(RichText::new(format!("Lateral 영상에 골두 2개를 그리세요 (지금 {}개).", lat.heads.len())).color(Color32::from_rgb(240, 200, 120)));
        }

        // 4. spinopelvic angles
        ui.separator();
        ui.label(RichText::new("4. 골반 지표 (Lateral)").strong());
        match (hip_axis, lat.s1) {
            (Some(ax), Some((p, q))) => match xray::pelvic_params(ax, p, q) {
                Some(pp) => {
                    egui::Grid::new("xr_pelvis").num_columns(3).spacing([14.0, 2.0]).show(ui, |ui| {
                        for (name, v, tip) in [("PI 골반 입사각", pp.pi, "개인마다 고정된 골반 모양 값"), ("PT 골반 경사", pp.pt, "골반이 뒤로 기운 정도"), ("SS 천골 경사", pp.ss, "천골 윗면이 수평과 이루는 각")] {
                            ui.label(name).on_hover_text(tip);
                            ui.label(RichText::new(deg(v)).strong().size(16.0));
                            ui.end_row();
                        }
                    });
                    ui.label(RichText::new(format!("확인: PT + SS = {} (PI와 {} 차이)", deg(pp.pt + pp.ss), deg((pp.pi - pp.pt - pp.ss).abs()))).small().weak());
                }
                None => {
                    ui.label("S1 선이 너무 짧습니다.");
                }
            },
            _ => {
                ui.label(RichText::new("Lateral에 골두 2개와 'S1 상연' 선을 그리면 PI·PT·SS가 나옵니다.").small().weak());
            }
        }

        // 5. vertebrae
        ui.separator();
        ui.label(RichText::new("5. 척추체").strong());
        if ap.bodies.is_empty() && lat.bodies.is_empty() {
            ui.label(RichText::new("척추체를 그리면 기울기와 크기, 만곡 각도가 나옵니다.").small().weak());
        } else {
            let lv = |l: Option<u8>| l.and_then(|l| LEVELS.get(l as usize).copied()).unwrap_or("?");
            egui::Grid::new("xr_bodies").striped(true).spacing([10.0, 2.0]).show(ui, |ui| {
                for t in ["레벨", "AP 기울기", "AP 폭", "Lat 기울기", "Lat 깊이", "높이"] {
                    ui.label(RichText::new(t).small().strong());
                }
                ui.end_row();
                let mut levels: Vec<Option<u8>> = ap.bodies.iter().chain(lat.bodies.iter()).map(|b| b.0).collect();
                levels.sort();
                levels.dedup();
                for l in levels {
                    let a = ap.bodies.iter().find(|b| b.0 == l).map(|b| b.1);
                    let s = lat.bodies.iter().find(|b| b.0 == l).map(|b| b.1);
                    ui.label(RichText::new(lv(l)).color(Role::Level.color()));
                    ui.label(a.map(|b| deg(b.tilt)).unwrap_or("–".into()));
                    ui.label(a.map(|b| format!("{:.0} mm", b.along)).unwrap_or("–".into()));
                    ui.label(s.map(|b| deg(b.tilt)).unwrap_or("–".into()));
                    ui.label(s.map(|b| format!("{:.0} mm", b.along)).unwrap_or("–".into()));
                    let hgt: Vec<f64> = a.iter().chain(s.iter()).map(|b| b.across).collect();
                    ui.label(if hgt.is_empty() { "–".into() } else { format!("{:.0} mm", hgt.iter().sum::<f64>() / hgt.len() as f64) });
                    ui.end_row();
                }
            });
            if ap.bodies.len() >= 2 {
                // coronal curve: the largest angle between any two bodies
                let mut best = (0.0, 0, 0);
                for i in 0..ap.bodies.len() {
                    for j in i + 1..ap.bodies.len() {
                        let c = xray::angle_between(ap.bodies[i].1.tilt, ap.bodies[j].1.tilt);
                        if c > best.0 {
                            best = (c, i, j);
                        }
                    }
                }
                ui.label(format!("AP 최대 만곡각(Cobb 방식) {} ({}–{})", deg(best.0), lv(ap.bodies[best.1].0), lv(ap.bodies[best.2].0)));
            }
            if lat.bodies.len() >= 2 {
                let (top, bot) = (lat.bodies[0], lat.bodies[lat.bodies.len() - 1]);
                ui.label(format!("Lateral 전만/후만각 {}–{}: {}", lv(top.0), lv(bot.0), deg(xray::angle_between(top.1.tilt, bot.1.tilt))));
                if let Some((p, q)) = lat.s1 {
                    let s1_tilt = (q.1 - p.1).atan2(q.0 - p.0).to_degrees();
                    ui.label(format!("{}–S1 전만각: {}", lv(top.0), deg(xray::angle_between(top.1.tilt, s1_tilt))));
                }
            }
            ui.label(RichText::new("척추체 기울기는 그린 윤곽의 긴 축으로 구한 값입니다. 종판을 직접 잰 Cobb 각과 2–3° 다를 수 있습니다.").small().weak());
        }

        // 6. model
        ui.separator();
        ui.label(RichText::new("6. 3D 모형").strong());
        if ui.button("◆ 3D 모형 보기").on_hover_text("AP와 Lateral에서 같은 레벨로 그린 척추체와 골두를 합쳐 입체 모형을 만듭니다").clicked() {
            self.xr.model_open = true;
        }
        ui.label(RichText::new("크기는 검출기 면 기준(확대 포함)입니다. 실제 크기는 보통 10–20% 작습니다. 척추체의 축 회전은 두 장의 윤곽만으로는 알 수 없습니다.").small().weak());
        ui.add_space(6.0);
        ui.label(RichText::new("그린 윤곽에서 계산한 참고 값이며 진단이 아닙니다.").small().color(Color32::from_rgb(240, 200, 120)));
    }

    /// Surface points of the schematic model: vertebral bodies as oriented boxes placed by the two
    /// views, femoral heads as spheres. Origin = hip axis; x = patient left, y = posterior, z = up.
    fn xr_model(&self) -> Result<vol3d::Cloud, String> {
        let (Some(apk), Some(latk)) = (self.xr.ap.clone(), self.xr.lat.clone()) else { return Err("AP와 Lateral 영상을 고르세요.".into()) };
        let (ap, lat) = (self.xr_measure(&apk), self.xr_measure(&latk));
        if ap.heads.len() != 2 || lat.heads.len() != 2 {
            return Err("AP와 Lateral 모두에 골두 2개가 필요합니다 (두 영상의 높이를 맞추는 기준).".into());
        }
        let flipped = self.xr_info(&apk).and_then(|i| i.orient.first().cloned()).map(|o| o == "R").unwrap_or(false);
        let xs = if flipped { -1.0 } else { 1.0 };
        let ap0 = ((ap.heads[0].x + ap.heads[1].x) / 2.0, (ap.heads[0].y + ap.heads[1].y) / 2.0);
        let lat0 = ((lat.heads[0].x + lat.heads[1].x) / 2.0, (lat.heads[0].y + lat.heads[1].y) / 2.0);
        // posterior on the lateral film: the side of the sacral plate (else of the lowest body) from the hip axis
        let back_ref = lat.s1.map(|(p, q)| (p.0 + q.0) / 2.0).or_else(|| lat.bodies.last().map(|b| b.1.cx));
        let ys = match back_ref {
            Some(x) if x < lat0.0 => -1.0,
            _ => 1.0,
        };
        let (mut pos, mut nrm, mut cls): (Vec<[f32; 3]>, Vec<[i8; 3]>, Vec<u8>) = (Vec::new(), Vec::new(), Vec::new());
        let step = 1.5f64;
        let mut n_body = 0;
        for (level, a) in &ap.bodies {
            let Some((_, s)) = lat.bodies.iter().find(|b| b.0 == *level && level.is_some()) else { continue };
            n_body += 1;
            let c = [(a.cx - ap0.0) * xs, (s.cx - lat0.0) * ys, (-(a.cy - ap0.1) - (s.cy - lat0.1)) / 2.0];
            // box axes: width tilted by the AP tilt, depth by the lateral tilt
            let (al, be) = ((a.tilt * xs).to_radians(), (s.tilt * ys).to_radians());
            let ex = [al.cos(), 0.0, -al.sin()];
            let ey0 = [0.0, be.cos(), -be.sin()];
            let cross = |u: [f64; 3], v: [f64; 3]| [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let norm = |u: [f64; 3]| {
                let l = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt().max(1e-9);
                [u[0] / l, u[1] / l, u[2] / l]
            };
            let ez = norm(cross(ex, ey0));
            let ey = cross(ez, ex);
            let half = [a.along / 2.0, s.along / 2.0, (a.across + s.across) / 4.0];
            let axes = [ex, ey, ez];
            // six faces, each a grid of points
            for f in 0..3 {
                let (u, v) = ((f + 1) % 3, (f + 2) % 3);
                for sign in [-1.0, 1.0] {
                    let (nu, nv) = ((2.0 * half[u] / step).ceil() as i32, (2.0 * half[v] / step).ceil() as i32);
                    for iu in 0..=nu {
                        for iv in 0..=nv {
                            let (tu, tv) = (-half[u] + 2.0 * half[u] * iu as f64 / nu.max(1) as f64, -half[v] + 2.0 * half[v] * iv as f64 / nv.max(1) as f64);
                            let mut p = c;
                            for k in 0..3 {
                                p[k] += axes[f][k] * half[f] * sign + axes[u][k] * tu + axes[v][k] * tv;
                            }
                            pos.push([p[0] as f32, p[1] as f32, p[2] as f32]);
                            nrm.push([(axes[f][0] * sign * 127.0) as i8, (axes[f][1] * sign * 127.0) as i8, (axes[f][2] * sign * 127.0) as i8]);
                            cls.push(Tissue::Bone as u8);
                        }
                    }
                }
            }
        }
        // femoral heads: positions from the AP film, on the hip axis in depth
        for hd in &ap.heads {
            let c = [(hd.x - ap0.0) * xs, 0.0, -(hd.y - ap0.1)];
            let rings = ((std::f64::consts::PI * hd.r / step).ceil() as i32).max(6);
            for i in 0..=rings {
                let th = std::f64::consts::PI * i as f64 / rings as f64;
                let m = ((2.0 * rings as f64 * th.sin()).ceil() as i32).max(1);
                for j in 0..m {
                    let ph = std::f64::consts::TAU * j as f64 / m as f64;
                    let n = [th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()];
                    pos.push([(c[0] + n[0] * hd.r) as f32, (c[1] + n[1] * hd.r) as f32, (c[2] + n[2] * hd.r) as f32]);
                    nrm.push([(n[0] * 127.0) as i8, (n[1] * 127.0) as i8, (n[2] * 127.0) as i8]);
                    cls.push(Tissue::Fluid as u8);
                }
            }
        }
        if n_body == 0 {
            return Err("AP와 Lateral에서 같은 레벨로 그린 척추체가 없습니다. 두 영상 모두에 같은 레벨(예: L3)을 그리세요.".into());
        }
        Ok(vol3d::pack(pos, nrm, cls, step as f32))
    }

    pub(super) fn xr_model_window(&mut self, ctx: &egui::Context) {
        if !self.xr.model_open {
            if self.xr.cloud.is_some() {
                self.xr.cloud = None;
                self.xr.tex = None;
            }
            return;
        }
        // rebuild when the ROIs or the chosen images change
        let sig = {
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (self.annots.rev, &self.xr.ap, &self.xr.lat).hash(&mut hs);
            hs.finish()
        };
        if self.xr.cloud_sig != sig || (self.xr.cloud.is_none() && self.xr.model_note.is_empty()) {
            self.xr.cloud_sig = sig;
            match self.xr_model() {
                Ok(c) => {
                    self.xr.cloud = Some(c);
                    self.xr.model_note.clear();
                }
                Err(e) => {
                    self.xr.cloud = None;
                    self.xr.model_note = e;
                }
            }
            self.xr.tex_sig = 0;
        }
        let mut open = true;
        egui::Window::new("Spine X-ray 3D 모형").open(&mut open).default_size([520.0, 620.0]).min_width(320.0).resizable(true).show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (name, yaw, pitch) in [("앞", 0.0f32, 0.0f32), ("뒤", std::f32::consts::PI, 0.0), ("왼쪽", -std::f32::consts::FRAC_PI_2, 0.0), ("오른쪽", std::f32::consts::FRAC_PI_2, 0.0), ("위", 0.0, -std::f32::consts::FRAC_PI_2)] {
                    if ui.small_button(name).clicked() {
                        self.xr.yaw = yaw;
                        self.xr.pitch = pitch;
                    }
                }
                if ui.small_button("맞춤").clicked() {
                    self.xr.zoom = 1.0;
                }
                ui.label(RichText::new("흰색 = 척추체 · 파랑 = 골두").small().weak());
            });
            if !self.xr.model_note.is_empty() {
                ui.label(RichText::new(&self.xr.model_note).color(Color32::from_rgb(240, 200, 120)));
            }
            let side = ui.available_width().min(ui.available_height() - 22.0).clamp(200.0, 1000.0);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
            ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(12, 14, 18));
            if resp.dragged() {
                let d = resp.drag_delta();
                self.xr.yaw += d.x * 0.01;
                self.xr.pitch = (self.xr.pitch - d.y * 0.01).clamp(-1.6, 1.6);
            }
            if resp.hovered() {
                let dy = ui.input(|i| i.raw_scroll_delta.y);
                if dy != 0.0 {
                    self.xr.zoom = (self.xr.zoom * (1.0 + dy * 0.0015)).clamp(0.3, 8.0);
                }
            }
            if let Some(c) = &self.xr.cloud {
                let res = (side as usize).clamp(200, 720);
                let tsig = {
                    let mut hs = std::collections::hash_map::DefaultHasher::new();
                    (self.xr.cloud_sig, self.xr.yaw.to_bits(), self.xr.pitch.to_bits(), self.xr.zoom.to_bits(), res).hash(&mut hs);
                    hs.finish()
                };
                if self.xr.tex_sig != tsig || self.xr.tex.is_none() {
                    let img = vol3d::render_cloud(c, self.xr.yaw, self.xr.pitch, self.xr.zoom, res, 1);
                    match &mut self.xr.tex {
                        Some(t) => t.set(img, TextureOptions::LINEAR),
                        None => self.xr.tex = Some(ui.ctx().load_texture("xr3d", img, TextureOptions::LINEAR)),
                    }
                    self.xr.tex_sig = tsig;
                }
                if let Some(t) = &self.xr.tex {
                    ui.painter().image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                ui.label(RichText::new("끌어서 돌리기 · 휠로 확대 · 두 장의 윤곽으로 만든 모형입니다 (축 회전·실제 모양은 반영되지 않음)").small().weak());
            }
        });
        if !open {
            self.xr.model_open = false;
        }
    }

    /// Checks (`--test-xr`): open the tab and place the ROIs listed in `DV_TEST_XR`
    /// (`pane kind numbers…` separated by `;`, pixel coordinates):
    /// `h cx cy r` head, `v cx cy w h tilt level` vertebra, `s x1 y1 x2 y2` S1 line, `m` open the model.
    pub(super) fn xr_test(&mut self) -> bool {
        if self.ribbon_tab != RibbonTab::Xray {
            self.select_tab(RibbonTab::Xray);
        }
        let visible = self.rows * self.cols;
        if visible < 2 || self.views[1].current().is_none() || self.views[1].current() == self.views[0].current() {
            self.xr_side_by_side();
            return false;
        }
        for vi in 0..visible.min(2) {
            match self.views[vi].current().cloned() {
                Some(k) if self.xr_info(&k).is_some() => {}
                _ => return false,
            }
        }
        self.xr_autopick();
        let spec = std::env::var("DV_TEST_XR").unwrap_or_default();
        for item in spec.split(';') {
            let t: Vec<&str> = item.split_whitespace().collect();
            if t.len() < 2 {
                continue;
            }
            let n: Vec<f32> = t[2..].iter().filter_map(|x| x.parse().ok()).collect();
            let Some(k) = t[0].parse::<usize>().ok().and_then(|vi| self.views.get(vi)).and_then(|v| v.current().cloned()) else { continue };
            let tag = |r: Role, l: Option<u8>| RoiTag { role: r, level: l, ..Default::default() };
            match (t[1], n.len()) {
                ("h", 3) => {
                    self.annots.add_tagged(k, Shape::Ellipse(Pos2::new(n[0] - n[2], n[1] - n[2]), Pos2::new(n[0] + n[2], n[1] + n[2])), tag(Role::FemoralHead, None));
                }
                ("v", 6) => {
                    let (c, s) = (n[4].to_radians().cos(), n[4].to_radians().sin());
                    let pts = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|(a, b)| Pos2::new(n[0] + a * n[2] / 2.0 * c - b * n[3] / 2.0 * s, n[1] + a * n[2] / 2.0 * s + b * n[3] / 2.0 * c)).collect();
                    self.annots.add_tagged(k, Shape::Poly(pts), tag(Role::Vertebra, Some((n[5] as u8).min(LEVELS.len() as u8 - 1))));
                }
                ("s", 4) => {
                    self.annots.add_tagged(k, Shape::Line(Pos2::new(n[0], n[1]), Pos2::new(n[2], n[3])), tag(Role::Endplate, None));
                }
                ("m", _) => self.xr.model_open = true,
                _ => {}
            }
        }
        true
    }
}
