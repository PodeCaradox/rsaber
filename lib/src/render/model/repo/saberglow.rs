use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, Color, InstFakeGlowBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, SABER_DIR, SABER_GLOW_TEXTURE, Submesh, TexData, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Beat Saber: SetSaberFakeGlowColor._tintColor.a (the color is the saber color).
const ALPHA: f32 = 0.50196;

// The fake glows of Beat Saber's saber (BasicSaberModel: FakeGlow0, FakeGlow1 with
// Parametric3SliceSpriteController), active without bloom post-processing.
#[derive(Clone, Copy)]
pub enum SaberGlowType {
    Blade, // Along the blade.
    Handle, // Small glow at the end of the handle.
}

impl SaberGlowType {
    // Origin along the saber [m] and _SizeParams: half width (width * _widthMultiplier), length,
    // center, length of the caps (2 * width * _widthMultiplier), see p_saberglow.wgsl.
    fn get_origin_size(&self) -> (f32, [f32; 4]) {
        match self {
            SaberGlowType::Blade => (1.0, [0.1, 1.0, 1.0, 0.2]), // width 1, _widthMultiplier 0.1, length 1, center 1
            SaberGlowType::Handle => (-0.17, [0.085, 0.0, 1.0, 0.17]), // width 1.7, _widthMultiplier 0.05, length 0, center 1
        }
    }
}

pub struct SaberGlowParam {
    glow_type: SaberGlowType,
    color: Color, // Linear
    models_opt: Option<Rc<BsModels>>,
}

impl SaberGlowParam {
    pub fn new(glow_type: SaberGlowType, color: &Color) -> Self {
        Self {
            glow_type,
            color: *color,
            models_opt: None,
        }
    }

    // Use the imported texture of Beat Saber, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }
}

impl ModelFactory for SaberGlowParam {
    type Model = SaberGlow;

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
        primitive_state.cull_mode = None; // Billboard.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::SaberGlow); // 0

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
        // The texture of Beat Saber (LaserGlowSprite1) or a similar one.

        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            let (sampler, view) = self.models_opt.as_ref().and_then(|models| models.get_texture(SABER_GLOW_TEXTURE, &output_device)).unwrap_or_else(|| {
                generate_texture().upload(&output_device)
            });

            texture.set_texture(&sampler, &view);
        }

        SaberGlow::new(self, handle)
    }
}

// Like LaserGlowSprite1 (64 x 128): a glow across the sprite, the caps are half circles.
fn generate_texture() -> TexData {
    TexData::generate(64, 128, |u, v| {
        let x = (u - 0.5) * 64.0;
        let y = (0.22 - v).max(v - 0.78).max(0.0) * 128.0;
        let d = (x * x + y * y).sqrt() / 32.0;

        (-(d - 0.12).max(0.0) / 0.3).exp() * ((1.0 - d) / 0.2).clamp(0.0, 1.0)
    })
}

pub struct SaberGlow {
    handle: ModelHandle,
    color: [f32; 4],
    origin: f32,
    size: [f32; 4],
    inner: RefCell<Inner>,
}

struct Inner {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
}

impl SaberGlow {
    fn new(param: SaberGlowParam, handle: ModelHandle) -> Self {
        let (origin, size) = param.glow_type.get_origin_size();
        let color = param.color;

        Self {
            handle,
            color: [color.0[0], color.0[1], color.0[2], ALPHA],
            origin,
            size,
            inner: RefCell::new(Inner {
                pos: Vector3::zero(),
                rot: Quaternion::one(),
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // Pose of the saber.
    pub fn set_pose(&self, pos: &Vector3<f32>, rot: &Quaternion<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.pos = *pos;
        inner.rot = *rot;
    }

    fn get_origin(&self, inner: &Inner) -> Vector3<f32> {
        inner.pos + inner.rot * SABER_DIR * self.origin
    }
}

impl Model for SaberGlow {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        // Middle of the sprite.

        let inner = self.inner.borrow();
        self.get_origin(&inner) + inner.rot * SABER_DIR * ((0.5 - self.size[2]) * self.size[1])
    }

    fn fill_fake_glow(&self, inst_index: u16) -> InstFakeGlowBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstFakeGlowBuf::fill(&self.color, &self.size, &inner.rot, &self.get_origin(&inner))
    }
}
