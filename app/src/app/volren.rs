//! GPU volume rendering of a CT series, shown in the whole image area (analysis module).
//!
//! The technique is the one 3D Slicer's "Volume Rendering" module uses (VTK's GPU ray-cast mapper):
//! the series is a 3-D texture, and for every screen pixel a fragment shader walks a ray through
//! it, looks each sample up in a transfer function (HU → colour and opacity, `crate::volprops`,
//! the presets of 3D Slicer), shades it with the local density gradient and composites front to
//! back, stopping once the ray is opaque. Rays start at a per-pixel random offset so that the
//! sampling steps do not show as rings.
//!
//! Work is split between the processors: the decoder threads read the slices in parallel, this
//! thread reduces them, and the graphics card holds the volume and draws it. The volume is never
//! kept in main memory: each slice goes to the card as soon as it is read (the model fills in while
//! loading), as 16-bit floats — 2 bytes per voxel of video memory.

use super::*;
use crate::volprops::{self, PRESETS};
use eframe::glow::{self, HasContext};
use std::sync::{Arc, Mutex};

/// Voxels kept at most (2 bytes each on the graphics card); larger series are reduced in-plane.
const MAX_VOXELS: usize = 120_000_000;
/// Longest ray in steps.
const MAX_STEPS: f32 = 1400.0;

const VERT: &str = r#"
out vec2 v_ndc;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_ndc = p * 2.0 - 1.0;
    gl_Position = vec4(v_ndc, 0.0, 1.0);
}
"#;

const FRAG: &str = r#"
uniform sampler3D u_vol;
uniform sampler2D u_tf;
uniform mat3 u_view;    // view axes -> patient
uniform mat3 u_p2t;     // patient -> along the texture axes (mm)
uniform vec3 u_size;    // volume extent along the texture axes, mm
uniform vec3 u_texel;   // one texel in texture coordinates
uniform vec3 u_pivot;
uniform vec2 u_pan;
uniform float u_zoom;
uniform float u_aspect;
uniform float u_step;   // mm
uniform float u_unit;   // distance the opacities of the transfer function refer to, mm
uniform float u_radius; // mm
uniform vec3 u_cmin;
uniform vec3 u_cmax;
uniform vec4 u_light;   // ambient, diffuse, specular, power
uniform int u_shade;
uniform int u_mip;
uniform int u_bg;
uniform int u_mipgrey;  // 1 = grey MIP with a window (CTA)
uniform vec2 u_win;     // window low / high, in texture values
in vec2 v_ndc;
out vec4 o_col;

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453);
}

vec3 gradient(vec3 p) {
    vec3 d = u_texel;
    vec3 g = vec3(
        texture(u_vol, p + vec3(d.x, 0.0, 0.0)).r - texture(u_vol, p - vec3(d.x, 0.0, 0.0)).r,
        texture(u_vol, p + vec3(0.0, d.y, 0.0)).r - texture(u_vol, p - vec3(0.0, d.y, 0.0)).r,
        texture(u_vol, p + vec3(0.0, 0.0, d.z)).r - texture(u_vol, p - vec3(0.0, 0.0, d.z)).r);
    return g / (2.0 * d * u_size);
}

void main() {
    vec3 bg = u_bg == 1 ? mix(vec3(0.757, 0.765, 0.910), vec3(0.455, 0.471, 0.745), v_ndc.y * 0.5 + 0.5)
                        : mix(vec3(0.035, 0.040, 0.055), vec3(0.075, 0.085, 0.110), v_ndc.y * 0.5 + 0.5);
    float tanf = 0.2679;                       // 15 degrees: a 30 degree field of view
    float dist = u_radius / 0.2588;
    float fit = max(1.0, 1.0 / u_aspect);
    vec2 s = (v_ndc - u_pan) / u_zoom * fit;
    vec3 ro_v = vec3(0.0, 0.0, dist);
    vec3 rd_v = normalize(vec3(s.x * u_aspect * tanf, s.y * tanf, -1.0));
    vec3 ro_m = u_p2t * (u_view * ro_v);
    vec3 rd_m = u_p2t * (u_view * rd_v);       // unit length: the texture axes are orthonormal
    vec3 ro = ro_m / u_size + u_pivot;
    vec3 rd = rd_m / u_size;
    vec3 inv = 1.0 / (rd + vec3(equal(rd, vec3(0.0))) * 1e-9);
    vec3 ta = (u_cmin - ro) * inv;
    vec3 tb = (u_cmax - ro) * inv;
    vec3 tmin = min(ta, tb);
    vec3 tmax = max(ta, tb);
    float t0 = max(max(tmin.x, tmin.y), max(tmin.z, 0.0));
    float t1 = min(tmax.x, min(tmax.y, tmax.z));
    if (t0 >= t1) {
        o_col = vec4(bg, 1.0);
        return;
    }
    float t = t0 + hash(gl_FragCoord.xy) * u_step;
    vec4 acc = vec4(0.0);
    float vmax = 0.0;
    float corr = u_step / u_unit;
    for (int i = 0; i < 1500; i++) {
        if (t >= t1) break;
        vec3 p = ro + rd * t;
        float v = texture(u_vol, p).r;
        if (u_mip == 1) {
            vmax = max(vmax, v);
        } else {
            vec4 c = texture(u_tf, vec2(v, 0.5));
            if (c.a > 0.002) {
                float a = 1.0 - pow(1.0 - min(c.a, 0.999), corr);
                vec3 col = c.rgb;
                if (u_shade == 1) {
                    vec3 g = gradient(p);
                    float gl = length(g);
                    float w = smoothstep(0.002, 0.02, gl);
                    float ndl = abs(dot(g / max(gl, 1e-6), rd_m));
                    vec3 lit = c.rgb * (u_light.x + u_light.y * ndl) + vec3(u_light.z * pow(ndl, u_light.w));
                    col = mix(c.rgb * (u_light.x + u_light.y * 0.75), lit, w);
                }
                acc.rgb += (1.0 - acc.a) * a * col;
                acc.a += (1.0 - acc.a) * a;
                if (acc.a > 0.985) break;
            }
        }
        t += u_step;
    }
    if (u_mip == 1 && u_mipgrey == 1) {
        float g = clamp((vmax - u_win.x) / max(u_win.y - u_win.x, 1e-6), 0.0, 1.0);
        o_col = vec4(mix(bg * 0.25, vec3(1.0), g), 1.0);
    } else if (u_mip == 1) {
        vec4 c = texture(u_tf, vec2(vmax, 0.5));
        o_col = vec4(mix(bg * 0.25, c.rgb, c.a), 1.0);
    } else {
        o_col = vec4(acc.rgb + (1.0 - acc.a) * bg, 1.0);
    }
}
"#;

