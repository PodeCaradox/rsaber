use std::cell::RefCell;

use hashbrown::HashMap;
use wgpu::{BufferUsages, FilterMode, MipmapFilterMode, Sampler, TextureFormat, TextureView};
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
}

// 8-bit texture (alpha) with all mip levels, rows as stored by Unity (starting at the bottom).
pub struct TexData {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub data: Vec<u8>,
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
        }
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
