use std::rc::Rc;

use cgmath::{InnerSpace, Matrix3, Quaternion, Rad, Rotation3, Vector3};

use crate::animcurve::{self, Key};
use crate::environment::pack::{PackEmitter, PackFog, PackParticleDriver, PackParticles, PackTexParticles};
use crate::render::model::{Billboard, BillboardParam, ModelRegistry, TexData, TexParticleDyn, create_tex_particle};

const MAX_PARTICLES: u32 = 2000;

// Simple particle system of an environment (Beat Saber: DustPS): particles are emitted at a
// constant rate in a sphere or hemisphere, fly slowly in a random direction and fade in and
// out over their lifetime.
pub struct ParticleSystem {
    param: PackParticles,
    models: Box<[Rc<Billboard>]>,
    particles: Vec<Particle>,
    visible_len: usize,
    emit_acc: f32,
    origin: Vector3<f32>, // Moves the emitter (Beat Saber: DustPS of the menu is a child of the camera).
    rot: Quaternion<f32>, // Turns the shape of the emitter (MoveAndRotateWithMainCamera).
}

struct Particle {
    pos: Vector3<f32>,
    vel: Vector3<f32>,
    size: f32,
    age: f32,
    life: f32,
}

impl ParticleSystem {
    pub fn new(model_reg: &mut ModelRegistry, param: &PackParticles) -> Self {
        let max = param.max.min(MAX_PARTICLES) as usize;

        let models = Box::from_iter((0..max).map(|_| {
            let model = model_reg.create(BillboardParam::new());
            model.set_visible(false);
            model
        }));

        Self {
            param: param.clone(),
            models,
            particles: Vec::with_capacity(max),
            visible_len: 0,
            emit_acc: 0.0,
            origin: Vector3::new(0.0, 0.0, 0.0),
            rot: Quaternion::new(1.0, 0.0, 0.0, 0.0),
        }
    }

    // The emitter follows this position (the particles stay where they are, simulation space
    // world like Beat Saber's DustPS).
    pub fn set_origin(&mut self, origin: Vector3<f32>) {
        self.origin = origin;
    }

    // Rotation of the emitter (MoveAndRotateWithMainCamera: the rotation of the camera) applied to
    // its shape, not to its position offset.
    pub fn set_rotation(&mut self, rot: Quaternion<f32>) {
        self.rot = rot;
    }

    // Beat Saber: MoveAndRotateWithMainCamera on the particle system (the dust of the game
    // environments).
    pub fn follows_camera(&self) -> bool {
        self.param.follow_camera
    }

    pub fn reset(&mut self) {
        self.particles.clear();
        self.emit_acc = 0.0;
    }

    // random: [0, 1)
    pub fn update(&mut self, dt: f32, random: &mut dyn FnMut() -> f32) {
        // Simulation (world space).

        for particle in self.particles.iter_mut() {
            particle.age += dt;
            particle.pos += particle.vel * dt;
        }

        self.particles.retain(|particle| particle.age < particle.life);

        // Emission: like Unity, particles beyond the maximum are not emitted.

        self.emit_acc += self.param.rate.max(0.0) * dt;
        while self.emit_acc >= 1.0 {
            self.emit_acc -= 1.0;

            if self.particles.len() < self.models.len() {
                let particle = self.emit(random);
                self.particles.push(particle);
            }
        }

        // Models.

        for (model, particle) in self.models.iter().zip(self.particles.iter()) {
            let t = (particle.age / particle.life).clamp(0.0, 1.0);
            let (rgb, alpha) = self.eval_color(t);

            let p = &self.param;
            let color = [
                rgb[0] * p.tint[0] * p.intensity,
                rgb[1] * p.tint[1] * p.intensity,
                rgb[2] * p.tint[2] * p.intensity,
                alpha * p.tint[3] * p.alpha_mul,
            ];

            model.set(&particle.pos, particle.size, &color);
        }

        let len = self.particles.len();
        if len != self.visible_len {
            for (i, model) in self.models.iter().enumerate() {
                model.set_visible(i < len);
            }

            self.visible_len = len;
        }
    }

    fn emit(&self, random: &mut dyn FnMut() -> f32) -> Particle {
        let p = &self.param;

        // Position in the shape: uniform in the volume (thickness 1) or near the surface.

        let dir = random_dir(random);
        let inner = (1.0 - p.thickness.clamp(0.0, 1.0)).powi(3);
        let r = p.radius * (inner + (1.0 - inner) * random()).cbrt();

        let mut local = dir * r;
        if p.hemisphere {
            local.z = local.z.abs();
        }

        let m = &p.matrix;
        let shape = Vector3::new(
            m[0] * local.x + m[1] * local.y + m[2] * local.z,
            m[4] * local.x + m[5] * local.y + m[6] * local.z,
            m[8] * local.x + m[9] * local.y + m[10] * local.z,
        );
        let pos = self.rot * shape + Vector3::new(m[3], m[7], m[11]) + self.origin;

        let speed = lerp(p.speed[0], p.speed[1], random());
        let vel = random_dir(random) * speed;

        Particle {
            pos,
            vel,
            size: lerp(p.size[0], p.size[1], random()),
            age: 0.0,
            life: lerp(p.life[0], p.life[1], random()).max(0.01),
        }
    }

