// Environment pack (env.json + env.bin), written by tools/bs_env_import.
// Coordinates are already converted to rsaber space (x right, y forward, z up).

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::environment::PACK_FILE;

pub const PACK_FORMAT: u32 = 1;
const PACK_BIN_FILE: &str = "env.bin";
const VERTEX_SIZE: usize = 6 * 4; // VertexPosNormal

#[derive(Deserialize)]
pub struct Pack {
    pub format: u32,
    #[serde(default)]
    pub name: String,
    pub colors: PackColors,
    pub vertex_count: u32,
    pub index_count: u32,
    #[serde(default)]
    pub meshes: Vec<PackMesh>,
    #[serde(default)]
    pub renderers: Vec<PackRenderer>,
    #[serde(default)]
    pub tubes: Vec<PackTube>,
    #[serde(default)]
    pub light_switch: Vec<PackLightSwitch>,
    #[serde(default)]
    pub groups: Vec<PackGroup>,
    #[serde(default)]
    pub rings: Vec<PackRingSet>,
    #[serde(default)]
    pub light_groups: Vec<PackLightGroup>,
    #[serde(default)]
    pub anim_nodes: Vec<PackAnimNode>,
    #[serde(default)]
    pub rotation_targets: Vec<PackAnimTarget>,
    #[serde(default)]
    pub translation_targets: Vec<PackAnimTarget>,
    #[serde(default)]
    pub fog: Option<PackFog>,
    #[serde(default)]
    pub sky: Option<PackSky>,
    #[serde(default)]
    pub dir_lights: Vec<PackDirLight>,
    #[serde(default)]
    pub particles: Vec<PackParticles>,
}

// Simple particle system (Beat Saber: e.g. DustPS with the material SimpleParticle): small
// additive billboards with Unity's default particle texture, emitted in a sphere or hemisphere.
#[derive(Deserialize, Clone)]
pub struct PackParticles {
    #[serde(default)]
    pub hemisphere: bool, // Half of the sphere with z >= 0 (shape space).
    pub matrix: [f32; 12], // Shape space (x, y, z) -> world, 3 rows of a 3x4 matrix.
    pub radius: f32,
    #[serde(default = "one")]
    pub thickness: f32, // 1 = whole volume, 0 = surface.
    pub rate: f32, // Particles per second.
    pub max: u32,
    pub life: [f32; 2], // Random between min and max (seconds).
    pub speed: [f32; 2], // Random between min and max (m/s), random direction.
    pub size: [f32; 2], // Random between min and max (m).
    pub color: [f32; 4], // Start color.
    #[serde(default)]
    pub alpha_keys: Vec<[f32; 2]>, // (time, alpha) over the lifetime.
    #[serde(default)]
    pub color_keys: Vec<[f32; 4]>, // (time, r, g, b) over the lifetime.
    #[serde(default = "one4")]
    pub tint: [f32; 4], // Material color.
    #[serde(default = "one")]
    pub alpha_mul: f32,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub square_alpha: bool,
}

// Bloom fog of the environment (Beat Saber: BloomFogEnvironmentParams). Height is world z.
#[derive(Deserialize, Clone, Copy)]
pub struct PackFog {
    pub attenuation: f32,
    #[serde(default)]
    pub offset: f32,
    pub height_start: f32,
    pub height_height: f32,
}

// Sky gradient added to the bloom fog (Beat Saber: BloomPrePassBackgroundColorsGradient),
// t = 0 below, 0.5 at the horizon, 1 above.
#[derive(Deserialize)]
pub struct PackSky {
    pub elements: Vec<PackSkyElement>,
    #[serde(default = "one4")]
    pub tint: [f32; 4], // sRGB
    #[serde(default)]
    pub scheme: Vec<(usize, i32, f32)>, // (element, environment color: 0 env0, 1 env1, 2 env0 boost, 3 env1 boost, intensity)
    #[serde(default)]
    pub tint_light: Option<PackLightMix>,
}

#[derive(Deserialize)]
pub struct PackSkyElement {
    pub color: [f32; 4], // sRGB
    pub t: f32,
    #[serde(default = "one")]
    pub exp: f32,
}

