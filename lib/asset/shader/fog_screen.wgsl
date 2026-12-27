// Bloom fog: screens in the pre-pass texture (Beat Saber: BloomPrePassBackgroundNonLightRenderer
// draws the video of Pyro before the blur).

struct LineUni {
    view_m: mat4x4<f32>,
    param: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uni: LineUni;
@group(0) @binding(1) var tex_smp: sampler;
@group(0) @binding(2) var tex: texture_2d<f32>;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv_alpha: vec3<f32>,
}

@vertex fn vs_main(@location(0) pos: vec4<f32>, @location(1) uv_alpha: vec4<f32>) -> VertexOut {
    var out: VertexOut;
    out.pos = uni.view_m * vec4<f32>(pos.xyz, 1.0);
    out.uv_alpha = uv_alpha.xyz;
    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_smp, in.uv_alpha.xy);
    return vec4<f32>(texel.rgb * texel.a * in.uv_alpha.z, 0.0);
}
