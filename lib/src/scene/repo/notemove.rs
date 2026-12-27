// Movement of the notes, bombs, chain links, walls and arcs like in Beat Saber. The values and
// rules are taken from the game code (BeatmapObjectSpawnMovementData, StaticBeatmapObjectSpawn-
// MovementData, VariableMovementDataProvider, CoreMathUtils.CalculateHalfJumpDurationInBeats,
// NoteMovement, NoteFloorMovement, NoteJump, ObstacleController, SliderMovement,
// BurstSliderSpawner, BeatmapObjectsInTimeRowProcessor, NoteCutDirectionExtensions).
//
// Space of Beat Saber (player space): x right, y up, z forward, left-handed. The game uses x right,
// y forward, z up, see to_game() and Quat::to_game().
//
// Plain arrays and an own quaternion (with Unity's conventions), so the module has no
// dependencies and is testable on its own.

pub type V2 = [f32; 2];
pub type V3 = [f32; 3];

// BeatmapObjectSpawnMovementData / StaticBeatmapObjectSpawnMovementData.
pub const NOTE_LINES_DISTANCE: f32 = 0.6; // [m] between lines and layers
pub const CENTER_Z: f32 = 0.65; // [m] _centerPos.z, the objects arrive here at their time
const START_HALF_JUMP_DURATION_IN_BEATS: f32 = 4.0;
const MAX_HALF_JUMP_DISTANCE: f32 = 18.0; // [m]
const BASE_LINES_HIGHEST_JUMP_Y: f32 = 0.85; // [m]
const UPPER_LINES_HIGHEST_JUMP_Y: f32 = 1.4; // [m]
const TOP_LINES_HIGHEST_JUMP_Y: f32 = 1.9; // [m]
pub const OBSTACLE_MIN_Y: f32 = 0.1; // [m] _verticalObstaclePosY
pub const OBSTACLE_TOP_Y: f32 = 3.1; // [m] _obstacleTopPosY

// NoteMovement._zOffset of the prefabs (notes, chain heads, chain links, bombs): the center of a
// note arrives 0.25 m behind CENTER_Z, its front face at CENTER_Z.
pub const NOTE_Z_OFFSET: f32 = 0.25; // [m]

// VariableMovementDataProvider: the objects come 100 m from the far in 0.5 s (floor movement),
// then they jump.
pub const MOVE_DURATION: f32 = 0.5; // [s]
pub const MOVE_DISTANCE: f32 = 100.0; // [m]

// NoteJump.
const Y_AVOIDANCE_UP: f32 = 0.45; // [m]
const Y_AVOIDANCE_DOWN: f32 = 0.15; // [m]
const END_DISTANCE_OFFSET: f32 = 500.0; // [m] after 3/4 of the jump the objects fly away
const RANDOM_ROTATIONS: [V3; 10] = [
    [-0.954_387_1, -0.118_378_4, 0.274_101_9],
    [0.768_085_4, -0.088_055_21, 0.634_264_2],
    [-0.678_015_7, 0.306_681, -0.668_013_1],
    [0.125_501_4, 0.939_864_3, 0.317_654_6],
    [0.365_105, -0.366_497_4, -0.855_790_9],
    [-0.879_065_3, -0.062_447_48, -0.472_593_4],
    [0.018_863_05, -0.806_579_8, 0.590_824_1],
    [-0.145_543_5, 0.890_144_5, 0.431_81],
    [0.076_511_93, 0.947_472_5, -0.310_550_8],
    [0.130_698_3, -0.250_843_8, -0.959_163_9],
];

// Point of the Beat Saber space in the space of the game.
pub fn to_game(v: V3) -> V3 {
    [v[0], v[2], v[1]]
}

// Point of the game in the space of Beat Saber.
pub fn from_game(v: V3) -> V3 {
    [v[0], v[2], v[1]]
}

// --- Vectors ---------------------------------------------------------------------------------

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, f: f32) -> V3 {
    [a[0] * f, a[1] * f, a[2] * f]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}

// Unity: Vector3.normalized (zero for tiny vectors).
fn normalized(a: V3) -> V3 {
    let l = len(a);
    if l > 1.0e-5 { scale(a, 1.0 / l) } else { [0.0; 3] }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

// Unity: Vector2.SignedAngle [deg], counterclockwise positive.
pub fn signed_angle(from: V2, to: V2) -> f32 {
    let denom = ((from[0] * from[0] + from[1] * from[1]) * (to[0] * to[0] + to[1] * to[1])).sqrt();
    if denom < 1.0e-15 {
        return 0.0;
    }

    let d = ((from[0] * to[0] + from[1] * to[1]) / denom).clamp(-1.0, 1.0);
    let angle = d.acos().to_degrees();
    let sign = if from[0] * to[1] - from[1] * to[0] >= 0.0 { 1.0 } else { -1.0 };
    angle * sign
}

// Vector2Extensions.SignedAngleToLine: the smaller angle to the line through the direction.
pub fn signed_angle_to_line(vec: V2, line: V2) -> f32 {
    let a = signed_angle(vec, line);
    let b = signed_angle(vec, [-line[0], -line[1]]);
    if a.abs() < b.abs() { a } else { b }
}

// Easing.InOutQuad.
fn in_out_quad(t: f32) -> f32 {
    if t < 0.5 { 2.0 * t * t } else { -1.0 + (4.0 - 2.0 * t) * t }
}

// --- Quaternion (Unity's conventions) ------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    fn axis_angle(axis: V3, deg: f32) -> Quat {
        let half = deg.to_radians() * 0.5;
        let s = half.sin();
        Quat { x: axis[0] * s, y: axis[1] * s, z: axis[2] * s, w: half.cos() }
    }

    pub fn mul(self, o: Quat) -> Quat {
        Quat {
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
        }
    }

    pub fn rotate(self, v: V3) -> V3 {
        let q = [self.x, self.y, self.z];
        let t = scale(cross(q, v), 2.0);
        add(add(v, scale(t, self.w)), cross(q, t))
    }

    fn dot(self, o: Quat) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z + self.w * o.w
    }

    fn neg(self) -> Quat {
        Quat { x: -self.x, y: -self.y, z: -self.z, w: -self.w }
    }

    fn normalized(self) -> Quat {
        let l = self.dot(self).sqrt();
        if l < 1.0e-9 {
            return Quat::IDENTITY;
        }
        Quat { x: self.x / l, y: self.y / l, z: self.z / l, w: self.w / l }
    }

    // Unity: Quaternion.Euler [deg], rotation around z, then x, then y.
    pub fn euler(x: f32, y: f32, z: f32) -> Quat {
        Quat::axis_angle([0.0, 1.0, 0.0], y).mul(Quat::axis_angle([1.0, 0.0, 0.0], x)).mul(Quat::axis_angle([0.0, 0.0, 1.0], z))
    }

    // Unity: Quaternion.Slerp (t clamped, the shorter way).
    pub fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
        let t = t.clamp(0.0, 1.0);
        let mut b = b;
        let mut d = a.dot(b);

        if d < 0.0 {
            b = b.neg();
            d = -d;
        }

        if d > 0.9995 {
            return Quat::lerp_raw(a, b, t);
        }

        let theta = d.min(1.0).acos();
        let sin = theta.sin();
        let fa = ((1.0 - t) * theta).sin() / sin;
        let fb = (t * theta).sin() / sin;

        Quat { x: a.x * fa + b.x * fb, y: a.y * fa + b.y * fb, z: a.z * fa + b.z * fb, w: a.w * fa + b.w * fb }.normalized()
    }

    fn lerp_raw(a: Quat, b: Quat, t: f32) -> Quat {
        Quat { x: lerp(a.x, b.x, t), y: lerp(a.y, b.y, t), z: lerp(a.z, b.z, t), w: lerp(a.w, b.w, t) }.normalized()
    }

    // Unity: Quaternion.Lerp (t clamped, the shorter way, normalized).
    pub fn lerp(a: Quat, b: Quat, t: f32) -> Quat {
        let t = t.clamp(0.0, 1.0);
        let b = if a.dot(b) < 0.0 { b.neg() } else { b };
        Quat::lerp_raw(a, b, t)
    }

    // Unity: Quaternion.LookRotation (z to forward, y towards up).
    pub fn look_rotation(forward: V3, up: V3) -> Quat {
        let z = normalized(forward);
        if len(z) < 0.5 {
            return Quat::IDENTITY;
        }

        let mut x = normalized(cross(up, z));
        if len(x) < 0.5 {
            // Up parallel to forward: like Quaternion.FromToRotation(forward of identity, z).
            x = normalized(cross([0.0, 1.0, 0.0], z));
            if len(x) < 0.5 {
                x = [1.0, 0.0, 0.0];
            }
        }
        let y = cross(z, x);

        // Rotation matrix with the columns x, y, z to a quaternion.
        let (m00, m01, m02) = (x[0], y[0], z[0]);
        let (m10, m11, m12) = (x[1], y[1], z[1]);
        let (m20, m21, m22) = (x[2], y[2], z[2]);
        let trace = m00 + m11 + m22;

        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Quat { w: 0.25 * s, x: (m21 - m12) / s, y: (m02 - m20) / s, z: (m10 - m01) / s }
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            Quat { w: (m21 - m12) / s, x: 0.25 * s, y: (m01 + m10) / s, z: (m02 + m20) / s }
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            Quat { w: (m02 - m20) / s, x: (m01 + m10) / s, y: 0.25 * s, z: (m12 + m21) / s }
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            Quat { w: (m10 - m01) / s, x: (m02 + m20) / s, y: (m12 + m21) / s, z: 0.25 * s }
        };

        q.normalized()
    }

    // The same rotation in the space of the game (x, z, y): swapping two axes mirrors the space,
    // so the axis is swapped and the angle negated.
    pub fn to_game(self) -> [f32; 4] {
        [-self.x, -self.z, -self.y, self.w] // x, y, z, w
    }
}

