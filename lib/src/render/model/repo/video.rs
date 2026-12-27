use std::cell::RefCell;

use cgmath::{Quaternion, Vector3};
use wgpu::util::BufferInitDescriptor;
use wgpu::{AddressMode, BufferUsages, FilterMode, TextureView};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputImage, OutputSamplerDesc};
use crate::render::model::{InstShaderImplType, InstShaderType, InstTexMeshBuf, Mesh, Model, ModelFactory, ModelHandle, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Screens showing the images of a video or the cover of the song (Beat Saber:
// SongTimeSyncedVideoPlayer), see pn_video.wgsl. There is one of them per environment.

pub struct VideoParam {
    pub vertex_data: Vec<u8>, // VertexPosNormalExt
    pub index_data: Vec<u8>, // u16
    pub bounds: (Vector3<f32>, f32), // World space
    pub scale: Vector3<f32>,
    pub rot: Quaternion<f32>,
    pub pos: Vector3<f32>,
    pub width: u32, // Of the images
    pub height: u32,
    pub fog: [f32; 4],
    pub flags: [f32; 4], // See VertexIn of pn_video.wgsl.
}

impl ModelFactory for VideoParam {
    type Model = Video;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("Video needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // _CullMode 0

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &self.vertex_data,
            usage: BufferUsages::VERTEX,
        });

        let mut index_data = self.index_data.clone();
        index_data.resize(index_data.len().next_multiple_of(4), 0);
        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: &index_data,
            usage: BufferUsages::INDEX,
        });

        let submesh = Submesh::new(0, (self.index_data.len() / 2) as u32, 0, primitive_state, InstShaderType::Video);
        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, Box::from([submesh]))
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        let sampler = output_device.create_sampler(&OutputSamplerDesc {
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let image = output_device.create_image(self.width, self.height);
        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::Texture(texture) = inst_sh_impl {
                texture.set_texture(&sampler, image.get_view());
            }
        }

        Video {
            handle,
            image,
            color: RefCell::new([0.0; 4]),
            param: self,
        }
    }
}

pub struct Video {
    handle: ModelHandle,
    image: OutputImage,
    color: RefCell<[f32; 4]>, // Linear * _Intensity, alpha
    param: VideoParam,
}

impl Video {
    pub fn set_color(&self, color: [f32; 4]) {
        *self.color.borrow_mut() = color;
        let visible = color[3] > 0.0;
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    // RGBA8 (sRGB), the first row at the top.
    pub fn set_image(&self, rgba: &[u8]) {
        self.image.write(rgba);
    }

    pub fn get_view(&self) -> &TextureView {
        self.image.get_view()
    }
}

impl Model for Video {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.param.pos
    }

    fn get_bounds(&self, _inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        Some(self.param.bounds)
    }

    fn fill_tex_mesh(&self, _inst_index: u16) -> InstTexMeshBuf {
        let mut look = [[0.0; 4]; 8];
        look[3] = *self.color.borrow();
        look[4] = self.param.fog;
        look[5] = self.param.flags;
        InstTexMeshBuf::fill(&look, &self.param.scale, &self.param.rot, &self.param.pos)
    }
}
