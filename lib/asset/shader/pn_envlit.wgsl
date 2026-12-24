// Environment surface shader, like Beat Saber's Custom/SimpleLit:
// - Ambient light (nominal diffuse level).
// - 5 directional lights (Beat Saber's LightManager) with distance falloff, diffuse and a
//   sharp specular reflection, colored by the lights of the environment.
// - Baked lighting (imported from Beat Saber): lightmaps and reflection probes, whose color
//   channels are the light of up to 6 bake ids, colored by the lights of the light show.
//   Without them, the reflections of the lights are approximated per object (see reflection).
// - Metallic and smoothness can be scaled per vertex (vertex color: r, a).
// - Metal, emission, occlusion and smoothness texture (MPM) with colored reflections and
//   dissolve along an axis (DaftPunk's helmets).
// - Dirt texture (OCCLUSION): the color is multiplied by 1 + intensity * (dirt - 1).
// - Emission: emission texture (_EMISSIONTEXTURE_SIMPLE), vertex color (_VERTEXMODE_EMISSION)
//   or 3D noise and SDF points in a color gradient (_EMISSION_TEXTURE_SOURCE_SDF) in the
//   emission color (set by a light or the material), the emission suppresses the fog.
// - Material properties set by float FX events per instance (see apply_fx()).
// - Bloom fog: the surface fades into the color of the blurred lights.
// - Spectrograms (Beat Saber: Custom/Spectrogram): the vertices move by the spectrum of the song,
//   shaded without ambient light and fog, below the height fog they fade to 0.1.
// The static parameters of a surface are in the storage buffer surfaces (EnvLitParam).
//
// Shader variants (like the keywords of Beat Saber's materials): VARIANT holds the features of
// the surfaces of the pipeline as compile-time constants (see EnvLitParam::get_variant()), so the
// unused paths are removed and the shader is small (fewer registers, more pixels in flight on
// the GPU). VARIANT 0: generic shader, the features are read from the surface.

#COMMON#

#ENVLIT_VARIANT#

const VARIANT_SPECIALIZED: bool = (VARIANT & 0x80000000u) != 0u;

// Flags (DIFFUSE, ...) of the surface.
fn variant_flags(surface_flags: u32) -> u32 {
    if VARIANT_SPECIALIZED {
        return VARIANT & 0xffu;
    }
    return surface_flags;
}

fn variant_emission_mode(surface_mode: u32) -> u32 {
    if VARIANT_SPECIALIZED {
        return (VARIANT >> 8u) & 3u;
    }
    return surface_mode;
}

// Feature bit of the variant (VARIANT_DIRT, ...) or the value of the surface.
fn variant_has(bit: u32, surface_value: bool) -> bool {
    if VARIANT_SPECIALIZED {
        return (VARIANT & bit) != 0u;
    }
    return surface_value;
}

// Rare feature: false if the variant doesn't have it, otherwise the value of the surface or the
// instance decides.
fn variant_may(bit: u32) -> bool {
    return !VARIANT_SPECIALIZED || (VARIANT & bit) != 0u;
}

const VARIANT_DIRT: u32 = 0x400u;
const VARIANT_ANTIFLICKER: u32 = 0x800u;
const VARIANT_DISTORTION: u32 = 0x1000u;
const VARIANT_MASK: u32 = 0x2000u;
const VARIANT_MASK2: u32 = 0x4000u;
const VARIANT_GRADIENT: u32 = 0x8000u;
const VARIANT_SPECTRO: u32 = 0x10000u;
const VARIANT_DISPLACEMENT_MASK: u32 = 0x20000u;
const VARIANT_FLIPBOOK: u32 = 0x40000u;
const VARIANT_DETAIL: u32 = 0x80000u;
const VARIANT_POINT_LIGHT: u32 = 0x100000u;
const VARIANT_POINT_LIGHT_LOCAL: u32 = 0x200000u;
const VARIANT_RIM_LIGHT: u32 = 0x400000u;
const VARIANT_UV1: u32 = 0x800000u; // Emission, mask or dirt with uv1 (see variant_may())
const VARIANT_FX: u32 = 0x1000000u; // Material properties set by float FX events (see variant_may())
const VARIANT_DISPLACEMENT: u32 = 0x2000000u; // Displacement instead of Custom/Spectrogram
const VARIANT_MPM: u32 = 0x4000000u;
const VARIANT_DISSOLVE: u32 = 0x8000000u;

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>, // Lightmap
    @location(4) vertex_color: vec4<f32>,
    // Per-instance
    @location(8) color: vec3<f32>,
    @location(9) reflection: vec3<f32>, // Or the color of the private point light or rim light
    @location(10) emission: vec4<f32>, // Linear color, alpha
    @location(11) surface: u32,
    @location(12) fx: vec4<f32>, // Values of material properties (float FX events)
    @location(7) fx_slots: u32, // FX_* of the values (8 bits each, 0: none)
    @location(5) fx2: vec4<f32>, // 4 more values: the first one also for the fragment shader
    @location(6) fx_slots2: u32,
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

