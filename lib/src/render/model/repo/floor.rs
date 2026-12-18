use std::cell::RefCell;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{Color, InstGridBuf, TexData, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

const POS: f32 = 0.5;

// Point light of Beat Saber's menu floor with the default menu lights (FreePlayMenuLightsPreset
// light id 1: MenuEnvLight3 (0.204, 0.333, 0.416), intensity 1; MaterialLightWithId of
// BasicMenuGround: rgb * alpha * _colorMultiplier 5.5), converted to linear like Unity
// (Mathf.GammaToLinearSpace), see scene/repo/results.rs MenuLights.
pub const MENU_FLOOR_LIGHT: [f32; 3] = [1.2868, 3.7935, 6.1676];

pub struct FloorParam {
    color: Color,
    div: (u32, u32),
    dirt_opt: Option<(wgpu::Sampler, wgpu::TextureView)>,
}

impl FloorParam {
    // div (0, 0): floor of Beat Saber's menu (lit by the menu light, the color is the fog color).
    pub fn new(color: &Color, div_x: u32, div_y: u32) -> Self {
        assert!((div_x > 0 && div_y > 0) || (div_x == 0 && div_y == 0));

        Self {
            color: *color,
            div: (div_x, div_y),
            dirt_opt: None,
        }
    }

    // Dirt texture of the menu floor (Beat Saber: MenuFloor _DirtTex, repeated, linear R8).
    pub fn with_dirt(mut self, dirt_opt: Option<(wgpu::Sampler, wgpu::TextureView)>) -> Self {
        self.dirt_opt = dirt_opt;
        self
    }
}

impl ModelFactory for FloorParam {
    type Model = Floor;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // We don't have .obj file for floor, calculate mesh.

        let vertexes = [
            VertexPos { pos: [-POS, -POS, 0.0] },
            VertexPos { pos: [POS, -POS, 0.0] },
            VertexPos { pos: [-POS, POS, 0.0] },
            VertexPos { pos: [POS, POS, 0.0] },
        ];

        let indexes: [u16; 6] = [
            0,
            1,
            2,
            1,
            3,
            2,
        ];

        let submesh = Submesh::new(0, indexes.len() as u32, 0, get_default_primitive_state(), InstShaderType::Grid); // 0

        // Create buffers.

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

        let submeshes = Box::from([submesh]);

        Mesh::new(vertex_buf, index_buf, VertexShaderType::Pos, submeshes)
    }

    fn create(mut self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            // Without the imported dirt: its average (Concrete, linear red: 0.636).
            let (sampler, view) = self.dirt_opt.take().unwrap_or_else(|| TexData::generate(1, 1, |_, _| 0.636).upload_repeat(&output_device));
            texture.set_texture(&sampler, &view);
        }

        Floor::new(self, handle)
    }
}

pub struct Floor {
    param: FloorParam,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    scale: (f32, f32),
    pos: Vector3<f32>,
    light: [f32; 3],
}

impl Floor {
    fn new(param: FloorParam, handle: ModelHandle) -> Self {
        Self {
            param,
            handle,
            inner: RefCell::new(Inner {
                scale: (1.0, 1.0),
                pos: Vector3::zero(),
                light: MENU_FLOOR_LIGHT,
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(0, visible);
    }

    pub fn set_scale(&self, scale_x: f32, scale_y: f32) {
        self.inner.borrow_mut().scale = (scale_x, scale_y);
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }

    // Menu floor: linear color of its point light (Beat Saber: menu light id 1, see MenuLights).
    pub fn set_light(&self, light: &[f32; 3]) {
        self.inner.borrow_mut().light = *light;
    }
}

impl Model for Floor {
    fn fill_grid(&self, inst_index: u16) -> InstGridBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstGridBuf::fill(&self.param.color, &self.param.div, &Vector3::new(inner.scale.0, inner.scale.1, 1.0), &Quaternion::one(), &inner.pos, &inner.light)
    }
}
