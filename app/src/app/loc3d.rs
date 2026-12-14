//! 3D tab: axial, coronal and sagittal series of one MR/CT study side by side (2×2), and a
//! "3D 위치" tool. A click on any pane gives a point in patient space (DICOM LPS, mm); every
//! other pane of the same frame of reference moves to its image plane nearest that point and
//! shows the point with a marker (cross-hair). Works in the plain viewer too (no analysis).

use super::*;

/// image plane direction of a series
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Plane {
    Ax,
    Cor,
    Sag,
}

impl Plane {
    pub fn ko(self) -> &'static str {
        match self {
            Plane::Ax => "축상(Axial)",
            Plane::Cor => "관상(Coronal)",
            Plane::Sag => "시상(Sagittal)",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Plane::Ax => "AX",
            Plane::Cor => "COR",
            Plane::Sag => "SAG",
        }
    }
}

/// weighting read from the series description
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Weight {
    T1,
    T2,
    Flair,
    T2star,
    Other,
}

impl Weight {
    pub fn tag(self) -> &'static str {
        match self {
            Weight::T1 => "T1",
            Weight::T2 => "T2",
            Weight::Flair => "FLAIR",
            Weight::T2star => "T2*",
            Weight::Other => "",
        }
    }
}

#[derive(Clone)]
pub(super) struct Cand {
    pub uid: String,
    pub label: String,
    pub plane: Option<Plane>,
    pub weight: Weight,
    /// contrast-enhanced (CE, Gd, +C)
    pub post: bool,
    /// localizer, DWI / ADC, angiography, perfusion: not offered for the planes
    pub skip: bool,
    pub images: usize,
    pub ct: bool,
    pub scout: bool,
}

pub(super) struct Loc3dState {
    pub ax: Option<String>,
    pub cor: Option<String>,
    pub sag: Option<String>,
    /// pane 4 (optional): any other series of the study
    pub extra: Option<String>,
    /// which weighting the automatic choice prefers
    pub prefer: Weight,
    /// the tool is on: a click on a pane sets the 3-D point
    pub mode: bool,
    /// cross-hair lines through the marker across the whole pane
    pub cross: bool,
    /// the point, patient space (LPS, mm), and its frame of reference
    pub point: Option<[f64; 3]>,
    pub point_for: String,
    /// pane the point was set on
    pub src: Option<usize>,
    /// checks: click at this fraction (x, y) of pane 1's image once the panes are filled
    pub test_click: Option<(f32, f32)>,
}

impl Default for Loc3dState {
    fn default() -> Self {
        Loc3dState { ax: None, cor: None, sag: None, extra: None, prefer: Weight::T2, mode: false, cross: true, point: None, point_for: String::new(), src: None, test_click: None }
    }
}

/// Plane of an image from its normal (largest LPS component).
pub(super) fn plane_of(g: &Geom) -> Plane {
    let n = g.normal();
    let (x, y, z) = (n[0].abs(), n[1].abs(), n[2].abs());
    if z >= x && z >= y {
        Plane::Ax
    } else if y >= x {
        Plane::Cor
    } else {
        Plane::Sag
    }
}

/// Plane of a series: the direction most of its images share (≥ 80 %), else none (localizers).
fn series_plane(geoms: &[Option<Geom>]) -> Option<Plane> {
    let gs: Vec<Plane> = geoms.iter().flatten().map(plane_of).collect();
    if gs.is_empty() {
        return None;
    }
    [Plane::Ax, Plane::Cor, Plane::Sag].into_iter().find(|p| gs.iter().filter(|g| *g == p).count() as f64 >= 0.8 * gs.len() as f64)
}

pub(super) fn weight_of(desc: &str) -> Weight {
    let d = desc.to_ascii_lowercase();
    if d.contains("flair") || d.contains("dark fluid") || d.contains("darkfluid") {
        Weight::Flair
    } else if d.contains("t2*") || d.contains("t2 *") || d.contains("gre") || d.contains("swi") || d.contains("hemo") || d.contains("ffe") && !d.contains("t1") {
        Weight::T2star
    } else if d.contains("t2") {
        Weight::T2
    } else if d.contains("t1") || d.contains("mprage") || d.contains("bravo") || d.contains("spgr") || d.contains("vibe") || d.contains("tfe") {
        Weight::T1
    } else {
        Weight::Other
    }
}

