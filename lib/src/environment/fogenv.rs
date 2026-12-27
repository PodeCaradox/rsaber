// Beat Saber look of an environment: bloom fog (lights as lines of the pre-pass, sky
// gradient), directional lights and the shading of the surfaces (Custom/SimpleLit).
// The colors of Beat Saber's lights are sRGB (gamma) colors, the mixing of colors is done
// in gamma space like in Beat Saber and converted to linear for rendering.

use std::cell::Cell;

use cgmath::Vector3;

use crate::environment::lightshow::{EnvPalette, Rgba};
use crate::environment::pack::{Pack, PackBakeLight, PackBakeLightSet, PackLightColor, PackLightMix, PackMat, PackTube};
use crate::render::fog::{BAKE_IDS, DIR_LIGHTS, DirLight, FogLine, FogScreenVertex, FogStrip, FogSharedRc, SKY_TEXELS};
use crate::render::model::{ENVLIT_BOX, ENVLIT_DIFFUSE, ENVLIT_EMISSION_FLIPBOOK, ENVLIT_EMISSION_GRADIENT_ALPHA, ENVLIT_EMISSION_MASK_ADD, ENVLIT_EMISSION_MASK2_ADD, ENVLIT_EMISSION_MASK_UV1, ENVLIT_EMISSION_MASK2_UV1, ENVLIT_EMISSION_NOISE, ENVLIT_EMISSION_UV1, ENVLIT_EMISSION_TEXTURE, ENVLIT_EMISSION_VERTEX, ENVLIT_FOG, ENVLIT_HEIGHT_FOG, ENVLIT_LIGHT2_RIM, ENVLIT_LIGHTMAP, ENVLIT_PROBE, ENVLIT_SPECULAR, ENVLIT_VERTEX_MS, EnvLitParam, EnvMeshData, RgbaTexture};

const MIN_PREPASS_ALPHA: f32 = 0.001;

// Unity: Mathf.GammaToLinearSpace
pub fn gamma_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else if c < 1.0 {
        ((c + 0.055) / 1.055).powf(2.4)
    } else {
        c.powf(2.2)
    }
}

// Unity: Mathf.LinearToGammaSpace
pub fn linear_to_gamma(c: f32) -> f32 {
    if c <= 0.0 {
        0.0
    } else if c <= 0.0031308 {
        c * 12.92
    } else if c < 1.0 {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    } else {
        c.powf(1.0 / 2.2)
    }
}

fn gamma_to_linear3(c: &[f32; 3]) -> [f32; 3] {
    [gamma_to_linear(c[0]), gamma_to_linear(c[1]), gamma_to_linear(c[2])]
}

// Light state (linear color, alpha) -> Beat Saber color (gamma color, alpha).
fn state_to_gamma(state: &Rgba) -> [f32; 4] {
    [linear_to_gamma(state[0]), linear_to_gamma(state[1]), linear_to_gamma(state[2]), state[3]]
}

// Color mixed from several lights (Beat Saber: RuntimeLightWithIds), in gamma space.
pub struct LightMix {
    ids: Box<[(usize, f32)]>, // (slot, intensity)
    mix: i32,
    mul_alpha: bool,
    intensity: f32,
    max_intensity: f32,
    grayscale_opt: Option<f32>,
}

impl LightMix {
    pub fn new(pack: &PackLightMix, get_slot: &dyn Fn(i32) -> Option<usize>) -> Self {
        Self {
            ids: Box::from_iter(pack.ids.iter().filter_map(|(light_id, intensity)| get_slot(*light_id).map(|slot| (slot, *intensity)))),
            mix: pack.mix,
            mul_alpha: pack.mul_alpha,
            intensity: pack.intensity,
            max_intensity: pack.max_intensity,
            grayscale_opt: pack.grayscale,
        }
    }

    pub fn eval(&self, states: &[Rgba]) -> [f32; 4] {
        let mut c = [0.0f32; 4];

        for (slot, intensity) in self.ids.iter() {
            let mut p = state_to_gamma(&states[*slot]);

            if self.mix == 0 {
                p[3] = (p[3] * intensity).max(0.0).sqrt();
            } else {
                p[3] *= intensity;
            }

            if self.mul_alpha {
                p[0] *= p[3];
                p[1] *= p[3];
                p[2] *= p[3];
            }

            if self.mix == 0 {
                for (c, p) in c.iter_mut().zip(p.iter()) {
                    *c = c.max(*p);
                }
            } else {
                c[0] += p[0];
                c[1] += p[1];
                c[2] += p[2];
            }
        }

        if self.mul_alpha {
            for c in c.iter_mut() {
                *c *= self.intensity;
            }

            let grayscale = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            if grayscale > self.max_intensity && grayscale > 0.0 {
                let f = self.max_intensity / grayscale;
                for c in c.iter_mut() {
                    *c *= f;
                }
            }
        } else {
            c[3] = (c[3] * self.intensity).min(self.max_intensity);
        }

        if let Some(factor) = self.grayscale_opt {
            // Beat Saber: Color.Lerp(color, white * maxColorComponent, factor)
            let max = c[0].max(c[1]).max(c[2]);
            let f = factor.clamp(0.0, 1.0);
            c = [c[0] + (max - c[0]) * f, c[1] + (max - c[1]) * f, c[2] + (max - c[2]) * f, c[3] + (max - c[3]) * f];
        }

        c
    }
}

