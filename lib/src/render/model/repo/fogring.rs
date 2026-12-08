use std::cell::Cell;

use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use cgmath::{Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstFogRingBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexData, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Segments of the ring (Beat Saber's Cylinder mesh of MenuFogRing: 32).
const SEGMENTS: u16 = 32;

// Glowing ring around the menu like Beat Saber's MenuFogRing (DefaultMenuEnvironment): a
// cylinder (radius 8 m), its texture (MenuFogRing, imported from Beat Saber, alpha only) added to
// the frame, see p_fogring.wgsl.
pub struct FogRingParam {
    tex_opt: Option<(wgpu::Sampler, wgpu::TextureView)>,
}

impl FogRingParam {
    // tex_opt: the imported texture (menu_fog_ring.tex), else an approximation is generated.
    pub fn new(tex_opt: Option<(wgpu::Sampler, wgpu::TextureView)>) -> Self {
        Self {
            tex_opt,
        }
    }
}

// Without the imported texture: like Beat Saber's MenuFogRing (stored squared, see the importer):
// a thin line around the ring at half the height (u = 0.5), brightest in front (v = 0.5) and
// fading to the back, and a faint vertical stripe in front.
fn generate_ring() -> TexData {
    TexData::generate(256, 256, |u, v| {
        let around = (-((v - 0.5) / 0.22).powi(2)).exp() * 0.95 + 0.05;
        let line = (-((u - 0.5) / 0.08).powi(2)).exp() * around;
        let stripe = 0.1 * (-((v - 0.5) / 0.02).powi(2)).exp();
        let a = line.max(stripe);
        // Squared like the shader (6 = _AlphaMultiplier 2 * light alpha 3), stored / 6.
        (6.0 * a).min(1.0) * a
    })
}

impl ModelFactory for FogRingParam {
    type Model = FogRing;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // pos.x: texture v around the ring (0..1), pos.y: texture u along the height (0..1).

        let mut vertexes = Vec::with_capacity((SEGMENTS as usize + 1) * 2);
        for i in 0..=SEGMENTS {
            let v = i as f32 / SEGMENTS as f32;
            vertexes.push(VertexPos { pos: [v, 0.0, 0.0] });
            vertexes.push(VertexPos { pos: [v, 1.0, 0.0] });
        }

        let mut indexes: Vec<u16> = Vec::with_capacity(SEGMENTS as usize * 6);
        for i in 0..SEGMENTS {
            let b = i * 2;
            indexes.extend_from_slice(&[b, b + 2, b + 1, b + 2, b + 3, b + 1]);
        }

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Beat Saber: _CullMode 0.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::FogRing); // 0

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
            let (sampler, view) = self.tex_opt.unwrap_or_else(|| generate_ring().upload_repeat(&output_device));
            texture.set_texture(&sampler, &view);
        }

        FogRing {
            handle,
            color: Cell::new([0.0; 4]),
        }
    }
}

pub struct FogRing {
    handle: ModelHandle,
    color: Cell<[f32; 4]>,
}

impl FogRing {
    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(0, visible);
    }

    // _Color of the material: rgb (linear), alpha (Beat Saber: set by InstancedMaterialLightWithId).
    pub fn set_color(&self, color: [f32; 4]) {
        self.color.set(color);
    }
}

impl Model for FogRing {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        Vector3::zero()
    }

    fn fill_fog_ring(&self, inst_index: u16) -> InstFogRingBuf {
        assert!(inst_index == 0);

        InstFogRingBuf {
            color: self.color.get(),
        }
    }
}