struct Surface {
    ambient: vec4<f32>,
    param: vec4<f32>, // smoothness, metallic, specular intensity, flags
    fog: vec4<f32>, // start offset, scale, height scale, height offset
    lightmap_st: vec4<f32>,
    probe: vec4<f32>, // box projection size offset, reflection probe intensity
    probe2: vec4<f32>, // box projection position offset
    dirt: vec4<f32>, // texture layer (< 0: none), intensity, 1 = uv1
    dirt_st: vec4<f32>,
    emission: vec4<f32>, // mode, texture layer, brightness, fog suppression
    emission_st: vec4<f32>,
    emission2: vec4<f32>, // texture: speed (uv per 20 s), vertex color: threshold, strength
    emission3: vec4<f32>, // noise: offset, intensity; flipbook: columns, rows, speed, nonloopable cells
    antiflicker: vec4<f32>, // distance offset, distance scale, strength (0: off)
    emission4: vec4<f32>, // noise: panning, scale; flipbook: vertex color threshold, strength, alpha factor
    emission5: vec4<f32>, // uv0 multiplier, time frozen, time offset
    distortion: vec4<f32>, // texture layer (< 0: none), strength, axes
    distortion_st: vec4<f32>,
    distortion2: vec4<f32>, // panning (uv per 10 s), flags (EMISSION_MASK_ADD, ...)
    mask: vec4<f32>, // texture layer (< 0: none), intensity, speed (uv per 20 s)
    mask_st: vec4<f32>,
    mask2: vec4<f32>,
    mask2_st: vec4<f32>,
    gradient: vec4<f32>, // texture layer (< 0: none), position, speed (per 20 s), intensity
    gradient_st: vec4<f32>,
    sdf: vec4<f32>, // 3D noise: intensity of the positive, negative SDF points
    spectro: vec4<f32>, // spectrogram: peak offset (model space), displacement strength
    spectro2: vec4<f32>, // spectrogram: 1 = on, data index (-1: by uv.x, -2: none, -3: 1), light falloff, displacement
    disp_mask: vec4<f32>, // displacement mask: texture layer (-1: none, -2: 3D noise), multiplier, offset, unused
    disp_mask_st: vec4<f32>, // uv1; 3D noise: offset, scale
    disp_mask_speed: vec4<f32>, // uv per 20 s; 3D noise: panning per 10 s
    detail: vec4<f32>, // occlusion detail: texture layer (< 0: none), intensity, 1 = before the emission, second light: 0 = none, 1 = private point light, 2 = with a local position, 3 = rim light
    detail_st: vec4<f32>,
    light2: vec4<f32>, // private point light: position, rim light: w = edge start
    mpm: vec4<f32>, // MPM texture: layer (< 0: none), grayscale of the reflection, white offset, colored metal multiplier
    mpm2: vec4<f32>, // rim dim: scale, 1 + offset, darkening, smoothness
    mpm3: vec4<f32>, // rim dim: camera distance offset, scale; occlusion intensity, threshold angle of the emission
    dissolve: vec4<f32>, // axis (world space, normalized), progress
    dissolve2: vec4<f32>, // start, end, falloff of the color (0: no dissolve), unused
    dissolve3: vec4<f32>, // color, alpha
}

// Baked lighting: lightmap 1, 2 (channels: bake ids 1..3, 4..6) and reflection probe 1, 2
// (cube maps in Unity's axes, channels like the lightmaps), sRGB.
@group(1) @binding(0) var baked_smp: sampler;
@group(1) @binding(1) var lightmap1_tex: texture_2d<f32>;
@group(1) @binding(2) var lightmap2_tex: texture_2d<f32>;
@group(1) @binding(3) var probe1_tex: texture_cube<f32>;
@group(1) @binding(4) var probe2_tex: texture_cube<f32>;
// Textures of the surfaces (dirt, emission), sRGB.
@group(1) @binding(5) var repeat_smp: sampler;
@group(1) @binding(6) var surface_tex: texture_2d_array<f32>;
@group(1) @binding(7) var<storage, read> surfaces: array<Surface>;
// 3D noise of the emission (linear).
@group(1) @binding(8) var noise_tex: texture_3d<f32>;

// Implementation

const DIFFUSE: u32 = 1u;
const SPECULAR: u32 = 2u;
const FOG: u32 = 4u;
const HEIGHT_FOG: u32 = 8u;
const LIGHTMAP: u32 = 16u;
const PROBE: u32 = 32u;
const BOX: u32 = 64u;
const VERTEX_MS: u32 = 128u;

const EMISSION_TEXTURE: u32 = 1u;
const EMISSION_VERTEX: u32 = 2u;
const EMISSION_NOISE: u32 = 3u;

const EMISSION_MASK_ADD: u32 = 1u;
const EMISSION_MASK2_ADD: u32 = 2u;
const EMISSION_GRADIENT_ALPHA: u32 = 4u;
const EMISSION_FLIPBOOK: u32 = 8u;
// The texture uses uv1 without the multiplier of uv0 (_SECONDARY_UVS_IMPORT).
const EMISSION_MASK_UV1: u32 = 16u;
const EMISSION_MASK2_UV1: u32 = 32u;
const EMISSION_UV1: u32 = 64u;

// Beat Saber: the lightmaps hold the light / 2 in gamma space, 2^2.2.
const LIGHTMAP_SCALE: f32 = 4.5947933;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) fog_clip: vec4<f32>,
    @location(3) color: vec3<f32>,
    @location(4) reflection: vec3<f32>,
    @location(5) emission: vec4<f32>,
    @location(6) uv0: vec2<f32>,
    @location(7) uv1: vec2<f32>,
    @location(8) vertex_color: vec4<f32>,
    @location(9) @interpolate(flat) surface: u32,
    @location(10) @interpolate(flat) fx: vec4<f32>,
    @location(11) @interpolate(flat) fx_slots: u32,
    @location(12) @interpolate(flat) fx_extra: vec2<f32>, // 5th value, its FX_*
    @location(13) @interpolate(flat) extra: vec4<f32>, // world position of the private point light, intensity of the detail; dissolve: axis, threshold
}

// Value of the spectrogram (Beat Saber: _SpectrogramData) for entry index (-1: uv.x * 63).
fn spectrogram_value(index: f32, u: f32) -> f32 {
    if index < -2.5 {
        return 1.0; // Displacement without a spectrogram.
    }
    if index < -1.5 {
        return 0.0;
    }
    let i = select(u32(max(index, 0.0)), u32(clamp(u, 0.0, 1.0) * 63.0), index < -0.5);
    let j = min(i, 63u);
    return uni.spectrogram[j / 4u][j % 4u];
}

