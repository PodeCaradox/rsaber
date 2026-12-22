use std::rc::Rc;

use cgmath::{InnerSpace, Matrix3, Quaternion, Vector3};

use crate::environment::pack::{PackParticleDriver, PackParticles, PackTexParticles};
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
pub struct TexParticleSystem {
    param: PackTexParticles,
    models: Box<[Rc<dyn TexParticleDyn>]>,
    particles: Vec<TexParticle>,
    visible_len: usize,
    emit_acc: f32,
    start_color: [f32; 4], // Current start color of all particles (linear rgb, alpha).
    rot: Quaternion<f32>,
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
        })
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

        if self.param.prewarm {
            let steps = (self.param.duration / PREWARM_STEP).ceil() as u32;
            for _ in 0..steps {
                self.simulate(PREWARM_STEP, random);
            }
        }
    }

    // random: [0, 1); eye: position of the eye (billboards face it).
    pub fn update(&mut self, dt: f32, random: &mut dyn FnMut() -> f32, eye: &Vector3<f32>) {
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
            let c = self.start_color;
            let color = [
                c[0] * rgb[0] * p.tint[0],
                c[1] * rgb[1] * p.tint[1],
                c[2] * rgb[2] * p.tint[2],
                c[3] * alpha * p.tint[3] * p.alpha_mul,
            ];

            let st = frame_st(particle.frame, tiles, frame_scale);
            let rot = if p.align == "view" { billboard_rot(&particle.pos, eye, particle.roll) } else { self.rot };
            let size = [p.quad[0] * particle.size, p.quad[1] * particle.size];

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

        self.emit_acc += self.param.rate.max(0.0) * dt;
        while self.emit_acc >= 1.0 {
            self.emit_acc -= 1.0;
            if self.particles.len() < self.models.len() {
                let particle = self.emit(random);
                self.particles.push(particle);
            }
        }
    }

    fn emit(&self, random: &mut dyn FnMut() -> f32) -> TexParticle {
        let p = &self.param;

        // Position and direction in the shape space.
        let (local, dir) = match p.shape.as_str() {
            "box" => (Vector3::new(random() - 0.5, random() - 0.5, random() - 0.5), Vector3::new(0.0, 0.0, 1.0)),
            "rect" => (Vector3::new(random() - 0.5, random() - 0.5, 0.0), Vector3::new(0.0, 0.0, 1.0)),
            shape => {
                let dir = random_dir(random);
                let inner = (1.0 - p.thickness.clamp(0.0, 1.0)).powi(3);
                let r = p.radius * (inner + (1.0 - inner) * random()).cbrt();
                let mut local = dir * r;
                if shape == "hemisphere" {
                    local.z = local.z.abs();
                }
                (local, local / r.max(1e-6))
            }
        };

        let m = &p.matrix;
        let mat = |v: Vector3<f32>| Vector3::new(m[0] * v.x + m[1] * v.y + m[2] * v.z, m[4] * v.x + m[5] * v.y + m[6] * v.z, m[8] * v.x + m[9] * v.y + m[10] * v.z);
        let pos = mat(local) + Vector3::new(m[3], m[7], m[11]);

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
}
