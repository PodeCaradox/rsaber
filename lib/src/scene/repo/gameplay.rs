// Gameplay rules like in Beat Saber (values taken from the original game data):
// - Cut detection with the swept saber blade against the note box (BigCuttable).
// - Good cut: correct saber, cut direction within 60 degrees, saber fast enough.
// - Score: pre-swing (70), post-swing (30), accuracy (15), multiplied by the
//   multiplier (x1, x2, x4, x8), combo and energy.

use std::collections::VecDeque;

use cgmath::{InnerSpace, Quaternion, Vector3, VectorSpace};

use crate::render::model::SABER_DIR;
use crate::scene::ScenePose;

// Beat Saber: NormalGameNote/NoteCube/BigCuttable (box 0.8 x 0.5 x 1.0, center z -0.25,
// extending towards the player). Cube local coordinates: x lateral, y depth (towards the
// player is -y), z along the cut direction.
pub const NOTE_BOX_MIN: Vector3<f32> = Vector3::new(-0.4, -0.75, -0.25);
pub const NOTE_BOX_MAX: Vector3<f32> = Vector3::new(0.4, 0.25, 0.25);

// Beat Saber: BombNote/Mesh (sphere collider).
pub const BOMB_RADIUS: f32 = 0.18; // [m]

pub const CUT_ANGLE_TOLERANCE: f32 = 60.0; // [deg]
pub const MIN_CUT_SPEED: f32 = 2.0; // [m/s]

// Beat Saber: HapticPresetSO (duration [s], strength).
pub const HAPTIC_CUT: (f32, f32) = (0.13, 1.0);
pub const HAPTIC_RUMBLE: (f32, f32) = (0.01, 0.75);

// Beat Saber: NoteCutSoundEffectManager._audioSamplesBeatAlignOffset
pub const HIT_SOUND_BEAT_OFFSET: f32 = 0.185; // [s]

const BLADE_LEN: f32 = 1.0; // [m]
const SWEEP_STEPS: usize = 6;

const MAX_PRE_SWING: f32 = 100.0; // [deg]
const MAX_POST_SWING: f32 = 60.0; // [deg]
const MAX_ACC_DIST: f32 = 0.3; // [m]
const POST_SWING_TIME: f32 = 0.3; // [s]
const SWING_HISTORY: f32 = 0.4; // [s]

#[derive(Clone, Copy)]
pub struct SaberMotion {
    has_blade: bool,
    valid: bool, // Previous and current blade are known.
    prev_bottom: Vector3<f32>,
    prev_top: Vector3<f32>,
    bottom: Vector3<f32>,
    top: Vector3<f32>,
    dt: f32,
    tip_speed: f32,
}

impl SaberMotion {
    pub fn new() -> Self {
        let zero = Vector3::new(0.0, 0.0, 0.0);

        Self {
            has_blade: false,
            valid: false,
            prev_bottom: zero,
            prev_top: zero,
            bottom: zero,
            top: zero,
            dt: 1.0,
            tip_speed: 0.0,
        }
    }

    pub fn update(&mut self, pose_opt: Option<&dyn ScenePose>, dt: f32) {
        match pose_opt {
            Some(pose) if pose.get_render() && dt > 0.0 => {
                let dir = pose.get_rot() * SABER_DIR.normalize();
                let bottom = *pose.get_pos();
                let top = bottom + dir * BLADE_LEN;

                if self.has_blade {
                    self.prev_bottom = self.bottom;
                    self.prev_top = self.top;
                    self.valid = true;
                } else {
                    self.prev_bottom = bottom;
                    self.prev_top = top;
                    self.valid = false;
                }

                self.bottom = bottom;
                self.top = top;
                self.has_blade = true;
                self.dt = dt;
                self.tip_speed = if self.valid { (self.top - self.prev_top).magnitude() / dt } else { 0.0 };
            },
            _ => {
                self.has_blade = false;
                self.valid = false;
                self.tip_speed = 0.0;
            },
        }
    }

    pub fn is_valid(&self) -> bool {
        self.valid
    }

    pub fn get_tip_speed(&self) -> f32 {
        self.tip_speed
    }

