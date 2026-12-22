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
    pub trim: [f32; 2], // Part of the start, end cap which is not drawn (see glow_tex_trims())
}

// Mip levels for which the trimmed caps are exact (trilinear filtering: up to level 3, sprites
// wider than about 8 pixels). The parts of smaller sprites outside of the trimmed caps are at
// most a few pixels of the faint ends of the caps.
const TRIM_MIPS: u32 = 4;

// Texture v (of each texture in the stacked glow textures, count of them) below and above which
// the texture is zero in the mip levels 0..TRIM_MIPS, including bilinear filtering: (start, end).
// (0, 1) if nothing can be trimmed.
pub fn glow_tex_trims(tex: &TexData, count: u32) -> Vec<[f32; 2]> {
    let mut trims = vec![[1.0f32, 0.0f32]; count as usize];
    if count == 0 {
        return trims;
    }

    let mut offset = 0usize;
    for mip in 0..tex.mip_count {
        let width = (tex.width >> mip).max(1) as usize;
        let height = (tex.height >> mip).max(1) as usize;
        let len = width * height;

        if mip < TRIM_MIPS && height % count as usize == 0 && height / count as usize >= 2 && let Some(data) = tex.data.get(offset..offset + len) {
            let rows = height / count as usize;

            for (index, trim) in trims.iter_mut().enumerate() {
                let nonzero = |row: usize| data[(index * rows + row) * width..(index * rows + row + 1) * width].iter().any(|value| *value != 0);

                if let (Some(first), Some(last)) = ((0..rows).find(|row| nonzero(*row)), (0..rows).rev().find(|row| nonzero(*row))) {
                    // Bilinear: v up to the center of the row before the first nonzero row only
                    // samples zero rows (and the same at the end).
                    trim[0] = trim[0].min((first as f32 - 0.5) / rows as f32);
                    trim[1] = trim[1].max((last as f32 + 1.5) / rows as f32);
                }
            }
        } else if mip < TRIM_MIPS {
            // Unexpected layout: nothing is trimmed.
            return vec![[0.0, 1.0]; count as usize];
        }

        offset += len;
    }

    trims.into_iter().map(|[start, end]| if start <= end { [start.max(0.0), end.min(1.0)] } else { [0.0, 1.0] }).collect()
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
    collision_opt: Option<f32>, // Collision length from the origin of the sprite [m]
    width_end_opt: Option<f32>, // widthEnd set by a float FX event (else the one of the scene)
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
                collision_opt: None,
                width_end_opt: None,
            }),
        }
    }

    // Parametric3SliceSpriteController with useCollision: the length min(collisionLength, length),
    // the end alpha Lerp(alphaStart, alphaEnd, InverseLerp(0, length, that length)). None: no
    // collision (the whole sprite).
    pub fn set_collision(&self, length_opt: Option<f32>) {
        self.inner.borrow_mut().collision_opt = length_opt;
    }

    // widthEnd of the sprite (Parametric3SliceSpriteWidthEndFloatFxEffectTarget), None: the one
    // of the scene.
    pub fn set_width_end(&self, width_end_opt: Option<f32>) {
        self.inner.borrow_mut().width_end_opt = width_end_opt;
    }

    // _SizeParams and the shape (_EndWidth, _AlphaEnd) with the collision.
    fn collided_shape(&self, inner: &Inner) -> ([f32; 4], [f32; 4]) {
        let mut size = self.shape.size;
        let mut shape = self.shape.shape;
        if let Some(width_end) = inner.width_end_opt {
            shape[1] = width_end;
        }
        if let Some(length) = inner.collision_opt {
            let full = size[1];
            let cut = length.max(0.0).min(full);
            size[1] = cut;
            let t = if full > 0.0 { cut / full } else { 1.0 };
            shape[3] = shape[2] + (shape[3] - shape[2]) * t;
        }
        (size, shape)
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

    // The sprite (see the vertex shader of p_envglow.wgsl): along the axis from -center * length
    // to (1 - center) * length, the caps half of their length beyond, as wide as the widest row
    // (also as billboard, turned around the axis).
    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != 0 {
            return None;
        }

        let inner = self.inner.borrow();
        let (size, shape) = self.collided_shape(&inner);
        let [half_width, length, center, cap_length] = size;
        let [width_start, width_end, _, _] = shape;
        let cap_end = (width_start + (width_end - width_start) * 1.3333).max(width_end * 0.01);
        let cap_start = (width_end + (width_start - width_end) * 1.3333).max(width_start * 0.01);
        let width = half_width.abs() * width_start.abs().max(width_end.abs()).max(cap_start.abs()).max(cap_end.abs());

        let start = -center * length - cap_length.abs() * 0.5;
        let end = (1.0 - center) * length + cap_length.abs() * 0.5;
        let half = (end - start).abs() * 0.5;

        let mid = inner.pos + inner.rot * Vector3::new(0.0, 0.0, (start + end) * 0.5);
        Some((mid, (half * half + width * width).sqrt()))
    }

    fn fill_env_glow(&self, inst_index: u16) -> InstEnvGlowBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        let (size, shape) = self.collided_shape(&inner);
        InstEnvGlowBuf {
            color: inner.color,
            size,
            shape,
            param: self.shape.param,
            fog: self.shape.fog,
            rot: inner.rot.into(),
            pos: inner.pos.into(),
            trim: self.shape.trim,
        }
    }
}
