#![cfg_attr(not(feature = "hydrate"), allow(dead_code))]
//! The hero's anatomical 3D spine (C1 to the coccyx, with the intervertebral discs), lying
//! horizontally and rolling slowly about its long axis — rendered with raw WebGL2 from Rust/WebAssembly.
//!
//! The geometry is precomputed: `public/spine/spine.bin`, baked offline by `tools/spine-bake` from a
//! signed-distance-field spine model (sculpted vertebrae per region, sacrum and coccyx, discs), with
//! ambient occlusion and curvature baked per vertex. The file is compressed with the meshoptimizer
//! codec and decoded here in Rust (`meshopt-pure`), then drawn in a single draw call.
//!
//! Shading (a port of the source model's materials, without its post-processing): physically based
//! GGX specular + Lambert diffuse, a key / fill / rim light rig plus a soft studio environment, the
//! baked occlusion (crevices, foramina and the canal get less light) and curvature (concave folds a
//! little darker, convex edges a little lighter), a fine procedural relief and warm/cool mottling of
//! the bone, soft light through the bone near the shadow line (a cheap stand-in for subsurface
//! scattering), and Khronos PBR Neutral tone mapping.

use leptos::html::{Canvas, Div};
use leptos::prelude::*;

// ---------------------------------------------------------------- math (column-major)

type V3 = [f64; 3];

#[derive(Clone, Copy, Debug)]
struct M4([f64; 16]);

