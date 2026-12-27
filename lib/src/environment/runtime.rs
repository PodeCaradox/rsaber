// Creates the models of an imported environment and animates them according
// to the events of the map: light switches, rotating lasers and track lane rings.
// The moving effects follow Beat Saber (LightPairRotationEventEffect, LightRotationEventEffect,
// TrackLaneRingsManager, TrackLaneRingsRotationEffect(Spawner), TrackLaneRingsPositionStepEffectSpawner)
// and are simulated frame by frame like there.

use std::array;
use std::collections::HashMap;
use std::rc::Rc;

use cgmath::{Deg, ElementWise, InnerSpace, One, Quaternion, Rad, Rotation3, Vector3, Zero};

use crate::environment::carphys::{self, CarPose, CarSim, MovementSim};
use crate::environment::characters::{CharacterPath, Characters, PackCharacters, SpawnerView};
use crate::animcurve::{self, Key};
use crate::environment::collision::{Collider, ColliderMesh, ColliderShape, ColliderXf, Colliders, look_rotation_rs, reflect};
use crate::environment::evswitch::EventSwitches;
use crate::environment::fire::{FireEffect, FireKind, FireState, Flipbook, billboard_up};
use crate::environment::fogenv::{self, BakedAvail, EmissionLight, FogEnv, Prepass, SurfaceMat};
use crate::environment::fx::{FxRenderer, FxState};
use crate::environment::lookup::Lookup;
use crate::environment::meshparticles::{MeshParticleNoise, MeshParticleParam, MeshParticles, Range};
use crate::environment::lightning::{Lightning, Noise, Transform};
use crate::environment::lightgroups::{self, ColorEvent, RotationEvent, TranslationEvent};
use crate::environment::lightshow::{EnvPalette, LightShow, Rgba, filter_events};
use crate::environment::pack::{AnimWrap, Pack, PackAnimNode, PackFireKind, PackFireMat, PackFog, PackMeshParticles, PackColliderKind, PackCollision, PackCollisionHit, PackReflection, PackData, PackFlicker, PackGroup, PackMat, PackRingSet, PackSchemeColor, PackTube, SpriteBlend};
use crate::environment::particles::{ParticleSystem, TexParticleSystem, mix_light_colors};
use crate::environment::pack::{PackMaterialLightMix, PackParticleDriver, PackRenderer, PackTexMesh};
use crate::environment::texmesh::{self, GlowFx, TexSwitch};
use crate::environment::matlights::LightMix;
use crate::environment::video::{CoverImage, VideoScreen};
use crate::lightbox::EventBoxGroup;
use crate::render::fog::{FogSharedRc, FogStrip};
use crate::render::model::{Color, ENVLIT_FX_SLOTS, glow_tex_trims, ENVGLOW_ALPHA_WIDTH, ENVGLOW_BILLBOARD, ENVGLOW_SQUARE_ALPHA, ENVGLOW_WHITE_BOOST, EnvGlow, EnvGlowParam, EnvGlowShape, EnvGlowMesh, EnvGlowMeshParam, TexData, EnvLitMesh, EnvLitMeshParam, EnvMesh, EnvMeshData, EnvMeshParam, ModelRegistry, PhongParam, RectGlow, RectGlowParam, SpriteLightDyn, create_sprite_light, sprite_light_slots, TubeLight, linear_to_srgb, TubeLightParam, srgb_to_linear, SpectroBar, SpectroBarParam, SpriteLight, SpriteLightParam, ENVLIT_FX_DISTORTION_STRENGTH, ENVLIT_FX_TEXMESH_MASK, ENVLIT_FX_TIME_OFFSET, EnvFx, EnvFxParam, EnvFxData, EnvFxLook, EnvFxPart, TexMesh, TexMeshData, TexMeshParam, TexMeshPart, TexMeshTexture, InstShaderType, RgbaTexture, FIRE_SQUARE_ALPHA, FIRE_VERTEX_ALPHA};
use crate::settings::EnvEffects;

const ENV_PHONG_PARAM: PhongParam = PhongParam::new(0.6, 0.5, 0.25, 24.0);

const TUBE_GAIN: f32 = 0.55; // Brightness of light tubes.
const TUBE_GLOW: f32 = 0.55; // Intensity of the glow around light tubes.
const SURFACE_GAIN: f32 = 0.12; // How much the lights color the surfaces (approximation of baked lighting).
const MIN_VISIBLE: f32 = 0.004;
const GLOW_GAIN: f32 = 0.8; // Brightness of meshes glowing in the color of a light.

const CAR_JUMP_VELOCITY: f32 = 2.0; // [m/s]
const G: f32 = 9.81; // [m/s2]

// Beat Saber simulates the rings in FixedUpdate (fixed timestep of the project: 1/30 s) and
// interpolates the ring transforms in LateUpdate.
const FIXED_DT: f32 = 1.0 / 30.0; // [s]
const MAX_FRAME_DT: f32 = 0.3; // [s] Unity: maximum allowed timestep
const RIBBON_PADDING: f32 = 9.0; // The ribbons of BTS move their texture by less than this.
const ROTATION_SPEED_SCALE: f32 = 20.0; // [deg/s] per event value

// Surface of the environment: Beat Saber shading (if the pack has the material) or the
// approximation of older packs.
enum Surface {
    Phong(Rc<EnvMesh>),
    Lit(Rc<EnvLitMesh>, Rc<SurfaceMat>),
    None, // Drawn by an effect (LightningInst, SpectroInst).
}

impl Surface {
    fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        match self {
            Surface::Phong(model) => model.set_transform(scale, rot, pos),
            Surface::Lit(model, _) => model.set_transform(scale, rot, pos),
            Surface::None => (),
        }
    }

    fn set_visible(&self, visible: bool) {
        match self {
            Surface::Phong(model) => model.set_visible(visible),
            Surface::Lit(model, _) => model.set_visible(visible),
            Surface::None => (),
        }
    }

    // Emission color set by float FX events (only lit surfaces, AlphaFloatFxGroupEffectTarget).
    fn set_emission(&self, emission: &[f32; 4]) {
        if let Surface::Lit(model, _) = self {
            model.set_emission(emission);
        }
    }

    // The alpha of the emission times factor (cubes moved by a 3D texture, see lookup.rs).
    fn scale_emission(&self, factor: f32, states: &[Rgba]) {
        if let Surface::Lit(model, mat) = self {
            let [r, g, b, a] = mat.emission(states);
            model.set_emission(&[r, g, b, a * factor]);
        }
    }

    // Color of the private point light or rim light (linear, alpha).
    fn set_second_color(&self, color: &[f32; 4]) {
        if let Surface::Lit(model, mat) = self && let Some(color) = mat.second_color(color) {
            model.set_reflection(&color);
        }
    }

    // Material properties set by float FX events (only lit surfaces, see FxState).
    fn set_fx(&self, props: &[u32; ENVLIT_FX_SLOTS], values: &[Option<f32>; ENVLIT_FX_SLOTS]) {
        if let Surface::Lit(model, _) = self {
            let mut active = [0u32; ENVLIT_FX_SLOTS];
            for (index, (prop, value_opt)) in props.iter().zip(values.iter()).enumerate() {
                if let Some(value) = value_opt {
                    active[index] = *prop;
                    model.set_fx(index, *value);
                }
            }
            model.set_fx_slots(&active);
        }
    }

    fn update_color(&self, base: &[f32; 3], lights: &[(usize, f32)], states: &[Rgba]) {
        match self {
            Surface::Phong(model) => model.set_color(&Color(lit_color(base, lights, states))),
            Surface::Lit(model, mat) => {
                model.set_color(&mat.color(states));
                model.set_reflection(&mat.reflection(lights, states));
                model.set_emission(&mat.emission(states));
            },
            Surface::None => (),
        }
    }
}

struct RendererInst {
    model: Surface,
    base: [f32; 3],
    lights: Box<[(usize, f32)]>, // (slot index, weight)
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
    group_opt: Option<usize>,
    anim_opt: Option<usize>, // Transform is relative to this animated node.
}

// Fire (see fire.rs).
struct FireInst {
    effect: FireEffect,
    renderers: Box<[FireRenderer]>,
    light_opt: Option<(usize, [f32; 3])>, // (slot index, linear color)
    lit_opt: Option<FireLit>,
}

struct FireRenderer {
    model: Rc<EnvFx>,
    mat: Rc<FireMat>,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
    group_opt: Option<usize>,
    anim_opt: Option<usize>,
}

struct FireLit {
    renderers: Box<[(usize, bool)]>, // (renderer, emission or its private point light, see PackMat::light2)
    color: [f32; 4], // Gamma
}

struct FireMat {
    flipbook: Flipbook,
    split: f32, // Part of the texture height with the flipbook, the rest is the color gradient.
    half_texel: f32, // of the gradient (in its v)
    gradient: [f32; 2],
    alpha_mul: f32,
    intensity: f32,
    white_boost: f32,
    time_offset: f32,
    flags: u32,
    dissolve: [f32; 4],
    billboard_y: bool,
}

impl FireMat {
    fn new(mat: &PackFireMat) -> Self {
        let mut flags = 0;
        if mat.vertex_alpha {
            flags |= FIRE_VERTEX_ALPHA;
        }
        if mat.square_alpha {
            flags |= FIRE_SQUARE_ALPHA;
        }

        Self {
            flipbook: Flipbook { cols: mat.cols, rows: mat.rows, nonloop: mat.nonloop, speed: mat.speed, blend: mat.blend },
            split: mat.rows_main as f32 / (mat.rows_main + mat.rows_gradient) as f32,
            half_texel: 0.5 / mat.rows_gradient as f32,
            gradient: mat.gradient,
            alpha_mul: mat.alpha_mul,
            intensity: mat.intensity,
            white_boost: mat.white_boost,
            time_offset: mat.time_offset,
            flags,
            // saturate((dot(pos, axis) - offset) * sign * width + 0.5)
            dissolve: match mat.dissolve {
                Some([x, y, z, offset, width, invert]) => {
                    let k = if invert > 0.5 { -width } else { width };
                    let axis = Vector3::new(x, y, z) / Vector3::new(x, y, z).magnitude().max(1.0e-6);
                    [axis.x * k, axis.y * k, axis.z * k, 0.5 - offset * k]
                },
                None => [0.0, 0.0, 0.0, 1.0],
            },
            billboard_y: mat.billboard_y,
        }
    }

    fn get_look(&self, state: &FireState, ts: f32) -> EnvFxLook {
        let (offset, weights) = self.flipbook.eval(ts + self.time_offset - state.start);
        // _SongTime.x is the song time / 20.
        let gradient = (self.gradient[0] + self.gradient[1] * (ts + self.time_offset) * 0.05).rem_euclid(1.0).clamp(self.half_texel, 1.0 - self.half_texel);

        // See pn_fire.wgsl.
        [
            [1.0 / self.flipbook.cols, self.split / self.flipbook.rows, offset[0], offset[1] * self.split],
            weights,
            [self.intensity, self.intensity, self.intensity, state.alpha],
            [self.alpha_mul, self.split + gradient * (1.0 - self.split), self.white_boost, self.flags as f32],
            self.dissolve,
        ]
    }
}

// Lightning, see lightning.rs. Its pack renderer has no model (Surface::None).
struct LightningInst {
    model: Rc<EnvFx>,
    lightning: Lightning,
    fog_opt: Option<Lightning>, // Material in the bloom pre-pass
    renderer: usize, // Transform, float FX, event switches
    target: Vector3<f32>,
    target_group_opt: Option<usize>,
    target_anim_opt: Option<usize>,
    slot_opt: Option<usize>,
    intensity: f32,
}

// Mesh particles started by an event (see meshparticles.rs), one model per possible particle.
struct MeshParticlesInst {
    event: i32,
    particles: MeshParticles,
    models: Box<[Surface]>,
    visible: std::cell::Cell<usize>, // Models which are visible, the first ones.
}

impl MeshParticlesInst {
    fn update(&mut self, dt: f32, states: &[Rgba]) {
        self.particles.update(dt);

        let mut count = 0;
        for (model, (scale, rot, pos)) in self.models.iter().zip(self.particles.get_transforms()) {
            model.update_color(&[0.0; 3], &[], states);
            model.set_transform(&scale, &rot, &pos);
            if count >= self.visible.get() {
                model.set_visible(true);
            }
            count += 1;
        }
        for model in self.models.iter().take(self.visible.get()).skip(count) {
            model.set_visible(false);
        }
        self.visible.set(count);
    }
}

fn create_mesh_particles(pack: &PackMeshParticles) -> MeshParticles {
    let range = |v: &[f32; 2]| Range(v[0], v[1]);
    let ranges = |v: &[[f32; 2]; 3]| [range(&v[0]), range(&v[1]), range(&v[2])];
    let quat = |v: &[f32; 4]| Quaternion::new(v[3], v[0], v[1], v[2]);
    let keys = |keys: &[[f32; 4]]| -> Box<[Key]> { keys.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])).collect() };

    MeshParticles::new(MeshParticleParam {
        max: pack.max,
        count: pack.count,
        life: pack.life,
        speed: range(&pack.speed),
        size: ranges(&pack.size),
        uniform: pack.uniform,
        start_rot: ranges(&pack.start_rot),
        rot_speed: ranges(&pack.rot_speed),
        velocity: ranges(&pack.velocity),
        speed_mod: [keys(&pack.speed_mod[0]), keys(&pack.speed_mod[1])],
        gravity: pack.gravity,
        radius: pack.radius,
        angle: pack.angle.to_radians(),
        shape_rot: quat(&pack.shape_rot),
        noise_opt: pack.noise.as_ref().map(|noise| MeshParticleNoise {
            strength: noise.strength,
            frequency: noise.frequency,
            scroll: noise.scroll,
            octaves: noise.octaves.min(4),
            octave_mul: noise.octave_mul,
            octave_scale: noise.octave_scale,
            position: noise.position,
            rotation: noise.rotation,
        }),
        system_rot: quat(&pack.rot),
        system_pos: Vector3::from(pack.pos),
    })
}

// Equalizer (pn_spectro.wgsl). Its pack renderer has no model (Surface::None).
struct SpectroInst {
    renderer: usize, // Transform, event switches
    parts: Box<[(Rc<EnvFx>, [Option<usize>; 4])]>, // (model, light slots)
    params: [f32; 4],
    alpha_mul: f32,
}

// The parts (mesh, texture) of the effect meshes.
struct EnvFxParts {
    data: Rc<EnvFxData>,
    fires: Vec<(u32, u32)>, // (mesh, fire material)
    lightnings: Vec<u32>, // Mesh
    spectros: Vec<(usize, usize)>, // (pack renderer, part of the equalizer)
}

impl EnvFxParts {
    // None without effect meshes.
    fn new(pack: &Pack, vertex_data: &[u8], index_data: &[u8], fire_textures: Vec<Option<RgbaTexture>>, lightning_texture: Option<RgbaTexture>, spectro_masks: Vec<Option<RgbaTexture>>) -> Option<Self> {
        const VERTEX_SIZE: usize = 44; // VertexPosNormalExt

        // Every fire material needs its texture.
        let mut textures: Vec<RgbaTexture> = fire_textures.into_iter().collect::<Option<Vec<_>>>().unwrap_or_default();
        let mut fires: Vec<(u32, u32)> = pack.fires.iter().flat_map(|fire| fire.renderers.iter().map(|renderer| (renderer.mesh, renderer.mat))).filter(|(_, mat)| (*mat as usize) < textures.len()).collect();
        fires.sort_unstable();
        fires.dedup();

        let mut lightnings: Vec<u32> = pack.renderers.iter().filter(|renderer| renderer.lightning.is_some() && lightning_texture.is_some()).map(|renderer| renderer.mesh).collect();
        lightnings.sort_unstable();
        lightnings.dedup();
        let lightning_index = textures.len();
        textures.extend(lightning_texture);

        let part = |mesh: u32, texture: usize, shader: InstShaderType| {
            let mesh = &pack.meshes[mesh as usize];
            let (vertex_start, index_start) = (mesh.vertex_start as usize, mesh.index_start as usize);
            EnvFxPart {
                vertex_data: vertex_data[vertex_start * VERTEX_SIZE..(vertex_start + mesh.vertex_count as usize) * VERTEX_SIZE].to_vec(),
                index_data: index_data[index_start * 2..(index_start + mesh.index_count as usize) * 2].to_vec(),
                texture,
                shader,
            }
        };
        // Equalizers: each with its mask, white without one.
        let mut spectros = Vec::new();
        let mut spectro_parts = Vec::new();
        for ((index, renderer), mask) in pack.renderers.iter().enumerate().zip(spectro_masks) {
            let Some(spectro) = &renderer.spectro else {
                continue;
            };
            let texture = textures.len();
            textures.push(mask.unwrap_or_else(|| RgbaTexture { width: 1, height: 1, mip_count: 1, data: vec![255; 4] }));
            for (part_index, spectro_part) in spectro.parts.iter().enumerate() {
                spectros.push((index, part_index));
                spectro_parts.push(part(spectro_part.mesh, texture, if spectro.max { InstShaderType::SpectroMax } else { InstShaderType::SpectroAdd }));
            }
        }

        let parts: Vec<EnvFxPart> = fires.iter().map(|(mesh, mat)| part(*mesh, *mat as usize, InstShaderType::Fire))
            .chain(lightnings.iter().map(|mesh| part(*mesh, lightning_index, InstShaderType::Lightning))).chain(spectro_parts).collect();

        (!parts.is_empty()).then(|| Self {
            data: Rc::new(EnvFxData::new(&parts, textures)),
            fires,
            lightnings,
            spectros,
        })
    }

    fn create_fire(&self, model_reg: &mut ModelRegistry, mesh: u32, mat: u32) -> Option<Rc<EnvFx>> {
        let part = self.fires.binary_search(&(mesh, mat)).ok()?;
        Some(self.create(model_reg, part))
    }

    fn create_lightning(&self, model_reg: &mut ModelRegistry, mesh: u32) -> Option<Rc<EnvFx>> {
        let part = self.fires.len() + self.lightnings.binary_search(&mesh).ok()?;
        Some(self.create(model_reg, part))
    }

    fn create_spectro(&self, model_reg: &mut ModelRegistry, pack_renderer: usize, spectro_part: usize) -> Option<Rc<EnvFx>> {
        let part = self.fires.len() + self.lightnings.len() + self.spectros.binary_search(&(pack_renderer, spectro_part)).ok()?;
        Some(self.create(model_reg, part))
    }

    fn create(&self, model_reg: &mut ModelRegistry, part: usize) -> Rc<EnvFx> {
        let model = model_reg.create(EnvFxParam::new(Rc::clone(&self.data), part as u16));
        model.set_visible(false);
        model
    }
}

fn create_light_mix(mix: &PackMaterialLightMix, get_slot: &dyn Fn(i32) -> Option<usize>) -> LightMix {
    LightMix {
        lights: Box::from_iter(mix.lights.iter().map(|(id, intensity)| (get_slot(*id), *intensity))),
        intensity: mix.intensity,
        max_intensity: mix.max_intensity,
        multiply_color_by_alpha: mix.multiply_color_by_alpha,
        add: mix.mix_type == 1,
        set_alpha_only: mix.set_alpha_only,
        alpha_into_color: mix.alpha_into_color,
        set_color_only: mix.set_color_only,
        base: mix.base,
        multiplier: mix.multiplier,
        multiply_with_alpha: mix.multiply_with_alpha,
    }
}

// Textured mesh, see texmesh.rs. Its pack renderer has no model (Surface::None).
struct TexMeshInst {
    model: Rc<TexMesh>,
    renderer: usize, // Transform, float FX, event switches
    pack: PackTexMesh,
    color: [f32; 4], // Linear, alpha (if not set by lights)
    light_opt: Option<EmissionLight>,
    mix_opt: Option<LightMix>, // MaterialLightWithIds on _Color
    second_opt: Option<([f32; 4], Option<EmissionLight>)>, // Second color of a glow, set by a light
    switch_opt: Option<TexSwitch>,
}

// The parts (mesh, shader) of the textured meshes.
struct TexMeshParts {
    data: Rc<TexMeshData>,
    parts: Vec<(u32, u32, u8)>, // (mesh, kind, culled faces), see texmesh_part().
}

// Key of the part of a textured mesh. A negative scale turns the faces around.
fn texmesh_part(renderer: &PackRenderer) -> Option<(u32, u32, u8)> {
    let texmesh = renderer.texmesh.as_ref()?;
    let cull = texmesh.glow.as_ref().map_or(0, |glow| glow.cull);
    let mirrored = renderer.scale[0] * renderer.scale[1] * renderer.scale[2] < 0.0;
    Some((renderer.mesh, texmesh.kind, if mirrored && (1..=2).contains(&cull) { 3 - cull } else { cull }))
}

impl TexMeshParts {
    // None without textured meshes.
    fn new(pack: &Pack, vertex_data: &[u8], index_data: &[u8], texture: TexMeshTexture) -> Option<Self> {
        const VERTEX_SIZE: usize = 44; // VertexPosNormalExt

        let mut parts: Vec<(u32, u32, u8)> = pack.renderers.iter().filter_map(texmesh_part).collect();
        parts.sort_unstable();
        parts.dedup();

        let mesh_parts: Vec<TexMeshPart> = parts.iter().map(|part @ (mesh, kind, cull)| {
            let curved = pack.renderers.iter().any(|renderer| texmesh_part(renderer).as_ref() == Some(part) && renderer.texmesh.as_ref().and_then(|texmesh| texmesh.glow.as_ref()).is_some_and(|glow| glow.curve));
            let mesh = &pack.meshes[*mesh as usize];
            let (vertex_start, index_start) = (mesh.vertex_start as usize, mesh.index_start as usize);
            let vertex_data = vertex_data[vertex_start * VERTEX_SIZE..(vertex_start + mesh.vertex_count as usize) * VERTEX_SIZE].to_vec();
            let bounds_opt = curved.then(|| texmesh::curved_bounds(vertex_data.chunks_exact(VERTEX_SIZE).map(|vertex| {
                let f = |offset: usize| f32::from_le_bytes([vertex[offset], vertex[offset + 1], vertex[offset + 2], vertex[offset + 3]]);
                Vector3::new(f(0), f(4), f(8))
            })));
            TexMeshPart {
                vertex_data,
                index_data: index_data[index_start * 2..(index_start + mesh.index_count as usize) * 2].to_vec(),
                shader: texmesh::shader_of(*kind),
                cull_opt: match cull {
                    1 => Some(wgpu::Face::Front),
                    2 => Some(wgpu::Face::Back),
                    _ => None,
                },
                bounds_opt,
            }
        }).collect();

        (!parts.is_empty()).then(|| Self {
            data: Rc::new(TexMeshData::new(&mesh_parts, texture)),
            parts,
        })
    }
}

