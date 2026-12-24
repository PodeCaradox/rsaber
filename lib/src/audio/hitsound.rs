// Hit sounds like in Beat Saber: one voice per note, scheduled before the note reaches the player
// (so the sound is aligned to the beat of the song), with a random pitch and the direction of the
// saber. The rules are in scene/repo/notesound.rs.
//
// The sounds are imported from the user's own Beat Saber installation (see
// tools/bs_env_import), they are not part of rsaber.

use std::cell::{Cell, OnceCell, RefCell};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use crate::audio::{AudioInput, AudioSource, AudioSourceState, AudioTimestamp, RandomPicker};

const VOLUME_SMOOTHING: f32 = 0.004; // Per sample, avoids clicks on volume changes.

struct Clip {
    samples: Arc<[f32]>, // Mono
    sample_rate: u32,
}

pub struct HitSoundBank {
    clips: Vec<Clip>,
    pickers: RefCell<Pickers>,
}

struct Pickers {
    short: RandomPicker, // NoteCutSoundEffectManager._shortCutEffectsAudioClips
    long: RandomPicker, // _longCutEffectsAudioClips
    bad: RandomPicker, // NoteCutSoundEffect._badCutSoundEffectAudioClips
    bomb: RandomPicker, // BombCutSoundEffectManager._bombExplosionAudioClips (the same clips)
}

impl HitSoundBank {
    pub fn load(dir: &Path) -> Option<Self> {
        let mut clips = Vec::new();
        let mut lists: [Vec<usize>; 3] = Default::default();

        // The lists of the game contain the clips of both hands, any saber uses all of them.

        for (prefix, count, list) in [("HitShortLeft", 5, 0), ("HitShortRight", 5, 0), ("HitLongLeft", 5, 1), ("HitLongRight", 5, 1), ("BadCut", 4, 2)] {
            for i in 0..=count {
                let Some(clip) = load_wav(&dir.join(format!("{}{}.wav", prefix, i))) else {
                    continue;
                };

                lists[list].push(clips.len());
                clips.push(clip);
            }
        }

        let [short, long, bad] = lists;

        (!short.is_empty()).then(|| Self {
            clips,
            pickers: RefCell::new(Pickers {
                long: RandomPicker::new(if long.is_empty() { short.clone() } else { long }),
                short: RandomPicker::new(short),
                bomb: RandomPicker::new(bad.clone()),
                bad: RandomPicker::new(bad),
            }),
        })
    }

    pub fn pick(&self, long: bool, random: u32) -> Option<usize> {
        let pickers = &mut *self.pickers.borrow_mut();
        if long { pickers.long.pick(random) } else { pickers.short.pick(random) }
    }

    pub fn pick_bad(&self, random: u32) -> Option<usize> {
        self.pickers.borrow_mut().bad.pick(random)
    }

    pub fn pick_bomb(&self, random: u32) -> Option<usize> {
        self.pickers.borrow_mut().bomb.pick(random)
    }

    // gain: volume of the effects (settings).
    pub fn create(&self, gain: f32) -> (HitSounds, HitSoundsHandle) {
        let (tx, rx) = mpsc::channel();

        let input = HitSounds {
            clips: self.clips.iter().map(|clip| Clip {
                samples: Arc::clone(&clip.samples),
                sample_rate: clip.sample_rate,
            }).collect(),
            rx,
            gain: gain.max(0.0),
        };

        let handle = HitSoundsHandle {
            tx,
            next_id: Cell::new(1),
            ts: OnceCell::new(),
        };

        (input, handle)
    }
}

// Volume and direction of a voice.
#[derive(Clone, Copy, Debug)]
pub struct VoiceLevel {
    pub volume: f32,
    pub pan: [f32; 2], // Gains of the left and right channel (notesound::stereo_gains).
}

enum Command {
    // Starts at the time of the source [s] (at once, if it already passed).
    Start {
        id: u64,
        clip: usize,
        at: f64,
        pitch: f32,
        level: VoiceLevel,
    },
    Level {
        id: u64,
        level: VoiceLevel,
    },
    Stop {
        id: u64,
    },
    // The voice falls silent exponentially [1/s] (missed notes that are gone).
    Fall {
        id: u64,
        rate: f32,
    },
    // Volume of all voices linearly to 0 [1/s] (dissolving notes).
    FadeAll {
        rate: f32,
    },
    Pause {
        paused: bool,
    },
    // Gain of all effects (Beat Saber AudioManager.sfxVolume, e.g. from "Adaptive SFX").
    Gain {
        gain: f32,
    },
}

pub struct HitSoundsHandle {
    tx: Sender<Command>,
    next_id: Cell<u64>,
    ts: OnceCell<AudioTimestamp>,
}

impl HitSoundsHandle {
    // Clock of the added source (AudioEngine.add), needed to schedule sounds.
    pub fn set_timestamp(&self, ts: AudioTimestamp) {
        let _ = self.ts.set(ts);
    }

