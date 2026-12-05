// Particle like Beat Saber's Custom/CustomParticles (keywords MAIN_TEXTURE, SQUARE_ALPHA,
// VERTEX_COLOR) with Unity's default particle texture: a small quad facing the eye with a
// soft round dot, added to the frame.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // Corner of the quad (-0.5..0.5).
    // Per-instance
    @location(8) pos_size: vec4<f32>,
    @location(9) color: vec4<f32>, // rgb (premultiplied by the intensity), alpha (with multiplier)
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let center = in.pos_size.xyz;
    let to_eye = view_cam_pos(#VIEW_INDEX_VAL#) - center;
    let n = to_eye * inverseSqrt(max(dot(to_eye, to_eye), 1e-8));

    var right = cross(vec3<f32>(0.0, 0.0, 1.0), n);
    if dot(right, right) < 1e-6 {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    right = normalize(right);
    let up = cross(n, right);

    let pos = center + (right * in.pos.x + up * in.pos.y) * in.pos_size.w;

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = in.pos.xy * 2.0;
    out.color = in.color;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Alpha of Unity's Default-Particle texture: soft dot, 0.97 in the center.
    let r2 = dot(in.uv, in.uv);
    let tex_alpha = select(0.0, 0.97 * exp(-5.0 * r2), r2 < 1.0);

    // SQUARE_ALPHA: alpha * saturate(alpha).
    let a = in.color.a * tex_alpha;
    let a2 = a * clamp(a, 0.0, 1.0);

    return vec4<f32>(in.color.rgb * a2, 0.0);
}