fn create_texmeshes(model_reg: &mut ModelRegistry, pack: &Pack, parts: &TexMeshParts, get_slot: &dyn Fn(i32) -> Option<usize>, fx_renderers: &[FxRenderer], events: &[(f32, i32, i32)]) -> Box<[TexMeshInst]> {
    // Back to front from the player, the edges of the crowd are blended.
    let mut order: Vec<(usize, f32)> = pack.renderers.iter().enumerate().filter(|(_, renderer)| renderer.texmesh.is_some()).map(|(index, renderer)| (index, to_vec(&renderer.pos).magnitude2())).collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));

    order.into_iter().filter_map(|(pack_index, _)| {
        let pack_renderer = &pack.renderers[pack_index];
        let pack_texmesh = pack_renderer.texmesh.as_ref()?;
        let Some(FxRenderer::Lit(renderer)) = fx_renderers.get(pack_index) else {
            return None;
        };
        let part = parts.parts.binary_search(&texmesh_part(pack_renderer)?).ok()?;
        let glow_opt = pack_texmesh.glow.as_ref().filter(|_| pack_texmesh.kind == texmesh::TEXMESH_KIND_GLOW);
        let model = model_reg.create(TexMeshParam::new(Rc::clone(&parts.data), part as u16, glow_opt.map(|glow| texmesh::glow_variant(pack_texmesh, glow))));
        model.set_visible(false);

        Some(TexMeshInst {
            model,
            renderer: *renderer,
            pack: pack_texmesh.clone(),
            color: texmesh::base_color(pack_texmesh),
            light_opt: pack_texmesh.light.and_then(|light| EmissionLight::new(light, get_slot)),
            mix_opt: pack.material_light_mixes.iter().find(|mix| mix.renderers.contains(&(pack_index as u32))).map(|mix| create_light_mix(mix, get_slot)),
            second_opt: glow_opt.and_then(|glow| glow.second.as_ref()).map(|second| (texmesh::linear_color(&second.color), second.light.and_then(|light| EmissionLight::new(light, get_slot)))),
            switch_opt: pack_texmesh.tex_switch.as_ref().map(|switch| TexSwitch::new(switch, events)),
        })
    }).collect()
}

fn create_lightning(model_reg: &mut ModelRegistry, pack: &Pack, parts: &EnvFxParts, get_slot: &dyn Fn(i32) -> Option<usize>, get_group: &dyn Fn(i32) -> Option<usize>, fx_renderers: &[FxRenderer], pack_index: usize) -> Option<LightningInst> {
    let pack_renderer = &pack.renderers[pack_index];
    let lightning = pack_renderer.lightning.as_ref()?;
    let Some(FxRenderer::Lit(renderer)) = fx_renderers.get(pack_index) else {
        return None;
    };
    let noise = |v: &[f32; 3]| Noise { scale: v[0], speed: v[1], strength: v[2] };

    Some(LightningInst {
        model: parts.create_lightning(model_reg, pack_renderer.mesh)?,
        lightning: Lightning {
            extrude: lightning.extrude,
            small: noise(&lightning.small),
            big: noise(&lightning.big),
            x_strength: lightning.x_strength,
            edge_fade: lightning.edge_fade,
            color_boost: lightning.color_boost,
            white_boost: lightning.white_boost,
            time_offset_opt: lightning.time_offset,
        },
        fog_opt: lightning.fog.as_ref().map(|fog| Lightning {
            extrude: fog.extrude,
            small: noise(&fog.small),
            big: noise(&fog.big),
            x_strength: fog.x_strength,
            edge_fade: fog.edge_fade,
            color_boost: fog.color_boost,
            white_boost: fog.white_boost,
            time_offset_opt: lightning.time_offset,
        }),
        renderer: *renderer,
        target: to_vec(&lightning.target),
        target_group_opt: get_group(lightning.target_group),
        target_anim_opt: usize::try_from(lightning.target_anim).ok(),
        slot_opt: get_slot(lightning.light.0),
        intensity: lightning.light.1,
    })
}

#[expect(clippy::too_many_arguments)]
fn create_fires(
    model_reg: &mut ModelRegistry,
    pack: &Pack,
    parts: &EnvFxParts,
    group_events: &lightgroups::LightGroupEvents,
    get_slot: &dyn Fn(i32) -> Option<usize>,
    get_group: &dyn Fn(i32) -> Option<usize>,
    fx_renderers: &[FxRenderer],
) -> Box<[FireInst]> {
    let mats: Vec<Rc<FireMat>> = pack.fire_mats.iter().map(|mat| Rc::new(FireMat::new(mat))).collect();
    let to_keys = |keys: &[[f32; 4]]| -> Box<[Key]> { keys.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])).collect() };

    Box::from_iter(pack.fires.iter().filter_map(|fire| {
        // Without events the fire never burns.
        let events = lightgroups::get_brightnesses(group_events.colors.get(&(fire.group, fire.element))?);
        let kind = match fire.kind {
            PackFireKind::Burst => FireKind::Burst { fade_out: fire.fade_out },
            PackFireKind::Continuous => FireKind::Continuous { fade_in: fire.fade_in, fade_out: fire.fade_out, sustain: fire.sustain },
        };

        Some(FireInst {
            effect: FireEffect::new(kind, to_keys(&fire.curve), to_keys(&fire.bloom_curve), &events),
            renderers: Box::from_iter(fire.renderers.iter().filter_map(|renderer| {
                Some(FireRenderer {
                    model: parts.create_fire(model_reg, renderer.mesh, renderer.mat)?,
                    mat: Rc::clone(&mats[renderer.mat as usize]),
                    scale: to_vec(&renderer.scale),
                    rot: to_quat(&renderer.rot),
                    pos: to_vec(&renderer.pos),
                    group_opt: get_group(renderer.group),
                    anim_opt: usize::try_from(renderer.anim).ok(),
                })
            })),
            light_opt: fire.light.as_ref().and_then(|light| get_slot(light.id).map(|slot| (slot, light.color.map(srgb_to_linear)))),
            lit_opt: fire.lit.as_ref().map(|lit| FireLit {
                renderers: Box::from_iter(lit.renderers.iter().filter_map(|pack_index| {
                    let Some(FxRenderer::Lit(index)) = fx_renderers.get(*pack_index as usize) else {
                        return None;
                    };
                    Some((*index, lit.emission))
                })),
                color: lit.color,
            }),
        })
    }))
}

// Baked glow of a light tube (Beat Saber: TubeBloomPrePassLight._dynamic3SliceSprite), see
// p_envglow.wgsl.
struct BakedGlowInst {
    model: Rc<EnvGlow>,
    alpha_mul: f32, // _colorAlphaMultiplier * _fakeBloomIntensityMultiplier
    min_alpha: f32,
    offset: f32, // Origin of the sprite from the start of the tube along its axis [m]
}

impl BakedGlowInst {
    // Parametric3SliceSpriteController.Refresh: the color of the light, its alpha times
    // alphaMultiplier, at least minAlpha. pos: start of the tube.
    fn update(&self, state: &Rgba, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        self.update_collided(state, rot, pos, None);
    }

    // collision_opt: collision length from the start of the tube [m] (useCollision, see collision.rs).
    fn update_collided(&self, state: &Rgba, rot: &Quaternion<f32>, pos: &Vector3<f32>, collision_opt: Option<f32>) {
        self.model.set_collision(collision_opt.map(|length| length - self.offset));
        let alpha = (state[3] * self.alpha_mul).max(self.min_alpha);

        if alpha > 0.001 {
            self.model.set_color([state[0], state[1], state[2], alpha]);
            self.model.set_transform(rot, &(*pos + *rot * Vector3::new(0.0, 0.0, self.offset)));
            self.model.set_visible(true);
        } else {
            self.model.set_visible(false);
        }
    }

    fn hide(&self) {
        self.model.set_visible(false);
    }
}

// Baked glows of the tubes: used without the bloom post-processing (rsaber: setting "Bloom" off)
// or always (_forceUseBakedGlow), only with the look of Beat Saber (bloom fog).
struct BakedGlowCtx {
    tex_opt: Option<Rc<TexData>>,
    count: u32,
    trims: Vec<[f32; 2]>, // Zero texture v at the start and the end of each texture (glow_tex_trims())
    enabled: bool,
    post_bloom: bool,
}

struct TubeInst {
    model: Rc<TubeLight>,
    collision_opt: Option<TubeCollision>,
    glow_opt: Option<BakedGlowInst>,
    core: bool, // Tube core is drawn (otherwise only the baked glow).
    prepass: Prepass,
    slot_opt: Option<usize>,
    gain: f32,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
    group_opt: Option<usize>,
    anim_opt: Option<usize>,
}

// Laser shortened by the colliders (TubeBloomPrePassLightCollisionEffect, see collision.rs).
struct TubeCollision {
    origin: Vector3<f32>, // From the start of the tube, in its frame
    ray: Vector3<f32>, // Direction times the length of the ray, in the frame of the tube
    mask: u32,
    hit_opt: Option<HitPointInst>,
    collided: std::cell::Cell<bool>, // The last frame was cut (the core transform was changed).
}

// Laser reflected by colliders (TubeBloomPrePassLightReflectionEffect, see PackReflection).
struct ReflectInst {
    tube: usize, // Main tube
    origin: Vector3<f32>, // From the start of the main tube, in its frame
    dir: Vector3<f32>, // Normalized, in the frame of the main tube
    mask: u32,
    hit: TubeCollision, // Hit point of the main tube (only hit_opt is used)
    bounces: Box<[(usize, f32, TubeCollision)]>, // Tube, _center, hit point
}

// Pose of a tube set by a reflection for this frame (instead of its own).
#[derive(Clone, Copy)]
struct TubeForced {
    visible: bool,
    rot: Quaternion<f32>,
    pos: Vector3<f32>, // Start of the tube
    length: f32, // [m]
    frac_opt: Option<f32>, // Cut at frac * length (collision)
    state: Rgba, // Color of the light (bounces: the color of the main tube)
}

// Hit point of a laser: InstancedMaterialLightWithId with the intensity of the curve, the quad
// (a sprite of sprite_lights, Custom/CustomParticles blend One One).
struct HitPointInst {
    pack: PackCollisionHit,
    curve: Box<[Key]>,
    sprite_opt: Option<usize>, // Index in sprite_lights
}

impl HitPointInst {
    // InstancedMaterialLightWithId.ColorWasSet (gamma space) with MaterialPropertyBlockColorSetter
    // (_multiplyWithAlpha): the color of _Color (linear rgb, alpha); None: hidden (_disableOnZeroAlpha).
    fn color(&self, light: Rgba, intensity: f32) -> Option<[f32; 4]> {
        let l = &self.pack.light;
        let g = [linear_to_srgb(light[0]), linear_to_srgb(light[1]), linear_to_srgb(light[2])];
        let mut a = if l.set_color_only { 1.0 } else { light[3].max(l.min_alpha) * intensity };
        if l.saturate {
            a = a.clamp(0.0, 1.0);
        }
        let mut c = match l.multiply_color_by_alpha {
            1 => [g[0] * light[3], g[1] * light[3], g[2] * light[3], a],
            2 => [g[0] * a, g[1] * a, g[2] * a, a],
            _ => [g[0], g[1], g[2], a],
        };
        if l.hdr {
            c = c.map(|v| v * intensity);
        }
        if self.pack.mul_alpha {
            for i in 0..3 {
                c[i] *= c[3];
            }
        }
        if self.pack.hide_zero && c[3] <= 0.0 {
            return None;
        }
        Some([srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), c[3]])
    }
}

// Collider of the environment, its transform relative to an animated node or in a group.
struct ColliderLink {
    base: ColliderXf,
    anim_opt: Option<usize>,
    group_opt: Option<usize>,
}

// Mesh glowing in the color of a light (additive).
struct GlowInst {
    model: Rc<EnvGlowMesh>,
    slot_opt: Option<usize>,
    gain: f32,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
    group_opt: Option<usize>,
    anim_opt: Option<usize>,
}

// Position, rotation, scale (composed like Unity transforms, lossy scale).
#[derive(Clone, Copy)]
struct Trs {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    scale: Vector3<f32>,
}

impl Trs {
    fn identity() -> Self {
        Self {
            pos: Vector3::zero(),
            rot: Quaternion::one(),
            scale: Vector3::new(1.0, 1.0, 1.0),
        }
    }

    fn new(pos: &[f32; 3], rot: &[f32; 4], scale: &[f32; 3]) -> Self {
        Self {
            pos: to_vec(pos),
            rot: to_quat(rot),
            scale: to_vec(scale),
        }
    }

    fn then(&self, other: &Trs) -> Trs {
        Trs {
            pos: self.pos + self.rot * self.scale.mul_element_wise(other.pos),
            rot: self.rot * other.rot,
            scale: self.scale.mul_element_wise(other.scale),
        }
    }
}

// Transform animated by light groups (Beat Saber sets its local rotation or position).
struct AnimNodeInst {
    parent_opt: Option<usize>,
    pre: Trs,
    local: Trs,
    rotations: Vec<(usize, Vector3<f32>, bool)>, // (timeline, rsaber axis, mirror)
    translations: Vec<(usize, usize, [f32; 2], [f32; 2], bool)>, // (timeline, Unity axis, limits, distribution limits, mirror)
    spectro_opt: Option<SpectroMove>,
    copy_pos_opt: Option<usize>, // CopyPosition: world position of this node
    clip_opt: Option<AnimClip>,
}

// Legacy Animation clip of an animated node (see PackAnimClip).
struct AnimClip {
    rate: f32,
    length: f32,
    wrap: AnimWrap,
    offset: f32, // Start time [s] (RandomAnimationStartTime: normalizedTime random * length)
    pos: Box<[Vector3<f32>]>,
    rot: Box<[Quaternion<f32>]>,
    scale: Box<[Vector3<f32>]>,
}

// Time in the clip for the time since the start (Unity WrapMode: Loop, PingPong, ClampForever;
// Once stops at the end and rewinds to the start).
fn clip_time(t: f32, length: f32, wrap: AnimWrap) -> f32 {
    if length <= 0.0 {
        return 0.0;
    }
    match wrap {
        AnimWrap::Loop => t.rem_euclid(length),
        AnimWrap::Pingpong => {
            let p = t.rem_euclid(2.0 * length);
            if p > length { 2.0 * length - p } else { p }
        },
        AnimWrap::Clamp => t.clamp(0.0, length),
        AnimWrap::Once => if t >= length || t < 0.0 { 0.0 } else { t },
    }
}

impl AnimClip {
    // Frame index and the fraction to the next one.
    fn frame(&self, t: f32, len: usize) -> (usize, usize, f32) {
        let f = clip_time(t + self.offset, self.length, self.wrap) * self.rate;
        let i = (f.floor().max(0.0) as usize).min(len.saturating_sub(1));
        let j = (i + 1).min(len.saturating_sub(1));
        (i, j, (f - i as f32).clamp(0.0, 1.0))
    }

    fn apply(&self, t: f32, local: &mut Trs) {
        if !self.pos.is_empty() {
            let (i, j, x) = self.frame(t, self.pos.len());
            local.pos = self.pos[i] + (self.pos[j] - self.pos[i]) * x;
        }
        if !self.rot.is_empty() {
            let (i, j, x) = self.frame(t, self.rot.len());
            let (a, b) = (self.rot[i], self.rot[j]);
            let b = if a.dot(b) < 0.0 { -b } else { b };
            local.rot = (a * (1.0 - x) + b * x).normalize();
        }
        if !self.scale.is_empty() {
            let (i, j, x) = self.frame(t, self.scale.len());
            local.scale = self.scale[i] + (self.scale[j] - self.scale[i]) * x;
        }
    }
}

// TransformSpectrogram: the local position follows a sample of the spectrogram.
#[derive(Clone, Copy)]
struct SpectroMove {
    axis: usize, // Unity axis
    index: usize,
    min: f32,
    max: f32,
    default: [f32; 3], // Unity space
}

impl SpectroMove {
    // Local position (rsaber space): default + axis * Mathf.Lerp(min, max, sample) (clamped).
    fn pos(&self, samples: &[f32; 64]) -> Vector3<f32> {
        let t = samples[self.index % 64].clamp(0.0, 1.0);
        let mut unity = self.default;
        unity[self.axis] += self.min + (self.max - self.min) * t;
        Vector3::new(unity[0], unity[2], unity[1])
    }
}

struct AnimState {
    nodes: Box<[AnimNodeInst]>,
    moved: Vec<(usize, Trs)>, // Local transforms set by the runtime (see SpawnerInst).
    rotation_timelines: Vec<Box<[RotationEvent]>>,
    translation_timelines: Vec<Box<[TranslationEvent]>>,
    world: Vec<Trs>,
    locals: Vec<Trs>, // Local transforms of the last update (for the CopyPosition pass).
    has_copies: bool,
}

// CopyPositionUpdater.LateUpdate: after all transforms, the world position of a CopyPosition node
// is the one of its source (rotation and scale stay); its animated descendants follow.
fn copy_positions(nodes: &[AnimNodeInst], locals: &[Trs], world: &mut [Trs]) {
    let mut moved = vec![false; nodes.len()];
    for index in 0..nodes.len() {
        let node = &nodes[index];
        if let Some(source) = node.copy_pos_opt {
            world[index].pos = world[source].pos;
            moved[index] = true;
        } else if let Some(parent) = node.parent_opt && moved[parent] {
            world[index] = world[parent].then(&node.pre).then(&locals[index]);
            moved[index] = true;
        }
    }
}

impl AnimState {
    fn new(pack_nodes: &[PackAnimNode], pack: &crate::environment::pack::Pack, events: &mut lightgroups::LightGroupEvents) -> Self {
        let mut nodes: Vec<AnimNodeInst> = pack_nodes.iter().map(|node| AnimNodeInst {
            parent_opt: usize::try_from(node.parent).ok(),
            pre: Trs::new(&node.pre_pos, &node.pre_rot, &node.pre_scale),
            local: Trs::new(&node.pos, &node.rot, &node.scale),
            rotations: Vec::new(),
            translations: Vec::new(),
            spectro_opt: None,
            copy_pos_opt: usize::try_from(node.copy_pos).ok().filter(|source| *source < pack_nodes.len()),
            clip_opt: None,
        }).collect();

        // Legacy Animation clips; RandomAnimationStartTime starts them at a random time.
        let mut rng = Rng::new(0xA417_C11B);
        for clip in pack.anim_clips.iter() {
            if let Some(node) = nodes.get_mut(clip.node as usize) {
                let offset = if clip.random { rng.value() * clip.length } else { 0.0 };
                node.clip_opt = Some(AnimClip {
                    rate: clip.rate,
                    length: clip.length,
                    wrap: clip.wrap,
                    offset,
                    pos: clip.pos.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect(),
                    rot: clip.rot.iter().map(to_quat).collect(),
                    scale: clip.scale.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect(),
                });
            }
        }

        for target in pack.spectrogram_targets.iter() {
            if let Some(node) = nodes.get_mut(target.node as usize) && target.axis < 3 {
                node.spectro_opt = Some(SpectroMove { axis: target.axis as usize, index: target.index as usize, min: target.min, max: target.max, default: target.default });
            }
        }

        let mut rotation_timelines = Vec::new();
        for target in pack.rotation_targets.iter() {
            // Unity axes x (right), y (up), z (forward) in rsaber space.
            let axis = match target.axis {
                0 => Vector3::unit_x(),
                1 => Vector3::unit_z(),
                _ => Vector3::unit_y(),
            };

            let timeline = events.rotations.remove(&(target.group, target.element, target.axis)).unwrap_or_else(|| Box::from([]));
            nodes[target.node as usize].rotations.push((rotation_timelines.len(), axis, target.mirror));
            rotation_timelines.push(timeline);
        }

        let mut translation_timelines = Vec::new();
        for target in pack.translation_targets.iter() {
            let timeline = events.translations.remove(&(target.group, target.element, target.axis)).unwrap_or_else(|| Box::from([]));
            nodes[target.node as usize].translations.push((translation_timelines.len(), target.axis as usize, target.limits, target.dist_limits, target.mirror));
            translation_timelines.push(timeline);
        }

        let len = nodes.len();
        let has_copies = nodes.iter().any(|node| node.copy_pos_opt.is_some());

        Self {
            nodes: nodes.into_boxed_slice(),
            moved: Vec::new(),
            rotation_timelines,
            translation_timelines,
            world: vec![Trs::identity(); len],
            locals: vec![Trs::identity(); len],
            has_copies,
        }
    }

    // scales, positions: local scale and position per node set by float FX events
    // (FloatLocalScaleEffect, MoveInDirectionEffect); samples: spectrogram (TransformSpectrogram).
    // skip_opt: nodes not needed in this frame.
    fn update(&mut self, ts: f32, scales_opt: Option<&[Option<Vector3<f32>>]>, positions_opt: Option<&[Option<Vector3<f32>>]>, samples: &[f32; 64], skip_opt: Option<&[bool]>) {
        for index in 0..self.nodes.len() {
            if skip_opt.is_some_and(|skip| skip[index]) {
                continue;
            }

            let node = &self.nodes[index];
            let mut local = node.local;

            if let Some(clip) = &node.clip_opt {
                clip.apply(ts, &mut local);
            }

            if let Some(Some(scale)) = scales_opt.and_then(|scales| scales.get(index)) {
                local.scale = *scale;
            }

            if let Some(Some(pos)) = positions_opt.and_then(|positions| positions.get(index)) {
                local.pos = *pos;
            }

            // Rotation groups set the local rotation (LightRotationEventHandler, transform mode 0).
            if !node.rotations.is_empty() {
                let mut rot = Quaternion::one();
                for (timeline, axis, mirror) in node.rotations.iter() {
                    let angle = lightgroups::eval_rotation(&self.rotation_timelines[*timeline], ts);
                    let angle = if *mirror { -angle } else { angle };
                    // Unity rotation sense (left-handed) -> rsaber (right-handed).
                    rot = rot * Quaternion::from_axis_angle(*axis, Deg(-angle));
                }
                local.rot = rot;
            }

            // Translation groups set the local position of the masked axes.
            if !node.translations.is_empty() {
                let mut unity_pos = [0.0f32; 3];
                for (timeline, axis, limits, distribution_limits, mirror) in node.translations.iter() {
                    unity_pos[*axis] = lightgroups::eval_translation(&self.translation_timelines[*timeline], ts, *limits, *distribution_limits, *mirror);
                }
                local.pos = Vector3::new(unity_pos[0], unity_pos[2], unity_pos[1]);
            }

            if let Some(spectro) = &node.spectro_opt {
                local.pos = spectro.pos(samples);
            }

            if let Some((_, trs)) = self.moved.iter().find(|(node, _)| *node == index) {
                local = *trs;
            }

            let parent = node.parent_opt.map_or(Trs::identity(), |parent| self.world[parent]);
            self.world[index] = parent.then(&node.pre).then(&local);
            self.locals[index] = local;
        }

        if self.has_copies {
            copy_positions(&self.nodes, &self.locals, &mut self.world);
        }
    }

    fn apply(&self, node: usize, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> (Vector3<f32>, Quaternion<f32>, Vector3<f32>) {
        let trs = self.world[node].then(&Trs {
            pos: *pos,
            rot: *rot,
            scale: *scale,
        });

        (trs.scale, trs.rot, trs.pos)
    }
}

struct RotateParam {
    event: i32,
    pair_opt: Option<usize>,
    pivot: Vector3<f32>,
    axis: Vector3<f32>, // Normalized.
    start_angle: f32, // [deg]
    speed_mul: f32,
}

enum GroupAnim {
    CarJump {
        jumps: Box<[(f32, f32)]>, // (ts, velocity)
    },
    SinMove {
        start: Vector3<f32>,
        end: Vector3<f32>,
        events: Box<[(f32, i32)]>, // (ts, speed)
        start_value_offset: f32,
    },
    SmoothStep {
        step: Vector3<f32>,
        events: Box<[(f32, f32)]>, // (ts, value - 4, clamped)
    },
    Rotate(RotateParam),
    // Index in cars (CarSim): the body, or the front wheels (CarWheel).
    Car {
        car: usize,
        pivot: Vector3<f32>,
        axis: Vector3<f32>, // Normalized.
    },
    CarWheel(usize),
    StepGroup {
        step: Vector3<f32>,
        base: Vector3<f32>,
        events: Box<[(f32, f32)]>, // (ts, clamped value)
    },
    Movement(usize), // Index in movements.
    Floating {
        param: [(f32, f32, f32); 3], // (offset, frequency, amplitude) per axis.
        axes: [Vector3<f32>; 3],
    },
    Static,
}

// SmoothStepPositionEventEffect: steps (value - 4) of the offset at ts. An event tweens from
// its value to the value of the next event of the type between their times (InOutCubic,
// Tweening ease 10); an event without a next one starts no tween, the position stays where the
// previous tween ended (the start position, if there was none).
fn smooth_step_at(events: &[(f32, f32)], ts: f32) -> f32 {
    let index = events.partition_point(|(event_ts, _)| *event_ts <= ts);
    if index == 0 {
        return 0.0;
    }

    let (event_ts, value) = events[index - 1];
    match events.get(index) {
        Some(&(next_ts, next_value)) => {
            let duration = next_ts - event_ts;
            let t = if duration > 0.0 { ((ts - event_ts) / duration).clamp(0.0, 1.0) } else { 1.0 };
            value + (next_value - value) * ease_in_out_cubic(t)
        },
        None if index >= 2 => value,
        None => 0.0,
    }
}

// Tweening Easing.InOutCubic
fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

// Transform of an animated group: rotation around pivot, then translation.
#[derive(Clone, Copy)]
struct GroupPose {
    rot: Quaternion<f32>,
    pivot: Vector3<f32>,
    offset: Vector3<f32>,
}

impl GroupPose {
    fn translation(offset: Vector3<f32>) -> Self {
        Self {
            rot: Quaternion::one(),
            pivot: Vector3::zero(),
            offset,
        }
    }