    // Time of the source, that is heard now [s].
    fn now(&self) -> f64 {
        self.ts.get().and_then(|ts| ts.get_timestamp()).unwrap_or(0.0)
    }

    // delay: real time from now until the sound is heard [s] (Beat Saber: AudioSource.PlayScheduled).
    pub fn start(&self, clip: usize, delay: f64, pitch: f32, level: VoiceLevel) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);

        let _ = self.tx.send(Command::Start {
            id,
            clip,
            at: self.now() + delay,
            pitch,
            level,
        });

        id
    }

    pub fn set_level(&self, id: u64, level: VoiceLevel) {
        let _ = self.tx.send(Command::Level {
            id,
            level,
        });
    }

    pub fn stop(&self, id: u64) {
        let _ = self.tx.send(Command::Stop {
            id,
        });
    }

    pub fn fall(&self, id: u64, rate: f32) {
        let _ = self.tx.send(Command::Fall {
            id,
            rate,
        });
    }

    pub fn fade_all(&self, rate: f32) {
        let _ = self.tx.send(Command::FadeAll {
            rate,
        });
    }

    // Beat Saber: AudioListener.pause, the sounds stop and go on where they were.
    pub fn set_paused(&self, paused: bool) {
        let _ = self.tx.send(Command::Pause {
            paused,
        });
    }

    // Gain of all effects relative to the one given to create (1: unchanged).
    pub fn set_gain(&self, gain: f32) {
        let _ = self.tx.send(Command::Gain {
            gain: gain.max(0.0),
        });
    }
}

pub struct HitSounds {
    clips: Vec<Clip>,
    rx: Receiver<Command>,
    gain: f32,
}

impl AudioInput for HitSounds {
    type Source = HitSoundsSource;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        HitSoundsSource {
            channels: channels.max(1) as usize,
            sample_rate: sample_rate as f64,
            clips: self.clips,
            rx: self.rx,
            voices: Vec::new(),
            disconnected: false,
            paused: false,
            frame: 0,
            base_gain: self.gain,
            gain: self.gain,
        }
    }
}

struct Voice {
    id: u64,
    clip: usize,
    start: u64, // [frames] of the source
    step: f64, // Clip frames per frame (sample rate and pitch).
    pos: f64, // [clip frames]
    level: [f32; 2],
    target: [f32; 2],
    stopping: bool,
    fall: f32, // Factor of the target per frame.
    fade_opt: Option<f32>, // Volume per frame, until 0.
}

pub struct HitSoundsSource {
    channels: usize,
    sample_rate: f64,
    clips: Vec<Clip>,
    rx: Receiver<Command>,
    voices: Vec<Voice>,
    disconnected: bool,
    paused: bool,
    frame: u64, // Played frames (without pauses), like the timestamp of the engine.
    base_gain: f32,
    gain: f32,
}

fn level_gains(level: &VoiceLevel) -> [f32; 2] {
    level.pan.map(|pan| pan * level.volume)
}

impl HitSoundsSource {
    fn handle_commands(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Command::Start { id, clip, at, pitch, level }) => {
                    if let Some(info) = self.clips.get(clip) {
                        let gains = level_gains(&level);

                        self.voices.push(Voice {
                            id,
                            clip,
                            start: (at * self.sample_rate).max(0.0) as u64,
                            step: info.sample_rate as f64 * pitch as f64 / self.sample_rate,
                            pos: 0.0,
                            level: gains,
                            target: gains,
                            stopping: false,
                            fall: 1.0,
                            fade_opt: None,
                        });
                    }
                },
                Ok(Command::Level { id, level }) => {
                    if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id && !voice.stopping) {
                        voice.target = level_gains(&level);
                    }
                },
                Ok(Command::Stop { id }) => {
                    if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id) {
                        voice.target = [0.0; 2];
                        voice.stopping = true;
                    }
                },
                Ok(Command::Fall { id, rate }) => {
                    if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id) {
                        voice.fall = (-rate as f64 / self.sample_rate).exp() as f32;
                    }
                },
                Ok(Command::FadeAll { rate }) => {
                    for voice in self.voices.iter_mut() {
                        voice.fade_opt = Some((rate as f64 / self.sample_rate) as f32);
                    }
                },
                Ok(Command::Pause { paused }) => {
                    self.paused = paused;
                },
                Ok(Command::Gain { gain }) => {
                    self.gain = self.base_gain * gain;
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disconnected = true;
                    break;
                },
            }
        }
    }
}

