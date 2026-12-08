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
    @location(4) local_pos: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = in.normal.xy;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.local_pos = in.pos;

    return out;
}

// Value noise for the dissolve of the arrow (Beat Saber's CutoutEffect: 3D noise in object space,
// pixels below the cutout value are discarded).
fn hash3(p: vec3<f32>) -> f32 {
    let q = fract(p * 0.1031);
    let r = q + dot(q, q.yzx + 33.33);
    return fract((r.x + r.y) * r.z);
}

fn value_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);

    let n000 = hash3(i);
    let n100 = hash3(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = hash3(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = hash3(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = hash3(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = hash3(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = hash3(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = hash3(i + vec3<f32>(1.0, 1.0, 1.0));

    let x0 = mix(mix(n000, n100, u.x), mix(n010, n110, u.x), u.y);
    let x1 = mix(mix(n001, n101, u.x), mix(n011, n111, u.x), u.y);
    return mix(x0, x1, u.z);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Textures are sampled in uniform control flow.

    let tex_alpha = textureSample(glow_tex, glow_smp, in.uv).r;
    let fog_rgb = fog_color(in.fog_clip);
    let fog = fog_amount(in.world_pos, FOG, false);

    // Mode and cutout (disappearing arrows, ghost notes): mode + cutout * 0.4.
    let mode = floor(in.color.a + 0.001);
    let cutout = clamp((in.color.a - mode) / 0.4, 0.0, 1.0);
    let transparency = 1.0 - cutout;
    let color = in.color.rgb;

    // SQUARE_ALPHA: alpha * saturate(alpha).
    let a = tex_alpha;
    let a2 = a * clamp(a, 0.0, 1.0);

    if mode < 0.5 {
        // Arrow glow: _FOGTYPE_ALPHA.
        let t = 1.0 - fog;
        let t2 = t * transparency;
        return vec4<f32>(color * a2 * t2, a2 * t2);
    } else if mode < 1.5 {
        // Dot: _FOGTYPE_LERP, _WHITEBOOSTTYPE_ALWAYS (base color boost 1, threshold 0).
        let fogged = mix(color, fog_rgb, fog);
        let boost = (1.0 - fog) * a2;
        let rgb = clamp(fogged * a2 + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(rgb * transparency, a2 * transparency);
    }

    // Arrow: dissolves like Beat Saber's arrow cutout.
    if cutout > 0.0 && value_noise(in.local_pos * 8.0) * 0.98 + 0.01 < cutout {
        discard;
    }

    return vec4<f32>(mix(color, fog_rgb, fog), 1.0);
}
