// Flying texts like in Beat Saber (FlyingScoreSpawner, MissedNoteEffectSpawner,
// BadNoteCutEffectSpawner):
// - The cut score (also of chain links) appears at the cut point and flies to a point 7.55 m in
//   front of the player, 0.24 m below the floor, or 0.15 m above it in environments with floor
//   type 1. It follows the swing rating, is dimmed, if it isn't higher than 90% of the maximum
//   score of the note, and underlined with the maximum accuracy score (FlyingScoreEffect).
// - Missed notes and bad cuts (MissedNoteFlyingSpriteSpawner, BadCutFlyingSpriteSpawner): the
//   sprites "MISS" and "×" start at the note (a miss at the player plane, _spawnPosZ = 0), fade in
//   while they fly away to (sign(x) * 2, 1.3, 14) and fade out (FlyingSpriteEffect curves).

use std::rc::Rc;

use cgmath::{Vector3, VectorSpace};

use crate::render::model::{ModelRegistry, Window, WindowParam};
use crate::ui::{FlyingText, UILoop};
use crate::ui::slintimpl;

type V3 = Vector3<f32>;

const WINDOWS: usize = 16;
const WINDOW_SIZE: (u32, u32) = (240, 144); // [px]
const WINDOW_SCALE: (f32, f32) = (0.6, 0.36); // [m]
const DURATION: f32 = 0.7; // [s]

const SCORE_SIZE: f32 = 88.0; // [px] Font size 2.2 (TextMeshPro 3D: 0.1 m per unit)
const SCORE_TARGET_DEPTH: f32 = 7.55; // [m]
const SCORE_DIM_LIMIT: f32 = 0.9; // Of the maximum score
const SCORE_DIM_ALPHA: f32 = 0.3;

// FlyingScoreEffect: _moveAnimationCurve and _fadeAnimationCurve (time, value, in slope, out slope).
const SCORE_MOVE_CURVE: [(f32, f32, f32, f32); 3] = [(0.0, 0.0, 3.3401878, 3.3401878), (0.18576352, 0.62048507, 1.5404444, 1.5404444), (1.0, 1.0, 0.0, 0.0)];
const SCORE_FADE_CURVE: [(f32, f32, f32, f32); 4] = [(0.0, 0.0, 0.0, 0.0), (0.2, 1.0, 0.0, 0.0), (0.4003, 1.0, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0)];

// Beat Saber: FlyingSpriteSpawner (MissedNoteFlyingSpriteSpawner, BadCutFlyingSpriteSpawner).
const SPRITE_DURATION: f32 = 0.7; // [s] _duration
const SPRITE_X_SPREAD: f32 = 2.0; // _xSpread (times the sign of x)
const SPRITE_TARGET_DEPTH: f32 = 14.0; // [m] _targetZPos
const SPRITE_TARGET_HEIGHT: f32 = 1.3; // [m] _targetYPos
const MISS_SPAWN_DEPTH: f32 = 0.0; // [m] MissedNoteEffectSpawner._spawnPosZ (position of the spawner)

// Sprite MissedNote: 150 x 70 px at 150 px/m (1 x 0.47 m), the text fills it. Sprite BadCutNote:
// 128 x 128 px at 100 px/m, the cross 55 px (0.55 m). Here as text in the window (240 x 144 px).
const MISS_SCALE: (f32, f32) = (1.0, 0.6); // [m]
const MISS_SIZE: f32 = 118.0; // [px]
const BAD_CUT_SCALE: (f32, f32) = (1.28, 0.768); // [m]
const BAD_CUT_SIZE: f32 = 150.0; // [px]

// FlyingSpriteEffect: _moveAnimationCurve and _fadeAnimationCurve (time, value, in slope, out slope).
const SPRITE_MOVE_CURVE: [(f32, f32, f32, f32); 3] = [(0.0, 0.0, 4.531406, 4.531406), (0.15881044, 0.7196346, 1.0496378, 1.0496378), (1.0, 1.0, 0.0, 0.0)];
const SPRITE_FADE_CURVE: [(f32, f32, f32, f32); 3] = [(0.0, 0.0, 0.0, 0.0), (0.151385, 1.0, 0.024424182, 0.024424182), (1.0, 0.0, 0.0, 0.0)];

