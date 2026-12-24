use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cgmath::{ElementWise, InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::util::BufferInitDescriptor;
use wgpu::{AddressMode, BufferUsages, Face, FilterMode, FrontFace, MipmapFilterMode, TextureFormat};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{Color, ENVLIT_FX_SLOTS, ENVLIT_VARIANT_FX, envlit_variant_reads_fx, EnvLitParam, EnvLitResources, EnvLitSource, InstEnvLitBuf, InstPhongColorBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, PhongParam, Submesh, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Texture of the baked lighting of an environment: RGB8 (sRGB) with all mip levels, cube maps
// face by face (each face with all mip levels).
pub struct EnvTexture {
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    pub skipped_mips: u32, // Mip levels of the original which were left out (lod offset).
    pub data: Vec<u8>,
}

impl EnvTexture {
    fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.data.len() / 3 * 4);
        for rgb in self.data.chunks_exact(3) {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        rgba
    }
}

// Textures of the surfaces of an environment (dirt, emission): RGBA8 (sRGB), square layers of
// the same size with all mip levels, layer by layer.
pub struct EnvTextureArray {
    pub size: u32,
    pub mip_count: u32,
    pub layer_count: u32,
    pub data: Vec<u8>,
}

// 3D noise texture of the emission (R8, linear), slice by slice.
pub struct EnvNoise3D {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub data: Vec<u8>,
}

// Mesh data of an environment, loaded at runtime (see environment module).
pub struct EnvMeshData {
    vertex_data: Vec<u8>, // VertexPosNormalExt
    index_data: Vec<u8>, // u16
    submeshes: Vec<(u32, u32, i32)>, // (index start, index count, base vertex)
    bounds: Vec<([f32; 3], f32)>, // Bounding sphere of each submesh (local center, radius)
    back_face_culling: Vec<bool>, // Lit surfaces: the back faces of the submesh are not drawn (see EnvMeshData::new())
    surfaces: RefCell<Vec<EnvLitParam>>, // Static parameters of the lit surfaces (see add_surface())
    gpu: RefCell<EnvGpu>,
}

// Textures of the baked lighting (lightmap 1, 2, reflection probe 1, 2) and of the surfaces.
enum EnvGpu {
    Data([Option<EnvTexture>; 4], Option<EnvTextureArray>, Option<EnvNoise3D>),
    Uploaded(EnvLitResources),
}

impl EnvMeshData {
    // back_face_culling: per submesh, true if all lit surfaces using it have Beat Saber's _Cull Back
    // (and are not mirrored), see pack.rs->PackMat::cull.
    pub fn new(vertex_data: Vec<u8>, index_data: Vec<u8>, submeshes: Vec<(u32, u32, i32)>, back_face_culling: Vec<bool>, lightmaps: [Option<EnvTexture>; 2], probes: [Option<EnvTexture>; 2], textures_opt: Option<EnvTextureArray>, noise_opt: Option<EnvNoise3D>) -> Self {
        let [lightmap1, lightmap2] = lightmaps;
        let [probe1, probe2] = probes;
        let bounds = submeshes.iter().map(|submesh| submesh_bounds(&vertex_data, &index_data, *submesh)).collect();

        Self {
            vertex_data,
            index_data,
            submeshes,
            bounds,
            back_face_culling,
            surfaces: RefCell::new(Vec::new()),
            gpu: RefCell::new(EnvGpu::Data([lightmap1, lightmap2, probe1, probe2], textures_opt, noise_opt)),
        }
    }

    // Adds the static parameters of a lit surface, returns its index (see InstEnvLitBuf). All
    // surfaces have to be added before the first frame is rendered.
    pub fn add_surface(&self, param: &EnvLitParam) -> u32 {
        let mut surfaces = self.surfaces.borrow_mut();
        surfaces.push(*param);
        (surfaces.len() - 1) as u32
    }

    // Bounding sphere of an instance of a submesh in world space (for the view frustum culling).
    fn get_bounds(&self, submesh: u16, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> Option<(Vector3<f32>, f32)> {
        let (center, radius) = self.bounds.get(submesh as usize)?;
        let center = Vector3::from(*center);
        let max_scale = scale.x.abs().max(scale.y.abs()).max(scale.z.abs());
        Some((*pos + *rot * center.mul_element_wise(*scale), radius * max_scale))
    }

    // How far the vertices of a surface can move (spectrograms), see EnvLitParam.
    fn get_surface_extent(&self, surface: u32) -> f32 {
        self.surfaces.borrow().get(surface as usize).map_or(0.0, |param| param.spectrogram_extent())
    }

    // Shader variant of a surface (see EnvLitParam::get_variant()).
    fn get_surface_variant(&self, surface: u32) -> Option<u32> {
        self.surfaces.borrow().get(surface as usize).map(|param| param.get_variant())
    }
}

// Size of a vertex in EnvMeshData (VertexPosNormalExt), the position first.
const ENV_VERTEX_SIZE: usize = 44;

// Bounding sphere of the vertexes of a submesh (center of the bounding box, radius), an
// infinite radius if the data is unexpected (never culled).
fn submesh_bounds(vertex_data: &[u8], index_data: &[u8], (index_start, index_count, base_vertex): (u32, u32, i32)) -> ([f32; 3], f32) {
    let pos = |index: u16| -> Option<Vector3<f32>> {
        let vertex = usize::try_from(base_vertex + index as i32).ok()?;
        let bytes = vertex_data.get(vertex * ENV_VERTEX_SIZE..vertex * ENV_VERTEX_SIZE + 12)?;
        let f = |i: usize| f32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        Some(Vector3::new(f(0), f(4), f(8)))
    };
    let indexes = || index_data.get(index_start as usize * 2..(index_start + index_count) as usize * 2).into_iter().flat_map(|bytes| bytes.chunks_exact(2).map(|index| u16::from_le_bytes([index[0], index[1]])));

    let mut min = Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut max = -min;
    for index in indexes() {
        let Some(p) = pos(index) else {
            return ([0.0; 3], f32::INFINITY);
        };
        min = Vector3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
        max = Vector3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
    }

    if !(min.x <= max.x && min.y <= max.y && min.z <= max.z) {
        return ([0.0; 3], f32::INFINITY);
    }

    let center = (min + max) * 0.5;
    let radius = indexes().filter_map(pos).map(|p| (p - center).magnitude2()).fold(0.0f32, f32::max).sqrt();

    if radius.is_finite() { (center.into(), radius) } else { ([0.0; 3], f32::INFINITY) }
}

impl EnvLitSource for EnvMeshData {
    // GPU resources (black textures if not available), uploaded on first use.
    fn get_resources(&self, output_device: &OutputDeviceRc) -> EnvLitResources {
        let mut gpu = self.gpu.borrow_mut();

        if let EnvGpu::Data(textures, array_opt, noise_opt) = &*gpu {
            let format = TextureFormat::Rgba8UnormSrgb;

            let lightmap = |tex_opt: &Option<EnvTexture>| match tex_opt {
                Some(tex) => output_device.create_texture_2d_mips(tex.width, tex.height, tex.mip_count, format, 4, &tex.to_rgba()),
                None => output_device.create_texture_2d_mips(1, 1, 1, format, 4, &[0, 0, 0, 255]),
            };

            let probe = |tex_opt: &Option<EnvTexture>| match tex_opt {
                Some(tex) => output_device.create_texture_cube(tex.width, tex.mip_count, format, 4, &tex.to_rgba()),
                None => output_device.create_texture_cube(1, 1, format, 4, &[0, 0, 0, 255].repeat(6)),
            };

            let baked = [lightmap(&textures[0]), lightmap(&textures[1]), probe(&textures[2]), probe(&textures[3])];

            let sampler = output_device.create_sampler(&OutputSamplerDesc {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            });

            let repeat_sampler = output_device.create_sampler(&OutputSamplerDesc {
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                address_mode_w: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                anisotropy_clamp: 4,
                ..Default::default()
            });

            let textures = match array_opt {
                Some(array) => output_device.create_texture_2d_array(array.size, array.size, array.mip_count, array.layer_count, format, 4, &array.data),
                None => output_device.create_texture_2d_array(1, 1, 1, 1, format, 4, &[255, 255, 255, 255]),
            };

            let noise = match noise_opt {
                Some(noise) => output_device.create_texture_3d(noise.width, noise.height, noise.depth, TextureFormat::R8Unorm, 1, &noise.data),
                None => output_device.create_texture_3d(1, 1, 1, TextureFormat::R8Unorm, 1, &[0]),
            };

            // At least one surface, a binding must not be empty.
            let mut surfaces = self.surfaces.borrow().clone();
            if surfaces.is_empty() {
                surfaces.push(EnvLitParam::default());
            }

            let surfaces = output_device.create_buffer_init(&BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&surfaces),
                usage: BufferUsages::STORAGE,
            });

            *gpu = EnvGpu::Uploaded(EnvLitResources {
                sampler,
                baked,
                repeat_sampler,
                textures,
                surfaces,
                noise,
            });
        }

        match &*gpu {
            EnvGpu::Uploaded(res) => res.clone(),
            EnvGpu::Data(_, _, _) => unreachable!(),
        }
    }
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
        EnvMesh::new(self.data, self.submesh, self.phong_param, handle)
    }
}