    // Start color multiplied by the color over the lifetime (Unity: gradient keys).
    fn eval_color(&self, t: f32) -> ([f32; 3], f32) {
        let p = &self.param;

        let alpha = p.color[3] * eval_keys(p.alpha_keys.as_slice(), t, |key| key[1], 1.0);
        let rgb = [
            p.color[0] * eval_keys(p.color_keys.as_slice(), t, |key| key[1], 1.0),
            p.color[1] * eval_keys(p.color_keys.as_slice(), t, |key| key[2], 1.0),
            p.color[2] * eval_keys(p.color_keys.as_slice(), t, |key| key[3], 1.0),
        ];

        (rgb, alpha)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn random_dir(random: &mut dyn FnMut() -> f32) -> Vector3<f32> {
    loop {
        let v = Vector3::new(random() * 2.0 - 1.0, random() * 2.0 - 1.0, random() * 2.0 - 1.0);
        let len2 = v.magnitude2();
        if len2 > 1e-4 && len2 <= 1.0 {
            return v / len2.sqrt();
        }
    }
}

// Linear interpolation between keys (key[0] = time), constant before the first and after the last key.
fn eval_keys<const N: usize>(keys: &[[f32; N]], t: f32, value: impl Fn(&[f32; N]) -> f32, default: f32) -> f32 {
    let Some(first) = keys.first() else {
        return default;
    };

    if t <= first[0] {
        return value(first);
    }

    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if t <= b[0] {
            let span = b[0] - a[0];
            let f = if span > 1e-6 { (t - a[0]) / span } else { 1.0 };
            return lerp(value(a), value(b), f);
        }
    }

    value(keys.last().unwrap())
}

// Particle system with textured quads (Beat Saber: ParticleSystem with the renderer modes
// Billboard or Mesh with a quad mesh and the alignment Local, material Custom/CustomParticles):
// the falling light bars of Dragons, Dragons2 and Origins, the stars of DaftPunk and BTS. Their
// start color comes from a light or from events (see the runtime), like ParticleSystemLightWithId
// and ParticleSystemEventEffect, which set the start color of the system and of all particles.
// Unity modules: shape (sphere, hemisphere, box, rectangle), emission rate, start lifetime, speed,
// size and rotation (random between two constants), color over the lifetime, velocity over the
// lifetime (random constant per particle), texture sheet (random constant frame), prewarm.
// Also: size over the lifetime (curve), horizontal billboards, the renderer's maximum particle size,
// the material's DISSOLVE (faded along a world axis) and HEIGHT_FOG with _FOGTYPE_ALPHA, playing and
// stopping the emission by an event (ParticleSystemContinuousEventEffect).
pub struct TexParticleSystem {
    param: PackTexParticles,
    models: Box<[Rc<dyn TexParticleDyn>]>,
    particles: Vec<TexParticle>,
    visible_len: usize,
    emit_acc: f32,
    start_color: [f32; 4], // Current start color of all particles (linear rgb, alpha).
    rot: Quaternion<f32>,
    size_x: Box<[Key]>, // Size over the lifetime (empty: 1).
    size_y: Box<[Key]>,
    emitting: bool,
    fog: Option<PackFog>, // Bloom fog of the environment (for HEIGHT_FOG).
    emitters: Vec<Emitter>, // Particles of the parent system (sub emitter), see PackEmitter.
    emitter_acc: f32,
    time: f32, // For the noise.
}

// Particle of the parent of a sub emitter.
struct Emitter {
    pos: Vector3<f32>,
    vel: Vector3<f32>,
    noise: f32, // Strength
    age: f32,
    life: f32,
    acc: f32, // Emission of the sub system at this emitter.
}

// Position (shape space) and direction of an emitted particle (Unity's shapes, see PackTexParticles.shape).
fn shape_sample(shape: &str, radius: f32, thickness: f32, random: &mut dyn FnMut() -> f32) -> (Vector3<f32>, Vector3<f32>) {
    match shape {
        "box" => (Vector3::new(random() - 0.5, random() - 0.5, random() - 0.5), Vector3::new(0.0, 0.0, 1.0)),
        "rect" => (Vector3::new(random() - 0.5, random() - 0.5, 0.0), Vector3::new(0.0, 0.0, 1.0)),
        shape => {
            let dir = random_dir(random);
            let inner = (1.0 - thickness.clamp(0.0, 1.0)).powi(3);
            let r = radius * (inner + (1.0 - inner) * random()).cbrt();
            let mut local = dir * r;
            if shape == "hemisphere" {
                local.z = local.z.abs();
            }
            (local, local / r.max(1e-6))
        }
    }
}

fn mat3x4(m: &[f32; 12], v: Vector3<f32>) -> Vector3<f32> {
    Vector3::new(m[0] * v.x + m[1] * v.y + m[2] * v.z, m[4] * v.x + m[5] * v.y + m[6] * v.z, m[8] * v.x + m[9] * v.y + m[10] * v.z)
}

// Smooth value noise in -1..1 (approximates Unity's noise module, which is not documented exactly).
fn noise_hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8DA6_B343) ^ (y as u32).wrapping_mul(0xD816_3841) ^ (z as u32).wrapping_mul(0xCB1A_B31F) ^ seed;
    h ^= h >> 13;
    h = h.wrapping_mul(0x5BD1_E995);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 32767.5 - 1.0
}

