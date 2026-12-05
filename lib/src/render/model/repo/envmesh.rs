use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{Color, EnvLitParam, InstEnvLitBuf, InstPhongColorBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, PhongParam, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Mesh data of an environment, loaded at runtime (see environment module).
pub struct EnvMeshData {
    pub vertex_data: Vec<u8>, // VertexPosNormal
    pub index_data: Vec<u8>, // u16
    pub submeshes: Vec<(u32, u32, i32)>, // (index start, index count, base vertex)
}

// All environment meshes share one Mesh, each submesh is one environment mesh.
// One EnvMesh model is one placed object (instance) of a submesh.
pub struct EnvMeshParam {
    data: Rc<EnvMeshData>,
    submesh: u16,
    phong_param: PhongParam,
}

impl EnvMeshParam {
    pub fn new(data: Rc<EnvMeshData>, submesh: u16, phong_param: &PhongParam) -> Self {
        assert!((submesh as usize) < data.submeshes.len());

        Self {
            data,
            submesh,
            phong_param: *phong_param,
        }
    }
}

impl ModelFactory for EnvMeshParam {
    type Model = EnvMesh;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("EnvMesh needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        build_mesh(&self.data, output_device, InstShaderType::PhongColor)
    }

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, _inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        EnvMesh::new(self.submesh, self.phong_param, handle)
    }
}

fn build_mesh(data: &EnvMeshData, output_device: OutputDeviceRc, inst_sh_type: InstShaderType) -> Mesh {
    let mut primitive_state = get_default_primitive_state();
    primitive_state.cull_mode = None; // Imported meshes are not always closed.

    let submeshes = Box::from_iter(data.submeshes.iter().map(|(index_start, index_count, base_vertex)| {
        Submesh::new(*index_start, *index_start + *index_count, *base_vertex, primitive_state, inst_sh_type.clone())
    }));

    let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
        label: None,
        contents: &data.vertex_data,
        usage: BufferUsages::VERTEX,
    });

    let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
        label: None,
        contents: &data.index_data,
        usage: BufferUsages::INDEX,
    });

    Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormal, submeshes)
}

// Like EnvMesh, but unlit and added to the frame: emissive meshes which glow in the
// color of a light (e.g. light panels of the environments with light groups).
pub struct EnvGlowMeshParam {
    data: Rc<EnvMeshData>,
    submesh: u16,
}

impl EnvGlowMeshParam {
    pub fn new(data: Rc<EnvMeshData>, submesh: u16) -> Self {
        assert!((submesh as usize) < data.submeshes.len());

        Self {
            data,
            submesh,
        }
    }
}

impl ModelFactory for EnvGlowMeshParam {
    type Model = EnvGlowMesh;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("EnvGlowMesh needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        build_mesh(&self.data, output_device, InstShaderType::Additive)
    }

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, _inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        EnvGlowMesh(EnvMesh::new(self.submesh, PhongParam::new(1.0, 0.0, 0.0, 0.0), handle))
    }
}

pub struct EnvGlowMesh(EnvMesh);

impl EnvGlowMesh {
    pub fn set_visible(&self, visible: bool) {
        self.0.set_visible(visible);
    }

    pub fn set_color(&self, color: &Color) {
        self.0.set_color(color);
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        self.0.set_transform(scale, rot, pos);
    }
}

impl Model for EnvGlowMesh {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        self.0.inner.borrow().pos
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        self.0.fill_phong_color(inst_index)
    }
}

pub struct EnvMesh {
    submesh: u16,
    phong_param: PhongParam,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: Color,
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvMesh {
    fn new(submesh: u16, phong_param: PhongParam, handle: ModelHandle) -> Self {
        Self {
            submesh,
            phong_param,
            handle,
            inner: RefCell::new(Inner {
                color: Color([0.1, 0.1, 0.1]),
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(self.submesh, visible);
    }

    pub fn set_color(&self, color: &Color) {
        self.inner.borrow_mut().color = *color;
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = *scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }
}

impl Model for EnvMesh {
    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        assert!(inst_index == self.submesh);

        let inner = self.inner.borrow();
        InstPhongColorBuf::fill(&inner.color, &self.phong_param, &inner.scale, &inner.rot, &inner.pos)
    }
}

// Environment mesh shaded like Beat Saber's environment surfaces (see pn_envlit.wgsl).
pub struct EnvLitMeshParam {
    data: Rc<EnvMeshData>,
    submesh: u16,
    lit: EnvLitParam,
}

impl EnvLitMeshParam {
    pub fn new(data: Rc<EnvMeshData>, submesh: u16, lit: &EnvLitParam) -> Self {
        assert!((submesh as usize) < data.submeshes.len());

        Self {
            data,
            submesh,
            lit: *lit,
        }
    }
}

impl ModelFactory for EnvLitMeshParam {
    type Model = EnvLitMesh;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("EnvLitMesh needs mesh data, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        build_mesh(&self.data, output_device, InstShaderType::EnvLit)
    }

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, _inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        EnvLitMesh {
            submesh: self.submesh,
            lit: self.lit,
            handle,
            inner: RefCell::new(LitInner {
                color: self.lit.color,
                reflection: [0.0; 3],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct EnvLitMesh {
    submesh: u16,
    lit: EnvLitParam,
    handle: ModelHandle,
    inner: RefCell<LitInner>,
}

struct LitInner {
    color: [f32; 3],
    reflection: [f32; 3],
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvLitMesh {
    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(self.submesh, visible);
    }

    // Linear color of the surface (Beat Saber: _Color), e.g. if it is set by a light.
    pub fn set_color(&self, color: &[f32; 3]) {
        self.inner.borrow_mut().color = *color;
    }

    // Linear color of the reflections of the lights.
    pub fn set_reflection(&self, reflection: &[f32; 3]) {
        self.inner.borrow_mut().reflection = *reflection;
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = *scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for EnvLitMesh {
    fn fill_env_lit(&self, inst_index: u16) -> InstEnvLitBuf {
        assert!(inst_index == self.submesh);

        let inner = self.inner.borrow();
        InstEnvLitBuf::fill(&self.lit, &inner.color, &inner.reflection, &inner.scale, &inner.rot, &inner.pos)
    }
}
