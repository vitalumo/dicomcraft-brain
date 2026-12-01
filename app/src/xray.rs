//! Geometry for standing spine radiographs (AP + lateral): circles fitted to the femoral heads,
//! what their sizes say about the projection, spinopelvic angles, and vertebra pose from a free ROI.
//!
//! A radiograph pixel holds the attenuation summed along one ray: no depth. What the divergent
//! beam does encode is *magnification*: an object at distance `s` from the source is enlarged by
//! `SID / s`, so of two equal femoral heads on a lateral film the larger one is the one nearer the
//! tube (farther from the detector). That alone names the *tube-side* head — not whether it is the
//! patient's right or left; for that an asymmetry known from the AP film (different head sizes,
//! different heights) or the DICOM view tag is needed.
//!
//! All lengths here are in millimetres at the detector plane unless stated otherwise.

/// A fitted circle (centre and radius, mm at the detector).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub r: f64,
}

/// Least-squares circle through outline points (Kåsa's algebraic fit). None for fewer than three
/// points or points on a line.
pub fn fit_circle(pts: &[(f64, f64)]) -> Option<Circle> {
    let n = pts.len() as f64;
    if pts.len() < 3 {
        return None;
    }
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let (mut suu, mut suv, mut svv, mut suuu, mut svvv, mut suvv, mut svuu) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let (u, v) = (p.0 - mx, p.1 - my);
        suu += u * u;
        suv += u * v;
        svv += v * v;
        suuu += u * u * u;
        svvv += v * v * v;
        suvv += u * v * v;
        svuu += v * u * u;
    }
    let det = suu * svv - suv * suv;
    if det.abs() < 1e-9 {
        return None;
    }
    let (a, b) = (0.5 * (suuu + suvv), 0.5 * (svvv + svuu));
    let (uc, vc) = ((a * svv - b * suv) / det, (b * suu - a * suv) / det);
    let r = (uc * uc + vc * vc + (suu + svv) / n).sqrt();
    Some(Circle { x: mx + uc, y: my + vc, r })
}

/// The two femoral heads of a lateral film.
#[derive(Clone, Copy, Debug)]
pub struct LateralHeads {
    /// the larger circle: the head nearer the tube
    pub tube: Circle,
    /// the smaller one: the head nearer the detector
    pub detector: Circle,
    /// tube-side radius ÷ detector-side radius (≥ 1)
    pub ratio: f64,
    /// hip axis: the midpoint of the two centres
    pub axis: (f64, f64),
}

pub fn lateral_heads(a: Circle, b: Circle) -> LateralHeads {
    let (tube, detector) = if a.r >= b.r { (a, b) } else { (b, a) };
    LateralHeads { tube, detector, ratio: tube.r / detector.r.max(1e-9), axis: ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0) }
}

/// Size ratio the lateral film should show for two equal heads, from the AP film alone.
///
/// With source–head distances `s_tube`, `s_det = s_tube + D` (D = true distance between the head
/// centres along the beam) and equal true radii R: ratio − 1 = D / s_tube = D · r_tube / (R · SID).
/// The AP film gives D / R directly as (centre distance ÷ mean radius), a pure number that needs
/// no calibration. So: ratio = 1 + (D/R)_AP · r_tube / SID_lateral.
pub fn expected_ratio(d_over_r_ap: f64, r_tube_mm: f64, sid_mm: f64) -> f64 {
    1.0 + d_over_r_ap * r_tube_mm / sid_mm.max(1.0)
}

/// Axial rotation of the pelvis on the lateral film (degrees, unsigned) from the size ratio:
/// rotation shortens the separation along the beam to D·cosθ, so cosθ = (ratio−1)/(expected−1).
/// None when the measured ratio exceeds the expected one by more than noise allows.
pub fn rotation_from_ratio(ratio: f64, expected: f64) -> Option<f64> {
    let c = (ratio - 1.0) / (expected - 1.0).max(1e-9);
    (c <= 1.08).then(|| c.clamp(0.0, 1.0).acos().to_degrees())
}

/// Spinopelvic angles on a lateral film, degrees.
#[derive(Clone, Copy, Debug)]
pub struct Pelvic {
    /// pelvic incidence
    pub pi: f64,
    /// pelvic tilt (positive = sacrum behind the hip axis, the usual case)
    pub pt: f64,
    /// sacral slope
    pub ss: f64,
}

