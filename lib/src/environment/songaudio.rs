// Sounds of an environment at the song start, before the song end and on a fail (Beat Saber:
// EnvironmentStartEndSongAudioEffect with its EnvironmentAudioEffectsPlayer, e.g. the crowd of
// Queen, Lattice, Pyro and RockMixtape):
// - Start: with start clips, a random one plays right away if the song time is <= 0.5 s (or with
//   _playStartSongForNonZeroStartSongTime); if the audio isn't ready yet, it waits until it is
//   and the song time is <= 0.5 s.
// - Update: a random finished clip plays once song time + _songFinishedAheadTime >= song length.
// - Level failed: no start or finished clip anymore; a random failed clip plays, without failed
//   clips the playing clip is stopped.
// - Pause and resume pause and continue the playing clip.
// One AudioSource: a new clip replaces the playing one (PlayEffect: volume, clip, time 0, Play).

use crate::environment::pack::PackSongAudio;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum SongAudioAction {
    Play { list: usize, clip: usize, volume: f32 }, // list: 0 start, 1 finished, 2 failed
    Stop,
}

pub struct SongAudio {
    counts: [usize; 3],
    volumes: [f32; 3],
    ahead: f32,
    start_nonzero: bool,
    started: bool, // Start() ran.
    waiting: bool, // _isWaitingToPlayStartAudio
    finished_played: bool, // _songFinishedPlayed
    enabled: bool,
}

impl SongAudio {
    // counts: number of loaded clips (start, finished, failed).
    pub fn new(audio: &PackSongAudio, counts: [usize; 3]) -> Option<Self> {
        (counts.iter().sum::<usize>() > 0).then(|| Self {
            counts,
            volumes: [audio.start_volume, audio.finished_volume, audio.failed_volume],
            ahead: audio.ahead,
            start_nonzero: audio.start_nonzero,
            started: false,
            waiting: false,
            finished_played: false,
            enabled: true,
        })
    }

    fn play(&self, list: usize, random: u32) -> SongAudioAction {
        SongAudioAction::Play { list, clip: random as usize % self.counts[list], volume: self.volumes[list] }
    }

    // Start() and Update() of a frame. ready: the song audio plays (IAudioTimeSource.isReady),
    // song_ts: song time [s], song_length [s].
    pub fn update(&mut self, ready: bool, song_ts: f32, song_length: f32, random: u32) -> Option<SongAudioAction> {
        let mut action = None;

        if !self.started {
            self.started = true;
            let has_start = self.counts[0] > 0;
            let play_now = has_start && (self.start_nonzero || (ready && song_ts <= 0.5));
            let wait = has_start && !ready;
            if play_now {
                action = Some(self.play(0, random));
            } else if wait {
                self.waiting = true;
            }
            self.enabled = self.waiting || self.counts[1] > 0;
            return action;
        }

        if !self.enabled {
            return None;
        }

        if self.waiting && ready && song_ts <= 0.5 {
            action = Some(self.play(0, random));
            self.waiting = false;
            self.enabled = self.counts[1] > 0;
        }

        if !self.finished_played && song_ts + self.ahead >= song_length && self.enabled {
            if self.counts[1] > 0 {
                action = Some(self.play(1, random));
            }
            self.finished_played = true;
            self.waiting = false;
            self.enabled = false;
        }

        action
    }

    // HandleLevelFailed.
    pub fn failed(&mut self, random: u32) -> SongAudioAction {
        self.waiting = false;
        self.finished_played = true;
        self.enabled = false;
        if self.counts[2] > 0 {
            self.play(2, random)
        } else {
            SongAudioAction::Stop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SongAudio, SongAudioAction};
    use crate::environment::pack::PackSongAudio;

    fn audio() -> PackSongAudio {
        PackSongAudio {
            ahead: 6.0,
            start_nonzero: false,
            start: vec!["a".into()],
            start_volume: 0.5,
            finished: vec!["b".into(), "c".into()],
            finished_volume: 0.4,
            failed: Vec::new(),
            failed_volume: 0.5,
        }
    }

    #[test]
    fn start_waits_until_ready() {
        let mut sa = SongAudio::new(&audio(), [1, 2, 0]).unwrap();
        assert_eq!(sa.update(false, 0.0, 100.0, 0), None); // Start: waiting
        assert_eq!(sa.update(false, 0.0, 100.0, 0), None);
        assert_eq!(sa.update(true, 0.1, 100.0, 0), Some(SongAudioAction::Play { list: 0, clip: 0, volume: 0.5 }));
        assert_eq!(sa.update(true, 0.2, 100.0, 0), None);
        // 6 s before the end: a finished clip, once.
        assert_eq!(sa.update(true, 93.9, 100.0, 3), None);
        assert_eq!(sa.update(true, 94.0, 100.0, 3), Some(SongAudioAction::Play { list: 1, clip: 1, volume: 0.4 }));
        assert_eq!(sa.update(true, 95.0, 100.0, 3), None);
    }

    #[test]
    fn no_start_clip_after_half_a_second() {
        let mut sa = SongAudio::new(&audio(), [1, 2, 0]).unwrap();
        assert_eq!(sa.update(false, 0.0, 100.0, 0), None);
        assert_eq!(sa.update(true, 0.6, 100.0, 0), None); // Practice from later on: no start clip
        assert_eq!(sa.update(true, 0.7, 100.0, 0), None);
    }

    #[test]
    fn fail_stops_or_plays_failed_clip() {
        let mut sa = SongAudio::new(&audio(), [1, 2, 0]).unwrap();
        sa.update(true, 0.0, 100.0, 0);
        assert_eq!(sa.failed(0), SongAudioAction::Stop);
        assert_eq!(sa.update(true, 99.0, 100.0, 0), None); // No finished clip after a fail.

        let mut sa = SongAudio::new(&audio(), [1, 2, 3]).unwrap();
        sa.update(true, 0.0, 100.0, 0);
        assert_eq!(sa.failed(4), SongAudioAction::Play { list: 2, clip: 1, volume: 0.5 });
    }

    #[test]
    fn start_right_away_when_ready() {
        let mut sa = SongAudio::new(&audio(), [1, 0, 0]).unwrap();
        assert_eq!(sa.update(true, 0.0, 100.0, 0), Some(SongAudioAction::Play { list: 0, clip: 0, volume: 0.5 }));
        // Without finished clips the effect is disabled afterwards.
        assert_eq!(sa.update(true, 99.0, 100.0, 0), None);
    }
}