fn value_noise(p: Vector3<f32>, seed: u32) -> f32 {
    let (fx, fy, fz) = (p.x.floor(), p.y.floor(), p.z.floor());
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    let s = |v: f32| v * v * (3.0 - 2.0 * v);
    let (u, v, w) = (s(p.x - fx), s(p.y - fy), s(p.z - fz));
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx: i32, dy: i32, dz: i32| noise_hash(ix + dx, iy + dy, iz + dz, seed);
    l(l(l(c(0, 0, 0), c(1, 0, 0), u), l(c(0, 1, 0), c(1, 1, 0), u), v), l(l(c(0, 0, 1), c(1, 0, 1), u), l(c(0, 1, 1), c(1, 1, 1), u), v), w)
}

pub fn noise_vec(p: Vector3<f32>) -> Vector3<f32> {
    Vector3::new(value_noise(p, 0x1234_5678), value_noise(p, 0x9ABC_DEF0), value_noise(p, 0x0F1E_2D3C))
}

// Tangent of half the vertical field of view, for the maximum particle size (a part of the view
// height). Approximation of the Steam Frame's view (about 100 degrees).
const VIEW_TAN_HALF: f32 = 1.19;

fn curve_keys(keys: &Option<Vec<[f32; 4]>>) -> Box<[Key]> {
    keys.as_ref().map_or_else(|| Box::from([]), |keys| keys.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])).collect())
}

fn eval_size(keys: &[Key], t: f32) -> f32 {
    if keys.is_empty() { 1.0 } else { animcurve::eval(keys, t) }
}

// Beat Saber's RuntimeLightWithIds.ProcessNewColorData (ParticleSystemLightWithIds): the colors of
// the lights with their intensities are mixed. colors: (color of the light (rgb, alpha), intensity).
pub fn mix_light_colors(colors: &[([f32; 4], f32)], mix: i32, mul_alpha: bool, intensity: f32, max_intensity: f32) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    for (color, weight) in colors {
        // ProcessColor
        let mut c = *color;
        c[3] *= weight;
        if mix == 0 {
            c[3] = c[3].max(0.0).sqrt();
        }
        if mul_alpha {
            c[0] *= c[3];
            c[1] *= c[3];
            c[2] *= c[3];
        }
        match mix {
            0 => {
                for i in 0..4 {
                    acc[i] = acc[i].max(c[i]);
                }
            }
            1 => {
                for i in 0..3 {
                    acc[i] += c[i];
                }
            }
            _ => {}
        }
    }

    if mul_alpha {
        for value in acc.iter_mut() {
            *value *= intensity;
        }
        // Color.grayscale
        let gray = 0.299 * acc[0] + 0.587 * acc[1] + 0.114 * acc[2];
        if gray > max_intensity && gray > 0.0 {
            let d = gray / max_intensity;
            for value in acc.iter_mut() {
                *value /= d;
            }
        }
    } else {
        acc[3] = (acc[3] * intensity).min(max_intensity);
    }
    acc
}

// DISSOLVE of Custom/CustomParticles: d = [axis x, y, z, _DissolveOffset, _DissolveGradientWidth, sign].
fn dissolve_alpha(d: &[f32; 6], pos: &Vector3<f32>) -> f32 {
    let along = d[0] * pos.x + d[1] * pos.y + d[2] * pos.z;
    ((along - d[3]) * d[5] * d[4] + 0.5).clamp(0.0, 1.0)
}

// HEIGHT_FOG with _FOGTYPE_ALPHA of Custom/CustomParticles (disassembled): the alpha is multiplied by
// smoothstep of the height above the height fog and by the bloom fog of the squared distance.
// h = [_FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset]; heights are world z.
pub fn height_fog_alpha(h: &[f32; 4], fog: &PackFog, pos: &Vector3<f32>, eye: &Vector3<f32>) -> f32 {
    let y = pos.z * h[2] + h[3] - (fog.height_height + fog.height_start);
    let t = if fog.height_height > 0.0 { (y / fog.height_height).clamp(0.0, 1.0) } else if y >= 0.0 { 1.0 } else { 0.0 };
    let s = t * t * (3.0 - 2.0 * t);
    let d2 = (*pos - *eye).magnitude2();
    let f = (((d2 - h[0]).max(0.0)) * h[1] - fog.offset).max(0.0);
    s / (f * fog.attenuation + 1.0)
}

struct TexParticle {
    pos: Vector3<f32>,
    vel: Vector3<f32>, // World space: start speed + velocity over the lifetime.
    size: f32,
    roll: f32,
    frame: u32,
    age: f32,
    life: f32,
}

const PREWARM_STEP: f32 = 1.0 / 30.0;

impl TexParticleSystem {
    // slot: model type of the texture (see create_tex_particle), None if no slot is free.
    pub fn new(model_reg: &mut ModelRegistry, param: &PackTexParticles, slot: usize, texture: &TexData) -> Option<Self> {
        let max = param.max.min(MAX_PARTICLES) as usize;
        let models = (0..max).map(|_| create_tex_particle(model_reg, slot, texture)).collect::<Option<Box<[_]>>>()?;
        let r = param.rot;

        Some(Self {
            param: param.clone(),
            models,
            particles: Vec::with_capacity(max),
            visible_len: 0,
            emit_acc: 0.0,
            start_color: param.color,
            rot: Quaternion::new(r[3], r[0], r[1], r[2]),
            size_x: curve_keys(&param.size_curve),
            size_y: curve_keys(if param.size_curve_y.is_some() { &param.size_curve_y } else { &param.size_curve }),
            emitting: true,
            fog: None,
            emitters: Vec::new(),
            emitter_acc: 0.0,
            time: 0.0,
        })
    }

