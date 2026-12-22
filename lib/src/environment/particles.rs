use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Vector3};

use crate::environment::pack::PackParticles;
use crate::render::model::{Billboard, BillboardParam, ModelRegistry};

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
