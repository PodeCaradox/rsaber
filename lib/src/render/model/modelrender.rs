use std::any::TypeId;
use std::cell::RefCell;
use std::collections::HashSet;
use std::iter;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use cgmath::{InnerSpace, Matrix4, SquareMatrix, Vector3, Vector4};
use hashbrown::HashMap;
use wgpu::{BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer, BufferBinding, BufferBindingType, BufferDescriptor, BufferSize, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder, CompareFunction, DepthStencilState, Face, FilterMode, FrontFace, IndexFormat, LoadOp, MultisampleState, Operations, PrimitiveState, QueueWriteBufferView, RenderPass, RenderPassColorAttachment, RenderPassDepthStencilAttachment, RenderPassDescriptor, RenderPipeline, SamplerBindingType, ShaderStages, StoreOp, TextureFormat, TextureSampleType, TextureView, TextureViewDimension};

use crate::asset::AssetManagerRc;
use crate::macros::render_node;
use crate::output::{Frame, OutputBindGroupLayoutDesc, OutputDeviceRc, OutputFragmentState, OutputPipelineLayoutDesc, OutputRenderPipelineDesc, OutputSamplerDesc, OutputShaderModuleDesc, OutputVertexState, ViewMat};
use crate::render::fade;
use crate::render::fog::{BAKE_IDS, DIR_LIGHTS, FogSharedRc};
use crate::render::{RenderNodeBuildWithParam, RenderNodeExec};
use crate::render::model::{envlit_variant_source, InstArcBuf, InstBurnMarkBuf, InstCustomSaberBuf, InstEnvGlowBuf, InstEnvLitBuf, InstEnvFxBuf, InstTexMeshBuf, InstFogRingBuf, InstFakeGlowBuf, InstGlowBuf, InstGridBuf, InstMirrorBuf, InstNoteBuf, InstNoteDebrisBuf, InstNoteGlowBuf, InstObstacleBuf, InstParticleBuf, InstPhongColorBuf, InstSaberBuf, InstShaderImplType, InstShaderSize, InstShaderType, InstSimpleColorBuf, InstTrailBuf, InstWindowBuf, Mesh};
use crate::ui::UIManagerRc;
use crate::util::{SCENE_CATEGORIES, StatsRc};

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Uni {
    light_pos: [f32; 3],
    time: f32, // Time of the song [s] (see FogFrame)
    cam_pos: [f32; 3],
    _unused2: f32,
    fog_param: [f32; 4], // Bloom fog: attenuation, offset, height fog start, height fog height
    fog_flags: [f32; 4], // x: 1 = bloom fog enabled
    fog_view_m: [[f32; 4]; 4], // World -> fog texture clip space
    dir_light_dir: [[f32; 4]; DIR_LIGHTS], // xyz: towards the light, w: radius
    dir_light_pos: [[f32; 4]; DIR_LIGHTS],
    dir_light_color: [[f32; 4]; DIR_LIGHTS],
    bake_lightmap: [[f32; 4]; BAKE_IDS], // Baked lighting, see FogFrame.
    bake_probe: [[f32; 4]; BAKE_IDS],
    probe: [[f32; 4]; 3],
    sdf_points: [[f32; 4]; 3], // See FogFrame.
    spectrogram: [[f32; 4]; 16], // See FogFrame.
    // Rest is filled by Frame->get_view_m() and the inverse view matrices. // TODO: Or have an additional, output-specific buffer?
}

// TODO: make it model-specific, like vertex/inst shader?
const UNI_TMPL: &str = "
struct Uni {
    light_pos: vec3<f32>,
    time: f32,
    cam_pos: vec3<f32>,
    _unused2: f32,
    fog_param: vec4<f32>,
    fog_flags: vec4<f32>,
    fog_view_m: mat4x4<f32>,
    dir_light_dir: array<vec4<f32>, 5>,
    dir_light_pos: array<vec4<f32>, 5>,
    dir_light_color: array<vec4<f32>, 5>,
    bake_lightmap: array<vec4<f32>, 6>,
    bake_probe: array<vec4<f32>, 6>,
    probe: array<vec4<f32>, 3>,
    sdf_points: array<vec4<f32>, 3>,
    spectrogram: array<vec4<f32>, 16>,
    view_m: array<mat4x4<f32>, #VIEW_LEN#>,
    inv_view_m: array<mat4x4<f32>, #VIEW_LEN#>,
}

@group(0) @binding(0) var<uniform> uni: Uni;
@group(0) @binding(1) var fog_tex: texture_2d<f32>;
@group(0) @binding(2) var fog_smp: sampler;

// Bloom fog (like Beat Saber): the color of the fog is the blurred light of the environment.

fn fog_uv(fog_clip: vec4<f32>) -> vec2<f32> {
    let ndc = fog_clip.xy / max(fog_clip.w, 0.0001);
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

fn fog_color(fog_clip: vec4<f32>) -> vec3<f32> {
    return textureSample(fog_tex, fog_smp, fog_uv(fog_clip)).rgb;
}

// Position of the camera (eye) of a view: the eye is mapped to (0, 0, c, 0) by the projection.
fn view_cam_pos(view: u32) -> vec3<f32> {
    let h = uni.inv_view_m[view] * vec4<f32>(0.0, 0.0, 1.0, 0.0);
    return h.xyz / h.w;
}

// Amount of fog (0 = none, 1 = only fog). fog: start offset, scale, height scale, height offset.
fn fog_amount(world_pos: vec3<f32>, fog: vec4<f32>, height_fog: bool) -> f32 {
    let d = world_pos - uni.cam_pos;
    let dist2 = dot(d, d);
    let t = 1.0 / (1.0 + uni.fog_param.x * max(max(dist2 - fog.x, 0.0) * fog.y - uni.fog_param.y, 0.0));

    var h = 1.0;
    if height_fog {
        let y = world_pos.z * fog.z + fog.w;
        let x = clamp((y - (uni.fog_param.z + uni.fog_param.w)) / max(uni.fog_param.w, 0.0001), 0.0, 1.0);
        h = x * x * (3.0 - 2.0 * x);
    }

    return (1.0 - h * t) * uni.fog_flags.x;
}
";

pub trait ModelFactory {
    type Model: Model + 'static;

    fn get_id() -> TypeId {
        TypeId::of::<Self::Model>()
    }

    fn get_mesh(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh;

    // Like get_mesh(), but the factory can provide data for the mesh (e.g. environment
    // meshes loaded at runtime). The mesh is created once per model type and registry.
    fn get_mesh_dyn(&self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        Self::get_mesh(asset_mgr, output_device)
    }
    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], ui_manager: UIManagerRc) -> Self::Model;
}

pub trait Model {
    fn get_pos(&self, _inst_index: u16) -> Vector3<f32> {
        panic!("Method is not implemented");
    }

    // Position for drawing opaque objects front to back (performance: hidden pixels are
    // rejected by the depth test before they are shaded), None if not sorted.
    fn get_sort_pos(&self, _inst_index: u16) -> Option<Vector3<f32>> {
        None
    }

    // Shader variant of the instance (see EnvLitParam::get_variant()), None: generic shader.
    fn get_variant(&self, _inst_index: u16) -> Option<u32> {
        None
    }

    // Bounding sphere in world space (center, radius) for the view frustum culling, None: the
    // instance is always drawn.
    fn get_bounds(&self, _inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        None
    }

    // The object is reflected by the floor mirror (Beat Saber: MirroredBeatmapObjectManager), only
    // asked for the note shader.
    fn in_floor_mirror(&self) -> bool {
        false
    }

    // The instance doesn't change the frame (e.g. a sprite whose light is off), it is skipped. Only
    // asked for sorted objects (InstShaderType::is_sorted()).
    fn draws_nothing(&self, _inst_index: u16) -> bool {
        false
    }

    fn fill_simple_color(&self, _inst_index: u16) -> InstSimpleColorBuf {
        panic!("Method is not implemented");
    }

    fn fill_phong_color(&self, _inst_index: u16) -> InstPhongColorBuf {
        panic!("Method is not implemented");
    }

    fn fill_grid(&self, _inst_index: u16) -> InstGridBuf {
        panic!("Method is not implemented");
    }

