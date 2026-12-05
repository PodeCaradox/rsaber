// Burn marks: segments into the texture of the burn marks (see render/burnmark.rs), combined
// with max. Like Beat Saber's Custom/FadeOutTexture: the stroke has a width that varies with two
// layers of value noise, a soft edge, and the color of the saber; the texels fade out linearly
// (BurnSeg->fade, the amount since the segment was drawn).
//
// Coordinates of the area (Beat Saber: WorldToNormalized): x in -ASPECT..ASPECT, y in -1..1.

const ASPECT: f32 = 1.5; // Beat Saber: extents of the area, x / z
const SEG_RADIUS: f32 = 0.05; // Beat Saber: _SegRadius

struct VertexIn {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) seg: vec4<f32>, // xy: start, zw: end
    @location(1) color: vec4<f32>, // rgb: linear color
    @location(2) fade: vec4<f32>, // Faded out since the segment was drawn (rgb, alpha)
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) p: vec2<f32>,
    @location(1) @interpolate(flat) seg: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) fade: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    // Bounding box of the segment with the largest radius of the stroke.

    let r = SEG_RADIUS * 1.55;
    let lo = min(in.seg.xy, in.seg.zw) - vec2<f32>(r, r);
    let hi = max(in.seg.xy, in.seg.zw) + vec2<f32>(r, r);

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );

    let p = mix(lo, hi, corners[in.vertex_index]);

    var out: VertexOut;
    out.pos = vec4<f32>(p.x / ASPECT, p.y, 0.0, 1.0);
    out.p = p;
    out.seg = in.seg;
    out.color = in.color;
    out.fade = in.fade;

    return out;
}

// Hash without sine (Dave Hoskins), as used by Beat Saber.
fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);

    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));

    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Distance to the segment.

    let pa = in.p - in.seg.xy;
    let ba = in.seg.zw - in.seg.xy;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-12), 0.0, 1.0);
    let d = length(pa - ba * h);

    if d > SEG_RADIUS * 1.55 {
        return vec4<f32>(0.0);
    }

    // Radius of the stroke: 0.45..1.55 times SEG_RADIUS.

    let n = value_noise(in.p * 38.0) * 0.65 + value_noise(in.p * 87.4 + 7.0) * 0.35;
    let radius = ((n - 0.5) * 1.1 + 1.0) * SEG_RADIUS;

    let t = clamp((d - radius * 0.35) / (radius * 0.65), 0.0, 1.0);
    let s = 1.0 - t * t * (3.0 - 2.0 * t);
    let coverage = s * s;

    return max(vec4<f32>(in.color.rgb * coverage, coverage) - in.fade, vec4<f32>(0.0));
}
