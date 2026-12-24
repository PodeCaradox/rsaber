// Note spawn flash and beat lines on the floor, like Beat Saber.
//
// Beat Saber (values from the prefabs and the IL):
// - BeatEffectSpawner.HandleNoteDidStartJump: when a note (game note, bomb, chain head or link)
//   starts its jump, a BeatEffect is spawned at the start of the jump (jumpStartPos) 0.15 m
//   lower, in the color of the note (bombs: (0.1, 0.1, 0.1), the alpha is set to 1) times
//   BloomFogEnvironmentParams.noteSpawnIntensity (1). Not with "hide note spawn effect", not for
//   hidden (ghost) notes and not if the note's time + 0.1 s already passed. _effectDuration 0.4 s.
//   Environments with ceiling type 1 use the ShortBeatEffect (EffectPoolsManualInstaller).
// - BeatEffect.ManualUpdate: t = elapsed / duration; a vertical light (TubeBloomPrePassLight,
//   width 0.1 m, length 4 m from the position upwards) with the color times _lightIntensityCurve(t),
//   and a sprite (GradientStripe, 28x140 px at 128 px/m, SpriteV scale (1, 3, 1), 0.029 m up,
//   material BeatEffect: additive, _AlphaMultiplier 0.2) with the alpha _transparencyCurve(t) and
//   the scale (_spriteXScaleCurve(t), _spriteYScaleCurve(t)).
// - BeatLineManager (only bound by GameplayCoreInstaller for maps with rotation events, 90 and 360
//   degrees: the other modes have no beat lines). HandleNoteWasSpawned: every spawned note adds a highlight at its time to the
//   beat line at its beat position (the middle of its jump): x of the note, 0.05 m above the floor
//   (_linesYPosition), along the track (TubeBloomPrePassLight 500 m long, 0.02 m wide, centered).
//   Notes at the same position share a line.
// - BeatLine.ManualUpdate: per highlight t = song time - note time + move duration + half jump
//   duration; during the move (t < move duration) the alpha is _arriveFadeCurve(t / move
//   duration) * 0.8, during the first half of the jump _jumpFadeCurve((t - move) / half jump) *
//   0.8; the highlight ends at the note's time. The alphas of all highlights are summed, at most
//   _maxAlpha 1. The color is the one of light id 5 (BeatLine is a LightWithIdMonoBehaviour with
//   _ID 5), its alpha replaced.
//
// The Beat Saber lights render without bloom as a core with a baked glow; here both parts are
// drawn with the additive tube glow (p_glow.wgsl).

use std::rc::Rc;

use cgmath::{One, Quaternion, Rad, Rotation3, Vector3};

use crate::render::model::{Color, ModelRegistry, TubeLight, TubeLightParam};

use super::notemove as nm;

pub const EFFECT_DURATION: f32 = 0.4; // [s] BeatEffectSpawner._effectDuration
pub const BOMB_EFFECT_COLOR: [f32; 3] = [0.1, 0.1, 0.1]; // BeatEffectSpawner._bombColorEffect (alpha set to 1)
const SPAWN_Y_OFFSET: f32 = 0.15; // [m] below the start of the jump
const LATE_SKIP: f32 = 0.1; // [s] no effect, if the note's time + 0.1 s passed
const NOTE_SPAWN_INTENSITY: f32 = 1.0; // BloomFogEnvironmentParams.noteSpawnIntensity

const LIGHT_WIDTH: f32 = 0.1; // [m] TubeBloomPrePassLight._width of the BeatEffect
const LIGHT_LENGTH: f32 = 4.0; // [m] _length (_center 0: from the position upwards)
const SPRITE_W: f32 = 28.0 / 128.0; // [m] GradientStripe
const SPRITE_H: f32 = 140.0 / 128.0 * 3.0; // [m] times the scale of SpriteV
const SPRITE_Y: f32 = 0.029; // [m]
const SPRITE_ALPHA_MUL: f32 = 0.2; // material BeatEffect _AlphaMultiplier