    fn apply(&self, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> (Quaternion<f32>, Vector3<f32>) {
        (self.rot * *rot, self.pivot + self.rot * (*pos - self.pivot) + self.offset)
    }
}

// Rotating laser pair (LightPairRotationEventEffect): left and right share the random values.
struct PairParam {
    left_opt: Option<usize>, // Group index.
    right_opt: Option<usize>,
    event_l: i32,
    event_r: i32,
    switch_event: i32,
    z_offset: f32,
}

#[derive(Clone, Copy, Default)]
struct PairState {
    frame: u64,
    override_random: bool,
    direction: f32,
    start: f32,
}

#[derive(Clone, Copy, Default)]
struct RotateState {
    enabled: bool,
    angle: f32, // [deg]
    speed: f32, // [deg/s]
}

#[derive(Clone, Copy)]
struct EnvEvent {
    ts: f32,
    event_type: i32,
    value: i32,
    same_type_index: u32, // Beat Saber: 1 for the first event of a type.
}

struct RingMeshElem {
    base: [f32; 3],
    mat_opt: Option<Rc<SurfaceMat>>,
    lights: Box<[(usize, f32)]>,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

struct RingTubeElem {
    core: bool,
    prepass: Prepass,
    slot_opt: Option<usize>,
    gain: f32,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

struct RingRotationParam {
    angle: f32,
    step: f32,
    propagation: i32,
    flexy: f32,
}

struct RingSpinParam {
    event: i32,
    rotation: f32,
    step: f32,
    step_type: i32,
    propagation: i32,
    flexy: f32,
}

struct RingZoomParam {
    event: i32,
    min_step: f32,
    max_step: f32,
    speed: f32,
}

#[derive(Clone, Copy, Default)]
struct RingState {
    rot_z: f32,
    prev_rot_z: f32,
    dest_rot_z: f32,
    rot_speed: f32,
    pos_z: f32,
    prev_pos_z: f32,
    dest_pos_z: f32,
    move_speed: f32,
}

struct RingRotationEffect {
    progress: i32,
    angle: f32,
    step: f32,
    propagation: i32,
    flexy: f32,
}

struct RingSet {
    base_pos: Vector3<f32>,
    base_rot: Quaternion<f32>,
    offset_z: f32,
    init_step: f32,
    startup_opt: Option<RingRotationParam>,
    spin_opt: Option<RingSpinParam>,
    zoom_opt: Option<RingZoomParam>,
    mesh_elems: Box<[RingMeshElem]>,
    tube_elems: Box<[RingTubeElem]>,
    mesh_models: Box<[Surface]>, // [ring * mesh_elems.len() + elem]
    tube_models: Box<[Rc<TubeLight>]>, // [ring * tube_elems.len() + elem]
    glow_models: Box<[Option<BakedGlowInst>]>, // Like tube_models
    rings: Vec<RingState>,
    effects: Vec<RingRotationEffect>,
}

impl RingSet {
    fn reset(&mut self) {
        for (index, ring) in self.rings.iter_mut().enumerate() {
            let pos_z = self.offset_z + index as f32 * self.init_step;

            *ring = RingState {
                pos_z,
                prev_pos_z: pos_z,
                ..RingState::default()
            };
        }

        self.effects.clear();

        // TrackLaneRingsRotationEffect.Start
        if let Some(startup) = &self.startup_opt {
            add_ring_effect(&mut self.effects, startup.angle, startup.step, startup.propagation, startup.flexy);
        }
    }

    fn handle_event(&mut self, event: &EnvEvent, rng: &mut Rng) {
        // TrackLaneRingsRotationEffectSpawner
        if let Some(spin) = &self.spin_opt {
            if spin.event == event.event_type {
                let step = match spin.step_type {
                    0 => rng.range(0.0, spin.step),
                    1 => rng.range(-spin.step, spin.step),
                    2 => {
                        if rng.bool() {
                            spin.step
                        } else {
                            0.0
                        }
                    },
                    _ => 0.0,
                };

                let direction = if rng.bool() { -1.0 } else { 1.0 };
                let first = self.rings.first().map_or(0.0, |ring| ring.dest_rot_z);

                add_ring_effect(&mut self.effects, first + spin.rotation * direction, step, spin.propagation, spin.flexy);
            }
        }

        // TrackLaneRingsPositionStepEffectSpawner
        if let Some(zoom) = &self.zoom_opt {
            if zoom.event == event.event_type {
                let step = if event.same_type_index % 2 != 0 { zoom.min_step } else { zoom.max_step };

                for (index, ring) in self.rings.iter_mut().enumerate() {
                    ring.dest_pos_z = index as f32 * step;
                    ring.move_speed = zoom.speed;
                }
            }
        }
    }

    fn fixed_update(&mut self, dt: f32) {
        // TrackLaneRingsRotationEffect.FixedUpdate: the effects propagate from ring to ring.
        let count = self.rings.len() as i32;
        let mut index = self.effects.len();

        while index > 0 {
            index -= 1;

            let effect = &mut self.effects[index];
            let mut ring_index = effect.progress;

            while ring_index < effect.progress + effect.propagation && ring_index < count {
                let ring = &mut self.rings[ring_index as usize];
                ring.dest_rot_z = effect.angle + ring_index as f32 * effect.step;
                ring.rot_speed = effect.flexy;
                ring_index += 1;
            }

            effect.progress += effect.propagation;

            if effect.progress >= count {
                self.effects.remove(index);
            }
        }

        // TrackLaneRing.FixedUpdateRing
        for ring in self.rings.iter_mut() {
            ring.prev_rot_z = ring.rot_z;
            ring.rot_z = lerp(ring.rot_z, ring.dest_rot_z, dt * ring.rot_speed);
            ring.prev_pos_z = ring.pos_z;
            ring.pos_z = lerp(ring.pos_z, self.offset_z + ring.dest_pos_z, dt * ring.move_speed);
        }
    }

    // TrackLaneRing.LateUpdateRing
    fn update_models(&self, factor: f32, states: &[Rgba], fog_env_opt: Option<&FogEnv>) {
        let tube_colors: Vec<Option<Color>> = self
            .tube_elems
            .iter()
            .map(|elem| {
                let state = elem.slot_opt.map_or([0.0; 4], |slot| states[slot]);
                let intensity = state[3] * elem.gain;
                (intensity > MIN_VISIBLE).then(|| Color([state[0] * intensity, state[1] * intensity, state[2] * intensity]))
            })
            .collect();

        for (ring_index, ring) in self.rings.iter().enumerate() {
            let rot_z = ring.prev_rot_z + (ring.rot_z - ring.prev_rot_z) * factor;
            let pos_z = ring.prev_pos_z + (ring.pos_z - ring.prev_pos_z) * factor;

            // Rotation around the Unity z axis (rsaber: y axis, other handedness).
            let ring_rot = self.base_rot * Quaternion::from_axis_angle(Vector3::unit_y(), Deg(-rot_z));
            let ring_pos = self.base_pos + self.base_rot * Vector3::new(0.0, pos_z, 0.0);

            let mesh_models = &self.mesh_models[ring_index * self.mesh_elems.len()..(ring_index + 1) * self.mesh_elems.len()];
            for (model, elem) in mesh_models.iter().zip(self.mesh_elems.iter()) {
                model.set_transform(&elem.scale, &(ring_rot * elem.rot), &(ring_pos + ring_rot * elem.pos));
                model.update_color(&elem.base, &elem.lights, states);
            }

            let tube_models = &self.tube_models[ring_index * self.tube_elems.len()..(ring_index + 1) * self.tube_elems.len()];
            let glow_models = &self.glow_models[ring_index * self.tube_elems.len()..(ring_index + 1) * self.tube_elems.len()];
            for (((model, glow_opt), elem), color_opt) in tube_models.iter().zip(glow_models.iter()).zip(self.tube_elems.iter()).zip(tube_colors.iter()) {
                let rot = ring_rot * elem.rot;
                let pos = ring_pos + ring_rot * elem.pos;

                if let Some(glow) = glow_opt {
                    glow.update(&elem.slot_opt.map_or([0.0; 4], |slot| states[slot]), &rot, &pos);
                }

                if !elem.core {
                    model.set_visible(false);
                } else if let Some(color) = color_opt {
                    model.set_transform(&elem.scale, &rot, &pos);
                    model.set_color(color);
                    model.set_visible(true);
                } else {
                    model.set_visible(false);
                }

                if let Some(fog_env) = fog_env_opt && let Some(slot) = elem.slot_opt {
                    fog_env.add_line(&elem.prepass, &states[slot], &pos, &(pos + rot * Vector3::new(0.0, 0.0, elem.scale.z)));
                }
            }
        }
    }
}

// Sprite of the player platform with a light (Beat Saber: SpriteLightWithId).
// StaticOverridableSpriteColor.SetColor: alpha = max(a, _minAlpha) (the scheme colors are
// opaque), then Color * _intensity (all four channels).
fn scheme_sprite_color(color: &[f32; 3], scheme: &PackSchemeColor) -> [f32; 4] {
    let alpha = 1.0f32.max(scheme.min_alpha);
    let i = scheme.intensity;
    [color[0] * i, color[1] * i, color[2] * i, alpha * i]
}

struct SpriteLightInst {
    model: Rc<dyn SpriteLightDyn>,
    hit: bool, // Hit point of a laser (see TubeCollision)
    light_opt: Option<crate::environment::pack::PackSpriteLightId>, // None: static color (menu logo)
    additive: bool, // Blend One One (with the white boost, see SpriteLight)
    base: [f32; 4], // Color of the renderer (linear rgb), until the light is set.
    set: std::cell::Cell<bool>, // The light was on once.
    rgb: std::cell::Cell<[f32; 3]>, // Last color of the light (linear).
    anim_opt: Option<(usize, Quaternion<f32>, Vector3<f32>)>, // Animated node, rotation and position relative to it.
    slot_opt: Option<usize>, // Slot of the light, if a light group sets its color (group_colors)
    state: std::cell::Cell<Option<Rgba>>, // State of the light the color was calculated for
}

// SpriteLightWithId.ColorWasSet: the color of the sprite renderer for the color of the light
// (rgb linear, alpha); Some(visible) with _hideIfAlphaOutOfRange. The renderer color is a gamma
// space color (Color * _intensity in gamma space, converted to linear for the vertex color).
fn sprite_light_color(light: &crate::environment::pack::PackSpriteLightId, renderer: [f32; 4], color: [f32; 4]) -> ([f32; 4], Option<bool>) {
    let mut c = [linear_to_srgb(color[0]), linear_to_srgb(color[1]), linear_to_srgb(color[2]), color[3]];
    let renderer_gamma = [linear_to_srgb(renderer[0]), linear_to_srgb(renderer[1]), linear_to_srgb(renderer[2]), renderer[3]];

    if light.multiply_color_by_alpha == 1 {
        for i in 0..3 { c[i] *= c[3]; }
    }
    c[3] = if light.set_color_only { renderer[3] } else { c[3].max(light.min_alpha) };
    if light.multiply_color_by_alpha == 2 {
        for i in 0..3 { c[i] *= c[3]; }
    }

    let out = if light.set_alpha_only {
        [renderer_gamma[0], renderer_gamma[1], renderer_gamma[2], c[3] * light.intensity]
    } else {
        c.map(|v| v * light.intensity)
    };

    let visible_opt = light.hide_if_alpha_out_of_range.then(|| c[3] >= light.hide_alpha_range[0] && c[3] <= light.hide_alpha_range[1]);

    ([srgb_to_linear(out[0]), srgb_to_linear(out[1]), srgb_to_linear(out[2]), out[3]], visible_opt)
}

// The flickering E of the menu logo (Beat Saber: FlickeringNeonSign), switched by the menu.
struct FlickerInst {
    pack: crate::environment::pack::PackFlicker,
    slot_opt: Option<usize>, // Light of the tube
    sprite: usize, // Index in sprite_lights
    boost: [f32; 2], // White boost of the sprite when on
    off: std::cell::Cell<bool>,
}

// Spectrogram with Custom/UnlitSpectrogram: one alpha blended bar per quad of its mesh.
struct UnlitSpectroInst {
    color: [f32; 4],
    scale: f32,
    quads: Box<[[f32; 11]]>,
    bars: Box<[Rc<SpectroBar>]>,
}

// Visible part of a quad of an unlit spectrogram (Beat Saber: Custom/UnlitSpectrogram, a pixel shows
// where uv.y <= (value + 0.05) * _SpectrogramScale): (size [along, height], rotation, center of the
// inner edge), None if nothing shows.
fn unlit_spectro_bar(quad: &[f32; 11], values: &[f32; 64], scale: f32) -> Option<([f32; 2], Quaternion<f32>, Vector3<f32>)> {
    let value = values[(quad[10] as usize).min(63)];
    let uv_out = quad[9].max(1e-6);
    let h = ((value + 0.05) * scale / uv_out).clamp(0.0, 1.0);
    let along = Vector3::new(quad[3], quad[4], quad[5]);
    let out = Vector3::new(quad[6], quad[7], quad[8]);
    let (len, height) = (along.magnitude(), out.magnitude());
    if h <= 0.0 || len < 1e-6 || height < 1e-6 {
        return None;
    }
    let x = along / len;
    let z = out / height;
    let y = z.cross(x);
    let rot = Quaternion::from(cgmath::Matrix3::from_cols(x, y, z));
    Some(([len, height * h], rot, Vector3::new(quad[0], quad[1], quad[2])))
}

struct RectGlowInst {
    model: Rc<RectGlow>,
    light_opt: Option<(i32, f32, f32)>,
    base: [f32; 4],
    rgb: std::cell::Cell<[f32; 3]>, // Last color of the light.
}

// What some environments show of the level.
#[derive(Default)]
pub struct EnvLevel {
    pub character_path_opt: Option<CharacterPath>, // Official levels: path of the characters (BTS)
    pub cover_opt: Option<CoverImage>, // Screens of Pyro without a video
}

// Spawner of the characters (BTS), see characters.rs: the objects of the environment it moves,
// colors and switches.
struct SpawnerInst {
    characters_opt: Option<Characters>, // None: there are none in this level, its objects stay off.
    view_opt: Option<SpawnerView>, // Of this frame, None: off
    platform: Box<[usize]>, // Renderers
    ribbons: Box<[usize]>, // Renderers
    laser: Box<[usize]>, // Tubes
    floor: Box<[usize]>, // Sprites
}

impl SpawnerInst {
    fn new(pack: &PackCharacters, characters_opt: Option<Characters>, fx_renderers: &[FxRenderer], sprite_index: &[Option<usize>]) -> Self {
        let renderers = |list: &[u32]| Box::from_iter(list.iter().filter_map(|index| match fx_renderers.get(*index as usize) {
            Some(FxRenderer::Lit(renderer)) | Some(FxRenderer::Other(renderer)) => Some(*renderer),
            _ => None,
        }));

        Self {
            characters_opt,
            view_opt: None,
            platform: renderers(&pack.platform_renderers),
            ribbons: renderers(&pack.ribbon_renderers),
            laser: pack.laser.iter().map(|tube| *tube as usize).collect(),
            floor: pack.floor.iter().filter_map(|sprite| sprite_index.get(*sprite as usize).copied().flatten()).collect(),
        }
    }

    fn renderer_off(&self, renderer: usize) -> bool {
        (self.platform.contains(&renderer) && !self.view_opt.as_ref().is_some_and(|view| view.platform))
            || (self.ribbons.contains(&renderer) && !self.view_opt.as_ref().is_some_and(|view| view.ribbon_st.is_some()))
    }

    // Local transforms of the animated nodes.
    fn moved(&self) -> Vec<(usize, Trs)> {
        let (Some(characters), Some(view)) = (&self.characters_opt, &self.view_opt) else {
            return Vec::new();
        };
        let one = Vector3::new(1.0, 1.0, 1.0);
        vec![
            (characters.pack.root as usize, Trs { pos: view.root.0, rot: view.root.1, scale: one }),
            (characters.pack.wrapper as usize, Trs { rot: view.wrapper, ..Trs::identity() }),
            (characters.pack.platform as usize, Trs { scale: view.platform_scale, ..Trs::identity() }),
            (characters.pack.character as usize, Trs { scale: view.character_scale, ..Trs::identity() }),
        ]
    }
}

pub struct EnvRuntime {
    show: LightShow,
    slots: Box<[i32]>, // Light ids
    states: Vec<Rgba>, // [slot index]
    renderers: Box<[RendererInst]>,
    glows: Box<[GlowInst]>,
    tubes: Box<[TubeInst]>,
    groups: Box<[GroupAnim]>,
    cars: Vec<CarSim>,
    movements: Vec<MovementSim>,
    poses: Vec<GroupPose>, // [group index]
    pairs: Box<[PairParam]>,
    ring_sets: Box<[RingSet]>,
    events: Box<[EnvEvent]>, // Events of the moving effects.
    light_mixes: Box<[(Box<[usize]>, bool, LightMix)]>, // MaterialLightWithIds: (lit renderer instances, second color instead of the emission, mix)
    group_colors: Box<[(usize, Box<[ColorEvent]>, Option<[f32; 4]>)]>, // (slot, color events of a light group element, WhiteColorOrAlpha default color (linear))
    anim_opt: Option<AnimState>,
    fx_opt: Option<FxState>,
    lookup_opt: Option<Lookup>,
    switches_opt: Option<EventSwitches>,
    spawner_opt: Option<SpawnerInst>,
    video_opt: Option<VideoScreen>,
    pack_fog: Option<PackFog>,
    palette: EnvPalette,
    fog_env_opt: Option<FogEnv>,
    has_spectrograms: bool,
    has_transform_spectrograms: bool, // TransformSpectrogram (animated nodes)
    spectrogram: std::cell::Cell<[f32; 64]>, // BasicSpectrogramData.ProcessedSamples (TransformSpectrogram)
    particle_systems: Box<[ParticleSystem]>,
    tex_particles: Box<[(TexParticleSystem, Option<ParticleEventState>)]>,
    eye: Vector3<f32>, // Position of the head (billboard particles face it).
    eye_rot_opt: Option<Quaternion<f32>>, // Rotation of the head (view plane of billboard particles).
    rect_glows: Box<[RectGlowInst]>,
    unlit_spectros: Box<[UnlitSpectroInst]>,
    sprite_lights: Box<[SpriteLightInst]>,
    flicker_opt: Option<FlickerInst>,
    fires: Box<[FireInst]>,
    lightnings: Box<[LightningInst]>,
    lightning_timing: Box<[f32]>,
    spectros: Box<[SpectroInst]>,
    texmeshes: Box<[TexMeshInst]>,
    mesh_particles: Box<[MeshParticlesInst]>,
    colliders_opt: Option<(Colliders, Box<[ColliderLink]>)>,
    reflections: Box<[ReflectInst]>,
    reflect_values: Box<[Option<f32>]>, // Start value of the ColliderEventEffect per collider
    sprite_index: Box<[Option<usize>]>, // [pack sprite index] -> index in sprite_lights

    // Simulation state.
    rotate_states: Vec<RotateState>, // [group index]
    pair_states: Vec<PairState>, // [pair index]
    event_index: usize,
    last_ts_opt: Option<f32>,
    frame: u64,
    fixed_time: f32, // Time since the last fixed step.
    rng: Rng,
    fail_ts_opt: Option<f32>, // Level failed (see fail_stop()).
}

impl EnvRuntime {
    // The flickering E of the menu logo (FlickeringNeonSign), None without it.
    pub fn flicker(&self) -> Option<&PackFlicker> {
        self.flicker_opt.as_ref().map(|flicker| &flicker.pack)
    }

    // Switches the flickering E of the menu logo (light and sprite), see FlickeringNeonSign.SetOn.
    pub fn set_flicker_on(&self, on: bool) {
        if let Some(flicker) = &self.flicker_opt {
            flicker.off.set(!on);
        }
    }