// --- Lines and layers ------------------------------------------------------------------------

// x of a line (0..3 for the 4 lines of Beat Saber, other values for maps with precise
// positions) [m].
pub fn line_x(line: f32) -> f32 {
    (line - 1.5) * NOTE_LINES_DISTANCE
}

// StaticBeatmapObjectSpawnMovementData.LineYPosForLineLayer [m]: y on the floor before the jump.
pub fn line_y(layer: f32) -> f32 {
    0.25 + NOTE_LINES_DISTANCE * layer
}

// BeatmapObjectSpawnMovementData.HighestJumpPosYForLineLayerWithoutJumpOffset [m]: y at the top of
// the jump (where the notes are cut), 0.85/1.4/1.9 for the layers 0/1/2, linear in between and
// beyond for maps with precise positions.
pub fn highest_jump_y(layer: f32) -> f32 {
    if layer <= 1.0 {
        BASE_LINES_HIGHEST_JUMP_Y + (UPPER_LINES_HIGHEST_JUMP_Y - BASE_LINES_HIGHEST_JUMP_Y) * layer
    } else {
        UPPER_LINES_HIGHEST_JUMP_Y + (TOP_LINES_HIGHEST_JUMP_Y - UPPER_LINES_HIGHEST_JUMP_Y) * (layer - 1.0)
    }
}

// StaticBeatmapObjectSpawnMovementData.layerHeight [m]
pub const LAYER_HEIGHT: f32 = 0.6;

// BeatmapObjectsAvoidance.BuildAnimationCurvePath: position (x, y) of a waypoint, where the notes are
// at the distance z_offset, moved by half a line or layer (AdjustPositionWithOffsetDirection).
pub fn waypoint_pos(jv: &JumpValues, line: f32, layer: f32, offset_dir: i32, z_offset: f32) -> V2 {
    let [mut dx, dy] = match offset_dir {
        0 => [0.0, 0.5 * LAYER_HEIGHT],
        1 => [0.0, -0.5 * LAYER_HEIGHT],
        2 => [-NOTE_LINES_DISTANCE, 0.0],
        3 => [NOTE_LINES_DISTANCE, 0.0],
        _ => [0.0, 0.0],
    };
    if line != 0.0 && line != 3.0 {
        dx *= 0.5;
    }
    [line_x(line) + dx, jv.jump_y_at_distance(highest_jump_y(layer), z_offset) + dy]
}

// --- Cut directions (NoteCutDirection: 0 up, 1 down, 2 left, 3 right, 4 up left, 5 up right,
// 6 down left, 7 down right, 8 any, 9 none) ---------------------------------------------------

pub const CUT_ANY: u8 = 8;
pub const CUT_NONE: u8 = 9;

// NoteCutDirectionExtensions.RotationAngle [deg] (around z).
pub fn rotation_angle(cut: u8) -> f32 {
    match cut {
        0 => -180.0,
        1 => 0.0,
        2 => -90.0,
        3 => 90.0,
        4 => -135.0,
        5 => 135.0,
        6 => -45.0,
        7 => 45.0,
        _ => 0.0,
    }
}

// NoteCutDirectionExtensions.Direction.
pub fn direction(cut: u8) -> V2 {
    const D: f32 = 0.7071;
    match cut {
        0 => [0.0, 1.0],
        1 => [0.0, -1.0],
        2 => [-1.0, 0.0],
        3 => [1.0, 0.0],
        4 => [-D, D],
        5 => [D, D],
        6 => [-D, -D],
        7 => [D, -D],
        _ => [0.0, 0.0],
    }
}

// NoteCutDirectionExtensions.IsMainDirection.
pub fn is_main_direction(cut: u8) -> bool {
    cut <= 3
}

// --- Jump -----------------------------------------------------------------------------------

// CoreMathUtils.CalculateHalfJumpDurationInBeats: 4 beats, halved while the half jump is longer
// than 18 m, plus the offset of the map and the player, at least 0.25 beats.
pub fn half_jump_duration_in_beats(njs: f32, one_beat_duration: f32, start_beat_offset: f32) -> f32 {
    let mut beats = START_HALF_JUMP_DURATION_IN_BEATS;
    let num = njs * one_beat_duration;
    let mut dist = num * beats;
    let max = MAX_HALF_JUMP_DISTANCE - 0.001;

    while dist > max {
        beats /= 2.0;
        dist = num * beats;
    }

    (beats + start_beat_offset).max(0.25)
}