// Color mixed from several lights (Beat Saber: RuntimeLightWithIds).
#[derive(Deserialize)]
pub struct PackLightMix {
    #[serde(default)]
    pub ids: Vec<(i32, f32)>, // (light id, intensity)
    #[serde(default)]
    pub mix: i32, // 0: max, 1: add
    #[serde(default = "yes")]
    pub mul_alpha: bool,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "one")]
    pub max_intensity: f32,
    pub grayscale: Option<f32>,
}

// Beat Saber's directional light (see LightManager): lights the environment surfaces.
#[derive(Deserialize)]
pub struct PackDirLight {
    pub pos: [f32; 3],
    pub dir: [f32; 3], // Towards the light
    pub radius: f32,
    pub intensity: f32,
    #[serde(default)]
    pub color: [f32; 4], // sRGB, if not colored by lights
    pub lights: Option<PackLightMix>,
}

// Surface shading (Beat Saber: Custom/SimpleLit).
#[derive(Deserialize, Clone)]
pub struct PackMat {
    pub color: [f32; 3], // sRGB
    #[serde(default)]
    pub nominal: [f32; 3], // sRGB, ambient light
    #[serde(default = "one")]
    pub ambient_mul: f32,
    #[serde(default)]
    pub ambient_min: f32,
    #[serde(default)]
    pub diffuse: bool,
    #[serde(default)]
    pub specular: bool,
    #[serde(default = "half")]
    pub smoothness: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default = "one")]
    pub specular_intensity: f32,
    #[serde(default)]
    pub reflection: f32, // Intensity of the (baked) reflections of the lights
    #[serde(default)]
    pub fog: bool,
    #[serde(default)]
    pub height_fog: bool,
    #[serde(default)]
    pub fog_start: f32,
    #[serde(default = "one")]
    pub fog_scale: f32,
    #[serde(default = "one")]
    pub fog_height_scale: f32,
    #[serde(default)]
    pub fog_height_offset: f32,
    #[serde(default)]
    pub color_light: Option<(i32, f32)>, // The color is set by a light: (light id, intensity)
}

// Light group of the newer lighting system ("v3 lights"): element i has light id
// start_light_id + i. The counts are the group sizes for the event box filters.
#[derive(Deserialize)]
pub struct PackLightGroup {
    pub id: i32,
    pub start_light_id: i32,
    pub count: i32,
    #[serde(default)]
    pub color_count: i32,
    #[serde(default)]
    pub rotation_counts: [i32; 3],
    #[serde(default)]
    pub translation_counts: [i32; 3],
    #[serde(default)]
    pub color: bool,
}

// Transform animated by light groups: world = parent * pre * local, where Beat Saber
// replaces the local rotation (rotation targets) or local position (translation targets).
#[derive(Deserialize)]
pub struct PackAnimNode {
    #[serde(default = "no_group")]
    pub parent: i32,
    pub pre_pos: [f32; 3],
    pub pre_rot: [f32; 4],
    pub pre_scale: [f32; 3],
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Deserialize)]
pub struct PackAnimTarget {
    pub group: i32,
    pub element: i32,
    pub axis: i32, // Unity axis: 0 = x, 1 = y, 2 = z
    pub node: u32,
    #[serde(default)]
    pub mirror: bool,
    #[serde(default)]
    pub limits: [f32; 2], // Translation
    #[serde(default)]
    pub dist_limits: [f32; 2],
}

// Track lane rings (Beat Saber: TrackLaneRingsManager): ring prefab, spacing and the
// rotation (spin) and position (zoom) effects. Ring elements are relative to the ring.
// Ring i: base_pos + base_rot * (0, z, 0), rotated around the local y axis (Unity z),
// z starts at offset_z + i * init_step.
#[derive(Deserialize)]
pub struct PackRingSet {
    pub count: u32,
    pub base_pos: [f32; 3],
    pub base_rot: [f32; 4], // x, y, z, w
    pub offset_z: f32,
    pub init_step: f32,
    #[serde(default)]
    pub meshes: Vec<PackRingMesh>,
    #[serde(default)]
    pub tubes: Vec<PackTube>,
    pub startup: Option<PackRingRotation>,
    pub spin: Option<PackRingSpin>,
    pub zoom: Option<PackRingZoom>,
}

#[derive(Deserialize)]
pub struct PackRingMesh {
    pub mesh: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 4], // x, y, z, w
    pub scale: [f32; 3],
    pub color: [f32; 3], // sRGB
    #[serde(default)]
    pub lights: Vec<(i32, f32)>,
    #[serde(default)]
    pub mat: Option<PackMat>,
}