    fn fill_window(&self, _inst_index: u16) -> InstWindowBuf {
        panic!("Method is not implemented");
    }

    fn fill_obstacle(&self, _inst_index: u16) -> InstObstacleBuf {
        panic!("Method is not implemented");
    }

    fn fill_glow(&self, _inst_index: u16) -> InstGlowBuf {
        panic!("Method is not implemented");
    }

    fn fill_trail(&self, _inst_index: u16) -> InstTrailBuf {
        panic!("Method is not implemented");
    }

    fn fill_mirror(&self, _inst_index: u16) -> InstMirrorBuf {
        panic!("Method is not implemented");
    }

    fn fill_env_lit(&self, _inst_index: u16) -> InstEnvLitBuf {
        panic!("Method is not implemented");
    }

    fn fill_note(&self, _inst_index: u16) -> InstNoteBuf {
        panic!("Method is not implemented");
    }

    fn fill_particle(&self, _inst_index: u16) -> InstParticleBuf {
        panic!("Method is not implemented");
    }

    fn fill_note_glow(&self, _inst_index: u16) -> InstNoteGlowBuf {
        panic!("Method is not implemented");
    }

    fn fill_note_debris(&self, _inst_index: u16) -> InstNoteDebrisBuf {
        panic!("Method is not implemented");
    }

    fn fill_burn_mark(&self, _inst_index: u16) -> InstBurnMarkBuf {
        panic!("Method is not implemented");
    }

    fn fill_saber(&self, _inst_index: u16) -> InstSaberBuf {
        panic!("Method is not implemented");
    }

    fn fill_fake_glow(&self, _inst_index: u16) -> InstFakeGlowBuf {
        panic!("Method is not implemented");
    }

    fn fill_arc(&self, _inst_index: u16) -> InstArcBuf {
        panic!("Method is not implemented");
    }

    fn fill_env_glow(&self, _inst_index: u16) -> InstEnvGlowBuf {
        panic!("Method is not implemented");
    }

    fn fill_fog_ring(&self, _inst_index: u16) -> InstFogRingBuf {
        panic!("Method is not implemented");
    }

    fn fill_tex_mesh(&self, _inst_index: u16) -> InstTexMeshBuf {
        panic!("Method is not implemented");
    }

    fn fill_env_fx(&self, _inst_index: u16) -> InstEnvFxBuf {
        panic!("Method is not implemented");
    }

    fn fill_custom_saber(&self, _inst_index: u16) -> InstCustomSaberBuf {
        panic!("Method is not implemented");
    }
}

type ModelInfos = HashMap<TypeId, ModelInfo>;
type Visibles = Rc<RefCell<Box<[HashSet<u32>]>>>; // Box[inst_index]->HashSet[model_index]

// Floor mirror which shows the notes and bombs (Beat Saber: FakeMirrorSettings and the areas of the
// SetDepthOnly meshes, mirror setting "low"), constant for a scene, so it is compiled into the
// shader (pn_notemirror.wgsl).
#[derive(Clone, Debug, PartialEq)]
pub struct FloorMirror {
    pub transparency: f32,
    pub height: f32, // [m]
    pub rects: Vec<[f32; 4]>, // x0, y0, x1, y1
    pub distortion: [f32; 3], // Noise scale, strength (0: none), scale of the distance
    pub distortion_dir: [f32; 3],
}

impl FloorMirror {
    pub fn to_wgsl(&self) -> String {
        let list = |values: &[f32]| values.iter().map(|value| format!("{value:?}")).collect::<Vec<_>>().join(", ");
        let rects = self.rects.iter().map(|rect| format!("vec4<f32>({})", list(rect))).collect::<Vec<_>>().join(", ");

        format!(
            "const MIRROR_TRANSPARENCY: f32 = {:?};\nconst MIRROR_HEIGHT: f32 = {:?};\nconst MIRROR_RECT_COUNT: i32 = {len};\nvar<private> MIRROR_RECTS: array<vec4<f32>, {len}> = array<vec4<f32>, {len}>({rects});\nconst MIRROR_DISTORTION: vec3<f32> = vec3<f32>({});\nconst MIRROR_DISTORTION_DIR: vec3<f32> = vec3<f32>({});",
            self.transparency, self.height, list(&self.distortion), list(&self.distortion_dir), len = self.rects.len(),
        )
    }
}

pub struct ModelRegistry {
    asset_mgr: AssetManagerRc,
    output_device: OutputDeviceRc,
    ui_manager: UIManagerRc,
    model_infos: ModelInfos,
    fog_opt: Option<FogSharedRc>,
    clear_color: [f64; 3], // Linear background color (without fog).
    floor_mirror_opt: Option<FloorMirror>,
}

struct ModelInfo {
    mesh: Mesh,
    inst_sh_impls: Box<[InstShaderImplType]>,
    models: Vec<Rc<dyn Model>>, // [model_index]
    visibles: Visibles,
}

impl ModelRegistry {
    // TODO: Implement cache, since ModelRegistry/Obj is going to reload/compile assets on instantiation.
    pub fn new(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, ui_manager: UIManagerRc) -> Self {
        Self {
            asset_mgr,
            output_device,
            ui_manager,
            model_infos: HashMap::new(),
            fog_opt: None,
            clear_color: [0.0; 3],
            floor_mirror_opt: None,
        }
    }

    // Notes and bombs are reflected by the floor.
    pub fn set_floor_mirror(&mut self, floor_mirror: FloorMirror) {
        self.floor_mirror_opt = (!floor_mirror.rects.is_empty()).then_some(floor_mirror);
    }

    // Background color (linear), if there is no fog (e.g. the menu like in Beat Saber).
    pub fn set_clear_color(&mut self, color: [f64; 3]) {
        self.clear_color = color;
    }

    // Bloom fog: the models are fogged and the fog is the background.
    pub fn set_fog(&mut self, fog: FogSharedRc) {
        self.fog_opt = Some(fog);
    }

    pub fn create<F: ModelFactory>(&mut self, factory: F) -> Rc<F::Model> {
        // Models are grouped, so we can do instanced rendering,
        // see ModelRenderer->render().

        let model_info = self.model_infos.entry(F::get_id()).or_insert_with(|| {
            let mesh = factory.get_mesh_dyn(Arc::clone(&self.asset_mgr), Rc::clone(&self.output_device));
            let submeshes = mesh.get_submeshes();

            let inst_sh_impls = submeshes.iter().map(|submesh| submesh.get_inst_sh_type().create_impl()).collect();
            let visibles = Rc::new(RefCell::new(iter::repeat_with(HashSet::new).take(submeshes.len()).collect()));

            ModelInfo {
                mesh,
                inst_sh_impls,
                models: Vec::new(),
                visibles,
            }
        });

        let model_index = model_info.models.len().try_into().unwrap();
        let handle = ModelHandle::new(Rc::clone(&model_info.visibles), model_index);
        let model = Rc::new(factory.create(handle, Rc::clone(&self.output_device), &mut model_info.inst_sh_impls, Rc::clone(&self.ui_manager)));

        model_info.models.push(Rc::clone(&model) as Rc<dyn Model>);

        model
    }
}

pub struct ModelHandle {
    visibles: Visibles,
    model_index: u32,
}

impl ModelHandle {
    fn new(visibles: Visibles, model_index: u32) -> Self {
        Self {
            visibles,
            model_index,
        }
    }

    pub fn set_visible(&self, inst_index: u16, visible: bool) {
        let model_indexes = &mut self.visibles.borrow_mut()[inst_index as usize]; // Use HashSet to make visibility changes fast.

        if visible {
            model_indexes.insert(self.model_index);
        } else {
            model_indexes.remove(&self.model_index);
        }
    }

    pub fn get_visible(&self, inst_index: u16) -> bool {
        let model_indexes = &self.visibles.borrow()[inst_index as usize];

        model_indexes.contains(&self.model_index)
    }
}

#[render_node(struct=ModelRendererInOut,field=in_out,out(out_color))]
pub struct ModelRenderer {
    output_device: OutputDeviceRc,
    stats: StatsRc,
    uni_size: u64,
    uni_bg: BindGroup,
    fog_opt: Option<FogSharedRc>,
    background_opt: Option<RenderPipeline>, // Fog as background
    fade_pipeline: RenderPipeline, // Fade of the scene transitions (see render/fade.rs).
    clear_color: [f64; 3],
    split_scene: bool, // Each step of drawing is a measured render pass (setting "Szene aufgeteilt messen").
    render_infos: Box<[RenderInfo]>,
    buf: Buffer,
    inner: RefCell<Inner>,
}

