// Fake glow of the walls like in Beat Saber without bloom post-processing
// (Custom/ParametricBoxFakeGlow with the white boost of NoPostProcessMainEffectSO): strips along
// the edges of the box with a glow texture, added to the frame, faded out by the fog.
//
// The mesh (see Obstacle): the in-plane positions are -1.5, -0.5, 0.5, 1.5, the side is at +-1,
// the vertices are moved to sign * half size + 2 * (pos - sign) * edge size. The texture
// coordinates are in the normal.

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
    @location(11) color: vec4<f32>, // rgb (linear), alpha
    @location(12) size: vec4<f32>, // _SizeParams: half size of the box, half edge size of the glow
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Beat Saber: material ObstacleFakeGlow (_FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset).
const FOG: vec4<f32> = vec4<f32>(0.0, 1.0, 2.5, 0.0); // start offset, scale, height scale, height offset
const BASE_COLOR_BOOST: f32 = 1.05; // NoPostProcessMainEffectSO: _BaseColorBoost
const BASE_COLOR_BOOST_THRESHOLD: f32 = 0.0; // _BaseColorBoostThreshold

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let s = sign(in.pos);
    let local_pos = s * in.size.xyz + 2.0 * (in.pos - s) * in.size.w;
    let pos = apply_pos(apply_rot(local_pos, in.model_rot), in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = in.normal.xy;
    out.color = in.color;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // The angle disappear factor of Beat Saber is 1 (its mesh has no normals).

    let a = textureSample(glow_tex, glow_smp, in.uv).r;
    let visibility = 1.0 - fog_amount(in.world_pos, FOG, true);
    let x = a * a * clamp(visibility * in.color.a, 0.0, 1.0);
    let boost = x * x * BASE_COLOR_BOOST - BASE_COLOR_BOOST_THRESHOLD;
    let rgb = clamp(in.color.rgb * x + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0));

    return vec4<f32>(rgb, 0.0);
}