// Line of a light tube in the bloom pre-pass (Beat Saber: TubeBloomPrePassLight).
#[derive(Clone, Copy)]
pub struct Prepass {
    bloom: f32,
    white: f32,
    w0: f32,
    w1: f32,
    start_alpha: f32,
    end_alpha: f32,
    alpha_range_opt: Option<[f32; 2]>,
    pub max: bool,
}

impl Prepass {
    pub fn new(tube: &PackTube) -> Self {
        let prepass = tube.prepass.unwrap_or(crate::environment::pack::PackPrepass {
            width_mul: 1.0,
            start_width: 1.0,
            end_width: 1.0,
            start_alpha: 1.0,
            end_alpha: 1.0,
            max: false,
            alpha_range: None,
        });

        Self {
            bloom: tube.bloom,
            white: tube.white,
            w0: prepass.width_mul * prepass.start_width,
            w1: prepass.width_mul * prepass.end_width,
            start_alpha: prepass.start_alpha,
            end_alpha: prepass.end_alpha,
            alpha_range_opt: prepass.alpha_range,
            max: prepass.max,
        }
    }

    // Line of a tube cut by a collision at frac of its length (TubeBloomPrePassLight with
    // useCollision: calculatedCollisionLength, the end alpha collisionEndAlpha).
    pub fn collided(&self, frac: f32) -> Self {
        Self {
            end_alpha: self.start_alpha + (self.end_alpha - self.start_alpha) * frac.clamp(0.0, 1.0),
            ..self.clone()
        }
    }

    pub fn line(&self, state: &Rgba, p0: &Vector3<f32>, p1: &Vector3<f32>) -> Option<FogLine> {
        let mut alpha = state[3] * self.bloom;
        if let Some([min, max]) = self.alpha_range_opt {
            alpha = alpha.clamp(min, max);
        }

        if alpha < MIN_PREPASS_ALPHA {
            return None;
        }

        let g = state_to_gamma(state);
        let c = [g[0] + self.white, g[1] + self.white, g[2] + self.white, linear_to_gamma(alpha)];
        let mul = |f: f32| [c[0] * f, c[1] * f, c[2] * f, c[3] * f];

        Some(FogLine {
            p0: (*p0).into(),
            w0: self.w0,
            p1: (*p1).into(),
            w1: self.w1,
            c0: mul(self.start_alpha),
            c1: mul(self.end_alpha),
        })
    }
}

// Shading of a surface (Beat Saber: Custom/SimpleLit).
pub struct SurfaceMat {
    lit: EnvLitParam,
    color: [f32; 3], // Linear
    color_light_opt: Option<(usize, f32)>, // (slot, intensity)
    reflection: [f32; 3], // Factor of the reflected light colors
    emission: [f32; 4], // Linear, alpha (if not set by a light)
    emission_light_opt: Option<EmissionLight>,
    light2_opt: Option<SecondLight>,
    surface_opt: Cell<Option<u32>>, // Index of the static parameters (see EnvMeshData->add_surface())
}

// Emission color set by a light (Beat Saber: ColorWasSet of InstancedMaterialLightWithId or
// MaterialLightWithId, then SetColor of MaterialPropertyBlockColorSetter).
pub struct EmissionLight {
    slot: usize,
    alpha_mul: f32,
    min_alpha: f32,
    rgb_mode: i32, // 0: color, 1: * light alpha, 2: * alpha
    rgb_mul: f32,
    saturate: bool,
    setter_mul_alpha: bool,
}

// Second color (Beat Saber: _PrivatePointLightColor, _RimLightColor), see PackSecondLight.
struct SecondLight {
    rim: bool,
    intensity: f32,
    color: [f32; 4], // Linear, alpha (if not set by a light)
    light_opt: Option<EmissionLight>,
}

impl SecondLight {
    // Color for the shader: the rim light is also multiplied by its alpha.
    fn scale(&self, color: &[f32; 4]) -> [f32; 3] {
        let f = self.intensity * if self.rim { color[3] } else { 1.0 };
        [color[0] * f, color[1] * f, color[2] * f]
    }
}

impl EmissionLight {
    // light: see PackEmission. None if the light is unknown.
    pub fn new(light: PackLightColor, get_slot: &dyn Fn(i32) -> Option<usize>) -> Option<Self> {
        let (light_id, alpha_mul, min_alpha, rgb_mode, rgb_mul, saturate, setter_mul_alpha) = light;

        get_slot(light_id).map(|slot| Self {
            slot,
            alpha_mul,
            min_alpha,
            rgb_mode,
            rgb_mul,
            saturate,
            setter_mul_alpha,
        })
    }

    // Linear color, alpha.
    pub fn eval(&self, states: &[Rgba]) -> [f32; 4] {
        let c = state_to_gamma(&states[self.slot]);

        let mut a = c[3].max(self.min_alpha) * self.alpha_mul;
        if self.saturate {
            a = a.clamp(0.0, 1.0);
        }

        let f = match self.rgb_mode {
            1 => c[3],
            2 => a,
            _ => 1.0,
        } * self.rgb_mul * if self.setter_mul_alpha { a } else { 1.0 };

        // Unity: MaterialPropertyBlock.SetColor converts the color to linear.
        [gamma_to_linear(c[0] * f), gamma_to_linear(c[1] * f), gamma_to_linear(c[2] * f), a]
    }
}

// Which baked lighting textures the environment has.
#[derive(Clone, Copy, Default)]
pub struct BakedAvail {
    pub lightmaps: bool,
    pub probes: bool,
}

