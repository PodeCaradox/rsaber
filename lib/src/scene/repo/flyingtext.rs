// Flying texts like in Beat Saber (FlyingScoreSpawner, MissedNoteEffectSpawner,
// BadNoteCutEffectSpawner):
// - The cut score appears at the cut point and flies to the floor 7.55 m in front of the
//   player. It is dimmed, if it isn't higher than 90% of the maximum score.
// - Missed notes and bad cuts fly away into the distance.

use std::rc::Rc;

use cgmath::{Vector3, VectorSpace};

use crate::render::model::{ModelRegistry, Window, WindowParam};
use crate::ui::{FlyingText, UILoop};
use crate::ui::slintimpl;

type V3 = Vector3<f32>;

const WINDOWS: usize = 8;
const WINDOW_SIZE: (u32, u32) = (240, 120); // [px]
const WINDOW_SCALE: (f32, f32) = (0.6, 0.3); // [m]
const DURATION: f32 = 0.7; // [s]

const SCORE_SIZE: f32 = 84.0; // [px]
const SCORE_TARGET_DEPTH: f32 = 7.55; // [m]
const SCORE_TARGET_HEIGHT: f32 = 0.1; // [m]
const SCORE_DIM_LIMIT: f32 = 0.9 * 115.0;
const SCORE_DIM_ALPHA: f32 = 0.3;

const MISS_SIZE: f32 = 64.0; // [px]
const MISS_X_SPREAD: f32 = 2.0;
const MISS_TARGET_DEPTH: f32 = 14.0; // [m]
const MISS_TARGET_HEIGHT: f32 = 1.3; // [m]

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
}

pub struct FlyingTexts {
    slots: Vec<Slot>,
    ui_loop: UILoop,
    serial: u64,
}

impl FlyingTexts {
    pub fn new(model_reg: &mut ModelRegistry, ui_loop: &UILoop) -> Self {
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
            }
        }));

        Self {
            slots,
            ui_loop: ui_loop.clone(),
            serial: 0,
        }
    }

    fn set_text(&self, index: usize, text: String, size: f32) {
        let weak = self.slots[index].weak.clone();

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                window.set_text(text.into());
                window.set_text_size(size);
            }
        });
    }

    fn show(&mut self, text: String, size: f32, start: V3, target: V3, alpha_mul: f32, id_opt: Option<u32>) {
        // Beat Saber "Kein Text und keine HUDs": no flying texts.
        if crate::settings::Settings::get().no_texts_and_huds {
            return;
        }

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

        slot.window.set_pos(&start);
        slot.window.set_opacity(alpha_mul);
        slot.window.set_visible(true);

        self.set_text(index, text, size);
    }

    fn calc_score_alpha(score: u32) -> f32 {
        if score as f32 > SCORE_DIM_LIMIT {
            1.0
        } else {
            SCORE_DIM_ALPHA
        }
    }

    // Score of a good cut (not final yet, see update_score).
    pub fn spawn_score(&mut self, id: u32, score: u32, point: &V3) {
        let target = V3::new(point.x, SCORE_TARGET_DEPTH, SCORE_TARGET_HEIGHT);
        self.show(score.to_string(), SCORE_SIZE, *point, target, Self::calc_score_alpha(score), Some(id));
    }

    // Final score of a good cut.
    pub fn update_score(&mut self, id: u32, score: u32) {
        let Some(index) = self.slots.iter().position(|slot| slot.active && slot.id_opt == Some(id)) else {
            return;
        };

        self.slots[index].alpha_mul = Self::calc_score_alpha(score);
        self.set_text(index, score.to_string(), SCORE_SIZE);
    }

    fn calc_far_target(pos: &V3) -> V3 {
        V3::new(pos.x * MISS_X_SPREAD, MISS_TARGET_DEPTH, MISS_TARGET_HEIGHT)
    }

    pub fn spawn_miss(&mut self, pos: &V3) {
        self.show("MISS".to_string(), MISS_SIZE, *pos, Self::calc_far_target(pos), 1.0, None);
    }

    pub fn spawn_bad_cut(&mut self, point: &V3) {
        self.show("X".to_string(), SCORE_SIZE, *point, Self::calc_far_target(point), 1.0, None);
    }

    pub fn update(&mut self, dt: f32) {
        for index in 0..self.slots.len() {
            let slot = &mut self.slots[index];

            if !slot.active {
                continue;
            }

            slot.age += dt;
            let t = slot.age / DURATION;

            if t >= 1.0 {
                slot.active = false;
                slot.id_opt = None;
                slot.window.set_visible(false);

                self.set_text(index, String::new(), SCORE_SIZE);
                continue;
            }

            // Slow start, so the text is readable near the player.

            let move_t = t * t;
            let fade = 1.0 - t * t * t * t;

            slot.window.set_pos(&slot.start.lerp(slot.target, move_t));
            slot.window.set_opacity(slot.alpha_mul * fade);
        }
    }
}
