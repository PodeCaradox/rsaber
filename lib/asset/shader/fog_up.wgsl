// Bloom fog: upsample (9 tap tent filter) and combine with the downsampled texture of the
// level, like Beat Saber's pyramid bloom. The final pass applies the auto exposure (from
// the smallest level) and the ACES tone mapping.

struct PassUni {
    texel: vec2<f32>,
    sample_scale: f32,
    exposure_limit: f32,
    combine: vec4<f32>, // x: bloom texture weight, y: upsampled weight
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var intensity_tex: texture_2d<f32>;
@group(0) @binding(3) var smp: sampler;
@group(0) @binding(4) var<uniform> uni: PassUni;

const FINAL: bool = #FINAL#;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((vertex_index << 1u) & 2u), f32(vertex_index & 2u));

    var out: VertexOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let d = uni.texel * uni.sample_scale;
    let uv = in.uv;

    var s = textureSample(src_tex, smp, uv + vec2<f32>(-d.x, -d.y));
    s += textureSample(src_tex, smp, uv + vec2<f32>(0.0, -d.y)) * 2.0;
    s += textureSample(src_tex, smp, uv + vec2<f32>(d.x, -d.y));
    s += textureSample(src_tex, smp, uv + vec2<f32>(-d.x, 0.0)) * 2.0;
    s += textureSample(src_tex, smp, uv) * 4.0;
    s += textureSample(src_tex, smp, uv + vec2<f32>(d.x, 0.0)) * 2.0;
    s += textureSample(src_tex, smp, uv + vec2<f32>(-d.x, d.y));
    s += textureSample(src_tex, smp, uv + vec2<f32>(0.0, d.y)) * 2.0;
    s += textureSample(src_tex, smp, uv + vec2<f32>(d.x, d.y));
    s *= 1.0 / 16.0;

    var c = s * uni.combine.y + textureSample(bloom_tex, smp, uv) * uni.combine.x;

    // Auto exposure from the average of the smallest level.
    let g = dot(textureSample(intensity_tex, smp, vec2<f32>(0.5, 0.5)).rgb, vec3<f32>(0.3, 0.59, 0.11));

    if FINAL {
        let exposure = min(uni.exposure_limit * 0.004, 0.1 / sqrt(max(g, 1e-8)));
        let x = c.rgb * exposure;
        let mapped = clamp((x * (x * 2.51 + 0.03)) / (x * (x * 2.43 + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
        c = vec4<f32>(mapped, c.a * exposure);
    }

    return c;
}