// VariableMovementDataProvider.ManualUpdate (beat offset mode): the half jump duration at the
// current NJS, faster ones keep the duration (and jump farther), slower ones jump longer.
pub fn variable_half_jump_duration(one_beat_duration: f32, half_jump_beats: f32, njs: f32, init_njs: f32) -> f32 {
    one_beat_duration * half_jump_beats / (njs.max(0.01) / init_njs.max(0.01)).min(1.0)
}

// VariableMovementDataProvider.Init: the objects are spawned this time before their time, early
// enough for the slowest NJS of the map (min_relative_njs <= 0: lowest NJS event).
pub fn spawn_ahead_time(one_beat_duration: f32, half_jump_beats: f32, init_njs: f32, min_relative_njs: f32) -> f32 {
    let njs = init_njs.max(0.01);
    let min_njs = (njs + min_relative_njs).min(njs).max(0.01);
    MOVE_DURATION + one_beat_duration * half_jump_beats / (min_njs / njs)
}

// Jump of the objects (VariableMovementDataProvider).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JumpValues {
    pub njs: f32, // [m/s]
    pub half_jump_duration: f32, // [s]
}

impl JumpValues {
    // Jump from the beat offset (noteJumpValueType BeatOffset), bpm: beats per minute of the map
    // (its first BPM, InitData.beatsPerMinute), start_beat_offset: of the map plus the player.
    pub fn new(njs: f32, bpm: f32, start_beat_offset: f32) -> Self {
        let njs = njs.max(0.01);
        let one_beat = 60.0 / bpm;

        Self {
            njs,
            half_jump_duration: one_beat * half_jump_duration_in_beats(njs, one_beat, start_beat_offset),
        }
    }

    // Jump with a fixed duration (noteJumpValueType JumpDuration, the reaction time setting).
    pub fn fixed(njs: f32, half_jump_duration: f32) -> Self {
        Self {
            njs: njs.max(0.01),
            half_jump_duration: half_jump_duration.max(1.0e-3),
        }
    }

    // VariableMovementDataProvider.JumpPosYForLineLayerAtDistanceFromPlayerWithoutJumpOffset [m]:
    // y of a note with the highest y (see highest_jump_y()) at the distance to the place where it is cut.
    pub fn jump_y_at_distance(&self, highest_y: f32, distance: f32) -> f32 {
        let t = (self.half_jump_distance() - distance) / self.njs;
        let base = line_y(0.0);
        let gravity = self.gravity(highest_y - base);
        base + gravity * self.half_jump_duration * t - 0.5 * gravity * t * t
    }

    pub fn jump_duration(&self) -> f32 {
        self.half_jump_duration * 2.0
    }

    pub fn half_jump_distance(&self) -> f32 {
        self.njs * self.half_jump_duration
    }

    // Time before its time, when an object is spawned (spawnAheadTime) [s].
    pub fn spawn_ahead_time(&self) -> f32 {
        MOVE_DURATION + self.half_jump_duration
    }

    // VariableMovementDataProvider.CalculateCurrentNoteJumpGravity [m/s2].
    pub fn gravity(&self, gravity_base: f32) -> f32 {
        2.0 * gravity_base / (self.half_jump_duration * self.half_jump_duration)
    }

    // Progress of the jump of an object with its time (0: start, 0.5: at its time, 1: end).
    pub fn jump_progress(&self, time: f32, song_time: f32) -> f32 {
        (song_time - (time - self.half_jump_duration)) / self.jump_duration()
    }

    // z of an object with its time and z offset at the song time, without the head z: floor
    // movement (NoteFloorMovement), then the jump (NoteJump, linear in z), after 3/4 of the jump
    // it flies away.
    pub fn note_z(&self, time: f32, z_offset: f32, song_time: f32) -> f32 {
        let hjd = self.half_jump_duration;
        let hj_dist = self.half_jump_distance();
        let base = CENTER_Z + z_offset;

        if song_time < time - hjd {
            let t = song_time - (time - MOVE_DURATION - hjd);
            return base + hj_dist + MOVE_DISTANCE * (1.0 - t / MOVE_DURATION);
        }

        let p = self.jump_progress(time, song_time);
        let mut z = base + lerp(hj_dist, -hj_dist, p);

        if p >= 0.75 {
            let f = (p - 0.75) / 0.25;
            z -= END_DISTANCE_OFFSET * f * f * f;
        }

        z
    }

    // z of the front of a wall (ObstacleController.GetPosForTime) with its time and duration [s]
    // at the song time, without the head z: floor movement, then linear, after the wall passed
    // the player (+0.15 s) it flies away.
    pub fn obstacle_z(&self, time: f32, duration: f32, song_time: f32) -> f32 {
        let hjd = self.half_jump_duration;
        let jd = self.jump_duration();
        let hj_dist = self.half_jump_distance();
        let t = song_time - (time - MOVE_DURATION - hjd);

        if t < MOVE_DURATION {
            return CENTER_Z + hj_dist + MOVE_DISTANCE * (1.0 - t / MOVE_DURATION);
        }

        let mut z = CENTER_Z + lerp(hj_dist, -hj_dist, (t - MOVE_DURATION) / jd);

        let avoided = MOVE_DURATION + hjd + duration + 0.15;
        let finish = MOVE_DURATION + jd + duration;

        if t > avoided && finish > avoided {
            let f = (t - avoided) / (finish - avoided);
            z -= END_DISTANCE_OFFSET * f * f * f;
        }

        z
    }

    // Song time, when a wall has finished its movement (and is removed).
    pub fn obstacle_end_time(&self, time: f32, duration: f32) -> f32 {
        time + self.half_jump_duration + duration
    }

    // Song time, when a note has finished its jump (and is removed).
    pub fn note_end_time(&self, time: f32) -> f32 {
        time + self.half_jump_duration
    }

    // z of the head of an arc (SliderMovement, linear) with the head time, without the head z.
    pub fn arc_z(&self, head_time: f32, song_time: f32) -> f32 {
        CENTER_Z + self.njs * (head_time - song_time)
    }

    // z of an object at the start of its jump (moveEndPos) [m], without the head z.
    pub fn move_end_z(&self, z_offset: f32) -> f32 {
        CENTER_Z + z_offset + self.half_jump_distance()
    }
}

// Walls (BeatmapObjectSpawnMovementData.GetObstacleSpawnData): y of the bottom and the height [m].
pub fn obstacle_y_height(layer: f32, height: f32, jump_offset_y: f32) -> (f32, f32) {
    let y = (line_y(layer) - 0.15 + jump_offset_y).max(OBSTACLE_MIN_Y);
    let h = (height * NOTE_LINES_DISTANCE).min(OBSTACLE_TOP_Y - y);
    (y, h)
}