#[derive(Clone, Copy)]
struct Params {
    pivot: [f32; 3],
    view: [f32; 9],
    p2t: [f32; 9],
    size: [f32; 3],
    pan: [f32; 2],
    zoom: f32,
    step: f32,
    unit: f32,
    radius: f32,
    cmin: [f32; 3],
    cmax: [f32; 3],
    light: [f32; 4],
    shade: bool,
    mip: bool,
    bg: i32,
    mip_grey: bool,
    win: [f32; 2],
}

struct GlRes {
    prog: glow::Program,
    vao: glow::VertexArray,
    vol: Option<glow::Texture>,
    tf: Option<glow::Texture>,
    dims: (usize, usize, usize),
}

/// What the paint callback (the only place with the graphics context) picks up.
#[derive(Default)]
struct Shared {
    alloc: Option<(usize, usize, usize)>,
    slices: Vec<(usize, Vec<u16>)>,
    tf: Option<Vec<u8>>,
    params: Option<Params>,
    res: Option<GlRes>,
    error: Option<String>,
    free: bool,
    uploaded: usize,
}

unsafe fn build_program(gl: &glow::Context) -> Result<GlRes, String> {
    let v = gl.version();
    let head = if v.is_embedded {
        if v.major < 3 {
            return Err(format!("이 그래픽 장치는 3D 텍스처를 지원하지 않습니다 (OpenGL ES {}.{}).", v.major, v.minor));
        }
        "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler3D;\nprecision highp sampler2D;\n"
    } else {
        if (v.major, v.minor) < (3, 3) {
            return Err(format!("이 그래픽 장치는 OpenGL 3.3 이상이 아닙니다 ({}.{}).", v.major, v.minor));
        }
        "#version 330 core\n"
    };
    let prog = gl.create_program()?;
    let mut shaders = Vec::new();
    for (kind, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)] {
        let s = gl.create_shader(kind)?;
        gl.shader_source(s, &format!("{head}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(format!("셰이더 오류: {}", gl.get_shader_info_log(s)));
        }
        gl.attach_shader(prog, s);
        shaders.push(s);
    }
    gl.link_program(prog);
    if !gl.get_program_link_status(prog) {
        return Err(format!("셰이더 연결 오류: {}", gl.get_program_info_log(prog)));
    }
    for s in shaders {
        gl.detach_shader(prog, s);
        gl.delete_shader(s);
    }
    Ok(GlRes { prog, vao: gl.create_vertex_array()?, vol: None, tf: None, dims: (0, 0, 0) })
}

unsafe fn paint(sh: &mut Shared, gl: &glow::Context, aspect: f32) {
    if sh.free {
        if let Some(r) = sh.res.take() {
            if let Some(t) = r.vol {
                gl.delete_texture(t);
            }
            if let Some(t) = r.tf {
                gl.delete_texture(t);
            }
            gl.delete_program(r.prog);
            gl.delete_vertex_array(r.vao);
        }
        *sh = Shared::default();
        return;
    }
    if sh.error.is_some() {
        return;
    }
    if sh.res.is_none() {
        match build_program(gl) {
            Ok(r) => sh.res = Some(r),
            Err(e) => {
                sh.error = Some(e);
                return;
            }
        }
    }
    let Some(res) = sh.res.as_mut() else { return };
    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
    if let Some((w, h, d)) = sh.alloc.take() {
        if let Some(t) = res.vol.take() {
            gl.delete_texture(t);
        }
        let max = gl.get_parameter_i32(glow::MAX_3D_TEXTURE_SIZE) as usize;
        if w.max(h).max(d) > max {
            sh.error = Some(format!("이 그래픽 장치가 다룰 수 있는 3D 크기({max})보다 큰 시리즈입니다 ({w}×{h}×{d})."));
            return;
        }
        while gl.get_error() != glow::NO_ERROR {}
        let tex = match gl.create_texture() {
            Ok(t) => t,
            Err(e) => {
                sh.error = Some(e);
                return;
            }
        };
        gl.bind_texture(glow::TEXTURE_3D, Some(tex));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_R, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_3D, k, v as i32);
        }
        gl.tex_image_3d(glow::TEXTURE_3D, 0, glow::R16F as i32, w as i32, h as i32, d as i32, 0, glow::RED, glow::HALF_FLOAT, None);
        // start as air everywhere: slices not read yet stay clear
        let zero = vec![0u8; w * h * 2];
        for k in 0..d {
            gl.tex_sub_image_3d(glow::TEXTURE_3D, 0, 0, 0, k as i32, w as i32, h as i32, 1, glow::RED, glow::HALF_FLOAT, glow::PixelUnpackData::Slice(&zero));
        }
        if gl.get_error() != glow::NO_ERROR {
            gl.delete_texture(tex);
            sh.error = Some(format!("그래픽 메모리가 부족합니다 ({} MB 필요).", w * h * d * 2 / 1_048_576));
            return;
        }
        res.vol = Some(tex);
        res.dims = (w, h, d);
        sh.uploaded = 0;
    }
    if let Some(tex) = res.vol {
        if !sh.slices.is_empty() {
            gl.bind_texture(glow::TEXTURE_3D, Some(tex));
            let (w, h, d) = res.dims;
            for (k, data) in sh.slices.drain(..) {
                if k < d && data.len() == w * h {
                    let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
                    gl.tex_sub_image_3d(glow::TEXTURE_3D, 0, 0, 0, k as i32, w as i32, h as i32, 1, glow::RED, glow::HALF_FLOAT, glow::PixelUnpackData::Slice(bytes));
                    sh.uploaded += 1;
                }
            }
        }
    }
    if let Some(lut) = sh.tf.take() {
        let tex = match res.tf {
            Some(t) => t,
            None => match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    sh.error = Some(e);
                    return;
                }
            },
        };
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, volprops::LUT_N as i32, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&lut));
        res.tf = Some(tex);
    }
    let (Some(vol), Some(tf), Some(p)) = (res.vol, res.tf, sh.params) else { return };
    gl.use_program(Some(res.prog));
    gl.bind_vertex_array(Some(res.vao));
    gl.active_texture(glow::TEXTURE1);
    gl.bind_texture(glow::TEXTURE_2D, Some(tf));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_3D, Some(vol));
    let loc = |n: &str| gl.get_uniform_location(res.prog, n);
    gl.uniform_1_i32(loc("u_vol").as_ref(), 0);
    gl.uniform_1_i32(loc("u_tf").as_ref(), 1);
    gl.uniform_matrix_3_f32_slice(loc("u_view").as_ref(), false, &p.view);
    gl.uniform_matrix_3_f32_slice(loc("u_p2t").as_ref(), false, &p.p2t);
    gl.uniform_3_f32(loc("u_size").as_ref(), p.size[0], p.size[1], p.size[2]);
    let (w, h, d) = res.dims;
    gl.uniform_3_f32(loc("u_texel").as_ref(), 1.0 / w.max(1) as f32, 1.0 / h.max(1) as f32, 1.0 / d.max(1) as f32);
    gl.uniform_3_f32_slice(loc("u_pivot").as_ref(), &p.pivot);
    gl.uniform_2_f32(loc("u_pan").as_ref(), p.pan[0], p.pan[1]);
    gl.uniform_1_f32(loc("u_zoom").as_ref(), p.zoom);
    gl.uniform_1_f32(loc("u_aspect").as_ref(), aspect);
    gl.uniform_1_f32(loc("u_step").as_ref(), p.step);
    gl.uniform_1_f32(loc("u_unit").as_ref(), p.unit);
    gl.uniform_1_f32(loc("u_radius").as_ref(), p.radius);
    gl.uniform_3_f32(loc("u_cmin").as_ref(), p.cmin[0], p.cmin[1], p.cmin[2]);
    gl.uniform_3_f32(loc("u_cmax").as_ref(), p.cmax[0], p.cmax[1], p.cmax[2]);
    gl.uniform_4_f32(loc("u_light").as_ref(), p.light[0], p.light[1], p.light[2], p.light[3]);
    gl.uniform_1_i32(loc("u_shade").as_ref(), p.shade as i32);
    gl.uniform_1_i32(loc("u_mip").as_ref(), p.mip as i32);
    gl.uniform_1_i32(loc("u_bg").as_ref(), p.bg);
    gl.uniform_1_i32(loc("u_mipgrey").as_ref(), p.mip_grey as i32);
    gl.uniform_2_f32(loc("u_win").as_ref(), p.win[0], p.win[1]);
    gl.draw_arrays(glow::TRIANGLES, 0, 3);
    gl.bind_vertex_array(None);
    gl.use_program(None);
}

