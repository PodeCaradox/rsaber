// Characters of the BTS environment (Beat Saber: BTSCharacterSpawnEventEffect,
// BTSCharacterSpawnController, BTSCharacterSpawnAnimationController, BeatmapObjectsAvoidance),
// imported with tools/bs_env_import/bts_characters.py. Events of type 40 of the official levels let a
// character appear for 5.5 s: ribbons, a flying platform and a laser, then the character with one of
// its animations. The spawner floats in front of the player on a path given by the waypoints of the
// map.
//
// Everything follows from the time of the song, so there is no state besides the lights and the
// level failed. The skin matrices of the animations of the map are computed when it is loaded (see
// repo/character.rs); only one character is drawn at a time.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;

use cgmath::{InnerSpace, Matrix3, Quaternion, Vector3};
use serde::Deserialize;

use crate::animcurve::{self, Key};
use crate::environment::lightshow::Rgba;
use crate::render::model::{Character, CharacterData, CharacterParam, ModelRegistry, TexData, TexMeshLook, TexParticleDyn, create_tex_particle};

const VERTEX_SIZE: usize = 44; // VertexPosNormalExt
const MAX_JOINTS: usize = 256; // Per mesh, see CharacterData.
const TILT_AHEAD: f32 = 0.2; // [s] BeatmapObjectAvoidanceTiltEvaluator
const TILT_DT: f32 = 0.1; // [s]

// --- Pack ------------------------------------------------------------------------------------

type Curve = Vec<[f32; 5]>; // Cubic segments: start, c3, c2, c1, c0

#[derive(Clone, Deserialize)]
pub struct PackCharacters {
    pub event: i32,
    ahead: f32, // [s] _animationStartAheadTime
    duration: f32, // [s] Of the timeline
    appear_end: f32,
    disappear_start: f32,
    pub z_offset: f32,
    y_offset: f32,
    gravity: [f32; 2],
    // Animated nodes
    pub root: u32, // Moved along the path
    pub wrapper: u32, // Turned to the player
    pub platform: u32,
    pub character: u32,
    character_trs: PackTrs, // Relative to the character node
    character_on: [f32; 2],
    pub light: i32, // Color of the rim light
    pub platform_renderers: Vec<u32>,
    platform_on: Vec<[f32; 2]>,
    pub ribbon_renderers: Vec<u32>,
    ribbon_on: Vec<[f32; 2]>,
    ribbon_st: [f32; 4],
    ribbon_clips: Vec<PackTimelineClip>,
    pub laser: Vec<u32>, // Tubes
    pub floor: Vec<u32>, // Sprites
    clips: Vec<PackTimelineClip>,
    #[serde(default)]
    shards: Option<PackShards>,
    file: String,
}

impl PackCharacters {
    // Indexes into the other lists of the pack.
    pub fn is_valid(&self, nodes: usize, renderers: usize, tubes: usize, sprites: usize) -> bool {
        [self.root, self.wrapper, self.platform, self.character].iter().all(|node| (*node as usize) < nodes)
            && self.shards.as_ref().is_none_or(|shards| (shards.anim as usize) < nodes)
            && self.platform_renderers.iter().chain(self.ribbon_renderers.iter()).all(|renderer| (*renderer as usize) < renderers)
            && self.laser.iter().all(|tube| (*tube as usize) < tubes) && self.floor.iter().all(|sprite| (*sprite as usize) < sprites)
            && self.duration > 0.0 && self.gravity != [0.0, 0.0] && !self.file.contains(['/', '\\'])
    }

    pub fn shard_texture(&self) -> Option<&str> {
        self.shards.as_ref().map(|shards| shards.tex.as_str())
    }
}

#[derive(Clone, Deserialize)]
struct PackTrs {
    pos: [f32; 3],
    rot: [f32; 4],
    scale: [f32; 3],
}

#[derive(Clone, Deserialize)]
struct PackTimelineClip {
    start: f32,
    length: f32,
    curves: HashMap<String, Vec<Curve>>, // rsaber axes
}

// Burst of stretched billboards (Beat Saber: ShardParticles).
#[derive(Clone, Deserialize)]
struct PackShards {
    start: f32,
    count: u32,
    life: [f32; 2],
    speed: [f32; 2],
    size: [f32; 2],
    radius: f32,
    angle: f32, // [deg]
    length: f32,
    thickness: f32,
    random_dir: f32,
    speed_curve: Vec<[f32; 4]>,
    velocity_scale: f32,
    length_scale: f32,
    alpha: f32,
    light: i32,
    alpha_keys: Vec<[f32; 2]>,
    color_keys: Vec<[f32; 4]>,
    tint: [f32; 4],
    alpha_mul: f32,
    boost: [f32; 2],
    tex: String,
    pos: [f32; 3],
    rot: [f32; 4],
    anim: u32,
}

#[derive(Deserialize)]
struct FileIndex {
    meshes: Vec<FileMesh>,
    materials: Vec<FileMaterial>,
    textures: Vec<u64>, // Offsets
    texture_size: u32,
    prefabs: Vec<FilePrefab>,
    clips: Vec<FileClip>,
    clip_ids: Vec<(i32, usize)>,
}

#[derive(Deserialize)]
struct FileMesh {
    // Offset, count
    vertices: (u64, usize),
    indices: (u64, usize),
    parts: Vec<(u32, u32)>, // First index, count
    bind: (u64, usize),
}

#[derive(Clone, Deserialize)]
struct FileMaterial {
    diffuse: usize,
    occlusion: usize,
    occlusion_intensity: f32,
    color: [f32; 3],
    smoothness: f32,
    metallic: f32,
    specular: f32,
    ambient: [f32; 3],
    point: [f32; 3],
    point_color: [f32; 3],
    rim_bloom: f32,
    fog: [f32; 2],
}

#[derive(Deserialize)]
struct FilePrefab {
    id: i32,
    // Parent, hash of the path below the animator, local position, rotation, scale (Unity)
    nodes: Vec<(i32, u32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32)>,
    renderers: Vec<FileRenderer>,
}

