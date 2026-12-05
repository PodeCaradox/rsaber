// Environment surface shader, like Beat Saber's Custom/SimpleLit:
// - Ambient light (nominal diffuse level).
// - 5 directional lights (Beat Saber's LightManager) with distance falloff, diffuse and a
//   sharp specular reflection, colored by the lights of the environment.
// - Baked lighting (imported from Beat Saber): lightmaps and reflection probes, whose color
//   channels are the light of up to 6 bake ids, colored by the lights of the light show.
//   Without them, the reflections of the lights are approximated per object (see reflection).
// - Metallic and smoothness can be scaled per vertex (vertex color: r, a).
// - Bloom fog: the surface fades into the color of the blurred lights.

#COMMON#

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
    @location(9) ambient: vec3<f32>,
    @location(10) reflection: vec3<f32>,
    @location(11) param: vec4<f32>, // smoothness, metallic, specular intensity, flags
    @location(12) fog: vec4<f32>, // start offset, scale, height scale, height offset
    @location(5) lightmap_st: vec4<f32>, // scale, offset of the lightmap texture coordinates
    @location(6) probe: vec4<f32>, // box projection size offset, reflection probe intensity
    @location(7) probe2: vec4<f32>, // box projection position offset
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Baked lighting: lightmap 1, 2 (channels: bake ids 1..3, 4..6) and reflection probe 1, 2
// (cube maps in Unity's axes, channels like the lightmaps), sRGB.
@group(1) @binding(0) var baked_smp: sampler;
@group(1) @binding(1) var lightmap1_tex: texture_2d<f32>;
@group(1) @binding(2) var lightmap2_tex: texture_2d<f32>;
@group(1) @binding(3) var probe1_tex: texture_cube<f32>;
@group(1) @binding(4) var probe2_tex: texture_cube<f32>;

// Implementation

const DIFFUSE: u32 = 1u;
const SPECULAR: u32 = 2u;
const FOG: u32 = 4u;
const HEIGHT_FOG: u32 = 8u;
const LIGHTMAP: u32 = 16u;
const PROBE: u32 = 32u;
const BOX: u32 = 64u;
const VERTEX_MS: u32 = 128u;

// Beat Saber: the lightmaps hold the light / 2 in gamma space, 2^2.2.
const LIGHTMAP_SCALE: f32 = 4.5947933;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) fog_clip: vec4<f32>,
    @location(3) color: vec3<f32>,
    @location(4) ambient: vec3<f32>,
    @location(5) reflection: vec3<f32>,
    @location(6) param: vec4<f32>,
    @location(7) fog: vec4<f32>,
    @location(8) lightmap_uv: vec2<f32>,
    @location(9) ms: vec2<f32>, // Scale of metallic, smoothness
    @location(10) probe: vec4<f32>,
    @location(11) probe2: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.normal = apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot);
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.ambient = in.ambient;
    out.reflection = in.reflection;
    out.param = in.param;
    out.fog = in.fog;
    out.lightmap_uv = in.uv1 * in.lightmap_st.xy + in.lightmap_st.zw;

    let flags = u32(in.param.w + 0.5);
    out.ms = select(vec2<f32>(1.0), vec2<f32>(in.vertex_color.r, in.vertex_color.a), (flags & VERTEX_MS) != 0u);
    out.probe = in.probe;
    out.probe2 = in.probe2.xyz;

    return out;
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
    // Sampled in uniform control flow (mip level from the derivatives).
    let lightmap1 = textureSample(lightmap1_tex, baked_smp, in.lightmap_uv).rgb;
    let lightmap2 = textureSample(lightmap2_tex, baked_smp, in.lightmap_uv).rgb;

    let flags = u32(in.param.w + 0.5);
    let smoothness = in.param.x * in.ms.y;
    let metallic = in.param.y * in.ms.x;
    let specular_intensity = in.param.z;

    let n = normalize(in.normal);
    let to_frag = in.world_pos - uni.cam_pos;
    let v = to_frag * inverseSqrt(max(dot(to_frag, to_frag), 1e-8));
    let r = v - 2.0 * dot(v, n) * n;

    let s2 = smoothness * smoothness;
    let k = s2 * s2 * 500.0;

    var diffuse = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);

    for (var i = 0u; i < 5u; i++) {
        let dir = uni.dir_light_dir[i];
        let light_color = uni.dir_light_color[i].rgb;
        let d = in.world_pos - uni.dir_light_pos[i].xyz;
        let falloff = 1.0 / (dot(d, d) * 25.0 / max(dir.w * dir.w, 0.0001) + 1.0);

        diffuse += max(dot(n, dir.xyz), 0.0) * light_color * falloff;

        let q = dir.xyz - r;
        var sp = clamp(1.0 - 0.5 * k * dot(q, q), 0.0, 1.0);
        sp *= sp;
        sp *= sp;
        sp *= sp;
        specular += sp * light_color * falloff;
    }

    specular *= k;

    let lit = diffuse * in.color;
    var color = in.color * in.ambient + in.reflection;

    if (flags & LIGHTMAP) != 0u {
        color += bake_sum(lightmap1, lightmap2, uni.bake_lightmap) * LIGHTMAP_SCALE * (1.0 - metallic) * in.color;
    }

    if (flags & PROBE) != 0u {
        let probe = probe_reflection(in.world_pos, r, (flags & BOX) != 0u, in.probe.xyz, in.probe2, smoothness);
        color += probe * in.probe.w * mix(vec3<f32>(1.0), in.color, metallic) * 2.0 * (0.2 + 0.8 * metallic) * smoothness;
    }

    if (flags & DIFFUSE) != 0u {
        color += lit * (0.96 - 0.96 * metallic);
    }

    if (flags & SPECULAR) != 0u {
        let base = select(in.color, lit, (flags & DIFFUSE) != 0u);
        color += specular * mix(vec3<f32>(0.04), base, metallic) * specular_intensity;
    }

    let fog_rgb = fog_color(in.fog_clip);
    let amount = select(0.0, fog_amount(in.world_pos, in.fog, (flags & HEIGHT_FOG) != 0u), (flags & FOG) != 0u);

    return vec4<f32>(mix(color, fog_rgb, amount), 1.0);
}