// Material property set by a float FX event in the vertex shader, or the value of the surface.
fn vertex_fx(fx: vec4<f32>, slots: u32, fx2: vec4<f32>, slots2: u32, prop: u32, surface_value: f32) -> f32 {
    var value = surface_value;
    for (var i = 0u; i < 4u; i++) {
        if ((slots >> (i * 8u)) & 0xffu) == prop {
            value = fx[i];
        }
        if ((slots2 >> (i * 8u)) & 0xffu) == prop {
            value = fx2[i];
        }
    }
    return value;
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var model_pos = in.pos;
    // Beat Saber Custom/Spectrogram: vertex -= (1 - value) * _PeakOffset * uv.y (object space).
    if variant_has(VARIANT_SPECTRO, surfaces[in.surface].spectro2.x > 0.5) {
        let surf = &surfaces[in.surface];
        let value = spectrogram_value((*surf).spectro2.y, in.uv0.x);
        if variant_may(VARIANT_DISPLACEMENT) && (*surf).spectro2.w > 1.5 {
            // SimpleLit DISPLACEMENT_SPATIAL + DISPLACEMENT_BIDIRECTIONAL: vertex += (vertex
            // color rgb * 2 - 1) * _DisplacementAxisMultiplier * _DisplacementStrength (object
            // space, rsaber axes x, z, y). The axis can be set per instance
            // (VertexDisplacementFloatFxGroupEffectTarget).
            let axis = vec3<f32>(
                vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISPLACEMENT_AXIS_X, (*surf).spectro.x),
                vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISPLACEMENT_AXIS_X + 1u, (*surf).spectro.y),
                vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISPLACEMENT_AXIS_X + 2u, (*surf).spectro.z),
            );
            let strength = vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISPLACEMENT_STRENGTH, (*surf).spectro.w);
            let c = in.vertex_color.rgb;
            var mask = vec3<f32>(1.0);
            if variant_has(VARIANT_DISPLACEMENT_MASK, (*surf).disp_mask.x >= 0.0) {
                // VERTEXDISPLACEMENT_MASK: texture (uv1, moving with _Time.x + _TimeOffset / 20)
                // * _VertexDisplacementMaskMultiplier + _VertexDisplacementMaskOffset, rgb per
                // axis.
                let t = select(uni.time, 0.0, (*surf).emission5.z > 0.5) + vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_TIME_OFFSET, (*surf).emission5.w);
                let st = (*surf).disp_mask_st;
                let uv = in.uv1 * st.xy + st.zw + t * 0.05 * (*surf).disp_mask_speed.xy * st.xy;
                let m = textureSampleLevel(surface_tex, repeat_smp, uv, i32((*surf).disp_mask.x + 0.5), 0.0).rgb;
                mask = m.rbg * (*surf).disp_mask.y + (*surf).disp_mask.z;
            }
            model_pos += (vec3<f32>(c.r, c.b, c.g) * 2.0 - 1.0) * mask * axis * strength;
        } else if variant_may(VARIANT_DISPLACEMENT) && (*surf).spectro2.w > 0.5 {
            // SimpleLit _VERTEXMODE_DISPLACEMENT: vertex += normal * value * vertex color b *
            // _DisplacementStrength * _DisplacementAxisMultiplier (value: SpectrogramRow, or 1).
            // The strength can be set per instance (SpectrogramRowPropertyAnimator, float FX).
            let strength = vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISPLACEMENT_STRENGTH, (*surf).spectro.w);
            var mask = 1.0;
            if variant_has(VARIANT_DISPLACEMENT_MASK, (*surf).disp_mask.x < -1.5) {
                // _VERTEXDISPLACEMENT_MASK_SOURCE_3D_TEXTURE: gray 3D noise at the world position
                // (Unity axes) of the vertex.
                let t = select(uni.time, 0.0, (*surf).emission5.z > 0.5) + vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_TIME_OFFSET, (*surf).emission5.w);
                let p = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
                let uvw = vec3<f32>(p.x, p.z, p.y) * (*surf).disp_mask_st.w + (*surf).disp_mask_speed.xyz * t * 0.1 + (*surf).disp_mask_st.xyz;
                mask = textureSampleLevel(noise_tex, repeat_smp, uvw, 0.0).r * (*surf).disp_mask.y + (*surf).disp_mask.z;
            }
            model_pos += in.normal * (value * mask * in.vertex_color.b * strength) * (*surf).spectro.xyz;
        } else {
            model_pos -= (1.0 - value) * (*surf).spectro.xyz * in.uv0.y;
        }
    }
    let pos = apply_all(model_pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.normal = apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot);
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.reflection = in.reflection;
    out.emission = in.emission;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;
    out.vertex_color = in.vertex_color;
    out.surface = in.surface;
    out.fx = in.fx;
    out.fx_slots = in.fx_slots;
    out.fx_extra = vec2<f32>(in.fx2.x, f32(in.fx_slots2 & 0xffu));
    out.extra = vec4<f32>(0.0);
    if variant_has(VARIANT_POINT_LIGHT_LOCAL, surfaces[in.surface].detail.w == 2.0) {
        out.extra = vec4<f32>(apply_all(surfaces[in.surface].light2.xyz, in.model_scale, in.model_rot, in.model_pos), 0.0);
    } else if variant_has(VARIANT_POINT_LIGHT, surfaces[in.surface].detail.w == 1.0) {
        out.extra = vec4<f32>(surfaces[in.surface].light2.xyz, 0.0);
    }
    if variant_has(VARIANT_DETAIL, surfaces[in.surface].detail.x >= 0.0) {
        out.extra.w = vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DETAIL_INTENSITY, surfaces[in.surface].detail.y);
    }
    if variant_has(VARIANT_MPM, surfaces[in.surface].mpm.x >= 0.0) {
        // Per vertex like Beat Saber: ENABLE_EMISSION_ANGLE_DISAPPEAR (instead of the alpha of the
        // vertex color) and ENABLE_RIM_DIM (instead of uv1).
        let ndv = dot(normalize(uni.cam_pos - pos), out.normal);
        let x = clamp((abs(ndv) - 0.05) / (surfaces[in.surface].mpm3.w - 0.05), 0.0, 1.0);
        out.vertex_color.a = x * x * (3.0 - 2.0 * x);
        out.uv1 = vec2<f32>(clamp(surfaces[in.surface].mpm2.y - ndv, 0.0, 1.0), 0.0);
    }
    if variant_has(VARIANT_DISSOLVE, surfaces[in.surface].dissolve2.z > 0.0) {
        // Plane of the dissolve: the progress goes from start to end, along the axis if it is
        // positive, against it if it is negative.
        let surf = &surfaces[in.surface];
        let progress = vertex_fx(in.fx, in.fx_slots, in.fx2, in.fx_slots2, FX_DISSOLVE_PROGRESS, (*surf).dissolve.w);
        let axis = select((*surf).dissolve.xyz, -(*surf).dissolve.xyz, progress < -0.001);
        out.extra = vec4<f32>(axis, dot(in.model_pos, axis) + mix((*surf).dissolve2.x, (*surf).dissolve2.y, abs(progress)));
    }

    return out;
}