impl SurfaceMat {
    // lightmap_st: scale and offset of the lightmap texture coordinates of the renderer.
    pub fn new(mat: &PackMat, get_slot: &dyn Fn(i32) -> Option<usize>, baked: BakedAvail, lightmap_st: [f32; 4]) -> Self {
        let color = gamma_to_linear3(&mat.color);
        let nominal = gamma_to_linear3(&mat.nominal);
        let ambient = nominal.map(|c| (c * mat.ambient_mul).max(mat.ambient_min));

        let mut flags = 0;
        if mat.diffuse {
            flags |= ENVLIT_DIFFUSE;
        }
        if mat.specular {
            flags |= ENVLIT_SPECULAR;
        }
        if mat.fog {
            flags |= ENVLIT_FOG;
        }
        if mat.height_fog {
            flags |= ENVLIT_HEIGHT_FOG;
        }
        if mat.lightmap && baked.lightmaps {
            flags |= ENVLIT_LIGHTMAP;
        }
        if mat.probe && baked.probes {
            flags |= ENVLIT_PROBE;

            if mat.box_projection {
                flags |= ENVLIT_BOX;
            }
        }
        if mat.vertex_ms {
            flags |= ENVLIT_VERTEX_MS;
        }

        // Beat Saber: reflection probe intensity * lerp(1, color, metallic) * 2 (0.2 + 0.8 metallic) * smoothness
        // (only an approximation without the baked reflection probe, see reflection()).
        let metallic = mat.metallic.clamp(0.0, 1.0);
        let reflection = if flags & ENVLIT_PROBE != 0 {
            [0.0; 3]
        } else {
            color.map(|c| mat.reflection * (1.0 + (c - 1.0) * metallic) * 2.0 * (0.2 + 0.8 * metallic) * mat.smoothness)
        };

        // Dirt texture.

        let (dirt, dirt_st) = match &mat.dirt {
            Some(dirt) => ([dirt.tex as f32, dirt.intensity, if dirt.uv1 { 1.0 } else { 0.0 }, 0.0], dirt.st),
            None => ([-1.0, 0.0, 0.0, 0.0], [1.0, 1.0, 0.0, 0.0]),
        };

        let (detail, detail_st) = match &mat.detail {
            Some(detail) => ([detail.tex as f32, detail.intensity, if detail.before_emission { 1.0 } else { 0.0 }, 0.0], detail.st),
            None => ([-1.0, 0.0, 0.0, 0.0], [1.0, 1.0, 0.0, 0.0]),
        };

        // Static parameters, the emission is added below.

        let mut lit = EnvLitParam {
            ambient: [ambient[0], ambient[1], ambient[2], 0.0],
            param: [mat.smoothness, metallic, mat.specular_intensity, flags as f32],
            fog: [mat.fog_start, mat.fog_scale, mat.fog_height_scale, mat.fog_height_offset],
            lightmap_st,
            probe: [mat.box_size_offset[0], mat.box_size_offset[1], mat.box_size_offset[2], mat.reflection],
            probe2: [mat.box_pos_offset[0], mat.box_pos_offset[1], mat.box_pos_offset[2], 0.0],
            dirt,
            dirt_st,
            detail: [detail[0], detail[1], detail[2], mat.light2.as_ref().map_or(0, |light| light.kind) as f32],
            detail_st,
            light2: mat.light2.as_ref().map_or([0.0; 4], |light| [light.pos[0], light.pos[1], light.pos[2], light.edge]),
            emission_st: [1.0, 1.0, 0.0, 0.0],
            antiflicker: mat.antiflicker.map_or([0.0; 4], |a| [a[0], a[1], a[2], 0.0]),
            distortion: [-1.0, 0.0, 0.0, 0.0],
            distortion_st: [1.0, 1.0, 0.0, 0.0],
            mask: [-1.0, 0.0, 0.0, 0.0],
            mask_st: [1.0, 1.0, 0.0, 0.0],
            mask2: [-1.0, 0.0, 0.0, 0.0],
            mask2_st: [1.0, 1.0, 0.0, 0.0],
            gradient: [-1.0, 0.0, 0.0, 0.0],
            gradient_st: [1.0, 1.0, 0.0, 0.0],
            disp_mask: [-1.0, 1.0, 0.0, 0.0],
            disp_mask_st: [1.0, 1.0, 0.0, 0.0],
            mpm: [-1.0, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        // Spectrogram (Beat Saber: Custom/Spectrogram).
        if let Some(spectro) = &mat.spectrogram {
            lit.spectro = [spectro.peak[0], spectro.peak[1], spectro.peak[2], spectro.strength];
            lit.spectro2 = [1.0, spectro.index as f32, if spectro.falloff { 1.0 } else { 0.0 }, if spectro.spatial { 2.0 } else if spectro.displace { 1.0 } else { 0.0 }];

            if let Some(mask) = &spectro.mask {
                lit.disp_mask = [if mask.noise { -2.0 } else { mask.tex as f32 }, mask.mul, mask.offset, 0.0];
                lit.disp_mask_st = mask.st;
                lit.disp_mask_speed = [mask.speed[0], mask.speed[1], mask.speed[2], 0.0];
            }
        }

        // Emission.

        let mut emission = [0.0; 4];
        let mut emission_light_opt = None;

        if let Some(e) = &mat.emission && (e.mode == ENVLIT_EMISSION_TEXTURE || e.mode == ENVLIT_EMISSION_VERTEX || e.mode == ENVLIT_EMISSION_NOISE) {
            let mut emission_flags = 0;

            lit.emission = [e.mode as f32, e.tex as f32, e.brightness, e.fog_suppression];
            lit.emission_st = e.st;
            lit.emission2 = [e.speed[0], e.speed[1], e.threshold, e.strength];
            lit.emission3 = [e.noise_offset[0], e.noise_offset[1], e.noise_offset[2], e.noise_intensity];
            lit.emission4 = [e.noise_panning[0], e.noise_panning[1], e.noise_panning[2], e.noise_scale];
            lit.emission5 = [e.uv_mul[0], e.uv_mul[1], if e.time_freeze { 1.0 } else { 0.0 }, e.time_offset];
            lit.sdf = [e.sdf[0], e.sdf[1], 0.0, 0.0];
            if e.mode == ENVLIT_EMISSION_TEXTURE && let Some(flipbook) = e.flipbook {
                // The parameters of the noise are not used by the emission texture.
                lit.emission3 = [flipbook[0].max(1.0), flipbook[1].max(1.0), flipbook[2], flipbook[3]];
                lit.emission4 = e.vertex.map_or([0.0; 4], |v| [v[0], v[1], v[2], 0.0]);
                emission_flags |= ENVLIT_EMISSION_FLIPBOOK;
            }

            if e.uv1 {
                emission_flags |= ENVLIT_EMISSION_UV1;
            }

            if let Some(d) = &e.distortion {
                lit.distortion = [d.tex as f32, d.strength, d.axes[0], d.axes[1]];
                lit.distortion_st = d.st;
                lit.distortion2 = [d.panning[0], d.panning[1], 0.0, 0.0];
            }
            if let Some(m) = &e.mask {
                lit.mask = [m.tex as f32, m.intensity, m.speed[0], m.speed[1]];
                lit.mask_st = m.st;
                if m.add {
                    emission_flags |= ENVLIT_EMISSION_MASK_ADD;
                }
                if m.uv1 {
                    emission_flags |= ENVLIT_EMISSION_MASK_UV1;
                }
            }
            if let Some(m) = &e.mask2 {
                lit.mask2 = [m.tex as f32, m.intensity, m.speed[0], m.speed[1]];
                lit.mask2_st = m.st;
                if m.add {
                    emission_flags |= ENVLIT_EMISSION_MASK2_ADD;
                }
                if m.uv1 {
                    emission_flags |= ENVLIT_EMISSION_MASK2_UV1;
                }
            }
            if let Some(g) = &e.gradient {
                lit.gradient = [g.tex as f32, g.pos, g.speed, g.intensity];
                lit.gradient_st = g.st;
                if g.alpha {
                    emission_flags |= ENVLIT_EMISSION_GRADIENT_ALPHA;
                }
            }
            lit.distortion2[2] = emission_flags as f32;

            // Unity: material colors are converted to linear.
            emission = [gamma_to_linear(e.color[0]), gamma_to_linear(e.color[1]), gamma_to_linear(e.color[2]), e.color[3]];

            emission_light_opt = e.light.and_then(|light| EmissionLight::new(light, get_slot));
        }

        // Metal, emission, occlusion and smoothness texture: it has its own emission path.
        if let Some(mpm) = &mat.mpm {
            lit.emission[0] = 0.0;
            if mat.emission.is_none() {
                lit.emission5 = [1.0, 1.0, 0.0, 0.0];
            }
            lit.mpm = [mpm.tex as f32, mpm.grayscale, mpm.white_offset, mpm.colored_metal];

            let rim = mpm.rim.unwrap_or([0.0; 6]);
            lit.mpm2 = [rim[0], 1.0 + rim[1], rim[2], rim[3]];
            // The threshold must be above the fixed start of the angle (0.05).
            lit.mpm3 = [rim[4], rim[5], mpm.occlusion, mpm.threshold_angle.max(0.051)];
        }

        if let Some(dissolve) = &mat.dissolve {
            let a = dissolve.axis;
            let length = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if length > 1e-6 {
                let c = dissolve.color;
                lit.dissolve = [a[0] / length, a[1] / length, a[2] / length, dissolve.progress];
                lit.dissolve2 = [dissolve.range[0], dissolve.range[1], dissolve.falloff.max(1e-4), 0.0];
                lit.dissolve3 = [gamma_to_linear(c[0]) * dissolve.intensity, gamma_to_linear(c[1]) * dissolve.intensity, gamma_to_linear(c[2]) * dissolve.intensity, c[3]];
            }
        }

        Self {
            lit,
            color,
            color_light_opt: mat.color_light.and_then(|(light_id, intensity)| get_slot(light_id).map(|slot| (slot, intensity))),
            reflection,
            emission,
            emission_light_opt,
            light2_opt: mat.light2.as_ref().map(|light2| SecondLight {
                rim: light2.kind == ENVLIT_LIGHT2_RIM,
                intensity: light2.intensity,
                color: light2.color,
                light_opt: light2.light.and_then(|light| EmissionLight::new(light, get_slot)),
            }),
            surface_opt: Cell::new(None),
        }
    }

    // Index of the static parameters of the surface (added once, see EnvMeshData).
    pub fn get_surface(&self, mesh_data: &EnvMeshData) -> u32 {
        match self.surface_opt.get() {
            Some(surface) => surface,
            None => {
                let surface = mesh_data.add_surface(&self.lit);
                self.surface_opt.set(Some(surface));
                surface
            },
        }
    }

    // Color before the first update.
    pub fn get_initial_color(&self) -> [f32; 3] {
        self.color
    }

    // Emission color (Beat Saber: _EmissionColor or _EmissionTexColor): linear, alpha.
    pub fn emission(&self, states: &[Rgba]) -> [f32; 4] {
        match &self.emission_light_opt {
            Some(light) => light.eval(states),
            None => self.emission,
        }
    }

    pub fn color(&self, states: &[Rgba]) -> [f32; 3] {
        match self.color_light_opt {
            Some((slot, intensity)) => {
                let state = &states[slot];
                let f = state[3] * intensity;
                [state[0] * f, state[1] * f, state[2] * f]
            },
            None => self.color,
        }
    }

    // Second color for the shader from a color set at runtime (linear, alpha), None if the
    // material has none.
    pub fn second_color(&self, color: &[f32; 4]) -> Option<[f32; 3]> {
        self.light2_opt.as_ref().map(|light2| light2.scale(color))
    }

    // Reflected light: the lights near the surface, weighted. Surfaces with a second color use
    // the same instance attribute for it (they have no approximated reflection).
    pub fn reflection(&self, lights: &[(usize, f32)], states: &[Rgba]) -> [f32; 3] {
        if let Some(light2) = &self.light2_opt {
            return light2.scale(&light2.light_opt.as_ref().map_or(light2.color, |light| light.eval(states)));
        }

        if self.reflection == [0.0; 3] || lights.is_empty() {
            return [0.0; 3];
        }

        let mut sum = [0.0f32; 3];
        for (slot, weight) in lights.iter() {
            let state = &states[*slot];
            let f = weight * state[3];
            sum[0] += state[0] * f;
            sum[1] += state[1] * f;
            sum[2] += state[2] * f;
        }

        [
            (2.0 * sum[0]).clamp(0.0, 1.0) * self.reflection[0],
            (2.0 * sum[1]).clamp(0.0, 1.0) * self.reflection[1],
            (2.0 * sum[2]).clamp(0.0, 1.0) * self.reflection[2],
        ]
    }
}

struct DirLightInst {
    pos: [f32; 3],
    dir: [f32; 3],
    radius: f32,
    intensity: f32,
    color: [f32; 4], // Gamma, if not mixed from lights
    mix_opt: Option<LightMix>,
}

struct SkyInst {
    elements: Box<[([f32; 4], f32, f32)]>, // (gamma color, start t, exponent)
    scheme: Box<[(usize, i32, f32)]>,
    tint: [f32; 4], // Gamma
    tint_mix_opt: Option<LightMix>,
}

pub struct FogEnv {
    fog: FogSharedRc,
    enabled: bool,
    param: [f32; 4],
    dir_lights: Box<[DirLightInst]>,
    sky_opt: Option<SkyInst>,
    sky_boost_opt: Option<bool>, // Boost state of the current gradient
    bake_lights: Box<[BakeLight]>,
    bake_light_sets: Box<[BakeLightSet]>,
    probe: [[f32; 4]; 3],
}

// Lights of all bake ids (Beat Saber: LightmapLightsWithIds).
struct BakeLightSet {
    max_total: f32,
    lights: Box<[(usize, usize, f32, f32)]>, // (slot, bake index, intensity, weight)
}

impl BakeLightSet {
    fn new(pack: &PackBakeLightSet, get_slot: &dyn Fn(i32) -> Option<usize>) -> Self {
        Self {
            max_total: pack.max_total,
            lights: Box::from_iter(pack.lights.iter().filter_map(|(light_id, bake_id, intensity, weight)| {
                let index = usize::try_from(bake_id - 1).ok().filter(|index| *index < BAKE_IDS)?;
                get_slot(*light_id).map(|slot| (slot, index, *intensity, *weight))
            })),
        }
    }

    // Linear colors for the lightmaps and the reflection probes (w: highlights) of the bake ids,
    // Beat Saber: LightmapLightsWithIds.ProcessNewColorData.
    fn eval(&self, states: &[Rgba], lightmap: &mut [[f32; 4]; BAKE_IDS], probe: &mut [[f32; 4]; BAKE_IDS]) {
        // Unity: Color.grayscale
        let total: f32 = self.lights.iter().map(|(slot, _, _, weight)| {
            let c = state_to_gamma(&states[*slot]);
            (0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]) * weight
        }).sum();

        let norm = linear_to_gamma(if total > self.max_total { self.max_total / total } else { 1.0 });

        for (slot, index, intensity, _) in self.lights.iter() {
            let c = state_to_gamma(&states[*slot]);

            let f = intensity * norm * c[3];
            lightmap[*index] = [gamma_to_linear(c[0] * f), gamma_to_linear(c[1] * f), gamma_to_linear(c[2] * f), c[3]];

            let g = linear_to_gamma(c[3]) * norm;
            probe[*index] = [gamma_to_linear(c[0] * g), gamma_to_linear(c[1] * g), gamma_to_linear(c[2] * g), c[3] * 2.0 * norm];
        }
    }
}

// Light of a bake id (Beat Saber: LightmapLightWithIds).
struct BakeLight {
    index: usize, // 0..BAKE_IDS
    max_mix: bool,
    intensity: f32,
    probe_intensity: f32,
    lights: Box<[(usize, f32, f32)]>, // (slot, intensity, probe highlights intensity)
}

impl BakeLight {
    fn new(pack: &PackBakeLight, get_slot: &dyn Fn(i32) -> Option<usize>) -> Option<Self> {
        let index = usize::try_from(pack.bake_id - 1).ok().filter(|index| *index < BAKE_IDS)?;

        Some(Self {
            index,
            max_mix: pack.mix == 0,
            intensity: pack.intensity,
            probe_intensity: pack.probe_intensity,
            lights: Box::from_iter(pack.lights.iter().filter_map(|(light_id, intensity, probe)| get_slot(*light_id).map(|slot| (slot, *intensity, *probe)))),
        })
    }

