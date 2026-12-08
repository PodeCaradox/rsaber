// Gameplay rules like in Beat Saber. The rules and constants were read from the original
// game (NoteCutter, GeometryTools.ThreePointsToBox, NoteBasicCutInfoHelper, GameNoteController,
// SaberMovementData, SaberSwingRating(Counter), CutScoreBuffer, ScoreMultiplierCounter,
// GameEnergyCounter, SaberClashChecker), this is an own implementation:
//
// - The blade is sampled every frame (500 samples): blade speed (fast rise, slow decay),
//   normal of the swept plane and rotation angle per frame.
// - Cut test: the area swept by the blade since the previous frame (a flat box from the
//   current blade to the previous blade center) against the note boxes. Good cuts count in
//   the big box (0.8 x 0.5 x 1.0), bad cuts only in the small box (0.35^3) in the center.
// - Good cut: correct saber, blade speed > 2 m/s, cut direction within 60 degrees of the
//   arrow and no stab (movement along the note axis). Dot notes: any direction, also stabs.
// - Score: pre-swing 70 (100 degrees), post-swing 30 (60 degrees), accuracy 15 (distance of
//   the note center to the cut plane, 0.3 m), multiplier x1/x2/x4/x8, energy.
// - Chains and arcs (ScoreModel, BurstSliderGameNoteController): chain heads have no
//   post-swing, links any cut direction, flat boxes elongated towards the player, a fixed score
//   of 20 and less energy. Arcs give their head the full post-swing, their tail the full
//   pre-swing.

use cgmath::{InnerSpace, Quaternion, Vector3, Zero};

pub type V3 = Vector3<f32>;

// Note boxes in note space: x lateral, y depth (towards the player is -y), z along the
// arrow (the arrow points to -z). Beat Saber: NormalGameNote/NoteCube/BigCuttable and
// SmallCuttable.
pub struct NoteBoxDef {
    center: [f32; 3],
    half: [f32; 3],
}

pub const NOTE_BIG_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, -0.25, 0.0],
    half: [0.4, 0.5, 0.25],
};

pub const NOTE_SMALL_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, 0.0, 0.0],
    half: [0.175, 0.175, 0.175],
};

// Chain links are flat (Beat Saber: BurstSliderNote/NoteCube/BigCuttable and SmallCuttable).
pub const LINK_BIG_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, -0.25, 0.0],
    half: [0.4, 0.5, 0.1],
};

pub const LINK_SMALL_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, 0.0, 0.0],
    half: [0.175, 0.175, 0.05],
};

impl NoteBoxDef {
    // The box elongated towards the player (Beat Saber: BurstSliderGameNoteController.
    // SetBigCuttableColliderSize, by the distance the link moves in the time to the previous
    // link), so a swing along the chain cuts the links before they arrive.
    pub fn elongated(&self, len: f32) -> NoteBoxDef {
        NoteBoxDef {
            center: [self.center[0], self.center[1] - len * 0.5, self.center[2]],
            half: [self.half[0], self.half[1] + len * 0.5, self.half[2]],
        }
    }
}

// Beat Saber: BombNote/Mesh (sphere collider).
pub const BOMB_RADIUS: f32 = 0.18; // [m]

pub const SABER_LEN: f32 = 1.0; // [m] (Beat Saber: blade bottom at the saber origin, top at 1 m)

const CUT_ANGLE_TOLERANCE: f32 = 60.0; // [deg]
const MIN_BLADE_SPEED: f32 = 2.0; // [m/s]
const SABER_CLASH_DIST: f32 = 0.08; // [m]
const SABER_CLASH_DELAY: f32 = 0.1; // [s]

// Beat Saber: HapticPresetSO (duration [s], strength).
pub const HAPTIC_CUT: (f32, f32) = (0.13, 1.0);
pub const HAPTIC_RUMBLE: (f32, f32) = (0.01, 0.75);
pub const HAPTIC_HEAD_IN_OBSTACLE: (f32, f32) = (0.13, 10.0);

