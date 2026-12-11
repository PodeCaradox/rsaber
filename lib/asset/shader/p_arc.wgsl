// Arc like Beat Saber's sliders (SliderMeshConstructorCrossedStrips, Custom/SliderNoteCrossedStrips):
// two crossed strips along a Bezier path from the head to the tail note, added to the frame in
// the color of the notes. The path is given in the space of the arc (x: right, h: height of the
// final note positions, z: distance along the track from the head), every vertex moves like a
// note that arrives at its time (including the rise of the notes in zone 2).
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
    @location(2) p1: vec4<f32>, // w: speed [m/s]
    @location(3) p2: vec4<f32>, // w: duration of zone 3 [s]
    @location(4) p3: vec4<f32>, // w: duration of the zones 2 and 3 [s]
    @location(5) p4: vec4<f32>, // w: distance of zone 2 [m]
    @location(6) p5: vec4<f32>, // w: distance of zone 3 [m]
    @location(7) p6: vec4<f32>, // w: 1 = two segments (p0..p3, p3..p6), 0 = one (p0..p3)
    @location(8) color: vec4<f32>, // rgb times intensity, width [m]
    @location(9) param: vec4<f32>, // y offset of the notes, height of the rise, random (_Random), length of the path [m] (_SliderLength)
    @location(10) fade: vec4<f32>, // head fade length [m] (0: none), tail fade length [m] (0: none)
}

@group(1) @binding(0) var noise_smp: sampler;
@group(1) @binding(1) var noise_tex: texture_2d<f32>;

// Beat Saber: material SliderCrossedStrips (_MainTex_ST.xy, _UvPanning.xy).
const UV_SCALE: vec2<f32> = vec2<f32>(0.1, 3.0);
const UV_PANNING: vec2<f32> = vec2<f32>(1.8, 0.17);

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
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>, // rgb, alpha of the vertex
    @location(1) uv: vec2<f32>, // Noise texture
    @location(2) side: f32, // 0..1 across the strip
}

fn bezier(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>, t: f32) -> vec3<f32> {
    let u = 1.0 - t;
    return a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t);
}

// Point of the path in the space of the arc.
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
    pos: vec3<f32>,
    dt: f32, // Time until this point arrives [s]
}

// Moves the point like a note (see Game: Jumper, notemove.rs): linear with the NJS (p1.w), during
// the first half of the jump (p3.w: jump duration, p2.w: half of it) it rises from the floor on
// the parabola of the jump (param.y: rise), before the jump it waits at the jump start (p4.w +
// p5.w: jump distance).
fn move_point(in: Arc, p: vec3<f32>) -> Moved {
    let v = in.p1.w;
    let in3_t = in.p2.w;
    let in23_t = in.p3.w;
    let dt = in.p0.w + p.z / v;

    var dist = dt * v;
    var rise = in.param.y;

    if dt > in3_t {
        let factor = clamp((in23_t - dt) / max(in23_t - in3_t, 1e-4), 0.0, 1.0);
        dist = in.p4.w * (1.0 - factor) + in.p5.w;
        rise = in.param.y * (1.0 - (1.0 - factor) * (1.0 - factor));
    }

    var out: Moved;
    out.pos = vec3<f32>(p.x, dist + in.param.x, p.y - in.param.y + rise);
    out.dt = dt;
    return out;
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let arc = Arc(in.p0, in.p1, in.p2, in.p3, in.p4, in.p5, in.p6, in.param);
    let t = in.pos.x;
    let m = move_point(arc, path(arc, t));

    // Direction of the path in the world (the movement is not linear).
    let eps = 0.002;
    let m2 = move_point(arc, path(arc, min(t + eps, 1.0)));
    let m1 = move_point(arc, path(arc, max(t - eps, 0.0)));
    var tangent = m2.pos - m1.pos;
    if dot(tangent, tangent) < 1e-10 {
        tangent = vec3<f32>(0.0, -1.0, 0.0);
    }
    tangent = normalize(tangent);

    // Crossed strips: one horizontal, one vertical to the path.
    var n1 = cross(tangent, vec3<f32>(0.0, 0.0, 1.0));
    if dot(n1, n1) < 1e-6 {
        n1 = vec3<f32>(1.0, 0.0, 0.0);
    }
    n1 = normalize(n1);
    let n2 = normalize(cross(n1, tangent));
    let normal = select(n1, n2, in.pos.z > 0.5);

    // Beat Saber: the width shrinks behind the player, the strips fade in during the first half
    // of the jump and fade out shortly before the player.
    let v = in.p1.w;
    let in23_t = in.p3.w;
    let dist = m.dt * v;
    let width = clamp(dist * 4.0 + 2.0, 0.0, 1.0) * in.color.w;
    let fade_in = clamp((in23_t - m.dt) / max(in23_t * 0.5, 1e-4), 0.0, 1.0);
    let fade_out = clamp(dist * 4.0, 0.0, 1.0);

    let pos = m.pos + normal * ((in.pos.y - 0.5) * 2.0 * width);

    // Beat Saber: fades at the head and the tail of the arc (_FadeoutMode, _HeadFadeLength,
    // _TailFadeLength), along the path.
    let len = in.param.w;
    var ends = 1.0;
    if in.fade.x > 0.0 {
        let f = clamp(t * len / in.fade.x, 0.0, 1.0);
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
    out.color = vec4<f32>(in.color.rgb, fade_in * fade_out * ends);
    out.uv = uv;
    out.side = 1.0 - in.pos.y;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Fade across the strip: (1 - |2x - 1|)^2 (EDGE_FADE).
    let edge = 1.0 - abs(in.side - 0.5) * 2.0;
    let noise = textureSample(noise_tex, noise_smp, in.uv).r;
    let alpha = edge * edge * noise * in.color.a;

    return vec4<f32>(clamp(in.color.rgb * alpha, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
}
