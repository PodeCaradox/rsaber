// Bloom fog: downsample (box filter of 4 bilinear samples), like Beat Saber's pyramid bloom.

struct PassUni {
    texel: vec2<f32>,
    sample_scale: f32,
    exposure_limit: f32,
    combine: vec4<f32>,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(3) var smp: sampler;
@group(0) @binding(4) var<uniform> uni: PassUni;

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
    let t = uni.texel;
    var s = textureSample(src_tex, smp, in.uv + vec2<f32>(-t.x, -t.y));
    s += textureSample(src_tex, smp, in.uv + vec2<f32>(t.x, -t.y));
    s += textureSample(src_tex, smp, in.uv + vec2<f32>(-t.x, t.y));
    s += textureSample(src_tex, smp, in.uv + vec2<f32>(t.x, t.y));
    return s * 0.25;
}