    // Linear colors for the lightmaps and the reflection probes (w: highlights), Beat Saber:
    // LightmapLightWithIds.ProcessNewColorData (without a BakedLightsNormalizer).
    fn eval(&self, states: &[Rgba]) -> ([f32; 4], [f32; 4]) {
        let mut lightmap = [0.0f32; 4];
        let mut probe = [0.0f32; 4];

        for (slot, intensity, probe_highlights) in self.lights.iter() {
            let c = state_to_gamma(&states[*slot]);

            let f = intensity * c[3];
            let l = [c[0] * f, c[1] * f, c[2] * f, c[3]];

            let g = linear_to_gamma(c[3]) * intensity;
            let p = [c[0] * g, c[1] * g, c[2] * g, c[3] * 2.0 * intensity * probe_highlights];

            if self.max_mix {
                for i in 0..3 {
                    lightmap[i] = lightmap[i].max(l[i]);
                }
                for i in 0..4 {
                    probe[i] = probe[i].max(p[i]);
                }
            } else {
                for i in 0..4 {
                    lightmap[i] += l[i];
                    probe[i] += p[i];
                }
            }
        }

        (
            [gamma_to_linear(lightmap[0] * self.intensity), gamma_to_linear(lightmap[1] * self.intensity), gamma_to_linear(lightmap[2] * self.intensity), lightmap[3] * self.intensity],
            [gamma_to_linear(probe[0] * self.probe_intensity), gamma_to_linear(probe[1] * self.probe_intensity), gamma_to_linear(probe[2] * self.probe_intensity), probe[3] * self.probe_intensity],
        )
    }
}

impl FogEnv {
    // probe_lod_offset: mip levels of the reflection probes which were left out by the import.
    pub fn new(pack: &Pack, fog: FogSharedRc, get_slot: &dyn Fn(i32) -> Option<usize>, probe_lod_offset: f32) -> Self {
        let param = pack.fog.map(|fog| [fog.attenuation, fog.offset, fog.height_start, fog.height_height]).unwrap_or([0.002, 0.0, -300.0, 10.0]);

        let bake_lights: Box<[BakeLight]> = pack.baked.as_ref().map_or_else(|| Box::from([]), |baked| Box::from_iter(baked.bake_lights.iter().filter_map(|bake_light| BakeLight::new(bake_light, get_slot))));
        let bake_light_sets: Box<[BakeLightSet]> = pack.baked.as_ref().map_or_else(|| Box::from([]), |baked| Box::from_iter(baked.bake_light_sets.iter().map(|set| BakeLightSet::new(set, get_slot))));

        let probe = pack.baked.as_ref().and_then(|baked| baked.probe.as_ref()).map_or([[0.0; 4]; 3], |probe| [
            [probe.pos[0], probe.pos[1], probe.pos[2], probe_lod_offset],
            [probe.min[0], probe.min[1], probe.min[2], 0.0],
            [probe.max[0], probe.max[1], probe.max[2], 0.0],
        ]);

        let dir_lights = Box::from_iter(pack.dir_lights.iter().take(DIR_LIGHTS).map(|light| DirLightInst {
            pos: light.pos,
            dir: light.dir,
            radius: light.radius,
            intensity: light.intensity,
            color: light.color,
            mix_opt: light.lights.as_ref().map(|mix| LightMix::new(mix, get_slot)),
        }));

        let sky_opt = pack.sky.as_ref().map(|sky| SkyInst {
            elements: Box::from_iter(sky.elements.iter().map(|element| (element.color, element.t, element.exp))),
            scheme: Box::from(sky.scheme.as_slice()),
            tint: sky.tint,
            tint_mix_opt: sky.tint_light.as_ref().map(|mix| LightMix::new(mix, get_slot)),
        });

        Self {
            fog,
            enabled: pack.fog.is_some(),
            param,
            dir_lights,
            sky_opt,
            sky_boost_opt: None,
            bake_lights,
            bake_light_sets,
            probe,
        }
    }

