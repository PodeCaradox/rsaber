// Bloom fog like in Beat Saber.
//
// Beat Saber renders the lights of the environment as lines into a small texture with a
// wide field of view (bloom pre-pass), blurs it with a pyramid bloom, applies an auto
// exposure and a tone mapping, and adds a sky gradient. The result is used as the color
// of the fog: the background shows it directly and the surfaces fade into it with the
// distance. This is what gives the environments their colored haze.
//
// This node renders the fog texture, see FogShared for the data of the frame.

use std::cell::RefCell;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use cgmath::{Deg, Matrix, Matrix4, Rad, SquareMatrix, Vector4};
use wgpu::util::BufferInitDescriptor;
use wgpu::{BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutEntry, BindingResource, BindingType, BlendComponent, BlendFactor, BlendOperation, BlendState, Buffer, BufferBindingType, BufferDescriptor, BufferSize, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder, FilterMode, LoadOp, MultisampleState, Operations, PrimitiveState, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, SamplerBindingType, ShaderStages, StoreOp, TextureFormat, TextureSampleType, TextureView, TextureViewDimension, VertexAttribute, VertexStepMode, vertex_attr_array};

use crate::asset::AssetManagerRc;
use crate::macros::render_node;
use crate::output::{Frame, OutputBindGroupLayoutDesc, OutputDeviceRc, OutputFragmentState, OutputPipelineLayoutDesc, OutputRenderPipelineDesc, OutputSamplerDesc, OutputShaderModuleDesc, OutputVertexBufferLayout, OutputVertexState};
use crate::render::model::RgbaTexture;
use crate::render::{RenderNodeBuildWithParam, RenderNodeExec};
use crate::util::StatsRc;

pub const FOG_TEXTURE_SIZE: u32 = 512; // Beat Saber: BloomPrePassEffectSO (HD)
const FOG_FOV: f32 = 130.0; // [deg]
const LINES_WIDTH: f32 = 0.02; // Relative to the texture size
const FOG_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub const SKY_TEXELS: usize = 128; // Beat Saber: gradient texture width
pub const DIR_LIGHTS: usize = 5; // Beat Saber: LightManager

// Pyramid bloom (Beat Saber: PyramidBloomRendererSO with the parameters of the bloom pre-pass).
const BLOOM_RADIUS: f32 = 10.0;
const BLOOM_INTENSITY: f32 = 0.75;
const BLOOM_DOWN_INTENSITY_OFFSET: f32 = 1.0;
const BLOOM_PYRAMID_WEIGHTS_PARAM: f32 = 1.0;
const BLOOM_FIRST_UPSAMPLE_BRIGHTNESS: f32 = 1.2;
const BLOOM_FINAL_UPSAMPLE_BRIGHTNESS: f32 = 0.25;
const BLOOM_AUTO_EXPOSURE_LIMIT: f32 = 1000.0;

// Line of a light in the bloom pre-pass: world positions of the ends, widths (relative to
// LINES_WIDTH), colors (Beat Saber: sRGB color + boost, sRGB encoded alpha, multiplied by
// the alpha of the end).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Default)]
pub struct FogLine {
    pub p0: [f32; 3],
    pub w0: f32,
    pub p1: [f32; 3],
    pub w1: f32,
    pub c0: [f32; 4],
    pub c1: [f32; 4],
}

const FOG_LINE_ATTRS: [VertexAttribute; 4] = vertex_attr_array![ // See fog_line.wgsl->@location().
    0 => Float32x4, // p0, w0
    1 => Float32x4, // p1, w1
    2 => Float32x4, // c0
    3 => Float32x4, // c1
];

// Lightning in the bloom pre-pass (see fog_lightning.wgsl): the values of Lightning::get_look() and
// the transform.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct FogStrip {
    pub look: [[f32; 4]; 5],
    pub scale: [f32; 4],
    pub rot: [f32; 4],
    pub pos: [f32; 4],
}

const FOG_STRIP_ATTRS: [VertexAttribute; 8] = vertex_attr_array![ // See fog_lightning.wgsl->@location().
    0 => Float32x4, // target_extrude
    1 => Float32x4, // small
    2 => Float32x4, // big
    3 => Float32x4, // color
    4 => Float32x4, // boost
    5 => Float32x4, // model_scale
    6 => Float32x4, // model_rot
    7 => Float32x4, // model_pos
];

