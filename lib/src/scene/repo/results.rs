// Results after a level like in Beat Saber, derived from Beat Saber's code and data:
// - ResultsViewController (SetDataToUI, DidActivate): the shown data, the "LevelCleared" clip and
//   the fireworks on a new highscore,
// - SoloFreePlayFlowCoordinator (ProcessLevelCompletionResultsAfterLevelDidFinish, IsNewHighScore,
//   HandleResultsViewController*): highscore, menu lights presets of the results,
// - MenuLightsManager: the transition of the menu lights,
// - FireworksController / FireworkItemController with the FireworkItem prefab: the fireworks.

use cgmath::{InnerSpace, Vector3};

use crate::environment::gamma_to_linear;
use crate::songdef::SongDifficulty;

// ResultsViewController.DidActivate: StartFireworksAfterDelay(1.95), only for a cleared level with
// a new highscore, together with SongPreviewPlayer.CrossfadeTo(_levelClearedAudioClip, -4, 0,
// length).
pub const FIREWORKS_DELAY: f32 = 1.95; // [s]
pub const LEVEL_CLEARED_MUSIC_VOLUME: f32 = -4.0; // [dB]

// SoloFreePlayFlowCoordinator: MenuLightsManager.SetColorPreset(.., animated, 0.5).
pub const LIGHTS_TRANSITION: f32 = 0.5; // [s]

// SoloFreePlayFlowCoordinator.IsNewHighScore: highScore < modified score. Beat Saber computes it
// only outside the practice mode; "NEUE HÖCHSTPUNKTZAHL" and the fireworks are shown only for a
// cleared level (SetDataToUI returns before for a failed one, DidActivate checks the end state).
// prev_opt: the highscore before the level (None: never played, highScore 0).
pub fn is_new_highscore(prev_opt: Option<u32>, score: u32, cleared: bool, practice: bool) -> bool {
    cleared && !practice && prev_opt.unwrap_or(0) < score
}

// SetDataToUI: goodCutsCount + missedCutsCount + badCutsCount after the slash.
pub fn total_notes(good_cuts: u32, bad_cuts: u32, missed: u32) -> u32 {
    good_cuts + missed + bad_cuts
}

// SetDataToUI: Localization "STATS_FULL_COMBO" or "STATS_MAX_COMBO" + " " + maxCombo (German:
// "Volle Combo", "Max. Combo"), shown in upper case (TMP font style UpperCase of ComboText).
pub fn combo_text(full_combo: bool, max_combo: u32) -> String {
    if full_combo {
        "VOLLE COMBO".to_string()
    } else {
        format!("MAX. COMBO {}", max_combo)
    }
}

// LevelBar.SetupData: BeatmapDifficultyMethods.Name (Localization DIFFICULTY_*, the German
// texts are the English ones).
pub fn difficulty_name(difficulty: SongDifficulty) -> &'static str {
    match difficulty {
        SongDifficulty::Easy => "Easy",
        SongDifficulty::Normal => "Normal",
        SongDifficulty::Hard => "Hard",
        SongDifficulty::Expert => "Expert",
        SongDifficulty::ExpertPlus => "Expert+",
    }
}

// Menu lights presets (MenuLightsPresetSO) of SoloFreePlayFlowCoordinator: the light id 1 lights
// the menu floor (MaterialLightWithId of BasicMenuGround) and the fog ring
// (InstancedMaterialLightWithId of MenuFogRing), the only menu lights of rsaber:
// - _defaultLightsPreset FreePlayMenuLightsPreset: MenuEnvLight3 (0.204, 0.333, 0.416), intensity 1,
// - _resultsClearedLightsPreset ResultsMenuLightsPreset: MenuEnvLight3, intensity 0.8,
// - _resultsFailedLightsPreset ResultsFailedMenuLightsPreset: MenuEnvLight1 (1, 0.125, 0.125),
//   intensity 0.3.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuLightsPreset {
    Default,
    ResultsCleared,
    ResultsFailed,
}

const MENU_ENV_LIGHT_3: [f32; 3] = [0.203_921_57, 0.333_333_34, 0.415_686_28];
const MENU_ENV_LIGHT_1: [f32; 3] = [1.0, 0.125_490_2, 0.125_490_2];

