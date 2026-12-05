// Saber trail: additive ribbon segment between two samples of the saber blade
// (like the saber trail in Beat Saber: colored, white at the newest part).
//
// The mesh is a unit quad: pos.x selects the sample (0: newer, 1: older), pos.y
// the position along the blade (0: bottom, 1: tip).

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(10) p0: vec3<f32>, // Bottom of the newer sample
    @location(11) p1: vec3<f32>, // Tip of the newer sample
    @location(12) p2: vec3<f32>, // Bottom of the older sample
    @location(13) p3: vec3<f32>, // Tip of the older sample
    @location(14) color: vec3<f32>,
    @location(15) fade: vec4<f32>, // Alpha of newer/older sample, white of newer/older sample
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) alpha: f32,
    @location(2) white: f32,
    @location(3) along: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let newer = mix(in.p0, in.p1, in.pos.y);
    let older = mix(in.p2, in.p3, in.pos.y);
    let world_pos = mix(newer, older, in.pos.x);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(world_pos, 1.0);
    out.color = in.color;
    out.alpha = mix(in.fade.x, in.fade.y, in.pos.x);
    out.white = mix(in.fade.z, in.fade.w, in.pos.x);
    out.along = in.pos.y;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Brighter towards the tip, soft edges at the bottom and at the tip.

    let profile = smoothstep(0.0, 0.35, in.along) * (1.0 - smoothstep(0.92, 1.0, in.along)) * (0.35 + 0.65 * in.along);
    let white = clamp(in.white, 0.0, 1.0);
    let rgb = mix(in.color, vec3<f32>(1.0, 1.0, 1.0) * max(max(in.color.r, in.color.g), in.color.b) * 1.2, white) * in.alpha * profile;

    return vec4<f32>(rgb, 0.0);
}
