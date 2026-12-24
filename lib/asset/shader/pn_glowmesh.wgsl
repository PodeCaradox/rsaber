// Glow of an environment with a texture (Beat Saber: Custom/CustomParticles added to the frame,
// derived from the disassembled shader): the features which pn_texmesh.wgsl doesn't have, e.g.
// Coldplay's stars, moonrise and hearts, DaftPunk's orbits, Gaga's auroras, LinkinPark2's tunnel.
// VARIANT holds the features (like the keywords of the material) as compile-time constants, see
// glow_variant() in environment/texmesh.rs, so a glow only pays for its own ones. Textures: see
// pn_texmesh.wgsl.

#COMMON#

#ENVLIT_VARIANT#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d_array<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>, // SPECTRO: movement of the vertex by the value 1
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>, // SPECTRO: x = coordinate in the spectrogram
    @location(4) vcolor: vec4<f32>,
    // Per-instance
    @location(8) st: vec4<f32>, // Scale, offset of the texture coordinates
    @location(9) mask_st: vec4<f32>, // SPECTRO: scale, offset of the coordinate in the spectrogram
    @location(10) mask2_st: vec4<f32>, // SECOND: texture of the second color, ALIGN: factor, offset of the cosine
    @location(11) color: vec4<f32>, // Linear color * _Intensity, alpha
    @location(12) fog: vec4<f32>, // See fog_amount()
    @location(5) layers: vec4<f32>, // Texture (SECOND: + white boost multiplier * 65536), mask + 256 * (mask 2 or second color) + 65536 * (distortion, gradient or next frame), DISTORT: strength
    @location(6) params: vec4<f32>, // Mask strength, mask 2 strength, white boost multiplier, _AlphaMultiplier; SECOND: mask strength, second color
    @location(7) params2: vec4<f32>, // DISTORT: scale, offset; CLIP: _Cutout; GRADIENT: v; FRAMES: weight of the next frame, PIXELATE: yz = cells; WRAP: _CustomPadding, white boost start, scale of the derivatives (mip bias), layers.z = clamped texture
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const TEXTURE: bool = (VARIANT & 1u) != 0u; // Otherwise white
const SQUARE_ALPHA: bool = (VARIANT & 2u) != 0u;
const FOG: bool = (VARIANT & 4u) != 0u;
const HEIGHT_FOG: bool = (VARIANT & 8u) != 0u;
const BOOST: bool = (VARIANT & 0x10u) != 0u;
const MASK: bool = (VARIANT & 0x20u) != 0u;
const MASK_ADD: bool = (VARIANT & 0x40u) != 0u; // Added to the texture
const MASK_MASKED_ADD: bool = (VARIANT & 0x80u) != 0u; // Times 1 + mask
const MASK_UV1: bool = (VARIANT & 0x100u) != 0u;
const MASK_CLAMP: bool = (VARIANT & 0x200u) != 0u; // The textures repeat, except for these
const MASK2: bool = (VARIANT & 0x400u) != 0u;
const MASK2_MASKED_ADD: bool = (VARIANT & 0x800u) != 0u;
const MASK2_UV1: bool = (VARIANT & 0x1000u) != 0u;
const ALIGN: bool = (VARIANT & 0x2000u) != 0u; // Fades out seen from the side
const ALIGN_SQUARE: bool = (VARIANT & 0x4000u) != 0u;
const VERTEX_ALPHA: bool = (VARIANT & 0x8000u) != 0u;
const VERTEX_SQUARE: bool = (VARIANT & 0x10000u) != 0u; // Alpha of the vertex color squared
const VERTEX_RED: bool = (VARIANT & 0x20000u) != 0u; // ... is its red channel
const VERTEX_RGB: bool = (VARIANT & 0x40000u) != 0u;
const DISTORT: bool = (VARIANT & 0x80000u) != 0u;
const SECOND: bool = (VARIANT & 0x100000u) != 0u; // Second color mixed by a texture
const TEXTURE_RGB: bool = (VARIANT & 0x200000u) != 0u; // The texture has 4 layers: color, alpha
const GRADIENT: bool = (VARIANT & 0x400000u) != 0u; // Color gradient (3 layers) by the alpha
const FRAMES: bool = (VARIANT & 0x800000u) != 0u; // Two frames of a flipbook
const PIXELATE: bool = (VARIANT & 0x1000000u) != 0u;
const CLIP: bool = (VARIANT & 0x2000000u) != 0u;
const SPECTRO: bool = (VARIANT & 0x4000000u) != 0u; // The vertices move by the spectrogram
const CURVE: bool = (VARIANT & 0x8000000u) != 0u; // ... and are bent around the y axis
const TEXTURE_MIRROR: bool = (VARIANT & 0x10000000u) != 0u;
const WRAP: bool = (VARIANT & 0x20000000u) != 0u; // CUSTOM_WRAPPING: the texture repeats after 1 + _CustomPadding
const BASE_COLOR_BOOST: f32 = 1.05; // Beat Saber without post-processing: _BaseColorBoost (threshold 0)

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) mask_uv: vec4<f32>,
    @location(3) distort_uv: vec2<f32>,
    @location(4) vcolor: vec4<f32>,
    @location(5) normal: vec3<f32>,
    @location(6) @interpolate(flat) color: vec4<f32>,
    @location(7) @interpolate(flat) fog: vec4<f32>,
    @location(8) @interpolate(flat) layers: vec4<i32>, // Texture, mask, mask 2 or second color, distortion, gradient or next frame
    @location(9) @interpolate(flat) params: vec4<f32>,
    @location(10) @interpolate(flat) params2: vec4<f32>,
    @location(11) @interpolate(flat) extra: vec3<f32>, // ALIGN: factor, offset, DISTORT: strength; white boost multiplier
}

