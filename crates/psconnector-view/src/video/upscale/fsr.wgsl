// AMD FidelityFX Super Resolution 1 (v1.0.2) for the RGB frame: EASU scales the corrected frame to the
// window, RCAS sharpens the result. Both work on sRGB-encoded values, as AMD recommends (perceptual
// space). Ported from AMD's ffx_fsr1.h (MIT, Copyright (c) 2021 Advanced Micro Devices, Inc.), following
// agyild's mpv port; the reciprocal approximations are AMD's own, so flat areas never divide by zero.

struct Params {
    // EASU: source size and output size; RCAS: the sharpness factor exp2(-stops) in .x of `amount`
    in_size: vec2<f32>,
    out_size: vec2<f32>,
    amount: vec4<f32>,
}

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(vertex == 1u)) * 4.0 - 1.0;
    let y = 1.0 - f32(i32(vertex == 2u)) * 4.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn tap(p: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(src));
    return textureLoad(src, clamp(p, vec2<i32>(0), size - vec2<i32>(1)), 0).rgb;
}

// AMD's luma for the analysis: 0.5 r + g + 0.5 b
fn lum(c: vec3<f32>) -> f32 {
    return c.b * 0.5 + (c.r * 0.5 + c.g);
}

fn rcp_lo(a: f32) -> f32 {
    return bitcast<f32>(0x7ef07ebbu - bitcast<u32>(a));
}

fn rsq_lo(a: f32) -> f32 {
    return bitcast<f32>(0x5f347d74u - (bitcast<u32>(a) >> 1u));
}

fn rcp_med(a: f32) -> f32 {
    let b = bitcast<f32>(0x7ef19fffu - bitcast<u32>(a));
    return b * (-b * a + 2.0);
}

struct Analysis {
    dir: vec2<f32>,
    len: f32,
}

// Direction and edge length from the '+' around one of the four centre pixels, weighted bilinearly.
//    a
//  b c d
//    e
fn easu_set(acc: Analysis, w: f32, la: f32, lb: f32, lc: f32, ld: f32, le: f32) -> Analysis {
    let dc = ld - lc;
    let cb = lc - lb;
    var len_x = rcp_lo(max(abs(dc), abs(cb)));
    let dir_x = ld - lb;
    len_x = clamp(abs(dir_x) * len_x, 0.0, 1.0);
    len_x *= len_x;
    let ec = le - lc;
    let ca = lc - la;
    var len_y = rcp_lo(max(abs(ec), abs(ca)));
    let dir_y = le - la;
    len_y = clamp(abs(dir_y) * len_y, 0.0, 1.0);
    len_y *= len_y;
    return Analysis(acc.dir + vec2<f32>(dir_x, dir_y) * w, acc.len + w * (len_x + len_y));
}

struct Accum {
    colour: vec3<f32>,
    weight: f32,
}

// One tap of the approximated, direction-stretched Lanczos 2.
fn easu_tap(acc: Accum, off: vec2<f32>, dir: vec2<f32>, len: vec2<f32>, lob: f32, clp: f32, c: vec3<f32>) -> Accum {
    var v = vec2<f32>(off.x * dir.x + off.y * dir.y, off.x * -dir.y + off.y * dir.x);
    v *= len;
    let d2 = min(v.x * v.x + v.y * v.y, clp);
    var wb = 2.0 / 5.0 * d2 - 1.0;
    var wa = lob * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = 25.0 / 16.0 * wb - (25.0 / 16.0 - 1.0);
    let w = wb * wa;
    return Accum(acc.colour + c * w, acc.weight + w);
}

