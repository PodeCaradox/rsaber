// Lightning between two points (Beat Saber: Custom/SimpleLightning with ENABLE_TARGET_POINT,
// derived from the disassembled shader), added to the frame. A strip from the object to the
// target, moved by two noises; see environment/lightning.rs for the values.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d<f32>; // 512 x 768: profile (rows 0..64), noise (rows 128..640)

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // z: side of the strip (-1, 1)
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>, // x: over the width
    @location(3) uv1: vec2<f32>, // side, position from the object (0) to the target (1)
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(8) target_extrude: vec4<f32>, // Target in the space of the object, _Extrude
    @location(9) small: vec4<f32>, // Noise: scale, scroll offset, strength; _XNoiseOffsetStrength
    @location(10) big: vec4<f32>, // Noise: scale, scroll offset, strength; _EdgeFadeStrength
    @location(11) color: vec4<f32>, // Linear
    @location(12) boost: vec4<f32>, // _ColorBoost, _WhiteBoost
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const NOISE_SIZE: i32 = 512;
const NOISE_ROW: i32 = 128;
const PROFILE_V: f32 = 64.0 / 768.0;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv_alpha: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) boost: vec2<f32>,
}

fn noise_texel(x: i32, y: i32) -> vec2<f32> {
    let p = vec2<i32>(x & (NOISE_SIZE - 1), (y & (NOISE_SIZE - 1)) + NOISE_ROW);
    return textureLoad(tex, p, 0).xy;
}

// Bilinear sample of the noise at mip 0 (repeated), -0.5..0.5.
fn noise(uv: vec2<f32>) -> vec2<f32> {
    let p = fract(uv) * f32(NOISE_SIZE) - 0.5;
    let base = floor(p);
    let f = p - base;
    let i = vec2<i32>(base);
    let row0 = mix(noise_texel(i.x, i.y), noise_texel(i.x + 1, i.y), f.x);
    let row1 = mix(noise_texel(i.x, i.y + 1), noise_texel(i.x + 1, i.y + 1), f.x);
    return mix(row0, row1, f.y) - 0.5;
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let along = in.uv1.y;
    let edge = 1.0 - abs(along - 0.5) * 2.0;
    let weight = clamp(edge * edge * in.big.w, 0.0, 1.0);

    // Side (Unity's x) and height of the noise.
    let offset = (noise(vec2<f32>(in.uv1.x, along * in.small.x + in.small.y)) * in.small.z
        + noise(vec2<f32>(in.uv1.x, along * in.big.x + in.big.y)) * in.big.z) * weight * vec2<f32>(in.small.w, 1.0);

    let line = in.target_extrude.xyz * along;
    let local = vec3<f32>(line.x + offset.x, line.y, line.z + in.pos.z * in.target_extrude.w + offset.y);
    let pos = apply_all(local, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv_alpha = vec2<f32>(in.uv0.x * PROFILE_V, clamp(edge * in.big.w, 0.0, 1.0));
    out.color = in.color;
    out.boost = in.boost.xy;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_smp, vec2<f32>(0.5, in.uv_alpha.x));
    let texel_rgb = select(pow((texel.rgb + 0.055) / 1.055, vec3<f32>(2.4)), texel.rgb / 12.92, texel.rgb <= vec3<f32>(0.04045)); // sRGB texture

    var a = texel.a * in.uv_alpha.y * in.color.a;
    a *= a;
    let rgb = texel_rgb * in.color.rgb * a * in.boost.x;
    return vec4<f32>(clamp(rgb + clamp(a * in.boost.y, 0.0, 1.0) * (vec3<f32>(1.0) - rgb), vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