fn is_post(desc: &str) -> bool {
    let d = desc.to_ascii_lowercase();
    d.contains(" ce") || d.ends_with("ce") || d.contains("+c") || d.contains("gd") || d.contains("post") || d.contains("contrast") || d.contains("enh")
}

fn is_scout(desc: &str) -> bool {
    let d = desc.to_ascii_lowercase();
    ["scout", "localizer", "localiser", "topogram", "surview", "survey", "scanogram"].iter().any(|s| d.contains(s))
}

fn ct_extra(list: &[Cand], selected: &[&Option<String>]) -> Option<String> {
    list.iter()
        .filter(|c| c.ct && c.images > 0 && !selected.iter().any(|u| u.as_deref() == Some(c.uid.as_str())))
        .min_by_key(|c| (!c.scout, -(c.images as i64)))
        .map(|c| c.uid.clone())
}

fn is_skip(desc: &str, kind: MapKind, bvals: &[Option<f64>]) -> bool {
    let d = desc.to_ascii_lowercase();
    kind == MapKind::Adc
        || bvals.iter().flatten().any(|b| *b >= 50.0)
        || ["loc", "scout", "survey", "plane", "dwi", "diff", "adc", "trace", "tof", "mra", "angio", "pwi", "perf", "asl", "deep:", "dti", "tensor", "spectro", "fiesta-c", "calib", "asset"]
            .iter()
            .any(|k| d.contains(k))
}

impl ViewerApp {
    /// MR/CT series of the study shown in the active pane (or any pane).
    pub(super) fn loc3d_candidates(&self) -> Vec<Cand> {
        let uid = std::iter::once(self.active).chain(0..self.views.len()).filter_map(|vi| self.views.get(vi).and_then(|v| v.series_uid.clone())).next();
        let Some(r) = uid.and_then(|u| self.find_series(&u)) else { return vec![] };
        let Some(study) = self.lib.study(r) else { return vec![] };
        study
            .series
            .iter()
            .filter(|s| matches!(s.modality.as_str(), "MR" | "CT" | ""))
            .map(|s| {
                let geoms = s.stack_geoms();
                Cand {
                    uid: s.uid.clone(),
                    label: format!("{}{}", s.number.map(|n| format!("Se {n} ")).unwrap_or_default(), s.desc),
                    plane: series_plane(&geoms),
                    weight: if s.modality == "CT" { Weight::Other } else { weight_of(&s.desc) },
                    post: s.modality != "CT" && is_post(&s.desc),
                    skip: if s.modality == "CT" { is_scout(&s.desc) } else { is_skip(&s.desc, s.kind, &s.stack_bvals()) },
                    images: s.image_count(),
                    ct: s.modality == "CT",
                    scout: is_scout(&s.desc),
                }
            })
            .collect()
    }

