// Particles with a mesh, started by events (Beat Saber: ParticleSystemEmitEventEffect, the
// balloons of Lizzo). Each event starts a new particle system of the prefab: one burst from a cone
// with a random speed, size and rotation. In the game started systems are never given back to the
// pool (only in the editor), so an effect starts at most `max` systems in a song.
//
// Vectors and angles are Unity's (y up, left-handed) up to get_transform().

use cgmath::{Quaternion, Vector3, Zero};

use crate::animcurve::{self, Key};
use crate::environment::particles::noise_vec;

const UNITY_GRAVITY: f32 = 9.81; // [m/s2]

#[derive(Clone, Copy)]
pub struct Range(pub f32, pub f32);

impl Range {
    fn get(&self, random: &mut dyn FnMut() -> f32) -> f32 {
        self.0 + (self.1 - self.0) * random()
    }
}

pub struct MeshParticleNoise {
    pub strength: f32,
    pub frequency: f32,
    pub scroll: f32,
    pub octaves: u32,
    pub octave_mul: f32,
    pub octave_scale: f32,
    pub position: f32, // NoiseModule.positionAmount
    pub rotation: f32, // NoiseModule.rotationAmount [deg/s]
}

pub struct MeshParticleParam {
    pub max: u32, // Systems
    pub count: u32, // Particles of the burst
    pub life: f32, // [s]
    pub speed: Range,
    pub size: [Range; 3], // Per axis (start size), the same random value for all with uniform
    pub uniform: bool,
    pub start_rot: [Range; 3], // [rad]
    pub rot_speed: [Range; 3], // [rad/s]
    pub velocity: [Range; 3], // Over the lifetime [m/s], space of the system
    pub speed_mod: [Box<[Key]>; 2], // Random between two curves over the lifetime
    pub gravity: f32, // gravityModifier
    pub radius: f32, // Cone: base disc
    pub angle: f32, // [rad]
    pub shape_rot: Quaternion<f32>, // of the cone (its axis is z)
    pub noise_opt: Option<MeshParticleNoise>,
    pub system_rot: Quaternion<f32>,
    pub system_pos: Vector3<f32>,
}

#[derive(Clone, Copy)]
pub struct MeshParticle {
    age: f32,
    start_velocity: Vector3<f32>,
    velocity: Vector3<f32>, // Over the lifetime
    fall: Vector3<f32>, // Velocity by the gravity
    speed_mod: f32,
    rot_speed: Vector3<f32>,
    pos: Vector3<f32>,
    rot: Vector3<f32>, // [rad]
    size: Vector3<f32>,
}

pub struct MeshParticles {
    param: MeshParticleParam,
    systems: u32,
    particles: Vec<MeshParticle>,
}

impl MeshParticles {
    pub fn new(param: MeshParticleParam) -> Self {
        Self {
            param,
            systems: 0,
            particles: Vec::new(),
        }
    }

    pub fn get_max_particles(&self) -> usize {
        (self.param.max * self.param.count) as usize
    }

    pub fn reset(&mut self) {
        self.systems = 0;
        self.particles.clear();
    }

    // ParticleSystemEmitBehavior.HandleBeatmapEvent: any value of the event.
    pub fn emit(&mut self, random: &mut dyn FnMut() -> f32) {
        if self.systems >= self.param.max {
            return;
        }
        self.systems += 1;

        let param = &self.param;
        for _ in 0..param.count {
            let (pos, dir) = cone(param.radius, param.angle, random);
            let vec = |ranges: &[Range; 3], random: &mut dyn FnMut() -> f32| Vector3::new(ranges[0].get(random), ranges[1].get(random), ranges[2].get(random));
            let size = if param.uniform {
                let size = param.size[0].get(random);
                Vector3::new(size, size, size)
            } else {
                vec(&param.size, random)
            };

            self.particles.push(MeshParticle {
                age: 0.0,
                start_velocity: param.system_rot * (param.shape_rot * dir) * param.speed.get(random),
                velocity: param.system_rot * vec(&param.velocity, random),
                fall: Vector3::zero(),
                speed_mod: random(),
                rot_speed: vec(&param.rot_speed, random),
                pos: param.system_pos + param.system_rot * (param.shape_rot * pos),
                rot: vec(&param.start_rot, random),
                size,
            });
        }
    }