// Chain links and arcs have their own presets in Beat Saber (NoteCutHapticEffect._chainLinkPreset,
// SliderHapticFeedbackInteractionEffect._hapticPreset), their values are not in the game data
// that is read here, so these are estimates: short and weak.
pub const HAPTIC_CHAIN_LINK: (f32, f32) = (0.05, 0.5);
pub const HAPTIC_ARC: (f32, f32) = (0.01, 0.3);

// Beat Saber: NoteCutSoundEffectManager._audioSamplesBeatAlignOffset
pub const HIT_SOUND_BEAT_OFFSET: f32 = 0.185; // [s]

const MOVEMENT_SAMPLES: usize = 500;
const SWING_RATING_TIME: f32 = 0.4; // [s]

const MAX_CENTER_DIST: f32 = 0.3; // [m]

// Beat Saber: GameEnergyCounter.
const ENERGY_START: f32 = 0.5;
const ENERGY_GOOD_CUT: f32 = 0.01;
const ENERGY_BAD_CUT: f32 = -0.1;
const ENERGY_MISS: f32 = -0.15;
const ENERGY_BOMB: f32 = -0.15;
const ENERGY_OBSTACLE: f32 = -1.3; // [1/s]
const ENERGY_LINK_GOOD_CUT: f32 = 0.002;
const ENERGY_LINK_BAD_CUT: f32 = -0.025;
const ENERGY_LINK_MISS: f32 = -0.03;

// Score of a cut (Beat Saber: ScoreModel.NoteScoreDefinition for the scoring types of the
// notes): maximum accuracy score, range of the pre-swing and post-swing score (the rating
// lerps from min to max, min = max is a fixed part), fixed score (chain links).
#[derive(Clone, Copy)]
pub struct ScoreDef {
    pub center_dist: u32,
    pub before: (u32, u32),
    pub after: (u32, u32),
    pub fixed: u32,
    pub link: bool, // Chain link (energy).
}

impl ScoreDef {
    const fn new(center_dist: u32, before: (u32, u32), after: (u32, u32), fixed: u32, link: bool) -> Self {
        Self {
            center_dist,
            before,
            after,
            fixed,
            link,
        }
    }

    pub const NORMAL: Self = Self::new(15, (0, 70), (0, 30), 0, false);
    pub const CHAIN_LINK: Self = Self::new(0, (0, 0), (0, 0), 20, true);

    // Notes with chains and arcs: the head of a chain has no post-swing, the arcs give the full
    // post-swing to their head and the full pre-swing to their tail.
    pub fn for_note(chain_head: bool, arc_head: bool, arc_tail: bool) -> Self {
        match (chain_head, arc_head, arc_tail) {
            (false, false, false) => Self::NORMAL,
            (false, true, false) => Self::new(15, (0, 70), (30, 30), 0, false), // ArcHead
            (false, false, true) => Self::new(15, (70, 70), (0, 30), 0, false), // ArcTail
            (false, true, true) => Self::new(15, (70, 70), (30, 30), 0, false), // ArcHeadArcTail
            (true, false, false) => Self::new(15, (0, 70), (0, 0), 0, false), // ChainHead
            (true, false, true) => Self::new(15, (70, 70), (30, 30), 0, false), // ChainHeadArcTail
            (true, true, false) => Self::new(15, (0, 70), (30, 30), 0, false), // ChainHeadArcHead
            (true, true, true) => Self::new(15, (70, 70), (30, 30), 0, false), // ChainHeadArcHeadArcTail
        }
    }

    pub fn max(&self) -> u32 {
        self.center_dist + self.before.1 + self.after.1 + self.fixed
    }

    // The score depends on the swing (Beat Saber: CutScoreBuffer.Init).
    fn has_swing(&self) -> bool {
        self.before.1 > 0 && self.before.0 != self.before.1 || self.after.1 > 0 && self.after.0 != self.after.1
    }
}

// Unity: Vector3.Angle [deg].
fn angle_deg(a: &V3, b: &V3) -> f32 {
    let denom = (a.magnitude2() * b.magnitude2()).sqrt();
    if denom < 1.0e-15 {
        return 0.0;
    }

    (a.dot(*b) / denom).clamp(-1.0, 1.0).acos().to_degrees()
}

