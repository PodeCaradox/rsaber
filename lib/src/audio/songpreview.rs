// Music of the menu like Beat Saber's SongPreviewPlayer: the menu music (default clip) and the
// song previews of the level selection, crossfaded on 3 channels.
//
// Values and rules from Beat Saber (Main.dll SongPreviewPlayer, serialized values of the
// component in the main menu scene, BeatSaber.Settings.dll AudioSettings):
// - _channelsCount 3, _volume 0.5, _crossFadeToAnotherSongSpeed 3, _crossFadeToDefaultSpeed 0.4,
//   _fadeInSpeed 0.2 (serialized values, the class defaults are 2, 0.5, 0.1).
// - OnEnable: _fadeSpeed = _fadeInSpeed, CrossfadeToDefault after 0.5 s (CrossFadeAfterDelayCoroutine,
//   stopped by any other CrossfadeTo: StopAllCoroutines).
// - CrossfadeToDefault: nothing, if the default clip is already playing on the active channel
//   (and no transition is pending), else the default clip "Menu" with AudioManager.musicVolume
//   -4 dB, volume scale AudioSettings.ambientVolumeScale (0.8), started at
//   Max(0, Random.Range(0, length - 0.1)) s and looped.
// - Song preview (LevelCollectionViewController.SongPlayerCrossfadeToLevelAsync): musicVolume =
//   loudness correction of the level, volume scale 1, started at previewStartTime, not looped.
//   After Max(0, previewDuration - 1 / _crossFadeToDefaultSpeed) s the default clip is crossfaded
//   in again from its start (Update: CrossfadeTo(default, -4, 0, -1)).
// - CrossfadeTo: the channel with the lowest volume (the last one of equal ones) becomes active,
//   its volume starts at 0. Update: the active channel fades in to _volume * _volumeScale, the
//   others fade out with _fadeSpeed [1/s] and are stopped at 0.
// - AudioManager.musicVolume is a mixer group volume: it applies to all channels.

use crate::asset::AssetFileBox;
use crate::audio::{AudioEngineRc, AudioFile, AudioFileHandle, AudioVolume, AudioVolumeHandle};

pub const CHANNELS: usize = 3;
pub const VOLUME: f32 = 0.5;
pub const CROSS_FADE_TO_ANOTHER_SONG_SPEED: f32 = 3.0; // [1/s]
pub const CROSS_FADE_TO_DEFAULT_SPEED: f32 = 0.4; // [1/s]
pub const FADE_IN_SPEED: f32 = 0.2; // [1/s]
pub const AMBIENT_VOLUME_SCALE: f32 = 0.8; // AudioSettings.ambientVolumeScale (default).
pub const DEFAULT_MUSIC_VOLUME: f32 = -4.0; // [dB]
pub const ENABLE_DELAY: f32 = 0.5; // [s]

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipId {
    Default,
    Preview(usize), // Serial of the selection.
}

// Channel volumes and fading of the SongPreviewPlayer, without audio (testable).
#[derive(Clone, Debug)]
pub struct PreviewMixer {
    pub volumes: [f32; CHANNELS],
    pub active_channel: Option<usize>,
    pub fade_speed: f32,
    pub volume_scale: f32,
    pub ambient_volume_scale: f32, // Beat Saber "Menü-Musiklautstärke" (AudioSettings.ambientVolumeScale).
    pub default_active: bool, // The menu music (default clip) is the active channel.
    pub time_to_default_audio_transition: f32,
    pub transition_after_delay: bool,
}

impl Default for PreviewMixer {
    fn default() -> Self {
        Self {
            volumes: [0.0; CHANNELS],
            active_channel: None,
            fade_speed: FADE_IN_SPEED, // OnEnable
            volume_scale: 1.0,
            ambient_volume_scale: AMBIENT_VOLUME_SCALE,
            default_active: false,
            time_to_default_audio_transition: 0.0,
            transition_after_delay: false,
        }
    }
}

impl PreviewMixer {
    // CrossfadeTo: returns the channel that plays the new clip. duration <= 0: no transition to
    // the default clip (played looped).
    pub fn crossfade_to(&mut self, is_default: bool, duration: f32) -> usize {
        self.fade_speed = if is_default { CROSS_FADE_TO_DEFAULT_SPEED } else { CROSS_FADE_TO_ANOTHER_SONG_SPEED };
        self.volume_scale = if is_default { self.ambient_volume_scale } else { 1.0 };
        self.default_active = is_default;

        let mut min_volume = VOLUME;
        let mut index = 0;

        for (i, volume) in self.volumes.iter().enumerate() {
            if *volume <= min_volume {
                index = i;
                min_volume = *volume;
            }
        }

        self.active_channel = Some(index);
        self.volumes[index] = 0.0;
        self.time_to_default_audio_transition = (duration - 1.0 / CROSS_FADE_TO_DEFAULT_SPEED).max(0.0);
        self.transition_after_delay = duration > 0.0;

        index
    }

