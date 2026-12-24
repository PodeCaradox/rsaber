// Gameplay modifiers like in Beat Saber (left screen of the level selection, "MODIFIKATOREN").
//
// The values are the ones of Beat Saber's GameplayModifierParamsSO assets (maincore_assets bundle):
// multiplier, "multiplier conditionally valid" (No Fail: only after the energy reached zero),
// beta flag, mutually exclusive modifiers. The order is the one of the modifier grid
// (GameplaySetupViewController/GameplayModifiers/Modifiers, 3 columns).
//
// Rules taken from Beat Saber (derived, not copied):
// - total multiplier (GameplayModifiersModelSO.GetTotalMultiplier): 1 + sum of the multipliers,
//   No Fail only counts after the energy reached zero, at least 0,
// - max. rank (RankModelHelper.MaxRankForGameplayModifiers, RankModel.GetRankForScore): rank of
//   the score 1 000 000 * total multiplier (energy 1) relative to max(1 000 000, that score),
// - multiplier text (GameplayModifierToggle.Start): clamp(multiplier, -1, 1) as percent, "+" for
//   positive values, "+0 % / <value>" for conditionally valid multipliers, hidden for 0,
//   " (beta)" after the name of beta modifiers.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    NoFail,
    OneLife,
    FourLives,
    NoBombs,
    NoObstacles,
    NoArrows,
    GhostNotes,
    DisappearingArrows,
    SmallCubes,
    ProMode,
    StrictAngles,
    ZenMode,
    SlowerSong,
    FasterSong,
    SuperFastSong,
}

pub struct ModifierInfo {
    pub modifier: Modifier,
    pub key: &'static str, // Settings key (Beat Saber's parameter asset name without suffix).
    pub name: &'static str, // German Beat Saber text.
    pub icon: &'static str, // Name of the sprite (imported from the own installation).
    pub multiplier: f32,
    pub conditional: bool,
    pub beta: bool,
    pub harder: bool, // Selected color: blue (harder) or orange (easier), Beat Saber's SwitchView clips.
    pub supported: bool, // Implemented in rsaber.
    pub exclusives: &'static [Modifier],
}

use Modifier::*;