const LINES_Y: f32 = 0.05; // [m] BeatLineManager._linesYPosition
const LINE_WIDTH: f32 = 0.02; // [m] TubeBloomPrePassLight._width of the BeatLine
const LINE_LENGTH: f32 = 500.0; // [m] _length, _center 0.5
const LINE_BAKED_GLOW_SCALE: f32 = 2.0; // _bakedGlowWidthScale
const LINE_ALPHA_MUL: f32 = 0.8; // BeatLine._alphaMul
const LINE_MAX_ALPHA: f32 = 1.0; // BeatLine._maxAlpha
const LINE_LIGHT_ID: i32 = 5; // BeatLine._ID

const MAX_EFFECTS: usize = 48;
const MAX_LINES: usize = 24;

// Unity AnimationCurve key: time, value, in slope, out slope (Hermite between the keys).
type Key = (f32, f32, f32, f32);

const LIGHT_INTENSITY_CURVE: [Key; 3] = [(0.0, 0.0, 0.0, 0.0), (0.15, 0.7, 0.02, 0.02), (1.0, 0.0, 0.0, 0.0)];
const SPRITE_X_SCALE_CURVE: [Key; 2] = [(0.0, 2.5, -2.59, -2.59), (0.9, 0.0, 0.0, 0.0)];
const SPRITE_Y_SCALE_CURVE: [Key; 2] = [(0.0, 0.0, 20.0, 20.0), (1.0, 20.0, 0.0, 0.0)];
const TRANSPARENCY_CURVE: [Key; 4] = [(0.0, 0.0, 0.0, 0.0), (0.051, 0.599, 0.02, 0.02), (0.2, 0.2, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0)];
// ShortBeatEffect (ceiling type 1).
const SHORT_SPRITE_Y_SCALE_CURVE: [Key; 2] = [(0.0, 0.0, 4.0, 4.0), (1.0, 4.0, 0.0, 0.0)];
const SHORT_TRANSPARENCY_CURVE: [Key; 4] = [(0.0, 0.0, 0.0, 0.0), (0.051, 0.601, 0.02, 0.02), (0.201, 0.351, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0)];
// TubeBloomPrePassLight._bloomFogIntensityMultiplier of the BeatEffect / ShortBeatEffect.
const BLOOM_FOG_INTENSITY: f32 = 0.5;
const SHORT_BLOOM_FOG_INTENSITY: f32 = 1.2;

const ARRIVE_FADE_CURVE: [Key; 3] = [(0.0, 0.0, 1.25, 1.25), (0.8, 1.0, 0.0, 0.0), (1.0, 0.2, -4.0, -4.0)];
const JUMP_FADE_CURVE: [Key; 2] = [(0.0, 0.2, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0)];

// Unity AnimationCurve.Evaluate (clamped, cubic Hermite with the slopes of the keys).
pub fn eval_curve(keys: &[Key], t: f32) -> f32 {
    let (first, last) = (keys[0], keys[keys.len() - 1]);
    if t <= first.0 {
        return first.1;
    }
    if t >= last.0 {
        return last.1;
    }

    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t <= b.0 {
            let dt = b.0 - a.0;
            if dt <= 0.0 {
                return b.1;
            }
            let s = (t - a.0) / dt;
            let (s2, s3) = (s * s, s * s * s);
            let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
            let h10 = s3 - 2.0 * s2 + s;
            let h01 = -2.0 * s3 + 3.0 * s2;
            let h11 = s3 - s2;
            return h00 * a.1 + h10 * dt * a.3 + h01 * b.1 + h11 * dt * b.2;
        }
    }

    last.1
}

// A note for the effects.
#[derive(Clone, Copy)]
pub struct BeatNote {
    pub time: f32, // [s]
    pub spawn_time: f32, // [s] the note is spawned (beat lines)
    pub jv_opt: Option<nm::JumpValues>, // Own jump, otherwise the one at the current time.
    pub start_x: f32,
    pub end_x: f32,
    pub before_y: f32,
    pub color_opt: Option<[f32; 3]>, // None: bomb
    pub hidden: bool, // Ghost note (NoteController.hidden)
}

