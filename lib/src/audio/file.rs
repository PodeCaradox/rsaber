use std::io;
use std::iter;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use atomic::Atomic;
use bytemuck::NoUninit;
use rubato::{Fft, FixedSync, Resampler};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use symphonia::core::errors::Error as symphonia_Error;
use symphonia::core::formats::TrackType;
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};

use crate::asset::AssetFileBox;
use crate::audio::{AudioInput, AudioSource, AudioSourceState};
use crate::audio::stretch::TimeStretch;
use crate::circbuf::{self, Receiver, Sender};

const BUF_LEN: u16 = 3; // [s]
const RATE_CONV_CHUNK: usize = 1024;

pub struct AudioFile {
    asset_file: AssetFileBox,
    inner: InnerRc,
    segment_opt: Option<(f32, f32)>, // (start, duration) [s]: only this part is played (song preview).
    speed: f32, // Song speed (tempo, the pitch stays), see stretch.rs.
}

// Song preview (Beat Saber: previewStartTime, previewDuration of Info.dat): faded in and out.
const SEGMENT_FADE_IN: f32 = 0.5; // [s]
const SEGMENT_FADE_OUT: f32 = 1.0; // [s]

// Cuts the output to a segment and fades it in and out. Returns false, when the segment is done.
struct Segment {
    start: usize, // [frames]
    end: usize,
    fade_in: usize,
    fade_out: usize,
    pos: usize,
    channels: usize,
}

impl Segment {
    fn new(start: f32, duration: f32, channels: usize, sample_rate: u32) -> Self {
        let sr = sample_rate as f32;
        let start = (start.max(0.0) * sr) as usize;
        let len = (duration.max(0.0) * sr) as usize;

        Self {
            start,
            end: start + len,
            fade_in: ((SEGMENT_FADE_IN * sr) as usize).min(len / 2).max(1),
            fade_out: ((SEGMENT_FADE_OUT * sr) as usize).min(len / 2).max(1),
            pos: 0,
            channels,
        }
    }

    // Keeps the samples of buf in the segment (faded) in out.
    fn process(&mut self, buf: &[f32], out: &mut Vec<f32>) -> bool {
        out.clear();
        let frames = buf.len() / self.channels;

        for frame in 0..frames {
            let pos = self.pos + frame;
            if pos < self.start || pos >= self.end {
                continue;
            }

            let gain = ((pos - self.start) as f32 / self.fade_in as f32).min(1.0).min((self.end - pos) as f32 / self.fade_out as f32);
            out.extend(buf[frame * self.channels..(frame + 1) * self.channels].iter().map(|sample| sample * gain));
        }

        self.pos += frames;
        self.pos < self.end
    }
}

impl AudioFile {
    pub fn new(asset_file: AssetFileBox) -> (Self, AudioFileHandle) {
        let inner = Inner {
            state: Atomic::new(State::Paused),
            at_eof: AtomicBool::new(false),
        };
        let inner_rc = Arc::new(inner);

        let input = Self {
            asset_file,
            inner: Arc::clone(&inner_rc),
            segment_opt: None,
            speed: 1.0,
        };

        let handle = AudioFileHandle::new(inner_rc);

        (input, handle)
    }

    // Only the segment (start, duration) [s] is played, faded in and out.
    pub fn new_segment(asset_file: AssetFileBox, start: f32, duration: f32) -> (Self, AudioFileHandle) {
        let (mut input, handle) = Self::new(asset_file);
        input.segment_opt = Some((start, duration));
        (input, handle)
    }

    // Song speed modifiers: the song is played faster or slower with the same pitch.
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    fn build(self, channels: u16, sample_rate: u32) -> AudioFileSource {
        let rx = Self::build_impl(self.asset_file, channels, sample_rate, self.segment_opt, self.speed);
        AudioFileSource::new(self.inner, rx)
    }