fn spectrogram(coord: f32) -> f32 {
    let index = u32(clamp(coord * 63.0, 0.0, 63.0));
    return uni.spectrogram[index / 4u][index % 4u];
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var local = in.pos;
    if SPECTRO {
        local += in.normal * spectrogram(in.uv1.x * in.mask_st.x + in.mask_st.y);
    }
    if CURVE {
        let angle = local.z / local.x;
        local = vec3<f32>(local.x * cos(angle), local.y, local.x * sin(angle));
    }
    let pos = apply_all(local, in.model_scale, in.model_rot, in.model_pos);

    let bits = u32(in.layers.y + 0.5);
    let bits_x = u32(in.layers.x + 0.5);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = in.uv0 * in.st.xy + in.st.zw;
    out.mask_uv = vec4<f32>(select(in.uv0, in.uv1, MASK_UV1) * in.mask_st.xy + in.mask_st.zw, select(in.uv0, in.uv1, MASK2_UV1) * in.mask2_st.xy + in.mask2_st.zw);
    out.distort_uv = in.uv0 * in.params2.xy + in.params2.zw;
    out.vcolor = in.vcolor;
    out.color = in.color;
    out.fog = in.fog;
    out.layers = vec4<i32>(i32(bits_x & 0xffu), i32(bits & 0xffu), i32((bits >> 8u) & 0xffu), i32(bits >> 16u));
    out.params = in.params;
    out.params2 = in.params2;
    out.extra = vec3<f32>(select(in.layers.zw, in.mask2_st.xy, ALIGN), select(in.params.z, f32(bits_x >> 8u) / 256.0, SECOND));
    out.normal = vec3<f32>(0.0, 0.0, 1.0);
    if ALIGN {
        out.normal = apply_rot(in.normal / in.model_scale, in.model_rot);
    }

    return out;
}

fn sample_tex(uv: vec2<f32>, layer: i32) -> f32 {
    return textureSample(tex, tex_smp, uv, layer).r;
}