const FOG_STRIP_VERTEXES: u32 = 24 * 6;

// Vertex of a screen in the bloom pre-pass (see fog_screen.wgsl).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct FogScreenVertex {
    pub pos: [f32; 4], // World space
    pub uv_alpha: [f32; 4],
}

const FOG_SCREEN_ATTRS: [VertexAttribute; 2] = vertex_attr_array![ // See fog_screen.wgsl->@location().
    0 => Float32x4, // pos
    1 => Float32x4, // uv, alpha
];

const MAX_FOG_SCREEN_VERTEXES: usize = 96;

// Directional light (Beat Saber: LightManager), all values in world space.
#[derive(Clone, Copy, Default)]
pub struct DirLight {
    pub pos: [f32; 3],
    pub dir: [f32; 3], // Towards the light
    pub radius: f32,
    pub color: [f32; 3], // Linear
}

// Data of the frame, set by the environment.
pub struct FogFrame {
    pub enabled: bool,
    pub param: [f32; 4], // attenuation, offset, height fog start, height fog height
    pub add_lines: Vec<FogLine>,
    pub max_lines: Vec<FogLine>,
    pub strips: Vec<FogStrip>,
    pub screen: Vec<FogScreenVertex>, // Triangles with the image of set_screen_view()
    pub sky: Box<[[f32; 4]; SKY_TEXELS]>, // Linear
    pub sky_tint: [f32; 4], // Linear
    pub dir_lights: [DirLight; DIR_LIGHTS],
    pub bake_lightmap: [[f32; 4]; BAKE_IDS], // Linear colors of the bake ids for the lightmaps
    pub bake_probe: [[f32; 4]; BAKE_IDS], // Linear colors of the bake ids for the reflection probes, w: highlights
    pub probe: [[f32; 4]; 3], // Reflection probe: position (w: lod offset), box min, box max
    pub time: f32, // Time of the song [s] (e.g. moving textures)
    pub sdf_points: [[f32; 4]; 3], // Emission (Beat Saber: _SDFPointArray): position, sqrt radius (< 0: negative)
    pub spectrogram: [[f32; 4]; 16], // Beat Saber: _SpectrogramData (64 values, see BasicSpectrogramData)
}

// Bake ids of the baked lighting (Beat Saber: A..F).
pub const BAKE_IDS: usize = 6;

impl Default for FogFrame {
    fn default() -> Self {
        Self {
            enabled: false,
            param: [0.002, 0.0, -300.0, 10.0],
            add_lines: Vec::new(),
            max_lines: Vec::new(),
            strips: Vec::new(),
            screen: Vec::new(),
            sky: Box::new([[0.0; 4]; SKY_TEXELS]),
            sky_tint: [0.0; 4],
            dir_lights: [DirLight { radius: 100.0, ..Default::default() }; DIR_LIGHTS],
            bake_lightmap: [[0.0; 4]; BAKE_IDS],
            bake_probe: [[0.0; 4]; BAKE_IDS],
            probe: [[0.0; 4]; 3],
            time: 0.0,
            sdf_points: [[0.0; 4]; 3],
            spectrogram: [[0.0; 4]; 16],
        }
    }
}

pub struct FogShared {
    frame: RefCell<FogFrame>,
    view: RefCell<Option<TextureView>>, // Fog texture, set by FogRenderer
    fog_view_m: RefCell<Matrix4<f32>>, // World -> fog texture clip space, set by FogRenderer
    strip_texture: RefCell<Option<RgbaTexture>>, // Of the lightnings, taken by FogRenderer
    screen_view: RefCell<Option<TextureView>>, // Image of the screens (FogFrame::screen), taken by FogRenderer
}

pub type FogSharedRc = Rc<FogShared>;

impl FogShared {
    pub fn new() -> FogSharedRc {
        Rc::new(Self {
            frame: RefCell::new(FogFrame::default()),
            view: RefCell::new(None),
            fog_view_m: RefCell::new(Matrix4::identity()),
            strip_texture: RefCell::new(None),
            screen_view: RefCell::new(None),
        })
    }

