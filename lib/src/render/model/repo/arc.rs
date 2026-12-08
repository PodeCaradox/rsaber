// Arc like in Beat Saber (sliders, SliderMeshConstructorCrossedStrips, Custom/SliderNoteCrossedStrips):
// two crossed strips along the path from the head to the tail, glowing in the color of the
// note. The path is evaluated in the vertex shader (see p_arc.wgsl), the mesh only has the
// parameter along the path, the side and the strip.
use std::cell::RefCell;
use std::rc::Rc;

use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{ARC_NOISE_TEXTURE, BsModels, InstArcBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Submesh, TexData, VertexPos, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Beat Saber: the slider prefabs for short (< 5 m), medium (< 15 m) and long arcs
// (SliderMeshController._numberOfFixedVertexPathSegments).
pub const ARC_SEGMENTS: [u32; 3] = [50, 150, 300];

#[derive(Default)]
pub struct ArcRibbonParam {
    models_opt: Option<Rc<BsModels>>,
}

impl ArcRibbonParam {
    pub fn new() -> Self {
        Self {
            models_opt: None,
        }
    }

    // Imported Beat Saber models with the noise texture of the arcs (arc_noise.tex), if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }
}

// Without the imported texture: streaks along the arc, like Beat Saber's MistNoise (average 0.4).
fn generate_noise() -> TexData {
    TexData::generate(64, 64, |u, v| {
        let tau = std::f32::consts::TAU;
        let a = (tau * (v * 5.0 + 0.3 * (tau * u).sin())).sin();
        let b = (tau * (v * 11.0 + u * 2.0 + 0.5 * (tau * 2.0 * u).cos())).sin();
        (0.4 + 0.35 * a + 0.2 * b).clamp(0.0, 1.0)
    })
}

impl ModelFactory for ArcRibbonParam {
    type Model = ArcRibbon;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Vertex: x = parameter along the path (0..1), y = side (0, 1), z = strip (0, 1).

        let mut vertexes = Vec::new();
        let mut indexes: Vec<u16> = Vec::new();
        let mut submeshes = Vec::new();

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None; // Visible from both sides.

        for segments in ARC_SEGMENTS {
            let base_vertex = vertexes.len() as i32;
            let index_start = indexes.len() as u32;

            for i in 0..=segments {
                let t = i as f32 / segments as f32;

                for strip in [0.0, 1.0] {
                    for side in [0.0, 1.0] {
                        vertexes.push(VertexPos { pos: [t, side, strip] });
                    }
                }
            }

            for i in 0..segments as u16 {
                for strip in 0..2 {
                    let a = i * 4 + strip * 2;
                    let b = a + 4;
                    indexes.extend_from_slice(&[a, a + 1, b, b, a + 1, b + 1]);
                }
            }

            submeshes.push(Submesh::new(index_start, indexes.len() as u32, base_vertex, primitive_state, InstShaderType::Arc));
        }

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

        Mesh::new(vertex_buf, index_buf, VertexShaderType::Pos, submeshes.into_boxed_slice())
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // The noise texture is repeated along and across the strips.

        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::Texture(texture) = inst_sh_impl && !texture.has_texture() {
                let (sampler, view) = self.models_opt.as_ref().and_then(|models| models.get_texture_repeat(ARC_NOISE_TEXTURE, &output_device)).unwrap_or_else(|| {
                    generate_noise().upload_repeat(&output_device)
                });

                texture.set_texture(&sampler, &view);
            }
        }

        ArcRibbon::new(handle)
    }
}

pub struct ArcRibbon {
    handle: ModelHandle,
    buf: RefCell<InstArcBuf>,
}

impl ArcRibbon {
    fn new(handle: ModelHandle) -> Self {
        Self {
            handle,
            buf: RefCell::new(InstArcBuf {
                data: [[0.0; 4]; 10],
            }),
        }
    }

    // segments_index: index of ARC_SEGMENTS.
    pub fn set_visible(&self, visible: bool, segments_index: u16) {
        for index in 0..ARC_SEGMENTS.len() as u16 {
            if self.handle.get_visible(index) != (visible && index == segments_index) {
                self.handle.set_visible(index, visible && index == segments_index);
            }
        }
    }

    pub fn set(&self, buf: &InstArcBuf) {
        *self.buf.borrow_mut() = *buf;
    }
}

impl Model for ArcRibbon {
    fn fill_arc(&self, _inst_index: u16) -> InstArcBuf {
        *self.buf.borrow()
    }
}
