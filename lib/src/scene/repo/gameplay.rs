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

// Pro Mode note (Beat Saber: ProModeGameNote prefab): the good cut box is a 0.5 m cube in front
// of the note (BigCuttableHeading, local z -0.5), the bad cut box a 0.5 m cube in the center
// (SmallCuttable) with 4 trailing copies behind it (SmallCuttableTrailing).
pub const PRO_BIG_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, -0.5, 0.0],
    half: [0.25, 0.25, 0.25],
};

pub const PRO_SMALL_BOX: NoteBoxDef = NoteBoxDef {
    center: [0.0, 0.0, 0.0],
    half: [0.25, 0.25, 0.25],
};

impl NoteBoxDef {
    // Beat Saber: NoteBigCuttableColliderSize (only on the prefab NormalGameNote), notes with any
    // cut direction get a box as high as wide.
    pub fn squared(&self) -> NoteBoxDef {
        let side = self.half[0].max(self.half[2]);

        NoteBoxDef {
            center: self.center,
            half: [side, self.half[1], side],
        }
    }

    pub fn scaled(&self, scale: f32) -> NoteBoxDef {
        NoteBoxDef {
            center: self.center.map(|v| v * scale),
            half: self.half.map(|v| v * scale),
        }
    }
}

// Note modifiers that change the cut detection (Beat Saber: GameplayModifiers).
#[derive(Clone, Copy)]
pub struct NoteMods {
    pub scale: f32, // Small Notes: notesUniformScale 0.5.
    pub pro_mode: bool,
    pub cut_angle_tolerance: f32, // [deg] Strict Angles: 40, otherwise 60.
}

impl Default for NoteMods {
    fn default() -> Self {
        Self {
            scale: 1.0,
            pro_mode: false,
            cut_angle_tolerance: CUT_ANGLE_TOLERANCE,
        }
    }
}

impl NoteMods {
    // Scale of the cut boxes: the note is scaled by notesUniformScale, its colliders by
    // 2 - notesUniformScale (GameNoteController.Init), small notes keep larger boxes (0.75).
    pub fn box_scale(&self) -> f32 {
        self.scale * (2.0 - self.scale)
    }

    // Big (good cuts) and small (good and bad cuts) box of a note. frame_move: distance the note
    // moved towards the player since the previous frame [m]. any: can be cut in any direction.
    // BeatmapObjectsInstaller: Pro Mode only replaces the prefab of the normal notes, chain heads
    // keep their own (BurstSliderHeadNote, without NoteBigCuttableColliderSize).
    pub fn note_boxes(&self, frame_move: f32, any: bool, chain_head: bool) -> (NoteBoxDef, NoteBoxDef) {
        let s = self.box_scale();

        if !self.pro_mode || chain_head {
            let big = if any && !chain_head { NOTE_BIG_BOX.squared() } else { NOTE_BIG_BOX };
            return (big.scaled(s), NOTE_SMALL_BOX.scaled(s));
        }

        // ProModeTrailingCollidersController: the trailing boxes are spread over the movement
        // of the frame minus the box depth behind the note (none, if it moved less).
        let small = PRO_SMALL_BOX.scaled(s);
        let trail = frame_move - small.half[1] * 2.0;
        let small = if trail > 0.0 {
            NoteBoxDef {
                center: [small.center[0], small.center[1] + trail * 0.5, small.center[2]],
                half: [small.half[0], small.half[1] + trail * 0.5, small.half[2]],
            }
        } else {
            small
        };

        (PRO_BIG_BOX.scaled(s), small)
    }
}

// Beat Saber: BombNote/Mesh (sphere collider).
pub const BOMB_RADIUS: f32 = 0.18; // [m]

// Radius of the notes and chain links for the order of the cuts (Beat Saber: BoxCuttableBySaber.
// RefreshRadius in Awake: the largest coordinate of the world bounds of the big collider, its center
// is 1 m above the origin of the prefab).
pub const NOTE_CUT_RADIUS: f32 = 1.25; // [m]
pub const LINK_CUT_RADIUS: f32 = 1.1; // [m]

// Order of the objects cut by a saber in the same frame (Beat Saber: NoteCutter.Cut): squared distance
// to the previous blade top minus the squared radius, the smallest first.
pub fn cut_order(prev_top: &V3, pos: &V3, radius: f32) -> f32 {
    (prev_top - pos).magnitude2() - radius * radius
}

pub const SABER_LEN: f32 = 1.0; // [m] (Beat Saber: blade bottom at the saber origin, top at 1 m)

const CUT_ANGLE_TOLERANCE: f32 = 60.0; // [deg]
const MIN_BLADE_SPEED: f32 = 2.0; // [m/s]
const SABER_CLASH_DIST: f32 = 0.08; // [m]
const SABER_CLASH_DELAY: f32 = 0.1; // [s]

// Beat Saber: the HapticPresetSO assets of the gameplay (maincore/sharedassets bundles):
// HitNoteHapticPreset (also for notes with arcs), HitNoteBadCutHapticPreset, HitBombHapticPreset,
// HitChainHeadHapticPreset, HitChainLinkHapticPreset, ArcSaberHapticPreset, ObstacleSaberHapticPreset
// and ClashSaberHapticPreset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HapticPreset {
    HitNote,
    BadCut,
    Bomb,
    ChainHead,
    ChainLink,
    Arc,
    Obstacle,
    Clash,
}

impl HapticPreset {
    const COUNT: usize = 8;

    // Duration [s], strength, continuous.
    fn values(self) -> (f32, f32, bool) {
        match self {
            Self::HitNote | Self::BadCut | Self::Bomb | Self::ChainHead | Self::ChainLink => (0.13, 1.0, false),
            Self::Arc | Self::Obstacle | Self::Clash => (0.01, 0.75, true),
        }
    }
}

const RUMBLE_CONTINUOUS_PULSE: f32 = 1.0 / 60.0; // [s]

// Rumble of a controller (Beat Saber: RumbleHapticFeedbackPlayer): every frame the strongest of the
// played presets is sent as a pulse, so the cut of a note is felt also while the saber follows an arc.
#[derive(Clone, Default)]
pub struct Rumble {
    end_times: [Option<f32>; HapticPreset::COUNT], // [s] Active presets
}

impl Rumble {
    pub fn play(&mut self, preset: HapticPreset, time: f32) {
        self.end_times[preset as usize] = Some(time + preset.values().0);
    }