    // events: (ts, event type, value, float value), sorted by ts.
    // event_box_groups: light group events of the map, beat_to_time: beat -> ts and the length of a beat [s] there.
    pub fn new(
        model_reg: &mut ModelRegistry,
        pack_data: PackData,
        palette: &EnvPalette,
        events: &[(f32, i32, i32, f32)],
        boost_events: Vec<(f32, bool)>,
        keywords: &[String], // Special event keywords of the map (GameObjectKeywordSwitchEffect).
        event_box_groups: &[EventBoxGroup],
        beat_to_time: &dyn Fn(f32) -> Option<(f32, f32)>,
        effects: EnvEffects,
        fog_opt: Option<FogSharedRc>,
        post_bloom: bool, // Bloom post-processing (setting "Bloom"), otherwise the baked glows of the tubes.
        level: EnvLevel,
    ) -> Self {
        let pack = pack_data.pack;
        // Beat Saber: Spectrogram components (surfaces moved by the spectrum of the song).
        let has_spectrograms = pack.renderers.iter().any(|renderer| renderer.spectro.is_some() || renderer.mat.as_ref().is_some_and(|mat| mat.spectrogram.is_some()) || renderer.texmesh.as_ref().and_then(|texmesh| texmesh.glow.as_ref()).is_some_and(|glow| glow.spectro.is_some())) || !pack.unlit_spectrograms.is_empty();
        let has_transform_spectrograms = !pack.spectrogram_targets.is_empty() || !pack.spectro_animators.is_empty(); // Also SpectrogramRowPropertyAnimator.

        let glow_ctx = BakedGlowCtx {
            count: pack_data.glow_opt.as_ref().map_or(0, |(_, count)| *count),
            trims: pack_data.glow_opt.as_ref().map_or(Vec::new(), |(tex, count)| glow_tex_trims(tex, *count)),
            tex_opt: pack_data.glow_opt.map(|(tex, _)| Rc::new(tex)),
            enabled: fog_opt.is_some(),
            post_bloom,
        };

        // Environment effects: the filtered basic events and boost events, without effects no light
        // group events.
        let (events, boost_events) = filter_events(events, boost_events, effects);
        let events = events.as_slice();
        let event_box_groups = if matches!(effects, EnvEffects::None) { &[] } else { event_box_groups };

        let switch_boost_events = if pack.event_switches.is_empty() { Vec::new() } else { boost_events.clone() };
        let show = LightShow::new(&pack.light_switch, palette, events, boost_events);

        // Light groups ("v3 lights"): events per element, element i has light id start + i.

        let mut group_events = if !pack.light_groups.is_empty() && !event_box_groups.is_empty() {
            lightgroups::unpack(event_box_groups, &pack.light_groups, beat_to_time)
        } else {
            lightgroups::LightGroupEvents::default()
        };

        // Strobe filter: BeatmapDataStrobeFilterTransform, LightColorBeatmapEventData.DisableStrobe.
        if matches!(effects, EnvEffects::StrobeFilter) {
            group_events.disable_strobes();
        }

        let mut group_color_events: Vec<(i32, Box<[ColorEvent]>, Option<[f32; 4]>)> = Vec::new();
        for light_group in pack.light_groups.iter().filter(|light_group| light_group.color) {
            let default_opt = light_group.default_color.map(|c| {
                let linear = Color::from_srgb_float(c[0], c[1], c[2]).0;
                [linear[0], linear[1], linear[2], c[3]]
            });
            for element in 0..light_group.count.clamp(0, 1024) {
                if let Some(events) = group_events.colors.remove(&(light_group.id, element)) {
                    group_color_events.push((light_group.start_light_id + element, events, default_opt));
                }
            }
        }

        // The particle systems with a light (ParticleSystemLightWithId) need the state of their id.
        let particle_light_ids = pack.tex_particles.iter().flat_map(|param| match &param.driver {
            PackParticleDriver::Light { id, .. } => vec![*id],
            PackParticleDriver::Lights { ids, .. } => ids.iter().map(|(id, _)| *id).collect(),
            PackParticleDriver::Event { .. } => Vec::new(),
        });
        let mut slots: Vec<i32> = show.get_light_ids().chain(group_color_events.iter().map(|(light_id, _, _)| *light_id)).chain(particle_light_ids)
            .chain(pack.material_light_mixes.iter().flat_map(|mix| mix.lights.iter().map(|(id, _)| *id)))
            .chain(pack.renderers.iter().filter_map(|renderer| renderer.mat.as_ref()?.light2.as_ref()?.light.map(|light| light.0)))
            .chain(pack.renderers.iter().filter_map(|renderer| renderer.texmesh.as_ref()?.light.map(|light| light.0)))
            .chain(pack.renderers.iter().filter_map(|renderer| renderer.texmesh.as_ref()?.glow.as_ref()?.second.as_ref()?.light.map(|light| light.0)))
            .chain(pack.fires.iter().filter_map(|fire| fire.light.as_ref().map(|light| light.id)))
            .chain(pack.renderers.iter().filter_map(|renderer| renderer.lightning.as_ref().map(|lightning| lightning.light.0)))
            .chain(pack.renderers.iter().flat_map(|renderer| renderer.spectro.iter().flat_map(|spectro| spectro.parts.iter().flat_map(|part| part.lights.iter().copied())))).collect();
        slots.sort_unstable();
        slots.dedup();

        let get_slot = |light_id: i32| slots.binary_search(&light_id).ok();
        let get_group = |group: i32| usize::try_from(group).ok().filter(|group| *group < pack.groups.len());
        let get_lights = |lights: &[(i32, f32)]| -> Box<[(usize, f32)]> { Box::from_iter(lights.iter().filter_map(|(light_id, weight)| get_slot(*light_id).map(|slot| (slot, *weight)))) };

        // Fires, lightnings and textured meshes have their own copy of the vertexes of their meshes.
        let texmesh_parts_opt = pack_data.texmesh_texture.and_then(|texture| TexMeshParts::new(&pack, &pack_data.vertex_data, &pack_data.index_data, texture));
        let strip_texture_opt = pack_data.lightning_texture.clone().filter(|_| pack.renderers.iter().any(|renderer| renderer.lightning.as_ref().is_some_and(|lightning| lightning.fog.is_some())));
        let fx_parts_opt = EnvFxParts::new(&pack, &pack_data.vertex_data, &pack_data.index_data, pack_data.fire_textures, pack_data.lightning_texture, pack_data.spectro_masks);

        // Baked lighting (only with the look of Beat Saber, the bake ids are colored by the lights).

        let baked = if fog_opt.is_some() && pack.baked.as_ref().is_some_and(|baked| !baked.bake_lights.is_empty() || !baked.bake_light_sets.is_empty()) {
            BakedAvail {
                lightmaps: pack_data.lightmaps.iter().any(Option::is_some),
                probes: pack_data.probes.iter().any(Option::is_some),
            }
        } else {
            BakedAvail::default()
        };

        let probe_lod_offset = pack_data.probes.iter().flatten().map(|probe| probe.skipped_mips).next().unwrap_or(0) as f32;

        // Meshes.

        let video_mesh_opt = pack.video.as_ref().and_then(|video| pack.meshes.get(video.mesh as usize)).map(|mesh| {
            const VERTEX_SIZE: usize = 44; // VertexPosNormalExt
            (pack_data.vertex_data[mesh.vertex_start as usize * VERTEX_SIZE..(mesh.vertex_start + mesh.vertex_count) as usize * VERTEX_SIZE].to_vec(),
                pack_data.index_data[mesh.index_start as usize * 2..(mesh.index_start + mesh.index_count) as usize * 2].to_vec())
        });

        let mesh_data = Rc::new(EnvMeshData::new(
            pack_data.vertex_data,
            pack_data.index_data,
            pack.meshes.iter().map(|mesh| (mesh.index_start, mesh.index_count, mesh.vertex_start as i32)).collect(),
            back_face_culling(&pack),
            if baked.lightmaps { pack_data.lightmaps } else { [None, None] },
            if baked.probes { pack_data.probes } else { [None, None] },
            pack_data.textures_opt,
            pack_data.noise_opt,
        ));

        let glows = if !pack.meshes.is_empty() {
            Box::from_iter(pack.renderers.iter().filter_map(|renderer| {
                let (light_id, intensity) = renderer.emissive?;
                let model = model_reg.create(EnvGlowMeshParam::new(Rc::clone(&mesh_data), renderer.mesh as u16));
                model.set_visible(false);

                Some(GlowInst {
                    model,
                    slot_opt: get_slot(light_id),
                    gain: GLOW_GAIN * intensity,
                    scale: to_vec(&renderer.scale),
                    rot: to_quat(&renderer.rot),
                    pos: to_vec(&renderer.pos),
                    group_opt: get_group(renderer.group),
                    anim_opt: usize::try_from(renderer.anim).ok(),
                })
            }))
        } else {
            Box::from([])
        };

        let mut uv_offsets: HashMap<u32, [f32; 2]> = HashMap::new(); // Per group of PackUvRandom

        let renderers = if !pack.meshes.is_empty() {
            Box::from_iter(pack.renderers.iter().filter(|renderer| renderer.emissive.is_none()).map(|renderer| {
                // Random offset of the secondary texture coordinates.
                let mat_opt = match (&renderer.uv_random, &renderer.mat) {
                    (Some(random), Some(mat)) => {
                        let offset = *uv_offsets.entry(random.group).or_insert_with(|| array::from_fn(|i| {
                            random.min[i] + (random.max[i] - random.min[i]) * rand::random::<f32>()
                        }));
                        let mut mat = mat.clone();
                        mat.add_uv_offset(offset);
                        Some(mat)
                    },
                    _ => renderer.mat.clone(),
                };
                let model = if renderer.lightning.is_some() || renderer.spectro.is_some() || renderer.texmesh.is_some() {
                    Surface::None
                } else {
                    create_surface(model_reg, &mesh_data, renderer.mesh, mat_opt.as_ref(), &get_slot, baked, renderer.lightmap_st)
                };

                let scale = to_vec(&renderer.scale);
                let rot = to_quat(&renderer.rot);
                let pos = to_vec(&renderer.pos);
                model.set_transform(&scale, &rot, &pos);

                let base = Color::from_srgb_float(renderer.color[0], renderer.color[1], renderer.color[2]).0;

                RendererInst {
                    model,
                    base,
                    lights: get_lights(&renderer.lights[..]),
                    scale,
                    rot,
                    pos,
                    group_opt: get_group(renderer.group),
                    anim_opt: usize::try_from(renderer.anim).ok(),
                }
            }))
        } else {
            Box::from([])
        };

        // Light tubes.

        let mut tubes = Box::from_iter(pack.tubes.iter().map(|tube| {
            let (model, scale, glow_opt) = create_tube(model_reg, tube, &glow_ctx);
            let rot = to_quat(&tube.rot);
            let pos = to_vec(&tube.pos);
            model.set_transform(&scale, &rot, &pos);

            TubeInst {
                model,
                collision_opt: tube.collision.as_ref().map(tube_collision),
                core: tube.mesh && (tube.core || glow_opt.is_none()),
                glow_opt,
                prepass: Prepass::new(tube),
                slot_opt: get_slot(tube.light_id),
                gain: TUBE_GAIN * tube.intensity,
                scale,
                rot,
                pos,
                group_opt: get_group(tube.group),
                anim_opt: usize::try_from(tube.anim).ok(),
            }
        }));

        // Animated groups.

        let mut pairs: Vec<PairParam> = Vec::new();
        let mut cars: Vec<CarSim> = Vec::new();
        let mut car_of_group: Vec<Option<usize>> = vec![None; pack.groups.len()];
        let mut movements: Vec<MovementSim> = Vec::new();
        let plain_events: Vec<(f32, i32, i32)> = events.iter().map(|(ts, event_type, value, _)| (*ts, *event_type, *value)).collect();

        let groups = Box::from_iter(pack.groups.iter().enumerate().map(|(group_index, group)| {
            match group {
                PackGroup::Car(car) => {
                    let mut seq = 0u32;
                    let mut random = || {
                        seq += 1;
                        pseudo_random(group_index as u32 + 1000, seq)
                    };
                    car_of_group[group_index] = Some(cars.len());
                    cars.push(CarSim::new(car, &plain_events, &mut random));
                    let axis = to_vec(&car.axis);
                    GroupAnim::Car {
                        car: cars.len() - 1,
                        pivot: to_vec(&car.pivot),
                        axis: if axis.magnitude2() > 1e-6 { axis.normalize() } else { Vector3::unit_x() },
                    }
                },
                PackGroup::CarWheel { car } => match car_of_group.get(*car as usize).copied().flatten() {
                    Some(car) => GroupAnim::CarWheel(car),
                    None => GroupAnim::Static,
                },
                PackGroup::StepGroup { event, step, base, clamp, min, max } => GroupAnim::StepGroup {
                    step: to_vec(step),
                    base: to_vec(base),
                    events: Box::from_iter(events.iter().filter(|(_, event_type, _, _)| event_type == event).map(|(ts, _, value, _)| {
                        let value = if *clamp { (*value).clamp(*min, (*max).max(*min)) } else { *value };
                        (*ts, value as f32)
                    })),
                },
                PackGroup::Movement { event, speed, offsets } => {
                    let times: Vec<f32> = events.iter().filter(|(_, event_type, _, _)| event_type == event).map(|(ts, _, _, _)| *ts).collect();
                    movements.push(MovementSim::new(*speed, offsets, &times));
                    GroupAnim::Movement(movements.len() - 1)
                },
                PackGroup::Floating { amplitude, frequency, axes } => {
                    // FloatingTransformEffect.Refresh: random offsets (0..2 pi) and values in the ranges.
                    let r = |i: u32| pseudo_random(group_index as u32 + 2000, i);
                    let range = |v: &[f32; 2], i: u32| v[0] + (v[1] - v[0]) * r(i);
                    let param = [0usize, 1, 2].map(|axis| {
                        let a = axis as u32;
                        (r(a) * std::f32::consts::TAU, range(&frequency[axis], 3 + a), range(&amplitude[axis], 6 + a))
                    });
                    GroupAnim::Floating {
                        param,
                        axes: [to_vec(&axes[0]), to_vec(&axes[1]), to_vec(&axes[2])],
                    }
                },
                PackGroup::CarJump { event, values, randomness, min_delay } => {
                    let mut jumps = Vec::new();
                    let mut last_ts = f32::NEG_INFINITY;

                    for (ts, event_type, value, _) in events {
                        if event_type == event && values.contains(value) && ts - last_ts >= *min_delay {
                            let random = pseudo_random(group_index as u32, jumps.len() as u32) * 2.0 - 1.0;
                            jumps.push((*ts, CAR_JUMP_VELOCITY * (1.0 + random * randomness.max(0.05) * 2.0)));
                            last_ts = *ts;
                        }
                    }

                    GroupAnim::CarJump {
                        jumps: jumps.into_boxed_slice(),
                    }
                },
                PackGroup::SinMove { event, start, end, start_value_offset } => GroupAnim::SinMove {
                    start: to_vec(start),
                    end: to_vec(end),
                    events: Box::from_iter(events.iter().filter(|(_, event_type, _, _)| event_type == event).map(|(ts, _, value, _)| (*ts, *value))),
                    start_value_offset: *start_value_offset,
                },
                PackGroup::SmoothStep { event, step, clamp, min, max } => GroupAnim::SmoothStep {
                    step: to_vec(step),
                    events: Box::from_iter(events.iter().filter(|(_, event_type, _, _)| event_type == event).map(|(ts, _, value, _)| {
                        let value = if *clamp { (*value).clamp(*min, (*max).max(*min)) } else { *value };
                        (*ts, (value - 4) as f32)
                    })),
                },
                PackGroup::Rotate { event, side, pair, pivot, axis, start_angle, speed_mul, switch_event, z_offset } => {
                    let axis = to_vec(axis);
                    if axis.magnitude2() < 1e-6 {
                        return GroupAnim::Static;
                    }

                    let pair_opt = usize::try_from(*pair).ok().filter(|pair| *pair < 4096 && (side == "l" || side == "r"));

                    if let Some(pair) = pair_opt {
                        if pairs.len() <= pair {
                            pairs.resize_with(pair + 1, || PairParam {
                                left_opt: None,
                                right_opt: None,
                                event_l: i32::MIN,
                                event_r: i32::MIN,
                                switch_event: -1,
                                z_offset: 0.0,
                            });
                        }

                        let pair_param = &mut pairs[pair];
                        if side == "l" {
                            pair_param.left_opt = Some(group_index);
                            pair_param.event_l = *event;
                        } else {
                            pair_param.right_opt = Some(group_index);
                            pair_param.event_r = *event;
                        }
                        pair_param.switch_event = *switch_event;
                        pair_param.z_offset = *z_offset;
                    }

                    GroupAnim::Rotate(RotateParam {
                        event: *event,
                        pair_opt,
                        pivot: to_vec(pivot),
                        axis: axis.normalize(),
                        start_angle: *start_angle,
                        speed_mul: *speed_mul,
                    })
                },
                PackGroup::Other => GroupAnim::Static,
            }
        }));

        // Track lane rings.

        let ring_sets = Box::from_iter(pack.rings.iter().map(|ring_set| create_ring_set(ring_set, model_reg, &mesh_data, &get_slot, &get_lights, baked, &glow_ctx)));

        // Bloom fog, sky and directional lights.

        let fog_env_opt = fog_opt.map(|fog| FogEnv::new(&pack, fog, &get_slot, probe_lod_offset));
        if let Some(fog_env) = &fog_env_opt && let Some(texture) = strip_texture_opt {
            fog_env.set_strip_texture(texture);
        }

        // Particles (dust), only with the look of Beat Saber (bloom fog).

        let particle_systems = if fog_env_opt.is_some() {
            Box::from_iter(pack.particles.iter().map(|param| ParticleSystem::new(model_reg, param)))
        } else {
            Box::from([])
        };

        // Particle systems with textured quads, driven by a light or by events. Each texture has
        // its own model type (slot), so all particles of a texture are drawn instanced.
        let tex_particles = if fog_env_opt.is_some() {
            let mut slots: Vec<&str> = Vec::new();
            let mut out = Vec::new();
            for (param, tex_opt) in pack.tex_particles.iter().zip(pack_data.tex_particle_textures.iter()) {
                let Some(tex) = tex_opt else {
                    continue;
                };
                let slot = slots.iter().position(|name| *name == param.tex.as_str()).unwrap_or_else(|| {
                    slots.push(param.tex.as_str());
                    slots.len() - 1
                });
                let Some(mut system) = TexParticleSystem::new(model_reg, param, slot, tex) else {
                    continue; // No free slot (more textures than TEX_PARTICLE_SLOTS).
                };
                let event_opt = match system.driver() {
                    PackParticleDriver::Event { on_start, color0, color1, highlight0, highlight1, .. } => {
                        let state = ParticleEventState::new(*on_start, [palette.resolve(color0, "env0", 1.0), palette.resolve(color1, "env1", 1.0), palette.resolve(highlight0, "env0", 1.0), palette.resolve(highlight1, "env1", 1.0)]);
                        system.set_start_color(state.particle_color);
                        Some(state)
                    }
                    PackParticleDriver::Light { .. } | PackParticleDriver::Lights { .. } => None,
                };
                system.set_fog(pack.fog);
                out.push((system, event_opt));
            }
            out.into_boxed_slice()
        } else {
            Box::from([])
        };

        // Events of the moving effects (without effects only the default events).

        let mut event_types: Vec<i32> = Vec::new();
        for group in groups.iter() {
            if let GroupAnim::Rotate(param) = group {
                event_types.push(param.event);
            }
        }
        for pair in pairs.iter() {
            event_types.push(pair.switch_event);
        }
        for ring_set in ring_sets.iter() {
            event_types.extend(ring_set.spin_opt.as_ref().map(|spin| spin.event));
            event_types.extend(ring_set.zoom_opt.as_ref().map(|zoom| zoom.event));
        }
        event_types.extend(pack.mesh_particles.iter().map(|particles| particles.event));
        event_types.retain(|event_type| *event_type >= 0);
        event_types.sort_unstable();
        event_types.dedup();

        let move_events = {
            let mut counts = vec![0u32; event_types.len()];

            Box::from_iter(events.iter().filter_map(|(ts, event_type, value, _)| {
                let index = event_types.binary_search(event_type).ok()?;
                counts[index] += 1;

                Some(EnvEvent {
                    ts: *ts,
                    event_type: *event_type,
                    value: *value,
                    same_type_index: counts[index],
                })
            }))
        };

        let group_colors = Box::from_iter(group_color_events.into_iter().filter_map(|(light_id, events, default_opt)| get_slot(light_id).map(|slot| (slot, events, default_opt))));

        let anim_opt = (!pack.anim_nodes.is_empty()).then(|| AnimState::new(&pack.anim_nodes, &pack, &mut group_events));

        // Float FX: runtime objects of the pack renderers (see the creation above).
        let mut fx_renderers = Vec::with_capacity(pack.renderers.len());
        let (mut renderer_index, mut glow_index) = (0, 0);
        for renderer in pack.renderers.iter() {
            if pack.meshes.is_empty() {
                break;
            }
            if renderer.emissive.is_some() {
                fx_renderers.push(FxRenderer::Glow(glow_index));
                glow_index += 1;
            } else {
                fx_renderers.push(if renderer.mat.is_some() || renderer.lightning.is_some() || renderer.texmesh.is_some() { FxRenderer::Lit(renderer_index) } else { FxRenderer::Other(renderer_index) });
                renderer_index += 1;
            }
        }
        let fx_opt = FxState::new(&pack, &group_events, &fx_renderers, renderers.len(), glows.len());
        let lookup_opt = Lookup::new(&pack, &fx_renderers, renderers.len());

        // Performance: smaller shader variant of the surfaces without float FX material properties.
        for (index, renderer) in renderers.iter().enumerate() {
            if let Surface::Lit(model, _) = &renderer.model && fx_opt.as_ref().is_none_or(|fx| fx.output.renderer_props[index].iter().all(|prop| *prop == 0)) {
                model.set_no_fx();
            }
        }

        let light_mixes = Box::from_iter(pack.material_light_mixes.iter().filter_map(|mix| {
            let lit = Box::from_iter(mix.renderers.iter().filter_map(|pack_renderer| match fx_renderers.get(*pack_renderer as usize) {
                Some(FxRenderer::Lit(index)) => Some(*index),
                _ => None,
            }));
            (!lit.is_empty()).then(|| (lit, mix.second, create_light_mix(mix, &get_slot)))
        }));

        // Mesh particles started by events (the balloons of Lizzo), shaded like the surfaces.
        let mesh_particles = Box::from_iter(pack.mesh_particles.iter().filter(|_| fog_env_opt.is_some()).map(|pack_particles| {
            let mat = Rc::new(SurfaceMat::new(&pack_particles.mat, &get_slot, BakedAvail { lightmaps: false, ..baked }, [1.0, 1.0, 0.0, 0.0]));
            let particles = create_mesh_particles(pack_particles);
            let models = Box::from_iter((0..particles.get_max_particles()).map(|_| {
                let model = create_lit_surface(model_reg, &mesh_data, pack_particles.mesh, &mat);
                model.set_visible(false);
                model
            }));
            MeshParticlesInst { event: pack_particles.event, particles, models, visible: std::cell::Cell::new(0) }
        }));

        // Fires (Pyro, Metallica), started by the color events of their light group element.
        let fires = fx_parts_opt.as_ref().map_or_else(|| Box::from([]), |parts| create_fires(model_reg, &pack, parts, &group_events, &get_slot, &get_group, &fx_renderers));
        // Lightnings (Gaga, Halloween 2026, Metallica).
        let lightnings = fx_parts_opt.as_ref().map_or_else(|| Box::from([]), |parts| Box::from_iter((0..pack.renderers.len()).filter_map(|index| create_lightning(model_reg, &pack, parts, &get_slot, &get_group, &fx_renderers, index))));
        // Equalizers (DaftPunk, RockMixtape).
        let spectros: Box<[SpectroInst]> = fx_parts_opt.as_ref().map_or_else(|| Box::from([]), |parts| pack.renderers.iter().enumerate().filter_map(|(index, renderer)| {
            let spectro = renderer.spectro.as_ref()?;
            let Some(FxRenderer::Other(renderer)) = fx_renderers.get(index) else {
                return None;
            };
            Some(SpectroInst {
                renderer: *renderer,
                parts: spectro.parts.iter().enumerate().filter_map(|(part_index, part)| {
                    let slots = std::array::from_fn(|i| part.lights.get(i).and_then(|light| get_slot(*light)));
                    Some((parts.create_spectro(model_reg, index, part_index)?, slots))
                }).collect(),
                params: [spectro.base, spectro.range, spectro.intensity, spectro.white_boost],
                alpha_mul: spectro.alpha_mul,
            })
        }).collect());
        let lightning_timing = pack.lightning_tex.as_ref().map_or_else(|| Box::from([]), |tex| tex.timing.clone().into_boxed_slice());

        // Objects switched by events (without effects only the default events).
        let switch_events: Vec<(f32, i32, i32)> = events.iter().map(|(ts, event_type, value, _)| (*ts, *event_type, *value)).collect();
        let switches_opt = EventSwitches::new(&pack, &fx_renderers, renderers.len(), glows.len(), &switch_events, &switch_boost_events, keywords);

        // Textured meshes (crowds, Britney's tube, visor texts of DaftPunk, Billie's rain).
        let texmeshes = texmesh_parts_opt.as_ref().map_or_else(|| Box::from([]), |parts| create_texmeshes(model_reg, &pack, parts, &get_slot, &fx_renderers, &switch_events));

        // Glowing rectangles of the player platform (RectangleFakeGlow).
        let unlit_spectros: Box<[UnlitSpectroInst]> = if fog_env_opt.is_some() {
            pack.unlit_spectrograms.iter().map(|spectro| {
                let bars = spectro.quads.iter().map(|_| {
                    let bar = model_reg.create(SpectroBarParam);
                    bar.set_visible(false);
                    bar
                }).collect();
                UnlitSpectroInst { color: spectro.color, scale: spectro.scale, quads: spectro.quads.clone().into_boxed_slice(), bars }
            }).collect()
        } else {
            Box::from([])
        };

        let rect_glows: Box<[RectGlowInst]> = pack.rect_glows.iter().map(|glow| {
            let model = model_reg.create(RectGlowParam::new(None));
            model.set_transform(glow.half_size, glow.half_edge, &to_quat(&glow.rot), &to_vec(&glow.pos));
            let c = glow.color;
            let base = [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), c[3]];
            model.set_color(base);
            model.set_visible(true);
            RectGlowInst { model, light_opt: glow.light, base, rgb: std::cell::Cell::new([base[0], base[1], base[2]]) }
        }).collect();

