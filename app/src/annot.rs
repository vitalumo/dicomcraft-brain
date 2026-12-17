//! Measurements and annotations: length, angle, rectangle / ellipse ROI with statistics, arrow,
//! text and point value. Each belongs to one image (file + frame). They can be selected, moved,
//! deleted (selected / this image / this series / all), copied to the whole series and undone.
//! Feature set modelled on MicroDicom's "Measure and annotate" menu (delete selected, delete all
//! in current image, delete all in current series, delete all, duplicate in all images of the
//! series, ROI information box with mean / SD / min / max, mm or cm units).

use std::collections::HashMap;

use egui::{Align2, Color32, FontId, Painter, Pos2, Stroke, Vec2};

use crate::dicom_load::{Frame, Pixels};
use crate::library::ImgKey;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnnTool {
    Line,
    Angle,
    Rect,
    Ellipse,
    Arrow,
    Text,
    Point,
    /// freehand ROI (drag around the region, e.g. multifidus muscle)
    Freehand,
    /// Cobb angle: two endplate lines, each dragged
    Cobb,
}

impl AnnTool {
    pub fn label(self) -> &'static str {
        match self {
            AnnTool::Line => "📏 길이",
            AnnTool::Angle => "∠ 각도",
            AnnTool::Rect => "□ 사각형",
            AnnTool::Ellipse => "○ 타원",
            AnnTool::Arrow => "↗ 화살표",
            AnnTool::Text => "T 글자",
            AnnTool::Point => "• 점 값",
            AnnTool::Freehand => "✏ 자유 ROI",
            AnnTool::Cobb => "∠ Cobb 각",
        }
    }
    pub fn tip(self) -> &'static str {
        match self {
            AnnTool::Line => "끌어서 길이를 잽니다 (L)\nShift를 누른 채 끌면 수평 또는 수직(가까운 쪽)으로 곧게",
            AnnTool::Angle => "첫 선을 끈 뒤, 세 번째 점을 클릭하면 각도가 나옵니다 (G)\nShift: 각 변을 수평 또는 수직으로",
            AnnTool::Rect => "끌어서 사각형 영역의 평균·표준편차·최소·최대·면적 (B)\nShift를 누른 채 끌면 정사각형",
            AnnTool::Ellipse => "끌어서 타원 영역의 평균·표준편차·최소·최대·면적 (E)\nShift를 누른 채 끌면 원",
            AnnTool::Arrow => "끌어서 화살표를 그립니다\nShift: 수평 또는 수직으로",
            AnnTool::Text => "클릭한 곳에 글자를 씁니다 (T)",
            AnnTool::Point => "클릭한 점의 값을 표시합니다",
            AnnTool::Freehand => "끌어서 영역을 자유롭게 둘러싸면 평균·중앙값·면적이 나옵니다 (근육 ROI 등) (D)",
            AnnTool::Cobb => "위쪽 끝 척추의 위 종판을 따라 첫 선을 끌고, 아래쪽 끝 척추의 아래 종판을 따라 둘째 선을 끌면 Cobb 각이 나옵니다.\n잰 각은 두 선(또는 수직선)이 만나는 곳에 점선 호로 표시됩니다 (C)\nShift: 선을 수평 또는 수직으로",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Line(Pos2, Pos2),
    /// first point, vertex, last point
    Angle(Pos2, Pos2, Pos2),
    Rect(Pos2, Pos2),
    Ellipse(Pos2, Pos2),
    Arrow(Pos2, Pos2),
    Text(Pos2, String),
    Point(Pos2),
    /// closed freehand outline
    Poly(Vec<Pos2>),
    /// pixel ROI (an ROI after part of it was erased; may have holes or several pieces)
    Mask(Mask),
    /// Cobb angle: first line (a, b), second line (c, d)
    Cobb(Pos2, Pos2, Pos2, Pos2),
}

/// A pixel-set ROI in image pixel coordinates: pixel (i, j) of the box covers
/// (x0 + i, y0 + j) .. +1, shifted by `off` (moving the ROI).
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub x0: i32,
    pub y0: i32,
    pub w: u32,
    pub h: u32,
    pub bits: Vec<bool>,
    pub off: Vec2,
}