    /// Best series for each plane: the preferred weighting, then T2 / T1, FLAIR, others;
    /// pre-contrast before post-contrast; more images (thinner slices) before fewer.
    pub(super) fn loc3d_autopick(&mut self) {
        let list = self.loc3d_candidates();
        let prefer = self.loc3d.prefer;
        let rank = |c: &Cand| -> (u8, u8, i64) {
            let w = if c.weight == prefer {
                0
            } else {
                match c.weight {
                    Weight::T2 | Weight::T1 => 1,
                    Weight::Flair => 2,
                    Weight::Other => 3,
                    Weight::T2star => 4,
                }
            };
            (w, c.post as u8, -(c.images as i64))
        };
        let pick = |p: Plane| list.iter().filter(|c| !c.skip && c.plane == Some(p) && c.images >= 3).min_by_key(|c| rank(c)).map(|c| c.uid.clone());
        self.loc3d.ax = pick(Plane::Ax);
        self.loc3d.cor = pick(Plane::Cor);
        self.loc3d.sag = pick(Plane::Sag);
        // pane 4: another axial of a different weighting (FLAIR first), if there is one
        let ax = self.loc3d.ax.clone();
        let ax_w = list.iter().find(|c| Some(&c.uid) == ax.as_ref()).map(|c| c.weight);
        self.loc3d.extra = list
            .iter()
            .filter(|c| !c.skip && c.plane == Some(Plane::Ax) && Some(&c.uid) != ax.as_ref() && Some(c.weight) != ax_w && c.images >= 3)
            .min_by_key(|c| (if c.weight == Weight::Flair { 0u8 } else { 1 }, c.post as u8, -(c.images as i64)))
            .map(|c| c.uid.clone());
        // CT: show the scout in pane 4, or another diagnostic series if no scout exists.
        if list.iter().any(|c| c.ct) {
            let selected = [&self.loc3d.ax, &self.loc3d.cor, &self.loc3d.sag];
            self.loc3d.extra = ct_extra(&list, &selected);
        }
    }

    /// AX | COR on top, SAG | pane 4 below; every pane on the middle of its stack, or at the point.
    pub(super) fn loc3d_layout(&mut self) {
        self.loc3d_layout_size(2, 2);
    }

    pub(super) fn loc3d_layout_size(&mut self, rows: usize, cols: usize) {
        let list = self.loc3d_candidates();
        let selected = [&self.loc3d.ax, &self.loc3d.cor, &self.loc3d.sag, &self.loc3d.extra];
        if selected.iter().all(|u| u.is_none()) || selected.iter().filter_map(|u| u.as_ref()).any(|u| !list.iter().any(|c| &c.uid == u)) {
            self.loc3d_autopick();
            self.loc3d.point = None;
            self.loc3d.src = None;
        }
        let panes = [self.loc3d.ax.clone(), self.loc3d.cor.clone(), self.loc3d.sag.clone(), self.loc3d.extra.clone()];
        if panes.iter().all(|p| p.is_none()) {
            self.message = "MRI/CT 축상·관상·시상 시리즈를 찾지 못했습니다. 리본에서 직접 고르세요.".into();
            return;
        }
        self.set_layout(rows, cols);
        for (vi, u) in panes.iter().enumerate() {
            if let Some(r) = u.as_ref().and_then(|u| self.find_series(u)) {
                self.assign(vi, r);
                let n = self.views[vi].stack.len();
                self.views[vi].index = n / 2;
                self.views[vi].color_on = false;
                self.views[vi].tex_sig = None;
            } else {
                self.views[vi] = View::default();
            }
        }
        self.active = 0;
        if let Some(p) = self.loc3d.point {
            self.loc3d_move_all(p, None);
        }
        self.message = "3D: [3D 위치]를 켜고 영상을 누르면 나머지 창이 그 위치로 이동합니다.".into();
    }

    /// Image `index` of pane `vi` nearest the point (a plane of the pane's own direction), and
    /// the distance of the point from that plane, mm.
    fn loc3d_nearest(&self, vi: usize, p: [f64; 3]) -> Option<(usize, f64)> {
        let v = &self.views[vi];
        let cur = v.geoms.get(v.index).copied().flatten();
        let dist = |g: &Geom| {
            let n = g.normal();
            (dot([p[0] - g.ipp[0], p[1] - g.ipp[1], p[2] - g.ipp[2]], n)).abs()
        };
        // inside the image (with a margin) beats outside
        let inside = |g: &Geom| {
            let (u, w) = g.to_pixel(p);
            u >= -2.0 && w >= -2.0 && u <= g.cols as f64 + 1.0 && w <= g.rows as f64 + 1.0
        };
        let cands: Vec<(usize, f64, bool)> = v
            .geoms
            .iter()
            .enumerate()
            .filter_map(|(i, g)| g.filter(|g| cur.map(|c| c.parallel_to(g)).unwrap_or(true)).map(|g| (i, dist(&g), inside(&g))))
            .collect();
        let best = cands.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        // several images at the same plane (echoes, b-values): stay nearest the current one
        cands
            .iter()
            .filter(|c| c.1 <= best + 0.05)
            .min_by_key(|c| (!c.2 as u8, c.0.abs_diff(v.index)))
            .map(|c| (c.0, c.1))
    }