#[derive(Deserialize)]
pub struct PackRingRotation {
    pub angle: f32,
    pub step: f32,
    pub propagation: i32,
    pub flexy: f32,
}

#[derive(Deserialize)]
pub struct PackRingSpin {
    pub event: i32,
    pub rotation: f32,
    pub step: f32,
    pub step_type: i32,
    pub propagation: i32,
    pub flexy: f32,
}

#[derive(Deserialize)]
pub struct PackRingZoom {
    pub event: i32,
    pub min_step: f32,
    pub max_step: f32,
    pub speed: f32,
}

// sRGB colors of the default color scheme of the environment.
#[derive(Deserialize, Clone)]
pub struct PackColors {
    pub saber_a: [f32; 3],
    pub saber_b: [f32; 3],
    pub obstacle: [f32; 3],
    pub env0: [f32; 3],
    pub env1: [f32; 3],
    pub envw: [f32; 3],
    pub env0_boost: [f32; 3],
    pub env1_boost: [f32; 3],
    pub envw_boost: [f32; 3],
    #[serde(default)]
    pub supports_boost: bool,
}

#[derive(Deserialize)]
pub struct PackMesh {
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
}

#[derive(Deserialize)]
pub struct PackRenderer {
    pub mesh: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 4], // x, y, z, w
    pub scale: [f32; 3],
    pub color: [f32; 3], // sRGB
    #[serde(default)]
    pub lights: Vec<(i32, f32)>, // (light id, weight): approximation of the baked lighting
    #[serde(default = "no_group")]
    pub group: i32,
    #[serde(default = "no_group")]
    pub anim: i32, // Animated node, the transform is relative to it.
    pub emissive: Option<(i32, f32)>, // (light id, intensity): glows in the color of the light.
    #[serde(default)]
    pub mat: Option<PackMat>,
}

// Light tube along local +z, starting at pos.
#[derive(Deserialize)]
pub struct PackTube {
    pub light_id: i32,
    pub pos: [f32; 3],
    pub rot: [f32; 4], // x, y, z, w
    pub length: f32,
    pub width: f32,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "one")]
    pub bloom: f32,
    #[serde(default)]
    pub thin: bool,
    #[serde(default)]
    pub white: f32,
    #[serde(default = "no_group")]
    pub group: i32,
    #[serde(default = "no_group")]
    pub anim: i32, // Animated node, the transform is relative to it.
    #[serde(default)]
    pub prepass: Option<PackPrepass>,
}

// Line of a light tube in the bloom pre-pass (Beat Saber: TubeBloomPrePassLight).
#[derive(Deserialize, Clone, Copy)]
pub struct PackPrepass {
    #[serde(default = "one")]
    pub width_mul: f32,
    #[serde(default = "one")]
    pub start_width: f32,
    #[serde(default = "one")]
    pub end_width: f32,
    #[serde(default = "one")]
    pub start_alpha: f32,
    #[serde(default = "one")]
    pub end_alpha: f32,
    #[serde(default)]
    pub max: bool, // Max blending instead of additive
    pub alpha_range: Option<[f32; 2]>,
}

#[derive(Deserialize, Clone)]
pub struct PackColorRef {
    pub base: Option<String>, // env0, env1, envw, env0_boost, ...
    pub color: Option<[f32; 3]>, // Fixed sRGB color, if base is not set.
    #[serde(default = "one4")]
    pub mul: [f32; 4],
}

// Light switch event effect: maps an event type to a light id.
#[derive(Deserialize)]
pub struct PackLightSwitch {
    pub event: i32,
    pub light_id: i32,
    #[serde(default)]
    pub off_intensity: f32,
    #[serde(default)]
    pub on_start: bool,
    pub color0: Option<PackColorRef>,
    pub color1: Option<PackColorRef>,
    pub highlight0: Option<PackColorRef>,
    pub highlight1: Option<PackColorRef>,
    pub color0_boost: Option<PackColorRef>,
    pub color1_boost: Option<PackColorRef>,
    pub highlight0_boost: Option<PackColorRef>,
    pub highlight1_boost: Option<PackColorRef>,
}