impl Mask {
    /// From pixel centres (as `quant::raster` gives them).
    pub fn from_points(pts: &[Pos2]) -> Mask {
        if pts.is_empty() {
            return Mask { x0: 0, y0: 0, w: 0, h: 0, bits: vec![], off: Vec2::ZERO };
        }
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for p in pts {
            let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let (w, h) = ((x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
        let mut bits = vec![false; (w * h) as usize];
        for p in pts {
            let (x, y) = (p.x.floor() as i32 - x0, p.y.floor() as i32 - y0);
            bits[(y as u32 * w + x as u32) as usize] = true;
        }
        Mask { x0, y0, w, h, bits, off: Vec2::ZERO }
    }
    pub fn count(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }
    pub fn is_empty(&self) -> bool {
        !self.bits.iter().any(|b| *b)
    }
    fn get(&self, i: i32, j: i32) -> bool {
        i >= 0 && j >= 0 && (i as u32) < self.w && (j as u32) < self.h && self.bits[(j as u32 * self.w + i as u32) as usize]
    }
    /// Local cell of an image point.
    fn cell(&self, p: Pos2) -> (i32, i32) {
        ((p.x - self.off.x).floor() as i32 - self.x0, (p.y - self.off.y).floor() as i32 - self.y0)
    }
    pub fn contains(&self, p: Pos2) -> bool {
        let (i, j) = self.cell(p);
        self.get(i, j)
    }
    /// Pixel centres of the set pixels (image coordinates).
    pub fn points(&self) -> Vec<Pos2> {
        let mut out = Vec::with_capacity(self.count());
        for j in 0..self.h as i32 {
            for i in 0..self.w as i32 {
                if self.get(i, j) {
                    out.push(Pos2::new((self.x0 + i) as f32 + 0.5 + self.off.x, (self.y0 + j) as f32 + 0.5 + self.off.y));
                }
            }
        }
        out
    }
    /// Bounding box (min, max) in image coordinates.
    pub fn bbox(&self) -> (Pos2, Pos2) {
        let a = Pos2::new(self.x0 as f32, self.y0 as f32) + self.off;
        (a, a + Vec2::new(self.w as f32, self.h as f32))
    }
    /// Clear the pixels whose centres lie in the ellipse (centre `c`, radii `rx`, `ry` in pixels).
    pub fn erase_ellipse(&mut self, c: Pos2, rx: f32, ry: f32) -> bool {
        let (rx, ry) = (rx.max(0.5), ry.max(0.5));
        let mut changed = false;
        let (ci, cj) = self.cell(c);
        let (ri, rj) = (rx.ceil() as i32 + 1, ry.ceil() as i32 + 1);
        for j in (cj - rj).max(0)..(cj + rj + 1).min(self.h as i32) {
            for i in (ci - ri).max(0)..(ci + ri + 1).min(self.w as i32) {
                let px = (self.x0 + i) as f32 + 0.5 + self.off.x;
                let py = (self.y0 + j) as f32 + 0.5 + self.off.y;
                let v = ((px - c.x) / rx).powi(2) + ((py - c.y) / ry).powi(2);
                let k = (j as u32 * self.w + i as u32) as usize;
                if v <= 1.0 && self.bits[k] {
                    self.bits[k] = false;
                    changed = true;
                }
            }
        }
        changed
    }
    /// Outline: one segment per pixel edge between a set and an unset pixel.
    pub fn edges(&self) -> Vec<[Pos2; 2]> {
        let mut out = Vec::new();
        let o = Vec2::new(self.x0 as f32, self.y0 as f32) + self.off;
        for j in 0..self.h as i32 {
            for i in 0..self.w as i32 {
                if !self.get(i, j) {
                    continue;
                }
                let (x, y) = (i as f32, j as f32);
                let p = |a: f32, b: f32| Pos2::new(a, b) + o;
                if !self.get(i, j - 1) {
                    out.push([p(x, y), p(x + 1.0, y)]);
                }
                if !self.get(i, j + 1) {
                    out.push([p(x, y + 1.0), p(x + 1.0, y + 1.0)]);
                }
                if !self.get(i - 1, j) {
                    out.push([p(x, y), p(x, y + 1.0)]);
                }
                if !self.get(i + 1, j) {
                    out.push([p(x + 1.0, y), p(x + 1.0, y + 1.0)]);
                }
            }
        }
        out
    }
}

/// Spine levels an ROI can be assigned to (index stored in `RoiTag::level`).
pub const LEVELS: [&str; 7] = ["T12", "L1", "L2", "L3", "L4", "L5", "S1"];

/// What an area ROI stands for (Bone ROI panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum Role {
    #[default]
    General,
    /// vertebral body (bone) outline on an axial slice
    Vertebra,
    /// muscle (paraspinal muscle mass) on an axial slice
    Muscle,
    /// box drawn on a sagittal image marking one vertebral level
    Level,
    /// normal tissue (e.g. muscle) the hematoma analysis compares T1 / T2 signal with
    Reference,
    /// region the hematoma analysis is limited to
    Hematoma,
    /// femoral head outlined on a radiograph (a circle is fitted to it)
    FemoralHead,
    /// a line along the S1 upper endplate on a lateral radiograph
    Endplate,
    /// inner skull outline drawn on a head CT slice whose bone ring is open (CT Brain)
    Skull,
    /// cancellous bone region whose HU is read against the fracture-risk zones (CT Bone)
    Bone,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::General => "일반 ROI",
            Role::Vertebra => "척추뼈",
            Role::Muscle => "근육",
            Role::Level => "레벨 박스",
            Role::Reference => "기준 조직",
            Role::Hematoma => "출혈 ROI",
            Role::FemoralHead => "골두",
            Role::Endplate => "S1 상연",
            Role::Skull => "두개 안쪽 경계",
            Role::Bone => "골질 ROI",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Role::General => COLOR,
            Role::Vertebra => Color32::from_rgb(255, 140, 70),
            Role::Muscle => Color32::from_rgb(110, 230, 120),
            Role::Level => Color32::from_rgb(215, 130, 255),
            Role::Reference => Color32::from_rgb(225, 225, 225),
            Role::Hematoma => Color32::from_rgb(255, 95, 95),
            Role::FemoralHead => Color32::from_rgb(90, 220, 255),
            Role::Endplate => Color32::from_rgb(255, 120, 220),
            Role::Skull => Color32::from_rgb(255, 255, 255),
            Role::Bone => Color32::from_rgb(255, 230, 90),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Rt,
    Lt,
    /// on the midline (e.g. the vertebra itself)
    Mid,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Rt => "Rt",
            Side::Lt => "Lt",
            Side::Mid => "Mid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ap {
    Anterior,
    Posterior,
}

impl Ap {
    pub fn name(self) -> &'static str {
        match self {
            Ap::Anterior => "Anterior",
            Ap::Posterior => "Posterior",
        }
    }
}

/// Classification of an ROI. `None` = automatic (worked out from the vertebra ROI's centre of
/// mass and the sagittal level boxes); `Some` = set by hand.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RoiTag {
    pub role: Role,
    pub level: Option<u8>,
    pub side: Option<Side>,
    pub ap: Option<Ap>,
    /// made by an automatic draft (replaced when the draft is run again)
    pub auto: bool,
}