    fn build_impl(asset_file: AssetFileBox, channels: u16, sample_rate: u32, segment_opt: Option<(f32, f32)>, speed: f32) -> Receiver<f32> {
        let channels = channels as usize;
        let segment_opt = segment_opt.map(|(start, duration)| Segment::new(start, duration, channels, sample_rate));
        let stretch_opt = ((speed - 1.0).abs() > 1.0e-3).then(|| TimeStretch::new(channels, speed));

        // Setup circular buffer.

        let len = channels * sample_rate as usize * BUF_LEN as usize;
        let (tx, rx) = circbuf::circbuf::<f32>(len);

        // Open audio file.

        let read = match asset_file.read() { // TODO: Report error on UI
            Ok(read) => read,
            Err(_) => return rx,
        };

        let src = ReadOnlySource::new(read);
        let mss = MediaSourceStream::new(Box::new(src), Default::default());
        let mut format = match symphonia::default::get_probe().probe(&Default::default(), mss, Default::default(), Default::default()) { // TODO: Report error on UI
            Ok(format) => format,
            Err(_) => return rx,
        };

        let track = match format.default_track(TrackType::Audio) { // TODO: Report error on UI
            Some(track) => track,
            None => return rx,
        };

        let codec_params = match &track.codec_params { // TODO: Report error on UI
            Some(codec_params) => codec_params.audio().unwrap(),
            None => return rx,
        };
        if codec_params.channels.as_ref().unwrap().count() != channels { // TODO: Report error on UI
            return rx;
        }

        let mut decoder = match symphonia::default::get_codecs().make_audio_decoder(codec_params, &Default::default()) { // TODO: Report error on UI
            Ok(decoder) => decoder,
            Err(_) => return rx,
        };

        // Determine, if we need rate conversion.

        let decoder_sample_rate = codec_params.sample_rate.unwrap();

        let rate_conv_opt = if decoder_sample_rate != sample_rate {
            let rate_conv = Fft::<f32>::new(decoder_sample_rate as usize, sample_rate as usize, RATE_CONV_CHUNK, channels, FixedSync::Both).expect("Unable to create sample rate converter");
            Some(rate_conv)
        } else {
            None
        };

        // Start decoder thread. At the end, the decoded data should be converted
        // to interleaved samples, since this is the format expected by the audio engine.

        let track_id = track.id;

        thread::spawn(move || {
            let mut sink = Sink {
                tx,
                segment_opt,
                segment_buf: Vec::new(),
                stretch_opt,
                stretch_buf: Vec::new(),
            };

            let mut do_decode = || {
                loop {
                    let packet = match format.next_packet() {
                        Ok(packet) => match packet {
                            Some(packet) => packet,
                            None => break None,
                        },
                        Err(err) => match err {
                            symphonia_Error::IoError(err) => {
                                if err.kind() == io::ErrorKind::UnexpectedEof {
                                    break None;
                                }

                                break None; // TODO: Report error on UI
                            },
                            _ => {
                                break None; // TODO: Report error on UI
                            }
                        }
                    };

                    if packet.track_id != track_id {
                        continue;
                    }

                    let decoded = match decoder.decode(&packet) { // TODO: Report error on UI
                        Ok(decoded) => decoded,
                        Err(_) => break None,
                    };

                    let decoded_len = decoded.frames();
                    if decoded_len == 0 {
                        continue;
                    }

                    let mut buf = vec![0.0; decoded.samples_interleaved()];
                    decoded.copy_to_slice_interleaved(&mut buf);

                    break Some((buf, decoded_len));
                }
            };

            if let Some(mut rate_conv) = rate_conv_opt {
                // Rate conversion is needed.

                let in_max = rate_conv.input_frames_max();
                let out_max = rate_conv.output_frames_max();
                let mut in_buf = Self::create_rate_conv_buf(channels, in_max);
                let mut out_buf = Self::create_rate_conv_buf(channels, out_max);

                let mut decoded_buf_opt = None;
                let mut in_i = 0;
                let mut end = false;

                while !end { // Process entire input.
                    // Collect the required number of input frames for rate converter.

                    let in_next = rate_conv.input_frames_next();

                    loop {
                        let mut todo = in_next - in_i;
                        if todo == 0 {
                            break;
                        }

                        if decoded_buf_opt.is_none() {
                            match do_decode() {
                                Some((buf, len)) => {
                                    let decoded_buf = DecodedBuf {
                                        buf,
                                        i: 0,
                                        len,
                                    };

                                    decoded_buf_opt = Some(decoded_buf);
                                },
                                None => {
                                    // At EOF, fill remaining input with silence.

                                    let in_buf_sl = &mut in_buf[(in_i * channels)..];
                                    in_buf_sl.fill(0.0);

                                    in_i += todo;
                                    end = true;
                                    break;
                                },
                            }
                        }

                        // Copy from decoded_buf into in_buf: it is needed, since the decoder and the rate converter have
                        // different buffer sizes.

                        let decoded_buf = decoded_buf_opt.as_mut().unwrap();
                        todo = (decoded_buf.len - decoded_buf.i).min(todo);
                        assert!(todo > 0);

                        let decoded_buf_sl = &decoded_buf.buf[(decoded_buf.i * channels)..((decoded_buf.i + todo) * channels)];
                        let in_buf_sl = &mut in_buf[(in_i * channels)..((in_i + todo) * channels)];
                        in_buf_sl.copy_from_slice(decoded_buf_sl);

                        // Consume decode buffer.

                        decoded_buf.i += todo;
                        if decoded_buf.i == decoded_buf.len {
                            decoded_buf_opt = None;
                        }

                        in_i += todo;
                    }

                    assert!(in_i == in_next);

                    // Do rate conversion. We can't create adapters before the while loop, since:
                    // - in_buf: they don't support memcpy (see copy_from_slice above).
                    // - out_buf: not possible to obtain a reference to the internal buffer (see send below).

                    let in_adapter = Self::create_rate_conv_adapter(&mut in_buf, channels, in_max); // TODO: We don't need mutability for in_buf.
                    let mut out_adapter = Self::create_rate_conv_adapter(&mut out_buf, channels, out_max);
                    let (in_rd, out_wr) = rate_conv.process_into_buffer(&in_adapter, &mut out_adapter, None).expect("Unable to do rate conversion");

                    // Consume input buffer.

                    if (1..in_i).contains(&in_rd) {
                        in_buf.copy_within((in_rd * channels)..(in_i * channels), 0);
                    }

                    in_i -= in_rd;

                    // Send output.

                    let out = &out_buf[..(out_wr * channels)];
                    if !sink.send(out) {
                        break;
                    }
                }

                sink.finish();
            } else {
                // Rate conversion is not needed.

                while let Some((buf, _)) = do_decode() {
                    if !sink.send(&buf) {
                        break;
                    }
                }

                sink.finish();
            }
        });

        // Wait until the buffer is full.

        rx.wait_full();

        rx
    }

