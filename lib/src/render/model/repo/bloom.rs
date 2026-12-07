use std::cell::Cell;

use cgmath::{Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstParticleBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Cheap bloom: a full-screen quad that adds the blurred lights of the bloom fog prepass (the
// low resolution light texture, which Beat Saber also blurs for its bloom) to the frame, see
// p_bloom.wgsl.
#[derive(Default)]
pub struct BloomParam;

impl BloomParam {
    pub fn new() -> Self {
        Self
    }
}

impl ModelFactory for BloomParam {
    type Model = Bloom;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = [
            VertexPos { pos: [-0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, 0.5, 0.0] },
            VertexPos { pos: [-0.5, 0.5, 0.0] },
        ];

        let indexes: [u16; 6] = [0, 1, 2, 0, 2, 3];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None;

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::Bloom); // 0

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&vertexes),
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&indexes),
            usage: BufferUsages::INDEX,
        });

        Mesh::new(vertex_buf, index_buf, VertexShaderType::Pos, Box::from([submesh]))
    }

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, _inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        Bloom {
            handle,
            intensity: Cell::new(0.0),
        }
    }
}

pub struct Bloom {
    handle: ModelHandle,
    intensity: Cell<f32>,
}

impl Bloom {
    pub fn set(&self, intensity: f32) {
        self.intensity.set(intensity);

        let visible = intensity > 0.0;
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }
}

impl Model for Bloom {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        Vector3::zero()
    }

    fn fill_particle(&self, _inst_index: u16) -> InstParticleBuf {
        let intensity = self.intensity.get();
        InstParticleBuf::fill(&Vector3::zero(), 0.0, &[intensity, intensity, intensity, 1.0])
    }
}
