// Environment pack (env.json + env.bin), written by tools/bs_env_import.
// Coordinates are already converted to rsaber space (x right, y forward, z up).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::environment::PACK_FILE;
use crate::environment::characters::PackCharacters;
use crate::environment::video::PackVideo;
use crate::render::model::{EnvNoise3D, EnvTexture, EnvTextureArray, RgbaTexture, TexData, TexMeshTexture};

pub const PACK_FORMAT: u32 = 1;
const PACK_BIN_FILE: &str = "env.bin";
const VERTEX_SIZE: usize = 6 * 4; // VertexPosNormal
const VERTEX_EXT_SIZE: usize = 4 * 4 + 4; // uv0, uv1, color (RGBA8)

// Beat Saber: EnvironmentSizeData of the environment.
#[derive(Deserialize, Clone, Copy, Debug, Default)]
pub struct PackSize {
    #[serde(default)]
    pub floor_type: u32,
    #[serde(default)]
    pub ceiling_type: u32,
    #[serde(default)]
    pub track_lane_type: u32,
}

impl PackSize {
    // Beat Saber: EnvironmentSceneSetup.InstallBindings sets the global _TrackLaneYPosition to
    // -100 for track lane type 0 and 0 for type 1. The arc shader squeezes the arc heights into
    // the space above the track lane (_Width .. 3 m), when it is not negative.
    pub fn squeeze_arc_heights(&self) -> bool {
        self.track_lane_type == 1
    }
}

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
    pub anim_clips: Vec<PackAnimClip>, // Legacy Animation clips of animated nodes.
    #[serde(default)]
    pub characters: Option<PackCharacters>, // BTS
    #[serde(default)]
    pub video: Option<PackVideo>, // Pyro
    #[serde(default)]
    pub rotation_targets: Vec<PackAnimTarget>,
    #[serde(default)]
    pub translation_targets: Vec<PackAnimTarget>,
    #[serde(default)]
    pub spectrogram_targets: Vec<PackSpectroTarget>,
    #[serde(default)]
    pub fx_targets: Vec<PackFxTarget>,
    #[serde(default)]
    pub material_light_mixes: Vec<PackMaterialLightMix>, // MaterialLightWithIds (emission color)
    #[serde(default)]
    pub spectro_animators: Vec<PackSpectroAnimator>, // SpectrogramRowPropertyAnimator
    #[serde(default)]
    pub sdf_points: Vec<PackSdfPoint>,
    #[serde(default)]
    pub fog: Option<PackFog>,
    #[serde(default)]
    pub size: Option<PackSize>, // EnvironmentInfoSO._environmentSizeData (older packs: none)
    #[serde(default)]
    pub sky: Option<PackSky>,
    #[serde(default)]
    pub dir_lights: Vec<PackDirLight>,
    #[serde(default)]
    pub particles: Vec<PackParticles>,
    #[serde(default)]
    pub tex_particles: Vec<PackTexParticles>,
    #[serde(default)]
    pub unlit_spectrograms: Vec<PackUnlitSpectrogram>,
    #[serde(default)]
    pub vertex_ext: bool, // env.bin has texture coordinates and vertex colors after the indexes.
    #[serde(default)]
    pub baked: Option<PackBaked>,
    #[serde(default)]
    pub textures: Option<String>, // Texture array of the surfaces ("RTX3", see the importer).
    #[serde(default)]
    pub noise3d: Option<String>, // 3D noise texture of the emission ("RTX4", see the importer).
    #[serde(default)]
    pub glow_texture: Option<String>, // Textures of the baked glows of the tubes, stacked in v ("RTX1").
    #[serde(default)]
    pub glow_texture_count: u32,
    #[serde(default)]
    pub rect_glows: Vec<PackRectGlow>, // Glowing rectangles of the player platform (RectangleFakeGlow).
    #[serde(default)]
    pub sprite_lights: Vec<PackSpriteLight>, // Sprites of the player platform with a light (SpriteLightWithId), the sprites of the menu logo.
    #[serde(default)]
    pub flicker: Option<PackFlicker>, // The flickering E of the menu logo (FlickeringNeonSign).
    #[serde(default)]
    pub event_switches: Vec<PackEventSwitch>, // Objects switched by events (see evswitch.rs).
    #[serde(default)]
    pub lookup: Option<PackLookup>, // Cubes moved by a 3D texture (see lookup.rs).
    #[serde(default)]
    pub colliders: Vec<PackCollider>, // Hit by the lasers with collisions (see collision.rs).
    #[serde(default)]
    pub reflections: Vec<PackReflection>, // Lasers reflected by colliders.
    #[serde(default)]
    pub song_audio: Option<PackSongAudio>, // EnvironmentStartEndSongAudioEffect (see songaudio.rs).
    #[serde(default)]
    pub fake_mirror: Option<PackFakeMirror>, // FakeMirrorObjectsInstaller (mirror setting "low").
    #[serde(default)]
    pub fires: Vec<PackFire>, // BurstFireEffect, ContinuousFireEffect (see fire.rs).
    #[serde(default)]
    pub fire_mats: Vec<PackFireMat>,
    #[serde(default)]
    pub lightning_tex: Option<PackLightningTex>, // Texture of PackRenderer::lightning.
    #[serde(default)]
    pub texmesh_tex: Option<String>, // Texture array of PackRenderer::texmesh ("RTX6", see the importer).
    #[serde(default)]
    pub mesh_particles: Vec<PackMeshParticles>, // ParticleSystemEmitEventEffect (see meshparticles.rs).
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PackFireKind {
    Burst,
    Continuous,
}

#[derive(Deserialize)]
pub struct PackFire {
    pub kind: PackFireKind,
    pub group: i32, // Light group and element whose color events start the fire.
    pub element: i32,
    pub renderers: Vec<PackFireRenderer>,
    pub fade_out: f32, // [s]
    #[serde(default)]
    pub fade_in: f32, // [s], continuous only
    #[serde(default)]
    pub sustain: f32, // [s], continuous only
    pub curve: Vec<[f32; 4]>, // Alpha of the flipbook (see animcurve.rs).
    pub bloom_curve: Vec<[f32; 4]>, // Alpha of the light.
    #[serde(default)]
    pub light: Option<PackFireLight>,
    #[serde(default)]
    pub lit: Option<PackFireLit>,
}

#[derive(Deserialize)]
pub struct PackFireRenderer {
    pub mesh: u32,
    pub mat: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub scale: [f32; 3],
    #[serde(default = "minus_one")]
    pub group: i32,
    #[serde(default = "minus_one")]
    pub anim: i32,
}

// The light id that gets the color of the fire (FireEffect._customLightColorContribution).
#[derive(Deserialize)]
pub struct PackFireLight {
    pub id: i32,
    pub color: [f32; 3], // sRGB
}

// Surfaces lit by the fire: emission (_EmissionTexColor) or private point light (PackMat::light2).
#[derive(Deserialize)]
pub struct PackFireLit {
    pub renderers: Vec<u32>,
    pub emission: bool,
    pub color: [f32; 4], // sRGB (HDR)
}

#[derive(Deserialize)]
pub struct PackFireMat {
    pub tex: String,
    pub rows_main: u32, // Rows of the flipbook and of the color gradient above it.
    pub rows_gradient: u32,
    pub cols: f32,
    pub rows: f32,
    pub nonloop: f32,
    pub speed: f32,
    pub alpha_mul: f32,
    pub intensity: f32,
    pub gradient: [f32; 2], // Position, panning speed
    #[serde(default)]
    pub blend: bool,
    #[serde(default)]
    pub vertex_alpha: bool,
    #[serde(default)]
    pub square_alpha: bool,
    #[serde(default)]
    pub billboard_y: bool,
    #[serde(default)]
    pub white_boost: f32,
    #[serde(default)]
    pub time_offset: f32,
    #[serde(default)]
    pub dissolve: Option<[f32; 6]>, // Axis, offset, gradient width, inverted
}