    // Texture of the lightnings (FogFrame::strips), once when the environment is loaded.
    pub fn set_strip_texture(&self, texture: RgbaTexture) {
        self.strip_texture.replace(Some(texture));
    }

    // Image of the screens (FogFrame::screen), once when the environment is loaded.
    pub fn set_screen_view(&self, view: TextureView) {
        self.screen_view.replace(Some(view));
    }

    pub fn frame_mut(&self) -> std::cell::RefMut<'_, FogFrame> {
        self.frame.borrow_mut()
    }

    pub fn frame(&self) -> std::cell::Ref<'_, FogFrame> {
        self.frame.borrow()
    }

    pub fn get_view(&self) -> Option<TextureView> {
        self.view.borrow().clone()
    }

    pub fn get_fog_view_m(&self) -> Matrix4<f32> {
        *self.fog_view_m.borrow()
    }
}

// Projection of the fog texture: symmetric, wide field of view.
pub fn fog_proj_m() -> Matrix4<f32> {
    let f = 1.0 / Rad::from(Deg(FOG_FOV / 2.0)).0.tan();
    let near = 0.1;
    let far = 1000.0;

    Matrix4::new(
        f, 0.0, 0.0, 0.0,
        0.0, f, 0.0, 0.0,
        0.0, 0.0, near / (far - near), -1.0,
        0.0, 0.0, (far * near) / (far - near), 0.0,
    )
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct LineUni {
    view_m: [[f32; 4]; 4],
    param: [f32; 4], // lines width
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct SkyUni {
    inv_rot_m: [[f32; 4]; 4], // View -> world rotation
    param: [f32; 4], // tan(fov / 2)
    tint: [f32; 4],
    sky: [[f32; 4]; SKY_TEXELS],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct PassUni {
    texel: [f32; 2], // Texel size of the source
    sample_scale: f32,
    exposure_limit: f32,
    combine: [f32; 4], // Weight of the bloom texture, weight of the upsampled source
}

struct BlurPass {
    pipeline: RenderPipeline,
    bg: BindGroup,
    target: TextureView,
}

#[render_node(struct=FogRendererInOut,field=in_out,out(out_fog))]
pub struct FogRenderer {
    asset_mgr: AssetManagerRc,
    output_device: OutputDeviceRc,
    shared: FogSharedRc,
    line_add_pipeline: RenderPipeline,
    line_max_pipeline: RenderPipeline,
    line_uni_buf: Buffer,
    line_bg: BindGroup,
    sky_pipeline: RenderPipeline,
    sky_uni_buf: Buffer,
    sky_bg: BindGroup,
    line_view: TextureView,
    passes: Box<[BlurPass]>, // Downsample, upsample and final passes
    inner: RefCell<Inner>,
}

struct Inner {
    line_buf: Buffer,
    line_capacity: u64, // Number of lines
    strips_opt: Option<Strips>, // Environments with lightnings
    screen_opt: Option<Screen>, // Environments with a video
}

struct Screen {
    pipeline: RenderPipeline,
    bg: BindGroup,
    buf: Buffer,
}

struct Strips {
    pipeline: RenderPipeline,
    bg: BindGroup,
    buf: Buffer,
    capacity: usize, // Number of strips
}

impl FogRenderer {
    fn new(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, shared: FogSharedRc, in_out: FogRendererInOut) -> Self {
        let create_view = |size: u32| output_device.create_texture(size, size, 1, 1, FOG_FORMAT).create_view(&Default::default());

        let sampler = output_device.create_sampler(&OutputSamplerDesc {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });

        // Lines.

        let line_view = create_view(FOG_TEXTURE_SIZE);

        let uniform_entry = |binding: u32| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };

        let uni_bg_layout = output_device.create_bind_group_layout(&OutputBindGroupLayoutDesc {
            entries: &[uniform_entry(0)],
        });

        let line_uni_buf = output_device.create_buffer(&BufferDescriptor {
            label: None,
            size: mem::size_of::<LineUni>() as u64,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });

        let line_bg = create_uni_bg(&output_device, &uni_bg_layout, &line_uni_buf);

        let additive = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        };

        let max = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Max,
        };

        let line_layout = || OutputVertexBufferLayout {
            array_stride: mem::size_of::<FogLine>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &FOG_LINE_ATTRS,
        };

        let line_add_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_line.wgsl", &[], &uni_bg_layout, Some(line_layout()), Some(BlendState { color: additive, alpha: additive }));
        let line_max_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_line.wgsl", &[], &uni_bg_layout, Some(line_layout()), Some(BlendState { color: max, alpha: max }));

        // Enough for all lights of the environments (a larger buffer in the middle of a song
        // could drop a frame).
        let line_capacity = 2048;
        let line_buf = create_line_buf(&output_device, line_capacity);

        // Pyramid bloom.

        let texture_entry = |binding: u32| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float {
                    filterable: true,
                },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let blur_bg_layout = output_device.create_bind_group_layout(&OutputBindGroupLayoutDesc {
            entries: &[
                texture_entry(0), // Source
                texture_entry(1), // Bloom texture
                texture_entry(2), // Global intensity
                BindGroupLayoutEntry {
                    binding: 3,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(4),
            ],
        });

        let down_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_down.wgsl", &[], &blur_bg_layout, None, None);
        let up_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_up.wgsl", &[("#FINAL#", "false")], &blur_bg_layout, None, None);
        let final_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_up.wgsl", &[("#FINAL#", "true")], &blur_bg_layout, None, None);

        // Beat Saber starts the pyramid at the half size of the pre-pass texture.

        let start_size = FOG_TEXTURE_SIZE >> 1;
        let iterations = ((start_size as f32).log2() + BLOOM_RADIUS.min(10.0) - 10.0).floor().clamp(1.0, 16.0) as usize;
        let log_h = (start_size as f32).log2() + BLOOM_RADIUS.min(10.0) - 10.0;
        let sample_scale = 0.5 + log_h - log_h.floor();

        let down_sizes = Box::from_iter((0..iterations).map(|i| (start_size >> i).max(1)));
        let down_views = Box::from_iter(down_sizes.iter().map(|size| create_view(*size)));
        let up_views = Box::from_iter((0..iterations.saturating_sub(2)).map(|i| create_view(down_sizes[i + 1])));
        let final_view = create_view(FOG_TEXTURE_SIZE);

        let mut passes = Vec::new();

        let blur_bg = |src: &TextureView, bloom: &TextureView, intensity: &TextureView, pass_uni: PassUni| {
            let buf = output_device.create_buffer_init(&BufferInitDescriptor {
                label: None,
                contents: bytemuck::bytes_of(&pass_uni),
                usage: BufferUsages::UNIFORM,
            });

            output_device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &blur_bg_layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(src),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(bloom),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::TextureView(intensity),
                    },
                    BindGroupEntry {
                        binding: 3,
                        resource: BindingResource::Sampler(&sampler),
                    },
                    BindGroupEntry {
                        binding: 4,
                        resource: buf.as_entire_binding(),
                    },
                ],
            })
        };

        // Downsample: the first pass reads the lines.

        for i in 0..iterations {
            let (src, src_size) = if i == 0 {
                (&line_view, FOG_TEXTURE_SIZE)
            } else {
                (&down_views[i - 1], down_sizes[i - 1])
            };

            let pass_uni = PassUni {
                texel: [1.0 / src_size as f32; 2],
                sample_scale,
                exposure_limit: BLOOM_AUTO_EXPOSURE_LIMIT,
                combine: [BLOOM_INTENSITY, 1.0, 0.0, 0.0],
            };

            passes.push(BlurPass {
                pipeline: down_pipeline.clone(),
                bg: blur_bg(src, src, src, pass_uni),
                target: down_views[i].clone(),
            });
        }

        // Upsample: combine the upsampled chain with the downsampled texture of the level.

        let global_intensity = &down_views[iterations - 1];
        let mut last: (TextureView, u32) = (global_intensity.clone(), down_sizes[iterations - 1]);

        for i in (0..iterations.saturating_sub(1)).rev() {
            let w = (BLOOM_INTENSITY * (i + 1) as f32 / (iterations - 1).max(1) as f32).powf(BLOOM_PYRAMID_WEIGHTS_PARAM).min(1.0);
            let w2 = (1.0 + BLOOM_DOWN_INTENSITY_OFFSET - w).min(1.0);
            let brightness = if i == 0 {
                BLOOM_FINAL_UPSAMPLE_BRIGHTNESS
            } else if i == iterations - 2 {
                BLOOM_FIRST_UPSAMPLE_BRIGHTNESS
            } else {
                1.0
            };

            let pass_uni = PassUni {
                texel: [1.0 / last.1 as f32; 2],
                sample_scale,
                exposure_limit: BLOOM_AUTO_EXPOSURE_LIMIT,
                combine: [w * brightness, w2 * brightness, 0.0, 0.0],
            };

            let (target, target_size) = if i > 0 {
                (up_views[i - 1].clone(), down_sizes[i])
            } else {
                (final_view.clone(), FOG_TEXTURE_SIZE)
            };

            passes.push(BlurPass {
                pipeline: if i > 0 { up_pipeline.clone() } else { final_pipeline.clone() },
                bg: blur_bg(&last.0, &down_views[i], global_intensity, pass_uni),
                target: target.clone(),
            });

            last = (target, target_size);
        }

        // Sky gradient, added after the blur.

        let sky_uni_buf = output_device.create_buffer(&BufferDescriptor {
            label: None,
            size: mem::size_of::<SkyUni>() as u64,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });

        let sky_bg = create_uni_bg(&output_device, &uni_bg_layout, &sky_uni_buf);
        let sky_pipeline = create_pipeline(&asset_mgr, &output_device, "/shader/fog_sky.wgsl", &[], &uni_bg_layout, None, Some(BlendState { color: additive, alpha: additive }));

        shared.view.replace(Some(final_view.clone()));

        Self {
            asset_mgr,
            output_device,
            shared,
            line_add_pipeline,
            line_max_pipeline,
            line_uni_buf,
            line_bg,
            sky_pipeline,
            sky_uni_buf,
            sky_bg,
            line_view,
            passes: passes.into_boxed_slice(),
            inner: RefCell::new(Inner {
                line_buf,
                line_capacity,
                strips_opt: None,
                screen_opt: None,
            }),
            in_out,
        }
    }

    // Bind group of a texture drawn into the pre-pass (0: LineUni, 1: sampler, 2: texture).
    fn create_texture_bg(&self, view: &TextureView) -> (BindGroupLayout, BindGroup) {
        let layout = self.output_device.create_bind_group_layout(&OutputBindGroupLayoutDesc {
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float {
                            filterable: true,
                        },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let sampler = self.output_device.create_sampler(&OutputSamplerDesc {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });

        let bg = self.output_device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: self.line_uni_buf.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&sampler),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(view),
                },
            ],
        });

        (layout, bg)
    }

    fn create_screen(&self, view: &TextureView) -> Screen {
        let (layout, bg) = self.create_texture_bg(view);

        // PyroVideo: blend One One (the fog doesn't use the alpha).
        let component = |factor: BlendFactor| BlendComponent {
            src_factor: factor,
            dst_factor: factor,
            operation: BlendOperation::Add,
        };
        let vertex_layout = OutputVertexBufferLayout {
            array_stride: mem::size_of::<FogScreenVertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &FOG_SCREEN_ATTRS,
        };
        let pipeline = create_pipeline(&self.asset_mgr, &self.output_device, "/shader/fog_screen.wgsl", &[], &layout, Some(vertex_layout), Some(BlendState { color: component(BlendFactor::One), alpha: component(BlendFactor::Zero) }));

        Screen {
            pipeline,
            bg,
            buf: self.output_device.create_buffer(&BufferDescriptor {
                label: None,
                size: (MAX_FOG_SCREEN_VERTEXES * mem::size_of::<FogScreenVertex>()) as u64,
                usage: BufferUsages::COPY_DST | BufferUsages::VERTEX,
                mapped_at_creation: false,
            }),
        }
    }

    fn create_strips(&self, texture: &RgbaTexture) -> Strips {
        let view = self.output_device.create_texture_2d_mips(texture.width, texture.height, texture.mip_count, TextureFormat::Rgba8Unorm, 4, &texture.data);
        let (layout, bg) = self.create_texture_bg(&view);

        // Materials of the pre-pass (SimpleLightningFog, LightningFog, EnergyBeamFog): blend One
        // One, alpha Zero Zero.
        let component = |factor: BlendFactor| BlendComponent {
            src_factor: factor,
            dst_factor: factor,
            operation: BlendOperation::Add,
        };
        let instance_layout = OutputVertexBufferLayout {
            array_stride: mem::size_of::<FogStrip>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &FOG_STRIP_ATTRS,
        };
        let pipeline = create_pipeline(&self.asset_mgr, &self.output_device, "/shader/fog_lightning.wgsl", &[], &layout, Some(instance_layout), Some(BlendState { color: component(BlendFactor::One), alpha: component(BlendFactor::Zero) }));

        let capacity = 32;
        Strips {
            pipeline,
            bg,
            buf: create_strip_buf(&self.output_device, capacity),
            capacity,
        }
    }

    fn write<T: Pod>(&self, buf: &Buffer, offset: u64, data: &[T]) {
        let bytes: &[u8] = bytemuck::cast_slice(data);
        if let Some(size) = BufferSize::new(bytes.len() as u64) && let Some(mut view) = self.output_device.write_buffer_with(buf, offset, size) {
            let mut slice = view.slice(..);
            slice.copy_from_slice(bytes);
        }
    }
}