#[derive(Deserialize)]
struct FileRenderer {
    mesh: usize,
    bones: Vec<usize>, // Nodes
    materials: Vec<[usize; 2]>, // Per part: default, alternative
}

#[derive(Deserialize)]
struct FileClip {
    rate: f32,
    length: f32,
    #[serde(rename = "loop")]
    looping: bool,
    // Hash of the path, position, rotation, scale: offset, frames
    tracks: Vec<(u32, Option<(u64, usize)>, Option<(u64, usize)>, Option<(u64, usize)>)>,
}

// --- Curves ----------------------------------------------------------------------------------

fn eval_curve(curve: &Curve, t: f32) -> f32 {
    let index = curve.partition_point(|segment| segment[0] <= t).max(1) - 1;
    let Some([start, c3, c2, c1, c0]) = curve.get(index) else {
        return 0.0;
    };
    let dt = (t - start).max(0.0);
    ((c3 * dt + c2) * dt + c1) * dt + c0
}

// Value of an animated property at the time of the timeline: the clips hold their first and last
// values outside of their time (extrapolation Hold).
fn eval_clips<const N: usize>(clips: &[PackTimelineClip], name: &str, t: f32) -> Option<[f32; N]> {
    let index = clips.partition_point(|clip| clip.start <= t).max(1) - 1;
    let clip = clips.get(index)?;
    let curves = clip.curves.get(name).filter(|curves| curves.len() == N)?;
    let local = (t - clip.start).clamp(0.0, clip.length);
    Some(std::array::from_fn(|i| eval_curve(&curves[i], local)))
}

fn in_windows(windows: &[[f32; 2]], t: f32) -> bool {
    windows.iter().any(|[start, end]| (*start..*end).contains(&t))
}

// --- Events ----------------------------------------------------------------------------------

// BTSCharacterSpawnEventValueParser: (id of the character, id of the animation, alternative material).
fn parse_value(value: i32) -> (i32, i32, bool) {
    (value & 0xff, (value >> 8) & 0xff, (value >> 16) & 1 != 0)
}

// Start times of the timeline with the event values: an event during a running animation is ignored.
fn spawn_times(events: &[(f32, i32)], ahead: f32, duration: f32) -> Vec<(f32, i32)> {
    let mut spawns: Vec<(f32, i32)> = Vec::new();
    for (ts, value) in events {
        let start = ts - ahead;
        if spawns.last().is_none_or(|(last, _)| start >= last + duration) {
            spawns.push((start, *value));
        }
    }
    spawns
}

// Time of the timeline when the level failed at fail (time since the start of the timeline):
// EndEarlyAnimation jumps to the end, after the start of the animation is done.
fn end_early(t: f32, fail: f32, appear_end: f32, disappear_start: f32) -> f32 {
    if t <= fail {
        t
    } else if fail < appear_end {
        if t < appear_end { t } else { disappear_start + (t - appear_end) }
    } else if fail < disappear_start {
        disappear_start + (t - fail)
    } else {
        t
    }
}

// --- Path ------------------------------------------------------------------------------------

// Smooth curve through points (x, y, time), Beat Saber: BezierSpline and BezierSplineEvaluator. The
// time is a coordinate of the curve like the others.
struct Spline {
    segments: Box<[[[f32; 3]; 4]]>,
}

// Control points of a natural cubic spline through the values (first and second one per segment).
fn control_points(k: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let n = k.len() - 1;
    let mut diagonal = vec![0.0; n];
    let mut p1 = vec![0.0; n];

    // Tridiagonal system: (lower, diagonal, upper, right side) per row.
    let row = |i: usize| -> (f32, f32, f32, f32) {
        if i == n - 1 {
            // Also with a single segment (it overwrites the first row).
            (2.0, 7.0, 0.0, 8.0 * k[n - 1] + k[n])
        } else if i == 0 {
            (0.0, 2.0, 1.0, k[0] + 2.0 * k[1])
        } else {
            (1.0, 4.0, 1.0, 4.0 * k[i] + 2.0 * k[i + 1])
        }
    };
    let mut right = vec![0.0; n];
    for i in 0..n {
        let (lower, d, _, r) = row(i);
        let m = if i > 0 { lower / diagonal[i - 1] } else { 0.0 };
        diagonal[i] = if i > 0 { d - m * row(i - 1).2 } else { d };
        right[i] = if i > 0 { r - m * right[i - 1] } else { r };
    }
    p1[n - 1] = right[n - 1] / diagonal[n - 1];
    for i in (0..n - 1).rev() {
        p1[i] = (right[i] - row(i).2 * p1[i + 1]) / diagonal[i];
    }

    let p2 = (0..n).map(|i| if i == n - 1 { 0.5 * (k[n] + p1[n - 1]) } else { 2.0 * k[i + 1] - p1[i + 1] }).collect();
    (p1, p2)
}

impl Spline {
    // None without a path (at least 2 points).
    fn new(points: &[[f32; 3]]) -> Option<Self> {
        let count = points.len();
        if count < 2 {
            return None;
        }

        // AddArtificialStartAndFinishPoint: the first and last point stand still.
        let (first, second, last, before) = (points[0], points[1], points[count - 1], points[count - 2]);
        let mut all = vec![[first[0], first[1], first[2] - (second[2] - first[2])]];
        all.extend_from_slice(points);
        all.push([last[0], last[1], last[2] + last[2] - before[2]]);

        let axes: [(Vec<f32>, Vec<f32>); 3] = std::array::from_fn(|axis| control_points(&all.iter().map(|point| point[axis]).collect::<Vec<f32>>()));
        let segments = (0..all.len() - 1).map(|i| [all[i], std::array::from_fn(|axis| axes[axis].0[i]), std::array::from_fn(|axis| axes[axis].1[i]), all[i + 1]]).collect();

        Some(Self {
            segments,
        })
    }