impl AudioSource for HitSoundsSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        self.handle_commands();

        if self.paused {
            return if self.disconnected { AudioSourceState::Drop } else { AudioSourceState::Paused };
        }

        buf.fill(0.0);

        let channels = self.channels;
        let gain = self.gain;
        let frames = (buf.len() / channels) as u64;

        for voice in self.voices.iter_mut() {
            let samples = &self.clips[voice.clip].samples;
            let skip = voice.start.saturating_sub(self.frame).min(frames) as usize;

            for frame in buf.chunks_exact_mut(channels).skip(skip) {
                let index = voice.pos as usize;
                if index >= samples.len() {
                    break;
                }

                for (level, target) in voice.level.iter_mut().zip(voice.target.iter_mut()) {
                    *target *= voice.fall;
                    if let Some(fade) = voice.fade_opt {
                        *target = (*target - fade).max(0.0);
                    }
                    *level += (*target - *level) * VOLUME_SMOOTHING;
                }

                // Linear interpolation between the samples of the clip.
                let a = samples[index];
                let b = samples.get(index + 1).copied().unwrap_or(0.0);
                let sample = (a + (b - a) * (voice.pos - index as f64) as f32) * gain;

                for (channel, value) in frame.iter_mut().enumerate() {
                    *value += sample * if channels == 1 { 0.5 * (voice.level[0] + voice.level[1]) } else { voice.level[channel & 1] };
                }

                voice.pos += voice.step;
            }

            // Not started yet: the level is the one of the start.
            if skip as u64 == frames {
                voice.level = voice.target;
            }
        }

        self.frame += frames;

        let clips = &self.clips;
        self.voices.retain(|voice| (voice.pos as usize) < clips[voice.clip].samples.len() && !(voice.stopping && voice.level.iter().all(|level| *level < 0.0005)));

        if self.disconnected && self.voices.is_empty() {
            AudioSourceState::Drop
        } else {
            AudioSourceState::Playing
        }
    }
}

// Minimal WAV reader (PCM 16 bit), the result is mono.
fn load_wav(path: &Path) -> Option<Clip> {
    let data = fs::read(path).ok()?;

    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }

    let mut pos = 12;
    let mut channels = 0usize;
    let mut sample_rate = 0u32;
    let mut bits = 0u16;
    let mut pcm_opt = None;

    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = data.get(pos + 8..pos + 8 + size)?;

        if id == b"fmt " {
            if body.len() < 16 || u16::from_le_bytes([body[0], body[1]]) != 1 {
                return None; // Only PCM is supported.
            }

            channels = u16::from_le_bytes([body[2], body[3]]) as usize;
            sample_rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            pcm_opt = Some(body);
        }

        pos += 8 + size + (size & 1);
    }

    let pcm = pcm_opt?;
    if channels == 0 || bits != 16 || sample_rate == 0 {
        return None;
    }

    let samples = Arc::from_iter(pcm.chunks_exact(2 * channels).map(|frame| {
        frame.chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0).sum::<f32>() / channels as f32
    }));

    Some(Clip {
        samples,
        sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(rate: u32) -> (HitSoundsSource, HitSoundsHandle) {
        let bank = HitSoundBank {
            clips: vec![Clip { samples: Arc::from(vec![1.0; 100]), sample_rate: 1000 }],
            pickers: RefCell::new(Pickers {
                short: RandomPicker::new(vec![0]),
                long: RandomPicker::new(vec![0]),
                bad: RandomPicker::new(Vec::new()),
                bomb: RandomPicker::new(Vec::new()),
            }),
        };
        let (input, handle) = bank.create(1.0);
        (input.build(2, rate), handle)
    }

    const LEVEL: VoiceLevel = VoiceLevel { volume: 1.0, pan: [1.0, 0.5] };

    #[test]
    fn scheduled_start_pitch_and_pan() {
        let (mut source, handle) = source(1000);
        handle.start(0, 0.0305, 2.0, LEVEL);

        let mut buf = [0.0; 40]; // 20 frames
        source.get_samples(&mut buf);
        assert!(buf.iter().all(|value| *value == 0.0));

        // Starts at frame 30, 100 samples at pitch 2 last 50 frames.
        source.get_samples(&mut buf);
        assert_eq!((buf[18], buf[20], buf[21]), (0.0, 1.0, 0.5));

        let mut buf = [0.0; 160];
        source.get_samples(&mut buf);
        assert!(buf[78] > 0.4 && buf[80] == 0.0);
        assert!(source.voices.is_empty());
    }

    #[test]
    fn pause_keeps_the_position() {
        let (mut source, handle) = source(1000);
        handle.start(0, 0.0, 1.0, LEVEL);

        let mut buf = [0.0; 100];
        source.get_samples(&mut buf);
        handle.set_paused(true);
        assert!(matches!(source.get_samples(&mut buf), AudioSourceState::Paused));
        assert_eq!((source.frame, source.voices[0].pos), (50, 50.0));
        handle.set_paused(false);
        assert!(matches!(source.get_samples(&mut buf), AudioSourceState::Playing));
        assert!(source.voices.is_empty());
    }
}
