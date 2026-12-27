use std::cell::Cell;
use std::iter;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use atomic::{Atomic, Ordering};
use bytemuck::NoUninit;
use cpal::{BufferSize, Device, HostId, SampleFormat, Stream, StreamConfig};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::simd::{self, Simd, WithSimd};

const CHANNELS: u16 = 2;
const MIN_SAMPLE_RATE: u32 = 44100;
const LATENCY: f32 = 0.01; // [s]

// We need to hardcode supported audio hosts, since rsaber_hackedcpal is not
// ported to all available hosts supported by cpal.

cfg_select! {
    target_os = "android" => {
        const HOST_ID: HostId = HostId::AAudio;
    },
    target_os = "linux" => {
        const HOST_ID: HostId = HostId::PipeWire;
    },
    target_os = "windows" => {
        const HOST_ID: HostId = HostId::Wasapi;
    },
}

pub trait AudioInput {
    type Source: AudioSource + Send;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source;
}

pub trait AudioSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState;
}

pub enum AudioSourceState {
    Paused,
    Playing,
    Drop,
}

pub type AudioEngineRc = Rc<AudioEngine>;

pub struct AudioEngine {
    config: StreamConfig,
    stream: Rc<OutputStream>,
    worker_tx: Sender<WorkerMessage>,
    playing: Cell<bool>,
    gain: Arc<AtomicU32>, // Of all sounds (fade of the scene transitions).
}

// Output of the mixed sounds.
enum OutputStream {
    Device(Stream),
    #[cfg(test)]
    Null(NullStream),
}

impl OutputStream {
    fn play(&self) {
        match self {
            Self::Device(stream) => stream.play().expect("Unable to start stream"),
            #[cfg(test)]
            Self::Null(stream) => stream.playing.store(true, Ordering::Relaxed),
        }
    }

    fn pause(&self) {
        match self {
            Self::Device(stream) => stream.pause().expect("Unable to pause stream"),
            #[cfg(test)]
            Self::Null(stream) => stream.playing.store(false, Ordering::Relaxed),
        }
    }

    fn get_timestamp(&self) -> Option<f64> {
        match self {
            Self::Device(stream) => stream.get_timestamp(),
            #[cfg(test)]
            Self::Null(stream) => Some(stream.frames.load(Ordering::Relaxed) as f64 / MIN_SAMPLE_RATE as f64),
        }
    }
}

// Without a sound device (tests): a thread takes the samples NULL_SPEED times as fast as in real time.
#[cfg(test)]
pub static NULL_SPEED: AtomicU32 = AtomicU32::new(1);

#[cfg(test)]
struct NullStream {
    playing: Arc<std::sync::atomic::AtomicBool>,
    frames: Arc<std::sync::atomic::AtomicU64>, // Played
}

type WorkerMessage = (Box<dyn FnOnce() -> Box<dyn AudioSource + Send> + Send>, AudioPosAtomic);

type InnerMutex = Arc<Mutex<Inner>>;

struct Inner { // TODO: We have only a single field, keep struct?
    source_infos: Vec<SourceInfo>,
}

struct SourceInfo {
    source: Box<dyn AudioSource + Send>,
    pos_atomic: AudioPosAtomic,
}

impl AudioEngine {
    pub fn new() -> Self {
        let host = cpal::host_from_id(HOST_ID).expect("Unable to open audio host");
        let device = host.default_output_device().expect("Unable to determine default audio device");

        // Range selection criteria:
        // - SampleFormat::F32 is needed for sample rate conversion (rubato).
        // - The sample rate should be closest to MIN_SAMPLE_RATE.

        let all_ranges: Vec<_> = device.supported_output_configs().expect("Unable to determine supported formats").filter(|range| range.channels() == CHANNELS && range.sample_format() == SampleFormat::F32).collect();

        let mut ranges: Vec<_> = all_ranges.iter().filter(|range| range.min_sample_rate() <= MIN_SAMPLE_RATE && range.max_sample_rate() >= MIN_SAMPLE_RATE).collect();
        let (range, sample_rate) = if !ranges.is_empty() {
            (ranges[0], MIN_SAMPLE_RATE)
        } else {
            ranges = all_ranges.iter().filter(|range| range.min_sample_rate() >= MIN_SAMPLE_RATE).collect();
            ranges.sort_unstable_by_key(|range| range.min_sample_rate());
            let range = ranges.first().expect("No supported format");

            (*range, range.min_sample_rate())
        };

        let mut config: StreamConfig = range.with_sample_rate(sample_rate).config();
        config.buffer_size = BufferSize::Fixed((config.sample_rate as f32 * LATENCY) as u32); // TODO: hardcoded bufsize, determine it from device capabilities?

        // Construct inner.

        let inner = Inner {
            source_infos: Vec::new(),
        };
        let inner_mutex = Arc::new(Mutex::new(inner));

        // Setup stream.

        let gain = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let stream = Self::build_stream(&device, &config, Arc::clone(&inner_mutex), Arc::clone(&gain));

        Self::with_stream(config, OutputStream::Device(stream), inner_mutex, gain)
    }

