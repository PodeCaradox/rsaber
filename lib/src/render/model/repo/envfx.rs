use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{ElementWise, InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{BufferUsages, FilterMode, MipmapFilterMode, TextureFormat};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstEnvFxBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Effect meshes of an environment, added to the frame: the fires (environment/fire.rs,
// pn_fire.wgsl) and lightnings (environment/lightning.rs, pn_lightning.wgsl), equalizers (pn_spectro.wgsl). Every used mesh with
// its texture is a submesh (part), so all effects with the same part are one draw call.

const VERTEX_SIZE: usize = 44; // VertexPosNormalExt

// RGBA8 texture (sampled without sRGB conversion) with its mip levels.
#[derive(Clone)]
pub struct RgbaTexture {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub data: Vec<u8>,
}

pub struct EnvFxPart {
    pub vertex_data: Vec<u8>, // VertexPosNormalExt
    pub index_data: Vec<u8>, // u16, relative to vertex_data
    pub texture: usize,
    pub shader: InstShaderType, // Fire, Lightning, SpectroAdd or SpectroMax
}

struct PartInfo {
    index_start: u32,
    index_count: u32,
    base_vertex: i32,
    texture: usize,
    shader: InstShaderType,
    center: Vector3<f32>,
    radius: f32,
}

pub struct EnvFxData {
    vertex_data: Vec<u8>,
    index_data: Vec<u8>,
    parts: Vec<PartInfo>,
    textures: Vec<RgbaTexture>,
}

impl EnvFxData {
    pub fn new(parts: &[EnvFxPart], textures: Vec<RgbaTexture>) -> Self {
        let mut vertex_data = Vec::new();
        let mut index_data = Vec::new();

        let parts = parts.iter().map(|part| {
            let info = PartInfo {
                index_start: (index_data.len() / 2) as u32,
                index_count: (part.index_data.len() / 2) as u32,
                base_vertex: (vertex_data.len() / VERTEX_SIZE) as i32,
                texture: part.texture,
                shader: part.shader.clone(),
                ..bounds(&part.vertex_data)
            };
            vertex_data.extend_from_slice(&part.vertex_data);
            index_data.extend_from_slice(&part.index_data);
            info
        }).collect();

        // wgpu: the size of a buffer with initial data must be a multiple of 4.
        if index_data.len() % 4 != 0 {
            index_data.extend_from_slice(&[0, 0]);
        }

        Self {
            vertex_data,
            index_data,
            parts,
            textures,
        }
    }
}

// Bounding sphere of the vertexes.
fn bounds(vertex_data: &[u8]) -> PartInfo {
    let f = |bytes: &[u8]| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let positions: Vec<Vector3<f32>> = vertex_data.chunks_exact(VERTEX_SIZE).map(|vertex| Vector3::new(f(&vertex[0..4]), f(&vertex[4..8]), f(&vertex[8..12]))).collect();
    let center = positions.iter().fold(Vector3::zero(), |sum, pos| sum + *pos) / positions.len().max(1) as f32;
    let radius = positions.iter().map(|pos| (*pos - center).magnitude()).fold(0.0, f32::max);

    PartInfo { index_start: 0, index_count: 0, base_vertex: 0, texture: 0, shader: InstShaderType::Fire, center, radius }
}

pub struct EnvFxParam {
    data: Rc<EnvFxData>,
    part: u16,
}

impl EnvFxParam {
    pub fn new(data: Rc<EnvFxData>, part: u16) -> Self {
        assert!((part as usize) < data.parts.len());

        Self {
            data,
            part,
        }
    }
}

impl ModelFactory for EnvFxParam {
    type Model = EnvFx;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("EnvFx needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Beat Saber: _CullMode 0 of all these materials.

        let submeshes = Box::from_iter(self.data.parts.iter().map(|part| {
            Submesh::new(part.index_start, part.index_start + part.index_count, part.base_vertex, primitive_state, part.shader.clone())
        }));

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &self.data.vertex_data,
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &self.data.index_data,
            usage: BufferUsages::INDEX,
        });

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, submeshes)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // All parts need their texture (uploaded once with the first effect).
        if matches!(&inst_sh_impls[0], InstShaderImplType::Texture(texture) if !texture.has_texture()) {
            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default() // Clamped
            });
            let views: Vec<_> = self.data.textures.iter().map(|tex| output_device.create_texture_2d_mips(tex.width, tex.height, tex.mip_count, TextureFormat::Rgba8Unorm, 4, &tex.data)).collect();

            for (inst_sh_impl, part) in inst_sh_impls.iter_mut().zip(self.data.parts.iter()) {
                if let InstShaderImplType::Texture(texture) = inst_sh_impl {
                    texture.set_texture(&sampler, &views[part.texture]);
                }
            }
        }

        EnvFx {
            data: self.data,
            part: self.part,
            handle,
            inner: RefCell::new(Inner {
                look: [[0.0; 4]; 5],
                bounds_opt: None,
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

// Instance data, see VertexIn of the shaders.
pub type EnvFxLook = [[f32; 4]; 5];

pub struct EnvFx {
    data: Rc<EnvFxData>,
    part: u16,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    look: EnvFxLook,
    bounds_opt: Option<(Vector3<f32>, f32)>, // Instead of the bounds of the mesh
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvFx {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(self.part) != visible {
            self.handle.set_visible(self.part, visible);
        }
    }

    pub fn set(&self, look: &EnvFxLook, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        *self.inner.borrow_mut() = Inner {
            look: *look,
            bounds_opt: None,
            scale: *scale,
            rot: *rot,
            pos: *pos,
        };
    }

    // Bounding sphere (world) of a mesh which is deformed by its shader, after set().
    pub fn set_bounds(&self, center: Vector3<f32>, radius: f32) {
        self.inner.borrow_mut().bounds_opt = Some((center, radius));
    }
}

impl Model for EnvFx {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.part {
            return None;
        }

        let inner = self.inner.borrow();
        if inner.bounds_opt.is_some() {
            return inner.bounds_opt;
        }

        let part = &self.data.parts[self.part as usize];
        let max_scale = inner.scale.x.abs().max(inner.scale.y.abs()).max(inner.scale.z.abs());
        Some((inner.pos + inner.rot * part.center.mul_element_wise(inner.scale), part.radius * max_scale))
    }

    fn fill_env_fx(&self, inst_index: u16) -> InstEnvFxBuf {
        assert!(inst_index == self.part);

        let inner = self.inner.borrow();
        InstEnvFxBuf::fill(&inner.look, &inner.scale, &inner.rot, &inner.pos)
    }
}
