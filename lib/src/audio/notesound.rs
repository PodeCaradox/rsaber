// Rules of the hit sounds like in Beat Saber (NoteCutSoundEffectManager, NoteCutSoundEffect,
// BeatmapObjectsInTimeRowProcessor), without the audio engine, so they are testable on their own.

// NoteCutSoundEffectManager._audioSamplesBeatAlignOffset: time of the beat in the clips [s]. (The
// latency of a spatializer plugin would be added, the game has none: AudioManager.sfxLatency 0.)
pub const BEAT_ALIGN_OFFSET: f32 = 0.185;
// NoteCutSoundEffectManager.Start: the sounds are scheduled this time before the note [s].
pub const SCHEDULE_AHEAD: f32 = BEAT_ALIGN_OFFSET / 0.9 + 0.3;
// NoteCutSoundEffect.Init: random pitch.
pub const PITCH_MIN: f32 = 0.9;
pub const PITCH_MAX: f32 = 1.2;
// NoteCutSoundEffectManager.SpawnNoteCutSoundEffect: missedTimeOffset [s].
const MISSED_TIME_OFFSET: f32 = 0.15;
// Short sounds and notes of both colors at the same time are a little quieter.
const QUIET_MULTIPLIER: f32 = 0.9;
const SAME_TIME: f32 = 0.001; // [s]
// NoteCutSoundEffect.OnLateUpdate: the volume falls with Lerp(volume, target, 4 * deltaTime).
pub const VOLUME_FALL: f32 = 4.0; // [1/s]

// Sound of a note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteSound {
    pub play: bool, // Only one sound for notes of the same color at the same time.
    pub long: bool, // Clips of the long or the short list.
    pub volume_mul: f32,
    pub time_to_next: f32, // [s] NoteData.timeToNextColorNote (infinity: last notes)
}

// Sounds of the color notes of a map: (time [s], right color), in any order. Notes of both colors
// count for the times to the previous and next note (NoteData.timeToPrevColorNote), all in song
// time.
pub fn note_sounds(notes: &[(f32, bool)]) -> Vec<NoteSound> {
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by(|a, b| notes[*a].0.total_cmp(&notes[*b].0));

    let mut sounds = vec![NoteSound { play: true, long: true, volume_mul: 1.0, time_to_next: f32::INFINITY }; notes.len()];

    // TimeSliceContainer: starts with a slice at -1 s.
    let mut prev_slice = -1.0;
    let mut slice_start = 0;

    while slice_start < order.len() {
        let slice_time = notes[order[slice_start]].0;
        let mut slice_end = slice_start + 1;

        while slice_end < order.len() && notes[order[slice_end]].0 <= slice_time + SAME_TIME {
            slice_end += 1;
        }

        let next_time_opt = order.get(slice_end).map(|index| notes[*index].0);
        let slice = &order[slice_start..slice_end];
        let both_colors = slice.iter().any(|index| notes[*index].1) && slice.iter().any(|index| !notes[*index].1);
        let mut seen = [false; 2];

        for index in slice {
            let (time, right) = notes[*index];
            let short = time - prev_slice < BEAT_ALIGN_OFFSET;

            sounds[*index] = NoteSound {
                play: !seen[right as usize],
                long: !short,
                volume_mul: if short || both_colors { QUIET_MULTIPLIER } else { 1.0 },
                time_to_next: next_time_opt.map_or(f32::INFINITY, |next_time| next_time - time),
            };

            seen[right as usize] = true;
        }

        prev_slice = slice_time;
        slice_start = slice_end;
    }

    sounds
}

// Volume of a sound while its note isn't cut (NoteCutSoundEffect.OnLateUpdate): it rises at once
// with the saber speed, falls slowly, and fades out after the time of the note.
#[derive(Clone, Copy, Debug)]
pub struct BeforeCutVolume {
    value: f32,
}

impl BeforeCutVolume {
    pub fn new() -> Self {
        Self { value: 0.0 }
    }

    // speed_volume: volume for the saber speed (_speedToVolumeCurve), good_volume: _goodCutVolume,
    // since_beat: real time since the time of the note [s], dt: frame time [s].
    pub fn update(&mut self, speed_volume: f32, good_volume: f32, since_beat: f32, dt: f32) -> f32 {
        let target = good_volume * speed_volume * (1.0 - (since_beat / MISSED_TIME_OFFSET).clamp(0.0, 1.0));

        if target >= self.value {
            self.value = target;
        } else {
            self.value += (target - self.value) * (dt * VOLUME_FALL).clamp(0.0, 1.0);
        }

        self.value
    }
}

