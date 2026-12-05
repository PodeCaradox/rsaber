use std::cell::RefCell;

use cgmath::Vector3;
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{Color, InstShaderImplType, InstShaderType, InstTrailBuf, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// One segment of a saber trail (see p_trail.wgsl).
#[derive(Default)]
pub struct TrailParam;

impl TrailParam {
    pub fn new() -> Self {
        Self
    }
}

impl ModelFactory for TrailParam {
    type Model = TrailSegment;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = [
            VertexPos { pos: [0.0, 0.0, 0.0] },
            VertexPos { pos: [1.0, 0.0, 0.0] },
            VertexPos { pos: [0.0, 1.0, 0.0] },
            VertexPos { pos: [1.0, 1.0, 0.0] },
        ];

        let indexes: [u16; 6] = [0, 1, 2, 1, 3, 2];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Visible from both sides.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::Trail); // 0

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
        TrailSegment::new(handle)
    }
}

pub struct TrailSegment {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    corners: [[f32; 3]; 4],
    color: Color,
    fade: [f32; 4],
}

impl TrailSegment {
    fn new(handle: ModelHandle) -> Self {
        Self {
            handle,
            inner: RefCell::new(Inner {
                corners: [[0.0; 3]; 4],
                color: Color([0.0, 0.0, 0.0]),
                fade: [0.0; 4],
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // corners: bottom/tip of the newer sample, bottom/tip of the older sample.
    pub fn set(&self, corners: &[[f32; 3]; 4], color: &Color, fade: &[f32; 4]) {
        let mut inner = self.inner.borrow_mut();
        inner.corners = *corners;
        inner.color = *color;
        inner.fade = *fade;
    }
}

impl Model for TrailSegment {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        let c = &self.inner.borrow().corners;
        Vector3::new(
            (c[0][0] + c[1][0] + c[2][0] + c[3][0]) / 4.0,
            (c[0][1] + c[1][1] + c[2][1] + c[3][1]) / 4.0,
            (c[0][2] + c[1][2] + c[2][2] + c[3][2]) / 4.0,
        )
    }

    fn fill_trail(&self, inst_index: u16) -> InstTrailBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstTrailBuf::fill(&inner.corners, &inner.color, &inner.fade)
    }
}
