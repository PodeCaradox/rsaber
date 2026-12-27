use std::mem;
use std::num::NonZeroU32;
use std::rc::Rc;

use bytemuck::{Pod, Zeroable};
use cgmath::{Quaternion, Vector3};
use wgpu::{BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutEntry, BindingResource, BindingType, BlendComponent, Buffer, BufferBindingType, BlendFactor, BlendOperation, BlendState, Face, FrontFace, PolygonMode, PrimitiveState, PrimitiveTopology, Sampler, SamplerBindingType, ShaderStages, TextureSampleType, TextureView, TextureViewDimension, VertexAttribute, VertexStepMode, vertex_attr_array};

use crate::output::{OutputBindGroupLayoutDesc, OutputDeviceRc, OutputVertexBufferLayout};
use crate::util::IndexMap;

// Vertex

const VERTEX_POS_ATTRS: [VertexAttribute; 1] = vertex_attr_array![ // See vertex shader->@location().
    0 => Float32x3, // pos
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct VertexPos {
    pub pos: [f32; 3],
}

const VERTEX_POSNORMAL_ATTRS: [VertexAttribute; 2] = vertex_attr_array![ // See vertex shader->@location().
    0 => Float32x3, // pos
    1 => Float32x3, // normal
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct VertexPosNormal {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
}

// Environment meshes: also texture coordinates (uv1: lightmap) and colors. The shaders are the
// same as for VertexPosNormal (pn_*), they use the additional attributes if needed.
const VERTEX_POSNORMALEXT_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    0 => Float32x3, // pos
    1 => Float32x3, // normal
    2 => Float32x2, // uv0
    3 => Float32x2, // uv1
    4 => Unorm8x4, // color
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct VertexPosNormalExt {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub color: [u8; 4],
}

pub enum VertexShaderType {
    Pos,
    PosNormal,
    PosNormalExt,
}

impl VertexShaderType {
    pub fn get_name(&self) -> &str {
        match self {
            VertexShaderType::Pos => "p",
            VertexShaderType::PosNormal | VertexShaderType::PosNormalExt => "pn",
        }
    }

    pub fn get_layout(&self) -> OutputVertexBufferLayout<'_> {
        let (array_stride, attributes) = match self {
            VertexShaderType::Pos => (mem::size_of::<VertexPos>(), VERTEX_POS_ATTRS.as_slice()),
            VertexShaderType::PosNormal => (mem::size_of::<VertexPosNormal>(), VERTEX_POSNORMAL_ATTRS.as_slice()),
            VertexShaderType::PosNormalExt => (mem::size_of::<VertexPosNormalExt>(), VERTEX_POSNORMALEXT_ATTRS.as_slice()),
        };

        OutputVertexBufferLayout {
            array_stride: array_stride.try_into().unwrap(),
            step_mode: VertexStepMode::Vertex,
            attributes,
        }
    }
}

pub fn get_default_primitive_state() -> PrimitiveState {
    PrimitiveState {
        topology: PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: FrontFace::Ccw,
        cull_mode: Some(Face::Back),
        unclipped_depth: false,
        polygon_mode: PolygonMode::Fill,
        conservative: false,
    }
}

// Instance

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct Color(pub [f32; 3]);

pub const COLOR_WHITE: Color = Color([1.0, 1.0, 1.0]);

impl Color {
    pub fn from_srgb_byte(r: u8, g: u8, b: u8) -> Self {
        // Convert sRGB to linear, see https://physicallybased.info/tools/ .

        let convert = |srgb: u8| {
            let srgb: f32 = srgb as f32 / u8::MAX as f32;

            #[expect(clippy::excessive_precision)]
            if srgb < 0.04045 {
                srgb * 0.0773993808
            } else {
                (srgb * 0.9478672986 + 0.0521327014).powf(2.4)
            }
        };

        Self([convert(r), convert(g), convert(b)])
    }

    pub fn from_srgb_float(r: f32, g: f32, b: f32) -> Self {
        Self::from_srgb_byte((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8) // TODO: clamping?
    }
}

#[derive(Clone, Copy)]
pub struct SamplerId(u32);

#[derive(Clone, Copy)]
pub struct TextureId(u32);

pub enum BindLayoutType {
    Sampler, // Array
    Texture, // Array
    SingleSampler,
    SingleTexture2D,
    SingleTextureCube,
    SingleTexture2DArray,
    SingleTexture3D,
    StorageBuffer, // Read-only
}

type BindLayout = (BindLayoutType, u32);

type BindLayouts = Box<[BindLayout]>;

fn empty_bind_layouts() -> BindLayouts {
    Box::from([])
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct ModelBuf {
    scale: [f32; 3],
    rot: [f32; 4],
    pos: [f32; 3],
}

impl ModelBuf {
    fn fill(scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> Self {
        Self {
            scale: (*scale).into(),
            rot: (*rot).into(),
            pos: (*pos).into(),
        }
    }
}

const INST_SIMPLECOLOR_ATTRS: [VertexAttribute; 4] = vertex_attr_array![ // See vertex shader->@location().
    12 => Float32x3, // color
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub struct InstSimpleColor;

impl InstSimpleColor {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstSimpleColorBuf {
    color: Color,
    model_buf: ModelBuf,
}

impl InstSimpleColorBuf {
    pub fn fill(color: &Color, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct PhongParam {
    ambient: f32,
    diffuse: f32,
    specular: f32,
    shininess: f32,
}

impl PhongParam {
    pub const fn new(ambient: f32, diffuse: f32, specular: f32, shininess: f32) -> Self {
        Self {
            ambient,
            diffuse,
            specular,
            shininess,
        }
    }
}

const INST_PHONGCOLOR_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x3, // color
    12 => Float32x4, // phong_param
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub struct InstPhongColor;

impl InstPhongColor {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstPhongColorBuf {
    color: Color,
    phong_param: PhongParam,
    model_buf: ModelBuf,
}

impl InstPhongColorBuf {
    pub fn fill(color: &Color, phong_param: &PhongParam, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            phong_param: *phong_param,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

const INST_GRID_ATTRS: [VertexAttribute; 6] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x3, // color
    12 => Uint32x2, // div
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
    10 => Float32x4, // light (menu floor: linear color of the point light, w unused)
];

pub struct InstGrid;

impl InstGrid {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstGridBuf {
    color: Color,
    div: [u32; 2],
    model_buf: ModelBuf,
    light: [f32; 4],
}

impl InstGridBuf {
    // light: the linear color of the point light lighting the menu floor (div (0, 0)).
    pub fn fill(color: &Color, div: &(u32, u32), model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>, light: &[f32; 3]) -> Self {
        Self {
            color: *color,
            div: [div.0, div.1],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
            light: [light[0], light[1], light[2], 0.0],
        }
    }
}

const INST_WINDOW_ATTRS: [VertexAttribute; 6] = vertex_attr_array![ // See vertex shader->@location().
    12 => Uint32x2, // bind_id
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
    11 => Float32, // curve_radius (0: flat)
    10 => Float32, // fog_background (0 or 1)
];

pub struct InstWindow {
    samplers: IndexMap<Sampler>,
    textures: IndexMap<TextureView>, // TODO: What to store? Texture or TextureView?
}

impl InstWindow {
    fn new() -> Self {
        Self {
            samplers: IndexMap::new(),
            textures: IndexMap::new(),
        }
    }

    pub fn add_sampler(&mut self, sampler: &Sampler) -> SamplerId {
        // TODO: Sampler should be global for all instances, don't need binding_array<sampler>.
        SamplerId(self.samplers.add(sampler.clone()).try_into().unwrap())
    }

    pub fn add_texture(&mut self, texture: &TextureView) -> TextureId {
        TextureId(self.textures.add(texture.clone()).try_into().unwrap())
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::Sampler, self.samplers.len().try_into().unwrap()), // 0
            (BindLayoutType::Texture, self.textures.len().try_into().unwrap()), // 1
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let sampler_refs = Box::from_iter(self.samplers.iter());
        let texture_refs = Box::from_iter(self.textures.iter());

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::SamplerArray(&sampler_refs),
                },
                BindGroupEntry {
                    binding: 1, // See vertex/fragment shader->@binding().
                    resource: BindingResource::TextureViewArray(&texture_refs),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstWindowBuf {
    bind_id: [u32; 2],
    model_buf: ModelBuf,
    curve_radius: f32,
    fog_background: f32,
}

impl InstWindowBuf {
    // curve_radius: radius (m) of the cylinder the window is bent on (like Beat Saber's
    // CurvedCanvasSettings), the edges bend toward the viewer; 0 for a flat window.
    // fog_background: the black background of the window shows the bloom fog (see p_window.wgsl).
    pub fn fill(sampler_id: SamplerId, texture_id: TextureId, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>, curve_radius: f32, fog_background: bool) -> Self {
        Self {
            bind_id: [sampler_id.0, texture_id.0],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
            curve_radius,
            fog_background: if fog_background { 1.0 } else { 0.0 },
        }
    }
}

// Core of the walls like Beat Saber's Custom/ObstacleCoreLW (see pn_obstacle.wgsl).
const INST_OBSTACLE_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x4, // tint: rgb (linear), alpha
    12 => Float32x4, // add: rgb (linear)
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub struct InstObstacle;

impl InstObstacle {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstObstacleBuf {
    tint: [f32; 4],
    add: [f32; 4],
    model_buf: ModelBuf,
}

impl InstObstacleBuf {
    pub fn fill(tint: &[f32; 4], add: &[f32; 4], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            tint: *tint,
            add: *add,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

const INST_GLOW_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x3, // color
    12 => Float32x4, // glow_param
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

// Additive glow, used for light tubes and lasers (see p_glow.wgsl).
pub struct InstGlow;

impl InstGlow {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstGlowBuf {
    color: Color,
    glow_param: [f32; 4],
    model_buf: ModelBuf,
}

impl InstGlowBuf {
    // glow_param: core width (fraction of glow width), glow intensity, white core intensity, end fade length (fraction of length).
    pub fn fill(color: &Color, glow_param: &[f32; 4], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            glow_param: *glow_param,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

const INST_TRAIL_ATTRS: [VertexAttribute; 7] = vertex_attr_array![ // See vertex shader->@location().
    9 => Float32x3, // p0: bottom of the newer row
    10 => Float32x3, // p1: top of the newer row
    11 => Float32x3, // p2: bottom of the older row
    12 => Float32x3, // p3: top of the older row
    13 => Float32x4, // color0: color of the newer row (linear, alpha)
    14 => Float32x4, // color1: color of the older row
    15 => Float32x2, // v: texture coordinate (age / duration) of the newer/older row
];

// Additive saber trail segment (see p_trail.wgsl).
pub struct InstTrail;

impl InstTrail {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstTrailBuf {
    corners: [[f32; 3]; 4],
    colors: [[f32; 4]; 2],
    v: [f32; 2],
}

impl InstTrailBuf {
    pub fn fill(corners: &[[f32; 3]; 4], colors: &[[f32; 4]; 2], v: &[f32; 2]) -> Self {
        Self {
            corners: *corners,
            colors: *colors,
            v: *v,
        }
    }
}

// Like PhongColor, but alpha blended (phong_param: ambient, diffuse, specular, alpha), used
// for mirror floors which show the reflections of the lights (see pn_mirror.wgsl).
const INST_MIRROR_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x3, // color
    12 => Float32x4, // mirror_param
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub struct InstMirror;

impl InstMirror {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstMirrorBuf {
    color: Color,
    mirror_param: [f32; 4],
    model_buf: ModelBuf,
}

impl InstMirrorBuf {
    pub fn fill(color: &Color, mirror_param: &[f32; 4], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            mirror_param: *mirror_param,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Environment surface like Beat Saber's Custom/SimpleLit (see pn_envlit.wgsl). The static
// parameters of the surfaces are in a storage buffer (EnvLitParam, see EnvMeshData), the
// instances have the dynamic colors and the index of their surface.
const INST_ENVLIT_ATTRS: [VertexAttribute; 11] = vertex_attr_array![ // See vertex shader->@location().
    8 => Float32x3, // color
    9 => Float32x3, // reflection
    10 => Float32x4, // emission: color (linear), alpha
    11 => Uint32, // surface (index of EnvLitParam)
    12 => Float32x4, // fx: values of material properties set by float FX events
    7 => Uint32, // fx_slots: ENVLIT_FX_* of the 4 values (8 bits each, 0: none)
    5 => Float32x4, // fx2: 4 more values, the first one also for the fragment shader
    6 => Uint32, // fx_slots2
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub const ENVLIT_DIFFUSE: u32 = 1;
pub const ENVLIT_SPECULAR: u32 = 2;
pub const ENVLIT_FOG: u32 = 4;
pub const ENVLIT_HEIGHT_FOG: u32 = 8;
pub const ENVLIT_LIGHTMAP: u32 = 16; // Baked lightmap.
pub const ENVLIT_PROBE: u32 = 32; // Baked reflection probe.
pub const ENVLIT_BOX: u32 = 64; // Box projection of the reflection probe.
pub const ENVLIT_VERTEX_MS: u32 = 128; // Metallic and smoothness scaled by the vertex color.

pub const ENVLIT_EMISSION_TEXTURE: u32 = 1; // Emission texture (_EMISSIONTEXTURE_SIMPLE).
pub const ENVLIT_EMISSION_VERTEX: u32 = 2; // Emission by the vertex color (_VERTEXMODE_EMISSION).
pub const ENVLIT_EMISSION_NOISE: u32 = 3;

// Flags of the emission (EnvLitParam.distortion2.z).
pub const ENVLIT_EMISSION_MASK_ADD: u32 = 1;
pub const ENVLIT_EMISSION_MASK2_ADD: u32 = 2;
pub const ENVLIT_EMISSION_GRADIENT_ALPHA: u32 = 4; // 3D noise in a color gradient (_EMISSION_TEXTURE_SOURCE_SDF).
pub const ENVLIT_EMISSION_MASK_UV1: u32 = 16; // The mask uses uv1 (_SECONDARY_UVS_IMPORT).
pub const ENVLIT_EMISSION_MASK2_UV1: u32 = 32;
pub const ENVLIT_EMISSION_UV1: u32 = 64;
pub const ENVLIT_EMISSION_FLIPBOOK: u32 = 8; // Emission texture is a flipbook (_EMISSIONTEXTURE_FLIPBOOK).

// Second light of a surface (EnvLitParam.detail.w), its color is the reflection attribute of the
// instance.
pub const ENVLIT_LIGHT2_POINT: u32 = 1; // PRIVATE_POINT_LIGHT, position in world space
pub const ENVLIT_LIGHT2_POINT_LOCAL: u32 = 2; // ... with POINT_LIGHT_IS_LOCAL: object space
pub const ENVLIT_LIGHT2_RIM: u32 = 3; // _RIMLIGHT_LERP

// GPU resources of the environment surfaces (see EnvMeshData): sampler of the baked lighting,
// lightmap 1, 2 (2D), reflection probe 1, 2 (cube), repeating sampler, textures of the surfaces
// (2D array), surfaces (storage buffer of EnvLitParam), 3D noise texture.
#[derive(Clone)]
pub struct EnvLitResources {
    pub sampler: Sampler,
    pub baked: [TextureView; 4],
    pub repeat_sampler: Sampler,
    pub textures: TextureView,
    pub surfaces: Buffer,
    pub noise: TextureView,
}

pub trait EnvLitSource {
    fn get_resources(&self, output_device: &OutputDeviceRc) -> EnvLitResources;
}

pub struct InstEnvLit {
    source_opt: Option<Rc<dyn EnvLitSource>>,
}

impl InstEnvLit {
    fn new() -> Self {
        Self {
            source_opt: None,
        }
    }

    pub fn has_source(&self) -> bool {
        self.source_opt.is_some()
    }

    pub fn set_source(&mut self, source: Rc<dyn EnvLitSource>) {
        self.source_opt = Some(source);
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2D, 1), // 1
            (BindLayoutType::SingleTexture2D, 1), // 2
            (BindLayoutType::SingleTextureCube, 1), // 3
            (BindLayoutType::SingleTextureCube, 1), // 4
            (BindLayoutType::SingleSampler, 1), // 5
            (BindLayoutType::SingleTexture2DArray, 1), // 6
            (BindLayoutType::StorageBuffer, 1), // 7
            (BindLayoutType::SingleTexture3D, 1), // 8
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let source = self.source_opt.as_ref().expect("Environment resources are not set");
        let res = source.get_resources(&output_device);

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(&res.sampler),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&res.baked[0]),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(&res.baked[1]),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(&res.baked[2]),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(&res.baked[3]),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: BindingResource::Sampler(&res.repeat_sampler),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: BindingResource::TextureView(&res.textures),
                },
                BindGroupEntry {
                    binding: 7,
                    resource: res.surfaces.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 8,
                    resource: BindingResource::TextureView(&res.noise),
                },
            ]
        })
    }
}

// Static parameters of a surface (storage buffer, see pn_envlit.wgsl->Surface).
#[repr(C)]
#[derive(Copy, Clone, Default, Pod, Zeroable)]
pub struct EnvLitParam {
    pub ambient: [f32; 4], // Linear, w: unused
    pub param: [f32; 4], // smoothness, metallic, specular intensity, flags
    pub fog: [f32; 4], // start offset, scale, height scale, height offset
    pub lightmap_st: [f32; 4], // scale, offset of the lightmap texture coordinates
    pub probe: [f32; 4], // box projection size offset, reflection probe intensity
    pub probe2: [f32; 4], // box projection position offset, unused
    pub dirt: [f32; 4], // texture layer (< 0: none), intensity, 1 = uv1, unused
    pub dirt_st: [f32; 4], // scale, offset of the texture coordinates (uv0)
    pub emission: [f32; 4], // mode (ENVLIT_EMISSION_*), texture layer, brightness, fog suppression
    pub emission_st: [f32; 4], // scale, offset of the emission texture coordinates
    pub emission2: [f32; 4], // texture: speed (uv per 20 s), vertex color: threshold, strength
    pub emission3: [f32; 4], // noise: offset, intensity; flipbook: columns, rows, speed, nonloopable cells
    pub antiflicker: [f32; 4], // distance offset, distance scale, strength (0: off), unused
    pub emission4: [f32; 4], // noise: panning, scale; flipbook: vertex color threshold, strength, alpha factor
    pub emission5: [f32; 4], // uv0 multiplier, time frozen (1: only the offset), time offset
    pub distortion: [f32; 4], // texture layer (< 0: none), strength, axes
    pub distortion_st: [f32; 4],
    pub distortion2: [f32; 4], // panning (uv per 10 s), flags (ENVLIT_EMISSION_MASK_ADD, ...), unused
    pub mask: [f32; 4], // texture layer (< 0: none), intensity, speed (uv per 20 s)
    pub mask_st: [f32; 4],
    pub mask2: [f32; 4],
    pub mask2_st: [f32; 4],
    pub gradient: [f32; 4], // texture layer (< 0: none), position, speed (per 20 s), intensity
    pub gradient_st: [f32; 4],
    pub sdf: [f32; 4], // 3D noise: intensity of the positive, negative SDF points
    pub spectro: [f32; 4], // Spectrogram: peak offset (model space), displacement strength
    pub spectro2: [f32; 4], // Spectrogram: 1 = on, data index (-1: array by uv.x, -2: 0), light falloff (1 = on), 1 = displacement along the normal, 2 = spatial displacement
    pub disp_mask: [f32; 4], // Displacement mask: texture layer (-1: none, -2: 3D noise), multiplier, offset, unused
    pub disp_mask_st: [f32; 4], // 3D noise: offset, scale
    pub disp_mask_speed: [f32; 4], // uv per 20 s; 3D noise: panning per 10 s
    pub detail: [f32; 4], // Occlusion detail: texture layer (< 0: none), intensity, 1 = before the emission, second light (ENVLIT_LIGHT2_*, 0: none)
    pub detail_st: [f32; 4],
    pub light2: [f32; 4], // Private point light: position, rim light: w = edge start
    pub mpm: [f32; 4], // MPM texture (DaftPunk's helmets): layer (< 0: none), grayscale, white offset, colored metal multiplier
    pub mpm2: [f32; 4], // Rim dim: scale, 1 + offset, darkening, smoothness
    pub mpm3: [f32; 4], // Rim dim: camera distance offset, scale; occlusion intensity, threshold angle
    pub dissolve: [f32; 4], // Axis (normalized), progress
    pub dissolve2: [f32; 4], // Start, end, falloff of the color (0: no dissolve), unused
    pub dissolve3: [f32; 4], // Linear color, alpha
}

impl EnvLitParam {
    // Spectrogram surface: the vertices can move up to the length of the peak offset (for the
    // bounding sphere of the view frustum culling).
    pub fn spectrogram_extent(&self) -> f32 {
        if self.spectro2[0] > 0.5 {
            let length = (self.spectro[0] * self.spectro[0] + self.spectro[1] * self.spectro[1] + self.spectro[2] * self.spectro[2]).sqrt();
            // Displacement: the strength can be set at runtime (SpectrogramRowPropertyAnimator),
            // the bound allows 4 times the material's.
            // Spatial displacement: the axis can be set at runtime too
            // (VertexDisplacementFloatFxGroupEffectTarget), at least 1 m.
            if self.spectro2[3] > 1.5 {
                length.max(1.0) * self.spectro[3].abs().max(1.0) * 4.0
            } else if self.spectro2[3] > 0.5 {
                length * self.spectro[3].abs().max(1.0) * 4.0
            } else {
                length
            }
        } else {
            0.0
        }
    }

    // Shader variant of the surface (like the keywords of Beat Saber's Custom/SimpleLit
    // materials): the features the surface uses are compile-time constants of its pipeline, so
    // the GPU runs a small shader without the unused paths (see pn_envlit.wgsl->VARIANT).
    // Bits 0..7: flags (DIFFUSE, ...), 8..9: emission mode, 10: dirt, 11: antiflicker,
    // 12: distortion, 13: mask, 14: mask 2, 15: gradient, 16: spectrogram, 17: displacement mask,
    // 18: emission flipbook, 19: occlusion detail,
    // 20: private point light, 21: its position is local, 22: rim light, 23: a texture uses uv1,
    // 24: float FX (per instance, see EnvLitMesh::get_variant()), 25: displacement,
    // 26: MPM texture, 27: dissolve, 31: specialized.
    pub fn get_variant(&self) -> u32 {
        let flags = ((self.param[3] + 0.5) as u32) & 0xff;
        let emission_mode = (self.emission[0] + 0.5) as u32;
        let emission_mode = if emission_mode <= 3 { emission_mode } else { 0 };

        let light2 = (self.detail[3] + 0.5) as u32;
        let emission_flags = (self.distortion2[2] + 0.5) as u32;
        let textured = emission_mode == ENVLIT_EMISSION_TEXTURE || emission_mode == ENVLIT_EMISSION_NOISE; // Paths with masks

        let mut variant = ENVLIT_VARIANT_SPECIALIZED | flags | (emission_mode << 8);
        for (bit, used) in [
            (10, self.dirt[0] >= 0.0),
            (11, self.antiflicker[2] > 0.0),
            (12, self.distortion[0] >= 0.0),
            (13, self.mask[0] >= 0.0),
            (14, self.mask2[0] >= 0.0),
            (15, self.gradient[0] >= 0.0),
            (16, self.spectro2[0] > 0.5),
            (17, self.spectro2[3] > 0.5 && (self.disp_mask[0] >= 0.0 || self.disp_mask[0] < -1.5)),
            (18, emission_mode == ENVLIT_EMISSION_TEXTURE && (self.distortion2[2] as u32) & ENVLIT_EMISSION_FLIPBOOK != 0),
            (19, self.detail[0] >= 0.0),
            (20, light2 == ENVLIT_LIGHT2_POINT || light2 == ENVLIT_LIGHT2_POINT_LOCAL),
            (21, light2 == ENVLIT_LIGHT2_POINT_LOCAL),
            (22, light2 == ENVLIT_LIGHT2_RIM),
            (23, (self.dirt[0] >= 0.0 && self.dirt[2] > 0.5) || (emission_flags & (ENVLIT_EMISSION_UV1 | ENVLIT_EMISSION_MASK_UV1 | ENVLIT_EMISSION_MASK2_UV1) != 0 && textured)),
            (25, self.spectro2[0] > 0.5 && self.spectro2[3] > 0.5),
            (26, self.mpm[0] >= 0.0),
            (27, self.dissolve2[2] > 0.0),
        ] {
            if used {
                variant |= 1 << bit;
            }
        }

        variant
    }
}

pub const ENVLIT_VARIANT_SPECIALIZED: u32 = 0x8000_0000;
pub const ENVLIT_VARIANT_FX: u32 = 1 << 24;

// The fragment shader reads the float FX values only for these emission modes.
pub fn envlit_variant_reads_fx(variant: u32) -> bool {
    matches!((variant >> 8) & 3, ENVLIT_EMISSION_TEXTURE | ENVLIT_EMISSION_NOISE)
}

// Source of the constant VARIANT of pn_envlit.wgsl (0: generic shader, the features are read
// from the surface).
pub fn envlit_variant_source(variant: u32) -> String {
    format!("const VARIANT: u32 = {variant}u;")
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstEnvLitBuf {
    color: [f32; 3],
    reflection: [f32; 3],
    emission: [f32; 4],
    surface: u32,
    fx: [f32; 4],
    fx_slots: u32,
    fx2: [f32; 4],
    fx_slots2: u32,
    model_buf: ModelBuf,
}

// Material properties which can be set by float FX events (Beat Saber:
// FloatMaterialPropertyEffectTarget), see pn_envlit.wgsl->apply_fx().
pub const ENVLIT_FX_EMISSION_BRIGHTNESS: u32 = 1; // _EmissionBrightness
pub const ENVLIT_FX_TIME_OFFSET: u32 = 2; // _TimeOffset
pub const ENVLIT_FX_GRADIENT_POSITION: u32 = 3; // _EmissionGradientPosition
pub const ENVLIT_FX_NOISE_SCALE: u32 = 4; // _SDFNoiseScale
pub const ENVLIT_FX_NOISE_INTENSITY: u32 = 5; // _SDFNoiseIntensity
pub const ENVLIT_FX_MASK_INTENSITY: u32 = 6; // _EmissionMaskIntensity
pub const ENVLIT_FX_MASK2_INTENSITY: u32 = 7; // _SecondaryEmissionMaskIntensity
pub const ENVLIT_FX_GRADIENT_INTENSITY: u32 = 8; // _EmissionGradientIntensity
pub const ENVLIT_FX_SDF_POINT_INTENSITY: u32 = 9; // _SDFPointIntensity
pub const ENVLIT_FX_SDF_NEGATIVE_INTENSITY: u32 = 10; // _SDFNegativeIntensity
pub const ENVLIT_FX_DISPLACEMENT_STRENGTH: u32 = 11; // _DisplacementStrength (SpectrogramRowPropertyAnimator)
pub const ENVLIT_FX_DISTORTION_STRENGTH: u32 = 12; // _DistortionStrength (SpectrogramRowPropertyAnimator)
// _DisplacementAxisMultiplier x, y, z in rsaber's axes (VertexDisplacementFloatFxGroupEffectTarget).
pub const ENVLIT_FX_DISPLACEMENT_AXIS: [u32; 3] = [13, 14, 15];
pub const ENVLIT_FX_DETAIL_INTENSITY: u32 = 16; // _OcclusionDetailIntensity
pub const ENVLIT_FX_TEXMESH_MASK: u32 = 17; // _MaskStrength (only textured meshes, see texmesh.rs)
pub const ENVLIT_FX_DISSOLVE_PROGRESS: u32 = 18; // _DissolveProgress

// Properties which can be set per instance: the fragment shader reads the first 5.
pub const ENVLIT_FX_SLOTS: usize = 8;
pub const ENVLIT_FX_FRAGMENT_SLOTS: usize = 5;

// Properties only read by the vertex shader.
pub fn envlit_fx_vertex_only(prop: u32) -> bool {
    prop == ENVLIT_FX_DISPLACEMENT_STRENGTH || prop == ENVLIT_FX_DETAIL_INTENSITY || prop == ENVLIT_FX_DISSOLVE_PROGRESS || ENVLIT_FX_DISPLACEMENT_AXIS.contains(&prop)
}

impl InstEnvLitBuf {
    #[allow(clippy::too_many_arguments)]
    pub fn fill(surface: u32, color: &[f32; 3], reflection: &[f32; 3], emission: &[f32; 4], fx: &[f32; ENVLIT_FX_SLOTS], fx_slots: [u32; 2], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            reflection: *reflection,
            emission: *emission,
            surface,
            fx: [fx[0], fx[1], fx[2], fx[3]],
            fx_slots: fx_slots[0],
            fx2: [fx[4], fx[5], fx[6], fx[7]],
            fx_slots2: fx_slots[1],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Note like Beat Saber's Custom/NoteHD: reflection of a cube map in the color of the note,
// darker at the rim, bloom fog (see pn_note.wgsl).
const INST_NOTE_ATTRS: [VertexAttribute; 6] = vertex_attr_array![ // See vertex shader->@location().
    12 => Float32x4, // color
    10 => Float32x4, // param: smoothness, rim offset, rim scale, rim darkening
    11 => Float32x4, // param2: rim camera distance offset, rim camera distance scale, rim blurs (0 or 1), cutout
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

// Material values of Beat Saber's notes and bombs (Custom/NoteHD), see InstNoteBuf::fill().
#[derive(Clone, Copy)]
pub struct NoteMaterial {
    pub smoothness: f32,
    pub rim_offset: f32,
    pub rim_scale: f32,
    pub rim_darkening: f32,
    pub rim_camera_distance_offset: f32,
    pub rim_camera_distance_scale: f32,
    pub rim_blurs: bool, // ENABLE_RIM_DIM: the rim is also more blurred.
}

// Beat Saber: material NoteHD.
pub const NOTE_MATERIAL: NoteMaterial = NoteMaterial {
    smoothness: 0.95,
    rim_offset: -0.1,
    rim_scale: 2.0,
    rim_darkening: 0.2,
    rim_camera_distance_offset: 5.0,
    rim_camera_distance_scale: 0.03,
    rim_blurs: true,
};

// Beat Saber: material BombNoteHD (a sharp reflection).
pub const BOMB_MATERIAL: NoteMaterial = NoteMaterial {
    smoothness: 1.0,
    rim_offset: -0.3,
    rim_scale: 2.0,
    rim_darkening: 0.0,
    rim_camera_distance_offset: 4.0,
    rim_camera_distance_scale: 0.01,
    rim_blurs: false,
};

pub struct InstNote {
    reflection_opt: Option<(Sampler, TextureView)>,
}

impl InstNote {
    fn new() -> Self {
        Self {
            reflection_opt: None,
        }
    }

    pub fn has_reflection(&self) -> bool {
        self.reflection_opt.is_some()
    }

    // Reflection cube map (the bind group needs it).
    pub fn set_reflection(&mut self, sampler: &Sampler, texture: &TextureView) {
        self.reflection_opt = Some((sampler.clone(), texture.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTextureCube, 1), // 1
            (BindLayoutType::SingleSampler, 1), // 2
            (BindLayoutType::SingleTexture3D, 1), // 3
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (sampler, texture) = self.reflection_opt.as_ref().expect("Note reflection is not set");

        // Dissolve when the level failed (Beat Saber: CutoutEffect of NoteHD/BombNoteHD with the
        // global 3D noise of Noise3DTexturesGenerator, the same texture as the debris).
        let (cutout_sampler, cutout) = crate::render::model::cutout_noise_texture(&output_device);

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 1, // See vertex/fragment shader->@binding().
                    resource: BindingResource::TextureView(texture),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&cutout_sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(&cutout),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstNoteBuf {
    color: [f32; 4],
    param: [f32; 4],
    param2: [f32; 4],
    model_buf: ModelBuf,
}

impl InstNoteBuf {
    pub fn fill(color: &Color, material: &NoteMaterial, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: [color.0[0], color.0[1], color.0[2], 1.0],
            param: [material.smoothness, material.rim_offset, material.rim_scale, material.rim_darkening],
            param2: [material.rim_camera_distance_offset, material.rim_camera_distance_scale, if material.rim_blurs { 1.0 } else { 0.0 }, 0.0],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }

    // Dissolve (Beat Saber: _Cutout of the CutoutEffect, 0: none, 1: dissolved), see pn_note.wgsl.
    pub fn with_cutout(mut self, cutout: f32) -> Self {
        self.param2[3] = cutout.clamp(0.0, 1.0);
        self
    }
}

// Front of the notes like in Beat Saber (see pn_noteglow.wgsl): the arrow (Custom/GlowingInstancedHD,
// white), the glow around the arrow (NoteArrowGlow, added) and the dot (NoteCircleGlow, white
// boosted), the glows with the alpha of their texture.
const INST_NOTEGLOW_ATTRS: [VertexAttribute; 4] = vertex_attr_array![ // See vertex shader->@location().
    12 => Float32x4, // color, mode
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub const NOTEGLOW_MODE_ARROW_GLOW: f32 = 0.0;
pub const NOTEGLOW_MODE_DOT: f32 = 1.0;
pub const NOTEGLOW_MODE_ARROW: f32 = 2.0;
// Cutout of the arrow (disappearing arrows, ghost notes), added to the mode: mode + cutout * scale.
pub const NOTEGLOW_CUTOUT_SCALE: f32 = 0.4;

pub struct InstNoteGlow {
    texture_opt: Option<(Sampler, TextureView)>,
}

impl InstNoteGlow {
    fn new() -> Self {
        Self {
            texture_opt: None,
        }
    }

    pub fn has_texture(&self) -> bool {
        self.texture_opt.is_some()
    }

    // Glow texture (the bind group needs it).
    pub fn set_texture(&mut self, sampler: &Sampler, texture: &TextureView) {
        self.texture_opt = Some((sampler.clone(), texture.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2D, 1), // 1
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (sampler, texture) = self.texture_opt.as_ref().expect("Note glow texture is not set");

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 1, // See vertex/fragment shader->@binding().
                    resource: BindingResource::TextureView(texture),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstNoteGlowBuf {
    color: [f32; 4],
    model_buf: ModelBuf,
}

impl InstNoteGlowBuf {
    // mode: NOTEGLOW_MODE_*
    pub fn fill(color: &Color, mode: f32, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: [color.0[0], color.0[1], color.0[2], mode],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Debris of a cut note like Beat Saber's NoteDebrisHD (see pn_notedebris.wgsl): the note body,
// cut along the saber plane, dissolving with a 3D noise texture over its lifetime.
const INST_NOTEDEBRIS_ATTRS: [VertexAttribute; 6] = vertex_attr_array![ // See vertex shader->@location().
    9 => Float32x4, // cut plane: normal (model axes), offset [m]
    10 => Float32x4, // cutout: noise texture offset (Unity axes), cutout 0..1
    12 => Float32x4, // color
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub struct InstNoteDebris {
    textures_opt: Option<(Sampler, TextureView, Sampler, TextureView)>,
}

impl InstNoteDebris {
    fn new() -> Self {
        Self {
            textures_opt: None,
        }
    }

    pub fn has_textures(&self) -> bool {
        self.textures_opt.is_some()
    }

    // Reflection cube map and cutout noise (3D), the bind group needs them.
    pub fn set_textures(&mut self, reflection_sampler: &Sampler, reflection: &TextureView, cutout_sampler: &Sampler, cutout: &TextureView) {
        self.textures_opt = Some((reflection_sampler.clone(), reflection.clone(), cutout_sampler.clone(), cutout.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTextureCube, 1), // 1
            (BindLayoutType::SingleSampler, 1), // 2
            (BindLayoutType::SingleTexture3D, 1), // 3
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (reflection_sampler, reflection, cutout_sampler, cutout) = self.textures_opt.as_ref().expect("Note debris textures are not set");

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(reflection_sampler),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(reflection),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(cutout_sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(cutout),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstNoteDebrisBuf {
    cut_plane: [f32; 4],
    cutout: [f32; 4],
    color: [f32; 4],
    model_buf: ModelBuf,
}

impl InstNoteDebrisBuf {
    // cut_plane: normal (model axes) and offset [m], cutout: noise offset and cutout (0..1).
    pub fn fill(color: &Color, cut_plane: &[f32; 4], cutout: &[f32; 4], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            cut_plane: *cut_plane,
            cutout: *cutout,
            color: [color.0[0], color.0[1], color.0[2], 1.0],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Burn marks of the sabers on the floor like in Beat Saber (see p_burnmark.wgsl): a quad on the
// floor, either the area with the burn mark texture or the glow where a saber touches the floor,
// or the glow where the sabers clash (facing the eye).
const INST_BURNMARK_ATTRS: [VertexAttribute; 3] = vertex_attr_array![ // See vertex shader->@location().
    8 => Float32x4, // center, mode (BURNMARK_MODE_*)
    9 => Float32x4, // size (x, y)
    10 => Float32x4, // color, alpha
];

pub const BURNMARK_MODE_AREA: f32 = 0.0;
pub const BURNMARK_MODE_GLOW: f32 = 1.0; // Lying on the floor.
pub const BURNMARK_MODE_BILLBOARD: f32 = 2.0; // Glow facing the eye, moved towards it by 4 cm.
pub const BURNMARK_MODE_WALL_X: f32 = 3.0; // Glow on a wall face with the normal along x.
pub const BURNMARK_MODE_WALL_Y: f32 = 4.0; // Glow on a wall face with the normal along y.

pub struct InstBurnMark {
    texture_opt: Option<(Sampler, TextureView)>,
}

impl InstBurnMark {
    fn new() -> Self {
        Self {
            texture_opt: None,
        }
    }

    pub fn has_texture(&self) -> bool {
        self.texture_opt.is_some()
    }

    // Texture of the burn marks, see render::burnmark.
    pub fn set_texture(&mut self, sampler: &Sampler, texture: &TextureView) {
        self.texture_opt = Some((sampler.clone(), texture.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2D, 1), // 1
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (sampler, texture) = self.texture_opt.as_ref().expect("Burn mark texture is not set");

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(texture),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstBurnMarkBuf {
    pos_mode: [f32; 4],
    size: [f32; 4],
    color: [f32; 4],
}

impl InstBurnMarkBuf {
    pub fn fill(pos: &Vector3<f32>, mode: f32, size: &[f32; 2], color: &[f32; 4]) -> Self {
        Self {
            pos_mode: [pos.x, pos.y, pos.z, mode],
            size: [size[0], size[1], 0.0, 0.0],
            color: *color,
        }
    }
}

// Small additive billboard facing the eye, like Beat Saber's CustomParticles with Unity's
// default particle texture (see p_particle.wgsl).
const INST_PARTICLE_ATTRS: [VertexAttribute; 3] = vertex_attr_array![ // See vertex shader->@location().
    8 => Float32x4, // pos, size
    9 => Float32x4, // color (rgb premultiplied by the intensity), alpha
    10 => Float32x4, // stretch: vector from the tail to the head, mode (PARTICLE_MODE_*)
];

// Round soft dot (Unity's default particle texture).
pub const PARTICLE_MODE_DOT: f32 = 0.0;
// Stretched billboard of the cut sparkles (Beat Saber: material Sparkle, Custom/CustomParticles
// with CLOSE_TO_CAMERA_DISAPPEAR, SQUARE_ALPHA, VERTEX_COLOR, _WHITEBOOSTTYPE_ALWAYS).
pub const PARTICLE_MODE_SPARKLE: f32 = 1.0;
// Stretched billboard of the burn mark, clash and wall sparkles (Beat Saber: material
// SaberBurnMarkSparkle: texture Sparkle, _AlphaMultiplier 1, SQUARE_ALPHA, _BaseColorBoost 1,
// threshold 0.1, no CLOSE_TO_CAMERA_DISAPPEAR, blend SrcAlpha One).
pub const PARTICLE_MODE_BURN_SPARKLE: f32 = 2.0;

pub struct InstParticle;

impl InstParticle {
    fn new() -> Self {
        Self {
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        empty_bind_layouts()
    }

    fn create_bind_group(&self, _output_device: OutputDeviceRc, _bg_layout: &BindGroupLayout) -> BindGroup {
        panic!("No bind entries");
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstParticleBuf {
    pos_size: [f32; 4],
    color: [f32; 4],
    stretch: [f32; 4],
}

impl InstParticleBuf {
    pub fn fill(pos: &Vector3<f32>, size: f32, color: &[f32; 4]) -> Self {
        Self {
            pos_size: [pos.x, pos.y, pos.z, size],
            color: *color,
            stretch: [0.0, 0.0, 0.0, PARTICLE_MODE_DOT],
        }
    }

    // Stretched billboard from tail to tail + stretch, width: size.
    pub fn fill_stretched(tail: &Vector3<f32>, stretch: &Vector3<f32>, width: f32, color: &[f32; 4], mode: f32) -> Self {
        Self {
            pos_size: [tail.x, tail.y, tail.z, width],
            color: *color,
            stretch: [stretch.x, stretch.y, stretch.z, mode],
        }
    }
}

// Saber like in Beat Saber (see pn_saber.wgsl): handle (Custom/SimpleLit, dark color with
// a rim in the saber color), blade (Custom/SaberBlade, white with the saber color in the
// middle) and glowing edges (Custom/GlowingInstancedLW, white).
const INST_SABER_ATTRS: [VertexAttribute; 5] = vertex_attr_array![ // See vertex shader->@location().
    10 => Float32x4, // color: rgb (linear), mode
    11 => Float32x4, // color2: rgb (linear)
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub const SABER_MODE_HANDLE: f32 = 0.0;
pub const SABER_MODE_BLADE: f32 = 1.0;
pub const SABER_MODE_EDGES: f32 = 2.0;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstSaberBuf {
    color: [f32; 4],
    color2: [f32; 4],
    model_buf: ModelBuf,
}

impl InstSaberBuf {
    // mode: SABER_MODE_*
    pub fn fill(color: &Color, color2: &Color, mode: f32, model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: [color.0[0], color.0[1], color.0[2], mode],
            color2: [color2.0[0], color2.0[1], color2.0[2], 0.0],
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Fake glows of Beat Saber without bloom post-processing, added to the frame: sabers
// (Custom/Parametric3SliceSprite, see p_saberglow.wgsl) and walls (Custom/ParametricBoxFakeGlow,
// see pn_obstacleglow.wgsl).
const INST_FAKEGLOW_ATTRS: [VertexAttribute; 4] = vertex_attr_array![ // See vertex shader->@location().
    11 => Float32x4, // color: rgb (linear), alpha
    12 => Float32x4, // size: depends on the shader
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

// Arc like Beat Saber's sliders (Custom/SliderNoteCrossedStrips): two crossed additive strips
// along a Bezier path, which is evaluated and moved in the vertex shader (see p_arc.wgsl).
const INST_ARC_ATTRS: [VertexAttribute; 11] = vertex_attr_array![ // See vertex shader->@location().
    1 => Float32x4, // p0, w: time until the head arrives
    2 => Float32x4, // p1, w: speed
    3 => Float32x4, // p2, w: half jump duration
    4 => Float32x4, // p3, w: unused
    5 => Float32x4, // p4, w: unused
    6 => Float32x4, // p5, w: unused
    7 => Float32x4, // p6, w: two segments
    8 => Float32x4, // color (rgb times intensity), width
    9 => Float32x4, // depth of the head, rise of the head, random, length of the path
    10 => Float32x4, // head and tail fade lengths, z distance head to tail, rise of the tail
    11 => Float32x4, // saber attraction point, attraction multiplier
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstFakeGlowBuf {
    color: [f32; 4],
    size: [f32; 4],
    rot: [f32; 4],
    pos: [f32; 3],
}

impl InstFakeGlowBuf {
    pub fn fill(color: &[f32; 4], size: &[f32; 4], model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color: *color,
            size: *size,
            rot: (*model_rot).into(),
            pos: (*model_pos).into(),
        }
    }
}

// Baked glows of the environment's light tubes (Custom/Parametric3SliceSprite, see p_envglow.wgsl).
const INST_ENVGLOW_ATTRS: [VertexAttribute; 8] = vertex_attr_array![ // See vertex shader->@location().
    6 => Float32x4, // color: rgb (linear), alpha
    7 => Float32x4, // size: _SizeParams
    8 => Float32x4, // shape: start/end width, start/end alpha
    9 => Float32x4, // param: cap uv size, texture v offset and scale, flags
    10 => Float32x4, // fog: start offset, scale, height scale, height offset
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
    11 => Float32x2, // trim: part of the start, end cap which is not drawn
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstEnvGlowBuf {
    pub color: [f32; 4],
    pub size: [f32; 4],
    pub shape: [f32; 4],
    pub param: [f32; 4],
    pub fog: [f32; 4],
    pub rot: [f32; 4],
    pub pos: [f32; 3],
    pub trim: [f32; 2],
}

// Glowing ring of the menu (Beat Saber's MenuFogRing, see p_fogring.wgsl).
const INST_FOGRING_ATTRS: [VertexAttribute; 1] = vertex_attr_array![ // See vertex shader->@location().
    15 => Float32x4, // color: rgb (linear), alpha
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstFogRingBuf {
    pub color: [f32; 4],
}

// Part of a custom saber (imported .saber, see repo/customsaber.rs and pn_customsaber.wgsl).
const INST_CUSTOMSABER_ATTRS: [VertexAttribute; 6] = vertex_attr_array![ // See vertex shader->@location().
    10 => Float32x4, // color: rgb (linear), alpha
    11 => Float32x4, // params: lit, matcap, alpha texture, -
    12 => Float32x4, // st: texture scale (xy), offset (zw)
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstCustomSaberBuf {
    color: [f32; 4],
    params: [f32; 4],
    st: [f32; 4],
    model_buf: ModelBuf,
}

impl InstCustomSaberBuf {
    pub fn fill(color: [f32; 4], params: [f32; 4], st: [f32; 4], model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color,
            params,
            st,
            model_buf: ModelBuf::fill(&Vector3::new(1.0, 1.0, 1.0), model_rot, model_pos),
        }
    }

    // Like fill(), with a model scale (textured particles, see texparticle.rs).
    pub fn fill_scaled(color: [f32; 4], params: [f32; 4], st: [f32; 4], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            color,
            params,
            st,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// Effect mesh of an environment (see repo/envfx.rs), 5 vectors with the parameters of the shader:
// pn_fire.wgsl: st (cell scale, offset), weights of the texture channels, color (rgb * intensity,
// alpha), params (alpha multiplier, gradient v, white boost multiplier, flags), dissolve plane.
// pn_lightning.wgsl, pn_spectro.wgsl: see there.
const INST_ENVFX_ATTRS: [VertexAttribute; 8] = vertex_attr_array![ // See vertex shader->@location().
    8 => Float32x4,
    9 => Float32x4,
    10 => Float32x4,
    11 => Float32x4,
    12 => Float32x4,
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

// Textured mesh of an environment (see repo/texmesh.rs), 8 vectors with the parameters of the
// shader, see VertexIn of pn_texmesh.wgsl and pn_rain.wgsl.
const INST_TEXMESH_ATTRS: [VertexAttribute; 11] = vertex_attr_array![ // See vertex shader->@location().
    8 => Float32x4, // Scale, offset of the texture coordinates
    9 => Float32x4, // ... of the mask
    10 => Float32x4, // ... of the mask 2
    11 => Float32x4, // Color
    12 => Float32x4, // Fog
    5 => Float32x4, // Layers, flags
    6 => Float32x4, // Parameters
    7 => Float32x4,
    13 => Float32x3, // model_scale
    14 => Float32x4, // model_rot
    15 => Float32x3, // model_pos
];

pub const TEXMESH_SQUARE_ALPHA: u32 = 1;
pub const TEXMESH_HEIGHT_FOG: u32 = 2;
pub const TEXMESH_CLIP: u32 = 4;
pub const TEXMESH_MASK_ADD: u32 = 8;
pub const TEXMESH_ALIGN: u32 = 16;
pub const TEXMESH_ALIGN_SQUARE: u32 = 32;
pub const TEXMESH_SRC_ALPHA: u32 = 64;

// Features of a variant of pn_glowmesh.wgsl, see there.
pub const GLOW_TEXTURE: u32 = 1;
pub const GLOW_SQUARE_ALPHA: u32 = 2;
pub const GLOW_FOG: u32 = 4;
pub const GLOW_HEIGHT_FOG: u32 = 8;
pub const GLOW_BOOST: u32 = 0x10;
pub const GLOW_MASK: u32 = 0x20;
pub const GLOW_MASK_ADD: u32 = 0x40;
pub const GLOW_MASK_MASKED_ADD: u32 = 0x80;
pub const GLOW_MASK_UV1: u32 = 0x100;
pub const GLOW_MASK_CLAMP: u32 = 0x200;
pub const GLOW_MASK2: u32 = 0x400;
pub const GLOW_MASK2_MASKED_ADD: u32 = 0x800;
pub const GLOW_MASK2_UV1: u32 = 0x1000;
pub const GLOW_ALIGN: u32 = 0x2000;
pub const GLOW_ALIGN_SQUARE: u32 = 0x4000;
pub const GLOW_VERTEX_ALPHA: u32 = 0x8000;
pub const GLOW_VERTEX_SQUARE: u32 = 0x1_0000;
pub const GLOW_VERTEX_RED: u32 = 0x2_0000;
pub const GLOW_VERTEX_RGB: u32 = 0x4_0000;
pub const GLOW_DISTORT: u32 = 0x8_0000;
pub const GLOW_SECOND: u32 = 0x10_0000;
pub const GLOW_TEXTURE_RGB: u32 = 0x20_0000;
pub const GLOW_GRADIENT: u32 = 0x40_0000;
pub const GLOW_FRAMES: u32 = 0x80_0000;
pub const GLOW_PIXELATE: u32 = 0x100_0000;
pub const GLOW_CLIP: u32 = 0x200_0000;
pub const GLOW_SPECTRO: u32 = 0x400_0000;
pub const GLOW_CURVE: u32 = 0x800_0000;
pub const GLOW_TEXTURE_MIRROR: u32 = 0x1000_0000;
pub const GLOW_WRAP: u32 = 0x2000_0000;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstTexMeshBuf {
    params: [[f32; 4]; 8],
    model_buf: ModelBuf,
}

impl InstTexMeshBuf {
    pub fn fill(params: &[[f32; 4]; 8], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            params: *params,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

pub const FIRE_VERTEX_ALPHA: u32 = 1;
pub const FIRE_SQUARE_ALPHA: u32 = 2;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstEnvFxBuf {
    params: [[f32; 4]; 5],
    model_buf: ModelBuf,
}

impl InstEnvFxBuf {
    pub fn fill(params: &[[f32; 4]; 5], model_scale: &Vector3<f32>, model_rot: &Quaternion<f32>, model_pos: &Vector3<f32>) -> Self {
        Self {
            params: *params,
            model_buf: ModelBuf::fill(model_scale, model_rot, model_pos),
        }
    }
}

// A texture (e.g. of a fake glow), sampler at binding 0, texture at binding 1.
pub struct InstTexture {
    texture_opt: Option<(Sampler, TextureView)>,
}

impl InstTexture {
    fn new() -> Self {
        Self {
            texture_opt: None,
        }
    }

    pub fn has_texture(&self) -> bool {
        self.texture_opt.is_some()
    }

    // The bind group needs the texture.
    pub fn set_texture(&mut self, sampler: &Sampler, texture: &TextureView) {
        self.texture_opt = Some((sampler.clone(), texture.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2D, 1), // 1
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (sampler, texture) = self.texture_opt.as_ref().expect("Texture is not set");

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 1, // See vertex/fragment shader->@binding().
                    resource: BindingResource::TextureView(texture),
                },
            ]
        })
    }
}

// Like InstTexture with a 2D texture array.
pub struct InstTextureArray(InstTexture);

impl InstTextureArray {
    fn new() -> Self {
        Self(InstTexture::new())
    }

    pub fn has_texture(&self) -> bool {
        self.0.has_texture()
    }

    pub fn set_texture(&mut self, sampler: &Sampler, texture: &TextureView) {
        self.0.set_texture(sampler, texture);
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2DArray, 1), // 1
        ])
    }
}

// Textures (2D array) and the skin matrices of an animated character, see pn_character.wgsl.
pub struct InstCharacter {
    resources_opt: Option<(Sampler, TextureView, Buffer)>,
}

impl InstCharacter {
    fn new() -> Self {
        Self {
            resources_opt: None,
        }
    }

    pub fn has_resources(&self) -> bool {
        self.resources_opt.is_some()
    }

    // The bind group needs them.
    pub fn set_resources(&mut self, sampler: &Sampler, texture: &TextureView, skins: &Buffer) {
        self.resources_opt = Some((sampler.clone(), texture.clone(), skins.clone()));
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        Box::from([
            (BindLayoutType::SingleSampler, 1), // 0
            (BindLayoutType::SingleTexture2DArray, 1), // 1
            (BindLayoutType::StorageBuffer, 1), // 2
        ])
    }

    fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        let (sampler, texture, skins) = self.resources_opt.as_ref().expect("Character has no resources");

        output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Sampler(sampler),
                },
                BindGroupEntry {
                    binding: 1, // See vertex/fragment shader->@binding().
                    resource: BindingResource::TextureView(texture),
                },
                BindGroupEntry {
                    binding: 2, // See vertex/fragment shader->@binding().
                    resource: skins.as_entire_binding(),
                },
            ]
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct InstArcBuf {
    pub data: [[f32; 4]; 11],
}

#[expect(non_snake_case)]
#[expect(non_upper_case_globals)]
pub mod InstShaderSize {
    use std::mem;

    pub static SimpleColor: usize = mem::size_of::<super::InstSimpleColorBuf>();
    pub static PhongColor: usize = mem::size_of::<super::InstPhongColorBuf>();
    pub static Grid: usize = mem::size_of::<super::InstGridBuf>();
    pub static Window: usize = mem::size_of::<super::InstWindowBuf>();
    pub static Obstacle: usize = mem::size_of::<super::InstObstacleBuf>();
    pub static Glow: usize = mem::size_of::<super::InstGlowBuf>();
    pub static Trail: usize = mem::size_of::<super::InstTrailBuf>();
    pub static Mirror: usize = mem::size_of::<super::InstMirrorBuf>();
    pub static Additive: usize = mem::size_of::<super::InstPhongColorBuf>();
    pub static EnvLit: usize = mem::size_of::<super::InstEnvLitBuf>();
    pub static Note: usize = mem::size_of::<super::InstNoteBuf>();
    pub static Particle: usize = mem::size_of::<super::InstParticleBuf>();
    pub static Bloom: usize = mem::size_of::<super::InstParticleBuf>();
    pub static NoteArrow: usize = mem::size_of::<super::InstNoteGlowBuf>();
    pub static NoteGlowAdd: usize = mem::size_of::<super::InstNoteGlowBuf>();
    pub static NoteGlowDot: usize = mem::size_of::<super::InstNoteGlowBuf>();
    pub static NoteDebris: usize = mem::size_of::<super::InstNoteDebrisBuf>();
    pub static BurnMark: usize = mem::size_of::<super::InstBurnMarkBuf>();
    pub static Saber: usize = mem::size_of::<super::InstSaberBuf>();
    pub static SaberGlow: usize = mem::size_of::<super::InstFakeGlowBuf>();
    pub static ObstacleGlow: usize = mem::size_of::<super::InstFakeGlowBuf>();
    pub static Arc: usize = mem::size_of::<super::InstArcBuf>();
    pub static EnvGlow: usize = mem::size_of::<super::InstEnvGlowBuf>();
    pub static FogRing: usize = mem::size_of::<super::InstFogRingBuf>();
    pub static MenuSmoke: usize = mem::size_of::<super::InstFogRingBuf>();
    pub static MoveBack: usize = mem::size_of::<super::InstFogRingBuf>();
    pub static Fire: usize = mem::size_of::<super::InstEnvFxBuf>();
    pub static Lightning: usize = mem::size_of::<super::InstEnvFxBuf>();
    pub static SpectroAdd: usize = mem::size_of::<super::InstEnvFxBuf>();
    pub static SpectroMax: usize = mem::size_of::<super::InstEnvFxBuf>();
    pub static TexMeshAdd: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static TexMeshMax: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static TexMeshClip: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static GlowMesh: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static Rain: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static Character: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static Video: usize = mem::size_of::<super::InstTexMeshBuf>();
    pub static CustomSaber: usize = mem::size_of::<super::InstCustomSaberBuf>();
    pub static CustomSaberBlend: usize = mem::size_of::<super::InstCustomSaberBuf>();
    pub static CustomSaberAdd: usize = mem::size_of::<super::InstCustomSaberBuf>();
}

#[derive(Clone)]
pub enum InstShaderType {
    SimpleColor,
    PhongColor,
    Grid,
    Window,
    Obstacle,
    Glow,
    Trail,
    Mirror,
    Additive, // Like PhongColor, but added to the frame (emissive glow meshes).
    EnvLit,
    Note,
    Particle,
    NoteArrow, // Opaque.
    NoteGlowAdd, // Added to the frame.
    NoteGlowDot, // Premultiplied alpha.
    NoteDebris,
    BurnMark, // Premultiplied alpha.
    Saber, // Opaque.
    SaberGlow, // Added to the frame.
    ObstacleGlow, // Added to the frame.
    Arc, // Added to the frame.
    Bloom, // Full-screen, the blurred lights added to the frame (cheap bloom).
    EnvGlow, // Added to the frame.
    FogRing, // Added to the frame.
    MenuSmoke, // Added to the frame (smoke of the menu, same instance data as FogRing).
    MoveBack, // Premultiplied alpha (wall in front of the player, same instance data as FogRing).
    Fire, // Added to the frame (fire of an environment).
    Lightning, // Added to the frame (lightning of an environment).
    SpectroAdd, // Added to the frame (equalizer of an environment).
    SpectroMax, // Like SpectroAdd, blended with the maximum (Beat Saber: BlendOp.Max).
    // Textured meshes of an environment (repo/texmesh.rs), they write the depth like the materials.
    TexMeshAdd, // Added to the frame (visor texts of DaftPunk).
    TexMeshMax, // Maximum (Britney's tube).
    TexMeshClip, // Alpha clip and premultiplied alpha (crowd).
    GlowMesh, // Added to the frame, with shader variants (see GLOW_*). No depth write (_CustomZWrite 0).
    Rain, // Added to the frame (Billie). No depth write: Beat Saber draws it at the end.
    Character, // Opaque, animated on the GPU (characters of BTS, same instance data as the textured meshes).
    Video, // Added to the frame (screens of Pyro, same instance data as the textured meshes).
    CustomSaber, // Opaque part of a custom saber.
    CustomSaberBlend, // Alpha blended part of a custom saber.
    CustomSaberAdd, // Part of a custom saber added to the frame.
}

impl InstShaderType {
    // Category for the performance display, index into util::SCENE_CATEGORIES.
    pub fn get_category(&self) -> usize {
        match self {
            InstShaderType::EnvLit | InstShaderType::PhongColor | InstShaderType::Mirror | InstShaderType::Grid | InstShaderType::Character => 0,
            InstShaderType::EnvGlow | InstShaderType::Additive | InstShaderType::Glow | InstShaderType::Particle | InstShaderType::Bloom | InstShaderType::FogRing | InstShaderType::MenuSmoke | InstShaderType::Fire | InstShaderType::Lightning | InstShaderType::SpectroAdd | InstShaderType::SpectroMax | InstShaderType::TexMeshAdd | InstShaderType::TexMeshMax | InstShaderType::TexMeshClip | InstShaderType::GlowMesh | InstShaderType::Rain | InstShaderType::Video => 1,
            InstShaderType::Note | InstShaderType::NoteArrow | InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot | InstShaderType::NoteDebris | InstShaderType::Arc | InstShaderType::BurnMark => 2,
            InstShaderType::Saber | InstShaderType::Trail | InstShaderType::SaberGlow | InstShaderType::CustomSaber | InstShaderType::CustomSaberBlend | InstShaderType::CustomSaberAdd => 3,
            InstShaderType::Obstacle | InstShaderType::ObstacleGlow => 4,
            InstShaderType::Window | InstShaderType::SimpleColor | InstShaderType::MoveBack => 5,
        }
    }

    pub fn get_name(&self) -> &str {
        match self {
            InstShaderType::SimpleColor => "simplec",
            InstShaderType::PhongColor => "phongc",
            InstShaderType::Grid => "grid",
            InstShaderType::Window => "window",
            InstShaderType::Obstacle => "obstacle",
            InstShaderType::Glow => "glow",
            InstShaderType::Trail => "trail",
            InstShaderType::Mirror => "mirror",
            InstShaderType::Additive => "phongc",
            InstShaderType::EnvLit => "envlit",
            InstShaderType::Note => "note",
            InstShaderType::Particle => "particle",
            InstShaderType::Bloom => "bloom",
            InstShaderType::NoteArrow | InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot => "noteglow",
            InstShaderType::NoteDebris => "notedebris",
            InstShaderType::BurnMark => "burnmark",
            InstShaderType::Saber => "saber",
            InstShaderType::SaberGlow => "saberglow",
            InstShaderType::ObstacleGlow => "obstacleglow",
            InstShaderType::Arc => "arc",
            InstShaderType::EnvGlow => "envglow",
            InstShaderType::FogRing => "fogring",
            InstShaderType::MenuSmoke => "menusmoke",
            InstShaderType::MoveBack => "moveback",
            InstShaderType::Fire => "fire",
            InstShaderType::Lightning => "lightning",
            InstShaderType::SpectroAdd | InstShaderType::SpectroMax => "spectro",
            InstShaderType::TexMeshAdd | InstShaderType::TexMeshMax | InstShaderType::TexMeshClip => "texmesh",
            InstShaderType::GlowMesh => "glowmesh",
            InstShaderType::Rain => "rain",
            InstShaderType::Character => "character",
            InstShaderType::Video => "video",
            InstShaderType::CustomSaber | InstShaderType::CustomSaberBlend | InstShaderType::CustomSaberAdd => "customsaber",
        }
    }

    pub fn get_layout(&self) -> OutputVertexBufferLayout<'_> {
        let (array_stride, attributes) = match self {
            InstShaderType::SimpleColor => (InstShaderSize::SimpleColor, INST_SIMPLECOLOR_ATTRS.as_slice()),
            InstShaderType::PhongColor => (InstShaderSize::PhongColor, INST_PHONGCOLOR_ATTRS.as_slice()),
            InstShaderType::Grid => (InstShaderSize::Grid, INST_GRID_ATTRS.as_slice()),
            InstShaderType::Window => (InstShaderSize::Window, INST_WINDOW_ATTRS.as_slice()),
            InstShaderType::Obstacle => (InstShaderSize::Obstacle, INST_OBSTACLE_ATTRS.as_slice()),
            InstShaderType::Glow => (InstShaderSize::Glow, INST_GLOW_ATTRS.as_slice()),
            InstShaderType::Trail => (InstShaderSize::Trail, INST_TRAIL_ATTRS.as_slice()),
            InstShaderType::Mirror => (InstShaderSize::Mirror, INST_MIRROR_ATTRS.as_slice()),
            InstShaderType::Additive => (InstShaderSize::Additive, INST_PHONGCOLOR_ATTRS.as_slice()),
            InstShaderType::EnvLit => (InstShaderSize::EnvLit, INST_ENVLIT_ATTRS.as_slice()),
            InstShaderType::Note => (InstShaderSize::Note, INST_NOTE_ATTRS.as_slice()),
            InstShaderType::Particle | InstShaderType::Bloom => (InstShaderSize::Particle, INST_PARTICLE_ATTRS.as_slice()),
            InstShaderType::NoteArrow => (InstShaderSize::NoteArrow, INST_NOTEGLOW_ATTRS.as_slice()),
            InstShaderType::NoteGlowAdd => (InstShaderSize::NoteGlowAdd, INST_NOTEGLOW_ATTRS.as_slice()),
            InstShaderType::NoteGlowDot => (InstShaderSize::NoteGlowDot, INST_NOTEGLOW_ATTRS.as_slice()),
            InstShaderType::NoteDebris => (InstShaderSize::NoteDebris, INST_NOTEDEBRIS_ATTRS.as_slice()),
            InstShaderType::BurnMark => (InstShaderSize::BurnMark, INST_BURNMARK_ATTRS.as_slice()),
            InstShaderType::Saber => (InstShaderSize::Saber, INST_SABER_ATTRS.as_slice()),
            InstShaderType::SaberGlow => (InstShaderSize::SaberGlow, INST_FAKEGLOW_ATTRS.as_slice()),
            InstShaderType::ObstacleGlow => (InstShaderSize::ObstacleGlow, INST_FAKEGLOW_ATTRS.as_slice()),
            InstShaderType::Arc => (InstShaderSize::Arc, INST_ARC_ATTRS.as_slice()),
            InstShaderType::EnvGlow => (InstShaderSize::EnvGlow, INST_ENVGLOW_ATTRS.as_slice()),
            InstShaderType::FogRing => (InstShaderSize::FogRing, INST_FOGRING_ATTRS.as_slice()),
            InstShaderType::MenuSmoke => (InstShaderSize::MenuSmoke, INST_FOGRING_ATTRS.as_slice()),
            InstShaderType::MoveBack => (InstShaderSize::MoveBack, INST_FOGRING_ATTRS.as_slice()),
            InstShaderType::Fire => (InstShaderSize::Fire, INST_ENVFX_ATTRS.as_slice()),
            InstShaderType::Lightning => (InstShaderSize::Lightning, INST_ENVFX_ATTRS.as_slice()),
            InstShaderType::SpectroAdd => (InstShaderSize::SpectroAdd, INST_ENVFX_ATTRS.as_slice()),
            InstShaderType::SpectroMax => (InstShaderSize::SpectroMax, INST_ENVFX_ATTRS.as_slice()),
            InstShaderType::TexMeshAdd => (InstShaderSize::TexMeshAdd, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::TexMeshMax => (InstShaderSize::TexMeshMax, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::TexMeshClip => (InstShaderSize::TexMeshClip, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::GlowMesh => (InstShaderSize::GlowMesh, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::Rain => (InstShaderSize::Rain, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::Character => (InstShaderSize::Character, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::Video => (InstShaderSize::Video, INST_TEXMESH_ATTRS.as_slice()),
            InstShaderType::CustomSaber => (InstShaderSize::CustomSaber, INST_CUSTOMSABER_ATTRS.as_slice()),
            InstShaderType::CustomSaberBlend => (InstShaderSize::CustomSaberBlend, INST_CUSTOMSABER_ATTRS.as_slice()),
            InstShaderType::CustomSaberAdd => (InstShaderSize::CustomSaberAdd, INST_CUSTOMSABER_ATTRS.as_slice()),
        };

        OutputVertexBufferLayout {
            array_stride: array_stride.try_into().unwrap(),
            step_mode: VertexStepMode::Instance,
            attributes,
        }
    }

    pub fn is_sorted(&self) -> bool {
        match self {
            InstShaderType::SimpleColor => false,
            InstShaderType::PhongColor => false,
            InstShaderType::Grid => false,
            InstShaderType::Window => true, // Windows can be transparent (e.g. HUD).
            InstShaderType::Obstacle => true,
            InstShaderType::Glow => false, // See is_late().
            InstShaderType::Trail => true,
            InstShaderType::Mirror => true, // Drawn after the reflections, see EnvMesh.
            InstShaderType::Additive => false, // See is_late().
            InstShaderType::EnvLit => false,
            InstShaderType::Note => false,
            InstShaderType::Particle | InstShaderType::Bloom => false, // See is_late().
            InstShaderType::NoteArrow => false,
            InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot => false, // See is_late().
            InstShaderType::NoteDebris => false,
            InstShaderType::BurnMark => false, // See is_late().
            InstShaderType::Saber => false,
            InstShaderType::SaberGlow | InstShaderType::ObstacleGlow => true, // Must be drawn after opaque objects (no depth write).
            InstShaderType::Arc => false, // See is_late().
            InstShaderType::EnvGlow => false, // See is_late().
            InstShaderType::FogRing | InstShaderType::MoveBack | InstShaderType::MenuSmoke | InstShaderType::Fire | InstShaderType::Lightning | InstShaderType::SpectroAdd | InstShaderType::SpectroMax | InstShaderType::TexMeshAdd | InstShaderType::TexMeshMax | InstShaderType::TexMeshClip | InstShaderType::GlowMesh | InstShaderType::Rain | InstShaderType::Video => false, // See is_late().
            InstShaderType::Character => false,
            InstShaderType::CustomSaber => false,
            InstShaderType::CustomSaberBlend | InstShaderType::CustomSaberAdd => true, // After the opaque objects, no depth write.
        }
    }

    // Drawn after the opaque objects without sorting (additive, no depth write). Additive
    // blending is order independent, so these are instanced (one draw call per mesh) instead
    // of being sorted by distance one by one. The environment's laser tubes (Glow) and glow
    // meshes (Additive) are drawn here, before the sorted transparent objects (walls, HUD).
    pub fn is_late(&self) -> bool {
        matches!(self, InstShaderType::Particle | InstShaderType::MoveBack | InstShaderType::Bloom | InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot | InstShaderType::BurnMark | InstShaderType::Arc | InstShaderType::Glow | InstShaderType::Additive | InstShaderType::EnvGlow | InstShaderType::FogRing | InstShaderType::MenuSmoke | InstShaderType::Fire | InstShaderType::Lightning | InstShaderType::SpectroAdd | InstShaderType::SpectroMax | InstShaderType::TexMeshAdd | InstShaderType::TexMeshMax | InstShaderType::TexMeshClip | InstShaderType::GlowMesh | InstShaderType::Rain | InstShaderType::Video)
    }

    pub fn get_pipeline_config(&self) -> ShaderPipelineConfig {
        match self {
            InstShaderType::SimpleColor => ShaderPipelineConfig::default(),
            InstShaderType::PhongColor => ShaderPipelineConfig::default(),
            InstShaderType::Grid => ShaderPipelineConfig::default(),
            InstShaderType::Window => ShaderPipelineConfig {
                depth_write_enabled: true,
                blend_state: BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            },
            InstShaderType::Obstacle => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState::ALPHA_BLENDING,
            },
            InstShaderType::Glow | InstShaderType::Trail | InstShaderType::Additive | InstShaderType::Particle | InstShaderType::Bloom | InstShaderType::NoteGlowAdd | InstShaderType::SaberGlow | InstShaderType::ObstacleGlow | InstShaderType::Arc | InstShaderType::EnvGlow | InstShaderType::FogRing | InstShaderType::MenuSmoke | InstShaderType::Fire | InstShaderType::Lightning | InstShaderType::SpectroAdd | InstShaderType::GlowMesh | InstShaderType::Rain | InstShaderType::Video => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
            InstShaderType::TexMeshAdd => ShaderPipelineConfig {
                depth_write_enabled: true,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
            InstShaderType::TexMeshMax => ShaderPipelineConfig {
                depth_write_enabled: true,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Max,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
            InstShaderType::TexMeshClip => ShaderPipelineConfig {
                depth_write_enabled: true,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::OneMinusSrcAlpha,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
            InstShaderType::SpectroMax => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Max,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
            InstShaderType::Mirror => ShaderPipelineConfig {
                depth_write_enabled: true,
                blend_state: BlendState::ALPHA_BLENDING,
            },
            InstShaderType::EnvLit => ShaderPipelineConfig::default(),
            InstShaderType::Note => ShaderPipelineConfig::default(),
            InstShaderType::NoteArrow => ShaderPipelineConfig::default(),
            InstShaderType::NoteGlowDot => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            },
            InstShaderType::NoteDebris => ShaderPipelineConfig::default(),
            InstShaderType::BurnMark | InstShaderType::MoveBack => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            },
            InstShaderType::Saber => ShaderPipelineConfig::default(),
            InstShaderType::Character => ShaderPipelineConfig::default(),
            InstShaderType::CustomSaber => ShaderPipelineConfig::default(),
            InstShaderType::CustomSaberBlend => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            },
            InstShaderType::CustomSaberAdd => ShaderPipelineConfig {
                depth_write_enabled: false,
                blend_state: BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
        }
    }

    pub fn create_impl(&self) -> InstShaderImplType {
        match self { // TODO: Refactor match.
            InstShaderType::SimpleColor => InstShaderImplType::SimpleColor(InstSimpleColor::new()),
            InstShaderType::PhongColor => InstShaderImplType::PhongColor(InstPhongColor::new()),
            InstShaderType::Grid => InstShaderImplType::Texture(InstTexture::new()), // Dirt of the menu floor (1x1 average without).
            InstShaderType::Window => InstShaderImplType::Window(InstWindow::new()),
            InstShaderType::Obstacle => InstShaderImplType::Obstacle(InstObstacle::new()),
            InstShaderType::Glow => InstShaderImplType::Glow(InstGlow::new()),
            InstShaderType::Trail => InstShaderImplType::Trail(InstTrail::new()),
            InstShaderType::Mirror => InstShaderImplType::Mirror(InstMirror::new()),
            InstShaderType::Additive => InstShaderImplType::PhongColor(InstPhongColor::new()),
            InstShaderType::EnvLit => InstShaderImplType::EnvLit(InstEnvLit::new()),
            InstShaderType::Note => InstShaderImplType::Note(InstNote::new()),
            InstShaderType::Particle | InstShaderType::Bloom => InstShaderImplType::Particle(InstParticle::new()),
            InstShaderType::NoteArrow | InstShaderType::NoteGlowAdd | InstShaderType::NoteGlowDot => InstShaderImplType::NoteGlow(InstNoteGlow::new()),
            InstShaderType::NoteDebris => InstShaderImplType::NoteDebris(InstNoteDebris::new()),
            InstShaderType::BurnMark => InstShaderImplType::BurnMark(InstBurnMark::new()),
            InstShaderType::Saber => InstShaderImplType::PhongColor(InstPhongColor::new()), // No bind group.
            InstShaderType::SaberGlow | InstShaderType::ObstacleGlow => InstShaderImplType::Texture(InstTexture::new()),
            InstShaderType::Arc => InstShaderImplType::Texture(InstTexture::new()), // Noise texture.
            InstShaderType::EnvGlow => InstShaderImplType::Texture(InstTexture::new()), // Glow textures of the environment.
            InstShaderType::FogRing => InstShaderImplType::Texture(InstTexture::new()), // MenuFogRing texture.
            InstShaderType::MenuSmoke => InstShaderImplType::Texture(InstTexture::new()), // SmokeParticle texture.
            InstShaderType::MoveBack => InstShaderImplType::Texture(InstTexture::new()), // MoveBack texture.
            InstShaderType::Fire | InstShaderType::Lightning | InstShaderType::SpectroAdd | InstShaderType::SpectroMax => InstShaderImplType::Texture(InstTexture::new()), // See repo/envfx.rs.
            InstShaderType::TexMeshAdd | InstShaderType::TexMeshMax | InstShaderType::TexMeshClip | InstShaderType::GlowMesh | InstShaderType::Rain => InstShaderImplType::TextureArray(InstTextureArray::new()), // See repo/texmesh.rs.
            InstShaderType::Character => InstShaderImplType::Character(InstCharacter::new()), // See repo/character.rs.
            InstShaderType::Video => InstShaderImplType::Texture(InstTexture::new()), // See repo/video.rs.
            InstShaderType::CustomSaber | InstShaderType::CustomSaberBlend | InstShaderType::CustomSaberAdd => InstShaderImplType::Texture(InstTexture::new()), // Texture of the material.
        }
    }
}

pub struct ShaderPipelineConfig {
    depth_write_enabled: bool,
    blend_state: BlendState,
}

impl ShaderPipelineConfig {
    pub fn get_depth_write_enabled(&self) -> bool {
        self.depth_write_enabled
    }

    pub fn get_blend_state(&self) -> &BlendState {
        &self.blend_state
    }
}

impl Default for ShaderPipelineConfig {
    fn default() -> Self {
        Self {
            depth_write_enabled: true,
            blend_state: BlendState::REPLACE,
        }
    }
}

pub enum InstShaderImplType {
    SimpleColor(InstSimpleColor),
    PhongColor(InstPhongColor),
    Grid(InstGrid),
    Window(InstWindow),
    Obstacle(InstObstacle),
    Glow(InstGlow),
    Trail(InstTrail),
    Mirror(InstMirror),
    EnvLit(InstEnvLit),
    Note(InstNote),
    Particle(InstParticle),
    NoteGlow(InstNoteGlow),
    NoteDebris(InstNoteDebris),
    BurnMark(InstBurnMark),
    Texture(InstTexture),
    TextureArray(InstTextureArray),
    Character(InstCharacter),
}

impl InstShaderImplType {
    pub fn create_bind_group_layout(&self, output_device: OutputDeviceRc) -> Option<BindGroupLayout> {
        let layouts = self.get_bind_layouts();

        if !layouts.is_empty() {
            let entries = Box::from_iter(layouts.iter().enumerate().map(|(i, (t, count))| {
                assert!(*count > 0);

                BindGroupLayoutEntry {
                    binding: i.try_into().unwrap(), // See vertex/fragment shader->@binding().
                    visibility: match t {
                        // The environment surfaces are read by the vertex shader too (spectrograms).
                        BindLayoutType::StorageBuffer => ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                        _ => ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    },
                    ty: match t {
                        BindLayoutType::Sampler | BindLayoutType::SingleSampler => BindingType::Sampler(SamplerBindingType::Filtering),
                        BindLayoutType::Texture => BindingType::Texture {
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        BindLayoutType::SingleTexture2D => BindingType::Texture {
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        BindLayoutType::SingleTextureCube => BindingType::Texture {
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: TextureViewDimension::Cube,
                            multisampled: false,
                        },
                        BindLayoutType::SingleTexture2DArray => BindingType::Texture {
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        BindLayoutType::SingleTexture3D => BindingType::Texture {
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: TextureViewDimension::D3,
                            multisampled: false,
                        },
                        BindLayoutType::StorageBuffer => BindingType::Buffer {
                            ty: BufferBindingType::Storage {
                                read_only: true,
                            },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                    },
                    count: match t {
                        BindLayoutType::Sampler | BindLayoutType::Texture => NonZeroU32::new(*count),
                        BindLayoutType::SingleSampler | BindLayoutType::SingleTexture2D | BindLayoutType::SingleTextureCube | BindLayoutType::SingleTexture2DArray | BindLayoutType::SingleTexture3D | BindLayoutType::StorageBuffer => None,
                    },
                }
            }));

            Some(output_device.create_bind_group_layout(&OutputBindGroupLayoutDesc {
                entries: &entries
            }))
        } else {
            None
        }
    }

    // Instance shaders with the same key use the same resources, so they can share one bind
    // group (performance: fewer bind group changes while drawing).
    pub fn get_bind_group_key(&self) -> Option<usize> {
        match self {
            InstShaderImplType::EnvLit(inst_sh_impl) => inst_sh_impl.source_opt.as_ref().map(|source| Rc::as_ptr(source) as *const () as usize),
            _ => None,
        }
    }

    pub fn create_bind_group(&self, output_device: OutputDeviceRc, bg_layout: &BindGroupLayout) -> BindGroup {
        // Since BindGroupEntry->BindingResource contains references, we need to create
        // bind group here.

        match self { // TODO: Refactor match.
            InstShaderImplType::SimpleColor(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::PhongColor(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Grid(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Window(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Obstacle(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Glow(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Trail(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Mirror(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::EnvLit(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Note(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Particle(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::NoteGlow(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::NoteDebris(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::BurnMark(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Texture(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
            InstShaderImplType::TextureArray(inst_sh_impl) => inst_sh_impl.0.create_bind_group(output_device, bg_layout),
            InstShaderImplType::Character(inst_sh_impl) => inst_sh_impl.create_bind_group(output_device, bg_layout),
        }
    }

    fn get_bind_layouts(&self) -> BindLayouts {
        match self { // TODO: Refactor match.
            InstShaderImplType::SimpleColor(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::PhongColor(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Grid(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Window(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Obstacle(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Glow(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Trail(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Mirror(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::EnvLit(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Note(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Particle(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::NoteGlow(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::NoteDebris(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::BurnMark(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Texture(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::TextureArray(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
            InstShaderImplType::Character(inst_sh_impl) => inst_sh_impl.get_bind_layouts(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param() -> EnvLitParam {
        let mut param = EnvLitParam::zeroed();
        param.param[3] = (ENVLIT_DIFFUSE | ENVLIT_SPECULAR | ENVLIT_FOG | ENVLIT_HEIGHT_FOG) as f32;
        for layer in [&mut param.dirt, &mut param.distortion, &mut param.mask, &mut param.mask2, &mut param.gradient, &mut param.disp_mask, &mut param.detail, &mut param.mpm] {
            layer[0] = -1.0;
        }
        param
    }

    #[test]
    fn variant_of_plain_surface() {
        assert_eq!(param().get_variant(), 0x8000_000f);
    }

    // Rare features only cost something on the surfaces which use them.
    #[test]
    fn variant_bits_of_rare_features() {
        const UV1: u32 = 1 << 23;
        const DISPLACEMENT: u32 = 1 << 25;

        let mut emission = param();
        emission.emission[0] = ENVLIT_EMISSION_TEXTURE as f32;
        assert_eq!(emission.get_variant(), 0x8000_010f);

        emission.distortion2[2] = ENVLIT_EMISSION_MASK_ADD as f32;
        assert_eq!(emission.get_variant() & UV1, 0);
        for flag in [ENVLIT_EMISSION_UV1, ENVLIT_EMISSION_MASK_UV1, ENVLIT_EMISSION_MASK2_UV1] {
            emission.distortion2[2] = (ENVLIT_EMISSION_MASK_ADD | flag) as f32;
            assert_eq!(emission.get_variant() & UV1, UV1);
        }

        let mut dirt = param();
        dirt.dirt[0] = 0.0;
        assert_eq!(dirt.get_variant() & UV1, 0);
        dirt.dirt[2] = 1.0;
        assert_eq!(dirt.get_variant() & UV1, UV1);

        let mut spectro = param();
        spectro.spectro2[0] = 1.0;
        assert_eq!(spectro.get_variant() & (DISPLACEMENT | 1 << 16), 1 << 16);
        for mode in [1.0, 2.0] {
            spectro.spectro2[3] = mode;
            assert_eq!(spectro.get_variant() & DISPLACEMENT, DISPLACEMENT);
        }
    }

    // The progress of the dissolve only needs the vertex shader (no FX path in the fragment shader).
    #[test]
    fn variant_of_dissolving_metal() {
        let mut mpm = param();
        mpm.mpm[0] = 0.0;
        assert_eq!(mpm.get_variant(), 0x8400_000f);
        mpm.dissolve2[2] = 2.0;
        assert_eq!(mpm.get_variant(), 0x8c00_000f);
        assert!(envlit_fx_vertex_only(ENVLIT_FX_DISSOLVE_PROGRESS));
        assert!(!envlit_variant_reads_fx(mpm.get_variant()));
    }

    #[test]
    fn variant_reads_fx_only_with_emission() {
        assert!(!envlit_variant_reads_fx(param().get_variant()));
        for (mode, reads) in [(ENVLIT_EMISSION_TEXTURE, true), (ENVLIT_EMISSION_VERTEX, false), (ENVLIT_EMISSION_NOISE, true)] {
            let mut emission = param();
            emission.emission[0] = mode as f32;
            assert_eq!(envlit_variant_reads_fx(emission.get_variant()), reads);
        }
    }
}