    // ts: time of the song [s]
    // Points of the signed distance field of the emission (Beat Saber: SDFArrayManager).
    // Values of the spectrograms (Beat Saber: _SpectrogramData).
    pub fn set_spectrogram(&self, values: &[f32; 64]) {
        let mut frame = self.fog.frame_mut();
        for (i, value) in values.iter().enumerate() {
            frame.spectrogram[i / 4][i % 4] = *value;
        }
    }

    pub fn set_sdf_points(&self, points: &[[f32; 4]; 3]) {
        self.fog.frame_mut().sdf_points = *points;
    }

    pub fn update(&mut self, states: &[Rgba], palette: &EnvPalette, boost: bool, ts: f32) {
        let mut frame = self.fog.frame_mut();

        frame.enabled = self.enabled;
        frame.param = self.param;
        frame.time = ts;

        // Baked lighting.

        frame.bake_lightmap = [[0.0; 4]; BAKE_IDS];
        frame.bake_probe = [[0.0; 4]; BAKE_IDS];
        for bake_light in self.bake_lights.iter() {
            let (lightmap, probe) = bake_light.eval(states);
            frame.bake_lightmap[bake_light.index] = lightmap;
            frame.bake_probe[bake_light.index] = probe;
        }
        for set in self.bake_light_sets.iter() {
            let frame = &mut *frame;
            set.eval(states, &mut frame.bake_lightmap, &mut frame.bake_probe);
        }
        frame.probe = self.probe;

        // Directional lights (Beat Saber: LightManager, (color * intensity).linear).

        for (i, light) in frame.dir_lights.iter_mut().enumerate() {
            *light = match self.dir_lights.get(i) {
                Some(inst) => {
                    let c = inst.mix_opt.as_ref().map_or(inst.color, |mix| mix.eval(states));

                    DirLight {
                        pos: inst.pos,
                        dir: inst.dir,
                        radius: inst.radius,
                        color: [gamma_to_linear(c[0] * inst.intensity), gamma_to_linear(c[1] * inst.intensity), gamma_to_linear(c[2] * inst.intensity)],
                    }
                },
                None => DirLight {
                    radius: 100.0,
                    ..Default::default()
                },
            };
        }

        // Sky gradient.

        if let Some(sky) = &self.sky_opt {
            if self.sky_boost_opt != Some(boost) {
                self.sky_boost_opt = Some(boost);

                let mut elements = sky.elements.to_vec();
                for (index, env_color, intensity) in sky.scheme.iter() {
                    if let Some(element) = elements.get_mut(*index) {
                        let color = palette.get_env_color(*env_color, boost);
                        element.0 = [linear_to_gamma(color[0]) * intensity, linear_to_gamma(color[1]) * intensity, linear_to_gamma(color[2]) * intensity, *intensity];
                    }
                }

                for (i, texel) in frame.sky.iter_mut().enumerate() {
                    let c = eval_gradient(&elements, i as f32 / (SKY_TEXELS - 1) as f32);

                    // Gradient texture: Color32, sRGB.
                    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
                    *texel = [gamma_to_linear(q(c[0])), gamma_to_linear(q(c[1])), gamma_to_linear(q(c[2])), q(c[3])];
                }
            }

            let tint = sky.tint_mix_opt.as_ref().map_or(sky.tint, |mix| mix.eval(states));
            frame.sky_tint = [gamma_to_linear(tint[0]), gamma_to_linear(tint[1]), gamma_to_linear(tint[2]), tint[3]];
        } else {
            frame.sky_tint = [0.0; 4];
        }
    }