    pub fn set_fog(&mut self, fog: Option<PackFog>) {
        self.fog = fog;
    }

    pub fn emit_event(&self) -> Option<i32> {
        self.param.emit_event
    }

    // ParticleSystemContinuousEventEffect.ToggleEmitting: Play or Stop (StopEmitting, the living
    // particles stay).
    pub fn set_emitting(&mut self, emitting: bool) {
        self.emitting = emitting;
    }

    pub fn driver(&self) -> &PackParticleDriver {
        &self.param.driver
    }

    // Alpha of the start color of the asset (ParticleSystemLightWithId with _setColorOnly keeps it).
    pub fn asset_alpha(&self) -> f32 {
        self.param.color[3]
    }

    pub fn set_start_color(&mut self, color: [f32; 4]) {
        self.start_color = color;
    }

    // Restart: with prewarm, the particles of one loop of the system are simulated (Unity:
    // ParticleSystem.prewarm).
    pub fn reset(&mut self, random: &mut dyn FnMut() -> f32) {
        self.particles.clear();
        self.emit_acc = 0.0;
        self.emitting = true; // playOnAwake
        self.emitters.clear();
        self.emitter_acc = 0.0;
        self.time = 0.0;

        let prewarm = self.param.emitter.as_ref().map_or(self.param.prewarm, |emitter| emitter.prewarm);
        let duration = self.param.emitter.as_ref().map_or(self.param.duration, |emitter| emitter.duration);
        if prewarm {
            let steps = (duration / PREWARM_STEP).ceil() as u32;
            for _ in 0..steps {
                self.simulate(PREWARM_STEP, random);
            }
        }
    }

    // random: [0, 1); eye: position of the eye; eye_rot_opt: rotation of the head (billboards are
    // aligned to its view plane like Unity's camera facing billboards, without it they face the eye).
    pub fn update(&mut self, dt: f32, random: &mut dyn FnMut() -> f32, eye: &Vector3<f32>, eye_rot_opt: Option<&Quaternion<f32>>) {
        self.simulate(dt, random);

        let p = &self.param;
        let tiles = p.tiles.unwrap_or([1, 1]);
        let frame_scale = [1.0 / tiles[0].max(1) as f32, 1.0 / tiles[1].max(1) as f32];

        for (model, particle) in self.models.iter().zip(self.particles.iter()) {
            let t = (particle.age / particle.life).clamp(0.0, 1.0);
            let alpha = eval_keys(p.alpha_keys.as_slice(), t, |key| key[1], 1.0);
            let rgb = [
                eval_keys(p.color_keys.as_slice(), t, |key| key[1], 1.0),
                eval_keys(p.color_keys.as_slice(), t, |key| key[2], 1.0),
                eval_keys(p.color_keys.as_slice(), t, |key| key[3], 1.0),
            ];
            let mut a = alpha;
            if let Some(d) = &p.dissolve {
                a *= dissolve_alpha(d, &particle.pos);
            }
            if let Some(h) = &p.height_fog && let Some(fog) = &self.fog {
                a *= height_fog_alpha(h, fog, &particle.pos, eye);
            }
            let c = self.start_color;
            let color = [
                c[0] * rgb[0] * p.tint[0],
                c[1] * rgb[1] * p.tint[1],
                c[2] * rgb[2] * p.tint[2],
                c[3] * a * p.tint[3] * p.alpha_mul,
            ];

            let st = frame_st(particle.frame, tiles, frame_scale);
            let rot = match p.align.as_str() {
                "view" => eye_rot_opt.map_or_else(|| billboard_rot(&particle.pos, eye, particle.roll), |eye_rot| view_plane_rot(eye_rot, particle.roll)),
                "horizontal" => horizontal_rot(particle.roll),
                _ => self.rot,
            };
            let mut size = [p.quad[0] * particle.size * eval_size(&self.size_x, t), p.quad[1] * particle.size * eval_size(&self.size_y, t)];
            if p.max_size > 0.0 {
                // ParticleSystemRenderer.maxParticleSize: at most this part of the view height.
                let max = p.max_size * 2.0 * VIEW_TAN_HALF * (particle.pos - *eye).magnitude();
                let largest = size[0].max(size[1]);
                if largest > max && largest > 0.0 {
                    let k = max / largest;
                    size = [size[0] * k, size[1] * k];
                }
            }

            model.set(color, p.boost, st, size, &rot, &particle.pos);
        }

        let len = self.particles.len();
        if len != self.visible_len {
            for (i, model) in self.models.iter().enumerate() {
                model.set_visible(i < len);
            }
            self.visible_len = len;
        }
    }

    fn simulate(&mut self, dt: f32, random: &mut dyn FnMut() -> f32) {
        for particle in self.particles.iter_mut() {
            particle.age += dt;
            particle.pos += particle.vel * dt;
        }
        self.particles.retain(|particle| particle.age < particle.life);

        if !self.emitting {
            self.emit_acc = 0.0;
            return;
        }

        if let Some(e) = self.param.emitter.clone() {
            self.simulate_emitters(&e, dt, random);
            return;
        }

        self.emit_acc += self.param.rate.max(0.0) * dt;
        while self.emit_acc >= 1.0 {
            self.emit_acc -= 1.0;
            if self.particles.len() < self.models.len() {
                let particle = self.emit(random);
                self.particles.push(particle);
            }
        }
    }

