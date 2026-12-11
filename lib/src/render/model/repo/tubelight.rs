use std::cell::RefCell;
use std::f32::consts::PI;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{Color, InstGlowBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

const QUADS: usize = 3;

// Light tube or laser: additive glow along the local z axis (z = 0..1),
// see p_glow.wgsl. Scale x is the glow radius at the start, y at the end, z the length.
#[derive(Default)]
pub struct TubeLightParam;

impl TubeLightParam {
    pub fn new() -> Self {
        Self
    }
}

impl ModelFactory for TubeLightParam {
    type Model = TubeLight;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut vertexes = Vec::with_capacity(QUADS * 4);
        let mut indexes: Vec<u16> = Vec::with_capacity(QUADS * 6);

        for i in 0..QUADS {
            let (s, c) = (i as f32 * PI / QUADS as f32).sin_cos();
            let base = vertexes.len() as u16;

            vertexes.push(VertexPos { pos: [-c, -s, 0.0] });
            vertexes.push(VertexPos { pos: [c, s, 0.0] });
            vertexes.push(VertexPos { pos: [-c, -s, 1.0] });
            vertexes.push(VertexPos { pos: [c, s, 1.0] });

            indexes.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
        }

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Visible from both sides.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::Glow); // 0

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
        TubeLight::new(handle)
    }
}

pub struct TubeLight {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: Color,
    glow_param: [f32; 4],
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl TubeLight {
    fn new(handle: ModelHandle) -> Self {
        Self {
            handle,
            inner: RefCell::new(Inner {
                color: Color([0.0, 0.0, 0.0]),
                glow_param: [0.3, 1.0, 0.0, 0.02],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    pub fn set_color(&self, color: &Color) {
        self.inner.borrow_mut().color = *color;
    }

    // core width (fraction of glow radius), glow intensity, white core intensity, end fade length (fraction of length).
    pub fn set_glow_param(&self, glow_param: [f32; 4]) {
        self.inner.borrow_mut().glow_param = glow_param;
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = *scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }
}

impl Model for TubeLight {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        self.inner.borrow().pos
    }

    // Quads around the axis (local z, 0..length), radius scale x at the start, y at the end.
    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != 0 {
            return None;
        }

        let inner = self.inner.borrow();
        let half = inner.scale.z.abs() * 0.5;
        let radius = inner.scale.x.abs().max(inner.scale.y.abs());
        Some((inner.pos + inner.rot * Vector3::new(0.0, 0.0, inner.scale.z * 0.5), (half * half + radius * radius).sqrt()))
    }

    fn fill_glow(&self, inst_index: u16) -> InstGlowBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstGlowBuf::fill(&inner.color, &inner.glow_param, &inner.scale, &inner.rot, &inner.pos)
    }
}