    pub fn clear_lines(&self) {
        let mut frame = self.fog.frame_mut();
        frame.add_lines.clear();
        frame.max_lines.clear();
        frame.strips.clear();
    }

    // Image of the screens in the pre-pass, see set_screen().
    pub fn set_screen_view(&self, view: wgpu::TextureView) {
        self.fog.set_screen_view(view);
    }

    pub fn set_screen(&self, vertexes: &[FogScreenVertex]) {
        let mut frame = self.fog.frame_mut();
        frame.screen.clear();
        frame.screen.extend_from_slice(vertexes);
    }

    pub fn set_strip_texture(&self, texture: RgbaTexture) {
        self.fog.set_strip_texture(texture);
    }

    // Lightnings of the frame.
    pub fn set_strips(&self, strips: impl Iterator<Item = FogStrip>) {
        let mut frame = self.fog.frame_mut();
        frame.strips.clear();
        frame.strips.extend(strips);
    }

    pub fn add_line(&self, prepass: &Prepass, state: &Rgba, p0: &Vector3<f32>, p1: &Vector3<f32>) {
        if let Some(line) = prepass.line(state, p0, p1) {
            let mut frame = self.fog.frame_mut();
            if prepass.max {
                frame.max_lines.push(line);
            } else {
                frame.add_lines.push(line);
            }
        }
    }
}

// Beat Saber: BloomPrePassBackgroundColorsGradient.EvaluateColor
fn eval_gradient(elements: &[([f32; 4], f32, f32)], t: f32) -> [f32; 4] {
    if elements.is_empty() {
        return [0.0; 4];
    }

    for i in (0..elements.len().saturating_sub(1)).rev() {
        let (c0, t0, exp) = elements[i];
        if t >= t0 {
            let (c1, t1, _) = elements[i + 1];
            let range = t1 - t0;
            let f = if range.abs() > 1e-6 { ((t - t0) / range).max(0.0).powf(exp) } else { 1.0 };
            let f = if f.is_finite() { f } else { 1.0 };
            return [c0[0] + (c1[0] - c0[0]) * f, c0[1] + (c1[1] - c0[1]) * f, c0[2] + (c1[2] - c0[2]) * f, c0[3] + (c1[3] - c0[3]) * f];
        }
    }

    elements[elements.len() - 1].0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(json: &str) -> SurfaceMat {
        let mat: PackMat = serde_json::from_str(json).expect("material");
        SurfaceMat::new(&mat, &|_| None, BakedAvail::default(), [1.0, 1.0, 0.0, 0.0])
    }

    #[test]
    fn second_light() {
        let point = surface(r#"{"color": [1, 1, 1], "light2": {"kind": 2, "pos": [1, 2, 3], "intensity": 3, "color": [0.5, 0, 1, 0]}}"#);
        assert_eq!(point.lit.light2, [1.0, 2.0, 3.0, 0.0]);
        assert_eq!(point.reflection(&[], &[]), [1.5, 0.0, 3.0]);
        assert_eq!(point.lit.get_variant() & 7 << 20, 1 << 20 | 1 << 21);

        let rim = surface(r#"{"color": [1, 1, 1], "light2": {"kind": 3, "edge": 0.4, "intensity": 0.5, "color": [1, 1, 1, 1]}}"#);
        assert_eq!(rim.second_color(&[1.0, 0.5, 0.0, 0.5]), Some([0.25, 0.125, 0.0]));
        assert_eq!(rim.lit.get_variant() & 7 << 20, 1 << 22);
    }

    #[test]
    fn metal_texture_and_dissolve() {
        let s = surface(r#"{"color": [1, 1, 1], "emission": {"mode": 1, "tex": 4, "brightness": 0.875, "color": [1, 0, 0, 1]},
            "mpm": {"tex": 4, "grayscale": 0.25, "white_offset": 2, "colored_metal": 1, "threshold_angle": 0.2, "rim": [-2.5, -0.5, 5, 0, 0, 0]},
            "dissolve": {"axis": [-2, 0, 0], "range": [-8.67, 8.39], "falloff": 2, "color": [1, 1, 1, 0.902]}}"#);
        // Not also the emission of the emission texture.
        assert_eq!(s.lit.get_variant() & 0xfff_ff00, 3 << 26);
        assert_eq!(s.lit.emission[2], 0.875);
        assert_eq!(s.lit.mpm, [4.0, 0.25, 2.0, 1.0]);
        assert_eq!(s.lit.mpm2, [-2.5, 0.5, 5.0, 0.0]);
        assert_eq!(s.lit.dissolve, [-1.0, 0.0, 0.0, 0.0]);
        assert_eq!(s.lit.dissolve3, [1.0, 1.0, 1.0, 0.902]);
        assert_eq!(surface(r#"{"color": [1, 1, 1]}"#).lit.get_variant() & 0xfff_ff00, 0);
    }

    #[test]
    fn additive_uv_offset() {
        let mut mat: PackMat = serde_json::from_str(r#"{"color": [1, 1, 1],
            "detail": {"tex": 1, "st": [0.75, 2, 0.33, 0], "additive": true, "before_emission": true},
            "emission": {"mode": 1, "tex": 3, "color": [1, 0, 0, 1], "st": [0.75, 2, 0.33, 0]}}"#).expect("material");
        mat.add_uv_offset([10.0, 0.0]);
        let s = SurfaceMat::new(&mat, &|_| None, BakedAvail::default(), [1.0, 1.0, 0.0, 0.0]);

        // 0.33 + 10 * 0.75 = 7.83; not for the emission.
        assert!((s.lit.detail_st[2] - 0.83).abs() < 1e-5);
        assert_eq!(s.lit.detail_st[3], 0.0);
        assert_eq!(s.lit.detail, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(s.lit.emission_st, [0.75, 2.0, 0.33, 0.0]);
        assert_ne!(s.lit.get_variant() & 1 << 19, 0);
    }

    #[test]
    fn secondary_uvs() {
        // Grid's cubes: both masks use the second texture coordinates, the emission doesn't.
        let s = surface(r#"{"color": [1, 1, 1], "dirt": {"tex": 0, "st": [1, 1, 0, 0], "uv1": true}, "emission": {"mode": 1, "tex": 1,
            "color": [1, 0, 0, 1], "mask": {"tex": 2, "uv1": true}, "mask2": {"tex": 3, "uv1": true, "add": true}}}"#);
        assert_eq!(s.lit.distortion2[2] as u32, ENVLIT_EMISSION_MASK_UV1 | ENVLIT_EMISSION_MASK2_UV1 | ENVLIT_EMISSION_MASK2_ADD);
        assert_eq!(s.lit.dirt[2], 1.0);

        let s = surface(r#"{"color": [1, 1, 1], "emission": {"mode": 1, "tex": 1, "uv1": true, "color": [1, 0, 0, 1]}}"#);
        assert_eq!(s.lit.distortion2[2] as u32, ENVLIT_EMISSION_UV1);
        assert_eq!(s.lit.dirt[2], 0.0);
    }

    #[test]
    fn flipbook_emission() {
        // RockMixtape's screens: flipbook and vertex color emission.
        let s = surface(r#"{"color": [0.1, 0.1, 0.1], "nominal": [0, 0, 0], "emission": {"mode": 1, "tex": 3,
            "color": [1, 0, 0, 1], "flipbook": [8, 2, 2.5, 0], "vertex": [0.25, 1, 0.3]}}"#);
        assert_eq!(s.lit.emission3, [8.0, 2.0, 2.5, 0.0]);
        assert_eq!(s.lit.emission4, [0.25, 1.0, 0.3, 0.0]);
        assert_ne!(s.lit.get_variant() & 1 << 18, 0);

        let s = surface(r#"{"color": [0.1, 0.1, 0.1], "nominal": [0, 0, 0], "emission": {"mode": 1, "tex": 3, "color": [1, 0, 0, 1]}}"#);
        assert_eq!(s.lit.get_variant() & 1 << 18, 0);
    }
}
