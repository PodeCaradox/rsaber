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
    // Scale x: glow radius at the start, y: at the end (equal for a uniform tube).
    let radius = mix(in.model_scale.x, in.model_scale.y, in.pos.z);
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4(apply_all(in.pos, vec3(radius, radius, in.model_scale.z), in.model_rot, in.model_pos), 1);
    out.color = in.color;
    out.glow_param = in.glow_param;
    out.local_pos = in.pos;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let dist = min(length(in.local_pos.xy), 1.0); // 0: axis of the tube, 1: edge of the glow
    let along = in.local_pos.z; // 0..1 along the tube

    let core_width = max(in.glow_param.x, 0.001);
    let core_factor = 1.0 - smoothstep(core_width * 0.5, core_width, dist);
    let glow_factor = pow(1.0 - dist, 3.0) * in.glow_param.y;

    // End fade: positive = both ends, negative = only towards the end (e.g. pointer laser).
    let end_width = max(abs(in.glow_param.w), 0.0001);
    let start_fade = select(smoothstep(0.0, end_width, along), 1.0, in.glow_param.w < 0.0);
    let end_factor = start_fade * smoothstep(0.0, end_width, 1.0 - along);

    let peak = max(max(in.color.r, in.color.g), in.color.b);
    let white = vec3<f32>(core_factor * in.glow_param.z * peak);
    let rgb = (in.color * (core_factor + glow_factor) + white) * end_factor;

    return vec4<f32>(rgb, 0.0);
}