    /// Move every visible pane except `skip` to the image nearest `p`.
    fn loc3d_move_all(&mut self, p: [f64; 3], skip: Option<usize>) -> Vec<String> {
        let mut out = Vec::new();
        let for_ = self.loc3d.point_for.clone();
        for vi in 0..(self.rows * self.cols).min(self.views.len()) {
            if Some(vi) == skip || self.views[vi].stack.is_empty() {
                continue;
            }
            if !for_.is_empty() && !self.views[vi].frame_of_ref.is_empty() && self.views[vi].frame_of_ref != for_ {
                out.push(format!("창 {}: 좌표계(Frame of Reference)가 달라 이동하지 않음", vi + 1));
                continue;
            }
            if let Some((i, d)) = self.loc3d_nearest(vi, p) {
                self.views[vi].index = i;
                if d > 5.0 {
                    out.push(format!("창 {}: 가장 가까운 면도 {d:.1} mm 떨어짐 (촬영 범위 밖)", vi + 1));
                }
            }
        }
        out
    }

    /// Panes go to the point again (after a pane got another series).
    pub(super) fn loc3d_follow(&mut self) {
        if let Some(p) = self.loc3d.point {
            let _ = self.loc3d_move_all(p, None);
        }
    }

    /// A click (image pixel `p`) on pane `vi` with the 3D 위치 tool.
    pub(super) fn loc3d_click(&mut self, vi: usize, p: Pos2) {
        let Some(g) = self.views[vi].geoms.get(self.views[vi].index).copied().flatten() else {
            self.message = "이 영상에는 위치 정보(Image Position/Orientation)가 없어 3D 위치를 정할 수 없습니다.".into();
            return;
        };
        let pt = g.to_patient(p.x as f64, p.y as f64);
        self.loc3d.point = Some(pt);
        self.loc3d.point_for = self.views[vi].frame_of_ref.clone();
        self.loc3d.src = Some(vi);
        let notes = self.loc3d_move_all(pt, Some(vi));
        self.message = format!("3D 위치 {}{}", lps_text(pt), if notes.is_empty() { String::new() } else { format!(" — {}", notes.join(" · ")) });
        audit(&format!("3D 위치,{},{:.1} {:.1} {:.1}", self.views[vi].title.replace(',', " "), pt[0], pt[1], pt[2]));
    }

    /// Checks: click at a fraction of pane 1's image.
    pub(super) fn loc3d_test_click(&mut self, fx: f32, fy: f32) {
        let Some(g) = self.views[0].geoms.get(self.views[0].index).copied().flatten() else { return };
        self.loc3d_click(0, Pos2::new(fx * g.cols as f32, fy * g.rows as f32));
    }

    pub(super) fn loc3d_overlay_on(&self, vi: usize) -> bool {
        self.ribbon_tab == RibbonTab::Mri3d && self.loc3d.point.is_some() && self.views[vi].series_uid.is_some()
    }