/// Body mask of one slice: the non-air regions at least 30 % as large as the largest one (the
/// trunk, or both thighs) — the couch and tubes, separated from the body by air, are left out.
fn body_mask(tissue: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut label = vec![0u32; w * h];
    let mut sizes: Vec<usize> = vec![0];
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !tissue[start] || label[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        let mut n = 0;
        stack.push(start);
        label[start] = id;
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = (i % w, i / w);
            for j in [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
                if tissue[j] && label[j] == 0 {
                    label[j] = id;
                    stack.push(j);
                }
            }
        }
        sizes.push(n);
    }
    let best = sizes.iter().copied().max().unwrap_or(0);
    label.iter().map(|l| *l != 0 && sizes[*l as usize] * 10 >= best * 3).collect()
}

struct Job {
    keys: Vec<AKey>,
    stride: usize,
    dims: (usize, usize),
    next: usize,
}

pub(super) struct VolRen {
    pub open: bool,
    /// hide the side panels while the 3-D view is open
    pub wide: bool,
    closing: bool,
    shared: Arc<Mutex<Shared>>,
    job: Option<Job>,
    pub preset: usize,
    pub shift: f32,
    pub gain: f32,
    /// 0 fast, 1 normal, 2 fine
    pub quality: u8,
    pub body_only: bool,
    pub slicer_bg: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    pub(super) quad: bool,
    planes: Vec<Vec<u16>>,
    slices: [Option<(usize, usize, egui::TextureHandle)>; 3],
    cursor: [f32; 3],
    pivot: [f32; 3],
    picked: Option<[f32; 3]>,
    mode: egui::Key,
    pub crop: [f32; 6],
    p2t: [f32; 9],
    size: [f32; 3],
    voxel: f32,
    dims: (usize, usize, usize),
    total: usize,
    title: String,
    note: String,
    lut_sig: Option<(usize, u32, u32)>,
    half: Vec<u16>,
    fullscreen: bool,
    src: Option<(usize, bool)>,
    /// CT angiography: hide bone (done while loading), grey MIP with a window
    pub bone_rm: bool,
    pub bone_hu: f32,
    pub bone_grow_mm: f32,
    pub force_mip: bool,
    pub mip_grey: bool,
    /// MIP window centre / width, HU
    pub mip_wl: (f32, f32),
    /// stack index of each texture slice (z), and the source image size / spacing / reduction
    pub order: Vec<usize>,
    pub src_px: (usize, usize),
    pub sp: (f64, f64),
    pub stride: usize,
}

impl Default for VolRen {
    fn default() -> Self {
        VolRen {
            open: false,
            wide: true,
            closing: false,
            shared: Arc::new(Mutex::new(Shared::default())),
            job: None,
            preset: 1,
            shift: 0.0,
            gain: 1.0,
            quality: 1,
            body_only: true,
            slicer_bg: false,
            yaw: 0.5,
            pitch: 0.2,
            zoom: 1.0,
            pan: [0.0, 0.0],
            quad: false,
            planes: Vec::new(),
            slices: Default::default(),
            cursor: [0.5; 3],
            pivot: [0.5; 3],
            picked: None,
            mode: egui::Key::R,
            crop: [0.0, 1.0, 0.0, 1.0, 0.0, 1.0],
            p2t: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            size: [1.0; 3],
            voxel: 1.0,
            dims: (0, 0, 0),
            total: 0,
            title: String::new(),
            note: String::new(),
            lut_sig: None,
            half: Vec::new(),
            fullscreen: false,
            src: None,
            bone_rm: false,
            bone_hu: 700.0,
            bone_grow_mm: 1.5,
            force_mip: false,
            mip_grey: true,
            mip_wl: (300.0, 800.0),
            order: Vec::new(),
            src_px: (0, 0),
            sp: (1.0, 1.0),
            stride: 1,
        }
    }
}

impl VolRen {
    pub fn busy(&self) -> bool {
        self.job.is_some() || (self.open && self.shared.lock().map(|s| !s.slices.is_empty() || s.alloc.is_some() || s.tf.is_some()).unwrap_or(false))
    }
    /// Camera axes (right, up, towards the viewer) in patient coordinates (L, P, S positive).
    fn sample(&self, pos: [f32;3]) -> u16 {
        let (w,h,d) = self.dims;
        let [x,y,z] = std::array::from_fn(|i| {
            let n = [w,h,d][i];
            ((pos[i].clamp(0.0,1.0)*n as f32) as usize).min(n-1)
        });
        self.planes.get(z).and_then(|s| s.get(y*w+x)).copied().unwrap_or(0)
    }