impl MenuLightsPreset {
    // Color of light id 1 (LightIdColorPair: gamma color, alpha = intensity).
    pub fn light1(self) -> [f32; 4] {
        let (rgb, intensity) = match self {
            MenuLightsPreset::Default => (MENU_ENV_LIGHT_3, 1.0),
            MenuLightsPreset::ResultsCleared => (MENU_ENV_LIGHT_3, 0.8),
            MenuLightsPreset::ResultsFailed => (MENU_ENV_LIGHT_1, 0.3),
        };

        [rgb[0], rgb[1], rgb[2], intensity]
    }
}

// MaterialLightWithId of BasicMenuGround (_PrivatePointLightColor): _multiplyColorWithAlpha,
// _colorMultiplier 5.5.
const FLOOR_LIGHT_MULTIPLIER: f32 = 5.5;
// InstancedMaterialLightWithId of MenuFogRing: _intensity 3 (alpha), color not multiplied.
const FOG_RING_INTENSITY: f32 = 3.0;

// MenuLightsManager: SetColorPreset(preset, animated, duration) lerps from the current colors to the
// colors of the preset (Color.Lerp of the gamma colors) with a FloatTween (0 to 1, EaseType
// OutCubic), not animated the colors are set at once. The same preset again changes nothing.
pub struct MenuLights {
    preset: MenuLightsPreset,
    from: [f32; 4],
    to: [f32; 4],
    elapsed: f32,
    duration: f32, // 0: not animated (to is the current color)
}

impl MenuLights {
    pub fn new() -> Self {
        let to = MenuLightsPreset::Default.light1();

        Self {
            preset: MenuLightsPreset::Default,
            from: to,
            to,
            elapsed: 0.0,
            duration: 0.0,
        }
    }

    pub fn set_preset(&mut self, preset: MenuLightsPreset, animated: bool, duration: f32) {
        if preset == self.preset {
            return;
        }

        self.preset = preset;

        if animated && duration > 0.0 {
            self.from = self.get_color();
            self.elapsed = 0.0;
            self.duration = duration;
        } else {
            self.duration = 0.0;
        }

        self.to = preset.light1();
    }

    pub fn update(&mut self, dt: f32) {
        if self.duration > 0.0 {
            self.elapsed += dt;
            if self.elapsed >= self.duration {
                self.duration = 0.0; // HandleTweenFinished: SetTargetColors
            }
        }
    }

    // Current color of light id 1 (gamma color, alpha = intensity).
    pub fn get_color(&self) -> [f32; 4] {
        if self.duration <= 0.0 {
            return self.to;
        }

        let t = ease_out_cubic((self.elapsed / self.duration).clamp(0.0, 1.0));
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }

    // Linear color of the point light of the menu floor.
    pub fn get_floor_light(&self) -> [f32; 3] {
        let c = self.get_color();
        std::array::from_fn(|i| gamma_to_linear(c[i] * c[3] * FLOOR_LIGHT_MULTIPLIER))
    }

    // _Color of the fog ring: linear rgb, alpha = intensity * 3 (see MENU_FOG_RING_COLOR).
    pub fn get_fog_ring_color(&self) -> [f32; 4] {
        let c = self.get_color();
        [gamma_to_linear(c[0]), gamma_to_linear(c[1]), gamma_to_linear(c[2]), c[3] * FOG_RING_INTENSITY]
    }
}

// Tweening.EaseType.OutCubic
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t;
    1.0 - u * u * u
}

// Fireworks of the results (FireworksController in the menu scene at (0, 11.39, 12.57), Unity
// y up; rsaber z up: (x, z, y)): firework items spawned at random positions in _spawnSize
// (20, 10, 2) around it, one after another with a random interval (_minSpawnInterval 0.2,
// _maxSpawnInterval 1).
pub const FIREWORKS_CENTER: [f32; 3] = [0.0, 12.57, 11.39];
const FIREWORKS_SPAWN_SIZE: [f32; 3] = [20.0, 2.0, 10.0];
const FIREWORKS_INTERVAL: (f32, f32) = (0.2, 1.0);