fn build_mesh(data: &EnvMeshData, output_device: OutputDeviceRc, inst_sh_type: InstShaderType) -> Mesh {
    let mut primitive_state = get_default_primitive_state();
    primitive_state.cull_mode = None; // Imported meshes are not always closed.

    // Lit surfaces: back faces culled like Beat Saber's material (_Cull Back). The imported
    // meshes (Unity's axes x, z, y) have clockwise front faces.
    let mut culled_state = primitive_state;
    culled_state.front_face = FrontFace::Cw;
    culled_state.cull_mode = Some(Face::Back);
    let lit = matches!(inst_sh_type, InstShaderType::EnvLit);

    let submeshes = Box::from_iter(data.submeshes.iter().enumerate().map(|(index, (index_start, index_count, base_vertex))| {
        let state = if lit && data.back_face_culling.get(index).copied().unwrap_or(false) { culled_state } else { primitive_state };
        Submesh::new(*index_start, *index_start + *index_count, *base_vertex, state, inst_sh_type.clone())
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

    Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, submeshes)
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
        EnvGlowMesh(EnvMesh::new(self.data, self.submesh, PhongParam::new(1.0, 0.0, 0.0, 0.0), handle))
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

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        self.0.bounds(inst_index)
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        self.0.fill_phong_color(inst_index)
    }
}

pub struct EnvMesh {
    data: Rc<EnvMeshData>,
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
    fn new(data: Rc<EnvMeshData>, submesh: u16, phong_param: PhongParam, handle: ModelHandle) -> Self {
        Self {
            data,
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

impl EnvMesh {
    fn bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.submesh {
            return None;
        }
        let inner = self.inner.borrow();
        self.data.get_bounds(self.submesh, &inner.scale, &inner.rot, &inner.pos)
    }
}

impl Model for EnvMesh {
    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        self.bounds(inst_index)
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        assert!(inst_index == self.submesh);

        let inner = self.inner.borrow();
        InstPhongColorBuf::fill(&inner.color, &self.phong_param, &inner.scale, &inner.rot, &inner.pos)
    }
}

// Environment mesh shaded like Beat Saber's environment surfaces (see pn_envlit.wgsl).
// surface: index of the static parameters (see EnvMeshData->add_surface()).
pub struct EnvLitMeshParam {
    data: Rc<EnvMeshData>,
    submesh: u16,
    surface: u32,
    color: [f32; 3],
}

impl EnvLitMeshParam {
    pub fn new(data: Rc<EnvMeshData>, submesh: u16, surface: u32, color: &[f32; 3]) -> Self {
        assert!((submesh as usize) < data.submeshes.len());

        Self {
            data,
            submesh,
            surface,
            color: *color,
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

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // The shader needs the textures and the surfaces (uploaded when the first frame is
        // rendered, all surfaces are known then).

        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::EnvLit(env_lit) = inst_sh_impl && !env_lit.has_source() {
                env_lit.set_source(Rc::clone(&self.data) as Rc<dyn EnvLitSource>);
            }
        }

        EnvLitMesh {
            data: self.data,
            submesh: self.submesh,
            surface: self.surface,
            handle,
            has_fx: Cell::new(true),
            inner: RefCell::new(LitInner {
                color: self.color,
                reflection: [0.0; 3],
                emission: [0.0; 4],
                fx: [0.0; ENVLIT_FX_SLOTS],
                fx_slots: [0; 2],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct EnvLitMesh {
    data: Rc<EnvMeshData>,
    submesh: u16,
    surface: u32,
    handle: ModelHandle,
    has_fx: Cell<bool>, // Material properties can be set by float FX events.
    inner: RefCell<LitInner>,
}

struct LitInner {
    color: [f32; 3],
    reflection: [f32; 3],
    emission: [f32; 4],
    fx: [f32; ENVLIT_FX_SLOTS],
    fx_slots: [u32; 2], // 0: no material property is set by float FX events
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl EnvLitMesh {
    // No float FX event sets material properties of this object: a smaller shader variant. Must be
    // called before the renderer is created (it creates the pipelines of the variants).
    pub fn set_no_fx(&self) {
        self.has_fx.set(false);
    }

    // Material properties set by float FX events (ENVLIT_FX_*, up to ENVLIT_FX_SLOTS), see set_fx().
    pub fn set_fx_slots(&self, props: &[u32]) {
        debug_assert!(self.has_fx.get() || props.iter().all(|prop| *prop == 0));
        let mut inner = self.inner.borrow_mut();
        let pack = |props: &[u32]| props.iter().take(4).enumerate().fold(0, |slots, (index, prop)| slots | ((prop & 0xff) << (index * 8)));
        inner.fx_slots = [pack(props), pack(props.get(4..).unwrap_or(&[]))];
    }

    pub fn set_fx(&self, index: usize, value: f32) {
        if index < ENVLIT_FX_SLOTS {
            self.inner.borrow_mut().fx[index] = value;
        }
    }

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

    // Emission color (Beat Saber: _EmissionColor or _EmissionTexColor): linear color, alpha.
    pub fn set_emission(&self, emission: &[f32; 4]) {
        self.inner.borrow_mut().emission = *emission;
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = *scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for EnvLitMesh {
    fn get_sort_pos(&self, inst_index: u16) -> Option<Vector3<f32>> {
        (inst_index == self.submesh).then(|| self.inner.borrow().pos)
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        if inst_index != self.submesh {
            return None;
        }
        let inner = self.inner.borrow();
        let (center, radius) = self.data.get_bounds(self.submesh, &inner.scale, &inner.rot, &inner.pos)?;
        let max_scale = inner.scale.x.abs().max(inner.scale.y.abs()).max(inner.scale.z.abs());
        Some((center, radius + self.data.get_surface_extent(self.surface) * max_scale))
    }

    fn get_variant(&self, inst_index: u16) -> Option<u32> {
        if inst_index == self.submesh {
            let variant = self.data.get_surface_variant(self.surface)?;
            Some(if self.has_fx.get() && envlit_variant_reads_fx(variant) { variant | ENVLIT_VARIANT_FX } else { variant })
        } else {
            None
        }
    }

    fn fill_env_lit(&self, inst_index: u16) -> InstEnvLitBuf {
        assert!(inst_index == self.submesh);

        let inner = self.inner.borrow();
        InstEnvLitBuf::fill(self.surface, &inner.color, &inner.reflection, &inner.emission, &inner.fx, inner.fx_slots, &inner.scale, &inner.rot, &inner.pos)
    }
}