// Objects switched by the classic events of the map (Beat Saber: GameObjectIntSwitchEventEffect,
// GameObjectSwitchEventEffect, MeshRendererSwitchEventEffect), see evswitch.rs.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackEventSwitch {
    Int {
        event: i32,
        #[serde(default)]
        default: i32,
        #[serde(default)]
        ignore_on_fail: bool,
        lists: Vec<PackEventSwitchList>,
    },
    // on: activated with the boost colors, off: deactivated.
    Boost {
        #[serde(default)]
        on: Vec<PackSwitchSet>,
        #[serde(default)]
        off: Vec<PackSwitchSet>,
    },
    // on: enabled with the value 1, off: disabled.
    Renderer {
        event: i32,
        #[serde(default)]
        on: Vec<PackSwitchSet>,
        #[serde(default)]
        off: Vec<PackSwitchSet>,
    },
    // GameObjectKeywordSwitchEffect: items shown when the map enables their special event
    // keyword, the default objects when none is enabled.
    Keyword {
        #[serde(default)]
        default: Vec<PackSwitchSet>,
        #[serde(default)]
        items: Vec<PackKeywordItem>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
pub struct PackKeywordItem {
    pub keyword: String,
    #[serde(default)]
    pub sets: Vec<PackSwitchSet>,
}

#[derive(Deserialize)]
pub struct PackEventSwitchList {
    pub value: i32,
    #[serde(flatten)]
    pub set: PackSwitchSet,
}

#[derive(Deserialize)]
pub struct PackSwitchSet {
    #[serde(default)]
    pub renderers: Vec<u32>,
    #[serde(default)]
    pub tubes: Vec<u32>,
    #[serde(default = "yes")]
    pub active: bool, // State in the scene (before the first event).
}

// Beat Saber: FlickeringNeonSign (menu logo, the E): on for on_delay, off for off_delay (random);
// off: the color of the light and of the sprite black, the sprite with the material
// AfterGeometryNoGlowSprite. When it turns on, each spark particle system emits emit[0]..=emit[1]
// particles.
#[derive(Deserialize, Clone, Debug)]
pub struct PackFlicker {
    pub light_id: i32, // Light of the tube (static light switch)
    pub sprite: usize, // Index in sprite_lights
    pub on_delay: [f32; 2], // [s]
    pub off_delay: [f32; 2], // [s]
    pub emit: [u32; 2],
    #[serde(default)]
    pub sparks: Vec<PackSparks>,
}

// Particle system of sparks emitted from the base of a cone (Beat Saber: ParticleSystem with the
// material Sparkle, stretched billboards).
#[derive(Deserialize, Clone, Debug)]
pub struct PackSparks {
    pub pos: [f32; 3],
    pub dir: [f32; 3], // Axis of the cone
    pub angle: f32, // [deg]
    pub radius: f32, // [m]
    pub life: [f32; 2], // [s]
    pub speed: [f32; 2], // [m/s]
    pub size: f32, // [m]
    pub gravity: f32, // [m/s^2]
    pub color: [f32; 4], // sRGB, used as it is
    #[serde(default)]
    pub alpha_keys: Vec<[f32; 2]>, // Alpha over the lifetime (time, alpha)
    pub velocity_scale: f32,
    pub length_scale: f32,
}

// Blending of a sprite (Custom/CustomParticles).
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SpriteBlend {
    #[default]
    Premul, // One OneMinusSrcAlpha (e.g. NoGlowNoFogSprite)
    Add, // One One (e.g. AfterGeometrySprite of the logo)
}

// Beat Saber: SpriteRenderer with SpriteLightWithId (e.g. the feet icon), see the importer.
#[derive(Deserialize, Clone, Debug)]
pub struct PackSpriteLight {
    pub tex: String, // Alpha texture ("RTX1") in the pack
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub size: [f32; 2], // [m], in the local xz plane (Unity: xy)
    pub pivot: [f32; 2],
    pub color: [f32; 4], // SpriteRenderer.m_Color (sRGB), before the first light event
    #[serde(default)]
    pub light: Option<PackSpriteLightId>, // None: static color (the menu logo)
    #[serde(default)]
    pub blend: SpriteBlend,
    #[serde(default)]
    pub boost: Option<[f32; 2]>, // White boost (_WHITEBOOSTTYPE_ALWAYS): _BaseColorBoost, threshold
    #[serde(default)]
    pub hit: bool, // Hit point of a laser (placed and colored by its collision, see PackCollisionHit)
    #[serde(default = "no_group")]
    pub anim: i32, // Animated node, pos and rot are relative to it (-1: none).
    #[serde(default)]
    pub scheme_color: Option<PackSchemeColor>, // StaticOverridableSpriteColor (no light)
}

// MaterialLightWithIds (RuntimeLightWithIds): a color of the material of renderers from several
// lights, see matlights.rs.
#[derive(Deserialize, Clone, Debug)]
pub struct PackMaterialLightMix {
    pub renderers: Vec<u32>,
    #[serde(default)]
    pub second: bool, // Second color of the material (PackSecondLight) instead of the emission
    // MixedLightsColorSetterRuntimeLightWithIds: factor of the mixed color, then the
    // MaterialPropertyBlockColorSetter can multiply rgb with the alpha.
    #[serde(default = "one")]
    pub multiplier: f32,
    #[serde(default)]
    pub multiply_with_alpha: bool,
    pub lights: Vec<(i32, f32)>, // (light id, _intensity of the entry)
    pub intensity: f32,
    pub max_intensity: f32,
    pub multiply_color_by_alpha: bool,
    pub mix_type: i32, // 0: max, 1: add
    #[serde(default)]
    pub set_alpha_only: bool,
    #[serde(default)]
    pub alpha_into_color: bool,
    #[serde(default)]
    pub set_color_only: bool,
    #[serde(default = "white")]
    pub base: [f32; 4], // Color of the property in the material (sRGB)
}

fn white() -> [f32; 4] {
    [1.0; 4]
}

// StaticOverridableSpriteColor: the saber color of the color scheme (ColorForType(_colorType)),
// alpha max(a, min_alpha), all times intensity.
#[derive(Deserialize, Clone, Copy, Debug)]
pub struct PackSchemeColor {
    pub color_type: i32,
    pub intensity: f32,
    pub min_alpha: f32,
}

// SpriteLightWithId fields.
#[derive(Deserialize, Clone, Debug)]
pub struct PackSpriteLightId {
    pub id: i32,
    pub intensity: f32,
    pub min_alpha: f32,
    pub multiply_color_by_alpha: i32, // 0: no, 1: before the min. alpha, 2: after it
    pub set_color_only: bool,
    pub set_alpha_only: bool,
    pub hide_if_alpha_out_of_range: bool,
    pub hide_alpha_range: [f32; 2],
}

// Beat Saber: RectangleFakeGlow (with RectangleFakeGlowLightWithId), see the importer.
#[derive(Deserialize, Clone, Debug)]
pub struct PackRectGlow {
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub half_size: [f32; 2], // in the local xz plane (Unity: xy)
    pub half_edge: f32,
    pub color: [f32; 4], // _color (sRGB)
    #[serde(default)]
    pub light: Option<(i32, f32, f32)>, // light id, _minAlpha, _alphaMul
}

// Dirt texture of a surface (Beat Saber: OCCLUSION of Custom/SimpleLit, ENABLE_DIRT of
// Custom/Mirror): the color is multiplied by 1 + intensity * (dirt - 1).
#[derive(Deserialize, Clone, Copy)]
pub struct PackDirt {
    pub tex: u32, // Layer of the texture array
    pub st: [f32; 4], // Scale, offset of the texture coordinates (uv0)
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub uv1: bool, // The second texture coordinates (Beat Saber: _SECONDARY_UVS_IMPORT).
}

// Detail texture of the occlusion (Beat Saber: OCCLUSION_DETAIL): the color is multiplied by
// 1 + intensity * (detail - 1).
#[derive(Deserialize, Clone)]
pub struct PackDetail {
    pub tex: u32, // Layer of the texture array
    pub st: [f32; 4], // Scale, offset of the texture coordinates (uv0)
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub before_emission: bool, // OCCLUSION_BEFORE_EMISSION: the emission is not multiplied.
    #[serde(default)]
    pub additive: bool, // The texture coordinates have the additive offset of the renderer.
}

// Texture with metallic (r), emission (g), occlusion (b) and smoothness (a) of a surface, whose
// reflection is colored by the vertex color (Beat Saber: DaftPunk's helmets, _METALLIC_TEXTURE_MPM_R,
// ...), see pn_envlit.wgsl. The texture coordinates, the brightness and the color of the emission
// are those of the emission of the material.
#[derive(Deserialize, Clone)]
pub struct PackMpm {
    pub tex: u32, // Layer of the texture array
    #[serde(default)]
    pub grayscale: f32, // _ReflectionProbeGrayscale
    #[serde(default)]
    pub white_offset: f32,
    #[serde(default)]
    pub colored_metal: f32, // _ColoredMetalMultiplier
    #[serde(default = "one")]
    pub occlusion: f32,
    #[serde(default)]
    pub threshold_angle: f32, // ENABLE_EMISSION_ANGLE_DISAPPEAR
    // ENABLE_RIM_DIM: scale, offset, darkening, smoothness, camera distance offset, scale.
    #[serde(default)]
    pub rim: Option<[f32; 6]>,
}

// Dissolve along an axis through the origin of the renderer (Beat Saber: DISSOLVE_PROGRESS,
// _DISSOLVE_SPACE_WORLD_CENTERED), the progress can be set by float FX events.
#[derive(Deserialize, Clone)]
pub struct PackDissolve {
    pub axis: [f32; 3], // World space
    #[serde(default)]
    pub progress: f32, // -1..1
    pub range: [f32; 2], // _DissolveStartValue, _DissolveEndValue
    pub falloff: f32, // _CutColorFalloff
    pub color: [f32; 4], // sRGB, alpha (DISSOLVE_COLOR)
    #[serde(default = "one")]
    pub intensity: f32,
}

// Second color of a surface besides the emission (Beat Saber: PRIVATE_POINT_LIGHT or
// _RIMLIGHT_LERP), see pn_envlit.wgsl.
#[derive(Deserialize, Clone)]
pub struct PackSecondLight {
    pub kind: u32, // ENVLIT_LIGHT2_*
    #[serde(default)]
    pub pos: [f32; 3], // Point light: world or object space
    #[serde(default)]
    pub edge: f32, // Rim light: _RimLightEdgeStart
    #[serde(default = "one")]
    pub intensity: f32,
    pub color: [f32; 4], // Linear, alpha (only used by the rim light)
    // Color set by a light, see PackEmission.
    #[serde(default)]
    pub light: Option<PackLightColor>,
}

impl PackMat {
    // Offset of the secondary texture coordinates (Beat Saber: _AdditiveUVOffset with
    // _SECONDARY_UVS_ADDITIVE_OFFSET), added to uv0 before the scale of the texture. The textures
    // repeat, so only the fraction is kept (more precise with large offsets).
    pub fn add_uv_offset(&mut self, offset: [f32; 2]) {
        let add = |st: &mut [f32; 4]| {
            st[2] = (st[2] + offset[0] * st[0]).rem_euclid(1.0);
            st[3] = (st[3] + offset[1] * st[1]).rem_euclid(1.0);
        };

        if let Some(detail) = &mut self.detail && detail.additive {
            add(&mut detail.st);
        }
        if let Some(emission) = &mut self.emission && emission.additive {
            add(&mut emission.st);
        }
    }
}

// Emission of a surface (Beat Saber: Custom/SimpleLit with _EMISSIONTEXTURE_SIMPLE or
// _VERTEXMODE_EMISSION): the emission (2 channels) of the source, distorted, masked and times the
// brightness gives the color (or the coordinate in a gradient texture).
pub type PackLightColor = (i32, f32, f32, i32, f32, bool, bool);

#[derive(Deserialize, Clone)]
pub struct PackEmission {
    pub mode: u32, // Source, 1: emission texture, 2: vertex color, 3: 3D noise (SDF)
    #[serde(default)]
    pub tex: u32, // Emission texture: layer of the texture array
    #[serde(default = "lightmap_st")]
    pub st: [f32; 4], // Emission texture: scale, offset of the texture coordinates
    #[serde(default)]
    pub speed: [f32; 2], // Emission texture: panning (texture coordinates per 20 s)
    #[serde(default = "one2")]
    pub uv_mul: [f32; 2], // Multiplier of the texture coordinates (uv0)
    #[serde(default = "one")]
    pub brightness: f32,
    #[serde(default)]
    pub threshold: f32, // Vertex color
    #[serde(default = "one")]
    pub strength: f32, // Vertex color
    pub color: [f32; 4], // Gamma, alpha
    #[serde(default)]
    pub fog_suppression: f32,
    // 3D noise: noise(world position (Unity's axes) * scale + offset + panning * time) * intensity.
    #[serde(default = "one")]
    pub noise_scale: f32,
    #[serde(default)]
    pub noise_offset: [f32; 3],
    #[serde(default)]
    pub noise_panning: [f32; 3],
    #[serde(default = "one")]
    pub noise_intensity: f32,
    // 3D noise: intensity of the positive and negative SDF points (see PackSdfPoint).
    #[serde(default)]
    pub sdf: [f32; 2],
    #[serde(default)]
    pub distortion: Option<PackDistortion>, // Of the emission texture coordinates
    #[serde(default)]
    pub mask: Option<PackMask>,
    #[serde(default)]
    pub mask2: Option<PackMask>,
    #[serde(default)]
    pub gradient: Option<PackGradient>, // None: the color
    // Time (s): the time of the song + offset or only the offset (frozen).
    #[serde(default)]
    pub time_freeze: bool,
    #[serde(default)]
    pub time_offset: f32,
    // Emission texture: flipbook without blending (columns, rows, cells per second, cells only
    // shown once), each cell has 4 frames in its channels.
    #[serde(default)]
    pub flipbook: Option<[f32; 4]>,
    // Flipbook: also emission of the vertex color (threshold, strength, alpha / alpha of color).
    #[serde(default)]
    pub vertex: Option<[f32; 3]>,
    #[serde(default)]
    pub uv1: bool, // Emission texture: the second texture coordinates (_SECONDARY_UVS_IMPORT).
    #[serde(default)]
    pub additive: bool, // Emission texture: the coordinates have the additive offset of the renderer.
    // Color set by a light: light id, alpha multiplier, minimum alpha, rgb mode (0: color,
    // 1: * light alpha, 2: * alpha), rgb multiplier, saturate alpha, rgb * alpha (setter).
    #[serde(default)]
    pub light: Option<PackLightColor>,
}

// Distortion of the emission texture coordinates: uv + 2 * strength / 10 * axes * texture - 1.
#[derive(Deserialize, Clone)]
pub struct PackDistortion {
    pub tex: u32, // Layer of the texture array
    #[serde(default = "lightmap_st")]
    pub st: [f32; 4],
    #[serde(default)]
    pub panning: [f32; 2], // Texture coordinates per 10 s
    #[serde(default)]
    pub strength: f32,
    #[serde(default = "one2")]
    pub axes: [f32; 2],
}

// Emission mask: emission * lerp(1, mask, intensity) or emission + mask * intensity (add).
#[derive(Deserialize, Clone)]
pub struct PackMask {
    pub tex: u32, // Layer of the texture array
    #[serde(default = "lightmap_st")]
    pub st: [f32; 4],
    #[serde(default)]
    pub speed: [f32; 2], // Texture coordinates per 20 s
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub add: bool,
    #[serde(default)]
    pub uv1: bool, // The second texture coordinates (Beat Saber: _SECONDARY_UVS_IMPORT).
}

// Color of the emission from a gradient texture: saturate(emission * gradient(emission 2,
// fract(position + speed * time / 20))) * intensity.
#[derive(Deserialize, Clone)]
pub struct PackGradient {
    pub tex: u32, // Layer of the texture array
    #[serde(default = "lightmap_st")]
    pub st: [f32; 4],
    #[serde(default = "half")]
    pub pos: f32,
    #[serde(default)]
    pub speed: f32,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub alpha: bool, // The emission is the alpha of the gradient.
}

impl PackEmission {
    // Layers of the texture array used.
    fn layers(&self) -> impl Iterator<Item = u32> {
        let tex = (self.mode == 1).then_some(self.tex);
        tex.into_iter()
            .chain(self.distortion.as_ref().map(|d| d.tex))
            .chain(self.mask.as_ref().map(|m| m.tex))
            .chain(self.mask2.as_ref().map(|m| m.tex))
            .chain(self.gradient.as_ref().map(|g| g.tex))
    }
}

// Baked lighting (Beat Saber: BakedLightDataLoader, BakedReflectionProbe): the color channels of
// 2 lightmaps and 2 reflection probe cube maps are the light of up to 6 bake ids, whose colors
// come from the lights of the light show (LightmapLightWithIds per bake id or
// LightmapLightsWithIds for all bake ids).
#[derive(Deserialize)]
pub struct PackBaked {
    #[serde(default)]
    pub bake_lights: Vec<PackBakeLight>,
    #[serde(default)]
    pub bake_light_sets: Vec<PackBakeLightSet>,
    #[serde(default)]
    pub lightmaps: Vec<String>, // Texture files (empty: none).
    #[serde(default)]
    pub probe: Option<PackProbe>,
}

#[derive(Deserialize, Clone)]
pub struct PackBakeLight {
    pub bake_id: i32, // 1..6
    #[serde(default)]
    pub mix: i32, // 0: maximum, 1: sum
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "one")]
    pub probe_intensity: f32,
    #[serde(default)]
    pub lights: Vec<(i32, f32, f32)>, // (light id, intensity, probe highlights intensity)
}

