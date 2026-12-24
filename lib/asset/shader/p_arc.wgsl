// Arc like Beat Saber's sliders (SliderMeshConstructorCrossedStrips, Custom/SliderNoteCrossedStrips):
// two crossed strips along a Bezier path from the head to the tail note, added to the frame in
// the color of the notes. The path is given in the space of the arc (x: right, h: height of the
// final note positions, z: distance along the track from the head), every vertex moves like a
// note that arrives at its time (the jump of the notes, see move_point).
// Fragment like Beat Saber's (material SliderCrossedStrips with _ALPHACHANNEL_RED, EDGE_FADE): the
// alpha is the red channel of the noise texture (MistNoise, imported as arc_noise.tex) scrolled
// along the arc, times a fade across each strip; the color is multiplied with the alpha and added.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // x: parameter along the path (0..1), y: side (0, 1), z: strip (0, 1)
    // Per-instance
    @location(1) p0: vec4<f32>, // w: time until the head arrives [s]
    @location(2) p1: vec4<f32>, // w: speed (NJS) [m/s]
    @location(3) p2: vec4<f32>, // w: half jump duration [s]
    @location(4) p3: vec4<f32>, // w: color intensity (alpha of _Color, the rgb carries it too)
    @location(5) p4: vec4<f32>, // w: 1 = heights squeezed above the track lane (_TrackLaneYPosition >= 0), 0 = not
    @location(6) p5: vec4<f32>, // w: _TailHeadNoteJumpOffsetDifference [m]
    @location(7) p6: vec4<f32>, // w: 1 = two segments (p0..p3, p3..p6), 0 = one (p0..p3)
    @location(8) color: vec4<f32>, // rgb times the color intensity, width [m] (_Width)
    @location(9) param: vec4<f32>, // depth of the head at its time, rise of the head (with the jump offset), random (_Random), length of the path [m] (_SliderLength)
    @location(10) fade: vec4<f32>, // head fade length [m] (0: none), tail fade length [m] (0: none), z distance head to tail [m] (_SliderZLength), rise of the tail
    @location(11) attract: vec4<f32>, // smoothed saber interaction point (world), xyz; w: _SaberAttractionMultiplier (0, 1)
}

@group(1) @binding(0) var noise_smp: sampler;
@group(1) @binding(1) var noise_tex: texture_2d<f32>;

// Beat Saber: material SliderCrossedStrips (_MainTex_ST.xy, _UvPanning.xy, _AttractorAttack,
// _AttractorFadeLength, _AttractorFadeOffset).
const UV_SCALE: vec2<f32> = vec2<f32>(0.1, 3.0);
const UV_PANNING: vec2<f32> = vec2<f32>(1.8, 0.17);
const ATTRACTOR_ATTACK: f32 = 0.25; // [s]
const ATTRACTOR_FADE_LENGTH: f32 = 0.5; // [m]
const ATTRACTOR_FADE_OFFSET: f32 = 0.0;

// Beat Saber: global _BaseColorBoost (threshold 0) of the main effect of the camera
// (MainCameraMainEffectContainer: NoPostProcessMainEffect, _baseColorBoost 1.05,
// _baseColorBoostThreshold 0, set by MainEffectCore.SetGlobalShaderValues), white boost of the
// arcs (_WHITEBOOSTTYPE_ALWAYS).
const BASE_COLOR_BOOST: f32 = 1.05;

// Implementation

// The instance data without IO attributes (for the functions).
struct Arc {
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
    p4: vec4<f32>,
    p5: vec4<f32>,
    p6: vec4<f32>,
    param: vec4<f32>,
    fade: vec4<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>, // rgb, alpha of the vertex
    @location(1) uv: vec2<f32>, // Noise texture
    @location(2) side: f32, // 0..1 across the strip
}

