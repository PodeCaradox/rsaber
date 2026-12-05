// Bloom fog: sky gradient by the height of the view direction (like Beat Saber's
// BloomPrePassBackgroundColorsGradient), added to the blurred lights.

struct SkyUni {
    inv_rot_m: mat4x4<f32>, // View -> world
    param: vec4<f32>, // xy: tan(fov / 2)
    tint: vec4<f32>,
    sky: array<vec4<f32>, 128>,
}

@group(0) @binding(0) var<uniform> uni: SkyUni;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) dir: vec3<f32>,
}

@vertex fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((vertex_index << 1u) & 2u), f32(vertex_index & 2u));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);

    var out: VertexOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.dir = (uni.inv_rot_m * vec4<f32>(ndc.x * uni.param.x, ndc.y * uni.param.y, -1.0, 0.0)).xyz;
    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // World z is up: 0 below, 0.5 at the horizon, 1 above.
    let t = normalize(in.dir).z * 0.5 + 0.5;

    // Linear filtering like a texture with 128 texels (clamped).
    let x = clamp(t * 128.0 - 0.5, 0.0, 127.0);
    let i0 = u32(floor(x));
    let i1 = min(i0 + 1u, 127u);
    let c = mix(uni.sky[i0], uni.sky[i1], x - floor(x));

    return c * uni.tint;
}