impl M4 {
    fn identity() -> Self {
        M4([1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.])
    }
    fn mul(&self, b: &M4) -> M4 {
        let a = &self.0;
        let b = &b.0;
        let mut r = [0.0; 16];
        for c in 0..4 {
            for row in 0..4 {
                r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
            }
        }
        M4(r)
    }
    fn translate(x: f64, y: f64, z: f64) -> M4 {
        let mut m = M4::identity();
        m.0[12] = x;
        m.0[13] = y;
        m.0[14] = z;
        m
    }
    fn scale(s: f64) -> M4 {
        let mut m = M4::identity();
        m.0[0] = s;
        m.0[5] = s;
        m.0[10] = s;
        m
    }
    /// Rotation from Euler angles in 'XYZ' order (three.js `makeRotationFromEuler`).
    fn euler(x: f64, y: f64, z: f64) -> M4 {
        let (a, b) = (x.cos(), x.sin());
        let (c, d) = (y.cos(), y.sin());
        let (e, f) = (z.cos(), z.sin());
        let (ae, af, be, bf) = (a * e, a * f, b * e, b * f);
        let mut t = M4::identity().0;
        t[0] = c * e;
        t[4] = -c * f;
        t[8] = d;
        t[1] = af + be * d;
        t[5] = ae - bf * d;
        t[9] = -b * c;
        t[2] = bf - ae * d;
        t[6] = be + af * d;
        t[10] = a * c;
        M4(t)
    }
    #[cfg(test)]
    fn point(&self, p: V3) -> V3 {
        let m = &self.0;
        [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
        ]
    }
    fn dir(&self, p: V3) -> V3 {
        let m = &self.0;
        norm([m[0] * p[0] + m[4] * p[1] + m[8] * p[2], m[1] * p[0] + m[5] * p[1] + m[9] * p[2], m[2] * p[0] + m[6] * p[1] + m[10] * p[2]])
    }
    fn to_f32(self) -> [f32; 16] {
        self.0.map(|x| x as f32)
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l == 0.0 {
        a
    } else {
        [a[0] / l, a[1] / l, a[2] / l]
    }
}

fn look_at(eye: V3, target: V3, up: V3) -> M4 {
    let z = norm(sub(eye, target));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    let mut m = M4::identity().0;
    m[0] = x[0];
    m[4] = x[1];
    m[8] = x[2];
    m[1] = y[0];
    m[5] = y[1];
    m[9] = y[2];
    m[2] = z[0];
    m[6] = z[1];
    m[10] = z[2];
    m[12] = -dot(x, eye);
    m[13] = -dot(y, eye);
    m[14] = -dot(z, eye);
    M4(m)
}

fn perspective(fov_deg: f64, aspect: f64, near: f64, far: f64) -> M4 {
    let f = 1.0 / (fov_deg.to_radians() / 2.0).tan();
    let mut m = [0.0; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = -(far + near) / (far - near);
    m[11] = -1.0;
    m[14] = -2.0 * far * near / (far - near);
    M4(m)
}

/// sRGB hex color -> linear working space, times `intensity`.
fn lin(hex: u32, intensity: f64) -> [f32; 3] {
    let c = |v: u32| {
        let s = v as f64 / 255.0;
        let l = if s < 0.04045 { s * 0.0773993808 } else { (s * 0.9478672986 + 0.0521327014).powf(2.4) };
        (l * intensity) as f32
    };
    [c((hex >> 16) & 255), c((hex >> 8) & 255), c(hex & 255)]
}

// ---------------------------------------------------------------- the baked model

/// The decoded model: every bone and disc in one vertex buffer (16 bytes per vertex, see
/// tools/spine-bake) and one index buffer.
struct Model {
    lo: [f32; 3],
    hi: [f32; 3],
    verts: Vec<u8>,
    idx: Vec<u32>,
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "truncated".to_string())
}

/// Parses and decodes `spine.bin` (format documented in tools/spine-bake/src/main.rs).
#[cfg(feature = "hydrate")]
fn decode_model(b: &[u8]) -> Result<Model, String> {
    use meshoptimizer as mo;
    if b.get(0..4) != Some(b"MSPN") || u32_at(b, 4)? != 1 {
        return Err("not a spine model".into());
    }
    let parts = u32_at(b, 8)? as usize;
    let f = |i: usize| u32_at(b, 12 + i * 4).map(f32::from_bits);
    let lo = [f(0)?, f(1)?, f(2)?];
    let hi = [f(3)?, f(4)?, f(5)?];
    let head = 36;
    let mut blob = head + parts * 24;
    let mut verts: Vec<u8> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for p in 0..parts {
        let h = head + p * 24;
        let (vc, ic, vb, ib) = (u32_at(b, h + 4)? as usize, u32_at(b, h + 8)? as usize, u32_at(b, h + 12)? as usize, u32_at(b, h + 16)? as usize);
        let vsrc = b.get(blob..blob + vb).ok_or("truncated")?;
        let isrc = b.get(blob + vb..blob + vb + ib).ok_or("truncated")?;
        blob += vb + ib;
        let base = (verts.len() / 16) as u32;
        let start = verts.len();
        verts.resize(start + vc * 16, 0);
        mo::decode_vertex_buffer(&mut verts[start..], vc, 16, vsrc, vb).map_err(|e| format!("{e:?}"))?;
        let mut part = vec![0u32; ic];
        mo::decode_index_buffer(&mut part, ic, isrc, ib).map_err(|e| format!("{e:?}"))?;
        idx.extend(part.into_iter().map(|i| i + base));
    }
    Ok(Model { lo, hi, verts, idx })
}

/// Where the model sits in the scene: the source is in millimetres, y up (C1 at the top), the front of
/// the body +z. In the hero it lies horizontally: the neck on the left, the sacrum on the right, the
/// back facing up; about 9.4 scene units long, centred on the origin.
fn placement(lo: [f32; 3], hi: [f32; 3]) -> M4 {
    let c: V3 = [0, 1, 2].map(|k| (lo[k] as f64 + hi[k] as f64) / 2.0);
    let length = (hi[1] - lo[1]) as f64;
    // model (x, y, z) -> scene (z, -x, -y): world X = -y, world Y = -z, world Z = x
    let orient = M4([0., 0., 1., 0., -1., 0., 0., 0., 0., -1., 0., 0., 0., 0., 0., 1.]);
    M4::scale(9.4 / length).mul(&orient).mul(&M4::translate(-c[0], -c[1], -c[2]))
}

// ---------------------------------------------------------------- shading

const VERT: &str = r#"#version 300 es
precision highp float;
layout(location = 0) in vec4 aPos;   // u16 quantized over the model bounds
layout(location = 1) in vec2 aOct;   // octahedral unit normal
layout(location = 2) in vec4 aBake;  // ambient occlusion, curvature, disc flag
uniform mat4 uModelView;
uniform mat4 uProj;
uniform vec3 uLo;
uniform vec3 uHi;
out vec3 vView;
out vec3 vNormal;
out vec3 vObj;
out vec3 vBake;
vec3 octDecode(vec2 e) {
    vec3 n = vec3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}
void main() {
    vec3 p = mix(uLo, uHi, aPos.xyz);
    vObj = p;
    vec4 mv = uModelView * vec4(p, 1.0);
    vView = -mv.xyz;
    vNormal = mat3(uModelView) * octDecode(aOct); // rotation and uniform scale: normalized per fragment
    vBake = aBake.xyz;
    gl_Position = uProj * mv;
}
"#;

const FRAG: &str = r#"#version 300 es
precision highp float;
in vec3 vView;
in vec3 vNormal;
in vec3 vObj;
in vec3 vBake;
uniform vec3 uBone;
uniform vec3 uDisc;
uniform vec3 uSSSColor;
uniform vec3 uLightDir[3];
uniform vec3 uLightColor[3];
uniform vec3 uAmbient;
uniform vec3 uUp;          // world up, in view space
uniform float uEnv;        // environment intensity
uniform float uExposure;
out vec4 fragColor;
#define PI 3.141592653589793
#define RECIPROCAL_PI 0.3183098861837907
float pow2(float x) { return x * x; }
float sat(float x) { return clamp(x, 0.0, 1.0); }

// value noise and fractal noise: the bone's fine relief and mottling
float hash(vec3 p) {
    p = fract(p * 0.3183099 + vec3(0.71, 0.113, 0.419));
    p *= 17.0;
    return fract(p.x * p.y * p.z * (p.x + p.y + p.z));
}
float noise(vec3 x) {
    vec3 i = floor(x);
    vec3 f = fract(x);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(mix(hash(i), hash(i + vec3(1, 0, 0)), f.x), mix(hash(i + vec3(0, 1, 0)), hash(i + vec3(1, 1, 0)), f.x), f.y),
               mix(mix(hash(i + vec3(0, 0, 1)), hash(i + vec3(1, 0, 1)), f.x), mix(hash(i + vec3(0, 1, 1)), hash(i + vec3(1, 1, 1)), f.x), f.y), f.z);
}
float fbm(vec3 p) {
    float a = 0.5, s = 0.0;
    for (int i = 0; i < 4; i++) { s += a * noise(p); p = p * 2.07 + vec3(1.7, 9.2, 3.1); a *= 0.5; }
    return s;
}
// each octave fades out before its features get smaller than a few pixels, so it never turns into grain
float relief(vec3 p, float fw) {
    float a = 0.5, s = 0.0, f = 1.0;
    for (int i = 0; i < 3; i++) {
        s += a * (noise(p * f + vec3(float(i) * 3.7)) - 0.5) * (1.0 - smoothstep(0.1, 0.22, fw * f));
        f *= 2.1;
        a *= 0.45;
    }
    return s;
}
// bump on the shading normal from a height's screen-space slope (Mikkelsen 2010)
vec3 bump(vec3 surfPos, vec3 surfNorm, float height) {
    vec3 sx = dFdx(surfPos), sy = dFdy(surfPos);
    vec2 dh = vec2(dFdx(height), dFdy(height));
    vec3 r1 = cross(sy, surfNorm), r2 = cross(surfNorm, sx);
    float det = dot(sx, r1);
    vec3 grad = sign(det) * (dh.x * r1 + dh.y * r2);
    return normalize(abs(det) * surfNorm - grad);
}

