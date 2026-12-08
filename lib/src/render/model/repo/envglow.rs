use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstEnvGlowBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexData, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Flags of the shader (see p_envglow.wgsl).
pub const ENVGLOW_ALPHA_WIDTH: u32 = 1;
pub const ENVGLOW_SQUARE_ALPHA: u32 = 2;
pub const ENVGLOW_BILLBOARD: u32 = 4;
pub const ENVGLOW_WHITE_BOOST: u32 = 8;

// Static values of a baked glow (Beat Saber: Parametric3SliceSpriteController, its material).
#[derive(Clone, Copy)]
pub struct EnvGlowShape {
    pub size: [f32; 4], // _SizeParams: half width, length, center, length of the caps
    pub shape: [f32; 4], // _StartWidth, _EndWidth, _AlphaStart, _AlphaEnd
    pub param: [f32; 4], // _CapUVSize, texture v offset, texture v scale, flags
    pub fog: [f32; 4], // _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset
}

// Baked glow of a light tube of the environment (see p_envglow.wgsl). The texture (the glow
// textures of the environment stacked in v) is set by the first model of a registry.
pub struct EnvGlowParam {
    shape: EnvGlowShape,
    tex_opt: Option<Rc<TexData>>,
}

impl EnvGlowParam {
    pub fn new(shape: EnvGlowShape, tex_opt: Option<Rc<TexData>>) -> Self {
        Self {
            shape,
            tex_opt,
        }
    }
}

impl ModelFactory for EnvGlowParam {
    type Model = EnvGlow;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Beat Saber: Parametric3SliceSpriteController.CreateMesh, the texture v in z.

        let vertexes = [
            VertexPos { pos: [-1.0, 0.0, 0.0] },
            VertexPos { pos: [1.0, 0.0, 0.0] },
            VertexPos { pos: [-1.0, 0.0, 0.25] },
            VertexPos { pos: [1.0, 0.0, 0.25] },
            VertexPos { pos: [-1.0, 1.0, 0.75] },
            VertexPos { pos: [1.0, 1.0, 0.75] },
            VertexPos { pos: [-1.0, 1.0, 1.0] },
            VertexPos { pos: [1.0, 1.0, 1.0] },
        ];

        let indexes: [u16; 18] = [0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4, 4, 5, 6, 5, 7, 6];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Visible from both sides.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::EnvGlow); // 0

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
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            let (sampler, view) = match &self.tex_opt {
                Some(tex) => tex.upload(&output_device),
                None => TexData::generate(1, 1, |_, _| 0.0).upload(&output_device),
            };

            texture.set_texture(&sampler, &view);
        }

        EnvGlow::new(self, handle)
    }
}

pub struct EnvGlow {
    handle: ModelHandle,
    shape: EnvGlowShape,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4],
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvGlow {
    fn new(param: EnvGlowParam, handle: ModelHandle) -> Self {
        Self {
            handle,
            shape: param.shape,
            inner: RefCell::new(Inner {
                color: [0.0; 4],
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

    // rgb (linear), alpha (Beat Saber: Parametric3SliceSpriteController.Refresh, alpha times
    // alphaMultiplier, at least minAlpha).
    pub fn set_color(&self, color: [f32; 4]) {
        self.inner.borrow_mut().color = color;
    }

    // Origin of the sprite and rotation (its axis is the local z axis).
    pub fn set_transform(&self, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for EnvGlow {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        self.inner.borrow().pos
    }

    fn fill_env_glow(&self, inst_index: u16) -> InstEnvGlowBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstEnvGlowBuf {
            color: inner.color,
            size: self.shape.size,
            shape: self.shape.shape,
            param: self.shape.param,
            fog: self.shape.fog,
            rot: inner.rot.into(),
            pos: inner.pos.into(),
        }
    }
}
