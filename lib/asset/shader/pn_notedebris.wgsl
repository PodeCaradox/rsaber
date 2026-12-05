// Debris of a cut note, like Beat Saber's NoteDebrisHD (Custom/NoteHD with plane cut and
// cutout): the note body is shaded like the notes (see pn_note.wgsl), but only the part on
// one side of the cut plane is drawn. Over the lifetime of the debris, the cut plane moves into
// the debris and a 3D noise dissolves it. The edge at the cut plane and at the dissolved parts
// glows in the color of the note. The inside of the hollow note is visible (darker back faces).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var reflection_smp: sampler;
@group(1) @binding(1) var reflection_tex: texture_cube<f32>;
@group(1) @binding(2) var cutout_smp: sampler;
@group(1) @binding(3) var cutout_tex: texture_3d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per-instance
    @location(9) cut_plane: vec4<f32>, // normal (model axes), offset [m]
    @location(10) cutout: vec4<f32>, // noise texture offset (Unity axes), cutout 0..1
    @location(12) color: vec4<f32>,
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

// Beat Saber: material NoteDebrisHD (no fog).
const SMOOTHNESS: f32 = 0.95;
const RIM_OFFSET: f32 = -0.2;
const RIM_SCALE: f32 = 1.0;
const RIM_DARKENING: f32 = 0.2;
const RIM_CAMERA_DISTANCE_OFFSET: f32 = 7.0;
const RIM_CAMERA_DISTANCE_SCALE: f32 = 0.03;
const NOTE_SIZE: f32 = 0.25; // [m]
const CUT_PLANE_EDGE_GLOW_WIDTH: f32 = 0.05; // [m]
const CUTOUT_TEX_SCALE: f32 = 0.5;
const BACK_FACE: f32 = 0.2592593;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) local_pos: vec3<f32>, // [m], model axes
    @location(2) reflection: vec3<f32>, // Unity axes (x right, y up, z forward)
    @location(3) rim_dist: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) cut_plane: vec4<f32>,
    @location(6) cutout: vec4<f32>,
    @location(7) origin: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = apply_all(in.pos, in.model_scale, in.model_rot, in.model_pos);
    let n = normalize(apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot));

    // Per eye, like the notes.
    let d = pos - view_cam_pos(#VIEW_INDEX_VAL#);
    let dist = max(length(d), 0.0001);
    let v = d / dist;
    let nv = dot(v, n);
    let r = v - 2.0 * nv * n;

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.local_pos = in.pos * in.model_scale;
    out.reflection = vec3<f32>(r.x, r.z, r.y);
    out.rim_dist = vec2<f32>(clamp((nv + 1.0 + RIM_OFFSET) * RIM_SCALE + max(dist - RIM_CAMERA_DISTANCE_OFFSET, 0.0) * RIM_CAMERA_DISTANCE_SCALE, 0.0, 1.0), dist);
    out.color = in.color;
    out.cut_plane = in.cut_plane;
    out.cutout = in.cutout;
    out.origin = in.model_pos;

    return out;
}

@fragment fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Dissolve: the noise moves with the debris, but doesn't rotate with it (like Beat Saber).

    let p = in.world_pos - in.origin;
    let noise = textureSample(cutout_tex, cutout_smp, (vec3<f32>(p.x, p.z, p.y) + in.cutout.xyz) * CUTOUT_TEX_SCALE).r;

    let c = noise - in.cutout.w * 1.1;
    if c + 0.1 < 0.0 {
        discard;
    }

    let cutout_glow = clamp(1.0 - round(c + 0.55), 0.0, 1.0);

    // Cut plane, moving into the debris over its lifetime.

    let plane = dot(in.local_pos, in.cut_plane.xyz) + in.cut_plane.w - in.cutout.w * (NOTE_SIZE + in.cut_plane.w);
    if plane < 0.0 {
        discard;
    }

    let e = clamp((CUT_PLANE_EDGE_GLOW_WIDTH + 0.005 - plane) / 0.005, 0.0, 1.0);
    let glow = min(e * e * (3.0 - 2.0 * e) + cutout_glow, 1.0);

    // Reflection like the notes.

    let rim = in.rim_dist.x;
    let dist = in.rim_dist.y;

    let s = rim - SMOOTHNESS + 1.0 + clamp(dist * 0.01 - 0.3, 0.0, 1.0);
    let lod = 6.0 * s * (1.7 - 0.7 * s);

    let side = select(-1.0, 1.0, front);
    let reflection = textureSampleLevel(reflection_tex, reflection_smp, in.reflection * side, lod).rgb;

    let color = reflection * in.color.rgb * (1.0 - rim * RIM_DARKENING) * select(BACK_FACE, 1.0, front) * in.color.a;

    return vec4<f32>(mix(color, in.color.rgb, glow), 1.0);
}
