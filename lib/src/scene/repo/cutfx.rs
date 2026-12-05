// Cut effects like in Beat Saber (NoteCutParticlesEffect, BombExplosionEffect, SaberClashEffect):
// the parameters are taken from the particle systems of the original game, with fewer particles
// for the standalone Steam Frame.
//
// - Sparkles: fly in the cut plane, in an arc of 130 degrees in the direction of the swing.
// - Explosion: short streaks in all directions.
// - Core: one bright streak along the swing, moving with the speed of the saber.

use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Vector3};

use crate::render::model::{BsModels, Color, ModelRegistry, TubeLight, TubeLightParam};

use super::debrisfx::DebrisFx;

type V3 = Vector3<f32>;

const MAX_PARTICLES: usize = 320;

// Stretched particles: length = size * length scale + speed * velocity scale.
const VELOCITY_SCALE: f32 = 0.05;

// Sparkles (Beat Saber: 150 per cut).
const SPARKLE_COUNT: usize = 32;
const SPARKLE_SPEED: (f32, f32) = (5.0, 15.0); // [m/s]
const SPARKLE_SIZE: f32 = 0.015; // [m]
const SPARKLE_ARC: (f32, f32) = (40.0, 170.0); // [deg]
const SPARKLE_RADIUS: f32 = 0.5; // [m]
const SPARKLE_OFFSET: f32 = 0.2; // [m] (behind the cut point)
const SPARKLE_LIFETIME: (f32, f32) = (0.8, 1.2); // Multiplied by the time to the next note.

// Explosion (Beat Saber: 50 per cut).
const EXPLOSION_COUNT: usize = 12;
const EXPLOSION_SPEED: (f32, f32) = (8.0, 10.0); // [m/s]
const EXPLOSION_LIFETIME: (f32, f32) = (0.3, 0.6); // [s]
const EXPLOSION_RADIUS: f32 = 0.25; // [m]
const EXPLOSION_LENGTH_SCALE: f32 = 3.0;

// Core streak.
const CORE_LIFETIME: f32 = 0.4; // [s]
const CORE_WIDTH: f32 = 0.1; // [m]
const CORE_LENGTH: f32 = 1.6; // [m]
const CORE_OFFSET: f32 = 0.75; // [m] (behind the cut point)
const CORE_START_LENGTH: f32 = 0.473; // Relative length at the start.

// Bomb explosion.
const BOMB_COUNT: usize = 28;
const BOMB_SPEED: (f32, f32) = (2.0, 8.0); // [m/s]
const BOMB_LIFETIME: (f32, f32) = (0.3, 0.9); // [s]
const BOMB_COLOR: [f32; 3] = [0.9, 0.85, 0.8];

// Saber clash.
const CLASH_RATE: f32 = 70.0; // [particles/s]
const CLASH_SPEED: (f32, f32) = (1.0, 4.0); // [m/s]
const CLASH_LIFETIME: (f32, f32) = (0.1, 0.35); // [s]
const CLASH_COLOR: [f32; 3] = [1.0, 0.92, 0.75];
const CLASH_GLOW_RADIUS: f32 = 0.09; // [m]

// Saber in a wall.
const WALL_RATE: f32 = 60.0; // [particles/s]
const WALL_SPEED: (f32, f32) = (1.0, 3.0); // [m/s]
const WALL_LIFETIME: (f32, f32) = (0.15, 0.45); // [s]

// Beat Saber: the particle colors have an alpha of 0.5.
const GAIN: f32 = 0.5;

#[derive(Clone, Copy)]
enum Shape {
    Streak, // Stretched along the velocity, the head is at the position.
    Core, // Centered at the position, growing.
}

#[derive(Clone, Copy)]
struct Particle {
    shape: Shape,
    pos: V3,
    vel: V3,
    dir: V3,
    age: f32,
    lifetime: f32,
    width: f32,
    length: f32,
    color: [f32; 3],
}

pub struct CutFx {
    lights: Box<[Rc<TubeLight>]>,
    particles: Vec<Option<Particle>>,
    next: usize,
    random: u32,
    clash_glow: Rc<TubeLight>,
    clash_acc: f32,
    wall_acc: [f32; 2],
    debris_opt: Option<DebrisFx>, // With the imported note models.
}

