// Fake glow of the saber like in Beat Saber without bloom post-processing
// (Custom/Parametric3SliceSprite with ENABLE_Y_AXIS_BILLBOARD, ENABLE_ANGLE_DISAPPEAR and the
// white boost of NoPostProcessMainEffectSO): a sprite along the axis of the saber, turned around
// the axis towards the eye, with caps at both ends, added to the frame.
//
// The mesh (Beat Saber: Parametric3SliceSpriteController.CreateMesh): pos.x = -1/1 (side),
// pos.y = 0/1 (start/end of the middle part), pos.z = texture v (0, 0.25 start cap, 0.75, 1 end cap).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var glow_smp: sampler;
@group(1) @binding(1) var glow_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(11) color: vec4<f32>, // rgb (linear), alpha
    @location(12) size: vec4<f32>, // _SizeParams: half width, length of the middle part, center, length of the caps
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>, // Origin on the axis of the saber
}

// Implementation

const CAP_UV_SIZE: f32 = 0.22; // Material SaberFakeGlow: _CapUVSize
const WHITE_BOOST_MULTIPLIER: f32 = 1.0; // _WhiteBoostMultiplier
const BASE_COLOR_BOOST: f32 = 1.05; // NoPostProcessMainEffectSO: _BaseColorBoost
const BASE_COLOR_BOOST_THRESHOLD: f32 = 0.0; // _BaseColorBoostThreshold

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) angle: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let size = in.size;
    let end = abs(in.pos.z - 0.5) >= 0.49;

    // Position along the axis, the caps are beyond the ends of the middle part.

    var along = (in.pos.y - size.z) * size.y;
    var v = in.pos.z;

    if end {
        along += (in.pos.y - 0.5) * size.w;
    } else {
        v += sign(in.pos.z - 0.5) * (0.25 - CAP_UV_SIZE);
    }

    let axis = apply_rot(vec3<f32>(0.0, 0.0, 1.0), in.model_rot);
    let center = in.model_pos + axis * along;
    let eye = view_cam_pos(#VIEW_INDEX_VAL#);

    // Turned around the axis towards the eye.

    let to_eye = eye - in.model_pos;
    let perp = to_eye - axis * dot(to_eye, axis);
    let perp_len = length(perp);

    var side = apply_rot(vec3<f32>(1.0, 0.0, 0.0), in.model_rot);
    if perp_len > 1.0e-6 {
        side = cross(axis, perp / perp_len);
    }

    let pos = center + side * (in.pos.x * size.x);

    // Angle disappear: the glow disappears when looking along the axis.

    let s = perp_len / max(length(eye - center), 1.0e-6);
    let t = clamp((s - 0.05) / 0.45, 0.0, 1.0);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = vec2<f32>(in.pos.x * 0.5 + 0.5, v);
    out.color = in.color;
    out.angle = t * t * (3.0 - 2.0 * t);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let a = textureSample(glow_tex, glow_smp, in.uv).r;
    let x = a * a * in.angle * in.angle * in.color.a;
    let w = x * x * WHITE_BOOST_MULTIPLIER;
    let boost = w * w * BASE_COLOR_BOOST - BASE_COLOR_BOOST_THRESHOLD;
    let rgb = clamp(in.color.rgb * x + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0));

    return vec4<f32>(rgb, 0.0);
}
