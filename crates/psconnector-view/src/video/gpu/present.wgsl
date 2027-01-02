// Second pass: scales the corrected frame (made at the stream's resolution by gpu_video.wgsl) to the
// window. The frame texture is sRGB (or 16-bit float for HDR), so the hardware filter blends in linear
// light. An HDR frame is fitted under the display's headroom; an HDR window (16-bit float, extended sRGB)
// shows values above 1.0 brighter than SDR white.

struct Present {
    target_is_srgb: u32,
    // 1: the frame is HDR light (1.0 = SDR white) to fit under `headroom`
    hdr: u32,
    // how many times SDR white the display can show now
    headroom: f32,
    // 1: the frame is drawn larger than it is, with a filter that keeps its edges
    sharp: u32,
}

@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> present: Present;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> VertexOut {
    var out: VertexOut;
    if vertex == 0u {
        out.position = vec4<f32>(-1.0, 1.0, 0.0, 1.0);
        out.uv = vec2<f32>(0.0, 0.0);
    } else if vertex == 1u {
        out.position = vec4<f32>(3.0, 1.0, 0.0, 1.0);
        out.uv = vec2<f32>(2.0, 0.0);
    } else {
        out.position = vec4<f32>(-1.0, -3.0, 0.0, 1.0);
        out.uv = vec2<f32>(0.0, 2.0);
    }
    return out;
}

// sRGB encoding, extended to values above 1 and mirrored below 0 (extended sRGB)
fn linear_to_srgb(v: f32) -> f32 {
    let a = abs(v);
    if a <= 0.0031308 {
        return v * 12.92;
    }
    return sign(v) * (1.055 * pow(a, 1.0 / 2.4) - 0.055);
}

// Light above 60% of the headroom is brought smoothly under it, keeping hue (the curve is applied to the
// brightest channel; the library's hdr10::tone_map is the same).
fn fit(c: vec3<f32>, peak: f32) -> vec3<f32> {
    let knee = 0.6 * peak;
    let m = max(c.r, max(c.g, c.b));
    if m <= knee {
        return c;
    }
    let span = peak - knee;
    let mapped = knee + span * (1.0 - exp(-(m - knee) / span));
    return c * (mapped / m);
}

// Where to read the frame for the pixel at `uv` so that its edges stay: bilinear blurs a picture drawn a little larger
// than it is. Only a pixel that lies over two texels gets a mix of them, by how much of each it covers. Takes one read;
// a bicubic filter looks as sharp and takes 3 ms on an M2 Pro at its lowest speed, this one under 1 ms.
fn sharp_uv(uv: vec2<f32>) -> vec2<f32> {
    let size = vec2<f32>(textureDimensions(frame));
    let at = uv * size - 0.5;
    let pixels_per_texel = 1.0 / max(fwidth(at), vec2<f32>(1e-6));
    let f = clamp((fract(at) - 0.5) * pixels_per_texel + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    return (floor(at) + f + 0.5) / size;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    var uv = in.uv;
    if present.sharp != 0u {
        uv = sharp_uv(in.uv);
    }
    var linear = textureSampleLevel(frame, frame_sampler, uv, 0.0).rgb;
    if present.hdr != 0u {
        linear = fit(linear, max(present.headroom, 1.0));
    }
    if present.target_is_srgb != 0u {
        return vec4<f32>(linear, 1.0);
    }
    return vec4<f32>(linear_to_srgb(linear.r), linear_to_srgb(linear.g), linear_to_srgb(linear.b), 1.0);
}