// Material properties set by float FX events (Beat Saber: FloatMaterialPropertyEffectTarget),
// see ENVLIT_FX_*.
const FX_EMISSION_BRIGHTNESS: u32 = 1u;
const FX_TIME_OFFSET: u32 = 2u;
const FX_GRADIENT_POSITION: u32 = 3u;
const FX_NOISE_SCALE: u32 = 4u;
const FX_NOISE_INTENSITY: u32 = 5u;
const FX_MASK_INTENSITY: u32 = 6u;
const FX_MASK2_INTENSITY: u32 = 7u;
const FX_GRADIENT_INTENSITY: u32 = 8u;
const FX_SDF_POINT_INTENSITY: u32 = 9u;
const FX_SDF_NEGATIVE_INTENSITY: u32 = 10u;
const FX_DISPLACEMENT_STRENGTH: u32 = 11u; // Vertex shader only.
const FX_DISTORTION_STRENGTH: u32 = 12u;
const FX_DISPLACEMENT_AXIS_X: u32 = 13u; // Vertex shader only, also 14 (y), 15 (z).
const FX_DETAIL_INTENSITY: u32 = 16u; // Read in the vertex shader.
const FX_DISSOLVE_PROGRESS: u32 = 18u; // Read in the vertex shader.

// Surface fields that float FX events can set (all are emission parameters).
struct FxFields {
    emission_brightness: f32,
    time_offset: f32,
    gradient_position: f32,
    noise_scale: f32,
    noise_intensity: f32,
    mask_intensity: f32,
    mask2_intensity: f32,
    gradient_intensity: f32,
    sdf_point_intensity: f32,
    sdf_negative_intensity: f32,
    distortion_strength: f32,
}

fn apply_fx(fx: ptr<function, FxFields>, slots: u32, values: vec4<f32>) {
    for (var i = 0u; i < 4u; i++) {
        let value = values[i];
        switch (slots >> (i * 8u)) & 0xffu {
            case FX_EMISSION_BRIGHTNESS: { (*fx).emission_brightness = value; }
            case FX_TIME_OFFSET: { (*fx).time_offset = value; }
            case FX_GRADIENT_POSITION: { (*fx).gradient_position = value; }
            case FX_NOISE_SCALE: { (*fx).noise_scale = value; }
            case FX_NOISE_INTENSITY: { (*fx).noise_intensity = value; }
            case FX_MASK_INTENSITY: { (*fx).mask_intensity = value; }
            case FX_MASK2_INTENSITY: { (*fx).mask2_intensity = value; }
            case FX_GRADIENT_INTENSITY: { (*fx).gradient_intensity = value; }
            case FX_SDF_POINT_INTENSITY: { (*fx).sdf_point_intensity = value; }
            case FX_SDF_NEGATIVE_INTENSITY: { (*fx).sdf_negative_intensity = value; }
            case FX_DISTORTION_STRENGTH: { (*fx).distortion_strength = value; }
            default: {}
        }
    }
}

// Emission of the SDF points (Beat Saber: _SDFPointArray): positive points add, negative points
// darken. Returns (sum of the positive points, factor of the negative points).
fn sdf_emission(world_pos: vec3<f32>, point_intensity: f32, negative_intensity: f32) -> vec2<f32> {
    var positive = 0.0;
    var negative = 1.0;

    for (var i = 0u; i < 3u; i++) {
        let point = uni.sdf_points[i];
        let d = world_pos - point.xyz;
        let dist = sqrt(sqrt(dot(d, d)));
        let v = max(abs(point.w) - dist, 0.0);
        if point.w < 0.0 {
            negative *= clamp(1.0 - v * negative_intensity, 0.0, 1.0);
        } else {
            positive += v * point_intensity;
        }
    }

    return vec2<f32>(positive, negative);
}

// Cell of a flipbook without blending (Beat Saber: _EMISSIONTEXTURE_FLIPBOOK with
// FLIPBOOK_BLENDING_OFF) at time t: the first nonloopable cells are only shown once.
// flipbook: columns, rows, cells per second, nonloopable cells.
fn flipbook_frame(t: f32, flipbook: vec4<f32>) -> f32 {
    let frame = t * flipbook.z;
    let count = trunc(flipbook.x * flipbook.y);
    if frame < count {
        return frame;
    }
    let loop_count = trunc(count - flipbook.w);
    return loop_count * fract((frame - flipbook.w) / loop_count) + flipbook.w;
}