/// From the hip axis and the two ends of the S1 upper endplate (image coordinates, y down).
/// The endplate's lower end is taken as anterior (in standing the sacral plate slopes forward and
/// down); with a level endplate the side away from the hip axis is posterior.
pub fn pelvic_params(axis: (f64, f64), s1_a: (f64, f64), s1_b: (f64, f64)) -> Option<Pelvic> {
    let (dx, dy) = (s1_b.0 - s1_a.0, s1_b.1 - s1_a.1);
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return None;
    }
    let mid = ((s1_a.0 + s1_b.0) / 2.0, (s1_a.1 + s1_b.1) / 2.0);
    let ss = (dy.abs()).atan2(dx.abs()).to_degrees();
    // anterior direction along x
    let ant = if dy.abs() > 1e-6 {
        let lower = if s1_a.1 > s1_b.1 { s1_a } else { s1_b };
        let upper = if s1_a.1 > s1_b.1 { s1_b } else { s1_a };
        (lower.0 - upper.0).signum()
    } else {
        (axis.0 - mid.0).signum()
    };
    let ant = if ant == 0.0 { 1.0 } else { ant };
    // hip axis -> sacral midpoint, with x measured towards posterior and y upwards
    let v = (-(mid.0 - axis.0) * ant, -(mid.1 - axis.1));
    let pt = v.0.atan2(v.1).to_degrees();
    // PI: between the line sacral midpoint -> hip axis and the perpendicular to the endplate
    let (ux, uy) = (dx / len, dy / len);
    let mut nrm = (-uy, ux);
    if nrm.1 < 0.0 {
        nrm = (-nrm.0, -nrm.1); // pointing down (caudal)
    }
    let w = (axis.0 - mid.0, axis.1 - mid.1);
    let wl = w.0.hypot(w.1);
    if wl < 1e-6 {
        return None;
    }
    let cos = ((w.0 * nrm.0 + w.1 * nrm.1) / wl).clamp(-1.0, 1.0);
    Some(Pelvic { pi: cos.acos().to_degrees(), pt, ss })
}

/// Pose of a vertebral body outlined by a free ROI: centre, tilt of its long (endplate) axis from
/// the horizontal, and its extent along and across that axis.
#[derive(Clone, Copy, Debug)]
pub struct BodyPose {
    pub cx: f64,
    pub cy: f64,
    /// degrees, positive = right end of the image lower (y grows downward), in (−90, 90]
    pub tilt: f64,
    /// extent along the endplate axis (width on AP, depth on lateral), mm
    pub along: f64,
    /// extent across it (body height), mm
    pub across: f64,
}

/// Principal axes of the ROI's pixels (mm). The axis closer to the horizontal is the endplate axis.
pub fn body_pose(pts: &[(f64, f64)]) -> Option<BodyPose> {
    let n = pts.len() as f64;
    if pts.len() < 6 {
        return None;
    }
    let (cx, cy) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for p in pts {
        let (u, v) = (p.0 - cx, p.1 - cy);
        sxx += u * u;
        sxy += u * v;
        syy += v * v;
    }
    // orientation of the major axis
    let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let axes = [(theta.cos(), theta.sin()), (-theta.sin(), theta.cos())];
    let extent = |a: (f64, f64)| -> f64 {
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for p in pts {
            let t = (p.0 - cx) * a.0 + (p.1 - cy) * a.1;
            lo = lo.min(t);
            hi = hi.max(t);
        }
        hi - lo
    };
    // the endplate axis is the one nearer the horizontal (a tall narrow outline has its major axis vertical)
    let (e, o) = if axes[0].0.abs() >= axes[1].0.abs() { (axes[0], axes[1]) } else { (axes[1], axes[0]) };
    let e = if e.0 < 0.0 { (-e.0, -e.1) } else { e };
    Some(BodyPose { cx, cy, tilt: e.1.atan2(e.0).to_degrees(), along: extent(e), across: extent(o) })
}

