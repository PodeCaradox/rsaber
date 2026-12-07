// Debris of the bomb explosion like in Beat Saber (BombExplosionEffect HD, _debrisPS): pieces of
// the bomb (mesh BombDebris, imported) fly forward and upwards in a wide cone, fall, tumble and
// shrink.

use std::rc::Rc;

use cgmath::{Deg, Quaternion, Rotation3, Vector3};

use crate::render::model::{BombDebris, BombDebrisParam, BsModels, ModelRegistry};

type V3 = Vector3<f32>;

const DEBRIS_COUNT: usize = 40; // Per explosion
const DEBRIS_MAX: usize = 80; // Two explosions at a time
const DEBRIS_CONE_ANGLE: f32 = 70.0; // [deg]
const DEBRIS_CONE_RADIUS: f32 = 0.02; // [m]
const DEBRIS_CONE_TILT: f32 = 30.0; // [deg], the axis points forward, tilted upwards
const DEBRIS_SPEED: (f32, f32) = (6.0, 12.0); // [m/s]
const DEBRIS_LIFETIME: (f32, f32) = (1.0, 2.0); // [s]
const DEBRIS_SIZE: (f32, f32) = (0.3, 1.0); // Scale of the mesh, shrinks to 0 over the lifetime
const DEBRIS_SPIN: (f32, f32) = (90.0, 180.0); // [deg/s], about x
const GRAVITY: f32 = 9.81; // [m/s^2]

#[derive(Clone, Copy)]
struct Piece {
    pos: V3,
    vel: V3,
    age: f32,
    lifetime: f32,
    size: f32,
    spin: f32,
}

pub struct BombFx {
    debris: Box<[Rc<BombDebris>]>,
    pieces: [Option<Piece>; DEBRIS_MAX],
    next: usize,
    random: u32,
}

impl BombFx {
    // None, if the imported models don't have the debris.
    pub fn new(model_reg: &mut ModelRegistry, models: &Rc<BsModels>) -> Option<Self> {
        BombDebrisParam::new(models).is_some().then(|| {
            let debris = Box::from_iter((0..DEBRIS_MAX).map(|_| {
                let piece = model_reg.create(BombDebrisParam::new(models).expect("Bomb debris is missing"));
                piece.set_visible(false);
                piece
            }));

            Self {
                debris,
                pieces: [None; DEBRIS_MAX],
                next: 0,
                random: 0x1B87_3593,
            }
        })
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

    pub fn spawn(&mut self, point: &V3) {
        // Cone: the direction spreads with the distance from the center of the base.

        let tilt = DEBRIS_CONE_TILT.to_radians();
        let axis = V3::new(0.0, tilt.cos(), tilt.sin());
        let u = V3::unit_x();
        let w = axis.cross(u);

        for _ in 0..DEBRIS_COUNT {
            let r = self.rand().sqrt();
            let phi = self.rand() * std::f32::consts::TAU;
            let radial = u * phi.cos() + w * phi.sin();
            let angle = (DEBRIS_CONE_ANGLE * r).to_radians();
            let dir = axis * angle.cos() + radial * angle.sin();

            let speed = self.rand_range(DEBRIS_SPEED);
            let piece = Piece {
                pos: point + radial * (DEBRIS_CONE_RADIUS * r),
                vel: dir * speed,
                age: 0.0,
                lifetime: self.rand_range(DEBRIS_LIFETIME),
                size: self.rand_range(DEBRIS_SIZE),
                spin: self.rand_range(DEBRIS_SPIN),
            };

            // Use a free slot, otherwise replace the oldest piece (round robin).

            let index = (0..DEBRIS_MAX).map(|i| (self.next + i) % DEBRIS_MAX).find(|&i| self.pieces[i].is_none()).unwrap_or(self.next);
            self.pieces[index] = Some(piece);
            self.next = (index + 1) % DEBRIS_MAX;
        }
    }

    pub fn update(&mut self, dt: f32) {
        for (slot, debris) in self.pieces.iter_mut().zip(self.debris.iter()) {
            let Some(piece) = slot else {
                continue;
            };

            piece.age += dt;

            if piece.age >= piece.lifetime {
                *slot = None;
                debris.set_visible(false);
                continue;
            }

            piece.vel.z -= GRAVITY * dt;
            piece.pos += piece.vel * dt;

            let t = piece.age / piece.lifetime;
            let rot = Quaternion::from_angle_x(Deg(piece.spin * piece.age));

            debris.set_transform(piece.size * (1.0 - t), &rot, &piece.pos);
            debris.set_visible(true);
        }
    }
}