// Unity: Vector3.normalized (zero for very short vectors).
fn normalize_or_zero(v: V3) -> V3 {
    let len = v.magnitude();

    if len > 1.0e-5 {
        v / len
    } else {
        V3::zero()
    }
}

// Unity: Mathf.RoundToInt (round half to even).
fn round_to_int(value: f32) -> u32 {
    value.round_ties_even().max(0.0) as u32
}

// Beat Saber: SaberSwingRating.
fn normal_rating(normal_diff: f32) -> f32 {
    1.0 - ((normal_diff - 75.0) / 15.0).clamp(0.0, 1.0)
}

fn before_cut_step_rating(angle: f32, normal_diff: f32) -> f32 {
    angle * normal_rating(normal_diff) / 100.0
}

fn after_cut_step_rating(angle: f32, normal_diff: f32) -> f32 {
    angle * normal_rating(normal_diff) / 60.0
}

#[derive(Clone, Copy)]
pub struct BladeSample {
    pub time: f32,
    pub top: V3,
    pub bottom: V3,
    pub normal: V3, // Normal of the plane swept since the previous sample.
    pub angle: f32, // Rotation of the blade since the previous sample [deg].
}

impl BladeSample {
    const ZERO: Self = Self {
        time: 0.0,
        top: V3::new(0.0, 0.0, 0.0),
        bottom: V3::new(0.0, 0.0, 0.0),
        normal: V3::new(0.0, 0.0, 0.0),
        angle: 0.0,
    };
}

// Movement history of a saber blade (Beat Saber: SaberMovementData).
pub struct SaberMovement {
    data: Box<[BladeSample]>,
    next: usize,
    valid: usize,
    blade_speed: f32,
}

impl SaberMovement {
    pub fn new() -> Self {
        Self {
            data: vec![BladeSample::ZERO; MOVEMENT_SAMPLES].into_boxed_slice(),
            next: 0,
            valid: 0,
            blade_speed: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.valid = 0;
        self.blade_speed = 0.0;
    }

    fn index_back(&self, n: usize) -> usize {
        let len = self.data.len();
        (self.next + len - 1 - n) % len
    }

    pub fn last(&self) -> Option<&BladeSample> {
        (self.valid >= 1).then(|| &self.data[self.index_back(0)])
    }

    pub fn prev(&self) -> Option<&BladeSample> {
        (self.valid >= 2).then(|| &self.data[self.index_back(1)])
    }

    // Smoothed speed of the blade top [m/s].
    pub fn get_blade_speed(&self) -> f32 {
        self.blade_speed
    }

    pub fn add(&mut self, top: V3, bottom: V3, time: f32) {
        let (normal, angle) = match self.last().copied() {
            Some(prev) => {
                let dt = time - prev.time;

                if dt > 1.0e-4 {
                    let speed = ((top - prev.top) / dt).magnitude().min(100.0);
                    let rate = if speed < self.blade_speed { 2.0 } else { 24.0 };

                    self.blade_speed += (speed - self.blade_speed) * (dt * rate).min(1.0);
                }

                let normal = normalize_or_zero((top - bottom).cross((prev.top + prev.bottom) * 0.5 - bottom));
                let angle = angle_deg(&(prev.top - prev.bottom), &(top - bottom));

                (normal, angle)
            },
            None => (V3::zero(), 0.0),
        };

        let next = self.next;
        self.data[next] = BladeSample {
            time,
            top,
            bottom,
            normal,
            angle,
        };

        self.next = (next + 1) % self.data.len();
        self.valid = (self.valid + 1).min(self.data.len());
    }

    // Swing angle before the cut (up to 0.4 s, while the swing plane deviates at most
    // 90 degrees), rated 0..1 (1 = 100 degrees).
    pub fn compute_swing_rating(&self, last_angle_opt: Option<f32>) -> f32 {
        if self.valid < 2 {
            return 0.0;
        }

        let last = &self.data[self.index_back(0)];
        let time0 = last.time;
        let normal0 = last.normal;

        let mut rating = before_cut_step_rating(last_angle_opt.unwrap_or(last.angle), 0.0);
        let mut time = time0;
        let mut count = 2;
        let mut n = 0;

        while time0 - time < SWING_RATING_TIME && count < self.valid {
            n += 1;

            let sample = &self.data[self.index_back(n)];
            let normal_diff = angle_deg(&sample.normal, &normal0);

            if normal_diff > 90.0 {
                break;
            }

            rating += before_cut_step_rating(sample.angle, normal_diff);
            time = sample.time;
            count += 1;
        }

        rating.min(1.0)
    }
}

// Area swept by the blade since the previous frame (Beat Saber: NoteCutter.Cut).
#[derive(Clone, Copy)]
pub struct CutRect {
    center: V3,
    axes: [V3; 3], // Side, plane normal, blade direction.
    half: [f32; 3],
    normal: V3,
    cut_dir: V3, // Movement of the blade top since the previous frame.
    blade_speed: f32,
}

impl CutRect {
    pub fn new(movement: &SaberMovement) -> Option<Self> {
        let last = movement.last()?;
        let prev = movement.prev()?;

        let p0 = last.top;
        let p1 = last.bottom;
        let p2 = (prev.top + prev.bottom) * 0.5;

        let normal = normalize_or_zero((p1 - p2).cross(p0 - p2));
        if normal.magnitude2() <= 1.0e-5 {
            return None; // The blade didn't move.
        }

        let dir = normalize_or_zero(p0 - p1);
        let side = dir.cross(normal);
        let depth = side.dot(p2 - p0).abs();
        let length = (p0 - p1).magnitude();
        let center = (p0 + p1) * 0.5 - side * (depth * 0.5);

        Some(Self {
            center,
            axes: [side, normal, dir],
            half: [depth * 0.5, 0.0, length * 0.5],
            normal,
            cut_dir: last.top - prev.top,
            blade_speed: movement.get_blade_speed(),
        })
    }