    /// The marker: where the point falls on this pane's image, solid when the point lies on
    /// (or within half a slice of) the plane, hollow and dashed with the distance otherwise.
    pub(super) fn draw_loc3d_overlay(&self, ui: &egui::Ui, vi: usize, rect: Rect) {
        let Some(pt) = self.loc3d.point else { return };
        let v = &self.views[vi];
        let painter = ui.painter_at(rect);
        let foot = rect.left_bottom() + Vec2::new(8.0, -46.0);
        if !self.loc3d.point_for.is_empty() && !v.frame_of_ref.is_empty() && v.frame_of_ref != self.loc3d.point_for {
            shadow_text(&painter, foot, Align2::LEFT_BOTTOM, "3D 위치: 다른 좌표계의 영상 — 표시하지 않음", 12.0, Color32::from_rgb(160, 170, 185));
            return;
        }
        let Some(g) = v.geoms.get(v.index).copied().flatten() else { return };
        let Some(key) = v.current() else { return };
        let (iw, ih) = match self.dec.get(&key.0, false) {
            Entry::Ready(img) if !img.frames.is_empty() => {
                let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
                (f.width as u32, f.height as u32)
            }
            _ => return,
        };
        let disp = self.display_rect(vi, rect, iw, ih);
        let (u, w) = g.to_pixel(pt);
        let n = g.normal();
        let d = dot([pt[0] - g.ipp[0], pt[1] - g.ipp[1], pt[2] - g.ipp[2]], n);
        // half the spacing to the neighbouring parallel image (≈ half a slice)
        let spacing = v
            .geoms
            .iter()
            .flatten()
            .filter(|o| o.parallel_to(&g))
            .map(|o| (o.position_along(n) - g.position_along(n)).abs())
            .filter(|s| *s > 0.05)
            .fold(f64::INFINITY, f64::min);
        let tol = if spacing.is_finite() { (spacing / 2.0).max(0.75) } else { 2.5 } + 0.05;
        let on_plane = d.abs() <= tol;
        let p = self.image_to_screen(vi, disp, Pos2::new(u as f32, w as f32), iw, ih);
        let col = if on_plane { Color32::from_rgb(255, 225, 40) } else { Color32::from_rgb(120, 200, 255) };
        let inside = disp.expand(2.0).contains(p);
        if self.loc3d.cross && inside {
            let c = col.gamma_multiply(0.55);
            let st = Stroke::new(1.0_f32, c);
            let gap = 16.0;
            painter.line_segment([Pos2::new(disp.left(), p.y), Pos2::new(p.x - gap, p.y)], st);
            painter.line_segment([Pos2::new(p.x + gap, p.y), Pos2::new(disp.right(), p.y)], st);
            painter.line_segment([Pos2::new(p.x, disp.top()), Pos2::new(p.x, p.y - gap)], st);
            painter.line_segment([Pos2::new(p.x, p.y + gap), Pos2::new(p.x, disp.bottom())], st);
        }
        if inside {
            let shadow = Stroke::new(4.0_f32, Color32::from_black_alpha(160));
            if on_plane {
                painter.circle_stroke(p, 9.0, shadow);
                painter.circle_stroke(p, 9.0, Stroke::new(2.2_f32, col));
                painter.circle_filled(p, 2.4, col);
                for (a, b) in [(Vec2::new(-16.0, 0.0), Vec2::new(-10.0, 0.0)), (Vec2::new(10.0, 0.0), Vec2::new(16.0, 0.0)), (Vec2::new(0.0, -16.0), Vec2::new(0.0, -10.0)), (Vec2::new(0.0, 10.0), Vec2::new(0.0, 16.0))] {
                    painter.line_segment([p + a, p + b], Stroke::new(2.2_f32, col));
                }
            } else {
                // dashed ring: the point is off this plane
                for k in 0..12 {
                    let a0 = k as f32 * std::f32::consts::TAU / 12.0;
                    let a1 = a0 + std::f32::consts::TAU / 24.0;
                    painter.line_segment([p + Vec2::angled(a0) * 10.0, p + Vec2::angled(a1) * 10.0], Stroke::new(2.0_f32, col));
                }
            }
        }
        let src = self.loc3d.src == Some(vi);
        let txt = if !inside {
            format!("3D 위치: 이 영상 범위 밖 (면에서 {:.1} mm)", d.abs())
        } else if on_plane {
            format!("3D 위치{} · {}", if src { " (누른 곳)" } else { "" }, lps_text(pt))
        } else {
            format!("3D 위치: 이 면에서 {:.1} mm 떨어짐 — 가장 가까운 면이 아님 (스크롤함)", d.abs())
        };
        shadow_text(&painter, foot, Align2::LEFT_BOTTOM, &txt, 12.5, col);
        if self.loc3d.mode {
            shadow_text(&painter, rect.left_top() + Vec2::new(8.0, 64.0), Align2::LEFT_TOP, "⌖ 3D 위치: 영상을 누르세요", 12.5, Color32::from_rgb(255, 230, 120));
        }
    }
}

