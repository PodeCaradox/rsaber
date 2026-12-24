// Fade of the scene transitions (Beat Saber: NoPostProcessMainEffectSO.PostRender with the fade
// value of FadeInOutController): the finished picture is covered with black. The opacity comes
// with the instance index (see render/fade.rs), so no buffer is needed.

struct VertexIn {
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat, either) alpha: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let uv = vec2<f32>(f32((in.vertex_index << 1u) & 2u), f32(in.vertex_index & 2u));

    var out: VertexOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.alpha = f32(in.instance_index) / 65535.0;
    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, in.alpha);
}