    // Beat Saber: LateUpdate, the pulse of this frame (duration [s], strength).
    pub fn update(&mut self, time: f32) -> Option<(f32, f32)> {
        use HapticPreset::*;

        let mut pulse: Option<(f32, f32)> = None;

        for preset in [HitNote, BadCut, Bomb, ChainHead, ChainLink, Arc, Obstacle, Clash] {
            let (_, strength, continuous) = preset.values();

            let Some(end_time) = self.end_times[preset as usize] else {
                continue;
            };

            // Weaker ones wait, a continuous one is only played in the frame it is chosen.
            if pulse.is_some_and(|(_, max)| strength < max) {
                continue;
            }

            if continuous {
                self.end_times[preset as usize] = None;
                pulse = Some((RUMBLE_CONTINUOUS_PULSE, strength));
            } else if end_time < time {
                self.end_times[preset as usize] = None;
            } else {
                pulse = Some((end_time - time, strength));
            }
        }

        pulse
    }
}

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

    // The pre-swing and the post-swing are rated, if their score depends on the swing (Beat Saber:
    // CutScoreBuffer.Init: max > 0 and min != max).
    fn rate_before(&self) -> bool {
        self.before.1 > 0 && self.before.0 != self.before.1
    }

    fn rate_after(&self) -> bool {
        self.after.1 > 0 && self.after.0 != self.after.1
    }

    fn has_swing(&self) -> bool {
        self.rate_before() || self.rate_after()
    }

    // Beat Saber: NoteScoreDefinition.executionOrder (the maximum cut score), the order of scoring
    // elements with the same note time.
    fn execution_order(&self) -> u32 {
        self.max()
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

    // Beat Saber: the cut point of a bomb (BombNoteController.HandleWasCutBySaber).
    pub fn center(&self) -> V3 {
        self.center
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
    pub fn calc_cut_info(&self, note_pos: &V3, note_rot: &Quaternion<f32>, any: bool, saber_type_ok: bool, cut_angle_tolerance: f32) -> CutInfo {
        // Note space: x lateral, y depth, z along the arrow (the arrow points to -z).

        let v = note_rot.conjugate() * self.cut_dir;

        let stab = v.y.abs() > v.x.abs() * 10.0 && v.y.abs() > v.z.abs() * 10.0;
        let angle = v.z.atan2(v.x).to_degrees(); // -90: in the direction of the arrow.
        let direction_ok = any || !stab && angle > -90.0 - cut_angle_tolerance && angle < -90.0 + cut_angle_tolerance;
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

// Beat Saber SaberClashEffect.LateUpdate: the effect position, 0.04 m from the clashing point
// towards the camera.
pub fn clash_effect_pos(point: V3, camera_pos: V3) -> V3 {
    const OFFSET: f32 = 0.04; // [m]

    let to_camera = camera_pos - point;
    let dist = to_camera.magnitude();

    if dist > 1.0e-6 { point + to_camera * (OFFSET / dist) } else { point }
}

// Hit sound volumes of Beat Saber (NoteCutSoundEffect prefab and MainAudioMixer group SFX:
// -0.227 dB): before the cut the volume follows the saber speed, after a good cut it is
// _goodCutVolume, after a bad cut _badCutVolume.
pub const SFX_GAIN: f32 = 0.9742;
pub const GOOD_CUT_VOLUME: f32 = 0.5 * SFX_GAIN;
pub const BAD_CUT_VOLUME: f32 = 0.9 * SFX_GAIN;
// Beat Saber: BombCutSoundEffectManager._volume (bomb cut sound, one of the BadCut clips).
pub const BOMB_CUT_VOLUME: f32 = 1.0 * SFX_GAIN;

// Beat Saber: NoteCutSoundEffect._speedToVolumeCurve (0 below 1.5 m/s, 1 above 4 m/s).
pub fn speed_to_volume(speed: f32) -> f32 {
    let t = ((speed - 1.5) / 2.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Swing rating of a cut (Beat Saber: SaberSwingRatingCounter). The rating is finished,
// when the blade top crossed the plane through the note center and the post-swing is
// complete, or after 0.4 s.
pub struct SwingRatingCounter {
    rate_before: bool,
    rate_after: bool,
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
    // Beat Saber: SaberSwingRatingCounter.Init. A rating that isn't rated (fixed part of the
    // score) is 1.
    fn new(movement: &SaberMovement, note_pos: &V3, note_rot: &Quaternion<f32>, rate_before: bool, rate_after: bool) -> Self {
        let last = *movement.last().expect("Blade sample missing");

        let mut counter = Self {
            rate_before,
            rate_after,
            cut_plane_normal: last.normal,
            cut_time: last.time,
            before_rating: if rate_before { movement.compute_swing_rating(None) } else { 1.0 },
            after_rating: if rate_after { 0.0 } else { 1.0 },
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

        // Done after 0.4 s, or when the plane was cut and the post-swing isn't rated or complete.
        if new.time - self.cut_time > SWING_RATING_TIME || self.plane_was_cut && (!self.rate_after || self.after_rating >= 1.0) {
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

            if self.rate_before {
                self.before_rating = movement.compute_swing_rating(Some(angle_before));
            }

            if self.rate_after {
                self.after_rating = after_cut_step_rating(angle_after, 0.0).min(1.0);
            }

            self.plane_was_cut = true;
        } else {
            let normal_diff = angle_deg(&new.normal, &self.cut_plane_normal);

            if normal_diff > 90.0 {
                self.finished = true;
                return;
            }

            if self.rate_after {
                self.after_rating = (self.after_rating + after_cut_step_rating(new.angle, normal_diff)).min(1.0);
            }
        }
    }
}

// Beat Saber: CutScoreBuffer. Returns the score and if the accuracy score is the maximum
// (FlyingScoreEffect.InitAndPresent, also for chain links with 0 of 0).
fn calc_cut_score(def: &ScoreDef, before_rating: f32, after_rating: f32, center_dist: f32) -> (u32, bool) {
    let lerp = |(min, max): (u32, u32), rating: f32| min as f32 + (max as f32 - min as f32) * rating;

    let before = round_to_int(lerp(def.before, before_rating));
    let after = round_to_int(lerp(def.after, after_rating));
    let acc = round_to_int(def.center_dist as f32 * (1.0 - (center_dist / MAX_CENTER_DIST).clamp(0.0, 1.0)));

    (before + after + acc + def.fixed, acc == def.center_dist)
}

// Beat Saber: ScoreController.LateUpdate. A scoring element gets its multiplier, when its note
// time is less than the song time + 0.15 s, or not later than the earliest spawned note that has
// no scoring element yet (the elements are processed in the order of the note times).
const SCORING_TIME_AHEAD: f32 = 0.15; // [s]

// Beat Saber: BadCutScoringElement and MissScoringElement.executionOrder (after the good cuts).
const ORDER_FAILED: u32 = 100_000;

// Beat Saber: ObstacleController.ManualUpdate, _passedAvoidedMarkTime = end of the wall + 0.15 s.
// After it the head in the wall doesn't count anymore (PlayerHeadAndObstacleInteraction.
// RefreshIntersectingObstacles: hasPassedAvoidedMark).
const OBSTACLE_AVOIDED_MARK_OFFSET: f32 = 0.15; // [s]

// Does the head in the wall count (combo break, energy drain)? ts_end: the end of the wall
// reaches the player.
pub fn obstacle_counts_for_head(audio_ts: f32, ts_end: f32) -> bool {
    audio_ts < ts_end + OBSTACLE_AVOIDED_MARK_OFFSET
}

// Beat Saber: NoteJump._missedTime = note time + 0.15 s. After it the note can't be cut anymore
// and counts as missed (GameNoteController.NoteDidPassMissedMarker).
pub const MISSED_TIME_OFFSET: f32 = 0.15; // [s]

// Beat Saber: ScoreMultiplierCounter.MultiplierEventType.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MultiplierEvent {
    Positive,
    Neutral,
    Negative,
}

// Beat Saber: ScoreMultiplierCounter. x1, x2, x4, x8: 2, 4, 8 positive events to reach the next
// multiplier, a negative event halves it (and resets the progress).
#[derive(Clone, Copy)]
pub struct MultiplierCounter {
    pub multiplier: u32,
    pub progress: u32,
    pub max_progress: u32,
}

impl MultiplierCounter {
    pub fn new() -> Self {
        Self {
            multiplier: 1,
            progress: 0,
            max_progress: 2,
        }
    }

    // Returns if the multiplier or the progress changed.
    pub fn process(&mut self, event: MultiplierEvent) -> bool {
        match event {
            MultiplierEvent::Positive => {
                if self.multiplier >= 8 {
                    return false;
                }

                let mut changed = false;

                if self.progress < self.max_progress {
                    self.progress += 1;
                    changed = true;
                }

                if self.progress >= self.max_progress {
                    self.multiplier *= 2;
                    self.progress = 0;
                    self.max_progress = self.multiplier * 2;
                    changed = true;
                }

                changed
            },
            MultiplierEvent::Neutral => false,
            MultiplierEvent::Negative => {
                let mut changed = false;

                if self.progress > 0 {
                    self.progress = 0;
                    changed = true;
                }

                if self.multiplier > 1 {
                    self.multiplier /= 2;
                    self.max_progress = self.multiplier * 2;
                    changed = true;
                }

                changed
            },
        }
    }

    // Beat Saber: ScoreMultiplierCounter.normalizedProgress (at x8 the progress stays 0, the
    // ring of the HUD is empty).
    pub fn fraction(&self) -> f32 {
        self.progress as f32 / self.max_progress as f32
    }
}

enum ElementState {
    // Good cut, the swing rating continues (Beat Saber: CutScoreBuffer).
    Rating {
        saber: usize,
        counter: SwingRatingCounter,
        center_dist: f32,
        cut_time: f32,
        score: u32, // Current score
    },
    Finished {
        cut_score: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ElementKind {
    GoodCut,
    BadCut,
    Miss,
    Bomb, // Cut
    BombMissed,
}

// Beat Saber: ScoringElement (GoodCutScoringElement, BadCutScoringElement, MissScoringElement).
struct ScoringElement {
    kind: ElementKind,
    id: Option<u32>, // Good cuts (flying score).
    note_time: f32,
    order: u32, // Beat Saber: ScoringElement.executionOrder (elements with the same note time).
    event: MultiplierEvent,
    would_be_event: MultiplierEvent, // For the maximum score.
    max_cut_score: u32,
    def: ScoreDef,
    state: ElementState,
    multiplier: u32,
    max_multiplier: u32,
}

impl ScoringElement {
    fn is_finished(&self) -> bool {
        matches!(self.state, ElementState::Finished { .. })
    }
}

// Score of a good cut, changed by its swing rating (Beat Saber: CutScoreBuffer, didChange and
// didFinish event).
pub struct CutScoreChange {
    pub id: u32,
    pub score: u32,
    pub max_score: u32,
}

// Unity: Mathf.Approximately.
fn approximately(a: f32, b: f32) -> bool {
    (b - a).abs() < f32::max(1.0e-6 * f32::max(a.abs(), b.abs()), f32::EPSILON * 8.0)
}

// Score, combo, multiplier and energy like in Beat Saber.
pub struct Scoring {
    pub score: u32, // Multiplied score of the finished elements.
    pub max_score: u32, // Immediate maximum multiplied score.
    pub combo: u32,
    pub max_combo: u32,
    pub combo_broken: bool, // Beat Saber: ComboController.comboBreakingEventHappenedEvent
    pub multiplier: u32,
    counter: MultiplierCounter,
    max_counter: MultiplierCounter,
    pub energy: f32,
    pub reached_zero_energy: bool,
    next_frame_energy_change: f32,
    battery_lives: u32, // Beat Saber energy type "battery" (1 Leben, 4 Leben), 0: energy bar.
    modifiers: crate::modifiers::ModifierSet,
    pub good_cuts: u32,
    pub bad_cuts: u32,
    pub misses: u32,
    pub bomb_hits: u32, // Beat Saber: BombExecutionRating NotGood.
    pub obstacle_hits: u32, // Beat Saber: ObstacleExecutionRating NotGood (head entered a wall).
    level_max_score: u32, // Maximum multiplied score of the whole level (0: unknown).
    next_id: u32,
    note_times: Vec<f32>, // Spawned notes without a scoring element, sorted.
    without_multiplier: Vec<ScoringElement>, // Sorted by the note time.
    with_multiplier: Vec<ScoringElement>,
}

impl Scoring {
    pub fn new() -> Self {
        Self {
            score: 0,
            max_score: 0,
            combo: 0,
            max_combo: 0,
            combo_broken: false,
            multiplier: 1,
            counter: MultiplierCounter::new(),
            max_counter: MultiplierCounter::new(),
            energy: ENERGY_START,
            reached_zero_energy: false,
            next_frame_energy_change: 0.0,
            battery_lives: 0,
            modifiers: crate::modifiers::ModifierSet::default(),
            good_cuts: 0,
            bad_cuts: 0,
            misses: 0,
            bomb_hits: 0,
            obstacle_hits: 0,
            level_max_score: 0,
            next_id: 0,
            note_times: Vec::new(),
            without_multiplier: Vec::new(),
            with_multiplier: Vec::new(),
        }
    }

    pub fn battery_lives(&self) -> u32 {
        self.battery_lives
    }

    // Multiplier progress 0..1 (for the HUD).
    pub fn get_multiplier_fraction(&self) -> f32 {
        self.counter.fraction()
    }

    // Modifiers of the level (Beat Saber: GameplayModifiers). "1 Leben" (instaFail) and
    // "4 Leben" use the battery energy (GameEnergyCounter: energy type battery, start energy 1).
    pub fn set_modifiers(&mut self, modifiers: crate::modifiers::ModifierSet) {
        self.battery_lives = modifiers.battery_lives();

        if self.battery_lives > 0 {
            self.energy = 1.0;
        }

        self.modifiers = modifiers;
    }

    // Maximum multiplied score of the level (Beat Saber: ScoreModel.ComputeMaxMultipliedScoreForBeatmap):
    // the notes and chain links (note time, maximum cut score) in the order of their times (same
    // time: by the maximum cut score), all with the best multiplier. Bombs don't count.
    pub fn set_level_notes(&mut self, notes: &[(f32, u32)]) {
        self.level_max_score = level_max_score(notes);
    }

    // Beat Saber: ScoreController.HandleNoteWasSpawned (notes, chain links and bombs).
    pub fn note_spawned(&mut self, note_time: f32) {
        let index = self.note_times.partition_point(|&t| t <= note_time);
        self.note_times.insert(index, note_time);
    }

    fn remove_note_time(&mut self, note_time: f32) {
        if let Some(index) = self.note_times.iter().position(|&t| approximately(t, note_time)) {
            self.note_times.remove(index);
        }
    }

    fn add_element(&mut self, element: ScoringElement) {
        self.remove_note_time(element.note_time);

        // Sorted like Beat Saber's ScoringElement.CompareTo: note time, then execution order.
        let index = self.without_multiplier.partition_point(|e| e.note_time < element.note_time || e.note_time == element.note_time && e.order <= element.order);
        self.without_multiplier.insert(index, element);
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

    // Note events change the energy at the end of the frame, all together (Beat Saber:
    // GameEnergyCounter._nextFrameEnergyChange): with the battery, several misses in the same
    // frame cost one life.
    fn add_energy_change(&mut self, delta: f32) {
        self.next_frame_energy_change += delta;
    }

    fn break_combo(&mut self) {
        self.combo = 0;
        self.combo_broken = true;
    }

    // Good cut: the swing rating continues with the next blade samples. Returns the id of
    // the cut and the current (not yet final) score. Without swing rating (e.g. chain links),
    // the score is final.
    #[expect(clippy::too_many_arguments)]
    pub fn good_cut(&mut self, saber: usize, movement: &SaberMovement, note_pos: &V3, note_rot: &Quaternion<f32>, center_dist: f32, time: f32, note_time: f32, def: &ScoreDef) -> (u32, u32, bool) {
        self.combo += 1;
        self.max_combo = self.max_combo.max(self.combo);
        self.add_energy_change(if def.link { ENERGY_LINK_GOOD_CUT } else { ENERGY_GOOD_CUT });

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);

        let (state, score, acc_max) = if !def.has_swing() || movement.last().is_none() {
            let (score, acc_max) = calc_cut_score(def, 0.0, 0.0, center_dist);
            (ElementState::Finished { cut_score: score }, score, acc_max)
        } else {
            let counter = SwingRatingCounter::new(movement, note_pos, note_rot, def.rate_before(), def.rate_after());
            let (score, acc_max) = calc_cut_score(def, counter.before_rating, counter.after_rating, center_dist);

            (
                ElementState::Rating {
                    saber,
                    counter,
                    center_dist,
                    cut_time: time,
                    score,
                },
                score,
                acc_max,
            )
        };

        self.add_element(ScoringElement {
            kind: ElementKind::GoodCut,
            id: Some(id),
            note_time,
            order: def.execution_order(),
            event: MultiplierEvent::Positive,
            would_be_event: MultiplierEvent::Positive,
            max_cut_score: def.max(),
            def: *def,
            state,
            multiplier: 1,
            max_multiplier: 1,
        });

        (id, score, acc_max)
    }

    fn add_failed_element(&mut self, kind: ElementKind, def: &ScoreDef, note_time: f32) {
        self.add_element(ScoringElement {
            kind,
            id: None,
            note_time,
            order: ORDER_FAILED,
            event: MultiplierEvent::Negative,
            would_be_event: MultiplierEvent::Positive,
            max_cut_score: def.max(),
            def: *def,
            state: ElementState::Finished { cut_score: 0 },
            multiplier: 1,
            max_multiplier: 1,
        });
    }

    // Bad cut: wrong saber, wrong direction or too slow (Beat Saber: BadCutScoringElement).
    pub fn bad_cut_def(&mut self, def: &ScoreDef, note_time: f32) {
        self.break_combo();
        self.add_energy_change(if def.link { ENERGY_LINK_BAD_CUT } else { ENERGY_BAD_CUT });
        self.add_failed_element(ElementKind::BadCut, def, note_time);
    }

    // Beat Saber: MissScoringElement.
    pub fn miss_def(&mut self, def: &ScoreDef, note_time: f32) {
        self.break_combo();
        self.add_energy_change(if def.link { ENERGY_LINK_MISS } else { ENERGY_MISS });
        self.add_failed_element(ElementKind::Miss, def, note_time);
    }

    // A bomb was cut (Beat Saber: scoring type NoScore, multiplier event negative, no maximum
    // score, energy -0.15).
    pub fn bomb(&mut self, note_time: f32) {
        self.break_combo();
        self.add_energy_change(ENERGY_BOMB);

        self.add_element(ScoringElement {
            kind: ElementKind::Bomb,
            id: None,
            note_time,
            order: ORDER_FAILED,
            event: MultiplierEvent::Negative,
            would_be_event: MultiplierEvent::Neutral,
            max_cut_score: 0,
            def: ScoreDef::NORMAL,
            state: ElementState::Finished { cut_score: 0 },
            multiplier: 1,
            max_multiplier: 1,
        });
    }

    // A bomb passed the player: nothing changes (Beat Saber: neutral miss element, no combo
    // break, no energy).
    pub fn bomb_missed(&mut self, note_time: f32) {
        self.add_element(ScoringElement {
            kind: ElementKind::BombMissed,
            id: None,
            note_time,
            order: ORDER_FAILED,
            event: MultiplierEvent::Neutral,
            would_be_event: MultiplierEvent::Neutral,
            max_cut_score: 0,
            def: ScoreDef::NORMAL,
            state: ElementState::Finished { cut_score: 0 },
            multiplier: 1,
            max_multiplier: 1,
        });
    }

    // The head entered obstacles (Beat Saber: ComboController and ScoreController,
    // headDidEnterObstaclesEvent): combo break, the multiplier is decreased at once.
    pub fn head_entered_obstacles(&mut self) {
        self.obstacle_hits += 1;
        self.counter.process(MultiplierEvent::Negative);
        self.multiplier = self.counter.multiplier;
        self.break_combo();
    }

    // Head inside an obstacle (Beat Saber: GameEnergyCounter.LateUpdate, -1.3 per second,
    // directly, with the battery every frame costs a life).
    pub fn obstacle(&mut self, dt: f32) {
        self.change_energy(ENERGY_OBSTACLE * dt);
    }

    // A new blade sample of the saber was added.
    pub fn process_blade_sample(&mut self, saber: usize, movement: &SaberMovement) {
        let (Some(new), Some(prev)) = (movement.last().copied(), movement.prev().copied()) else {
            return;
        };

        for element in self.without_multiplier.iter_mut().chain(self.with_multiplier.iter_mut()) {
            if let ElementState::Rating { saber: s, counter, .. } = &mut element.state && *s == saber {
                counter.process(&new, &prev, true, movement);
            }
        }
    }

    // End of the frame: energy changes of the frame, finished swing ratings, multipliers and
    // score. time: game time [s], song_time: song time [s]. Returns the cuts whose score
    // was changed by their swing rating in this frame.
    pub fn update(&mut self, time: f32, song_time: f32) -> Vec<CutScoreChange> {
        // Energy (Beat Saber: GameEnergyCounter.LateUpdate).

        if !approximately(self.next_frame_energy_change, 0.0) {
            let delta = self.next_frame_energy_change;
            self.change_energy(delta);
        }

        self.next_frame_energy_change = 0.0;

        // Swing ratings (Beat Saber: CutScoreBuffer, finished after the post-swing or after
        // 0.4 s; without blade samples, e.g. saber not tracked, after the rating time).

        let mut changes = Vec::new();

        for element in self.without_multiplier.iter_mut().chain(self.with_multiplier.iter_mut()) {
            let ElementState::Rating { counter, center_dist, cut_time, score: current, .. } = &mut element.state else {
                continue;
            };

            let (score, _) = calc_cut_score(&element.def, counter.before_rating, counter.after_rating, *center_dist);

            if score != *current {
                *current = score;

                if let Some(id) = element.id {
                    changes.push(CutScoreChange {
                        id,
                        score,
                        max_score: element.max_cut_score,
                    });
                }
            }

            if counter.finished || time - *cut_time > SWING_RATING_TIME + 0.1 {
                element.state = ElementState::Finished { cut_score: score };
            }
        }

        // Multipliers in the order of the note times (Beat Saber: ScoreController.LateUpdate).

        let earliest = self.note_times.first().copied().unwrap_or(f32::MAX);
        let limit = song_time + SCORING_TIME_AHEAD;
        let count = self.without_multiplier.iter().take_while(|e| e.note_time < limit || e.note_time <= earliest).count();

        for mut element in self.without_multiplier.drain(..count) {
            self.counter.process(element.event);

            if element.would_be_event == MultiplierEvent::Positive {
                self.max_counter.process(MultiplierEvent::Positive);
            }

            element.multiplier = self.counter.multiplier;
            element.max_multiplier = self.max_counter.multiplier;
            self.with_multiplier.push(element);
        }

        self.multiplier = self.counter.multiplier;

        // Score of the finished elements.

        let mut i = 0;

        while i < self.with_multiplier.len() {
            let element = &self.with_multiplier[i];

            if !element.is_finished() {
                i += 1;
                continue;
            }

            // The results count the finished elements (BeatmapObjectExecutionRatingsRecorder.
            // HandleScoringForNoteDidFinish).
            match element.kind {
                ElementKind::GoodCut => self.good_cuts += 1,
                ElementKind::BadCut => self.bad_cuts += 1,
                ElementKind::Miss => self.misses += 1,
                ElementKind::Bomb => self.bomb_hits += 1,
                ElementKind::BombMissed => (),
            }

            if element.max_cut_score > 0 {
                let ElementState::Finished { cut_score } = element.state else {
                    unreachable!()
                };

                self.score += cut_score * element.multiplier;
                self.max_score += element.max_cut_score * element.max_multiplier;
            }

            self.with_multiplier.remove(i);
        }

        changes
    }

    // Total multiplier of the modifiers (Beat Saber: GameplayModifiersModelSO.GetTotalMultiplier,
    // No Fail counts after the energy reached zero).
    fn total_multiplier(&self, no_fail: bool) -> f32 {
        self.modifiers.total_multiplier(no_fail && self.reached_zero_energy)
    }

    // Beat Saber: ScoreModel.GetModifiedScoreForGameplayModifiersScoreMultiplier.
    fn modified(score: u32, multiplier: f32) -> u32 {
        (score as f32 * multiplier).floor().max(0.0) as u32
    }

    // Score with the modifiers.
    pub fn get_modified_score(&self, no_fail: bool) -> u32 {
        Self::modified(self.score, self.total_multiplier(no_fail))
    }

    pub fn get_max_modified_score(&self, no_fail: bool) -> u32 {
        Self::modified(self.max_score, self.total_multiplier(no_fail))
    }

    // Relative score [0..1] and rank of the HUD (Beat Saber: RelativeScoreAndImmediateRankCounter):
    // multiplied score / immediate maximum, the rank of the score with the immediate maximum, SSS
    // is shown as SS. Before the first score: 100 % and the maximum rank of the modifiers
    // (RankModelHelper.MaxRankForGameplayModifiers).
    pub fn get_rank(&self, no_fail: bool) -> (f32, &'static str) {
        let hud_rank = |rank: &'static str| if rank == "SSS" { "SS" } else { rank };

        if self.max_score == 0 {
            return (1.0, hud_rank(self.modifiers.max_rank()));
        }

        let relative = self.score as f32 / self.max_score as f32;
        let max_modified = self.get_max_modified_score(no_fail);
        let rank = crate::modifiers::rank_for_score(self.score as i64, self.get_modified_score(no_fail) as i64, self.max_score as i64, max_modified as i64);

        (relative, hud_rank(rank))
    }

    // Rank of the level (Beat Saber: LevelCompletionResultsHelper.Create): the score against the
    // maximum of the whole level.
    pub fn get_result_rank(&self, no_fail: bool) -> &'static str {
        let max = self.get_level_max_score();
        let max_modified = Self::modified(max, self.total_multiplier(no_fail));

        crate::modifiers::rank_for_score(self.score as i64, self.get_modified_score(no_fail) as i64, max as i64, max_modified as i64)
    }

    // Maximum multiplied score of the level (the immediate maximum, if unknown).
    pub fn get_level_max_score(&self) -> u32 {
        if self.level_max_score > 0 { self.level_max_score } else { self.max_score }
    }

    // Beat Saber: LevelCompletionResultsHelper.Create, no bad cuts, misses, bomb hits and walls
    // hit by the head (and a level with notes).
    pub fn is_full_combo(&self, no_fail: bool) -> bool {
        let max_modified = Self::modified(self.get_level_max_score(), self.total_multiplier(no_fail));
        self.bad_cuts == 0 && self.misses == 0 && self.bomb_hits == 0 && self.obstacle_hits == 0 && max_modified > 0
    }
}

// Beat Saber: ScoreModel.ComputeMaxMultipliedScoreForBeatmap (notes: note time, maximum cut score).
pub fn level_max_score(notes: &[(f32, u32)]) -> u32 {
    let mut notes = notes.to_vec();
    notes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut counter = MultiplierCounter::new();
    let mut max = 0;

    for (_, cut_score) in notes {
        counter.process(MultiplierEvent::Positive);
        max += cut_score * counter.multiplier;
    }

    max
}

// Arcs (Beat Saber: SliderController, SliderIntensityEffect with the values of the slider
// prefabs ShortSlider/MediumSlider/LongSlider, SliderMovement). The color of an arc is its note
// color times core intensity times effect intensity times the arc visibility:
//
// - Core intensity: the head intensity (long arcs, lasting at least the half jump duration: 0.5,
//   short ones: 1.0) until the head reaches the player, then lerped to the tail intensity (1.5)
//   until the tail reaches the player.
// - Effect intensity: 1 for arcs with a note at the head, 0 for arcs without. A bad cut or a miss
//   of the head note (same color and position, SliderController.IsNoteStartOfThisSlider) starts
//   the dip: 1 -> 0 in 0.3 s (OutQuad), 0 for 1 s, then 0 -> 1 (linear) in the rest of the arc
//   (at least 0.1 s). An arc without head note starts the fade in (0 -> 1 in the same time)
//   when its head passes the player.
// - Saber attraction: after a good cut of the head note, or when the fade in of the dip or of an
//   arc without head note starts, until the tail passes the player. While attracting, the
//   interaction value (haptics) is core times effect intensity.

pub const ARC_LONG_HEAD_INTENSITY: f32 = 0.5;
pub const ARC_SHORT_HEAD_INTENSITY: f32 = 1.0;
pub const ARC_TAIL_INTENSITY: f32 = 1.5;
pub const ARC_FADE_OUT_DURATION: f32 = 0.3; // [s]
pub const ARC_STAY_OFF_DURATION: f32 = 1.0; // [s]
pub const ARC_MIN_FADE_IN_DURATION: f32 = 0.1; // [s]
// Beat Saber: SliderIntensityEffect.InitData.sliderColorIntensity of the arc visibility (None 0,
// Low 0.5, Standard 1, High 1.5), default Standard (PlayerSpecificSettings).
pub const ARC_VISIBILITY_INTENSITY: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ease {
    Linear,
    OutQuad,
}

impl Ease {
    // Beat Saber: Interpolation.Interpolate (EaseType 1: Linear, 6: OutQuad).
    fn apply(self, t: f32) -> f32 {
        match self {
            Ease::Linear => t,
            Ease::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct FadeElement {
    ease: Ease,
    start: f32,
    end: f32,
    duration: f32,
    attract_on_start: bool, // Start callback: SliderController.HandleFadeInDidStart
}

pub struct ArcIntensity {
    head_intensity: f32,
    duration: f32, // [s] From the head to the tail
    core: f32,
    effect: f32,
    fades: Vec<FadeElement>,
    fade_index: usize,
    fade_start_opt: Option<f32>, // Song time, when the current element started
    attracting: bool,
    has_head_note: bool,
    head_passed: bool,
    tail_passed: bool,
    // SliderIntensityEffect.InitData: sliderColorIntensity of "Arc-Sichtbarkeit" and hapticFeedback
    // (1 with "Haptisches Arc-Feedback" and visible arcs, else 0).
    color_factor: f32,
    haptic_factor: f32,
}

impl ArcIntensity {
    pub fn new(duration: f32, half_jump_duration: f32, has_head_note: bool) -> Self {
        let head_intensity = if duration < half_jump_duration { ARC_SHORT_HEAD_INTENSITY } else { ARC_LONG_HEAD_INTENSITY };

        Self {
            head_intensity,
            duration,
            core: head_intensity,
            effect: if has_head_note { 1.0 } else { 0.0 },
            fades: Vec::new(),
            fade_index: 0,
            fade_start_opt: None,
            attracting: false,
            has_head_note,
            head_passed: false,
            tail_passed: false,
            color_factor: ARC_VISIBILITY_INTENSITY,
            haptic_factor: 1.0,
        }
    }

    // SliderIntensityEffect.InitData(arcVisibility, arcsHapticFeedback): visibility None/Low/
    // Standard/High gives the color intensity 0/0.5/1/1.5, the haptics only with visible arcs.
    pub fn with_settings(mut self, visibility_factor: f32, haptic_feedback: bool) -> Self {
        self.color_factor = visibility_factor;
        self.haptic_factor = if haptic_feedback && visibility_factor > 0.0 { 1.0 } else { 0.0 };
        self
    }

    fn fade_in_duration(&self) -> f32 {
        (self.duration - ARC_FADE_OUT_DURATION - ARC_STAY_OFF_DURATION).max(ARC_MIN_FADE_IN_DURATION)
    }

    fn start_fades(&mut self, fades: Vec<FadeElement>, song_time: f32) {
        self.fades = fades;
        self.fade_index = 0;
        self.fade_start_opt = None;
        self.process_fades(song_time);
    }

    // Beat Saber: SliderIntensityEffect.ProcessEffectCoroutine (an element ends in the first frame
    // after its duration, the next one starts in the same frame).
    fn process_fades(&mut self, song_time: f32) {
        while self.fade_index < self.fades.len() {
            let fade = self.fades[self.fade_index];

            let start = match self.fade_start_opt {
                Some(start) => start,
                None => {
                    if fade.attract_on_start {
                        self.attracting = true;
                    }

                    self.fade_start_opt = Some(song_time);
                    song_time
                },
            };

            let elapsed = song_time - start;

            if elapsed < fade.duration {
                self.effect = fade.start + (fade.end - fade.start) * fade.ease.apply(elapsed / fade.duration);
                return;
            }

            self.fade_index += 1;
            self.fade_start_opt = None;
        }
    }

    // Beat Saber: SliderController.HandleNoteWasCut, HandleNoteWasMissed for the head note.
    pub fn head_cut(&mut self, good: bool, song_time: f32) {
        if good {
            self.attracting = true;
        } else {
            self.start_dip(song_time);
        }
    }

    pub fn head_missed(&mut self, song_time: f32) {
        self.start_dip(song_time);
    }

    fn start_dip(&mut self, song_time: f32) {
        let fade_in = self.fade_in_duration();

        self.start_fades(vec![
            FadeElement { ease: Ease::OutQuad, start: 1.0, end: 0.0, duration: ARC_FADE_OUT_DURATION, attract_on_start: false },
            FadeElement { ease: Ease::Linear, start: 0.0, end: 0.0, duration: ARC_STAY_OFF_DURATION, attract_on_start: false },
            FadeElement { ease: Ease::Linear, start: 0.0, end: 1.0, duration: fade_in, attract_on_start: true },
        ], song_time);
    }

    // Per frame (SliderController.ManualUpdate, SliderMovement: the cut marks are passed, when
    // the head or the tail reaches the player).
    pub fn update(&mut self, song_time: f32, head_time: f32) {
        if !self.head_passed && song_time > head_time {
            self.head_passed = true;

            if !self.has_head_note {
                let fade_in = self.fade_in_duration();
                self.start_fades(vec![FadeElement { ease: Ease::Linear, start: 0.0, end: 1.0, duration: fade_in, attract_on_start: true }], song_time);
            }
        }

        if !self.tail_passed && song_time > head_time + self.duration {
            self.tail_passed = true;
            self.attracting = false;
        }

        let t = ((song_time - head_time) / self.duration).clamp(0.0, 1.0);
        self.core = self.head_intensity + (ARC_TAIL_INTENSITY - self.head_intensity) * t;

        self.process_fades(song_time);
    }

    pub fn color_intensity(&self) -> f32 {
        self.core * self.effect * self.color_factor
    }

    pub fn is_attracting(&self) -> bool {
        self.attracting
    }

    // Beat Saber: SliderController.saberInteractionParam (the haptics vibrate above 0.2).
    pub fn interaction(&self) -> f32 {
        if self.attracting { self.core * self.effect * self.haptic_factor } else { 0.0 }
    }
}

// Beat Saber: FixedUpdateVector3SmoothValue of SliderController (_closeInteractionSaberPosSmoothParam
// 4 of the prefabs): every fixed update (1/30 s, TimeManager of the game) the value moves 1/4 to
// the target, rendered between the last two fixed values.
pub const FIXED_STEP: f32 = 1.0 / 30.0; // [s]
const ARC_SABER_SMOOTH: f32 = 4.0;
const MAX_FIXED_STEPS: u32 = 9; // TimeManager: maximum allowed timestep 0.3 s

pub struct FixedSmoothV3 {
    prev: V3,
    cur: V3,
    acc: f32,
}

impl FixedSmoothV3 {
    pub fn new(start: V3) -> Self {
        Self {
            prev: start,
            cur: start,
            acc: 0.0,
        }
    }

    pub fn update(&mut self, target: V3, dt: f32) {
        self.acc += dt.max(0.0);
        let mut steps = 0;

        while self.acc >= FIXED_STEP {
            self.acc -= FIXED_STEP;
            steps += 1;

            if steps <= MAX_FIXED_STEPS {
                self.prev = self.cur;
                self.cur += (target - self.cur) / ARC_SABER_SMOOTH;
            }
        }
    }

    pub fn value(&self) -> V3 {
        self.prev + (self.cur - self.prev) * (self.acc / FIXED_STEP)
    }
}

// Beat Saber: SliderController.GetSaberInteractionPoint, 70 % along the blade.
pub fn saber_interaction_point(bottom: V3, top: V3) -> V3 {
    bottom + (top - bottom) * 0.7
}

#[cfg(test)]
mod tests {
    use super::*;
    use cgmath::{Deg, Rotation3};

    // A swing of the blade (pointing forward, along +y) through the note at the origin. The
    // blade moves from `from` to `to` (blade center, x and z) in 10 ms.
    fn swing(from: (f32, f32), to: (f32, f32), dt: f32) -> SaberMovement {
        let mut movement = SaberMovement::new();
        let blade = |(x, z): (f32, f32)| (V3::new(x, 0.5, z), V3::new(x, -0.5, z));

        let (top, bottom) = blade(from);
        movement.add(top, bottom, 0.0);
        let (top, bottom) = blade(to);
        movement.add(top, bottom, dt);

        movement
    }

    fn identity() -> Quaternion<f32> {
        Quaternion::from_angle_y(Deg(0.0))
    }

    fn cut_info(movement: &SaberMovement, rot: &Quaternion<f32>, any: bool, saber_ok: bool, tolerance: f32) -> CutInfo {
        let rect = CutRect::new(movement).unwrap();
        rect.calc_cut_info(&V3::new(0.0, 0.0, 0.0), rot, any, saber_ok, tolerance)
    }

    #[test]
    fn wrong_saber_is_a_bad_cut_in_the_small_box() {
        // Down cut through the center of a down note, with the saber of the other color.
        let movement = swing((0.0, 0.3), (0.0, -0.3), 0.01);
        let rect = CutRect::new(&movement).unwrap();
        let rot = identity();
        let pos = V3::new(0.0, 0.0, 0.0);

        assert!(rect.overlaps_box(&pos, &rot, &NOTE_BIG_BOX));
        assert!(rect.overlaps_box(&pos, &rot, &NOTE_SMALL_BOX));

        let info = rect.calc_cut_info(&pos, &rot, false, false, 60.0);
        assert!(info.direction_ok && info.speed_ok && !info.saber_type_ok);
        assert!(!info.is_good());

        let info = rect.calc_cut_info(&pos, &rot, false, true, 60.0);
        assert!(info.is_good());
    }

    #[test]
    fn wrong_saber_only_in_the_big_box_is_ignored() {
        // The blade passes 0.3 m beside the center: inside the big box (0.4), outside the small
        // box (0.175). Beat Saber: GameNoteController.HandleCut with allowBadCut = false.
        let movement = swing((0.3, 0.3), (0.3, -0.3), 0.01);
        let rect = CutRect::new(&movement).unwrap();
        let rot = identity();
        let pos = V3::new(0.0, 0.0, 0.0);

        assert!(rect.overlaps_box(&pos, &rot, &NOTE_BIG_BOX));
        assert!(!rect.overlaps_box(&pos, &rot, &NOTE_SMALL_BOX));
    }

    #[test]
    fn cut_direction_tolerance() {
        let rot = identity();

        // 50 degrees off the arrow: ok with 60 (normal), not with 40 (Strict Angles).
        let a = 50.0_f32.to_radians();
        let movement = swing((-0.3 * a.sin(), 0.3 * a.cos()), (0.3 * a.sin(), -0.3 * a.cos()), 0.01);
        assert!(cut_info(&movement, &rot, false, true, 60.0).direction_ok);
        assert!(!cut_info(&movement, &rot, false, true, 40.0).direction_ok);

        // 70 degrees off: wrong direction, dot notes accept any direction.
        let a = 70.0_f32.to_radians();
        let movement = swing((-0.3 * a.sin(), 0.3 * a.cos()), (0.3 * a.sin(), -0.3 * a.cos()), 0.01);
        assert!(!cut_info(&movement, &rot, false, true, 60.0).direction_ok);
        assert!(cut_info(&movement, &rot, true, true, 60.0).direction_ok);

        // Up cut on a down note.
        let movement = swing((0.0, -0.3), (0.0, 0.3), 0.01);
        assert!(!cut_info(&movement, &rot, false, true, 60.0).direction_ok);

        // The note rotated by 90 degrees (arrow to the side): the down cut is wrong.
        let rot = Quaternion::from_angle_y(Deg(90.0));
        let movement = swing((0.0, 0.3), (0.0, -0.3), 0.01);
        assert!(!cut_info(&movement, &rot, false, true, 60.0).direction_ok);
    }

    #[test]
    fn min_blade_speed() {
        let rot = identity();

        let movement = swing((0.0, 0.3), (0.0, -0.3), 0.01);
        assert!(cut_info(&movement, &rot, false, true, 60.0).speed_ok);

        // Slow: 0.6 m in 1 s, smoothed blade speed below 2 m/s.
        let movement = swing((0.0, 0.3), (0.0, -0.3), 1.0);
        assert!(!cut_info(&movement, &rot, false, true, 60.0).speed_ok);
    }

    #[test]
    fn multiplier_counter() {
        let mut counter = MultiplierCounter::new();
        let mut steps = Vec::new();

        for _ in 0..16 {
            counter.process(MultiplierEvent::Positive);
            steps.push(counter.multiplier);
        }

        // 2 hits to x2, 4 more to x4, 8 more to x8.
        assert_eq!(steps, [1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 4, 4, 4, 8, 8, 8]);

        counter.process(MultiplierEvent::Negative);
        assert_eq!((counter.multiplier, counter.progress), (4, 0));

        counter.process(MultiplierEvent::Positive);
        counter.process(MultiplierEvent::Negative);
        assert_eq!((counter.multiplier, counter.progress), (2, 0));

        counter.process(MultiplierEvent::Neutral);
        assert_eq!(counter.multiplier, 2);
    }

    #[test]
    fn cut_score() {
        // 70 + 30 + 15.
        assert_eq!(calc_cut_score(&ScoreDef::NORMAL, 1.0, 1.0, 0.0), (115, true));
        // Accuracy: 15 * (1 - 0.15 / 0.3) = 7.5, rounded half to even: 8.
        assert_eq!(calc_cut_score(&ScoreDef::NORMAL, 1.0, 1.0, 0.15), (108, false));
        assert_eq!(calc_cut_score(&ScoreDef::NORMAL, 0.0, 0.0, 0.3), (0, false));
        // Chain head: no post-swing (85), chain link: fixed 20.
        assert_eq!(ScoreDef::for_note(true, false, false).max(), 85);
        assert_eq!(ScoreDef::CHAIN_LINK.max(), 20);
        assert_eq!(calc_cut_score(&ScoreDef::CHAIN_LINK, 0.0, 0.0, 0.3), (20, true));
    }

    fn fixed_cut(scoring: &mut Scoring, note_time: f32) {
        // A cut without swing rating (chain link), the score is final at once.
        let movement = SaberMovement::new();
        scoring.good_cut(0, &movement, &V3::new(0.0, 0.0, 0.0), &identity(), 0.0, 0.0, note_time, &ScoreDef::CHAIN_LINK);
    }

    #[test]
    fn multipliers_follow_the_note_times() {
        let mut scoring = Scoring::new();

        for t in [1.0, 1.1, 1.2] {
            scoring.note_spawned(t);
        }

        // The notes at 1.1 and 1.2 are cut early, the note at 1.0 is missed later.
        fixed_cut(&mut scoring, 1.1);
        fixed_cut(&mut scoring, 1.2);
        scoring.update(0.0, 0.5);
        assert_eq!(scoring.score, 0); // Waiting for the note at 1.0.

        scoring.miss_def(&ScoreDef::CHAIN_LINK, 1.0);
        scoring.update(0.0, 1.15);

        // Miss first (x1 stays x1), then two hits: 20 * 1 + 20 * 2.
        assert_eq!(scoring.score, 60);
        assert_eq!(scoring.multiplier, 2);
        // Maximum: 20 * 1 + 20 * 2 + 20 * 2.
        assert_eq!(scoring.max_score, 100);
        assert_eq!(scoring.combo, 0);
        assert_eq!((scoring.good_cuts, scoring.misses), (2, 1));
    }

    #[test]
    fn elements_near_their_time_are_processed() {
        let mut scoring = Scoring::new();

        scoring.note_spawned(1.0);
        scoring.note_spawned(2.0);

        // Note at 2.0 cut while the note at 1.0 is still flying: processed once the song time
        // is within 0.15 s of 2.0.
        fixed_cut(&mut scoring, 2.0);
        scoring.update(0.0, 1.8);
        assert_eq!(scoring.score, 0);
        scoring.update(0.0, 1.9);
        assert_eq!(scoring.score, 20);
    }

    #[test]
    fn energy_changes_per_frame() {
        let mut scoring = Scoring::new();
        assert_eq!(scoring.energy, 0.5);

        scoring.note_spawned(1.0);
        scoring.miss_def(&ScoreDef::NORMAL, 1.0);
        assert_eq!(scoring.energy, 0.5); // Changes at the end of the frame.
        scoring.update(0.0, 1.2);
        assert!((scoring.energy - 0.35).abs() < 1.0e-6);

        // Battery (4 Leben): two misses in the same frame cost one life.
        let mut scoring = Scoring::new();
        scoring.set_modifiers(crate::modifiers::ModifierSet::from_keys(&["FourLives".to_string()], false));
        assert_eq!(scoring.energy, 1.0);

        scoring.miss_def(&ScoreDef::NORMAL, 1.0);
        scoring.miss_def(&ScoreDef::NORMAL, 1.0);
        scoring.update(0.0, 1.2);
        assert!((scoring.energy - 0.75).abs() < 1.0e-6);

        // Good cuts don't refill the battery.
        fixed_cut(&mut scoring, 2.0);
        scoring.update(0.0, 2.2);
        assert!((scoring.energy - 0.75).abs() < 1.0e-6);
    }

    #[test]
    fn energy_reaches_zero() {
        let mut scoring = Scoring::new();

        for i in 0..4 {
            scoring.miss_def(&ScoreDef::NORMAL, i as f32);
            scoring.update(0.0, i as f32 + 0.2);
        }

        assert_eq!(scoring.energy, 0.0);
        assert!(scoring.reached_zero_energy);

        // After zero the energy doesn't change anymore (No Fail).
        fixed_cut(&mut scoring, 10.0);
        scoring.update(0.0, 10.2);
        assert_eq!(scoring.energy, 0.0);
    }

    #[test]
    fn bombs() {
        let mut scoring = Scoring::new();

        fixed_cut(&mut scoring, 1.0);
        fixed_cut(&mut scoring, 1.1);
        scoring.update(0.0, 1.2);
        assert_eq!(scoring.multiplier, 2);

        let max = scoring.max_score;

        // A bomb that passes changes nothing.
        scoring.bomb_missed(1.5);
        scoring.update(0.0, 1.7);
        assert_eq!((scoring.multiplier, scoring.combo, scoring.max_score), (2, 2, max));

        // A cut bomb: combo break, multiplier down, energy -0.15, no maximum score.
        let energy = scoring.energy;
        scoring.bomb(2.0);
        scoring.update(0.0, 2.2);
        assert_eq!((scoring.multiplier, scoring.combo, scoring.max_score), (1, 0, max));
        assert!((scoring.energy - (energy - 0.15)).abs() < 1.0e-6);
    }

    #[test]
    fn walls() {
        let mut scoring = Scoring::new();

        for t in [1.0, 1.1] {
            fixed_cut(&mut scoring, t);
        }

        scoring.update(0.0, 1.2);
        assert_eq!(scoring.multiplier, 2);

        scoring.head_entered_obstacles();
        assert_eq!((scoring.multiplier, scoring.combo), (1, 0));

        let energy = scoring.energy;
        scoring.obstacle(0.1);
        assert!((scoring.energy - (energy - 0.13)).abs() < 1.0e-5);
    }

    #[test]
    fn ranks() {
        use crate::modifiers::rank_for_score;

        // Thresholds are exclusive (Beat Saber: relative > 0.9 for SS).
        assert_eq!(rank_for_score(900, 900, 1000, 1000), "S");
        assert_eq!(rank_for_score(901, 901, 1000, 1000), "SS");
        assert_eq!(rank_for_score(1000, 1000, 1000, 1000), "SSS");
        assert_eq!(rank_for_score(650, 650, 1000, 1000), "B");
        assert_eq!(rank_for_score(200, 200, 1000, 1000), "E");
        assert_eq!(rank_for_score(201, 201, 1000, 1000), "D");

        // The HUD shows SSS as SS, the score with modifiers is floored.
        let mut scoring = Scoring::new();
        fixed_cut(&mut scoring, 1.0);
        scoring.update(0.0, 1.2);
        assert_eq!(scoring.get_rank(false), (1.0, "SS"));
        assert_eq!(scoring.get_result_rank(false), "SSS");
    }

    #[test]
    fn clash_effect_moves_towards_camera() {
        let point = V3::new(0.0, 0.5, 1.0);
        let camera = V3::new(0.0, 0.5, 1.7);
        let pos = clash_effect_pos(point, camera);
        assert!((pos - V3::new(0.0, 0.5, 1.04)).magnitude() < 1.0e-6);
        assert_eq!(clash_effect_pos(point, point), point);
    }

    // A swing of a 1 m blade around the hand at (0, -0.5, 0) in the y-z plane: angles [deg]
    // (0: blade along +y, positive: top at +z, the arrow side of a down note), one sample every
    // 2 ms. The note at (0, 0.5, 0) is cut, when the top crosses z = 0. Returns the score after
    // the swing rating finished.
    fn swing_score(angles: &[f32], def: &ScoreDef) -> u32 {
        let mut scoring = Scoring::new();
        let mut movement = SaberMovement::new();
        let bottom = V3::new(0.0, -0.5, 0.0);
        let note_pos = V3::new(0.0, 0.5, 0.0);
        let mut cut = false;
        let mut prev_z = f32::NAN;

        scoring.note_spawned(0.5);

        for (i, angle) in angles.iter().enumerate() {
            let a = angle.to_radians();
            let top = bottom + V3::new(0.0, a.cos(), a.sin());
            let time = i as f32 * 0.002;

            movement.add(top, bottom, time);
            scoring.process_blade_sample(0, &movement);

            if !cut && prev_z > 0.0 && top.z <= 0.0 {
                scoring.good_cut(0, &movement, &note_pos, &identity(), 0.0, time, 0.5, def);
                cut = true;
            }

            prev_z = top.z;
            scoring.update(time, 0.0);
        }

        assert!(cut);
        scoring.update(10.0, 1.0);
        scoring.score
    }

    fn degrees(from: f32, to: f32) -> Vec<f32> {
        let step = if to > from { 1.0 } else { -1.0 };
        let n = ((to - from) / step) as usize;
        (0..=n).map(|i| from + step * i as f32).collect()
    }

    #[test]
    fn full_swing_scores_115() {
        // 100 degrees before and 60 after the cut (SaberSwingRating: 100 / 60 for rating 1).
        assert_eq!(swing_score(&degrees(100.5, -70.5), &ScoreDef::NORMAL), 115);

        // Half of it: 50 before (35), 30 after (15).
        assert_eq!(swing_score(&degrees(50.5, -29.5), &ScoreDef::NORMAL), 35 + 15 + 15);
    }

    #[test]
    fn fixed_parts_are_not_rated() {
        // Arc tail: the pre-swing is fixed (70), only the post-swing is rated.
        let def = ScoreDef::for_note(false, false, true);
        assert_eq!(swing_score(&degrees(10.5, -70.5), &def), 70 + 30 + 15);

        // Chain head: no post-swing, done as soon as the plane was cut.
        let def = ScoreDef::for_note(true, false, false);
        assert_eq!(swing_score(&degrees(100.5, -1.5), &def), 70 + 15);
    }

    #[test]
    fn pre_swing_ends_at_the_previous_swing() {
        // Up swing to 30 degrees, then the down swing through the note: the up swing doesn't
        // count (swing plane turned by more than 90 degrees), only about 30 degrees (21).
        let mut angles = degrees(-60.5, 30.5);
        angles.extend(degrees(29.5, -70.5));
        let score = swing_score(&angles, &ScoreDef::NORMAL);
        assert!((20 + 30 + 15..=22 + 30 + 15).contains(&score), "{}", score);
    }

    #[test]
    fn pre_swing_is_limited_to_0_4_s() {
        // A very slow swing (one degree per 2 ms, 100 degrees take 0.2 s, here 300 degrees in
        // 0.6 s): only the last 0.4 s (200 degrees) count, the rating is clamped to 1.
        let score = swing_score(&degrees(300.5, -70.5), &ScoreDef::NORMAL);
        assert_eq!(score, 115);
    }

    #[test]
    fn blade_speed_is_capped() {
        // Beat Saber: SaberMovementData.AddNewData, speed at most 100 m/s, rising with rate 24.
        let mut movement = SaberMovement::new();
        movement.add(V3::new(0.0, 0.5, 0.0), V3::new(0.0, -0.5, 0.0), 0.0);
        movement.add(V3::new(10.0, 0.5, 0.0), V3::new(10.0, -0.5, 0.0), 0.01);
        assert!((movement.get_blade_speed() - 100.0 * 0.24).abs() < 1.0e-3);
    }

    #[test]
    fn same_time_elements_by_execution_order() {
        // Chain link (order 20) before the note (115) at the same time, bad cuts last.
        let mut scoring = Scoring::new();
        scoring.note_spawned(1.0);
        scoring.note_spawned(1.0);
        scoring.note_spawned(1.0);

        scoring.miss_def(&ScoreDef::NORMAL, 1.0);
        fixed_cut(&mut scoring, 1.0);
        fixed_cut(&mut scoring, 1.0);
        let order: Vec<u32> = scoring.without_multiplier.iter().map(|e| e.order).collect();
        assert_eq!(order, [20, 20, ORDER_FAILED]);

        // Two links x1, x2 (20 + 40), then the miss.
        scoring.update(0.0, 1.0);
        assert_eq!(scoring.score, 60);
        assert_eq!(scoring.multiplier, 1);
    }

    #[test]
    fn multiplier_ring_is_empty_at_x8() {
        let mut counter = MultiplierCounter::new();

        for _ in 0..14 {
            counter.process(MultiplierEvent::Positive);
        }

        assert_eq!(counter.multiplier, 8);
        assert_eq!(counter.fraction(), 0.0);
    }

    #[test]
    fn hud_rank_before_the_first_score() {
        use crate::modifiers::ModifierSet;

        let scoring = Scoring::new();
        assert_eq!(scoring.get_rank(false), (1.0, "SS"));

        // No Bombs and No Walls: 85 % at most (RankModelHelper.MaxRankForGameplayModifiers).
        let mut scoring = Scoring::new();
        scoring.set_modifiers(ModifierSet::from_keys(&["NoBombs".to_string(), "NoObstacles".to_string()], false));
        assert_eq!(scoring.get_rank(false), (1.0, "S"));
    }

    #[test]
    fn level_maximum() {
        // Three notes: 115 * (1 + 2 + 2). Same time: the chain link (20) first.
        assert_eq!(level_max_score(&[(1.0, 115), (2.0, 115), (3.0, 115)]), 575);
        assert_eq!(level_max_score(&[(1.0, 115), (1.0, 20)]), 20 + 115 * 2);

        // The result rank uses the maximum of the level, the HUD the immediate maximum.
        let mut scoring = Scoring::new();
        scoring.set_level_notes(&[(1.0, 20), (2.0, 20), (3.0, 20), (4.0, 20)]);
        fixed_cut(&mut scoring, 1.0);
        scoring.update(0.0, 1.2);
        assert_eq!(scoring.get_rank(false).1, "SS");
        assert_eq!(scoring.get_result_rank(false), "E"); // 20 of 140.
    }

    #[test]
    fn full_combo() {
        let mut scoring = Scoring::new();
        scoring.set_level_notes(&[(1.0, 20)]);
        fixed_cut(&mut scoring, 1.0);
        scoring.update(0.0, 1.2);
        assert!(scoring.is_full_combo(false));

        // A cut bomb or the head in a wall: no full combo (BombExecutionRating,
        // ObstacleExecutionRating).
        scoring.bomb(2.0);
        assert!(scoring.combo_broken); // HUD: at once, the results count finished elements.
        assert_eq!((scoring.good_cuts, scoring.bomb_hits), (1, 0));
        scoring.update(0.0, 2.0);
        assert_eq!(scoring.bomb_hits, 1);
        assert!(!scoring.is_full_combo(false));

        let mut scoring = Scoring::new();
        scoring.set_level_notes(&[(1.0, 20)]);
        scoring.head_entered_obstacles();
        assert!(!scoring.is_full_combo(false));
    }

    #[test]
    fn two_notes_in_one_swing() {
        // Both notes get their own swing rating from the same blade movement.
        let mut scoring = Scoring::new();
        let mut movement = SaberMovement::new();
        let bottom = V3::new(0.0, -0.5, 0.0);
        let mut cut = false;

        scoring.note_spawned(0.5);
        scoring.note_spawned(0.5);

        for (i, angle) in degrees(100.5, -70.5).iter().enumerate() {
            let a = angle.to_radians();
            let time = i as f32 * 0.002;
            movement.add(bottom + V3::new(0.0, a.cos(), a.sin()), bottom, time);
            scoring.process_blade_sample(0, &movement);

            if !cut && *angle < 0.0 {
                scoring.good_cut(0, &movement, &V3::new(0.0, 0.5, 0.0), &identity(), 0.0, time, 0.5, &ScoreDef::NORMAL);
                scoring.good_cut(0, &movement, &V3::new(0.0, 0.5, 0.0), &identity(), 0.0, time, 0.5, &ScoreDef::NORMAL);
                cut = true;
            }

            scoring.update(time, 0.0);
        }

        scoring.update(10.0, 1.0);
        assert_eq!(scoring.score, 115 + 115 * 2);
    }

    #[test]
    fn wall_counts_until_the_avoided_mark() {
        assert!(obstacle_counts_for_head(10.0, 10.0));
        assert!(obstacle_counts_for_head(10.14, 10.0));
        assert!(!obstacle_counts_for_head(10.15, 10.0));
    }

    #[test]
    fn arc_intensity_with_head_note() {
        // Long arc (2 s, half jump duration 1 s): head intensity 0.5, effect 1 from the start.
        let mut arc = ArcIntensity::new(2.0, 1.0, true);
        arc.update(9.0, 10.0);
        assert!((arc.color_intensity() - 0.5).abs() < 1.0e-6);
        assert!(!arc.is_attracting());

        // Good cut of the head: attraction, the core intensity rises to 1.5 at the tail.
        arc.head_cut(true, 10.0);
        arc.update(11.0, 10.0);
        assert!((arc.color_intensity() - 1.0).abs() < 1.0e-6);
        assert!(arc.is_attracting());
        assert!((arc.interaction() - 1.0).abs() < 1.0e-6);

        arc.update(12.01, 10.0);
        assert!((arc.color_intensity() - 1.5).abs() < 1.0e-6);
        assert!(!arc.is_attracting()); // Tail passed
        assert_eq!(arc.interaction(), 0.0);

        // Short arc: head intensity 1.0.
        let mut arc = ArcIntensity::new(0.5, 1.0, true);
        arc.update(9.0, 10.0);
        assert!((arc.color_intensity() - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn arc_intensity_dip_after_miss() {
        // 4 s arc, head missed at 10.15 s: 1 -> 0 in 0.3 s (OutQuad), 0 for 1 s, then back to 1 in
        // 4 - 1.3 = 2.7 s with attraction from its start.
        let mut arc = ArcIntensity::new(4.0, 1.0, true);
        arc.update(10.15, 10.0);
        arc.head_missed(10.15);
        let core = |t: f32| 0.5 + (1.5 - 0.5) * ((t - 10.0) / 4.0);

        assert!((arc.color_intensity() - core(10.15)).abs() < 1.0e-5);

        arc.update(10.3, 10.0);
        let effect = 1.0 - (1.0 - (1.0 - 0.15 / 0.3) * (1.0 - 0.15 / 0.3));
        assert!((arc.color_intensity() - core(10.3) * effect).abs() < 1.0e-5);
        assert!(!arc.is_attracting());

        arc.update(10.5, 10.0); // Stay off starts (0.35 s after the dip started)
        assert_eq!(arc.color_intensity(), 0.0);
        arc.update(11.4, 10.0);
        assert_eq!(arc.color_intensity(), 0.0);
        assert!(!arc.is_attracting());

        arc.update(11.6, 10.0); // Fade in starts (stay off began at 10.5)
        assert!(arc.is_attracting());
        assert!(arc.color_intensity() < 1.0e-6);

        arc.update(11.6 + 1.35, 10.0);
        assert!((arc.color_intensity() - core(12.95) * 0.5).abs() < 1.0e-4);

        arc.update(13.99, 10.0);
        assert!(arc.color_intensity() > core(13.99) * 0.85);
    }

    #[test]
    fn arc_intensity_dip_after_bad_cut() {
        let mut arc = ArcIntensity::new(2.0, 1.0, true);
        arc.update(10.0, 10.0);
        arc.head_cut(false, 10.0);
        assert!(!arc.is_attracting());
        arc.update(10.3, 10.0); // Fade out done, stay off starts
        assert_eq!(arc.color_intensity(), 0.0);
        arc.update(11.3, 10.0); // Fade in (0.7 s) starts
        assert!(arc.is_attracting());
        arc.update(11.65, 10.0);
        let core = 0.5 + 1.0 * (1.65 / 2.0);
        assert!((arc.color_intensity() - core * 0.5).abs() < 1.0e-4);
    }

    #[test]
    fn arc_intensity_without_head_note() {
        // Invisible until the head passes the player, then fades in over 3 - 1.3 = 1.7 s with
        // attraction from the start.
        let mut arc = ArcIntensity::new(3.0, 1.0, false);
        arc.update(9.5, 10.0);
        assert_eq!(arc.color_intensity(), 0.0);
        assert!(!arc.is_attracting());

        arc.update(10.01, 10.0);
        assert!(arc.is_attracting());
        assert!(arc.color_intensity() < 1.0e-6);

        arc.update(10.01 + 0.85, 10.0);
        let core = 0.5 + 1.0 * (0.86 / 3.0);
        assert!((arc.color_intensity() - core * 0.5).abs() < 1.0e-4);

        // A short arc without head note: fade in of at least 0.1 s.
        let mut arc = ArcIntensity::new(0.5, 1.0, false);
        arc.update(10.01, 10.0);
        arc.update(10.06, 10.0);
        assert!((arc.color_intensity() - (1.0 + 0.5 * 0.12) * 0.5).abs() < 1.0e-4);
    }

    #[test]
    fn saber_point_smoothing() {
        let mut smooth = FixedSmoothV3::new(V3::zero());
        let target = V3::new(4.0, 0.0, 0.0);

        smooth.update(target, FIXED_STEP * 0.5);
        assert_eq!(smooth.value(), V3::zero());

        smooth.update(target, FIXED_STEP * 0.5 + 1.0e-6);
        assert!((smooth.value().x - 0.0).abs() < 1.0e-3); // One step, at its start: previous value

        smooth.update(target, FIXED_STEP * 0.5);
        assert!((smooth.value().x - 0.5).abs() < 1.0e-3); // Halfway from 0 to 1

        assert_eq!(saber_interaction_point(V3::zero(), V3::new(0.0, 0.0, 1.0)), V3::new(0.0, 0.0, 0.7));
    }


    // Result of a simulated stream: (good cuts, bad cuts, misses).
    fn simulate_stream(fps: f32, amplitude_deg: f32, note_gap: f32, njs: f32, count: usize, dropout: Option<(usize, bool)>) -> (usize, usize, usize) {
        // Left hand: the saber held forward, flicked up and down by the wrist (pitch
        // -A sin(2 pi t / T)). A down note arrives each time the blade passes horizontal
        // going down, an up note half a period later (B.O.B.: 1/2 beat at 153.8 BPM, 0.195 s).
        let period = note_gap * 2.0;
        let t0 = 1.0;
        let hand = V3::new(-0.3, 0.4, 1.0);
        let pitch = |t: f32| -amplitude_deg.to_radians() * (2.0 * std::f32::consts::PI * (t - t0) / period).sin();
        let blade = |t: f32| {
            let p = pitch(t);
            let dir = V3::new(0.0, p.cos(), p.sin());
            (hand + dir * SABER_LEN, hand)
        };

        // The notes fly along -y, their center arrives at y 0.9 (on the blade) at their time.
        let note_times: Vec<f32> = (0..count).map(|i| t0 + i as f32 * note_gap).collect();
        let up = Quaternion::from_angle_y(Deg(180.0));
        let mut alive = vec![true; count];
        let (mut good, mut bad) = (0, 0);

        let mut movement = SaberMovement::new();
        let dt = 1.0 / fps;
        let mut t = t0 - 1.0;
        let mut frame = 0;

        while t < t0 + count as f32 * note_gap + 0.5 {
            frame += 1;

            // Tracking lost every n-th frame: hold the last pose (Beat Saber) or reset.
            match dropout {
                Some((n, hold)) if frame % n < 2 && movement.last().is_some() => {
                    if hold {
                        let last = *movement.last().unwrap();
                        movement.add(last.top, last.bottom, t);
                    } else {
                        movement.reset();
                    }
                },
                _ => {
                    let (top, bottom) = blade(t);
                    movement.add(top, bottom, t);
                },
            }

            if let Some(rect) = CutRect::new(&movement) {
                for (i, &ts) in note_times.iter().enumerate() {
                    if !alive[i] || t > ts + MISSED_TIME_OFFSET || t < ts - 1.0 {
                        continue;
                    }

                    let pos = V3::new(hand.x, 0.9 - (t - ts) * njs, hand.z);
                    let rot = if i % 2 == 0 { identity() } else { up };
                    let (big, small) = NoteMods::default().note_boxes(njs * dt, false, false);

                    if !rect.overlaps_box(&pos, &rot, &big) && !rect.overlaps_box(&pos, &rot, &small) {
                        continue;
                    }

                    let info = rect.calc_cut_info(&pos, &rot, false, true, CUT_ANGLE_TOLERANCE);

                    if info.is_good() {
                        good += 1;
                    } else if rect.overlaps_box(&pos, &rot, &small) {
                        bad += 1;
                    } else {
                        continue;
                    }

                    alive[i] = false;
                }
            }

            t += dt;
        }

        (good, bad, alive.iter().filter(|a| **a).count())
    }

    #[test]
    fn tracking_loss_reset_loses_cuts() {
        // What rsaber did before: the movement data was reset when tracking was lost, a cut needed
        // two tracked frames in a row again (and the blade speed started at 0). Here 2 of 3 frames
        // are lost at 144 Hz: the held pose (Beat Saber) still cuts every note, the reset none.
        let held = simulate_stream(144.0, 45.0, 0.195, 20.0, 40, Some((3, true)));
        let reset = simulate_stream(144.0, 45.0, 0.195, 20.0, 40, Some((3, false)));
        assert_eq!(held.0, 40);
        assert!(reset.0 < held.0, "reset {:?}", reset);
    }

    #[test]
    fn fast_stream_all_notes_cut() {
        // B.O.B. (Bombs Over Baghdad), Expert+: 1/2 beat per hand at 153.8 BPM, NJS 20.
        for fps in [144.0, 120.0, 90.0, 72.0] {
            for amplitude in [25.0, 45.0, 70.0] {
                let result = simulate_stream(fps, amplitude, 0.195, 20.0, 40, None);
                assert_eq!(result, (40, 0, 0), "fps {fps}, amplitude {amplitude}");

                // Tracking lost for 2 frames out of 9: the held pose keeps the cuts.
                let result = simulate_stream(fps, amplitude, 0.195, 20.0, 40, Some((9, true)));
                assert_eq!(result, (40, 0, 0), "fps {fps}, amplitude {amplitude}, held pose");
            }
        }
    }

    #[test]
    fn arc_visibility_and_haptics_settings() {
        // SliderIntensityEffect.InitData: High 1.5, Low 0.5, None 0 (and no haptics then).
        for (factor, haptic, color, interaction) in [(1.5, true, 0.75, 0.5), (0.5, true, 0.25, 0.5), (0.0, true, 0.0, 0.0), (1.0, false, 0.5, 0.0)] {
            let mut arc = ArcIntensity::new(2.0, 1.0, true).with_settings(factor, haptic);
            arc.update(9.0, 10.0);
            assert!((arc.color_intensity() - color).abs() < 1.0e-6, "factor {factor}");

            arc.head_cut(true, 10.0);
            arc.update(10.0, 10.0);
            assert!((arc.interaction() - interaction).abs() < 1.0e-6, "factor {factor} haptic {haptic}");
        }
    }

    // Beat Saber: NoteBigCuttableColliderSize and BeatmapObjectsInstaller.
    #[test]
    fn note_boxes_by_type() {
        let normal = NoteMods::default();

        assert_eq!(normal.note_boxes(0.0, false, false).0.half, [0.4, 0.5, 0.25]);
        assert_eq!(normal.note_boxes(0.0, true, false).0.half, [0.4, 0.5, 0.4]); // Dot note: as high as wide.
        assert_eq!(normal.note_boxes(0.0, true, true).0.half, [0.4, 0.5, 0.25]); // Chain head.

        let pro = NoteMods { pro_mode: true, ..NoteMods::default() };
        assert_eq!(pro.note_boxes(0.0, true, false).0.half, [0.25, 0.25, 0.25]);
        assert_eq!(pro.note_boxes(0.0, false, true).0.half, [0.4, 0.5, 0.25]);
        assert_eq!(pro.note_boxes(1.0, false, true).1.half, NOTE_SMALL_BOX.half);
    }

    // Beat Saber: NoteCutter.Cut, the nearest note first, a bomb at the same place after the notes.
    #[test]
    fn cut_order_by_distance() {
        let top = V3::new(0.0, 1.0, 1.0);
        let near = cut_order(&top, &V3::new(0.3, 1.0, 1.0), NOTE_CUT_RADIUS);
        let far = cut_order(&top, &V3::new(0.9, 1.0, 1.0), NOTE_CUT_RADIUS);
        let bomb = cut_order(&top, &V3::new(0.3, 1.0, 1.0), BOMB_RADIUS);

        assert!(near < far && far < bomb);
    }

    // Beat Saber: RumbleHapticFeedbackPlayer.UpdateRumbles.
    #[test]
    fn rumble_strongest_preset() {
        let mut rumble = Rumble::default();
        assert_eq!(rumble.update(0.0), None);

        rumble.play(HapticPreset::Arc, 1.0);
        assert_eq!(rumble.update(1.0), Some((1.0 / 60.0, 0.75)));
        assert_eq!(rumble.update(1.01), None); // Continuous: only while it is played.

        // The cut isn't interrupted by the arc.
        rumble.play(HapticPreset::HitNote, 2.0);

        for i in 0..13 {
            let time = 2.0 + i as f32 * 0.01;
            rumble.play(HapticPreset::Arc, time);
            let (duration, strength) = rumble.update(time).unwrap();
            assert!((duration - (0.13 - i as f32 * 0.01)).abs() < 1.0e-5);
            assert_eq!(strength, 1.0);
        }

        rumble.play(HapticPreset::Arc, 2.2);
        assert_eq!(rumble.update(2.2), Some((1.0 / 60.0, 0.75)));
    }
}