    // Update of the volumes for dt [s]: returns the channels faded out to 0 (to be stopped) and
    // whether the default clip has to be crossfaded in now.
    pub fn update(&mut self, dt: f32) -> ([bool; CHANNELS], bool) {
        let mut stopped = [false; CHANNELS];

        for (i, volume) in self.volumes.iter_mut().enumerate() {
            if self.active_channel == Some(i) {
                let max_volume = VOLUME * self.volume_scale;

                if *volume < max_volume {
                    *volume = max_volume.min(*volume + dt * self.fade_speed);
                } else if *volume > max_volume {
                    *volume = max_volume;
                }
            } else if *volume > 0.0 {
                *volume -= dt * self.fade_speed;

                if *volume <= 0.0 {
                    *volume = 0.0;
                    stopped[i] = true;
                }
            }
        }

        let mut to_default = false;

        if self.transition_after_delay {
            self.time_to_default_audio_transition -= dt;

            if self.time_to_default_audio_transition <= 0.0 {
                self.transition_after_delay = false; // Reset by the following CrossfadeTo.
                to_default = true;
            }
        }

        (stopped, to_default)
    }
}

struct Playing {
    file_handle: AudioFileHandle, // Dropping it stops the playback.
    volume_handle: AudioVolumeHandle,
    clip: ClipId,
}

pub struct SongPreviewPlayer {
    audio_engine: AudioEngineRc,
    open_default: Box<dyn Fn() -> Option<(AssetFileBox, f32)>>, // Default clip and its length [s].
    mixer: PreviewMixer,
    playing: [Option<Playing>; CHANNELS],
    music_gain: f32, // AudioManager.musicVolume (linear), applies to all channels (mixer group).
    main_volume: f32,
    delayed_crossfade_opt: Option<f32>, // OnEnable: time [s] until CrossfadeToDefault.
}

impl SongPreviewPlayer {
    // Like OnEnable of Beat Saber's SongPreviewPlayer (the menu scene is shown).
    pub fn new(audio_engine: AudioEngineRc, open_default: Box<dyn Fn() -> Option<(AssetFileBox, f32)>>, main_volume: f32) -> Self {
        Self {
            audio_engine,
            open_default,
            mixer: PreviewMixer::default(),
            playing: Default::default(),
            music_gain: 1.0,
            main_volume,
            delayed_crossfade_opt: Some(ENABLE_DELAY),
        }
    }

    // CrossfadeToDefault: the menu music at a random time, unless it is already playing.
    pub fn crossfade_to_default(&mut self) {
        if !self.mixer.transition_after_delay && let Some((ClipId::Default, false)) = self.get_active_clip() {
            return;
        }

        let Some((asset_file, length)) = (self.open_default)() else {
            self.delayed_crossfade_opt = None;
            return;
        };

        let start = (random_unit() * (length - 0.1)).max(0.0); // Max(0, Random.Range(0, length - 0.1))
        self.crossfade_to(asset_file, ClipId::Default, DEFAULT_MUSIC_VOLUME, start, -1.0);
    }

    // CrossfadeTo of a song preview: music_volume [dB] is the loudness correction of the level.
    // duration <= 0 (no preview duration known, e.g. the preview files of BeatSaver): the file is
    // played once, then the default clip follows (see update).
    pub fn crossfade_to_preview(&mut self, asset_file: AssetFileBox, serial: usize, music_volume: f32, start: f32, duration: f32) {
        self.crossfade_to(asset_file, ClipId::Preview(serial), music_volume, start, duration);
    }

    // The clip of the active channel and whether it has been played to its end.
    pub fn get_active_clip(&self) -> Option<(ClipId, bool)> {
        self.mixer.active_channel.and_then(|index| self.playing[index].as_ref()).map(|playing| (playing.clip, playing.file_handle.at_eof()))
    }

    pub fn set_main_volume(&mut self, main_volume: f32) {
        self.main_volume = main_volume;
    }

    // Beat Saber "Menü-Musiklautstärke": volume scale of the menu music, used from its next
    // crossfade on (like AudioSettings.ambientVolumeScale, read in CrossfadeToDefault); the menu
    // music that plays already follows at once.
    pub fn set_ambient_volume_scale(&mut self, scale: f32) {
        let scale = scale.clamp(0.0, 1.0);
        if (self.mixer.ambient_volume_scale - scale).abs() > 1.0e-4 {
            if self.mixer.default_active {
                self.mixer.volume_scale = scale;
            }
            self.mixer.ambient_volume_scale = scale;
        }
    }

