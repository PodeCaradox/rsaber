// Debris of cut notes like in Beat Saber (NoteDebrisSpawner, NoteDebris, NoteDebrisSimplePhysics):
// two pieces of the note body, cut along the saber plane, fly apart from the cut plane, with a
// part of the saber and note movement, rotate and fall. They dissolve over their lifetime (time
// to the next note of the same color).

use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Rad, Rotation, Rotation3, Vector3, Zero};

use crate::render::model::{BsModels, Color, ModelRegistry, NoteDebris, NoteDebrisParam};

type V3 = Vector3<f32>;

const PIECES: usize = 64;

// Beat Saber: NoteDebrisSpawner (HD).
const ROTATION: f32 = 4.0;
const CUT_DIR_MULTIPLIER: f32 = 0.12;
const FROM_CENTER_SPEED: f32 = 4.0; // [m/s]
const MOVE_SPEED_MULTIPLIER: f32 = 0.5;
const UP_DOWN_HEIGHT: f32 = 1.3; // [m] Debris of notes cut below falls down, above flies up.
const DIR_NOISE: f32 = 0.1;

// Beat Saber: NoteDebris (the centroid of the piece is computed with a sphere).
const MAX_CUT_POINT_CENTER_DISTANCE: f32 = 0.25; // [m]
const CENTROID_RADIUS: f32 = 0.39; // [m]
const CENTROID_CENTER_Z: f32 = 0.02; // [m]
const CENTROID_POINTS: usize = 48;

const G: f32 = 9.81; // [m/s2]

struct Piece {
    model: Rc<NoteDebris>,
    state_opt: Option<PieceState>,
}

struct PieceState {
    pos: V3, // Centroid of the piece (pivot).
    rot: Quaternion<f32>,
    centroid: V3, // In the note space [m].
    scale: V3,
    vel: V3, // [m/s]
    angular: V3, // [rad/s], in the world space (rotate).
    age: f32, // [s]
    lifetime: f32, // [s]
    first: bool, // Beat Saber doesn't move the piece in the first frame.
}

pub struct DebrisFx {
    pieces: Box<[Piece]>,
    next: usize,
    random: u32,
    centroid_points: Box<[V3]>,
    chain_head: bool, // The pieces being spawned are of a chain head.
}

// Rotation after dt. Beat Saber: only the first physics step rotates the piece by itself
// (NoteDebrisSimplePhysics, around its own axes), then NoteDebrisRigidbodyPhysics passes the same
// vector to the Rigidbody (no damping), which rotates around the axes of the world.
fn rotate(rot: &Quaternion<f32>, angular: &V3, dt: f32) -> Quaternion<f32> {
    let angle = angular.magnitude() * dt;
    if angle <= 1.0e-9 {
        return *rot;
    }

    Quaternion::from_axis_angle(angular.normalize(), Rad(angle)) * *rot
}

