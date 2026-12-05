// Environment surface shader, like Beat Saber's Custom/SimpleLit:
// - Ambient light (nominal diffuse level).
// - 5 directional lights (Beat Saber's LightManager) with distance falloff, diffuse and a
//   sharp specular reflection, colored by the lights of the environment.
// - Reflections of the lights (Beat Saber bakes them into reflection probes per light id,
//   here they are approximated per object, see reflection).
// - Bloom fog: the surface fades into the color of the blurred lights.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(8) color: vec3<f32>,
    @location(9) ambient: vec3<f32>,
    @location(10) reflection: vec3<f32>,
    @location(11) param: vec4<f32>, // smoothness, metallic, specular intensity, flags
    @location(12) fog: vec4<f32>, // start offset, scale, height scale, height offset
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const DIFFUSE: u32 = 1u;
const SPECULAR: u32 = 2u;
const FOG: u32 = 4u;
const HEIGHT_FOG: u32 = 8u;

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

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = u32(in.param.w + 0.5);
    let smoothness = in.param.x;
    let metallic = in.param.y;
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