// Beat Saber (vertex shader, _TrackLaneYPosition >= 0): the height is squeezed into the space
// between the strip width and 3 m with a smoothstep: h' = w + s(sat((h - w) * 2/3 / (3 - w) + 1/6))
// * (3 - w).
fn squeeze_height(h: f32, w: f32) -> f32 {
    let range = 3.0 - w;
    let x = clamp((h - w) * 0.6666667 / range + 0.1666667, 0.0, 1.0);
    return w + x * x * (3.0 - 2.0 * x) * range;
}

// Beat Saber (VertexPath.SplitBezierPathIntoFixNumberOfSegments, AddVertex,
// SliderMeshConstructorCrossedStrips): the strips are built along the unmoved path; the normal of
// the first strip is cross(back, tangent) (back = -forward), carried along the path by projection
// and turned back to cross(back, tangent) at the end (UpdateByBezierPath), for the planar paths of
// the arcs cross(back, tangent) itself; up or right as fallback when the tangent is (nearly)
// forward. The second strip: cross(normal, tangent). In the space of the arc: x right, y height,
// z distance (Beat Saber's forward).
fn strip_normal(tangent: vec3<f32>) -> vec3<f32> {
    var n = cross(vec3<f32>(0.0, 0.0, -1.0), tangent);
    if dot(n, n) < 1e-4 {
        n = cross(vec3<f32>(0.0, 1.0, 0.0), tangent);
        if dot(n, n) < 1e-4 {
            n = cross(vec3<f32>(1.0, 0.0, 0.0), tangent);
        }
    }
    return normalize(n);
}

fn bezier(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    return a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t);
}

// Point of the path in the space of the arc (x, height at the top of the jump, distance from the
// head).
fn path(in: Arc, t: f32) -> vec3<f32> {
    if in.p6.w < 0.5 {
        return bezier(in.p0.xyz, in.p1.xyz, in.p2.xyz, in.p3.xyz, t);
    }

    if t < 0.5 {
        return bezier(in.p0.xyz, in.p1.xyz, in.p2.xyz, in.p3.xyz, t * 2.0);
    }

    return bezier(in.p3.xyz, in.p4.xyz, in.p5.xyz, in.p6.xyz, t * 2.0 - 1.0);
}

struct Moved {
    pos: vec3<f32>, // World
    tp: f32, // Time since the jump of this point started [s] (at least 0)
}