    fn create_rate_conv_buf(channels: usize, len: usize) -> Box<[f32]> {
        Box::from_iter(iter::repeat_n(0.0_f32, channels * len))
    }

    fn create_rate_conv_adapter(buf: &mut [f32], channels: usize, len: usize) -> InterleavedSlice<&mut [f32]> {
        InterleavedSlice::new_mut(buf, channels, len).expect("Unable to create adapter")
    }
}

// Output of the decoder thread: time stretch (song speed), segment (song preview), buffer.
struct Sink {
    tx: Sender<f32>,
    segment_opt: Option<Segment>,
    segment_buf: Vec<f32>,
    stretch_opt: Option<TimeStretch>,
    stretch_buf: Vec<f32>,
}

impl Sink {
    // Returns false, when the output is done (buffer dropped or segment finished).
    fn send(&mut self, buf: &[f32]) -> bool {
        let buf = match self.stretch_opt.as_mut() {
            Some(stretch) => {
                stretch.process(buf, &mut self.stretch_buf);
                if self.stretch_buf.is_empty() {
                    return true;
                }
                &self.stretch_buf[..]
            },
            None => buf,
        };

        match self.segment_opt.as_mut() {
            Some(segment) => {
                let more = segment.process(buf, &mut self.segment_buf);
                (self.segment_buf.is_empty() || self.tx.send(&self.segment_buf)) && more
            },
            None => self.tx.send(buf),
        }
    }

    // End of the input: the rest of the time stretch.
    fn finish(&mut self) {
        if let Some(mut stretch) = self.stretch_opt.take() {
            let mut out = Vec::new();
            stretch.flush(&mut out);
            if !out.is_empty() {
                self.send(&out);
            }
        }
    }
}

type InnerRc = Arc<Inner>;

struct Inner {
    state: Atomic<State>,
    at_eof: AtomicBool,
}

#[repr(C)]
#[derive(Clone, Copy, NoUninit)]
enum State {
    Paused,
    Playing,
    Drop,
}

struct DecodedBuf {
    buf: Vec<f32>,
    i: usize,
    len: usize,
}

impl AudioInput for AudioFile {
    type Source = AudioFileSource;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        self.build(channels, sample_rate)
    }
}

pub struct AudioFileSource {
    inner: InnerRc,
    rx: Receiver<f32>,
}

impl AudioFileSource {
    fn new(inner: InnerRc, rx: Receiver<f32>) -> Self {
        Self {
            inner,
            rx,
        }
    }
}

impl AudioSource for AudioFileSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        match self.inner.state.load(Ordering::Relaxed) {
            State::Paused => {
                AudioSourceState::Paused
            },
            State::Playing => {
                let len = self.rx.recv(buf); // TODO: It should never block.

                if len == 0 {
                    self.inner.at_eof.store(true, Ordering::Relaxed);
                    return AudioSourceState::Drop;
                } else if len < buf.len() { // TODO: Do this one in engine?
                    // At EOF, pad with silence.

                    buf[len..].fill(0.0);
                }

                AudioSourceState::Playing
            },
            State::Drop => {
                AudioSourceState::Drop
            },
        }
    }
}

pub struct AudioFileHandle {
    inner: InnerRc,
}

impl AudioFileHandle {
    fn new(inner: InnerRc) -> Self {
        Self {
            inner,
        }
    }

    pub fn at_eof(&self) -> bool {
        self.inner.at_eof.load(Ordering::Relaxed)
    }

    pub fn play(&self) {
        self.inner.state.store(State::Playing, Ordering::Relaxed);
    }

    #[expect(dead_code)] // TODO: remove dead_code once it is used
    pub fn pause(&self) {
        self.inner.state.store(State::Paused, Ordering::Relaxed);
    }
}

impl Drop for AudioFileHandle {
    fn drop(&mut self) {
        self.inner.state.store(State::Drop, Ordering::Relaxed);
    }
}