// The array repeats: keep the coordinates of a clamped texture half a texel inside.
fn clamp_uv(uv: vec2<f32>) -> vec2<f32> {
    let border = 0.5 / vec2<f32>(textureDimensions(tex));
    return clamp(uv, border, vec2<f32>(1.0) - border);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    var rgb = in.color.rgb;
    if SECOND {
        rgb = mix(rgb, in.params.yzw, clamp(sample_tex(in.mask_uv.zw, in.layers.z), 0.0, 1.0));
    }

    // Texture.

    var a = 1.0;
    if TEXTURE {
        var uv = in.uv;
        if DISTORT {
            uv += vec2<f32>(sample_tex(in.distort_uv, in.layers.w), sample_tex(in.distort_uv, in.layers.w + 1)) * in.extra.xy;
        }
        if TEXTURE_MIRROR {
            uv = clamp_uv(abs(uv - 2.0 * round(uv * 0.5)));
        }

        if FRAMES {
            if PIXELATE {
                uv = floor(uv * in.params2.yz) / in.params2.yz;
            }
            // Beat Saber's flipbooks have no mip levels.
            a = mix(textureSampleLevel(tex, tex_smp, uv, in.layers.x, 0.0).r, textureSampleLevel(tex, tex_smp, uv, in.layers.w, 0.0).r, in.params2.x);
        } else if TEXTURE_RGB {
            rgb *= vec3<f32>(sample_tex(uv, in.layers.x), sample_tex(uv, in.layers.x + 1), sample_tex(uv, in.layers.x + 2));
            a = sample_tex(uv, in.layers.x + 3);
        } else if WRAP {
            // uv + 10 repetitions modulo the size, with the sign of the size.
            let dx = dpdx(uv) * in.params2.w;
            let dy = dpdy(uv) * in.params2.w;
            let size = in.params2.xy + 1.0;
            let p = uv + size * 10.0;
            let s = select(-size, size, size * p >= -(size * p));
            uv = fract(p / s) * s;
            uv = select(uv, clamp_uv(uv), in.extra.x > 0.5);
            a = textureSampleGrad(tex, tex_smp, uv, in.layers.x, dx, dy).r;
        } else {
            a = sample_tex(uv, in.layers.x);
        }
    }

    // Masks.

    if MASK {
        var uv = in.mask_uv.xy;
        if MASK_CLAMP {
            uv = clamp_uv(uv);
        }
        let mask = sample_tex(uv, in.layers.y) * in.params.x;
        if MASK_ADD {
            a += mask;
        } else if MASK_MASKED_ADD {
            a *= 1.0 + mask;
        } else {
            a *= 1.0 - in.params.x + mask;
        }
    }
    if MASK2 {
        let mask = sample_tex(in.mask_uv.zw, in.layers.z) * in.params.y;
        a *= select(1.0 - in.params.y, 1.0, MASK2_MASKED_ADD) + mask;
    }

    // Colors.

    a *= in.color.a;
    if GRADIENT {
        let uv = clamp_uv(vec2<f32>(a, in.params2.x));
        rgb *= vec3<f32>(textureSampleLevel(tex, tex_smp, uv, in.layers.w, 0.0).r, textureSampleLevel(tex, tex_smp, uv, in.layers.w + 1, 0.0).r, textureSampleLevel(tex, tex_smp, uv, in.layers.w + 2, 0.0).r);
    }
    if VERTEX_RGB {
        rgb *= in.vcolor.rgb;
    }
    if VERTEX_ALPHA {
        let v = select(in.vcolor.a, in.vcolor.r, VERTEX_RED);
        a *= select(v, v * v, VERTEX_SQUARE);
    }

    if CLIP && a < in.params2.x {
        discard;
    }

    if ALIGN {
        let c = abs(dot(normalize(in.normal), normalize(in.world_pos - uni.cam_pos)));
        a *= min(select(c, c * c, ALIGN_SQUARE) * in.extra.x + in.extra.y, 1.0);
    }
    if !SECOND {
        a *= in.params.w;
    }
    if SQUARE_ALPHA {
        a *= clamp(a, 0.0, 1.0);
    }
    if FOG {
        a *= 1.0 - fog_amount(in.world_pos, in.fog, HEIGHT_FOG);
    }

    rgb *= a;
    if BOOST {
        var boost = a * in.extra.z;
        if WRAP {
            boost = max((boost - in.params2.z) / (1.0 - in.params2.z), 0.0);
        }
        rgb += vec3<f32>(boost * boost * BASE_COLOR_BOOST);
    }

    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