    pub fn get_blade(&self) -> Option<(Vector3<f32>, Vector3<f32>)> {
        self.has_blade.then_some((self.bottom, self.top))
    }

    pub fn get_dir(&self) -> Vector3<f32> {
        (self.top - self.bottom).normalize()
    }

    // Swept blade (between the previous and the current frame) against an oriented box.
    // Returns the fraction along the blade and the hit point.
    pub fn sweep_box(&self, pos: &Vector3<f32>, rot: &Quaternion<f32>, min: &Vector3<f32>, max: &Vector3<f32>) -> Option<(f32, Vector3<f32>)> {
        if !self.valid {
            return None;
        }

        let inv_rot = rot.conjugate();

        for k in 0..=SWEEP_STEPS {
            let f = k as f32 / SWEEP_STEPS as f32;
            let a = self.prev_bottom.lerp(self.bottom, f);
            let b = self.prev_top.lerp(self.top, f);

            if let Some(t) = segment_box(&(inv_rot * (a - pos)), &(inv_rot * (b - pos)), min, max) {
                return Some((t, a + (b - a) * t));
            }
        }

        None
    }

    // Swept blade against a sphere.
    pub fn sweep_sphere(&self, center: &Vector3<f32>, radius: f32) -> bool {
        if !self.valid {
            return false;
        }

        (0..=SWEEP_STEPS).any(|k| {
            let f = k as f32 / SWEEP_STEPS as f32;
            segment_point_dist(&self.prev_bottom.lerp(self.bottom, f), &self.prev_top.lerp(self.top, f), center) <= radius
        })
    }

    // Velocity of the blade at the given fraction along the blade [m/s].
    pub fn velocity_at(&self, s: f32) -> Vector3<f32> {
        (self.bottom.lerp(self.top, s) - self.prev_bottom.lerp(self.prev_top, s)) / self.dt
    }

    // Distance between the blades of two sabers (for saber clash).
    pub fn distance_to(&self, other: &SaberMotion) -> Option<f32> {
        if !self.has_blade || !other.has_blade {
            return None;
        }

        Some(segment_segment_dist(&self.bottom, &self.top, &other.bottom, &other.top))
    }
}

// Segment a..b against axis aligned box, returns the entry fraction.
fn segment_box(a: &Vector3<f32>, b: &Vector3<f32>, min: &Vector3<f32>, max: &Vector3<f32>) -> Option<f32> {
    let d = b - a;
    let mut t0: f32 = 0.0;
    let mut t1: f32 = 1.0;

    for axis in 0..3 {
        if d[axis].abs() < 1.0e-9 {
            if a[axis] < min[axis] || a[axis] > max[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / d[axis];
            let mut ta = (min[axis] - a[axis]) * inv;
            let mut tb = (max[axis] - a[axis]) * inv;

            if ta > tb {
                std::mem::swap(&mut ta, &mut tb);
            }

            t0 = t0.max(ta);
            t1 = t1.min(tb);

            if t0 > t1 {
                return None;
            }
        }
    }

    Some(t0)
}

fn segment_point_dist(a: &Vector3<f32>, b: &Vector3<f32>, p: &Vector3<f32>) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.magnitude2().max(1.0e-9)).clamp(0.0, 1.0);
    (p - (a + ab * t)).magnitude()
}

fn segment_segment_dist(p1: &Vector3<f32>, q1: &Vector3<f32>, p2: &Vector3<f32>, q2: &Vector3<f32>) -> f32 {
    // Sampling is good enough for the clash effect.

    (0..=8).map(|i| {
        let f = i as f32 / 8.0;
        segment_point_dist(p2, q2, &p1.lerp(*q1, f))
    }).fold(f32::INFINITY, f32::min)
}

