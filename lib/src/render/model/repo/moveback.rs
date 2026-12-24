use std::cell::Cell;

use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use cgmath::Vector3;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstFogRingBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Beat Saber (MoveBackWall): position of the wall in front of the player and _fadeInRegion.
pub const MOVE_BACK_WALL_Z: f32 = 1.2; // [m]
const MOVE_BACK_WALL_HEIGHT: f32 = 1.5; // [m] Center
const MOVE_BACK_FADE_IN_REGION: f32 = 0.6; // [m]

// MoveBackWall.Update: alpha for the position of the head along the track, 0: not visible.
pub fn move_back_alpha(head_z: f32) -> f32 {
    (1.0 - (head_z - MOVE_BACK_WALL_Z).abs() / MOVE_BACK_FADE_IN_REGION).max(0.0)
}

// Wall which tells the player to move back, see p_moveback.wgsl. Needs the imported texture
// (move_back.tex).
pub struct MoveBackWallParam {
    tex: (wgpu::Sampler, wgpu::TextureView),
}

impl MoveBackWallParam {
    pub fn new(tex: (wgpu::Sampler, wgpu::TextureView)) -> Self {
        Self {
            tex,
        }
    }
}

impl ModelFactory for MoveBackWallParam {
    type Model = MoveBackWall;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = [[-0.5, 0.0, -0.5], [0.5, 0.0, -0.5], [-0.5, 0.0, 0.5], [0.5, 0.0, 0.5]].map(|pos| VertexPos { pos });
        let indexes: [u16; 6] = [0, 1, 2, 1, 3, 2];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Beat Saber: _CullMode 0.

        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::MoveBack); // 0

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

        MoveBackWall {
            handle,
            alpha: Cell::new(0.0),
        }
    }
}

pub struct MoveBackWall {
    handle: ModelHandle,
    alpha: Cell<f32>,
}

impl MoveBackWall {
    // head_z: position of the head along the track [m].
    pub fn update(&self, head_z: f32) {
        let alpha = move_back_alpha(head_z);
        self.alpha.set(alpha);

        if self.handle.get_visible(0) != (alpha > 0.0) {
            self.handle.set_visible(0, alpha > 0.0);
        }
    }
}

impl Model for MoveBackWall {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        Vector3::new(0.0, MOVE_BACK_WALL_Z, MOVE_BACK_WALL_HEIGHT)
    }

    fn fill_fog_ring(&self, inst_index: u16) -> InstFogRingBuf {
        assert!(inst_index == 0);

        // Same layout as the fog ring: one vec4.
        InstFogRingBuf {
            color: [self.alpha.get(), 0.0, 0.0, 0.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_back_fades_in() {
        assert_eq!(move_back_alpha(0.0), 0.0);
        assert_eq!(move_back_alpha(0.6), 0.0);
        assert!((move_back_alpha(0.9) - 0.5).abs() < 1.0e-5);
        assert_eq!(move_back_alpha(1.2), 1.0);
        assert!((move_back_alpha(1.5) - 0.5).abs() < 1.0e-5); // Also behind the wall.
    }
}