impl DebrisFx {
    // None, if the imported models don't have the note body.
    pub fn new(model_reg: &mut ModelRegistry, models: &Rc<BsModels>) -> Option<Self> {
        NoteDebrisParam::new(models)?;

        let pieces = Box::from_iter((0..PIECES).map(|_| {
            let model = model_reg.create(NoteDebrisParam::new(models).expect("Debris param"));
            model.set_visible(false);

            Piece {
                model,
                state_opt: None,
            }
        }));

        // Points on a sphere (Fibonacci lattice).

        let centroid_points = Box::from_iter((0..CENTROID_POINTS).map(|i| {
            let z = 1.0 - 2.0 * (i as f32 + 0.5) / CENTROID_POINTS as f32;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let a = i as f32 * 2.399_963; // Golden angle

            V3::new(r * a.cos(), r * a.sin(), z) * CENTROID_RADIUS + V3::new(0.0, 0.0, CENTROID_CENTER_Z)
        }));

        Some(Self {
            pieces,
            next: 0,
            random: 0x2545_F491,
            centroid_points,
            chain_head: false,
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

    fn on_unit_sphere(&mut self) -> V3 {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();

        V3::new(r * a.cos(), r * a.sin(), z)
    }

    fn inside_unit_sphere(&mut self) -> V3 {
        let r = self.rand().cbrt();
        self.on_unit_sphere() * r
    }

    // A note was cut: two pieces (Beat Saber: NoteDebrisSpawner.SpawnDebris). time_to_next: time
    // to the next note of the same color [s], move_vec: velocity of the note [m/s].
    #[expect(clippy::too_many_arguments)]
    pub fn spawn(&mut self, cut_point: &V3, cut_normal: &V3, saber_speed: f32, saber_dir: &V3, note_pos: &V3, note_rot: &Quaternion<f32>, note_scale: f32, color: &Color, time_to_next: f32, move_vec: &V3, chain_head: bool) {
        self.chain_head = chain_head;

        let move_speed = move_vec.magnitude();
        let lifetime = (time_to_next + 0.05).clamp(0.2, 2.0);

        let move_dir = if move_speed > 1.0e-6 { *move_vec / move_speed } else { V3::zero() };
        let projected = *saber_dir - move_dir * saber_dir.dot(move_dir);

        let mut v = projected * (saber_speed * CUT_DIR_MULTIPLIER) + *move_vec * MOVE_SPEED_MULTIPLIER;
        if cut_point.z < UP_DOWN_HEIGHT {
            v.z = v.z.min(0.0);
        } else if cut_point.z > UP_DOWN_HEIGHT {
            v.z = v.z.max(0.0);
        }

        let v0 = -(*cut_normal + self.on_unit_sphere() * DIR_NOISE) * FROM_CENTER_SPEED + v;
        let v1 = (*cut_normal + self.on_unit_sphere() * DIR_NOISE) * FROM_CENTER_SPEED + v;

        let offset0 = self.inside_unit_sphere();
        let offset1 = self.inside_unit_sphere();

        let torque = cut_normal.cross(projected) * (ROTATION / (time_to_next * 2.0).max(1.0));

        self.init_piece(color, note_pos, note_rot, note_scale, cut_point, &-*cut_normal, v0, -torque, lifetime, &offset0);
        self.init_piece(color, note_pos, note_rot, note_scale, cut_point, cut_normal, v1, torque, lifetime, &offset1);
    }

    // Beat Saber: NoteDebris.Init, the piece is in front of the plane (normal).
    #[expect(clippy::too_many_arguments)]
    fn init_piece(&mut self, color: &Color, note_pos: &V3, note_rot: &Quaternion<f32>, note_scale: f32, cut_point: &V3, normal: &V3, vel: V3, angular: V3, lifetime: f32, cutout_offset: &V3) {
        let inv_rot = note_rot.invert();

        // Cut plane in the note space, through the cut point (near the center).

        let mut point = inv_rot * (*cut_point - *note_pos);
        let dist2 = point.magnitude2();
        if dist2 > MAX_CUT_POINT_CENTER_DISTANCE * MAX_CUT_POINT_CENTER_DISTANCE {
            point *= MAX_CUT_POINT_CENTER_DISTANCE / dist2.sqrt();
        }

        let n = inv_rot * *normal;
        let w = -n.dot(point);

        // Centroid of the piece: the points behind the plane are moved onto the plane.

        let mut centroid = V3::zero();
        for p in self.centroid_points.iter() {
            let d = n.dot(*p) + w;
            centroid += if d < 0.0 { p - n * d } else { *p };
        }
        centroid /= self.centroid_points.len() as f32;

        let index = (0..PIECES).map(|i| (self.next + i) % PIECES).find(|&i| self.pieces[i].state_opt.is_none()).unwrap_or(self.next);
        self.next = (index + 1) % PIECES;

        let state = PieceState {
            pos: *note_pos + *note_rot * centroid,
            rot: *note_rot,
            centroid,
            scale: V3::new(note_scale, note_scale, note_scale),
            vel,
            angular,
            age: 0.0,
            lifetime,
            first: true,
        };

        let piece = &mut self.pieces[index];
        piece.model.init(color, &[n.x, n.y, n.z, w], &[cutout_offset.x, cutout_offset.y, cutout_offset.z]);
        piece.model.set_cutout(0.0);
        piece.model.set_transform(&state.scale, &state.rot, &(state.pos - state.rot * state.centroid));
        piece.model.set_head(self.chain_head);
        piece.model.set_visible(true);
        piece.state_opt = Some(state);
    }

    pub fn update(&mut self, dt: f32) {
        for piece in self.pieces.iter_mut() {
            let Some(state) = &mut piece.state_opt else {
                continue;
            };

            if state.age >= state.lifetime {
                piece.model.set_visible(false);
                piece.state_opt = None;
                continue;
            }

            // Beat Saber: the cutout curve is t^2.

            let t = state.age / state.lifetime;
            piece.model.set_cutout(t * t);
            state.age += dt;

            // Beat Saber: NoteDebrisSimplePhysics, NoteDebrisRigidbodyPhysics.

            if state.first {
                state.first = false;
            } else {
                state.pos += state.vel * dt;

                state.rot = rotate(&state.rot, &state.angular, dt);

                state.vel.z -= G * dt;
            }

            piece.model.set_transform(&state.scale, &state.rot, &(state.pos - state.rot * state.centroid));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rigidbody: the axis of the rotation is fixed in the world, whatever the rotation of the note is.
    #[test]
    fn rotation_in_world_space() {
        let note_rot = Quaternion::from_angle_y(Rad(std::f32::consts::FRAC_PI_2));
        let angular = V3::new(4.0, 0.0, 0.0);
        let rot = (0..10).fold(note_rot, |rot, _| rotate(&rot, &angular, 0.01));

        // A point on the world axis x stays there, relative to the start.
        let p = rot * (note_rot.invert() * V3::new(1.0, 0.0, 0.0));
        assert!((p - V3::new(1.0, 0.0, 0.0)).magnitude() < 1.0e-5);

        // The others turn by 4 rad/s * 0.1 s.
        let p = rot * (note_rot.invert() * V3::new(0.0, 1.0, 0.0));
        assert!((p - V3::new(0.0, 0.4_f32.cos(), 0.4_f32.sin())).magnitude() < 1.0e-5);
    }
}
