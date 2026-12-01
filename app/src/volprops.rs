//! Volume-rendering presets (transfer functions) for CT.
//!
//! The numbers below are the CT presets of 3D Slicer (https://www.slicer.org), taken from its
//! `VolumeRendering/presets.xml`; 3D Slicer is distributed under the BSD-style Slicer License.
//! Generated file: see `installer/third-party.ps1` for the notice shipped with the program.

/// One preset: piecewise-linear opacity and colour over HU, and the shading constants.
pub struct Preset {
    pub name: &'static str,
    pub label: &'static str,
    pub ambient: f32,
    pub diffuse: f32,
    pub specular: f32,
    pub power: f32,
    pub shade: bool,
    pub mip: bool,
    /// (HU, opacity per unit distance)
    pub opacity: &'static [(f32, f32)],
    /// (HU, r, g, b)
    pub color: &'static [(f32, f32, f32, f32)],
}

pub const PRESETS: &[Preset] = &[
    Preset { name: "CT-Bone", label: "뼈 + 연부조직", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-3024.0, 0.0), (-16.4458, 0.0), (641.385, 0.715686), (3071.0, 0.705882)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (-16.4458, 0.729412, 0.254902, 0.301961), (641.385, 0.905882, 0.815686, 0.552941), (3071.0, 1.0, 1.0, 1.0)] },
    Preset { name: "CT-AAA", label: "뼈 (선명)", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-3024.0, 0.0), (143.556, 0.0), (166.222, 0.686275), (214.389, 0.696078), (419.736, 0.833333), (3071.0, 0.803922)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (143.556, 0.615686, 0.356863, 0.184314), (166.222, 0.882353, 0.603922, 0.290196), (214.389, 1.0, 1.0, 1.0), (419.736, 1.0, 0.937033, 0.954531), (3071.0, 0.827451, 0.658824, 1.0)] },
    Preset { name: "CT-Cardiac", label: "연부조직 + 뼈", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-3024.0, 0.0), (-77.6875, 0.0), (94.9518, 0.285714), (179.052, 0.553571), (260.439, 0.848214), (3071.0, 0.875)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (-77.6875, 0.54902, 0.25098, 0.14902), (94.9518, 0.882353, 0.603922, 0.290196), (179.052, 1.0, 0.937033, 0.954531), (260.439, 0.615686, 0.0, 0.0), (3071.0, 0.827451, 0.658824, 1.0)] },
    Preset { name: "CT-Muscle", label: "근육", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-3024.0, 0.0), (-155.407, 0.0), (217.641, 0.676471), (419.736, 0.833333), (3071.0, 0.803922)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (-155.407, 0.54902, 0.25098, 0.14902), (217.641, 0.882353, 0.603922, 0.290196), (419.736, 1.0, 0.937033, 0.954531), (3071.0, 0.827451, 0.658824, 1.0)] },
    Preset { name: "CT-Soft-Tissue", label: "연부조직", ambient: 0.2, diffuse: 1.0, specular: 0.0, power: 1.0, shade: false, mip: false,
        opacity: &[(-2048.0, 0.0), (-167.01, 0.0), (-160.0, 1.0), (240.0, 1.0), (3661.0, 1.0)],
        color: &[(-2048.0, 0.0, 0.0, 0.0), (-167.01, 0.0, 0.0, 0.0), (-160.0, 0.0556356, 0.0556356, 0.0556356), (240.0, 1.0, 1.0, 1.0), (3661.0, 1.0, 1.0, 1.0)] },
    Preset { name: "CT-Fat", label: "지방", ambient: 0.2, diffuse: 1.0, specular: 0.0, power: 1.0, shade: false, mip: false,
        opacity: &[(-1000.0, 0.0), (-100.0, 0.0), (-99.0, 0.15), (-60.0, 0.15), (-59.0, 0.0), (101.2, 0.0), (952.0, 0.0)],
        color: &[(-1000.0, 0.3, 0.3, 1.0), (-497.5, 0.3, 1.0, 0.3), (-99.0, 0.0, 0.0, 1.0), (-76.946, 0.0, 1.0, 0.0), (-65.481, 0.835431, 0.888889, 0.0165387), (83.89, 1.0, 0.0, 0.0), (463.28, 1.0, 0.0, 0.0), (659.15, 1.0, 0.912535, 0.0374849), (2952.0, 1.0, 0.300267, 0.299886)] },
    Preset { name: "CT-Chest-Contrast-Enhanced", label: "조영 증강", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-3024.0, 0.0), (67.0106, 0.0), (251.105, 0.446429), (439.291, 0.625), (3071.0, 0.616071)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (67.0106, 0.54902, 0.25098, 0.14902), (251.105, 0.882353, 0.603922, 0.290196), (439.291, 1.0, 0.937033, 0.954531), (3071.0, 0.827451, 0.658824, 1.0)] },
    Preset { name: "CT-Coronary-Arteries-3", label: "혈관 강조", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: false,
        opacity: &[(-2048.0, 0.0), (128.643, 0.0), (129.982, 0.0982143), (173.636, 0.669643), (255.884, 0.857143), (584.878, 0.866071), (3661.0, 1.0)],
        color: &[(-2048.0, 0.0, 0.0, 0.0), (128.643, 0.0, 0.0, 0.0), (129.982, 0.615686, 0.0, 0.0156863), (173.636, 0.909804, 0.454902, 0.0), (255.884, 0.886275, 0.886275, 0.886275), (584.878, 0.968627, 0.968627, 0.968627), (3661.0, 1.0, 1.0, 1.0)] },
    Preset { name: "CT-Lung", label: "폐", ambient: 0.2, diffuse: 1.0, specular: 0.0, power: 1.0, shade: true, mip: false,
        opacity: &[(-1000.0, 0.0), (-600.0, 0.0), (-599.0, 0.15), (-400.0, 0.15), (-399.0, 0.0), (2952.0, 0.0)],
        color: &[(-1000.0, 0.3, 0.3, 1.0), (-600.0, 0.0, 0.0, 1.0), (-530.0, 0.134704, 0.781726, 0.0724558), (-460.0, 0.929244, 1.0, 0.109473), (-400.0, 0.888889, 0.254949, 0.0240258), (2952.0, 1.0, 0.3, 0.3)] },
    Preset { name: "CT-Bones", label: "뼈 (반투명)", ambient: 0.2, diffuse: 1.0, specular: 0.0, power: 1.0, shade: true, mip: false,
        opacity: &[(-1000.0, 0.0), (152.19, 0.0), (278.93, 0.190476), (952.0, 0.2)],
        color: &[(-1000.0, 0.3, 0.3, 1.0), (-488.0, 0.3, 1.0, 0.3), (463.28, 1.0, 0.0, 0.0), (659.15, 1.0, 0.912535, 0.0374849), (953.0, 1.0, 0.3, 0.3)] },
    Preset { name: "CT-X-ray", label: "X-ray처럼", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: false, mip: false,
        opacity: &[(-3024.0, 0.0), (-200.0, 0.0), (1500.0, 0.05), (3071.0, 0.05)],
        color: &[(-3024.0, 1.0, 1.0, 1.0), (3071.0, 1.0, 1.0, 1.0)] },
    Preset { name: "CT-MIP", label: "최대 밝기 (MIP)", ambient: 0.1, diffuse: 0.9, specular: 0.2, power: 10.0, shade: true, mip: true,
        opacity: &[(-3024.0, 0.0), (-637.62, 0.0), (700.0, 1.0), (3071.0, 1.0)],
        color: &[(-3024.0, 0.0, 0.0, 0.0), (-637.62, 1.0, 1.0, 1.0), (700.0, 1.0, 1.0, 1.0), (3071.0, 1.0, 1.0, 1.0)] },
];

