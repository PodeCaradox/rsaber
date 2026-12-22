// The flickering E of Beat Saber's menu logo (DefaultMenuEnvironment/Logo/EFlickering,
// FlickeringNeonSign): the timing and the sparks.
//
// FlickeringCoroutine: wait Random.Range(_minOnDelay, _maxOnDelay), SetOn(false), wait
// Random.Range(_minOffDelay, _maxOffDelay), SetOn(true), repeat. SetOn(true) lets every particle
// system of _particleSystems emit Random.Range(2, 8) particles (2..7).
//
// The sparks (SparksUp, SparksDown): emitted from the base of a cone (angle 75 degrees, radius
// 1 cm), the start values of the particle systems, gravity, alpha over the lifetime, drawn with
// Beat Saber's material Sparkle like the cut sparkles (stretched billboards, see p_particle.wgsl).

use std::rc::Rc;

use cgmath::{InnerSpace, Vector3};

use crate::environment::pack::{PackFlicker, PackSparks};
use crate::render::model::{Billboard, BillboardParam, ModelRegistry, PARTICLE_MODE_SPARKLE};

type V3 = Vector3<f32>;

const MAX_SPARKS: usize = 64;

struct Spark {
    system: usize,
    pos: V3,
    vel: V3,
    age: f32,
    lifetime: f32,
}

pub(crate) struct LogoFx {
    systems: Box<[PackSparks]>,
    emit: [u32; 2],
    on_delay: [f32; 2],
    off_delay: [f32; 2],
    on: bool,
    remaining: f32, // [s] until the next change
    sparks: Vec<Option<Spark>>,
    models: Box<[Rc<Billboard>]>,
    next: usize,
    random: u32,
}

impl LogoFx {
    pub(crate) fn new(model_reg: &mut ModelRegistry, flicker: &PackFlicker) -> Self {
        let models = Box::from_iter((0..MAX_SPARKS).map(|_| {
            let model = model_reg.create(BillboardParam::new());
            model.set_visible(false);
            model
        }));

        let mut fx = Self {
            systems: flicker.sparks.clone().into_boxed_slice(),
            emit: flicker.emit,
            on_delay: flicker.on_delay,
            off_delay: flicker.off_delay,
            on: true,
            remaining: 0.0,
            sparks: (0..MAX_SPARKS).map(|_| None).collect(),
            models,
            next: 0,
            random: 0x2545_F491,
        };
        fx.remaining = fx.rand_range(fx.on_delay); // The coroutine starts with the on delay.
        fx
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;
        (x >> 8) as f32 / (1 << 24) as f32
    }

    fn rand_range(&mut self, [min, max]: [f32; 2]) -> f32 {
        min + (max - min) * self.rand()
    }

    // Advances the flicker and the sparks, returns the new state of the E if it changed.
    pub(crate) fn update(&mut self, dt: f32) -> Option<bool> {
        let mut changed = None;

        self.remaining -= dt;
        if self.remaining <= 0.0 {
            self.on = !self.on;
            self.remaining = if self.on { self.rand_range(self.on_delay) } else { self.rand_range(self.off_delay) };
            if self.on {
                self.emit_sparks();
            }
            changed = Some(self.on);
        }

        for (slot, model) in self.sparks.iter_mut().zip(self.models.iter()) {
            let Some(spark) = slot else {
                continue;
            };

            spark.age += dt;
            if spark.age >= spark.lifetime {
                *slot = None;
                model.set_visible(false);
                continue;
            }

            let system = &self.systems[spark.system];
            spark.vel.z -= system.gravity * dt; // rsaber: z up
            spark.pos += spark.vel * dt;

            let speed = spark.vel.magnitude();
            let dir = if speed > 1.0e-6 { spark.vel / speed } else { V3::unit_z() };
            let length = system.size * system.length_scale + speed * system.velocity_scale;
            let alpha = system.color[3] * alpha_over_lifetime(&system.alpha_keys, spark.age / spark.lifetime);
            let c = system.color;
            model.set_stretched(&(spark.pos - dir * length), &(dir * length), system.size, &[c[0], c[1], c[2], alpha], PARTICLE_MODE_SPARKLE);
            model.set_visible(true);
        }

        changed
    }