/// Angle between two endplate axes given their tilts (degrees): the Cobb-type angle.
pub fn angle_between(tilt_a: f64, tilt_b: f64) -> f64 {
    let d = (tilt_a - tilt_b).abs() % 180.0;
    d.min(180.0 - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(c: Circle, n: usize, noise: f64) -> Vec<(f64, f64)> {
        (0..n)
            .map(|i| {
                let t = i as f64 / n as f64 * std::f64::consts::TAU;
                let r = c.r + noise * ((i * 7 % 5) as f64 - 2.0);
                (c.x + r * t.cos(), c.y + r * t.sin())
            })
            .collect()
    }

    #[test]
    fn circle_fit() {
        let c = Circle { x: 120.0, y: -40.0, r: 24.5 };
        let f = fit_circle(&ring(c, 60, 0.0)).unwrap();
        assert!((f.x - c.x).abs() < 1e-6 && (f.y - c.y).abs() < 1e-6 && (f.r - c.r).abs() < 1e-6);
        // a hand-drawn outline: a little noise, only two thirds of the circle
        let part: Vec<_> = ring(c, 90, 0.3).into_iter().take(60).collect();
        let f = fit_circle(&part).unwrap();
        assert!((f.r - c.r).abs() < 0.5 && (f.x - c.x).abs() < 0.5, "{f:?}");
        assert!(fit_circle(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]).is_none());
    }

    /// A simulated lateral exposure reproduces the relations used by the analysis.
    #[test]
    fn magnification_names_the_tube_side_head() {
        let sid = 1100.0;
        let (r_true, d_true) = (24.0, 180.0); // head radius, distance between the head centres
        // lateral: detector-side head 150 mm from the detector, the other 180 mm farther
        let (s_det, s_tube) = (sid - 150.0, sid - 150.0 - d_true);
        let near = Circle { x: 0.0, y: 0.0, r: r_true * sid / s_det };
        let far = Circle { x: 3.0, y: 2.0, r: r_true * sid / s_tube };
        let lat = lateral_heads(near, far);
        assert_eq!(lat.tube, far);
        assert!(lat.ratio > 1.2 && lat.ratio < 1.25, "{}", lat.ratio);
        // AP at any magnification gives the same D/R, hence the expected ratio without calibration
        let m_ap = 1.17;
        let d_over_r = (d_true * m_ap) / (r_true * m_ap);
        let exp = expected_ratio(d_over_r, lat.tube.r, sid);
        assert!((exp - lat.ratio).abs() < 1e-9, "{exp} {}", lat.ratio);
        assert!(rotation_from_ratio(lat.ratio, exp).unwrap() < 0.5);
        // pelvis turned 30° about the vertical: separation along the beam is D·cos30
        let s_tube_rot = s_det - d_true * 30f64.to_radians().cos();
        let rot = lateral_heads(near, Circle { x: 0.0, y: 0.0, r: r_true * sid / s_tube_rot });
        let est = rotation_from_ratio(rot.ratio, expected_ratio(d_over_r, rot.tube.r, sid)).unwrap();
        assert!((est - 30.0).abs() < 1.0, "{est}");
    }

    #[test]
    fn pelvic_incidence_is_tilt_plus_slope() {
        // patient facing image right: the endplate's anterior end is to the right and lower
        let ss = 40f64.to_radians();
        let mid = (0.0, 0.0);
        let half = 15.0;
        let (a, b) = ((mid.0 - half * ss.cos(), mid.1 - half * ss.sin()), (mid.0 + half * ss.cos(), mid.1 + half * ss.sin()));
        // hip axis in front of and below the sacral plate so that PT = 15°
        let pt = 15f64.to_radians();
        let l = 100.0;
        let axis = (mid.0 + l * pt.sin(), mid.1 + l * pt.cos());
        let p = pelvic_params(axis, a, b).unwrap();
        assert!((p.ss - 40.0).abs() < 1e-6 && (p.pt - 15.0).abs() < 1e-6, "{p:?}");
        assert!((p.pi - 55.0).abs() < 1e-6, "{p:?}");
        // mirrored film (facing left): same angles
        let m = |q: (f64, f64)| (-q.0, q.1);
        let q = pelvic_params(m(axis), m(a), m(b)).unwrap();
        assert!((q.pi - 55.0).abs() < 1e-6 && (q.pt - 15.0).abs() < 1e-6);
    }

    #[test]
    fn vertebra_pose_from_outline() {
        // a 40 x 28 mm body tilted by 12°
        let t = 12f64.to_radians();
        let mut pts = Vec::new();
        for i in 0..=40 {
            for j in 0..=28 {
                let (u, v) = (i as f64 - 20.0, j as f64 - 14.0);
                pts.push((100.0 + u * t.cos() - v * t.sin(), 50.0 + u * t.sin() + v * t.cos()));
            }
        }
        let p = body_pose(&pts).unwrap();
        assert!((p.tilt - 12.0).abs() < 0.5, "{p:?}");
        assert!((p.along - 40.0).abs() < 1.0 && (p.across - 28.0).abs() < 1.0);
        assert!((p.cx - 100.0).abs() < 1e-6);
        assert!((angle_between(12.0, -18.0) - 30.0).abs() < 1e-9);
        assert!((angle_between(85.0, -85.0) - 10.0).abs() < 1e-9);
    }
}