    // Engine without a sound device (see NullStream).
    #[cfg(test)]
    pub fn new_null() -> Self {
        let config = StreamConfig {
            channels: CHANNELS,
            sample_rate: MIN_SAMPLE_RATE,
            buffer_size: BufferSize::Default,
        };
        let inner_mutex = Arc::new(Mutex::new(Inner { source_infos: Vec::new() }));
        let gain = Arc::new(AtomicU32::new(1.0_f32.to_bits()));

        let playing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let frames = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let weak = Arc::downgrade(&frames);

        thread::spawn({
            let playing = Arc::clone(&playing);
            let mut mix = Self::mixer(MIN_SAMPLE_RATE, Arc::clone(&inner_mutex), Arc::clone(&gain));

            move || {
                let mut buf = vec![0.0; CHANNELS as usize * 441];
                let mut next = std::time::Instant::now();

                while let Some(frames) = weak.upgrade() {
                    if playing.load(Ordering::Relaxed) {
                        mix(&mut buf);
                        assert!(buf.iter().all(|sample| sample.is_finite()), "Invalid sound sample");
                        frames.fetch_add(441, Ordering::Relaxed);
                    }

                    next += std::time::Duration::from_millis(10) / NULL_SPEED.load(Ordering::Relaxed);
                    thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
                }
            }
        });

        Self::with_stream(config, OutputStream::Null(NullStream { playing, frames }), inner_mutex, gain)
    }

    fn with_stream(config: StreamConfig, stream: OutputStream, inner_mutex: InnerMutex, gain: Arc<AtomicU32>) -> Self {
        // Start worker.

        let (worker_tx, worker_rx) = mpsc::channel();
        thread::spawn(move || Self::worker_impl(inner_mutex, worker_rx));

        Self {
            config,
            stream: Rc::new(stream),
            worker_tx,
            playing: Cell::new(false),
            gain,
        }
    }

    fn build_stream(device: &Device, config: &StreamConfig, inner_mutex: InnerMutex, gain: Arc<AtomicU32>) -> Stream {
        let sample_rate = config.sample_rate;
        let mut latency_smoother = crate::audio::LatencySmoother::new();
        let mut mix = Self::mixer(sample_rate, inner_mutex, gain);

        // Build output stream.

        device.build_output_stream(*config, move |buf: &mut [f32], info| {
            // Latency reported by the sound system (see audio/latency.rs): the delay from the
            // callback to the playback plus this buffer, the audio clock already compensates it.
            let ts = info.timestamp();
            let latency = crate::audio::buffer_latency(ts.callback.as_nanos(), ts.playback.as_nanos(), buf.len() / CHANNELS as usize, sample_rate);
            crate::audio::set_reported_latency(latency_smoother.update(latency));

            mix(buf);
        },
        |_| {
        },
        None).expect("Unable to build stream")
    }

    // Mixes the sounds into the buffer of the sound device.
    fn mixer(sample_rate: u32, inner_mutex: InnerMutex, gain: Arc<AtomicU32>) -> impl FnMut(&mut [f32]) + Send + 'static {
        // We don't want to make heap allocation in the mixer thread, so allocate source_buf early.
        // TODO: how can we determine the size of the buffer, since cpal can't guarantee requested
        // buffer size?

        let mut source_buf = Vec::from_iter(iter::repeat_n(0.0, CHANNELS as usize * sample_rate as usize));
        let mut frame_count = 0_u64;
        let mut level = 1.0_f32;
        let simd_arch = simd::get_simd_arch();

