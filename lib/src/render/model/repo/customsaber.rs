// Custom sabers of the CustomSabers mods (.saber files, bring your own), converted by
// tools/saber_import into saber packs: the meshes of the left and right saber in saber space
// (the hand at the origin, the blade along +z), approximated materials and the trails. Drawn
// instead of the default saber; the hit detection still uses the default blade (like the mods).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::{AddressMode, BufferUsages, FilterMode, MipmapFilterMode, Sampler, TextureFormat, TextureView};
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{Color, InstCustomSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

pub const CUSTOM_SABER_FORMAT: u32 = 1;
const VERTEX_SIZE: usize = 44; // VertexPosNormalExt
const MAX_TEXTURE_SIZE: u32 = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CustomSaberBlend {
    Opaque,
    Alpha,
    Add,
}

pub struct CustomSaberPart {
    pub side: usize, // 0: left, 1: right
    pub index_start: u32,
    pub index_count: u32,
    pub base_vertex: i32,
    pub blend: CustomSaberBlend,
    pub lit: bool,
    pub matcap: bool,
    pub alpha_tex: bool,
    pub color: [f32; 4], // Linear
    pub saber_color: bool, // The color is the saber color.
    pub texture_opt: Option<usize>, // Index into CustomSaberData::textures
    pub st: [f32; 4],
}

// Trail of a custom saber (CustomTrail): its points, duration and color.
#[derive(Clone, Copy)]
pub struct CustomTrailDef {
    pub start: [f32; 3], // [m] PointStart in saber space (the trail may be beside the blade)
    pub end: [f32; 3], // [m] PointEnd
    pub duration: f32, // [s]
    pub color_opt: Option<[f32; 4]>, // Linear rgba, None: the saber color.
    pub multiplier: [f32; 4],
}

pub struct CustomSaberTexture {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub data: Vec<u8>, // RGBA8 (sRGB), all mip levels
}

pub struct CustomSaberData {
    pub name: String,
    pub author: String,
    vertex_data: Vec<u8>,
    index_data: Vec<u8>,
    pub parts: Vec<CustomSaberPart>,
    pub trails: [Vec<CustomTrailDef>; 2],
    textures: Vec<CustomSaberTexture>,
}

#[derive(serde::Deserialize)]
struct SaberFile {
    format: u32,
    name: String,
    #[serde(default)]
    author: String,
    vertex_count: u32,
    index_count: u32,
    sabers: Vec<SaberSide>,
    #[serde(default)]
    cover: Option<String>, // PNG next to saber.json
}

#[derive(serde::Deserialize)]
struct SaberSide {
    parts: Vec<SaberFilePart>,
    trails: Vec<SaberFileTrail>,
}

#[derive(serde::Deserialize)]
struct SaberFilePart {
    vertex_start: u32,
    vertex_count: u32,
    index_start: u32,
    index_count: u32,
    material: SaberFileMaterial,
}

#[derive(serde::Deserialize)]
struct SaberFileMaterial {
    mode: u32,
    lit: bool,
    #[serde(default)]
    matcap: bool,
    #[serde(default)]
    alpha_tex: bool,
    color: [f32; 4],
    saber_color: bool,
    texture: Option<String>,
    st: [f32; 4],
}

#[derive(serde::Deserialize)]
struct SaberFileTrail {
    start: [f32; 3],
    end: [f32; 3],
    duration: f32,
    color_type: i32,
    color: [f32; 4],
    multiplier: [f32; 4],
}

// Cover image file of an imported saber (for the list in the settings).
pub fn read_custom_saber_cover(dir: &Path) -> Option<std::path::PathBuf> {
    let file: SaberFile = serde_json::from_str(&std::fs::read_to_string(dir.join("saber.json")).ok()?).ok()?;
    let cover = file.cover.filter(|cover| file.format == CUSTOM_SABER_FORMAT && !cover.contains(['/', '\\']) && cover.ends_with(".png"))?;
    let path = dir.join(cover);
    path.is_file().then_some(path)
}

// Name and author of an imported saber (for the list in the settings).
pub fn read_custom_saber_info(dir: &Path) -> Option<(String, String)> {
    let file: SaberFile = serde_json::from_str(&std::fs::read_to_string(dir.join("saber.json")).ok()?).ok()?;
    (file.format == CUSTOM_SABER_FORMAT).then_some((file.name, file.author))
}

impl CustomSaberData {
    pub fn load(dir: &Path) -> Option<Self> {
        let file: SaberFile = serde_json::from_str(&std::fs::read_to_string(dir.join("saber.json")).ok()?).ok()?;
        if file.format != CUSTOM_SABER_FORMAT || file.sabers.len() != 2 {
            return None;
        }

        let bin = std::fs::read(dir.join("saber.bin")).ok()?;
        let vertex_size = file.vertex_count as usize * VERTEX_SIZE;
        let index_size = file.index_count as usize * 2;
        if bin.len() < vertex_size + index_size {
            return None;
        }

        let vertex_data = bin[..vertex_size].to_vec();
        let index_data = bin[vertex_size..vertex_size + index_size].to_vec();

        let mut textures = Vec::new();
        let mut texture_names: Vec<String> = Vec::new();
        let mut parts = Vec::new();
        let mut trails = [Vec::new(), Vec::new()];

        for (side, saber) in file.sabers.iter().enumerate() {
            for part in &saber.parts {
                let vertex_end = part.vertex_start as u64 + part.vertex_count as u64;
                let index_end = part.index_start as u64 + part.index_count as u64;

                if part.index_count == 0 || vertex_end > file.vertex_count as u64 || index_end > file.index_count as u64 {
                    return None;
                }

                // Validate the indexes, so invalid data can't reach the GPU.

                let indexes = &index_data[part.index_start as usize * 2..index_end as usize * 2];
                if indexes.chunks_exact(2).any(|index| u16::from_le_bytes([index[0], index[1]]) as u32 >= part.vertex_count) {
                    return None;
                }

                let material = &part.material;
                let texture_opt = material.texture.as_ref().and_then(|name| {
                    if let Some(index) = texture_names.iter().position(|n| n == name) {
                        return Some(index);
                    }

                    // Only plain file names in the pack directory.
                    if name.contains(['/', '\\']) || name.starts_with('.') {
                        return None;
                    }

                    let texture = load_texture(&dir.join(name))?;
                    textures.push(texture);
                    texture_names.push(name.clone());
                    Some(textures.len() - 1)
                });

                parts.push(CustomSaberPart {
                    side,
                    index_start: part.index_start,
                    index_count: part.index_count,
                    base_vertex: part.vertex_start as i32,
                    blend: match material.mode {
                        1 => CustomSaberBlend::Alpha,
                        2 => CustomSaberBlend::Add,
                        _ => CustomSaberBlend::Opaque,
                    },
                    lit: material.lit,
                    matcap: material.matcap && texture_opt.is_some(),
                    alpha_tex: material.alpha_tex && texture_opt.is_some(),
                    color: material.color,
                    saber_color: material.saber_color,
                    texture_opt,
                    st: material.st,
                });
            }

            // All trails (CustomSabers creates a trail for each CustomTrail component).
            for trail in &saber.trails {
                let length = (0..3).map(|i| (trail.end[i] - trail.start[i]).powi(2)).sum::<f32>().sqrt();

                if length > 1.0e-3 && trail.duration > 0.0 {
                    trails[side].push(CustomTrailDef {
                        start: trail.start,
                        end: trail.end,
                        duration: trail.duration.clamp(0.05, 2.0),
                        color_opt: (trail.color_type == 2).then_some(trail.color),
                        multiplier: trail.multiplier,
                    });
                }
            }
        }

        if parts.is_empty() {
            return None;
        }

        Some(Self {
            name: file.name,
            author: file.author,
            vertex_data,
            index_data,
            parts,
            trails,
            textures,
        })
    }
}

// PNG (rows as stored by Unity: texture coordinate v = 0 is the first row) with all mip levels.
fn load_texture(path: &Path) -> Option<CustomSaberTexture> {
    let mut img = image::open(path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    let scale = w.max(h) as f32 / MAX_TEXTURE_SIZE as f32;
    if scale > 1.0 {
        img = image::imageops::resize(&img, ((w as f32 / scale) as u32).max(1), ((h as f32 / scale) as u32).max(1), image::imageops::FilterType::Triangle);
    }

    let (width, height) = img.dimensions();
    let mut data = img.as_raw().clone();
    let mut mip_count = 1;
    let (mut mw, mut mh) = (width, height);

    while mw > 1 || mh > 1 {
        let (nw, nh) = ((mw / 2).max(1), (mh / 2).max(1));
        img = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
        data.extend_from_slice(img.as_raw());
        mip_count += 1;
        (mw, mh) = (nw, nh);
    }

    Some(CustomSaberTexture {
        width,
        height,
        mip_count,
        data,
    })
}

fn upload_texture(texture: &CustomSaberTexture, output_device: &OutputDeviceRc) -> (Sampler, TextureView) {
    let view = output_device.create_texture_2d_mips(texture.width, texture.height, texture.mip_count, TextureFormat::Rgba8UnormSrgb, 4, &texture.data);
    let sampler = output_device.create_sampler(&OutputSamplerDesc {
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        ..Default::default()
    });

    (sampler, view)
}

pub struct CustomSaberParam {
    data: Rc<CustomSaberData>,
    side: usize,
    color: Color, // Linear
}

impl CustomSaberParam {
    // side: 0 left, 1 right; color: the saber color (linear).
    pub fn new(data: Rc<CustomSaberData>, side: usize, color: &Color) -> Self {
        Self {
            data,
            side,
            color: *color,
        }
    }
}

impl ModelFactory for CustomSaberParam {
    type Model = CustomSaber;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("The mesh is created from the imported saber, see get_mesh_dyn()");
    }

    // One submesh per part of both sabers (the left and right model show their own parts).
    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let data = &self.data;
        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Imported meshes are not always closed, some are mirrored.

        let submeshes = Box::from_iter(data.parts.iter().map(|part| {
            let inst_sh_type = match part.blend {
                CustomSaberBlend::Opaque => InstShaderType::CustomSaber,
                CustomSaberBlend::Alpha => InstShaderType::CustomSaberBlend,
                CustomSaberBlend::Add => InstShaderType::CustomSaberAdd,
            };

            Submesh::new(part.index_start, part.index_start + part.index_count, part.base_vertex, primitive_state, inst_sh_type)
        }));

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &data.vertex_data,
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &data.index_data,
            usage: BufferUsages::INDEX,
        });

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, submeshes)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // Textures of the parts (once, the left and right model share the mesh): parts
        // without texture get a white one.

        let mut uploaded: Vec<Option<(Sampler, TextureView)>> = vec![None; self.data.textures.len()];
        let mut white_opt: Option<(Sampler, TextureView)> = None;

        for (part, inst_sh_impl) in self.data.parts.iter().zip(inst_sh_impls.iter_mut()) {
            if let InstShaderImplType::Texture(texture) = inst_sh_impl && !texture.has_texture() {
                let (sampler, view) = match part.texture_opt {
                    Some(index) => uploaded[index].get_or_insert_with(|| upload_texture(&self.data.textures[index], &output_device)).clone(),
                    None => white_opt.get_or_insert_with(|| upload_texture(&CustomSaberTexture { width: 1, height: 1, mip_count: 1, data: vec![255; 4] }, &output_device)).clone(),
                };

                texture.set_texture(&sampler, &view);
            }
        }

        CustomSaber {
            handle,
            data: self.data,
            side: self.side,
            color: self.color,
            inner: RefCell::new(Inner {
                pos: Vector3::zero(),
                rot: Quaternion::one(),
            }),
        }
    }
}

