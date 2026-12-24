// Textured particle of an environment (Beat Saber: Custom/CustomParticles with MAIN_TEXTURE,
// SQUARE_ALPHA, VERTEX_COLOR, blend One One): a quad in the local xz plane (Unity: xy) of
// 1 x 1 m around its center, scaled per particle. Drawn with the additive mode of
// pn_customsaber.wgsl like the sprites of the menu logo:
// a = (alpha * texture)^2, rgb = color * a + a^2 * _BaseColorBoost - threshold.
//
// Models of one type share their mesh and texture, so each texture of an environment has its own
// slot (model type). All particles of a slot are drawn instanced.

use std::cell::RefCell;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstCustomSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, ModelRegistry, Submesh, TexData, VertexPosNormalExt, VertexShaderType, get_default_primitive_state, draws_nothing, quad_bounds, square_texture};
use crate::ui::UIManagerRc;

pub const TEX_PARTICLE_SLOTS: usize = 4;

pub struct TexParticleParam<'a, const SLOT: usize> {
    texture: &'a TexData, // Alpha (R8), not squared yet; uploaded with the first model of the slot.
}

impl<'a, const SLOT: usize> TexParticleParam<'a, SLOT> {
    pub fn new(texture: &'a TexData) -> Self {
        Self { texture }
    }
}

fn quad() -> [VertexPosNormalExt; 4] {
    let v = |x: f32, z: f32, u: f32, w: f32| VertexPosNormalExt { pos: [x, 0.0, z], normal: [0.0, -1.0, 0.0], uv0: [u, w], uv1: [u, w], color: [255; 4] };
    [v(-0.5, -0.5, 0.0, 0.0), v(0.5, -0.5, 1.0, 0.0), v(0.5, 0.5, 1.0, 1.0), v(-0.5, 0.5, 0.0, 1.0)]
}

impl<const SLOT: usize> ModelFactory for TexParticleParam<'_, SLOT> {
    type Model = TexParticle<SLOT>;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = quad();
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
            let (sampler, view) = square_texture(self.texture).upload(&output_device);
            texture.set_texture(&sampler, &view);
        }

        TexParticle {
            handle,
            inner: RefCell::new(Inner {
                color: [0.0; 4],
                boost: [0.0, 0.0],
                st: [1.0, 1.0, 0.0, 0.0],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct TexParticle<const SLOT: usize> {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4], // rgb (linear), alpha (not squared)
    boost: [f32; 2], // _BaseColorBoost, threshold
    st: [f32; 4], // Texture scale, offset (frame of the texture sheet)
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl<const SLOT: usize> Model for TexParticle<SLOT> {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        Some(quad_bounds([inner.scale.x, inner.scale.z], Vector3::zero(), &inner.rot, &inner.pos))
    }

    fn draws_nothing(&self, inst_index: u16) -> bool {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        draws_nothing(inner.color[3], true, inner.boost)
    }

    fn fill_custom_saber(&self, inst_index: u16) -> InstCustomSaberBuf {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        let c = inner.color;
        let a = c[3].clamp(0.0, 1.0);
        InstCustomSaberBuf::fill_scaled([c[0], c[1], c[2], a * a], [inner.boost[0], inner.boost[1], 2.0, 0.0], inner.st, &inner.scale, &inner.rot, &inner.pos)
    }
}

// One particle, independent of the slot.
pub trait TexParticleDyn {
    fn set_visible(&self, visible: bool);
    // color: rgb (linear), alpha; size: [width, height] of the quad (local x, z).
    fn set(&self, color: [f32; 4], boost: [f32; 2], st: [f32; 4], size: [f32; 2], rot: &Quaternion<f32>, pos: &Vector3<f32>);
}

impl<const SLOT: usize> TexParticleDyn for TexParticle<SLOT> {
    fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    fn set(&self, color: [f32; 4], boost: [f32; 2], st: [f32; 4], size: [f32; 2], rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.color = color;
        inner.boost = boost;
        inner.st = st;
        inner.scale = Vector3::new(size[0], 1.0, size[1]);
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

// A particle of the given slot (0..TEX_PARTICLE_SLOTS), None for other slots.
pub fn create_tex_particle(model_reg: &mut ModelRegistry, slot: usize, texture: &TexData) -> Option<std::rc::Rc<dyn TexParticleDyn>> {
    let model: std::rc::Rc<dyn TexParticleDyn> = match slot {
        0 => model_reg.create(TexParticleParam::<0>::new(texture)) as std::rc::Rc<dyn TexParticleDyn>,
        1 => model_reg.create(TexParticleParam::<1>::new(texture)) as std::rc::Rc<dyn TexParticleDyn>,
        2 => model_reg.create(TexParticleParam::<2>::new(texture)) as std::rc::Rc<dyn TexParticleDyn>,
        3 => model_reg.create(TexParticleParam::<3>::new(texture)) as std::rc::Rc<dyn TexParticleDyn>,
        _ => return None,
    };
    model.set_visible(false);
    Some(model)
}