// Shader variants per submesh (index in a u8, 0 is the generic pipeline).
const MAX_VARIANTS: usize = u8::MAX as usize - 1;

struct RenderInfo {
    mesh: Mesh,
    models: Box<[Rc<dyn Model>]>, // [model_index]
    model_variants: Box<[u8]>, // [model_index], see InstShaderInfo->variants
    visibles: Visibles,
    inst_sh_infos: Box<[InstShaderInfo]>, // [inst_index]
}

struct InstShaderInfo {
    inst_size: u64,
    pipeline_opt: Option<RenderPipeline>, // Generic pipeline, None: every instance has a variant
    variants: Box<[(u32, RenderPipeline)]>, // Shader variants (see EnvLitParam::get_variant())
    mirror_pipeline_opt: Option<RenderPipeline>, // Reflection in the floor mirror
    bg_opt: Option<BindGroup>,
}

struct Inner {
    offsets: Box<[Box<[u64]>]>, // [render_info_index][inst_index]
    sort_infos: Box<[SortInfo]>,
    env_draws: Vec<EnvDraw>, // Reused every frame (no allocation).
    env_groups: Vec<(usize, usize, f32)>, // Range in env_draws, distance of the nearest
    mirror_draws: Vec<MirrorDraw>, // Reused every frame.
    cull_buf: Vec<u32>, // Model indexes of the instances in the view (reused every frame).
    render_buf_opt: Option<RenderBuf>,
}

// Instances drawn a second time as reflection in the floor mirror (the data is already in the buffer).
struct MirrorDraw {
    render_info_index: u16,
    inst_index: u16,
    offset: u64,
    len: u32,
}

struct RenderBuf {
    multisample_view_opt: Option<TextureView>,
    depth_view: TextureView,
}

impl ModelRenderer {
    fn new(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, model_infos: ModelInfos, fog_opt: Option<FogSharedRc>, floor_mirror_opt: Option<FloorMirror>, in_out: ModelRendererInOut) -> Self {
        let output_info = output_device.get_output_info();
        let mut buf_size = 0;

        // Setup uniform buffer: Uni, view matrices, inverse view matrices.

        let uni_size = (mem::size_of::<Uni>() + 2 * mem::size_of::<ViewMat>() * output_info.get_view_len() as usize).try_into().unwrap();
        buf_size += uni_size;

        let uni_bg_layout = output_device.create_bind_group_layout(&OutputBindGroupLayoutDesc {
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1, // Fog texture
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float {
                            filterable: true,
                        },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 2, // Fog sampler
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ]
        });

        // Determine placeholders.

        let common_asset_file = asset_mgr.open_or_err("/shader/common.wgsl"); // TODO: cache?
        let common_source = common_asset_file.read_str_or_err();

        let view_len = output_info.get_view_len();
        let uni = UNI_TMPL.replace("#VIEW_LEN#", &format!("{view_len}"));

        let (view_index_def, view_index_val) = if output_info.get_view_len() == 1 {
            ("", "0")
        } else {
            ("@builtin(view_index) view_index: u32,", "in.view_index")
        };

        let generic_variant = envlit_variant_source(0);

        let shader_placeholders = [
            ("#COMMON#", common_source.as_str()),
            ("#UNI#", uni.as_str()),
            ("#VIEW_INDEX_DEF#", view_index_def),
            ("#VIEW_INDEX_VAL#", view_index_val),
            ("#ENVLIT_VARIANT#", generic_variant.as_str()),
        ];

        // Setup pipelines.

        let mut sort_infos_len = 0;

        let mut shared_bgs: HashMap<usize, BindGroup> = HashMap::new();