    // Position (x, y) at the time.
    fn eval(&self, time: f32) -> [f32; 2] {
        let count = self.segments.len();
        let index = self.segments.partition_point(|segment| segment[3][2] <= time).min(count - 1);
        let segment = &self.segments[index];
        let point = |t: f32, axis: usize| {
            let u = 1.0 - t;
            u * u * u * segment[0][axis] + 3.0 * u * u * t * segment[1][axis] + 3.0 * u * t * t * segment[2][axis] + t * t * t * segment[3][axis]
        };

        let t = if index == 0 && time < segment[0][2] {
            0.0
        } else if index == count - 1 {
            1.0
        } else {
            // The time grows along the segment.
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..24 {
                let mid = 0.5 * (low + high);
                if point(mid, 2) < time { low = mid } else { high = mid }
            }
            0.5 * (low + high)
        };

        [point(t, 0), point(t, 1)]
    }

    // BeatmapObjectAvoidanceTiltEvaluator.GetTiltAngle [rad]: it leans into the movement, positive
    // to the right.
    fn tilt(&self, time: f32, gravity: &[f32; 2]) -> f32 {
        let x = |t: f32| self.eval(t)[0];
        let t = time + TILT_AHEAD;
        let (before, now, after) = (x(t - TILT_DT), x(t), x(t + TILT_DT));
        let acceleration = ((after - now) / TILT_DT - (now - before) / TILT_DT) / TILT_DT;
        // Angle from the gravity to the gravity with the acceleration.
        let to = [gravity[0] + acceleration, gravity[1]];
        (gravity[0] * to[1] - gravity[1] * to[0]).atan2(gravity[0] * to[0] + gravity[1] * to[1])
    }
}

// Path of the map: points (x [m], y [m], time [s]) of the waypoints at the distance z_offset of the
// notes, center_z: z where the notes arrive, njs [m/s] at the start of the song.
pub struct CharacterPath {
    pub points: Vec<[f32; 3]>,
    pub center_z: f32,
    pub njs: f32,
    pub layer_height: f32,
}

// --- Skins -----------------------------------------------------------------------------------

type Mat = [[f32; 4]; 3]; // 3x4, rows

fn mat_trs(pos: &[f32; 3], rot: &[f32; 4], scale: &[f32; 3]) -> Mat {
    let [x, y, z, w] = *rot;
    [
        [(1.0 - 2.0 * (y * y + z * z)) * scale[0], 2.0 * (x * y - z * w) * scale[1], 2.0 * (x * z + y * w) * scale[2], pos[0]],
        [2.0 * (x * y + z * w) * scale[0], (1.0 - 2.0 * (x * x + z * z)) * scale[1], 2.0 * (y * z - x * w) * scale[2], pos[1]],
        [2.0 * (x * z - y * w) * scale[0], 2.0 * (y * z + x * w) * scale[1], (1.0 - 2.0 * (x * x + y * y)) * scale[2], pos[2]],
    ]
}

fn mat_mul(a: &Mat, b: &Mat) -> Mat {
    std::array::from_fn(|r| std::array::from_fn(|c| a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c] + if c == 3 { a[r][3] } else { 0.0 }))
}

// Matrix between Unity's space and rsaber's (y and z swapped) for both sides.
fn mat_to_game(m: &Mat) -> Mat {
    const S: [usize; 4] = [0, 2, 1, 3];
    std::array::from_fn(|r| std::array::from_fn(|c| m[S[r]][S[c]]))
}

struct Reader {
    file: File,
}