        move |buf: &mut [f32]| {
            let buf_len = buf.len();

            assert!(buf_len <= source_buf.len());
            let source_buf_sl = &mut source_buf.as_mut_slice()[..buf_len];

            buf.fill(0.0);

            let mut inner = inner_mutex.lock().unwrap(); // TODO: how to avoid blocking in mixer thread?
            let source_infos = &mut inner.source_infos;
            let mut i = 0;

            let frame_count_pause = frame_count + sample_rate as u64;

            while i < source_infos.len() {
                let source_info = &mut source_infos[i];
                let mut pos = source_info.pos_atomic.load(Ordering::Relaxed);

                // Notes:
                // - We don't know the exact latency between the data_callback and
                //   actual audio output.
                // - However, we can assume that stream.get_timestamp() lags behind
                //   frame_count.
                // - We are calculating AudioPos.start/end, which gets compared to
                //   stream.get_timestamp() (see AudioTimestamp.get_timestamp()).

                // If the source is paused, then don't call get_samples again until
                // pos.end has been reached, otherwise it would cause incorrect timestamp
                // calculation (we are maintaining a single AudioPos only).
                // TODO: Usage of frame_count_pause is just a code simplification, the
                // correct solution would be to use stream.get_timestamp().
                if pos.end != u64::MAX && pos.end > frame_count_pause {
                    i += 1;
                } else {
                    match source_info.source.get_samples(source_buf_sl) {
                        AudioSourceState::Paused => {
                            if pos.end == u64::MAX {
                                pos.end = frame_count;
                                source_info.pos_atomic.store(pos, Ordering::Relaxed);
                            }

                            i += 1;
                        },
                        AudioSourceState::Playing => {
                            if pos.end != u64::MAX {
                                pos.offset += pos.end - pos.start;
                                pos.start = frame_count;
                                pos.end = u64::MAX;
                                source_info.pos_atomic.store(pos, Ordering::Relaxed);
                            }

                            // TODO: scale output depending on the number of active sources.
                            simd_arch.dispatch(SimdMix(source_buf_sl, buf));

                            i += 1;
                        },
                        AudioSourceState::Drop => {
                            source_infos.swap_remove(i); // TODO: more optimized removal?
                        },
                    }
                }
            }

            // Gain of all sounds, linear from the previous to the new value within the buffer.

            let next_level = f32::from_bits(gain.load(Ordering::Relaxed));
            if level != 1.0 || next_level != 1.0 {
                let step = (next_level - level) / (buf_len / CHANNELS as usize).max(1) as f32;
                for frame in buf.chunks_mut(CHANNELS as usize) {
                    level += step;
                    for sample in frame {
                        *sample *= level;
                    }
                }
                level = next_level;
            }

            frame_count += buf_len as u64 / CHANNELS as u64;
        }
    }

    pub fn add<T: AudioInput + Send + 'static>(&self, input: T) -> AudioTimestamp {
        // Execute build_func on the worker thread to avoid blocking of
        // the render thread. For example: before playing, the factory function is
        // doing some buffering.

        let sample_rate = self.config.sample_rate;

        let pos = AudioPos {
            start: 0,
            end: 0,
            offset: 0,
        };
        let pos_atomic = Arc::new(Atomic::new(pos));

        self.worker_tx.send((Box::new(move || Box::new(input.build(CHANNELS, sample_rate))), Arc::clone(&pos_atomic))).unwrap();

        AudioTimestamp::new(sample_rate, Rc::clone(&self.stream), pos_atomic)
    }

    // Gain of all sounds (Beat Saber: AudioManager.mainVolumeFade).
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn start(&self) {
        if !self.playing.get() {
            self.stream.play();
            self.playing.set(true);
        }
    }

    pub fn pause(&self) {
        if self.playing.get() {
            self.stream.pause();
            self.playing.set(false);
        }
    }

    fn worker_impl(inner_mutex: InnerMutex, worker_rx: Receiver<WorkerMessage>) {
        loop {
            let (build_func, pos_atomic) = match worker_rx.recv() {
                Ok(msg) => msg,
                Err(_) => break,
            };

            let source_info = SourceInfo {
                source: build_func(),
                pos_atomic,
            };

            let mut inner = inner_mutex.lock().unwrap();
            inner.source_infos.push(source_info);
        }
    }
}

pub struct AudioTimestamp {
    sample_rate: f64,
    stream: Rc<OutputStream>,
    pos_atomic: AudioPosAtomic,
}

impl AudioTimestamp {
    fn new(sample_rate: u32, stream: Rc<OutputStream>, pos_atomic: AudioPosAtomic) -> Self {
        Self {
            sample_rate: sample_rate.into(),
            stream,
            pos_atomic,
        }
    }

    pub fn get_timestamp(&self) -> Option<f64> {
        let stream_ts = self.stream.get_timestamp()?;
        let pos = self.pos_atomic.load(Ordering::Relaxed);

        let start_ts = pos.start as f64 / self.sample_rate;
        let end_ts = pos.end as f64 / self.sample_rate;

        let ts = if stream_ts < end_ts {
            0.0_f64.max(stream_ts - start_ts) // If stream_ts < start_ts: 0, otherwise increasing.
        } else {
            end_ts - start_ts // If stream_ts >= end_ts: not changing.
        };

        Some(pos.offset as f64 / self.sample_rate + ts)
    }
}

type AudioPosAtomic = Arc<Atomic<AudioPos>>;

#[repr(C)]
#[derive(Clone, Copy, NoUninit)]
struct AudioPos {
    start: u64,
    end: u64,
    offset: u64,
}

struct SimdMix<'a>(&'a [f32], &'a mut [f32]);

impl<'a> WithSimd for SimdMix<'a> {
    type Output = ();

    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) -> Self::Output {
        let (src_head, src_tail) = S::as_simd_f32s(self.0);
        let (dst_head, dst_tail) = S::as_mut_simd_f32s(self.1);

        for (src, dst) in src_head.iter().zip(dst_head.iter_mut()) {
            *dst = simd.add_f32s(*src, *dst);
        }

        for (src, dst) in src_tail.iter().zip(dst_tail.iter_mut()) {
            *dst += *src;
        }
    }
}