    pub fn overlaps_box(&self, pos: &V3, rot: &Quaternion<f32>, def: &NoteBoxDef) -> bool {
        let axes = [*rot * V3::unit_x(), *rot * V3::unit_y(), *rot * V3::unit_z()];
        let center = pos + *rot * V3::from(def.center);

        obb_overlap(&self.center, &self.axes, &self.half, &center, &axes, &def.half)
    }

    pub fn overlaps_sphere(&self, center: &V3, radius: f32) -> bool {
        let d = center - self.center;
        let mut closest = self.center;

        for i in 0..3 {
            closest += self.axes[i] * d.dot(self.axes[i]).clamp(-self.half[i], self.half[i]);
        }

        (center - closest).magnitude2() <= radius * radius
    }

    // Cut info for a note (Beat Saber: NoteBasicCutInfoHelper.GetBasicCutInfo).
    pub fn calc_cut_info(&self, note_pos: &V3, note_rot: &Quaternion<f32>, any: bool, saber_type_ok: bool) -> CutInfo {
        // Note space: x lateral, y depth, z along the arrow (the arrow points to -z).

        let v = note_rot.conjugate() * self.cut_dir;

        let stab = v.y.abs() > v.x.abs() * 10.0 && v.y.abs() > v.z.abs() * 10.0;
        let angle = v.z.atan2(v.x).to_degrees(); // -90: in the direction of the arrow.
        let direction_ok = any || !stab && angle > -90.0 - CUT_ANGLE_TOLERANCE && angle < -90.0 + CUT_ANGLE_TOLERANCE;
        let speed_ok = self.blade_speed > MIN_BLADE_SPEED;

        let dist = self.normal.dot(note_pos - self.center);

        CutInfo {
            direction_ok,
            speed_ok,
            saber_type_ok,
            center_dist: dist.abs(),
            point: note_pos - self.normal * dist,
            normal: self.normal,
            saber_dir: normalize_or_zero(self.cut_dir),
            saber_speed: self.blade_speed,
        }
    }
}

pub struct CutInfo {
    pub direction_ok: bool,
    pub speed_ok: bool,
    pub saber_type_ok: bool,
    pub center_dist: f32, // Distance of the note center to the cut plane [m].
    pub point: V3, // Point on the cut plane, closest to the note center.
    pub normal: V3, // Normal of the cut plane.
    pub saber_dir: V3,
    pub saber_speed: f32,
}

impl CutInfo {
    pub fn is_good(&self) -> bool {
        self.direction_ok && self.speed_ok && self.saber_type_ok
    }
}

// Separating axis test of two oriented boxes (half sizes may be 0).
fn obb_overlap(c_a: &V3, axes_a: &[V3; 3], h_a: &[f32; 3], c_b: &V3, axes_b: &[V3; 3], h_b: &[f32; 3]) -> bool {
    const EPS: f32 = 1.0e-6;

    let mut r = [[0.0_f32; 3]; 3];
    let mut abs_r = [[0.0_f32; 3]; 3];

    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = axes_a[i].dot(axes_b[j]);
            abs_r[i][j] = r[i][j].abs() + EPS;
        }
    }

    let d = c_b - c_a;
    let t = [d.dot(axes_a[0]), d.dot(axes_a[1]), d.dot(axes_a[2])];

    for i in 0..3 {
        let rb = h_b[0] * abs_r[i][0] + h_b[1] * abs_r[i][1] + h_b[2] * abs_r[i][2];
        if t[i].abs() > h_a[i] + rb {
            return false;
        }
    }

    for j in 0..3 {
        let ra = h_a[0] * abs_r[0][j] + h_a[1] * abs_r[1][j] + h_a[2] * abs_r[2][j];
        let tj = t[0] * r[0][j] + t[1] * r[1][j] + t[2] * r[2][j];
        if tj.abs() > ra + h_b[j] {
            return false;
        }
    }

    for i in 0..3 {
        let i1 = (i + 1) % 3;
        let i2 = (i + 2) % 3;

        for j in 0..3 {
            let j1 = (j + 1) % 3;
            let j2 = (j + 2) % 3;

            let ra = h_a[i1] * abs_r[i2][j] + h_a[i2] * abs_r[i1][j];
            let rb = h_b[j1] * abs_r[i][j2] + h_b[j2] * abs_r[i][j1];
            let tt = t[i2] * r[i1][j] - t[i1] * r[i2][j];

            if tt.abs() > ra + rb {
                return false;
            }
        }
    }

    true
}