impl Reader {
    fn bytes(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, String> {
        let mut data = vec![0; len];
        self.file.seek(SeekFrom::Start(offset)).and_then(|_| self.file.read_exact(&mut data)).map_err(|e| format!("Unable to read characters: {}", e))?;
        Ok(data)
    }

    fn floats(&mut self, offset: u64, len: usize) -> Result<Vec<f32>, String> {
        Ok(self.bytes(offset, len * 4)?.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
    }
}

// Part of a character: a submesh with its materials.
struct Draw {
    part: u16,
    first_joint: u32, // Of the mesh in the joints of a frame
    materials: [usize; 2],
}

// A character with one of its animations.
struct Combo {
    first_joint: u32, // Of the first frame in the skins
    joints: u32, // Per frame
    frames: u32,
    rate: f32,
    length: f32,
    looping: bool,
    bounds: (Vector3<f32>, f32),
    draws: Vec<Draw>,
}

impl Combo {
    // First joints of the frames around the time, weight of the second one.
    fn frame(&self, t: f32) -> (u32, u32, f32) {
        let t = if self.looping && self.length > 0.0 { t.rem_euclid(self.length) } else { t.clamp(0.0, self.length) };
        let f = (t * self.rate).max(0.0);
        let i = (f as u32).min(self.frames - 1);
        let j = (i + 1).min(self.frames - 1);
        (self.first_joint + i * self.joints, self.first_joint + j * self.joints, (f - i as f32).clamp(0.0, 1.0))
    }
}

struct Loaded {
    data: CharacterData,
    materials: Vec<FileMaterial>, // The textures are layers of data.
    combos: HashMap<(i32, i32), Combo>, // By the ids of the character and the animation
}

// Loads only what the wanted characters and animations need.
fn load(dir: &Path, file: &str, wanted: &[(i32, i32)]) -> Result<Loaded, String> {
    let error = |what: &str| format!("Characters are invalid: {}", what);
    let json = std::fs::read_to_string(dir.join(file)).map_err(|e| format!("Unable to read characters: {}", e))?;
    let index: FileIndex = serde_json::from_str(&json).map_err(|e| format!("Invalid characters: {}", e))?;
    let bin = Path::new(file).with_extension("bin");
    let mut reader = Reader { file: File::open(dir.join(bin)).map_err(|e| format!("Unable to read characters: {}", e))? };

    let texture_mips = index.texture_size.checked_ilog2().ok_or_else(|| error("texture size"))? + 1;
    let texture_len: usize = (0..texture_mips).map(|mip| ((index.texture_size >> mip).max(1).div_ceil(4) as usize).pow(2) * 16).sum();
    let mut data = CharacterData {
        texture_size: index.texture_size,
        texture_mips,
        ..Default::default()
    };
    let mut layers: HashMap<usize, usize> = HashMap::new(); // Texture -> layer
    let mut materials: Vec<FileMaterial> = Vec::new();
    let mut material_index: HashMap<usize, usize> = HashMap::new();
    let mut mesh_parts: HashMap<usize, (u16, Vec<f32>)> = HashMap::new(); // Mesh -> (first part, bind poses)
    let mut combos = HashMap::new();

    for &(prefab_id, clip_id) in wanted {
        let Some(prefab) = index.prefabs.iter().find(|prefab| prefab.id == prefab_id) else {
            continue;
        };
        let Some(clip) = index.clip_ids.iter().find(|(id, _)| *id == clip_id).and_then(|(_, clip)| index.clips.get(*clip)) else {
            continue;
        };
        if combos.contains_key(&(prefab_id, clip_id)) || !(clip.rate > 0.0) || !(clip.length >= 0.0) {
            continue;
        }

        // Meshes and materials.

        let mut draws = Vec::new();
        let mut joints: Vec<(usize, Mat)> = Vec::new(); // Node, bind pose
        for renderer in prefab.renderers.iter() {
            let mesh = index.meshes.get(renderer.mesh).ok_or_else(|| error("mesh"))?;
            if !mesh_parts.contains_key(&renderer.mesh) {
                let base_vertex = (data.vertex_data.len() / VERTEX_SIZE) as i32;
                let base_index = (data.index_data.len() / 2) as u32;
                let first_part = data.parts.len() as u16;
                let vertices = reader.bytes(mesh.vertices.0, mesh.vertices.1 * VERTEX_SIZE)?;
                let indices = reader.bytes(mesh.indices.0, mesh.indices.1 * 2)?;
                // Invalid data must not reach the GPU.
                if indices.chunks_exact(2).any(|i| u16::from_le_bytes([i[0], i[1]]) as usize >= mesh.vertices.1) || mesh.bind.1 > MAX_JOINTS
                    || mesh.parts.iter().any(|(first, count)| *first as usize + *count as usize > mesh.indices.1) {
                    return Err(error("mesh"));
                }
                data.vertex_data.extend_from_slice(&vertices);
                data.index_data.extend_from_slice(&indices);
                if mesh.indices.1 % 2 != 0 {
                    data.index_data.extend_from_slice(&[0, 0]); // Multiple of 4 bytes
                }
                data.parts.extend(mesh.parts.iter().map(|(first, count)| (base_index + first, *count, base_vertex)));
                mesh_parts.insert(renderer.mesh, (first_part, reader.floats(mesh.bind.0, mesh.bind.1 * 12)?));
            }
            let (first_part, bind) = &mesh_parts[&renderer.mesh];
            if renderer.bones.len() * 12 != bind.len() || renderer.bones.iter().any(|bone| *bone >= prefab.nodes.len()) || renderer.materials.len() > mesh.parts.len() {
                return Err(error("bones"));
            }

            for (part, mats) in renderer.materials.iter().enumerate() {
                let mut own = [0; 2];
                for (own, mat) in own.iter_mut().zip(mats.iter()) {
                    if !material_index.contains_key(mat) {
                        let mut material = index.materials.get(*mat).ok_or_else(|| error("material"))?.clone();
                        for texture in [&mut material.diffuse, &mut material.occlusion] {
                            if !layers.contains_key(texture) {
                                let offset = *index.textures.get(*texture).ok_or_else(|| error("texture"))?;
                                data.texture_data.extend_from_slice(&reader.bytes(offset, texture_len)?);
                                layers.insert(*texture, layers.len());
                            }
                            *texture = layers[texture];
                        }
                        material_index.insert(*mat, materials.len());
                        materials.push(material);
                    }
                    *own = material_index[mat];
                }
                draws.push(Draw { part: first_part + part as u16, first_joint: joints.len() as u32, materials: own });
            }
            joints.extend(renderer.bones.iter().zip(bind.chunks_exact(12)).map(|(bone, m)| (*bone, std::array::from_fn(|r| std::array::from_fn(|c| m[r * 4 + c])))));
        }

        // Skin matrices.

        let mut tracks = HashMap::new();
        for (hash, pos, rot, scale) in clip.tracks.iter() {
            let mut read = |track: &Option<(u64, usize)>, width: usize| track.filter(|(_, frames)| *frames > 0).map(|(offset, frames)| reader.floats(offset, frames * width)).transpose();
            tracks.insert(*hash, (read(pos, 3)?, read(rot, 4)?, read(scale, 3)?));
        }
        let node_tracks: Vec<_> = prefab.nodes.iter().map(|node| (node.1 != 0).then(|| tracks.get(&node.1)).flatten()).collect();
        fn sample<const N: usize>(track: Option<&Vec<f32>>, frame: usize, default: [f32; N]) -> [f32; N] {
            track.map_or(default, |values| {
                let first = frame.min(values.len() / N - 1) * N;
                std::array::from_fn(|i| values[first + i])
            })
        }

        let frames = (clip.length * clip.rate).round() as usize + 1;
        let first_joint = (data.skins.len() / 3) as u32;
        let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut world: Vec<Mat> = Vec::with_capacity(prefab.nodes.len());
        for frame in 0..frames {
            world.clear();
            for (node, track) in prefab.nodes.iter().zip(node_tracks.iter()) {
                let pos = sample(track.and_then(|track| track.0.as_ref()), frame, [node.2, node.3, node.4]);
                let rot = sample(track.and_then(|track| track.1.as_ref()), frame, [node.5, node.6, node.7, node.8]);
                let scale = sample(track.and_then(|track| track.2.as_ref()), frame, [node.9, node.10, node.11]);
                let local = mat_trs(&pos, &rot, &scale);
                let mat = usize::try_from(node.0).ok().and_then(|parent| world.get(parent)).map_or(local, |parent| mat_mul(parent, &local));
                world.push(mat);
            }
            for (node, bind) in joints.iter() {
                let bone = &world[*node];
                for axis in 0..3 {
                    min[axis] = min[axis].min(bone[axis][3]);
                    max[axis] = max[axis].max(bone[axis][3]);
                }
                data.skins.extend_from_slice(&mat_to_game(&mat_mul(bone, bind)));
            }
        }

        if joints.is_empty() {
            continue;
        }
        let center = Vector3::new(min[0] + max[0], min[2] + max[2], min[1] + max[1]) * 0.5;
        let extent = Vector3::new(max[0] - min[0], max[2] - min[2], max[1] - min[1]) * 0.5;
        combos.insert((prefab_id, clip_id), Combo {
            first_joint,
            joints: joints.len() as u32,
            frames: frames as u32,
            rate: clip.rate,
            length: clip.length,
            looping: clip.looping,
            bounds: (center, extent.magnitude() + 1.0), // The meshes reach farther than their bones.
            draws,
        });
    }

    data.texture_layers = layers.len() as u32;
    Ok(Loaded { data, materials, combos })
}

// --- Shards ----------------------------------------------------------------------------------

struct Shard {
    pos: Vector3<f32>,
    dir: Vector3<f32>,
    speed: f32,
    life: f32,
    size: f32,
}

struct Shards {
    pack: PackShards,
    speed_curve: Box<[Key]>,
    particles: Vec<(Rc<dyn TexParticleDyn>, Shard)>,
}

// Particles of a burst in a cone volume (Unity: shape ConeVolume, axis z) in the space of the system,
// in rsaber axes.
fn emit_shards(pack: &PackShards, random: &mut dyn FnMut() -> f32) -> Vec<Shard> {
    (0..pack.count).map(|_| {
        let mut range = |[min, max]: [f32; 2]| min + (max - min) * random();
        let angle = range([0.0, TAU]);
        // thickness 0: at the edge.
        let r = 1.0 - pack.thickness * (1.0 - range([0.0, 1.0]).sqrt());
        let (sin, cos) = (pack.angle.to_radians() * r).sin_cos();
        let around = [angle.cos(), angle.sin()];
        let dir = Vector3::new(around[0] * sin, cos, around[1] * sin); // Unity (x, y, z) -> (x, z, y)
        let along = range([0.0, pack.length]);
        let pos = Vector3::new(around[0] * pack.radius * r, 0.0, around[1] * pack.radius * r) + dir * along;
        // ShapeModule.randomDirectionAmount
        let z = range([-1.0, 1.0]);
        let a = range([0.0, TAU]);
        let flat = (1.0 - z * z).max(0.0).sqrt();
        let dir = (dir * (1.0 - pack.random_dir) + Vector3::new(flat * a.cos(), flat * a.sin(), z) * pack.random_dir).normalize();
        Shard { pos, dir, speed: range(pack.speed), life: range(pack.life).max(0.01), size: range(pack.size) }
    }).collect()
}

// Integral of the speed over the life up to the part x (0..1) of it.
fn travelled(speed_curve: &[Key], x: f32) -> f32 {
    const STEPS: usize = 8;
    let dx = x / STEPS as f32;
    (0..STEPS).map(|i| animcurve::eval(speed_curve, (i as f32 + 0.5) * dx) * dx).sum()
}

fn eval_keys(keys: &[[f32; 2]], t: f32) -> f32 {
    let Some(i) = keys.iter().rposition(|key| key[0] <= t) else {
        return keys.first().map_or(1.0, |key| key[1]);
    };
    keys.get(i + 1).map_or(keys[i][1], |next| keys[i][1] + (next[1] - keys[i][1]) * (t - keys[i][0]) / (next[0] - keys[i][0]).max(1.0e-6))
}

// --- Characters ------------------------------------------------------------------------------

struct Spawn {
    start: f32,
    combo: Option<(i32, i32)>, // None: unknown character or animation, only the effects
    alternative: bool,
}

// What the environment shows of the spawner.
pub struct SpawnerView {
    pub root: (Vector3<f32>, Quaternion<f32>),
    pub wrapper: Quaternion<f32>,
    pub platform_scale: Vector3<f32>,
    pub character_scale: Vector3<f32>,
    pub platform: bool,
    pub ribbon_st: Option<[f32; 4]>, // None: hidden
    pub ribbon_color: [f32; 4],
    pub laser: Rgba,
    pub floor: Rgba,
}

pub struct Characters {
    pub pack: PackCharacters,
    spline: Spline,
    path: CharacterPath,
    spawns: Vec<Spawn>,
    loaded: Loaded,
    models: Vec<Rc<Character>>, // [part]
    shards_opt: Option<Shards>,
    fail_ts_opt: Option<f32>,
    pub hidden: bool, // In the pause
    pub jump_offset_y: f32,
    rgb: [f32; 3], // Color of the light, also while it is off
    floor_rgb: [f32; 3],
    // InstancedMaterialLightWithId with _setColorOnly keeps the alpha of the first color it gets, when
    // its object is activated first.
    rim_alpha_opt: Option<f32>,
    ribbon_alpha_opt: Option<f32>,
    floor_opt: Option<[f32; 3]>, // SpriteLightWithId with _setOnlyOnce
}

impl Characters {
    // events: (ts, type, value) of an official level (Beat Saber does nothing in custom levels), rgb:
    // color of the lights before they were on.
    pub fn new(model_reg: &mut ModelRegistry, pack: &PackCharacters, dir: &Path, shard_texture_opt: Option<&TexData>, shard_slot: usize, events: &[(f32, i32, i32)], path: CharacterPath, rgb: [f32; 3]) -> Option<Self> {
        let events: Vec<(f32, i32)> = events.iter().filter(|(_, event, _)| *event == pack.event).map(|(ts, _, value)| (*ts, *value)).collect();
        if events.is_empty() {
            return None;
        }
        // Without waypoints the spawner isn't moved in front of the player (BeatmapObjectsAvoidance
        // stays disabled), there are none of these levels.
        let spline = Spline::new(&path.points)?;

        let output_device = model_reg.get_output_device();
        if !output_device.supports_bc() {
            eprintln!("Characters are not available: the GPU doesn't support BC7 textures");
            return None;
        }

        let spawns = spawn_times(&events, pack.ahead, pack.duration);
        let wanted: Vec<(i32, i32)> = spawns.iter().map(|(_, value)| parse_value(*value)).map(|(prefab, clip, _)| (prefab, clip)).collect();
        let mut loaded = match load(dir, &pack.file, &wanted) {
            Ok(loaded) => loaded,
            Err(e) => {
                eprintln!("{}", e);
                return None;
            },
        };
        let spawns = spawns.iter().map(|(start, value)| {
            let (prefab, clip, alternative) = parse_value(*value);
            Spawn { start: *start, combo: Some((prefab, clip)).filter(|key| loaded.combos.contains_key(key)), alternative }
        }).collect();

        let mut models = Vec::new();
        if !loaded.data.parts.is_empty() {
            let data = Rc::new(std::mem::take(&mut loaded.data));
            models = (0..data.parts.len()).map(|part| {
                let model = model_reg.create(CharacterParam::new(Rc::clone(&data), part as u16));
                model.set_visible(false);
                model
            }).collect();
        }

        let shards_opt = pack.shards.as_ref().zip(shard_texture_opt).map(|(shards, texture)| {
            let mut state = 0x1412_u32; // Any fixed sequence (Beat Saber: a fixed seed of Unity's generator)
            let mut random = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 8) as f32 / (1 << 24) as f32
            };
            let particles = emit_shards(shards, &mut random).into_iter().filter_map(|shard| Some((create_tex_particle(model_reg, shard_slot, texture)?, shard))).collect();
            Shards {
                speed_curve: shards.speed_curve.iter().map(|key| Key::new(key[0], key[1], key[2], key[3])).collect(),
                pack: shards.clone(),
                particles,
            }
        });

        Some(Self {
            pack: pack.clone(),
            spline,
            path,
            spawns,
            loaded,
            models,
            shards_opt,
            fail_ts_opt: None,
            hidden: false,
            jump_offset_y: 0.0,
            rgb,
            floor_rgb: rgb,
            rim_alpha_opt: None,
            ribbon_alpha_opt: None,
            floor_opt: None,
        })
    }

