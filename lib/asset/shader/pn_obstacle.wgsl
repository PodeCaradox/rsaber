// Core of the walls like in Beat Saber without bloom post-processing (Custom/ObstacleCoreLW):
// the bloom fog behind the wall (Beat Saber: _BloomPrePassTexture) tinted with the wall color
// lerped to white, plus a bit of the wall color, alpha blended. Faded out by the fog.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(11) tint: vec4<f32>, // _TintColor (linear), _TintColorAlpha
    @location(12) add: vec4<f32>, // _AddColor (linear)
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Beat Saber: material ObstacleCoreLW (_FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset).
const FOG: vec4<f32> = vec4<f32>(100.0, 1.0, 2.5, 0.0); // start offset, scale, height scale, height offset

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) fog_clip: vec4<f32>,
    @location(2) tint: vec4<f32>,
    @location(3) add: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.tint = in.tint;
    out.add = in.add.rgb;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Without bloom fog, there is nothing behind the wall to show.

    let fog_rgb = fog_color(in.fog_clip) * uni.fog_flags.x;
    let visibility = 1.0 - fog_amount(in.world_pos, FOG, true);

    return vec4<f32>(fog_rgb * in.tint.rgb + in.add, visibility * in.tint.a);
}