        // Sprites of the player platform with a light (SpriteLightWithId), e.g. the feet icon.
        let mut sprite_index = vec![None; pack.sprite_lights.len()];
        let mut sprite_count = 0usize;
        // Sprites with the same texture share a texture slot (one model type per texture).
        let sprite_slots = sprite_light_slots(pack.sprite_lights.iter().map(|sprite| sprite.tex.as_str()));
        let sprite_lights: Box<[SpriteLightInst]> = pack.sprite_lights.iter().zip(pack_data.sprite_textures.into_iter()).zip(sprite_slots).enumerate().filter_map(|(index, ((sprite, tex_opt), slot_opt))| {
            let tex = tex_opt?;
            let Some(model) = slot_opt.and_then(|slot| create_sprite_light(model_reg, slot, tex, sprite.size, sprite.pivot)) else {
                eprintln!("environment: too many sprite textures, sprite {} ({}) not shown", index, sprite.tex);
                return None;
            };
            sprite_index[index] = Some(sprite_count);
            sprite_count += 1;
            model.set_transform(&to_quat(&sprite.rot), &to_vec(&sprite.pos));
            let c = sprite.color;
            let base = match &sprite.scheme_color {
                Some(scheme) => scheme_sprite_color(&palette.get_saber_color(scheme.color_type), scheme),
                None => [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), c[3]],
            };
            model.set_color(base);
            let additive = sprite.blend == SpriteBlend::Add;
            model.set_blend(additive, sprite.boost.unwrap_or([0.0, 0.0]));
            model.set_visible(!sprite.hit); // Hit points: shown on a hit.
            let anim_opt = usize::try_from(sprite.anim).ok().map(|node| (node, to_quat(&sprite.rot), to_vec(&sprite.pos)));
            let slot_opt = sprite.light.as_ref().and_then(|light| get_slot(light.id)).filter(|slot| group_colors.iter().any(|(group_slot, _, _)| group_slot == slot));
            Some(SpriteLightInst { model, hit: sprite.hit, light_opt: sprite.light.clone(), additive, base, set: std::cell::Cell::new(false), rgb: std::cell::Cell::new([base[0], base[1], base[2]]), anim_opt, slot_opt, state: std::cell::Cell::new(None) })
        }).collect();

        // The flickering E of the menu logo.
        let flicker_opt = pack.flicker.as_ref().filter(|flicker| flicker.sprite < sprite_lights.len()).map(|flicker| FlickerInst {
            pack: flicker.clone(),
            slot_opt: get_slot(flicker.light_id),
            sprite: flicker.sprite,
            boost: pack.sprite_lights.get(flicker.sprite).and_then(|sprite| sprite.boost).unwrap_or([0.0, 0.0]),
            off: std::cell::Cell::new(false),
        });

        // Lasers reflected by colliders.
        let mut reflections: Box<[ReflectInst]> = pack.reflections.iter().filter(|reflection| (reflection.tube as usize) < tubes.len()).map(reflect_inst).collect();

        // Hit points of the lasers: their sprites.
        let set_sprite = |collision: &mut TubeCollision| if let Some(hit) = &mut collision.hit_opt {
            hit.sprite_opt = usize::try_from(hit.pack.sprite).ok().and_then(|index| sprite_index.get(index).copied().flatten());
        };
        for tube in tubes.iter_mut() {
            if let Some(collision) = &mut tube.collision_opt {
                set_sprite(collision);
            }
        }
        for reflection in reflections.iter_mut() {
            set_sprite(&mut reflection.hit);
            for (_, _, hit) in reflection.bounces.iter_mut() {
                set_sprite(hit);
            }
        }

        // Colliders hit by the lasers.
        let colliders_opt = (!pack.colliders.is_empty() && (pack.tubes.iter().any(|tube| tube.collision.is_some()) || !reflections.is_empty())).then(|| create_colliders(&pack, &pack_data.collider_tris, &|group| get_group(group)));
        let reflect_values: Box<[Option<f32>]> = pack.colliders.iter().map(|collider| collider.reflect).collect();

        // Screens with a video or the cover (Pyro).
        let video_opt = pack.video.as_ref().zip(video_mesh_opt.as_ref()).zip(fog_env_opt.as_ref()).and_then(|((video, (vertices, indices)), fog_env)| {
            VideoScreen::new(model_reg, video, &pack_data.dir, vertices, indices, &switch_events, level.cover_opt, fog_env)
        });

        // Characters (BTS), with the particles in a slot no other particles use.
        let spawner_opt = pack.characters.as_ref().map(|characters| {
            let slot = pack.tex_particles.iter().map(|param| param.tex.as_str()).collect::<std::collections::HashSet<_>>().len();
            let light = palette.get_type_color(0, false);
            let characters_opt = level.character_path_opt.filter(|_| fog_env_opt.is_some()).and_then(|path| Characters::new(model_reg, characters, &pack_data.dir, pack_data.shard_texture.as_ref(), slot, &switch_events, path, [light[0], light[1], light[2]]));
            SpawnerInst::new(characters, characters_opt, &fx_renderers, &sprite_index)
        });

        let slots_len = slots.len();
        let groups_len = groups.len();
        let pairs_len = pairs.len();

        let mut runtime = Self {
            show,
            slots: slots.into_boxed_slice(),
            states: vec![[0.0; 4]; slots_len],
            renderers,
            glows,
            tubes,
            groups,
            cars,
            movements,
            poses: vec![GroupPose::translation(Vector3::zero()); groups_len],
            pairs: pairs.into_boxed_slice(),
            ring_sets,
            events: move_events,
            group_colors,
            light_mixes,
            anim_opt,
            fx_opt,
            lookup_opt,
            switches_opt,
            spawner_opt,
            video_opt,
            pack_fog: pack.fog,
            palette: palette.clone(),
            fog_env_opt,
            has_spectrograms,
            has_transform_spectrograms,
            spectrogram: std::cell::Cell::new([0.0; 64]),
            particle_systems,
            tex_particles,
            eye: Vector3::new(0.0, 0.0, 1.7),
            eye_rot_opt: None,
            rect_glows,
            unlit_spectros,
            sprite_lights,
            flicker_opt,
            fires,
            lightnings,
            lightning_timing,
            spectros,
            texmeshes,
            mesh_particles,
            colliders_opt,
            reflections,
            reflect_values,
            sprite_index: sprite_index.into_boxed_slice(),
            rotate_states: vec![RotateState::default(); groups_len],
            pair_states: vec![PairState::default(); pairs_len],
            event_index: 0,
            last_ts_opt: None,
            frame: 0,
            fixed_time: 0.0,
            rng: Rng::new(0x5EED_1234),
            fail_ts_opt: None,
        };

        runtime.reset_simulation();
        runtime
    }

    fn reset_simulation(&mut self) {
        for (state, group) in self.rotate_states.iter_mut().zip(self.groups.iter()) {
            *state = RotateState::default();

            // LightPairRotationEventEffect.Start applies the start angle.
            if let GroupAnim::Rotate(param) = group {
                if param.pair_opt.is_some() {
                    state.angle = param.start_angle;
                }
            }
        }

        for state in self.pair_states.iter_mut() {
            *state = PairState::default();
        }

        for ring_set in self.ring_sets.iter_mut() {
            ring_set.reset();
        }

        for car in self.cars.iter_mut() {
            car.reset();
        }

        for movement in self.movements.iter_mut() {
            movement.reset();
        }

        for particle_system in self.particle_systems.iter_mut() {
            particle_system.reset();
        }

        let rng = &mut self.rng;
        for (system, event_opt) in self.tex_particles.iter_mut() {
            if let Some(event) = event_opt {
                event.reset();
                system.set_start_color(event.particle_color);
            }
            system.reset(&mut || rng.value());
        }

        for mesh_particles in self.mesh_particles.iter_mut() {
            mesh_particles.particles.reset();
        }

        self.event_index = 0;
        self.last_ts_opt = None;
        self.fixed_time = 0.0;
        self.rng = Rng::new(0x5EED_1234);
    }

    // Pause: the characters are hidden (BTSCharacterSpawnController), nothing else changes.
    pub fn set_paused(&mut self, paused: bool) {
        if let Some(characters) = self.spawner_opt.as_mut().and_then(|spawner| spawner.characters_opt.as_mut()) && characters.hidden != paused {
            characters.hidden = paused;
            if let Some(ts) = self.last_ts_opt {
                self.update(ts);
            }
        }
    }

    // Offset of the notes for the height of the player [m], the characters follow it.
    pub fn set_jump_offset_y(&mut self, jump_offset_y: f32) {
        if let Some(characters) = self.spawner_opt.as_mut().and_then(|spawner| spawner.characters_opt.as_mut()) {
            characters.jump_offset_y = jump_offset_y;
        }
    }

    // Emitters of the particle systems follow this position (menu: the dust around the head).
    pub fn set_particle_origin(&mut self, origin: Vector3<f32>) {
        for particle_system in self.particle_systems.iter_mut() {
            particle_system.set_origin(origin);
        }
    }

    // Pose of the main camera (head) in the game: the particle systems with
    // MoveAndRotateWithMainCamera (Beat Saber: OnPreCullCallback, position = camera position +
    // initial position, rotation = camera rotation * initial rotation) follow it. The emitter turns
    // with the head (its shape), its position offset is not turned.
    pub fn set_camera_pose(&mut self, head_pos: Vector3<f32>, head_rot_opt: Option<Quaternion<f32>>) {
        self.eye = head_pos;
        self.eye_rot_opt = head_rot_opt;
        for particle_system in self.particle_systems.iter_mut().filter(|particle_system| particle_system.follows_camera()) {
            particle_system.set_origin(head_pos);
            particle_system.set_rotation(head_rot_opt.unwrap_or(Quaternion::one()));
        }
    }

    // State (rgb, alpha) of a light id after the last update (black, if no light of the
    // environment has it). Beat Saber: lights of the game scene with an id, e.g. the beat lines
    // (BeatLine, id 5), get the color of the environment's light events.
    // The environment has spectrograms, see set_spectrogram().
    pub fn has_spectrograms(&self) -> bool {
        (self.has_spectrograms && self.fog_env_opt.is_some()) || self.has_transform_spectrograms
    }

    // Length of the song [s] (Beat Saber: IAudioTimeSource.songEndTime), for the last fires.
    pub fn set_song_end(&mut self, song_end: f32) {
        for fire in self.fires.iter_mut() {
            fire.effect.set_song_end(song_end);
        }
    }

    // Values of the spectrograms (Beat Saber: BasicSpectrogramData.ProcessedSamples).
    pub fn set_spectrogram(&self, values: &[f32; 64]) {
        self.spectrogram.set(*values);
        if let Some(fog_env) = &self.fog_env_opt {
            fog_env.set_spectrogram(values);
        }
    }

    // Pose of a tube (animated node, group or static): rotation and the start of the tube.
    fn tube_pose(&self, tube: &TubeInst) -> (Quaternion<f32>, Vector3<f32>) {
        if let Some(anim) = &self.anim_opt && let Some(node) = tube.anim_opt {
            let (_, rot, pos) = anim.apply(node, &Vector3::new(1.0, 1.0, 1.0), &tube.rot, &tube.pos);
            (rot, pos)
        } else if let Some(group) = tube.group_opt {
            self.poses[group].apply(&tube.rot, &tube.pos)
        } else {
            (tube.rot, tube.pos)
        }
    }

    // TubeBloomPrePassLightReflectionEffect.LateUpdate: only when the main tube has enabled
    // renderers (otherwise its bounces are hidden here). The main tube is cut at the hit (with its
    // hit point); a hit collider with a ColliderEventEffect value > 0 activates the next bounce
    // with the color of the main tube (SetActive, SetData), and so on.
    fn reflect_tubes(&self, ts: f32) -> Vec<Option<TubeForced>> {
        let mut forced = vec![None; if self.reflections.is_empty() { 0 } else { self.tubes.len() }];
        let Some((colliders, _)) = &self.colliders_opt else {
            return forced;
        };
        let values = |collider: usize| {
            self.fx_opt.as_ref().and_then(|fx| fx.output.collider_values.get(collider).copied().flatten())
                .or_else(|| self.reflect_values.get(collider).copied().flatten())
        };

        for reflection in self.reflections.iter() {
            let tube = &self.tubes[reflection.tube];
            let state = tube.slot_opt.map_or([0.0; 4], |slot| self.states[slot]);
            let visible = state[3] * tube.gain > MIN_VISIBLE || tube.glow_opt.as_ref().is_some_and(|glow| (state[3] * glow.alpha_mul).max(glow.min_alpha) > 0.001);
            let hidden = TubeForced { visible: false, rot: tube.rot, pos: tube.pos, length: 0.0, frac_opt: None, state };
            if !visible {
                self.update_hit_point(&reflection.hit, None, ts);
                for (bounce, _, hit) in reflection.bounces.iter() {
                    if let Some(slot) = forced.get_mut(*bounce) {
                        *slot = Some(hidden);
                    }
                    self.update_hit_point(hit, None, ts);
                }
                continue;
            }

            let (rot, pos) = self.tube_pose(tube);
            let length = tube.scale.z;
            let origin = pos + rot * reflection.origin;
            let dir = rot * reflection.dir;
            let hit = reflect_raycast(colliders, &values, origin, dir, length, reflection.mask);
            // The ray starts at the effect: the cut from the start of the tube.
            let start_dist = (origin - pos).dot(dir);
            let frac_opt = hit.map(|(dist, ..)| ((start_dist + dist) / length.max(1e-6)).clamp(0.0, 1.0));
            forced[reflection.tube] = Some(TubeForced { visible: true, rot, pos, length, frac_opt, state });
            self.update_hit_point(&reflection.hit, hit.map(|(dist, point, normal, _)| (point, normal, (dist / length.max(1e-6)).clamp(0.0, 1.0))), ts);

            let centers: Vec<f32> = reflection.bounces.iter().map(|(_, center, _)| *center).collect();
            let bounces = reflect_bounces(colliders, &values, reflection.mask, &centers, dir, length, hit);
            for ((bounce, _, hit_point), result) in reflection.bounces.iter().zip(bounces.into_iter()) {
                let Some(slot) = forced.get_mut(*bounce) else {
                    continue;
                };
                match result {
                    Some((start, rot, len, frac_opt, hit)) => {
                        *slot = Some(TubeForced { visible: true, rot, pos: start, length: len, frac_opt, state });
                        self.update_hit_point(hit_point, hit.map(|(dist, point, normal, _)| (point, normal, (dist / len.max(1e-6)).clamp(0.0, 1.0))), ts);
                    },
                    None => {
                        *slot = Some(hidden);
                        self.update_hit_point(hit_point, None, ts);
                    },
                }
            }
        }

        forced
    }

    // Hit point of a laser (TubeBloomPrePassLightCollisionEffect.UpdateExternal and the
    // UpdateHitPointsJob): on a hit at the point, turned to the normal (LookRotation), the light
    // with the intensity _hitPointDistanceToAlphaCurve(fraction); hidden without a hit.
    fn update_hit_point(&self, collision: &TubeCollision, hit_opt: Option<(Vector3<f32>, Vector3<f32>, f32)>, ts: f32) {
        let Some(hit) = &collision.hit_opt else {
            return;
        };
        let Some(sprite) = hit.sprite_opt.and_then(|index| self.sprite_lights.get(index)) else {
            return;
        };

        let color_opt = hit_opt.and_then(|(point, normal, frac)| {
            let light = if self.fail_ts_opt.is_some() { [0.0; 4] } else { self.show.get_state(hit.pack.light.id, ts) };
            let color = hit.color(light, animcurve::eval(&hit.curve, frac))?;
            let rot = look_rotation_rs(normal);
            sprite.model.set_transform(&rot, &(point + rot * to_vec(&hit.pack.offset)));
            Some(color)
        });

        match color_opt {
            Some(c) => {
                // Custom/CustomParticles (blend One One, no SQUARE_ALPHA): rgb * alpha * _AlphaMultiplier
                // * texture (the sprite path squares its texture, the importer stored its root).
                let a = c[3] * hit.pack.alpha_mul;
                sprite.model.set_color([c[0] * a, c[1] * a, c[2] * a, 1.0]);
                sprite.model.set_visible(true);
            },
            None => sprite.model.set_visible(false),
        }
    }

    pub fn light_state(&self, light_id: i32) -> Rgba {
        match self.slots.binary_search(&light_id) {
            Ok(slot) => self.states[slot],
            Err(_) => [0.0; 4],
        }
    }