// FireworkItem prefab, its particle system: one burst of 70 particles from a sphere (radius 0.01,
// so straight out in all directions), start speed 30 (times _minSpeedMultiplier 0.8 ..
// _maxSpeedMultiplier 1.16 per item: _randomizeSpeed), lifetime 1 .. 1.5 s, size 0.06, no gravity,
// limit velocity 0.02 m/s with dampen 0.15 (per 1/30 s, see cutfx.rs), start color _lightsColor
// (0, 0.753, 1) (_randomizeColor off), alpha over the lifetime (sparkling, see FIREWORK_ALPHA).
const FIREWORK_PARTICLES: usize = 70;
const FIREWORK_SPEED: f32 = 30.0;
const FIREWORK_SPEED_MUL: (f32, f32) = (0.8, 1.16);
const FIREWORK_LIFETIME: (f32, f32) = (1.0, 1.5);
pub const FIREWORK_SIZE: f32 = 0.06;
// ParticleSystemRenderer: render mode Stretch, length scale 1, velocity scale 0.05 (the length is
// size + speed * 0.05), material FireworkExplosion (SQUARE_ALPHA, additive).
const FIREWORK_VELOCITY_SCALE: f32 = 0.05;
const FIREWORK_LIMIT: (f32, f32) = (0.02, 0.15); // (speed limit [m/s], dampen per 1/30 s)
const FIREWORK_COLOR: [f32; 3] = [0.0, 0.752_941_2, 1.0]; // Gamma
// ColorModule alpha keys (time, alpha).
const FIREWORK_ALPHA: [(f32, f32); 8] = [(0.044, 0.0), (0.097, 1.0), (0.662, 1.0), (0.865, 0.0), (0.918, 0.773), (0.944, 0.0), (0.968, 0.373), (1.0, 0.0)];
// FireworkItemController: the explosion sound after the time the sound needs to the center
// (|position| / 343), a random clip (RandomObjectPicker, at most one per 0.2 s), pitch 0.8 .. 1.2;
// AudioSource volume 0.6, 3D with linear rolloff (min distance 1, max distance 100).
const SOUND_SPEED: f32 = 343.0;
const SOUND_MIN_PICK_INTERVAL: f32 = 0.2;
pub const SOUND_PITCH: (f32, f32) = (0.8, 1.2);
pub const SOUND_VOLUME: f32 = 0.6;
const SOUND_DISTANCE: (f32, f32) = (1.0, 100.0);
// The item is done after the light flash (_lightFlashDuration 1.5) and when its particles are gone.
const FIREWORK_LIGHT_FLASH: f32 = 1.5;

struct FireworkParticle {
    pos: Vector3<f32>,
    vel: Vector3<f32>,
    age: f32,
    lifetime: f32,
}

struct FireworkItem {
    pos: Vector3<f32>,
    age: f32,
    sound_delay: f32,
    sound_fired: bool,
    particles: Vec<FireworkParticle>,
}

// A sound to play: (clip index, pitch, volume of the AudioSource with the rolloff).
pub struct FireworkSound {
    pub clip: usize,
    pub pitch: f32,
    pub volume: f32,
}

pub struct Fireworks {
    enabled: bool,
    next_spawn: f32, // [s] until the next item
    items: Vec<FireworkItem>,
    random: u32,
    since_pick: f32, // [s] since the last picked clip
}

impl Fireworks {
    pub fn new(seed: u32) -> Self {
        Self {
            enabled: false,
            next_spawn: 0.0,
            items: Vec::new(),
            random: seed | 1,
            since_pick: f32::INFINITY,
        }
    }

