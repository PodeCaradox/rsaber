// Note shader, like Beat Saber's Custom/NoteHD: the reflection of a cube map (imported
// from Beat Saber) in the color of the note. The reflection is sharp in the center and
// blurred and darker at the rim and with the distance. The note fades into the bloom fog.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var reflection_smp: sampler;
@group(1) @binding(1) var reflection_tex: texture_cube<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(12) color: vec4<f32>,
    @location(10) param: vec4<f32>, // smoothness, rim offset, rim scale, rim darkening
    @location(11) param2: vec4<f32>, // rim camera distance offset, rim camera distance scale, rim blurs
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Beat Saber: materials NoteHD, BombNoteHD (the other values are in param and param2).
const FOG: vec4<f32> = vec4<f32>(100.0, 0.5, 2.5, 0.0); // start offset, scale, height scale, height offset
const BACK_FACE: f32 = 0.2592593;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) reflection: vec3<f32>, // Unity axes (x right, y up, z forward)
    @location(2) rim_dist: vec2<f32>,
    @location(3) fog_clip: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) param: vec4<f32>, // smoothness, rim darkening, rim blurs
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
    let n = normalize(apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot));

    // Per eye, so the reflection has depth like in Beat Saber.
    let d = pos - view_cam_pos(#VIEW_INDEX_VAL#);
    let dist = max(length(d), 0.0001);
    let v = d / dist;
    let nv = dot(v, n);
    let r = v - 2.0 * nv * n;

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.reflection = vec3<f32>(r.x, r.z, r.y);
    out.rim_dist = vec2<f32>(clamp((nv + 1.0 + in.param.y) * in.param.z + max(dist - in.param2.x, 0.0) * in.param2.y, 0.0, 1.0), dist);
    out.fog_clip = uni.fog_view_m * vec4<f32>(pos, 1.0);
    out.color = in.color;
    out.param = vec4<f32>(in.param.x, in.param.w, in.param2.z, 0.0);

    return out;
}

@fragment fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let rim = in.rim_dist.x;
    let dist = in.rim_dist.y;

    let s = rim * in.param.z - in.param.x + 1.0 + clamp(dist * 0.01 - 0.3, 0.0, 1.0);
    let lod = 6.0 * s * (1.7 - 0.7 * s);

    let side = select(-1.0, 1.0, front);
    let reflection = textureSampleLevel(reflection_tex, reflection_smp, in.reflection * side, lod).rgb;

    let color = reflection * in.color.rgb * (1.0 - rim * in.param.y) * select(BACK_FACE, 1.0, front) * in.color.a;

    let fog_rgb = fog_color(in.fog_clip);
    let amount = fog_amount(in.world_pos, FOG, true);

    return vec4<f32>(mix(color, fog_rgb, amount), 1.0);
}