    // The parent's particles (emitters): emitted, moved (start speed, noise) and each emits the
    // particles of this system at its rate (Unity: sub emitter of the type Birth emits continuously
    // at the position of each living parent particle).
    fn simulate_emitters(&mut self, e: &PackEmitter, dt: f32, random: &mut dyn FnMut() -> f32) {
        self.time += dt;
        let noise_opt = e.noise;
        let time = self.time;
        for emitter in self.emitters.iter_mut() {
            emitter.age += dt;
            emitter.pos += emitter.vel * dt;
            if let Some(noise) = noise_opt {
                let p = emitter.pos * noise[2] + Vector3::new(time, time, time) * noise[3];
                emitter.pos += noise_vec(p) * (emitter.noise * dt);
            }
        }
        self.emitters.retain(|emitter| emitter.age < emitter.life);

        self.emitter_acc += e.rate.max(0.0) * dt;
        while self.emitter_acc >= 1.0 {
            self.emitter_acc -= 1.0;
            if self.emitters.len() < e.max as usize {
                let (local, dir) = shape_sample(&e.shape, e.radius, e.thickness, random);
                let m = &e.matrix;
                let mut dir = mat3x4(m, dir);
                if dir.magnitude2() > 1e-12 {
                    dir = dir.normalize();
                }
                self.emitters.push(Emitter {
                    pos: mat3x4(m, local) + Vector3::new(m[3], m[7], m[11]),
                    vel: dir * lerp(e.speed[0], e.speed[1], random()),
                    noise: noise_opt.map_or(0.0, |noise| lerp(noise[0], noise[1], random())),
                    age: 0.0,
                    life: lerp(e.life[0], e.life[1], random()).max(0.01),
                    acc: 0.0,
                });
            }
        }

        let rate = self.param.rate.max(0.0);
        for i in 0..self.emitters.len() {
            self.emitters[i].acc += rate * dt;
            while self.emitters[i].acc >= 1.0 {
                self.emitters[i].acc -= 1.0;
                if self.particles.len() < self.models.len() {
                    let origin = self.emitters[i].pos;
                    let particle = self.emit_at(random, Some(origin));
                    self.particles.push(particle);
                }
            }
        }
    }

    fn emit(&self, random: &mut dyn FnMut() -> f32) -> TexParticle {
        self.emit_at(random, None)
    }

    // origin_opt: position of the emitter (sub emitter), the shape is around it.
    fn emit_at(&self, random: &mut dyn FnMut() -> f32, origin_opt: Option<Vector3<f32>>) -> TexParticle {
        let p = &self.param;

        // Position and direction in the shape space.
        let (local, dir) = shape_sample(&p.shape, p.radius, p.thickness, random);

        let m = &p.matrix;
        let mat = |v: Vector3<f32>| mat3x4(m, v);
        let pos = mat(local) + origin_opt.unwrap_or(Vector3::new(m[3], m[7], m[11]));

        // ShapeModule.randomDirectionAmount: the direction is blended to a random direction.
        let mut dir = mat(dir);
        if dir.magnitude2() > 1e-12 {
            dir = dir.normalize();
        }
        if p.random_dir > 0.0 {
            let blended = dir * (1.0 - p.random_dir) + random_dir(random) * p.random_dir;
            if blended.magnitude2() > 1e-12 {
                dir = blended.normalize();
            }
        }
        let mut vel = dir * lerp(p.speed[0], p.speed[1], random());

        if let Some(v) = &p.velocity {
            let local = Vector3::new(lerp(v[0][0], v[1][0], random()), lerp(v[0][1], v[1][1], random()), lerp(v[0][2], v[1][2], random()));
            vel += if p.velocity_world {
                local
            } else {
                let a = &p.axes;
                Vector3::new(a[0] * local.x + a[1] * local.y + a[2] * local.z, a[3] * local.x + a[4] * local.y + a[5] * local.z, a[6] * local.x + a[7] * local.y + a[8] * local.z)
            };
        }

        let tiles = p.tiles.unwrap_or([1, 1]);
        TexParticle {
            pos,
            vel,
            size: lerp(p.size[0], p.size[1], random()),
            roll: lerp(p.roll[0], p.roll[1], random()),
            frame: sheet_frame(lerp(p.frame[0], p.frame[1], random()), tiles),
            age: 0.0,
            life: lerp(p.life[0], p.life[1], random()).max(0.01),
        }
    }
}

// Frame of the texture sheet for the frame value 0..1 over the whole sheet (Unity: frame
// over time, animation type Whole Sheet).
fn sheet_frame(value: f32, tiles: [u32; 2]) -> u32 {
    let count = (tiles[0].max(1) * tiles[1].max(1)) as f32;
    ((value.clamp(0.0, 1.0) * count) as u32).min(count as u32 - 1)
}

// Texture scale and offset of a frame: frames go from left to right and from the top row down;
// the rows of the textures start at the bottom (v up, like Unity's uv).
fn frame_st(frame: u32, tiles: [u32; 2], scale: [f32; 2]) -> [f32; 4] {
    let tx = tiles[0].max(1);
    let ty = tiles[1].max(1);
    let col = frame % tx;
    let row = (frame / tx).min(ty - 1);
    [scale[0], scale[1], col as f32 * scale[0], (ty - 1 - row) as f32 * scale[1]]
}