// Emission of a flipbook: a cell holds 4 frames in its channels. The texture is not filtered
// (filter mode point).
fn flipbook_emission(uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, t: f32, flipbook: vec4<f32>, st: vec4<f32>, layer: i32) -> f32 {
    if uv.x + uv.y <= 0.01 {
        return 0.0;
    }
    let frame = flipbook_frame(t, flipbook);
    let column = trunc(frame) - trunc(trunc(frame) / flipbook.x) * flipbook.x;
    let row = flipbook.y - 1.0 - floor(frame / flipbook.x);
    let scale = st.xy / flipbook.xy;
    let uv_f = (uv + vec2<f32>(column, row)) * scale + st.zw;

    let size = vec2<f32>(textureDimensions(surface_tex));
    let dx = uv_dx * scale * size;
    let dy = uv_dy * scale * size;
    let lod = i32(clamp(0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-8)) + 0.5, 0.0, f32(textureNumLevels(surface_tex)) - 1.0));
    let level_size = vec2<i32>(textureDimensions(surface_tex, lod));
    let texel = clamp(vec2<i32>(floor(uv_f * vec2<f32>(level_size))), vec2<i32>(0), level_size - 1);
    let value = textureLoad(surface_tex, texel, layer, lod);
    return value[u32(clamp(fract(frame) * 4.0, 0.0, 3.0))];
}

// Beat Saber: global _BaseColorBoost (threshold 0) of the main effect of the camera.
const BASE_COLOR_BOOST: f32 = 1.05;

// Reflection of colored metal (Beat Saber: Custom/SimpleLit with a metal and smoothness texture,
// e.g. DaftPunk's helmets), without the occlusion. c: color, mpm: _Grayscale, _WhiteOffset,
// _ColoredMetalMultiplier.
fn metal_reflection(probe: vec3<f32>, c: vec3<f32>, metallic: f32, smoothness: f32, mpm: vec3<f32>) -> vec3<f32> {
    let c_max = max(max(c.r, c.g), c.b);
    let saturation = (c_max - min(min(c.r, c.g), c.b)) / max(c_max, 0.00001);
    let gray = dot(vec3<f32>(0.33), probe) * (1.0 + 2.5 * metallic * metallic);

    var rgb = mix(probe, vec3<f32>(gray), max(saturation * metallic, mpm.x));
    let tint = clamp(metallic - 0.1 * gray * gray, 0.0, 1.0) * max(saturation, 0.95);
    rgb *= 1.0 + tint * (c * (1.0 + saturation * metallic * mpm.z) - 1.0);
    rgb *= max(c * (1.0 - saturation) * mpm.y * max(mpm.z, 1.0) * metallic, vec3<f32>(1.0));
    return rgb * smoothness;
}

// Light of the 6 bake ids, weighted by the channels of the baked textures.
fn bake_sum(c1: vec3<f32>, c2: vec3<f32>, colors: array<vec4<f32>, 6>) -> vec3<f32> {
    return c1.r * colors[0].rgb + c1.g * colors[1].rgb + c1.b * colors[2].rgb + c2.r * colors[3].rgb + c2.g * colors[4].rgb + c2.b * colors[5].rgb;
}

