// Rain of Billie (Beat Saber: Custom/Rain, derived from the disassembled shader): the triangles
// fall along their normal, each with its own phase (vertex color r) and brightness (g), and fade at
// the top and the bottom. The rain is brighter in front of the glow of the lights (bloom fog).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d_array<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(8) st: vec4<f32>, // Scale, offset of the texture coordinates
    @location(9) mask_st: vec4<f32>, // Unused
    @location(10) mask2_st: vec4<f32>, // Unused
    @location(11) color: vec4<f32>, // Linear color * _Intensity, alpha
    @location(12) fog: vec4<f32>, // Unused
    @location(5) layers: vec4<f32>, // Texture
    @location(6) params: vec4<f32>, // _Speed, _Height, _AlphaFromFog, _AlphaMultiplier
    @location(7) params2: vec4<f32>, // _BottomFadeScale, _BottomEnd, _TopEnd, _TopFadeScale
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: vec2<f32>, // Fade (squared by the pixel), brightness of the drop
    @location(2) fog_clip: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) params: vec3<f32>, // Layer, _AlphaFromFog, _AlphaMultiplier
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    // _Time.x = time / 20.
    let fall = fract(in.vcolor.r - uni.time * 0.05 * in.params.x) * in.params.y;
    let model_pos = in.pos - in.normal * fall;
    let pos = apply_all(model_pos, in.model_scale, in.model_rot, in.model_pos);

    // Height: object space plus the position of the object.
    let y = model_pos.z + in.model_pos.z;
    let bottom = clamp((y - in.params2.y) / in.params2.x, 0.0, 1.0);
    let top = clamp((in.params2.z - y) / in.params2.w, 0.0, 1.0);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = in.uv0 * in.st.xy + in.st.zw;
    out.alpha = vec2<f32>(bottom * bottom * (3.0 - 2.0 * bottom) * top * in.vcolor.a, in.vcolor.g * 0.4 + 0.7);
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.params = vec3<f32>(in.layers.x, in.params.z, in.params.w);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let fog = fog_color(in.fog_clip);
    let value = textureSample(tex, tex_smp, in.uv, i32(in.params.x + 0.5)).r;

    let glow = (max(max(fog.r, fog.g), fog.b) * 3.0 - 0.1) * in.params.y;
    let a = glow + value * in.color.a * in.alpha.y * in.alpha.x * in.alpha.x * in.params.z;
    return vec4<f32>(max(value * in.color.rgb * a, vec3<f32>(0.0)), 0.0);
}
