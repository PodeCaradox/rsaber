// Cut effects like in Beat Saber (NoteCutParticlesEffect, BombExplosionEffect, SaberClashEffect):
// the parameters are taken from the particle systems of the original game, with fewer particles
// for the standalone Steam Frame.
//
// - Sparkles: fly in the cut plane, in an arc of 130 degrees in the direction of the swing.
// - Explosion: short streaks in all directions.
// Both are drawn like Beat Saber's material Sparkle (see p_particle.wgsl, PARTICLE_MODE_SPARKLE):
// faint close to the eye (CLOSE_TO_CAMERA_DISAPPEAR), squared alpha, white boost.
// The core (ExplosionCore) and ExplosionPrePassBloom are inactive game objects in Beat Saber's
// prefabs (GameCore and the gameplay core prefabs), so they are not shown.
//
// Also the burn marks of the sabers on the floor (SaberBurnMarkArea, SaberBurnMarkSparkles), see
// BurnFx, with their sparkles.

use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Vector3};

use crate::render::burnmark::BurnMarkSharedRc;
use crate::render::model::{BURNMARK_MODE_BILLBOARD, BURNMARK_MODE_GLOW, BURNMARK_MODE_WALL_X, BURNMARK_MODE_WALL_Y, Billboard, BillboardParam, BsModels, Color, ModelRegistry, PARTICLE_MODE_SPARKLE, TubeLight, TubeLightParam};

use super::bombfx::BombFx;
use super::burnfx::{BurnFx, GlowEmitter, clash_color};
use super::debrisfx::DebrisFx;

type V3 = Vector3<f32>;

// Beat Saber: the particle systems of the sparkles and the explosion hold 500 particles each
// (maxNumParticles), plus the burn mark sparkles.
const MAX_PARTICLES: usize = 500 + 500 + 10 + BURN_SPARKLE_MAX + 2 * WALL_MAX;

// Stretched particles: length = size * length scale + speed * velocity scale.
const VELOCITY_SCALE: f32 = 0.05;

// Particles per cut (Beat Saber: NoteCutCoreEffectsSpawner.HandleNoteWasCut): notes and chain
// heads 150 sparkles and 50 explosion particles, chain links 50 and 20.
pub const CUT_COUNTS_NOTE: (usize, usize) = (150, 50);
pub const CUT_COUNTS_LINK: (usize, usize) = (50, 20);

// Sparkles.
const SPARKLE_SPEED: (f32, f32) = (5.0, 15.0); // [m/s]
const SPARKLE_SIZE: f32 = 0.015; // [m]
const SPARKLE_ARC: (f32, f32) = (40.0, 170.0); // [deg]
const SPARKLE_RADIUS: f32 = 0.5; // [m]
const SPARKLE_OFFSET: f32 = 0.2; // [m] (behind the cut point)
const SPARKLE_LIFETIME: (f32, f32) = (0.8, 1.2); // Multiplied by the time to the next note.

// Sparkles: noise module (strength 1, frequency 1, scroll speed 0.1).
const SPARKLE_NOISE_STRENGTH: f32 = 1.0; // [m/s]
const SPARKLE_NOISE_FREQUENCY: f32 = 1.0; // [1/m]
const SPARKLE_NOISE_SCROLL: f32 = 0.1; // [1/s]

// Explosion.
const EXPLOSION_SPEED: (f32, f32) = (8.0, 10.0); // [m/s]
const EXPLOSION_LIFETIME: (f32, f32) = (0.3, 0.6); // [s]
const EXPLOSION_RADIUS: f32 = 0.25; // [m]
const EXPLOSION_LENGTH_SCALE: f32 = 3.0;

// Bomb explosion (Beat Saber: BombExplosionEffect HD, _explosionPS with the material Sparkle):
// white streaks from a sphere around the bomb, moving outwards. The debris is in BombFx.
const BOMB_COUNT: usize = 70;
const BOMB_SPEED: (f32, f32) = (5.0, 7.0); // [m/s]
const BOMB_LIFETIME: (f32, f32) = (0.5, 0.7); // [s]
const BOMB_RADIUS: f32 = 0.5; // [m]
const BOMB_SIZE: f32 = 0.013; // [m]
const BOMB_LENGTH_SCALE: f32 = 0.5;
const BOMB_ALPHA_PEAK: f32 = 0.041; // Alpha over the lifetime: 0 -> 1 (at this time) -> 0
const BOMB_ALPHA_MULTIPLIER: f32 = 3.0; // Squared alpha (SQUARE_ALPHA)

