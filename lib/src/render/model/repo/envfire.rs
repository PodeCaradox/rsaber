use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{ElementWise, InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{BufferUsages, FilterMode, MipmapFilterMode, TextureFormat};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstFireBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Fire of an environment (Beat Saber: the flipbook renderers of BurstFireEffect and
// ContinuousFireEffect), see environment/fire.rs and pn_fire.wgsl. Every used pair of a mesh and
// a material is a submesh, so the fires with the same mesh and material are one draw call.

const VERTEX_SIZE: usize = 44; // VertexPosNormalExt

// Flipbook with the color gradient above it (RGBA8, linear), all mip levels.
pub struct FireTexture {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub data: Vec<u8>,
}

pub struct FirePart {
    pub vertex_data: Vec<u8>, // VertexPosNormalExt
    pub index_data: Vec<u8>, // u16, relative to vertex_data
    pub texture: usize,
}

struct PartInfo {
    index_start: u32,
    index_count: u32,
    base_vertex: i32,
    texture: usize,
    center: Vector3<f32>,
    radius: f32,
}

pub struct FireData {
    vertex_data: Vec<u8>,
    index_data: Vec<u8>,
    parts: Vec<PartInfo>,
    textures: Vec<FireTexture>,
}

impl FireData {
    pub fn new(parts: &[FirePart], textures: Vec<FireTexture>) -> Self {
        let mut vertex_data = Vec::new();
        let mut index_data = Vec::new();

        let parts = parts.iter().map(|part| {
            let info = PartInfo {
                index_start: (index_data.len() / 2) as u32,
                index_count: (part.index_data.len() / 2) as u32,
                base_vertex: (vertex_data.len() / VERTEX_SIZE) as i32,
                texture: part.texture,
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

    PartInfo { index_start: 0, index_count: 0, base_vertex: 0, texture: 0, center, radius }
}

pub struct EnvFireParam {
    data: Rc<FireData>,
    part: u16,
}

impl EnvFireParam {
    pub fn new(data: Rc<FireData>, part: u16) -> Self {
        assert!((part as usize) < data.parts.len());

        Self {
            data,
            part,
        }
    }
}

impl ModelFactory for EnvFireParam {
    type Model = EnvFire;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("EnvFire needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Beat Saber: _CullMode 0.

        let submeshes = Box::from_iter(self.data.parts.iter().map(|part| {
            Submesh::new(part.index_start, part.index_start + part.index_count, part.base_vertex, primitive_state, InstShaderType::Fire)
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
        // All parts need their texture (uploaded once with the first fire).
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

        EnvFire {
            data: self.data,
            part: self.part,
            handle,
            inner: RefCell::new(Inner {
                look: FireLook::default(),
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

// Instance data, see pn_fire.wgsl.
#[derive(Clone, Copy, Default)]
pub struct FireLook {
    pub st: [f32; 4],
    pub weights: [f32; 4],
    pub color: [f32; 4],
    pub params: [f32; 4],
    pub dissolve: [f32; 4],
}

pub struct EnvFire {
    data: Rc<FireData>,
    part: u16,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    look: FireLook,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvFire {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(self.part) != visible {
            self.handle.set_visible(self.part, visible);
        }
    }

    pub fn set(&self, look: &FireLook, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        *self.inner.borrow_mut() = Inner {
            look: *look,
            scale: *scale,
            rot: *rot,
            pos: *pos,
        };
    }
}

impl Model for EnvFire {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.part {
            return None;
        }

        let inner = self.inner.borrow();
        let part = &self.data.parts[self.part as usize];
        let max_scale = inner.scale.x.abs().max(inner.scale.y.abs()).max(inner.scale.z.abs());
        Some((inner.pos + inner.rot * part.center.mul_element_wise(inner.scale), part.radius * max_scale))
    }

    fn fill_fire(&self, inst_index: u16) -> InstFireBuf {
        assert!(inst_index == self.part);

        let inner = self.inner.borrow();
        let look = &inner.look;
        InstFireBuf::fill(look.st, look.weights, look.color, look.params, look.dissolve, &inner.scale, &inner.rot, &inner.pos)
    }
}
