// Textured mesh of an environment (Beat Saber: Custom/CustomParticles, derived from the
// disassembled shader): the crowd (flipbook, alpha clip, blended), Britney's tube and the visor
// texts of DaftPunk (added or blended with the maximum). The texture channels are layers of a R8
// texture array (linear), a frame of a flipbook is a cell of a layer.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d_array<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(8) st: vec4<f32>, // Scale, offset of the texture coordinates
    @location(9) mask_st: vec4<f32>,
    @location(10) mask2_st: vec4<f32>,
    @location(11) color: vec4<f32>, // Linear color * _Intensity, alpha
    @location(12) fog: vec4<f32>, // See fog_amount()
    @location(5) layers: vec4<f32>, // Texture, mask, mask 2 (< 0: none), flags
    @location(6) params: vec4<f32>, // Mask strength, mask 2 strength, white boost multiplier, white boost start
    @location(7) params2: vec4<f32>, // _AlphaMultiplier, _Cutout, scale of the derivatives (mip bias)
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const SQUARE_ALPHA: u32 = 1u;
const HEIGHT_FOG: u32 = 2u;
const CLIP: u32 = 4u; // Alpha clip, blended, fades into the color of the fog
const MASK_ADD: u32 = 8u; // The mask is added to the texture
const ALIGN: u32 = 16u; // Fades out seen from the side (mask2_st: factor, offset of the cosine)
const ALIGN_SQUARE: u32 = 32u; // The cosine is squared
const SRC_ALPHA: u32 = 64u; // Added times the alpha
const BASE_COLOR_BOOST: f32 = 1.05; // Beat Saber without post-processing: _BaseColorBoost (threshold 0)

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) mask_uv: vec4<f32>,
    @location(3) fog_clip: vec4<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
    @location(5) @interpolate(flat) fog: vec4<f32>,
    @location(6) @interpolate(flat) layers: vec4<f32>,
    @location(7) @interpolate(flat) params: vec4<f32>,
    @location(8) @interpolate(flat) params2: vec4<f32>,
    @location(9) normal: vec3<f32>,
    @location(10) @interpolate(flat) align: vec2<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = in.uv0 * in.st.xy + in.st.zw;
    out.mask_uv = vec4<f32>(in.uv0 * in.mask_st.xy + in.mask_st.zw, in.uv0 * in.mask2_st.xy + in.mask2_st.zw);
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.fog = in.fog;
    out.layers = in.layers;
    out.params = in.params;
    out.params2 = in.params2;
    out.align = in.mask2_st.xy;
    out.normal = select(vec3<f32>(0.0, 0.0, 1.0), apply_rot(in.normal / in.model_scale, in.model_rot), (u32(in.layers.w + 0.5) & ALIGN) != 0u);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = u32(in.layers.w + 0.5);
    let dx = dpdx(in.uv) * in.params2.z;
    let dy = dpdy(in.uv) * in.params2.z;
    let mask_dx = dpdx(in.mask_uv);
    let mask_dy = dpdy(in.mask_uv);
    let fog_rgb = fog_color(in.fog_clip);

    var a = textureSampleGrad(tex, tex_smp, in.uv, i32(in.layers.x + 0.5), dx, dy).r * in.color.a;

    if (flags & CLIP) != 0u && a < in.params2.y {
        discard;
    }

    if in.layers.y >= 0.0 {
        let mask = textureSampleGrad(tex, tex_smp, in.mask_uv.xy, i32(in.layers.y + 0.5), mask_dx.xy, mask_dy.xy).r;
        if (flags & MASK_ADD) != 0u {
            a += in.params.x * mask * in.color.a;
        } else {
            a *= 1.0 + in.params.x * (mask - 1.0);
        }
    }
    if in.layers.z >= 0.0 {
        a *= 1.0 + in.params.y * (textureSampleGrad(tex, tex_smp, in.mask_uv.zw, i32(in.layers.z + 0.5), mask_dx.zw, mask_dy.zw).r - 1.0);
    }

    if (flags & ALIGN) != 0u {
        let c = abs(dot(normalize(in.normal), normalize(in.world_pos - uni.cam_pos)));
        a *= min(select(c, c * c, (flags & ALIGN_SQUARE) != 0u) * in.align.x + in.align.y, 1.0);
    }

    a *= in.params2.x;
    if (flags & SQUARE_ALPHA) != 0u {
        a *= clamp(a, 0.0, 1.0);
    }

    let amount = fog_amount(in.world_pos, in.fog, (flags & HEIGHT_FOG) != 0u);

    if (flags & CLIP) != 0u {
        // Premultiplied alpha.
        return vec4<f32>(mix(in.color.rgb, fog_rgb, amount) * a, a);
    }

    a *= 1.0 - amount;
    let boost = max((a * in.params.z - in.params.w) / (1.0 - in.params.w), 0.0);
    var rgb = clamp(in.color.rgb * a + vec3<f32>(boost * boost * BASE_COLOR_BOOST), vec3<f32>(0.0), vec3<f32>(1.0));
    if (flags & SRC_ALPHA) != 0u {
        rgb *= clamp(a, 0.0, 1.0);
    }

    // Alpha: 0 for the added meshes, premultiplied glows cover the frame.
    return vec4<f32>(rgb, a * in.params2.w);
}
