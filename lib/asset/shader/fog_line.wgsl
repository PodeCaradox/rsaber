// Bloom fog: lights as lines in the pre-pass texture (like Beat Saber's bloom pre-pass).
// The ends are projected to the texture, the line has a fixed width in the texture and a
// soft profile across it.

struct LineUni {
    view_m: mat4x4<f32>,
    param: vec4<f32>, // lines width
}

@group(0) @binding(0) var<uniform> uni: LineUni;

struct VertexIn {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) p0: vec4<f32>, // xyz: start, w: width
    @location(1) p1: vec4<f32>, // xyz: end, w: width
    @location(2) c0: vec4<f32>,
    @location(3) c1: vec4<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>, // x: across the line, y: along the line
}

const NEAR_W: f32 = 0.05;

// Beat Saber: GammaToLinearSpace (approximation).
fn gamma_to_linear(c: vec3<f32>) -> vec3<f32> {
    return c * (c * (c * 0.305306011 + 0.682171111) + 0.012522878);
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;

    var a = uni.view_m * vec4<f32>(in.p0.xyz, 1.0);
    var b = uni.view_m * vec4<f32>(in.p1.xyz, 1.0);
    var ca = in.c0;
    var cb = in.c1;

    if a.w < NEAR_W && b.w < NEAR_W {
        // Behind the camera.
        out.pos = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        out.color = vec4<f32>(0.0);
        out.uv = vec2<f32>(0.0);
        return out;
    }

    // Clip to the near plane.
    if a.w < NEAR_W {
        let t = (NEAR_W - a.w) / (b.w - a.w);
        a = mix(a, b, t);
        ca = mix(ca, cb, t);
    } else if b.w < NEAR_W {
        let t = (NEAR_W - b.w) / (a.w - b.w);
        b = mix(b, a, t);
        cb = mix(cb, ca, t);
    }

    var s0 = a.xy / a.w * 0.5 + 0.5;
    var s1 = b.xy / b.w * 0.5 + 0.5;
    let d = s1 - s0;
    let dir = d / max(length(d), 1e-6);
    s0 -= dir * 0.015625;
    s1 += dir * 0.015625;
    let perp = vec2<f32>(-dir.y, dir.x) * uni.param.x;

    // Quad: 0: start left, 1: start right, 2: end right, 3: end left.
    var corners = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let corner = corners[in.vertex_index];

    var p: vec2<f32>;
    var color: vec4<f32>;
    switch corner {
        case 0u: {
            p = s0 - perp * in.p0.w;
            color = ca;
            out.uv = vec2<f32>(0.0, 0.0);
        }
        case 1u: {
            p = s0 + perp * in.p0.w;
            color = ca;
            out.uv = vec2<f32>(1.0, 0.0);
        }
        case 2u: {
            p = s1 + perp * in.p1.w;
            color = cb;
            out.uv = vec2<f32>(1.0, 1.0);
        }
        default: {
            p = s1 - perp * in.p1.w;
            color = cb;
            out.uv = vec2<f32>(0.0, 1.0);
        }
    }

    out.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.color = vec4<f32>(gamma_to_linear(max(color.rgb, vec3<f32>(0.0))), color.a);

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Profile of the line texture of Beat Saber: soft across the line, the ends fade out.
    let s = sin(3.14159265 * clamp(in.uv.x, 0.0, 1.0));
    let ends = smoothstep(0.0, 0.047, in.uv.y) * smoothstep(0.0, 0.047, 1.0 - in.uv.y);
    let a = s * s * ends * in.color.a * in.color.a;

    return vec4<f32>(in.color.rgb * a, a);
}
