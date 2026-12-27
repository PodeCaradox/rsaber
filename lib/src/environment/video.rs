// Screens of an environment (Beat Saber: VideoProjectionEffect and SongTimeSyncedVideoPlayer, Pyro):
// the first event of type 40 of the map selects a video, which is played in sync with the song. Maps
// without this event (or with an unknown video) show the cover of the song.
//
// The importer converted the videos into JPEG images (tools/bs_env_import/env_video.py). A thread
// decodes the next image ahead, so the frame only waits for the upload (64 KB, 16 times per second).

use std::fs;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use cgmath::{ElementWise, InnerSpace, Quaternion, Vector3};
use serde::Deserialize;

use crate::environment::fogenv::FogEnv;
use crate::environment::lightshow::Rgba;
use crate::environment::pack::PackFog;
use crate::environment::particles::height_fog_alpha;
use crate::render::fog::FogScreenVertex;
use crate::render::model::{ModelRegistry, Video, VideoParam};

const VERTEX_SIZE: usize = 44; // VertexPosNormalExt
const HEADER_LEN: usize = 20;
const MAX_SIZE: u32 = 1024;

#[derive(Clone, Deserialize)]
pub struct PackVideo {
    event: i32,
    pub light: i32, // Sets the alpha (SongTimeSyncedVideoPlayer.ColorWasSet)
    pub mesh: u32,
    pos: [f32; 3],
    rot: [f32; 4],
    scale: [f32; 3],
    square: bool, // SQUARE_ALPHA
    alpha_mul: f32,
    intensity: f32,
    fog: Option<[f32; 4]>, // _FOGTYPE_ALPHA: start offset, scale, height scale, height offset
    height_fog: bool,
    prepass: bool, // Also drawn into the pre-pass of the bloom fog
    clips: Vec<(i32, String)>, // Value of the event, file
}

// Image shown instead of a video (RGBA8, first row at the top).
#[derive(Clone)]
pub struct CoverImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

// --- File ------------------------------------------------------------------------------------

struct VideoFile {
    width: u32,
    height: u32,
    rate: f32, // Frames per second
    images: Vec<Range<usize>>, // In data
    data: Vec<u8>,
}

impl VideoFile {
    // "RVD1", width, height, frame rate, number of images, offsets (one more), JPEG images.
    fn parse(data: Vec<u8>) -> Option<Self> {
        if data.len() < HEADER_LEN || &data[0..4] != b"RVD1" {
            return None;
        }

        let word = |offset: usize| data.get(offset..offset + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let (width, height, rate, count) = (word(4)?, word(8)?, f32::from_bits(word(12)?), word(16)? as usize);
        if !(1..=MAX_SIZE).contains(&width) || !(1..=MAX_SIZE).contains(&height) || !(rate > 0.0 && rate <= 240.0) || count == 0 {
            return None;
        }

        let start = HEADER_LEN.checked_add(count.checked_add(1)?.checked_mul(4)?)?;
        let images = (0..count).map(|i| {
            let range = start + word(HEADER_LEN + i * 4)? as usize..start + word(HEADER_LEN + i * 4 + 4)? as usize;
            (range.start <= range.end && range.end <= data.len()).then_some(range)
        }).collect::<Option<Vec<_>>>()?;

        Some(Self { width, height, rate, images, data })
    }

    fn decode(&self, index: usize) -> Option<Vec<u8>> {
        let image = image::load_from_memory_with_format(&self.data[self.images[index].clone()], image::ImageFormat::Jpeg).ok()?.to_rgba8();
        (image.dimensions() == (self.width, self.height)).then(|| image.into_raw())
    }
}

// Image at the time of the song: the video stays at its first and last one.
fn image_at(ts: f32, rate: f32, count: usize) -> usize {
    ((ts * rate).max(0.0) as usize).min(count - 1)
}

// --- Player ----------------------------------------------------------------------------------

struct Player {
    rate: f32,
    count: usize,
    requests: Sender<usize>, // The thread ends with it.
    images: Receiver<(usize, Option<Vec<u8>>)>,
    pending: Vec<usize>,
    ready: Vec<(usize, Vec<u8>)>,
    shown: Option<usize>,
}

impl Player {
    fn new(file: VideoFile) -> Self {
        let (rate, count) = (file.rate, file.images.len());
        let (requests, request_rx) = mpsc::channel();
        let (image_tx, images) = mpsc::channel();

        thread::spawn(move || {
            while let Ok(index) = request_rx.recv() {
                if image_tx.send((index, file.decode(index))).is_err() {
                    break;
                }
            }
        });

        Self { rate, count, requests, images, pending: Vec::new(), ready: Vec::new(), shown: None }
    }