// Lights of all bake ids (Beat Saber: LightmapLightsWithIds), the intensity is limited by the
// total of the weighted lights.
#[derive(Deserialize, Clone)]
pub struct PackBakeLightSet {
    #[serde(default = "one")]
    pub max_total: f32,
    #[serde(default)]
    pub lights: Vec<(i32, i32, f32, f32)>, // (light id, bake id, intensity, weight)
}

#[derive(Deserialize, Clone)]
pub struct PackProbe {
    pub cubemaps: Vec<String>, // Texture files (empty: none).
    pub pos: [f32; 3],
    pub min: [f32; 3],
    pub max: [f32; 3],
}

// Texture file of the baked lighting ("RTX2", see the importer): RGB8 (sRGB) with all mip
// levels, cube maps face by face (Unity's order: +x, -x, +y, -y, +z, -z in Unity's axes).
fn load_tex_rgb(path: &Path, faces: u32) -> Option<EnvTexture> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 24 || &bin[0..4] != b"RTX2" {
        return None;
    }

    let get = |offset: usize| u32::from_le_bytes([bin[offset], bin[offset + 1], bin[offset + 2], bin[offset + 3]]);
    let (width, height, mip_count, file_faces, skipped_mips) = (get(4), get(8), get(12), get(16), get(20));
    if file_faces != faces || !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || mip_count == 0 || mip_count > 32 - width.max(height).leading_zeros() || skipped_mips > 16 {
        return None;
    }

    let face_len: usize = (0..mip_count).map(|mip| (width >> mip).max(1) as usize * (height >> mip).max(1) as usize * 3).sum();
    let data = bin[24..].to_vec();
    (data.len() == face_len * faces as usize).then_some(EnvTexture {
        width,
        height,
        mip_count,
        skipped_mips,
        data,
    })
}

// Simple particle system (Beat Saber: e.g. DustPS with the material SimpleParticle): small
// additive billboards with Unity's default particle texture, emitted in a sphere or hemisphere.
#[derive(Deserialize, Clone)]
pub struct PackParticles {
    #[serde(default)]
    pub follow_camera: bool, // MoveAndRotateWithMainCamera: the emitter moves with the head.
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

// Particle system with textured quads driven by a light or by events (Beat Saber:
// ParticleSystemLightWithId, ParticleSystemEventEffect), see TexParticleSystem.
#[derive(Deserialize, Clone)]
pub struct PackTexParticles {
    pub shape: String, // sphere, hemisphere, box (unit cube), rect (unit square, local z 0)
    pub matrix: [f32; 12], // Shape space (x, y, z) -> world, 3 rows of a 3x4 matrix.
    pub axes: [f32; 9], // Local space of the system -> world (rotation), 3 rows.
    #[serde(default = "one")]
    pub radius: f32,
    #[serde(default = "one")]
    pub thickness: f32,
    #[serde(default)]
    pub random_dir: f32, // ShapeModule.randomDirectionAmount
    pub rate: f32,
    pub max: u32,
    pub duration: f32,
    #[serde(default)]
    pub prewarm: bool,
    pub life: [f32; 2],
    pub speed: [f32; 2],
    pub size: [f32; 2],
    #[serde(default)]
    pub roll: [f32; 2], // Start rotation (radians) of billboards.
    pub color: [f32; 4], // Start color (linear rgb, alpha).
    #[serde(default)]
    pub alpha_keys: Vec<[f32; 2]>,
    #[serde(default)]
    pub color_keys: Vec<[f32; 4]>,
    #[serde(default = "one4")]
    pub tint: [f32; 4],
    #[serde(default = "one")]
    pub alpha_mul: f32,
    pub tex: String,
    pub quad: [f32; 2], // Size of the quad (local x, z) at the start size 1.
    pub align: String, // local: rotation of the system (rot), view: facing the eye
    pub rot: [f32; 4],
    #[serde(default)]
    pub boost: [f32; 2], // _BaseColorBoost, threshold
    #[serde(default)]
    pub velocity: Option<[[f32; 3]; 2]>, // Velocity over the lifetime: random constant between min and max per axis.
    #[serde(default)]
    pub velocity_world: bool,
    #[serde(default)]
    pub tiles: Option<[u32; 2]>, // Texture sheet (x, y)
    #[serde(default)]
    pub frame: [f32; 2], // Random constant frame (0..1 over the whole sheet)
    pub driver: PackParticleDriver,
    #[serde(default)]
    pub max_size: f32, // ParticleSystemRenderer.maxParticleSize (part of the view height, 0: none)
    #[serde(default)]
    pub size_curve: Option<Vec<[f32; 4]>>, // Size over the lifetime (keys: time, value, in, out slope), quad x
    #[serde(default)]
    pub size_curve_y: Option<Vec<[f32; 4]>>, // Size over the lifetime, quad y (z of the quad's local space)
    #[serde(default)]
    pub emit_event: Option<i32>, // ParticleSystemContinuousEventEffect: event type that plays (1) or stops emitting
    #[serde(default)]
    pub dissolve: Option<[f32; 6]>, // DISSOLVE: axis (world), _DissolveOffset, _DissolveGradientWidth, sign
    #[serde(default)]
    pub height_fog: Option<[f32; 4]>, // HEIGHT_FOG (_FOGTYPE_ALPHA): _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset
    #[serde(default)]
    pub emitter: Option<PackEmitter>, // Parent of a birth sub emitter: the particles are emitted at its moving particles.
}

// Particle system whose particles are only emitters of a sub emitter (Unity: SubModule, type Birth):
// they move (start speed in the shape's direction, noise) and the sub system emits at their position.
#[derive(Deserialize, Clone)]
pub struct PackEmitter {
    pub shape: String,
    pub matrix: [f32; 12],
    #[serde(default = "one")]
    pub radius: f32,
    #[serde(default = "one")]
    pub thickness: f32,
    pub rate: f32,
    pub max: u32,
    pub duration: f32,
    #[serde(default)]
    pub prewarm: bool,
    pub life: [f32; 2],
    pub speed: [f32; 2],
    #[serde(default)]
    pub noise: Option<[f32; 4]>, // NoiseModule: strength (min, max), frequency, scroll speed
}

// Spectrogram with Custom/UnlitSpectrogram (Interscope, LinkinPark): an alpha blended bar mask.
// Each quad: [inner edge center (3), along the inner edge (3), inner to outer edge (3), uv.y of
// the outer edge, data index]. A bar covers uv.y <= (value + 0.05) * scale (world, rsaber axes).
#[derive(Deserialize, Clone)]
pub struct PackUnlitSpectrogram {
    pub color: [f32; 4], // _Color: rgb (linear), alpha
    pub scale: f32, // _SpectrogramScale
    pub quads: Vec<[f32; 11]>,
}

#[derive(Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PackParticleDriver {
    // ParticleSystemLightWithId.ColorWasSet: the start color of all particles is the color of the light.
    Light { id: i32, intensity: f32, min_alpha: f32, set_color_only: bool },
    // ParticleSystemLightWithIds (RuntimeLightWithIds.ProcessNewColorData): the colors of several
    // lights, each with its intensity, mixed by max (mix 0) or add (mix 1).
    Lights {
        ids: Vec<(i32, f32)>,
        mix: i32,
        mul_alpha: bool,
        intensity: f32,
        max_intensity: f32,
        min_alpha: f32,
        set_color_only: bool,
    },
    // ParticleSystemEventEffect: colors by the events of a classic light event type.
    Event {
        event: i32,
        on_start: bool,
        color0: Option<PackColorRef>,
        color1: Option<PackColorRef>,
        highlight0: Option<PackColorRef>,
        highlight1: Option<PackColorRef>,
    },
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
    // Baked lighting, see PackBaked.
    #[serde(default)]
    pub lightmap: bool,
    #[serde(default)]
    pub probe: bool,
    #[serde(default, rename = "box")]
    pub box_projection: bool,
    #[serde(default)]
    pub box_size_offset: [f32; 3],
    #[serde(default)]
    pub box_pos_offset: [f32; 3],
    #[serde(default)]
    pub vertex_ms: bool, // Metallic and smoothness are scaled by the vertex color (r, a).
    // Beat Saber material _Cull (Unity CullMode: 0 off, 1 front, 2 back). Older imports: 0.
    #[serde(default)]
    pub cull: u8,
    #[serde(default)]
    pub dirt: Option<PackDirt>,
    #[serde(default)]
    pub detail: Option<PackDetail>,
    #[serde(default)]
    pub light2: Option<PackSecondLight>,
    #[serde(default)]
    pub mpm: Option<PackMpm>,
    #[serde(default)]
    pub dissolve: Option<PackDissolve>,
    #[serde(default)]
    pub emission: Option<PackEmission>,
    // Smoothness reduced where the normal changes fast (Beat Saber: SPECULAR_ANTIFLICKER):
    // distance offset, distance scale, strength.
    #[serde(default)]
    pub antiflicker: Option<[f32; 3]>,
    // Spectrogram (Beat Saber: Custom/Spectrogram), see PackSpectrogram.
    #[serde(default)]
    pub spectrogram: Option<PackSpectrogram>,
}

// Surface moved by the spectrum of the song (Beat Saber: Custom/Spectrogram): the vertices move
// by -(1 - value) * peak * uv.y (model space), the value is entry uv.x * 63 of the spectrogram
// (index -1, Spectrogram), entry index (SpectrogramRow) or 0 (index -2: not driven).
#[derive(Deserialize, Clone)]
pub struct PackSpectrogram {
    pub peak: [f32; 3],
    #[serde(default = "yes")]
    pub falloff: bool, // LIGHT_FALLOFF of the lights
    #[serde(default = "minus_one")]
    pub index: i32,
    // Displacement along the vertex normal (SimpleLit with _VERTEXMODE_DISPLACEMENT, value
    // scaled by vertex color b), shaded as usual. Otherwise the Custom/Spectrogram bars.
    // Index -3: without a spectrogram (the value is 1), the displacement is
    // _DisplacementStrength * _DisplacementAxisMultiplier.
    #[serde(default)]
    pub displace: bool,
    // _DisplacementStrength (displacement: peak is the axis multiplier); set at runtime by a
    // SpectrogramRowPropertyAnimator. Older packs: 1 (the strength is in the peak).
    #[serde(default = "one")]
    pub strength: f32,
    // DISPLACEMENT_SPATIAL with DISPLACEMENT_BIDIRECTIONAL (e.g. Lattice's cubes, disassembled):
    // vertex += (vertex color rgb * 2 - 1) * _DisplacementAxisMultiplier * _DisplacementStrength
    // (object space), without the normal and the spectrogram.
    #[serde(default)]
    pub spatial: bool,
    // VERTEXDISPLACEMENT_MASK of the displacement (e.g. Coldplay's ribbons and spheres).
    #[serde(default)]
    pub mask: Option<PackDisplacementMask>,
}

