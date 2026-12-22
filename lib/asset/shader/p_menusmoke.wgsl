// Smoke of the menu like Beat Saber's BigSmokePS (MenuEnvironmentCore, shown when the graphics
// setting smokeGraphics is on, which is the default of the PC presets): a particle system with
// mesh particles, Unity's default Cube (1 m, every face with uv 0..1), 24..25 m large, around the
// origin, turned around the forward axis, rendered with the material BigSmokeParticle
// (Custom/CustomParticles, keywords HEIGHT_FOG MAIN_TEXTURE SOFT_PARTICLES VERTEX_COLOR
// _ALPHACHANNEL_RED _FOGTYPE_COLOR, blend One/One, culling off, texture SmokeParticle).
//
// Fragment shader of that variant (disassembled):
//   h = smoothstep(saturate((world_y - (fog_start_y + fog_height)) / fog_height))
//   a = vertex.a * _Color.a * _AlphaMultiplier * tex.r * h
//   rgb = _Intensity * _Color.rgb * vertex.rgb * 0.1 * a
// with _Color white, _AlphaMultiplier 1, _Intensity 1, vertex.rgb white, the menu's height fog
// (start -1, height 0.75, see p_grid.wgsl).
//
// The mesh: pos.xy = uv of the face, pos.z = face (0: +x, 1: -x, 2: +y, 3: -y, 4: +z, 5: -z,
// Unity axes).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var smoke_smp: sampler;
@group(1) @binding(1) var smoke_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(15) param: vec4<f32>, // rotation around the forward axis [rad], size [m], vertex alpha, unused
}

// Implementation

const MENU_FOG_HEIGHT_START: f32 = -1.0;
const MENU_FOG_HEIGHT: f32 = 0.75;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) alpha: f32,
    @location(2) height: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let face = u32(in.pos.z + 0.5);
    let axis = face / 2u;
    let sign = select(1.0, -1.0, (face & 1u) == 1u);

    // Corner of the cube (Unity axes), the face from its uv.
    let s = in.pos.x - 0.5;
    let t = in.pos.y - 0.5;
    var c: vec3<f32>;
    if axis == 0u {
        c = vec3(0.5 * sign, t, s * sign);
    } else if axis == 1u {
        c = vec3(s, 0.5 * sign, t * sign);
    } else {
        c = vec3(s * sign, t, 0.5 * sign);
    }
    c *= in.param.y;

    // Particle rotation around Unity's z axis (render alignment Local, no 3D rotation).
    let ca = cos(in.param.x);
    let sa = sin(in.param.x);
    let r = vec3(c.x * ca - c.y * sa, c.x * sa + c.y * ca, c.z);

    // rsaber: x right, y forward, z up (Unity x, z, y).
    let world_pos = vec3(r.x, r.z, r.y);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4(world_pos, 1);
    out.uv = in.pos.xy;
    out.alpha = in.param.z;
    out.height = world_pos.z;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let x = clamp((in.height - (MENU_FOG_HEIGHT_START + MENU_FOG_HEIGHT)) / MENU_FOG_HEIGHT, 0.0, 1.0);
    let h = x * x * (3.0 - 2.0 * x);
    let a = in.alpha * textureSample(smoke_tex, smoke_smp, in.uv).r * h;

    return vec4(vec3(0.1 * a), 0);
}