vec3 F_Schlick(vec3 f0, float f90, float dotVH) {
    float fresnel = exp2((-5.55473 * dotVH - 6.98316) * dotVH);
    return f0 * (1.0 - fresnel) + (f90 * fresnel);
}
float V_GGX(float alpha, float dotNL, float dotNV) {
    float a2 = pow2(alpha);
    float gv = dotNL * sqrt(a2 + (1.0 - a2) * pow2(dotNV));
    float gl = dotNV * sqrt(a2 + (1.0 - a2) * pow2(dotNL));
    return 0.5 / max(gv + gl, 1e-6);
}
float D_GGX(float alpha, float dotNH) {
    float a2 = pow2(alpha);
    float denom = pow2(dotNH) * (a2 - 1.0) + 1.0;
    return RECIPROCAL_PI * a2 / pow2(denom);
}
vec3 BRDF_GGX(vec3 L, vec3 V, vec3 N, vec3 f0, float f90, float rough) {
    float alpha = pow2(rough);
    vec3 H = normalize(L + V);
    float dotNL = sat(dot(N, L));
    float dotNV = sat(dot(N, V));
    float dotNH = sat(dot(N, H));
    float dotVH = sat(dot(V, H));
    return F_Schlick(f0, f90, dotVH) * (V_GGX(alpha, dotNL, dotNV) * D_GGX(alpha, dotNH));
}
// split-sum environment BRDF, analytic fit (Karis 2014)
vec3 envBRDF(vec3 f0, float f90, float rough, float dotNV) {
    const vec4 c0 = vec4(-1.0, -0.0275, -0.572, 0.022);
    const vec4 c1 = vec4(1.0, 0.0425, 1.04, -0.04);
    vec4 r = rough * c0 + c1;
    float a004 = min(r.x * r.x, exp2(-9.28 * dotNV)) * r.x + r.y;
    vec2 ab = vec2(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + f90 * ab.y;
}
// a soft studio room: bright above, darker towards the floor
vec3 studio(vec3 dir, float blur) {
    float h = dot(dir, uUp);
    float sky = smoothstep(-0.6, 0.9, h);
    float panel = mix(pow(sat(h), 6.0) * 1.6, 0.0, blur);
    return vec3(0.98, 0.97, 0.95) * (0.32 + 0.9 * sky + panel);
}
vec3 neutral(vec3 color) {
    const float start = 0.8 - 0.04;
    const float desat = 0.15;
    color *= uExposure;
    float x = min(color.r, min(color.g, color.b));
    float offset = x < 0.08 ? x - 6.25 * x * x : 0.04;
    color -= offset;
    float peak = max(color.r, max(color.g, color.b));
    if (peak < start) return color;
    float d = 1.0 - start;
    float newPeak = 1.0 - d * d / (peak + d - start);
    color *= newPeak / peak;
    float g = 1.0 - 1.0 / (desat * (peak - newPeak) + 1.0);
    return mix(color, vec3(newPeak), g);
}
vec3 sRGB(vec3 c) {
    return mix(pow(c, vec3(0.41666)) * 1.055 - vec3(0.055), c * 12.92, vec3(lessThanEqual(c, vec3(0.0031308))));
}

void main() {
    bool disc = vBake.z > 0.5;
    float ao0 = vBake.x;
    float curv = vBake.y;
    vec3 N = normalize(vNormal);
    if (!gl_FrontFacing) N = -N;
    vec3 V = normalize(vView);

    vec3 base;
    float rough, f90;
    vec3 f0;
    if (disc) {
        base = uDisc;
        rough = 0.36;
        f0 = vec3(0.023);
        f90 = 1.0;
    } else {
        base = uBone;
        // warm/cool mottling, in the bone's own coordinates (mm) so it never slides as it turns
        float m = fbm(vObj * 0.04);
        base *= mix(vec3(1.0), mix(vec3(0.93, 0.9, 0.84), vec3(1.04, 1.02, 1.0), m), 0.6);
        // fine relief, only where it is big enough on screen to read as a surface
        float fw = length(fwidth(vObj)) / 1.2;
        N = bump(-vView, N, relief(vObj / 1.2, fw) * 0.35 * 0.0021);
        rough = 0.62;
        f0 = vec3(0.02);
        f90 = 0.5;
    }
    // the baked curvature: concave folds a little darker, convex edges a little lighter
    base *= clamp(1.0 + (curv - 0.5) * 0.9, 0.55, 1.3);
    // the baked occlusion, a little more in concave folds
    float ao = ao0 * (1.0 - sat((0.5 - curv) * 2.0) * 0.25);

    vec3 dxy = max(abs(dFdx(N)), abs(dFdy(N)));
    rough = min(max(rough, 0.0525) + max(max(dxy.x, dxy.y), dxy.z), 1.0);

    vec3 dDiff = vec3(0.0), dSpec = vec3(0.0);
    for (int i = 0; i < 3; i++) {
        vec3 L = uLightDir[i];
        float nl = dot(N, L);
        vec3 irr = sat(nl) * uLightColor[i];
        dSpec += irr * BRDF_GGX(L, V, N, f0, f90, rough);
        if (disc) dSpec += irr * BRDF_GGX(L, V, N, vec3(0.04), 1.0, 0.3) * 0.4; // clear coat
        dDiff += irr * RECIPROCAL_PI * base;
        // light that enters near the shadow line and comes out tinted; a little through thin edges
        float wrapped = sat((nl + 0.6) / 1.6);
        float sss = max(wrapped - sat(nl), 0.0) * 0.9;
        float back = pow(sat(dot(V, -L)), 4.0) * 0.35;
        dDiff += uLightColor[i] * uSSSColor * (sss + back) * (disc ? 0.45 : 0.16) * base;
    }
    float dotNV = sat(dot(N, V));
    vec3 iDiff = (uAmbient * RECIPROCAL_PI + uEnv * studio(N, 1.0)) * base;
    vec3 R = reflect(-V, N);
    vec3 iSpec = uEnv * studio(R, rough) * envBRDF(f0, f90, rough, dotNV);
    if (disc) iSpec += uEnv * studio(R, 0.3) * envBRDF(vec3(0.04), 1.0, 0.3, dotNV) * 0.4;

    vec3 outgoing = dDiff * mix(1.0, ao, 0.4) + dSpec * mix(1.0, ao, 0.6) + (iDiff + iSpec) * ao;
    fragColor = vec4(sRGB(neutral(outgoing)), 1.0);
}
"#;

// ---------------------------------------------------------------- WebGL renderer (browser only)

#[cfg(feature = "hydrate")]
mod gl {
    use super::*;
    use wasm_bindgen::JsCast;
    use web_sys::{WebGl2RenderingContext as GL, WebGlProgram, WebGlUniformLocation, WebGlVertexArrayObject};

    pub struct Renderer {
        gl: GL,
        program: WebGlProgram,
        mesh: Option<(WebGlVertexArrayObject, i32, M4)>,
        u_mv: Option<WebGlUniformLocation>,
        u_proj: Option<WebGlUniformLocation>,
        view: M4,
        max_dpr: f64,
    }

    fn shader(gl: &GL, kind: u32, src: &str) -> Option<web_sys::WebGlShader> {
        let s = gl.create_shader(kind)?;
        gl.shader_source(&s, src);
        gl.compile_shader(&s);
        if gl.get_shader_parameter(&s, GL::COMPILE_STATUS).as_bool() != Some(true) {
            leptos::logging::error!("shader: {:?}", gl.get_shader_info_log(&s));
            return None;
        }
        Some(s)
    }

    impl Renderer {
        pub fn new(canvas: &web_sys::HtmlCanvasElement) -> Option<Self> {
            let attrs = js_sys::Object::new();
            for (k, v) in [("alpha", true), ("antialias", true), ("premultipliedAlpha", true), ("depth", true), ("stencil", false)] {
                let _ = js_sys::Reflect::set(&attrs, &k.into(), &v.into());
            }
            let _ = js_sys::Reflect::set(&attrs, &"powerPreference".into(), &"low-power".into());
            let gl: GL = canvas.get_context_with_context_options("webgl2", &attrs).ok()??.dyn_into().ok()?;

            let program = gl.create_program()?;
            gl.attach_shader(&program, &shader(&gl, GL::VERTEX_SHADER, VERT)?);
            gl.attach_shader(&program, &shader(&gl, GL::FRAGMENT_SHADER, FRAG)?);
            gl.link_program(&program);
            if gl.get_program_parameter(&program, GL::LINK_STATUS).as_bool() != Some(true) {
                leptos::logging::error!("program: {:?}", gl.get_program_info_log(&program));
                return None;
            }
            gl.use_program(Some(&program));

            let view = look_at([0.0, 0.45, 8.3], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            let u = |n: &str| gl.get_uniform_location(&program, n);
            let v3 = |n: &str, v: [f32; 3]| gl.uniform3fv_with_f32_array(u(n).as_ref(), &v);
            let vdir = |p: V3| {
                let d = view.dir(p);
                [d[0] as f32, d[1] as f32, d[2] as f32]
            };
            v3("uBone", lin(0xe6dfd0, 1.0));
            v3("uDisc", lin(0xc9d9e0, 1.0));
            v3("uSSSColor", lin(0xe2bb9b, 1.0));
            // key (warm, above and in front), fill (soft, the other side), rim (from behind)
            let (az, el) = (48f64.to_radians(), 50f64.to_radians());
            let dirs: Vec<f32> = [
                vdir([az.sin() * el.cos(), el.sin(), az.cos() * el.cos()]),
                vdir([-az.sin() * 0.9, 0.15, 0.7]),
                vdir([-az.sin() * 0.6 - 0.3, 0.55, -1.0]),
            ]
            .concat();
            let cols: Vec<f32> = [lin(0xfff8f0, 3.0), lin(0xe3ebe8, 0.5), lin(0xffffff, 1.9)].concat();
            gl.uniform3fv_with_f32_array(u("uLightDir[0]").as_ref(), &dirs);
            gl.uniform3fv_with_f32_array(u("uLightColor[0]").as_ref(), &cols);
            v3("uAmbient", lin(0xf3ede2, 0.16));
            v3("uUp", vdir([0.0, 1.0, 0.0]));
            gl.uniform1f(u("uEnv").as_ref(), 0.28);
            gl.uniform1f(u("uExposure").as_ref(), 0.98);

            gl.enable(GL::DEPTH_TEST);
            gl.depth_func(GL::LEQUAL);
            gl.enable(GL::CULL_FACE);
            gl.cull_face(GL::BACK);
            gl.front_face(GL::CCW);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);

            // phones: 1.5 device pixels per CSS pixel; elsewhere up to 2
            let coarse = super::super::browser::window().match_media("(pointer: coarse)").ok().flatten().map(|m| m.matches()).unwrap_or(false);
            Some(Renderer { u_mv: u("uModelView"), u_proj: u("uProj"), gl, program, mesh: None, view, max_dpr: if coarse { 1.5 } else { 2.0 } })
        }

        pub fn upload(&mut self, m: &Model) -> Option<()> {
            let gl = &self.gl;
            gl.use_program(Some(&self.program));
            gl.uniform3fv_with_f32_array(gl.get_uniform_location(&self.program, "uLo").as_ref(), &m.lo);
            gl.uniform3fv_with_f32_array(gl.get_uniform_location(&self.program, "uHi").as_ref(), &m.hi);
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(&vao));
            let vb = gl.create_buffer()?;
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&vb));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &m.verts, GL::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_with_i32(0, 4, GL::UNSIGNED_SHORT, true, 16, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_with_i32(1, 2, GL::SHORT, true, 16, 8);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_with_i32(2, 4, GL::UNSIGNED_BYTE, true, 16, 12);
            let ib = gl.create_buffer()?;
            gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&ib));
            gl.buffer_data_with_array_buffer_view(GL::ELEMENT_ARRAY_BUFFER, &js_sys::Uint32Array::from(m.idx.as_slice()), GL::STATIC_DRAW);
            gl.bind_vertex_array(None);
            self.mesh = Some((vao, m.idx.len() as i32, placement(m.lo, m.hi)));
            Some(())
        }

        /// touch screens: the lighter model
        pub fn lite(&self) -> bool {
            self.max_dpr < 2.0
        }

        pub fn loaded(&self) -> bool {
            self.mesh.is_some()
        }

        /// Draws one frame: `roll` turns the spine about its long axis, `float_y` lifts it gently.
        pub fn draw(&self, canvas: &web_sys::HtmlCanvasElement, roll: f64, float_y: f64) {
            let Some((vao, count, place)) = &self.mesh else { return };
            let gl = &self.gl;
            let dpr = web_sys::window().map(|w| w.device_pixel_ratio()).unwrap_or(1.0).clamp(1.0, self.max_dpr);
            let (cw, ch) = (canvas.client_width().max(1) as f64, canvas.client_height().max(1) as f64);
            let (w, h) = ((cw * dpr).round() as u32, (ch * dpr).round() as u32);
            if canvas.width() != w || canvas.height() != h {
                canvas.set_width(w);
                canvas.set_height(h);
            }
            gl.viewport(0, 0, w as i32, h as i32);
            gl.clear(GL::COLOR_BUFFER_BIT | GL::DEPTH_BUFFER_BIT);
            gl.use_program(Some(&self.program));

            // a slight three-quarter tilt, then the roll about the long (x) axis
            let world = M4::translate(0.0, float_y, 0.0).mul(&M4::euler(0.18, -0.32, 0.04)).mul(&M4::euler(roll, 0.0, 0.0)).mul(place);
            let mv = self.view.mul(&world);
            // narrow screens: pull the camera back so the whole spine fits the width
            let aspect = cw / ch;
            let fov = if aspect < 2.05 { (2.0 * ((16f64).to_radians().tan() * 2.05 / aspect).atan()).to_degrees() } else { 32.0 };
            let proj = perspective(fov, aspect, 0.1, 100.0);
            gl.uniform_matrix4fv_with_f32_array(self.u_mv.as_ref(), false, &mv.to_f32());
            gl.uniform_matrix4fv_with_f32_array(self.u_proj.as_ref(), false, &proj.to_f32());
            gl.bind_vertex_array(Some(vao));
            gl.draw_elements_with_i32(GL::TRIANGLES, *count, GL::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
        }
    }

    /// `fetch(url)` -> bytes.
    pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
        use wasm_bindgen_futures::JsFuture;
        let res: web_sys::Response =
            JsFuture::from(super::super::browser::window().fetch_with_str(url)).await.map_err(|e| format!("{e:?}"))?.dyn_into().map_err(|_| "bad response".to_string())?;
        if !res.ok() {
            return Err(format!("HTTP {}", res.status()));
        }
        let buf = JsFuture::from(res.array_buffer().map_err(|e| format!("{e:?}"))?).await.map_err(|e| format!("{e:?}"))?;
        Ok(js_sys::Uint8Array::new(&buf).to_vec())
    }
}