fn create_uni_bg(output_device: &OutputDeviceRc, layout: &BindGroupLayout, buf: &Buffer) -> BindGroup {
    output_device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            },
        ],
    })
}

fn create_line_buf(output_device: &OutputDeviceRc, capacity: u64) -> Buffer {
    output_device.create_buffer(&BufferDescriptor {
        label: None,
        size: capacity * mem::size_of::<FogLine>() as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}

fn create_strip_buf(output_device: &OutputDeviceRc, capacity: usize) -> Buffer {
    output_device.create_buffer(&BufferDescriptor {
        label: None,
        size: (capacity * mem::size_of::<FogStrip>()) as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}

fn create_pipeline(asset_mgr: &AssetManagerRc, output_device: &OutputDeviceRc, name: &str, placeholders: &[(&str, &str)], bg_layout: &BindGroupLayout, instance_layout: Option<OutputVertexBufferLayout<'_>>, blend: Option<BlendState>) -> RenderPipeline {
    let pipeline_layout = output_device.create_pipeline_layout(&OutputPipelineLayoutDesc {
        bind_group_layouts: &[Some(bg_layout)],
        immediate_size: 0,
    });

    let shader_module = output_device.create_shader_module(Arc::clone(asset_mgr), &OutputShaderModuleDesc {
        name,
        placeholders,
    });

    let buffers = [instance_layout];
    let buffers: &[Option<OutputVertexBufferLayout>] = if buffers[0].is_some() { &buffers } else { &[] };

    output_device.create_render_pipeline(&OutputRenderPipelineDesc {
        layout: Some(&pipeline_layout),
        vertex: OutputVertexState {
            buffers,
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(OutputFragmentState {
            targets: &[Some(ColorTargetState {
                format: FOG_FORMAT,
                blend,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        shader_module,
    })
}

impl RenderNodeBuildWithParam for FogRenderer {
    type Param = FogSharedRc;

    fn build(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, _stats: StatsRc, param: Self::Param, in_out: Self::InOut) -> Self {
        FogRenderer::new(asset_mgr, output_device, param, in_out)
    }
}

impl RenderNodeExec for FogRenderer {
    fn get_name(&self) -> &'static str {
        "Nebel"
    }

    fn configure(&self, _width: u32, _height: u32) {
        // The fog texture doesn't depend on the size of the frame.

        self.in_out.out_fog.set_texture(|| self.output_device.create_texture(1, 1, 1, 1, FOG_FORMAT));
    }

    fn render(&self, encoder: &mut CommandEncoder, frame: &dyn Frame) {
        let fog_frame = self.shared.frame.borrow();

        let fog_view_m = fog_proj_m() * *frame.get_head_m();
        self.shared.fog_view_m.replace(fog_view_m);

        if !fog_frame.enabled {
            return;
        }

        // Upload data.

        let line_uni = LineUni {
            view_m: fog_view_m.into(),
            param: [LINES_WIDTH, 0.0, 0.0, 0.0],
        };
        self.write(&self.line_uni_buf, 0, &[line_uni]);

        let mut inner = self.inner.borrow_mut();

        let line_count = (fog_frame.add_lines.len() + fog_frame.max_lines.len()) as u64;
        if line_count > inner.line_capacity {
            inner.line_capacity = line_count.next_power_of_two();
            inner.line_buf = create_line_buf(&self.output_device, inner.line_capacity);
        }

        if !fog_frame.add_lines.is_empty() {
            self.write(&inner.line_buf, 0, &fog_frame.add_lines);
        }
        if !fog_frame.max_lines.is_empty() {
            self.write(&inner.line_buf, (fog_frame.add_lines.len() * mem::size_of::<FogLine>()) as u64, &fog_frame.max_lines);
        }

        if let Some(texture) = self.shared.strip_texture.borrow_mut().take() {
            inner.strips_opt = Some(self.create_strips(&texture));
        }

        let strip_count = fog_frame.strips.len();
        if strip_count > 0 && let Some(strips) = &mut inner.strips_opt {
            if strip_count > strips.capacity {
                strips.capacity = strip_count.next_power_of_two();
                strips.buf = create_strip_buf(&self.output_device, strips.capacity);
            }
            self.write(&strips.buf, 0, &fog_frame.strips);
        }

        if let Some(view) = self.shared.screen_view.borrow_mut().take() {
            inner.screen_opt = Some(self.create_screen(&view));
        }
        let screen_count = fog_frame.screen.len().min(MAX_FOG_SCREEN_VERTEXES);
        if screen_count > 0 && let Some(screen) = &inner.screen_opt {
            self.write(&screen.buf, 0, &fog_frame.screen[..screen_count]);
        }

        let head_m = frame.get_head_m();
        let inv_rot_m = Matrix4::from_cols(head_m.x.truncate().extend(0.0), head_m.y.truncate().extend(0.0), head_m.z.truncate().extend(0.0), Vector4::new(0.0, 0.0, 0.0, 1.0)).transpose();
        let tan = Rad::from(Deg(FOG_FOV / 2.0)).0.tan();

        let sky_uni = SkyUni {
            inv_rot_m: inv_rot_m.into(),
            param: [tan, tan, 0.0, 0.0],
            tint: fog_frame.sky_tint,
            sky: *fog_frame.sky,
        };
        self.write(&self.sky_uni_buf, 0, &[sky_uni]);

        // Lines.

        {
            let mut render_pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.line_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            render_pass.set_bind_group(0, &self.line_bg, &[]);
            render_pass.set_vertex_buffer(0, inner.line_buf.slice(..));

            let add_count = fog_frame.add_lines.len() as u32;
            let max_count = fog_frame.max_lines.len() as u32;

            if add_count > 0 {
                render_pass.set_pipeline(&self.line_add_pipeline);
                render_pass.draw(0..6, 0..add_count);
            }

            if max_count > 0 {
                render_pass.set_pipeline(&self.line_max_pipeline);
                render_pass.draw(0..6, add_count..add_count + max_count);
            }

            if strip_count > 0 && let Some(strips) = &inner.strips_opt {
                render_pass.set_pipeline(&strips.pipeline);
                render_pass.set_bind_group(0, &strips.bg, &[]);
                render_pass.set_vertex_buffer(0, strips.buf.slice(..));
                render_pass.draw(0..FOG_STRIP_VERTEXES, 0..strip_count as u32);
            }

            if screen_count > 0 && let Some(screen) = &inner.screen_opt {
                render_pass.set_pipeline(&screen.pipeline);
                render_pass.set_bind_group(0, &screen.bg, &[]);
                render_pass.set_vertex_buffer(0, screen.buf.slice(..));
                render_pass.draw(0..screen_count as u32, 0..1);
            }
        }

        // Pyramid bloom.

        for (index, pass) in self.passes.iter().enumerate() {
            let mut render_pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &pass.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            render_pass.set_pipeline(&pass.pipeline);
            render_pass.set_bind_group(0, &pass.bg, &[]);
            render_pass.draw(0..3, 0..1);

            // Sky gradient, added to the final texture in the same render pass (on a tile based
            // GPU a pass of its own would load and store the texture again).

            if index + 1 == self.passes.len() {
                render_pass.set_pipeline(&self.sky_pipeline);
                render_pass.set_bind_group(0, &self.sky_bg, &[]);
                render_pass.draw(0..3, 0..1);
            }
        }
    }
}
