// Glow shader: additive light tubes and lasers with a bright core and a soft
// glow around it (comparable to the bloom of the light tubes in Beat Saber).
//
// The mesh consists of quads around the local z axis (z = 0..1), each quad
// spans [-1, 1] across the axis. So length(pos.xy) is the distance from the
// axis relative to the glow width.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(11) color: vec3<f32>,
    @location(12) glow_param: vec4<f32>, // core width, glow intensity, white core intensity, end fade length
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) glow_param: vec4<f32>,
    @location(2) local_pos: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4(apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos), 1);
    out.color = in.color;
    out.glow_param = in.glow_param;
    out.local_pos = in.pos;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let u = min(length(in.local_pos.xy), 1.0);
    let v = in.local_pos.z;

    let core_w = max(in.glow_param.x, 0.001);
    let core = 1.0 - smoothstep(core_w * 0.5, core_w, u);
    let glow = pow(1.0 - u, 3.0) * in.glow_param.y;

    let end_w = max(in.glow_param.w, 0.0001);
    let ends = smoothstep(0.0, end_w, v) * smoothstep(0.0, end_w, 1.0 - v);

    let peak = max(max(in.color.r, in.color.g), in.color.b);
    let rgb = (in.color * (core + glow) + vec3(core * in.glow_param.z * peak)) * ends;

    return vec4(rgb, 0.0);
}