// Unity AnimationCurve.Evaluate (keys without weights: cubic Hermite between the keys).
fn eval_curve(keys: &[(f32, f32, f32, f32)], t: f32) -> f32 {
    let t = t.clamp(keys[0].0, keys[keys.len() - 1].0);

    for pair in keys.windows(2) {
        let (t0, v0, _, out0) = pair[0];
        let (t1, v1, in1, _) = pair[1];

        if t <= t1 {
            let dt = t1 - t0;
            let x = if dt > 0.0 { (t - t0) / dt } else { 0.0 };
            let (x2, x3) = (x * x, x * x * x);

            return (2.0 * x3 - 3.0 * x2 + 1.0) * v0 + (x3 - 2.0 * x2 + x) * out0 * dt + (-2.0 * x3 + 3.0 * x2) * v1 + (x3 - x2) * in1 * dt;
        }
    }

    keys[keys.len() - 1].1
}

// FlyingScoreSpawner.SpawnFlyingScore: height of the target point by InitData.spawnPosition
// (GameplayCoreInstaller: 1 for environments with floor type 1).
fn score_target_height(floor_type: u32) -> f32 {
    if floor_type == 1 { 0.25 - 0.1 } else { -0.24 }
}

// FlyingScoreEffect.RefreshScore.
fn score_alpha(score: u32, max_score: u32) -> f32 {
    if score as f32 > max_score as f32 * SCORE_DIM_LIMIT { 1.0 } else { SCORE_DIM_ALPHA }
}

// Unity: Mathf.GammaToLinearSpace.
fn gamma_to_linear(value: f32) -> f32 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

struct Slot {
    window: Rc<Window>,
    weak: slintimpl::Weak<FlyingText>,
    active: bool,
    serial: u64,
    start: V3,
    target: V3,
    age: f32,
    alpha_mul: f32,
    id_opt: Option<u32>,
    sprite: bool, // Miss or bad cut (FlyingSpriteEffect), otherwise a score.
}

pub struct FlyingTexts {
    slots: Vec<Slot>,
    ui_loop: UILoop,
    serial: u64,
    score_target_height: f32, // [m]
}

impl FlyingTexts {
    // floor_type: EnvironmentSizeData.floorType of the environment.
    pub fn new(model_reg: &mut ModelRegistry, ui_loop: &UILoop, floor_type: u32) -> Self {
        let slots = Vec::from_iter((0..WINDOWS).map(|_| {
            let window = model_reg.create(WindowParam::new(WINDOW_SIZE.0, WINDOW_SIZE.1, || FlyingText::new().unwrap()));
            window.set_visible(false);
            window.set_scale(WINDOW_SCALE.0, WINDOW_SCALE.1);

            let weak = window.as_weak::<FlyingText>();

            Slot {
                window,
                weak,
                active: false,
                serial: 0,
                start: V3::new(0.0, 0.0, 0.0),
                target: V3::new(0.0, 0.0, 0.0),
                age: 0.0,
                alpha_mul: 1.0,
                id_opt: None,
                sprite: false,
            }
        }));

        Self {
            slots,
            ui_loop: ui_loop.clone(),
            serial: 0,
            score_target_height: score_target_height(floor_type),
        }
    }

