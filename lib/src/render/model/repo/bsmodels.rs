use std::cell::RefCell;

use hashbrown::HashMap;
use wgpu::{AddressMode, BufferUsages, FilterMode, MipmapFilterMode, Sampler, TextureFormat, TextureView};
use wgpu::util::BufferInitDescriptor;

use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstShaderType, Mesh, Submesh, VertexShaderType, get_default_primitive_state};

// Models of notes, bombs and sabers imported from the user's own Beat Saber
// installation (see tools/bs_env_import and environment::load_models).
pub struct BsModels {
    vertex_data: Vec<u8>, // VertexPosNormal
    index_data: Vec<u8>, // u16
    meshes: HashMap<String, (u32, u32, i32)>, // name -> (index start, index count, base vertex)
    reflection_opt: Option<CubeData>,
    reflection_gpu: RefCell<Option<(Sampler, TextureView)>>,
    glows: [Option<TexData>; 2], // [NoteGlow]
    glows_gpu: RefCell<[Option<(Sampler, TextureView)>; 2]>,
    textures: HashMap<String, TexData>, // See BS_TEXTURES.
    textures_gpu: RefCell<HashMap<String, (Sampler, TextureView)>>,
}

// Imported textures by name (file name without .tex): the fake glows of Beat Saber without
// bloom post-processing (sabers: Custom/Parametric3SliceSprite, walls: Custom/ParametricBoxFakeGlow).
pub const SABER_GLOW_TEXTURE: &str = "saber_glow";
pub const OBSTACLE_GLOW_TEXTURE: &str = "obstacle_glow";
// Noise of the arcs (SliderCrossedStrips: red channel of MistNoise, repeated).
pub const ARC_NOISE_TEXTURE: &str = "arc_noise";
// Menu: the glowing ring (MenuFogRing, alpha squared like the shader, see the importer) and the
// dirt of the floor (MenuFloor: _DirtTex Concrete, linear).
pub const MENU_FOG_RING_TEXTURE: &str = "menu_fog_ring";
pub const MENU_FLOOR_DIRT_TEXTURE: &str = "menu_floor_dirt";
pub const MENU_SMOKE_TEXTURE: &str = "menu_smoke"; // BigSmokePS (SmokeParticle, red = alpha).
pub const MOVE_BACK_TEXTURE: &str = "move_back"; // MoveBackWall (alpha, repeated).
pub const BS_TEXTURES: [&str; 7] = [MOVE_BACK_TEXTURE, MENU_SMOKE_TEXTURE, SABER_GLOW_TEXTURE, OBSTACLE_GLOW_TEXTURE, ARC_NOISE_TEXTURE, MENU_FOG_RING_TEXTURE, MENU_FLOOR_DIRT_TEXTURE];

// 8-bit texture (alpha) with all mip levels, rows as stored by Unity (starting at the bottom).
pub struct TexData {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub data: Vec<u8>,
}

impl TexData {
    // Texture calculated by f(u, v) -> 0..1 (e.g. if the texture of Beat Saber is not imported),
    // with all mip levels (2x2 box filter like the importer).
    pub fn generate(width: u32, height: u32, f: impl Fn(f32, f32) -> f32) -> Self {
        let mut data = Vec::new();

        for y in 0..height {
            for x in 0..width {
                let value = f((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
                data.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }

        let (mut w, mut h) = (width as usize, height as usize);
        let mut start = 0;
        let mut mip_count = 1;

        while w > 1 || h > 1 {
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));

            for y in 0..nh {
                let (y0, y1) = ((2 * y).min(h - 1) * w, (2 * y + 1).min(h - 1) * w);

                for x in 0..nw {
                    let (x0, x1) = ((2 * x).min(w - 1), (2 * x + 1).min(w - 1));
                    let sum = data[start + y0 + x0] as u32 + data[start + y0 + x1] as u32 + data[start + y1 + x0] as u32 + data[start + y1 + x1] as u32;
                    data.push(((sum + 2) / 4) as u8);
                }
            }

            start += w * h;
            (w, h) = (nw, nh);
            mip_count += 1;
        }

        Self {
            width,
            height,
            mip_count,
            data,
        }
    }

    // Sampler (linear, clamp to edge) and texture (R8).
    pub fn upload(&self, output_device: &OutputDeviceRc) -> (Sampler, TextureView) {
        self.upload_with(output_device, AddressMode::ClampToEdge)
    }

    // Like upload(), but the texture is repeated.
    pub fn upload_repeat(&self, output_device: &OutputDeviceRc) -> (Sampler, TextureView) {
        self.upload_with(output_device, AddressMode::Repeat)
    }

    fn upload_with(&self, output_device: &OutputDeviceRc, address_mode: AddressMode) -> (Sampler, TextureView) {
        let view = output_device.create_texture_2d_mips(self.width, self.height, self.mip_count, TextureFormat::R8Unorm, 1, &self.data);
        let sampler = output_device.create_sampler(&OutputSamplerDesc {
            address_mode_u: address_mode,
            address_mode_v: address_mode,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        });

        (sampler, view)
    }
}

// Glows on the front of the notes (Beat Saber: NoteArrowGlow, NoteCircleGlow).
#[derive(Clone, Copy)]
pub enum NoteGlow {
    Arrow = 0,
    Circle = 1,
}

// Reflection cube map of the notes (sRGB RGBA8, face by face, each face with all mip levels).
pub struct CubeData {
    pub size: u32,
    pub mip_count: u32,
    pub data: Vec<u8>,
}

impl BsModels {
    pub fn new(vertex_data: Vec<u8>, index_data: Vec<u8>, meshes: HashMap<String, (u32, u32, i32)>, reflection_opt: Option<CubeData>) -> Self {
        Self {
            vertex_data,
            index_data,
            meshes,
            reflection_opt,
            reflection_gpu: RefCell::new(None),
            glows: [None, None],
            glows_gpu: RefCell::new([None, None]),
            textures: HashMap::new(),
            textures_gpu: RefCell::new(HashMap::new()),
        }
    }

