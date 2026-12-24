// Cubes moved by a 3D texture (Beat Saber's Grid): TextureProcessor3D animates a small texture
// with one texel per cube (compute shaders, one of 12 kernels per channel), the vertex shader of
// the cubes' materials (Custom/SimpleLit with TEXTURE3D_LOOKUP) reads the texel of the cube
// (GridElementController: _LookupGridElementIndex) and moves, scales and turns the cube and scales
// its emission with it.
//
// All vertices of a cube read the same texel, so its part of the vertex shader is one transform
// per cube. It's evaluated here for the visible cubes, without a texture, a compute pass or more
// work in the shader.
//
// Float FX events choose the preset of the texture (FloatTextureProcessor3DPresetEffectTarget),
// set parameters of the active preset (FloatTextureProcessor3DParameterEffectTarget) and choose the
// material of the cubes (FloatTextureProcessor3DMaterialSwitchEffectTarget). The materials only
// differ in the values of the lookup.

use cgmath::{ElementWise, InnerSpace, Quaternion, Rad, Rotation3, Vector3};
use std::f32::consts::PI;

use crate::environment::fx::FxRenderer;
use crate::environment::pack::{Pack, PackFxKind, PackLookupChannel, PackLookupMat, PackLookupTexture};

const KERNEL_COUNT: i32 = 12;

// Value of a float FX target of the lookup in this frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LookupValue {
    pub event: usize, // Number of events until now.
    pub value: f32,
    pub tween: bool, // Beat Saber sets the value every frame.
}

// Parameters of a kernel (TextureProcessor3D.ChannelParams).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Channel {
    kernel: i32,
    texture: i32,
    speed: f32,
    spatial_scale: f32,
    phase: f32,
    params: [f32; 2],
    output_offset: f32,
}

impl Channel {
    fn new(pack: &PackLookupChannel) -> Self {
        Self {
            kernel: pack.0,
            texture: pack.1,
            speed: pack.2,
            spatial_scale: pack.3,
            phase: pack.4,
            params: [pack.5, pack.6],
            output_offset: pack.7,
        }
    }

    // FloatTextureProcessor3DParameterEffectTarget.SetFloat and the setters of TextureProcessor3D.
    fn set(&mut self, param: u32, value: f32) {
        match param {
            0 => self.kernel = (value.abs().round_ties_even() as i32).clamp(0, KERNEL_COUNT - 1),
            1 => self.texture = value.abs() as i32,
            2 => self.speed = value,
            3 => self.spatial_scale = value,
            4 => self.phase = value,
            5 => self.params[0] = value,
            6 => self.params[1] = value,
            7 => self.output_offset = value,
            _ => (),
        }
    }

    // Direction of the plane of the planar kernels, axis of CylindricalWave.
    fn dir(&self) -> Vector3<f32> {
        let (sin_a, cos_a) = (self.params[0] * PI).sin_cos();
        let (sin_b, cos_b) = (self.params[1] * 0.5 * PI).sin_cos();
        Vector3::new(cos_b * sin_a, sin_b, cos_a * cos_b)
    }

