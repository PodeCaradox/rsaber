// Burn marks of the sabers on the floor like in Beat Saber (SaberBurnMarkArea).
//
// Beat Saber keeps the burn marks in a render texture over the area of the player (1024 x 512
// texels for 3 x 2 m). Every frame, a shader (Custom/FadeOutTexture) fades out the texture and
// draws the segment between the last two points where each saber crosses the floor: a stroke
// with a noisy width in the color of the saber, combined with max. The floor shows the texture
// with the alpha multiplied by 1.5 (premultiplied alpha).
//
// Here, the scene keeps the segments of the last second with the amount they have faded since
// (see BurnSeg), and this node draws all of them into the texture, combined with max. This
// gives the same texture without keeping it from frame to frame. The texture is shown by the
// model render::model::BurnMarkQuad.

use std::cell::RefCell;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState, Buffer, BufferDescriptor, BufferSize, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder, LoadOp, MultisampleState, Operations, PrimitiveState, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, StoreOp, TextureFormat, TextureView, VertexAttribute, VertexStepMode, vertex_attr_array};

use crate::asset::AssetManagerRc;
use crate::macros::render_node;
use crate::output::{Frame, OutputDeviceRc, OutputFragmentState, OutputPipelineLayoutDesc, OutputRenderPipelineDesc, OutputShaderModuleDesc, OutputVertexBufferLayout, OutputVertexState};
use crate::render::{RenderNodeBuildWithParam, RenderNodeExec};
use crate::util::StatsRc;

// Beat Saber: SaberBurnMarkArea (texture size), PlayersPlaceCore (bounds of the area).
pub const BURN_TEXTURE_SIZE: (u32, u32) = (1024, 512);
pub const BURN_AREA_EXTENT: (f32, f32) = (1.5, 1.0); // [m], half size in x and y (forward)
pub const BURN_AREA_Z: f32 = 0.01; // [m], height of the area above the floor
pub const BURN_SEG_RADIUS: f32 = 0.05; // Relative to BURN_AREA_EXTENT.1, see burnmark_seg.wgsl

// Beat Saber: RenderTexture with the default format (8 bits, sRGB in a linear project).
const BURN_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

// Segment of a burn mark: ends in the coordinates of the area (Beat Saber: WorldToNormalized,
// x and y divided by BURN_AREA_EXTENT.1), color (linear, alpha unused) and the amount the
// texels have faded out since the segment was drawn (rgb and alpha).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Default)]
pub struct BurnSeg {
    pub seg: [f32; 4],
    pub color: [f32; 4],
    pub fade: [f32; 4],
}

const BURN_SEG_ATTRS: [VertexAttribute; 3] = vertex_attr_array![ // See burnmark_seg.wgsl->@location().
    0 => Float32x4, // seg
    1 => Float32x4, // color
    2 => Float32x4, // fade
];

pub struct BurnMarkShared {
    view: TextureView,
    segs: RefCell<Vec<BurnSeg>>, // Set by the scene
}

pub type BurnMarkSharedRc = Rc<BurnMarkShared>;

impl BurnMarkShared {
    pub fn new(output_device: &OutputDeviceRc) -> BurnMarkSharedRc {
        let view = output_device.create_texture(BURN_TEXTURE_SIZE.0, BURN_TEXTURE_SIZE.1, 1, 1, BURN_FORMAT).create_view(&Default::default());

        Rc::new(Self {
            view,
            segs: RefCell::new(Vec::new()),
        })
    }

    pub fn get_view(&self) -> &TextureView {
        &self.view
    }

    pub fn segs_mut(&self) -> std::cell::RefMut<'_, Vec<BurnSeg>> {
        self.segs.borrow_mut()
    }
}

#[render_node(struct=BurnMarkRendererInOut,field=in_out,out(out_burn))]
pub struct BurnMarkRenderer {
    output_device: OutputDeviceRc,
    shared: BurnMarkSharedRc,
    pipeline: RenderPipeline,
    inner: RefCell<Inner>,
}

struct Inner {
    seg_buf: Buffer,
    seg_capacity: u64, // Number of segments
}

impl BurnMarkRenderer {
    fn new(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, shared: BurnMarkSharedRc, in_out: BurnMarkRendererInOut) -> Self {
        let pipeline_layout = output_device.create_pipeline_layout(&OutputPipelineLayoutDesc {
            bind_group_layouts: &[],
            immediate_size: 0,
        });

        let shader_module = output_device.create_shader_module(Arc::clone(&asset_mgr), &OutputShaderModuleDesc {
            name: "/shader/burnmark_seg.wgsl",
            placeholders: &[],
        });

        // Beat Saber: the texels keep the maximum of the faded texture and the new strokes.

        let max = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Max,
        };

        let buffers = [Some(OutputVertexBufferLayout {
            array_stride: mem::size_of::<BurnSeg>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &BURN_SEG_ATTRS,
        })];

        let pipeline = output_device.create_render_pipeline(&OutputRenderPipelineDesc {
            layout: Some(&pipeline_layout),
            vertex: OutputVertexState {
                buffers: &buffers,
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(OutputFragmentState {
                targets: &[Some(ColorTargetState {
                    format: BURN_FORMAT,
                    blend: Some(BlendState { color: max, alpha: max }),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            shader_module,
        });

        let seg_capacity = 256;
        let seg_buf = create_seg_buf(&output_device, seg_capacity);

        Self {
            output_device,
            shared,
            pipeline,
            inner: RefCell::new(Inner {
                seg_buf,
                seg_capacity,
            }),
            in_out,
        }
    }
}

fn create_seg_buf(output_device: &OutputDeviceRc, capacity: u64) -> Buffer {
    output_device.create_buffer(&BufferDescriptor {
        label: None,
        size: capacity * mem::size_of::<BurnSeg>() as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}

impl RenderNodeBuildWithParam for BurnMarkRenderer {
    type Param = BurnMarkSharedRc;

    fn build(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, _stats: StatsRc, param: Self::Param, in_out: Self::InOut) -> Self {
        BurnMarkRenderer::new(asset_mgr, output_device, param, in_out)
    }
}

impl RenderNodeExec for BurnMarkRenderer {
    fn get_name(&self) -> &'static str {
        "Brand"
    }

    fn configure(&self, _width: u32, _height: u32) {
        // The texture of the burn marks doesn't depend on the size of the frame.

        self.in_out.out_burn.set_texture(|| self.output_device.create_texture(1, 1, 1, 1, BURN_FORMAT));
    }

    fn render(&self, encoder: &mut CommandEncoder, _frame: &dyn Frame) {
        let segs = self.shared.segs.borrow();

        // Without segments, the area isn't shown (see BurnMarkQuad), so the texture can stay
        // as it is.

        if segs.is_empty() {
            return;
        }

        let mut inner = self.inner.borrow_mut();

        let count = segs.len() as u64;
        if count > inner.seg_capacity {
            inner.seg_capacity = count.next_power_of_two();
            inner.seg_buf = create_seg_buf(&self.output_device, inner.seg_capacity);
        }

        let bytes: &[u8] = bytemuck::cast_slice(segs.as_slice());
        if let Some(size) = BufferSize::new(bytes.len() as u64) && let Some(mut view) = self.output_device.write_buffer_with(&inner.seg_buf, 0, size) {
            let mut slice = view.slice(..);
            slice.copy_from_slice(bytes);
        }

        let mut render_pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &self.shared.view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_vertex_buffer(0, inner.seg_buf.slice(..));
        render_pass.draw(0..6, 0..segs.len() as u32);
    }
}