    pub fn update(&mut self, ts: f32) {
        // After the level failed the events of the map stop (their time stays), the simulation
        // (rings) goes on.
        let sim_ts = ts;
        let ts = self.fail_ts_opt.map_or(ts, |fail_ts| fail_ts.min(ts));

        self.show.update(ts);

        for (state, light_id) in self.states.iter_mut().zip(self.slots.iter()) {
            *state = if self.fail_ts_opt.is_some() { [0.0; 4] } else { self.show.get_state(*light_id, ts) };
        }

        // Unlit spectrograms: the bars of the current spectrum.
        let values = self.spectrogram.get();
        for spectro in self.unlit_spectros.iter() {
            for (quad, bar) in spectro.quads.iter().zip(spectro.bars.iter()) {
                match unlit_spectro_bar(quad, &values, spectro.scale) {
                    Some((size, rot, pos)) => {
                        bar.set(spectro.color, size, &rot, &pos);
                        bar.set_visible(true);
                    }
                    None => bar.set_visible(false),
                }
            }
        }

        // Glowing rectangles: RectangleFakeGlowLightWithId.ColorWasSet, the alpha times _alphaMul,
        // at least _minAlpha.
        for glow in self.rect_glows.iter() {
            let color = match glow.light_opt {
                Some((light_id, min_alpha, alpha_mul)) => {
                    let state = if self.fail_ts_opt.is_some() { [0.0; 4] } else { self.show.get_state(light_id, ts) };
                    // A light that is off keeps its color, only its alpha is 0 (the min. alpha
                    // can still show it).
                    if state[3] > 0.0 {
                        glow.rgb.set([state[0], state[1], state[2]]);
                    }
                    let rgb = glow.rgb.get();
                    [rgb[0], rgb[1], rgb[2], (state[3] * alpha_mul).max(min_alpha)]
                },
                None => glow.base,
            };
            glow.model.set_color(color);
        }

        // Light groups: the color of an element replaces the state once its events started.

        if !self.group_colors.is_empty() {
            let boost = self.show.is_boost();
            let palette = &self.palette;
            let get_color = |color_type: i32| palette.get_type_color(color_type, boost);
            let white = palette.get_type_color(2, false);

            for (slot, events, default_opt) in self.group_colors.iter() {
                let state_opt = match default_opt {
                    // WhiteColorOrAlphaGroupEffect.GetColor.
                    Some(default) => lightgroups::eval_color_alpha(events, ts, &|color_type| lightgroups::white_color_or_alpha(color_type, default, &white)),
                    None => lightgroups::eval_color(events, ts, &get_color),
                };
                if let Some(state) = state_opt {
                    self.states[*slot] = state;
                }
            }
        }

        // Fires: their light gets the color of the fire (FireEffect.NotifyAlphaWasChanged).
        let fire_states: Vec<Option<FireState>> = self.fires.iter().map(|fire| fire.effect.eval(ts)).collect();
        for (fire, state_opt) in self.fires.iter().zip(fire_states.iter()) {
            if let Some((slot, color)) = &fire.light_opt {
                self.states[*slot] = [color[0], color[1], color[2], state_opt.map_or(0.0, |state| state.light)];
            }
        }

        // Sprites with a light: SpriteLightWithId.ColorWasSet. Like the glowing rectangles, a light
        // that is off keeps its color; until the light was on, the sprite keeps the color of its
        // renderer.
        for (sprite_index, sprite) in self.sprite_lights.iter().enumerate() {
            // The flickering E of the menu logo: off with the color black and the material
            // AfterGeometryNoGlowSprite (premultiplied alpha, so the E darkens what is behind it).
            if let Some(flicker) = &self.flicker_opt && flicker.sprite == sprite_index {
                let off = flicker.off.get();
                sprite.model.set_blend(sprite.additive && !off, flicker.boost);
                sprite.model.set_color(if off { [0.0, 0.0, 0.0, 1.0] } else { sprite.base });
                continue;
            }
            if sprite.hit {
                continue; // Hit point of a laser (see the tubes).
            }
            let Some(light) = &sprite.light_opt else {
                continue; // Static color (set at the start).
            };
            // The state of the light, with the color of its light group element (v3 maps).
            let state = if self.fail_ts_opt.is_some() {
                [0.0; 4]
            } else if let Some(slot) = sprite.slot_opt {
                self.states[slot]
            } else {
                self.show.get_state(light.id, ts)
            };
            // Performance: up to 600 sprites (Lizzo), the color only changes with the light.
            if sprite.state.replace(Some(state)) == Some(state) {
                continue;
            }
            if state[3] > 0.0 {
                sprite.rgb.set([state[0], state[1], state[2]]);
                sprite.set.set(true);
            }
            if sprite.set.get() {
                let rgb = sprite.rgb.get();
                let (color, visible_opt) = sprite_light_color(light, sprite.base, [rgb[0], rgb[1], rgb[2], state[3]]);
                sprite.model.set_color(color);
                if let Some(visible) = visible_opt {
                    sprite.model.set_visible(visible);
                }
            }
        }

        if let Some(fx) = &mut self.fx_opt {
            fx.update(ts);
            fx.update_spectro(&self.spectrogram.get());

            if let Some(fog_env) = &self.fog_env_opt {
                fog_env.set_sdf_points(&fx.output.sdf_points);
            }
        }

        if let Some(lookup) = &mut self.lookup_opt && let Some(fx) = &self.fx_opt {
            lookup.begin(ts, &fx.output.lookup, &fx.output.renderer_off);
        }

        // Characters (BTS).
        if let Some(spawner) = &mut self.spawner_opt {
            let light_of = |light_id: i32| self.slots.binary_search(&light_id).map_or([0.0; 4], |slot| self.states[slot]);
            let eye = self.eye;
            spawner.view_opt = spawner.characters_opt.as_mut().and_then(|characters| {
                let light = light_of(characters.pack.light);
                characters.update(sim_ts, &eye, light, light_of(5))
            });
            if let Some(anim) = &mut self.anim_opt {
                anim.moved = spawner.moved();
            }
            for sprite in spawner.floor.iter() {
                let color_opt = spawner.view_opt.as_ref().map(|view| view.floor).filter(|color| color[3] > 0.0);
                if let Some(color) = color_opt {
                    self.sprite_lights[*sprite].model.set_color(color);
                }
                self.sprite_lights[*sprite].model.set_visible(color_opt.is_some());
            }
        }

        if let Some(anim) = &mut self.anim_opt {
            anim.update(
                ts,
                self.fx_opt.as_ref().map(|fx| &fx.output.scales[..]),
                self.fx_opt.as_ref().map(|fx| &fx.output.positions[..]),
                &self.spectrogram.get(),
                self.lookup_opt.as_ref().map(|lookup| &lookup.skip_nodes[..]),
            );
        }

        if let Some(lookup) = &mut self.lookup_opt {
            lookup.update(&|index| {
                let renderer = &self.renderers[index];
                match (&self.anim_opt, renderer.anim_opt) {
                    (Some(anim), Some(node)) => anim.apply(node, &renderer.scale, &renderer.rot, &renderer.pos),
                    _ => (renderer.scale, renderer.rot, renderer.pos),
                }
            });
        }

        // Sprites under an animated node (e.g. the buildings of TheWeeknd moved by light group
        // translations).
        if let Some(anim) = &self.anim_opt {
            for sprite in self.sprite_lights.iter() {
                if let Some((node, rot, pos)) = &sprite.anim_opt {
                    let (_, rot, pos) = anim.apply(*node, &Vector3::new(1.0, 1.0, 1.0), rot, pos);
                    sprite.model.set_transform(&rot, &pos);
                }
            }
        }

        // Moving effects, simulated frame by frame (restart when the time jumps back).

        if self.last_ts_opt.is_some_and(|last_ts| sim_ts < last_ts - 0.1) {
            self.reset_simulation();
        }

        let dt = self.last_ts_opt.map_or(0.0, |last_ts| (sim_ts - last_ts).clamp(0.0, MAX_FRAME_DT));
        self.last_ts_opt = Some(sim_ts);
        self.frame += 1;

        // FixedUpdate: rings.
        self.fixed_time += dt;
        while self.fixed_time >= FIXED_DT {
            self.fixed_time -= FIXED_DT;

            for ring_set in self.ring_sets.iter_mut() {
                ring_set.fixed_update(FIXED_DT);
            }
        }

        // Update: rotating lights.
        for state in self.rotate_states.iter_mut() {
            if state.enabled {
                state.angle += dt * state.speed;
            }
        }

        // Events.
        while let Some(event) = self.events.get(self.event_index).copied() {
            if event.ts > ts {
                break;
            }

            self.event_index += 1;
            self.handle_event(&event);
        }

        // Group transforms.

        let car_poses: Vec<CarPose> = self.cars.iter_mut().map(|car| car.update(ts)).collect();
        let movement_offsets: Vec<[f32; 3]> = self.movements.iter_mut().map(|movement| movement.update(ts)).collect();

        for (group_index, (pose, group)) in self.poses.iter_mut().zip(self.groups.iter()).enumerate() {
            *pose = match group {
                GroupAnim::Car { car, pivot, axis } => {
                    let car_pose = car_poses[*car];
                    GroupPose {
                        rot: Quaternion::from_axis_angle(*axis, Rad(car_pose.body_angle)),
                        pivot: *pivot,
                        offset: Vector3::new(0.0, 0.0, car_pose.body_dy),
                    }
                },
                GroupAnim::CarWheel(car) => GroupPose::translation(Vector3::new(0.0, 0.0, car_poses[*car].wheel_dy)),
                GroupAnim::StepGroup { step, base, events } => {
                    // The elements stay at their scene positions until the first tween (an event
                    // with a next one) runs.
                    if events.len() >= 2 && events[0].0 <= ts {
                        GroupPose::translation(*step * smooth_step_at(events, ts) + *base)
                    } else {
                        GroupPose::translation(Vector3::zero())
                    }
                },
                GroupAnim::Movement(movement) => {
                    let o = movement_offsets[*movement];
                    GroupPose::translation(Vector3::new(o[0], o[1], o[2]))
                },
                GroupAnim::Floating { param, axes } => {
                    let p = carphys::floating_point(param, sim_ts);
                    GroupPose::translation(axes[0] * p[0] + axes[1] * p[1] + axes[2] * p[2])
                },
                GroupAnim::CarJump { jumps } => {
                    let index = jumps.partition_point(|(jump_ts, _)| *jump_ts <= ts);
                    if index > 0 {
                        let (jump_ts, velocity) = jumps[index - 1];
                        let dt = ts - jump_ts;
                        GroupPose::translation(Vector3::new(0.0, 0.0, (velocity * dt - 0.5 * G * dt * dt).max(0.0)))
                    } else {
                        GroupPose::translation(Vector3::zero())
                    }
                },
                GroupAnim::SinMove { start, end, events, start_value_offset } => {
                    let index = events.partition_point(|(event_ts, _)| *event_ts <= ts);
                    let phase = if index > 0 {
                        let (event_ts, speed) = events[index - 1];
                        let phase0 = if speed == 0 {
                            *start_value_offset
                        } else {
                            pseudo_random(index as u32, 7) * std::f32::consts::TAU
                        };

                        phase0 + speed as f32 * 0.5 * (ts - event_ts)
                    } else {
                        *start_value_offset
                    };

                    GroupPose::translation(*start + (*end - *start) * (0.5 + 0.5 * phase.sin()))
                },
                GroupAnim::SmoothStep { step, events } => GroupPose::translation(*step * smooth_step_at(events, ts)),
                GroupAnim::Rotate(param) => GroupPose {
                    // Unity rotation sense (left-handed) -> rsaber (right-handed).
                    rot: Quaternion::from_axis_angle(param.axis, Deg(-self.rotate_states[group_index].angle)),
                    pivot: param.pivot,
                    offset: Vector3::zero(),
                },
                GroupAnim::Static => GroupPose::translation(Vector3::zero()),
            };
        }

        // Colliders moved by animated nodes and groups (for the lasers with collisions).

        if let Some((colliders, links)) = &mut self.colliders_opt {
            for (collider, link) in colliders.colliders.iter_mut().zip(links.iter()) {
                if let Some(anim) = &self.anim_opt && let Some(node) = link.anim_opt {
                    let (scale, rot, pos) = anim.apply(node, &link.base.scale, &link.base.rot, &link.base.pos);
                    collider.xf = ColliderXf { pos, rot, scale };
                } else if let Some(group) = link.group_opt {
                    let (rot, pos) = self.poses[group].apply(&link.base.rot, &link.base.pos);
                    collider.xf = ColliderXf { pos, rot, scale: link.base.scale };
                }
            }
        }

        // Light tubes.

        if let Some(fog_env) = &self.fog_env_opt {
            fog_env.clear_lines();
        }

        if let Some(switches) = &mut self.switches_opt {
            switches.update(sim_ts, self.fail_ts_opt);
        }

        // Lasers reflected by colliders (TubeBloomPrePassLightReflectionEffect.LateUpdate): the
        // poses of their tubes for this frame.
        let forced = self.reflect_tubes(ts);

        for (tube_index, tube) in self.tubes.iter().enumerate() {
            if self.fx_opt.as_ref().is_some_and(|fx| fx.output.tube_off.get(tube_index).copied().unwrap_or(false))
                || self.switches_opt.as_ref().is_some_and(|switches| switches.tube_off[tube_index])
                || self.spawner_opt.as_ref().is_some_and(|spawner| spawner.view_opt.is_none() && spawner.laser.contains(&tube_index)) {
                tube.model.set_visible(false);
                if let Some(glow) = &tube.glow_opt {
                    glow.hide();
                }
                continue; // Switched off (float FX).
            }

            let forced_opt = forced.get(tube_index).copied().flatten();
            if forced_opt.is_some_and(|f| !f.visible) {
                tube.model.set_visible(false);
                if let Some(glow) = &tube.glow_opt {
                    glow.hide();
                }
                continue; // Bounce of a reflection that isn't reached.
            }

            let mut state = tube.slot_opt.map_or([0.0; 4], |slot| self.states[slot]);
            if let Some(flicker) = &self.flicker_opt && flicker.off.get() && tube.slot_opt.is_some() && tube.slot_opt == flicker.slot_opt {
                state = [0.0; 4]; // FlickeringNeonSign off: the color of the light black.
            }
            if let Some(f) = forced_opt {
                state = f.state;
            }
            if let Some(spawner) = &self.spawner_opt && let Some(view) = &spawner.view_opt && spawner.laser.contains(&tube_index) {
                state = view.laser;
            }
            let intensity = state[3] * tube.gain;

            let (rot, pos) = match forced_opt {
                Some(f) => (f.rot, f.pos),
                None => self.tube_pose(tube),
            };
            let length = forced_opt.map_or(tube.scale.z, |f| f.length);

            // Collision (TubeBloomPrePassLightCollisionEffect): only tubes with enabled renderers
            // cast their ray (NeedsUpdate). frac: collision length / length of the tube.
            let mut frac_opt = forced_opt.and_then(|f| f.frac_opt);
            if let Some(collision) = &tube.collision_opt {
                let visible = intensity > MIN_VISIBLE || tube.glow_opt.as_ref().is_some_and(|glow| (state[3] * glow.alpha_mul).max(glow.min_alpha) > 0.001);
                let hit_opt = if visible && let Some((colliders, _)) = &self.colliders_opt {
                    colliders.raycast(pos + rot * collision.origin, rot * collision.ray, collision.mask)
                } else {
                    None
                };
                frac_opt = hit_opt.map(|hit| hit.dist.clamp(0.0, 1.0));
                self.update_hit_point(collision, hit_opt.map(|hit| (hit.point, hit.normal, hit.dist.clamp(0.0, 1.0))), ts);
            }

            if let Some(glow) = &tube.glow_opt {
                // Parametric3SliceSpriteWidthEndFloatFxEffectTarget: widthEnd of the sprite.
                glow.model.set_width_end(self.fx_opt.as_ref().and_then(|fx| fx.output.glow_width_end.get(tube_index).copied().flatten()));
                // A reflected tube: its length is set by the reflection (cut there).
                let cut_opt = if forced_opt.is_some() { Some(frac_opt.unwrap_or(1.0) * length) } else { frac_opt.map(|frac| frac * length) };
                glow.update_collided(&state, &rot, &pos, cut_opt);
            }

            let collided_changed = forced_opt.is_some() || tube.collision_opt.as_ref().is_some_and(|collision| collision.collided.replace(frac_opt.is_some()) || frac_opt.is_some());
            let scale = Vector3::new(tube.scale.x, tube.scale.y, length * frac_opt.unwrap_or(1.0));

            if !tube.core {
                tube.model.set_visible(false);
            } else if intensity > MIN_VISIBLE {
                tube.model.set_color(&Color([state[0] * intensity, state[1] * intensity, state[2] * intensity]));

                if tube.anim_opt.is_some() || tube.group_opt.is_some() || collided_changed {
                    tube.model.set_transform(&scale, &rot, &pos);
                }

                tube.model.set_visible(true);
            } else {
                tube.model.set_visible(false);
            }

            if let Some(fog_env) = &self.fog_env_opt {
                match frac_opt {
                    // calculatedCollisionLength, the end alpha at the cut (collisionEndAlpha).
                    Some(frac) => fog_env.add_line(&tube.prepass.collided(frac), &state, &pos, &(pos + rot * Vector3::new(0.0, 0.0, scale.z))),
                    None => fog_env.add_line(&tube.prepass, &state, &pos, &(pos + rot * Vector3::new(0.0, 0.0, length))),
                }
            }
        }

        // Meshes glowing in the color of a light.

        for (glow_index, glow) in self.glows.iter().enumerate() {
            let state = glow.slot_opt.map_or([0.0; 4], |slot| self.states[slot]);
            let intensity = state[3] * glow.gain;
            let off = self.fx_opt.as_ref().is_some_and(|fx| fx.output.glow_off.get(glow_index).copied().unwrap_or(false))
                || self.switches_opt.as_ref().is_some_and(|switches| switches.glow_off[glow_index]);

            if intensity > MIN_VISIBLE && !off {
                glow.model.set_color(&Color([state[0] * intensity, state[1] * intensity, state[2] * intensity]));

                if let Some(anim) = &self.anim_opt && let Some(node) = glow.anim_opt {
                    let (scale, rot, pos) = anim.apply(node, &glow.scale, &glow.rot, &glow.pos);
                    glow.model.set_transform(&scale, &rot, &pos);
                } else if let Some(group) = glow.group_opt {
                    let (rot, pos) = self.poses[group].apply(&glow.rot, &glow.pos);
                    glow.model.set_transform(&glow.scale, &rot, &pos);
                } else {
                    glow.model.set_transform(&glow.scale, &glow.rot, &glow.pos);
                }

                glow.model.set_visible(true);
            } else {
                glow.model.set_visible(false);
            }
        }

        // Surfaces: base color + light of the nearby tubes.

        for (renderer_index, renderer) in self.renderers.iter().enumerate() {
            let switched_off = self.switches_opt.as_ref().is_some_and(|switches| switches.renderer_off[renderer_index])
                || self.spawner_opt.as_ref().is_some_and(|spawner| spawner.renderer_off(renderer_index));
            if switched_off || self.fx_opt.as_ref().is_some_and(|fx| fx.output.renderer_off[renderer_index]) {
                renderer.model.set_visible(false);
                continue;
            }

            renderer.model.update_color(&renderer.base, &renderer.lights, &self.states);

            let local_opt = self.lookup_opt.as_ref().and_then(|lookup| lookup.locals[renderer_index].as_ref());
            if let Some(local) = local_opt {
                renderer.model.scale_emission(local.emission, &self.states);
            }

            if let Some(fx) = &self.fx_opt {
                renderer.model.set_visible(true);
                renderer.model.set_fx(&fx.output.renderer_props[renderer_index], &fx.output.renderer_values[renderer_index]);
                if let Some(emission) = fx.output.emission[renderer_index] {
                    renderer.model.set_emission(&emission);
                }
            } else if self.switches_opt.is_some() || self.spawner_opt.is_some() {
                renderer.model.set_visible(true);
            }

            if let Some(anim) = &self.anim_opt && let Some(node) = renderer.anim_opt {
                let (mut scale, mut rot, mut pos) = anim.apply(node, &renderer.scale, &renderer.rot, &renderer.pos);
                if let Some(local) = local_opt {
                    let trs = Trs { pos, rot, scale }.then(&Trs {
                        pos: local.pos,
                        rot: local.rot,
                        scale: Vector3::new(local.scale, local.scale, local.scale),
                    });
                    (scale, rot, pos) = (trs.scale, trs.rot, trs.pos);
                }
                renderer.model.set_transform(&scale, &rot, &pos);
            } else if let Some(group) = renderer.group_opt {
                let (rot, pos) = self.poses[group].apply(&renderer.rot, &renderer.pos);
                renderer.model.set_transform(&renderer.scale, &rot, &pos);
            }
        }

        // Materials colored by several lights (MaterialLightWithIds).
        for (lit, second, mix) in self.light_mixes.iter() {
            let color = mix.eval(&self.states);
            for renderer in lit.iter() {
                if let Some(renderer) = self.renderers.get(*renderer) {
                    if *second {
                        renderer.model.set_second_color(&color);
                    } else {
                        renderer.model.set_emission(&color);
                    }
                }
            }
        }

        self.update_fires(&fire_states, ts);
        self.update_lightnings(ts);
        self.update_spectros();
        self.update_texmeshes(ts);

        // Video (Pyro): the song goes on after the level failed.
        if let Some(video) = &mut self.video_opt {
            let light = self.slots.binary_search(&video.pack.light).map_or([0.0; 4], |slot| self.states[slot]);
            video.update(sim_ts, &light, &self.eye, self.pack_fog.as_ref(), self.fog_env_opt.as_ref());
        }

        if let Some(characters) = self.spawner_opt.as_ref().and_then(|spawner| spawner.characters_opt.as_ref()) && let Some(anim) = &self.anim_opt {
            characters.draw(sim_ts, &self.eye, &|node, scale, rot, pos| anim.apply(node as usize, scale, rot, pos));
        }

        // Rings (interpolated between the fixed steps).

        let factor = (self.fixed_time / FIXED_DT).clamp(0.0, 1.0);
        for ring_set in self.ring_sets.iter() {
            ring_set.update_models(factor, &self.states, self.fog_env_opt.as_ref());
        }

        // Bloom fog, sky and directional lights.

        if let Some(fog_env) = &mut self.fog_env_opt {
            fog_env.update(&self.states, &self.palette, self.show.is_boost(), ts);
        }

        // Particles.

        let rng = &mut self.rng;
        for particle_system in self.particle_systems.iter_mut() {
            particle_system.update(dt, &mut || rng.value());
        }

        for mesh_particles in self.mesh_particles.iter_mut() {
            mesh_particles.update(dt, &self.states);
        }

        // Textured particles: the start color from the light (ParticleSystemLightWithId.ColorWasSet)
        // or from the events (ParticleSystemEventEffect.Update).
        // The states of the light ids after the light groups (v3 lights, e.g. Dragons2).
        let light_states: Vec<Option<Rgba>> = self.tex_particles.iter().map(|(system, _)| match system.driver() {
            PackParticleDriver::Light { id, .. } => Some(self.light_state(*id)),
            // ParticleSystemLightWithIds: the mixed color (RuntimeLightWithIds.ProcessNewColorData),
            // then ColorWasSet like ParticleSystemLightWithId (start color as Color32, clamped).
            PackParticleDriver::Lights { ids, mix, mul_alpha, intensity, max_intensity, .. } => {
                let colors: Vec<(Rgba, f32)> = ids.iter().map(|(id, weight)| (self.light_state(*id), *weight)).collect();
                let c = mix_light_colors(&colors, *mix, *mul_alpha, *intensity, *max_intensity);
                Some(c.map(|v| v.clamp(0.0, 1.0)))
            }
            PackParticleDriver::Event { .. } => None,
        }).collect();
        let rng = &mut self.rng;
        let eye_rot_opt = self.eye_rot_opt;
        for ((system, event_opt), state_opt) in self.tex_particles.iter_mut().zip(light_states) {
            let light_opt = match system.driver() {
                PackParticleDriver::Light { intensity, min_alpha, set_color_only, .. } => Some((*intensity, *min_alpha, *set_color_only)),
                PackParticleDriver::Lights { min_alpha, set_color_only, .. } => Some((1.0, *min_alpha, *set_color_only)),
                PackParticleDriver::Event { .. } => None,
            };
            if let Some((intensity, min_alpha, set_color_only)) = light_opt && let Some(state) = state_opt {
                let alpha = if set_color_only { system.asset_alpha() } else { min_alpha.max(state[3] * intensity) };
                system.set_start_color([state[0], state[1], state[2], alpha]);
            } else if let Some(event) = event_opt && event.update(dt) {
                system.set_start_color(event.particle_color);
            }
            system.update(dt, &mut || rng.value(), &self.eye, eye_rot_opt.as_ref());
        }
    }

    // World transform of an effect mesh (animated node, group or static).
    fn get_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>, group_opt: Option<usize>, anim_opt: Option<usize>) -> Transform {
        let (scale, rot, pos) = if let Some(anim) = &self.anim_opt && let Some(node) = anim_opt {
            anim.apply(node, scale, rot, pos)
        } else if let Some(group) = group_opt {
            let (rot, pos) = self.poses[group].apply(rot, pos);
            (*scale, rot, pos)
        } else {
            (*scale, *rot, *pos)
        };
        Transform { scale, rot, pos }
    }

    // Equalizers: the lights of the color array, the spectrogram is in the uniform buffer.
    fn update_spectros(&self) {
        for spectro in self.spectros.iter() {
            let index = spectro.renderer;
            let off = self.fx_opt.as_ref().is_some_and(|fx| fx.output.renderer_off[index]) || self.switches_opt.as_ref().is_some_and(|switches| switches.renderer_off[index]);
            let renderer = &self.renderers[index];
            let xf = self.get_transform(&renderer.scale, &renderer.rot, &renderer.pos, renderer.group_opt, renderer.anim_opt);

            for (model, slots) in spectro.parts.iter() {
                let mut look = [[0.0; 4]; 5];
                for (color, slot_opt) in look.iter_mut().zip(slots.iter()) {
                    if let Some(slot) = slot_opt {
                        let state = self.states[*slot];
                        *color = [state[0], state[1], state[2], (state[3] * spectro.alpha_mul).max(0.0)];
                    }
                }

                let visible = !off && look.iter().any(|color| color[3] > 0.0);
                if visible {
                    look[4] = spectro.params;
                    model.set(&look, &xf.scale, &xf.rot, &xf.pos);
                }
                model.set_visible(visible);
            }
        }
    }

    // Value of a material property set by float FX events.
    fn get_fx_value(&self, renderer: usize, prop: u32) -> Option<f32> {
        let fx = self.fx_opt.as_ref()?;
        let index = fx.output.renderer_props[renderer].iter().position(|p| *p == prop)?;
        fx.output.renderer_values[renderer][index]
    }

    fn update_texmeshes(&self, ts: f32) {
        for texmesh in self.texmeshes.iter() {
            let index = texmesh.renderer;
            let spawner_opt = self.spawner_opt.as_ref();
            let off = self.fx_opt.as_ref().is_some_and(|fx| fx.output.renderer_off[index]) || self.switches_opt.as_ref().is_some_and(|switches| switches.renderer_off[index])
                || spawner_opt.is_some_and(|spawner| spawner.renderer_off(index));
            let color = match (&texmesh.mix_opt, &texmesh.light_opt) {
                (Some(mix), _) => mix.eval(&self.states),
                (None, Some(light)) => light.eval(&self.states),
                (None, None) => texmesh.color,
            };
            let glow_opt = texmesh.pack.glow.as_ref();
            let color = if glow_opt.is_some_and(|glow| glow.alpha_only) { [texmesh.color[0], texmesh.color[1], texmesh.color[2], color[3]] } else { color };
            let mut color = if glow_opt.is_some_and(|glow| glow.color_only) { [color[0], color[1], color[2], texmesh.color[3]] } else { color };
            let mut st_opt = None;
            if let Some(spawner) = spawner_opt && let Some(view) = &spawner.view_opt {
                if spawner.ribbons.contains(&index) {
                    color = view.ribbon_color;
                    st_opt = view.ribbon_st;
                } else if spawner.platform.contains(&index) {
                    color[..3].copy_from_slice(&view.ribbon_color[..3]); // Also while the light is off
                }
            }
            let second_color = texmesh.second_opt.as_ref().map_or([0.0; 4], |(color, light_opt)| light_opt.as_ref().map_or(*color, |light| light.eval(&self.states)));

            let visible = !off && color[3].max(second_color[3]) > glow_opt.map_or(0.0, |glow| glow.min_alpha);
            if visible {
                let renderer = &self.renderers[index];
                let mut xf = self.get_transform(&renderer.scale, &renderer.rot, &renderer.pos, renderer.group_opt, renderer.anim_opt);
                if texmesh.pack.billboard != 0 {
                    (xf.scale, xf.rot) = texmesh::billboard(&texmesh.pack, &self.eye, self.eye_rot_opt.as_ref(), &xf.pos);
                } else if texmesh.pack.facing.is_some_and(|facing| !texmesh::is_front(&facing, &self.eye, &xf.scale, &xf.rot, &xf.pos)) {
                    texmesh.model.set_visible(false);
                    continue;
                }
                if let Some(glow) = glow_opt {
                    let fx = GlowFx {
                        time_offset_opt: self.get_fx_value(index, ENVLIT_FX_TIME_OFFSET),
                        mask_strength_opt: self.get_fx_value(index, ENVLIT_FX_TEXMESH_MASK),
                        distort_strength_opt: self.get_fx_value(index, ENVLIT_FX_DISTORTION_STRENGTH),
                        st_opt: st_opt.or_else(|| self.fx_opt.as_ref().and_then(|fx| fx.output.vectors[index][0])),
                        // The clamped texture of the ribbons doesn't repeat.
                        padding_opt: st_opt.map(|_| [RIBBON_PADDING, RIBBON_PADDING, 0.0, 0.0]).or_else(|| self.fx_opt.as_ref().and_then(|fx| fx.output.vectors[index][1])),
                    };
                    let layer_opt = texmesh.switch_opt.as_ref().and_then(|switch| switch.eval(ts, self.fail_ts_opt.is_some()));
                    texmesh.model.set(&texmesh::get_glow_look(&texmesh.pack, glow, layer_opt, ts, &fx, &color, &second_color), &xf.scale, &xf.rot, &xf.pos);
                    texmesh.model.set_visible(true);
                    continue;
                }
                let layer_opt = texmesh.switch_opt.as_ref().and_then(|switch| switch.eval(ts, self.fail_ts_opt.is_some()));
                texmesh.model.set(&texmesh::get_look(&texmesh.pack, layer_opt, ts, self.get_fx_value(index, ENVLIT_FX_TIME_OFFSET), self.get_fx_value(index, ENVLIT_FX_TEXMESH_MASK), &color), &xf.scale, &xf.rot, &xf.pos);
            }
            texmesh.model.set_visible(visible);
        }
    }

