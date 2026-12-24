// Bloom fog: lightnings in the pre-pass texture (Beat Saber: BloomPrePassBackgroundNonLightRenderer
// draws the strip of Custom/SimpleLightning with a material of its own before the blur). The strip
// and the noises like in pn_lightning.wgsl, without the mesh: 24 segments from the object to the
// target.

struct LineUni {
    view_m: mat4x4<f32>,
    param: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uni: LineUni;
@group(0) @binding(1) var tex_smp: sampler;
@group(0) @binding(2) var tex: texture_2d<f32>; // 512 x 768: profile (rows 0..64), noise (rows 128..640)

struct VertexIn {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) target_extrude: vec4<f32>, // Target in the space of the object, _Extrude
    @location(1) small: vec4<f32>, // Noise: scale, scroll offset, strength; _XNoiseOffsetStrength
    @location(2) big: vec4<f32>, // Noise: scale, scroll offset, strength; _EdgeFadeStrength
    @location(3) color: vec4<f32>, // Linear
    @location(4) boost: vec4<f32>, // _ColorBoost, _WhiteBoost
    @location(5) model_scale: vec4<f32>,
    @location(6) model_rot: vec4<f32>,
    @location(7) model_pos: vec4<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv_alpha: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) boost: vec2<f32>,
}

const SEGMENTS: f32 = 24.0;
const NOISE_SIZE: i32 = 512;
const NOISE_ROW: i32 = 128;
const PROFILE_V: f32 = 64.0 / 768.0;

fn noise_texel(x: i32, y: i32) -> vec2<f32> {
    let p = vec2<i32>(x & (NOISE_SIZE - 1), (y & (NOISE_SIZE - 1)) + NOISE_ROW);
    return textureLoad(tex, p, 0).xy;
}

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
    // Two triangles per segment: (side, end) of the corners.
    var corners = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0));
    let corner = corners[in.vertex_index % 6u];
    let side = corner.x;
    let along = (f32(in.vertex_index / 6u) + corner.y) / SEGMENTS;

    let edge = 1.0 - abs(along - 0.5) * 2.0;
    let weight = clamp(edge * edge * in.big.w, 0.0, 1.0);

    let offset = (noise(vec2<f32>(side, along * in.small.x + in.small.y)) * in.small.z
        + noise(vec2<f32>(side, along * in.big.x + in.big.y)) * in.big.z) * weight * vec2<f32>(in.small.w, 1.0);

    let line = in.target_extrude.xyz * along;
    let local = vec3<f32>(line.x + offset.x, line.y, line.z + (side * 2.0 - 1.0) * in.target_extrude.w + offset.y) * in.model_scale.xyz;
    let q = in.model_rot;
    let t = 2.0 * cross(q.xyz, local);
    let world = local + q.w * t + cross(q.xyz, t) + in.model_pos.xyz;

    var out: VertexOut;
    out.pos = uni.view_m * vec4<f32>(world, 1.0);
    out.uv_alpha = vec2<f32>(side * PROFILE_V, clamp(edge * in.big.w, 0.0, 1.0));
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
    return vec4<f32>(rgb + clamp(a * in.boost.y, 0.0, 1.0) * (vec3<f32>(1.0) - rgb), 0.0);
}
