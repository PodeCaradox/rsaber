// Background: the bloom fog (like Beat Saber's BloomSkyboxQuad), the color of the fog in
// the view direction.

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    @builtin(vertex_index) vertex_index: u32,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) fog_clip: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let uv = vec2<f32>(f32((in.vertex_index << 1u) & 2u), f32(in.vertex_index & 2u));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);

    // Point in the view direction (on the far plane, Reverse-Z).
    let world = uni.inv_view_m[#VIEW_INDEX_VAL#] * vec4<f32>(ndc, 0.0, 1.0);

    var out: VertexOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.fog_clip = uni.fog_view_m * world;
    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Dithering against banding of the dark gradients.
    let n = fract(sin(dot(in.pos.xy, vec2<f32>(12.9898, 78.233))) * 43758.5453) - 0.5;

    return vec4<f32>(fog_color(in.fog_clip) + vec3<f32>(n / 255.0), 1.0);
}
