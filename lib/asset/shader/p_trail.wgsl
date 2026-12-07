// Saber trail like in Beat Saber (SaberTrailRenderer with material SlashTrailLW,
// Custom/CustomParticles with MAIN_TEXTURE, TEXTURE_COLOR, VERTEX_COLOR): a segment between two
// rows of the trail mesh, added to the frame. The color of the rows is the trail color (white
// at the newest part), the texture (FullTrail) fades the trail with the age of the rows.
//
// The mesh is a unit quad: pos.x selects the row (0: newer, 1: older), pos.y the position
// along the blade (0: bottom, 1: top).

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(9) p0: vec3<f32>, // Bottom of the newer row
    @location(10) p1: vec3<f32>, // Top of the newer row
    @location(11) p2: vec3<f32>, // Bottom of the older row
    @location(12) p3: vec3<f32>, // Top of the older row
    @location(13) color0: vec4<f32>, // Color of the newer row (linear), alpha
    @location(14) color1: vec4<f32>, // Color of the older row
    @location(15) v: vec2<f32>, // Texture coordinate of the newer/older row (age / trail duration)
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) v: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let newer = mix(in.p0, in.p1, in.pos.y);
    let older = mix(in.p2, in.p3, in.pos.y);
    let world_pos = mix(newer, older, in.pos.x);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(world_pos, 1.0);
    out.color = mix(in.color0, in.color1, in.pos.x);
    out.v = mix(in.v.x, in.v.y, in.pos.x);

    return out;
}

fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        return value / 12.92;
    }

    return pow((value + 0.055) / 1.055, 2.4);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // FullTrail: (1 - v)^2 (sRGB), clamped beyond the end of the trail.

    let f = clamp(1.0 - in.v, 0.0, 1.0);
    let tex = srgb_to_linear(f * f);

    // _Color, _Intensity, _AlphaMultiplier: 1; added to the frame (rgb * alpha).
    let rgb = tex * in.color.rgb * in.color.a;

    return vec4<f32>(rgb, 0.0);
}