pub const MODIFIERS: [ModifierInfo; 15] = [
    ModifierInfo { modifier: NoFail, key: "NoFailOn0Energy", name: "Kein Fehlschlag", icon: "NoFailIcon", multiplier: -0.5, conditional: true, beta: false, harder: false, supported: true, exclusives: &[ZenMode] },
    ModifierInfo { modifier: OneLife, key: "OneLife", name: "1 Leben", icon: "OneLifeIcon", multiplier: 0.0, conditional: false, beta: false, harder: true, supported: true, exclusives: &[FourLives, ZenMode] },
    ModifierInfo { modifier: FourLives, key: "FourLives", name: "4 Leben", icon: "FourLivesIcon", multiplier: 0.0, conditional: false, beta: false, harder: true, supported: true, exclusives: &[OneLife, ZenMode] },
    ModifierInfo { modifier: NoBombs, key: "NoBombs", name: "Keine Bomben", icon: "NoBombsIcon", multiplier: -0.1, conditional: false, beta: false, harder: false, supported: true, exclusives: &[ZenMode] },
    ModifierInfo { modifier: NoObstacles, key: "NoObstacles", name: "Keine Wände", icon: "NoObstaclesIcon", multiplier: -0.05, conditional: false, beta: false, harder: false, supported: true, exclusives: &[ZenMode] },
    // Game mode, on hold until the player asks for it.
    ModifierInfo { modifier: NoArrows, key: "NoArrows", name: "Keine Pfeile", icon: "NoArrowsIcon", multiplier: -0.3, conditional: false, beta: false, harder: false, supported: false, exclusives: &[DisappearingArrows, StrictAngles, ZenMode] },
    ModifierInfo { modifier: GhostNotes, key: "GhostNotes", name: "Gespensternoten", icon: "GhostNotes", multiplier: 0.11, conditional: false, beta: false, harder: true, supported: true, exclusives: &[DisappearingArrows, ZenMode] },
    ModifierInfo { modifier: DisappearingArrows, key: "DisappearingArrows", name: "Verschwindende Pfeile", icon: "DisappearingArrows", multiplier: 0.07, conditional: false, beta: false, harder: true, supported: true, exclusives: &[NoArrows, GhostNotes, ZenMode] },
    ModifierInfo { modifier: SmallCubes, key: "SmallCubes", name: "Kleine Noten", icon: "SmallNotesIcon", multiplier: 0.0, conditional: false, beta: true, harder: true, supported: true, exclusives: &[ZenMode] },
    ModifierInfo { modifier: ProMode, key: "ProMode", name: "Profi-Modus", icon: "ProModeIcon", multiplier: 0.0, conditional: false, beta: true, harder: true, supported: true, exclusives: &[ZenMode] },
    ModifierInfo { modifier: StrictAngles, key: "StrictAngles", name: "Genaue Winkel", icon: "PreciseAnglesIcon", multiplier: 0.0, conditional: false, beta: true, harder: true, supported: true, exclusives: &[NoArrows, ZenMode] },
    ModifierInfo { modifier: ZenMode, key: "ZenMode", name: "Zen-Modus", icon: "ZenIcon", multiplier: -10.0, conditional: false, beta: false, harder: false, supported: true, exclusives: &[ProMode, FourLives, DisappearingArrows, GhostNotes, OneLife, NoArrows, NoBombs, NoFail, NoObstacles, SmallCubes, StrictAngles] },
    ModifierInfo { modifier: SlowerSong, key: "SlowerSong", name: "Langsamerer Song", icon: "SlowerSongIcon", multiplier: -0.3, conditional: false, beta: false, harder: false, supported: true, exclusives: &[FasterSong, SuperFastSong] },
    ModifierInfo { modifier: FasterSong, key: "FasterSong", name: "Schneller Song", icon: "FasterSongIcon", multiplier: 0.08, conditional: false, beta: false, harder: true, supported: true, exclusives: &[SlowerSong, SuperFastSong] },
    ModifierInfo { modifier: SuperFastSong, key: "SuperFastSong", name: "Superschneller Song", icon: "SuperFastSongIcon", multiplier: 0.1, conditional: false, beta: false, harder: true, supported: true, exclusives: &[SlowerSong, FasterSong] },
];

// Beat Saber: StrictAngles requires ProMode (_requires), ProMode is required by StrictAngles.
const REQUIRES: [(Modifier, Modifier); 1] = [(StrictAngles, ProMode)];

// Selected modifiers (keys like the settings file).
#[derive(Clone, Debug, Default)]
pub struct ModifierSet {
    on: [bool; MODIFIERS.len()],
}

impl ModifierSet {
    pub fn from_keys(keys: &[String], no_fail: bool) -> Self {
        let mut set = Self::default();

        for (index, info) in MODIFIERS.iter().enumerate() {
            set.on[index] = info.supported && (keys.iter().any(|key| key == info.key) || (info.modifier == NoFail && no_fail));
        }

        set
    }

    // Lives of the battery energy (Beat Saber: GameplayModifiers.instaFail and energyType battery),
    // 0: energy bar.
    pub fn battery_lives(&self) -> u32 {
        if self.is_on(OneLife) {
            1
        } else if self.is_on(FourLives) {
            4
        } else {
            0
        }
    }

    pub fn to_keys(&self) -> Vec<String> {
        MODIFIERS.iter().enumerate().filter(|(index, info)| self.on[*index] && info.modifier != NoFail).map(|(_, info)| info.key.to_string()).collect()
    }

    pub fn is_on(&self, modifier: Modifier) -> bool {
        MODIFIERS.iter().position(|info| info.modifier == modifier).is_some_and(|index| self.on[index])
    }

    pub fn is_on_index(&self, index: usize) -> bool {
        self.on.get(index).copied().unwrap_or(false)
    }

