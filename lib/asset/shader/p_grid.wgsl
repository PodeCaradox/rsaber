// Grid shader

#COMMON#

// Input

#UNI#

// Dirt of the menu floor (Beat Saber: MenuFloor _DirtTex, linear R8, repeated).
@group(1) @binding(0) var dirt_smp: sampler;
@group(1) @binding(1) var dirt_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(11) color: vec3<f32>,
    @location(12) div: vec2<u32>,
    @location(13) model_scale: vec3<f32>,
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>,
    @location(10) light: vec4<f32>,
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) div_pos: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) world_pos: vec3<f32>,
    @location(3) @interpolate(flat) menu: u32,
    @location(4) @interpolate(flat) light: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let pos = in.pos;

    let world_pos = apply_all(pos, in.model_scale, in.model_rot, in.model_pos);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4(world_pos, 1);
    out.div_pos = (pos.xy + 0.5) * vec2<f32>(in.div);
    out.color = in.color;
    out.world_pos = world_pos;
    out.menu = select(0u, 1u, in.div.x == 0u && in.div.y == 0u);
    out.light = in.light.xyz;

    return out;
}

// Floor of Beat Saber's menu (BasicMenuGround, material MenuFloor, shader Custom/SimpleLit with
// PRIVATE_POINT_LIGHT, LIGHT_FALLOFF, OCCLUSION, FOG, HEIGHT_FOG), derived from the shader and the
// values of the menu (div = 0, the color is the fog color):
// - diffuse: _Color (0.547) * max(N.L, 0) / d^2 * point light color; point light at
//   _PrivatePointLightPosition (0, 2.35, 4) (Unity: y up, z forward), its color set by
//   MaterialLightWithId (light id 1, _colorMultiplier 5.5) from DefaultMenuLightsPreset (light id 1:
//   MenuEnvLight3 (0.204, 0.333, 0.416), intensity 1), converted to linear by Unity
//   (Color.linear: pow(x, 2.2) for values above 1),
// - occlusion: 1 - _OcclusionIntensity (0.5) + _OcclusionIntensity * dirt (shader: mad/add of
//   _OcclusionIntensity), dirt = red of _DirtTex (Concrete) with _DirtTex_ST tiling 100 on the ground
//   mesh (100 m, uv 0.25..0.75): one repetition per 2 m,
// - fog: MenuFogParams (attenuation 0.01, offset 10, height fog start -1, height 0.75):
//   fog = 1 - smoothstep(height) / (1 + max(d^2 - offset, 0) * attenuation).
const MENU_FLOOR_ALBEDO: f32 = 0.547;
const MENU_LIGHT_POS: vec3<f32> = vec3<f32>(0.0, 4.0, 2.35);
// The color of the point light (MENU_FLOOR_LIGHT in floor.rs with the default menu lights) is an
// instance attribute: the menu lights change after a level (results, see results.rs MenuLights).
const MENU_OCCLUSION_INTENSITY: f32 = 0.5;
const MENU_DIRT_REPEAT: f32 = 2.0; // m
const MENU_FOG_ATTENUATION: f32 = 0.01;
const MENU_FOG_OFFSET: f32 = 10.0;
const MENU_FOG_HEIGHT_START: f32 = -1.0;
const MENU_FOG_HEIGHT: f32 = 0.75;

fn menu_floor(world_pos: vec3<f32>, fog_color: vec3<f32>, dirt: f32, light_color: vec3<f32>) -> vec3<f32> {
    let to_light = MENU_LIGHT_POS - world_pos;
    let d2 = max(dot(to_light, to_light), 1.0e-5);
    let n_dot_l = max(to_light.z / sqrt(d2), 0.0);
    let occlusion = 1.0 - MENU_OCCLUSION_INTENSITY + MENU_OCCLUSION_INTENSITY * dirt;
    let lit = MENU_FLOOR_ALBEDO * n_dot_l / d2 * light_color * occlusion;

    let to_cam = world_pos - uni.cam_pos;
    let dist_fog = 1.0 / (1.0 + max(dot(to_cam, to_cam) - MENU_FOG_OFFSET, 0.0) * MENU_FOG_ATTENUATION);
    let h = clamp((world_pos.z - (MENU_FOG_HEIGHT_START + MENU_FOG_HEIGHT)) / MENU_FOG_HEIGHT, 0.0, 1.0);
    let fog = 1.0 - h * h * (3.0 - 2.0 * h) * dist_fog;

    return mix(lit, fog_color, fog);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Sampled in uniform control flow (the grid of the game binds a 1x1 texture).
    let dirt = textureSample(dirt_tex, dirt_smp, in.world_pos.xy / MENU_DIRT_REPEAT).r;

    if (in.menu == 1u) {
        return vec4(menu_floor(in.world_pos, in.color, dirt, in.light), 1);
    }

    // Compute anti-aliased grid lines. This excellent shader is
    // taken from https://madebyevan.com/shaders/grid/ .

    let div_pos = in.div_pos;

    let grid = abs(fract(div_pos - 0.5) - 0.5) / fwidth(div_pos);
    let line = min(grid.x, grid.y);
    let factor = 1 - min(line, 1);
    let color = factor * in.color;

    return vec4(color, 1);
}
