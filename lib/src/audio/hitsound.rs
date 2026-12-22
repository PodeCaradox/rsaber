// Hit sounds like in Beat Saber: one voice per note, started before the note
// reaches the player (so the sound is aligned to the beat), the volume follows
// the saber speed and the voice is muted if the note is missed.
//
// The sounds are imported from the user's own Beat Saber installation (see
// tools/bs_env_import), they are not part of rsaber.

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

const GAIN: f32 = 0.8;
const VOLUME_SMOOTHING: f32 = 0.004; // Per sample, avoids clicks on volume changes.

struct Clip {
    samples: Arc<[f32]>, // Mono
    sample_rate: u32,
}

pub struct HitSoundBank {
    clips: Vec<Clip>,
    short_l: Vec<usize>,
    short_r: Vec<usize>,
    long_l: Vec<usize>,
    long_r: Vec<usize>,
    bad: Vec<usize>,
}

impl HitSoundBank {
    pub fn load(dir: &Path) -> Option<Self> {
        let mut bank = Self {
            clips: Vec::new(),
            short_l: Vec::new(),
            short_r: Vec::new(),
            long_l: Vec::new(),
            long_r: Vec::new(),
            bad: Vec::new(),
        };

        for (prefix, count) in [("HitShortLeft", 5), ("HitShortRight", 5), ("HitLongLeft", 5), ("HitLongRight", 5), ("BadCut", 4)] {
            for i in 0..=count {
                let Some(clip) = load_wav(&dir.join(format!("{}{}.wav", prefix, i))) else {
                    continue;
                };

                let index = bank.clips.len();
                bank.clips.push(clip);

                match prefix {
                    "HitShortLeft" => bank.short_l.push(index),
                    "HitShortRight" => bank.short_r.push(index),
                    "HitLongLeft" => bank.long_l.push(index),
                    "HitLongRight" => bank.long_r.push(index),
                    _ => bank.bad.push(index),
                }
            }
        }

        (!bank.short_l.is_empty() && !bank.short_r.is_empty()).then_some(bank)
    }

    pub fn pick(&self, right: bool, long: bool, random: u32) -> usize {
        let list = match (right, long && !self.long_l.is_empty() && !self.long_r.is_empty()) {
            (false, false) => &self.short_l,
            (true, false) => &self.short_r,
            (false, true) => &self.long_l,
            (true, true) => &self.long_r,
        };

        list[random as usize % list.len()]
    }

    pub fn pick_bad(&self, random: u32) -> Option<usize> {
        (!self.bad.is_empty()).then(|| self.bad[random as usize % self.bad.len()])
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
        };

        (input, handle)
    }
}

enum Command {
    Start {
        id: u64,
        clip: usize,
        volume: f32,
    },
    Volume {
        id: u64,
        volume: f32,
    },
    Stop {
        id: u64,
    },
    StopAll,
    // Gain of all effects (Beat Saber AudioManager.sfxVolume, e.g. from "Adaptive SFX").
    Gain {
        gain: f32,
    },
}

pub struct HitSoundsHandle {
    tx: Sender<Command>,
    next_id: Cell<u64>,
}

impl HitSoundsHandle {
    pub fn start(&self, clip: usize, volume: f32) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);

        let _ = self.tx.send(Command::Start {
            id,
            clip,
            volume,
        });

        id
    }

    pub fn set_volume(&self, id: u64, volume: f32) {
        let _ = self.tx.send(Command::Volume {
            id,
            volume,
        });
    }

    pub fn stop(&self, id: u64) {
        let _ = self.tx.send(Command::Stop {
            id,
        });
    }

    pub fn stop_all(&self) {
        let _ = self.tx.send(Command::StopAll);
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
        // Resample the clips to the output sample rate (linear interpolation is
        // good enough for short effects).

        let clips = self.clips.into_iter().map(|clip| {
            if clip.sample_rate == sample_rate || clip.samples.is_empty() {
                clip.samples
            } else {
                let ratio = clip.sample_rate as f64 / sample_rate as f64;
                let len = (clip.samples.len() as f64 / ratio) as usize;

                Arc::from_iter((0..len).map(|i| {
                    let pos = i as f64 * ratio;
                    let index = pos as usize;
                    let frac = (pos - index as f64) as f32;
                    let a = clip.samples[index.min(clip.samples.len() - 1)];
                    let b = clip.samples[(index + 1).min(clip.samples.len() - 1)];
                    a + (b - a) * frac
                }))
            }
        }).collect();

        HitSoundsSource {
            channels: channels.max(1) as usize,
            clips,
            rx: self.rx,
            voices: Vec::new(),
            disconnected: false,
            base_gain: GAIN * self.gain,
            gain: GAIN * self.gain,
        }
    }
}

struct Voice {
    id: u64,
    clip: usize,
    pos: usize,
    volume: f32,
    target_volume: f32,
    stopping: bool,
}

pub struct HitSoundsSource {
    channels: usize,
    clips: Vec<Arc<[f32]>>,
    rx: Receiver<Command>,
    voices: Vec<Voice>,
    disconnected: bool,
    base_gain: f32,
    gain: f32,
}

impl AudioSource for HitSoundsSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        loop {
            match self.rx.try_recv() {
                Ok(Command::Start { id, clip, volume }) => {
                    if clip < self.clips.len() {
                        self.voices.push(Voice {
                            id,
                            clip,
                            pos: 0,
                            volume,
                            target_volume: volume,
                            stopping: false,
                        });
                    }
                },
                Ok(Command::Volume { id, volume }) => {
                    if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id && !voice.stopping) {
                        voice.target_volume = volume;
                    }
                },
                Ok(Command::Stop { id }) => {
                    if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id) {
                        voice.target_volume = 0.0;
                        voice.stopping = true;
                    }
                },
                Ok(Command::Gain { gain }) => {
                    self.gain = self.base_gain * gain;
                },
                Ok(Command::StopAll) => {
                    for voice in self.voices.iter_mut() {
                        voice.target_volume = 0.0;
                        voice.stopping = true;
                    }
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disconnected = true;
                    break;
                },
            }
        }

        buf.fill(0.0);

        let channels = self.channels;
        let gain = self.gain;

        for voice in self.voices.iter_mut() {
            let samples = &self.clips[voice.clip];

            for frame in buf.chunks_exact_mut(channels) {
                if voice.pos >= samples.len() {
                    break;
                }

                voice.volume += (voice.target_volume - voice.volume) * VOLUME_SMOOTHING;
                let sample = samples[voice.pos] * voice.volume * gain;

                for value in frame.iter_mut() {
                    *value += sample;
                }

                voice.pos += 1;
            }
        }

        let clips = &self.clips;
        self.voices.retain(|voice| voice.pos < clips[voice.clip].len() && !(voice.stopping && voice.volume < 0.0005));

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