// Effects which move parts of the environment.
#[derive(Deserialize)]
#[serde(tag = "kind")]
pub enum PackGroup {
    #[serde(rename = "car_jump")]
    CarJump {
        event: i32,
        #[serde(default)]
        values: Vec<i32>,
        #[serde(default)]
        randomness: f32,
        #[serde(default)]
        min_delay: f32,
    },
    #[serde(rename = "sin_move")]
    SinMove {
        event: i32,
        start: [f32; 3],
        end: [f32; 3],
        #[serde(default)]
        start_value_offset: f32,
    },
    // Rotating lasers (Beat Saber: LightPairRotationEventEffect, LightRotationEventEffect).
    #[serde(rename = "rotate")]
    Rotate {
        event: i32,
        #[serde(default)]
        side: String, // "l", "r" (pair) or "" (single)
        #[serde(default = "no_group")]
        pair: i32,
        pivot: [f32; 3],
        axis: [f32; 3],
        #[serde(default)]
        start_angle: f32, // [deg]
        #[serde(default = "one")]
        speed_mul: f32,
        #[serde(default = "no_group")]
        switch_event: i32,
        #[serde(default)]
        z_offset: f32, // [deg]
    },
    #[serde(other)]
    Other,
}

fn no_group() -> i32 {
    -1
}

fn one() -> f32 {
    1.0
}

fn half() -> f32 {
    0.5
}

fn yes() -> bool {
    true
}

fn one4() -> [f32; 4] {
    [1.0; 4]
}

pub struct PackData {
    pub pack: Pack,
    pub vertex_data: Vec<u8>,
    pub index_data: Vec<u8>,
}

pub fn load_pack(dir: &Path) -> Result<PackData, String> {
    let buf = fs::read_to_string(dir.join(PACK_FILE)).map_err(|e| format!("Unable to read environment: {}", e))?;
    let pack: Pack = serde_json::from_str(&buf).map_err(|e| format!("Invalid environment: {}", e))?;

    if pack.format != PACK_FORMAT {
        return Err(format!("Unsupported environment format {}, please import it again", pack.format));
    }

    let bin = fs::read(dir.join(PACK_BIN_FILE)).map_err(|e| format!("Unable to read environment data: {}", e))?;

    let vertex_size = pack.vertex_count as usize * VERTEX_SIZE;
    let index_size = pack.index_count as usize * 2;
    if bin.len() < vertex_size + index_size {
        return Err("Environment data is truncated".to_string());
    }

    let vertex_data = bin[..vertex_size].to_vec();
    let index_data = bin[vertex_size..vertex_size + index_size].to_vec();

    // Validate meshes, so invalid data can't reach the GPU.

    for mesh in &pack.meshes {
        let vertex_end = mesh.vertex_start as u64 + mesh.vertex_count as u64;
        let index_end = mesh.index_start as u64 + mesh.index_count as u64;

        if mesh.index_count == 0 || mesh.vertex_count == 0 || vertex_end > pack.vertex_count as u64 || index_end > pack.index_count as u64 {
            return Err("Environment mesh is out of range".to_string());
        }

        let indexes = &index_data[mesh.index_start as usize * 2..index_end as usize * 2];
        if indexes.chunks_exact(2).any(|index| u16::from_le_bytes([index[0], index[1]]) as u32 >= mesh.vertex_count) {
            return Err("Environment mesh index is out of range".to_string());
        }
    }

    for renderer in &pack.renderers {
        if renderer.mesh as usize >= pack.meshes.len() {
            return Err("Environment renderer refers to unknown mesh".to_string());
        }
    }

    let anim_len = pack.anim_nodes.len();
    for (index, node) in pack.anim_nodes.iter().enumerate() {
        if node.parent >= index as i32 {
            return Err("Environment animated nodes are invalid".to_string());
        }
    }
    if pack.renderers.iter().any(|renderer| renderer.anim >= anim_len as i32) || pack.tubes.iter().any(|tube| tube.anim >= anim_len as i32)
        || pack.rotation_targets.iter().chain(pack.translation_targets.iter()).any(|target| target.node as usize >= anim_len || !(0..3).contains(&target.axis)) {
        return Err("Environment refers to unknown animated node".to_string());
    }

    for ring_set in &pack.rings {
        if ring_set.count > 256 || ring_set.meshes.iter().any(|mesh| mesh.mesh as usize >= pack.meshes.len()) {
            return Err("Environment rings are invalid".to_string());
        }
    }

    Ok(PackData {
        pack,
        vertex_data,
        index_data,
    })
}
