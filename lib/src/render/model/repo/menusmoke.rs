use std::cell::Cell;

use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use cgmath::{Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstFogRingBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// One particle of the menu smoke like Beat Saber's BigSmokePS (MenuEnvironmentCore): a large cube
// with the imported texture SmokeParticle, added to the frame, see p_menusmoke.wgsl and
// scene/repo/menu.rs (MenuSmoke, the particle system).
pub struct MenuSmokeParam {
    tex: (wgpu::Sampler, wgpu::TextureView),
}

impl MenuSmokeParam {
    // tex: the imported texture (menu_smoke.tex). Without it there is no smoke.
    pub fn new(tex: (wgpu::Sampler, wgpu::TextureView)) -> Self {
        Self {
            tex,
        }
    }
}

impl ModelFactory for MenuSmokeParam {
    type Model = MenuSmokeCube;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Unity's default Cube: 6 faces, uv 0..1 on every face. pos.xy: uv, pos.z: face.

        let mut vertexes = Vec::with_capacity(24);
        let mut indexes: Vec<u16> = Vec::with_capacity(36);
        for face in 0..6u16 {
            let b = face * 4;
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                vertexes.push(VertexPos { pos: [u, v, face as f32] });
            }
            indexes.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
        }

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Beat Saber: _CullMode 0 (seen from inside).

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::MenuSmoke); // 0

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

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            texture.set_texture(&self.tex.0, &self.tex.1);
        }

        MenuSmokeCube {
            handle,
            param: Cell::new([0.0; 4]),
        }
    }
}

pub struct MenuSmokeCube {
    handle: ModelHandle,
    param: Cell<[f32; 4]>,
}

impl MenuSmokeCube {
    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(0, visible);
    }

    // rotation: around the forward axis [rad], size [m], alpha: vertex color alpha of the particle.
    pub fn set(&self, rotation: f32, size: f32, alpha: f32) {
        self.param.set([rotation, size, alpha, 0.0]);
    }
}

impl Model for MenuSmokeCube {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        Vector3::zero()
    }

    fn fill_fog_ring(&self, inst_index: u16) -> InstFogRingBuf {
        assert!(inst_index == 0);

        // Same layout as the fog ring: one vec4.
        InstFogRingBuf {
            color: self.param.get(),
        }
    }
}