    fn pick(&self, rect: Rect, point: Pos2) -> Option<[f32;3]> {
        if self.planes.is_empty() { return None; }
        let aspect = rect.width()/rect.height();
        let fit = (1.0/aspect).max(1.0)/self.zoom;
        let dx = ((point.x-rect.center().x)*2.0/rect.width()-self.pan[0])*fit*aspect*0.2679;
        let dy = ((rect.center().y-point.y)*2.0/rect.height()-self.pan[1])*fit*0.2679;
        let axes=self.axes();
        let axis=|a: usize,i: usize| (0..3).map(|k| axes[a][k]*self.p2t[k*3+i]).sum::<f32>()/self.size[i];
        let dist=self.size.iter().map(|s|s*s).sum::<f32>().sqrt()*0.5/0.2588;
        let origin: [f32;3]=std::array::from_fn(|i| self.pivot[i]+dist*axis(2,i));
        let dir: [f32;3]=std::array::from_fn(|i| dx*axis(0,i)+dy*axis(1,i)-axis(2,i));
        let (mut near,mut far)=(0.0_f32,f32::INFINITY);
        for i in 0..3 {
            let (lo,hi)=(self.crop[i*2],self.crop[i*2+1]);
            if dir[i].abs()<1e-9 {
                if origin[i]<lo || origin[i]>hi { return None; }
            } else {
                let (a,b)=((lo-origin[i])/dir[i],(hi-origin[i])/dir[i]);
                near=near.max(a.min(b)); far=far.min(a.max(b));
            }
        }
        if near>=far {return None;}
        let preset=&PRESETS[self.preset];
        let mip=preset.mip || self.force_mip;
        let lut=volprops::lut(preset,self.shift,self.gain);
        let mut best=None;
        let mut peak=0;
        let step=(self.voxel*0.5).max((far-near)/3000.0).max(0.01);
        let mut t=near;
        while t<=far {
            let p=std::array::from_fn(|i|origin[i]+t*dir[i]);
            let v=self.sample(p);
            if mip && v>peak {peak=v;best=Some(p);}
            if !mip && lut[(v as usize*(volprops::LUT_N-1)/4095)*4+3]>2 { return Some(p); }
            t+=step;
        }
        best
    }

    fn slice_pane(&mut self, ui: &mut egui::Ui, pane: Rect, axes: [usize;3]) {
        let [a,b,n]=axes;
        let dims=[self.dims.0,self.dims.1,self.dims.2];
        let extent=Vec2::new(self.size[a],self.size[b]);
        let scale=(pane.width()/extent.x).min(pane.height()/extent.y);
        let rect=Rect::from_center_size(pane.center(),extent*scale);
        let reverse=b==2;
        let vertical=|v:f32| if reverse {1.0-v} else {v};
        let index=((self.cursor[n]*dims[n] as f32) as usize).min(dims[n]-1);
        let loaded=self.job.as_ref().map_or(self.total,|j|j.next);
        if self.slices[n].as_ref().map(|s|(s.0,s.1))!=Some((index,loaded)) {
            let mut pixels=Vec::with_capacity(dims[a]*dims[b]);
            for y in 0..dims[b] {
                for x in 0..dims[a] {
                    let mut p=self.cursor;
                    p[a]=(x as f32+0.5)/dims[a] as f32;
                    p[b]=vertical((y as f32+0.5)/dims[b] as f32);
                    let hu=self.sample(p) as f32+volprops::HU_MIN;
                    pixels.push(((hu+150.0)*255.0/650.0).clamp(0.0,255.0) as u8);
                }
            }
            let image=egui::ColorImage::from_gray([dims[a],dims[b]],&pixels);
            let tex=ui.ctx().load_texture(format!("cta-slice-{n}"),image,egui::TextureOptions::LINEAR);
            self.slices[n]=Some((index,loaded,tex));
        }
        let painter=ui.painter_at(pane);
        painter.image(self.slices[n].as_ref().unwrap().2.id(),rect,Rect::from_min_max(Pos2::ZERO,Pos2::new(1.0,1.0)),Color32::WHITE);
        let point=|x:f32,y:f32| rect.min+Vec2::new(x*rect.width(),vertical(y)*rect.height());
        let box_rect=Rect::from_two_pos(point(self.crop[2*a],self.crop[2*b]),point(self.crop[2*a+1],self.crop[2*b+1]));
        let cursor=point(self.cursor[a],self.cursor[b]);
        let line=Stroke::new(1.0_f32,Color32::GOLD);
        painter.line_segment([Pos2::new(rect.left(),cursor.y),Pos2::new(rect.right(),cursor.y)],line);
        painter.line_segment([Pos2::new(cursor.x,rect.top()),Pos2::new(cursor.x,rect.bottom())],line);
        painter.rect_stroke(box_rect.shrink(1.0),0.0,Stroke::new(2.0_f32,Color32::LIGHT_RED));
        for pos in [box_rect.left_center(),box_rect.right_center(),box_rect.center_top(),box_rect.center_bottom(),box_rect.center()] {
            painter.circle_filled(pos,3.5,Color32::LIGHT_RED);
        }
        let response=ui.interact(rect,ui.id().with(("cta-mpr",n)),Sense::click_and_drag());
        if response.hovered() {
            let wheel=ui.input(|i|i.raw_scroll_delta.y);
            if wheel!=0.0 { self.cursor[n]=((index as f32+0.5+wheel.signum()).clamp(0.5,dims[n] as f32-0.5))/dims[n] as f32; }
        }
        if let Some(pos)=response.interact_pointer_pos() {
            let x=((pos.x-rect.left())/rect.width()).clamp(0.0,1.0);
            let y=vertical(((pos.y-rect.top())/rect.height()).clamp(0.0,1.0));
            if response.clicked() {self.cursor[a]=x; self.cursor[b]=y;}
            if response.dragged() {
                let start=ui.input(|i|i.pointer.press_origin()).unwrap_or(pos);
                let center_id=response.id.with("move");
                if response.drag_started() { ui.data_mut(|d|d.insert_temp(center_id, start.distance(box_rect.center())<=7.0)); }
                if ui.data(|d|d.get_temp::<bool>(center_id)).unwrap_or(false) {
                    let delta=response.drag_delta();
                    for (axis,change) in [(a,delta.x/rect.width()),(b,delta.y/rect.height()*if reverse {-1.0}else{1.0})] {
                        let change=change.clamp(-self.crop[2*axis],1.0-self.crop[2*axis+1]);
                        self.crop[2*axis]+=change; self.crop[2*axis+1]+=change;
                    }
                    return;
                }
                for (axis,value,edges,offset) in [
                    (a,x,[box_rect.left(),box_rect.right()],start.x),
                    (b,y,if reverse {[box_rect.bottom(),box_rect.top()]}else{[box_rect.top(),box_rect.bottom()]},start.y)
                ] {
                    let id=response.id.with(axis);
                    if response.drag_started() {
                        let side=usize::from((edges[1]-offset).abs()<(edges[0]-offset).abs());
                        ui.data_mut(|d|d.insert_temp(id,((edges[side]-offset).abs()<9.0).then_some(side)));
                    }
                    if let Some(side)=ui.data(|d|d.get_temp::<Option<usize>>(id)).flatten() {
                        let gap=1.0/dims[axis] as f32;
                        self.crop[2*axis+side]=if side==0 {value.min((self.crop[2*axis+1]-gap).max(0.0))}else{value.max((self.crop[2*axis]+gap).min(1.0))};
                    }
                }
            }
        }
        let direction=|axis:usize,sign:f32|dir_letter(std::array::from_fn(|k|self.p2t[3*k+axis]*sign));
        painter.text(pane.right_center(),Align2::RIGHT_CENTER,direction(a,1.0),FontId::proportional(13.0),Color32::WHITE);
        painter.text(pane.center_top(),Align2::CENTER_TOP,direction(b,if reverse {1.0}else{-1.0}),FontId::proportional(13.0),Color32::WHITE);
        painter.text(pane.left_top(),Align2::LEFT_TOP,format!("{} / {} · ROI 테두리 끌기",index+1,dims[n]),FontId::proportional(12.0),Color32::WHITE);
    }
    fn axes(&self) -> [[f32; 3]; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let x = [cy, sy, 0.0];
        let z0 = [sy, -cy, 0.0];
        let z = [z0[0] * cp, z0[1] * cp, sp];
        let y = [-z0[0] * sp, -z0[1] * sp, cp];
        [x, y, z]
    }
}