// Beat Saber (Custom/SliderNoteCrossedStrips vertex shader, SliderMovement): the arc object moves
// linearly with the NJS (the head arrives at its time), every vertex jumps like a note on the
// parabola of the jump (gravity lerped from the head to the tail, _HeadNoteJumpData,
// _TailNoteJumpData; the tail follows the jump offset of the player height with
// _TailHeadNoteJumpOffsetDifference): y = top - g / 2 * (hjd - tp)^2 with tp the time since its jump started
// (_TimeSinceHeadNoteJump - z / _JumpSpeed, at least 0).
fn move_point(in: Arc, p: vec3<f32>) -> Moved {
    let v = in.p1.w;
    let hjd = in.p2.w;
    let dt = in.p0.w + p.z / v; // Time until this point arrives
    let tp = max(hjd - dt, 0.0);
    let zn = clamp(p.z / max(in.fade.z, 1e-4), 0.0, 1.0);
    let rise = mix(in.param.y, in.fade.w, zn);
    let s = (hjd - tp) / hjd;

    var out: Moved;
    out.pos = vec3<f32>(p.x, dt * v + in.param.x, p.y + in.p5.w * zn - rise * s * s);
    out.tp = tp;
    return out;
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let arc = Arc(in.p0, in.p1, in.p2, in.p3, in.p4, in.p5, in.p6, in.param, in.fade);
    let t = in.pos.x;
    let p = path(arc, t);
    let m = move_point(arc, p);

    // Strip directions from the unmoved path (in the space of the arc, then to the world: x, z
    // distance -> y, y height -> z).
    let eps = 0.002;
    var tangent = path(arc, min(t + eps, 1.0)) - path(arc, max(t - eps, 0.0));
    if dot(tangent, tangent) < 1e-10 {
        tangent = vec3<f32>(0.0, 0.0, 1.0);
    }
    tangent = normalize(tangent);
    let s1 = strip_normal(tangent);
    let s2 = normalize(cross(s1, tangent));
    let sn = select(s1, s2, in.pos.z > 0.5);
    let normal = vec3<f32>(sn.x, sn.z, sn.y);

    let v = in.p1.w;
    let hjd = in.p2.w;
    let zlen = in.fade.z;

    // Beat Saber: saber attraction (_SaberAttractionPoint, _SaberAttractionMultiplier): the part
    // near and behind the saber point is pulled towards it, more so the longer the head passed
    // it (_AttractorAttack).
    let a = in.attract.xyz;
    let a_z = a.y - (in.p0.w * v + in.param.x); // Saber point in the space of the arc (from the head)
    let behind = max(p.z - a_z, 0.0);
    let half_jump_dist = hjd * v;
    var w = (1.0 - behind / max(zlen - a_z, 1.0)) * (1.0 - min(behind, half_jump_dist) / half_jump_dist);
    w *= clamp(a_z / v / ATTRACTOR_ATTACK, 0.0, 1.0);
    w = w * w * in.attract.w;
    var moved = m.pos;
    if in.p4.w > 0.5 {
        moved.z = squeeze_height(moved.z, in.color.w);
    }
    let center = moved + (a - moved) * w;

    // Beat Saber: the width shrinks behind the player, the strips fade in during the first half
    // of the jump of each point (half of the half jump duration) and fade out just before the
    // player.
    let dist = (hjd - m.tp) * v;
    let width = clamp(dist * 4.0 + 2.0, 0.0, 1.0) * in.color.w;
    let fade_in = clamp(m.tp / (hjd * 0.5), 0.0, 1.0);
    let fade_out = clamp(dist * 4.0, 0.0, 1.0);

    let pos = center + normal * ((in.pos.y - 0.5) * 2.0 * width);

    // Beat Saber: the strips fade near the saber point (_AttractorFadeLength, _AttractorFadeOffset).
    let to_a = (pos - a) / ATTRACTOR_FADE_LENGTH;
    var near = clamp(dot(to_a, to_a) - ATTRACTOR_FADE_OFFSET, 0.0, 1.0);
    near *= near;

    // Beat Saber: fades at the head and the tail of the arc (_FadeoutMode, _HeadFadeLength,
    // _TailFadeLength): at the head along the z distance, at the tail along the path.
    let len = in.param.w;
    var ends = 1.0;
    if in.fade.x > 0.0 {
        let f = clamp(p.z / max(zlen, 1e-4) * len / in.fade.x, 0.0, 1.0);
        ends *= f * f;
    }
    if in.fade.y > 0.0 {
        let f = clamp((1.0 - t) * len / in.fade.y, 0.0, 1.0);
        ends *= f * f;
    }

    // Noise coordinates: along the path (scaled with its length) and across the strip (scaled
    // with the width), both scrolling with the time.
    let uv = vec2<f32>(t * len, (1.0 - in.pos.y) * 2.0 * width) * UV_SCALE + uni.time * UV_PANNING + vec2<f32>(in.param.z, 0.0);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.color = vec4<f32>(in.color.rgb, in.p3.w * fade_in * fade_out * ends * near);
    out.uv = uv;
    out.side = 1.0 - in.pos.y;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Fade across the strip: (1 - |2x - 1|)^2 (EDGE_FADE).
    let edge = 1.0 - abs(in.side - 0.5) * 2.0;
    let noise = textureSample(noise_tex, noise_smp, in.uv).r;
    let alpha = edge * edge * noise * in.color.a;

    // Beat Saber (_WHITEBOOSTTYPE_ALWAYS): rgb * alpha + alpha^2 * _BaseColorBoost -
    // _BaseColorBoostThreshold (0), saturated.
    return vec4<f32>(clamp(in.color.rgb * alpha + vec3<f32>(alpha * alpha * BASE_COLOR_BOOST), vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
