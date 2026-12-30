// PsConnector patch: see scrgb.rs. sRGB-encoded values, extended above 1.0 and mirrored below 0.0, to linear
// light where 1.0 is 80 nits.

@group(0) @binding(0) var drawn: texture_2d<f32>;
// SDR white on the display, as a multiple of 80 nits
@group(0) @binding(1) var<uniform> white: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i32(i & 2u) * 2 - 1), f32(i32(i & 1u) * 4 - 1), 0.0, 1.0);
}

fn to_linear(v: f32) -> f32 {
    let a = abs(v);
    if a <= 0.04045 {
        return v / 12.92;
    }
    return sign(v) * pow((a + 0.055) / 1.055, 2.4);
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(drawn, vec2<i32>(at.xy), 0);
    return vec4<f32>(vec3<f32>(to_linear(c.r), to_linear(c.g), to_linear(c.b)) * white.x, c.a);
}
