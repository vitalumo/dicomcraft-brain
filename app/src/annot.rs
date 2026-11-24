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
        }
    }
    pub fn tip(self) -> &'static str {
        match self {
            AnnTool::Line => "끌어서 길이를 잽니다 (L)",
            AnnTool::Angle => "첫 선을 끈 뒤, 세 번째 점을 클릭하면 각도가 나옵니다 (G)",
            AnnTool::Rect => "끌어서 사각형 영역의 평균·표준편차·최소·최대·면적 (B)",
            AnnTool::Ellipse => "끌어서 타원 영역의 평균·표준편차·최소·최대·면적 (E)",
            AnnTool::Arrow => "끌어서 화살표를 그립니다",
            AnnTool::Text => "클릭한 곳에 글자를 씁니다 (T)",
            AnnTool::Point => "클릭한 점의 값을 표시합니다",
            AnnTool::Freehand => "끌어서 영역을 자유롭게 둘러싸면 평균·중앙값·면적이 나옵니다 (근육 ROI 등) (D)",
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
}

impl Shape {
    fn points(&self) -> Vec<Pos2> {
        match self {
            Shape::Line(a, b) | Shape::Rect(a, b) | Shape::Ellipse(a, b) | Shape::Arrow(a, b) => vec![*a, *b],
            Shape::Angle(a, b, c) => vec![*a, *b, *c],
            Shape::Text(a, _) | Shape::Point(a) => vec![*a],
            Shape::Poly(v) => v.first().copied().into_iter().collect(),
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
        }
    }
}

#[derive(Clone, Debug)]
pub struct Ann {
    pub id: u64,
    pub shape: Shape,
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
        let cur = self.map.get(k).cloned().unwrap_or_default();
        self.undo.push((k.clone(), cur));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
    }

    pub fn add(&mut self, k: AKey, shape: Shape) -> u64 {
        self.snapshot(&k);
        self.next += 1;
        let id = self.next;
        self.map.entry(k.clone()).or_default().push(Ann { id, shape });
        self.selected = Some((k, id));
        id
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
        }
    }

    /// Copy the selected annotation onto every other image in `keys` (MicroDicom's
    /// "Duplicate selected in all images of the series").
    pub fn duplicate_selected(&mut self, keys: &[AKey]) -> usize {
        let Some((k, id)) = self.selected.clone() else { return 0 };
        let Some(shape) = self.list(&k).iter().find(|a| a.id == id).map(|a| a.shape.clone()) else { return 0 };
        let mut n = 0;
        for other in keys {
            if *other == k {
                continue;
            }
            self.next += 1;
            let nid = self.next;
            self.map.entry(other.clone()).or_default().push(Ann { id: nid, shape: shape.clone() });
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
        Shape::Rect(..) | Shape::Ellipse(..) | Shape::Poly(..) => {
            let Some(poly) = polygon_of(shape) else { return vec![] };
            let vals = crate::quant::sample_polygon(frame, &poly, (frame.width, frame.height), &|p| p);
            let Some(st) = crate::quant::stats(&vals, unit.scale) else {
                return vec!["영역 밖".into()];
            };
            let area_px = polygon_area(&poly);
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
    let col = if selected { SELECTED } else { COLOR };
    let stroke = Stroke::new(if selected { 2.4_f32 } else { 1.8 }, col);
    let label_at: Pos2;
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
        Shape::Point(a) => {
            let sa = to_screen(*a);
            painter.line_segment([sa - Vec2::new(6.0, 0.0), sa + Vec2::new(6.0, 0.0)], stroke);
            painter.line_segment([sa - Vec2::new(0.0, 6.0), sa + Vec2::new(0.0, 6.0)], stroke);
            label_at = sa + Vec2::new(8.0, -8.0);
        }
    }
    let rect_like = matches!(shape, Shape::Rect(..) | Shape::Ellipse(..) | Shape::Poly(..));
    for (i, l) in labels.iter().enumerate() {
        let pos = label_at + Vec2::new(0.0, i as f32 * 16.0);
        let align = if rect_like { Align2::LEFT_TOP } else { Align2::LEFT_BOTTOM };
        shadow_text(painter, pos, align, l, 13.5, col);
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
    fn roi_and_angle_values() {
        let f = Frame { width: 4, height: 4, pixels: Pixels::Mono((0..16).map(|v| v as f32).collect()), min: 0.0, max: 15.0, partial: false };
        let u = ValueUnit { label: "PDFF", suffix: "%", scale: 1.0 };
        let l = measure(&Shape::Rect(Pos2::new(0.0, 0.0), Pos2::new(4.0, 4.0)), &f, Some((1.0, 1.0)), false, &u);
        assert!(l[0].starts_with("PDFF 평균 7.5 %"), "{l:?}");
        let a = measure(&Shape::Angle(Pos2::new(1.0, 0.0), Pos2::new(0.0, 0.0), Pos2::new(0.0, 1.0)), &f, Some((1.0, 1.0)), false, &u);
        assert_eq!(a[0], "90.0°");
    }
}