// The spatial displacement is multiplied by the texture (rgb: x, y, z in Unity's axes) * mul +
// offset, texture coordinates uv1 * st.xy + st.zw + time / 20 s * speed * st.xy. With noise, the
// displacement along the normal is multiplied by the 3D noise of the environment at the world
// position * st.w + st.xyz + time / 10 s * speed (Unity's axes, e.g. Coldplay's spheres).
#[derive(Deserialize, Clone)]
pub struct PackDisplacementMask {
    #[serde(default)]
    pub tex: u32,
    #[serde(default)]
    pub noise: bool,
    pub st: [f32; 4],
    #[serde(default)]
    pub speed: [f32; 3],
    #[serde(default = "one")]
    pub mul: f32,
    #[serde(default)]
    pub offset: f32,
}

// SpectrogramRowPropertyAnimator (e.g. the teeth of Monstercat2's runway rings): every frame
// _DisplacementStrength = curve(ProcessedSamples[_dataIndex]) * _multiplier on the renderers; the
// multiplier is set by a SpectrogramMultiplierFloatFxEffectTarget (FX kind spectro_multiplier).
#[derive(Deserialize, Clone)]
pub struct PackSpectroAnimator {
    pub renderers: Vec<u32>,
    pub index: u32, // _dataIndex
    #[serde(default)]
    pub distortion: bool, // _DistortionStrength (else _DisplacementStrength)
    pub curve: Vec<[f32; 4]>, // _animationCurve keys: time, value, in slope, out slope
    #[serde(default = "five")]
    pub multiplier: f32, // _multiplier (Beat Saber's default 5)
}

fn five() -> f32 {
    5.0
}

fn minus_one() -> i32 {
    -1
}

// Light group of the newer lighting system ("v3 lights"): element i has light id
// start_light_id + i. The counts are the group sizes for the event box filters.
#[derive(Deserialize, Default)]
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
    #[serde(default)]
    pub fx_count: i32, // Elements of float FX events (0: count)
    // WhiteColorOrAlphaGroupEffectManager._color (sRGB, alpha): the color events of the group use
    // this color, except white (color type 2), see lightgroups::white_color_or_alpha().
    #[serde(default)]
    pub default_color: Option<[f32; 4]>,
}

// Float FX target of a light group element (Beat Saber: FloatFxGroup, FloatFxGroupEffectTarget).
// The value of the element is mapped like Beat Saber, see EnvRuntime.
// Clips of EnvironmentStartEndSongAudioEffect: files in the pack (start, finished, failed).
#[derive(Deserialize, Default)]
pub struct PackSongAudio {
    #[serde(default = "six")]
    pub ahead: f32, // _songFinishedAheadTime [s]
    #[serde(default)]
    pub start_nonzero: bool, // _playStartSongForNonZeroStartSongTime
    #[serde(default)]
    pub start: Vec<String>,
    #[serde(default = "half")]
    pub start_volume: f32,
    #[serde(default)]
    pub finished: Vec<String>,
    #[serde(default = "half")]
    pub finished_volume: f32,
    #[serde(default)]
    pub failed: Vec<String>,
    #[serde(default = "half")]
    pub failed_volume: f32,
}

fn six() -> f32 {
    6.0
}

#[derive(Deserialize)]
pub struct PackFxTarget {
    pub group: i32,
    pub element: i32,
    #[serde(default)]
    pub trigger: bool, // Only triggered: no start value, no transitions.
    #[serde(default)]
    pub constant: Option<f32>, // Constant value instead of events (MaterialPropertyBlockControllerRandomValueSetter).
    #[serde(flatten)]
    pub kind: PackFxKind,
}

// Cubes moved by a 3D texture (Beat Saber: TextureProcessor3D, GridElementController), see
// lookup.rs.
#[derive(Deserialize)]
pub struct PackLookup {
    pub size: [u32; 3], // Of the texture.
    pub grid_size: [f32; 3], // _LookupGridSize
    pub preset: u32,
    pub presets: Vec<[PackLookupChannel; 4]>,
    pub textures: Vec<PackLookupTexture>,
    pub sets: Vec<PackLookupSet>,
}

// Kernel, texture index, speed, spatial scale, phase, param 1, param 2, output offset.
#[derive(Deserialize)]
pub struct PackLookupChannel(pub i32, pub i32, pub f32, pub f32, pub f32, pub f32, pub f32, pub f32);