// Cut direction check like in Beat Saber (NoteBasicCutInfoHelper):
// - The movement is transformed into the note space.
// - Stabbing straight into the note (movement mostly along the depth axis, more than
//   10 times the other components) is never a good cut, not even for dot notes.
// - Otherwise the movement has to be within 60 degrees of the arrow direction, dot
//   notes can be cut in any direction.
pub fn is_cut_dir_ok(velocity: &Vector3<f32>, note_rot: &Quaternion<f32>, any: bool) -> bool {
    // Note space: x lateral, y depth, z along the arrow (the arrow points to -z).

    let v = note_rot.conjugate() * *velocity;

    let stab = v.y.abs() > v.x.abs() * 10.0 && v.y.abs() > v.z.abs() * 10.0;
    if stab {
        return false;
    }

    if any {
        return true;
    }

    let lateral = Vector3::new(v.x, 0.0, v.z);
    if lateral.magnitude2() < 1.0e-12 {
        return false;
    }

    let cos = lateral.normalize().dot(Vector3::new(0.0, 0.0, -1.0)).clamp(-1.0, 1.0);
    cos.acos().to_degrees() < CUT_ANGLE_TOLERANCE
}

// Accuracy: distance of the note center from the cut plane.
pub fn calc_cut_dist(center: &Vector3<f32>, hit: &Vector3<f32>, blade_dir: &Vector3<f32>, velocity: &Vector3<f32>) -> f32 {
    let normal = blade_dir.cross(*velocity);
    if normal.magnitude2() < 1.0e-9 {
        return MAX_ACC_DIST;
    }

    (center - hit).dot(normal.normalize()).abs()
}

