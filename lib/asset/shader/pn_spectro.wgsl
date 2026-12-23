// Equalizer of an environment (Beat Saber: Custom/CustomParticles with COLOR_ARRAY and
// SPECTROGRAM_COLOR, derived from the disassembled shader), blended with One/One (add or max): a
// cell of the mesh is on while its spectrogram value reaches the threshold of the cell, in the
// color of its light. Four lights per instance, the mesh is split by the importer.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d<f32>; // Mask (alpha)

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>, // Not a normal: fog height offset, fog height scale (0: no fog), mask strength
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>, // Spectrogram index / 63, threshold
    @location(4) vcolor: vec4<f32>, // r: light of the instance (0..3) / 255
    // Per-instance
    @location(8) color0: vec4<f32>, // Linear, alpha * _AlphaMultiplier
    @location(9) color1: vec4<f32>,
    @location(10) color2: vec4<f32>,
    @location(11) color3: vec4<f32>,
    @location(12) params: vec4<f32>, // _SpectrogramBaseValue, _SpectrogramRange, _Intensity, white boost multiplier
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const BASE_COLOR_BOOST: f32 = 1.05; // Beat Saber without post-processing: _BaseColorBoost (threshold 0)

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fog_height: f32, // 0: below, 1: above the height fog (not clamped)
    @location(3) @interpolate(flat) params: vec3<f32>, // mask strength, white boost multiplier, height fog
}

// Brightness of a cell with the threshold v for a value of the spectrogram.
fn cell_level(value: f32, v: f32, base: f32, range: f32) -> f32 {
    if value < v {
        return 0.0;
    }
    let x = clamp((v - range * value) / max(value - range * value, 1.0e-6), 0.0, 1.0);
    return max(x * x * (3.0 - 2.0 * x) * value * 1.5, base);
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let index = min(u32(in.uv1.x * 63.0), 63u);
    let level = cell_level(uni.spectrogram[index / 4u][index % 4u], in.uv1.y, in.params.x, in.params.y);

    let light = u32(in.vcolor.r * 255.0 + 0.5);
    var color = in.color0;
    if light == 1u {
        color = in.color1;
    } else if light == 2u {
        color = in.color2;
    } else if light == 3u {
        color = in.color3;
    }
    color = vec4<f32>(color.rgb * in.params.z, color.a) * level;

    // Cells which are off have no area (no pixels are shaded).
    let pos = apply_all(in.pos * select(0.0, 1.0, color.a > 0.0), in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = in.uv0;
    out.color = color;
    out.fog_height = (pos.z * in.normal.y + in.normal.x - (uni.fog_param.z + uni.fog_param.w)) / max(uni.fog_param.w, 0.0001);
    out.params = vec3<f32>(in.normal.z, in.params.w, select(0.0, uni.fog_flags.x, in.normal.y != 0.0));

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let mask = textureSample(tex, tex_smp, in.uv).a;

    var a = in.color.a * (1.0 + in.params.x * (mask - 1.0));
    a *= clamp(a, 0.0, 1.0);

    let h = clamp(in.fog_height, 0.0, 1.0);
    a *= mix(1.0, h * h * (3.0 - 2.0 * h), in.params.z);

    let boost = a * in.params.y;
    return vec4<f32>(clamp(in.color.rgb * a + vec3<f32>(boost * boost * BASE_COLOR_BOOST), vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