// Walls: like obstacle_y_height(), with the bottom (line_y(layer) - 0.15) and height in m.
pub fn obstacle_y_height_m(bottom: f32, height: f32, jump_offset_y: f32) -> (f32, f32) {
    let y = (bottom + jump_offset_y).max(OBSTACLE_MIN_Y);
    let h = height.min(OBSTACLE_TOP_Y - y);
    (y, h)
}

// --- Notes ----------------------------------------------------------------------------------

// A note, bomb or chain link (NoteSpawnData and the values of NoteJump.Init).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteSpawn {
    pub time: f32, // [s]
    pub start_x: f32, // [m] x before the jump (flipLineIndex)
    pub end_x: f32, // [m] x at the end of the jump (lineIndex)
    pub before_y: f32, // [m] y of the floor movement, of the start and end of the jump (beforeJumpNoteLineLayer)
    pub highest_y: f32, // [m] y at the top of the jump without the jump offset
    pub end_rotation: f32, // [deg] around z (RotationAngle + cutDirectionAngleOffset)
    pub y_avoidance: f32, // [m] flipYSide times 0.45 (up) or 0.15 (down)
    pub rotate_to_player: bool, // Normal notes and bombs
    pub random_rotation: bool, // Normal notes and bombs
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotePhase {
    Floor,
    Jump(f32), // Progress (0..1)
}

impl NoteSpawn {
    // flip_y_side: NoteData.flipYSide (0: no flip).
    pub fn y_avoidance_for(flip_y_side: f32) -> f32 {
        flip_y_side * if flip_y_side > 0.0 { Y_AVOIDANCE_UP } else { Y_AVOIDANCE_DOWN }
    }

    // Position (center) in the Beat Saber space and the phase at the song time. head_z: z of the
    // head (PlayerTransforms.headPseudoLocalZOnlyPos).
    pub fn position(&self, jv: &JumpValues, song_time: f32, jump_offset_y: f32, head_z: f32) -> (V3, NotePhase) {
        let z = jv.note_z(self.time, NOTE_Z_OFFSET, song_time) + head_z;
        let hjd = jv.half_jump_duration;

        if song_time < self.time - hjd {
            return ([self.start_x, self.before_y, z], NotePhase::Floor);
        }

        let t = song_time - (self.time - hjd);
        let p = t / jv.jump_duration();

        let x = if self.start_x == self.end_x {
            self.start_x
        } else if p < 0.25 {
            self.start_x + (self.end_x - self.start_x) * in_out_quad(p * 4.0)
        } else {
            self.end_x
        };

        let gravity = jv.gravity(self.highest_y + jump_offset_y - self.before_y);
        let mut y = self.before_y + gravity * hjd * t - gravity * t * t * 0.5;

        if self.y_avoidance != 0.0 && p < 0.25 {
            y += (0.5 - (p * 8.0 * std::f32::consts::PI).cos() * 0.5) * self.y_avoidance;
        }

        ([x, y, z], NotePhase::Jump(p))
    }

    pub fn end_rotation(&self) -> Quat {
        Quat::euler(0.0, 0.0, self.end_rotation)
    }

    // NoteJump.Init: the end rotation plus 20 deg of a random rotation (normal notes and bombs).
    pub fn middle_rotation(&self) -> Quat {
        let end = self.end_rotation.rem_euclid(360.0); // Quaternion.eulerAngles

        if !self.random_rotation {
            return Quat::euler(0.0, 0.0, end);
        }

        let index = ((self.time * 10.0 + self.end_x * 2.0 + self.before_y * 2.0).round_ties_even() as i32 % RANDOM_ROTATIONS.len() as i32).unsigned_abs() as usize;
        let r = RANDOM_ROTATIONS[index];

        Quat::euler(r[0] * 20.0, r[1] * 20.0, end + r[2] * 20.0)
    }

    // Rotation during the first half of the jump (NoteJump.ManualUpdate): from no rotation to the
    // middle rotation (1/8), then towards the end rotation (until 1/2, after that it isn't
    // changed anymore).
    pub fn jump_rotation(&self, p: f32) -> Quat {
        if p < 0.125 {
            Quat::slerp(Quat::IDENTITY, self.middle_rotation(), (p * std::f32::consts::PI * 4.0).sin())
        } else {
            Quat::slerp(self.middle_rotation(), self.end_rotation(), ((p - 0.125) * std::f32::consts::PI * 2.0).sin())
        }
    }

    // Rotation at the progress p (< 0.5) of the jump: with rotate_to_player the note turns its
    // front to the head (y 80 % towards the note), with the up of its previous rotation.
    pub fn rotation(&self, p: f32, pos: V3, head: V3, prev_up: V3) -> Quat {
        let rot = self.jump_rotation(p);

        if !self.rotate_to_player {
            return rot;
        }

        let head = [head[0], lerp(head[1], pos[1], 0.8), head[2]];
        let look = Quat::look_rotation(normalized(sub(pos, head)), prev_up);

        Quat::lerp(rot, look, p * 2.0)
    }
}

// Up of a rotation (Transform.up).
pub fn up_of(rot: Quat) -> V3 {
    rot.rotate([0.0, 1.0, 0.0])
}

// --- Chains ---------------------------------------------------------------------------------

// A link of a chain (BurstSliderSpawner.ProcessSliderData): position relative to the head in the
// plane (x, y at the top of the jump) [m], rotation [deg] and t (0..1 from the head to the tail).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainLink {
    pub t: f32,
    pub offset: V2,
    pub end_rotation: f32,
}

// head, tail: x and y at the top of the jump [m], head_angle: RotationAngle of the head plus its
// angle offset [deg]. The links lie on a quadratic Bezier curve, the inner control point at half
// the distance in the cut direction of the head, squish shortens the curve.
pub fn chain_links(head: V2, tail: V2, head_angle: f32, slice_count: u32, squish: f32) -> Vec<ChainLink> {
    let v = [tail[0] - head[0], tail[1] - head[1]];
    let dist = (v[0] * v[0] + v[1] * v[1]).sqrt();
    let a = (head_angle - 90.0).to_radians();
    let p1 = [0.5 * dist * a.cos(), 0.5 * dist * a.sin()];

    let mut links = Vec::new();

    if slice_count < 2 {
        return links;
    }

    for i in 1..slice_count {
        let t = i as f32 / (slice_count - 1) as f32;
        let s = t * squish;
        let u = 1.0 - s;

        // BurstSliderSpawner.BezierCurve (p0 = 0).
        let pos = [2.0 * u * s * p1[0] + s * s * v[0], 2.0 * u * s * p1[1] + s * s * v[1]];
        let tangent = [2.0 * u * p1[0] + 2.0 * s * (v[0] - p1[0]), 2.0 * u * p1[1] + 2.0 * s * (v[1] - p1[1])];

        links.push(ChainLink {
            t,
            offset: pos,
            end_rotation: signed_angle([0.0, -1.0], tangent),
        });
    }

    links
}

// --- Notes of the same time (BeatmapObjectsInTimeRowProcessor) -----------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowNote {
    pub time: f32, // [s]
    pub line: f32,
    pub layer: f32,
    pub color: i8, // -1: bomb, 0: left, 1: right
    pub cut: u8, // NoteCutDirection (bombs: 9)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowResult {
    pub before_jump_layer: f32,
    pub flip_line: f32,
    pub flip_y_side: f32,
    pub angle_offset_opt: Option<f32>, // Replaces the angle offset of the note [deg].
}