    // FireworksController.enabled: spawning starts at once (OnEnable starts the spawning
    // coroutine), disabled the items already fired finish (OnDisable stops the spawning only).
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.next_spawn = 0.0;
        }

        self.enabled = enabled;
    }

    pub fn is_idle(&self) -> bool {
        !self.enabled && self.items.is_empty()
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

    fn rand_dir(&mut self) -> Vector3<f32> {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();

        Vector3::new(r * a.cos(), r * a.sin(), z)
    }

    fn spawn(&mut self) {
        let offset: [f32; 3] = std::array::from_fn(|i| (self.rand() - 0.5) * FIREWORKS_SPAWN_SIZE[i]);
        let pos = Vector3::new(FIREWORKS_CENTER[0] + offset[0], FIREWORKS_CENTER[1] + offset[1], FIREWORKS_CENTER[2] + offset[2]);
        let speed = FIREWORK_SPEED * self.rand_range(FIREWORK_SPEED_MUL);

        let particles = (0..FIREWORK_PARTICLES).map(|_| {
            let dir = self.rand_dir();

            FireworkParticle {
                pos,
                vel: dir * speed,
                age: 0.0,
                lifetime: self.rand_range(FIREWORK_LIFETIME),
            }
        }).collect();

        self.items.push(FireworkItem {
            pos,
            age: 0.0,
            sound_delay: pos.magnitude() / SOUND_SPEED,
            sound_fired: false,
            particles,
        });
    }

    // Simulation of dt [s]; listener: position of the head (rolloff of the sounds). Returns the
    // sounds to play now.
    pub fn update(&mut self, dt: f32, listener: &Vector3<f32>) -> Vec<FireworkSound> {
        let mut sounds = Vec::new();
        self.since_pick += dt;

        // Spawning (SpawningCoroutine: spawn, then wait a random interval).

        if self.enabled {
            self.next_spawn -= dt;
            while self.next_spawn <= 0.0 {
                self.spawn();
                self.next_spawn += self.rand_range(FIREWORKS_INTERVAL);
            }
        }

        // Particles (limit velocity: the speed above the limit is reduced by dampen per 1/30 s).

        let dampen = 1.0 - (1.0 - FIREWORK_LIMIT.1).powf(dt * 30.0);
        for item in self.items.iter_mut() {
            item.age += dt;

            for particle in item.particles.iter_mut() {
                particle.age += dt;
                particle.pos += particle.vel * dt;

                let speed = particle.vel.magnitude();
                if speed > FIREWORK_LIMIT.0 {
                    let limited = speed - (speed - FIREWORK_LIMIT.0) * dampen;
                    particle.vel *= limited / speed;
                }
            }

            item.particles.retain(|particle| particle.age < particle.lifetime);
        }

        // Explosion sounds.

        for i in 0..self.items.len() {
            let item = &self.items[i];
            if item.sound_fired || item.age <= item.sound_delay {
                continue;
            }

            let distance = (item.pos - listener).magnitude();
            self.items[i].sound_fired = true;

            if self.since_pick >= SOUND_MIN_PICK_INTERVAL {
                self.since_pick = 0.0;
                let clip = (self.rand() * 6.0) as usize;
                let pitch = self.rand_range(SOUND_PITCH);
                sounds.push(FireworkSound {
                    clip: clip.min(5),
                    pitch,
                    volume: SOUND_VOLUME * linear_rolloff(distance),
                });
            }
        }

        self.items.retain(|item| !item.particles.is_empty() || item.age < FIREWORK_LIGHT_FLASH || !item.sound_fired);

        sounds
    }

    // The visible particles as streaks: (head position, velocity, length, linear rgb multiplied
    // by alpha * saturate(alpha) (SQUARE_ALPHA)).
    pub fn for_each_particle(&self, mut f: impl FnMut(&Vector3<f32>, &Vector3<f32>, f32, [f32; 3])) {
        let rgb = FIREWORK_COLOR.map(gamma_to_linear);

        for item in self.items.iter() {
            for particle in item.particles.iter() {
                let alpha = eval_alpha(particle.age / particle.lifetime);
                if alpha > 0.0 {
                    let length = streak_length(particle.vel.magnitude());
                    let a2 = alpha * alpha.clamp(0.0, 1.0);
                    f(&particle.pos, &particle.vel, length, rgb.map(|c| c * a2));
                }
            }
        }
    }

    #[cfg(test)]
    pub fn particle_count(&self) -> usize {
        self.items.iter().map(|item| item.particles.len()).sum()
    }
}

impl Default for Fireworks {
    fn default() -> Self {
        Self::new(0x2545_F491)
    }
}

// Length of a stretched particle [m] (Unity: size * length scale + speed * velocity scale).
pub fn streak_length(speed: f32) -> f32 {
    FIREWORK_SIZE + speed * FIREWORK_VELOCITY_SCALE
}

// Unity AudioRolloffMode.Linear
fn linear_rolloff(distance: f32) -> f32 {
    let (min, max) = SOUND_DISTANCE;
    (1.0 - (distance - min) / (max - min)).clamp(0.0, 1.0)
}