    fn set_text(&self, index: usize, text: String, size: f32, score: bool, underlined: bool) {
        let weak = self.slots[index].weak.clone();

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                window.set_text(text.into());
                window.set_text_size(size);
                window.set_score(score);
                window.set_underlined(underlined);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn show(&mut self, text: String, size: f32, scale: (f32, f32), underlined: bool, start: V3, target: V3, alpha_mul: f32, id_opt: Option<u32>) {
        let sprite = id_opt.is_none();

        // Use a free window, otherwise the oldest one.

        let index = self.slots.iter().position(|slot| !slot.active).unwrap_or_else(|| {
            self.slots.iter().enumerate().min_by_key(|(_, slot)| slot.serial).map_or(0, |(i, _)| i)
        });

        self.serial += 1;

        let slot = &mut self.slots[index];
        slot.active = true;
        slot.serial = self.serial;
        slot.start = start;
        slot.target = target;
        slot.age = 0.0;
        slot.alpha_mul = alpha_mul;
        slot.id_opt = id_opt;
        slot.sprite = sprite;

        slot.window.set_scale(scale.0, scale.1);
        slot.window.set_pos(&start);
        slot.window.set_opacity(0.0);
        slot.window.set_visible(true);

        self.set_text(index, text, size, !sprite, underlined);
    }

    // Score of a good cut (not final yet, see update_score). acc_max: maximum accuracy score.
    pub fn spawn_score(&mut self, id: u32, score: u32, max_score: u32, acc_max: bool, point: &V3) {
        // Beat Saber "Kein Text und keine HUDs" (GameplayCoreInstaller): no NoteCutScoreSpawner.
        if crate::settings::Settings::get().no_texts_and_huds {
            return;
        }

        let target = V3::new(point.x, SCORE_TARGET_DEPTH, self.score_target_height);
        self.show(score.to_string(), SCORE_SIZE, WINDOW_SCALE, acc_max, *point, target, score_alpha(score, max_score), Some(id));
    }

    // The swing rating of a good cut changed the score.
    pub fn update_score(&mut self, id: u32, score: u32, max_score: u32) {
        let Some(index) = self.slots.iter().position(|slot| slot.active && slot.id_opt == Some(id)) else {
            return;
        };

        self.slots[index].alpha_mul = score_alpha(score, max_score);

        let weak = self.slots[index].weak.clone();

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                window.set_text(score.to_string().into());
            }
        });
    }

    // FlyingSpriteSpawner.SpawnFlyingSprite: Mathf.Sign (1 for 0).
    fn calc_far_target(pos: &V3) -> V3 {
        let sign = if pos.x < 0.0 { -1.0 } else { 1.0 };
        V3::new(sign * SPRITE_X_SPREAD, SPRITE_TARGET_DEPTH, SPRITE_TARGET_HEIGHT)
    }

    // pos: position of the note (MissedNoteEffectSpawner: at the depth of the spawner).
    pub fn spawn_miss(&mut self, pos: &V3) {
        let start = V3::new(pos.x, MISS_SPAWN_DEPTH, pos.z);
        self.show("MISS".to_string(), MISS_SIZE, MISS_SCALE, false, start, Self::calc_far_target(pos), 1.0, None);
    }

    // point: cut point (BadNoteCutEffectSpawner).
    pub fn spawn_bad_cut(&mut self, point: &V3) {
        self.show("\u{00d7}".to_string(), BAD_CUT_SIZE, BAD_CUT_SCALE, false, *point, Self::calc_far_target(point), 1.0, None);
    }

    pub fn update(&mut self, dt: f32) {
        for index in 0..self.slots.len() {
            let slot = &mut self.slots[index];

            if !slot.active {
                continue;
            }

            slot.age += dt;
            let t = slot.age / if slot.sprite { SPRITE_DURATION } else { DURATION };

            if t >= 1.0 {
                slot.active = false;
                slot.id_opt = None;
                slot.window.set_visible(false);

                self.set_text(index, String::new(), SCORE_SIZE, false, false);
                continue;
            }

            let (move_t, opacity) = if slot.sprite {
                (eval_curve(&SPRITE_MOVE_CURVE, t), eval_curve(&SPRITE_FADE_CURVE, t).clamp(0.0, 1.0))
            } else {
                // FlyingScoreEffect.ManualUpdate
                (eval_curve(&SCORE_MOVE_CURVE, t), gamma_to_linear(eval_curve(&SCORE_FADE_CURVE, t).clamp(0.0, 1.0) * slot.alpha_mul))
            };

            slot.window.set_pos(&slot.start.lerp(slot.target, move_t));
            slot.window.set_opacity(opacity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // FlyingScoreEffect.RefreshScore: more than 90 % of the maximum of the note.
    #[test]
    fn score_is_dimmed_by_note_maximum() {
        assert_eq!(score_alpha(104, 115), 1.0);
        assert_eq!(score_alpha(103, 115), 0.3);
        assert_eq!(score_alpha(77, 85), 1.0); // Chain head
        assert_eq!(score_alpha(76, 85), 0.3);
        assert_eq!(score_alpha(20, 20), 1.0); // Chain link
    }

    #[test]
    fn score_target_and_curves() {
        assert_eq!(score_target_height(0), -0.24);
        assert!((score_target_height(1) - 0.15).abs() < 1.0e-6);

        assert_eq!(eval_curve(&SCORE_FADE_CURVE, 0.0), 0.0);
        assert!((eval_curve(&SCORE_FADE_CURVE, 0.3) - 1.0).abs() < 1.0e-6);
        assert_eq!(eval_curve(&SCORE_FADE_CURVE, 1.0), 0.0);
        assert!((eval_curve(&SCORE_MOVE_CURVE, 0.18576352) - 0.62048507).abs() < 1.0e-5);
        assert!((gamma_to_linear(0.3) - 0.0732).abs() < 1.0e-4);
    }
}