impl CutFx {
    pub fn new(model_reg: &mut ModelRegistry, models_opt: Option<&Rc<BsModels>>) -> Self {
        let lights = Box::from_iter((0..MAX_PARTICLES).map(|_| {
            let light = model_reg.create(TubeLightParam::new());
            light.set_visible(false);
            light
        }));

        let clash_glow = model_reg.create(TubeLightParam::new());
        clash_glow.set_glow_param([0.25, 1.0, 0.8, 0.5]);
        clash_glow.set_visible(false);

        Self {
            lights,
            particles: vec![None; MAX_PARTICLES],
            next: 0,
            random: 0x9E37_79B9,
            clash_glow,
            clash_acc: 0.0,
            wall_acc: [0.0; 2],
            debris_opt: models_opt.and_then(|models| DebrisFx::new(model_reg, models)),
        }
    }

    // Debris of a cut note like in Beat Saber, false if not available (no imported models).
    #[expect(clippy::too_many_arguments)]
    pub fn spawn_note_debris(&mut self, cut_point: &V3, cut_normal: &V3, saber_speed: f32, saber_dir: &V3, note_pos: &V3, note_rot: &Quaternion<f32>, note_scale: f32, color: &Color, time_to_next: f32, move_vec: &V3) -> bool {
        let Some(debris) = &mut self.debris_opt else {
            return false;
        };

        debris.spawn(cut_point, cut_normal, saber_speed, saber_dir, note_pos, note_rot, note_scale, color, time_to_next, move_vec);
        true
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;

        (x >> 8) as f32 / (1 << 24) as f32
    }

    fn rand_range(&mut self, (min, max): (f32, f32)) -> f32 {
        min + (max - min) * self.rand()
    }

    fn rand_dir(&mut self) -> V3 {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();

        V3::new(r * a.cos(), r * a.sin(), z)
    }

    fn spawn(&mut self, particle: Particle) {
        // Use a free slot, otherwise replace the oldest particle (round robin).

        let len = self.particles.len();
        let index = (0..len).map(|i| (self.next + i) % len).find(|&i| self.particles[i].is_none()).unwrap_or(self.next);

        self.particles[index] = Some(particle);
        self.next = (index + 1) % len;
    }

    fn spawn_streak(&mut self, pos: V3, vel: V3, lifetime: f32, size: f32, length_scale: f32, color: [f32; 3]) {
        let speed = vel.magnitude();
        let dir = if speed > 1.0e-6 { vel / speed } else { V3::unit_z() };

        self.spawn(Particle {
            shape: Shape::Streak,
            pos,
            vel,
            dir,
            age: 0.0,
            lifetime,
            width: size,
            length: size * length_scale + speed * VELOCITY_SCALE,
            color,
        });
    }

    // Good cut of a note. lifetime_mul: time to the next note + 0.1 s, clamped to 0.5..2.
    pub fn spawn_note_cut(&mut self, point: &V3, normal: &V3, saber_dir: &V3, saber_speed: f32, color: &Color, lifetime_mul: f32) {
        let color = color.0;

        let up = if saber_dir.magnitude2() > 0.5 { *saber_dir } else { V3::unit_z() };
        let right = up.cross(*normal);
        let right = if right.magnitude2() > 1.0e-6 { right.normalize() } else { up.cross(V3::unit_y()).normalize() };

        // Sparkles.

        let origin = point - up * SPARKLE_OFFSET;

        for _ in 0..SPARKLE_COUNT {
            let angle = self.rand_range(SPARKLE_ARC).to_radians();
            let dir = right * angle.cos() + up * angle.sin();
            let dir = (dir + self.rand_dir() * 0.05).normalize();
            let pos = origin + dir * (SPARKLE_RADIUS * self.rand().sqrt());
            let speed = self.rand_range(SPARKLE_SPEED);
            let lifetime = self.rand_range(SPARKLE_LIFETIME) * lifetime_mul;

            self.spawn_streak(pos, dir * speed, lifetime, SPARKLE_SIZE, 1.0, color);
        }

        // Explosion.

        for _ in 0..EXPLOSION_COUNT {
            let dir = self.rand_dir();
            let pos = point + dir * (EXPLOSION_RADIUS * self.rand().cbrt());
            let speed = self.rand_range(EXPLOSION_SPEED);
            let lifetime = self.rand_range(EXPLOSION_LIFETIME);

            self.spawn_streak(pos, dir * speed, lifetime, SPARKLE_SIZE, EXPLOSION_LENGTH_SCALE, color);
        }

        // Core.

        self.spawn(Particle {
            shape: Shape::Core,
            pos: point - up * CORE_OFFSET,
            vel: up * saber_speed,
            dir: up,
            age: 0.0,
            lifetime: CORE_LIFETIME,
            width: CORE_WIDTH,
            length: CORE_LENGTH,
            color,
        });
    }