/// Point in patient terms: R/L, A/P, S/I in mm (DICOM LPS: +x left, +y posterior, +z superior).
pub(super) fn lps_text(p: [f64; 3]) -> String {
    let lr = if p[0] >= 0.0 { "L" } else { "R" };
    let ap = if p[1] >= 0.0 { "P" } else { "A" };
    let si = if p[2] >= 0.0 { "S" } else { "I" };
    format!("{lr} {:.1} · {ap} {:.1} · {si} {:.1} mm", p[0].abs(), p[1].abs(), p[2].abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(row: [f64; 3], col: [f64; 3], ipp: [f64; 3]) -> Geom {
        Geom { ipp, row, col, row_sp: 1.0, col_sp: 1.0, rows: 256, cols: 256 }
    }

    #[test]
    fn ct_fourth_pane_prefers_single_image_scout_and_excludes_selected_planes() {
        let candidate = |uid: &str, desc: &str, images| Cand {
            uid: uid.into(), label: desc.into(), plane: Some(Plane::Ax),
            weight: Weight::Other, post: false, skip: is_scout(desc),
            images, ct: true, scout: is_scout(desc),
        };
        let list = vec![candidate("ax", "AXL", 300), candidate("other", "CTA", 100), candidate("scout", "Topogram", 1)];
        let ax = Some("ax".into());
        assert_eq!(ct_extra(&list, &[&ax]), Some("scout".into()));
        assert_eq!(ct_extra(&list[..2], &[&ax]), Some("other".into()));
        assert_eq!(ct_extra(&list[..1], &[&ax]), None);
        for desc in ["SCOUT", "CT Localizer", "Surview", "Scanogram"] {
            assert!(is_scout(desc));
        }
        assert!(!is_scout("COR ANGIO"));
    }

    #[test]
    fn planes_from_normals() {
        assert_eq!(plane_of(&g([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0; 3])), Plane::Ax);
        assert_eq!(plane_of(&g([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0; 3])), Plane::Cor);
        assert_eq!(plane_of(&g([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.0; 3])), Plane::Sag);
        // a 3-plane localizer has no single plane
        let mixed = vec![Some(g([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0; 3])), Some(g([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.0; 3])), Some(g([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0; 3]))];
        assert_eq!(series_plane(&mixed), None);
    }

    #[test]
    fn weighting_from_names() {
        assert_eq!(weight_of("AX T2 PRO"), Weight::T2);
        assert_eq!(weight_of("AXL T2 FLAIR"), Weight::Flair);
        assert_eq!(weight_of("AXL T1 FSE"), Weight::T1);
        assert_eq!(weight_of("AXL T2* GRE"), Weight::T2star);
        assert_eq!(weight_of("SAG T1 SE CE"), Weight::T1);
        assert!(is_post("SAG T1 SE CE"));
        assert!(!is_post("SAG T1 FSE"));
        assert!(is_skip("3-Plane Localizer", MapKind::default(), &[]));
        assert!(is_skip("Head 3D TOF MRA", MapKind::default(), &[]));
    }

    #[test]
    fn point_round_trip() {
        // a point set on an axial image lands on the matching pixel of a sagittal image
        let ax = g([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-128.0, -128.0, 20.0]);
        let sag = g([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [10.0, -128.0, 128.0]);
        let p = ax.to_patient(138.0, 100.0);
        assert!((p[0] - 10.0).abs() < 1e-9 && (p[2] - 20.0).abs() < 1e-9);
        let (u, v) = sag.to_pixel(p);
        assert!((u - 100.0).abs() < 1e-9 && (v - 108.0).abs() < 1e-9);
        assert_eq!(lps_text([-3.0, 4.0, -5.0]), "R 3.0 · P 4.0 · I 5.0 mm");
    }
}