/// The baked model, served from `public/`: simplified to 0.15 mm, and to 0.35 mm for touch screens
/// (phones draw the spine about 330 px long, so the lighter mesh looks the same there).
const MODEL_URL: &str = "/spine/spine.bin?v=1";
const MODEL_LITE_URL: &str = "/spine/spine-lite.bin?v=1";

// ---------------------------------------------------------------- component

/// The rotating spine. Renders a soft placeholder until the model is loaded; pauses when off-screen
/// and stays still when the user prefers reduced motion. A button pauses and resumes the rotation
/// (WCAG 2.2.2), and with reduced motion it starts paused.
#[component]
pub fn Spine3D(#[prop(optional, into)] class: String) -> impl IntoView {
    let wrap = NodeRef::<Div>::new();
    let canvas = NodeRef::<Canvas>::new();
    let ready = RwSignal::new(false);
    let paused = RwSignal::new(false);

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;
        use wasm_bindgen::prelude::*;
        use wasm_bindgen::JsCast;

        let (Some(wrap_el), Some(canvas_el)) = (wrap.get(), canvas.get()) else { return };
        let canvas_el: web_sys::HtmlCanvasElement = canvas_el;
        let Some(renderer) = gl::Renderer::new(&canvas_el) else { return };
        if super::browser::prefers_reduced_motion() {
            paused.set(true);
        }

        struct State {
            roll: f64,
            elapsed: f64,
            last: Option<f64>,
        }
        let state = Rc::new(RefCell::new(State { roll: 0.35, elapsed: 0.0, last: None }));
        let renderer = Rc::new(RefCell::new(renderer));
        let alive = Rc::new(Cell::new(true));
        let draw_now = {
            let (renderer, state, canvas_el) = (renderer.clone(), state.clone(), canvas_el.clone());
            move || {
                let s = state.borrow();
                renderer.borrow().draw(&canvas_el, s.roll, (s.elapsed * 0.8).sin() * 0.06);
            }
        };

        // Animation loop (requestAnimationFrame), running only while visible and once the model is in.
        let running = Rc::new(Cell::new(false));
        let raf: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
        // Id of the pending animation frame, so it can be cancelled before the closure is dropped.
        let raf_id: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));
        let request = {
            let (raf, raf_id) = (raf.clone(), raf_id.clone());
            move || {
                if let Some(cb) = raf.borrow().as_ref() {
                    raf_id.set(super::browser::window().request_animation_frame(cb.as_ref().unchecked_ref()).ok());
                }
            }
        };
        let cancel = {
            let raf_id = raf_id.clone();
            move || {
                if let Some(id) = raf_id.take() {
                    let _ = super::browser::window().cancel_animation_frame(id);
                }
            }
        };
        let tick = {
            let (state, running, draw_now, raf_id) = (state.clone(), running.clone(), draw_now.clone(), raf_id.clone());
            let request = request.clone();
            move |ts: f64| {
                raf_id.set(None);
                if !running.get() {
                    return;
                }
                {
                    let mut s = state.borrow_mut();
                    // Clamp the step so a long pause (tab hidden / scrolled away) does not jump the model.
                    let delta = s.last.map(|l| ((ts - l) / 1000.0).clamp(0.0, 0.1)).unwrap_or(0.0);
                    s.last = Some(ts);
                    s.roll += delta * 0.32;
                    s.elapsed += delta;
                }
                draw_now();
                request();
            }
        };
        *raf.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(tick));
        let visible = Rc::new(Cell::new(false));
        let start = {
            let (running, state, cancel, request, renderer, visible) = (running.clone(), state.clone(), cancel.clone(), request.clone(), renderer.clone(), visible.clone());
            move || {
                if running.get() || paused.get_untracked() || !visible.get() || !renderer.borrow().loaded() {
                    return;
                }
                running.set(true);
                state.borrow_mut().last = None;
                cancel(); // never run two frame chains at once
                request();
            }
        };

        // The pause button: stop the frame chain, or start it again.
        Effect::new({
            let (running, start) = (running.clone(), start.clone());
            move |_| {
                if paused.get() {
                    running.set(false);
                } else {
                    start();
                }
            }
        });

        // Load and decode the model, then show it.
        {
            let (renderer, alive, draw_now, start) = (renderer.clone(), alive.clone(), draw_now.clone(), start.clone());
            let url = if renderer.borrow().lite() { MODEL_LITE_URL } else { MODEL_URL };
            leptos::task::spawn_local(async move {
                let model = match gl::fetch_bytes(url).await.and_then(|b| decode_model(&b)) {
                    Ok(m) => m,
                    Err(e) => {
                        leptos::logging::error!("spine model: {e}");
                        return;
                    }
                };
                if !alive.get() || renderer.borrow_mut().upload(&model).is_none() {
                    return;
                }
                drop(model);
                draw_now();
                ready.set(true);
                start();
            });
        }

        let target: web_sys::Element = wrap_el.into();
        let io = {
            let (running, visible, start) = (running.clone(), visible.clone(), start.clone());
            super::browser::observe(&target, 0.05, "0px", move |v, _| {
                visible.set(v);
                if v {
                    start()
                } else {
                    running.set(false)
                }
            })
        };
        // Redraw on resize while paused, so the canvas never shows a stretched frame.
        let off_resize = super::browser::on_window("resize", {
            let (running, draw_now) = (running.clone(), draw_now.clone());
            move || {
                if !running.get() {
                    draw_now();
                }
            }
        });
        super::browser::cleanup(move || {
            alive.set(false);
            running.set(false);
            io.disconnect();
            off_resize();
            cancel();
            raf.borrow_mut().take();
        });
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = (&wrap, &canvas);

    view! {
        <div class=class>
            <div node_ref=wrap class="h-full w-full" aria-label="Rotating 3D model of the human spine" role="img">
                <div style="position:relative;width:100%;height:100%;overflow:hidden">
                    <canvas node_ref=canvas style="display:block;width:100%;height:100%"></canvas>
                    // Soft placeholder while the WebAssembly module, WebGL and the model start.
                    <Show when=move || !ready.get()>
                        <div class="absolute inset-0 h-full w-full animate-pulse-soft rounded-3xl bg-gradient-to-r from-transparent via-sky/40 to-transparent"></div>
                    </Show>
                </div>
            </div>
            <button
                type="button"
                on:click=move |_| paused.update(|p| *p = !*p)
                class="absolute bottom-2 right-2 rounded-full bg-white/80 px-3 py-1 text-[12px] font-semibold text-ink ring-1 ring-line backdrop-blur transition hover:bg-white"
            >
                {move || if paused.get() { "Play rotation" } else { "Pause rotation" }}
            </button>
        </div>
    }
}

