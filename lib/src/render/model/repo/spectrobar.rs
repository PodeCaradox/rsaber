// Bar of a spectrogram with Custom/UnlitSpectrogram (Beat Saber's Interscope and LinkinPark): an
// alpha blended quad in the local xz plane (1 x 1 m, x from -0.5 to 0.5, z from 0 to 1, so its
// height grows from the inner edge). Drawn with the transparent mode of pn_customsaber.wgsl
// (premultiplied alpha, bloom fog): rgb = _Color, alpha = _Color.a, faded by the fog.

use std::cell::RefCell;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstCustomSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexData, VertexPosNormalExt, VertexShaderType, get_default_primitive_state, quad_bounds};
use crate::ui::UIManagerRc;

pub struct SpectroBarParam;

impl ModelFactory for SpectroBarParam {
    type Model = SpectroBar;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let v = |x: f32, z: f32| VertexPosNormalExt { pos: [x, 0.0, z], normal: [0.0, 0.0, 1.0], uv0: [0.5, 0.5], uv1: [0.5, 0.5], color: [255; 4] };
        let vertexes = [v(-0.5, 0.0), v(0.5, 0.0), v(0.5, 1.0), v(-0.5, 1.0)];
        let indexes: [u16; 6] = [0, 1, 2, 0, 2, 3];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None;
        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::CustomSaberBlend);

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

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, Box::from([submesh]))
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            // White mask (the bars have no texture).
            let white = TexData { width: 1, height: 1, mip_count: 1, data: vec![255] };
            let (sampler, view) = white.upload(&output_device);
            texture.set_texture(&sampler, &view);
        }

        SpectroBar {
            handle,
            inner: RefCell::new(Inner {
                color: [0.0; 4],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct SpectroBar {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4],
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl SpectroBar {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // pos: center of the inner edge; size: [length along the edge, height]; rot: local x along the
    // edge, local z towards the outer edge.
    pub fn set(&self, color: [f32; 4], size: [f32; 2], rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.color = color;
        inner.scale = Vector3::new(size[0], 1.0, size[1]);
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for SpectroBar {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        Some(quad_bounds([inner.scale.x, inner.scale.z], Vector3::new(0.0, 0.0, inner.scale.z * 0.5), &inner.rot, &inner.pos))
    }

    fn fill_custom_saber(&self, inst_index: u16) -> InstCustomSaberBuf {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        // params: unlit, no matcap, mask texture (white), transparent.
        InstCustomSaberBuf::fill_scaled(inner.color, [0.0, 0.0, 1.0, 0.0], [1.0, 1.0, 0.0, 0.0], &inner.scale, &inner.rot, &inner.pos)
    }
}
