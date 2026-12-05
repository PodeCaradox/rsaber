// Front of the notes like in Beat Saber (the mode is in color.a):
// - Arrow glow (NoteArrowGlow, Custom/CustomParticles): note color times the squared alpha of the
//   glow texture, faded out by the fog, added to the frame.
// - Dot (NoteCircleGlow, Custom/CustomParticles): note color, white boosted by the squared alpha
//   of the dot texture, fog color, premultiplied alpha.
// - Arrow (NoteArrowHD, Custom/GlowingInstancedHD): white, fog color.
// The glow quads have the texture coordinates in the normal.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var glow_smp: sampler;
@group(1) @binding(1) var glow_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(12) color: vec4<f32>, // rgb, mode
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Beat Saber: materials NoteArrowHD, NoteArrowGlow, NoteCircleGlow (no height fog).
const FOG: vec4<f32> = vec4<f32>(49.0, 1.0, 0.0, 0.0); // start offset, scale, height scale, height offset

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fog_clip: vec4<f32>,
    @location(3) color: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = in.normal.xy;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Textures are sampled in uniform control flow.

    let tex_alpha = textureSample(glow_tex, glow_smp, in.uv).r;
    let fog_rgb = fog_color(in.fog_clip);
    let fog = fog_amount(in.world_pos, FOG, false);

    let mode = in.color.a;
    let color = in.color.rgb;

    // SQUARE_ALPHA: alpha * saturate(alpha).
    let a = tex_alpha;
    let a2 = a * clamp(a, 0.0, 1.0);

    if mode < 0.5 {
        // Arrow glow: _FOGTYPE_ALPHA.
        let t = 1.0 - fog;
        return vec4<f32>(color * a2 * t, a2 * t);
    } else if mode < 1.5 {
        // Dot: _FOGTYPE_LERP, _WHITEBOOSTTYPE_ALWAYS (base color boost 1, threshold 0).
        let fogged = mix(color, fog_rgb, fog);
        let boost = (1.0 - fog) * a2;
        return vec4<f32>(clamp(fogged * a2 + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0)), a2);
    }

    // Arrow.
    return vec4<f32>(mix(color, fog_rgb, fog), 1.0);
}