// Saber clash (Beat Saber: SaberClashEffect, sparkles with the material SaberBurnMarkSparkle and
// the glow SaberClashBurn, see GlowEmitter): in the mixed effects colors of both sabers.
const CLASH_RATE: f32 = 150.0; // [particles/s]
const CLASH_SPEED: (f32, f32) = (1.5, 3.0); // [m/s]
const CLASH_LIFETIME: (f32, f32) = (0.1, 0.3); // [s]
const CLASH_SIZE: (f32, f32) = (0.007, 0.008); // [m]
const CLASH_RADIUS: f32 = 0.01; // [m] (sphere, moving outwards)
const CLASH_VELOCITY_SCALE: f32 = 0.06;
const CLASH_GRAVITY: f32 = 9.81; // [m/s^2]

// Saber in a wall (Beat Saber: ObstacleSaberSparkleEffect, particle system SparklePS with the
// material SaberBurnMarkSparkle, simulated in the world): 200 per second from the point where the
// blade enters the wall, in random directions of the hemisphere outside the wall face, falling
// (gravity modifier 0.5), speed limited to 1 m/s (dampen 0.5), stretched along the velocity
// (velocity scale 0.05), in the effect color of the walls. Plus the glow BurnPS (like the glows
// of the burn marks, see GlowEmitter) lying on the wall face, 1 mm in front of it.
const WALL_RATE: f32 = 200.0; // [particles/s]
const WALL_SPEED: (f32, f32) = (5.0, 10.0); // [m/s]
const WALL_LIFETIME: (f32, f32) = (0.2, 0.4); // [s]
const WALL_SIZE: (f32, f32) = (0.005, 0.015); // [m]
const WALL_VELOCITY_SCALE: f32 = 0.05;
const WALL_GRAVITY: f32 = 0.5 * 9.81; // [m/s^2]
const WALL_LIMIT: (f32, f32) = (1.0, 0.5); // Speed limit [m/s], dampen
const WALL_MAX: usize = 150; // maxNumParticles (per saber)
const WALL_GLOW_OFFSET: f32 = 0.001; // [m]

// Sparkles of the burn marks (Beat Saber: SaberBurnMarkSparkles, its particle system with the
// material SaberBurnMarkSparkle): emitted every 5 cm along the path on the floor, in random
// directions, stretched along the velocity, with gravity.
const BURN_SPARKLE_STEP: f32 = 0.05; // [m]
const BURN_SPARKLE_MAX: usize = 100;
const BURN_SPARKLE_RADIUS: f32 = 0.01; // [m] (edge of a circle on the floor)
const BURN_SPARKLE_SPEED: (f32, f32) = (4.0, 8.0); // [m/s]
const BURN_SPARKLE_LIFETIME: (f32, f32) = (0.2, 0.4); // [s]
const BURN_SPARKLE_SIZE: (f32, f32) = (0.01, 0.02); // [m]
const BURN_SPARKLE_VELOCITY_SCALE: f32 = 0.06;
const BURN_SPARKLE_GRAVITY: f32 = 0.5 * 9.81; // [m/s^2]
const BURN_SPARKLE_ALPHA: f32 = 0.984; // Alpha over the lifetime: 0.984 -> 0 (squared)
const BURN_SPARKLE_LIMIT: (f32, f32) = (0.1, 0.3); // Speed limit [m/s], dampen

// Unity's Limit Velocity over Lifetime module: the part of the speed above the limit is reduced by
// the fraction "dampen"; frame rate independent (rsaber's assumption: per 1/30 s).
const LIMIT_DAMPEN_RATE: f32 = 30.0; // [1/s]

// Beat Saber: the start color of the cut particles is the note color (Color32, so clamped to
// 0..1, used as it is: the renderers don't convert it to linear) with an alpha of 0.5
// (NoteCutCoreEffectsSpawner.SpawnNoteCutEffect).
const CUT_ALPHA: f32 = 0.5;


