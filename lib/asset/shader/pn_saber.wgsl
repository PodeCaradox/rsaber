// Saber like in Beat Saber (the mode is in color.a, the colors are linear):
// - Handle (Custom/SimpleLit, _RIMLIGHT_LERP): the handle color (saber color * 0.502) lerped
//   to the rim color (saber color) towards the silhouette, bloom fog.
// - Blade (Custom/SaberBlade): saturate(noise + saber color) lerped to white by noise + rim,
//   the rim is 0 only where the blade faces the eye. Beat Saber's noise is a scrolling
//   texture (GrayscalePixelatedNoise), here its mean.
// - Glowing edges (Custom/GlowingInstancedLW): the saber color plus the white boost
//   (alpha^2 * _BaseColorBoost), i.e. white.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(10) color: vec4<f32>, // rgb, mode
    @location(11) color2: vec4<f32>, // rgb
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const MODE_HANDLE: f32 = 0.0;
const MODE_BLADE: f32 = 1.0;

// Beat Saber: material Handle (_FogStartOffset 0, _FogScale 1, no height fog).
const HANDLE_FOG: vec4<f32> = vec4<f32>(0.0, 1.0, 0.0, 0.0); // start offset, scale, height scale, height offset

// Beat Saber: material SaberBlade (_LightRimOffset, _LightRimScale, _Brightness).
const BLADE_RIM_OFFSET: f32 = -0.01;
const BLADE_RIM_SCALE: f32 = 40.0;
const BLADE_NOISE: f32 = 0.25; // Mean of GrayscalePixelatedNoise (sRGB texture, linear value)

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) fog_clip: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) color2: vec3<f32>,
    @location(5) eye: vec3<f32>,
    @location(6) blade_rim: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
    let normal = apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot);
    let eye = view_cam_pos(#VIEW_INDEX_VAL#);

    // Rim of the blade (Custom/SaberBlade): the direction from the axis of the saber to the
    // eye (perpendicular to the axis) against the normal.

    let axis = apply_rot(vec3<f32>(0.0, 0.0, 1.0), in.model_rot);
    let to_eye = eye - in.model_pos;
    let perp = to_eye - axis * dot(to_eye, axis);
    let perp_dir = perp * inverseSqrt(max(dot(perp, perp), 1.0e-12));

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.normal = normal;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.color2 = in.color2.rgb;
    out.eye = eye;
    out.blade_rim = clamp((1.0 + BLADE_RIM_OFFSET - dot(perp_dir, normal)) * BLADE_RIM_SCALE, 0.0, 1.0);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Textures are sampled in uniform control flow.

    let fog_rgb = fog_color(in.fog_clip);
    let mode = in.color.a;

    if mode < MODE_HANDLE + 0.5 {
        // _RimLightEdgeStart 0, _RimLightIntensity 1, unlit (_NominalDiffuseLevel 1).
        let view_dir = normalize(in.world_pos - in.eye);
        let x = clamp(1.0 - abs(dot(normalize(in.normal), view_dir)), 0.0, 1.0);
        let rim = x * x * (3.0 - 2.0 * x);
        let rgb = mix(in.color.rgb, in.color2, rim);
        let fog = fog_amount(in.world_pos, HANDLE_FOG, false);

        return vec4<f32>(mix(rgb, fog_rgb, fog), 1.0);
    } else if mode < MODE_BLADE + 0.5 {
        let base = clamp(vec3<f32>(BLADE_NOISE) + in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let rgb = mix(base, vec3<f32>(1.0), BLADE_NOISE + in.blade_rim);

        return vec4<f32>(min(rgb, vec3<f32>(1.0)), 1.0);
    }

    // Edges: near the player there is no fog, so color + 1.05 saturates to white.
    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
}
