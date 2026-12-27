// Animated character of an environment (Beat Saber: Custom/SimpleLit with DIFFUSE_TEXTURE,
// OCCLUSION, SPECULAR, PRIVATE_POINT_LIGHT and _RIMLIGHT_ADDITIVE, derived from the disassembled
// shader): the characters of BTS, see repo/character.rs. The skin matrices of all frames of the
// animations are in one buffer, two frames are mixed.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var tex_smp: sampler;
@group(1) @binding(1) var tex: texture_2d_array<f32>;
@group(1) @binding(2) var<storage, read> skins: array<vec4<f32>>; // 3 rows of a 3x4 matrix per joint

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec2<f32>, // Joint 0 + 256 * joint 1, joint 2 + 256 * joint 3
    @location(4) weights: vec4<f32>,
    // Per-instance
    @location(8) skin: vec4<f32>, // First joint of the frame, of the next frame, weight of the next frame, _
    @location(9) layers: vec4<f32>, // Diffuse texture, occlusion texture, _OcclusionIntensity, _Smoothness
    @location(10) params: vec4<f32>, // _Metallic, _SpecularIntensity, _RimLightEdgeStart, _RimLightIntensity
    @location(11) rim: vec4<f32>, // _RimLightColor (linear, alpha)
    @location(12) point: vec4<f32>, // _PrivatePointLightColor * _PrivatePointLightIntensity (linear), _RimLightBloomIntensity
    @location(5) point_pos: vec4<f32>, // _PrivatePointLightPosition, _FogStartOffset
    @location(6) color: vec4<f32>, // _Color (linear), _FogScale
    @location(7) ambient: vec4<f32>, // max(_NominalDiffuseLevel * _AmbientMultiplier, _AmbientMinimalValue), _
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) fog_clip: vec4<f32>,
    @location(4) @interpolate(flat) layers: vec4<f32>,
    @location(5) @interpolate(flat) params: vec4<f32>,
    @location(6) @interpolate(flat) rim: vec4<f32>,
    @location(7) @interpolate(flat) point: vec4<f32>,
    @location(8) @interpolate(flat) point_pos: vec4<f32>,
    @location(9) @interpolate(flat) color: vec4<f32>,
    @location(10) @interpolate(flat) ambient: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let frame = vec2<u32>(in.skin.xy + 0.5);
    let pairs = vec2<u32>(in.joints + 0.5);
    let joints = vec4<u32>(pairs.x & 255u, pairs.x >> 8u, pairs.y & 255u, pairs.y >> 8u);

    // Skin matrix (rows).
    var r0 = vec4<f32>(0.0);
    var r1 = vec4<f32>(0.0);
    var r2 = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let w = in.weights[i];
        if w > 0.0 {
            let a = (frame.x + joints[i]) * 3u;
            let b = (frame.y + joints[i]) * 3u;
            r0 += w * mix(skins[a], skins[b], in.skin.z);
            r1 += w * mix(skins[a + 1u], skins[b + 1u], in.skin.z);
            r2 += w * mix(skins[a + 2u], skins[b + 2u], in.skin.z);
        }
    }

    let local = vec4<f32>(in.pos, 1.0);
    let pos = apply_all(vec3<f32>(dot(r0, local), dot(r1, local), dot(r2, local)), in.model_scale, in.model_rot, in.model_pos);
    let normal = vec3<f32>(dot(r0.xyz, in.normal), dot(r1.xyz, in.normal), dot(r2.xyz, in.normal));

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.normal = apply_rot(normal, in.model_rot); // The scale is uniform.
    out.uv = in.uv;
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.layers = in.layers;
    out.params = in.params;
    out.rim = in.rim;
    out.point = in.point;
    out.point_pos = in.point_pos;
    out.color = in.color;
    out.ambient = in.ambient;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex, tex_smp, in.uv, i32(in.layers.x + 0.5)).rgb * in.color.rgb;
    let occlusion = 1.0 + in.layers.z * (textureSample(tex, tex_smp, in.uv, i32(in.layers.y + 0.5)).r - 1.0);
    let fog_rgb = fog_color(in.fog_clip);

    let n = normalize(in.normal);
    let to_frag = in.world_pos - uni.cam_pos;
    let v = to_frag * inverseSqrt(max(dot(to_frag, to_frag), 1e-8));
    let facing = dot(v, n);
    let r = v - 2.0 * facing * n;

    let smoothness2 = in.layers.w * in.layers.w;
    let k = smoothness2 * smoothness2 * 500.0;

    var diffuse = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);

    for (var i = 0u; i < 5u; i++) {
        let light_color = uni.dir_light_color[i].rgb;
        // Performance: lights which are off (uniform, so the branch is coherent).
        if all(light_color == vec3<f32>(0.0)) {
            continue;
        }
        // Without LIGHT_FALLOFF.
        let dir = uni.dir_light_dir[i].xyz;
        diffuse += max(dot(n, dir), 0.0) * light_color;

        let q = dir - r;
        var sp = clamp(1.0 - 0.5 * k * dot(q, q), 0.0, 1.0);
        sp *= sp;
        sp *= sp;
        sp *= sp;
        specular += sp * light_color;
    }

    let l = in.point_pos.xyz - in.world_pos;
    let d2 = max(dot(l, l), 1e-5);
    diffuse += max(dot(n, l * inverseSqrt(d2)), 0.0) / d2 * in.point.rgb;

    let lit = diffuse * albedo;
    var color = lit * (0.96 - 0.96 * in.params.x) + albedo * in.ambient.rgb;
    color += k * specular * mix(vec3<f32>(0.04), lit, in.params.x) * in.params.y * occlusion;

    let x = clamp((1.0 - abs(facing) - in.params.z) / (1.0 - in.params.z), 0.0, 1.0);
    let rim_alpha = in.params.w * in.rim.a;
    color += x * x * (3.0 - 2.0 * x) * rim_alpha * rim_alpha * in.rim.rgb;

    color *= occlusion;

    let amount = fog_amount(in.world_pos, vec4<f32>(in.point_pos.w, in.color.w, 1.0, 0.0), false);
    return vec4<f32>(mix(color, fog_rgb, amount), 1.0);
}