    pub fn update(&mut self, dt: f32) {
        let param = &self.param;
        self.particles.retain_mut(|particle| {
            particle.age += dt;
            if particle.age >= param.life {
                return false;
            }

            let t = particle.age / param.life;
            let (a, b) = (animcurve::eval(&param.speed_mod[0], t), animcurve::eval(&param.speed_mod[1], t));
            particle.fall.y -= UNITY_GRAVITY * param.gravity * dt;
            particle.pos += (particle.start_velocity + particle.velocity + particle.fall) * ((a + (b - a) * particle.speed_mod) * dt);
            particle.rot += particle.rot_speed * dt;

            // The noise of Unity isn't documented, see noise_vec().
            if let Some(noise) = &param.noise_opt {
                let mut sum = Vector3::zero();
                let (mut amplitude, mut total, mut frequency) = (1.0, 0.0, noise.frequency);
                for _ in 0..noise.octaves {
                    sum += noise_vec(particle.pos * frequency + Vector3::new(0.0, 0.0, particle.age * noise.scroll)) * amplitude;
                    total += amplitude;
                    amplitude *= noise.octave_mul;
                    frequency *= noise.octave_scale;
                }
                let value = sum * (noise.strength / total.max(1.0e-6));
                particle.pos += value * (noise.position * dt);
                particle.rot += value * (noise.rotation.to_radians() * dt);
            }

            true
        });
    }

    // Scale, rotation and position of the particles in rsaber's space (Unity's axes x, z, y).
    pub fn get_transforms(&self) -> impl Iterator<Item = (Vector3<f32>, Quaternion<f32>, Vector3<f32>)> + '_ {
        self.particles.iter().map(|particle| (
            Vector3::new(particle.size.x, particle.size.z, particle.size.y),
            to_rs_quat(&euler_quat(&particle.rot)),
            Vector3::new(particle.pos.x, particle.pos.z, particle.pos.y),
        ))
    }
}

// Unity's cone shape (emitted from the base): a point of the disc (axis z), the direction leans
// outwards by the angle at the edge.
fn cone(radius: f32, angle: f32, random: &mut dyn FnMut() -> f32) -> (Vector3<f32>, Vector3<f32>) {
    let phi = random() * std::f32::consts::TAU;
    let r = random().sqrt();
    let (x, y) = (r * phi.cos(), r * phi.sin());
    let dir = Vector3::new(x * angle.sin(), y * angle.sin(), angle.cos());
    let len = (dir.x * dir.x + dir.y * dir.y + dir.z * dir.z).sqrt();
    (Vector3::new(x * radius, y * radius, 0.0), dir / len)
}

// Quaternion.Euler: z, then x, then y.
pub fn euler_quat(rot: &Vector3<f32>) -> Quaternion<f32> {
    let half = |angle: f32| (angle * 0.5).sin_cos();
    let ((sx, cx), (sy, cy), (sz, cz)) = (half(rot.x), half(rot.y), half(rot.z));
    Quaternion::new(cy, 0.0, sy, 0.0) * Quaternion::new(cx, sx, 0.0, 0.0) * Quaternion::new(cz, 0.0, 0.0, sz)
}

// Rotation in Unity's axes -> rsaber's (y and z swapped, the handedness changes).
fn to_rs_quat(rot: &Quaternion<f32>) -> Quaternion<f32> {
    Quaternion::new(rot.s, -rot.v.x, -rot.v.z, -rot.v.y)
}

#[cfg(test)]
mod tests {
    use cgmath::{InnerSpace, One};

    use super::*;

    fn near(a: Vector3<f32>, b: Vector3<f32>) -> bool {
        (a - b).magnitude() < 1.0e-4
    }