    fn update_lightnings(&self, ts: f32) {
        let mut strips = Vec::new();

        for lightning in self.lightnings.iter() {
            let index = lightning.renderer;
            let mut color = lightning.slot_opt.map_or([0.0; 4], |slot| self.states[slot]);
            color[3] *= lightning.intensity;
            let off = self.fx_opt.as_ref().is_some_and(|fx| fx.output.renderer_off[index]) || self.switches_opt.as_ref().is_some_and(|switches| switches.renderer_off[index]);

            if color[3] <= 0.0 || off {
                lightning.model.set_visible(false);
                continue;
            }

            let renderer = &self.renderers[index];
            let xf = self.get_transform(&renderer.scale, &renderer.rot, &renderer.pos, renderer.group_opt, renderer.anim_opt);
            let target = self.get_transform(&Vector3::new(1.0, 1.0, 1.0), &Quaternion::one(), &lightning.target, lightning.target_group_opt, lightning.target_anim_opt).pos;

            // FloatMaterialPropertyEffectTarget: _TimeOffset.
            let time_offset_opt = self.get_fx_value(index, ENVLIT_FX_TIME_OFFSET);

            let look = lightning.lightning.get_look(&xf, &target, time_offset_opt, ts, &self.lightning_timing, color);
            let (center, radius) = lightning.lightning.get_bounds(&xf, &target);
            lightning.model.set(&look, &xf.scale, &xf.rot, &xf.pos);
            lightning.model.set_bounds(center, radius);
            lightning.model.set_visible(true);

            if let Some(fog) = &lightning.fog_opt {
                strips.push(FogStrip {
                    look: fog.get_look(&xf, &target, time_offset_opt, ts, &self.lightning_timing, color),
                    scale: [xf.scale.x, xf.scale.y, xf.scale.z, 0.0],
                    rot: [xf.rot.v.x, xf.rot.v.y, xf.rot.v.z, xf.rot.s],
                    pos: [xf.pos.x, xf.pos.y, xf.pos.z, 0.0],
                });
            }
        }

        if !self.lightnings.is_empty() && let Some(fog_env) = &self.fog_env_opt {
            fog_env.set_strips(strips.into_iter());
        }
    }

    fn update_fires(&self, fire_states: &[Option<FireState>], ts: f32) {
        for (fire, state_opt) in self.fires.iter().zip(fire_states.iter()) {
            for renderer in fire.renderers.iter() {
                let Some(state) = state_opt.filter(|state| state.alpha > 0.0) else {
                    renderer.model.set_visible(false);
                    continue;
                };

                let Transform { scale, mut rot, pos } = self.get_transform(&renderer.scale, &renderer.rot, &renderer.pos, renderer.group_opt, renderer.anim_opt);

                if renderer.mat.billboard_y {
                    // The turn is before the scale; the flames have the same scale in x and y.
                    let eye = rot.conjugate() * (self.eye - pos);
                    let (cos, sin) = billboard_up([eye.x / scale.x, eye.y / scale.y]);
                    rot = rot * Quaternion::from_angle_z(Rad(sin.atan2(cos)));
                }

                renderer.model.set(&renderer.mat.get_look(&state, ts), &scale, &rot, &pos);
                renderer.model.set_visible(true);
            }

            // _PrivatePointLightColor or _EmissionTexColor: the color (gamma) times the alpha. The
            // emission of a surface can also be set by a light while the fire is off.
            if let Some(lit) = &fire.lit_opt {
                let light = state_opt.map_or(0.0, |state| state.light);
                let c = [0, 1, 2].map(|i| fogenv::gamma_to_linear((lit.color[i] * light).max(0.0)));

                let c = [c[0], c[1], c[2], lit.color[3] * light];

                for (index, emission) in lit.renderers.iter() {
                    if !emission {
                        self.renderers[*index].model.set_second_color(&c);
                    } else if state_opt.is_some() {
                        self.renderers[*index].model.set_emission(&c);
                    }
                }
            }
        }
    }

    // Level failed (Beat Saber: GameSongController.FailStopSong): the events 0 to 15 with the value
    // 0 (off) are sent once, then the events of the map stop. Classic lights go off, rotating
    // lights stop, the rings react to their events.
    pub fn fail_stop(&mut self, ts: f32) {
        self.frame += 1;

        for event_type in 0..16 {
            let same_type_index = self.events[..self.event_index].iter().filter(|event| event.event_type == event_type).count() as u32 + 1;
            self.handle_event(&EnvEvent { ts, event_type, value: 0, same_type_index });
        }

        self.event_index = self.events.len();
        self.fail_ts_opt = Some(ts);
        if let Some(characters) = self.spawner_opt.as_mut().and_then(|spawner| spawner.characters_opt.as_mut()) {
            characters.fail_stop(ts);
        }
    }

    fn handle_event(&mut self, event: &EnvEvent) {
        // ParticleSystemContinuousEventEffect.HandleBeatmapEvent: value 1 plays, others stop emitting.
        for (system, _) in self.tex_particles.iter_mut() {
            if system.emit_event() == Some(event.event_type) {
                system.set_emitting(event.value == 1);
            }
        }

        // ParticleSystemEmitBehavior.HandleBeatmapEvent.
        let rng = &mut self.rng;
        for mesh_particles in self.mesh_particles.iter_mut().filter(|mesh_particles| mesh_particles.event == event.event_type) {
            mesh_particles.particles.emit(&mut || rng.value());
        }

        // ParticleSystemEventEffect.HandleBeatmapEvent.
        for (system, event_opt) in self.tex_particles.iter_mut() {
            let matches = matches!(system.driver(), PackParticleDriver::Event { event: event_type, .. } if *event_type == event.event_type);
            if matches && let Some(state) = event_opt.as_mut() {
                state.handle(event.value);
                system.set_start_color(state.particle_color);
            }
        }

        // Rotating laser pairs (LightPairRotationEventEffect.HandleBeatmapEvent).
        for (pair, pair_state) in self.pairs.iter().zip(self.pair_states.iter_mut()) {
            if event.event_type != pair.event_l && event.event_type != pair.event_r && event.event_type != pair.switch_event {
                continue;
            }

            if event.event_type == pair.switch_event {
                pair_state.override_random = event.same_type_index % 2 == 1;
            }

            // Left and right get the same random values in one frame.
            if pair_state.frame != self.frame {
                pair_state.frame = self.frame;

                if pair_state.override_random {
                    pair_state.direction = 1.0;
                    pair_state.start = (self.frame % 360) as f32 + pair.z_offset;
                } else {
                    pair_state.direction = if self.rng.bool() { 1.0 } else { -1.0 };
                    pair_state.start = self.rng.range(0.0, 360.0);
                }
            }

            let (start, direction) = (pair_state.start, pair_state.direction);
            let start_angle = |group: usize| match &self.groups[group] {
                GroupAnim::Rotate(param) => param.start_angle,
                _ => 0.0,
            };

            if event.event_type == pair.event_l {
                if let Some(group) = pair.left_opt {
                    update_rotation_data(&mut self.rotate_states[group], event.value, start, direction, start_angle(group));
                }
            } else if event.event_type == pair.event_r {
                if let Some(group) = pair.right_opt {
                    update_rotation_data(&mut self.rotate_states[group], event.value, -start, -direction, start_angle(group));
                }
            } else {
                if let Some(group) = pair.left_opt {
                    let state = &mut self.rotate_states[group];
                    state.angle = start + start_angle(group);
                    state.speed = state.speed.abs();
                }
                if let Some(group) = pair.right_opt {
                    let state = &mut self.rotate_states[group];
                    state.angle = -start + start_angle(group);
                    state.speed = -state.speed.abs();
                }
            }
        }

        // Single rotating lights (LightRotationEventEffect.HandleBeatmapEvent).
        for (group, state) in self.groups.iter().zip(self.rotate_states.iter_mut()) {
            let GroupAnim::Rotate(param) = group else {
                continue;
            };

            if param.pair_opt.is_some() || param.event != event.event_type {
                continue;
            }

            if event.value == 0 {
                state.enabled = false;
                state.angle = 0.0;
            } else if event.value > 0 {
                state.angle = self.rng.range(0.0, 180.0);
                state.enabled = true;
                state.speed = event.value as f32 * param.speed_mul * ROTATION_SPEED_SCALE * if self.rng.bool() { 1.0 } else { -1.0 };
            }
        }

        // Rings.
        for ring_set in self.ring_sets.iter_mut() {
            ring_set.handle_event(event, &mut self.rng);
        }
    }
}

// TrackLaneRingsRotationEffect.AddRingRotationEffect
fn add_ring_effect(effects: &mut Vec<RingRotationEffect>, angle: f32, step: f32, propagation: i32, flexy: f32) {
    // An effect without propagation never reaches a ring.
    if propagation > 0 {
        effects.push(RingRotationEffect {
            progress: 0,
            angle,
            step,
            propagation,
            flexy,
        });
    }
}

// LightPairRotationEventEffect.UpdateRotationData
fn update_rotation_data(state: &mut RotateState, value: i32, start_offset: f32, direction: f32, start_angle: f32) {
    if value == 0 {
        state.enabled = false;
        state.angle = start_angle;
    } else if value > 0 {
        state.enabled = true;
        state.angle = start_offset + start_angle;
        state.speed = value as f32 * ROTATION_SPEED_SCALE * direction;
    }
}

// Baked glow of a tube (see BakedGlowCtx), None if not used.
fn create_baked_glow(model_reg: &mut ModelRegistry, tube: &PackTube, glow_ctx: &BakedGlowCtx) -> Option<BakedGlowInst> {
    let glow = tube.baked_glow.as_ref()?;
    if !glow_ctx.enabled || glow_ctx.tex_opt.is_none() || glow.tex >= glow_ctx.count || (glow_ctx.post_bloom && !glow.force) {
        return None;
    }

    let mut flags = 0;
    if glow.alpha_width {
        flags |= ENVGLOW_ALPHA_WIDTH;
    }
    if glow.square_alpha {
        flags |= ENVGLOW_SQUARE_ALPHA;
    }
    if glow.billboard {
        flags |= ENVGLOW_BILLBOARD;
    }
    // _WHITEBOOSTTYPE_ALWAYS, _WHITEBOOSTTYPE_MAINEFFECT (main effect without post-processing).
    if glow.white_boost_type != 0 {
        flags |= ENVGLOW_WHITE_BOOST;
    }

    // Performance: the parts of the caps where the texture is zero (the cap is v 0..cap_uv at
    // the start, 1 - cap_uv..1 at the end) are not drawn.
    let [zero_start, zero_end] = glow_ctx.trims.get(glow.tex as usize).copied().unwrap_or([0.0, 1.0]);
    let trim = if glow.cap_uv > 1.0e-4 {
        [(zero_start / glow.cap_uv).clamp(0.0, 1.0), ((1.0 - zero_end) / glow.cap_uv).clamp(0.0, 1.0)]
    } else {
        [0.0, 0.0]
    };

    let v_scale = 1.0 / glow_ctx.count as f32;
    let shape = EnvGlowShape {
        size: [glow.half_width, glow.length, glow.center, glow.half_width * 2.0],
        shape: [glow.width_start, glow.width_end, glow.alpha_start, glow.alpha_end],
        param: [glow.cap_uv, glow.tex as f32 * v_scale, v_scale, flags as f32],
        fog: glow.fog,
        trim,
    };

    let model = model_reg.create(EnvGlowParam::new(shape, glow_ctx.tex_opt.clone()));
    model.set_visible(false);

    Some(BakedGlowInst {
        model,
        alpha_mul: glow.alpha_mul,
        min_alpha: glow.min_alpha,
        // The sprite is centered like the tube (_center), its own position along the tube added.
        offset: glow.center * tube.length + glow.offset,
    })
}

// Per mesh: the back faces of the lit surfaces are not drawn, if every lit surface using the mesh
// has Beat Saber's _Cull Back (Unity CullMode 2) and is not mirrored (negative scale turns the
// faces around). Performance: back faces are not shaded, and like in Beat Saber they don't hide
// what is behind them.
fn back_face_culling(pack: &Pack) -> Vec<bool> {
    const CULL_BACK: u8 = 2;
    let mut cull = vec![None; pack.meshes.len()];
    let mut add = |mesh: u32, mat: &PackMat, scale: &[f32; 3]| {
        if let Some(entry) = cull.get_mut(mesh as usize) {
            let ok = mat.cull == CULL_BACK && scale[0] * scale[1] * scale[2] > 0.0;
            *entry = Some(entry.unwrap_or(true) && ok);
        }
    };

    for renderer in pack.renderers.iter().filter(|renderer| renderer.emissive.is_none()) {
        if let Some(mat) = &renderer.mat {
            add(renderer.mesh, mat, &renderer.scale);
        }
    }
    for particles in pack.mesh_particles.iter() {
        add(particles.mesh, &particles.mat, &[1.0; 3]);
    }
    for ring_set in pack.rings.iter() {
        for mesh in ring_set.meshes.iter() {
            if let Some(mat) = &mesh.mat {
                add(mesh.mesh, mat, &mesh.scale);
            }
        }
    }

    cull.into_iter().map(|entry| entry.unwrap_or(false)).collect()
}

fn hit_point_inst(hit: &PackCollisionHit) -> HitPointInst {
    HitPointInst {
        pack: hit.clone(),
        curve: hit.curve.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])).collect(),
        sprite_opt: None, // Set with the sprite index map (see EnvRuntime::new).
    }
}

// A collision that only places the hit point (of a reflection).
fn hit_only(hit_opt: Option<&PackCollisionHit>) -> TubeCollision {
    TubeCollision {
        origin: Vector3::zero(),
        ray: Vector3::unit_z(),
        mask: 0,
        hit_opt: hit_opt.map(hit_point_inst),
        collided: std::cell::Cell::new(false),
    }
}

fn reflect_inst(reflection: &PackReflection) -> ReflectInst {
    let dir = to_vec(&reflection.dir);
    ReflectInst {
        tube: reflection.tube as usize,
        origin: to_vec(&reflection.origin),
        dir: if dir.magnitude2() > 1e-12 { dir.normalize() } else { Vector3::unit_z() },
        mask: reflection.mask,
        hit: hit_only(reflection.hit.as_ref()),
        bounces: reflection.bounces.iter().map(|bounce| (bounce.tube as usize, bounce.center, hit_only(bounce.hit.as_ref()))).collect(),
    }
}

// One step of TubeBloomPrePassLightReflectionEffect.RaycastAndSetLightLength: the hit of the ray
// from o along the normalized dir with the given length, as (distance [m], point, normal, the
// hit collider reflects: its ColliderEventEffect value > 0).
fn reflect_raycast(colliders: &Colliders, values: &dyn Fn(usize) -> Option<f32>, o: Vector3<f32>, dir: Vector3<f32>, length: f32, mask: u32) -> Option<(f32, Vector3<f32>, Vector3<f32>, bool)> {
    if length <= 1e-6 {
        return None;
    }
    let hit = colliders.raycast(o, dir * length, mask)?;
    Some((hit.dist * length, hit.point, hit.normal, values(hit.collider).is_some_and(|value| value > 0.0)))
}

// The bounces of a reflection: (start of the tube, rotation, length, cut fraction, hit) per
// bounce, None from the first bounce that isn't reached. hit_opt: the hit of the main tube
// (distance, point, normal, reflects), length: of the main tube.
fn reflect_bounces(colliders: &Colliders, values: &dyn Fn(usize) -> Option<f32>, mask: u32, centers: &[f32], dir: Vector3<f32>, length: f32,
    hit_opt: Option<(f32, Vector3<f32>, Vector3<f32>, bool)>) -> Vec<Option<(Vector3<f32>, Quaternion<f32>, f32, Option<f32>, Option<(f32, Vector3<f32>, Vector3<f32>, bool)>)>> {
    let mut out = Vec::with_capacity(centers.len());
    let mut remaining = length;
    let mut dir = dir;
    let mut last = hit_opt;
    for center in centers.iter() {
        match last {
            Some((dist, point, normal, true)) => {
                // SetActive(true), SetData(length - distance, ..., point, Reflect(dir, normal)).
                remaining -= dist;
                dir = reflect(dir, normal).normalize();
                let start = point - dir * (center * remaining);
                let rot = Quaternion::from_arc(Vector3::unit_z(), dir, None);
                let hit = reflect_raycast(colliders, values, point, dir, remaining, mask);
                // Cut from the start of the tube (the ray starts at the transform).
                let frac = hit.map(|(d, ..)| ((center * remaining + d) / remaining.max(1e-6)).clamp(0.0, 1.0));
                out.push(Some((start, rot, remaining, frac, hit)));
                last = hit;
            },
            _ => {
                out.push(None);
                last = None;
            },
        }
    }
    out
}

fn tube_collision(collision: &PackCollision) -> TubeCollision {
    let dir = to_vec(&collision.dir);
    let dir = if dir.magnitude2() > 1e-12 { dir.normalize() } else { Vector3::unit_z() };
    TubeCollision {
        origin: to_vec(&collision.origin),
        ray: dir * collision.dist,
        mask: collision.mask,
        hit_opt: collision.hit.as_ref().map(|hit| HitPointInst {
            pack: hit.clone(),
            curve: hit.curve.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])).collect(),
            sprite_opt: None, // Set with the sprite index map (see EnvRuntime::new).
        }),
        collided: std::cell::Cell::new(false),
    }
}

// Colliders of the pack: boxes, spheres and meshes (a BVH per mesh, shared by the colliders).
fn create_colliders(pack: &Pack, tris: &[[f32; 9]], get_group: &dyn Fn(i32) -> Option<usize>) -> (Colliders, Box<[ColliderLink]>) {
    let mut meshes: std::collections::HashMap<(u32, u32), Rc<ColliderMesh>> = std::collections::HashMap::new();
    let mut colliders = Vec::new();
    let mut links = Vec::new();

    for collider in pack.colliders.iter() {
        let shape = match collider.kind {
            PackColliderKind::Box => ColliderShape::Box { center: to_vec(&collider.center), half: to_vec(&collider.half) },
            PackColliderKind::Sphere => ColliderShape::Sphere { center: to_vec(&collider.center), radius: collider.radius },
            PackColliderKind::Mesh => {
                let (start, count) = (collider.tri_start, collider.tri_count);
                let Some(range) = tris.get(start as usize..(start + count) as usize) else {
                    continue;
                };
                ColliderShape::Mesh(meshes.entry((start, count)).or_insert_with(|| Rc::new(ColliderMesh::new(range))).clone())
            },
            PackColliderKind::Unknown => continue,
        };
        let xf = ColliderXf { pos: to_vec(&collider.pos), rot: to_quat(&collider.rot), scale: to_vec(&collider.scale) };
        colliders.push(Collider { shape, layer_bit: 1u32.checked_shl(collider.layer).unwrap_or(0), xf });
        links.push(ColliderLink { base: xf, anim_opt: usize::try_from(collider.anim).ok(), group_opt: get_group(collider.group) });
    }

    (Colliders { colliders: colliders.into_boxed_slice() }, links.into_boxed_slice())
}

fn create_tube(model_reg: &mut ModelRegistry, tube: &PackTube, glow_ctx: &BakedGlowCtx) -> (Rc<TubeLight>, Vector3<f32>, Option<BakedGlowInst>) {
    let glow_opt = create_baked_glow(model_reg, tube, glow_ctx);
    let model = model_reg.create(TubeLightParam::new());

    // Radius of the glow around the tube, thin lasers get a wider glow (like the
    // baked glow in Beat Saber).

    // With the baked glow only the core is drawn: no quads wider than the core (overdraw).
    let radius = tube.width * 0.5;
    let glow_radius = if glow_opt.is_some() {
        radius
    } else if tube.thin {
        radius * 3.0 + 0.12
    } else {
        radius * 3.0 + 0.06
    };

    let length = tube.length.max(0.01);
    let core = (radius / glow_radius).clamp(0.02, 0.9);
    let end_fade = (glow_radius / length).min(0.5);
    // With the baked glow only the core (Beat Saber: ParametricBoxController, no bloom).
    let glow = if glow_opt.is_some() { 0.0 } else { TUBE_GLOW * (0.5 + 0.5 * tube.bloom.clamp(0.0, 3.0) / 3.0) };

    model.set_glow_param([core, glow, 0.35 + tube.white, end_fade]);
    model.set_visible(false);

    // Beat Saber: TubeBloomPrePassLight _startWidth/_endWidth, tapered lasers (relative to the wider end).
    let (start_w, end_w) = tube.prepass.map_or((1.0, 1.0), |prepass| (prepass.start_width.max(0.0), prepass.end_width.max(0.0)));
    let max_w = start_w.max(end_w);
    let (start_mul, end_mul) = if max_w > 1.0e-4 { (start_w / max_w, end_w / max_w) } else { (1.0, 1.0) };

    (model, Vector3::new(glow_radius * start_mul, glow_radius * end_mul, length), glow_opt)
}

// lightmap_st: scale and offset of the lightmap texture coordinates of the renderer.
fn create_surface(model_reg: &mut ModelRegistry, mesh_data: &Rc<EnvMeshData>, mesh: u32, mat_opt: Option<&PackMat>, get_slot: &dyn Fn(i32) -> Option<usize>, baked: BakedAvail, lightmap_st: [f32; 4]) -> Surface {
    match mat_opt {
        Some(mat) => {
            let mat = Rc::new(SurfaceMat::new(mat, get_slot, baked, lightmap_st));
            create_lit_surface(model_reg, mesh_data, mesh, &mat)
        },
        None => {
            let model = model_reg.create(EnvMeshParam::new(Rc::clone(mesh_data), mesh as u16, &ENV_PHONG_PARAM));
            model.set_visible(true);
            Surface::Phong(model)
        },
    }
}

fn create_lit_surface(model_reg: &mut ModelRegistry, mesh_data: &Rc<EnvMeshData>, mesh: u32, mat: &Rc<SurfaceMat>) -> Surface {
    let model = model_reg.create(EnvLitMeshParam::new(Rc::clone(mesh_data), mesh as u16, mat.get_surface(mesh_data), &mat.get_initial_color()));
    model.set_visible(true);
    Surface::Lit(model, Rc::clone(mat))
}

