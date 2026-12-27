use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{AddressMode, BufferUsages, Face, FilterMode, FrontFace, MipmapFilterMode};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstShaderImplType, InstShaderType, InstTexMeshBuf, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexMeshLook, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Animated characters of an environment (Beat Saber: BTSCharacter), see pn_character.wgsl: skinned
// on the GPU with matrices computed when the level is loaded, so nothing is uploaded while playing
// besides the instance data. One model per part (a submesh of a skinned mesh), one draw call each.

#[derive(Default)]
pub struct CharacterData {
    // VertexPosNormalExt: uv1 has the 4 joints (joint 0 + 256 * joint 1, joint 2 + 256 * joint 3),
    // the color their weights.
    pub vertex_data: Vec<u8>,
    pub index_data: Vec<u8>, // u16
    pub parts: Vec<(u32, u32, i32)>, // First index, number of indexes, base vertex
    pub texture_size: u32,
    pub texture_mips: u32,
    pub texture_layers: u32,
    pub texture_data: Vec<u8>, // BC7 (sRGB), layer by layer with all mip levels
    pub skins: Vec<[f32; 4]>, // 3 rows of a 3x4 matrix per joint and frame
}

pub struct CharacterParam {
    data: Rc<CharacterData>,
    part: u16,
}

impl CharacterParam {
    pub fn new(data: Rc<CharacterData>, part: u16) -> Self {
        assert!((part as usize) < data.parts.len());

        Self {
            data,
            part,
        }
    }
}

impl ModelFactory for CharacterParam {
    type Model = Character;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("Character needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut primitive_state = get_default_primitive_state();
        primitive_state.front_face = FrontFace::Cw; // Of the imported meshes, see envmesh.rs.
        primitive_state.cull_mode = Some(Face::Back);

        let submeshes = Box::from_iter(self.data.parts.iter().map(|(index_start, index_count, base_vertex)| {
            Submesh::new(*index_start, *index_start + *index_count, *base_vertex, primitive_state, InstShaderType::Character)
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
        // Uploaded once with the first model.
        if matches!(&inst_sh_impls[0], InstShaderImplType::Character(character) if !character.has_resources()) {
            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            });
            let data = &self.data;
            let view = output_device.create_texture_2d_array_bc7(data.texture_size, data.texture_mips, data.texture_layers, &data.texture_data);
            let skins = output_device.create_buffer_init(&BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&data.skins),
                usage: BufferUsages::STORAGE,
            });

            for inst_sh_impl in inst_sh_impls.iter_mut() {
                if let InstShaderImplType::Character(character) = inst_sh_impl {
                    character.set_resources(&sampler, &view, &skins);
                }
            }
        }

        Character {
            part: self.part,
            handle,
            inner: RefCell::new(Inner {
                look: [[0.0; 4]; 8],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
                bounds: (Vector3::zero(), 0.0),
            }),
        }
    }
}

pub struct Character {
    part: u16,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    look: TexMeshLook, // See VertexIn of pn_character.wgsl.
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
    bounds: (Vector3<f32>, f32),
}

impl Character {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(self.part) != visible {
            self.handle.set_visible(self.part, visible);
        }
    }

    // bounds: bounding sphere of the animation (object space).
    pub fn set(&self, look: &TexMeshLook, scale: f32, rot: &Quaternion<f32>, pos: &Vector3<f32>, bounds: &(Vector3<f32>, f32)) {
        *self.inner.borrow_mut() = Inner {
            look: *look,
            scale: Vector3::new(scale, scale, scale),
            rot: *rot,
            pos: *pos,
            bounds: *bounds,
        };
    }
}

impl Model for Character {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.part {
            return None;
        }

        let inner = self.inner.borrow();
        debug_assert!((inner.rot.magnitude2() - 1.0).abs() < 0.01);
        Some((inner.pos + inner.rot * inner.bounds.0 * inner.scale.x, inner.bounds.1 * inner.scale.x))
    }

    fn fill_tex_mesh(&self, inst_index: u16) -> InstTexMeshBuf {
        assert!(inst_index == self.part);

        let inner = self.inner.borrow();
        InstTexMeshBuf::fill(&inner.look, &inner.scale, &inner.rot, &inner.pos)
    }
}