    fn balloons() -> MeshParticles {
        let zero = Range(0.0, 0.0);
        let one = || Box::from([Key::new(0.0, 1.0, 0.0, 0.0), Key::new(1.0, 1.0, 0.0, 0.0)]);
        MeshParticles::new(MeshParticleParam {
            max: 4,
            count: 10,
            life: 90.0,
            speed: Range(1.0, 5.0),
            size: [Range(0.9, 1.3); 3],
            uniform: true,
            start_rot: [zero, zero, Range(-0.35, 0.35)],
            rot_speed: [Range(-0.035, 0.035); 3],
            velocity: [zero, Range(0.0, 1.0), zero],
            speed_mod: [one(), one()],
            gravity: -0.002,
            radius: 3.0,
            angle: 5.0f32.to_radians(),
            shape_rot: euler_quat(&Vector3::new(-std::f32::consts::FRAC_PI_2, 0.0, 0.0)),
            noise_opt: None,
            system_rot: Quaternion::one(),
            system_pos: Vector3::new(-14.0, -3.0, 24.0),
        })
    }

    fn rng() -> impl FnMut() -> f32 {
        let mut state = 7u32;
        move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / 16_777_216.0
        }
    }

    #[test]
    fn euler_order_and_axes() {
        // Unity: Euler(90, 0, 0) turns up (y) to forward (z), Euler(0, 90, 0) forward to right.
        let q = std::f32::consts::FRAC_PI_2;
        assert!(near(euler_quat(&Vector3::new(q, 0.0, 0.0)) * Vector3::unit_y(), Vector3::unit_z()));
        assert!(near(euler_quat(&Vector3::new(0.0, q, 0.0)) * Vector3::unit_z(), Vector3::unit_x()));
        // z first: right -> up -> (x) forward -> (y) right.
        assert!(near(euler_quat(&Vector3::new(q, q, q)) * Vector3::unit_x(), Vector3::unit_x()));

        // The same rotation in rsaber's axes.
        let rot = euler_quat(&Vector3::new(0.3, -1.1, 0.7));
        for v in [Vector3::new(1.0, 0.0, 0.0), Vector3::new(0.2, -3.0, 1.5)] {
            let unity = rot * v;
            let rs = to_rs_quat(&rot) * Vector3::new(v.x, v.z, v.y);
            assert!(near(rs, Vector3::new(unity.x, unity.z, unity.y)));
        }
    }

    #[test]
    fn at_most_four_systems() {
        let mut random = rng();
        let mut balloons = balloons();
        for _ in 0..6 {
            balloons.emit(&mut random);
        }
        assert_eq!(balloons.get_transforms().count(), balloons.get_max_particles());
        assert_eq!(balloons.get_max_particles(), 40);
        // Also after the particles are gone (the systems stay in use in the game).
        balloons.update(91.0);
        balloons.emit(&mut random);
        assert_eq!(balloons.get_transforms().count(), 0);
        balloons.reset();
        balloons.emit(&mut random);
        assert_eq!(balloons.get_transforms().count(), 10);
    }

    #[test]
    fn balloons_rise_from_the_disc() {
        let mut random = rng();
        let mut balloons = balloons();
        balloons.emit(&mut random);
        let start: Vec<_> = balloons.get_transforms().collect();
        for (scale, _, pos) in start.iter() {
            assert!((0.9..=1.3).contains(&scale.x) && scale.x == scale.y && scale.x == scale.z);
            assert!((pos.x + 14.0).hypot(pos.y - 24.0) <= 3.0 + 1.0e-4 && (pos.z + 3.0).abs() < 1.0e-4);
        }

        for _ in 0..100 {
            balloons.update(0.01);
        }
        for ((_, _, pos0), (_, _, pos)) in start.iter().zip(balloons.get_transforms()) {
            // Up with 1..5 m/s (nearly along the axis) + 0..1 m/s, a bit faster by the gravity.
            let rise = pos.z - pos0.z;
            assert!(rise > 0.99 && rise < 6.02);
            assert!((pos.x - pos0.x).hypot(pos.y - pos0.y) <= 5.0 * 5.0f32.to_radians().sin() + 1.0e-3);
        }
    }
}