/// Texels of the lookup table; it spans HU_MIN .. HU_MIN + HU_SPAN.
pub const LUT_N: usize = 4096;
pub const HU_MIN: f32 = -1024.0;
pub const HU_SPAN: f32 = 4096.0;

fn lerp_at<const N: usize>(pts: &[(f32, [f32; N])], x: f32) -> [f32; N] {
    match pts.iter().position(|p| p.0 >= x) {
        None => pts.last().map(|p| p.1).unwrap_or([0.0; N]),
        Some(0) => pts[0].1,
        Some(i) => {
            let (a, b) = (pts[i - 1], pts[i]);
            let t = if b.0 > a.0 { (x - a.0) / (b.0 - a.0) } else { 1.0 };
            let mut o = [0.0; N];
            for k in 0..N {
                o[k] = a.1[k] + (b.1[k] - a.1[k]) * t;
            }
            o
        }
    }
}

/// RGBA lookup table of a preset (LUT_N texels). `shift` moves the whole transfer function along
/// the HU axis (the "Shift" slider of 3D Slicer); `gain` scales the opacity.
pub fn lut(p: &Preset, shift: f32, gain: f32) -> Vec<u8> {
    let op: Vec<(f32, [f32; 1])> = p.opacity.iter().map(|o| (o.0, [o.1])).collect();
    let col: Vec<(f32, [f32; 3])> = p.color.iter().map(|c| (c.0, [c.1, c.2, c.3])).collect();
    let mut out = Vec::with_capacity(LUT_N * 4);
    for i in 0..LUT_N {
        let hu = HU_MIN + (i as f32 + 0.5) * HU_SPAN / LUT_N as f32 - shift;
        let c = lerp_at(&col, hu);
        let a = (lerp_at(&op, hu)[0] * gain).clamp(0.0, 1.0);
        out.extend_from_slice(&[(c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8, (a * 255.0).round() as u8]);
    }
    out
}

/// IEEE half-float bits of a value in [0, 1] (what the volume texture stores).
pub fn half(v: f32) -> u16 {
    if !(v > 0.0) {
        return 0;
    }
    let b = v.to_bits();
    let e = ((b >> 23) & 0xff) as i32 - 127 + 15;
    if e <= 0 {
        0
    } else if e >= 31 {
        0x7bff
    } else {
        ((e as u16) << 10) | ((b >> 13) & 0x3ff) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_preset_hides_soft_tissue_and_shows_bone() {
        let p = PRESETS.iter().find(|p| p.name == "CT-Bone").unwrap();
        let t = lut(p, 0.0, 1.0);
        let at = |hu: f32| {
            let i = (((hu - HU_MIN) / HU_SPAN) * LUT_N as f32) as usize;
            [t[i * 4], t[i * 4 + 1], t[i * 4 + 2], t[i * 4 + 3]]
        };
        assert_eq!(at(-500.0)[3], 0, "air is clear");
        assert_eq!(at(-50.0)[3], 0, "fat is clear");
        assert!(at(700.0)[3] > 170, "cortical bone is nearly opaque");
        assert!(at(300.0)[3] > 40 && at(300.0)[3] < at(700.0)[3]);
        // shifting the function by +200 HU makes 150 HU look like -50 HU did
        let s = lut(p, 200.0, 1.0);
        let i = (((150.0 - HU_MIN) / HU_SPAN) * LUT_N as f32) as usize;
        assert_eq!(s[i * 4 + 3], 0);
        assert_eq!(t.len(), LUT_N * 4);
    }

    #[test]
    fn half_float_round_trip() {
        let back = |h: u16| -> f32 {
            let (e, m) = ((h >> 10) & 31, (h & 0x3ff) as f32);
            if e == 0 { 0.0 } else { (1.0 + m / 1024.0) * 2f32.powi(e as i32 - 15) }
        };
        for hu in [-1024.0f32, -1000.0, -100.0, 0.0, 40.0, 300.0, 1500.0, 3000.0] {
            let v = (hu - HU_MIN) / HU_SPAN;
            let r = back(half(v)) * HU_SPAN + HU_MIN;
            assert!((r - hu).abs() <= 2.0, "{hu} -> {r}");
        }
        assert_eq!(half(-1.0), 0);
        assert_eq!(half(f32::NAN), 0);
    }
}