impl Shape {
    fn points(&self) -> Vec<Pos2> {
        match self {
            Shape::Line(a, b) | Shape::Rect(a, b) | Shape::Ellipse(a, b) | Shape::Arrow(a, b) => vec![*a, *b],
            Shape::Angle(a, b, c) => vec![*a, *b, *c],
            Shape::Text(a, _) | Shape::Point(a) => vec![*a],
            Shape::Poly(v) => v.first().copied().into_iter().collect(),
            Shape::Mask(m) => vec![m.bbox().0],
            Shape::Cobb(a, b, c, d) => vec![*a, *b, *c, *d],
        }
    }
    fn translate(&mut self, d: Vec2) {
        match self {
            Shape::Line(a, b) | Shape::Rect(a, b) | Shape::Ellipse(a, b) | Shape::Arrow(a, b) => {
                *a += d;
                *b += d;
            }
            Shape::Angle(a, b, c) => {
                *a += d;
                *b += d;
                *c += d;
            }
            Shape::Text(a, _) | Shape::Point(a) => *a += d,
            Shape::Poly(v) => {
                for q in v.iter_mut() {
                    *q += d;
                }
            }
            Shape::Mask(m) => m.off += d,
            Shape::Cobb(a, b, c, e) => {
                for q in [a, b, c, e] {
                    *q += d;
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Ann {
    pub id: u64,
    pub shape: Shape,
    pub tag: RoiTag,
}

pub type AKey = (ImgKey, u32);

#[derive(Default)]
pub struct Store {
    map: HashMap<AKey, Vec<Ann>>,
    pub selected: Option<(AKey, u64)>,
    undo: Vec<(AKey, Vec<Ann>)>,
    next: u64,
    /// show lengths in cm instead of mm
    pub cm: bool,
    /// bumped on every change (for caches of values computed from the ROIs)
    pub rev: u64,
}

impl Store {
    pub fn list(&self, k: &AKey) -> &[Ann] {
        self.map.get(k).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn total(&self) -> usize {
        self.map.values().map(|v| v.len()).sum()
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    pub fn is_selected(&self, k: &AKey, id: u64) -> bool {
        matches!(&self.selected, Some((sk, sid)) if sk == k && *sid == id)
    }

    fn snapshot(&mut self, k: &AKey) {
        self.rev += 1;
        let cur = self.map.get(k).cloned().unwrap_or_default();
        self.undo.push((k.clone(), cur));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
    }

    pub fn add(&mut self, k: AKey, shape: Shape) -> u64 {
        self.add_tagged(k, shape, RoiTag::default())
    }

    pub fn add_tagged(&mut self, k: AKey, shape: Shape, tag: RoiTag) -> u64 {
        self.snapshot(&k);
        self.next += 1;
        let id = self.next;
        self.map.entry(k.clone()).or_default().push(Ann { id, shape, tag });
        self.selected = Some((k, id));
        id
    }

    /// Every image that has annotations (for saving).
    pub fn images(&self) -> impl Iterator<Item = (&AKey, &Vec<Ann>)> {
        self.map.iter()
    }

    /// Add annotations read from the saved file (no undo step: nothing was edited).
    pub fn import(&mut self, k: AKey, items: Vec<(Shape, RoiTag)>) {
        let v = self.map.entry(k).or_default();
        for (shape, tag) in items {
            self.next += 1;
            v.push(Ann { id: self.next, shape, tag });
        }
        self.rev += 1;
    }

    pub fn get(&self, k: &AKey, id: u64) -> Option<&Ann> {
        self.list(k).iter().find(|a| a.id == id)
    }

    /// Every annotation of every image.
    pub fn iter(&self) -> impl Iterator<Item = (&AKey, &Ann)> {
        self.map.iter().flat_map(|(k, v)| v.iter().map(move |a| (k, a)))
    }

    pub fn set_tag(&mut self, k: &AKey, id: u64, tag: RoiTag) {
        if self.get(k, id).map(|a| a.tag == tag).unwrap_or(true) {
            return;
        }
        self.snapshot(k);
        if let Some(a) = self.map.get_mut(k).and_then(|v| v.iter_mut().find(|a| a.id == id)) {
            a.tag = tag;
        }
    }

    /// Replace the automatic-draft ROIs of image `k` by `items` in one undo step: ROIs for which
    /// `drop_old` is true are removed, then the new ones are added. Returns how many were added.
    pub fn replace_auto(&mut self, k: &AKey, drop_old: &dyn Fn(&Ann) -> bool, items: Vec<(Shape, RoiTag)>) -> usize {
        self.snapshot(k);
        let v = self.map.entry(k.clone()).or_default();
        v.retain(|a| !drop_old(a));
        let n = items.len();
        for (shape, tag) in items {
            self.next += 1;
            v.push(Ann { id: self.next, shape, tag });
        }
        if matches!(&self.selected, Some((sk, _)) if sk == k) {
            self.selected = None;
        }
        n
    }

    pub fn delete(&mut self, k: &AKey, id: u64) {
        self.snapshot(k);
        if let Some(v) = self.map.get_mut(k) {
            v.retain(|a| a.id != id);
        }
        if matches!(&self.selected, Some((sk, sid)) if sk == k && *sid == id) {
            self.selected = None;
        }
    }

    /// Undo point before an erase stroke.
    pub fn begin_edit(&mut self, k: &AKey) {
        self.snapshot(k);
    }

    /// Partial erase: remove the pixels under an elliptic brush (centre `c`, radii in pixels)
    /// from the area ROIs of image `k` (only ROI `only` when given). An ROI is turned into a
    /// pixel mask the first time it is cut; one that loses all pixels is deleted.
    pub fn erase(&mut self, k: &AKey, c: Pos2, rx: f32, ry: f32, dims: (u32, u32), only: Option<u64>) -> bool {
        self.rev += 1;
        let Some(v) = self.map.get_mut(k) else { return false };
        let mut changed = false;
        for a in v.iter_mut() {
            if only.map(|id| id != a.id).unwrap_or(false) {
                continue;
            }
            let Some((b0, b1)) = area_bbox(&a.shape) else { continue };
            if c.x + rx < b0.x || c.x - rx > b1.x || c.y + ry < b0.y || c.y - ry > b1.y {
                continue;
            }
            let mut m = match &a.shape {
                Shape::Mask(m) => m.clone(),
                s => Mask::from_points(&roi_points(s, dims)),
            };
            if m.erase_ellipse(c, rx, ry) {
                a.shape = Shape::Mask(m);
                changed = true;
            }
        }
        let before = v.len();
        v.retain(|a| !matches!(&a.shape, Shape::Mask(m) if m.is_empty()));
        if v.len() != before {
            if let Some((sk, sid)) = self.selected.clone() {
                if &sk == k && !self.list(k).iter().any(|a| a.id == sid) {
                    self.selected = None;
                }
            }
        }
        changed
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some((k, id)) = self.selected.take() else { return false };
        self.snapshot(&k);
        if let Some(v) = self.map.get_mut(&k) {
            v.retain(|a| a.id != id);
        }
        true
    }

    pub fn clear_image(&mut self, k: &AKey) -> usize {
        let n = self.list(k).len();
        if n > 0 {
            self.snapshot(k);
            self.map.remove(k);
        }
        if matches!(&self.selected, Some((sk, _)) if sk == k) {
            self.selected = None;
        }
        n
    }

    pub fn clear_keys(&mut self, keys: &[AKey]) -> usize {
        keys.iter().map(|k| self.clear_image(k)).sum()
    }

    pub fn clear_all(&mut self) -> usize {
        let keys: Vec<AKey> = self.map.keys().cloned().collect();
        self.clear_keys(&keys)
    }

    pub fn undo(&mut self) -> bool {
        let Some((k, prev)) = self.undo.pop() else { return false };
        self.rev += 1;
        if prev.is_empty() {
            self.map.remove(&k);
        } else {
            self.map.insert(k, prev);
        }
        self.selected = None;
        true
    }

    /// Nearest annotation within `tol` image pixels of `p`.
    pub fn hit(&self, k: &AKey, p: Pos2, tol: f32) -> Option<u64> {
        let mut best: Option<(u64, f32)> = None;
        for a in self.list(k) {
            let d = distance(&a.shape, p, tol);
            if d <= tol && best.map(|b| d < b.1).unwrap_or(true) {
                best = Some((a.id, d));
            }
        }
        best.map(|b| b.0)
    }

    pub fn begin_move(&mut self) {
        if let Some((k, _)) = self.selected.clone() {
            self.snapshot(&k);
        }
    }

    pub fn move_selected(&mut self, d: Vec2) {
        let Some((k, id)) = self.selected.clone() else { return };
        if let Some(a) = self.map.get_mut(&k).and_then(|v| v.iter_mut().find(|a| a.id == id)) {
            a.shape.translate(d);
            self.rev += 1;
        }
    }

    /// Copy the selected annotation onto every other image in `keys` (MicroDicom's
    /// "Duplicate selected in all images of the series").
    pub fn duplicate_selected(&mut self, keys: &[AKey]) -> usize {
        let Some((k, id)) = self.selected.clone() else { return 0 };
        let Some(shape) = self.list(&k).iter().find(|a| a.id == id).map(|a| a.shape.clone()) else { return 0 };
        self.rev += 1;
        let mut n = 0;
        for other in keys {
            if *other == k {
                continue;
            }
            self.next += 1;
            let nid = self.next;
            let tag = self.get(&k, id).map(|a| a.tag).unwrap_or_default();
            self.map.entry(other.clone()).or_default().push(Ann { id: nid, shape: shape.clone(), tag });
            n += 1;
        }
        n
    }
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    if l2 < 1e-6 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

fn distance(s: &Shape, p: Pos2, tol: f32) -> f32 {
    match s {
        Shape::Line(a, b) | Shape::Arrow(a, b) => seg_dist(p, *a, *b),
        Shape::Angle(a, b, c) => seg_dist(p, *a, *b).min(seg_dist(p, *b, *c)),
        Shape::Cobb(a, b, c, d) => seg_dist(p, *a, *b).min(seg_dist(p, *c, *d)),
        Shape::Rect(a, b) => {
            let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
            let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
            if p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1 {
                0.0
            } else {
                let c = [Pos2::new(x0, y0), Pos2::new(x1, y0), Pos2::new(x1, y1), Pos2::new(x0, y1)];
                (0..4).map(|i| seg_dist(p, c[i], c[(i + 1) % 4])).fold(f32::MAX, f32::min)
            }
        }
        Shape::Ellipse(a, b) => {
            let c = Pos2::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            let (rx, ry) = (((b.x - a.x) / 2.0).abs().max(0.5), ((b.y - a.y) / 2.0).abs().max(0.5));
            let v = ((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2);
            if v <= 1.0 {
                0.0
            } else {
                (v.sqrt() - 1.0) * rx.min(ry)
            }
        }
        Shape::Text(a, t) => {
            // generous box to the right of the anchor
            let w = (t.chars().count() as f32 * 1.0).max(4.0) * tol * 0.8;
            if p.x >= a.x - tol && p.x <= a.x + w && p.y >= a.y - tol * 2.0 && p.y <= a.y + tol {
                0.0
            } else {
                (p - *a).length()
            }
        }
        Shape::Point(a) => (p - *a).length(),
        Shape::Mask(m) => {
            if m.contains(p) {
                return 0.0;
            }
            let (b0, b1) = m.bbox();
            if p.x < b0.x - tol || p.y < b0.y - tol || p.x > b1.x + tol || p.y > b1.y + tol {
                return f32::MAX;
            }
            let r = tol.ceil() as i32;
            let mut best = f32::MAX;
            for dy in -r..=r {
                for dx in -r..=r {
                    if m.contains(p + Vec2::new(dx as f32, dy as f32)) {
                        best = best.min(Vec2::new(dx as f32, dy as f32).length());
                    }
                }
            }
            best
        }
        Shape::Poly(v) => {
            if v.len() >= 3 && crate::quant::inside(v, p) {
                0.0
            } else {
                (0..v.len()).map(|i| seg_dist(p, v[i], v[(i + 1) % v.len()])).fold(f32::MAX, f32::min)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Measurements
// ---------------------------------------------------------------------------------------------

fn fmt_len(mm: f64, cm: bool) -> String {
    if cm {
        format!("{:.2} cm", mm / 10.0)
    } else {
        format!("{mm:.1} mm")
    }
}

fn fmt_area(mm2: f64, cm: bool) -> String {
    if cm {
        format!("{:.2} cm²", mm2 / 100.0)
    } else {
        format!("{mm2:.1} mm²")
    }
}

/// How pixel values read for the image an annotation sits on (PDFF %, HU, R2* ...).
#[derive(Clone, Copy, Debug)]
pub struct ValueUnit {
    pub label: &'static str,
    pub suffix: &'static str,
    /// stored value x scale = shown value
    pub scale: f64,
}

impl Default for ValueUnit {
    fn default() -> Self {
        ValueUnit { label: "", suffix: "", scale: 1.0 }
    }
}

impl ValueUnit {
    pub fn fmt(&self, v: f64) -> String {
        if self.suffix.is_empty() {
            format!("{v:.1}")
        } else {
            format!("{v:.1} {}", self.suffix)
        }
    }
}

/// The outline of an ROI shape, in image pixel coordinates.
pub fn polygon_of(shape: &Shape) -> Option<Vec<Pos2>> {
    match shape {
        Shape::Rect(a, b) => Some(vec![*a, Pos2::new(b.x, a.y), *b, Pos2::new(a.x, b.y)]),
        Shape::Ellipse(a, b) => {
            let (cx, cy) = ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            let (rx, ry) = ((b.x - a.x) / 2.0, (b.y - a.y) / 2.0);
            Some(
                (0..72)
                    .map(|i| {
                        let t = i as f32 / 72.0 * std::f32::consts::TAU;
                        Pos2::new(cx + rx * t.cos(), cy + ry * t.sin())
                    })
                    .collect(),
            )
        }
        Shape::Poly(v) if v.len() >= 3 => Some(v.clone()),
        _ => None,
    }
}

/// Bounding box of an area ROI (rect, ellipse, freehand, mask).
pub fn area_bbox(shape: &Shape) -> Option<(Pos2, Pos2)> {
    if let Shape::Mask(m) = shape {
        return Some(m.bbox());
    }
    let poly = polygon_of(shape)?;
    let mut a = Pos2::new(f32::MAX, f32::MAX);
    let mut b = Pos2::new(f32::MIN, f32::MIN);
    for p in poly {
        a = a.min(p);
        b = b.max(p);
    }
    Some((a, b))
}

/// Is this an area ROI (one with pixel values inside)?
pub fn is_area(shape: &Shape) -> bool {
    matches!(shape, Shape::Rect(..) | Shape::Ellipse(..) | Shape::Poly(..) | Shape::Mask(..))
}

/// Centres of the pixels (of a w x h grid) inside an area ROI.
pub fn roi_points(shape: &Shape, (w, h): (u32, u32)) -> Vec<Pos2> {
    match shape {
        Shape::Mask(m) => m.points().into_iter().filter(|p| p.x >= 0.0 && p.y >= 0.0 && p.x < w as f32 && p.y < h as f32).collect(),
        s => polygon_of(s).map(|poly| crate::quant::raster(&poly, (w, h))).unwrap_or_default(),
    }
}

/// Area of an area ROI in pixels (polygon area, or pixel count for a mask).
pub fn roi_area_px(shape: &Shape) -> f64 {
    match shape {
        Shape::Mask(m) => m.count() as f64,
        s => polygon_of(s).map(|p| polygon_area(&p)).unwrap_or(0.0),
    }
}

/// Area of a polygon in pixels (shoelace formula).
pub fn polygon_area(poly: &[Pos2]) -> f64 {
    let n = poly.len();
    let mut a = 0.0f64;
    for i in 0..n {
        let (p, q) = (poly[i], poly[(i + 1) % n]);
        a += p.x as f64 * q.y as f64 - q.x as f64 * p.y as f64;
    }
    (a / 2.0).abs()
}

/// `spacing` = (row spacing, column spacing) in mm.
pub fn measure(shape: &Shape, frame: &Frame, spacing: Option<(f64, f64)>, cm: bool, unit: &ValueUnit) -> Vec<String> {
    let (rs, cs) = spacing.unwrap_or((1.0, 1.0));
    let mm = |a: Pos2, b: Pos2| -> f64 {
        let dx = (b.x - a.x) as f64 * cs;
        let dy = (b.y - a.y) as f64 * rs;
        (dx * dx + dy * dy).sqrt()
    };
    match shape {
        Shape::Line(a, b) => {
            if spacing.is_some() {
                vec![fmt_len(mm(*a, *b), cm)]
            } else {
                vec![format!("{:.1} px (간격 정보 없음)", (*b - *a).length())]
            }
        }
        Shape::Angle(a, b, c) => {
            let v1 = ((a.x - b.x) as f64 * cs, (a.y - b.y) as f64 * rs);
            let v2 = ((c.x - b.x) as f64 * cs, (c.y - b.y) as f64 * rs);
            let l = (v1.0.hypot(v1.1) * v2.0.hypot(v2.1)).max(1e-9);
            let cos = ((v1.0 * v2.0 + v1.1 * v2.1) / l).clamp(-1.0, 1.0);
            vec![format!("{:.1}°", cos.acos().to_degrees())]
        }
        Shape::Cobb(a, b, c, d) => match cobb_deg(*a, *b, *c, *d, (cs, rs)) {
            Some(deg) => vec![format!("Cobb {deg:.1}°")],
            None => vec!["Cobb: 선이 너무 짧습니다".into()],
        },
        Shape::Rect(..) | Shape::Ellipse(..) | Shape::Poly(..) | Shape::Mask(..) => {
            let pts = roi_points(shape, (frame.width, frame.height));
            let w = frame.width as usize;
            let vals: Vec<f64> = match &frame.pixels {
                Pixels::Mono(v) => pts.iter().map(|p| v[p.y as usize * w + p.x as usize] as f64).filter(|x| x.is_finite()).collect(),
                Pixels::Rgb(c) => pts
                    .iter()
                    .map(|p| {
                        let i = p.y as usize * w + p.x as usize;
                        (c[i * 3] as f64 + c[i * 3 + 1] as f64 + c[i * 3 + 2] as f64) / 3.0
                    })
                    .collect(),
            };
            let Some(st) = crate::quant::stats(&vals, unit.scale) else {
                return vec!["영역 밖".into()];
            };
            let area_px = roi_area_px(shape);
            let area = match spacing {
                Some((rs, cs)) => fmt_area(area_px * rs * cs, cm),
                None => format!("{area_px:.0} 픽셀²"),
            };
            let head = if unit.label.is_empty() { "평균".to_string() } else { format!("{} 평균", unit.label) };
            vec![
                format!("{head} {}  ± {:.1}", unit.fmt(st.mean), st.sd),
                format!("중앙값 {:.1}  최소 {:.1}  최대 {:.1}", st.median, st.min, st.max),
                format!("면적 {area}  ({} 픽셀)", st.n),
            ]
        }
        Shape::Point(p) => {
            let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
            if x < 0 || y < 0 || x >= frame.width as i64 || y >= frame.height as i64 {
                return vec![];
            }
            let i = y as usize * frame.width as usize + x as usize;
            match &frame.pixels {
                Pixels::Mono(v) => vec![format!("{}{}", if unit.label.is_empty() { String::new() } else { format!("{} ", unit.label) }, unit.fmt(v[i] as f64 * unit.scale))],
                Pixels::Rgb(v) => vec![format!("RGB {} {} {}", v[i * 3], v[i * 3 + 1], v[i * 3 + 2])],
            }
        }
        Shape::Arrow(..) | Shape::Text(..) => vec![],
    }
}

/// Direction of a line, pointing right (down when vertical), so that two endplate lines drawn
/// either way round give the Cobb angle and not 180° minus it.
fn right_dir(p: Pos2, q: Pos2) -> Option<Vec2> {
    let v = q - p;
    let l = v.length();
    if l < 1e-3 {
        return None;
    }
    let v = v / l;
    Some(if v.x < 0.0 || (v.x == 0.0 && v.y < 0.0) { -v } else { v })
}

/// Shift held while drawing a line (length, angle arm, Cobb line, arrow): the moving end `b` put
/// straight across or straight down from `a`, whichever is nearer. Images are shown with square
/// pixels and turned only by quarter turns, so this is horizontal / vertical on screen too.
pub fn snap_line(a: Pos2, b: Pos2) -> Pos2 {
    let d = b - a;
    if d.x.abs() >= d.y.abs() {
        Pos2::new(b.x, a.y)
    } else {
        Pos2::new(a.x, b.y)
    }
}

/// Shift held while drawing a box or an ellipse: the moving corner `b` put so the box is a square
/// (the ellipse a circle), as big as the larger side, on the side the pointer is.
pub fn snap_square(a: Pos2, b: Pos2) -> Pos2 {
    let d = b - a;
    let s = d.x.abs().max(d.y.abs());
    let sign = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };
    Pos2::new(a.x + s * sign(d.x), a.y + s * sign(d.y))
}

/// Cobb angle in degrees between line (a, b) and line (c, d); `(sx, sy)` = mm per pixel across /
/// down. 0° = parallel; above 90° for severe curves (both lines taken left to right).
pub fn cobb_deg(a: Pos2, b: Pos2, c: Pos2, d: Pos2, (sx, sy): (f64, f64)) -> Option<f64> {
    let dir = |p: Pos2, q: Pos2| -> Option<(f64, f64)> {
        let (x, y) = ((q.x - p.x) as f64 * sx, (q.y - p.y) as f64 * sy);
        let l = x.hypot(y);
        if l < 1e-6 {
            return None;
        }
        let (x, y) = (x / l, y / l);
        Some(if x < 0.0 || (x == 0.0 && y < 0.0) { (-x, -y) } else { (x, y) })
    };
    let (u, v) = (dir(a, b)?, dir(c, d)?);
    Some((u.0 * v.0 + u.1 * v.1).clamp(-1.0, 1.0).acos().to_degrees())
}

/// Where line p + s·u meets line q + t·w.
fn meet(p: Pos2, u: Vec2, q: Pos2, w: Vec2) -> Option<Pos2> {
    let den = u.x * w.y - u.y * w.x;
    if den.abs() < 1e-6 {
        return None;
    }
    let t = ((q.x - p.x) * w.y - (q.y - p.y) * w.x) / den;
    Some(p + u * t)
}

fn angle_between(a: Vec2, b: Vec2) -> f32 {
    let (a, b) = (a.normalized(), b.normalized());
    a.dot(b).clamp(-1.0, 1.0).acos()
}

fn dashed(painter: &Painter, pts: &[Pos2], stroke: Stroke) {
    if pts.len() >= 2 {
        painter.extend(egui::Shape::dashed_line(pts, stroke, 5.0, 4.0));
    }
}

/// Points of the arc around `c` with radius `r` from direction `r1` to `r2` (the shorter way).
fn arc_points(c: Pos2, r: f32, r1: Vec2, r2: Vec2) -> Vec<Pos2> {
    let t1 = r1.y.atan2(r1.x);
    let mut dt = r2.y.atan2(r2.x) - t1;
    while dt > std::f32::consts::PI {
        dt -= std::f32::consts::TAU;
    }
    while dt < -std::f32::consts::PI {
        dt += std::f32::consts::TAU;
    }
    let n = ((dt.abs() * r / 3.0).ceil() as usize).clamp(6, 120);
    (0..=n).map(|i| c + Vec2::angled(t1 + dt * i as f32 / n as f32) * r).collect()
}

/// Faint dashed guide showing which angle a Cobb measurement is: an arc where the two lines
/// meet (with the lines extended to there), or else where their perpendiculars meet (the
/// textbook drawing), or, when both are far away, a small copy of the angle between the lines.
/// Returns where the label goes: inside the measured angle, just past the arc.
fn cobb_guide(painter: &Painter, a: Pos2, b: Pos2, c: Pos2, d: Pos2, col: Color32) -> (Pos2, Align2) {
    let fallback = (if b.x >= a.x { b } else { a } + Vec2::new(10.0, -6.0), Align2::LEFT_BOTTOM);
    let (Some(u1), Some(u2)) = (right_dir(a, b), right_dir(c, d)) else { return fallback };
    let th = angle_between(u1, u2);
    let faint = Stroke::new(1.3_f32, col.gamma_multiply(0.6));
    let (m1, m2) = (a + (b - a) * 0.5, c + (d - c) * 0.5);
    let span = (b - a).length().max((d - c).length()).max(20.0);
    let view = painter.clip_rect().shrink(6.0);
    let near = |x: Pos2| x.distance(m1).min(x.distance(m2));
    let ok = |x: Pos2| view.contains(x) && near(x) <= 3.0 * span;
    let tol = 1.5_f32.to_radians();
    let draw_arc = |x: Pos2, r1: Vec2, r2: Vec2, r: f32| -> (Pos2, Align2) {
        if th > 0.3_f32.to_radians() {
            dashed(painter, &arc_points(x, r, r1, r2), faint);
        }
        let bis = (r1.normalized() + r2.normalized()).normalized();
        let bis = if bis.is_finite() { bis } else { Vec2::new(r1.y, -r1.x).normalized() };
        // the text runs away from the arc along the bisector
        let h = if bis.x > 0.35 { egui::Align::Min } else if bis.x < -0.35 { egui::Align::Max } else { egui::Align::Center };
        let v = if bis.y > 0.35 { egui::Align::Min } else if bis.y < -0.35 { egui::Align::Max } else { egui::Align::Center };
        let at = x + bis * (r + 9.0);
        if view.contains(at) {
            (at, Align2([h, v]))
        } else {
            fallback
        }
    };
    // 1. the lines themselves, extended to where they meet
    if let Some(x) = meet(m1, u1, m2, u2) {
        if ok(x) {
            let (r1, r2) = (m1 - x, m2 - x);
            let r2 = if (angle_between(r1, r2) - th).abs() < tol {
                Some(r2)
            } else if (angle_between(r1, -r2) - th).abs() < tol {
                Some(-r2)
            } else {
                None
            };
            if let Some(r2) = r2 {
                for (p, q) in [(a, b), (c, d)] {
                    let end = if p.distance(x) < q.distance(x) { p } else { q };
                    dashed(painter, &[end, x], faint);
                }
                let r = (near(x) * 0.3).clamp(22.0, 60.0);
                if r2.dot(m2 - x) < 0.0 {
                    // the lines cross between the two: show the ray past the crossing too
                    dashed(painter, &[x, x + r2.normalized() * r * 1.5], faint);
                }
                return draw_arc(x, r1, r2, r);
            }
        }
    }
    // 2. perpendiculars from the middle of each line
    let (n1, n2) = (Vec2::new(-u1.y, u1.x), Vec2::new(-u2.y, u2.x));
    if let Some(y) = meet(m1, n1, m2, n2) {
        let (r1, r2) = (m1 - y, m2 - y);
        if ok(y) && (angle_between(r1, r2) - th).abs() < tol {
            dashed(painter, &[m1, y], faint);
            dashed(painter, &[m2, y], faint);
            for (m, n) in [(m1, r1), (m2, r2)] {
                // small right-angle mark at the foot of each perpendicular
                let (t, k) = (n.normalized() * -7.0, Vec2::new(n.y, -n.x).normalized() * 7.0);
                painter.add(egui::Shape::line(vec![m + t, m + t + k, m + k], faint));
            }
            return draw_arc(y, r1, r2, (near(y) * 0.3).clamp(22.0, 60.0));
        }
    }
    // 3. a small copy of the angle between the two lines
    let o = m1 + (m2 - m1) * 0.5;
    let r = ((m2 - m1).length() * 0.25).clamp(22.0, 40.0);
    dashed(painter, &[o, o + u1 * r * 1.6], faint);
    dashed(painter, &[o, o + u2 * r * 1.6], faint);
    draw_arc(o, u1, u2, r)
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

pub const COLOR: Color32 = Color32::from_rgb(255, 210, 60);
pub const SELECTED: Color32 = Color32::from_rgb(90, 220, 255);

fn shadow_text(p: &Painter, pos: Pos2, align: Align2, text: &str, size: f32, col: Color32) {
    p.text(pos + Vec2::new(1.0, 1.0), align, text, FontId::proportional(size), Color32::BLACK);
    p.text(pos, align, text, FontId::proportional(size), col);
}

/// Draw one annotation. `to_screen` maps image pixel coordinates to the screen.
pub fn draw(painter: &Painter, shape: &Shape, selected: bool, labels: &[String], to_screen: &dyn Fn(Pos2) -> Pos2) {
    draw_with(painter, shape, selected, COLOR, labels, to_screen)
}

/// Draw one annotation in colour `base` (cyan while selected).
pub fn draw_with(painter: &Painter, shape: &Shape, selected: bool, base: Color32, labels: &[String], to_screen: &dyn Fn(Pos2) -> Pos2) {
    let col = if selected { SELECTED } else { base };
    let stroke = Stroke::new(if selected { 2.4_f32 } else { 1.8 }, col);
    let label_at: Pos2;
    let mut label_align: Option<Align2> = None;
    match shape {
        Shape::Line(a, b) => {
            let (sa, sb) = (to_screen(*a), to_screen(*b));
            painter.line_segment([sa, sb], stroke);
            for p in [sa, sb] {
                painter.circle_filled(p, 3.0, col);
            }
            label_at = sb + Vec2::new(8.0, -8.0);
        }
        Shape::Arrow(a, b) => {
            let (sa, sb) = (to_screen(*a), to_screen(*b));
            painter.line_segment([sa, sb], stroke);
            let dir = (sb - sa).normalized();
            if dir.is_finite() {
                let n = Vec2::new(-dir.y, dir.x);
                let head = 12.0;
                painter.add(egui::Shape::convex_polygon(
                    vec![sb, sb - dir * head + n * head * 0.45, sb - dir * head - n * head * 0.45],
                    col,
                    Stroke::NONE,
                ));
            }
            label_at = sb;
        }
        Shape::Angle(a, b, c) => {
            let (sa, sb, sc) = (to_screen(*a), to_screen(*b), to_screen(*c));
            painter.line_segment([sa, sb], stroke);
            painter.line_segment([sb, sc], stroke);
            for p in [sa, sb, sc] {
                painter.circle_filled(p, 3.0, col);
            }
            label_at = sb + Vec2::new(10.0, -10.0);
        }
        Shape::Rect(a, b) => {
            let c = [*a, Pos2::new(b.x, a.y), *b, Pos2::new(a.x, b.y)].map(to_screen);
            painter.add(egui::Shape::closed_line(c.to_vec(), stroke));
            label_at = c.iter().fold(c[0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m }) + Vec2::new(6.0, 4.0);
        }
        Shape::Ellipse(a, b) => {
            let (cx, cy) = ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            let (rx, ry) = ((b.x - a.x) / 2.0, (b.y - a.y) / 2.0);
            let pts: Vec<Pos2> = (0..72)
                .map(|i| {
                    let t = i as f32 / 72.0 * std::f32::consts::TAU;
                    to_screen(Pos2::new(cx + rx * t.cos(), cy + ry * t.sin()))
                })
                .collect();
            let br = pts.iter().fold(pts[0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m });
            painter.add(egui::Shape::closed_line(pts, stroke));
            label_at = br + Vec2::new(6.0, 4.0);
        }
        Shape::Text(a, t) => {
            let sa = to_screen(*a);
            shadow_text(painter, sa, Align2::LEFT_BOTTOM, t, 15.0, col);
            if selected {
                let r = painter.layout_no_wrap(t.clone(), FontId::proportional(15.0), col).rect;
                painter.rect_stroke(egui::Rect::from_min_size(sa - Vec2::new(2.0, r.height() + 2.0), r.size() + Vec2::splat(4.0)), 2.0, Stroke::new(1.0_f32, col));
            }
            return;
        }
        Shape::Poly(v) => {
            let pts: Vec<Pos2> = v.iter().map(|p| to_screen(*p)).collect();
            if pts.is_empty() {
                return;
            }
            let br = pts.iter().fold(pts[0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m });
            painter.add(egui::Shape::closed_line(pts, stroke));
            label_at = br + Vec2::new(6.0, 4.0);
        }
        Shape::Mask(m) => {
            for [a, b] in m.edges() {
                painter.line_segment([to_screen(a), to_screen(b)], stroke);
            }
            let (b0, b1) = m.bbox();
            let corners = [b0, Pos2::new(b1.x, b0.y), b1, Pos2::new(b0.x, b1.y)].map(to_screen);
            label_at = corners.iter().fold(corners[0], |m, p| if p.x + p.y > m.x + m.y { *p } else { m }) + Vec2::new(6.0, 4.0);
        }
        Shape::Point(a) => {
            let sa = to_screen(*a);
            painter.line_segment([sa - Vec2::new(6.0, 0.0), sa + Vec2::new(6.0, 0.0)], stroke);
            painter.line_segment([sa - Vec2::new(0.0, 6.0), sa + Vec2::new(0.0, 6.0)], stroke);
            label_at = sa + Vec2::new(8.0, -8.0);
        }
        Shape::Cobb(a, b, c, d) => {
            let (sa, sb, sc, sd) = (to_screen(*a), to_screen(*b), to_screen(*c), to_screen(*d));
            let (at, align) = cobb_guide(painter, sa, sb, sc, sd, col);
            label_at = at;
            label_align = Some(align);
            painter.line_segment([sa, sb], stroke);
            painter.line_segment([sc, sd], stroke);
            for p in [sa, sb, sc, sd] {
                painter.circle_filled(p, 3.0, col);
            }
        }
    }
    let rect_like = is_area(shape);
    let size = if matches!(shape, Shape::Cobb(..)) { 15.0 } else { 13.5 };
    for (i, l) in labels.iter().enumerate() {
        let pos = label_at + Vec2::new(0.0, i as f32 * 16.0);
        let align = label_align.unwrap_or(if rect_like { Align2::LEFT_TOP } else { Align2::LEFT_BOTTOM });
        shadow_text(painter, pos, align, l, size, col);
    }
    if selected {
        for p in shape.points() {
            let s = to_screen(p);
            painter.rect_stroke(egui::Rect::from_center_size(s, Vec2::splat(7.0)), 0.0, Stroke::new(1.0_f32, Color32::WHITE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn key(n: u32) -> AKey {
        (ImgKey::File(PathBuf::from("x.dcm")), n)
    }

    #[test]
    fn add_select_delete_undo() {
        let mut s = Store::default();
        let k = key(0);
        let id = s.add(k.clone(), Shape::Line(Pos2::new(10.0, 10.0), Pos2::new(50.0, 10.0)));
        assert_eq!(s.hit(&k, Pos2::new(30.0, 12.0), 4.0), Some(id));
        assert_eq!(s.hit(&k, Pos2::new(30.0, 40.0), 4.0), None);
        assert!(s.delete_selected());
        assert!(s.list(&k).is_empty());
        assert!(s.undo());
        assert_eq!(s.list(&k).len(), 1);
    }

    #[test]
    fn clear_image_series_all() {
        let mut s = Store::default();
        for n in 0..3 {
            s.add(key(n), Shape::Point(Pos2::new(1.0, 1.0)));
            s.add(key(n), Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(5.0, 5.0)));
        }
        assert_eq!(s.clear_image(&key(0)), 2);
        assert_eq!(s.clear_keys(&[key(1)]), 2);
        assert_eq!(s.total(), 2);
        assert_eq!(s.clear_all(), 2);
        assert_eq!(s.total(), 0);
    }

    #[test]
    fn duplicate_and_move() {
        let mut s = Store::default();
        s.add(key(0), Shape::Ellipse(Pos2::new(0.0, 0.0), Pos2::new(10.0, 10.0)));
        assert_eq!(s.duplicate_selected(&[key(0), key(1), key(2)]), 2);
        s.begin_move();
        s.move_selected(Vec2::new(5.0, 0.0));
        assert!(s.hit(&key(0), Pos2::new(14.0, 5.0), 1.0).is_some());
        assert!(s.hit(&key(1), Pos2::new(14.0, 5.0), 0.5).is_none());
    }

    #[test]
    fn shift_snaps() {
        let a = Pos2::new(10.0, 10.0);
        assert_eq!(snap_line(a, Pos2::new(40.0, 14.0)), Pos2::new(40.0, 10.0));
        assert_eq!(snap_line(a, Pos2::new(7.0, -30.0)), Pos2::new(10.0, -30.0));
        assert_eq!(snap_square(a, Pos2::new(30.0, 15.0)), Pos2::new(30.0, 30.0));
        assert_eq!(snap_square(a, Pos2::new(4.0, 30.0)), Pos2::new(-10.0, 30.0));
        assert_eq!(snap_square(a, Pos2::new(-5.0, 2.0)), Pos2::new(-5.0, -5.0));
    }

    #[test]
    fn roi_and_angle_values() {
        let f = Frame { width: 4, height: 4, pixels: Pixels::Mono((0..16).map(|v| v as f32).collect()), min: 0.0, max: 15.0, partial: false };
        let u = ValueUnit { label: "PDFF", suffix: "%", scale: 1.0 };
        let l = measure(&Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(4.0, 4.0)), &f, Some((1.0, 1.0)), false, &u);
        assert!(l[0].starts_with("PDFF 평균 7.5 %"), "{l:?}");
        // Cobb: lines tilted +20° and -15° -> 35°, whichever way each was drawn; > 90° kept
        let tilt = |deg: f32, flip: bool| {
            let v = Vec2::angled(deg.to_radians()) * 50.0;
            if flip { (Pos2::new(100.0, 100.0) + v, Pos2::new(100.0, 100.0)) } else { (Pos2::new(100.0, 100.0), Pos2::new(100.0, 100.0) + v) }
        };
        let ((a1, b1), (c1, d1)) = (tilt(-20.0, false), tilt(15.0, true));
        assert!((cobb_deg(a1, b1, c1 + Vec2::new(0.0, 200.0), d1 + Vec2::new(0.0, 200.0), (1.0, 1.0)).unwrap() - 35.0).abs() < 0.01);
        let ((a1, b1), (c1, d1)) = (tilt(-50.0, true), tilt(55.0, false));
        assert!((cobb_deg(a1, b1, c1, d1, (1.0, 1.0)).unwrap() - 105.0).abs() < 0.01);
        assert_eq!(cobb_deg(a1, a1, c1, d1, (1.0, 1.0)), None);
        assert_eq!(measure(&Shape::Cobb(Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(0.0, 5.0), Pos2::new(10.0, 5.0)), &f, Some((1.0, 1.0)), false, &u), vec!["Cobb 0.0°".to_string()]);
        let a = measure(&Shape::Angle(Pos2::new(1.0, 0.0), Pos2::new(0.0, 0.0), Pos2::new(0.0, 1.0)), &f, Some((1.0, 1.0)), false, &u);
        assert_eq!(a[0], "90.0°");
    }

    #[test]
    fn erase_part_of_roi() {
        let mut s = Store::default();
        let k = key(0);
        s.add(k.clone(), Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(10.0, 10.0)));
        assert_eq!(roi_points(&s.list(&k)[0].shape, (20, 20)).len(), 100);
        s.begin_edit(&k);
        assert!(s.erase(&k, Pos2::new(0.0, 5.0), 2.6, 2.6, (20, 20), None));
        let n = roi_points(&s.list(&k)[0].shape, (20, 20)).len();
        assert!(n < 100 && n > 80, "{n}");
        // a hole in the middle is allowed
        assert!(s.erase(&k, Pos2::new(5.0, 5.0), 1.0, 1.0, (20, 20), None));
        assert!(!roi_points(&s.list(&k)[0].shape, (20, 20)).contains(&Pos2::new(5.5, 5.5)));
        // erase everything: the ROI disappears; undo brings it back
        s.begin_edit(&k);
        assert!(s.erase(&k, Pos2::new(5.0, 5.0), 20.0, 20.0, (20, 20), None));
        assert!(s.list(&k).is_empty());
        assert!(s.undo());
        assert_eq!(s.list(&k).len(), 1);
    }

    #[test]
    fn auto_draft_replaced_in_one_undo_step() {
        let mut s = Store::default();
        let k = key(0);
        s.add(k.clone(), Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(4.0, 4.0))); // drawn by hand
        let auto = RoiTag { auto: true, ..Default::default() };
        let mk = |x: f32| (Shape::Rect(Pos2::new(x, 0.0), Pos2::new(x + 2.0, 2.0)), auto);
        assert_eq!(s.replace_auto(&k, &|a| a.tag.auto, vec![mk(10.0), mk(20.0), mk(30.0)]), 3);
        assert_eq!(s.list(&k).len(), 4);
        // running the draft again replaces the three, keeps the hand-drawn one
        s.replace_auto(&k, &|a| a.tag.auto, vec![mk(40.0)]);
        assert_eq!(s.list(&k).len(), 2);
        assert!(s.undo());
        assert_eq!(s.list(&k).len(), 4);
        assert!(s.undo());
        assert_eq!(s.list(&k).len(), 1);
    }
}
