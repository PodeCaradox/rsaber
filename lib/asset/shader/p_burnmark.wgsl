// Burn marks of the sabers on the floor like in Beat Saber, a quad lying on the floor:
//
// - Area (SaberBurnMarkArea with the material SaberBurnMarks, Custom/CustomParticles with the
//   keywords MAIN_TEXTURE and TEXTURE_COLOR): the texture of the burn marks (see
//   burnmark_seg.wgsl), alpha multiplied by 1.5, premultiplied alpha.
// - Glow where a saber touches the floor (particles of SaberBurnMarkSparkles with the material
//   SaberBurnMarkCenter, Custom/CustomParticles with the keywords MAIN_TEXTURE, SQUARE_ALPHA and
//   VERTEX_COLOR): a soft disk in the color of the saber, added to the frame.
// - Glow where the sabers clash (SaberClashEffect, material SaberClashBurn): the same, facing the
//   eye and moved 4 cm towards it.
// - Glow where a saber enters a wall (ObstacleSaberSparkleEffect, BurnPS with the material
//   SaberBurnMarkCenter): the same, lying on the wall face.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var burn_smp: sampler;
@group(1) @binding(1) var burn_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // Corner of the quad (-0.5..0.5).
    // Per-instance
    @location(8) pos_mode: vec4<f32>, // center, mode
    @location(9) size: vec4<f32>, // size x, y
    @location(10) color: vec4<f32>, // color, alpha (glow)
}

// Implementation

const MODE_AREA: f32 = 0.0; // See BURNMARK_MODE_*.
const MODE_BILLBOARD: f32 = 2.0;
const MODE_WALL_X: f32 = 3.0; // Lying on a wall face with the normal along x.
const MODE_WALL_Y: f32 = 4.0; // Lying on a wall face with the normal along y.
const BILLBOARD_OFFSET: f32 = 0.04; // [m]

// Beat Saber: extents of the area (PlayersPlaceCore) and _AlphaMultiplier of SaberBurnMarks.
const AREA_EXTENT: vec2<f32> = vec2<f32>(1.5, 1.0);
const ALPHA_MULTIPLIER: f32 = 1.5;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) mode: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var world: vec3<f32>;

    if in.pos_mode.w == MODE_BILLBOARD {
        let to_eye = view_cam_pos(#VIEW_INDEX_VAL#) - in.pos_mode.xyz;
        let n = to_eye * inverseSqrt(max(dot(to_eye, to_eye), 1e-8));

        var right = cross(vec3<f32>(0.0, 0.0, 1.0), n);
        if dot(right, right) < 1e-6 {
            right = vec3<f32>(1.0, 0.0, 0.0);
        }
        right = normalize(right);
        let up = cross(n, right);

        let center = in.pos_mode.xyz + n * BILLBOARD_OFFSET;
        world = center + right * (in.pos.x * in.size.x) + up * (in.pos.y * in.size.y);
    } else if in.pos_mode.w == MODE_WALL_X {
        world = in.pos_mode.xyz + vec3<f32>(0.0, in.pos.x * in.size.x, in.pos.y * in.size.y);
    } else if in.pos_mode.w == MODE_WALL_Y {
        world = in.pos_mode.xyz + vec3<f32>(in.pos.x * in.size.x, 0.0, in.pos.y * in.size.y);
    } else {
        world = vec3<f32>(in.pos_mode.xy + in.pos.xy * in.size.xy, in.pos_mode.z);
    }

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(world, 1.0);
    out.world = world.xy;
    out.uv = in.pos.xy * 2.0;
    out.color = in.color;
    out.mode = in.pos_mode.w;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if in.mode == MODE_AREA {
        // Texel of the area (the texture has the forward direction upwards).

        let p = in.world / AREA_EXTENT;
        let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
        let tex = textureSampleLevel(burn_tex, burn_smp, uv, 0.0);

        // Beat Saber: alpha * 1.5, rgb * alpha, clamped by the 8-bit frame.

        let a = tex.a * ALPHA_MULTIPLIER;
        return vec4<f32>(min(tex.rgb * a, vec3<f32>(1.0)), min(a, 1.0));
    }

    // Glow: alpha of the texture SaberBurnMarkCenterSoft (soft disk, full up to 35% of the
    // radius), SQUARE_ALPHA, added to the frame.

    let tex_a = 1.0 - smoothstep(0.35, 0.85, length(in.uv));
    let a = in.color.a * tex_a;
    let a2 = a * clamp(a, 0.0, 1.0);

    return vec4<f32>(in.color.rgb * a2, 0.0);
}