#[derive(Deserialize, Clone)]
pub struct PackLookupTexture {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

#[derive(Deserialize)]
pub struct PackLookupSet {
    pub materials: Vec<PackLookupMat>,
    pub elements: Vec<PackLookupElement>,
    #[serde(default)]
    pub nodes: Vec<u32>, // Animated nodes only used by the elements.
}

#[derive(Deserialize, Clone)]
pub struct PackLookupMat {
    // _LookupXYZDisplacementScale, _LookupRadialDisplacementScale, _LookupMaxScale,
    // _LookupRotationMultiplier, _LookupEmissiveModulationStrength
    pub scale: [f32; 5],
    // Weights of the channels: x, y, z (Unity axes), radial, scale, rotation, emission.
    pub mapping: [[f32; 4]; 7],
}

#[derive(Deserialize)]
pub struct PackLookupElement {
    pub renderer: u32,
    pub index: [i32; 3], // Texel
    pub pivot: [f32; 3], // World position of the pivot anchor.
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackFxKind {
    // Material property of renderers: clamp(value * mul, bounds).
    Material {
        renderers: Vec<u32>,
        prop: u32, // ENVLIT_FX_*
        #[serde(default = "one")]
        mul: f32,
        bounds: [f32; 2],
        // StepFloatMaterialPropertyEffectTarget: Floor(value / factor) * size instead of the
        // multiplier and the bounds.
        #[serde(default)]
        step: Option<[f32; 2]>,
    },
    // End width of the baked glow sprite of tubes (Beat Saber:
    // Parametric3SliceSpriteWidthEndFloatFxEffectTarget): clamp(value * mul, bounds).
    GlowWidth {
        tubes: Vec<u32>,
        #[serde(default = "one")]
        mul: f32,
        bounds: [f32; 2],
    },
    // Local scale of an animated node: scale * clamp(value, bounds).
    Scale {
        node: u32,
        scale: [f32; 3],
        bounds: [f32; 2],
    },
    // Objects switched on and off. Array (pair: false): from the last option on, the first one
    // whose threshold <= value is on. Pair: the first option is on if value == 0, else the
    // second one.
    Switch {
        #[serde(default)]
        pair: bool,
        options: Vec<PackFxSwitchOption>,
    },
    // Value of the ColliderEventEffect of a collider (index in colliders), see PackReflection.
    Collider {
        collider: u32,
    },
    // Local position of an animated node: start + dir * value (Beat Saber: MoveInDirectionEffect).
    Move {
        node: u32,
        start: [f32; 3],
        dir: [f32; 3],
    },
    // Emission color of renderers: the static color with the value as alpha (Beat Saber:
    // AlphaFloatFxGroupEffectTarget sets _EmissionTexColor to _staticColor.ColorWithAlpha(value)).
    // color: sRGB.
    EmissionAlpha {
        renderers: Vec<u32>,
        color: [f32; 3],
    },
    // _DisplacementAxisMultiplier of renderers (VertexDisplacementFloatFxGroupEffectTarget):
    // (curve x (value) * range x, curve y (value) * range y, curve z (value) * range z), rsaber
    // axes (ranges and curves already in rsaber's order x, z, y).
    Displacement {
        renderers: Vec<u32>,
        ranges: [f32; 3],
        curves: [Vec<[f32; 4]>; 3], // Keys: time, value, in slope, out slope
    },
    // Multiplier of a SpectrogramRowPropertyAnimator (SpectrogramMultiplierFloatFxEffectTarget:
    // SetValue and TriggerValue set _multiplier to the value).
    SpectroMultiplier {
        animator: u32,
    },
    // Component index of _MainTex_ST or _CustomPadding (padding) of renderers
    // (CombineGroupIdToVector4FloatFxGroupEffectTarget): the light group of the value selects the
    // component, the others keep the default or their last value.
    Vector4 {
        renderers: Vec<u32>,
        #[serde(default)]
        padding: bool,
        index: u32,
        default: [f32; 4],
    },
    // Preset, parameter (see lookup.rs) and material of the cubes moved by a 3D texture: the value
    // -1..1 is mapped to the bounds (FloatTextureProcessor3D*EffectTarget).
    LookupPreset {
        bounds: [f32; 2],
    },
    LookupParam {
        param: u32,
        channel: u32,
        bounds: [f32; 2],
    },
    LookupMaterial {
        set: u32,
        bounds: [f32; 2],
    },
    // SDF point radius (sqrt): scale * clamp(value, bounds).
    Sdf {
        point: u32,
        #[serde(default = "one")]
        scale: f32,
        bounds: [f32; 2],
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
pub struct PackFxSwitchOption {
    #[serde(default)]
    pub threshold: f32,
    #[serde(default)]
    pub renderers: Vec<u32>,
    #[serde(default)]
    pub tubes: Vec<u32>,
    #[serde(default = "yes")]
    pub active: bool, // Before the first value (trigger only).
}

// Point of the signed distance field of the emission (Beat Saber: SDFPoint, SDFArrayManager).
#[derive(Deserialize, Clone, Copy)]
pub struct PackSdfPoint {
    pub pos: [f32; 3],
    pub sqrt_radius: f32, // < 0: negative point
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
    // CopyPosition: the world position is the one of this animated node (CopyPositionUpdater,
    // LateUpdate; -1: none).
    #[serde(default = "no_group")]
    pub copy_pos: i32,
}

// Legacy Animation clip of an animated node (Beat Saber: Animation played automatically or by
// RandomAnimationStartTime), baked at the sample rate: the local position, rotation and scale per
// frame (missing: the node's own).
#[derive(Deserialize, Clone)]
pub struct PackAnimClip {
    pub node: u32,
    pub rate: f32, // Frames per second
    pub length: f32, // [s]
    #[serde(default)]
    pub wrap: AnimWrap,
    #[serde(default)]
    pub random: bool, // RandomAnimationStartTime: random normalized start time
    #[serde(default)]
    pub pos: Vec<[f32; 3]>,
    #[serde(default)]
    pub rot: Vec<[f32; 4]>,
    #[serde(default)]
    pub scale: Vec<[f32; 3]>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnimWrap {
    #[default]
    Loop,
    Once,
    Pingpong,
    Clamp,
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

// Transform moved by the spectrogram (Beat Saber: TransformSpectrogram): its local position (Unity
// space) is default + axis * Lerp(min, max, ProcessedSamples[index]).
#[derive(Deserialize)]
pub struct PackSpectroTarget {
    pub node: u32,
    pub axis: u32, // Unity axis: 0 = x, 1 = y, 2 = z
    pub index: u32,
    pub min: f32,
    pub max: f32,
    pub default: [f32; 3], // Unity space, 0 on the axis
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
    #[serde(default = "lightmap_st")]
    pub lightmap_st: [f32; 4], // Scale and offset of the lightmap texture coordinates.
    #[serde(default)]
    pub uv_random: Option<PackUvRandom>,
    #[serde(default)]
    pub lightning: Option<PackLightning>,
    #[serde(default)]
    pub spectro: Option<PackSpectro>,
    #[serde(default)]
    pub texmesh: Option<PackTexMesh>,
}

// Textured mesh (Custom/CustomParticles or Custom/Rain), see texmesh.rs. The textures are layers of
// the texture array Pack::texmesh_tex.
#[derive(Deserialize, Clone)]
pub struct PackTexMesh {
    pub kind: u32, // TEXMESH_KIND_*
    pub tex: u32,
    pub st: [f32; 4], // Scale and offset of the texture coordinates
    #[serde(default)]
    pub pan: [f32; 2], // Texture coordinates (before the scale) per second
    #[serde(default)]
    pub freeze: bool, // _CUSTOM_TIME_FREEZE: only the offset
    #[serde(default)]
    pub time_offset: f32,
    #[serde(default)]
    pub square: bool, // SQUARE_ALPHA
    #[serde(default)]
    pub fog: [f32; 4], // Start offset, scale, height scale, height offset
    #[serde(default)]
    pub height_fog: bool,
    #[serde(default = "one")]
    pub alpha_mul: f32,
    #[serde(default)]
    pub cutout: f32,
    #[serde(default)]
    pub white_boost: f32,
    #[serde(default)]
    pub remap: f32, // REMAP_WHITEBOOST_START
    #[serde(default)]
    pub mip_bias: f32,
    #[serde(default)]
    pub flipbook: Option<[f32; 4]>, // Columns, rows, cells per second, cells shown only once
    #[serde(default)]
    pub mask: Option<PackTexMeshMask>,
    #[serde(default)]
    pub mask2: Option<PackTexMeshMask>,
    #[serde(default)]
    pub mask_add: bool, // The mask is added to the texture, else multiplied.
    #[serde(default)]
    pub billboard: u32, // 1: parallel to the view plane, 2: facing the eye.
    #[serde(default = "one")]
    pub billboard_scale: f32,
    // VIEW_ALIGN_DISAPPEAR: factor and offset of the cosine (squared: align_square) between the
    // normal and the view direction.
    #[serde(default)]
    pub align: Option<[f32; 2]>,
    #[serde(default)]
    pub align_square: bool,
    #[serde(default)]
    pub facing: Option<[f32; 3]>, // Flat mesh with culling: direction of the visible side (object space).
    #[serde(default)]
    pub src_alpha: bool, // Added times the alpha (blend mode SrcAlpha, One).
    #[serde(default)]
    pub premul: Option<f32>, // TEXMESH_KIND_CLIP without alpha clip and fog color: scale of the alpha for the blending.
    #[serde(default, rename = "switch")]
    pub tex_switch: Option<PackTexSwitch>,
    #[serde(default)]
    pub glow: Option<PackGlow>, // TEXMESH_KIND_GLOW
    pub color: [f32; 4], // Gamma, alpha
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub light: Option<PackLightColor>, // Color set by a light
    // Rain: _Speed, _Height, _AlphaFromFog, _AlphaMultiplier and _BottomFadeScale, _BottomEnd,
    // _TopEnd, _TopFadeScale.
    #[serde(default)]
    pub params: [f32; 4],
    #[serde(default)]
    pub params2: [f32; 4],
}

// Further features of a glow with Custom/CustomParticles (keywords of the material), see
// pn_glowmesh.wgsl.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct PackGlow {
    pub cull: u8, // Unity CullMode (0 off, 1 front, 2 back)
    pub no_tex: bool, // Without MAIN_TEXTURE
    pub no_fog: bool,
    pub mirror: bool, // The texture is mirrored instead of repeated.
    pub tex_color: bool, // TEXTURE_COLOR: 4 layers from PackTexMesh::tex, r, g, b, alpha
    pub gradient: Option<PackGlowGradient>, // COLOR_GRADIENT
    pub mask_blend: u32, // 0: multiplied, 1: added to the texture, 2: _MASKBLEND_MASKED_ADD
    pub mask_uv1: bool, // SECONDARY_UVS_MASK
    pub mask_clamp: bool,
    pub mask2_blend: u32, // 0: multiplied, 2: _MASK2BLEND_MASKED_ADD
    pub mask2_uv1: bool,
    pub vertex_alpha: u32, // Alpha of the vertex color: 0 not used, 1 multiplied, 2 squared
    pub vertex_red: bool, // ... is its red channel
    pub vertex_rgb: bool,
    pub distort: Option<PackGlowDistort>, // DISTORTION_SIMPLE
    pub second: Option<PackGlowSecond>, // SECONDARY_COLOR
    pub clip: bool, // Alpha clip (PackTexMesh::cutout)
    pub blend_frames: bool, // Flipbook without FLIPBOOK_BLENDING_OFF
    pub pixelate: Option<[f32; 2]>, // _PixelateResolution
    // _SPECTROGRAM_FULL: _UV3Scale, _UV3Offset of the coordinate (uv1.x), the normal is the movement
    // of the vertex by the value 1. curve: _CURVE_VERTICES_AROUND_Z.
    pub spectro: Option<[f32; 2]>,
    pub curve: bool,
    pub wrap: bool, // CUSTOM_WRAPPING: _CustomPadding (0) and _MainTex_ST are set by float FX events.
    pub clamped: Vec<u32>, // ... layers of clamped textures
    pub alpha_only: bool, // The light only sets the alpha.
    pub color_only: bool, // ... only the color
    pub min_alpha: f32, // Not drawn up to this alpha (_disableOnZeroAlpha)
}

// The color gradient is a texture with 3 layers: x = alpha, y = position + speed * time / 20.
#[derive(Deserialize, Clone)]
pub struct PackGlowGradient {
    pub tex: u32,
    pub pos: f32,
    pub speed: f32,
}

// Moves the texture coordinates by strength * axes * 0.2 * the texture (2 layers).
#[derive(Deserialize, Clone)]
pub struct PackGlowDistort {
    pub tex: u32,
    pub st: [f32; 4],
    pub pan: [f32; 2], // Texture coordinates (before the scale) per 10 seconds
    pub strength: f32,
    pub axes: [f32; 2],
}

// Second color, mixed by a texture.
#[derive(Deserialize, Clone)]
pub struct PackGlowSecond {
    pub tex: u32,
    pub st: [f32; 4],
    pub pan: [f32; 2],
    pub color: [f32; 4], // Gamma, alpha
    #[serde(default)]
    pub light: Option<PackLightColor>,
}

// The alpha is multiplied by 1 + strength * (mask - 1).
#[derive(Deserialize, Clone)]
pub struct PackTexMeshMask {
    pub tex: u32,
    pub st: [f32; 4],
    #[serde(default)]
    pub pan: [f32; 2],
    #[serde(default = "one")]
    pub strength: f32,
}

// Texture selected by the value of an event (TextureIntSwitchEventEffect).
#[derive(Deserialize, Clone)]
pub struct PackTexSwitch {
    pub event: i32,
    pub default: i32,
    pub values: Vec<(i32, u32)>, // (value, layer)
}

impl PackTexMesh {
    // Number of used layers.
    fn get_layer_len(&self) -> u32 {
        let glow = self.glow.as_ref();
        let tex = self.tex.saturating_add(if self.flipbook.is_some() || glow.is_some_and(|glow| glow.tex_color) { 4 } else { 1 });
        let tex = glow.and_then(|glow| glow.gradient.as_ref()).map_or(tex, |gradient| tex.max(gradient.tex.saturating_add(3)));
        let tex = glow.and_then(|glow| glow.distort.as_ref()).map_or(tex, |distort| tex.max(distort.tex.saturating_add(2)));
        let tex = glow.and_then(|glow| glow.second.as_ref()).map_or(tex, |second| tex.max(second.tex.saturating_add(1)));
        let masks = self.mask.iter().chain(self.mask2.iter()).map(|mask| mask.tex.saturating_add(1));
        let switched = self.tex_switch.iter().flat_map(|switch| switch.values.iter().map(|(_, layer)| layer.saturating_add(1)));
        masks.chain(switched).fold(tex, u32::max)
    }

    fn is_valid(&self) -> bool {
        self.flipbook.is_none_or(|f| f[0] >= 1.0 && f[1] >= 1.0 && f[3] >= 0.0 && f[0] * f[1] - f[3] >= 1.0) && self.glow.as_ref().is_none_or(|glow| self.is_glow_valid(glow))
    }

    // These features share values of the instance, see InstTexMeshBuf and texmesh.rs.
    fn is_glow_valid(&self, glow: &PackGlow) -> bool {
        let frames = glow.blend_frames;
        let shared2 = [self.mask2.is_some(), self.align.is_some(), glow.second.is_some()];
        let shared3 = [glow.distort.is_some(), glow.gradient.is_some(), frames, glow.clip, glow.wrap];

        shared2.iter().filter(|used| **used).count() <= 1 && shared3.iter().filter(|used| **used).count() <= 1 && !((glow.distort.is_some() || glow.wrap) && self.align.is_some())
            && !(glow.spectro.is_some() && self.mask.is_some()) && (!frames || self.flipbook.is_some()) && (glow.pixelate.is_none() || frames) && !(glow.tex_color && self.flipbook.is_some())
            && (glow.second.is_none() || (0.0..=255.0).contains(&self.white_boost))
    }
}

// Equalizer (Custom/CustomParticles with COLOR_ARRAY and SPECTROGRAM_COLOR), see pn_spectro.wgsl.
#[derive(Deserialize)]
pub struct PackSpectro {
    pub parts: Vec<PackSpectroPart>,
    pub base: f32, // _SpectrogramBaseValue
    pub range: f32, // _SpectrogramRange
    pub intensity: f32,
    pub alpha_mul: f32,
    pub white_boost: f32,
    #[serde(default)]
    pub max: bool, // BlendOp.Max instead of Add
    #[serde(default)]
    pub mask: Option<String>, // Texture file
}

#[derive(Deserialize)]
pub struct PackSpectroPart {
    pub mesh: u32,
    pub lights: Vec<i32>, // Light ids of the vertexes (vertex color r), up to 4
}

// Lightning to a target (Custom/SimpleLightning with ENABLE_TARGET_POINT), see lightning.rs.
#[derive(Deserialize)]
pub struct PackLightning {
    pub target: [f32; 3],
    #[serde(default = "no_group")]
    pub target_group: i32,
    #[serde(default = "no_group")]
    pub target_anim: i32,
    pub extrude: f32,
    pub small: [f32; 3], // Noise: scale, speed, strength
    pub big: [f32; 3],
    pub x_strength: f32,
    pub edge_fade: f32,
    pub color_boost: f32,
    pub white_boost: f32,
    #[serde(default)]
    pub time_offset: Option<f32>, // ENABLE_TIME_OFFSET
    pub light: (i32, f32), // (light id, intensity)
    #[serde(default)]
    pub fog: Option<PackLightningFog>,
}

// Material of the lightning in the bloom pre-pass (BloomPrePassBackgroundNonLightRenderer).
#[derive(Deserialize)]
pub struct PackLightningFog {
    pub extrude: f32,
    pub small: [f32; 3],
    pub big: [f32; 3],
    pub x_strength: f32,
    pub edge_fade: f32,
    pub color_boost: f32,
    pub white_boost: f32,
}

// Mesh particles started by an event, Unity's space (see meshparticles.rs).
#[derive(Deserialize)]
pub struct PackMeshParticles {
    pub event: i32,
    pub max: u32, // Systems
    pub count: u32,
    pub mesh: u32,
    pub mat: PackMat,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub life: f32,
    pub speed: [f32; 2],
    pub size: [[f32; 2]; 3],
    pub uniform: bool,
    pub start_rot: [[f32; 2]; 3],
    pub rot_speed: [[f32; 2]; 3],
    pub velocity: [[f32; 2]; 3],
    pub speed_mod: [Vec<[f32; 4]>; 2],
    pub gravity: f32,
    pub radius: f32,
    pub angle: f32, // [deg]
    pub shape_rot: [f32; 4],
    #[serde(default)]
    pub noise: Option<PackMeshParticleNoise>,
}

#[derive(Deserialize)]
pub struct PackMeshParticleNoise {
    pub strength: f32,
    pub frequency: f32,
    pub scroll: f32,
    pub octaves: u32,
    pub octave_mul: f32,
    pub octave_scale: f32,
    pub position: f32,
    pub rotation: f32,
}

#[derive(Deserialize)]
pub struct PackLightningTex {
    pub tex: String,
    pub timing: Vec<f32>, // _TimingTex
}

// Additive offset of texture coordinates (see PackMat::add_uv_offset()), random when the
// environment is loaded and the same for all renderers of a group (Beat Saber:
// MaterialPropertyBlockControllerArrayRandomValueSetter).
#[derive(Deserialize, Clone, Copy)]
pub struct PackUvRandom {
    pub group: u32,
    pub min: [f32; 2],
    pub max: [f32; 2],
}

fn lightmap_st() -> [f32; 4] {
    [1.0, 1.0, 0.0, 0.0]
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
    #[serde(default)]
    pub baked_glow: Option<PackBakedGlow>,
    #[serde(default = "yes")]
    pub core: bool, // Tube core (Beat Saber: ParametricBoxController), otherwise only the baked glow.
    #[serde(default = "yes")]
    pub mesh: bool, // false: nothing drawn, only the line in the bloom pre-pass (the neon of the menu logo)
    #[serde(default)]
    pub collision: Option<PackCollision>, // Shortened by the colliders of the environment.
}

// Laser shortened by the environment (Beat Saber: TubeBloomPrePassLightCollisionEffect), see
// collision.rs: a ray from origin along dir (in the frame of the tube, from its start), dist long,
// against the colliders of the layers of mask.
#[derive(Deserialize, Clone)]
pub struct PackCollision {
    pub origin: [f32; 3],
    pub dir: [f32; 3],
    pub dist: f32, // [m] _length of the tube (times the local scale y of _scaleTransform with _useScale)
    pub mask: u32, // _environmentLayerMask
    #[serde(default)]
    pub hit: Option<PackCollisionHit>,
}

// Hit point of a laser: a quad (index in sprite_lights) at the hit, turned to the normal, its
// color from the light of an InstancedMaterialLightWithId with the intensity
// _hitPointDistanceToAlphaCurve(hit distance / length).
#[derive(Deserialize, Clone)]
pub struct PackCollisionHit {
    pub light: PackHitLight,
    #[serde(default)]
    pub mul_alpha: bool, // MaterialPropertyBlockColorSetter._multiplyWithAlpha
    #[serde(default)]
    pub hide_zero: bool, // MaterialPropertyBlockColorSetter._disableOnZeroAlpha
    #[serde(default = "one")]
    pub alpha_mul: f32, // _AlphaMultiplier of the material
    #[serde(default)]
    pub curve: Vec<[f32; 4]>, // Keys: time, value, in slope, out slope
    pub offset: [f32; 3], // Center of the quad in the frame of the hit (y: the normal)
    #[serde(default = "minus_one")]
    pub sprite: i32,
}

// InstancedMaterialLightWithId fields.
#[derive(Deserialize, Clone)]
pub struct PackHitLight {
    pub id: i32,
    #[serde(default)]
    pub min_alpha: f32,
    #[serde(default)]
    pub multiply_color_by_alpha: i32, // 0: no, 1: rgb * alpha, 2: rgb * intensity
    #[serde(default)]
    pub set_color_only: bool,
    #[serde(default)]
    pub saturate: bool,
    #[serde(default)]
    pub hdr: bool,
}

// Collider of the environment hit by the lasers (Beat Saber: BoxCollider, SphereCollider,
// MeshCollider on the layers of the collision effects): the shape in the local space of its
// transform (relative to the animated node or in the space of the group, like the renderers).
#[derive(Deserialize, Clone)]
pub struct PackCollider {
    pub kind: PackColliderKind,
    pub layer: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub scale: [f32; 3],
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default)]
    pub half: [f32; 3], // Box
    #[serde(default)]
    pub radius: f32, // Sphere
    #[serde(default)]
    pub tri_start: u32, // Mesh: triangles in colliders.bin
    #[serde(default)]
    pub tri_count: u32,
    #[serde(default = "no_group")]
    pub group: i32,
    #[serde(default = "no_group")]
    pub anim: i32,
    // Value of the ColliderEventEffect registered for the collider (its start value, changed by
    // the float FX events, see PackFxKind::Collider); None: no effect (no reflection).
    #[serde(default)]
    pub reflect: Option<f32>,
}

// Laser reflected by colliders (Beat Saber: TubeBloomPrePassLightReflectionEffect): a ray from the
// effect along its up axis, as long as the main tube. A hit shortens the main tube; if the hit
// collider has a ColliderEventEffect with a value > 0 the next bounce tube starts at the hit,
// along the reflected direction, with the rest of the length, and so on.
#[derive(Deserialize, Clone)]
pub struct PackReflection {
    pub tube: u32, // Main tube
    pub origin: [f32; 3], // Ray from the start of the main tube, in its frame
    pub dir: [f32; 3],
    pub mask: u32, // _environmentLayerMask
    #[serde(default)]
    pub hit: Option<PackCollisionHit>,
    #[serde(default)]
    pub bounces: Vec<PackBounce>,
}

#[derive(Deserialize, Clone)]
pub struct PackBounce {
    pub tube: u32,
    #[serde(default)]
    pub center: f32, // _center of the tube: its start is center * length before the transform
    #[serde(default)]
    pub hit: Option<PackCollisionHit>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PackColliderKind {
    Box,
    Sphere,
    Mesh,
    #[serde(other)]
    Unknown,
}

// Baked glow of a light tube (Beat Saber: TubeBloomPrePassLight._dynamic3SliceSprite, a
// Parametric3SliceSpriteController with Custom/Parametric3SliceSprite), shown without bloom
// post-processing or always (force), see p_envglow.wgsl.
#[derive(Deserialize, Clone, Copy)]
pub struct PackBakedGlow {
    pub tex: u32, // Index in the glow texture of the environment.
    pub half_width: f32, // _SizeParams.x [m]
    pub length: f32, // [m]
    #[serde(default)]
    pub offset: f32, // Along the tube [m] (local position of the sprite).
    #[serde(default)]
    pub center: f32, // TubeBloomPrePassLight._center
    #[serde(default = "one")]
    pub width_start: f32,
    #[serde(default = "one")]
    pub width_end: f32,
    #[serde(default = "one")]
    pub alpha_start: f32,
    #[serde(default = "one")]
    pub alpha_end: f32,
    #[serde(default = "one")]
    pub alpha_mul: f32, // _colorAlphaMultiplier * _fakeBloomIntensityMultiplier
    #[serde(default)]
    pub min_alpha: f32,
    #[serde(default = "glow_cap_uv")]
    pub cap_uv: f32,
    #[serde(default = "one")]
    pub white_boost: f32, // _WhiteBoostMultiplier
    #[serde(default)]
    pub alpha_width: bool, // ALPHA_WIDTH_SCALE
    #[serde(default)]
    pub square_alpha: bool, // SQUARE_ALPHA
    #[serde(default)]
    pub billboard: bool, // ENABLE_Y_AXIS_BILLBOARD
    #[serde(default)]
    pub white_boost_type: u32, // 0: none, 1: main effect, 2: always
    #[serde(default = "glow_fog")]
    pub fog: [f32; 4], // _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset
    #[serde(default)]
    pub force: bool, // _forceUseBakedGlow
}

fn glow_cap_uv() -> f32 {
    0.25
}

fn glow_fog() -> [f32; 4] {
    [0.0, 1.0, 1.0, 0.0]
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

// A spring joint of a hydraulic car between the body and a wheel (positions in the space of the
// car, Unity axes, y up).
#[derive(Deserialize, Clone)]
pub struct PackCarJoint {
    pub anchor: [f32; 3], // On the body (local).
    #[serde(default)]
    pub connected_anchor: [f32; 3], // On the wheel (local).
    pub spring: f32,
    pub damper: f32,
    pub min: f32,
    pub max: f32,
    #[serde(default)]
    pub tolerance: f32,
    #[serde(default)]
    pub suspension: bool, // Distance set by the suspension events.
    pub wheel_pos: [f32; 3],
    pub wheel_mass: f32,
    pub wheel_radius: f32,
    #[serde(default)]
    pub wheel_drag: f32,
}

#[derive(Deserialize, Clone)]
pub struct PackCar {
    pub jump_event: i32,
    #[serde(default)]
    pub jump_values: Vec<i32>,
    pub impulse: f32, // Force of the jump (applied in one physics step).
    #[serde(default)]
    pub randomness: f32,
    #[serde(default)]
    pub min_delay: f32,
    #[serde(default)]
    pub force_z: f32, // Position of the jump force relative to the body (forward).
    #[serde(default = "no_group")]
    pub contract_event: i32,
    #[serde(default)]
    pub contract_values: Vec<i32>,
    pub contract: f32,
    #[serde(default = "no_group")]
    pub expand_event: i32,
    #[serde(default)]
    pub expand_values: Vec<i32>,
    pub expand: f32,
    pub mass: f32,
    #[serde(default)]
    pub angular_drag: f32,
    pub body_y: f32,
    pub body_z: f32,
    pub floor_y: f32,
    pub joints: Vec<PackCarJoint>,
    #[serde(default = "no_group")]
    pub front: i32, // Joint of the front wheels (moved by the group car_wheel).
    pub pivot: [f32; 3], // World position of the body (rsaber axes).
    pub axis: [f32; 3], // World direction of the pitch axis (x of the car, rsaber axes).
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
    // Beat Saber: SmoothStepPositionEventEffect (offset step * (value - 4), tweened to the next
    // event of the type).
    #[serde(rename = "smooth_step")]
    SmoothStep {
        event: i32,
        step: [f32; 3],
        #[serde(default)]
        clamp: bool,
        #[serde(default)]
        min: i32,
        #[serde(default = "one_i32")]
        max: i32,
    },
    // Hydraulic car of Interscope (HydraulicCarJumpEffect, HydraulicCarSuspensionEffect): rigid
    // bodies with spring joints, see carphys.rs. The group moves the body.
    #[serde(rename = "car")]
    Car(PackCar),
    // The front wheels of a car (index of the car group).
    #[serde(rename = "car_wheel")]
    CarWheel {
        car: u32,
    },
    // Beat Saber: SmoothStepPositionGroupEventEffect, one element: offset step * value + base,
    // tweened to the next event of the type, no offset before the first event.
    #[serde(rename = "step_group")]
    StepGroup {
        event: i32,
        step: [f32; 3],
        base: [f32; 3],
        #[serde(default)]
        clamp: bool,
        #[serde(default)]
        min: i32,
        #[serde(default = "one_i32")]
        max: i32,
    },
    // Beat Saber: MovementBeatmapEventEffect, one transform: offsets selected by the same type
    // index of the event, approached per physics step.
    #[serde(rename = "movement")]
    Movement {
        event: i32,
        speed: f32,
        offsets: Vec<[f32; 3]>,
    },
    // Beat Saber: FloatingTransformEffect: sine offsets along the axes of the transform.
    #[serde(rename = "floating")]
    Floating {
        amplitude: [[f32; 2]; 3], // Random range per axis.
        frequency: [[f32; 2]; 3],
        axes: [[f32; 3]; 3], // World directions of the local axes (times the position multiplier).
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

fn one_i32() -> i32 {
    1
}

fn yes() -> bool {
    true
}

fn one2() -> [f32; 2] {
    [1.0; 2]
}

fn one4() -> [f32; 4] {
    [1.0; 4]
}

// Reflection of the notes in the floor mirror (FakeMirrorSettings and the areas of the floor).
#[derive(Deserialize)]
pub struct PackFakeMirror {
    pub transparency: f32,
    pub rects: Vec<[f32; 5]>, // x0, y0, x1, y1, height
    #[serde(default)]
    pub distortion: [f32; 3], // Noise scale, strength, scale of the distance
    #[serde(default)]
    pub distortion_dir: [f32; 3],
}

impl PackFakeMirror {
    pub fn to_floor_mirror(&self) -> crate::render::model::FloorMirror {
        crate::render::model::FloorMirror {
            transparency: self.transparency,
            height: self.rects.iter().map(|rect| rect[4]).fold(f32::NEG_INFINITY, f32::max),
            rects: self.rects.iter().map(|rect| [rect[0], rect[1], rect[2], rect[3]]).collect(),
            distortion: self.distortion,
            distortion_dir: self.distortion_dir,
        }
    }
}

pub struct PackData {
    pub pack: Pack,
    pub vertex_data: Vec<u8>, // VertexPosNormalExt
    pub index_data: Vec<u8>,
    pub lightmaps: [Option<EnvTexture>; 2],
    pub probes: [Option<EnvTexture>; 2], // Cube maps
    pub textures_opt: Option<EnvTextureArray>,
    pub noise_opt: Option<EnvNoise3D>,
    pub sprite_textures: Vec<Option<TexData>>, // [sprite light index]
    pub tex_particle_textures: Vec<Option<TexData>>, // [tex particle system index]
    pub shard_texture: Option<TexData>, // Of PackCharacters
    pub dir: PathBuf,
    pub glow_opt: Option<(TexData, u32)>, // Glow textures of the tubes, count.
    pub collider_tris: Vec<[f32; 9]>, // Triangles of the mesh colliders (colliders.bin)
    pub song_clips: [Vec<std::sync::Arc<[u8]>>; 3], // Files of PackSongAudio (start, finished, failed)
    pub fire_textures: Vec<Option<RgbaTexture>>, // [fire material index]
    pub lightning_texture: Option<RgbaTexture>,
    pub spectro_masks: Vec<Option<RgbaTexture>>, // [renderer index], None: no mask
    pub texmesh_texture: Option<TexMeshTexture>, // Has all layers of the textured meshes.
}

// Triangles of the mesh colliders ("RCL1", count, 9 f32 per triangle, see the importer).
fn load_collider_tris(path: &Path) -> Option<Vec<[f32; 9]>> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 8 || &bin[0..4] != b"RCL1" {
        return None;
    }

    let count = u32::from_le_bytes(bin[4..8].try_into().ok()?) as usize;
    if bin.len() != 8 + count * 36 {
        return None;
    }

    Some(bin[8..].chunks_exact(36).map(|chunk| {
        let mut tri = [0.0f32; 9];
        for (i, value) in tri.iter_mut().enumerate() {
            *value = f32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        tri
    }).collect())
}

// 3D noise texture file ("RTX4", see the importer): R8 (linear), slice by slice.
fn load_noise3d(path: &Path) -> Option<EnvNoise3D> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 16 || &bin[0..4] != b"RTX4" {
        return None;
    }

    let get = |offset: usize| u32::from_le_bytes([bin[offset], bin[offset + 1], bin[offset + 2], bin[offset + 3]]);
    let (width, height, depth) = (get(4), get(8), get(12));
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) || !(1..=256).contains(&depth) {
        return None;
    }

    let data = bin[16..].to_vec();
    (data.len() == (width * height * depth) as usize).then_some(EnvNoise3D {
        width,
        height,
        depth,
        data,
    })
}

// Texture array file of the surfaces ("RTX3", see the importer): RGBA8 (sRGB), square layers
// with all mip levels, layer by layer.
fn load_tex_array(path: &Path) -> Option<EnvTextureArray> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 16 || &bin[0..4] != b"RTX3" {
        return None;
    }

    let get = |offset: usize| u32::from_le_bytes([bin[offset], bin[offset + 1], bin[offset + 2], bin[offset + 3]]);
    let (size, mip_count, layer_count) = (get(4), get(8), get(12));
    if !(1..=4096).contains(&size) || mip_count == 0 || mip_count > 32 - size.leading_zeros() || !(1..=256).contains(&layer_count) {
        return None;
    }

    let layer_len: usize = (0..mip_count).map(|mip| (size >> mip).max(1) as usize).map(|s| s * s * 4).sum();
    let data = bin[16..].to_vec();
    (data.len() == layer_len * layer_count as usize).then_some(EnvTextureArray {
        size,
        mip_count,
        layer_count,
        data,
    })
}

pub fn load_pack(dir: &Path) -> Result<PackData, String> {
    let buf = fs::read_to_string(dir.join(PACK_FILE)).map_err(|e| format!("Unable to read environment: {}", e))?;
    let mut pack: Pack = serde_json::from_str(&buf).map_err(|e| format!("Invalid environment: {}", e))?;

    if pack.format != PACK_FORMAT {
        return Err(format!("Unsupported environment format {}, please import it again", pack.format));
    }

    let bin = fs::read(dir.join(PACK_BIN_FILE)).map_err(|e| format!("Unable to read environment data: {}", e))?;

    let vertex_size = pack.vertex_count as usize * VERTEX_SIZE;
    let index_size = pack.index_count as usize * 2;
    if bin.len() < vertex_size + index_size {
        return Err("Environment data is truncated".to_string());
    }

    let index_data = bin[vertex_size..vertex_size + index_size].to_vec();

    // Vertexes with texture coordinates and colors (VertexPosNormalExt). Older imports don't
    // have them.

    let ext_size = pack.vertex_count as usize * VERTEX_EXT_SIZE;
    let ext_opt = pack.vertex_ext.then(|| bin.get(vertex_size + index_size..vertex_size + index_size + ext_size)).flatten();

    let mut vertex_data = Vec::with_capacity(pack.vertex_count as usize * (VERTEX_SIZE + VERTEX_EXT_SIZE));
    for i in 0..pack.vertex_count as usize {
        vertex_data.extend_from_slice(&bin[i * VERTEX_SIZE..(i + 1) * VERTEX_SIZE]);

        match ext_opt {
            Some(ext) => vertex_data.extend_from_slice(&ext[i * VERTEX_EXT_SIZE..(i + 1) * VERTEX_EXT_SIZE]),
            None => {
                vertex_data.extend_from_slice(&[0; 16]); // uv0, uv1
                vertex_data.extend_from_slice(&[255; 4]); // color
            },
        }
    }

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
        if renderer.mesh as usize >= pack.meshes.len() || renderer.spectro.as_ref().is_some_and(|spectro| spectro.parts.iter().any(|part| part.mesh as usize >= pack.meshes.len() || part.lights.len() > 4)) || renderer.texmesh.as_ref().is_some_and(|texmesh| !texmesh.is_valid()) {
            return Err("Environment renderer refers to unknown mesh".to_string());
        }
    }

    if pack.mesh_particles.iter().any(|particles| particles.mesh as usize >= pack.meshes.len() || particles.max > 16 || particles.count > 256 || !(particles.life > 0.0)) {
        return Err("Environment mesh particles are invalid".to_string());
    }

    let anim_len = pack.anim_nodes.len();
    for (index, node) in pack.anim_nodes.iter().enumerate() {
        if node.parent >= index as i32 || node.copy_pos >= pack.anim_nodes.len() as i32 || node.copy_pos == index as i32 {
            return Err("Environment animated nodes are invalid".to_string());
        }
    }
    if pack.anim_clips.iter().any(|clip| clip.node as usize >= anim_len || !(clip.rate > 0.0) || !(clip.length >= 0.0)) {
        return Err("Environment animation clip is invalid".to_string());
    }
    if pack.renderers.iter().any(|renderer| renderer.anim >= anim_len as i32 || renderer.lightning.as_ref().is_some_and(|lightning| lightning.target_anim >= anim_len as i32)) || pack.tubes.iter().any(|tube| tube.anim >= anim_len as i32)
        || pack.sprite_lights.iter().any(|sprite| sprite.anim >= anim_len as i32)
        || pack.rotation_targets.iter().chain(pack.translation_targets.iter()).any(|target| target.node as usize >= anim_len || !(0..3).contains(&target.axis)) {
        return Err("Environment refers to unknown animated node".to_string());
    }

    let renderer_len = pack.renderers.len() as u32;
    let tube_len = pack.tubes.len() as u32;
    for target in &pack.fx_targets {
        let valid = match &target.kind {
            PackFxKind::Displacement { renderers, curves, .. } => renderers.iter().all(|renderer| *renderer < renderer_len) && curves.iter().all(|curve| !curve.is_empty()),
            PackFxKind::Material { renderers, .. } | PackFxKind::EmissionAlpha { renderers, .. } | PackFxKind::Vector4 { renderers, .. } => renderers.iter().all(|renderer| *renderer < renderer_len),
            PackFxKind::Scale { node, .. } | PackFxKind::Move { node, .. } => (*node as usize) < anim_len,
            PackFxKind::Switch { options, .. } => options.iter().all(|option| option.renderers.iter().all(|renderer| *renderer < renderer_len) && option.tubes.iter().all(|tube| *tube < tube_len)),
            PackFxKind::Sdf { point, .. } => (*point as usize) < pack.sdf_points.len(),
            PackFxKind::GlowWidth { tubes, .. } => tubes.iter().all(|tube| *tube < tube_len),
            PackFxKind::Collider { collider } => (*collider as usize) < pack.colliders.len(),
            PackFxKind::SpectroMultiplier { animator } => (*animator as usize) < pack.spectro_animators.len(),
            PackFxKind::LookupPreset { .. } | PackFxKind::LookupParam { .. } | PackFxKind::LookupMaterial { .. } => pack.lookup.is_some(),
            PackFxKind::Unknown => true,
        };
        if !valid {
            return Err("Environment float FX target is invalid".to_string());
        }
    }

    let fires_valid = pack.fires.iter().all(|fire| {
        fire.renderers.iter().all(|renderer| (renderer.mesh as usize) < pack.meshes.len() && (renderer.mat as usize) < pack.fire_mats.len() && renderer.anim < anim_len as i32)
            && fire.lit.as_ref().is_none_or(|lit| lit.renderers.iter().all(|renderer| *renderer < renderer_len))
    }) && pack.fire_mats.iter().all(|mat| mat.cols >= 1.0 && mat.rows >= 1.0 && mat.rows_main >= 1 && mat.rows_gradient >= 1);
    if !fires_valid {
        return Err("Environment fire is invalid".to_string());
    }

    if pack.material_light_mixes.iter().any(|mix| mix.renderers.iter().any(|renderer| *renderer >= renderer_len)) {
        return Err("Environment material light is invalid".to_string());
    }

    if pack.reflections.iter().any(|reflection| reflection.tube >= tube_len || reflection.bounces.iter().any(|bounce| bounce.tube >= tube_len)) {
        return Err("Environment laser reflection refers to unknown tube".to_string());
    }

    if pack.spectro_animators.iter().any(|animator| animator.index >= 64 || animator.renderers.iter().any(|renderer| *renderer >= renderer_len)) {
        return Err("Environment spectrogram animator is invalid".to_string());
    }

    let set_valid = |set: &PackSwitchSet| set.renderers.iter().all(|renderer| *renderer < renderer_len) && set.tubes.iter().all(|tube| *tube < tube_len);
    for switch in &pack.event_switches {
        let valid = match switch {
            PackEventSwitch::Int { lists, .. } => lists.iter().all(|list| set_valid(&list.set)),
            PackEventSwitch::Boost { on, off } | PackEventSwitch::Renderer { on, off, .. } => on.iter().chain(off.iter()).all(set_valid),
            PackEventSwitch::Keyword { default, items } => default.iter().chain(items.iter().flat_map(|item| item.sets.iter())).all(set_valid),
            PackEventSwitch::Unknown => true,
        };
        if !valid {
            return Err("Environment event switch is invalid".to_string());
        }
    }

    for ring_set in &pack.rings {
        if ring_set.count > 256 || ring_set.meshes.iter().any(|mesh| mesh.mesh as usize >= pack.meshes.len()) {
            return Err("Environment rings are invalid".to_string());
        }
    }

    // Baked lighting.

    let load_tex = |files: &[String], index: usize, faces: u32| files.get(index).filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_rgb(&dir.join(file), faces));

    let (lightmaps, probes) = match &pack.baked {
        Some(baked) => {
            let cubemaps = baked.probe.as_ref().map(|probe| probe.cubemaps.clone()).unwrap_or_default();
            ([load_tex(&baked.lightmaps, 0, 1), load_tex(&baked.lightmaps, 1, 1)], [load_tex(&cubemaps, 0, 6), load_tex(&cubemaps, 1, 6)])
        },
        None => ([None, None], [None, None]),
    };

    let noise_opt = pack.noise3d.as_ref().filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_noise3d(&dir.join(file)));
    let textures_opt = pack.textures.as_ref().filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_array(&dir.join(file)));