// Closest points of two segments (p1..q1, p2..q2), returns (distance, midpoint).
pub fn segment_segment_closest(p1: &V3, q1: &V3, p2: &V3, q2: &V3) -> (f32, V3) {
    const EPS: f32 = 1.0e-6;

    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= EPS && e <= EPS {
        (0.0, 0.0)
    } else if a <= EPS {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);

        if e <= EPS {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom > EPS { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
            let mut t = (b * s + f) / e;

            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }

            (s, t)
        }
    };

    let c1 = p1 + d1 * s;
    let c2 = p2 + d2 * t;

    ((c1 - c2).magnitude(), (c1 + c2) * 0.5)
}

// Saber clash (Beat Saber: SaberClashChecker): the blades are closer than 8 cm.
pub fn check_saber_clash(movements: &[SaberMovement; 2], play_time: f32) -> Option<V3> {
    if play_time < SABER_CLASH_DELAY {
        return None;
    }

    let l = movements[0].last()?;
    let r = movements[1].last()?;
    let (dist, point) = segment_segment_closest(&l.bottom, &l.top, &r.bottom, &r.top);

    (dist < SABER_CLASH_DIST).then_some(point)
}

// Hit sound volumes of Beat Saber (NoteCutSoundEffect prefab and MainAudioMixer group SFX:
// -0.227 dB): before the cut the volume follows the saber speed, after a good cut it is
// _goodCutVolume, after a bad cut _badCutVolume.
pub const SFX_GAIN: f32 = 0.9742;
pub const GOOD_CUT_VOLUME: f32 = 0.5 * SFX_GAIN;
pub const BAD_CUT_VOLUME: f32 = 0.9 * SFX_GAIN;