    // New image for the time of the song, if it is decoded.
    fn update(&mut self, ts: f32) -> Option<Vec<u8>> {
        let wanted = image_at(ts, self.rate, self.count);
        let next = (wanted + 1).min(self.count - 1);

        while let Ok((index, image_opt)) = self.images.try_recv() {
            self.pending.retain(|pending| *pending != index);
            match image_opt {
                Some(image) => self.ready.push((index, image)),
                // A damaged image: the previous one stays.
                None if index == wanted => self.shown = Some(index),
                None => (),
            }
        }
        self.ready.retain(|(index, _)| (wanted..=next).contains(index));

        for index in [wanted, next] {
            if self.shown != Some(index) && !self.pending.contains(&index) && self.ready.iter().all(|(ready, _)| *ready != index) && self.requests.send(index).is_ok() {
                self.pending.push(index);
            }
        }

        if self.shown == Some(wanted) {
            return None;
        }
        let position = self.ready.iter().position(|(index, _)| *index == wanted)?;
        self.shown = Some(wanted);
        Some(self.ready.swap_remove(position).1)
    }
}

// --- Screen ----------------------------------------------------------------------------------

pub struct VideoScreen {
    pub pack: PackVideo,
    model: Rc<Video>,
    player_opt: Option<Player>, // None: the cover
    has_image: bool,
    vertexes: Vec<([f32; 3], [f32; 2])>, // Of the triangles for the pre-pass: world position, texture coordinates
}

impl VideoScreen {
    // events: (ts, type, value) of the map; vertices, indices: of the mesh of the screens.
    pub fn new(model_reg: &mut ModelRegistry, pack: &PackVideo, dir: &Path, vertices: &[u8], indices: &[u8], events: &[(f32, i32, i32)], cover_opt: Option<CoverImage>, fog_env: &FogEnv) -> Option<Self> {
        let file_opt = events.iter().find(|(_, event, _)| *event == pack.event).and_then(|(_, _, value)| pack.clips.iter().find(|(id, _)| id == value))
            .filter(|(_, file)| !file.contains(['/', '\\'])).and_then(|(_, file)| fs::read(dir.join(file)).ok()).and_then(VideoFile::parse);
        let cover_opt = cover_opt.filter(|cover| cover.width > 0 && cover.height > 0 && cover.rgba.len() == cover.width as usize * cover.height as usize * 4);
        let (width, height) = match (&file_opt, &cover_opt) {
            (Some(file), _) => (file.width, file.height),
            (None, Some(cover)) => (cover.width, cover.height),
            (None, None) => return None,
        };

        let (scale, rot, pos) = (Vector3::from(pack.scale), Quaternion::new(pack.rot[3], pack.rot[0], pack.rot[1], pack.rot[2]), Vector3::from(pack.pos));
        let points: Vec<(Vector3<f32>, [f32; 2])> = vertices.chunks_exact(VERTEX_SIZE).map(|vertex| {
            let f = |i: usize| f32::from_le_bytes([vertex[i * 4], vertex[i * 4 + 1], vertex[i * 4 + 2], vertex[i * 4 + 3]]);
            (pos + rot * Vector3::new(f(0), f(1), f(2)).mul_element_wise(scale), [f(6), 1.0 - f(7)])
        }).collect();
        let center = points.iter().fold(Vector3::new(0.0, 0.0, 0.0), |sum, (point, _)| sum + point) / points.len().max(1) as f32;
        let radius = points.iter().map(|(point, _)| (point - center).magnitude()).fold(0.0, f32::max);
        let vertexes = if pack.prepass {
            indices.chunks_exact(2).filter_map(|i| points.get(u16::from_le_bytes([i[0], i[1]]) as usize)).map(|(point, uv)| ((*point).into(), *uv)).collect()
        } else {
            Vec::new()
        };

        let model = model_reg.create(VideoParam {
            vertex_data: vertices.to_vec(),
            index_data: indices.to_vec(),
            bounds: (center, radius),
            scale,
            rot,
            pos,
            width,
            height,
            fog: pack.fog.unwrap_or_default(),
            flags: [pack.fog.is_some() as u32 as f32, pack.height_fog as u32 as f32, 0.0, 0.0],
        });
        model.set_color([0.0; 4]);
        if !vertexes.is_empty() {
            fog_env.set_screen_view(model.get_view().clone());
        }

        let has_image = file_opt.is_none();
        if let (None, Some(cover)) = (&file_opt, &cover_opt) {
            model.set_image(&cover.rgba);
        }

        Some(Self {
            pack: pack.clone(),
            model,
            player_opt: file_opt.map(Player::new),
            has_image,
            vertexes,
        })
    }

