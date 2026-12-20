use std::cell::RefCell;

use cgmath::{Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{PARTICLE_MODE_DOT, InstParticleBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Small particle: additive quad facing the eye with a soft round dot, see p_particle.wgsl.
#[derive(Default)]
pub struct BillboardParam;

impl BillboardParam {
    pub fn new() -> Self {
        Self
    }
}

impl ModelFactory for BillboardParam {
    type Model = Billboard;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = [
            VertexPos { pos: [-0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, 0.5, 0.0] },
            VertexPos { pos: [-0.5, 0.5, 0.0] },
        ];

        let indexes: [u16; 6] = [0, 1, 2, 0, 2, 3];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Visible from both sides.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::Particle); // 0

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
        Billboard::new(handle)
    }
}

pub struct Billboard {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    pos: Vector3<f32>,
    size: f32,
    color: [f32; 4],
    stretch: Vector3<f32>,
    mode: f32,
}

impl Billboard {
    fn new(handle: ModelHandle) -> Self {
        Self {
            handle,
            inner: RefCell::new(Inner {
                pos: Vector3::zero(),
                size: 0.0,
                color: [0.0; 4],
                stretch: Vector3::zero(),
                mode: PARTICLE_MODE_DOT,
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // color: rgb (premultiplied by the intensity), alpha.
    pub fn set(&self, pos: &Vector3<f32>, size: f32, color: &[f32; 4]) {
        let mut inner = self.inner.borrow_mut();
        inner.pos = *pos;
        inner.size = size;
        inner.color = *color;
        inner.mode = PARTICLE_MODE_DOT;
    }

    // Stretched billboard (PARTICLE_MODE_SPARKLE) from tail to tail + stretch. color: rgb
    // (vertex color), alpha (vertex alpha).
    pub fn set_stretched(&self, tail: &Vector3<f32>, stretch: &Vector3<f32>, width: f32, color: &[f32; 4], mode: f32) {
        let mut inner = self.inner.borrow_mut();
        inner.pos = *tail;
        inner.size = width;
        inner.color = *color;
        inner.stretch = *stretch;
        inner.mode = mode;
    }
}

impl Model for Billboard {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        self.inner.borrow().pos
    }

    fn fill_particle(&self, _inst_index: u16) -> InstParticleBuf {
        let inner = self.inner.borrow();
        if inner.mode == PARTICLE_MODE_DOT {
            InstParticleBuf::fill(&inner.pos, inner.size, &inner.color)
        } else {
            InstParticleBuf::fill_stretched(&inner.pos, &inner.stretch, inner.size, &inner.color, inner.mode)
        }
    }
}
