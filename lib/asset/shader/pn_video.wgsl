// Screens with a video or the cover of the song (Beat Saber: SongTimeSyncedVideoPlayer, Pyro):
// Custom/CustomParticles with TEXTURE_COLOR, SQUARE_ALPHA, HEIGHT_FOG, _FOGTYPE_ALPHA, added to the
// frame.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // Per-instance
    @location(11) color: vec4<f32>, // Linear color * _Intensity, alpha
    @location(12) fog: vec4<f32>, // See fog_amount()
    @location(5) flags: vec4<f32>, // Fog, height fog, _
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) fog: vec4<f32>,
    @location(4) @interpolate(flat) flags: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y); // The first row of the images is at the top.
    out.color = in.color;
    out.fog = in.fog;
    out.flags = in.flags;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_smp, in.uv);
    var a = texel.a * in.color.a;
    if in.flags.x > 0.5 {
        a *= 1.0 - fog_amount(in.world_pos, in.fog, in.flags.y > 0.5);
    }

    return vec4<f32>(clamp(in.color.rgb * texel.rgb * a, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