/// Hero block: glow + floor shadow + the spine.
#[component]
pub fn HeroSpine() -> impl IntoView {
    view! {
        <div class="relative mt-4 h-56 sm:h-64 lg:h-[270px]">
            // Soft glow and floor shadow so the model sits on the page instead of floating on a hole
            <div class="pointer-events-none absolute inset-x-10 top-1/2 h-32 -translate-y-1/2 rounded-full bg-gradient-to-r from-sky/60 via-gold-soft/70 to-sky/50 blur-3xl"></div>
            <div class="pointer-events-none absolute inset-x-20 bottom-3 h-6 rounded-[50%] bg-ink/10 blur-xl"></div>
            <Spine3D class="relative h-full w-full"/>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The baked model's header is sane and its placement fits the hero's scene.
    #[test]
    fn baked_model_header() {
        for name in ["spine.bin", "spine-lite.bin"] {
            check(&std::fs::read(format!("{}/public/spine/{name}", env!("CARGO_MANIFEST_DIR"))).expect(name));
        }
    }

    fn check(b: &[u8]) {
        assert_eq!(&b[0..4], b"MSPN");
        assert_eq!(u32_at(&b, 4).unwrap(), 1);
        let parts = u32_at(&b, 8).unwrap() as usize;
        assert_eq!(parts, 49, "24 vertebrae, sacrum, coccyx and 23 discs");
        let f = |i: usize| f32::from_bits(u32_at(&b, 12 + i * 4).unwrap());
        let (lo, hi) = ([f(0), f(1), f(2)], [f(3), f(4), f(5)]);
        let total: usize = (0..parts).map(|p| (u32_at(&b, 36 + p * 24 + 12).unwrap() + u32_at(&b, 36 + p * 24 + 16).unwrap()) as usize).sum();
        assert_eq!(36 + parts * 24 + total, b.len());
        // the long axis ends up horizontal, ~9.4 units, centred
        let m = placement(lo, hi);
        let a = m.point([0.0, lo[1] as f64, 0.0]);
        let z = m.point([0.0, hi[1] as f64, 0.0]);
        assert!((z[0] - a[0] + 9.4).abs() < 1e-6, "top on the left");
        assert!(a[1].abs() < 2.0 && z[1].abs() < 2.0);
    }
}
