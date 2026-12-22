// Short uncompressed sounds (PCM in Beat Saber's bundles, exported as WAV by the importer, e.g.
// the click of the menu buttons), played once with a pitch like a Unity AudioSource
// (AudioSource.pitch changes speed and tone together).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

// Decoded clip: interleaved samples in [-1, 1].
pub struct PcmClip {
    channels: usize,
    sample_rate: u32,
    samples: Vec<f32>,
}

pub type PcmClipRc = Arc<PcmClip>;

impl PcmClip {
    // RIFF/WAVE with 16 bit PCM (format 1), as written by tools/bs_env_import.
    pub fn from_wav(data: &[u8]) -> Option<PcmClipRc> {
        if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
            return None;
        }

        let mut pos = 12;
        let mut fmt_opt: Option<(u16, u16, u32, u16)> = None; // format, channels, sample rate, bits
        let mut pcm_opt: Option<&[u8]> = None;

        while pos + 8 <= data.len() {
            let id = &data[pos..pos + 4];
            let len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
            let body = data.get(pos + 8..(pos + 8 + len).min(data.len()))?;

            if id == b"fmt " && body.len() >= 16 {
                fmt_opt = Some((
                    u16::from_le_bytes([body[0], body[1]]),
                    u16::from_le_bytes([body[2], body[3]]),
                    u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
                    u16::from_le_bytes([body[14], body[15]]),
                ));
            } else if id == b"data" {
                pcm_opt = Some(body);
            }

            pos += 8 + len + (len & 1);
        }

        let (format, channels, sample_rate, bits) = fmt_opt?;
        let pcm = pcm_opt?;
        if format != 1 || bits != 16 || channels == 0 || sample_rate == 0 {
            return None;
        }

        let samples = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        Some(Arc::new(Self { channels: channels as usize, sample_rate, samples }))
    }

    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    // Sample of channel ch (the clip's channels are mapped onto the output channels) at the
    // fractional frame position (linear interpolation).
    fn sample(&self, frame: f64, ch: usize) -> f32 {
        let ch = ch % self.channels;
        let i = frame.floor() as usize;
        let f = (frame - i as f64) as f32;
        let at = |i: usize| self.samples.get(i * self.channels + ch).copied().unwrap_or(0.0);
        at(i) * (1.0 - f) + at(i + 1) * f
    }
}

// One shot of a clip.
pub struct PcmClipPlay {
    clip: PcmClipRc,
    pitch: f32,
    gain: f32,
    control_opt: Option<Arc<AtomicU8>>,
}

const CONTROL_PLAY: u8 = 0;
const CONTROL_PAUSE: u8 = 1;
const CONTROL_STOP: u8 = 2;

// Pauses, continues or stops a playing clip (AudioSource.Pause, UnPause, Stop).
pub struct PcmClipControl {
    state: Arc<AtomicU8>,
}

impl PcmClipControl {
    pub fn pause(&self) {
        let _ = self.state.compare_exchange(CONTROL_PLAY, CONTROL_PAUSE, Ordering::Relaxed, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        let _ = self.state.compare_exchange(CONTROL_PAUSE, CONTROL_PLAY, Ordering::Relaxed, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.state.store(CONTROL_STOP, Ordering::Relaxed);
    }
}

impl PcmClipPlay {
    pub fn new(clip: PcmClipRc, pitch: f32, gain: f32) -> Self {
        Self { clip, pitch, gain, control_opt: None }
    }

    // With a control to pause, continue and stop it.
    pub fn with_control(clip: PcmClipRc, pitch: f32, gain: f32) -> (Self, PcmClipControl) {
        let state = Arc::new(AtomicU8::new(CONTROL_PLAY));
        (Self { clip, pitch, gain, control_opt: Some(Arc::clone(&state)) }, PcmClipControl { state })
    }
}

impl AudioInput for PcmClipPlay {
    type Source = PcmClipSource;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        let step = self.clip.sample_rate as f64 / sample_rate as f64 * self.pitch.max(0.01) as f64;
        PcmClipSource {
            play: self,
            channels: channels as usize,
            step,
            pos: 0.0,
        }
    }
}

pub struct PcmClipSource {
    play: PcmClipPlay,
    channels: usize,
    step: f64, // Clip frames per output frame.
    pos: f64,  // Position in clip frames.
}

impl AudioSource for PcmClipSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let frames = self.play.clip.frames() as f64;

        match self.play.control_opt.as_ref().map(|state| state.load(Ordering::Relaxed)) {
            Some(CONTROL_STOP) => {
                buf.fill(0.0);
                return AudioSourceState::Drop;
            },
            Some(CONTROL_PAUSE) => {
                buf.fill(0.0);
                return AudioSourceState::Playing;
            },
            _ => (),
        }

        for out in buf.chunks_mut(self.channels) {
            if self.pos >= frames {
                out.fill(0.0);
                continue;
            }

            for (ch, sample) in out.iter_mut().enumerate() {
                *sample = self.play.clip.sample(self.pos, ch) * self.play.gain;
            }
            self.pos += self.step;
        }

        if self.pos >= frames {
            AudioSourceState::Drop
        } else {
            AudioSourceState::Playing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(&data);
        v
    }

    #[test]
    fn parse_and_play() {
        let clip = PcmClip::from_wav(&wav(1, 1000, &[0, 16384, -16384, 0])).unwrap();
        assert_eq!(clip.frames(), 4);

        // Output at 2000 Hz stereo: twice as many frames, both channels the mono sample.
        let mut src = PcmClipPlay::new(Arc::clone(&clip), 1.0, 1.0).build(2, 2000);
        let mut buf = [0.0f32; 16];
        let state = src.get_samples(&mut buf);
        assert!(matches!(state, AudioSourceState::Drop));
        assert!((buf[2] - 0.25).abs() < 1e-4 && (buf[3] - 0.25).abs() < 1e-4); // halfway 0 -> 0.5
        assert!((buf[4] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn pitch_shortens() {
        let clip = PcmClip::from_wav(&wav(1, 1000, &[1000; 100])).unwrap();
        let mut src = PcmClipPlay::new(clip, 2.0, 1.0).build(1, 1000);
        let mut buf = [0.0f32; 60];
        src.get_samples(&mut buf);
        assert!(buf[49] != 0.0 && buf[50] == 0.0); // 100 frames at pitch 2 last 50 output frames
    }

    #[test]
    fn rejects_other_formats() {
        assert!(PcmClip::from_wav(b"OggS....").is_none());
    }
}
