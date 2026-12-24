// Overall player statistics like Beat Saber's PlayerAllOverallStatsData, shown in the help menu
// (PlayerStatisticsViewController). Stored as JSON next to the settings (stats.json).
//
// Beat Saber keeps one PlayerOverallStatsData per mode (campaign, solo, party, online) and shows
// them on tabs; "Alle" is the sum. rsaber only has the solo mode, the other tabs stay at zero.

use std::fs;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

// PlayerOverallStatsData fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverallStats {
    pub good_cuts: u64,
    pub bad_cuts: u64,
    pub missed_cuts: u64,
    pub total_score: u64,
    pub played_levels: u64,
    pub cleared_levels: u64,
    pub failed_levels: u64,
    pub full_combos: u64,
    pub time_played: f64, // [s]
    pub hand_distance_travelled: u64, // [m]
    pub total_cut_score: u64,
}

// How a level ended (LevelCompletionResults.levelEndStateType).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LevelEndState {
    Incomplete, // Quit or restarted from the pause menu.
    Cleared,
    Failed,
}

// What a finished level adds to the statistics (LevelCompletionResults).
#[derive(Clone, Copy, Debug)]
pub struct LevelCompletion {
    pub end_state: LevelEndState,
    pub good_cuts: u32,
    pub bad_cuts: u32,
    pub missed_cuts: u32,
    pub modified_score: u32,
    pub full_combo: bool,
    pub end_song_time: f32, // [s] Song time at the end.
    pub song_speed: f32, // GameplayModifiers.songSpeedMul (or the practice speed).
    pub hand_distance: f32, // [m] Left + right hand movement (SaberActivityCounter).
    pub total_cut_score: u32,
}

impl OverallStats {
    // PlayerOverallStatsData.UpdateWithLevelCompletionResults.
    pub fn update(&mut self, completion: &LevelCompletion) {
        self.good_cuts += completion.good_cuts as u64;
        self.bad_cuts += completion.bad_cuts as u64;
        self.missed_cuts += completion.missed_cuts as u64;
        self.played_levels += 1;

        match completion.end_state {
            LevelEndState::Cleared => {
                self.cleared_levels += 1;
                self.total_score += completion.modified_score as u64;
                if completion.full_combo {
                    self.full_combos += 1;
                }
            },
            LevelEndState::Failed => self.failed_levels += 1,
            LevelEndState::Incomplete => (),
        }

        self.time_played += (completion.end_song_time.max(0.0) * (1.0 / completion.song_speed.max(0.01))) as f64;
        self.hand_distance_travelled += completion.hand_distance.max(0.0) as u64; // conv.i4 of the sum.
        self.total_cut_score += completion.total_cut_score as u64;
    }

    pub fn add(&self, other: &Self) -> Self {
        Self {
            good_cuts: self.good_cuts + other.good_cuts,
            bad_cuts: self.bad_cuts + other.bad_cuts,
            missed_cuts: self.missed_cuts + other.missed_cuts,
            total_score: self.total_score + other.total_score,
            played_levels: self.played_levels + other.played_levels,
            cleared_levels: self.cleared_levels + other.cleared_levels,
            failed_levels: self.failed_levels + other.failed_levels,
            full_combos: self.full_combos + other.full_combos,
            time_played: self.time_played + other.time_played,
            hand_distance_travelled: self.hand_distance_travelled + other.hand_distance_travelled,
            total_cut_score: self.total_cut_score + other.total_cut_score,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AllStats {
    pub campaign: OverallStats,
    pub solo: OverallStats,
    pub party: OverallStats,
    pub online: OverallStats,
}

impl AllStats {
    // PlayerAllOverallStatsData.allOverallStatsData: the sum of all modes.
    pub fn all(&self) -> OverallStats {
        self.campaign.add(&self.solo).add(&self.party).add(&self.online)
    }
}

static STATS: LazyLock<Mutex<AllStats>> = LazyLock::new(|| {
    Mutex::new(crate::settings::get_data_path("stats.json")
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|buf| serde_json::from_str(&buf).ok())
        .unwrap_or_default())
});

pub fn get() -> AllStats {
    STATS.lock().unwrap().clone()
}

// PlayerAllOverallStatsData.UpdateSoloFreePlayOverallStatsData.
pub fn update_solo(completion: &LevelCompletion) {
    let mut stats = STATS.lock().unwrap();
    stats.solo.update(completion);

    if let Some(path) = crate::settings::get_data_path("stats.json") {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(buf) = serde_json::to_string_pretty(&*stats) {
            let _ = fs::write(path, buf);
        }
    }
}

// Number format "# ### ### ##0" (groups of three, separated by spaces).
pub fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut s = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            s.push(' ');
        }
        s.push(c);
    }
    s
}

// PlayerStatisticsViewController.UpdateView: "1h 23m" with hours, otherwise "4m 05s".
pub fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (hours, minutes, secs) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m {}s", minutes, secs)
    }
}

