use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, InstFakeGlowBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, OBSTACLE_GLOW_TEXTURE, Submesh, VertexPosNormal, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

use super::obstacle_glow_texture;

// Glowing rectangle of the player platform (Beat Saber: RectangleFakeGlow with
// Custom/ParametricBoxFakeGlow and the texture ObstacleFakeGlow): like one side of the fake glow of
// the walls (see pn_obstacleglow.wgsl), in the local xz plane (Unity: xy).
static VERTEXES: LazyLock<Box<[VertexPosNormal]>> = LazyLock::new(|| {
    const GRID: [f32; 4] = [-1.5, -0.5, 0.5, 1.5];

    let mut vertexes = Vec::with_capacity(16);
    for i in 0..4 {
        for j in 0..4 {
            vertexes.push(VertexPosNormal { pos: [GRID[i], 0.0, GRID[j]], normal: [i as f32 / 3.0, j as f32 / 3.0, 0.0] });
        }
    }

    vertexes.into_boxed_slice()
});

fn indexes() -> Vec<u16> {
    let mut indexes = Vec::new();
    for i in 0..3u16 {
        for j in 0..3u16 {
            if i == 1 && j == 1 {
                continue; // The middle is transparent.
            }
            let v = |di: u16, dj: u16| (i + di) * 4 + j + dj;
            indexes.extend_from_slice(&[v(0, 0), v(1, 0), v(1, 1), v(0, 0), v(1, 1), v(0, 1)]);
        }
    }
    indexes
}

pub struct RectGlowParam {
    models_opt: Option<Rc<BsModels>>,
}

impl RectGlowParam {
    pub fn new(models_opt: Option<Rc<BsModels>>) -> Self {
        Self { models_opt }
    }
}

impl ModelFactory for RectGlowParam {
    type Model = RectGlow;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let indexes = indexes();
        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None;
        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::ObstacleGlow);

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&VERTEXES),
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&indexes),
            usage: BufferUsages::INDEX,
        });

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormal, Box::from([submesh]))
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            let (sampler, view) = self.models_opt.as_ref().and_then(|models| models.get_texture(OBSTACLE_GLOW_TEXTURE, &output_device)).unwrap_or_else(|| {
                obstacle_glow_texture().upload(&output_device)
            });

            texture.set_texture(&sampler, &view);
        }

        RectGlow {
            handle,
            inner: RefCell::new(Inner {
                color: [1.0; 4],
                size: [0.5, 0.0, 0.5, 0.05],
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct RectGlow {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4], // rgb (linear), alpha
    size: [f32; 4], // half size x, 0, half size z, half edge size (_SizeParams)
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl RectGlow {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    pub fn set_color(&self, color: [f32; 4]) {
        self.inner.borrow_mut().color = color;
    }

    // half_size: in the local xz plane, half_edge: half edge size of the glow.
    pub fn set_transform(&self, half_size: [f32; 2], half_edge: f32, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.size = [half_size[0], 0.0, half_size[1], half_edge];
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for RectGlow {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);
        self.inner.borrow().pos
    }

    fn fill_fake_glow(&self, inst_index: u16) -> InstFakeGlowBuf {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        InstFakeGlowBuf::fill(&inner.color, &inner.size, &inner.rot, &inner.pos)
    }
}