    let glow_count = pack.glow_texture_count;
    let glow_opt = pack.glow_texture.as_ref().filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..") && glow_count > 0).and_then(|file| load_tex_r8(&dir.join(file))).map(|tex| (tex, glow_count));
    // Baked glows with a texture outside of glow_texture_count are not shown (see EnvRuntime).

    // Sprites of the player platform (without texture they are not shown).
    let tex_particle_textures = pack.tex_particles.iter().map(|tp| Some(&tp.tex).filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_r8(&dir.join(file)))).collect();
    if pack.characters.as_ref().is_some_and(|characters| !characters.is_valid(pack.anim_nodes.len(), pack.renderers.len(), pack.tubes.len(), pack.sprite_lights.len())) {
        return Err("Environment characters are invalid".to_string());
    }
    if pack.video.as_ref().is_some_and(|video| video.mesh as usize >= pack.meshes.len()) {
        return Err("Environment video is invalid".to_string());
    }
    let shard_texture = pack.characters.as_ref().and_then(|characters| characters.shard_texture()).filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_r8(&dir.join(file)));
    let sprite_textures = pack.sprite_lights.iter().map(|sprite| Some(&sprite.tex).filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_r8(&dir.join(file)))).collect();

    let load_rgba = |file: &String| Some(file).filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains("..")).and_then(|file| load_tex_rgba(&dir.join(file)));
    let fire_textures = pack.fire_mats.iter().map(|mat| load_rgba(&mat.tex)).collect();
    let spectro_masks = pack.renderers.iter().map(|renderer| renderer.spectro.as_ref().and_then(|spectro| spectro.mask.as_ref()).and_then(&load_rgba)).collect();
    let texmesh_len = pack.renderers.iter().filter_map(|renderer| renderer.texmesh.as_ref()).map(PackTexMesh::get_layer_len).max().unwrap_or(0);
    let texmesh_texture = pack.texmesh_tex.as_ref().filter(|file| !file.is_empty() && !file.contains(['/', '\\']) && !file.contains(".."))
        .and_then(|file| load_texmesh_texture(&dir.join(file))).filter(|texture| texture.layer_count >= texmesh_len);
    let lightning_texture = pack.lightning_tex.as_ref().and_then(|tex| load_rgba(&tex.tex));

    // Mesh colliders refer to the triangles of colliders.bin (without it they have no triangles;
    // they are kept, the float FX targets refer to the colliders by index).
    let collider_tris = if pack.colliders.iter().any(|collider| collider.kind == PackColliderKind::Mesh) {
        load_collider_tris(&dir.join("colliders.bin")).unwrap_or_default()
    } else {
        Vec::new()
    };
    for collider in pack.colliders.iter_mut() {
        if collider.kind == PackColliderKind::Mesh && (collider.tri_start as usize + collider.tri_count as usize) > collider_tris.len() {
            collider.tri_start = 0;
            collider.tri_count = 0;
        }
    }

    // Texture layers of the surfaces must exist.

    let layer_count = textures_opt.as_ref().map_or(0, |textures| textures.layer_count);
    let mats = pack.renderers.iter().filter_map(|renderer| renderer.mat.as_ref()).chain(pack.rings.iter().flat_map(|ring_set| ring_set.meshes.iter().filter_map(|mesh| mesh.mat.as_ref()))).chain(pack.mesh_particles.iter().map(|particles| &particles.mat));
    for mat in mats {
        if mat.dirt.is_some_and(|dirt| dirt.tex >= layer_count) || mat.emission.as_ref().is_some_and(|emission| emission.layers().any(|layer| layer >= layer_count)) {
            return Err("Environment refers to unknown texture".to_string());
        }
    }

    // Clips of the song start, end and fail (missing files are skipped).
    let read_clips = |names: &[String]| -> Vec<std::sync::Arc<[u8]>> {
        names.iter().filter_map(|name| fs::read(dir.join(name)).ok()).map(std::sync::Arc::from).collect()
    };
    let song_clips = match &pack.song_audio {
        Some(audio) => [read_clips(&audio.start), read_clips(&audio.finished), read_clips(&audio.failed)],
        None => [Vec::new(), Vec::new(), Vec::new()],
    };

    Ok(PackData {
        pack,
        vertex_data,
        index_data,
        lightmaps,
        probes,
        textures_opt,
        noise_opt,
        glow_opt,
        sprite_textures,
        tex_particle_textures,
        shard_texture,
        dir: dir.to_path_buf(),
        collider_tris,
        song_clips,
        fire_textures,
        lightning_texture,
        spectro_masks,
        texmesh_texture,
    })
}