        let render_infos: Box<[RenderInfo]> = model_infos.into_values().map(|model_info| {
            let mesh = model_info.mesh;
            let vertex_sh_type = mesh.get_vertex_sh_type();

            let models = model_info.models.into_boxed_slice();
            let models_len = models.len() as u64;

            // The generic shader of the environment surfaces is large, it is only compiled if an
            // instance has no variant (loading time).
            let submesh_len = mesh.get_submeshes().len() as u16;
            let needs_generic = models.iter().any(|model| (0..submesh_len).all(|inst_index| model.get_variant(inst_index).is_none()));

            let inst_sh_infos: Box<[InstShaderInfo]> = mesh.get_submeshes().iter().zip(model_info.inst_sh_impls.iter()).enumerate().map(|(inst_index, (submesh, inst_sh_impl))| {
                let inst_sh_type = submesh.get_inst_sh_type();
                let inst_sh_layout = inst_sh_type.get_layout();
                let inst_size = inst_sh_layout.array_stride;

                buf_size += inst_size * models_len;

                if inst_sh_type.is_sorted() {
                    sort_infos_len += models_len;
                }

                // Create bind groups.
                // TODO: Use fix number for inst_sh_impl->resources->count?, so we don't have to create different pipeline layouts because of different counts.
                // TODO: Once wgpu has bindless descriptors, then we can simplify this logic.

                let mut bg_layouts = Vec::new();
                bg_layouts.push(Some(&uni_bg_layout));

                let bg_layout_opt = inst_sh_impl.create_bind_group_layout(Rc::clone(&output_device));
                let mut bg_opt = None;
                if let Some(bg_layout) = &bg_layout_opt {
                    bg_layouts.push(Some(bg_layout));

                    // Shared bind group, if the resources are the same (e.g. all environment surfaces).
                    bg_opt = Some(match inst_sh_impl.get_bind_group_key() {
                        Some(key) => shared_bgs.entry(key).or_insert_with(|| inst_sh_impl.create_bind_group(Rc::clone(&output_device), bg_layout)).clone(),
                        None => inst_sh_impl.create_bind_group(Rc::clone(&output_device), bg_layout),
                    });
                }

                let pipeline_layout = output_device.create_pipeline_layout(&OutputPipelineLayoutDesc {
                    bind_group_layouts: &bg_layouts, // See vertex/fragment shader->@group().
                    immediate_size: 0,
                });

                // Create shader and pipeline. We are using Reverse-Z to improve depth buffer
                // precision, see
                // - https://developer.nvidia.com/content/depth-precision-visualized
                // - https://iolite-engine.com/blog_posts/reverse_z_cheatsheet

                let shader_name = format!("/shader/{}_{}.wgsl", vertex_sh_type.get_name(), inst_sh_type.get_name());
                let shader_pipeline_config = inst_sh_type.get_pipeline_config();

                let create_pipeline = |variant: u32| {
                    let variant_source = envlit_variant_source(variant);
                    let placeholders = shader_placeholders.map(|(key, value)| if key == "#ENVLIT_VARIANT#" { (key, variant_source.as_str()) } else { (key, value) });

                    let shader_module = output_device.create_shader_module(Arc::clone(&asset_mgr), &OutputShaderModuleDesc {
                        name: &shader_name,
                        placeholders: &placeholders,
                    });

                    output_device.create_render_pipeline(&OutputRenderPipelineDesc {
                        layout: Some(&pipeline_layout),
                        vertex: OutputVertexState {
                            buffers: &[
                                Some(vertex_sh_type.get_layout()),
                                Some(inst_sh_type.get_layout()),
                            ],
                        },
                        primitive: *submesh.get_primitive_state(),
                        depth_stencil: Some(DepthStencilState {
                            format: output_info.get_depth_format(),
                            depth_write_enabled: Some(shader_pipeline_config.get_depth_write_enabled()),
                            depth_compare: Some(CompareFunction::Greater),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: MultisampleState {
                            count: output_info.get_sample_count(),
                            mask: !0,
                            alpha_to_coverage_enabled: false,
                        },
                        fragment: Some(OutputFragmentState {
                            targets: &[Some(ColorTargetState { // See fragment shader->@location().
                                format: output_info.get_color_format(),
                                blend: Some(*shader_pipeline_config.get_blend_state()),
                                write_mask: ColorWrites::ALL,
                            })],
                        }),
                        multiview_mask: output_info.get_view_mask(),
                        shader_module,
                    })
                };

                // Generic pipeline and the shader variants of the instances (environment
                // surfaces, like the keywords of Beat Saber's materials), see
                // EnvLitParam::get_variant(). Pipelines and shaders are cached by OutputDevice,
                // so the surfaces of all meshes with the same variant share one pipeline.

                let mut variant_keys: Vec<u32> = models.iter().filter_map(|model| model.get_variant(inst_index as u16)).collect();
                variant_keys.sort_unstable();
                variant_keys.dedup();
                variant_keys.truncate(MAX_VARIANTS);

                let variants: Box<[(u32, RenderPipeline)]> = variant_keys.into_iter().map(|variant| (variant, create_pipeline(variant))).collect();

                let pipeline_opt = (needs_generic || variants.len() >= MAX_VARIANTS).then(|| create_pipeline(0));

                // Reflection of the notes in the floor mirror: mirrored triangles, added to the
                // frame.
                let mirrored = matches!(inst_sh_type, InstShaderType::Note) && models.iter().any(|model| model.in_floor_mirror());
                let mirror_pipeline_opt = floor_mirror_opt.as_ref().filter(|_| mirrored).map(|floor_mirror| {
                    let floor_mirror_source = floor_mirror.to_wgsl();
                    let mut placeholders = Vec::from(shader_placeholders);
                    placeholders.push(("#FLOOR_MIRROR#", floor_mirror_source.as_str()));

                    let shader_module = output_device.create_shader_module(Arc::clone(&asset_mgr), &OutputShaderModuleDesc {
                        name: "/shader/pn_notemirror.wgsl",
                        placeholders: &placeholders,
                    });

                    output_device.create_render_pipeline(&OutputRenderPipelineDesc {
                        layout: Some(&pipeline_layout),
                        vertex: OutputVertexState {
                            buffers: &[
                                Some(vertex_sh_type.get_layout()),
                                Some(inst_sh_type.get_layout()),
                            ],
                        },
                        primitive: PrimitiveState {
                            front_face: match submesh.get_primitive_state().front_face {
                                FrontFace::Ccw => FrontFace::Cw,
                                FrontFace::Cw => FrontFace::Ccw,
                            },
                            cull_mode: Some(Face::Back),
                            ..*submesh.get_primitive_state()
                        },
                        depth_stencil: Some(DepthStencilState {
                            format: output_info.get_depth_format(),
                            depth_write_enabled: Some(false),
                            depth_compare: Some(CompareFunction::Greater),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: MultisampleState {
                            count: output_info.get_sample_count(),
                            mask: !0,
                            alpha_to_coverage_enabled: false,
                        },
                        fragment: Some(OutputFragmentState {
                            targets: &[Some(ColorTargetState {
                                format: output_info.get_color_format(),
                                blend: Some(*InstShaderType::Additive.get_pipeline_config().get_blend_state()),
                                write_mask: ColorWrites::ALL,
                            })],
                        }),
                        multiview_mask: output_info.get_view_mask(),
                        shader_module,
                    })
                });

                InstShaderInfo {
                    inst_size,
                    pipeline_opt,
                    variants,
                    mirror_pipeline_opt,
                    bg_opt,
                }
            }).collect();

            // Shader variant of each model (index into the variants of its submesh plus 1, 0:
            // generic pipeline).

            let model_variants = Box::from_iter(models.iter().map(|model| {
                inst_sh_infos.iter().enumerate().find_map(|(inst_index, inst_sh_info)| {
                    let variant = model.get_variant(inst_index as u16)?;
                    inst_sh_info.variants.iter().position(|(key, _)| *key == variant).map(|index| index as u8 + 1)
                }).unwrap_or(0)
            }));

            RenderInfo {
                mesh,
                models,
                model_variants,
                visibles: model_info.visibles,
                inst_sh_infos,
            }
        }).collect();

        // Allocate buffer. A single buffer is used for both uniform and instance data.

        let buf = output_device.create_buffer(&BufferDescriptor {
            label: None,
            size: buf_size,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM | BufferUsages::VERTEX,
            mapped_at_creation: false,
        });

        // Setup uniform bind group. Without fog, a black texture is bound.

        let fog_view = fog_opt.as_ref().and_then(|fog| fog.get_view()).unwrap_or_else(|| {
            output_device.create_texture(1, 1, 1, 1, TextureFormat::Rgba16Float).create_view(&Default::default())
        });

        let fog_sampler = output_device.create_sampler(&OutputSamplerDesc {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });

        let uni_bg = output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &uni_bg_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0, // See vertex/fragment shader->@binding().
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &buf,
                        offset: 0,
                        size: BufferSize::new(uni_size),
                    }),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&fog_view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&fog_sampler),
                },
            ]
        });

        // Fog as background (Beat Saber: BloomSkyboxQuad), drawn after the opaque models.

        let background_opt = fog_opt.as_ref().map(|_| {
            let pipeline_layout = output_device.create_pipeline_layout(&OutputPipelineLayoutDesc {
                bind_group_layouts: &[Some(&uni_bg_layout)],
                immediate_size: 0,
            });

            let shader_module = output_device.create_shader_module(Arc::clone(&asset_mgr), &OutputShaderModuleDesc {
                name: "/shader/bg_fog.wgsl",
                placeholders: &shader_placeholders,
            });

            output_device.create_render_pipeline(&OutputRenderPipelineDesc {
                layout: Some(&pipeline_layout),
                vertex: OutputVertexState {
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(DepthStencilState {
                    format: output_info.get_depth_format(),
                    depth_write_enabled: Some(false),
                    // Drawn after the opaque objects, only where nothing was drawn (Reverse-Z: the
                    // background is on the far plane, depth 0, like the cleared depth buffer).
                    depth_compare: Some(CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: MultisampleState {
                    count: output_info.get_sample_count(),
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(OutputFragmentState {
                    targets: &[Some(ColorTargetState {
                        format: output_info.get_color_format(),
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                multiview_mask: output_info.get_view_mask(),
                shader_module,
            })
        });

        // Fade of the scene transitions: black over everything, only drawn during a fade.

        let fade_pipeline = {
            let pipeline_layout = output_device.create_pipeline_layout(&OutputPipelineLayoutDesc {
                bind_group_layouts: &[],
                immediate_size: 0,
            });

            let shader_module = output_device.create_shader_module(Arc::clone(&asset_mgr), &OutputShaderModuleDesc {
                name: "/shader/fade.wgsl",
                placeholders: &shader_placeholders,
            });

            output_device.create_render_pipeline(&OutputRenderPipelineDesc {
                layout: Some(&pipeline_layout),
                vertex: OutputVertexState {
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(DepthStencilState {
                    format: output_info.get_depth_format(),
                    depth_write_enabled: Some(false),
                    depth_compare: Some(CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: MultisampleState {
                    count: output_info.get_sample_count(),
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(OutputFragmentState {
                    targets: &[Some(ColorTargetState {
                        format: output_info.get_color_format(),
                        blend: Some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                multiview_mask: output_info.get_view_mask(),
                shader_module,
            })
        };

        // Allocate offset and sort buffer.

        let offsets = Box::from_iter(render_infos.iter().map(|render_info|
            Box::from_iter(iter::repeat_n(0, render_info.inst_sh_infos.len()))
        ));

        let sort_infos = Box::from_iter(iter::repeat_n(Default::default(), sort_infos_len as usize));

        let inner = Inner {
            offsets,
            sort_infos,
            env_draws: Vec::new(),
            env_groups: Vec::new(),
            mirror_draws: Vec::new(),
            cull_buf: Vec::new(),
            render_buf_opt: None,
        };

        Self {
            output_device,
            stats,
            uni_size,
            uni_bg,
            fog_opt,
            background_opt,
            fade_pipeline,
            clear_color: [0.0; 3],
            split_scene: crate::settings::Settings::get().split_scene_profile,
            render_infos,
            buf,
            inner: RefCell::new(inner),
            in_out,
        }
    }

    // Render pass of the scene: the first one clears the buffers, the last one resolves the
    // multisampled color buffer and discards the buffers (they stay in the tile memory of the
    // GPU), passes in between keep them (see the setting "Szene aufgeteilt messen").
    fn begin_render_pass(&self, encoder: &mut CommandEncoder, render_buf: &RenderBuf, color_view: &TextureView, first: bool, last: bool) -> RenderPass<'static> {
        let output_info = self.output_device.get_output_info();
        let multisample_view_opt = render_buf.multisample_view_opt.as_ref();

        encoder.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(RenderPassColorAttachment { // See fragment shader->@location(0).
                view: multisample_view_opt.unwrap_or(color_view),
                depth_slice: None,
                resolve_target: if last { multisample_view_opt.map(|_| color_view) } else { None },
                ops: Operations {
                    load: if first {
                        LoadOp::Clear(Color {
                            r: self.clear_color[0],
                            g: self.clear_color[1],
                            b: self.clear_color[2],
                            a: 1.0,
                        })
                    } else {
                        LoadOp::Load
                    },
                    // MSAA: Discard MSAA buffer, retain resolve buffer.
                    store: if last && multisample_view_opt.is_some() { StoreOp::Discard } else { StoreOp::Store },
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &render_buf.depth_view,
                depth_ops: Some(Operations {
                    load: if first { LoadOp::Clear(0.0) } else { LoadOp::Load },
                    store: if last { StoreOp::Discard } else { StoreOp::Store },
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: output_info.get_view_mask(),
        }).forget_lifetime()
    }

    #[expect(clippy::too_many_arguments)]
    fn fill_and_draw<T: Iterator<Item = u32>>(render_pass: &mut RenderPass, buf: &Buffer, buf_view: &mut QueueWriteBufferView, render_infos: &[RenderInfo], offsets: &mut [Box<[u64]>], state: &mut DrawState, render_info_index: u16, inst_index: u16, variant: u8, model_index_it: T, model_index_it_len: u32, stats: &mut DrawStats) {
        let render_info = &render_infos[render_info_index as usize];
        let mesh = &render_info.mesh;
        let submesh = &mesh.get_submeshes()[inst_index as usize];
        let inst_sh_info = &render_info.inst_sh_infos[inst_index as usize];

        let offset_insts = &mut offsets[render_info_index as usize];
        let offset = &mut offset_insts[inst_index as usize];
        let end = *offset + model_index_it_len as u64 * inst_sh_info.inst_size;

        macro_rules! fill_inst_buf {
            ($(($inst_sh_type:ident, $method:ident)),*) => {
                match submesh.get_inst_sh_type() {
                    $(
                        InstShaderType::$inst_sh_type => {
                            let (inst_buf_arr, _) = buf_view.slice(*offset as usize..end as usize).into_chunks::<{InstShaderSize::$inst_sh_type}>();

                            inst_buf_arr.write_iter(model_index_it.map(|model_index| {
                                let model = &render_info.models[model_index as usize];
                                let inst_buf_single = model.$method(inst_index);
                                bytemuck::cast(inst_buf_single)
                            }));
                        },
                    )*
                }
            }
        }

        fill_inst_buf!(
            (SimpleColor, fill_simple_color),
            (PhongColor, fill_phong_color),
            (Grid, fill_grid),
            (Window, fill_window),
            (Obstacle, fill_obstacle),
            (Glow, fill_glow),
            (Trail, fill_trail),
            (Mirror, fill_mirror),
            (Additive, fill_phong_color),
            (EnvLit, fill_env_lit),
            (Note, fill_note),
            (Particle, fill_particle),
            (Bloom, fill_particle),
            (NoteArrow, fill_note_glow),
            (NoteGlowAdd, fill_note_glow),
            (NoteGlowDot, fill_note_glow),
            (NoteDebris, fill_note_debris),
            (BurnMark, fill_burn_mark),
            (Saber, fill_saber),
            (SaberGlow, fill_fake_glow),
            (ObstacleGlow, fill_fake_glow),
            (Arc, fill_arc),
            (EnvGlow, fill_env_glow),
            (FogRing, fill_fog_ring),
            (MenuSmoke, fill_fog_ring),
            (MoveBack, fill_fog_ring),
            (Fire, fill_env_fx),
            (Lightning, fill_env_fx),
            (SpectroAdd, fill_env_fx),
            (SpectroMax, fill_env_fx),
            (TexMeshAdd, fill_tex_mesh),
            (TexMeshMax, fill_tex_mesh),
            (TexMeshClip, fill_tex_mesh),
            (GlowMesh, fill_tex_mesh),
            (Rain, fill_tex_mesh),
            (CustomSaber, fill_custom_saber),
            (CustomSaberBlend, fill_custom_saber),
            (CustomSaberAdd, fill_custom_saber)
        );

        // Performance: state changes only if needed.

        if state.render_info_index_opt.is_none_or(|current_render_info_index| current_render_info_index != render_info_index) {
            render_pass.set_vertex_buffer(0, mesh.get_vertex_buf().slice(..)); // See VertexState->buffers[0].
            render_pass.set_index_buffer(mesh.get_index_buf().slice(..), IndexFormat::Uint16);

            state.render_info_index_opt.replace(render_info_index);
        }

        // Shader variant (see EnvLitParam::get_variant()), 0: generic pipeline.
        let pipeline = match variant {
            0 => inst_sh_info.pipeline_opt.as_ref().expect("Instance without shader variant"),
            variant => &inst_sh_info.variants[variant as usize - 1].1,
        };

        if state.pipeline_opt.as_ref() != Some(pipeline) {
            render_pass.set_pipeline(pipeline);
            state.pipeline_opt = Some(pipeline.clone());
            state.pipeline_changes += 1;

            // A pipeline with another layout may invalidate the bind group.
            state.bg_opt = None;
        }

        render_pass.set_vertex_buffer(1, buf.slice(*offset..end)); // See VertexState->buffers[1].

        if let Some(bg) = &inst_sh_info.bg_opt && state.bg_opt.as_ref() != Some(bg) {
            render_pass.set_bind_group(1, bg, &[]); // See OutputPipelineLayoutDescriptor->bind_group_layouts.
            state.bg_opt = Some(bg.clone());
        }

        render_pass.draw_indexed(submesh.get_indices(), submesh.get_base_vertex(), 0..model_index_it_len);

        *offset = end;

        let category = submesh.get_inst_sh_type().get_category();
        stats.draw_calls += 1;
        stats.category_draws[category] += 1;
        stats.category_tris[category] += submesh.get_indices().len() as u32 / 3 * model_index_it_len;
    }
}

impl RenderNodeBuildWithParam for ModelRenderer {
    type Param = ModelRegistry;

    fn build(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, param: Self::Param, in_out: Self::InOut) -> Self {
        let mut model_renderer = ModelRenderer::new(asset_mgr, output_device, stats, param.model_infos, param.fog_opt, param.floor_mirror_opt, in_out);
        model_renderer.clear_color = param.clear_color;
        model_renderer
    }
}

impl RenderNodeExec for ModelRenderer {
    fn get_name(&self) -> &'static str {
        "Szene"
    }

    fn configure(&self, width: u32, height: u32) {
        // Setup multisample buffer.

        let output_info = self.output_device.get_output_info();
        let sample_count = output_info.get_sample_count();
        let view_len = output_info.get_view_len();
        let color_format = output_info.get_color_format();

        let multisample_view_opt = if sample_count > 1 {
            let texture = self.output_device.create_render_buffer(width, height, view_len, sample_count, color_format);
            self.output_device.set_foveated_target("scene-msaa", Some(&texture)); // Foveated rendering (XR).
            Some(texture.create_view(&Default::default()))
        } else {
            self.output_device.set_foveated_target("scene-msaa", None);
            None
        };

        // Setup depth buffer.

        let depth_texture = self.output_device.create_render_buffer(width, height, view_len, sample_count, output_info.get_depth_format());
        let depth_view = depth_texture.create_view(&Default::default());

        // Setup color buffer.

        self.in_out.out_color.set_texture(|| self.output_device.create_texture(width, height, view_len, 1, color_format));

        let mut inner = self.inner.borrow_mut();
        inner.render_buf_opt = Some(RenderBuf {
            multisample_view_opt,
            depth_view,
        });

        self.stats.get_inner_mut().render_size = [width, height, sample_count];
    }

    fn render(&self, encoder: &mut CommandEncoder, frame: &dyn Frame) {
        self.render_profiled(encoder, frame, &mut |_: &mut CommandEncoder, _: &'static str| ());
    }

    fn render_profiled(&self, encoder: &mut CommandEncoder, frame: &dyn Frame, mark: &mut dyn FnMut(&mut CommandEncoder, &'static str)) {
        let inner = &mut *self.inner.borrow_mut();
        let render_buf = inner.render_buf_opt.as_ref().unwrap();
        let color_view = self.in_out.out_color.get_view();

        // Count number of visible instances to be rendered.

        let mut stat_inst_num = 0;
        let mut current_offset = self.uni_size;

        for (render_info, offset_insts) in self.render_infos.iter().zip(inner.offsets.iter_mut()) {
            let visibles = render_info.visibles.borrow();

            for ((inst_sh_info, offset), model_indexes) in render_info.inst_sh_infos.iter().zip(offset_insts.iter_mut()).zip(visibles.iter()) {
                let model_indexes_len = model_indexes.len();

                *offset = current_offset;
                current_offset += model_indexes_len as u64 * inst_sh_info.inst_size;

                stat_inst_num += model_indexes_len as u32;
            }
        }

        // Map buffer:
        // - From https://docs.rs/wgpu/latest/wgpu/struct.Queue.html#method.write_buffer_with :
        //   "Dropping the QueueWriteBufferView does not submit the transfer to the GPU immediately. The transfer begins only on the next call to Queue::submit() after the view is dropped, just before the explicitly submitted commands."
        // - Don't map full buffer, only the part which is large enough to hold the uploaded data.

        let mut buf_view = self.output_device.write_buffer_with(&self.buf, 0, BufferSize::new(current_offset).unwrap()).unwrap();

        // Fill uniform buffer.
        // TODO: Refactor it to be typesafe (e.g. Uni<Frame::OutputViewMat>)

        let cam_pos = frame.get_cam_pos();

        let mut uni = Uni::zeroed();
        uni.light_pos = cgmath::Point3::new(0.0, -3.0, 3.0).into(); // TODO: where should we position the light?
        uni.cam_pos = (*cam_pos).into();

        for i in 0..DIR_LIGHTS {
            uni.dir_light_dir[i][3] = 100.0; // Radius
        }

        if let Some(fog) = &self.fog_opt {
            let fog_frame = fog.frame();

            if fog_frame.enabled {
                uni.fog_param = fog_frame.param;
                uni.fog_flags[0] = 1.0;
            }

            uni.fog_view_m = fog.get_fog_view_m().into();

            for (i, light) in fog_frame.dir_lights.iter().enumerate() {
                uni.dir_light_dir[i] = [light.dir[0], light.dir[1], light.dir[2], light.radius];
                uni.dir_light_pos[i] = [light.pos[0], light.pos[1], light.pos[2], 1.0];
                uni.dir_light_color[i] = [light.color[0], light.color[1], light.color[2], 0.0];
            }

            uni.time = fog_frame.time;
            uni.bake_lightmap = fog_frame.bake_lightmap;
            uni.bake_probe = fog_frame.bake_probe;
            uni.probe = fog_frame.probe;
            uni.sdf_points = fog_frame.sdf_points;
            uni.spectrogram = fog_frame.spectrogram;
        }

        let view_m_bytes = frame.get_view_m();
        let view_m_size = view_m_bytes.len();

        let mut uni_buf_sl = buf_view.slice(..mem::size_of::<Uni>());
        uni_buf_sl.copy_from_slice(bytemuck::cast_slice(&[uni]));
        
        let mut uni_buf_sl = buf_view.slice(mem::size_of::<Uni>()..mem::size_of::<Uni>() + view_m_size);
        uni_buf_sl.copy_from_slice(view_m_bytes);

        // Inverse view matrices, written view by view (no allocation per frame).

        let view_ms: &[ViewMat] = bytemuck::cast_slice(view_m_bytes);
        let view_mat_size = mem::size_of::<ViewMat>();
        let inv_start = mem::size_of::<Uni>() + view_m_size;
        for (i, view_m) in view_ms.iter().enumerate() {
            let inv_view_m: ViewMat = Matrix4::from(*view_m).invert().unwrap_or(Matrix4::identity()).into();
            let mut uni_buf_sl = buf_view.slice(inv_start + i * view_mat_size..inv_start + (i + 1) * view_mat_size);
            uni_buf_sl.copy_from_slice(bytemuck::cast_slice(&[inv_view_m]));
        }

        // Order of drawing (performance on tile based GPUs: the depth test rejects hidden pixels
        // before they are shaded, if the nearer objects are drawn first):
        // 1. Opaque objects (notes, sabers, ...), which are near the player.
        // 2. Opaque environment surfaces, front to back, grouped by mesh and shader variant.
        // 3. Background (fog), only where nothing was drawn (depth test).
        // 4. Additive objects without sorting (glows, particles).
        // 5. Sorted (transparent) objects, back to front.
        // With the setting "Szene aufgeteilt messen", each step is a render pass of its own with a
        // GPU timestamp (costs extra GPU time for storing and loading the buffers).

        const PHASE_NAMES: [&str; 5] = ["Objekte", "Umgebung", "Hintergrund", "Glows", "Transparent"];
        let split = self.split_scene;
        let fade = fade::value();

        let mut stats = DrawStats::default();
        let mut state = DrawState::default();
        let mut render_pass_opt: Option<RenderPass<'static>> = None;

        // View frustum culling of the instances with bounds (both eyes).
        let frustums = Frustums::new(view_ms);

        let sort_infos = &mut inner.sort_infos;
        let env_draws = &mut inner.env_draws;
        let env_groups = &mut inner.env_groups;
        let cull_buf = &mut inner.cull_buf;
        let mirror_draws = &mut inner.mirror_draws;
        mirror_draws.clear();
        let offsets = &mut inner.offsets;

        for (phase, &phase_name) in PHASE_NAMES.iter().enumerate() {
            if render_pass_opt.is_none() {
                let first = phase == 0;
                let last = !split || phase == PHASE_NAMES.len() - 1;
                let mut render_pass = self.begin_render_pass(encoder, render_buf, &color_view, first, last);
                render_pass.set_bind_group(0, &self.uni_bg, &[]); // See OutputPipelineLayoutDescriptor->bind_group_layouts.
                render_pass_opt = Some(render_pass);
                state = DrawState {
                    pipeline_changes: state.pipeline_changes,
                    ..DrawState::default()
                };
            }

            let render_pass = render_pass_opt.as_mut().unwrap();

            // Completely black (end of a transition): the scene isn't visible, only the cover is drawn.
            match phase {
                _ if fade <= 0.0 => (),
                0 => {
                    // Opaque objects (not the environment surfaces).

                    for (render_info_index, render_info) in self.render_infos.iter().enumerate() {
                        let visibles = render_info.visibles.borrow();

                        for (inst_index, (submesh, model_indexes)) in render_info.mesh.get_submeshes().iter().zip(visibles.iter()).enumerate() {
                            let inst_sh_type = submesh.get_inst_sh_type();
                            let model_index_it_len = model_indexes.len() as u32;

                            if model_index_it_len > 0 && !inst_sh_type.is_late() && !inst_sh_type.is_sorted() && !matches!(inst_sh_type, InstShaderType::EnvLit) {
                                frustums.cull(&render_info.models, inst_index as u16, model_indexes, cull_buf, &mut stats);
                                if !cull_buf.is_empty() {
                                    let inst_sh_info = &render_info.inst_sh_infos[inst_index];

                                    if inst_sh_info.mirror_pipeline_opt.is_some() {
                                        // Reflected instances (all but e.g. the debris) first.
                                        let mirrored = |model_index: &u32| render_info.models[*model_index as usize].in_floor_mirror();
                                        cull_buf.sort_unstable_by_key(|model_index| !mirrored(model_index));
                                        let len = cull_buf.iter().take_while(|model_index| mirrored(model_index)).count() as u32;

                                        if len > 0 {
                                            mirror_draws.push(MirrorDraw { render_info_index: render_info_index as u16, inst_index: inst_index as u16, offset: offsets[render_info_index][inst_index], len });
                                        }
                                    }

                                    Self::fill_and_draw(render_pass, &self.buf, &mut buf_view, &self.render_infos, offsets, &mut state, render_info_index as u16, inst_index as u16, 0, cull_buf.iter().copied(), cull_buf.len() as u32, &mut stats);
                                }
                            }
                        }
                    }
                },
                1 => {
                    // Environment surfaces: grouped by mesh and shader variant (instanced draw
                    // calls), the instances of a group front to back, the groups by their
                    // nearest instance.

                    env_draws.clear();

                    for (render_info_index, render_info) in self.render_infos.iter().enumerate() {
                        let visibles = render_info.visibles.borrow();

                        for (inst_index, (submesh, model_indexes)) in render_info.mesh.get_submeshes().iter().zip(visibles.iter()).enumerate() {
                            if !model_indexes.is_empty() && matches!(submesh.get_inst_sh_type(), InstShaderType::EnvLit) {
                                for model_index in model_indexes {
                                    let model = &render_info.models[*model_index as usize];

                                    // Distance of the nearest point of the bounding sphere (large
                                    // surfaces around the player are near), otherwise of the
                                    // origin of the instance.
                                    let d = match model.get_bounds(inst_index as u16) {
                                        Some((center, radius)) => {
                                            if !frustums.visible(&center, radius) {
                                                stats.culled += 1;
                                                continue;
                                            }
                                            let d = ((center - cam_pos).magnitude() - radius).max(0.0);
                                            d * d
                                        },
                                        None => model.get_sort_pos(inst_index as u16).map_or(0.0, |pos| (pos - cam_pos).magnitude2()),
                                    };

                                    env_draws.push(EnvDraw {
                                        render_info_index: render_info_index as u16,
                                        inst_index: inst_index as u16,
                                        variant: render_info.model_variants[*model_index as usize],
                                        model_index: *model_index,
                                        d,
                                    });
                                }
                            }
                        }
                    }

                    env_draws.sort_unstable_by(|a, b| a.group_key().cmp(&b.group_key()).then_with(|| a.d.total_cmp(&b.d)).then_with(|| a.model_index.cmp(&b.model_index)));

                    env_groups.clear();
                    let mut start = 0;
                    while start < env_draws.len() {
                        let key = env_draws[start].group_key();
                        let end = env_draws[start..].iter().take_while(|draw| draw.group_key() == key).count() + start;
                        env_groups.push((start, end, env_draws[start].d));
                        start = end;
                    }

                    env_groups.sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));

                    for (start, end, _) in env_groups.iter() {
                        let first = &env_draws[*start];
                        let model_index_it = env_draws[*start..*end].iter().map(|draw| draw.model_index);
                        Self::fill_and_draw(render_pass, &self.buf, &mut buf_view, &self.render_infos, offsets, &mut state, first.render_info_index, first.inst_index, first.variant, model_index_it, (*end - *start) as u32, &mut stats);
                    }

                    // Reflections in the floor mirror, over the floor.

                    for draw in mirror_draws.iter() {
                        let render_info = &self.render_infos[draw.render_info_index as usize];
                        let inst_sh_info = &render_info.inst_sh_infos[draw.inst_index as usize];
                        let submesh = &render_info.mesh.get_submeshes()[draw.inst_index as usize];

                        if let (Some(pipeline), Some(bg)) = (&inst_sh_info.mirror_pipeline_opt, &inst_sh_info.bg_opt) {
                            render_pass.set_pipeline(pipeline);
                            render_pass.set_bind_group(1, bg, &[]);
                            render_pass.set_vertex_buffer(0, render_info.mesh.get_vertex_buf().slice(..));
                            render_pass.set_index_buffer(render_info.mesh.get_index_buf().slice(..), IndexFormat::Uint16);
                            render_pass.set_vertex_buffer(1, self.buf.slice(draw.offset..draw.offset + draw.len as u64 * inst_sh_info.inst_size));
                            render_pass.draw_indexed(submesh.get_indices(), submesh.get_base_vertex(), 0..draw.len);
                            stats.draw_calls += 1;
                        }
                    }

                    if !mirror_draws.is_empty() {
                        state = DrawState { pipeline_changes: state.pipeline_changes + mirror_draws.len() as u32, ..DrawState::default() };
                    }
                },
                2 => {
                    // Background: fog, where no opaque object was drawn.

                    if let Some(background) = &self.background_opt && self.fog_opt.as_ref().is_some_and(|fog| fog.frame().enabled) {
                        render_pass.set_pipeline(background);
                        render_pass.draw(0..3, 0..1);
                        state.pipeline_opt = None;
                        state.bg_opt = None;
                    }
                },
                3 => {
                    // Additive objects which don't need sorting (e.g. particles): after the
                    // opaque objects, one draw call per mesh.

                    for (render_info_index, render_info) in self.render_infos.iter().enumerate() {
                        let visibles = render_info.visibles.borrow();

                        for (inst_index, (submesh, model_indexes)) in render_info.mesh.get_submeshes().iter().zip(visibles.iter()).enumerate() {
                            let model_index_it_len = model_indexes.len() as u32;
                            if model_index_it_len > 0 && submesh.get_inst_sh_type().is_late() {
                                frustums.cull(&render_info.models, inst_index as u16, model_indexes, cull_buf, &mut stats);

                                // One draw call per shader variant (glow meshes, see texmesh.rs).
                                if !render_info.inst_sh_infos[inst_index].variants.is_empty() {
                                    cull_buf.sort_unstable_by_key(|model_index| (render_info.model_variants[*model_index as usize], *model_index));
                                }

                                for models in cull_buf.chunk_by(|a, b| render_info.model_variants[*a as usize] == render_info.model_variants[*b as usize]) {
                                    let variant = render_info.model_variants[models[0] as usize];
                                    Self::fill_and_draw(render_pass, &self.buf, &mut buf_view, &self.render_infos, offsets, &mut state, render_info_index as u16, inst_index as u16, variant, models.iter().copied(), models.len() as u32, &mut stats);
                                }
                            }
                        }
                    }
                },
                _ => {
                    // Sorting is needed (e.g. transparent objects), collect them.

                    let mut sort_infos_len = 0;

                    for (render_info_index, render_info) in self.render_infos.iter().enumerate() {
                        let render_info_index = render_info_index as u16;
                        let visibles = render_info.visibles.borrow();

                        for (inst_index, (submesh, model_indexes)) in render_info.mesh.get_submeshes().iter().zip(visibles.iter()).enumerate() {
                            let model_index_it_len = model_indexes.len() as u32;
                            if model_index_it_len > 0 && !submesh.get_inst_sh_type().is_late() && submesh.get_inst_sh_type().is_sorted() {
                                let inst_index = inst_index as u16;
                                let end = sort_infos_len + model_index_it_len as usize;

                                let mut len = sort_infos_len;
                                for model_index in model_indexes.iter() {
                                    let model = &render_info.models[*model_index as usize];
                                    if model.draws_nothing(inst_index) {
                                        stats.culled += 1;
                                        continue;
                                    }
                                    if let Some((center, radius)) = model.get_bounds(inst_index) && !frustums.visible(&center, radius) {
                                        stats.culled += 1;
                                        continue;
                                    }

                                    let pos = model.get_pos(inst_index);
                                    let d = (pos - cam_pos).magnitude2(); // It is faster than magnitude().

                                    sort_infos[len] = SortInfo::new(render_info_index, inst_index, *model_index, d);
                                    len += 1;
                                }

                                debug_assert!(len <= end);
                                sort_infos_len = len;
                            }
                        }
                    }

                    // Sort back-to-front. If distance is equal, then sort by render_info_index, inst_index
                    // and model_index, so equal distance models are rendered in the same order, reducing flicker.

                    let sort_infos = &mut sort_infos[..sort_infos_len];
                    sort_infos.sort_unstable_by(|sort_info1, sort_info2|
                        sort_info1.d.total_cmp(&sort_info2.d).reverse()
                        .then_with(|| sort_info1.render_info_index.cmp(&sort_info2.render_info_index))
                        .then_with(|| sort_info1.inst_index.cmp(&sort_info2.inst_index))
                        .then_with(|| sort_info1.model_index.cmp(&sort_info2.model_index))
                    );

                    // Draw.

                    let mut sort_infos_index = 0;

                    while sort_infos_index < sort_infos_len {
                        let sort_info = &sort_infos[sort_infos_index];
                        let render_info_index = sort_info.render_info_index;
                        let inst_index = sort_info.inst_index;

                        // As long as render_info_index and inst_index are the same, we can do
                        // instancing.

                        let start = sort_infos_index + 1;
                        let end = sort_infos[start..].iter().take_while(|sort_info_cmp| render_info_index == sort_info_cmp.render_info_index && inst_index == sort_info_cmp.inst_index).count() + start;

                        let model_index_it = sort_infos[sort_infos_index..end].iter().map(|sort_info| sort_info.model_index);
                        let model_index_it_len = (end - sort_infos_index) as u32;

                        Self::fill_and_draw(render_pass, &self.buf, &mut buf_view, &self.render_infos, offsets, &mut state, render_info_index, inst_index, 0, model_index_it, model_index_it_len, &mut stats);
                        sort_infos_index = end;
                    }
                },
            }

            // Fade of the scene transitions, over everything.

            if phase == PHASE_NAMES.len() - 1 && let Some(instance) = fade::cover_instance(fade) {
                render_pass.set_pipeline(&self.fade_pipeline);
                render_pass.draw(0..3, instance..instance + 1);
                state.pipeline_opt = None;
            }

            if split {
                // End of the measured part.
                drop(render_pass_opt.take());
                mark(encoder, phase_name);
            }
        }

        if let Some(render_pass) = render_pass_opt.take() {
            drop(render_pass);
            mark(encoder, self.get_name());
        }

        // Update stats.

        {
            let mut stats_inner = self.stats.get_inner_mut();
            stats_inner.draw_calls += stats.draw_calls;
            stats_inner.pipeline_changes += state.pipeline_changes;
            stats_inner.inst_num += stat_inst_num;
            stats_inner.culled += stats.culled;
            stats_inner.buf_upload += current_offset as u32;

            for (category, (draws, tris)) in stats.category_draws.iter().zip(stats.category_tris.iter()).enumerate() {
                stats_inner.scene_draws[category] += draws;
                stats_inner.scene_tris[category] += tris;
            }
        }
    }
}

// View frustums of the eyes (side planes, they meet at the eye, so they also reject what is
// behind it): an instance with a bounding sphere (Model::get_bounds()) is drawn, if the sphere
// is in the view of one of the eyes. More than 2 views (or none): culling is off.
struct Frustums {
    planes: [[Vector4<f32>; 4]; 2],
    len: usize,
}

impl Frustums {
    fn new(view_ms: &[ViewMat]) -> Self {
        let mut planes = [[Vector4::new(0.0, 0.0, 0.0, 0.0); 4]; 2];
        let len = if view_ms.len() <= planes.len() { view_ms.len() } else { 0 };

        for (view_planes, view_m) in planes.iter_mut().zip(view_ms.iter()).take(len) {
            // Clip space: -w <= x <= w, -w <= y <= w (rows of the view projection matrix).
            let m = Matrix4::from(*view_m);
            let row = |i: usize| Vector4::new(m.x[i], m.y[i], m.z[i], m.w[i]);
            let (r0, r1, r3) = (row(0), row(1), row(3));

            for (plane, p) in view_planes.iter_mut().zip([r3 + r0, r3 - r0, r3 + r1, r3 - r1]) {
                let n = p.truncate().magnitude();
                // Degenerated plane: never rejects.
                *plane = if n > 1.0e-12 && n.is_finite() { p / n } else { Vector4::new(0.0, 0.0, 0.0, f32::INFINITY) };
            }
        }

        Self {
            planes,
            len,
        }
    }

    fn visible(&self, center: &Vector3<f32>, radius: f32) -> bool {
        if self.len == 0 || !radius.is_finite() {
            return true;
        }

        self.planes[..self.len].iter().any(|view_planes| view_planes.iter().all(|plane| plane.truncate().dot(*center) + plane.w >= -radius))
    }

    // Model indexes of the visible instances into buf.
    fn cull(&self, models: &[Rc<dyn Model>], inst_index: u16, model_indexes: &HashSet<u32>, buf: &mut Vec<u32>, stats: &mut DrawStats) {
        buf.clear();

        for model_index in model_indexes.iter() {
            let model = &models[*model_index as usize];
            if model.draws_nothing(inst_index) || model.get_bounds(inst_index).is_some_and(|(center, radius)| !self.visible(&center, radius)) {
                stats.culled += 1;
            } else {
                buf.push(*model_index);
            }
        }
    }
}

// Opaque environment surface to be drawn (see ModelRenderer::render_profiled()).
#[derive(Clone, Copy)]
struct EnvDraw {
    render_info_index: u16,
    inst_index: u16,
    variant: u8,
    model_index: u32,
    d: f32,
}

impl EnvDraw {
    fn group_key(&self) -> (u16, u16, u8) {
        (self.render_info_index, self.inst_index, self.variant)
    }
}

// Statistics of the drawn objects.
#[derive(Default)]
struct DrawStats {
    draw_calls: u32,
    culled: u32, // Instances outside of the view (not drawn).
    category_draws: [u32; SCENE_CATEGORIES.len()],
    category_tris: [u32; SCENE_CATEGORIES.len()],
}

#[derive(Clone, Default)]
struct SortInfo {
    render_info_index: u16,
    inst_index: u16,
    model_index: u32,
    d: f32,
}

impl SortInfo {
    fn new(render_info_index: u16, inst_index: u16, model_index: u32, d: f32) -> Self {
        Self {
            render_info_index,
            inst_index,
            model_index,
            d,
        }
    }
}

// Current state of the render pass (to avoid redundant state changes).
#[derive(Default)]
struct DrawState {
    render_info_index_opt: Option<u16>,
    pipeline_opt: Option<RenderPipeline>,
    bg_opt: Option<BindGroup>,
    pipeline_changes: u32,
}

#[cfg(test)]
mod floor_mirror_tests {
    use super::*;

    // Constants of the shader, floats need a decimal point in WGSL.
    #[test]
    fn floor_mirror_wgsl() {
        let mirror = FloorMirror { transparency: 0.25, height: 0.0, rects: vec![[-2.25, 8.0, 2.25, 214.0]], distortion: [1.5, 0.08, 0.1], distortion_dir: [1.0, 0.5, 0.0] };
        let source = mirror.to_wgsl();
        assert!(source.contains("MIRROR_TRANSPARENCY: f32 = 0.25;"));
        assert!(source.contains("MIRROR_HEIGHT: f32 = 0.0;"));
        assert!(source.contains("array<vec4<f32>, 1>(vec4<f32>(-2.25, 8.0, 2.25, 214.0))"));
        assert!(source.contains("MIRROR_DISTORTION: vec3<f32> = vec3<f32>(1.5, 0.08, 0.1);"));
    }

    // Like pn_notemirror.wgsl: the depth of the floor, where the reflection is seen, is linear on
    // the screen (the clip coordinates of the reflected points can be interpolated).
    #[test]
    fn floor_depth_is_linear() {
        let view = cgmath::perspective(cgmath::Deg(90.0), 1.0, 0.1, 1000.0) * Matrix4::from_angle_x(cgmath::Deg(-80.0)) * Matrix4::from_translation(Vector3::new(0.0, 0.0, -1.7));
        let eye = Vector3::new(0.0, 0.0, 1.7);
        let clip = |pos: Vector3<f32>| view * pos.extend(1.0);
        let shader = |pos: Vector3<f32>| {
            let floor = clip(eye + (pos - eye) * (eye.z / (eye.z - pos.z)));
            let clip = clip(pos);
            Vector4::new(clip.x, clip.y, floor.z / floor.w * clip.w, clip.w)
        };

        let (a, b) = (Vector3::new(-0.6, 5.0, -0.8), Vector3::new(0.9, 12.0, -1.6));
        let mid = shader((a + b) * 0.5);
        let lerp = (shader(a) + shader(b)) * 0.5;
        assert!((mid - lerp).magnitude() < 1.0e-4, "{mid:?} {lerp:?}");
    }
}