pub struct CustomSaber {
    handle: ModelHandle,
    data: Rc<CustomSaberData>,
    side: usize,
    color: Color,
    inner: RefCell<Inner>,
}

struct Inner {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
}

impl CustomSaber {
    pub fn set_visible(&self, visible: bool) {
        for (inst_index, part) in self.data.parts.iter().enumerate() {
            let inst_index = inst_index as u16;
            let visible = visible && part.side == self.side;

            if self.handle.get_visible(inst_index) != visible {
                self.handle.set_visible(inst_index, visible);
            }
        }
    }

    pub fn set_pose(&self, pos: &Vector3<f32>, rot: &Quaternion<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.pos = *pos;
        inner.rot = *rot;
    }
}

impl Model for CustomSaber {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.inner.borrow().pos
    }

    fn fill_custom_saber(&self, inst_index: u16) -> InstCustomSaberBuf {
        let part = &self.data.parts[inst_index as usize];
        let color = if part.saber_color {
            [self.color.0[0], self.color.0[1], self.color.0[2], part.color[3]]
        } else {
            part.color
        };

        let params = [
            if part.lit { 1.0 } else { 0.0 },
            if part.matcap { 1.0 } else { 0.0 },
            if part.alpha_tex { 1.0 } else { 0.0 },
            if part.blend == CustomSaberBlend::Opaque { 1.0 } else { 0.0 },
        ];

        let inner = self.inner.borrow();
        InstCustomSaberBuf::fill(color, params, part.st, &inner.rot, &inner.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_pack(dir: &Path, index_value: u16) {
        std::fs::create_dir_all(dir).unwrap();

        let json = r#"{"format": 1, "name": "Test", "author": "Me", "vertex_count": 3, "index_count": 4,
            "sabers": [
                {"parts": [{"vertex_start": 0, "vertex_count": 3, "index_start": 0, "index_count": 3,
                    "material": {"mode": 2, "lit": false, "color": [1, 0.5, 0, 1], "saber_color": true, "texture": null, "st": [1, 1, 0, 0]}}],
                 "trails": [{"start": [0, 0, 0.1], "end": [0, 0, 1.0], "duration": 0.5, "color_type": 2, "color": [1, 1, 1, 1], "multiplier": [1, 1, 1, 1]}]},
                {"parts": [], "trails": []}
            ]}"#;
        std::fs::write(dir.join("saber.json"), json).unwrap();

        let mut bin = vec![0u8; 3 * VERTEX_SIZE];
        for index in [0u16, 1, index_value, 0] {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        std::fs::write(dir.join("saber.bin"), bin).unwrap();
    }

    #[test]
    fn loads_pack() {
        let dir = std::env::temp_dir().join(format!("rsaber_saber_test_{}", std::process::id()));
        write_pack(&dir, 2);

        let data = CustomSaberData::load(&dir).expect("Pack");
        assert_eq!(data.name, "Test");
        assert_eq!(data.parts.len(), 1);
        assert!(data.parts[0].blend == CustomSaberBlend::Add);
        assert!(data.parts[0].saber_color);
        assert_eq!(data.trails[0].len(), 1);
        assert!((data.trails[0][0].end[2] - 1.0).abs() < 1.0e-6);
        assert!(data.trails[1].is_empty());
        assert_eq!(read_custom_saber_info(&dir), Some(("Test".to_string(), "Me".to_string())));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_invalid_indexes() {
        let dir = std::env::temp_dir().join(format!("rsaber_saber_test_bad_{}", std::process::id()));
        write_pack(&dir, 7); // Index beyond the vertexes of the part.

        assert!(CustomSaberData::load(&dir).is_none());

        std::fs::remove_dir_all(&dir).ok();
    }
}