// Beat Saber: NoteCutSoundEffect._speedToVolumeCurve (0 below 1.5 m/s, 1 above 4 m/s).
pub fn speed_to_volume(speed: f32) -> f32 {
    let t = ((speed - 1.5) / 2.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Swing angle history of a saber.
pub struct SwingTracker {
    samples: VecDeque<(f32, Vector3<f32>)>, // (ts, blade direction), newest at the back
}

impl SwingTracker {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::new(),
        }
    }

    pub fn add(&mut self, ts: f32, dir: Vector3<f32>) {
        if let Some((last_ts, _)) = self.samples.back() && ts <= *last_ts {
            return;
        }

        self.samples.push_back((ts, dir));

        while let Some((first_ts, _)) = self.samples.front() && ts - *first_ts > 1.0 {
            self.samples.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    // Angle [deg] of the current swing before ts (until the swing changes direction).
    pub fn get_pre_swing(&self, ts: f32) -> f32 {
        let samples: Vec<_> = self.samples.iter().filter(|(sample_ts, _)| *sample_ts <= ts && ts - *sample_ts <= SWING_HISTORY).copied().collect();
        Self::accumulate(samples.iter().rev())
    }

    // Angle [deg] swept between t0 and t1 (until the swing changes direction).
    pub fn get_post_swing(&self, t0: f32, t1: f32) -> f32 {
        let samples: Vec<_> = self.samples.iter().filter(|(sample_ts, _)| *sample_ts >= t0 && *sample_ts <= t1).copied().collect();
        Self::accumulate(samples.iter())
    }

    fn accumulate<'a, I: Iterator<Item = &'a (f32, Vector3<f32>)>>(it: I) -> f32 {
        let mut total = 0.0;
        let mut prev_opt: Option<Vector3<f32>> = None;
        let mut axis_opt: Option<Vector3<f32>> = None;

        for (_, dir) in it {
            if let Some(prev) = prev_opt {
                let axis = prev.cross(*dir);
                let len = axis.magnitude();

                if len > 1.0e-6 {
                    if let Some(prev_axis) = axis_opt && prev_axis.dot(axis / len) < 0.0 {
                        break; // Swing direction changed.
                    }

                    axis_opt = Some(axis / len);
                    total += prev.dot(*dir).clamp(-1.0, 1.0).acos().to_degrees();
                }
            }

            prev_opt = Some(*dir);
        }

        total
    }
}

struct PendingCut {
    saber: usize,
    ts: f32,
    base: u32, // Pre-swing + accuracy score.
    multiplier: u32,
}

// Score, combo, multiplier and energy like in Beat Saber.
pub struct Scoring {
    pub score: u32,
    pub max_score: u32,
    pub combo: u32,
    pub max_combo: u32,
    pub multiplier: u32,
    pub multiplier_progress: u32,
    pub energy: f32,
    pub good_cuts: u32,
    pub bad_cuts: u32,
    pub misses: u32,
    notes_seen: u32,
    pending: Vec<PendingCut>,
}

impl Scoring {
    pub fn new() -> Self {
        Self {
            score: 0,
            max_score: 0,
            combo: 0,
            max_combo: 0,
            multiplier: 1,
            multiplier_progress: 0,
            energy: 0.5,
            good_cuts: 0,
            bad_cuts: 0,
            misses: 0,
            notes_seen: 0,
            pending: Vec::new(),
        }
    }

    // Multiplier progress needed for the next multiplier.
    pub fn get_multiplier_needed(&self) -> u32 {
        self.multiplier * 2
    }

    fn add_max_score(&mut self) {
        // Perfect play: 1 note x1, 4 notes x2, 8 notes x4, then x8.

        let multiplier = match self.notes_seen {
            0 => 1,
            1..=4 => 2,
            5..=12 => 4,
            _ => 8,
        };

        self.max_score += 115 * multiplier;
        self.notes_seen += 1;
    }

    fn inc_multiplier(&mut self) {
        if self.multiplier < 8 {
            self.multiplier_progress += 1;

            if self.multiplier_progress >= self.get_multiplier_needed() {
                self.multiplier *= 2;
                self.multiplier_progress = 0;
            }
        }
    }

    fn dec_multiplier(&mut self) {
        if self.multiplier > 1 {
            self.multiplier /= 2;
        }

        self.multiplier_progress = 0;
    }

    pub fn good_cut(&mut self, saber: usize, ts: f32, pre_swing: f32, cut_dist: f32) {
        self.add_max_score();
        self.inc_multiplier();

        self.good_cuts += 1;
        self.combo += 1;
        self.max_combo = self.max_combo.max(self.combo);
        self.energy = (self.energy + 0.01).min(1.0);

        let pre_score = (70.0 * (pre_swing / MAX_PRE_SWING).clamp(0.0, 1.0)).round() as u32;
        let acc_score = (15.0 * (1.0 - (cut_dist / MAX_ACC_DIST).clamp(0.0, 1.0))).round() as u32;

        self.pending.push(PendingCut {
            saber,
            ts,
            base: pre_score + acc_score,
            multiplier: self.multiplier,
        });
    }

    pub fn bad_cut(&mut self) {
        self.add_max_score();
        self.dec_multiplier();

        self.bad_cuts += 1;
        self.combo = 0;
        self.energy = (self.energy - 0.1).max(0.0);
    }

    pub fn miss(&mut self) {
        self.add_max_score();
        self.dec_multiplier();

        self.misses += 1;
        self.combo = 0;
        self.energy = (self.energy - 0.15).max(0.0);
    }

    pub fn bomb(&mut self) {
        self.dec_multiplier();

        self.combo = 0;
        self.energy = (self.energy - 0.15).max(0.0);
    }

    // Finishes the post-swing rating of the cuts. Returns true, if the score changed.
    pub fn update(&mut self, ts: f32, swings: &[SwingTracker; 2]) -> bool {
        let mut changed = false;
        let mut i = 0;

        while i < self.pending.len() {
            let cut = &self.pending[i];

            if ts - cut.ts >= POST_SWING_TIME || ts < cut.ts {
                let post_swing = swings[cut.saber].get_post_swing(cut.ts, cut.ts + POST_SWING_TIME);
                let post_score = (30.0 * (post_swing / MAX_POST_SWING).clamp(0.0, 1.0)).round() as u32;

                self.score += (cut.base + post_score) * cut.multiplier;
                self.pending.swap_remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }

        changed
    }

    // Relative score [0..1] and rank like in Beat Saber.
    pub fn get_rank(&self) -> (f32, &'static str) {
        if self.max_score == 0 {
            return (1.0, "SS");
        }

        let relative = self.score as f32 / self.max_score as f32;

        let rank = if relative >= 0.9 {
            "SS"
        } else if relative >= 0.8 {
            "S"
        } else if relative >= 0.65 {
            "A"
        } else if relative >= 0.5 {
            "B"
        } else if relative >= 0.35 {
            "C"
        } else if relative >= 0.2 {
            "D"
        } else {
            "E"
        };

        (relative, rank)
    }
}