    pub fn fail_stop(&mut self, ts: f32) {
        self.fail_ts_opt = Some(ts);
    }

    // Running spawn: its index, the time since its start, the time of the timeline.
    fn active(&self, ts: f32) -> Option<(usize, f32, f32)> {
        // No characters after the level failed.
        let count = self.spawns.partition_point(|spawn| spawn.start <= self.fail_ts_opt.map_or(ts, |fail_ts| fail_ts.min(ts)));
        let index = count.checked_sub(1)?;
        let elapsed = ts - self.spawns[index].start;
        let t = self.fail_ts_opt.map_or(elapsed, |fail_ts| end_early(elapsed, fail_ts - self.spawns[index].start, self.pack.appear_end, self.pack.disappear_start));
        (t < self.pack.duration).then_some((index, elapsed, t))
    }

    // Position of the spawner and its tilt (BeatmapObjectsAvoidance.Update).
    fn pose(&self, ts: f32) -> (Vector3<f32>, Quaternion<f32>) {
        let [x, y] = self.spline.eval(ts + self.pack.z_offset / self.path.njs.max(0.01));
        let pos = Vector3::new(x, self.path.center_z + self.pack.z_offset, y + self.pack.y_offset - 0.5 * self.path.layer_height + self.jump_offset_y);
        // Unity: rotation around z by the negative angle; in rsaber's axes around y.
        let half = 0.5 * self.spline.tilt(ts, &self.pack.gravity);
        (pos, Quaternion::new(half.cos(), 0.0, half.sin(), 0.0))
    }

