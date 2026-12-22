// Part of a custom saber (imported .saber of the CustomSabers mods, see tools/saber_import).
//
// The custom shaders of the sabers can't run here, they are approximated by the importer:
// the color (_Color, or the saber color for materials with custom colors) times the main
// texture, optionally with simple lighting, a matcap texture, or a mask texture (alpha only).
// Opaque, alpha blended (premultiplied) or added to the frame, see InstShaderType::CustomSaber*.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(10) color: vec4<f32>, // rgb (linear), alpha
    @location(11) params: vec4<f32>, // lit, matcap, alpha texture (1: mask, 2: mask added with white boost), opaque
    @location(12) st: vec4<f32>, // texture scale, offset
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Like the saber handle (no height fog).
const FOG: vec4<f32> = vec4<f32>(0.0, 1.0, 0.0, 0.0); // start offset, scale, height scale, height offset

// Simple lighting: from above and behind the player (rsaber: z up, the player looks along +y).
const LIGHT_DIR: vec3<f32> = vec3<f32>(0.0, -0.45, 0.89);
const AMBIENT: f32 = 0.45;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) fog_clip: vec4<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
    @location(5) @interpolate(flat) params: vec4<f32>,
    @location(6) eye: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
    let normal = apply_rot(in.normal, in.model_rot);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.normal = normal;
    out.uv = in.uv0 * in.st.xy + in.st.zw;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.params = in.params;
    out.eye = view_cam_pos(#VIEW_INDEX_VAL#);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let view_dir = normalize(in.world_pos - in.eye);

    // Matcap: the normal in view space (approximated by a basis around the view direction).
    let up = vec3<f32>(0.0, 0.0, 1.0);
    let right = normalize(cross(view_dir, up) + vec3<f32>(1.0e-5, 0.0, 0.0));
    let view_up = cross(right, view_dir);
    let matcap_uv = vec2<f32>(dot(n, right), -dot(n, view_up)) * 0.5 + 0.5;

    // Sprite added to the frame (menu logo, Beat Saber: AfterGeometrySprite, blend One One,
    // _WHITEBOOSTTYPE_ALWAYS, no fog): params.x _BaseColorBoost, params.y threshold.
    let additive = in.params.z > 1.5;

    // Textures are sampled in uniform control flow.
    let uv = select(in.uv, matcap_uv, in.params.y > 0.5 && !additive);
    let texel = textureSample(tex, tex_smp, uv);
    let fog_rgb = fog_color(in.fog_clip);

    var rgb = in.color.rgb;
    var a = in.color.a;

    if additive {
        let aa = clamp(a * texel.r * texel.a, 0.0, 1.0);
        let boost = aa * aa * in.params.x - in.params.y;
        return vec4<f32>(clamp(rgb * aa + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
    }

    if in.params.z > 0.5 {
        a *= texel.r * texel.a; // Mask texture.
    } else {
        rgb *= texel.rgb;
        a *= texel.a;
    }

    if in.params.x > 0.5 {
        rgb *= AMBIENT + (1.0 - AMBIENT) * max(dot(n, LIGHT_DIR), 0.0);
    }

    let fog = fog_amount(in.world_pos, FOG, false);

    if in.params.w > 0.5 {
        return vec4<f32>(mix(rgb, fog_rgb, fog), 1.0); // Opaque
    }

    // Transparent: premultiplied alpha (added to the frame: the alpha is not used).
    let tr_a = clamp(a, 0.0, 1.0) * (1.0 - fog);
    return vec4<f32>(rgb * tr_a, tr_a);
}
