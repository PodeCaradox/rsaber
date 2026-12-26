use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{ElementWise, InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{AddressMode, BufferUsages, Face, FilterMode, FrontFace, MipmapFilterMode, TextureFormat};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstShaderImplType, InstShaderType, InstTexMeshBuf, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Textured meshes of an environment (Beat Saber: Custom/CustomParticles and Custom/Rain on a mesh),
// see pn_texmesh.wgsl, pn_glowmesh.wgsl and pn_rain.wgsl: the crowd of Pyro and Prodigy, Britney's tube, the visor
// texts of DaftPunk and Billie's rain. All textures are layers of one array, so the instances of a
// part (mesh, shader) are one draw call and the texture can be switched per instance.

const VERTEX_SIZE: usize = 44; // VertexPosNormalExt

// R8 texture array: layer by layer, each with all mip levels.
pub struct TexMeshTexture {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub layer_count: u32,
    pub data: Vec<u8>,
}

pub struct TexMeshPart {
    pub vertex_data: Vec<u8>, // VertexPosNormalExt
    pub index_data: Vec<u8>, // u16, relative to vertex_data
    pub shader: InstShaderType, // TexMeshAdd, TexMeshMax, TexMeshClip, GlowMesh or Rain
    pub cull_opt: Option<Face>, // Faces which are not drawn
    pub bounds_opt: Option<(Vector3<f32>, f32)>, // Bounding sphere (object space), None: of the vertexes
}

struct PartInfo {
    index_start: u32,
    index_count: u32,
    base_vertex: i32,
    shader: InstShaderType,
    cull_opt: Option<Face>,
    bounds_opt: Option<(Vector3<f32>, f32)>, // None: always drawn (the shader moves the rain)
}

pub struct TexMeshData {
    vertex_data: Vec<u8>,
    index_data: Vec<u8>,
    parts: Vec<PartInfo>,
    texture: TexMeshTexture,
}

impl TexMeshData {
    pub fn new(parts: &[TexMeshPart], texture: TexMeshTexture) -> Self {
        let mut vertex_data = Vec::new();
        let mut index_data = Vec::new();

        let parts = parts.iter().map(|part| {
            let info = PartInfo {
                index_start: (index_data.len() / 2) as u32,
                index_count: (part.index_data.len() / 2) as u32,
                base_vertex: (vertex_data.len() / VERTEX_SIZE) as i32,
                shader: part.shader.clone(),
                cull_opt: part.cull_opt,
                bounds_opt: (!matches!(part.shader, InstShaderType::Rain)).then(|| part.bounds_opt.unwrap_or_else(|| bounds(&part.vertex_data))),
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
            texture,
        }
    }
}

// Bounding sphere of the vertexes.
fn bounds(vertex_data: &[u8]) -> (Vector3<f32>, f32) {
    let f = |bytes: &[u8]| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let positions: Vec<Vector3<f32>> = vertex_data.chunks_exact(VERTEX_SIZE).map(|vertex| Vector3::new(f(&vertex[0..4]), f(&vertex[4..8]), f(&vertex[8..12]))).collect();
    let center = positions.iter().fold(Vector3::zero(), |sum, pos| sum + *pos) / positions.len().max(1) as f32;
    let radius = positions.iter().map(|pos| (*pos - center).magnitude()).fold(0.0, f32::max);

    (center, radius)
}

pub struct TexMeshParam {
    data: Rc<TexMeshData>,
    part: u16,
    variant_opt: Option<u32>,
}

impl TexMeshParam {
    // variant_opt: features of GlowMesh (GLOW_*).
    pub fn new(data: Rc<TexMeshData>, part: u16, variant_opt: Option<u32>) -> Self {
        assert!((part as usize) < data.parts.len());

        Self {
            data,
            part,
            variant_opt,
        }
    }
}

impl ModelFactory for TexMeshParam {
    type Model = TexMesh;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("TexMesh needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut primitive_state = get_default_primitive_state();
        primitive_state.front_face = FrontFace::Cw; // Of the imported meshes, see envmesh.rs.

        let submeshes = Box::from_iter(self.data.parts.iter().map(|part| {
            primitive_state.cull_mode = part.cull_opt;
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
        // Uploaded once with the first mesh.
        if matches!(&inst_sh_impls[0], InstShaderImplType::TextureArray(texture) if !texture.has_texture()) {
            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            });
            let tex = &self.data.texture;
            let view = output_device.create_texture_2d_array(tex.width, tex.height, tex.mip_count, tex.layer_count, TextureFormat::R8Unorm, 1, &tex.data);

            for inst_sh_impl in inst_sh_impls.iter_mut() {
                if let InstShaderImplType::TextureArray(texture) = inst_sh_impl {
                    texture.set_texture(&sampler, &view);
                }
            }
        }

        TexMesh {
            data: self.data,
            part: self.part,
            variant_opt: self.variant_opt,
            handle,
            inner: RefCell::new(Inner {
                look: [[0.0; 4]; 8],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

// Instance data, see InstTexMeshBuf.
pub type TexMeshLook = [[f32; 4]; 8];

pub struct TexMesh {
    data: Rc<TexMeshData>,
    part: u16,
    variant_opt: Option<u32>,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    look: TexMeshLook,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl TexMesh {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(self.part) != visible {
            self.handle.set_visible(self.part, visible);
        }
    }

    pub fn set(&self, look: &TexMeshLook, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        *self.inner.borrow_mut() = Inner {
            look: *look,
            scale: *scale,
            rot: *rot,
            pos: *pos,
        };
    }
}

impl Model for TexMesh {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.part {
            return None;
        }

        let (center, radius) = self.data.parts[self.part as usize].bounds_opt?;
        let inner = self.inner.borrow();
        let max_scale = inner.scale.x.abs().max(inner.scale.y.abs()).max(inner.scale.z.abs());
        Some((inner.pos + inner.rot * center.mul_element_wise(inner.scale), radius * max_scale))
    }

    fn get_variant(&self, inst_index: u16) -> Option<u32> {
        self.variant_opt.filter(|_| inst_index == self.part)
    }

    fn fill_tex_mesh(&self, inst_index: u16) -> InstTexMeshBuf {
        assert!(inst_index == self.part);

        let inner = self.inner.borrow();
        InstTexMeshBuf::fill(&inner.look, &inner.scale, &inner.rot, &inner.pos)
    }
}