    // States of the lights (the light of the pack, light 5 of the glow on the floor), None: nothing is
    // shown. The characters are drawn with draw().
    pub fn update(&mut self, ts: f32, eye: &Vector3<f32>, light: Rgba, floor_light: Rgba) -> Option<SpawnerView> {
        if light[3] > 0.0 {
            self.rgb = [light[0], light[1], light[2]];
        }
        if floor_light[3] > 0.0 {
            self.floor_rgb = [floor_light[0], floor_light[1], floor_light[2]];
        }

        let (_, _, t) = self.active(ts).filter(|_| !self.hidden)?;
        let ribbon_alpha = *self.ribbon_alpha_opt.get_or_insert(light[3]);
        let floor_rgb = *self.floor_opt.get_or_insert(self.floor_rgb);
        if in_windows(&[self.pack.character_on], t) {
            self.rim_alpha_opt.get_or_insert(light[3]);
        }

        let root = self.pose(ts);
        // Transform.LookAt: turned around the axis of the tilted spawner to the head.
        let head = root.1.conjugate() * (eye - root.0);
        let half = 0.5 * head.x.atan2(head.y);
        let wrapper = Quaternion::new(half.cos(), 0.0, 0.0, -half.sin());

        let clips = &self.pack.clips;
        let scale = |name: &str| eval_clips::<3>(clips, name, t).map_or(Vector3::new(1.0, 1.0, 1.0), Vector3::from);
        let value = |name: &str, default: f32| eval_clips::<1>(clips, name, t).map_or(default, |[value]| value);
        let alpha = |name: &str, active: &str| if value(active, 1.0) > 0.5 { value(name, 0.0).max(0.0) } else { 0.0 };
        let ribbon_st = in_windows(&self.pack.ribbon_on, t).then(|| {
            let mut st = self.pack.ribbon_st;
            st[2] = eval_clips::<1>(&self.pack.ribbon_clips, "ribbon_offset", t).map_or(st[2], |[offset]| offset);
            st
        });
        let rgb = self.rgb;

        Some(SpawnerView {
            root,
            wrapper,
            platform_scale: scale("platform_scale"),
            character_scale: scale("character_scale"),
            platform: in_windows(&self.pack.platform_on, t),
            ribbon_st,
            ribbon_color: [rgb[0], rgb[1], rgb[2], ribbon_alpha],
            laser: [rgb[0], rgb[1], rgb[2], alpha("laser_alpha", "laser_active")],
            floor: [floor_rgb[0], floor_rgb[1], floor_rgb[2], alpha("floor_alpha", "floor_active")],
        })
    }