    fn emit_sparks(&mut self) {
        for system_index in 0..self.systems.len() {
            let count = self.emit[0] + ((self.rand() * (self.emit[1] - self.emit[0] + 1) as f32) as u32).min(self.emit[1] - self.emit[0]);
            for _ in 0..count {
                let (u, phi, speed_t, life_t) = (self.rand(), self.rand(), self.rand(), self.rand());
                let system = &self.systems[system_index];
                let (offset, dir) = cone_base(system, u, phi);
                let speed = system.speed[0] + (system.speed[1] - system.speed[0]) * speed_t;
                let lifetime = system.life[0] + (system.life[1] - system.life[0]) * life_t;
                let pos = V3::from(system.pos) + offset;
                self.spawn(Spark { system: system_index, pos, vel: dir * speed, age: 0.0, lifetime });
            }
        }
    }

    fn spawn(&mut self, spark: Spark) {
        let len = self.sparks.len();
        let index = (0..len).map(|i| (self.next + i) % len).find(|&i| self.sparks[i].is_none()).unwrap_or(self.next);
        self.sparks[index] = Some(spark);
        self.next = (index + 1) % len;
    }
}

// Unity's cone shape (emitted from the base): a random point of the base disk (u, phi: 0..1) and
// its direction, tilted from the axis toward the point by angle * r / radius.
fn cone_base(system: &PackSparks, u: f32, phi: f32) -> (V3, V3) {
    let axis = V3::from(system.dir).normalize();
    let helper = if axis.z.abs() < 0.9 { V3::unit_z() } else { V3::unit_x() };
    let side = axis.cross(helper).normalize();
    let up = side.cross(axis);

    let r_norm = u.sqrt();
    let a = phi * std::f32::consts::TAU;
    let radial = side * a.cos() + up * a.sin();
    let tilt = (system.angle * r_norm).to_radians();

    (radial * (system.radius * r_norm), (axis * tilt.cos() + radial * tilt.sin()).normalize())
}

// Alpha keys (time, alpha) of a gradient, linear in between.
fn alpha_over_lifetime(keys: &[[f32; 2]], t: f32) -> f32 {
    match keys {
        [] => 1.0,
        [first, ..] if t <= first[0] => first[1],
        _ => {
            for pair in keys.windows(2) {
                let ([t0, a0], [t1, a1]) = (pair[0], pair[1]);
                if t <= t1 {
                    let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
                    return a0 + (a1 - a0) * f;
                }
            }
            keys[keys.len() - 1][1]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system() -> PackSparks {
        PackSparks {
            pos: [0.0, 26.0, 19.0],
            dir: [-0.70711, 0.0, 0.70711],
            angle: 75.0,
            radius: 0.01,
            life: [0.2, 0.4],
            speed: [5.0, 10.0],
            size: 0.05,
            gravity: 9.81,
            color: [1.0, 0.031, 0.031, 1.0],
            alpha_keys: vec![[0.0, 1.0], [1.0, 0.0]],
            velocity_scale: 0.07,
            length_scale: 0.5,
        }
    }

    #[test]
    fn cone_directions() {
        let s = system();
        let axis = V3::from(s.dir).normalize();
        // Center of the base: along the axis.
        let (offset, dir) = cone_base(&s, 0.0, 0.3);
        assert!(offset.magnitude() < 1.0e-6);
        assert!((dir.dot(axis) - 1.0).abs() < 1.0e-5);
        // Edge of the base: tilted by the full angle, at the radius.
        let (offset, dir) = cone_base(&s, 1.0, 0.7);
        assert!((offset.magnitude() - 0.01).abs() < 1.0e-6);
        assert!((dir.dot(axis) - 75f32.to_radians().cos()).abs() < 1.0e-4);
        assert!(offset.dot(axis).abs() < 1.0e-6);
    }

    #[test]
    fn alpha_keys() {
        let keys = [[0.0, 1.0], [1.0, 0.0]];
        assert_eq!(alpha_over_lifetime(&keys, 0.0), 1.0);
        assert!((alpha_over_lifetime(&keys, 0.25) - 0.75).abs() < 1.0e-6);
        assert_eq!(alpha_over_lifetime(&keys, 1.0), 0.0);
        assert_eq!(alpha_over_lifetime(&[], 0.5), 1.0);
    }
}
