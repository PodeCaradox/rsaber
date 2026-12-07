// Burn marks of the sabers on the floor like in Beat Saber, see p_burnmark.wgsl: a quad lying on
// the floor, either the area with the texture of the burn marks (SaberBurnMarkArea, the texture
// is rendered by render::burnmark) or the glow where a saber touches the floor (the particles of
// SaberBurnMarkSparkles with the material SaberBurnMarkCenter).

use std::cell::RefCell;

use cgmath::{Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{AddressMode, BufferUsages, FilterMode, TextureView};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstBurnMarkBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

pub struct BurnMarkQuadParam {
    texture: TextureView,
}

impl BurnMarkQuadParam {
    // texture: burn marks, see render::burnmark::BurnMarkShared.
    pub fn new(texture: &TextureView) -> Self {
        Self {
            texture: texture.clone(),
        }
    }
}

impl ModelFactory for BurnMarkQuadParam {
    type Model = BurnMarkQuad;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Quad in the xy plane (on the floor), corners -0.5..0.5.

        let vertexes = [
            VertexPos { pos: [-0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, -0.5, 0.0] },
            VertexPos { pos: [0.5, 0.5, 0.0] },
            VertexPos { pos: [-0.5, 0.5, 0.0] },
        ];

        let indexes: [u16; 6] = [0, 1, 2, 0, 2, 3];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None;

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::BurnMark); // 0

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

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::BurnMark(burn_mark) = inst_sh_impl && !burn_mark.has_texture() {
                // Beat Saber: render texture, bilinear.

                let sampler = output_device.create_sampler(&OutputSamplerDesc {
                    address_mode_u: AddressMode::ClampToEdge,
                    address_mode_v: AddressMode::ClampToEdge,
                    address_mode_w: AddressMode::ClampToEdge,
                    mag_filter: FilterMode::Linear,
                    min_filter: FilterMode::Linear,
                    ..Default::default()
                });

                burn_mark.set_texture(&sampler, &self.texture);
            }
        }

        BurnMarkQuad {
            handle,
            inner: RefCell::new(Inner {
                pos: Vector3::zero(),
                mode: 0.0,
                size: [1.0, 1.0],
                color: [0.0; 4],
            }),
        }
    }
}

pub struct BurnMarkQuad {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    pos: Vector3<f32>,
    mode: f32,
    size: [f32; 2],
    color: [f32; 4],
}

impl BurnMarkQuad {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // pos: center on the floor, mode: BURNMARK_MODE_*, size: [m], color: rgb and alpha (glow).
    pub fn set(&self, pos: &Vector3<f32>, mode: f32, size: &[f32; 2], color: &[f32; 4]) {
        let mut inner = self.inner.borrow_mut();
        inner.pos = *pos;
        inner.mode = mode;
        inner.size = *size;
        inner.color = *color;
    }
}

impl Model for BurnMarkQuad {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        self.inner.borrow().pos
    }

    fn fill_burn_mark(&self, _inst_index: u16) -> InstBurnMarkBuf {
        let inner = self.inner.borrow();
        InstBurnMarkBuf::fill(&inner.pos, inner.mode, &inner.size, &inner.color)
    }
}
