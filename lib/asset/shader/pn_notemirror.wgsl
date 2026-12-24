// Reflection of the notes, bombs and chain links in the floor mirror, like Beat Saber's mirror
// setting "low" (MirroredBeatmapObjectManager with Custom/NoteLW, FAKE_MIRROR_TRANSPARENCY): the
// object is drawn a second time below the floor and shines through the floor mirror. The same
// instances as in pn_note.wgsl, drawn after the environment, added to the frame.
// Beat Saber limits it to the floor mirror with the stencil buffer (and draws the floor over it).
// Here the depth of a pixel is the one of the floor where the reflection is seen, so the depth
// test hides it behind everything in front of the floor, and the area is tested in the shader.

#COMMON#

// Input

#UNI#

// MIRROR_TRANSPARENCY, MIRROR_HEIGHT, MIRROR_RECTS (x0, y0, x1, y1), MIRROR_DISTORTION (noise
// scale, strength, scale of the distance), MIRROR_DISTORTION_DIR: see FloorMirror::to_wgsl().
#FLOOR_MIRROR#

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
    @location(12) color: vec4<f32>,
    @location(10) param: vec4<f32>, // smoothness, rim offset, rim scale, rim darkening
    @location(11) param2: vec4<f32>, // rim camera distance offset, rim camera distance scale, rim blurs, cutout
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
}

// Implementation

const LIFT: f32 = 0.002; // [m] The tested point is a bit above the floor (no z-fighting).

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) reflection: vec3<f32>, // Unity axes (x right, y up, z forward)
    @location(2) rim_dist: vec2<f32>,
    @location(3) color: vec3<f32>,
    @location(4) param: vec2<f32>, // smoothness, rim blurs
    @location(5) @interpolate(flat) eye: vec3<f32>,
}

// Point of the floor, where the point below it is seen from the eye.
fn floor_point(eye: vec3<f32>, pos: vec3<f32>, height: f32) -> vec3<f32> {
    return eye + (pos - eye) * ((eye.z - height) / max(eye.z - pos.z, 0.01));
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    // MirroredNoteController: position and rotation are mirrored at the ground (height 0). The
    // object shrinks while it dissolves.
    let mirror = vec3<f32>(1.0, 1.0, -1.0);
    var pos = apply_all(in.pos * (1.0 - in.param2.w), in.model_scale, in.model_rot, in.model_pos) * mirror;
    let n = normalize(apply_rot(normalize(apply_scale(in.normal, 1.0 / in.model_scale)), in.model_rot)) * mirror;

    // NOTE_VERTEX_DISTORTION (only the notes, not the bombs with their smoothness of 1).
    if MIRROR_DISTORTION.y > 0.0 && in.param.x < 1.0 {
        let p = vec3<f32>(pos.x, pos.z, pos.y * MIRROR_DISTORTION.z) * MIRROR_DISTORTION.x;
        let noise = textureSampleLevel(cutout_tex, cutout_smp, p, 0.0).r * 2.0 - 1.0;
        pos += MIRROR_DISTORTION_DIR * (noise * MIRROR_DISTORTION.y);
    }

    let eye = view_cam_pos(#VIEW_INDEX_VAL#);
    let d = pos - eye;
    let dist = max(length(d), 0.0001);
    let v = d / dist;
    let nv = dot(v, n);
    let r = v - 2.0 * nv * n;

    // The depth of a plane is linear on the screen, so it can be interpolated.
    let clip = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    let floor_clip = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(floor_point(eye, pos, MIRROR_HEIGHT + LIFT), 1.0);

    var out: VertexOut;
    out.pos = vec4<f32>(clip.xy, floor_clip.z / max(floor_clip.w, 0.0001) * clip.w, clip.w);
    out.world_pos = pos;
    out.reflection = vec3<f32>(r.x, r.z, r.y);
    out.rim_dist = vec2<f32>(clamp((nv + 1.0 + in.param.y) * in.param.z + max(dist - in.param2.x, 0.0) * in.param2.y, 0.0, 1.0), dist);
    out.color = in.color.rgb;
    out.param = vec2<f32>(in.param.x, in.param2.z);
    out.eye = eye;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let p = floor_point(in.eye, in.world_pos, MIRROR_HEIGHT);

    var inside = false;
    for (var i = 0; i < MIRROR_RECT_COUNT; i++) {
        let rect = MIRROR_RECTS[i];
        inside |= p.x >= rect.x && p.y >= rect.y && p.x <= rect.z && p.y <= rect.w;
    }
    if !inside {
        discard;
    }

    // Materials MirroredNoteLW, MirroredBombNoteLW: no rim darkening, no fog.
    let s = in.rim_dist.x * in.param.y - in.param.x + 1.0 + clamp(in.rim_dist.y * 0.01 - 0.3, 0.0, 1.0);
    let lod = 6.0 * s * (1.7 - 0.7 * s);
    let reflection = textureSampleLevel(reflection_tex, reflection_smp, in.reflection, lod).rgb;

    return vec4<f32>(reflection * in.color * MIRROR_TRANSPARENCY, 0.0);
}