// Reflection of the baked reflection probes (Beat Saber: Custom/SimpleLit with
// REFLECTION_PROBE): the lower half of a channel is the reflection, the upper half the
// highlights of a bake id.
fn probe_reflection(world_pos: vec3<f32>, r: vec3<f32>, box_projection: bool, box_size_offset: vec3<f32>, box_pos_offset: vec3<f32>, smoothness: f32) -> vec3<f32> {
    var dir = r;

    if box_projection {
        let rs = r + select(vec3<f32>(0.0), vec3<f32>(1e-6), abs(r) < vec3<f32>(1e-6));
        let bound = select(uni.probe[1].xyz - box_size_offset, uni.probe[2].xyz + box_size_offset, rs > vec3<f32>(0.0));
        let t3 = (bound - world_pos) / rs;
        let t = min(min(t3.x, t3.y), t3.z);
        dir = rs * t + world_pos - (uni.probe[0].xyz + box_pos_offset);
    }

    let rough = 1.0 - smoothness;
    let lod = max(6.0 * rough * (1.7 - 0.7 * rough) - uni.probe[0].w, 0.0);
    let unity_dir = vec3<f32>(dir.x, dir.z, dir.y);

    let p1 = textureSampleLevel(probe1_tex, baked_smp, unity_dir, lod).rgb;
    let p2 = textureSampleLevel(probe2_tex, baked_smp, unity_dir, lod).rgb;

    let lo1 = min(p1, vec3<f32>(0.5));
    let lo2 = min(p2, vec3<f32>(0.5));
    let hi1 = max(p1 - 0.5, vec3<f32>(0.0)) * vec3<f32>(uni.bake_probe[0].w, uni.bake_probe[1].w, uni.bake_probe[2].w);
    let hi2 = max(p2 - 0.5, vec3<f32>(0.0)) * vec3<f32>(uni.bake_probe[3].w, uni.bake_probe[4].w, uni.bake_probe[5].w);

    let sum = bake_sum(lo1, lo2, uni.bake_probe) + dot(hi1, hi1) + dot(hi2, hi2);
    return clamp(2.0 * sum, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Performance: only the needed fields of the surface are read from the storage buffer.
    let surf = &surfaces[in.surface];

    // Derivatives of the texture coordinates (in uniform control flow), the textures are only
    // sampled if needed.

    let uv0_dx = dpdx(in.uv0);
    let uv0_dy = dpdy(in.uv0);
    let uv1_dx = dpdx(in.uv1);
    let uv1_dy = dpdy(in.uv1);

    // Dissolve (DISSOLVE_PROGRESS, _DISSOLVE_SPACE_WORLD_CENTERED): nothing behind the plane, the
    // color next to it is mixed in after the fog.
    let dissolve = variant_has(VARIANT_DISSOLVE, (*surf).dissolve2.z > 0.0);
    var dissolve_edge = 0.0;
    if dissolve {
        let d = dot(in.world_pos, in.extra.xyz) - in.extra.w;
        if d < 0.0 {
            discard;
        }
        let x = clamp(1.0 - d * (*surf).dissolve2.z, 0.0, 1.0);
        dissolve_edge = x * x * x * (*surf).dissolve3.w;
    }

    let n = normalize(in.normal);
    // Like Beat Saber: change of the interpolated (not normalized) normal.
    let n_dx = dpdx(in.normal);
    let n_dy = dpdy(in.normal);

    let flags = variant_flags(u32((*surf).param.w + 0.5));
    let ms = select(vec2<f32>(1.0), vec2<f32>(in.vertex_color.r, in.vertex_color.a), (flags & VERTEX_MS) != 0u);
    var smoothness = (*surf).param.x * ms.y;
    let metallic = (*surf).param.y * ms.x;
    let specular_intensity = (*surf).param.z;

    let to_frag = in.world_pos - uni.cam_pos;
    // Custom/Spectrogram shading (not for the displacement, which is shaded as usual).
    let spectro = variant_has(VARIANT_SPECTRO, (*surf).spectro2.x > 0.5) && !variant_has(VARIANT_DISPLACEMENT, (*surf).spectro2.w > 0.5);

    // Beat Saber: SPECULAR_ANTIFLICKER, less smoothness where the normal changes fast (near the
    // camera).
    if variant_has(VARIANT_ANTIFLICKER, (*surf).antiflicker.z > 0.0) {
        let amount = clamp(((*surf).antiflicker.x - length(to_frag)) * (*surf).antiflicker.y, 0.0, 1.0) * (*surf).antiflicker.z;
        let change = min(max(dot(n_dx, n_dx), dot(n_dy, n_dy)), 1.0);
        smoothness += amount * (min(1.0 - pow(change, 0.333), smoothness) - smoothness);
    }
    let v = to_frag * inverseSqrt(max(dot(to_frag, to_frag), 1e-8));
    let r = v - 2.0 * dot(v, n) * n;

    let s2 = smoothness * smoothness;
    let k = s2 * s2 * 500.0;

    var diffuse = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);

    if (flags & (DIFFUSE | SPECULAR)) != 0u {
    for (var i = 0u; i < 5u; i++) {
        let light_color = uni.dir_light_color[i].rgb;
        // Performance: lights which are off (uniform, so the branch is coherent).
        if all(light_color == vec3<f32>(0.0)) {
            continue;
        }
        let dir = uni.dir_light_dir[i];
        let d = in.world_pos - uni.dir_light_pos[i].xyz;
        var falloff = 1.0 / (dot(d, d) * 25.0 / max(dir.w * dir.w, 0.0001) + 1.0);
        if spectro && (*surf).spectro2.z < 0.5 {
            falloff = 1.0; // Spectrogram without LIGHT_FALLOFF.
        }

        diffuse += max(dot(n, dir.xyz), 0.0) * light_color * falloff;

        let q = dir.xyz - r;
        var sp = clamp(1.0 - 0.5 * k * dot(q, q), 0.0, 1.0);
        sp *= sp;
        sp *= sp;
        sp *= sp;
        specular += sp * light_color * falloff;
    }

    specular *= k;
    }

    // Private point light (PRIVATE_POINT_LIGHT).
    let point_light = variant_has(VARIANT_POINT_LIGHT, (*surf).detail.w == 1.0 || (*surf).detail.w == 2.0);
    let rim_light = variant_has(VARIANT_RIM_LIGHT, (*surf).detail.w == 3.0);
    if point_light {
        let l = in.extra.xyz - in.world_pos;
        let d2 = max(dot(l, l), 1e-5);
        diffuse += max(dot(n, l * inverseSqrt(d2)), 0.0) / d2 * in.reflection;
    }

    let lit = diffuse * in.color;
    var color = in.color * (*surf).ambient.rgb;
    if !point_light && !rim_light {
        color += in.reflection;
    }

    if (flags & LIGHTMAP) != 0u {
        let uv = in.uv1 * (*surf).lightmap_st.xy + (*surf).lightmap_st.zw;
        let lightmap1 = textureSampleGrad(lightmap1_tex, baked_smp, uv, uv1_dx * (*surf).lightmap_st.xy, uv1_dy * (*surf).lightmap_st.xy).rgb;
        let lightmap2 = textureSampleGrad(lightmap2_tex, baked_smp, uv, uv1_dx * (*surf).lightmap_st.xy, uv1_dy * (*surf).lightmap_st.xy).rgb;
        color += bake_sum(lightmap1, lightmap2, uni.bake_lightmap) * LIGHTMAP_SCALE * (1.0 - metallic) * in.color;
    }

    if (flags & PROBE) != 0u && !variant_has(VARIANT_MPM, (*surf).mpm.x >= 0.0) {
        let probe = probe_reflection(in.world_pos, r, (flags & BOX) != 0u, (*surf).probe.xyz, (*surf).probe2.xyz, smoothness);
        color += probe * (*surf).probe.w * mix(vec3<f32>(1.0), in.color, metallic) * 2.0 * (0.2 + 0.8 * metallic) * smoothness;
    }

    if (flags & DIFFUSE) != 0u {
        color += lit * (0.96 - 0.96 * metallic);
    }

    if (flags & SPECULAR) != 0u {
        let base = select(in.color, lit, (flags & DIFFUSE) != 0u);
        color += specular * mix(vec3<f32>(0.04), base, metallic) * specular_intensity;
    }

    // Metallic, emission, occlusion and smoothness of a texture (_METALLIC_TEXTURE_MPM_R,
    // _EMISSION_TEXTURE_SOURCE_MPM_G, _OCCLUSION_SOURCE_MPM_B, _SMOOTHNESS_TEXTURE_MPM_A), colored
    // by the vertex color (_VERTEXMODE_COLOR).

    if variant_has(VARIANT_MPM, (*surf).mpm.x >= 0.0) {
        let st = vec4<f32>((*surf).emission5.xy * (*surf).emission_st.xy, (*surf).emission_st.zw);
        let mpm = textureSampleGrad(surface_tex, repeat_smp, in.uv0 * st.xy + st.zw, i32((*surf).mpm.x + 0.5), uv0_dx * st.xy, uv0_dy * st.xy);
        let m = mpm.r * (*surf).param.y;
        let c = in.vertex_color.rgb * in.color;
        let saturation = 1.0 - min(min(c.r, c.g), c.b) / max(max(max(c.r, c.g), c.b), 0.00001);
        color = (*surf).ambient.rgb * c * (1.0 + saturation) * (1.0 - m);

        if (flags & PROBE) != 0u {
            // ENABLE_RIM_DIM.
            let rim = (max(length(to_frag) - (*surf).mpm3.x, 0.0) * (*surf).mpm3.y + (*surf).mpm2.x) * in.uv1.x;
            let s = clamp((*surf).param.x * mpm.a - rim * (*surf).mpm2.w, 0.0, 1.0);
            let probe = probe_reflection(in.world_pos, r, (flags & BOX) != 0u, (*surf).probe.xyz, (*surf).probe2.xyz, s) * (*surf).probe.w;
            color += metal_reflection(probe, c, m, s, (*surf).mpm.yzw) * (1.0 - rim * (*surf).mpm2.z);
        } else {
            color += in.reflection;
        }

        // The emission with white boost (_EMISSIONCOLORTYPE_WHITEBOOST).
        color *= 1.0 + (*surf).mpm3.z * (mpm.b - 1.0);
        let e = mpm.g * (*surf).emission.z * in.vertex_color.a;
        let boost = e * e * in.emission.a;
        color += clamp(e * in.emission.rgb * in.emission.a + boost * boost * BASE_COLOR_BOOST, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // Detail texture of the occlusion (OCCLUSION_DETAIL, OCCLUSION_BEFORE_EMISSION).

    var detail_after = 1.0;
    if variant_has(VARIANT_DETAIL, (*surf).detail.x >= 0.0) {
        let uv = in.uv0 * (*surf).detail_st.xy + (*surf).detail_st.zw;
        let detail = textureSampleGrad(surface_tex, repeat_smp, uv, i32((*surf).detail.x + 0.5), uv0_dx * (*surf).detail_st.xy, uv0_dy * (*surf).detail_st.xy).r;
        let factor = 1.0 + in.extra.w * (detail - 1.0);
        if (*surf).detail.z > 0.5 {
            color *= factor;
        } else {
            detail_after = factor;
        }
    }

    // Emission (Beat Saber: Custom/SimpleLit). The emission (2 channels) of the source (emission
    // texture or 3D noise), distorted, masked and times the brightness, gives the color (or the
    // coordinate in a gradient texture), times _EmissionTexColor (premultiplied by its alpha).

    let emission_mode = variant_emission_mode(u32((*surf).emission.x + 0.5));
    var fog_suppression = 0.0;

    if emission_mode == EMISSION_TEXTURE || emission_mode == EMISSION_NOISE {
        var fx = FxFields((*surf).emission.z, (*surf).emission5.w, (*surf).gradient.y, (*surf).emission4.w, (*surf).emission3.w, (*surf).mask.y, (*surf).mask2.y, (*surf).gradient.w, (*surf).sdf.x, (*surf).sdf.y, (*surf).distortion.y);
        if variant_may(VARIANT_FX) && in.fx_slots != 0u {
            apply_fx(&fx, in.fx_slots, in.fx);
            if in.fx_extra.y > 0.5 {
                apply_fx(&fx, u32(in.fx_extra.y + 0.5), vec4<f32>(in.fx_extra.x, 0.0, 0.0, 0.0));
            }
        }

        // Beat Saber: _Time.y (s) + _TimeOffset, frozen (_CUSTOM_TIME_FREEZE): only _TimeOffset.
        let t = select(uni.time, 0.0, (*surf).emission5.z > 0.5) + fx.time_offset;
        let t20 = t * 0.05; // _Time.x

        let uv = in.uv0 * (*surf).emission5.xy;
        let uv_dx = uv0_dx * (*surf).emission5.xy;
        let uv_dy = uv0_dy * (*surf).emission5.xy;
        let emission_flags = u32((*surf).distortion2.z + 0.5);

        var value: vec2<f32>;
        let flipbook = variant_has(VARIANT_FLIPBOOK, emission_mode == EMISSION_TEXTURE && (emission_flags & EMISSION_FLIPBOOK) != 0u);
        if flipbook {
            value = vec2<f32>(flipbook_emission(in.uv0, uv0_dx, uv0_dy, t, (*surf).emission3, (*surf).emission_st, i32((*surf).emission.y + 0.5)));
        } else if emission_mode == EMISSION_TEXTURE {
            let e_uv1 = variant_may(VARIANT_UV1) && (emission_flags & EMISSION_UV1) != 0u;
            var uv_e = select(uv, in.uv1, e_uv1);
            if variant_has(VARIANT_DISTORTION, (*surf).distortion.x >= 0.0) {
                let st = (*surf).distortion_st;
                let uv_d = uv * st.xy + st.zw + t * 0.1 * (*surf).distortion2.xy * st.xy;
                let d = textureSampleGrad(surface_tex, repeat_smp, uv_d, i32((*surf).distortion.x + 0.5), uv_dx * st.xy, uv_dy * st.xy).xy;
                uv_e += 0.2 * fx.distortion_strength * (*surf).distortion.zw * d - 1.0;
            }

            let st = (*surf).emission_st;
            let uv_t = uv_e * st.xy + st.zw + t20 * (*surf).emission2.xy * st.xy;
            value = textureSampleGrad(surface_tex, repeat_smp, uv_t, i32((*surf).emission.y + 0.5), select(uv_dx, uv1_dx, e_uv1) * st.xy, select(uv_dy, uv1_dy, e_uv1) * st.xy).xy;
        } else {
            let p = vec3<f32>(in.world_pos.x, in.world_pos.z, in.world_pos.y) * fx.noise_scale + (*surf).emission3.xyz + t * (*surf).emission4.xyz; // Unity axes
            let sdf = sdf_emission(in.world_pos, fx.sdf_point_intensity, fx.sdf_negative_intensity);
            value = vec2<f32>(sdf.x * sdf.y + textureSampleLevel(noise_tex, repeat_smp, p, 0.0).r * fx.noise_intensity);
        }

        if variant_has(VARIANT_MASK, (*surf).mask.x >= 0.0) {
            let st = (*surf).mask_st;
            let m_uv1 = variant_may(VARIANT_UV1) && (emission_flags & EMISSION_MASK_UV1) != 0u;
            let uv_m = select(uv, in.uv1, m_uv1) * st.xy + st.zw + t20 * (*surf).mask.zw * st.xy;
            let m = textureSampleGrad(surface_tex, repeat_smp, uv_m, i32((*surf).mask.x + 0.5), select(uv_dx, uv1_dx, m_uv1) * st.xy, select(uv_dy, uv1_dy, m_uv1) * st.xy).xy;
            value = select(value * (1.0 + fx.mask_intensity * (m - 1.0)), value + fx.mask_intensity * m, (emission_flags & EMISSION_MASK_ADD) != 0u);
        }
        if variant_has(VARIANT_MASK2, (*surf).mask2.x >= 0.0) {
            let st = (*surf).mask2_st;
            let m_uv1 = variant_may(VARIANT_UV1) && (emission_flags & EMISSION_MASK2_UV1) != 0u;
            let uv_m = select(uv, in.uv1, m_uv1) * st.xy + st.zw + t20 * (*surf).mask2.zw * st.xy;
            let m = textureSampleGrad(surface_tex, repeat_smp, uv_m, i32((*surf).mask2.x + 0.5), select(uv_dx, uv1_dx, m_uv1) * st.xy, select(uv_dy, uv1_dy, m_uv1) * st.xy).xy;
            value = select(value * (1.0 + fx.mask2_intensity * (m - 1.0)), value + fx.mask2_intensity * m, (emission_flags & EMISSION_MASK2_ADD) != 0u);
        }
        value *= fx.emission_brightness;

        var e = value.x;
        var rgb = vec3<f32>(e);
        if variant_has(VARIANT_GRADIENT, (*surf).gradient.x >= 0.0) {
            let pos = fract(fx.gradient_position + (*surf).gradient.z * t20);
            let gradient = textureSampleLevel(surface_tex, repeat_smp, vec2<f32>(value.y, pos) * (*surf).gradient_st.xy, i32((*surf).gradient.x + 0.5), 0.0);
            e = select(value.x, gradient.a, (emission_flags & EMISSION_GRADIENT_ALPHA) != 0u);
            rgb = clamp(e * gradient.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * fx.gradient_intensity;
        }

        color += rgb * in.emission.rgb * in.emission.a;
        fog_suppression = e * (*surf).emission.w * in.emission.a;
        if flipbook {
            // Also _VERTEXMODE_EMISSION, in the same color with another alpha.
            let x = clamp((in.vertex_color.g - (*surf).emission4.x) / max(1.0 - (*surf).emission4.x, 0.0001), 0.0, 1.0);
            let ev = x * x * (3.0 - 2.0 * x) * (*surf).emission4.y;
            let a = in.emission.a * (*surf).emission4.z;
            color += ev * in.emission.rgb * a;
            fog_suppression += ev * (*surf).emission.w * a * a;
        }
    } else if emission_mode == EMISSION_VERTEX {
        let x = clamp((in.vertex_color.g - (*surf).emission2.z) / max(1.0 - (*surf).emission2.z, 0.0001), 0.0, 1.0);
        let e = x * x * (3.0 - 2.0 * x) * (*surf).emission2.w;
        color += e * in.emission.rgb * in.emission.a;
        fog_suppression = e * (*surf).emission.w * in.emission.a * in.emission.a;
    }

    // Rim light (_RIMLIGHT_LERP).

    if rim_light {
        let edge = (*surf).light2.w;
        let x = clamp((1.0 - abs(dot(n, v)) - edge) / max(1.0 - edge, 0.0001), 0.0, 1.0);
        color = mix(color, in.reflection, x * x * (3.0 - 2.0 * x));
    }

    // Dirt texture.

    if variant_has(VARIANT_DETAIL, (*surf).detail.x >= 0.0) {
        color *= detail_after;
    }
    if variant_has(VARIANT_DIRT, (*surf).dirt.x >= 0.0) {
        let d_uv1 = variant_may(VARIANT_UV1) && (*surf).dirt.z > 0.5;
        let uv = select(in.uv0, in.uv1, d_uv1) * (*surf).dirt_st.xy + (*surf).dirt_st.zw;
        let dirt = textureSampleGrad(surface_tex, repeat_smp, uv, i32((*surf).dirt.x + 0.5), select(uv0_dx, uv1_dx, d_uv1) * (*surf).dirt_st.xy, select(uv0_dy, uv1_dy, d_uv1) * (*surf).dirt_st.xy).r;
        color *= 1.0 + (*surf).dirt.y * (dirt - 1.0);
    }

    // Beat Saber Custom/Spectrogram: no bloom fog, mixed with 0.1 below the height fog:
    // 1 - smoothstep((y - (start + height)) / height).
    if spectro {
        let x = clamp((in.world_pos.z - (uni.fog_param.z + uni.fog_param.w)) / max(uni.fog_param.w, 0.0001), 0.0, 1.0);
        let below = 1.0 - x * x * (3.0 - 2.0 * x);
        return vec4<f32>(mix(color, vec3<f32>(0.1), below), 1.0);
    }

    let fog_rgb = fog_color(in.fog_clip);
    let fog = vec4<f32>((*surf).fog.x, (*surf).fog.y * (1.0 - fog_suppression), (*surf).fog.z, (*surf).fog.w);
    let amount = select(0.0, fog_amount(in.world_pos, fog, (flags & HEIGHT_FOG) != 0u), (flags & FOG) != 0u);

    color = mix(color, fog_rgb, amount);
    if dissolve {
        color = mix(color, (*surf).dissolve3.rgb, dissolve_edge);
    }
    return vec4<f32>(color, 1.0);
}