    // Toggle like Beat Saber's GameplayModifiersPanelController: switching a modifier on switches
    // the mutually exclusive ones off (and the required ones on).
    pub fn toggle(&mut self, index: usize) {
        let Some(info) = MODIFIERS.get(index) else {
            return;
        };

        if !info.supported {
            return;
        }

        let on = !self.on[index];
        self.on[index] = on;

        if on {
            for excl in info.exclusives {
                self.set(*excl, false);
            }

            for (who, required) in REQUIRES {
                if who == info.modifier {
                    self.set(required, true);
                }
            }
        } else {
            for (who, required) in REQUIRES {
                if required == info.modifier {
                    self.set(who, false);
                }
            }
        }
    }

    fn set(&mut self, modifier: Modifier, on: bool) {
        if let Some(index) = MODIFIERS.iter().position(|info| info.modifier == modifier) {
            self.on[index] = on;
        }
    }

    // GameplayModifiersModelSO.GetTotalMultiplier.
    pub fn total_multiplier(&self, reached_zero_energy: bool) -> f32 {
        let mut total = 1.0;

        for (index, info) in MODIFIERS.iter().enumerate() {
            if !self.on[index] {
                continue;
            }

            if info.modifier != NoFail || reached_zero_energy {
                total += info.multiplier;
            }
        }

        f32::max(total, 0.0)
    }

    // GameplayModifiers.songSpeedMul: Slower 0.85, Faster 1.2, Super Fast 1.5.
    pub fn song_speed(&self) -> f32 {
        if self.is_on(SlowerSong) {
            0.85
        } else if self.is_on(FasterSong) {
            1.2
        } else if self.is_on(SuperFastSong) {
            1.5
        } else {
            1.0
        }
    }

    // GameplayModifiers.notesUniformScale: Small Notes 0.5.
    pub fn notes_uniform_scale(&self) -> f32 {
        if self.is_on(SmallCubes) { 0.5 } else { 1.0 }
    }

    // GameplayModifiers.cutAngleTolerance: Strict Angles 40, otherwise 60 [deg].
    pub fn cut_angle_tolerance(&self) -> f32 {
        if self.is_on(StrictAngles) { 40.0 } else { 60.0 }
    }

    // RankModelHelper.MaxRankForGameplayModifiers (energy 1, the modified maximum floored like
    // ScoreModel.GetModifiedScoreForGameplayModifiersScoreMultiplier).
    pub fn max_rank(&self) -> &'static str {
        let max_multiplied = 1_000_000;
        let max_modified = (max_multiplied as f32 * self.total_multiplier(false)).floor() as i64;
        rank_for_score(0, max_modified, max_multiplied, max_modified)
    }
}

// RankModel.GetRankForScore: ranks E, D, C, B, A, S, SS, SSS. The scores are clamped to their
// maximums (LevelScore overload).
pub fn rank_for_score(multiplied: i64, modified: i64, max_multiplied: i64, max_modified: i64) -> &'static str {
    let multiplied = multiplied.min(max_multiplied);
    let modified = modified.min(max_modified);

    if max_modified <= 0 {
        return "E";
    }

    if max_multiplied == 0 {
        return "SS";
    }

    let relative = modified as f32 / max_multiplied.max(max_modified) as f32;

    if multiplied == max_multiplied && modified >= multiplied {
        "SSS"
    } else if relative > 0.9 {
        "SS"
    } else if relative > 0.8 {
        "S"
    } else if relative > 0.65 {
        "A"
    } else if relative > 0.5 {
        "B"
    } else if relative > 0.35 {
        "C"
    } else if relative > 0.2 {
        "D"
    } else {
        "E"
    }
}

// Percent like Beat Saber's "{0:P0}" with the German culture ("100 %", "-50 %").
pub fn format_percent(value: f32) -> String {
    format!("{} %", (value * 100.0).round() as i32)
}

// Multiplier text of a modifier (GameplayModifierToggle.Start).
pub fn multiplier_text(info: &ModifierInfo) -> String {
    let value = info.multiplier.clamp(-1.0, 1.0);

    if value.abs() < 1.0e-6 {
        return String::new();
    }

    let text = if value > 0.0 { format!("+{}", format_percent(value)) } else { format_percent(value) };

    if info.conditional {
        format!("+0 % / {}", text)
    } else {
        text
    }
}

pub fn display_name(info: &ModifierInfo) -> String {
    if info.beta {
        format!("{} (beta)", info.name)
    } else {
        info.name.to_string()
    }
}