// Alpha of a beat line highlight at the song time (None: finished), BeatLine.ManualUpdate.
pub fn line_highlight_alpha(note_time: f32, song_time: f32, move_duration: f32, half_jump: f32) -> Option<f32> {
    let t = song_time - note_time + move_duration + half_jump;
    if t >= move_duration + half_jump {
        return None;
    }

    Some(if t < move_duration {
        eval_curve(&ARRIVE_FADE_CURVE, t / move_duration) * LINE_ALPHA_MUL
    } else {
        eval_curve(&JUMP_FADE_CURVE, (t - move_duration) / half_jump) * LINE_ALPHA_MUL
    })
}

// BeatEffect at the effect time t (0..1): light intensity, sprite alpha, sprite scale x and y.
pub fn effect_state(t: f32, short: bool) -> (f32, f32, f32, f32) {
    let light = eval_curve(&LIGHT_INTENSITY_CURVE, t);
    let alpha = if short { eval_curve(&SHORT_TRANSPARENCY_CURVE, t) } else { eval_curve(&TRANSPARENCY_CURVE, t) };
    let sx = eval_curve(&SPRITE_X_SCALE_CURVE, t);
    let sy = if short { eval_curve(&SHORT_SPRITE_Y_SCALE_CURVE, t) } else { eval_curve(&SPRITE_Y_SCALE_CURVE, t) };
    (light, alpha, sx, sy)
}

// Time of the curves (0..1) after the elapsed real time, None: finished (BeatEffect.ManualUpdate).
// With Faster Song the effect isn't faster.
fn effect_time(elapsed: f32) -> Option<f32> {
    (elapsed <= EFFECT_DURATION).then_some((elapsed / EFFECT_DURATION).clamp(0.0, 1.0))
}

struct Effect {
    light: Rc<TubeLight>,
    sprite: Rc<TubeLight>,
    elapsed_opt: Option<f32>, // [s] real time since the spawn (Time.deltaTime, not the song time)
    color: [f32; 3],
    pos: Vector3<f32>, // game space
}

struct Line {
    tube: Rc<TubeLight>,
    key_opt: Option<(i32, i32)>, // x and y in mm
    highlights: Vec<f32>, // note times
}

pub struct BeatFx {
    notes: Box<[BeatNote]>, // sorted by time
    jump_index: usize,
    spawn_order: Box<[usize]>, // notes sorted by spawn time
    spawn_index: usize,
    effects: Box<[Effect]>,
    lines: Box<[Line]>,
    hide_spawn_effect: bool,
    short: bool,
    line_color: [f32; 3],
    line_color_set: bool,
}

// Up in the game space (z up).
fn up_rot() -> Quaternion<f32> {
    // The tube runs along its local z axis, which is already up in the game space.
    Quaternion::one()
}

// Along the track (game y = Beat Saber z).
fn track_rot() -> Quaternion<f32> {
    Quaternion::from_angle_x(Rad(-std::f32::consts::FRAC_PI_2))
}

impl BeatFx {
    // short: ShortBeatEffect (EnvironmentSizeData.ceilingType 1).
    pub fn new(model_reg: &mut ModelRegistry, mut notes: Vec<BeatNote>, hide_spawn_effect: bool, short: bool, beat_lines: bool) -> Self {
        notes.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut spawn_order: Vec<usize> = (0..notes.len()).collect();
        spawn_order.sort_by(|a, b| notes[*a].spawn_time.total_cmp(&notes[*b].spawn_time));

        let effects = (0..if hide_spawn_effect { 0 } else { MAX_EFFECTS }).map(|_| {
            let light = model_reg.create(TubeLightParam::new());
            let sprite = model_reg.create(TubeLightParam::new());
            // Light: core of the tube width, its glow; sprite: soft stripe (gradient).
            light.set_glow_param([0.5, 1.0, 0.0, 0.1]);
            sprite.set_glow_param([0.02, 1.0, 0.0, 0.5]);
            light.set_visible(false);
            sprite.set_visible(false);
            Effect { light, sprite, elapsed_opt: None, color: [0.0; 3], pos: Vector3::new(0.0, 0.0, 0.0) }
        }).collect();

        let lines = (0..if beat_lines { MAX_LINES } else { 0 }).map(|_| {
            let tube = model_reg.create(TubeLightParam::new());
            let radius = LINE_WIDTH * 0.5 * LINE_BAKED_GLOW_SCALE;
            tube.set_glow_param([0.5, 1.0, 0.0, 0.01]);
            tube.set_transform(&Vector3::new(radius, radius, LINE_LENGTH), &track_rot(), &Vector3::new(0.0, 0.0, 0.0));
            tube.set_visible(false);
            Line { tube, key_opt: None, highlights: Vec::new() }
        }).collect();

        Self {
            notes: notes.into_boxed_slice(),
            jump_index: 0,
            spawn_order: spawn_order.into_boxed_slice(),
            spawn_index: 0,
            effects,
            lines,
            hide_spawn_effect,
            short,
            line_color: [0.0; 3],
            line_color_set: false,
        }
    }