// Texture array of the textured meshes ("RTX6", see the importer): width, height, mip count, layer
// count, linear R8 data layer by layer, each with all mip levels.
fn load_texmesh_texture(path: &Path) -> Option<TexMeshTexture> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 20 || &bin[0..4] != b"RTX6" {
        return None;
    }

    let u = |offset: usize| Some(u32::from_le_bytes(bin[offset..offset + 4].try_into().ok()?));
    let (width, height, mip_count, layer_count) = (u(4)?, u(8)?, u(12)?, u(16)?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || mip_count == 0 || mip_count > 32 - width.max(height).leading_zeros() || !(1..=256).contains(&layer_count) {
        return None;
    }

    let len: usize = (0..mip_count).map(|mip| (width >> mip).max(1) as usize * (height >> mip).max(1) as usize).sum::<usize>() * layer_count as usize;
    let data = bin[20..].to_vec();
    (data.len() == len).then_some(TexMeshTexture {
        width,
        height,
        mip_count,
        layer_count,
        data,
    })
}

// RGBA texture file ("RTX5", see the importer): width, height, mip count, linear RGBA8 data of all
// mip levels.
fn load_tex_rgba(path: &Path) -> Option<RgbaTexture> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 16 || &bin[0..4] != b"RTX5" {
        return None;
    }

    let width = u32::from_le_bytes(bin[4..8].try_into().ok()?);
    let height = u32::from_le_bytes(bin[8..12].try_into().ok()?);
    let mip_count = u32::from_le_bytes(bin[12..16].try_into().ok()?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || mip_count == 0 || mip_count > 32 - width.max(height).leading_zeros() {
        return None;
    }

    let len: usize = (0..mip_count).map(|mip| (width >> mip).max(1) as usize * (height >> mip).max(1) as usize * 4).sum();
    let data = bin[16..].to_vec();
    (data.len() == len).then_some(RgbaTexture {
        width,
        height,
        mip_count,
        data,
    })
}