fn eval_alpha(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let keys = &FIREWORK_ALPHA;

    if t <= keys[0].0 {
        return keys[0].1;
    }

    for pair in keys.windows(2) {
        let (t0, a0) = pair[0];
        let (t1, a1) = pair[1];
        if t <= t1 {
            return a0 + (a1 - a0) * (t - t0) / (t1 - t0);
        }
    }

    keys[keys.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highscore() {
        assert!(is_new_highscore(None, 1, true, false)); // First play: highScore 0.
        assert!(!is_new_highscore(None, 0, true, false)); // 0 < 0 is false.
        assert!(is_new_highscore(Some(1000), 1001, true, false));
        assert!(!is_new_highscore(Some(1000), 1000, true, false)); // Same score: no new highscore.
        assert!(!is_new_highscore(Some(1000), 900, true, false));
        assert!(!is_new_highscore(None, 5000, true, true)); // Practice mode.
        assert!(!is_new_highscore(None, 5000, false, false)); // Failed level.
    }

    #[test]
    fn good_cuts_and_combo() {
        assert_eq!(total_notes(120, 3, 7), 130);
        assert_eq!(combo_text(true, 130), "VOLLE COMBO");
        assert_eq!(combo_text(false, 57), "MAX. COMBO 57");
        assert_eq!(difficulty_name(SongDifficulty::ExpertPlus), "Expert+");
    }

    #[test]
    fn menu_lights() {
        let mut lights = MenuLights::new();

        // Default: the values of the menu floor and the fog ring (floor.rs, menu.rs).
        let floor = lights.get_floor_light();
        assert!((floor[0] - 1.2868).abs() < 1e-3 && (floor[1] - 3.7935).abs() < 1e-3 && (floor[2] - 6.1676).abs() < 1e-3);
        let ring = lights.get_fog_ring_color();
        assert!((ring[0] - 0.0343).abs() < 1e-3 && (ring[1] - 0.0908).abs() < 1e-3 && (ring[2] - 0.1441).abs() < 1e-3 && (ring[3] - 3.0).abs() < 1e-6);

        // Animated to the failed preset: OutCubic over 0.5 s.
        lights.set_preset(MenuLightsPreset::ResultsFailed, true, LIGHTS_TRANSITION);
        assert_eq!(lights.get_color(), MenuLightsPreset::Default.light1());
        lights.update(0.25);
        let half = lights.get_color();
        let t = 1.0 - 0.5f32.powi(3);
        assert!((half[3] - (1.0 + (0.3 - 1.0) * t)).abs() < 1e-5);
        lights.update(0.3);
        assert_eq!(lights.get_color(), MenuLightsPreset::ResultsFailed.light1());

        // Not animated: at once; the same preset again changes nothing.
        lights.set_preset(MenuLightsPreset::Default, false, LIGHTS_TRANSITION);
        assert_eq!(lights.get_color(), MenuLightsPreset::Default.light1());
        lights.set_preset(MenuLightsPreset::Default, true, LIGHTS_TRANSITION);
        assert_eq!(lights.get_color(), MenuLightsPreset::Default.light1());
    }

    #[test]
    fn fireworks() {
        let mut fireworks = Fireworks::default();
        let listener = Vector3::new(0.0, 0.0, 1.7);
        assert!(fireworks.update(0.1, &listener).is_empty());
        assert_eq!(fireworks.particle_count(), 0);

        fireworks.set_enabled(true);
        let mut sounds = 0;
        let mut t = 0.0;
        while t < 10.0 {
            sounds += fireworks.update(1.0 / 90.0, &listener).len();
            t += 1.0 / 90.0;

            for item in fireworks.items.iter() {
                for i in 0..3 {
                    assert!((item.pos[i] - FIREWORKS_CENTER[i]).abs() <= FIREWORKS_SPAWN_SIZE[i] * 0.5 + 1e-4);
                }
            }
        }

        // 10 s with an interval of 0.2 .. 1 s: about 17 items, each with a sound.
        assert!((8..=60).contains(&sounds), "sounds {}", sounds);

        // Particles slow down to the limit (dampen) and fade: after their lifetime they are gone.
        fireworks.set_enabled(false);
        for _ in 0..(3 * 90) {
            fireworks.update(1.0 / 90.0, &listener);
        }
        assert!(fireworks.is_idle());
    }

    #[test]
    fn firework_alpha() {
        assert_eq!(eval_alpha(0.0), 0.0);
        assert!((eval_alpha(0.097) - 1.0).abs() < 1e-6);
        assert!((eval_alpha(0.5) - 1.0).abs() < 1e-6);
        assert!((eval_alpha(0.918) - 0.773).abs() < 1e-6);
        assert_eq!(eval_alpha(1.0), 0.0);
        assert!((linear_rolloff(1.0) - 1.0).abs() < 1e-6 && linear_rolloff(100.0) == 0.0);
        assert!((streak_length(30.0) - 1.56).abs() < 1e-5);
    }
}