// Pitch for a random number (Random.Range(0.9, 1.2)).
pub fn hit_pitch(random: u32) -> f32 {
    PITCH_MIN + (PITCH_MAX - PITCH_MIN) * (random as f32 / u32::MAX as f32)
}

// HMLib RandomObjectPicker: the last one isn't picked again (it is moved to the end of the list,
// which isn't part of the random range).
#[derive(Clone, Debug)]
pub struct RandomPicker {
    items: Vec<usize>,
}

impl RandomPicker {
    pub fn new(items: Vec<usize>) -> Self {
        Self { items }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn pick(&mut self, random: u32) -> Option<usize> {
        let last = self.items.len().checked_sub(1)?;

        if last > 0 {
            self.items.swap(random as usize % last, last);
        }

        Some(self.items[last])
    }
}

// Gains (left, right) of a sound at the position relative to the head in the axes of the head
// (x right). The sources of the game are 3D (spatial blend 1, no spatializer): Unity pans them by
// their direction with constant power. The distance rolloff (max distance 100 m) is nearly 1 for
// the length of the arms and left out.
pub fn stereo_gains(x: f32, y: f32, z: f32) -> [f32; 2] {
    let dist = (x * x + y * y + z * z).sqrt();
    let side = if dist > 1.0e-4 { (x / dist).clamp(-1.0, 1.0) } else { 0.0 };
    let angle = (side + 1.0) * std::f32::consts::FRAC_PI_4;
    [angle.cos(), angle.sin()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_and_short_sounds() {
        // The time to the previous note of any color decides: short below 0.185 s, 0.9 as loud.
        let sounds = note_sounds(&[(0.0, false), (0.18, true), (0.37, false), (2.0, false)]);
        assert_eq!(sounds.iter().map(|sound| sound.long).collect::<Vec<_>>(), [true, false, true, true]);
        assert_eq!(sounds.iter().map(|sound| sound.volume_mul).collect::<Vec<_>>(), [1.0, 0.9, 1.0, 1.0]);
        assert!((sounds[0].time_to_next - 0.18).abs() < 1.0e-6);
        assert_eq!(sounds[3].time_to_next, f32::INFINITY);
    }

    #[test]
    fn notes_at_the_same_time() {
        // Both colors: both sounds, a little quieter. The same color again: no second sound.
        let sounds = note_sounds(&[(1.0, true), (1.0, false), (1.0005, true)]);
        assert!(sounds[0].play && sounds[1].play && !sounds[2].play);
        assert!(sounds.iter().all(|sound| sound.long && sound.volume_mul == 0.9));
    }

    #[test]
    fn volume_rises_at_once_and_falls_slowly() {
        let mut volume = BeforeCutVolume::new();
        assert_eq!(volume.update(1.0, 0.5, -0.1, 0.01), 0.5);
        // The saber stops: Lerp(0.5, 0, 0.04).
        assert!((volume.update(0.0, 0.5, -0.09, 0.01) - 0.48).abs() < 1.0e-6);
        // 0.075 s after the note only half of the speed volume counts.
        let mut volume = BeforeCutVolume::new();
        assert!((volume.update(1.0, 0.5, 0.075, 0.01) - 0.25).abs() < 1.0e-6);
        assert_eq!(BeforeCutVolume::new().update(1.0, 0.5, 0.2, 0.01), 0.0);
    }

    #[test]
    fn pitch_range() {
        assert_eq!(hit_pitch(0), 0.9);
        assert!((hit_pitch(u32::MAX) - 1.2).abs() < 1.0e-6);
        assert!((SCHEDULE_AHEAD - 0.50556).abs() < 1.0e-4);
    }

    #[test]
    fn never_the_same_twice() {
        let mut picker = RandomPicker::new((0..5).collect());
        let mut last = usize::MAX;
        for random in 0..200u32 {
            let item = picker.pick(random.wrapping_mul(2_654_435_761) >> 7).unwrap();
            assert_ne!(item, last);
            last = item;
        }
        assert_eq!(RandomPicker::new(vec![3]).pick(7), Some(3));
        assert_eq!(RandomPicker::new(Vec::new()).pick(7), None);
    }

    #[test]
    fn panning() {
        let [l, r] = stereo_gains(0.0, 1.0, 0.0);
        assert!((l - r).abs() < 1.0e-6 && (l * l + r * r - 1.0).abs() < 1.0e-6);
        let [l, r] = stereo_gains(1.0, 0.0, 0.0);
        assert!(l.abs() < 1.0e-6 && (r - 1.0).abs() < 1.0e-6);
        assert!(stereo_gains(-0.4, 0.8, 0.0)[0] > stereo_gains(-0.4, 0.8, 0.0)[1]);
    }
}
