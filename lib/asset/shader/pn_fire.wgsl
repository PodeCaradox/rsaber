// Fire of an environment (Beat Saber: Custom/CustomParticles with TEXTURE_FLIPBOOK,
// COLOR_GRADIENT, optional DISSOLVE and white boost; derived from the disassembled shader), added
// to the frame. The cell and the channel weights are computed by the CPU (environment/fire.rs).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d<f32>; // Flipbook (v 0 .. split), color gradient (above), linear

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(8) st: vec4<f32>, // Cell: scale, offset of uv0 (0..1 in the flipbook)
    @location(9) weights: vec4<f32>, // Texture channels
    @location(10) color: vec4<f32>, // rgb * _Intensity, _Color.a
    @location(11) params: vec4<f32>, // _AlphaMultiplier, gradient v (texture), white boost multiplier, flags
    @location(12) dissolve: vec4<f32>, // Plane in the space of the object (0, 0, 0, 1: off)
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const VERTEX_ALPHA: u32 = 1u; // VERTEX_COLOR
const SQUARE_ALPHA: u32 = 2u;
// The flipbook takes 16/17 of the texture (importer), a small distance to the gradient above it.
const FLIPBOOK_V_MAX: f32 = 16.0 / 17.0 - 0.002;
const BASE_COLOR_BOOST: f32 = 1.05; // Beat Saber without post-processing: _BaseColorBoost (threshold 0)

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: vec2<f32>, // alpha, dissolve
    @location(2) @interpolate(flat) weights: vec4<f32>,
    @location(3) @interpolate(flat) color: vec3<f32>,
    @location(4) @interpolate(flat) params: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
    let flags = u32(in.params.w + 0.5);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = in.uv0 * in.st.xy + in.st.zw;
    out.alpha = vec2<f32>(in.color.a * select(1.0, in.vcolor.a, (flags & VERTEX_ALPHA) != 0u), dot(in.pos, in.dissolve.xyz) + in.dissolve.w);
    out.weights = in.weights;
    out.color = in.color.rgb;
    out.params = in.params;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = u32(in.params.w + 0.5);
    let value = dot(textureSample(tex, tex_smp, vec2<f32>(in.uv.x, min(in.uv.y, FLIPBOOK_V_MAX))), in.weights) * in.alpha.x;
    let gradient = textureSampleLevel(tex, tex_smp, vec2<f32>(value, in.params.y), 0.0).rgb;

    var a = value * in.params.x * clamp(in.alpha.y, 0.0, 1.0);
    if (flags & SQUARE_ALPHA) != 0u {
        a *= clamp(a, 0.0, 1.0);
    }

    let boost = a * in.params.z;
    let rgb = clamp(gradient * in.color * a + vec3<f32>(boost * boost * BASE_COLOR_BOOST), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb, 0.0);
}