    fn crossfade_to(&mut self, asset_file: AssetFileBox, clip: ClipId, music_volume: f32, start: f32, duration: f32) {
        self.delayed_crossfade_opt = None; // StopAllCoroutines

        let is_default = clip == ClipId::Default;
        self.music_gain = 10.0f32.powf(music_volume / 20.0);

        let index = self.mixer.crossfade_to(is_default, duration);
        let looped = !self.mixer.transition_after_delay && is_default;

        let (file_input, file_handle) = AudioFile::new(asset_file);
        let (input, volume_handle) = AudioVolume::new(file_input.with_start(start).with_loop(looped), 0.0);
        self.audio_engine.add(input);
        file_handle.play();

        self.playing[index] = Some(Playing {
            file_handle,
            volume_handle,
            clip,
        });
    }

    // Like Update of Beat Saber's SongPreviewPlayer: dt [s] since the last frame. Returns the
    // serial of a song preview, which has been replaced by the default clip at its end.
    pub fn update(&mut self, dt: f32) -> Option<usize> {
        if let Some(delay) = &mut self.delayed_crossfade_opt {
            *delay -= dt;
            if *delay <= 0.0 {
                self.delayed_crossfade_opt = None;
                self.crossfade_to_default();
            }
        }

        let (stopped, mut to_default) = self.mixer.update(dt);

        for (i, playing_opt) in self.playing.iter_mut().enumerate() {
            if stopped[i] {
                *playing_opt = None; // Stop, clip = null.
            }

            if let Some(playing) = playing_opt {
                playing.volume_handle.set(self.mixer.volumes[i] * self.music_gain * self.main_volume);
            }
        }

        // Preview without a known duration: the default clip follows at the end of the file.

        let active_opt = self.get_active_clip();

        if let Some((ClipId::Preview(_), true)) = active_opt {
            to_default = true;
        }

        if !to_default {
            return None;
        }

        let ended_opt = match active_opt {
            Some((ClipId::Preview(serial), _)) => Some(serial),
            _ => None,
        };

        if let Some((asset_file, _)) = (self.open_default)() {
            self.crossfade_to(asset_file, ClipId::Default, DEFAULT_MUSIC_VOLUME, 0.0, -1.0);
        }

        ended_opt
    }
}

// Random number in [0, 1) (the start of the menu music needs no good random numbers).
fn random_unit() -> f32 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let mut x = nanos.wrapping_mul(0x9E37_79B9) ^ (nanos >> 16);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_picks_quietest_channel_last_of_equal() {
        let mut mixer = PreviewMixer::default();
        // All 0: the last channel.
        assert_eq!(mixer.crossfade_to(true, -1.0), 2);
        mixer.volumes = [0.3, 0.1, 0.4];
        mixer.active_channel = Some(2);
        assert_eq!(mixer.crossfade_to(false, 10.0), 1);
        assert_eq!(mixer.volumes[1], 0.0);
    }

    #[test]
    fn default_fades_in_to_ambient_scale() {
        let mut mixer = PreviewMixer::default();
        let ch = mixer.crossfade_to(true, -1.0);
        assert_eq!(mixer.fade_speed, CROSS_FADE_TO_DEFAULT_SPEED);
        // 0.5 * 0.8 = 0.4 reached after 1 s at 0.4/s.
        mixer.update(0.5);
        assert!((mixer.volumes[ch] - 0.2).abs() < 1e-6);
        mixer.update(1.0);
        assert!((mixer.volumes[ch] - 0.4).abs() < 1e-6);
        assert!(!mixer.transition_after_delay);
    }

    #[test]
    fn preview_fades_others_out_and_returns_to_default() {
        let mut mixer = PreviewMixer::default();
        let default_ch = mixer.crossfade_to(true, -1.0);
        mixer.update(2.0);
        let preview_ch = mixer.crossfade_to(false, 10.0);
        assert_ne!(default_ch, preview_ch);
        assert_eq!(mixer.fade_speed, CROSS_FADE_TO_ANOTHER_SONG_SPEED);
        // Transition after 10 - 1/0.4 = 7.5 s.
        assert!((mixer.time_to_default_audio_transition - 7.5).abs() < 1e-6);
        let (stopped, to_default) = mixer.update(0.2);
        assert!(stopped[default_ch]); // 0.4 - 0.2 * 3 < 0
        assert!(!to_default);
        assert!((mixer.volumes[preview_ch] - 0.5).abs() < 1e-6); // min(0.5, 0.6)
        let (_, to_default) = mixer.update(7.3);
        assert!(to_default);
        assert!(!mixer.transition_after_delay);
    }

    #[test]
    fn short_preview_transitions_immediately() {
        let mut mixer = PreviewMixer::default();
        mixer.crossfade_to(false, 2.0); // Max(0, 2 - 2.5)
        assert_eq!(mixer.time_to_default_audio_transition, 0.0);
        let (_, to_default) = mixer.update(0.01);
        assert!(to_default);
    }
}