    // light: state of the light of the pack; ts: time of the song.
    pub fn update(&mut self, ts: f32, light: &Rgba, eye: &Vector3<f32>, pack_fog: Option<&PackFog>, fog_env: Option<&FogEnv>) {
        if let Some(image) = self.player_opt.as_mut().and_then(|player| player.update(ts)) {
            self.model.set_image(&image);
            self.has_image = true;
        }

        let alpha = if self.has_image { screen_alpha(light[3], self.pack.alpha_mul, self.pack.square) } else { 0.0 };
        let intensity = self.pack.intensity;
        self.model.set_color([intensity, intensity, intensity, alpha]);

        if let Some(fog_env) = fog_env && !self.vertexes.is_empty() {
            let vertexes: Vec<FogScreenVertex> = if alpha > 0.0 {
                self.vertexes.iter().map(|(point, uv)| {
                    let visible = match (&self.pack.fog, pack_fog) {
                        (Some(fog), Some(pack_fog)) if self.pack.height_fog => height_fog_alpha(fog, pack_fog, &Vector3::from(*point), eye),
                        _ => 1.0,
                    };
                    FogScreenVertex { pos: [point[0], point[1], point[2], 1.0], uv_alpha: [uv[0], uv[1], alpha * visible * intensity, 0.0] }
                }).collect()
            } else {
                Vec::new()
            };
            fog_env.set_screen(&vertexes);
        }
    }
}

// Alpha of the material (Custom/CustomParticles).
fn screen_alpha(light_alpha: f32, alpha_mul: f32, square: bool) -> f32 {
    let a = (light_alpha * alpha_mul).max(0.0);
    if square { a * a.min(1.0) } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A video of gray images.
    fn video(count: usize) -> Vec<u8> {
        let images: Vec<Vec<u8>> = (0..count).map(|i| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(16, 8, image::Rgb([(i * 20) as u8; 3])).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
            out.into_inner()
        }).collect();
        let mut data = Vec::from(b"RVD1");
        for word in [16, 8, 16.0f32.to_bits(), count as u32] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        let mut offset = 0u32;
        data.extend_from_slice(&offset.to_le_bytes());
        for image in images.iter() {
            offset += image.len() as u32;
            data.extend_from_slice(&offset.to_le_bytes());
        }
        data.extend(images.into_iter().flatten());
        data
    }

    #[test]
    fn video_file() {
        let data = video(3);
        let file = VideoFile::parse(data.clone()).unwrap();
        assert_eq!((file.width, file.height, file.rate, file.images.len()), (16, 8, 16.0, 3));
        let image = file.decode(2).unwrap();
        assert!(image.len() == 16 * 8 * 4 && image[0].abs_diff(40) < 4 && image[3] == 255);

        assert!(VideoFile::parse(data[..data.len() - 1].to_vec()).is_none()); // Truncated
        assert!(VideoFile::parse(b"RVD1".to_vec()).is_none());
        assert!(VideoFile::parse(vec![0; 64]).is_none());
    }

    #[test]
    fn image_of_the_time() {
        assert_eq!([-1.0, 0.0, 0.06, 0.0626, 1.0, 100.0].map(|ts| image_at(ts, 16.0, 20)), [0, 0, 0, 1, 16, 19]);
    }

    #[test]
    fn plays_in_sync() {
        let mut player = Player::new(VideoFile::parse(video(8)).unwrap());
        let mut wait = |ts: f32| (0..500).find_map(|_| player.update(ts).or_else(|| {
            thread::sleep(std::time::Duration::from_millis(2));
            None
        }));
        assert!(wait(0.0).unwrap()[0] < 4);
        assert!(wait(0.07).unwrap()[0].abs_diff(20) < 4);
        // Jumps (practice mode) and the end.
        assert!(wait(5.0).unwrap()[0].abs_diff(140) < 4);
        assert!(wait(0.2).unwrap()[0].abs_diff(60) < 4);
        assert!(player.update(0.2).is_none()); // Unchanged
    }

    #[test]
    fn alpha_of_the_light() {
        assert_eq!(screen_alpha(0.5, 1.0, true), 0.25);
        assert_eq!(screen_alpha(2.0, 1.0, true), 2.0);
        assert_eq!(screen_alpha(0.5, 1.0, false), 0.5);
        assert_eq!(screen_alpha(-1.0, 1.0, true), 0.0);
    }
}