fn create_ring_set(
    ring_set: &PackRingSet,
    model_reg: &mut ModelRegistry,
    mesh_data: &Rc<EnvMeshData>,
    get_slot: &dyn Fn(i32) -> Option<usize>,
    get_lights: &dyn Fn(&[(i32, f32)]) -> Box<[(usize, f32)]>,
    baked: BakedAvail,
    glow_ctx: &BakedGlowCtx,
) -> RingSet {
    let count = ring_set.count as usize;

    // The rings move, they are not in the lightmaps (only the reflection probes).
    let baked = BakedAvail {
        lightmaps: false,
        ..baked
    };

    let mesh_elems = Box::from_iter(ring_set.meshes.iter().map(|mesh| RingMeshElem {
        base: Color::from_srgb_float(mesh.color[0], mesh.color[1], mesh.color[2]).0,
        mat_opt: mesh.mat.as_ref().map(|mat| Rc::new(SurfaceMat::new(mat, get_slot, baked, [1.0, 1.0, 0.0, 0.0]))),
        lights: get_lights(&mesh.lights[..]),
        scale: to_vec(&mesh.scale),
        rot: to_quat(&mesh.rot),
        pos: to_vec(&mesh.pos),
    }));

    let mut mesh_models = Vec::with_capacity(count * ring_set.meshes.len());
    let mut tube_models = Vec::with_capacity(count * ring_set.tubes.len());
    let mut glow_models = Vec::with_capacity(count * ring_set.tubes.len());
    let mut tube_scales = Vec::with_capacity(ring_set.tubes.len());

    for _ in 0..count {
        for (mesh, elem) in ring_set.meshes.iter().zip(mesh_elems.iter()) {
            mesh_models.push(match &elem.mat_opt {
                Some(mat) => create_lit_surface(model_reg, mesh_data, mesh.mesh, mat),
                None => create_surface(model_reg, mesh_data, mesh.mesh, None, get_slot, baked, [1.0, 1.0, 0.0, 0.0]),
            });
        }

        tube_scales.clear();
        for tube in ring_set.tubes.iter() {
            let (model, scale, glow_opt) = create_tube(model_reg, tube, glow_ctx);
            tube_models.push(model);
            glow_models.push(glow_opt);
            tube_scales.push(scale);
        }
    }

    let has_glows: Vec<bool> = glow_models.iter().take(ring_set.tubes.len()).map(Option::is_some).collect();
    let tube_elems = Box::from_iter(ring_set.tubes.iter().zip(tube_scales.iter()).zip(has_glows.iter()).map(|((tube, scale), has_glow)| RingTubeElem {
        core: tube.core || !has_glow,
        prepass: Prepass::new(tube),
        slot_opt: get_slot(tube.light_id),
        gain: TUBE_GAIN * tube.intensity,
        scale: *scale,
        rot: to_quat(&tube.rot),
        pos: to_vec(&tube.pos),
    }));

    RingSet {
        base_pos: to_vec(&ring_set.base_pos),
        base_rot: to_quat(&ring_set.base_rot),
        offset_z: ring_set.offset_z,
        init_step: ring_set.init_step,
        startup_opt: ring_set.startup.as_ref().map(|startup| RingRotationParam {
            angle: startup.angle,
            step: startup.step,
            propagation: startup.propagation,
            flexy: startup.flexy,
        }),
        spin_opt: ring_set.spin.as_ref().map(|spin| RingSpinParam {
            event: spin.event,
            rotation: spin.rotation,
            step: spin.step,
            step_type: spin.step_type,
            propagation: spin.propagation,
            flexy: spin.flexy,
        }),
        zoom_opt: ring_set.zoom.as_ref().map(|zoom| RingZoomParam {
            event: zoom.event,
            min_step: zoom.min_step,
            max_step: zoom.max_step,
            speed: zoom.speed,
        }),
        mesh_elems,
        tube_elems,
        mesh_models: mesh_models.into_boxed_slice(),
        tube_models: tube_models.into_boxed_slice(),
        glow_models: glow_models.into_boxed_slice(),
        rings: vec![RingState::default(); count],
        effects: Vec::new(),
    }
}

// Base color + light of the nearby tubes.
fn lit_color(base: &[f32; 3], lights: &[(usize, f32)], states: &[Rgba]) -> [f32; 3] {
    let mut color = *base;

    for (slot, weight) in lights.iter() {
        let state = &states[*slot];
        let f = state[3] * weight * SURFACE_GAIN;

        color[0] += state[0] * f;
        color[1] += state[1] * f;
        color[2] += state[2] * f;
    }

    color
}

// Mathf.Lerp (t is clamped).
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn to_vec(v: &[f32; 3]) -> Vector3<f32> {
    Vector3::new(v[0], v[1], v[2])
}

fn to_quat(q: &[f32; 4]) -> Quaternion<f32> {
    let q = Quaternion::new(q[3], q[0], q[1], q[2]);
    let magnitude = q.magnitude();

    if magnitude > 0.0 {
        q / magnitude
    } else {
        Quaternion::new(1.0, 0.0, 0.0, 0.0)
    }
}

// Deterministic pseudo random number in [0, 1).
fn pseudo_random(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;

    (x >> 8) as f32 / (1 << 24) as f32
}

// Small deterministic random generator (xorshift32) for the event effects.
struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    // [0, 1)
    fn value(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1 << 24) as f32
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.value()
    }

    fn bool(&mut self) -> bool {
        self.value() < 0.5
    }
}

#[cfg(test)]
mod sprite_light_tests {
    use super::*;
    use crate::environment::pack::PackSpriteLightId;

    // The feet icon of the default environment: _intensity 0.5, _minAlpha 0.5.
    fn feet() -> PackSpriteLightId {
        PackSpriteLightId { id: 5, intensity: 0.5, min_alpha: 0.5, multiply_color_by_alpha: 0, set_color_only: false, set_alpha_only: false, hide_if_alpha_out_of_range: false, hide_alpha_range: [0.001, 1.0] }
    }

    #[test]
    fn min_alpha_and_intensity() {
        let (c, visible) = sprite_light_color(&feet(), [0.1, 0.1, 0.1, 0.375], [1.0, 1.0, 1.0, 0.0]);
        assert!((c[3] - 0.25).abs() < 1.0e-6); // max(0, 0.5) * 0.5
        assert!((c[0] - srgb_to_linear(0.5)).abs() < 1.0e-6); // gamma 1 * 0.5
        assert!(visible.is_none());
    }

    #[test]
    fn hide_out_of_range() {
        let mut light = feet();
        light.min_alpha = 0.0;
        light.hide_if_alpha_out_of_range = true;
        assert_eq!(sprite_light_color(&light, [0.0; 4], [1.0, 0.0, 0.0, 0.0]).1, Some(false));
        assert_eq!(sprite_light_color(&light, [0.0; 4], [1.0, 0.0, 0.0, 0.5]).1, Some(true));
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    fn anim_node(parent_opt: Option<usize>, pos: Vector3<f32>, copy_pos_opt: Option<usize>) -> AnimNodeInst {
        AnimNodeInst {
            parent_opt,
            pre: Trs::identity(),
            local: Trs { pos, rot: Quaternion::one(), scale: Vector3::new(1.0, 1.0, 1.0) },
            rotations: Vec::new(),
            translations: Vec::new(),
            spectro_opt: None,
            copy_pos_opt,
            clip_opt: None,
        }
    }

    #[test]
    fn copy_position_follows_source() {
        // 0: moved source at (1, 2, 3); 1: parent at (10, 0, 0) with the copying child 2 and its
        // child 3 (offset 0.5 in x). CopyPosition sets the world position of 2 to the source's,
        // the child follows; rotation and scale of 2 stay.
        let nodes = [
            anim_node(None, Vector3::new(1.0, 2.0, 3.0), None),
            anim_node(None, Vector3::new(10.0, 0.0, 0.0), None),
            anim_node(Some(1), Vector3::new(0.0, 0.0, 0.0), Some(0)),
            anim_node(Some(2), Vector3::new(0.5, 0.0, 0.0), None),
        ];
        let locals: Vec<Trs> = nodes.iter().map(|node| node.local).collect();
        let mut world: Vec<Trs> = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            let parent = node.parent_opt.map_or(Trs::identity(), |parent| world[parent]);
            world.push(parent.then(&node.pre).then(&locals[index]));
        }
        assert_eq!(world[2].pos, Vector3::new(10.0, 0.0, 0.0));

        copy_positions(&nodes, &locals, &mut world);
        assert_eq!(world[2].pos, Vector3::new(1.0, 2.0, 3.0));
        assert_eq!(world[3].pos, Vector3::new(1.5, 2.0, 3.0));
        assert_eq!(world[1].pos, Vector3::new(10.0, 0.0, 0.0));
    }

    #[test]
    fn scheme_sprite_color_like_beat_saber() {
        // RockMixtape's feet: _intensity 0.5, _minAlpha 0.5, saber A color.
        let scheme = PackSchemeColor { color_type: 0, intensity: 0.5, min_alpha: 0.5 };
        assert_eq!(scheme_sprite_color(&[0.8, 0.2, 0.4], &scheme), [0.4, 0.1, 0.2, 0.5]);
    }

    #[test]
    fn unlit_spectrogram_bars() {
        // Inner edge at (1, 2, 0) along y (0.6 m), outer edge 0.7 m along x, outer uv.y 1.
        let quad = [1.0, 2.0, 0.0, 0.0, 0.6, 0.0, 0.7, 0.0, 0.0, 1.0, 3.0];
        let mut values = [0.0; 64];
        values[3] = 0.25;
        let (size, rot, pos) = unlit_spectro_bar(&quad, &values, 1.5).unwrap();
        // (0.25 + 0.05) * 1.5 = 0.45 of the height.
        assert!((size[0] - 0.6).abs() < 1e-5 && (size[1] - 0.7 * 0.45).abs() < 1e-5);
        assert!((pos - Vector3::new(1.0, 2.0, 0.0)).magnitude() < 1e-6);
        let x = rot * Vector3::new(1.0, 0.0, 0.0);
        let z = rot * Vector3::new(0.0, 0.0, 1.0);
        assert!((x - Vector3::new(0.0, 1.0, 0.0)).magnitude() < 1e-5 && (z - Vector3::new(1.0, 0.0, 0.0)).magnitude() < 1e-5);
        // Full bar at most, the 0.05 offset shows a little even without sound.
        values[3] = 5.0;
        assert!((unlit_spectro_bar(&quad, &values, 1.5).unwrap().0[1] - 0.7).abs() < 1e-5);
        values[3] = 0.0;
        assert!((unlit_spectro_bar(&quad, &values, 1.5).unwrap().0[1] - 0.7 * 0.075).abs() < 1e-5);
    }

    #[test]
    fn transform_spectrogram() {
        // TransformSpectrogram with the y axis (Unity, rsaber z): x and z of the default stay, y is
        // Lerp(min, max, sample), the sample clamped like Mathf.Lerp.
        let spectro = SpectroMove { axis: 1, index: 65, min: -1.0, max: 3.0, default: [2.0, 0.0, 5.0] };
        let mut samples = [0.0f32; 64];
        samples[1] = 0.5; // index 65 % 64
        assert_eq!(spectro.pos(&samples), Vector3::new(2.0, 5.0, 1.0));
        samples[1] = 2.0;
        assert_eq!(spectro.pos(&samples), Vector3::new(2.0, 5.0, 3.0));
        samples[1] = -1.0;
        assert_eq!(spectro.pos(&samples), Vector3::new(2.0, 5.0, -1.0));
    }

    fn ring_set(count: usize, step: f32) -> RingSet {
        let mut set = RingSet {
            base_pos: Vector3::zero(),
            base_rot: Quaternion::one(),
            offset_z: 0.0,
            init_step: step,
            startup_opt: None,
            spin_opt: None,
            zoom_opt: Some(RingZoomParam { event: 9, min_step: 1.0, max_step: 3.0, speed: 2.0 }),
            mesh_elems: Box::new([]),
            tube_elems: Box::new([]),
            mesh_models: Box::new([]),
            tube_models: Box::new([]),
            glow_models: Box::new([]),
            rings: vec![RingState::default(); count],
            effects: Vec::new(),
        };
        set.reset();
        set
    }

    // TrackLaneRingsRotationEffect.FixedUpdate: an effect reaches `propagation` more rings per
    // fixed step, ring i gets angle + i * step.
    #[test]
    fn ring_rotation_propagation() {
        let mut set = ring_set(5, 2.0);
        add_ring_effect(&mut set.effects, 90.0, 10.0, 2, 4.0);

        set.fixed_update(FIXED_DT);
        assert_eq!(set.rings[0].dest_rot_z, 90.0);
        assert_eq!(set.rings[1].dest_rot_z, 100.0);
        assert_eq!(set.rings[2].dest_rot_z, 0.0);
        assert_eq!(set.effects.len(), 1);

        set.fixed_update(FIXED_DT);
        set.fixed_update(FIXED_DT);
        assert_eq!(set.rings[4].dest_rot_z, 130.0);
        assert!(set.effects.is_empty());

        // TrackLaneRing.FixedUpdateRing: lerp with dt * flexy speed.
        let ring = set.rings[0];
        assert!(ring.rot_speed == 4.0 && ring.rot_z > 0.0 && ring.rot_z < 90.0);
    }

    // TrackLaneRingsPositionStepEffectSpawner: odd sameTypeIndex -> min step, even -> max step.
    #[test]
    fn ring_zoom_steps() {
        let mut set = ring_set(3, 2.0);
        let mut rng = Rng::new(1);
        assert_eq!(set.rings[2].pos_z, 4.0);

        set.handle_event(&EnvEvent { ts: 0.0, event_type: 9, value: 0, same_type_index: 1 }, &mut rng);
        assert_eq!(set.rings[2].dest_pos_z, 2.0);
        set.handle_event(&EnvEvent { ts: 1.0, event_type: 9, value: 0, same_type_index: 2 }, &mut rng);
        assert_eq!(set.rings[2].dest_pos_z, 6.0);

        set.fixed_update(FIXED_DT);
        let expected = lerp(4.0, 6.0, FIXED_DT * 2.0);
        assert!((set.rings[2].pos_z - expected).abs() < 1.0e-6);
    }

    // LightPairRotationEventEffect.UpdateRotationData: value 0 stops at the start angle, a
    // positive value starts at the random start + start angle with value * 20 deg/s.
    #[test]
    fn pair_rotation_data() {
        let mut state = RotateState::default();
        update_rotation_data(&mut state, 3, 40.0, -1.0, 10.0);
        assert!(state.enabled);
        assert_eq!(state.angle, 50.0);
        assert_eq!(state.speed, -60.0);

        update_rotation_data(&mut state, -1, 0.0, 1.0, 10.0);
        assert!(state.enabled && state.speed == -60.0); // negative values are ignored

        update_rotation_data(&mut state, 0, 0.0, 1.0, 10.0);
        assert!(!state.enabled);
        assert_eq!(state.angle, 10.0);
    }

    // SmoothStepPositionEventEffect: tween between events, no tween without a next event.
    #[test]
    fn smooth_step() {
        let events = [(1.0, 2.0), (3.0, -2.0)];
        assert_eq!(smooth_step_at(&events, 0.5), 0.0);
        assert_eq!(smooth_step_at(&events, 1.0), 2.0);
        assert!((smooth_step_at(&events, 2.0) - 0.0).abs() < 1.0e-6); // InOutCubic(0.5) = 0.5
        assert!((smooth_step_at(&events, 1.5) - (2.0 - 4.0 * ease_in_out_cubic(0.25))).abs() < 1.0e-6);
        assert_eq!(smooth_step_at(&events, 5.0), -2.0);
        assert_eq!(smooth_step_at(&[(1.0, 2.0)], 5.0), 0.0); // a single event starts no tween
        assert_eq!(ease_in_out_cubic(0.25), 0.0625);
    }
}

// Beat Saber: ParticleSystemEventEffect (start color of the particles by a classic light event
// type). colors: light color 0, light color 1, highlight color 0, highlight color 1.
#[derive(Clone)]
pub(crate) struct ParticleEventState {
    colors: [Rgba; 4],
    on_start: bool,
    light_on: bool,
    highlight_value: f32,
    highlight_color: Rgba,
    after_highlight_color: Rgba,
    off_color: Rgba,
    pub(crate) particle_color: Rgba,
}

const PARTICLE_EVENT_FADE_SPEED: f32 = 2.0; // kFadeSpeed

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    [c[0], c[1], c[2], a]
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

impl ParticleEventState {
    pub(crate) fn new(on_start: bool, colors: [Rgba; 4]) -> Self {
        let mut state = Self {
            colors,
            on_start,
            light_on: false,
            highlight_value: 0.0,
            highlight_color: [0.0; 4],
            after_highlight_color: [0.0; 4],
            off_color: [0.0; 4],
            particle_color: [0.0; 4],
        };
        state.reset();
        state
    }

    // Start: the light is on with light color 0, or off (light color 0 with alpha 0).
    pub(crate) fn reset(&mut self) {
        self.light_on = self.on_start;
        self.highlight_value = 0.0;
        self.off_color = with_alpha(self.colors[0], 0.0);
        self.particle_color = if self.light_on { self.colors[0] } else { self.off_color };
    }

    pub(crate) fn handle(&mut self, value: i32) {
        match value {
            0 => {
                self.light_on = false;
                self.highlight_value = 0.0;
                self.particle_color = self.off_color;
            }
            1 | 5 => {
                self.light_on = true;
                self.highlight_value = 0.0;
                let color = if value == 1 { self.colors[0] } else { self.colors[1] };
                self.particle_color = color;
                self.off_color = with_alpha(color, 0.0);
            }
            2 | 6 => {
                self.light_on = true;
                self.highlight_value = 1.0;
                self.highlight_color = if value == 2 { self.colors[2] } else { self.colors[3] };
                self.off_color = with_alpha(self.highlight_color, 0.0);
                self.particle_color = self.highlight_color;
                self.after_highlight_color = if value == 2 { self.colors[0] } else { self.colors[1] };
            }
            3 | 7 | -1 => {
                self.light_on = true;
                self.highlight_value = 1.0;
                self.highlight_color = if value == 3 { self.colors[2] } else { self.colors[3] };
                self.off_color = with_alpha(self.highlight_color, 0.0);
                self.particle_color = self.highlight_color;
                self.after_highlight_color = self.off_color;
            }
            _ => (),
        }
    }

    // Fade of a flash or fade event (Update); true if the color changed.
    pub(crate) fn update(&mut self, dt: f32) -> bool {
        if self.highlight_value == 0.0 {
            return false;
        }
        self.particle_color = lerp_rgba(self.after_highlight_color, self.highlight_color, self.highlight_value);
        self.highlight_value += (0.0 - self.highlight_value) * (dt * PARTICLE_EVENT_FADE_SPEED).clamp(0.0, 1.0);
        if self.highlight_value < 1e-4 {
            self.highlight_value = 0.0;
            self.particle_color = self.after_highlight_color;
        }
        true
    }
}

#[cfg(test)]
mod particle_event_tests {
    use super::*;

    const C0: Rgba = [1.0, 0.0, 0.0, 1.0];
    const C1: Rgba = [0.0, 0.0, 1.0, 1.0];
    const H0: Rgba = [1.0, 0.5, 0.5, 1.0];
    const H1: Rgba = [0.5, 0.5, 1.0, 1.0];

    #[test]
    fn particle_event_effect() {
        // Off at the start: light color 0 with alpha 0.
        let mut s = ParticleEventState::new(false, [C0, C1, H0, H1]);
        assert_eq!(s.particle_color, [1.0, 0.0, 0.0, 0.0]);
        assert!(!s.update(0.1));

        // 5: on with light color 1.
        s.handle(5);
        assert_eq!(s.particle_color, C1);

        // 2: flash with highlight color 0, fades to light color 0 (kFadeSpeed 2).
        s.handle(2);
        assert_eq!(s.particle_color, H0);
        assert!(s.update(0.1)); // The color of the old highlight value, then the value fades.
        assert_eq!(s.particle_color, H0);
        assert!((s.highlight_value - 0.8).abs() < 1e-6);
        assert!(s.update(0.1));
        assert!((s.particle_color[1] - (0.0 + (0.5 - 0.0) * 0.8)).abs() < 1e-6);
        for _ in 0..200 {
            s.update(0.1);
        }
        assert_eq!(s.particle_color, C0);
        assert_eq!(s.highlight_value, 0.0);

        // 7: fade with highlight color 1 to off (highlight color 1 with alpha 0).
        s.handle(7);
        assert_eq!(s.particle_color, H1);
        for _ in 0..200 {
            s.update(0.1);
        }
        assert_eq!(s.particle_color, [0.5, 0.5, 1.0, 0.0]);

        // 0: off, the last off color.
        s.handle(1);
        s.handle(0);
        assert_eq!(s.particle_color, [1.0, 0.0, 0.0, 0.0]);

        // Other values don't change anything.
        s.handle(4);
        assert_eq!(s.particle_color, [1.0, 0.0, 0.0, 0.0]);

        // On at the start.
        let s = ParticleEventState::new(true, [C0, C1, H0, H1]);
        assert_eq!(s.particle_color, C0);
    }
}

#[cfg(test)]
mod reflect_tests {
    use super::*;

    fn mirror_and_wall() -> Colliders {
        let xf = ColliderXf { pos: Vector3::new(0.0, 0.0, 0.0), rot: Quaternion::new(1.0, 0.0, 0.0, 0.0), scale: Vector3::new(1.0, 1.0, 1.0) };
        // Mirror (collider 0) at z 4.5..5.5, a wall without an effect (collider 1) at z -2.5..-1.5.
        let mirror = Collider { shape: ColliderShape::Box { center: Vector3::new(0.0, 0.0, 5.0), half: Vector3::new(1.0, 1.0, 0.5) }, layer_bit: 1, xf };
        let wall = Collider { shape: ColliderShape::Box { center: Vector3::new(0.0, 0.0, -2.0), half: Vector3::new(1.0, 1.0, 0.5) }, layer_bit: 1, xf };
        Colliders { colliders: Box::from([mirror, wall]) }
    }

    #[test]
    fn bounce_at_mirror() {
        let colliders = mirror_and_wall();
        let values = |collider: usize| (collider == 0).then_some(1.0);
        let dir = Vector3::new(0.0, 0.0, 1.0);
        let hit = reflect_raycast(&colliders, &values, Vector3::new(0.0, 0.0, 0.0), dir, 10.0, 1).unwrap();
        assert!((hit.0 - 4.5).abs() < 1e-4 && hit.3);

        let bounces = reflect_bounces(&colliders, &values, 1, &[0.0, 0.0], dir, 10.0, Some(hit));
        let (start, rot, len, frac, bounce_hit) = bounces[0].unwrap();
        assert!((start - Vector3::new(0.0, 0.0, 4.5)).magnitude() < 1e-4);
        assert!((len - 5.5).abs() < 1e-4);
        assert!((rot * Vector3::unit_z() - Vector3::new(0.0, 0.0, -1.0)).magnitude() < 1e-4);
        // Back to the wall at z -1.5: 6 m away, longer than the rest (5.5 m): no hit.
        assert!(frac.is_none() && bounce_hit.is_none());
        // The second bounce isn't reached.
        assert!(bounces[1].is_none());
    }

    #[test]
    fn no_bounce_without_effect_value() {
        let colliders = mirror_and_wall();
        let values = |_collider: usize| Some(0.0);
        let dir = Vector3::new(0.0, 0.0, 1.0);
        let hit = reflect_raycast(&colliders, &values, Vector3::new(0.0, 0.0, 0.0), dir, 10.0, 1);
        assert!(hit.is_some_and(|h| !h.3));
        assert!(reflect_bounces(&colliders, &values, 1, &[0.0], dir, 10.0, hit)[0].is_none());
    }
}

#[cfg(test)]
mod clip_tests {
    use super::*;

    #[test]
    fn wrap_modes() {
        assert!((clip_time(2.5, 2.0, AnimWrap::Loop) - 0.5).abs() < 1e-6);
        assert!((clip_time(2.5, 2.0, AnimWrap::Pingpong) - 1.5).abs() < 1e-6);
        assert!((clip_time(2.5, 2.0, AnimWrap::Clamp) - 2.0).abs() < 1e-6);
        assert_eq!(clip_time(2.5, 2.0, AnimWrap::Once), 0.0);
        assert!((clip_time(-0.5, 2.0, AnimWrap::Loop) - 1.5).abs() < 1e-6);
    }

    #[test]
    fn sample_between_frames() {
        let clip = AnimClip {
            rate: 2.0,
            length: 1.0,
            wrap: AnimWrap::Loop,
            offset: 0.0,
            pos: Box::from([Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0), Vector3::new(1.0, 2.0, 0.0)]),
            rot: Box::from([]),
            scale: Box::from([]),
        };
        let mut local = Trs::identity();
        clip.apply(0.25, &mut local); // Frame 0.5
        assert!((local.pos - Vector3::new(0.5, 0.0, 0.0)).magnitude() < 1e-5);
        clip.apply(0.75, &mut local); // Frame 1.5
        assert!((local.pos - Vector3::new(1.0, 1.0, 0.0)).magnitude() < 1e-5);
        clip.apply(1.25, &mut local); // Loop: frame 0.5 again
        assert!((local.pos - Vector3::new(0.5, 0.0, 0.0)).magnitude() < 1e-5);
    }
}