// Beat Saber: NoteCutSoundEffect._speedToVolumeCurve (0 below 1.5 m/s, 1 above 4 m/s).
pub fn speed_to_volume(speed: f32) -> f32 {
    let t = ((speed - 1.5) / 2.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Swing rating of a cut (Beat Saber: SaberSwingRatingCounter). The rating is finished,
// when the blade top crossed the plane through the note center and the post-swing is
// complete, or after 0.4 s.
pub struct SwingRatingCounter {
    cut_plane_normal: V3,
    cut_time: f32,
    before_rating: f32,
    after_rating: f32,
    plane_center: V3,
    note_forward: V3,
    plane_was_cut: bool,
    finished: bool,
}

impl SwingRatingCounter {
    fn new(movement: &SaberMovement, note_pos: &V3, note_rot: &Quaternion<f32>) -> Self {
        let last = *movement.last().expect("Blade sample missing");

        let mut counter = Self {
            cut_plane_normal: last.normal,
            cut_time: last.time,
            before_rating: movement.compute_swing_rating(None),
            after_rating: 0.0,
            plane_center: *note_pos,
            note_forward: *note_rot * V3::unit_y(),
            plane_was_cut: false,
            finished: false,
        };

        if let Some(prev) = movement.prev().copied() {
            counter.process(&last, &prev, true, movement);
        }

        counter
    }

    // Called after a new blade sample was added (new = last sample of the movement).
    fn process(&mut self, new: &BladeSample, prev: &BladeSample, prev_valid: bool, movement: &SaberMovement) {
        if self.finished {
            return;
        }

        if new.time - self.cut_time > SWING_RATING_TIME || self.plane_was_cut && self.after_rating >= 1.0 {
            self.finished = true;
            return;
        }

        if !prev_valid {
            return;
        }

        let crossed = if !self.plane_was_cut {
            let plane_normal = self.cut_plane_normal.cross(self.note_forward);
            let dist_new = plane_normal.dot(new.top - self.plane_center);
            let dist_prev = plane_normal.dot(prev.top - self.plane_center);

            ((dist_new > 0.0) != (dist_prev > 0.0)).then_some((dist_prev, dist_new))
        } else {
            None
        };

        if let Some((dist_prev, dist_new)) = crossed {
            // The blade top crossed the plane through the note center: rate the swing
            // before and after this point.

            let f = dist_prev / (dist_prev - dist_new);
            let cut_top = prev.top + (new.top - prev.top) * f;
            let cut_bottom = (prev.bottom + new.bottom) * 0.5;
            let cut_blade = cut_top - cut_bottom;

            let angle_before = angle_deg(&cut_blade, &(prev.top - prev.bottom));
            let angle_after = angle_deg(&cut_blade, &(new.top - new.bottom));

            self.cut_time = new.time;
            self.before_rating = movement.compute_swing_rating(Some(angle_before));
            self.after_rating = after_cut_step_rating(angle_after, 0.0).min(1.0);
            self.plane_was_cut = true;
        } else {
            let normal_diff = angle_deg(&new.normal, &self.cut_plane_normal);

            if normal_diff > 90.0 {
                self.finished = true;
                return;
            }

            self.after_rating = (self.after_rating + after_cut_step_rating(new.angle, normal_diff)).min(1.0);
        }
    }
}

// Beat Saber: CutScoreBuffer. Returns the score and if the accuracy score is the maximum.
fn calc_cut_score(def: &ScoreDef, before_rating: f32, after_rating: f32, center_dist: f32) -> (u32, bool) {
    let lerp = |(min, max): (u32, u32), rating: f32| min as f32 + (max as f32 - min as f32) * rating;

    let before = round_to_int(lerp(def.before, before_rating));
    let after = round_to_int(lerp(def.after, after_rating));
    let acc = round_to_int(def.center_dist as f32 * (1.0 - (center_dist / MAX_CENTER_DIST).clamp(0.0, 1.0)));

    (before + after + acc + def.fixed, def.center_dist > 0 && acc >= def.center_dist)
}

struct PendingCut {
    id: u32,
    saber: usize,
    counter: SwingRatingCounter,
    center_dist: f32,
    multiplier: u32,
    time: f32,
    def: ScoreDef,
}

pub struct FinishedCut {
    pub id: u32,
    pub score: u32,
    pub acc_max: bool,
}

// Score, combo, multiplier and energy like in Beat Saber.
pub struct Scoring {
    pub score: u32, // Multiplied score.
    pub max_score: u32,
    pub combo: u32,
    pub max_combo: u32,
    pub multiplier: u32,
    pub multiplier_progress: u32,
    multiplier_max_progress: u32,
    pub energy: f32,
    pub reached_zero_energy: bool,
    battery_lives: u32, // Beat Saber energy type "battery" (1 Leben, 4 Leben), 0: energy bar.
    modifiers: crate::modifiers::ModifierSet,
    pub good_cuts: u32,
    pub bad_cuts: u32,
    pub misses: u32,
    notes_seen: u32,
    next_id: u32,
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
            multiplier_max_progress: 2,
            energy: ENERGY_START,
            reached_zero_energy: false,
            battery_lives: 0,
            modifiers: crate::modifiers::ModifierSet::default(),
            good_cuts: 0,
            bad_cuts: 0,
            misses: 0,
            notes_seen: 0,
            next_id: 0,
            pending: Vec::new(),
        }
    }

    // Multiplier progress 0..1 (for the HUD).
    pub fn get_multiplier_fraction(&self) -> f32 {
        if self.multiplier >= 8 {
            1.0
        } else {
            self.multiplier_progress as f32 / self.multiplier_max_progress as f32
        }
    }

    fn add_max_score(&mut self, max_cut_score: u32) {
        // Perfect play: 1 note x1, 4 notes x2, 8 notes x4, then x8 (chain links count as notes).

        let multiplier = match self.notes_seen {
            0 => 1,
            1..=4 => 2,
            5..=12 => 4,
            _ => 8,
        };

        self.max_score += max_cut_score * multiplier;
        self.notes_seen += 1;
    }

    // Beat Saber: ScoreMultiplierCounter.ProcessMultiplierEvent.
    fn inc_multiplier(&mut self) {
        if self.multiplier < 8 {
            if self.multiplier_progress < self.multiplier_max_progress {
                self.multiplier_progress += 1;
            }

            if self.multiplier_progress >= self.multiplier_max_progress {
                self.multiplier *= 2;
                self.multiplier_progress = 0;
                self.multiplier_max_progress = self.multiplier * 2;
            }
        }
    }

    fn dec_multiplier(&mut self) {
        self.multiplier_progress = 0;

        if self.multiplier > 1 {
            self.multiplier /= 2;
            self.multiplier_max_progress = self.multiplier * 2;
        }
    }

    // Modifiers of the level (Beat Saber: GameplayModifiers). "1 Leben" and "4 Leben" use the
    // battery energy (GameEnergyCounter: energy type battery, start energy 1).
    pub fn set_modifiers(&mut self, modifiers: crate::modifiers::ModifierSet) {
        use crate::modifiers::Modifier;

        self.battery_lives = if modifiers.is_on(Modifier::OneLife) {
            1
        } else if modifiers.is_on(Modifier::FourLives) {
            4
        } else {
            0
        };

        if self.battery_lives > 0 {
            self.energy = 1.0;
        }

        self.modifiers = modifiers;
    }

    // Beat Saber: GameEnergyCounter.ProcessEnergyChange. After the energy reached zero, it
    // doesn't change anymore. Battery: every negative change costs one life, no gain.
    fn change_energy(&mut self, delta: f32) {
        if self.reached_zero_energy {
            return;
        }

        if delta < 0.0 {
            if self.energy <= 0.0 {
                return;
            }

            if self.battery_lives > 0 {
                self.energy -= 1.0 / self.battery_lives as f32;
            } else {
                self.energy += delta;
            }

            if self.energy <= 1.0e-5 {
                self.energy = 0.0;
                self.reached_zero_energy = true;
            }
        } else if self.battery_lives == 0 && self.energy < 1.0 {
            self.energy = (self.energy + delta).min(1.0);
        }
    }

    // Good cut: the swing rating continues with the next blade samples. Returns the id of
    // the cut and the current (not yet final) score. Without swing rating (e.g. chain links),
    // the score is final.
    #[expect(clippy::too_many_arguments)]
    pub fn good_cut(&mut self, saber: usize, movement: &SaberMovement, note_pos: &V3, note_rot: &Quaternion<f32>, center_dist: f32, time: f32, def: &ScoreDef) -> (u32, u32) {
        self.add_max_score(def.max());
        self.inc_multiplier();

        self.good_cuts += 1;
        self.combo += 1;
        self.max_combo = self.max_combo.max(self.combo);
        self.change_energy(if def.link { ENERGY_LINK_GOOD_CUT } else { ENERGY_GOOD_CUT });

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);

        if !def.has_swing() || movement.last().is_none() {
            let (score, _) = calc_cut_score(def, 0.0, 0.0, center_dist);
            self.score += score * self.multiplier;

            return (id, score);
        }

        let counter = SwingRatingCounter::new(movement, note_pos, note_rot);
        let (score, _) = calc_cut_score(def, counter.before_rating, counter.after_rating, center_dist);

        self.pending.push(PendingCut {
            id,
            saber,
            counter,
            center_dist,
            multiplier: self.multiplier,
            time,
            def: *def,
        });

        (id, score)
    }

    pub fn bad_cut_def(&mut self, def: &ScoreDef) {
        self.add_max_score(def.max());
        self.dec_multiplier();

        self.bad_cuts += 1;
        self.combo = 0;
        self.change_energy(if def.link { ENERGY_LINK_BAD_CUT } else { ENERGY_BAD_CUT });
    }

    pub fn miss_def(&mut self, def: &ScoreDef) {
        self.add_max_score(def.max());
        self.dec_multiplier();

        self.misses += 1;
        self.combo = 0;
        self.change_energy(if def.link { ENERGY_LINK_MISS } else { ENERGY_MISS });
    }

    pub fn bomb(&mut self) {
        self.dec_multiplier();

        self.combo = 0;
        self.change_energy(ENERGY_BOMB);
    }

    // The head entered obstacles (Beat Saber: ComboController and ScoreController,
    // headDidEnterObstaclesEvent): combo break, multiplier decreased.
    pub fn head_entered_obstacles(&mut self) {
        self.dec_multiplier();
        self.combo = 0;
    }

    // Head inside an obstacle.
    pub fn obstacle(&mut self, dt: f32) {
        self.change_energy(ENERGY_OBSTACLE * dt);
    }

    // A new blade sample of the saber was added.
    pub fn process_blade_sample(&mut self, saber: usize, movement: &SaberMovement) {
        let (Some(new), Some(prev)) = (movement.last().copied(), movement.prev().copied()) else {
            return;
        };

        for cut in self.pending.iter_mut().filter(|cut| cut.saber == saber) {
            cut.counter.process(&new, &prev, true, movement);
        }
    }

    // Adds the score of the finished cuts.
    pub fn update(&mut self, time: f32) -> Vec<FinishedCut> {
        let mut finished = Vec::new();
        let mut i = 0;

        while i < self.pending.len() {
            let cut = &self.pending[i];

            // No blade samples (saber not tracked): finish after the rating time.

            if cut.counter.finished || time - cut.time > SWING_RATING_TIME + 0.1 {
                let (score, acc_max) = calc_cut_score(&cut.def, cut.counter.before_rating, cut.counter.after_rating, cut.center_dist);

                self.score += score * cut.multiplier;

                finished.push(FinishedCut {
                    id: cut.id,
                    score,
                    acc_max,
                });

                self.pending.swap_remove(i);
            } else {
                i += 1;
            }
        }

        finished
    }

    // Score with the modifiers (Beat Saber: multiplied score * total multiplier of the
    // modifiers, No Fail counts after the energy reached zero).
    pub fn get_modified_score(&self, no_fail: bool) -> u32 {
        let total = self.modifiers.total_multiplier(no_fail && self.reached_zero_energy);
        (self.score as f32 * total).round() as u32
    }

    // Relative score [0..1] and rank like in Beat Saber.
    pub fn get_rank(&self, no_fail: bool) -> (f32, &'static str) {
        if self.max_score == 0 {
            return (1.0, "SS");
        }

        let relative = self.get_modified_score(no_fail) as f32 / self.max_score as f32;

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
