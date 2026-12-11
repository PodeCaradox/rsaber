use num_enum::{IntoPrimitive, TryFromPrimitive};
use serde::Deserialize;

pub const CHAR_STANDARD: &str = "Standard";

// We need to store SongDifficulty in slint data structures, therefore
// conversion from/to a primitive is needed.

#[repr(i32)]
#[derive(Clone, Copy, Deserialize, Eq, IntoPrimitive, Ord, PartialEq, PartialOrd, TryFromPrimitive)]
pub enum SongDifficulty {
    Easy,
    Normal,
    Hard,
    Expert,
    #[serde(alias = "Expert+")] // Also accepted by Beat Saber (BeatmapDifficultyFromSerializedName).
    ExpertPlus,
}

// Beat Saber BeatmapDifficultySegmentedControlController.GetClosestDifficultyIndex: the index of
// the highest available difficulty (ascending order) not above the preferred one, the first one
// if all are above it.
pub fn closest_difficulty_index(difficulties: &[i32], preferred: i32) -> usize {
    difficulties.iter().take_while(|difficulty| preferred >= **difficulty).count().saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_difficulty() {
        // Easy 0, Normal 1, Hard 2, Expert 3, Expert+ 4.
        assert_eq!(closest_difficulty_index(&[1, 2, 3], 2), 1); // Exact.
        assert_eq!(closest_difficulty_index(&[0, 2, 4], 3), 1); // Next lower.
        assert_eq!(closest_difficulty_index(&[3, 4], 1), 0); // All higher: the first one.
        assert_eq!(closest_difficulty_index(&[0, 1, 2, 3, 4], 4), 4);
        assert_eq!(closest_difficulty_index(&[], 4), 0);
    }
}