// Edge-adaptive upscale, one output pixel. 12 taps around the source position:
//    b c
//  e f g h
//  i j k l
//    n o
@fragment
fn easu(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var pp = position.xy * params.in_size / params.out_size - vec2<f32>(0.5);
    let fp = floor(pp);
    pp -= fp;
    let o = vec2<i32>(fp);
    let b = tap(o + vec2<i32>(0, -1));
    let c = tap(o + vec2<i32>(1, -1));
    let e = tap(o + vec2<i32>(-1, 0));
    let f = tap(o);
    let g = tap(o + vec2<i32>(1, 0));
    let h = tap(o + vec2<i32>(2, 0));
    let i = tap(o + vec2<i32>(-1, 1));
    let j = tap(o + vec2<i32>(0, 1));
    let k = tap(o + vec2<i32>(1, 1));
    let l = tap(o + vec2<i32>(2, 1));
    let n = tap(o + vec2<i32>(0, 2));
    let oo = tap(o + vec2<i32>(1, 2));
    let bl = lum(b);
    let cl = lum(c);
    let el = lum(e);
    let fl = lum(f);
    let gl = lum(g);
    let hl = lum(h);
    let il = lum(i);
    let jl = lum(j);
    let kl = lum(k);
    let ll = lum(l);
    let nl = lum(n);
    let ol = lum(oo);

    var an = Analysis(vec2<f32>(0.0), 0.0);
    an = easu_set(an, (1.0 - pp.x) * (1.0 - pp.y), bl, el, fl, gl, jl);
    an = easu_set(an, pp.x * (1.0 - pp.y), cl, fl, gl, hl, kl);
    an = easu_set(an, (1.0 - pp.x) * pp.y, fl, il, jl, kl, nl);
    an = easu_set(an, pp.x * pp.y, gl, jl, kl, ll, ol);

    var dir = an.dir;
    let dir2 = dir * dir;
    var dir_r = dir2.x + dir2.y;
    let zero = dir_r < 1.0 / 32768.0;
    dir_r = rsq_lo(dir_r);
    if zero {
        dir_r = 1.0;
        dir.x = 1.0;
    }
    dir *= dir_r;
    var len = an.len * 0.5;
    len *= len;
    let stretch = (dir.x * dir.x + dir.y * dir.y) * rcp_lo(max(abs(dir.x), abs(dir.y)));
    let len2 = vec2<f32>(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    let clp = rcp_lo(lob);

    var acc = Accum(vec3<f32>(0.0), 0.0);
    acc = easu_tap(acc, vec2<f32>(0.0, -1.0) - pp, dir, len2, lob, clp, b);
    acc = easu_tap(acc, vec2<f32>(1.0, -1.0) - pp, dir, len2, lob, clp, c);
    acc = easu_tap(acc, vec2<f32>(-1.0, 1.0) - pp, dir, len2, lob, clp, i);
    acc = easu_tap(acc, vec2<f32>(0.0, 1.0) - pp, dir, len2, lob, clp, j);
    acc = easu_tap(acc, vec2<f32>(0.0, 0.0) - pp, dir, len2, lob, clp, f);
    acc = easu_tap(acc, vec2<f32>(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
    acc = easu_tap(acc, vec2<f32>(1.0, 1.0) - pp, dir, len2, lob, clp, k);
    acc = easu_tap(acc, vec2<f32>(2.0, 1.0) - pp, dir, len2, lob, clp, l);
    acc = easu_tap(acc, vec2<f32>(2.0, 0.0) - pp, dir, len2, lob, clp, h);
    acc = easu_tap(acc, vec2<f32>(1.0, 0.0) - pp, dir, len2, lob, clp, g);
    acc = easu_tap(acc, vec2<f32>(1.0, 2.0) - pp, dir, len2, lob, clp, oo);
    acc = easu_tap(acc, vec2<f32>(0.0, 2.0) - pp, dir, len2, lob, clp, n);

    // normalise, and keep within the four nearest pixels (no ringing)
    let lo = min(min(f, g), min(j, k));
    let hi = max(max(f, g), max(j, k));
    let colour = clamp(acc.colour / acc.weight, lo, hi);
    return vec4<f32>(clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// Robust contrast-adaptive sharpening, one pixel, from the '+' around it:
//    b
//  d e f
//    h
@fragment
fn rcas(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(floor(position.xy));
    let b = tap(p + vec2<i32>(0, -1));
    let d = tap(p + vec2<i32>(-1, 0));
    let e = tap(p);
    let f = tap(p + vec2<i32>(1, 0));
    let h = tap(p + vec2<i32>(0, 1));
    let bl = lum(b);
    let dl = lum(d);
    let el = lum(e);
    let fl = lum(f);
    let hl = lum(h);
    // less sharpening where it looks like noise
    var nz = 0.25 * bl + 0.25 * dl + 0.25 * fl + 0.25 * hl - el;
    nz = clamp(abs(nz) * rcp_med(max(max(max(bl, dl), max(el, fl)), hl) - min(min(min(bl, dl), min(el, fl)), hl)), 0.0, 1.0);
    nz = -0.5 * nz + 1.0;
    let mn = min(min(b, d), min(f, h));
    let mx = max(max(b, d), max(f, h));
    // the strongest lobe that neither clips to black nor to white
    let hit_min = min(mn, e) / max(4.0 * mx, vec3<f32>(1.0 / 65536.0));
    let hit_max = (vec3<f32>(1.0) - max(mx, e)) / min(4.0 * mn - vec3<f32>(4.0), vec3<f32>(-1.0 / 65536.0));
    let lobe_rgb = max(-hit_min, hit_max);
    let limit = 0.25 - 1.0 / 16.0;
    var lobe = max(-limit, min(max(lobe_rgb.r, max(lobe_rgb.g, lobe_rgb.b)), 0.0)) * params.amount.x;
    lobe *= nz;
    let rcp_l = rcp_med(4.0 * lobe + 1.0);
    let colour = (lobe * b + lobe * d + lobe * h + lobe * f + e) * rcp_l;
    return vec4<f32>(clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