    // Output of the kernel (compute shader TextureProcessor3DGenerator) at uvw (texel centers).
    fn eval(&self, uvw: &Vector3<f32>, time: f32, textures: &[PackLookupTexture]) -> f32 {
        let [param1, param2] = self.params;
        let half = Vector3::new(0.5, 0.5, 0.5);
        let sample = |u: f32, v: f32| {
            let index = self.texture.unsigned_abs() as usize % textures.len().max(1);
            textures.get(index).map_or(0.0, |texture| sample_bilinear(texture, u, v))
        };
        let wave = |d: f32, freq: f32| (d * freq + self.speed * time).cos() * 0.5 + 0.5;
        // Ramp3D, SplitPlane: distance to the plane; the speed raises the dark end.
        let plane = || (uvw * 2.0 - Vector3::new(1.0, 1.0, 1.0)).dot(self.dir()) - self.phase * 1.73205;
        let lift = |value: f32| {
            let s = (self.speed * 0.1).abs() * 0.5;
            value * (1.0 - s) + s
        };
        // WaveRipple, RectRipple: a wave with a soft inner and outer edge.
        let ripple = |r: f32| {
            let end = self.phase * 0.7;
            let inner = smoothstep(saturate((r - (end - param2 * 0.7)) / (param2 * 0.7)));
            let outer = 1.0 - smoothstep(saturate((r - end) / (param1 * 0.7)));
            (r * self.spatial_scale * 12.56 + self.speed * time).cos() * (inner * outer) * 0.5 + 0.5
        };

        let value = match self.kernel {
            1 => {
                // Texture
                let zoom = (self.spatial_scale * -0.332_192_8).exp2();
                let u = (uvw.x + param1 - 0.5) * zoom + 0.5;
                let v = (uvw.y + param2 - 0.5) * zoom + 0.5;
                let inside = (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);
                let value = if inside { sample(u, v) } else { 0.0 };
                (self.speed * 0.1).abs() * (1.0 - 2.0 * value) + value
            },
            2 => wave((uvw.dot(self.dir()) + self.phase) * self.spatial_scale, 4.0 * PI), // PlanarWave
            3 => {
                // CylindricalWave
                let axis = self.dir().normalize();
                let d = uvw - half;
                wave(((d - axis * d.dot(axis)).magnitude() + self.phase) * self.spatial_scale, 4.0 * PI)
            },
            4 => {
                // SphericalWave
                let d = uvw - Vector3::new(param1 * 0.5 + 0.5, param2 * 0.5 + 0.5, 0.5);
                wave((d.magnitude() + self.phase) * self.spatial_scale, 12.56)
            },
            5 => {
                // PerlinNoise3D: the scaled texture coordinates times a slowly moving noise.
                let (sin, cos) = (time * 0.7).sin_cos();
                let moving = uvw * 1.5 + Vector3::new(sin, cos, (time * 0.35).sin());
                value_noise(&moving) * value_noise(&(uvw * self.spatial_scale)) * 0.5 + 0.5
            },
            6 => lift(plane() / (self.spatial_scale + 1.0e-5) * 0.5 + 0.5), // Ramp3D
            7 => lift(smoothstep(saturate((plane() + self.spatial_scale * 0.1) / (self.spatial_scale * 0.2)))), // SplitPlane
            8 => ripple((uvw - Vector3::new(0.49, 0.49, 0.49)).magnitude()), // WaveRipple
            9 => {
                // RectRipple
                let vertical = (1.0 - uvw.x >= uvw.y) == (uvw.x >= uvw.y);
                ripple(if vertical { (uvw.y - 0.49).abs() } else { (uvw.x - 0.49).abs() })
            },
            10 => {
                // TextureMaskMult
                let mask = |strength: f32, value: f32| strength.abs() * (value - 1.0) + 1.0;
                saturate(mask(self.speed * 0.1, sample(uvw.x, uvw.y)) * mask(self.spatial_scale * 0.1, sample(uvw.x, uvw.z)) * mask(param1, sample(uvw.y, uvw.z)))
            },
            11 => {
                // TextureMaskAdd
                saturate((self.speed * 0.1).abs() * sample(uvw.x, uvw.y) + (self.spatial_scale * 0.1).abs() * sample(uvw.x, uvw.z) + param1.abs() * sample(uvw.y, uvw.z))
            },
            _ => return saturate(self.output_offset * 0.5 + 0.5), // Constant
        };

        saturate(value + self.output_offset)
    }
}