/// Letter for the patient direction a screen direction points along most.
fn dir_letter(v: [f32; 3]) -> &'static str {
    let a = [v[0].abs(), v[1].abs(), v[2].abs()];
    if a[0] >= a[1] && a[0] >= a[2] {
        if v[0] > 0.0 { "L" } else { "R" }
    } else if a[1] >= a[2] {
        if v[1] > 0.0 { "P" } else { "A" }
    } else if v[2] > 0.0 {
        "S"
    } else {
        "I"
    }
}

impl ViewerApp {
    /// Open the volume view on the series shown in pane `vi`.
    pub(super) fn volren_open(&mut self, vi: usize) {
        let v = &self.views[vi];
        if !(v.kind == MapKind::Ct || v.modality == "CT") {
            self.message = "볼륨 3D는 CT 시리즈에서 쓸 수 있습니다. CT 창을 선택한 뒤 누르세요.".into();
            return;
        }
        let cur = v.geoms.get(v.index).copied().flatten();
        let mut order: Vec<usize> = (0..v.stack.len())
            .filter(|i| match (cur, v.geoms.get(*i).copied().flatten()) {
                (Some(c), Some(g)) => g.parallel_to(&c) && g.rows == c.rows && g.cols == c.cols,
                (None, _) => true,
                _ => false,
            })
            .collect();
        if let Some(c) = cur {
            let n = c.normal();
            order.sort_by(|a, b| {
                let (pa, pb) = (v.geoms[*a].map(|g| g.position_along(n)).unwrap_or(0.0), v.geoms[*b].map(|g| g.position_along(n)).unwrap_or(0.0));
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        // some series hold two images per position (two reconstructions): one per position
        if let Some(c) = cur {
            let n = c.normal();
            let mut last = f64::NEG_INFINITY;
            order.retain(|i| {
                let p = v.geoms[*i].map(|g| g.position_along(n)).unwrap_or(0.0);
                let keep = p - last > 0.05;
                if keep {
                    last = p;
                }
                keep
            });
        }
        if order.len() < 3 {
            self.message = "3D로 만들 만큼 영상이 없습니다 (같은 방향 영상 3장 이상 필요).".into();
            return;
        }
        let (src, sp) = match cur {
            Some(c) => ((c.cols as usize, c.rows as usize), (c.col_sp, c.row_sp)),
            None => ((v.last_dims.0 as usize, v.last_dims.1 as usize), (1.0, 1.0)),
        };
        if src.0 < 8 || src.1 < 8 {
            self.message = "영상 크기를 아직 알 수 없습니다. 영상이 보인 뒤 다시 누르세요.".into();
            return;
        }
        let dz = match cur {
            Some(c) => {
                let n = c.normal();
                let mut d: Vec<f64> = order.windows(2).filter_map(|w| Some((v.geoms[w[1]]?.position_along(n) - v.geoms[w[0]]?.position_along(n)).abs())).filter(|d| *d > 1e-3).collect();
                d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                d.get(d.len() / 2).copied().unwrap_or(1.0)
            }
            None => 1.0,
        };
        let mut stride = 1;
        while src.0.div_ceil(stride) * src.1.div_ceil(stride) * order.len() > MAX_VOXELS {
            stride += 1;
        }
        let (w, h) = (src.0.div_ceil(stride), src.1.div_ceil(stride));
        let keys: Vec<AKey> = order.iter().map(|i| v.stack[*i].clone()).collect();
        let (row, col, nor) = match cur {
            Some(g) => (g.row, g.col, g.normal()),
            None => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        };
        let title = v.title.clone();
        let r = &mut self.volren;
        // rows of the matrix = the texture axes, stored column by column
        r.p2t = [row[0] as f32, col[0] as f32, nor[0] as f32, row[1] as f32, col[1] as f32, nor[1] as f32, row[2] as f32, col[2] as f32, nor[2] as f32];
        r.size = [(src.0 as f64 * sp.0) as f32, (src.1 as f64 * sp.1) as f32, (order.len() as f64 * dz) as f32];
        r.voxel = ((sp.0 * stride as f64) * (sp.1 * stride as f64) * dz).cbrt() as f32;
        r.dims = (w, h, keys.len());
        r.total = keys.len();
        r.title = title;
        r.note = if stride > 1 { format!("큰 시리즈라 평면 해상도를 1/{stride}로 줄였습니다.") } else { String::new() };
        r.crop = [0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
        r.pan = [0.0, 0.0];
        r.zoom = 1.0;
        r.lut_sig = None;
        r.cursor = [0.5, 0.5, (order.iter().position(|i| *i == v.index).unwrap_or(order.len()/2) as f32 + 0.5) / order.len() as f32];
        r.pivot = [0.5; 3];
        r.picked = None;
        r.quad = false;
        r.slices = Default::default();
        r.planes.clear();
        r.order = order.clone();
        r.src_px = src;
        r.sp = sp;
        r.stride = stride;
        r.src = Some((vi, r.body_only));
        if r.half.is_empty() {
            r.half = (0..4096).map(|i| volprops::half(i as f32 / volprops::HU_SPAN)).collect();
        }
        if let Ok(mut s) = r.shared.lock() {
            s.slices.clear();
            s.error = None;
            s.free = false;
            s.alloc = Some(r.dims);
        }
        r.job = Some(Job { keys, stride, dims: (w, h), next: 0 });
        r.open = true;
        r.closing = false;
    }

    pub(super) fn volren_close(&mut self, ctx: &egui::Context) {
        if self.volren.open {
            self.volren.closing = true;
            self.volren.job = None;
            if self.volren.fullscreen {
                self.volren.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            ctx.request_repaint();
        }
    }

    /// Reduce the slices that have been read and hand them to the graphics card.
    pub(super) fn volren_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.volren.job.as_mut() else { return };
        let backlog = self.volren.shared.lock().map(|s| s.slices.len()).unwrap_or(0);
        let mut out: Vec<(usize, Vec<u16>)> = Vec::new();
        let mut failed = None;
        // ask for the slices ahead so the decoder threads work in parallel
        for k in job.next..(job.next + 8).min(job.keys.len()) {
            let _ = self.dec.get(&job.keys[k].0, false);
        }
        while job.next < job.keys.len() && out.len() + backlog < 24 {
            let key = &job.keys[job.next];
            let img = match self.dec.get(&key.0, true) {
                Entry::Ready(img) if !img.frames.is_empty() => img,
                Entry::Ready(_) => {
                    job.next += 1;
                    continue;
                }
                Entry::Loading => break,
                Entry::Failed(e) => {
                    failed = Some(e);
                    break;
                }
            };
            let f = &img.frames[(key.1 as usize).min(img.frames.len() - 1)];
            let Pixels::Mono(px) = &f.pixels else {
                failed = Some("컬러 영상은 볼륨으로 만들 수 없습니다.".into());
                break;
            };
            let (fw, fh) = (f.width as usize, f.height as usize);
            let (w, h) = job.dims;
            let st = job.stride;
            let mut hu = vec![-1024.0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (mut sum, mut n) = (0.0f32, 0u32);
                    for dy in 0..st {
                        for dx in 0..st {
                            let (sx, sy) = (x * st + dx, y * st + dy);
                            if sx < fw && sy < fh {
                                sum += px[sy * fw + sx];
                                n += 1;
                            }
                        }
                    }
                    if n > 0 {
                        hu[y * w + x] = sum / n as f32;
                    }
                }
            }
            if self.volren.body_only {
                let tissue: Vec<bool> = hu.iter().map(|v| *v > -400.0).collect();
                let body = body_mask(&tissue, w, h);
                for (v, b) in hu.iter_mut().zip(body) {
                    if !b && *v > -400.0 {
                        *v = -1024.0;
                    }
                }
            }
            if self.volren.bone_rm {
                let (sxs, sys) = (self.volren.sp.0 * st as f64, self.volren.sp.1 * st as f64);
                let bone = crate::vessel::bone_mask_slice(&hu, w, h, sxs, sys, self.volren.bone_hu, 1.0, 40.0, self.volren.bone_grow_mm as f64);
                for (v, b) in hu.iter_mut().zip(bone) {
                    if b {
                        *v = -1024.0;
                    }
                }
            }
            if self.volren.quad {
                self.volren.planes.resize_with(self.volren.total, Vec::new);
                self.volren.planes[job.next] = hu.iter().map(|v| (*v - volprops::HU_MIN).round().clamp(0.0,4095.0) as u16).collect();
            }
            let half = &self.volren.half;
            out.push((job.next, hu.iter().map(|v| half[((*v - volprops::HU_MIN).round().clamp(0.0, 4095.0)) as usize]).collect()));
            job.next += 1;
        }
        let done = job.next >= job.keys.len();
        if let Ok(mut s) = self.volren.shared.lock() {
            s.slices.extend(out);
        }
        if let Some(e) = failed {
            self.volren.note = format!("영상을 읽지 못했습니다: {e}");
            self.volren.job = None;
        } else if done {
            self.volren.job = None;
        }
        ctx.request_repaint();
    }

    /// The 3-D view, filling the image area.
    pub(super) fn volren_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::from_rgb(9, 10, 14));
        let bar_h = 34.0;
        let bar = Rect::from_min_size(full.min, Vec2::new(full.width(), bar_h));
        let view = Rect::from_min_max(Pos2::new(full.left(), full.top() + bar_h), full.max);
        let view = if self.volren.quad && view.width()>16.0 && view.height()>16.0 {
            let c = view.center();
            for (axes, rect) in [
                ([0,1,2], Rect::from_min_max(view.min,c)),
                ([0,2,1], Rect::from_min_max(view.left_center(),view.center_bottom())),
                ([1,2,0], Rect::from_min_max(c,view.max)),
            ] { self.volren.slice_pane(ui, rect.shrink(2.0), axes); }
            Rect::from_min_max(view.center_top(), view.right_center()).shrink(2.0)
        } else { view };
        let mut close = false;
        let mut restart = false;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(bar.shrink2(Vec2::new(8.0, 4.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("볼륨 3D").strong().color(Color32::from_rgb(120, 200, 255)));
                egui::ComboBox::from_id_salt("vr_preset").width(150.0).selected_text(if self.volren.force_mip { "MIP" } else { PRESETS[self.volren.preset].label }).show_ui(ui, |ui| {
                    for (i, p) in PRESETS.iter().enumerate() {
                        if ui.selectable_label(!self.volren.force_mip && self.volren.preset == i, p.label).on_hover_text(p.name).clicked() { self.volren.preset = i; self.volren.force_mip = false; }
                    }
                });
                ui.add(egui::Slider::new(&mut self.volren.shift, -600.0..=600.0).text("기준 이동").fixed_decimals(0).suffix(" HU")).on_hover_text("색·투명도 기준을 HU 축에서 옮깁니다. 오른쪽: 더 단단한 것만 보임 / 왼쪽: 무른 조직까지 보임");
                ui.add(egui::Slider::new(&mut self.volren.gain, 0.1..=3.0).text("불투명도").fixed_decimals(1));
                ui.separator();
                for (name, yaw, pitch) in [("앞", 0.0f32, 0.0f32), ("뒤", std::f32::consts::PI, 0.0), ("왼", std::f32::consts::FRAC_PI_2, 0.0), ("오른", -std::f32::consts::FRAC_PI_2, 0.0), ("위", 0.0, 1.5), ("아래", 0.0, -1.5)] {
                    if ui.small_button(name).on_hover_text("환자의 이 방향에서 봅니다").clicked() {
                        self.volren.yaw = yaw;
                        self.volren.pitch = pitch;
                        self.volren.pan = [0.0, 0.0];
                    }
                }
                if ui.small_button("맞춤").on_hover_text("확대·이동을 처음으로 (더블클릭)").clicked() {
                    self.volren.pivot = [0.5;3];
            self.volren.zoom = 1.0;
                    self.volren.pan = [0.0, 0.0];
                }
                ui.separator();
                ui.menu_button("설정", |ui| {
                    ui.set_min_width(250.0);
                    ui.label(RichText::new("정밀도").strong());
                    ui.horizontal(|ui| {
                        for (i, n) in ["빠름", "보통", "정밀"].iter().enumerate() {
                            ui.selectable_value(&mut self.volren.quality, i as u8, *n);
                        }
                    });
                    if ui.checkbox(&mut self.volren.body_only, "침대 제거").on_hover_text("몸과 떨어진 침대·튜브를 지웁니다 (다시 읽습니다)").changed() {
                        restart = true;
                    }
                    ui.checkbox(&mut self.volren.slicer_bg, "밝은 배경 (Slicer 방식)");
                    ui.separator();
                    ui.label(RichText::new("CT 혈관조영 (CTA)").strong());
                    if ui.checkbox(&mut self.volren.bone_rm, "뼈 제거").on_hover_text("피질골(HU ≥ 기준)과 그 안의 골수(1–40 cm² 구멍)를 지웁니다. 뼈에 붙은 혈관은 함께 잘릴 수 있습니다 (다시 읽습니다)").changed() {
                        restart = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("피질골 ≥").small());
                        if ui.add(egui::DragValue::new(&mut self.volren.bone_hu).speed(5.0).range(300.0..=2000.0).suffix(" HU")).drag_stopped() && self.volren.bone_rm {
                            restart = true;
                        }
                        ui.label(RichText::new("넓히기").small());
                        if ui.add(egui::DragValue::new(&mut self.volren.bone_grow_mm).speed(0.1).range(0.0..=5.0).suffix(" mm")).drag_stopped() && self.volren.bone_rm {
                            restart = true;
                        }
                    });
                    ui.checkbox(&mut self.volren.force_mip, "MIP로 보기 (최대 밝기 투영)");
                    ui.checkbox(&mut self.volren.mip_grey, "MIP 흑백 + 창");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("MIP 창 중심/폭").small());
                        ui.add(egui::DragValue::new(&mut self.volren.mip_wl.0).speed(5.0).suffix(" HU"));
                        ui.add(egui::DragValue::new(&mut self.volren.mip_wl.1).speed(5.0).range(10.0..=4000.0).suffix(" HU"));
                    });
                    ui.checkbox(&mut self.volren.wide, "큰 화면 (옆 패널 숨김)");
                    ui.separator();
                    ui.label(RichText::new("자르기 (안쪽을 보려면)").strong());
                    for (a, name) in ["영상 가로", "영상 세로", "슬라이스"].iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*name).small());
                            let (lo, hi) = (self.volren.crop[a * 2], self.volren.crop[a * 2 + 1]);
                            ui.add(egui::Slider::new(&mut self.volren.crop[a * 2], 0.0..=(hi - 0.02).max(0.0)).show_value(false));
                            ui.add(egui::Slider::new(&mut self.volren.crop[a * 2 + 1], (lo + 0.02).min(1.0)..=1.0).show_value(false));
                        });
                    }
                    if ui.button("자르기 해제").clicked() {
                        self.volren.crop = [0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new("✖ 닫기").strong()).on_hover_text("영상 화면으로 돌아갑니다 (Esc)").clicked() {
                        close = true;
                    }
                    if ui.selectable_label(self.volren.fullscreen, "전체 화면").on_hover_text("모니터 전체로 봅니다").clicked() {
                        self.volren.fullscreen = !self.volren.fullscreen;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.volren.fullscreen));
                    }
                    ui.label(RichText::new(&self.volren.title).small().weak());
                });
            });
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if restart {
            if let Some((vi, _)) = self.volren.src {
                let (yaw, pitch, zoom, pan, crop) = (self.volren.yaw, self.volren.pitch, self.volren.zoom, self.volren.pan, self.volren.crop);
                let saved = (self.volren.quad,self.volren.cursor,self.volren.pivot);
                self.volren_open(vi);
                (self.volren.quad,self.volren.cursor,self.volren.pivot) = saved;
                let r = &mut self.volren;
                (r.yaw, r.pitch, r.zoom, r.pan, r.crop) = (yaw, pitch, zoom, pan, crop);
            }
        }

        // --- mouse
        let resp = ui.interact(view, ui.id().with("volren-view"), Sense::click_and_drag());
        if resp.secondary_clicked() {
            self.volren.picked = resp.interact_pointer_pos().and_then(|pos| self.volren.pick(view,pos));
        }
        if resp.hovered() && !ctx.wants_keyboard_input() {
            for key in [egui::Key::P,egui::Key::R,egui::Key::Z] {
                if ui.input(|i| i.key_pressed(key)) { self.volren.mode = key; }
            }
        }
        resp.context_menu(|ui| {
            if ui.add_enabled(self.volren.picked.is_some(),egui::Button::new("이 지점을 회전 중심으로")).clicked() {
                if let Some(p) = self.volren.picked { self.volren.pivot=p; self.volren.cursor=p; self.volren.pan=[0.0;2]; }
                ui.close_menu();
            }
            if ui.button("ROI 중심으로 회전").clicked() {
                self.volren.pivot = std::array::from_fn(|i| (self.volren.crop[i*2]+self.volren.crop[i*2+1])*0.5);
                self.volren.pan=[0.0;2]; ui.close_menu();
            }
            for (key,label) in [(egui::Key::P,"P 이동"),(egui::Key::R,"R 회전"),(egui::Key::Z,"Z 확대/축소")] {
                if ui.selectable_value(&mut self.volren.mode,key,label).clicked() { ui.close_menu(); }
            }
        });
        let mut moving = false;
        let d = resp.drag_delta();
        let shift = ui.input(|i| i.modifiers.shift);
        if resp.dragged_by(egui::PointerButton::Primary) && !shift && self.volren.mode == egui::Key::R {
            self.volren.yaw -= d.x * 0.008;
            self.volren.pitch = (self.volren.pitch + d.y * 0.008).clamp(-1.55, 1.55);
            moving = true;
        } else if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged_by(egui::PointerButton::Primary) && (shift || self.volren.mode == egui::Key::P)) {
            self.volren.pan[0] += d.x * 2.0 / view.width().max(1.0);
            self.volren.pan[1] -= d.y * 2.0 / view.height().max(1.0);
            moving = true;
        } else if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Primary) {
            self.volren.zoom = (self.volren.zoom * (1.0 - d.y * 0.006)).clamp(0.2, 20.0);
            moving = true;
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy != 0.0 {
                self.volren.zoom = (self.volren.zoom * (1.0 + dy * 0.0015)).clamp(0.2, 20.0);
                moving = true;
            }
        }
        if resp.double_clicked() {
            self.volren.pivot = [0.5;3];
            self.volren.zoom = 1.0;
            self.volren.pan = [0.0, 0.0];
        }

        // --- transfer function
        let r = &mut self.volren;
        let sig = (r.preset, r.shift.to_bits(), r.gain.to_bits());
        let preset = &PRESETS[r.preset];
        let lut = (r.lut_sig != Some(sig)).then(|| volprops::lut(preset, r.shift, r.gain));
        r.lut_sig = Some(sig);

        // --- parameters for this frame
        let ax = r.axes();
        let diag = (r.size[0] * r.size[0] + r.size[1] * r.size[1] + r.size[2] * r.size[2]).sqrt();
        let k = [2.0, 1.0, 0.5][r.quality.min(2) as usize] * if moving { 2.0 } else { 1.0 };
        let step = (r.voxel * k).max(diag / MAX_STEPS);
        let params = Params {
            pivot: r.pivot,
            view: [ax[0][0], ax[0][1], ax[0][2], ax[1][0], ax[1][1], ax[1][2], ax[2][0], ax[2][1], ax[2][2]],
            p2t: r.p2t,
            size: r.size,
            pan: r.pan,
            zoom: r.zoom,
            step,
            unit: r.voxel,
            radius: diag / 2.0,
            cmin: [r.crop[0], r.crop[2], r.crop[4]],
            cmax: [r.crop[1], r.crop[3], r.crop[5]],
            light: [preset.ambient.max(0.15), preset.diffuse, preset.specular, preset.power.max(1.0)],
            shade: preset.shade,
            mip: preset.mip || r.force_mip,
            bg: r.slicer_bg as i32,
            mip_grey: r.mip_grey && (preset.mip || r.force_mip),
            win: {
                let (c, w) = r.mip_wl;
                [(c - w / 2.0 - volprops::HU_MIN) / volprops::HU_SPAN, (c + w / 2.0 - volprops::HU_MIN) / volprops::HU_SPAN]
            },
        };
        let (uploaded, error) = {
            let mut s = r.shared.lock().unwrap_or_else(|e| e.into_inner());
            s.params = Some(params);
            if let Some(l) = lut {
                s.tf = Some(l);
            }
            if r.closing || close {
                s.free = true;
            }
            (s.uploaded, s.error.clone())
        };
        let shared = r.shared.clone();
        let aspect = view.width() / view.height().max(1.0);
        ui.painter().with_clip_rect(view).add(egui::PaintCallback {
            rect: view,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_info, painter| {
                if let Ok(mut s) = shared.lock() {
                    unsafe { paint(&mut s, painter.gl(), aspect) };
                }
            })),
        });

        // --- overlay text
        let p = ui.painter().with_clip_rect(view);
        let text_col = if r.slicer_bg { Color32::from_rgb(30, 30, 60) } else { Color32::from_rgb(200, 210, 225) };
        if let Some(e) = &error {
            p.rect_filled(view, 0.0, Color32::from_rgb(14, 16, 22));
            p.text(view.center(), Align2::CENTER_CENTER, format!("볼륨 3D를 그릴 수 없습니다.\n{e}\n\n[표면 3D]는 그래픽 장치 없이도 동작합니다."), FontId::proportional(16.0), Color32::from_rgb(240, 200, 120));
        } else {
            if r.quad {
                let project=|bits:usize|{
                    let local:[f32;3]=std::array::from_fn(|i|(r.crop[2*i+((bits>>i)&1)]-r.pivot[i])*r.size[i]);
                    let patient:[f32;3]=std::array::from_fn(|k|(0..3).map(|i|r.p2t[3*k+i]*local[i]).sum());
                    let camera:[f32;3]=std::array::from_fn(|j|(0..3).map(|k|ax[j][k]*patient[k]).sum());
                    let scale=r.zoom/((diag/2.0/0.2588-camera[2])*0.2679*(1.0/aspect).max(1.0));
                    view.center()+Vec2::new((camera[0]*scale/aspect+r.pan[0])*view.width()*0.5,-(camera[1]*scale+r.pan[1])*view.height()*0.5)
                };
                for corner in 0..8 {for bit in [1,2,4]{if corner&bit==0{
                    p.line_segment([project(corner),project(corner|bit)],Stroke::new(1.0_f32,Color32::from_rgb(228,110,124)));
                }}}
            }
            for (pos, al, v) in [
                (view.right_center() - Vec2::new(10.0, 0.0), Align2::RIGHT_CENTER, ax[0]),
                (view.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, [-ax[0][0], -ax[0][1], -ax[0][2]]),
                (view.center_top() + Vec2::new(0.0, 8.0), Align2::CENTER_TOP, ax[1]),
                (view.center_bottom() - Vec2::new(0.0, 26.0), Align2::CENTER_BOTTOM, [-ax[1][0], -ax[1][1], -ax[1][2]]),
            ] {
                p.text(pos, al, dir_letter(v), FontId::proportional(18.0), text_col);
            }
            if r.job.is_some() || uploaded < r.total {
                let frac = uploaded as f32 / r.total.max(1) as f32;
                let bar = Rect::from_min_size(view.left_top() + Vec2::new(12.0, 10.0), Vec2::new(220.0, 6.0));
                p.rect_filled(bar, 3.0, Color32::from_rgba_unmultiplied(255, 255, 255, 40));
                p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())), 3.0, Color32::from_rgb(90, 180, 255));
                p.text(bar.left_bottom() + Vec2::new(0.0, 4.0), Align2::LEFT_TOP, format!("읽는 중 {uploaded} / {}", r.total), FontId::proportional(12.0), text_col);
            }
            let (w, h, dd) = r.dims;
            let info = format!("{w}×{h}×{dd} · 그래픽 메모리 {} MB · {}{}", w * h * dd * 2 / 1_048_576, preset.name, if r.note.is_empty() { String::new() } else { format!(" · {}", r.note) });
            p.text(view.left_bottom() + Vec2::new(10.0, -6.0), Align2::LEFT_BOTTOM, info, FontId::proportional(12.0), text_col.gamma_multiply(0.75));
            p.text(view.right_bottom() + Vec2::new(-10.0, -6.0), Align2::RIGHT_BOTTOM, "P 이동 · R 회전 · Z 확대 · 우클릭 회전 중심", FontId::proportional(12.0), text_col.gamma_multiply(0.75));
        }
        if moving {
            ctx.request_repaint();
        }
        if r.closing {
            // the callback above freed the graphics memory this frame
            r.slices = Default::default();
        r.planes.clear();
            r.open = false;
            r.closing = false;
            ctx.request_repaint();
        } else if close {
            self.volren_close(&ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_mask_keeps_both_legs_and_drops_the_couch() {
        let (w, h) = (40, 30);
        let mut t = vec![false; w * h];
        for y in 5..20 {
            for x in 4..16 {
                t[y * w + x] = true; // one thigh
            }
            for x in 22..35 {
                t[y * w + x] = true; // the other
            }
        }
        for x in 2..38 {
            t[25 * w + x] = true; // couch: a thin line below, separated by air
        }
        let m = body_mask(&t, w, h);
        assert!(m[10 * w + 8] && m[10 * w + 30]);
        assert!(!m[25 * w + 20]);
        assert!(!m[0]);
    }

    #[test]
    fn camera_axes_are_orthonormal_and_start_from_the_front() {
        let mut r = VolRen::default();
        r.yaw = 0.0;
        r.pitch = 0.0;
        let a = r.axes();
        // from the front: screen right = patient left, up = superior, towards the viewer = anterior
        assert_eq!((dir_letter(a[0]), dir_letter(a[1]), dir_letter(a[2])), ("L", "S", "A"));
        r.yaw = 0.7;
        r.pitch = -0.4;
        let a = r.axes();
        for i in 0..3 {
            for j in 0..3 {
                let d: f32 = (0..3).map(|k| a[i][k] * a[j][k]).sum();
                assert!((d - if i == j { 1.0 } else { 0.0 }).abs() < 1e-5);
            }
        }
    }
}
