// Sprite of the player platform lit by a light, e.g. the feet icon (Beat Saber: SpriteRenderer
// with the material NoGlowNoFogSprite, Custom/CustomParticles MAIN_TEXTURE SQUARE_ALPHA
// VERTEX_COLOR, and SpriteLightWithId).
//
// Beat Saber's shader: a = (vertex alpha * _Color.a * _AlphaMultiplier * texture alpha)^2,
// rgb = _Color * vertex color * a. Drawn with the premultiplied alpha blending of the custom
// sabers (see pn_customsaber.wgsl, mask texture mode): the texture is squared when it is
// uploaded and the alpha of the color is squared, so a = (alpha * texture)^2.
//
// The sprites of the menu logo (material AfterGeometrySprite: blend One One, _WHITEBOOSTTYPE_ALWAYS)
// are added to the frame: rgb = color * a + a^2 * _BaseColorBoost - threshold (clamped), see the
// additive mode of pn_customsaber.wgsl.

use std::cell::RefCell;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstCustomSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexData, VertexPosNormalExt, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

pub struct SpriteLightParam {
    texture: TexData, // Alpha (R8), not squared yet.
    size: [f32; 2], // [m], local xz plane (Unity: xy)
    pivot: [f32; 2], // 0..1
}

impl SpriteLightParam {
    pub fn new(texture: TexData, size: [f32; 2], pivot: [f32; 2]) -> Self {
        Self { texture, size, pivot }
    }
}

// Quad of the sprite in the local xz plane, the pivot at the origin. Unity's texture rows start at
// the bottom, so v goes up like Unity's uv.
fn quad(size: [f32; 2], pivot: [f32; 2]) -> [VertexPosNormalExt; 4] {
    let x0 = -pivot[0] * size[0];
    let x1 = (1.0 - pivot[0]) * size[0];
    let z0 = -pivot[1] * size[1];
    let z1 = (1.0 - pivot[1]) * size[1];
    let v = |x: f32, z: f32, u: f32, w: f32| VertexPosNormalExt { pos: [x, 0.0, z], normal: [0.0, -1.0, 0.0], uv0: [u, w], uv1: [u, w], color: [255; 4] };

    [v(x0, z0, 0.0, 0.0), v(x1, z0, 1.0, 0.0), v(x1, z1, 1.0, 1.0), v(x0, z1, 0.0, 1.0)]
}

// The texture alpha squared (SQUARE_ALPHA), on every mip level.
pub fn square_texture(texture: &TexData) -> TexData {
    TexData {
        width: texture.width,
        height: texture.height,
        mip_count: texture.mip_count,
        data: texture.data.iter().map(|&v| {
            let a = v as f32 / 255.0;
            (a * a * 255.0).round() as u8
        }).collect(),
    }
}

impl ModelFactory for SpriteLightParam {
    type Model = SpriteLight;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("SpriteLight needs its size, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = quad(self.size, self.pivot);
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
            let (sampler, view) = square_texture(&self.texture).upload(&output_device);
            texture.set_texture(&sampler, &view);
        }

        SpriteLight {
            handle,
            inner: RefCell::new(Inner {
                color: [1.0; 4],
                additive: false,
                boost: [0.0, 0.0],
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct SpriteLight {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4], // rgb (linear), alpha (not squared)
    additive: bool, // Blend One One with the white boost
    boost: [f32; 2], // _BaseColorBoost, threshold
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl SpriteLight {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // Color of the sprite renderer: rgb (linear), alpha (the vertex alpha of Beat Saber).
    pub fn set_color(&self, color: [f32; 4]) {
        self.inner.borrow_mut().color = color;
    }

    // Added to the frame with the white boost (_BaseColorBoost, threshold), otherwise premultiplied.
    pub fn set_blend(&self, additive: bool, boost: [f32; 2]) {
        let mut inner = self.inner.borrow_mut();
        inner.additive = additive;
        inner.boost = boost;
    }

    pub fn set_transform(&self, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for SpriteLight {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);
        self.inner.borrow().pos
    }

    fn fill_custom_saber(&self, inst_index: u16) -> InstCustomSaberBuf {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        let c = inner.color;
        let a = c[3].clamp(0.0, 1.0);

        // Not lit, no matcap, mask texture, not opaque; additive: the white boost in x, y and mode 2.
        let params = if inner.additive { [inner.boost[0], inner.boost[1], 2.0, 0.0] } else { [0.0, 0.0, 1.0, 0.0] };
        InstCustomSaberBuf::fill([c[0], c[1], c[2], a * a], params, [1.0, 1.0, 0.0, 0.0], &inner.rot, &inner.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quad_around_pivot() {
        let q = quad([2.0, 1.0], [0.5, 0.0]);
        assert_eq!(q[0].pos, [-1.0, 0.0, 0.0]);
        assert_eq!(q[2].pos, [1.0, 0.0, 1.0]);
        assert_eq!(q[2].uv0, [1.0, 1.0]);
    }

    #[test]
    fn squared_alpha() {
        let t = TexData { width: 2, height: 1, mip_count: 1, data: vec![255, 128] };
        assert_eq!(square_texture(&t).data, vec![255, 64]);
    }
}
