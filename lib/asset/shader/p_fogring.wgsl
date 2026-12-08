// Glowing ring around the menu like Beat Saber's MenuFogRing (DefaultMenuEnvironment).
//
// Beat Saber: a Cylinder mesh (radius 8, height 2.5095, texture u along the height, v around the
// ring: v = 0.5 in front), scaled (1, 1, 2) and turned upright at y = -2 (Unity), so the ring goes
// from 2 m below to 3.02 m above the floor. Material MenuFogRing: Custom/CustomParticles with
// MAIN_TEXTURE, SQUARE_ALPHA, _AlphaMultiplier 2, _Intensity 1, blending one/one, culling off:
//   a = _AlphaMultiplier * _Color.a * tex.a; a = saturate(a) * a; rgb = _Intensity * _Color.rgb * a.
// The color is set by InstancedMaterialLightWithId (light id 1, _intensity 3, not HDR):
// _Color = (light rgb, light alpha * 3).
// Beat Saber renders it only into the bloom pre-pass (BloomPrePassBackgroundNonLightRenderer), which
// is blurred and is the fog color of the menu: approximated with a coarse mip level of the texture,
// added to the frame. The importer stores the alpha already squared (saturate(a) * a with
// a = 2 * 3 * tex.a, divided by 6), so that the mip levels are the blurred values.
//
// The mesh: pos.x = texture v (0..1), pos.y = texture u (0..1).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var ring_smp: sampler;
@group(1) @binding(1) var ring_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(15) color: vec4<f32>, // _Color: rgb (linear), alpha
}

// Implementation

const RADIUS: f32 = 8.0;
const HEIGHT: f32 = 5.0191; // 2.5095 * 2
const BOTTOM: f32 = -2.0;
const ALPHA_MULTIPLIER: f32 = 2.0;
const INTENSITY: f32 = 1.0;
const BLUR_LOD: f32 = 4.0; // Approximation of the blur of the bloom pre-pass.
const STORED_ALPHA_SCALE: f32 = 3.0; // Light alpha the stored texture is squared for.

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let v = in.pos.x;
    let u = in.pos.y;
    let angle = 6.2831853 * (v - 0.5);

    // rsaber: x right, y forward, z up (v = 0.5 in front of the player).
    let world_pos = vec3(RADIUS * sin(angle), RADIUS * cos(angle), BOTTOM + HEIGHT * u);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4(world_pos, 1);
    out.uv = vec2(u, v);
    out.color = in.color;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let tex_a = textureSampleLevel(ring_tex, ring_smp, in.uv, BLUR_LOD).r;
    let a = ALPHA_MULTIPLIER * STORED_ALPHA_SCALE * tex_a * (in.color.a / STORED_ALPHA_SCALE);

    return vec4(INTENSITY * in.color.rgb * a, 0);
}