    // jv: jump at the current time, head_z: Beat Saber z of the head, light5_opt: state of light
    // id 5 of the environment (rgb, alpha).
    pub fn update(&mut self, song_time: f32, jv: &nm::JumpValues, head_z: f32, light5_opt: Option<[f32; 4]>) {
        // Light id 5 sets the color of the lines (ColorWasSet, the alpha is replaced).
        if let Some(state) = light5_opt && state[3] > 0.0 {
            self.line_color = [state[0], state[1], state[2]];
            self.line_color_set = true;
        }

        // Spawn effects at the start of the jump.

        while self.jump_index < self.notes.len() {
            let note = self.notes[self.jump_index];
            let njv = note.jv_opt.unwrap_or(*jv);
            if song_time < note.time - njv.half_jump_duration {
                break;
            }
            self.jump_index += 1;

            if self.hide_spawn_effect || note.hidden || note.time + LATE_SKIP < song_time {
                continue;
            }

            let color = note.color_opt.unwrap_or(BOMB_EFFECT_COLOR);
            let z = njv.move_end_z(nm::NOTE_Z_OFFSET) + head_z;
            let pos = nm::to_game([note.start_x, note.before_y - SPAWN_Y_OFFSET, z]);

            if let Some(effect) = self.effects.iter_mut().find(|effect| effect.elapsed_opt.is_none()) {
                effect.elapsed_opt = Some(0.0);
                effect.color = [color[0] * NOTE_SPAWN_INTENSITY, color[1] * NOTE_SPAWN_INTENSITY, color[2] * NOTE_SPAWN_INTENSITY];
                effect.pos = Vector3::new(pos[0], pos[1], pos[2]);
            }
        }

        // Beat lines: highlights of the spawned notes.

        while self.spawn_index < self.spawn_order.len() {
            let note = self.notes[self.spawn_order[self.spawn_index]];
            if song_time < note.spawn_time {
                break;
            }
            self.spawn_index += 1;

            // Beat position: middle of the jump (x and y), the key of the line.
            let x = (note.start_x + note.end_x) * 0.5;
            let key = ((x * 1000.0).round() as i32, (note.before_y * 1000.0).round() as i32);

            let index = match self.lines.iter().position(|line| line.key_opt == Some(key)) {
                Some(index) => Some(index),
                None => self.lines.iter().position(|line| line.key_opt.is_none()),
            };

            if let Some(index) = index {
                let line = &mut self.lines[index];
                if line.key_opt.is_none() {
                    line.key_opt = Some(key);
                    let center = LINE_LENGTH * 0.5;
                    let radius = LINE_WIDTH * 0.5 * LINE_BAKED_GLOW_SCALE;
                    // Along the track, centered at the line (500 m: it runs through the whole scene).
                    line.tube.set_transform(&Vector3::new(radius, radius, LINE_LENGTH), &track_rot(), &Vector3::new(x, -center, LINES_Y));
                }
                line.highlights.push(note.time);
            }
        }

        let color = self.line_color;
        for line in self.lines.iter_mut() {
            if line.key_opt.is_none() {
                continue;
            }

            let mut alpha = 0.0;
            let mut i = line.highlights.len();
            while i > 0 {
                i -= 1;
                let note_time = line.highlights[i];
                match line_highlight_alpha(note_time, song_time, nm::MOVE_DURATION, jv.half_jump_duration) {
                    Some(a) => alpha += a,
                    None => {
                        line.highlights.remove(i);
                    },
                }
            }

            if line.highlights.is_empty() {
                line.key_opt = None;
                line.tube.set_visible(false);
                continue;
            }

            let alpha = alpha.min(LINE_MAX_ALPHA);
            line.tube.set_color(&Color([color[0] * alpha, color[1] * alpha, color[2] * alpha]));
            line.tube.set_visible(self.line_color_set && alpha > 0.0);
        }
    }