// "### ### ###.0km" from 1000 m on, otherwise "123m".
pub fn format_distance(meters: u64) -> String {
    if meters >= 1000 {
        let km = meters as f64 / 1000.0;
        let tenths = (km * 10.0).round() as u64;
        format!("{}.{}km", format_count(tenths / 10), tenths % 10)
    } else {
        format!("{}m", meters)
    }
}

// SaberActivityCounter: hand movement, counted from 1 s after the level start, a position only
// counts when it moved more than the threshold since the last counted one.
pub const MOVEMENT_SENSITIVITY_THRESHOLD: f32 = 0.05; // [m] _movementSensitivityThreshold (prefab)
pub const MOVEMENT_START_DELAY: f32 = 1.0; // [s] Time.timeSinceLevelLoad >= 1

#[derive(Default)]
pub struct HandDistance {
    prev: [Option<[f32; 3]>; 2],
    pub distance: [f32; 2],
}

impl HandDistance {
    pub fn update(&mut self, time_since_load: f32, hands: [Option<[f32; 3]>; 2]) {
        if time_since_load < MOVEMENT_START_DELAY {
            return;
        }
        for (index, pos_opt) in hands.into_iter().enumerate() {
            let Some(pos) = pos_opt else { continue };
            match self.prev[index] {
                None => self.prev[index] = Some(pos),
                Some(prev) => {
                    let d = ((pos[0] - prev[0]).powi(2) + (pos[1] - prev[1]).powi(2) + (pos[2] - prev[2]).powi(2)).sqrt();
                    if d > MOVEMENT_SENSITIVITY_THRESHOLD {
                        self.distance[index] += d;
                        self.prev[index] = Some(pos);
                    }
                },
            }
        }
    }

    // Pause (SaberActivityCounter.HandleDidPauseEvent): the movement during it doesn't count.
    pub fn pause(&mut self) {
        self.prev = [None; 2];
    }

    pub fn total(&self) -> f32 {
        self.distance[0] + self.distance[1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completion(end_state: LevelEndState) -> LevelCompletion {
        LevelCompletion { end_state, good_cuts: 100, bad_cuts: 3, missed_cuts: 2, modified_score: 90000, full_combo: true, end_song_time: 120.0, song_speed: 1.5, hand_distance: 123.9, total_cut_score: 10000 }
    }

    #[test]
    fn update_like_beat_saber() {
        let mut stats = OverallStats::default();
        stats.update(&completion(LevelEndState::Cleared));
        assert_eq!((stats.played_levels, stats.cleared_levels, stats.failed_levels, stats.full_combos), (1, 1, 0, 1));
        assert_eq!((stats.good_cuts, stats.bad_cuts, stats.missed_cuts, stats.total_score), (100, 3, 2, 90000));
        assert!((stats.time_played - 80.0).abs() < 1.0e-3); // endSongTime / songSpeedMul
        assert_eq!(stats.hand_distance_travelled, 123);

        // Failed and quit levels count as played, without score and full combo.
        stats.update(&completion(LevelEndState::Failed));
        stats.update(&completion(LevelEndState::Incomplete));
        assert_eq!((stats.played_levels, stats.cleared_levels, stats.failed_levels, stats.full_combos), (3, 1, 1, 1));
        assert_eq!(stats.total_score, 90000);
        assert_eq!(stats.good_cuts, 300);
    }

    #[test]
    fn formats() {
        assert_eq!(format_count(1234567), "1 234 567");
        assert_eq!(format_count(0), "0");
        assert_eq!(format_time(3725.0), "1h 2m");
        assert_eq!(format_time(65.0), "1m 5s");
        assert_eq!(format_distance(999), "999m");
        assert_eq!(format_distance(12345), "12.3km");
        assert_eq!(format_distance(1234567), "1 234.6km");
    }

    #[test]
    fn hand_distance_pause() {
        let mut distance = HandDistance::default();
        distance.update(2.0, [Some([0.0; 3]), None]);
        distance.pause();
        distance.update(3.0, [Some([1.0, 0.0, 0.0]), None]);
        assert_eq!(distance.total(), 0.0);
        distance.update(3.1, [Some([1.0, 0.2, 0.0]), None]);
        assert!((distance.total() - 0.2).abs() < 1.0e-6);
    }

    #[test]
    fn hand_distance_threshold() {
        let mut hands = HandDistance::default();
        hands.update(0.5, [Some([0.0, 0.0, 0.0]), None]); // Before 1 s: ignored.
        assert_eq!(hands.total(), 0.0);
        hands.update(1.0, [Some([0.0, 0.0, 0.0]), None]);
        hands.update(1.1, [Some([0.03, 0.0, 0.0]), None]); // Below the threshold: not counted.
        assert_eq!(hands.total(), 0.0);
        hands.update(1.2, [Some([0.06, 0.0, 0.0]), None]); // 0.06 m from the last counted position.
        assert!((hands.total() - 0.06).abs() < 1.0e-6);
    }
}