#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Sparkle, // Cut sparkles: moves with noise, alpha 0 -> 1 (3 %) -> 0.
    Explosion, // Cut explosion: alpha 0 until 4.1 %, 1 at 6.8 %, then -> 0.
    WallSparkle, // Saber in a wall: falls, limited speed, alpha 0 until 8.8 %, 1 at 9.7 %, -> 0 (squared).
    Bomb, // Moves straight, fades in and out (squared alpha).
    BurnSparkle, // Falls, stretched along the velocity, fades out squared.
    ClashSparkle, // Like BurnSparkle.
}

impl Kind {
    // Falling particles: gravity [m/s^2], velocity scale of the length.
    fn falling(self) -> Option<(f32, f32)> {
        match self {
            Kind::BurnSparkle => Some((BURN_SPARKLE_GRAVITY, BURN_SPARKLE_VELOCITY_SCALE)),
            Kind::ClashSparkle => Some((CLASH_GRAVITY, CLASH_VELOCITY_SCALE)),
            Kind::WallSparkle => Some((WALL_GRAVITY, WALL_VELOCITY_SCALE)),
            Kind::Sparkle | Kind::Explosion | Kind::Bomb => None,
        }
    }

    // Limit Velocity over Lifetime module: speed limit [m/s], dampen.
    fn limit(self) -> Option<(f32, f32)> {
        match self {
            Kind::BurnSparkle => Some(BURN_SPARKLE_LIMIT),
            Kind::WallSparkle => Some(WALL_LIMIT),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Particle {
    kind: Kind,
    pos: V3,
    vel: V3,
    dir: V3,
    age: f32,
    lifetime: f32,
    width: f32,
    length: f32,
    color: [f32; 3],
    owner: usize, // Saber of a wall sparkle
}

pub struct CutFx {
    lights: Box<[Rc<TubeLight>]>,
    sparkles: Box<[Rc<Billboard>]>, // Cut sparkles and explosion (same slots as the lights)
    particles: Vec<Option<Particle>>,
    next: usize,
    random: u32,
    clash_glow: GlowEmitter,
    clash_color: [f32; 3],
    clash_acc: f32,
    wall_acc: [f32; 2],
    wall_glows: [GlowEmitter; 2],
    wall_glow_modes: [f32; 2], // Plane of the glow (BURNMARK_MODE_*), by the wall face
    wall_sparkles: [usize; 2], // Alive
    debris_opt: Option<DebrisFx>, // With the imported note models.
    bomb_opt: Option<BombFx>, // With the imported bomb debris.
    burn: BurnFx,
    burn_colors: [[f32; 3]; 2], // Beat Saber: ColorForSaberType
    burn_sparkles: usize, // Alive
    time: f32, // [s] for the noise
}

impl CutFx {
    pub fn new(model_reg: &mut ModelRegistry, models_opt: Option<&Rc<BsModels>>, burn_marks: &BurnMarkSharedRc, saber_colors: [&Color; 2]) -> Self {
        let lights = Box::from_iter((0..MAX_PARTICLES).map(|_| {
            let light = model_reg.create(TubeLightParam::new());
            light.set_visible(false);
            light
        }));

        let sparkles = Box::from_iter((0..MAX_PARTICLES).map(|_| {
            let sparkle = model_reg.create(BillboardParam::new());
            sparkle.set_visible(false);
            sparkle
        }));

        let burn = BurnFx::new(model_reg, burn_marks, saber_colors);
        let clash_glow = GlowEmitter::new(model_reg, burn_marks.get_view(), BURNMARK_MODE_BILLBOARD, 0x3C6E_F372);

        Self {
            lights,
            sparkles,
            particles: vec![None; MAX_PARTICLES],
            next: 0,
            random: 0x9E37_79B9,
            clash_glow,
            clash_color: clash_color(saber_colors[0], saber_colors[1]),
            clash_acc: 0.0,
            wall_acc: [0.0; 2],
            wall_glows: [0x1B87_3593, 0x6B43_A9B5].map(|seed| GlowEmitter::new(model_reg, burn_marks.get_view(), BURNMARK_MODE_GLOW, seed)),
            wall_glow_modes: [BURNMARK_MODE_GLOW; 2],
            wall_sparkles: [0; 2],
            debris_opt: models_opt.and_then(|models| DebrisFx::new(model_reg, models)),
            bomb_opt: models_opt.and_then(|models| BombFx::new(model_reg, models)),
            burn,
            burn_colors: saber_colors.map(|color| color.0.map(|c| c.clamp(0.0, 1.0))),
            burn_sparkles: 0,
            time: 0.0,
        }
    }

    // Debris of a cut note like in Beat Saber, false if not available (no imported models).
    #[expect(clippy::too_many_arguments)]
    pub fn spawn_note_debris(&mut self, cut_point: &V3, cut_normal: &V3, saber_speed: f32, saber_dir: &V3, note_pos: &V3, note_rot: &Quaternion<f32>, note_scale: f32, color: &Color, time_to_next: f32, move_vec: &V3, chain_head: bool) -> bool {
        let Some(debris) = &mut self.debris_opt else {
            return false;
        };

        debris.spawn(cut_point, cut_normal, saber_speed, saber_dir, note_pos, note_rot, note_scale, color, time_to_next, move_vec, chain_head);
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

        if let Some(old) = &self.particles[index] {
            match old.kind {
                Kind::BurnSparkle => self.burn_sparkles -= 1,
                Kind::WallSparkle => self.wall_sparkles[old.owner] -= 1,
                _ => (),
            }
        }

        if particle.kind == Kind::BurnSparkle {
            self.burn_sparkles += 1;
        }

        self.particles[index] = Some(particle);
        self.next = (index + 1) % len;
    }

    #[expect(clippy::too_many_arguments)]
    fn spawn_streak(&mut self, kind: Kind, pos: V3, vel: V3, lifetime: f32, size: f32, length_scale: f32, color: [f32; 3]) {
        let speed = vel.magnitude();
        let dir = if speed > 1.0e-6 { vel / speed } else { V3::unit_z() };

        self.spawn(Particle {
            kind,
            pos,
            vel,
            dir,
            age: 0.0,
            lifetime,
            width: size,
            length: size * length_scale + speed * VELOCITY_SCALE,
            color,
            owner: 0,
        });
    }

    // Good cut of a note. lifetime_mul: time to the next note + 0.1 s, clamped to 0.5..2.
    // counts: sparkles and explosion particles (CUT_COUNTS_NOTE, CUT_COUNTS_LINK).
    #[expect(clippy::too_many_arguments)]
    pub fn spawn_note_cut(&mut self, point: &V3, normal: &V3, saber_dir: &V3, saber_speed: f32, color: &Color, lifetime_mul: f32, (sparkle_count, explosion_count): (usize, usize)) {
        let color = color.0.map(|c| c.clamp(0.0, 1.0));

        let up = if saber_dir.magnitude2() > 0.5 { *saber_dir } else { V3::unit_z() };
        let right = up.cross(*normal);
        let right = if right.magnitude2() > 1.0e-6 { right.normalize() } else { up.cross(V3::unit_y()).normalize() };

        // Sparkles.

        let origin = point - up * SPARKLE_OFFSET;

        for _ in 0..sparkle_count {
            let angle = self.rand_range(SPARKLE_ARC).to_radians();
            let dir = right * angle.cos() + up * angle.sin();
            let dir = (dir + self.rand_dir() * 0.05).normalize();
            let pos = origin + dir * (SPARKLE_RADIUS * self.rand().sqrt());
            let speed = self.rand_range(SPARKLE_SPEED);
            let lifetime = self.rand_range(SPARKLE_LIFETIME) * lifetime_mul;

            self.spawn_streak(Kind::Sparkle, pos, dir * speed, lifetime, SPARKLE_SIZE, 1.0, color);
        }

        // Explosion.

        for _ in 0..explosion_count {
            let dir = self.rand_dir();
            let pos = point + dir * (EXPLOSION_RADIUS * self.rand().cbrt());
            let speed = self.rand_range(EXPLOSION_SPEED);
            let lifetime = self.rand_range(EXPLOSION_LIFETIME);

            self.spawn_streak(Kind::Explosion, pos, dir * speed, lifetime, SPARKLE_SIZE, EXPLOSION_LENGTH_SCALE, color);
        }
    }

    pub fn spawn_bomb_explosion(&mut self, point: &V3) {
        for _ in 0..BOMB_COUNT {
            let dir = self.rand_dir();
            let pos = point + dir * (BOMB_RADIUS * self.rand().cbrt());
            let speed = self.rand_range(BOMB_SPEED);
            let lifetime = self.rand_range(BOMB_LIFETIME);

            self.spawn(Particle {
                kind: Kind::Bomb,
                    pos,
                vel: dir * speed,
                dir,
                age: 0.0,
                lifetime,
                width: BOMB_SIZE,
                length: BOMB_SIZE * BOMB_LENGTH_SCALE + speed * VELOCITY_SCALE,
                color: [1.0; 3],
                owner: 0,
            });
        }

        if let Some(bomb) = &mut self.bomb_opt {
            bomb.spawn(point);
        }
    }

    // Saber clash: sparkles and glow at the clash point (None: no clash).
    pub fn update_clash(&mut self, point_opt: Option<V3>, dt: f32) {
        let Some(point) = point_opt else {
            self.clash_glow.stop();
            self.clash_acc = 0.0;
            return;
        };

        let color = self.clash_color;

        self.clash_glow.set_pos(&point);
        self.clash_glow.start();
        self.clash_glow.update(&color, dt);

        self.clash_acc += dt * CLASH_RATE;

        while self.clash_acc >= 1.0 {
            self.clash_acc -= 1.0;

            let dir = self.rand_dir();
            let pos = point + dir * (CLASH_RADIUS * self.rand().cbrt());
            let speed = self.rand_range(CLASH_SPEED);
            let lifetime = self.rand_range(CLASH_LIFETIME);
            let size = self.rand_range(CLASH_SIZE);

            self.spawn(Particle {
                kind: Kind::ClashSparkle,
                    pos,
                vel: dir * speed,
                dir,
                age: 0.0,
                lifetime,
                width: size,
                length: speed * CLASH_VELOCITY_SCALE,
                color,
                owner: 0,
            });
        }
    }

    // Saber in a wall (Beat Saber: ObstacleSaberSparkleEffectManager.Update, once per frame and
    // saber): hit_opt is the point where the blade enters the first wall it intersects and the
    // outer normal of that wall face (None: no wall; the emission stops, the glows are cleared,
    // the sparkles fly on). color: the effect color of the walls.
    pub fn update_wall(&mut self, saber: usize, hit_opt: Option<(V3, V3)>, color: &[f32; 3], dt: f32) {
        let Some((point, normal)) = hit_opt else {
            self.wall_glows[saber].stop();
            self.wall_acc[saber] = 0.0;
            return;
        };

        let mode = wall_glow_mode(&normal);
        if mode != self.wall_glow_modes[saber] {
            self.wall_glows[saber].stop();
            self.wall_glows[saber].set_mode(mode);
            self.wall_glow_modes[saber] = mode;
        }

        self.wall_glows[saber].set_pos(&(point + normal * WALL_GLOW_OFFSET));
        self.wall_glows[saber].start();
        self.wall_glows[saber].update(color, dt);

        self.wall_acc[saber] += dt * WALL_RATE;

        while self.wall_acc[saber] >= 1.0 {
            self.wall_acc[saber] -= 1.0;

            if self.wall_sparkles[saber] >= WALL_MAX {
                continue;
            }

            // Hemisphere around the normal.
            let mut dir = self.rand_dir();
            if dir.dot(normal) < 0.0 {
                dir -= normal * (2.0 * dir.dot(normal));
            }

            let speed = self.rand_range(WALL_SPEED);
            let lifetime = self.rand_range(WALL_LIFETIME);
            let size = self.rand_range(WALL_SIZE);

            self.wall_sparkles[saber] += 1;
            self.spawn(Particle {
                kind: Kind::WallSparkle,
                    pos: point,
                vel: dir * speed,
                dir,
                age: 0.0,
                lifetime,
                width: size,
                length: speed * WALL_VELOCITY_SCALE,
                color: *color,
                owner: saber,
            });
        }
    }

    // Pause: no saber in a wall.
    pub fn stop_wall(&mut self) {
        for saber in 0..2 {
            self.wall_glows[saber].stop();
            self.wall_acc[saber] = 0.0;
        }
    }

    // Burn marks of the sabers on the floor. blades: (bottom, top) of the sabers (None: not
    // shown).
    pub fn update_burn(&mut self, blades: &[Option<(V3, V3)>; 2], dt: f32) {
        let sparkle_segs = self.burn.update(blades, dt);

        for (saber, seg_opt) in sparkle_segs.into_iter().enumerate() {
            let Some((prev, cur)) = seg_opt else {
                continue;
            };

            // Beat Saber: one sparkle every 5 cm along the path, at least one per frame.

            let d = cur - prev;
            let count = (d.magnitude() / BURN_SPARKLE_STEP) as usize;
            let div = count.max(1) as f32;

            for i in 0..=count {
                if self.burn_sparkles >= BURN_SPARKLE_MAX {
                    break;
                }

                let pos = prev + d * (i as f32 / div);
                self.spawn_burn_sparkle(pos, saber);
            }
        }
    }

    // Pause: the sabers leave the floor.
    pub fn stop_burn(&mut self) {
        self.burn.stop();
    }

    fn spawn_burn_sparkle(&mut self, pos: V3, saber: usize) {
        let a = self.rand() * std::f32::consts::TAU;
        let pos = pos + V3::new(a.cos(), a.sin(), 0.0) * BURN_SPARKLE_RADIUS;
        let dir = self.rand_dir();
        let speed = self.rand_range(BURN_SPARKLE_SPEED);
        let lifetime = self.rand_range(BURN_SPARKLE_LIFETIME);
        let size = self.rand_range(BURN_SPARKLE_SIZE);
        let color = self.burn_colors[saber];

        self.spawn(Particle {
            kind: Kind::BurnSparkle,
            pos,
            vel: dir * speed,
            dir,
            age: 0.0,
            lifetime,
            width: size,
            length: speed * BURN_SPARKLE_VELOCITY_SCALE,
            color,
            owner: 0,
        });
    }

    pub fn update(&mut self, dt: f32) {
        self.time += dt;
        let noise_time = self.time * SPARKLE_NOISE_SCROLL;

        if let Some(debris) = &mut self.debris_opt {
            debris.update(dt);
        }

        if let Some(bomb) = &mut self.bomb_opt {
            bomb.update(dt);
        }

        for ((slot, light), sparkle) in self.particles.iter_mut().zip(self.lights.iter()).zip(self.sparkles.iter()) {
            let Some(particle) = slot else {
                continue;
            };

            particle.age += dt;

            if particle.age >= particle.lifetime {
                match particle.kind {
                    Kind::BurnSparkle => self.burn_sparkles -= 1,
                    Kind::WallSparkle => self.wall_sparkles[particle.owner] -= 1,
                    _ => (),
                }

                *slot = None;
                light.set_visible(false);
                sparkle.set_visible(false);
                continue;
            }

            if let Some((gravity, velocity_scale)) = particle.kind.falling() {
                particle.vel.z -= gravity * dt;

                if let Some((limit, dampen)) = particle.kind.limit() {
                    particle.vel = limit_velocity(particle.vel, limit, dampen, dt);
                }

                let speed = particle.vel.magnitude();
                if speed > 1.0e-6 {
                    particle.dir = particle.vel / speed;
                }

                particle.length = speed * velocity_scale;
            }

            particle.pos += particle.vel * dt;

            // Beat Saber: noise module of the sparkles (position amount 1), a smooth random
            // field added to the movement.
            if particle.kind == Kind::Sparkle {
                particle.pos += noise_vec(particle.pos * SPARKLE_NOISE_FREQUENCY, noise_time) * (SPARKLE_NOISE_STRENGTH * dt);
            }

            let t = particle.age / particle.lifetime;
            let tail = particle.pos - particle.dir * particle.length;

            if matches!(particle.kind, Kind::Sparkle | Kind::Explosion) {
                // Beat Saber's material Sparkle (stretched billboard), see p_particle.wgsl.
                let c = particle.color;
                let alpha = CUT_ALPHA * cut_alpha(particle.kind, t);
                sparkle.set_stretched(&tail, &(particle.dir * particle.length), particle.width, &[c[0], c[1], c[2], alpha], PARTICLE_MODE_SPARKLE);
                sparkle.set_visible(true);
                light.set_visible(false);
                continue;
            }

            sparkle.set_visible(false);

            let fade = match particle.kind {
                Kind::Sparkle | Kind::Explosion => unreachable!(),
                Kind::WallSparkle => {
                    let a = cut_alpha(Kind::WallSparkle, t);
                    a * a
                },
                Kind::Bomb => {
                    let alpha = if t < BOMB_ALPHA_PEAK { t / BOMB_ALPHA_PEAK } else { (1.0 - t) / (1.0 - BOMB_ALPHA_PEAK) };
                    let a = BOMB_ALPHA_MULTIPLIER * alpha;
                    a * a.min(1.0)
                },
                Kind::BurnSparkle => {
                    let a = BURN_SPARKLE_ALPHA * (1.0 - t);
                    a * a
                },
                Kind::ClashSparkle => (1.0 - t) * (1.0 - t),
            };
            let c = particle.color;
            light.set_color(&Color([c[0] * fade, c[1] * fade, c[2] * fade]));

            let rot = Quaternion::from_arc(V3::unit_z(), particle.dir, None);

            light.set_glow_param([0.35, 0.7, 0.6, 0.3]);
            light.set_transform(&V3::new(particle.width, particle.width, particle.length), &rot, &tail);

            light.set_visible(true);
        }
    }
}

// Alpha over the lifetime t (0..1) of the cut particles (Beat Saber: color gradients of the
// particle systems of NoteCutParticlesEffect).
fn cut_alpha(kind: Kind, t: f32) -> f32 {
    fn keys(t: f32, keys: &[(f32, f32)]) -> f32 {
        if t <= keys[0].0 {
            return keys[0].1;
        }

        for w in keys.windows(2) {
            let ((t0, a0), (t1, a1)) = (w[0], w[1]);
            if t <= t1 {
                return a0 + (a1 - a0) * (t - t0) / (t1 - t0);
            }
        }

        keys[keys.len() - 1].1
    }

    match kind {
        Kind::Sparkle => keys(t, &[(0.0, 0.0), (0.03, 1.0), (1.0, 0.0)]),
        Kind::Explosion => keys(t, &[(0.041, 0.0), (0.068, 1.0), (1.0, 0.0)]),
        // ObstacleSaberSparkleEffect SparklePS: color over lifetime.
        Kind::WallSparkle => keys(t, &[(0.088, 0.0), (0.097, 1.0), (1.0, 0.0)]),
        _ => 1.0 - t,
    }
}

// Unity's Limit Velocity over Lifetime: the speed above the limit is reduced by the fraction
// dampen (per 1/30 s, see LIMIT_DAMPEN_RATE).
fn limit_velocity(vel: V3, limit: f32, dampen: f32, dt: f32) -> V3 {
    let speed = vel.magnitude();
    if speed <= limit || speed < 1.0e-9 {
        return vel;
    }

    let keep = (1.0 - dampen).powf(dt * LIMIT_DAMPEN_RATE);
    vel * ((limit + (speed - limit) * keep) / speed)
}

// Plane of the glow of a saber in a wall by the outer normal of the face (the walls have the axes
// of the world, rotated walls: the nearest axis).
fn wall_glow_mode(normal: &V3) -> f32 {
    let a = normal.map(f32::abs);
    if a.z >= a.x && a.z >= a.y {
        BURNMARK_MODE_GLOW
    } else if a.x >= a.y {
        BURNMARK_MODE_WALL_X
    } else {
        BURNMARK_MODE_WALL_Y
    }
}

// Smooth noise in -1..1 (value noise with smoothstep interpolation).
fn hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8DA6_B343) ^ (y as u32).wrapping_mul(0xD816_3841) ^ (z as u32).wrapping_mul(0xCB1A_B31F) ^ seed;
    h ^= h >> 13;
    h = h.wrapping_mul(0x5BD1_E995);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 32767.5 - 1.0
}

fn value_noise(p: V3, seed: u32) -> f32 {
    let (fx, fy, fz) = (p.x.floor(), p.y.floor(), p.z.floor());
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    let s = |v: f32| v * v * (3.0 - 2.0 * v);
    let (u, v, w) = (s(p.x - fx), s(p.y - fy), s(p.z - fz));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;

    let c = |dx: i32, dy: i32, dz: i32| hash(ix + dx, iy + dy, iz + dz, seed);
    lerp(
        lerp(lerp(c(0, 0, 0), c(1, 0, 0), u), lerp(c(0, 1, 0), c(1, 1, 0), u), v),
        lerp(lerp(c(0, 0, 1), c(1, 0, 1), u), lerp(c(0, 1, 1), c(1, 1, 1), u), v),
        w,
    )
}

fn noise_vec(p: V3, time: f32) -> V3 {
    let p = p + V3::new(time, time, time);
    V3::new(value_noise(p, 0x1234_5678), value_noise(p, 0x9ABC_DEF0), value_noise(p, 0x0F1E_2D3C))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_alpha_curves() {
        assert_eq!(cut_alpha(Kind::Sparkle, 0.0), 0.0);
        assert!((cut_alpha(Kind::Sparkle, 0.03) - 1.0).abs() < 1.0e-6);
        assert!((cut_alpha(Kind::Sparkle, 0.515) - 0.5).abs() < 1.0e-3);
        assert_eq!(cut_alpha(Kind::Explosion, 0.02), 0.0);
        assert!((cut_alpha(Kind::Explosion, 0.068) - 1.0).abs() < 1.0e-6);
        assert_eq!(cut_alpha(Kind::WallSparkle, 0.05), 0.0);
        assert!((cut_alpha(Kind::WallSparkle, 0.097) - 1.0).abs() < 1.0e-6);
    }

    // Reference of p_particle.wgsl (PARTICLE_MODE_SPARKLE): contribution of a sparkle pixel.
    fn sparkle_rgb(color: [f32; 3], vertex_alpha: f32, tex_alpha: f32, depth: f32) -> [f32; 3] {
        let close = ((depth - 0.5) * 0.5).clamp(0.0, 1.0);
        let a0 = close * vertex_alpha * 3.0 * tex_alpha;
        let a = a0 * a0.clamp(0.0, 1.0);
        let boost = a * a * 1.5 - 0.1;
        color.map(|c| (c * a + boost).clamp(0.0, 1.0) * a.clamp(0.0, 1.0))
    }

    #[test]
    fn sparkle_shading() {
        let red = [0.784, 0.078, 0.078];
        let peak = CUT_ALPHA * cut_alpha(Kind::Sparkle, 0.03); // 0.5
        // Close to the eye (CLOSE_TO_CAMERA_DISAPPEAR): nothing within 0.5 m.
        assert_eq!(sparkle_rgb(red, peak, 0.827, 0.5), [0.0; 3]);
        // At 1 m only a faint glow, at 3 m (full) bright with the white boost.
        let near = sparkle_rgb(red, peak, 0.827, 1.0);
        let far = sparkle_rgb(red, peak, 0.827, 3.0);
        assert!(near[0] < 0.01, "{near:?}");
        assert!(far[0] > 0.9 && far[1] > 0.5, "{far:?}");
        // Fading out: the squared alpha drops faster than the gradient.
        let half = sparkle_rgb(red, CUT_ALPHA * cut_alpha(Kind::Sparkle, 0.515), 0.827, 3.0);
        assert!(half[0] < far[0] * 0.5, "{half:?}");
    }

    #[test]
    fn velocity_limit() {
        // Below the limit: unchanged.
        let v = V3::new(0.5, 0.0, 0.0);
        assert_eq!(limit_velocity(v, 1.0, 0.5, 0.01), v);

        // Above: the excess is halved per 1/30 s, the direction kept.
        let v = limit_velocity(V3::new(0.0, 3.0, 0.0), 1.0, 0.5, 1.0 / 30.0);
        assert!((v.y - 2.0).abs() < 1.0e-5 && v.x == 0.0);

        // Two half steps are one full step (frame rate independent).
        let h = limit_velocity(limit_velocity(V3::new(0.0, 3.0, 0.0), 1.0, 0.5, 1.0 / 60.0), 1.0, 0.5, 1.0 / 60.0);
        assert!((h.y - 2.0).abs() < 1.0e-4);
    }

    #[test]
    fn wall_glow_planes() {
        assert_eq!(wall_glow_mode(&V3::new(1.0, 0.0, 0.0)), BURNMARK_MODE_WALL_X);
        assert_eq!(wall_glow_mode(&V3::new(0.0, -1.0, 0.0)), BURNMARK_MODE_WALL_Y);
        assert_eq!(wall_glow_mode(&V3::new(0.0, 0.0, 1.0)), BURNMARK_MODE_GLOW);
    }

    #[test]
    fn noise_is_bounded_and_smooth() {
        for i in 0..100 {
            let p = V3::new(i as f32 * 0.37, i as f32 * 0.11, -(i as f32) * 0.23);
            let n = noise_vec(p, 0.0);
            assert!(n.x.abs() <= 1.0 && n.y.abs() <= 1.0 && n.z.abs() <= 1.0);
            let d = noise_vec(p + V3::new(0.001, 0.0, 0.0), 0.0) - n;
            assert!(d.x.abs() < 0.01 && d.y.abs() < 0.01 && d.z.abs() < 0.01);
        }
    }
}