    pub fn set_texture(&mut self, name: &str, tex: TexData) {
        self.textures.insert(name.to_string(), tex);
    }

    // Like get_texture(), but repeated (a separate upload with its own sampler).
    pub fn get_texture_repeat(&self, name: &str, output_device: &OutputDeviceRc) -> Option<(Sampler, TextureView)> {
        let tex = self.textures.get(name)?;
        let key = format!("{name}#repeat");
        let mut gpu = self.textures_gpu.borrow_mut();

        Some(gpu.entry(key).or_insert_with(|| tex.upload_repeat(output_device)).clone())
    }

    // Sampler and texture of an imported texture (see BS_TEXTURES), uploaded once.
    pub fn get_texture(&self, name: &str, output_device: &OutputDeviceRc) -> Option<(Sampler, TextureView)> {
        let tex = self.textures.get(name)?;
        let mut gpu = self.textures_gpu.borrow_mut();

        Some(gpu.entry(name.to_string()).or_insert_with(|| tex.upload(output_device)).clone())
    }

    pub fn set_note_glows(&mut self, arrow_opt: Option<TexData>, circle_opt: Option<TexData>) {
        self.glows = [arrow_opt, circle_opt];
    }

    // Notes with the glows of Beat Saber (arrow glow, dot), see Cube.
    pub fn has_note_glows(&self) -> bool {
        self.glows.iter().all(Option::is_some) && ["note_body_l", "note_body_r", "note_arrow", "note_arrow_glow", "note_circle_glow"].iter().all(|name| self.has(name))
    }

    // Sampler and texture of a note glow, uploaded once.
    pub fn get_note_glow(&self, glow: NoteGlow, output_device: &OutputDeviceRc) -> Option<(Sampler, TextureView)> {
        let tex = self.glows[glow as usize].as_ref()?;
        let mut gpu = self.glows_gpu.borrow_mut();
        let gpu = &mut gpu[glow as usize];

        if gpu.is_none() {
            let view = output_device.create_texture_2d_mips(tex.width, tex.height, tex.mip_count, TextureFormat::R8Unorm, 1, &tex.data);
            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            });

            gpu.replace((sampler, view));
        }

        gpu.clone()
    }

    pub fn has(&self, name: &str) -> bool {
        self.meshes.contains_key(name)
    }

    pub fn has_reflection(&self) -> bool {
        self.reflection_opt.is_some()
    }

    // Sampler and cube texture of the note reflection, uploaded once.
    pub fn get_reflection(&self, output_device: &OutputDeviceRc) -> Option<(Sampler, TextureView)> {
        let cube = self.reflection_opt.as_ref()?;
        let mut gpu = self.reflection_gpu.borrow_mut();

        if gpu.is_none() {
            let view = output_device.create_texture_cube(cube.size, cube.mip_count, TextureFormat::Rgba8UnormSrgb, 4, &cube.data);
            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            });

            gpu.replace((sampler, view));
        }

        gpu.clone()
    }

    // Creates a mesh with the given submeshes, if all of them are available.
    pub fn create_mesh(&self, output_device: OutputDeviceRc, submesh_infos: &[(&str, InstShaderType)]) -> Option<Mesh> {
        let mut submeshes = Vec::with_capacity(submesh_infos.len());

        for (name, inst_sh_type) in submesh_infos {
            let (index_start, index_count, base_vertex) = self.meshes.get(*name)?;
            let mut primitive_state = get_default_primitive_state();
            if matches!(inst_sh_type, InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot) {
                primitive_state.cull_mode = None; // Quads.
            }
            if matches!(inst_sh_type, InstShaderType::NoteDebris) {
                primitive_state.cull_mode = None; // The inside of the cut note is visible.
            }

            submeshes.push(Submesh::new(*index_start, *index_start + *index_count, *base_vertex, primitive_state, inst_sh_type.clone()));
        }

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &self.vertex_data,
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &self.index_data,
            usage: BufferUsages::INDEX,
        });

        Some(Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormal, submeshes.into_boxed_slice()))
    }
}