// 8-bit texture file ("RTX1", see the importer): width, height, mip count, R8 data of all mip levels.
pub fn load_tex_r8(path: &Path) -> Option<TexData> {
    let bin = fs::read(path).ok()?;
    if bin.len() < 16 || &bin[0..4] != b"RTX1" {
        return None;
    }

    let width = u32::from_le_bytes(bin[4..8].try_into().ok()?);
    let height = u32::from_le_bytes(bin[8..12].try_into().ok()?);
    let mip_count = u32::from_le_bytes(bin[12..16].try_into().ok()?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || mip_count == 0 || mip_count > 32 - width.max(height).leading_zeros() {
        return None;
    }

    let len: usize = (0..mip_count).map(|mip| (width >> mip).max(1) as usize * (height >> mip).max(1) as usize).sum();
    let data = bin[16..].to_vec();
    (data.len() == len).then_some(TexData {
        width,
        height,
        mip_count,
        data,
    })
}

#[cfg(test)]
mod fire_tests {
    use super::*;

    #[test]
    fn fire_of_the_importer() {
        let fire: PackFire = serde_json::from_str(r#"{"kind": "continuous", "group": 38, "element": 0, "renderers": [{"mesh": 11, "mat": 1, "pos": [0, 0, 4.7], "rot": [0, 0, 0, 1], "scale": [12.5, 12.5, 10], "anim": 572}], "fade_in": 0.3, "fade_out": 0.4, "sustain": 2.0, "curve": [[0, 1, 0, 0]], "bloom_curve": [[0, 0, 1.9, 1.9]], "light": {"id": 376, "color": [1, 0.3, 0]}, "lit": {"renderers": [212], "emission": true, "color": [3, 1, 0, 1]}}"#).unwrap();
        assert_eq!(fire.kind, PackFireKind::Continuous);
        assert_eq!((fire.renderers[0].anim, fire.renderers[0].group), (572, -1));

        let mat: PackFireMat = serde_json::from_str(r#"{"tex": "fire_0.tex", "rows_main": 1024, "rows_gradient": 64, "cols": 16.0, "rows": 4.0, "nonloop": 31.5, "speed": 12.0, "alpha_mul": 1.0, "intensity": 1.0, "gradient": [0.5, 0.0], "blend": true, "vertex_alpha": true, "square_alpha": true, "billboard_y": false, "white_boost": 0.0, "time_offset": 0.0, "dissolve": [0.0, 0.0, 1.0, 0.0, 1.0, 1.0]}"#).unwrap();
        assert!(mat.dissolve.is_some() && mat.blend);
    }
}

#[cfg(test)]
mod logo_tests {
    use super::*;

    #[test]
    fn logo_sprite_and_flicker() {
        // As written by the importer for the menu logo: a sprite without a light, added with the
        // white boost, and the flickering E.
        let sprite: PackSpriteLight = serde_json::from_str(r#"{"tex": "sprite_logoe.tex", "pos": [0, 26.1, 19], "rot": [0, 0, 0, 1], "size": [5.8, 5.8], "pivot": [0.5, 0.5], "color": [1, 0, 0, 1], "blend": "add", "boost": [1.0, 0.1]}"#).unwrap();
        assert!(sprite.light.is_none());
        assert_eq!(sprite.blend, SpriteBlend::Add);
        assert_eq!(sprite.boost, Some([1.0, 0.1]));

        let feet: PackSpriteLight = serde_json::from_str(r#"{"tex": "sprite_feeticon.tex", "pos": [0, 0, 0], "rot": [0, 0, 0, 1], "size": [1, 1], "pivot": [0.5, 0.5], "color": [1, 1, 1, 1], "light": {"id": 5, "intensity": 1, "min_alpha": 0, "multiply_color_by_alpha": 0, "set_color_only": false, "set_alpha_only": false, "hide_if_alpha_out_of_range": false, "hide_alpha_range": [0, 1]}}"#).unwrap();
        assert_eq!(feet.blend, SpriteBlend::Premul);
        assert_eq!(feet.light.map(|light| light.id), Some(5));

        let flicker: PackFlicker = serde_json::from_str(r#"{"light_id": 1004, "sprite": 2, "on_delay": [0.05, 0.8], "off_delay": [0.05, 0.15], "emit": [2, 7], "sparks": [{"pos": [0, 26, 20], "dir": [-0.7, 0, 0.7], "angle": 75, "radius": 0.01, "life": [0.2, 0.4], "speed": [5, 10], "size": 0.05, "gravity": 9.81, "color": [1, 0.03, 0.03, 1], "alpha_keys": [[0, 1], [1, 0]], "velocity_scale": 0.07, "length_scale": 0.5}]}"#).unwrap();
        assert_eq!(flicker.sparks.len(), 1);
        assert_eq!(flicker.emit, [2, 7]);

        let tube: PackTube = serde_json::from_str(r#"{"light_id": 1003, "pos": [0, 26, 14.8], "rot": [0, 0, 0, 1], "length": 11.95, "width": 1.2, "mesh": false}"#).unwrap();
        assert!(!tube.mesh);
    }
}
