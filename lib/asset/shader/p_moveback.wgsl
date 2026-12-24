// Wall "move back" in front of the player, like Beat Saber's MoveBackWall (material MoveBackWall,
// Custom/CustomParticles with MAIN_TEXTURE and VERTEX_COLOR): a quad of 6 x 3 m with the repeated
// texture MoveBack (only its alpha, the color is white), premultiplied alpha, no fog. The alpha
// depends on the distance of the head (scene/repo/moveback.rs).

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var wall_smp: sampler;
@group(1) @binding(1) var wall_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // xz: corner (-0.5 .. 0.5)
    // Per-instance
    @location(15) param: vec4<f32>, // alpha, unused
}

// Implementation

const SIZE: vec3<f32> = vec3<f32>(6.0, 1.0, 3.0); // [m]
const POS: vec3<f32> = vec3<f32>(0.0, 1.2, 1.5); // [m]
const TILES: vec2<f32> = vec2<f32>(60.0, 30.0); // Scale of the texture

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) alpha: f32,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(in.pos * SIZE + POS, 1.0);
    out.uv = (in.pos.xz + 0.5) * TILES;
    out.alpha = in.param.x;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let a = textureSample(wall_tex, wall_smp, in.uv).r * in.alpha;

    return vec4<f32>(a, a, a, a);
}