const TIME_EPS: f32 = 1.0e-3;

// Notes at the same time:
// - in each line the notes (and bombs) jump from the lowest free layer (beforeJumpNoteLineLayer),
// - two notes of different colors on crossed sides jump from the side of the other one (flip),
//   unless an arc or a chain starts or ends at this time,
// - two notes of the same color in the same direction (or dots) are turned to the line through
//   both, if the angle is at most 40 deg.
// slider_times: times of the heads and tails of arcs and chains.
pub fn process_time_rows(notes: &[RowNote], slider_times: &[f32]) -> Vec<RowResult> {
    let mut results: Vec<RowResult> = notes.iter().map(|note| RowResult {
        before_jump_layer: note.layer,
        flip_line: note.line,
        flip_y_side: 0.0,
        angle_offset_opt: None,
    }).collect();

    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by(|a, b| notes[*a].time.total_cmp(&notes[*b].time).then(a.cmp(b)));

    let mut start = 0;

    while start < order.len() {
        let time = notes[order[start]].time;
        let mut end = start + 1;

        while end < order.len() && (notes[order[end]].time - time).abs() < TIME_EPS {
            end += 1;
        }

        let row = &order[start..end];
        start = end;

        // Lines: the notes sorted by layer (stable), the index is the layer before the jump.

        for line in 0..4 {
            let mut column: Vec<usize> = Vec::new();

            for &i in row {
                if notes[i].line == line as f32 {
                    let pos = column.iter().position(|&j| notes[j].layer > notes[i].layer).unwrap_or(column.len());
                    column.insert(pos, i);
                }
            }

            for (index, &i) in column.iter().enumerate() {
                results[i].before_jump_layer = index as f32;
            }
        }

        // Flip of two crossed notes.

        let color_notes: Vec<usize> = row.iter().copied().filter(|&i| notes[i].color >= 0 && notes[i].cut != CUT_NONE).collect();
        let slider_here = slider_times.iter().any(|t| (t - time).abs() < TIME_EPS);

        if color_notes.len() == 2 && !slider_here {
            let (a, b) = (color_notes[0], color_notes[1]);
            let (na, nb) = (notes[a], notes[b]);

            if na.color != nb.color && ((na.color == 0 && na.line > nb.line) || (na.color == 1 && na.line < nb.line)) {
                for (i, n, other) in [(a, na, nb), (b, nb, na)] {
                    results[i].flip_line = other.line;
                    let mut side = if n.line > other.line { 1.0 } else { -1.0 };

                    if (n.line > other.line && n.layer < other.layer) || (n.line < other.line && n.layer > other.layer) {
                        side *= -1.0;
                    }

                    results[i].flip_y_side = side;
                }
            }
        }

        // Angles of two notes of the same color.

        for color in [0, 1] {
            let same: Vec<usize> = row.iter().copied().filter(|&i| notes[i].color == color).collect();

            if same.len() != 2 {
                continue;
            }

            let (n1, n2) = (same[0], same[1]);

            if notes[n1].cut != notes[n2].cut && notes[n1].cut != CUT_ANY && notes[n2].cut != CUT_ANY {
                continue;
            }

            let (n3, n4) = if notes[n1].cut != CUT_ANY { (n1, n2) } else { (n2, n1) };
            let offset = [line_x(notes[n4].line) - line_x(notes[n3].line), line_y(notes[n4].layer) - line_y(notes[n3].layer)];
            let dir = if notes[n3].cut == CUT_ANY { [0.0, 1.0] } else { direction(notes[n3].cut) };
            let angle = signed_angle_to_line(dir, offset);

            if notes[n4].cut == CUT_ANY && notes[n3].cut == CUT_ANY {
                results[n3].angle_offset_opt = Some(angle);
                results[n4].angle_offset_opt = Some(angle);
                continue;
            }

            if angle.abs() > 40.0 {
                continue;
            }

            results[n3].angle_offset_opt = Some(angle);
            results[n4].angle_offset_opt = Some(if notes[n4].cut == CUT_ANY && !is_main_direction(notes[n3].cut) { angle + 45.0 } else { angle });
        }
    }

    results
}

// Arcs and chains with the notes of their ends (BeatmapObjectsInTimeRowProcessor.
// HandleCurrentTimeSliceAllNotesAndSlidersDidFinishTimeSlice).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSlider {
    pub chain: bool, // SliderData.Type.Burst
    pub time: f32,
    pub line: f32,
    pub layer: f32,
    pub tail_time: f32,
    pub tail_line: f32,
    pub tail_layer: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderResult {
    pub has_head_note: bool,
    pub has_tail_note: bool,
    pub has_head_slider: bool,
    pub has_tail_slider: bool,
    pub head_before_layer: f32, // Layer the head jumps from (headBeforeJumpLineLayer).
    pub tail_before_layer: f32,
}