    // transform: world transform of a node of the pack (scale, rotation, position relative to it).
    pub fn draw(&self, ts: f32, eye: &Vector3<f32>, transform: &dyn Fn(u32, &Vector3<f32>, &Quaternion<f32>, &Vector3<f32>) -> (Vector3<f32>, Quaternion<f32>, Vector3<f32>)) {
        let active_opt = self.active(ts).filter(|_| !self.hidden);

        // Character.

        let mut visible = vec![false; self.models.len()];
        if let Some((index, elapsed, t)) = active_opt && in_windows(&[self.pack.character_on], t)
            && let Some(combo) = self.spawns[index].combo.and_then(|key| self.loaded.combos.get(&key)) {
            let trs = &self.pack.character_trs;
            let (scale, rot, pos) = transform(self.pack.character, &Vector3::from(trs.scale), &Quaternion::new(trs.rot[3], trs.rot[0], trs.rot[1], trs.rot[2]), &Vector3::from(trs.pos));
            if scale.x > 0.0001 {
                // The animator starts when the character is activated.
                let (a, b, weight) = combo.frame(elapsed - self.pack.character_on[0]);
                let value = |name: &str| eval_clips::<1>(&self.pack.clips, name, t).map_or(0.0, |[value]| value);
                let (edge, intensity) = (value("rim_edge"), value("rim_intensity"));
                let rim = [self.rgb[0], self.rgb[1], self.rgb[2], self.rim_alpha_opt.unwrap_or(0.0)];
                for draw in combo.draws.iter() {
                    let m = &self.loaded.materials[draw.materials[self.spawns[index].alternative as usize]];
                    let look: TexMeshLook = [
                        [(a + draw.first_joint) as f32, (b + draw.first_joint) as f32, weight, 0.0], // Exact: less than 2^24
                        [m.diffuse as f32, m.occlusion as f32, m.occlusion_intensity, m.smoothness],
                        [m.metallic, m.specular, edge, intensity],
                        rim,
                        [m.point_color[0], m.point_color[1], m.point_color[2], m.rim_bloom],
                        [m.point[0], m.point[1], m.point[2], m.fog[0]],
                        [m.color[0], m.color[1], m.color[2], m.fog[1]],
                        [m.ambient[0], m.ambient[1], m.ambient[2], 0.0],
                    ];
                    self.models[draw.part as usize].set(&look, scale.x, &rot, &pos, &combo.bounds);
                    visible[draw.part as usize] = true;
                }
            }
        }
        for (model, visible) in self.models.iter().zip(visible) {
            model.set_visible(visible);
        }

        // Shards.

        if let Some(shards) = &self.shards_opt {
            let p = &shards.pack;
            let age_opt = active_opt.map(|(_, _, t)| t - p.start).filter(|age| *age >= 0.0);
            let (_, rot, pos) = transform(p.anim, &Vector3::new(1.0, 1.0, 1.0), &Quaternion::new(p.rot[3], p.rot[0], p.rot[1], p.rot[2]), &Vector3::from(p.pos));
            for (model, shard) in shards.particles.iter() {
                let Some(age) = age_opt.filter(|age| *age < shard.life) else {
                    model.set_visible(false);
                    continue;
                };
                let x = age / shard.life;
                let head = pos + rot * (shard.pos + shard.dir * (shard.speed * shard.life * travelled(&shards.speed_curve, x)));
                let dir = rot * shard.dir;
                let speed = shard.speed * animcurve::eval(&shards.speed_curve, x);
                let length = shard.size * p.length_scale + speed * p.velocity_scale;
                let center = head - dir * (0.5 * length);
                let side = dir.cross(center - eye);
                if side.magnitude2() < 1.0e-12 {
                    model.set_visible(false);
                    continue;
                }
                let side = side.normalize();
                let quad_rot = Quaternion::from(Matrix3::from_cols(side, dir.cross(side), dir));
                let mut color = [self.rgb[0] * p.tint[0], self.rgb[1] * p.tint[1], self.rgb[2] * p.tint[2], p.alpha * eval_keys(&p.alpha_keys, x) * p.tint[3] * p.alpha_mul];
                for (axis, c) in color.iter_mut().take(3).enumerate() {
                    *c *= eval_keys(&p.color_keys.iter().map(|key| [key[0], key[axis + 1]]).collect::<Vec<_>>(), x);
                }
                model.set(color, p.boost, [1.0, 1.0, 0.0, 0.0], [shard.size, length], &quad_rot, &center);
                model.set_visible(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn event_values() {
        assert_eq!(parse_value(0), (0, 0, false));
        assert_eq!(parse_value(20 | 14 << 8 | 1 << 16), (20, 14, true));
        assert_eq!(parse_value(6 | 41 << 8), (6, 41, false));
    }

    #[test]
    fn events_during_an_animation_are_ignored() {
        let spawns = spawn_times(&[(10.0, 1), (12.0, 2), (15.4, 3), (15.5, 4), (40.0, 5)], 0.5, 5.5);
        assert_eq!(spawns, vec![(9.5, 1), (15.0, 4), (39.5, 5)]);
    }

    #[test]
    fn level_failed() {
        // While it appears: it finishes, then it disappears.
        assert_eq!(end_early(1.0, 0.5, 1.25, 4.0), 1.0);
        assert!(close(end_early(1.5, 0.5, 1.25, 4.0), 4.25, 1e-6));
        // Afterwards: at once.
        assert_eq!(end_early(1.9, 2.0, 1.25, 4.0), 1.9);
        assert!(close(end_early(2.5, 2.0, 1.25, 4.0), 4.5, 1e-6));
        // Already disappearing.
        assert_eq!(end_early(5.0, 4.5, 1.25, 4.0), 5.0);
    }

    #[test]
    fn curves_hold_outside_of_the_clips() {
        let clip = |start: f32, from: f32, to: f32| PackTimelineClip { start, length: 1.0, curves: HashMap::from([("x".to_string(), vec![vec![[-1.0e9, 0.0, 0.0, 0.0, from], [0.0, 0.0, 0.0, to - from, from], [1.0, 0.0, 0.0, 0.0, to]]])]) };
        let clips = [clip(0.0, 0.0, 2.0), clip(4.0, 2.0, 1.0)];
        for (t, value) in [(-1.0, 0.0), (0.5, 1.0), (1.0, 2.0), (3.0, 2.0), (4.5, 1.5), (9.0, 1.0)] {
            assert!(close(eval_clips::<1>(&clips, "x", t).unwrap()[0], value, 1e-5), "{}", t);
        }
        assert!(eval_clips::<1>(&clips, "y", 0.0).is_none());
        assert!(eval_clips::<3>(&clips, "x", 0.0).is_none());
    }

    #[test]
    fn spline_goes_through_the_waypoints() {
        let points = [[0.0, 1.0, 1.0], [1.0, 1.5, 2.0], [-1.0, 1.0, 4.0], [0.5, 1.2, 4.5]];
        let spline = Spline::new(&points).unwrap();
        for [x, y, time] in points {
            let p = spline.eval(time);
            assert!(close(p[0], x, 1e-3) && close(p[1], y, 1e-3), "{}: {:?}", time, p);
        }
        // It stands still before the artificial first and from the last point on.
        assert!(close(spline.eval(-5.0)[0], 0.0, 1e-3) && close(spline.eval(100.0)[0], 0.5, 1e-3));
        // Smooth: no jump of the slope at a waypoint.
        let slope = |t: f32| (spline.eval(t + 0.01)[0] - spline.eval(t - 0.01)[0]) / 0.02;
        assert!(close(slope(1.98), slope(2.02), 0.2));

        assert!(Spline::new(&points[..1]).is_none());
        // Evenly spaced points on a line stay a line.
        let line = Spline::new(&[[0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [2.0, 0.0, 2.0], [3.0, 0.0, 3.0], [4.0, 0.0, 4.0]]).unwrap();
        assert!(close(line.eval(2.5)[0], 2.5, 0.05));
    }

    #[test]
    fn tilts_into_the_movement() {
        let spline = Spline::new(&[[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [2.0, 1.0, 2.0], [2.0, 1.0, 3.0]]).unwrap();
        // Accelerated to the right after 1 s, slowed down before 2 s.
        assert!(spline.tilt(0.95, &[0.0, -9.81]) > 0.05);
        assert!(spline.tilt(1.7, &[0.0, -9.81]) < -0.05);
        assert!(spline.tilt(50.0, &[0.0, -9.81]).abs() < 1e-4);
    }

    #[test]
    fn matrices() {
        // 90 degrees around Unity's y axis, then moved.
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let m = mat_trs(&[1.0, 2.0, 3.0], &[0.0, h, 0.0, h], &[2.0, 1.0, 1.0]);
        let apply = |m: &Mat, v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3]) };
        let p = apply(&m, [1.0, 0.0, 0.0]);
        assert!(close(p[0], 1.0, 1e-6) && close(p[1], 2.0, 1e-6) && close(p[2], 1.0, 1e-6));

        let both = mat_mul(&m, &mat_trs(&[0.0, 0.0, 1.0], &[0.0, 0.0, 0.0, 1.0], &[1.0, 1.0, 1.0]));
        let (a, b) = (apply(&both, [1.0, 0.0, 0.0]), apply(&m, [1.0, 0.0, 1.0]));
        assert!(a.iter().zip(b).all(|(a, b)| close(*a, b, 1e-6)));

        // The same movement in rsaber's axes.
        let (g, u) = (apply(&mat_to_game(&m), [0.3, 0.7, -0.2]), apply(&m, [0.3, -0.2, 0.7]));
        assert!(close(g[0], u[0], 1e-6) && close(g[1], u[2], 1e-6) && close(g[2], u[1], 1e-6));
    }

    #[test]
    fn animation_frames() {
        let mut combo = Combo { first_joint: 100, joints: 10, frames: 31, rate: 30.0, length: 1.0, looping: true, bounds: (Vector3::new(0.0, 0.0, 0.0), 1.0), draws: Vec::new() };
        assert_eq!(combo.frame(0.0), (100, 110, 0.0));
        let (a, b, w) = combo.frame(1.05);
        assert_eq!((a, b), (110, 120));
        assert!(close(w, 0.5, 1e-3));
        // Not looping: the last frame stays.
        combo.looping = false;
        assert_eq!(combo.frame(9.0), (400, 400, 0.0));
    }

    #[test]
    fn shards_move_up() {
        let pack: PackShards = serde_json::from_str(r#"{"start": 0.1, "count": 30, "life": [0.6, 1.5], "speed": [0.05, 1.2], "size": [0.03, 0.1], "radius": 0.12, "angle": 0.5, "length": 0.2, "thickness": 0, "random_dir": 0.07, "speed_curve": [[0, 0.5, 0, 0], [1, 0.5, 0, 0]], "velocity_scale": 0.2, "length_scale": 2, "alpha": 1, "light": 1, "alpha_keys": [[0, 0], [0.5, 1], [1, 0]], "color_keys": [], "tint": [1, 1, 1, 1], "alpha_mul": 1, "boost": [1, 0.1], "tex": "t", "pos": [0, 0, 0], "rot": [0.707107, 0, 0, 0.707107], "anim": 1}"#).unwrap();
        let mut state = 1u32;
        let shards = emit_shards(&pack, &mut || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32
        });
        assert_eq!(shards.len(), 30);
        let rot = Quaternion::new(pack.rot[3], pack.rot[0], pack.rot[1], pack.rot[2]);
        for shard in shards.iter() {
            assert!((rot * shard.dir).z > 0.95);
            let pos = rot * shard.pos;
            assert!((0.0..0.21).contains(&(pos.z + 1e-4)) && close(pos.x.hypot(pos.y), 0.12, 0.01), "{:?}", pos);
        }
        let keys: Vec<Key> = pack.speed_curve.iter().map(|key| Key::new(key[0], key[1], key[2], key[3])).collect();
        assert!(close(travelled(&keys, 0.5), 0.25, 1e-5));
        assert!(close(eval_keys(&pack.alpha_keys, 0.25), 0.5, 1e-5) && close(eval_keys(&pack.alpha_keys, 1.0), 0.0, 1e-5) && close(eval_keys(&[], 0.5), 1.0, 1e-5));
    }
}