// Billboard in the view plane of the head (Unity: render mode Billboard, alignment View): the quad's
// local x and z are the view's right and up (rsaber: forward +y, up +z), turned by roll.
fn view_plane_rot(eye_rot: &Quaternion<f32>, roll: f32) -> Quaternion<f32> {
    eye_rot * Quaternion::from_angle_y(Rad(-roll))
}

// Horizontal billboard (Unity: lying in the world xz plane, turned by the start rotation around up):
// the quad's local z is the world y (forward), turned by roll around the world z (up).
fn horizontal_rot(roll: f32) -> Quaternion<f32> {
    Quaternion::from_angle_z(Rad(roll)) * Quaternion::from_angle_x(Rad(-std::f32::consts::FRAC_PI_2))
}

// Rotation of a billboard quad (local xz plane) facing the eye, turned by roll around its normal.
fn billboard_rot(pos: &Vector3<f32>, eye: &Vector3<f32>, roll: f32) -> Quaternion<f32> {
    let to_eye = *eye - *pos;
    let n = if to_eye.magnitude2() > 1e-12 { to_eye.normalize() } else { Vector3::new(0.0, -1.0, 0.0) };
    let mut right = Vector3::new(0.0, 0.0, 1.0).cross(n);
    if right.magnitude2() < 1e-8 {
        right = Vector3::new(1.0, 0.0, 0.0);
    }
    let right = right.normalize();
    let up = n.cross(right);

    let (s, c) = roll.sin_cos();
    let x = right * c + up * s;
    let z = up * c - right * s;
    let y = z.cross(x);

    Quaternion::from(Matrix3::from_cols(x, y, z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::pack::PackParticleDriver;

    fn param(shape: &str) -> PackTexParticles {
        PackTexParticles {
            shape: shape.to_string(),
            // Shape space scaled by (14, 80, 1), moved to (1, 2, 3).
            matrix: [14.0, 0.0, 0.0, 1.0, 0.0, 80.0, 0.0, 2.0, 0.0, 0.0, 1.0, 3.0],
            axes: [1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0], // Local y -> world z
            radius: 2.0,
            thickness: 1.0,
            random_dir: 0.0,
            rate: 7.0,
            max: 70,
            duration: 5.0,
            prewarm: true,
            life: [10.0, 10.0],
            speed: [0.0, 0.0],
            size: [0.3, 1.0],
            roll: [0.0, 0.0],
            color: [0.0, 0.5, 1.0, 1.0],
            alpha_keys: vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]],
            color_keys: Vec::new(),
            tint: [1.0; 4],
            alpha_mul: 1.0,
            tex: "t.tex".to_string(),
            quad: [2.0, 16.0],
            align: "local".to_string(),
            rot: [0.0, 0.0, 0.0, 1.0],
            boost: [1.0, 0.1],
            velocity: Some([[0.0, 1.0, 0.0], [0.0, -1.0, 0.0]]),
            velocity_world: false,
            tiles: Some([1, 4]),
            frame: [0.0, 0.9999],
            driver: PackParticleDriver::Light { id: 1, intensity: 1.0, min_alpha: 0.0, set_color_only: false },
            max_size: 0.0,
            size_curve: None,
            size_curve_y: None,
            emit_event: None,
            dissolve: None,
            height_fog: None,
            emitter: None,
        }
    }

    // Deterministic random numbers in [0, 1).
    fn rng(seed: u32) -> impl FnMut() -> f32 {
        let mut x = seed.max(1);
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as f32 / (1u32 << 24) as f32
        }
    }

    fn system(param: PackTexParticles) -> TexParticleSystem {
        let rot = param.rot;
        TexParticleSystem {
            param,
            models: Box::from([]),
            particles: Vec::new(),
            visible_len: 0,
            emit_acc: 0.0,
            start_color: [1.0; 4],
            rot: Quaternion::new(rot[3], rot[0], rot[1], rot[2]),
            size_x: Box::from([]),
            size_y: Box::from([]),
            emitting: true,
            fog: None,
            emitters: Vec::new(),
            emitter_acc: 0.0,
            time: 0.0,
        }
    }

    #[test]
    fn sheet_frames() {
        // Whole sheet with 1 x 4 tiles: value 0..1 -> frames 0..3, frame 0 is the top row.
        assert_eq!(sheet_frame(0.0, [1, 4]), 0);
        assert_eq!(sheet_frame(0.26, [1, 4]), 1);
        assert_eq!(sheet_frame(0.9999, [1, 4]), 3);
        assert_eq!(sheet_frame(1.0, [1, 4]), 3);
        assert_eq!(frame_st(0, [1, 4], [1.0, 0.25]), [1.0, 0.25, 0.0, 0.75]);
        assert_eq!(frame_st(3, [1, 4], [1.0, 0.25]), [1.0, 0.25, 0.0, 0.0]);
        assert_eq!(frame_st(3, [2, 2], [0.5, 0.5]), [0.5, 0.5, 0.5, 0.0]);
    }

    #[test]
    fn billboard_faces_eye() {
        let pos = Vector3::new(3.0, 10.0, 2.0);
        let eye = Vector3::new(0.0, 0.0, 1.7);
        for roll in [0.0f32, 0.7, 2.5] {
            let q = billboard_rot(&pos, &eye, roll);
            let normal = q * Vector3::new(0.0, 1.0, 0.0);
            let to_eye = (eye - pos).normalize();
            assert!(normal.dot(to_eye).abs() > 0.9999, "the quad faces the eye");
            let x = q * Vector3::new(1.0, 0.0, 0.0);
            assert!(x.dot(to_eye).abs() < 1e-4, "the quad lies across the view direction");
        }
        // Roll turns the quad around its normal.
        let a = billboard_rot(&pos, &eye, 0.0) * Vector3::new(1.0, 0.0, 0.0);
        let b = billboard_rot(&pos, &eye, std::f32::consts::FRAC_PI_2) * Vector3::new(1.0, 0.0, 0.0);
        assert!(a.dot(b).abs() < 1e-4);
    }

    #[test]
    fn shapes_in_bounds() {
        let mut random = rng(7);
        for shape in ["rect", "box"] {
            let s = system(param(shape));
            for _ in 0..500 {
                let p = s.emit(&mut random);
                assert!((p.pos.x - 1.0).abs() <= 7.0 + 1e-4 && (p.pos.y - 2.0).abs() <= 40.0 + 1e-4);
                if shape == "rect" {
                    assert!((p.pos.z - 3.0).abs() < 1e-5, "the rectangle is flat");
                } else {
                    assert!((p.pos.z - 3.0).abs() <= 0.5 + 1e-4);
                }
                // Velocity over the lifetime: local y (-1..1) -> world z.
                assert!(p.vel.x.abs() < 1e-6 && p.vel.y.abs() < 1e-6 && p.vel.z.abs() <= 1.0 + 1e-6);
                assert!(p.size >= 0.3 - 1e-6 && p.size <= 1.0 + 1e-6 && p.frame < 4);
            }
        }

        let mut sphere = param("hemisphere");
        sphere.matrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        sphere.thickness = 0.0; // Surface
        let s = system(sphere);
        for _ in 0..500 {
            let p = s.emit(&mut random);
            assert!((p.pos.magnitude() - 2.0).abs() < 1e-3 && p.pos.z >= -1e-6);
        }
    }

    #[test]
    fn emission_and_prewarm() {
        // Prewarm: one loop (5 s) at 7 particles per second, the particles live 10 s.
        let mut s = system(param("rect"));
        s.models = (0..70).map(|_| Rc::new(NullModel) as Rc<dyn TexParticleDyn>).collect();
        let mut random = rng(3);
        s.reset(&mut random);
        assert!((34..=35).contains(&s.particles.len()), "{} particles", s.particles.len());
        let oldest = s.particles.iter().map(|p| p.age).fold(0.0, f32::max);
        assert!((oldest - 5.0).abs() < 0.2);

        // The maximum count is not exceeded (Unity).
        for _ in 0..600 {
            s.simulate(1.0 / 30.0, &mut random);
        }
        assert!(s.particles.len() <= 70);
        // 10 s lifetime at 7 per second: about 70 alive.
        assert!(s.particles.len() >= 68, "{} particles", s.particles.len());
    }

    struct NullModel;

    impl TexParticleDyn for NullModel {
        fn set_visible(&self, _visible: bool) {}
        fn set(&self, _color: [f32; 4], _boost: [f32; 2], _st: [f32; 4], _size: [f32; 2], _rot: &Quaternion<f32>, _pos: &Vector3<f32>) {}
    }

    // RuntimeLightWithIds.ProcessNewColorData, mix 0 (max): alpha sqrt(a * intensity), rgb times it,
    // the result scaled down to the max intensity by its grayscale.
    #[test]
    fn mixed_light_colors() {
        let red = ([1.0, 0.0, 0.0, 0.25], 1.0);
        let blue = ([0.0, 0.0, 1.0, 1.0], 0.64);
        let c = mix_light_colors(&[red, blue], 0, true, 1.0, 1.0);
        assert!((c[0] - 0.5).abs() < 1e-5 && c[1].abs() < 1e-6 && (c[2] - 0.8).abs() < 1e-5 && (c[3] - 0.8).abs() < 1e-5);

        // Add: rgb summed, alpha stays 0; scaled down when brighter than the max intensity.
        let white = ([1.0, 1.0, 1.0, 1.0], 1.0);
        let c = mix_light_colors(&[white, white], 1, true, 1.0, 1.0);
        let gray = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        assert!((gray - 1.0).abs() < 1e-5 && c[3] == 0.0);

        // Without multiplyColorByAlpha: alpha times the intensity, at most the max intensity.
        let c = mix_light_colors(&[([0.2, 0.4, 0.6, 0.9], 1.0)], 1, false, 2.0, 1.0);
        assert!((c[0] - 0.2).abs() < 1e-6 && c[3] == 0.0);
        let c = mix_light_colors(&[([0.2, 0.4, 0.6, 0.81], 1.0)], 0, false, 2.0, 1.0);
        assert!((c[3] - 1.0).abs() < 1e-6 && (c[2] - 0.6).abs() < 1e-6);
    }

    // DISSOLVE: Billie's rain (axis world y, offset 9.15, width 0.4) fades out near the player.
    #[test]
    fn dissolve_along_axis() {
        let d = [0.0, 1.0, 0.0, 9.15, 0.4, 1.0];
        assert_eq!(dissolve_alpha(&d, &Vector3::new(0.0, 5.0, 0.0)), 0.0);
        assert!((dissolve_alpha(&d, &Vector3::new(3.0, 9.15, 1.0)) - 0.5).abs() < 1e-6);
        assert_eq!(dissolve_alpha(&d, &Vector3::new(0.0, 20.0, 0.0)), 1.0);
        let inv = [0.0, 1.0, 0.0, 9.15, 0.4, -1.0];
        assert_eq!(dissolve_alpha(&inv, &Vector3::new(0.0, 20.0, 0.0)), 0.0);
    }

    // HEIGHT_FOG (_FOGTYPE_ALPHA): invisible below the height fog, faded by the squared distance.
    #[test]
    fn height_fog() {
        let fog = PackFog { attenuation: 0.01, offset: 0.0, height_start: 0.0, height_height: 2.0 };
        let h = [0.0, 1.0, 1.0, 0.0];
        let eye = Vector3::new(0.0, 0.0, 0.0);
        assert_eq!(height_fog_alpha(&h, &fog, &Vector3::new(0.0, 0.0, 1.0), &eye), 0.0);
        let near = height_fog_alpha(&h, &fog, &Vector3::new(0.0, 0.0, 10.0), &eye);
        let far = height_fog_alpha(&h, &fog, &Vector3::new(0.0, 100.0, 10.0), &eye);
        assert!((near - 1.0 / (100.0 * 0.01 + 1.0)).abs() < 1e-5);
        assert!(far < near && far > 0.0);
    }

    // Horizontal billboards lie flat (normal up), view plane billboards use the head's rotation.
    #[test]
    fn billboard_alignments() {
        let r = horizontal_rot(0.0);
        let normal = r * Vector3::new(0.0, -1.0, 0.0);
        assert!(normal.x.abs() < 1e-5 && normal.y.abs() < 1e-5 && (normal.z.abs() - 1.0).abs() < 1e-5);
        let z = r * Vector3::new(0.0, 0.0, 1.0);
        assert!((z.y - 1.0).abs() < 1e-5);

        let head = Quaternion::from_angle_z(Rad(0.5));
        let v = view_plane_rot(&head, 0.0);
        let n = v * Vector3::new(0.0, -1.0, 0.0);
        let back = head * Vector3::new(0.0, -1.0, 0.0);
        assert!((n - back).magnitude() < 1e-5);
    }

    // Size over the lifetime and the continuous emission event.
    #[test]
    fn size_curve_and_emitting() {
        let keys = curve_keys(&Some(vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 0.0]]));
        assert_eq!(eval_size(&keys, 0.0), 0.0);
        assert_eq!(eval_size(&keys, 1.0), 1.0);
        assert_eq!(eval_size(&[], 0.3), 1.0);

        let mut p = param("box");
        p.prewarm = false;
        let mut s = system(p);
        s.models = (0..70).map(|_| Rc::new(NullModel) as Rc<dyn TexParticleDyn>).collect();
        let mut r = rng(3);
        s.set_emitting(false);
        s.simulate(1.0, &mut r);
        assert!(s.particles.is_empty());
        s.set_emitting(true);
        s.simulate(1.0, &mut r);
        assert_eq!(s.particles.len(), 7);
    }

    // Sub emitter: the particles are emitted at the moving emitters (BTS stars).
    #[test]
    fn sub_emitters() {
        let mut p = param("sphere");
        p.prewarm = false;
        p.rate = 4.0;
        p.velocity = None;
        p.matrix = [0.1, 0.0, 0.0, 100.0, 0.0, 0.1, 0.0, 100.0, 0.0, 0.0, 0.1, 100.0];
        p.emitter = Some(PackEmitter {
            shape: "sphere".to_string(),
            matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 5.0],
            radius: 1.0,
            thickness: 1.0,
            rate: 1.0,
            max: 2,
            duration: 5.0,
            prewarm: false,
            life: [50.0, 50.0],
            speed: [0.0, 0.0],
            noise: None,
        });
        let mut s = system(p);
        s.models = (0..200).map(|_| Rc::new(NullModel) as Rc<dyn TexParticleDyn>).collect();
        let mut r = rng(7);
        for _ in 0..300 {
            s.simulate(1.0 / 30.0, &mut r);
        }
        // At most 2 emitters (max), each emits 4 per second.
        assert_eq!(s.emitters.len(), 2);
        assert!(s.particles.len() >= 50 && s.particles.len() <= 72, "{}", s.particles.len());
        // Around the emitters (the shape is scaled to a radius of 0.2), not at the system's
        // position (100, 100, 100).
        for particle in s.particles.iter() {
            let near = s.emitters.iter().any(|e| (particle.pos - e.pos).magnitude() < 0.25);
            assert!(near && particle.pos.x < 50.0);
        }

        // With noise the emitters move.
        let before: Vec<Vector3<f32>> = s.emitters.iter().map(|e| e.pos).collect();
        if let Some(e) = s.param.emitter.as_mut() {
            e.noise = Some([1.0, 1.0, 0.1, 0.0]);
        }
        for emitter in s.emitters.iter_mut() {
            emitter.noise = 1.0;
        }
        for _ in 0..30 {
            s.simulate(1.0 / 30.0, &mut r);
        }
        assert!(s.emitters.iter().zip(before.iter()).any(|(e, b)| (e.pos - *b).magnitude() > 1e-3));
    }
}