// The color doesn't matter for the notes of the ends. note_results: of process_time_rows() for the
// notes.
pub fn process_sliders(notes: &[RowNote], note_results: &[RowResult], sliders: &[RowSlider]) -> Vec<SliderResult> {
    let same_time = |a: f32, b: f32| (a - b).abs() < TIME_EPS;
    let note_at = |time: f32, line: f32, layer: f32| notes.iter().rposition(|note| same_time(note.time, time) && note.line == line && note.layer == layer);

    let mut results: Vec<SliderResult> = sliders.iter().map(|slider| {
        let head_opt = note_at(slider.time, slider.line, slider.layer);
        let tail_opt = note_at(slider.tail_time, slider.tail_line, slider.tail_layer);

        SliderResult {
            has_head_note: head_opt.is_some(),
            has_tail_note: tail_opt.is_some(),
            has_head_slider: false,
            has_tail_slider: false,
            head_before_layer: head_opt.map_or(slider.layer, |index| note_results[index].before_jump_layer),
            tail_before_layer: tail_opt.map_or(slider.tail_layer, |index| note_results[index].before_jump_layer),
        }
    }).collect();

    // Arcs that continue others: the game only compares arcs that start at the same time, so an arc
    // starting where another one ends still fades in and out (also an arc back to its own start
    // doesn't fade).
    for (i, a) in sliders.iter().enumerate() {
        for (j, b) in sliders.iter().enumerate() {
            if !a.chain && !b.chain && same_time(a.time, b.time) && !results[j].has_head_note && a.line == b.tail_line && a.layer == b.tail_layer {
                results[i].has_tail_slider = true;
                results[j].has_head_slider = true;
            }
        }
    }

    // Arcs starting at the last link of a chain.
    for (i, arc) in sliders.iter().enumerate() {
        if arc.chain {
            continue;
        }

        for chain in sliders.iter().filter(|chain| chain.chain && arc.line == chain.tail_line && arc.layer == chain.tail_layer) {
            if same_time(arc.time, chain.time) || same_time(arc.time, chain.tail_time) {
                results[i].has_head_note = true;
                results[i].head_before_layer = chain.tail_layer;
            }
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waypoints() {
        let jv = JumpValues::fixed(16.0, 1.0);
        // At the place where the notes are cut: the top of the jump.
        assert!(close(jv.jump_y_at_distance(highest_jump_y(1.0), 0.0), 1.4, 1.0e-4));
        // At the start of the jump: on the floor.
        assert!(close(jv.jump_y_at_distance(highest_jump_y(1.0), 16.0), line_y(0.0), 1.0e-4));
        // 0.25 + (0.85 - 0.25) * (1 - (3 / 16)^2)
        let [x, y] = waypoint_pos(&jv, 1.0, 0.0, 9, 3.0);
        assert!(close(x, -0.3, 1.0e-5) && close(y, 0.8289, 1.0e-3), "{} {}", x, y);
        // Half a line in the middle, a whole one at the sides, half a layer.
        assert!(close(waypoint_pos(&jv, 1.0, 0.0, 2, 3.0)[0], -0.6, 1.0e-5));
        assert!(close(waypoint_pos(&jv, 3.0, 0.0, 3, 3.0)[0], 1.5, 1.0e-5));
        assert!(close(waypoint_pos(&jv, 1.0, 0.0, 0, 3.0)[1], y + 0.3, 1.0e-5));
    }

    #[test]
    fn slider_ends() {
        let note = |time: f32, line: f32, layer: f32, color: i8| RowNote { time, line, layer, color, cut: 1 };
        let arc = |time: f32, line: f32, layer: f32, tail_time: f32, tail_line: f32, tail_layer: f32| RowSlider { chain: false, time, line, layer, tail_time, tail_line, tail_layer };

        // A single note in the top layer jumps from the floor, so does the arc from it, also with a
        // note of the other color.
        let notes = [note(1.0, 1.0, 2.0, 0)];
        let rows = process_time_rows(&notes, &[1.0, 2.0]);
        let result = process_sliders(&notes, &rows, &[arc(1.0, 1.0, 2.0, 2.0, 1.0, 1.0)])[0];
        assert!(result.has_head_note && !result.has_tail_note);
        assert_eq!((result.head_before_layer, result.tail_before_layer), (0.0, 1.0));

        // An arc at the end of another one: no continuation (only arcs with the same start time).
        let results = process_sliders(&[], &[], &[arc(1.0, 0.0, 0.0, 2.0, 1.0, 1.0), arc(2.0, 1.0, 1.0, 3.0, 0.0, 0.0)]);
        assert!(results.iter().all(|result| !result.has_head_slider && !result.has_tail_slider));
        let results = process_sliders(&[], &[], &[arc(1.0, 0.0, 0.0, 2.0, 1.0, 1.0), arc(1.0, 1.0, 1.0, 3.0, 2.0, 0.0)]);
        assert!(results[0].has_head_slider && !results[0].has_tail_slider);
        assert!(!results[1].has_head_slider && results[1].has_tail_slider);

        // The last link of a chain is a head note.
        let chain = RowSlider { chain: true, ..arc(0.5, 0.0, 0.0, 1.0, 2.0, 1.0) };
        let results = process_sliders(&[], &[], &[chain, arc(1.0, 2.0, 1.0, 2.0, 0.0, 0.0)]);
        assert!(results[1].has_head_note);
        assert_eq!(results[1].head_before_layer, 1.0);
    }

    #[test]
    fn variable_njs() {
        // 120 BPM, NJS 16: 4 beats would be 32 m, 2 beats (1 s) are 16 m.
        let beats = half_jump_duration_in_beats(16.0, 0.5, 0.0);
        assert_eq!(beats, 2.0);

        // Faster: same duration (the jump is longer), slower: longer duration.
        assert!((variable_half_jump_duration(0.5, beats, 20.0, 16.0) - 1.0).abs() < 1e-6);
        assert!((variable_half_jump_duration(0.5, beats, 8.0, 16.0) - 2.0).abs() < 1e-6);

        // Spawned 0.5 s (floor movement) plus the half jump before, for the slowest NJS.
        assert!((spawn_ahead_time(0.5, beats, 16.0, 0.0) - 1.5).abs() < 1e-6);
        assert!((spawn_ahead_time(0.5, beats, 16.0, -8.0) - 2.5).abs() < 1e-6);
        assert!((spawn_ahead_time(0.5, beats, 16.0, 4.0) - 1.5).abs() < 1e-6);
    }

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    fn close3(a: V3, b: V3, eps: f32) -> bool {
        (0..3).all(|i| close(a[i], b[i], eps))
    }

    #[test]
    fn half_jump_duration() {
        // 120 BPM, NJS 16: 4 beats would be 32 m, 2 beats are 16 m (< 18 m).
        assert!(close(half_jump_duration_in_beats(16.0, 0.5, 0.0), 2.0, 1.0e-6));
        let jv = JumpValues::new(16.0, 120.0, 0.0);
        assert!(close(jv.half_jump_duration, 1.0, 1.0e-6));
        assert!(close(jv.half_jump_distance(), 16.0, 1.0e-5));
        assert!(close(jv.spawn_ahead_time(), 1.5, 1.0e-6));

        // NJS 10 at 120 BPM: 4 beats = 20 m > 18 m -> 2 beats.
        assert!(close(half_jump_duration_in_beats(10.0, 0.5, 0.0), 2.0, 1.0e-6));
        // NJS 8 at 120 BPM: 4 beats = 16 m.
        assert!(close(half_jump_duration_in_beats(8.0, 0.5, 0.0), 4.0, 1.0e-6));
        // Offsets, at least 0.25 beats.
        assert!(close(half_jump_duration_in_beats(16.0, 0.5, 0.5), 2.5, 1.0e-6));
        assert!(close(half_jump_duration_in_beats(16.0, 0.5, -5.0), 0.25, 1.0e-6));
        // 18 m exactly is still halved (max 18 m - 0.001): NJS 18 at 60 BPM, 1 beat = 18 m.
        assert!(close(half_jump_duration_in_beats(18.0, 1.0, 0.0), 0.5, 1.0e-6));
    }

    #[test]
    fn layers() {
        assert!(close(line_x(0.0), -0.9, 1.0e-6));
        assert!(close(line_x(3.0), 0.9, 1.0e-6));
        assert!(close(line_y(0.0), 0.25, 1.0e-6));
        assert!(close(line_y(2.0), 1.45, 1.0e-6));
        assert!(close(highest_jump_y(0.0), 0.85, 1.0e-6));
        assert!(close(highest_jump_y(1.0), 1.4, 1.0e-6));
        assert!(close(highest_jump_y(2.0), 1.9, 1.0e-6));
    }

    fn note(layer: f32, before: f32) -> NoteSpawn {
        NoteSpawn {
            time: 10.0,
            start_x: line_x(1.0),
            end_x: line_x(1.0),
            before_y: line_y(before),
            highest_y: highest_jump_y(layer),
            end_rotation: 0.0,
            y_avoidance: 0.0,
            rotate_to_player: false,
            random_rotation: false,
        }
    }

    #[test]
    fn note_positions() {
        let jv = JumpValues::new(16.0, 120.0, 0.0); // hjd 1 s, half jump 16 m
        let n = note(2.0, 0.0);

        // Spawn: 1.5 s before, 100 m behind the jump start, on the floor.
        let (pos, phase) = n.position(&jv, 8.5, 0.0, 0.0);
        assert_eq!(phase, NotePhase::Floor);
        assert!(close3(pos, [line_x(1.0), 0.25, CENTER_Z + NOTE_Z_OFFSET + 16.0 + 100.0], 1.0e-3));

        // Jump start.
        let (pos, phase) = n.position(&jv, 9.0, 0.0, 0.0);
        assert_eq!(phase, NotePhase::Jump(0.0));
        assert!(close3(pos, [line_x(1.0), 0.25, CENTER_Z + NOTE_Z_OFFSET + 16.0], 1.0e-3));

        // At its time: top of the jump, 0.9 m in front of the head.
        let (pos, phase) = n.position(&jv, 10.0, 0.0, 0.0);
        assert_eq!(phase, NotePhase::Jump(0.5));
        assert!(close3(pos, [line_x(1.0), 1.9, 0.9], 1.0e-4));

        // Jump offset of the player height and head z.
        let (pos, _) = n.position(&jv, 10.0, 0.1, 0.2);
        assert!(close3(pos, [line_x(1.0), 2.0, 1.1], 1.0e-4));

        // Half way up: the parabola (3/4 of the height after half the time).
        let (pos, _) = n.position(&jv, 9.5, 0.0, 0.0);
        assert!(close(pos[1], 0.25 + (1.9 - 0.25) * 0.75, 1.0e-4));
        assert!(close(pos[2], 0.9 + 8.0, 1.0e-4));

        // After 3/4 of the jump it flies away.
        let (pos, _) = n.position(&jv, 10.75, 0.0, 0.0);
        assert!(close(pos[2], 0.9 - 12.0 - 500.0 * 0.125, 1.0e-2));
        assert!(close(jv.note_end_time(10.0), 11.0, 1.0e-6));
    }

    #[test]
    fn flip_x() {
        let jv = JumpValues::new(16.0, 120.0, 0.0);
        let mut n = note(0.0, 0.0);
        n.start_x = line_x(3.0);
        n.end_x = line_x(0.0);
        n.y_avoidance = NoteSpawn::y_avoidance_for(1.0);

        let (pos, _) = n.position(&jv, 9.0, 0.0, 0.0);
        assert!(close(pos[0], line_x(3.0), 1.0e-5));
        let (pos, _) = n.position(&jv, 9.25, 0.0, 0.0); // p = 0.125: half way, avoidance at the top
        assert!(close(pos[0], 0.0, 1.0e-5));
        let parabola = 0.25 + jv.gravity(0.6) * 0.25 - jv.gravity(0.6) * 0.25 * 0.25 * 0.5;
        assert!(close(pos[1], parabola + 0.45, 1.0e-4));
        let (pos, _) = n.position(&jv, 9.5, 0.0, 0.0);
        assert!(close(pos[0], line_x(0.0), 1.0e-5));
    }

    #[test]
    fn rotations() {
        // Euler like Unity: z, then x, then y.
        let q = Quat::euler(0.0, 0.0, 90.0);
        assert!(close3(q.rotate([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0], 1.0e-5));
        let q = Quat::euler(90.0, 0.0, 0.0);
        assert!(close3(q.rotate([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0], 1.0e-5));
        let q = Quat::euler(0.0, 90.0, 0.0);
        assert!(close3(q.rotate([0.0, 0.0, 1.0]), [1.0, 0.0, 0.0], 1.0e-5));
        let q = Quat::euler(90.0, 90.0, 0.0); // x first, then y
        assert!(close3(q.rotate([0.0, 1.0, 0.0]), [1.0, 0.0, 0.0], 1.0e-5));

        // Look rotation.
        let q = Quat::look_rotation([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]);
        assert!(close(q.w.abs(), 1.0, 1.0e-5));
        let q = Quat::look_rotation([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert!(close3(q.rotate([0.0, 0.0, 1.0]), [1.0, 0.0, 0.0], 1.0e-5));
        assert!(close3(q.rotate([0.0, 1.0, 0.0]), [0.0, 1.0, 0.0], 1.0e-5));

        // A left note (RotationAngle -90): the arrow (down, -y) points left (-x).
        let mut n = note(1.0, 0.0);
        n.end_rotation = rotation_angle(2);
        assert!(close3(n.end_rotation().rotate([0.0, -1.0, 0.0]), [-1.0, 0.0, 0.0], 1.0e-5));
        // Without random rotation: the end rotation at 1/8 of the jump.
        assert!(close3(n.jump_rotation(0.125).rotate([0.0, -1.0, 0.0]), [-1.0, 0.0, 0.0], 1.0e-4));
        assert!(close(n.jump_rotation(0.0).w.abs(), 1.0, 1.0e-6));

        // In the game space: around y (forward), mirrored.
        let g = Quat::euler(0.0, 0.0, -90.0).to_game();
        assert!(close(g[1], (45.0f32).to_radians().sin(), 1.0e-5));
        assert!(close(g[0], 0.0, 1.0e-6) && close(g[2], 0.0, 1.0e-6));
    }

    #[test]
    fn random_rotation() {
        let mut n = note(1.0, 0.0);
        n.random_rotation = true;
        // index = round(10 * 10 + 2 * (-0.3) + 2 * 0.25) = round(99.9) = 100 -> 0
        let r = RANDOM_ROTATIONS[0];
        let expected = Quat::euler(r[0] * 20.0, r[1] * 20.0, r[2] * 20.0);
        let m = n.middle_rotation();
        assert!(close(m.dot(expected).abs(), 1.0, 1.0e-5));
    }

    #[test]
    fn look_at_player() {
        let mut n = note(1.0, 0.0);
        n.rotate_to_player = true;
        let pos = [0.0, 1.4, 0.9];
        let head = [0.0, 1.7, 0.0];
        // At half the jump the front (-z) of the note faces the head.
        let rot = n.rotation(0.5, pos, head, [0.0, 1.0, 0.0]);
        let head2 = [0.0, lerp(1.7, 1.4, 0.8), 0.0];
        let to_note = normalized(sub(pos, head2));
        assert!(close3(rot.rotate([0.0, 0.0, 1.0]), to_note, 1.0e-4));
    }

    #[test]
    fn walls() {
        let jv = JumpValues::new(16.0, 120.0, 0.0);
        // The front arrives at CENTER_Z at its time.
        assert!(close(jv.obstacle_z(10.0, 2.0, 10.0), CENTER_Z, 1.0e-4));
        assert!(close(jv.obstacle_z(10.0, 2.0, 9.0), CENTER_Z + 16.0, 1.0e-4));
        assert!(close(jv.obstacle_z(10.0, 2.0, 8.5), CENTER_Z + 116.0, 1.0e-3));
        assert!(close(jv.obstacle_z(10.0, 2.0, 12.0), CENTER_Z - 32.0, 1.0e-3));
        assert!(close(jv.obstacle_end_time(10.0, 2.0), 13.0, 1.0e-6));
        // Bottom and height.
        let (y, h) = obstacle_y_height(0.0, 5.0, 0.0);
        assert!(close(y, 0.1, 1.0e-6) && close(h, 3.0, 1.0e-6));
        let (y, h) = obstacle_y_height(2.0, 3.0, 0.0);
        assert!(close(y, 1.3, 1.0e-6) && close(h, 1.8, 1.0e-6));
        // Clamped with the jump offset (player height): bottom >= 0.1 m, top <= 3.1 m.
        let (y, h) = obstacle_y_height_m(0.1, 3.0, -0.2);
        assert!(close(y, 0.1, 1.0e-6) && close(h, 3.0, 1.0e-6));
        let (y, h) = obstacle_y_height_m(0.1, 3.0, 0.3);
        assert!(close(y, 0.4, 1.0e-6) && close(h, 2.7, 1.0e-6));
        let (y, _) = obstacle_y_height(0.0, 5.0, -0.2);
        assert!(close(y, 0.1, 1.0e-6));
        // Arcs: linear.
        assert!(close(jv.arc_z(10.0, 9.0), CENTER_Z + 16.0, 1.0e-5));
    }

    #[test]
    fn chain() {
        // Head at line 1 layer 2 pointing down, tail at line 1 layer 0, 5 slices, squish 1.
        let head = [line_x(1.0), highest_jump_y(2.0)];
        let tail = [line_x(1.0), highest_jump_y(0.0)];
        let links = chain_links(head, tail, rotation_angle(1), 5, 1.0);
        assert_eq!(links.len(), 4);
        let last = links[3];
        assert!(close(last.t, 1.0, 1.0e-6));
        assert!(close(last.offset[0], 0.0, 1.0e-5) && close(last.offset[1], -1.05, 1.0e-5));
        // Straight down: no rotation.
        assert!(links.iter().all(|link| close(link.end_rotation, 0.0, 1.0e-3)));
        // Squish 0.5: the curve ends half way (t^2 = 0.25 of the way, quadratic).
        let links = chain_links(head, tail, rotation_angle(1), 5, 0.5);
        assert!(close(links[3].offset[1], -1.05 * (2.0 * 0.5 * 0.5 * 0.5 + 0.25), 1.0e-5));
        // Head pointing right, tail below: the links turn from right to down.
        // At t = 0.5 the tangent is the line from the head to the tail (straight down), at the
        // tail it still comes from the right (down left, negative like RotationAngle(DownLeft)).
        let links = chain_links(head, tail, rotation_angle(3), 3, 1.0);
        assert!(links[0].end_rotation.abs() < 1.0e-3);
        assert!(close(links[1].end_rotation, signed_angle([0.0, -1.0], [-0.525, -1.05]), 1.0e-3));
        assert!(links[1].end_rotation < 0.0 && links[1].end_rotation > -90.0);
    }

    fn rn(time: f32, line: f32, layer: f32, color: i8, cut: u8) -> RowNote {
        RowNote { time, line, layer, color, cut }
    }

    #[test]
    fn time_rows() {
        // Column: a single top note jumps from the floor (layer 0), stacked notes from 0 and 1.
        let notes = [rn(1.0, 0.0, 2.0, 0, 1), rn(2.0, 1.0, 2.0, 0, 1), rn(2.0, 1.0, 0.0, -1, CUT_NONE)];
        let r = process_time_rows(&notes, &[]);
        assert_eq!(r[0].before_jump_layer, 0.0);
        assert_eq!(r[1].before_jump_layer, 1.0);
        assert_eq!(r[2].before_jump_layer, 0.0);

        // Crossed notes (red right of blue) jump from the side of the other one.
        let notes = [rn(1.0, 2.0, 0.0, 0, 1), rn(1.0, 1.0, 0.0, 1, 1)];
        let r = process_time_rows(&notes, &[]);
        assert_eq!(r[0].flip_line, 1.0);
        assert_eq!(r[0].flip_y_side, 1.0);
        assert_eq!(r[1].flip_line, 2.0);
        assert_eq!(r[1].flip_y_side, -1.0);
        // Not crossed, or with an arc at this time: no flip.
        let notes2 = [rn(1.0, 1.0, 0.0, 0, 1), rn(1.0, 2.0, 0.0, 1, 1)];
        assert_eq!(process_time_rows(&notes2, &[])[0].flip_y_side, 0.0);
        assert_eq!(process_time_rows(&notes, &[1.0])[0].flip_y_side, 0.0);
        // Different layers: the side is turned.
        let notes = [rn(1.0, 2.0, 0.0, 0, 1), rn(1.0, 1.0, 1.0, 1, 1)];
        let r = process_time_rows(&notes, &[]);
        assert_eq!(r[0].flip_y_side, -1.0);
        assert_eq!(r[1].flip_y_side, 1.0);

        // Two down notes of one color (one line right, two layers up): turned to the line.
        let notes = [rn(1.0, 1.0, 0.0, 0, 1), rn(1.0, 2.0, 2.0, 0, 1)];
        let r = process_time_rows(&notes, &[]);
        let angle = signed_angle_to_line([0.0, -1.0], [0.6, 1.2]);
        assert!(close(angle, -(0.5f32).atan().to_degrees(), 1.0e-3));
        assert!(close(r[0].angle_offset_opt.unwrap(), angle, 1.0e-4));
        assert!(close(r[1].angle_offset_opt.unwrap(), angle, 1.0e-4));
        // Diagonal next to each other (45 deg): more than 40 deg, unchanged.
        let notes = [rn(1.0, 1.0, 0.0, 0, 1), rn(1.0, 2.0, 1.0, 0, 1)];
        assert!(process_time_rows(&notes, &[])[0].angle_offset_opt.is_none());
        // A dot up left of an up left note (on its line): the note 0 deg, the dot 45 deg more
        // (the note is no main direction).
        let notes = [rn(1.0, 2.0, 0.0, 0, 4), rn(1.0, 1.0, 1.0, 0, CUT_ANY)];
        let r = process_time_rows(&notes, &[]);
        let angle = signed_angle_to_line(direction(4), [-0.6, 0.6]);
        assert!(close(angle, 0.0, 1.0e-2));
        assert!(close(r[0].angle_offset_opt.unwrap(), angle, 1.0e-4));
        assert!(close(r[1].angle_offset_opt.unwrap(), angle + 45.0, 1.0e-4));
        // More than 40 deg: unchanged.
        let notes = [rn(1.0, 1.0, 0.0, 0, 1), rn(1.0, 3.0, 1.0, 0, 1)];
        let r = process_time_rows(&notes, &[]);
        assert!(r[0].angle_offset_opt.is_some() == (signed_angle_to_line([0.0, -1.0], [1.2, 0.6]).abs() <= 40.0));
        // Different directions: unchanged.
        let notes = [rn(1.0, 1.0, 0.0, 0, 1), rn(1.0, 2.0, 1.0, 0, 0)];
        assert!(process_time_rows(&notes, &[])[0].angle_offset_opt.is_none());
    }
}