    // Animation of the spawned effects, dt: real time since the last frame [s]. They go on in the
    // pause and after the level failed.
    pub fn update_effects(&mut self, dt: f32) {
        let bloom = if self.short { SHORT_BLOOM_FOG_INTENSITY } else { BLOOM_FOG_INTENSITY };

        for effect in self.effects.iter_mut() {
            let Some(elapsed) = &mut effect.elapsed_opt else {
                continue;
            };

            *elapsed += dt;
            let Some(t) = effect_time(*elapsed) else {
                effect.elapsed_opt = None;
                effect.light.set_visible(false);
                effect.sprite.set_visible(false);
                continue;
            };

            let (light, alpha, sx, sy) = effect_state(t, self.short);
            let c = effect.color;

            let r = LIGHT_WIDTH * 0.5 * (1.0 + bloom);
            effect.light.set_color(&Color([c[0] * light, c[1] * light, c[2] * light]));
            effect.light.set_transform(&Vector3::new(r, r, LIGHT_LENGTH), &up_rot(), &effect.pos);
            effect.light.set_visible(light > 0.0);

            let a = alpha * SPRITE_ALPHA_MUL;
            let w = (SPRITE_W * sx * 0.5).max(1.0e-4);
            let h = SPRITE_H * sy;
            effect.sprite.set_color(&Color([c[0] * a, c[1] * a, c[2] * a]));
            effect.sprite.set_transform(&Vector3::new(w, w, h.max(1.0e-4)), &up_rot(), &(effect.pos + Vector3::new(0.0, 0.0, SPRITE_Y - h * 0.5)));
            effect.sprite.set_visible(a > 0.0 && sx > 0.0 && h > 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_like_unity() {
        // Key values are hit exactly, outside the range the curve is clamped.
        assert!((eval_curve(&LIGHT_INTENSITY_CURVE, 0.15) - 0.7).abs() < 1.0e-5);
        assert_eq!(eval_curve(&LIGHT_INTENSITY_CURVE, 2.0), 0.0);
        assert_eq!(eval_curve(&SPRITE_X_SCALE_CURVE, 0.95), 0.0);
        // Hermite: y scale 0 (out slope 20) -> 20 (in slope 0): 0.125 * 20 + 0.5 * 20 at the middle.
        assert!((eval_curve(&SPRITE_Y_SCALE_CURVE, 0.5) - 12.5).abs() < 1.0e-4);
    }

    #[test]
    fn beat_line_phases() {
        let (move_d, hjd) = (0.5, 0.6);
        // Spawned before the move: nothing yet.
        assert_eq!(line_highlight_alpha(10.0, 10.0 - move_d - hjd, move_d, hjd), Some(0.0));
        // Arrive fade at 80 % of the move: 1 * 0.8.
        let a = line_highlight_alpha(10.0, 10.0 - hjd - move_d * 0.2, move_d, hjd).unwrap();
        assert!((a - 0.8).abs() < 1.0e-4);
        // Start of the jump: jump fade 0.2 * 0.8.
        let a = line_highlight_alpha(10.0, 10.0 - hjd, move_d, hjd).unwrap();
        assert!((a - 0.16).abs() < 1.0e-4);
        // At the note's time the highlight ends.
        assert_eq!(line_highlight_alpha(10.0, 10.0, move_d, hjd), None);
    }

    #[test]
    fn effect_in_real_time() {
        assert_eq!(effect_time(0.0), Some(0.0));
        assert_eq!(effect_time(0.2), Some(0.5));
        assert_eq!(effect_time(0.4), Some(1.0));
        assert_eq!(effect_time(0.41), None);
    }

    #[test]
    fn effect_ends_dark() {
        let (light, alpha, _, _) = effect_state(1.0, false);
        assert_eq!((light, alpha), (0.0, 0.0));
        let (_, alpha_short, _, sy_short) = effect_state(0.201, true);
        assert!((alpha_short - 0.351).abs() < 1.0e-4);
        assert!(sy_short < 1.0);
    }
}