// Like the shader's saturate (NaN: 0).
fn saturate(value: f32) -> f32 {
    value.max(0.0).min(1.0)
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

// Bilinear filter, the coordinates are clamped (they are in 0..1).
fn sample_bilinear(texture: &PackLookupTexture, u: f32, v: f32) -> f32 {
    let (w, h) = (texture.width as i32, texture.height as i32);
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let texel = |x: i32, y: i32| texture.values.get((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize).map_or(0.0, |value| *value as f32 / 255.0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    let row = |y: i32| texel(x0, y) * (1.0 - fx) + texel(x0 + 1, y) * fx;
    row(y0) * (1.0 - fy) + row(y0 + 1) * fy
}

// Value noise of the kernel PerlinNoise3D.
fn value_noise(p: &Vector3<f32>) -> f32 {
    let cell = p.map(f32::floor);
    let f = (p - cell).map(smoothstep);
    let hash = |x: f32, y: f32, z: f32| {
        let q = (cell + Vector3::new(x, y, z)).map(|v| fract(v * 0.1031));
        let q = q * q.dot(Vector3::new(17.13, 17.31, 17.97));
        fract(q.x * q.y * q.z)
    };
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let plane = |z: f32| mix(mix(hash(0.0, 0.0, z), hash(1.0, 0.0, z), f.x), mix(hash(0.0, 1.0, z), hash(1.0, 1.0, z), f.x), f.y);
    mix(plane(0.0), plane(1.0), f.z)
}

fn fract(value: f32) -> f32 {
    value - value.floor()
}

// Transform of a cube in its object space and the factor of its emission (alpha of
// _EmissionTexColor).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LookupLocal {
    pub pos: Vector3<f32>,
    pub rot: Quaternion<f32>,
    pub scale: f32,
    pub emission: f32,
}

// The part of the vertex shader with TEXTURE3D_LOOKUP. pivot: _LookupGridObjectSpacePivot (Unity
// axes), texel: the channels A..D of the texture.
pub fn lookup_local(mat: &PackLookupMat, pivot: &Vector3<f32>, texel: &[f32; 4]) -> LookupLocal {
    let [xyz_scale, radial_scale, max_scale, rotation_mul, emissive_strength] = mat.scale;
    let map = |mapping: &[f32; 4]| texel.iter().zip(mapping.iter()).map(|(value, weight)| (value * 2.0 - 1.0) * weight).sum::<f32>();
    let [x, y, z, radial, scale, rotation, emissive] = &mat.mapping;

    // Away from the pivot: the distance times scale^radial.
    let away = Vector3::new(0.001, 0.001, 0.001) - pivot;
    let move_radial = away * (radial_scale.max(0.0).powf(map(radial)) - 1.0);
    let pos = move_radial + Vector3::new(map(x), map(y), map(z)) * xyz_scale;
    // Around the z axis of the object, Unity's (x, y, z) are rsaber's (x, z, y).
    let angle = map(rotation) * rotation_mul * 2.0 * PI;

    LookupLocal {
        pos: Vector3::new(pos.x, pos.z, pos.y),
        rot: Quaternion::from_angle_y(Rad(-angle)),
        scale: max_scale.max(0.0).powf(map(scale)),
        emission: 0.5 * emissive_strength * (map(emissive) + 1.0),
    }
}

// Transform.InverseTransformPoint of a cube (rsaber world transform), Unity axes.
pub fn object_space(scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>, point: &Vector3<f32>) -> Vector3<f32> {
    let p = rot.conjugate() * (point - pos);
    let p = p.div_element_wise(*scale);
    Vector3::new(p.x, p.z, p.y)
}

struct Element {
    renderer: usize,
    uvw: Vector3<f32>,
    anchor: Vector3<f32>, // GridElementController._gridPivotAnchor, world.
    pivot: Vector3<f32>, // In the object space of the cube (Unity axes).
}

// The cubes of a FloatTextureProcessor3DMaterialSwitchEffectTarget.
struct Set {
    mats: Box<[PackLookupMat]>,
    elements: Box<[Element]>,
    nodes: Box<[usize]>, // Animated nodes only used by the cubes.
    mat: usize,
    old_mat_opt: Option<usize>,
    active: bool,
    new_mat: bool,
}

enum Target {
    Preset([f32; 2]),
    Param { param: u32, channel: usize, bounds: [f32; 2] },
    Material { set: usize, bounds: [f32; 2] },
}

pub struct Lookup {
    presets: Box<[[Channel; 4]]>,
    asset_presets: Box<[[Channel; 4]]>,
    start_preset: usize,
    preset: usize,
    textures: Box<[PackLookupTexture]>,
    targets: Box<[(Target, Option<LookupValue>)]>, // (target, the last value set)
    sets: Box<[Set]>,
    pub skip_nodes: Box<[bool]>, // Animated nodes of hidden cubes, not needed in this frame.
    pub locals: Box<[Option<LookupLocal>]>, // Per renderer.
    last_ts: f32,
}

// Mathf.Lerp(bounds.x, bounds.y, 0.5 * (value + 1)) (clamped) of the effect targets.
fn target_value(bounds: &[f32; 2], value: f32) -> f32 {
    bounds[0] + (bounds[1] - bounds[0]) * (0.5 * (value + 1.0)).clamp(0.0, 1.0)
}

// Mathf.RoundToInt(Mathf.Abs(value))
fn target_index(value: f32) -> usize {
    value.abs().round_ties_even() as usize
}

impl Lookup {
    pub fn new(pack: &Pack, renderers: &[FxRenderer], renderer_count: usize) -> Option<Self> {
        let lookup = pack.lookup.as_ref()?;
        let presets: Box<[[Channel; 4]]> = Box::from_iter(lookup.presets.iter().map(|preset| std::array::from_fn(|channel| Channel::new(&preset[channel]))));
        if presets.is_empty() {
            return None;
        }

        let sets = Box::from_iter(lookup.sets.iter().map(|set| Set {
            mats: set.materials.clone().into_boxed_slice(),
            elements: Box::from_iter(set.elements.iter().filter_map(|element| {
                let Some(FxRenderer::Lit(renderer)) = renderers.get(element.renderer as usize).copied() else {
                    return None;
                };
                // Texture coordinates of the vertex shader -> the texel (point filter, clamp).
                let uvw: [f32; 3] = std::array::from_fn(|axis| {
                    let size = lookup.size[axis].max(1) as f32;
                    let coord = (element.index[axis] as f32 + 0.5) / lookup.grid_size[axis].max(1.0e-3);
                    ((coord * size).floor().clamp(0.0, size - 1.0) + 0.5) / size
                });
                Some(Element { renderer, uvw: Vector3::from(uvw), anchor: Vector3::from(element.pivot), pivot: Vector3::new(0.0, 0.0, 0.0) })
            })),
            nodes: Box::from_iter(set.nodes.iter().map(|node| *node as usize).filter(|node| *node < pack.anim_nodes.len())),
            mat: 0,
            old_mat_opt: None,
            active: false,
            new_mat: false,
        }));

        let targets = Box::from_iter(pack.fx_targets.iter().filter_map(|target| Some((match &target.kind {
            PackFxKind::LookupPreset { bounds } => Target::Preset(*bounds),
            PackFxKind::LookupParam { param, channel, bounds } => Target::Param { param: *param, channel: (*channel as usize).min(3), bounds: *bounds },
            PackFxKind::LookupMaterial { set, bounds } => Target::Material { set: *set as usize, bounds: *bounds },
            _ => return None,
        }, None))));

        Some(Self {
            asset_presets: presets.clone(),
            start_preset: lookup.preset as usize,
            preset: lookup.preset as usize,
            presets,
            textures: lookup.textures.clone().into_boxed_slice(),
            targets,
            sets,
            skip_nodes: vec![false; pack.anim_nodes.len()].into_boxed_slice(),
            locals: vec![None; renderer_count].into_boxed_slice(),
            last_ts: f32::NEG_INFINITY,
        })
    }

    // Before the animated nodes: values are those of the float FX targets of the lookup (in the
    // order of the pack), renderer_off the renderers switched off by float FX.
    pub fn begin(&mut self, ts: f32, values: &[Option<LookupValue>], renderer_off: &[bool]) {
        if ts < self.last_ts - 0.1 {
            self.presets = self.asset_presets.clone();
            self.preset = self.start_preset;
            self.targets.iter_mut().for_each(|(_, last_opt)| *last_opt = None);
            self.sets.iter_mut().for_each(|set| (set.mat, set.old_mat_opt) = (0, None));
        }
        self.last_ts = ts;

        // The effect targets only get a value with an event and during a transition. A parameter
        // is stored until LateUpdate, which writes it into the then active preset.
        let mut params = Vec::new();
        for ((target, last_opt), value_opt) in self.targets.iter_mut().zip(values.iter()) {
            let Some(value) = value_opt else {
                continue;
            };
            if !value.tween && last_opt.as_ref() == Some(value) {
                continue;
            }
            *last_opt = Some(*value);

            match target {
                Target::Preset(bounds) => self.preset = target_index(target_value(bounds, value.value)),
                Target::Param { param, channel, bounds } => params.push((*param, *channel, target_value(bounds, value.value))),
                Target::Material { set, bounds } => if let Some(set) = self.sets.get_mut(*set) {
                    set.mat = target_index(target_value(bounds, value.value)).min(set.mats.len().saturating_sub(1));
                },
            }
        }

        self.preset = self.preset.min(self.presets.len() - 1);
        for (param, channel, value) in params {
            self.presets[self.preset][channel].set(param, value);
        }

        for set in self.sets.iter_mut() {
            set.active = set.elements.iter().any(|element| !renderer_off[element.renderer]);
            // GridElementController.SetGridMaterial: the pivot of the cube's current pose.
            set.new_mat = set.old_mat_opt != Some(set.mat);
            set.old_mat_opt = Some(set.mat);
            for node in set.nodes.iter() {
                self.skip_nodes[*node] = !set.active && !set.new_mat;
            }
        }
    }

    // After the animated nodes: transforms of the visible cubes. world: scale, rotation and
    // position of a renderer.
    pub fn update(&mut self, world: &dyn Fn(usize) -> (Vector3<f32>, Quaternion<f32>, Vector3<f32>)) {
        let preset = &self.presets[self.preset];

        for set in self.sets.iter_mut() {
            if set.new_mat {
                for element in set.elements.iter_mut() {
                    let (scale, rot, pos) = world(element.renderer);
                    element.pivot = object_space(&scale, &rot, &pos, &element.anchor);
                }
            }

            let Some(mat) = set.mats.get(set.mat).filter(|_| set.active) else {
                continue;
            };
            for element in set.elements.iter() {
                let texel = [0, 1, 2, 3].map(|channel: usize| preset[channel].eval(&element.uvw, self.last_ts, &self.textures));
                self.locals[element.renderer] = Some(lookup_local(mat, &element.pivot, &texel));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cgmath::One;

    fn mat() -> PackLookupMat {
        PackLookupMat {
            scale: [2.5, 1.2, 3.0, 0.5, 1.5],
            mapping: [
                [1.0, 0.2, 0.0, 0.0],
                [0.0, 0.0, 0.7, 0.0],
                [2.0, 0.0, 0.0, 0.5],
                [1.0, 1.55, 0.0, 0.0],
                [-1.0, 0.5, 0.0, 0.0],
                [1.0, 0.0, 0.3, 0.0],
                [0.4, 1.0, 0.0, 0.0],
            ],
        }
    }

    // Reference values: the disassembled compute shaders, interpreted instruction by instruction.
    #[test]
    fn kernels_like_the_compute_shader() {
        let values = (0..36).map(|i| (((i % 6) * 7 + (i / 6) * 3) % 11) as f32 / 10.0).map(|v| (v * 255.0 + 0.5) as u8).collect();
        let textures = [PackLookupTexture { width: 6, height: 6, values }];
        let params = [
            Channel { kernel: 0, texture: 0, speed: 1.5, spatial_scale: 2.3, phase: 0.35, params: [0.4, 0.25], output_offset: 0.1 },
            Channel { kernel: 0, texture: 0, speed: -3.0, spatial_scale: 6.0, phase: 0.6, params: [0.7, 0.45], output_offset: -0.15 },
        ];
        let expected = [
            (0, 0, [0.55, 0.55]),
            (0, 1, [0.425, 0.425]),
            (1, 0, [0.44853, 0.50877]),
            (1, 1, [0.36214, 0.29724]),
            (2, 0, [0.16704, 0.14121]),
            (2, 1, [0.01494, 0.0]),
            (3, 0, [0.14498, 0.88755]),
            (3, 1, [0.50074, 0.11594]),
            (4, 0, [0.13268, 0.36833]),
            (4, 1, [0.84841, 0.41049]),
            (5, 0, [0.62369, 0.60916]),
            (5, 1, [0.41685, 0.36014]),
            (6, 0, [0.42903, 0.5559]),
            (6, 1, [0.29636, 0.35545]),
            (7, 0, [0.175, 0.175]),
            (7, 1, [0.0, 0.0]),
            (8, 0, [0.6, 0.34448]),
            (8, 1, [0.15064, 0.0]),
            (9, 0, [0.56922, 1.0]),
            (9, 1, [0.80544, 0.54667]),
            (10, 0, [0.71218, 0.63161]),
            (10, 1, [0.16765, 0.04695]),
            (11, 0, [0.44808, 0.33875]),
            (11, 1, [0.57196, 0.32176]),
        ];
        let texels = [(Vector3::new(0.5, 3.5, 5.5) / 6.0, 1.7), (Vector3::new(4.5, 1.5, 2.5) / 6.0, 12.3)];

        for (kernel, set, values) in expected {
            let channel = Channel { kernel, ..params[set] };
            for ((uvw, time), value) in texels.iter().zip(values) {
                let result = channel.eval(uvw, *time, &textures);
                assert!((result - value).abs() < 1.0e-3, "kernel {} set {}: {} instead of {}", kernel, set, result, value);
            }
        }
    }

    // Reference values: the disassembled vertex shader, interpreted.
    #[test]
    fn cube_like_the_vertex_shader() {
        let local = lookup_local(&mat(), &Vector3::new(0.6, -1.3, 2.2), &[0.8, 0.3, 0.55, 0.1]);
        for (vertex, expected) in [([0.5, -0.25, 0.75], [1.315, 0.40204, 2.31944]), ([-0.1, 0.4, 0.2], [1.16623, 0.06619, 2.09105])] {
            // Unity (x, y, z) = rsaber (x, z, y).
            let p = local.pos + local.rot * (Vector3::new(vertex[0], vertex[2], vertex[1]) * local.scale);
            for (value, expected) in [p.x, p.z, p.y].iter().zip(expected) {
                assert!((value - expected).abs() < 1.0e-3, "{} instead of {}", value, expected);
            }
        }
        assert!((local.emission - 0.63).abs() < 1.0e-5);
    }

    #[test]
    fn pivot_in_object_space() {
        let rot = Quaternion::from_angle_z(Rad(PI / 2.0));
        let p = object_space(&Vector3::new(2.0, 2.0, 2.0), &rot, &Vector3::new(1.0, 2.0, 3.0), &Vector3::new(1.0, 4.0, 7.0));
        // 2 along rsaber's y is 2 along the x axis of the turned cube, 4 up is Unity's y.
        assert!((p - Vector3::new(1.0, 2.0, 0.0)).magnitude() < 1.0e-5);
    }

    #[test]
    fn effect_target_values() {
        // FloatTextureProcessor3DPresetEffectTarget of Grid: bounds -10..10.
        assert_eq!(target_index(target_value(&[-10.0, 10.0], 0.0)), 0);
        assert_eq!(target_index(target_value(&[-10.0, 10.0], 0.4)), 4);
        assert_eq!(target_index(target_value(&[-10.0, 10.0], -0.4)), 4);
        assert_eq!(target_index(target_value(&[-10.0, 10.0], 5.0)), 10);
        // RoundToInt: to even on .5.
        assert_eq!(target_index(2.5), 2);

        let mut channel = Channel { kernel: 3, texture: 0, speed: 1.5, spatial_scale: 0.1, phase: 0.5, params: [0.4, 0.0], output_offset: 0.1 };
        channel.set(1, target_value(&[-20.0, 20.0], -0.43)); // 8.6, truncated
        channel.set(0, 99.0);
        assert_eq!((channel.texture, channel.kernel), (8, 11));
    }

    #[test]
    fn parameters_stay_in_their_preset() {
        let channel = |speed: f32| Channel { kernel: 2, texture: 0, speed, spatial_scale: 1.0, phase: 0.0, params: [0.0, 0.0], output_offset: 0.0 };
        let presets: Box<[[Channel; 4]]> = Box::from([[channel(1.0); 4], [channel(2.0); 4]]);
        let element = Element { renderer: 0, uvw: Vector3::new(0.5, 0.5, 0.5), anchor: Vector3::new(1.0, 1.0, 1.0), pivot: Vector3::new(0.0, 0.0, 0.0) };
        let mut lookup = Lookup {
            asset_presets: presets.clone(),
            presets,
            start_preset: 0,
            preset: 0,
            textures: Box::from([]),
            targets: Box::from([
                (Target::Preset([-10.0, 10.0]), None),
                (Target::Param { param: 2, channel: 0, bounds: [-10.0, 10.0] }, None),
                (Target::Material { set: 0, bounds: [-10.0, 10.0] }, None),
            ]),
            sets: Box::from([Set { mats: Box::from([mat(), mat()]), elements: Box::from([element]), nodes: Box::from([0]), mat: 0, old_mat_opt: None, active: false, new_mat: false }]),
            skip_nodes: Box::from([false]),
            locals: Box::from([None]),
            last_ts: f32::NEG_INFINITY,
        };
        let value = |event: usize, value: f32| Some(LookupValue { event, value, tween: false });
        let world = |_: usize| (Vector3::new(1.0, 1.0, 1.0), Quaternion::one(), Vector3::new(0.0, 0.0, 0.0));

        // The start value 0 is set too: the speed of the active preset is 0.
        lookup.begin(0.0, &[value(0, 0.0), value(0, 0.0), value(0, 0.0)], &[true]);
        lookup.update(&world);
        assert_eq!((lookup.presets[0][0].speed, lookup.presets[1][0].speed), (0.0, 2.0));
        // The first material sets the pivot even while the cubes are hidden.
        assert!(!lookup.skip_nodes[0] && lookup.locals[0].is_none());
        assert_eq!(lookup.sets[0].elements[0].pivot, Vector3::new(1.0, 1.0, 1.0));

        // Another preset keeps its own speed until the next speed event.
        lookup.begin(1.0, &[value(1, 0.1), value(0, 0.0), value(0, 0.0)], &[true]);
        assert_eq!((lookup.preset, lookup.presets[1][0].speed), (1, 2.0));
        assert!(lookup.skip_nodes[0]);
        lookup.begin(2.0, &[value(1, 0.1), value(1, 0.0), value(1, 0.1)], &[false]);
        lookup.update(&world);
        assert_eq!((lookup.presets[1][0].speed, lookup.sets[0].mat), (0.0, 1));
        assert!(!lookup.skip_nodes[0] && lookup.locals[0].is_some());

        // Restart: the presets of the scene.
        lookup.begin(0.0, &[None, None, None], &[true]);
        assert_eq!((lookup.preset, lookup.presets[1][0].speed), (0, 2.0));
    }
}