    pub fn spawn_bomb_explosion(&mut self, point: &V3) {
        for _ in 0..BOMB_COUNT {
            let dir = self.rand_dir();
            let speed = self.rand_range(BOMB_SPEED);
            let lifetime = self.rand_range(BOMB_LIFETIME);

            self.spawn_streak(point + dir * 0.1, dir * speed, lifetime, SPARKLE_SIZE * 1.5, 2.0, BOMB_COLOR);
        }
    }

    // Saber clash: sparkles and glow at the clash point (None: no clash).
    pub fn update_clash(&mut self, point_opt: Option<V3>, dt: f32) {
        let Some(point) = point_opt else {
            self.clash_glow.set_visible(false);
            self.clash_acc = 0.0;
            return;
        };

        let flicker = 0.8 + 0.4 * self.rand();
        self.clash_glow.set_color(&Color([CLASH_COLOR[0] * flicker, CLASH_COLOR[1] * flicker, CLASH_COLOR[2] * flicker]));
        self.clash_glow.set_transform(&V3::new(CLASH_GLOW_RADIUS, CLASH_GLOW_RADIUS, CLASH_GLOW_RADIUS * 2.0), &Quaternion::new(1.0, 0.0, 0.0, 0.0), &(point - V3::unit_z() * CLASH_GLOW_RADIUS));
        self.clash_glow.set_visible(true);

        self.clash_acc += dt * CLASH_RATE;

        while self.clash_acc >= 1.0 {
            self.clash_acc -= 1.0;

            let dir = self.rand_dir();
            let speed = self.rand_range(CLASH_SPEED);
            let lifetime = self.rand_range(CLASH_LIFETIME);

            self.spawn_streak(point, dir * speed, lifetime, SPARKLE_SIZE, 1.0, CLASH_COLOR);
        }
    }

    // Saber in a wall: sparkles in the color of the wall where the blade enters the wall.
    pub fn spawn_wall_sparkles(&mut self, saber: usize, point: &V3, color: &Color, dt: f32) {
        self.wall_acc[saber] += dt * WALL_RATE;

        while self.wall_acc[saber] >= 1.0 {
            self.wall_acc[saber] -= 1.0;

            let dir = self.rand_dir();
            let speed = self.rand_range(WALL_SPEED);
            let lifetime = self.rand_range(WALL_LIFETIME);
            let c = color.0;

            self.spawn_streak(*point, dir * speed, lifetime, SPARKLE_SIZE, 1.0, [c[0] * 1.5, c[1] * 1.5, c[2] * 1.5]);
        }
    }

    pub fn update(&mut self, dt: f32) {
        if let Some(debris) = &mut self.debris_opt {
            debris.update(dt);
        }

        for (slot, light) in self.particles.iter_mut().zip(self.lights.iter()) {
            let Some(particle) = slot else {
                continue;
            };

            particle.age += dt;

            if particle.age >= particle.lifetime {
                *slot = None;
                light.set_visible(false);
                continue;
            }

            particle.pos += particle.vel * dt;

            let t = particle.age / particle.lifetime;
            let fade = (1.0 - t) * GAIN;
            let c = particle.color;
            light.set_color(&Color([c[0] * fade, c[1] * fade, c[2] * fade]));

            let rot = Quaternion::from_arc(V3::unit_z(), particle.dir, None);

            match particle.shape {
                Shape::Streak => {
                    let tail = particle.pos - particle.dir * particle.length;

                    light.set_glow_param([0.35, 0.7, 0.6, 0.3]);
                    light.set_transform(&V3::new(particle.width, particle.width, particle.length), &rot, &tail);
                },
                Shape::Core => {
                    let length = particle.length * (CORE_START_LENGTH + (1.0 - CORE_START_LENGTH) * t);
                    let tail = particle.pos - particle.dir * (length * 0.5);

                    light.set_glow_param([0.25, 0.9, 0.5, 0.45]);
                    light.set_transform(&V3::new(particle.width, particle.width, length), &rot, &tail);
                },
            }

            light.set_visible(true);
        }
    }
}
