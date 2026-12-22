use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, Color, InstFakeGlowBuf, InstObstacleBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, OBSTACLE_GLOW_TEXTURE, Submesh, TexData, VertexPosNormal, VertexShaderType, get_default_primitive_state, linear_to_srgb, srgb_to_linear};
use crate::ui::UIManagerRc;

// Walls like in Beat Saber without bloom post-processing (StretchableObstacle with
// ObstacleMaterialSetter: the core with Custom/ObstacleCoreLW, the fake glow with
// Custom/ParametricBoxFakeGlow, see pn_obstacle.wgsl and pn_obstacleglow.wgsl).

const POS: f32 = 0.5;

const CORE_OFFSET: f32 = 0.01; // [m] StretchableObstacle._coreOffset: the core is smaller.
const CORE_LERP_TO_WHITE: f32 = 0.75; // _obstacleCoreLerpToWhiteFactor: _TintColor
const CORE_ADD_COLOR: f32 = 0.2; // _addColorMultiplier: _AddColor
const CORE_ALPHA: f32 = 0.7; // Material ObstacleCoreLW: _TintColorAlpha

const GLOW_OFFSET: f32 = 0.01; // [m] _fakeGlowOffset: the fake glow is larger.
const GLOW_EDGE_SIZE: f32 = 1.5 * 5.0 * 0.5; // * _edgeSize: edgeSize * 1.5, edgeSizeMultiplier 5, half

// Fake glow (Beat Saber: the mesh of ParametricBoxFakeGlowController): each side is a 3 x 3 grid,
// the strips are along the edges. In-plane positions: -1.5, -0.5 (inside), 0.5, 1.5, the side
// at +-1. The shader moves the vertices: sign * half size + 2 * (pos - sign) * edge size. The
// texture coordinates are in the normal. The middle of the sides is transparent, so it is left
// out.
static GLOW_VERTEXES: LazyLock<Box<[VertexPosNormal]>> = LazyLock::new(|| {
    const GRID: [f32; 4] = [-1.5, -0.5, 0.5, 1.5];

    let mut vertexes = Vec::new();

    for axis in 0..3 {
        for side in [-1.0, 1.0] {
            for i in 0..4 {
                for j in 0..4 {
                    let mut pos = [0.0; 3];
                    pos[axis] = side;
                    pos[(axis + 1) % 3] = GRID[i];
                    pos[(axis + 2) % 3] = GRID[j];

                    vertexes.push(VertexPosNormal { pos, normal: [i as f32 / 3.0, j as f32 / 3.0, 0.0] });
                }
            }
        }
    }

    vertexes.into_boxed_slice()
});

fn glow_indexes() -> Vec<u16> {
    let mut indexes = Vec::new();

    for face in 0..6 {
        for i in 0..3 {
            for j in 0..3 {
                if i == 1 && j == 1 {
                    continue;
                }

                let v = |di: u16, dj: u16| face * 16 + (i + di) * 4 + j + dj;
                indexes.extend_from_slice(&[v(0, 0), v(1, 0), v(1, 1), v(0, 0), v(1, 1), v(0, 1)]);
            }
        }
    }

    indexes
}

static VERTEXES: LazyLock<Box<[VertexPosNormal]>> = LazyLock::new(|| {
    // Implementation notes:
    // - We don't have .obj file for box, calculate mesh.
    // - The box is freely scalable, however its outline width
    //   is constant.
    // - The side_datas (see below) is replicated to all 6 sides
    //   to construct the final box.
    // - The normal component of VertexPosNormal is used to store
    //   the active face.
    //   TODO: This is not efficient, improve it using custom vertex format?

    let side_datas = [
        (-POS, POS),
        (-POS, -POS),
        (POS, -POS),
        (POS, POS),
    ];

    let tr_x_neg = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [-POS, -pos_x, pos_y], normal: [-1.0, 0.0, 0.0] };
    let tr_x_pos = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [POS, pos_x, pos_y], normal: [1.0, 0.0, 0.0] };
    let tr_y_neg = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [pos_x, -POS, pos_y], normal: [0.0, -1.0, 0.0] };
    let tr_y_pos = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [-pos_x, POS, pos_y], normal: [0.0, 1.0, 0.0] };
    let tr_z_neg = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [pos_x, -pos_y, -POS], normal: [0.0, 0.0, -1.0] };
    let tr_z_pos = |(pos_x, pos_y): (f32, f32)| VertexPosNormal { pos: [pos_x, pos_y, POS], normal: [0.0, 0.0, 1.0] };

    let mut vertexes = Vec::new();

    for tr in [tr_x_neg, tr_x_pos, tr_y_neg, tr_y_pos, tr_z_neg, tr_z_pos] {
        for side_data in side_datas {
            let vertex = tr(side_data);
            vertexes.push(vertex);
        }
    }

    vertexes.into_boxed_slice()
});

pub struct ObstacleParam {
    color: Color, // Linear
    edge_size: f32, // [m] Beat Saber: StretchableObstacle._edgeSize
    models_opt: Option<Rc<BsModels>>,
}

impl ObstacleParam {
    pub fn new(color: &Color, edge_size: f32) -> Self {
        Self {
            color: *color,
            edge_size,
            models_opt: None,
        }
    }

    // Use the imported texture of Beat Saber, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }
}

impl ModelFactory for ObstacleParam {
    type Model = Obstacle;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Mesh is unit (1m) sized and the object center is at the origin. The fake glow is
        // drawn before the core (Beat Saber: render queue Transparent, Transparent + 1).

        let mut indexes = glow_indexes();
        let glow_index_count = indexes.len() as u32;

        let mut glow_primitive_state = get_default_primitive_state();
        glow_primitive_state.cull_mode = None;

        let glow_submesh = Submesh::new(0, glow_index_count, VERTEXES.len() as i32, glow_primitive_state, InstShaderType::ObstacleGlow); // 0

        // Core: the sides are counter-clockwise from outside, only the outside is visible
        // (Beat Saber: _CullMode back).

        for side in 0..6 {
            let vertex_index = side * 4;
            indexes.extend_from_slice(&[vertex_index, vertex_index + 1, vertex_index + 2, vertex_index, vertex_index + 2, vertex_index + 3]);
        }

        let core_submesh = Submesh::new(glow_index_count, indexes.len() as u32, 0, get_default_primitive_state(), InstShaderType::Obstacle); // 1

        // Create buffers.

        let vertexes: Vec<VertexPosNormal> = VERTEXES.iter().chain(GLOW_VERTEXES.iter()).copied().collect();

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

        let submeshes = Box::from([glow_submesh, core_submesh]);

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormal, submeshes)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // The texture of Beat Saber (ObstacleFakeGlow) or a similar one.

        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            let (sampler, view) = self.models_opt.as_ref().and_then(|models| models.get_texture(OBSTACLE_GLOW_TEXTURE, &output_device)).unwrap_or_else(|| {
                generate_glow_texture().upload(&output_device)
            });

            texture.set_texture(&sampler, &view);
        }

        Obstacle::new(self, handle)
    }
}

// Like ObstacleFakeGlow (600 x 600): glow on both sides of a square at 1/6 and 5/6 (the edges
// of the box), transparent in the middle.
pub fn obstacle_glow_texture() -> TexData {
    generate_glow_texture()
}

fn generate_glow_texture() -> TexData {
    TexData::generate(128, 128, |u, v| {
        let qx = (u - 0.5).abs() - 1.0 / 3.0;
        let qy = (v - 0.5).abs() - 1.0 / 3.0;
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        let d = (outside + inside).abs() * 6.0; // Relative to the half strip.

        (-(d / 0.22).powf(1.3)).exp() * ((1.0 - d) / 0.2).clamp(0.0, 1.0)
    })
}

pub struct Obstacle {
    param: ObstacleParam,
    handle: ModelHandle,
    tint: [f32; 4],
    add: [f32; 4],
    glow_color: [f32; 4],
    inner: RefCell<Inner>,
}

struct Inner {
    scale: (f32, f32, f32),
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    shrink: f32, // Dissolve when the level failed: factor of the width and the height.
}

impl Obstacle {
    fn new(param: ObstacleParam, handle: ModelHandle) -> Self {
        // Colors like Beat Saber's StretchableObstacle (calculated with the sRGB color, set as
        // linear colors).

        let color = param.color.0;
        let srgb = color.map(linear_to_srgb);
        let tint = srgb.map(|c| srgb_to_linear(c + (1.0 - c) * CORE_LERP_TO_WHITE));
        let add = srgb.map(|c| srgb_to_linear(c * CORE_ADD_COLOR));

        Self {
            param,
            handle,
            tint: [tint[0], tint[1], tint[2], CORE_ALPHA],
            add: [add[0], add[1], add[2], 0.0],
            glow_color: [color[0], color[1], color[2], 1.0],
            inner: RefCell::new(Inner {
                scale: (1.0, 1.0, 1.0),
                pos: Vector3::zero(),
                rot: Quaternion::one(),
                shrink: 1.0,
            }),
        }
    }

    // Level failed: the wall dissolves (cutout 0: none, 1: dissolved). Beat Saber's wall shaders
    // (ObstacleCoreLW, ParametricBoxFrameLW, ParametricBoxFakeGlow with ENABLE_CUTOUT) scale the
    // object x and y (width and height, here x and z) by 1 - cutout^2, so the wall shrinks to its
    // center line.
    pub fn set_cutout(&self, cutout: f32) {
        let c = cutout.clamp(0.0, 1.0);
        self.inner.borrow_mut().shrink = 1.0 - c * c;
    }

    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(0, visible);
        self.handle.set_visible(1, visible);
    }

    pub fn set_scale(&self, scale_x: f32, scale_y: f32, scale_z: f32) {
        self.inner.borrow_mut().scale = (scale_x, scale_y, scale_z);
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }

    pub fn set_rot(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot = *rot;
    }

    // Segment a..b (e.g. a saber blade) against the box. None: no intersection, otherwise the
    // point where the segment crosses the surface (None, if the segment is completely inside).
    pub fn intersect_segment(&self, a: &Vector3<f32>, b: &Vector3<f32>) -> Option<Option<(Vector3<f32>, Vector3<f32>)>> {
        let inner = self.inner.borrow();

        if !self.handle.get_visible(0) {
            return None;
        }

        let inv_rot = inner.rot.conjugate();
        let half = [inner.scale.0 * POS, inner.scale.1 * POS, inner.scale.2 * POS];
        let la = inv_rot * (a - inner.pos);
        let lb = inv_rot * (b - inner.pos);
        let d = lb - la;

        let mut t0: f32 = 0.0;
        let mut t1: f32 = 1.0;

        for axis in 0..3 {
            if d[axis].abs() < 1.0e-9 {
                if la[axis].abs() > half[axis] {
                    return None;
                }
            } else {
                let inv = 1.0 / d[axis];
                let mut ta = (-half[axis] - la[axis]) * inv;
                let mut tb = (half[axis] - la[axis]) * inv;

                if ta > tb {
                    std::mem::swap(&mut ta, &mut tb);
                }

                t0 = t0.max(ta);
                t1 = t1.min(tb);

                if t0 > t1 {
                    return None;
                }
            }
        }

        let inside = |p: &Vector3<f32>| (0..3).all(|axis| p[axis].abs() <= half[axis]);

        let t_opt = match (inside(&la), inside(&lb)) {
            (true, true) => None,
            (false, _) => Some(t0),
            (true, false) => Some(t1),
        };

        Some(t_opt.map(|t| {
            let local = la + d * t;
            (a + (b - a) * t, inner.rot * box_face_normal(&local, &half))
        }))
    }

    // Is the point inside the (visible) obstacle? Beat Saber: PlayerHeadAndObstacleInteraction
    // (the head position in the bounds of the obstacle).
    pub fn contains_point(&self, p: &Vector3<f32>) -> bool {
        let inner = self.inner.borrow();

        if !self.handle.get_visible(0) {
            return false;
        }

        let half = [inner.scale.0 * POS, inner.scale.1 * POS, inner.scale.2 * POS];
        let lp = inner.rot.conjugate() * (p - inner.pos);
        (0..3).all(|axis| lp[axis].abs() <= half[axis])
    }

    pub fn calc_box(&self) -> (Vector3<f32>, Vector3<f32>) {
        // Calculate bounding box, left-front-bottom and right-back-top.

        let inner = self.inner.borrow();

        let (min_x, min_y, min_z, max_x, max_y, max_z) = VERTEXES.iter().fold(
            (f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY), 
            |(min_x, min_y, min_z, max_x, max_y, max_z), vertex| {
                let v = inner.pos + inner.rot * Vector3::new(vertex.pos[0] * inner.scale.0, vertex.pos[1] * inner.scale.1, vertex.pos[2] * inner.scale.2);
                (min_x.min(v.x), min_y.min(v.y), min_z.min(v.z), max_x.max(v.x), max_y.max(v.y), max_z.max(v.z))
            }
        );
        
        (Vector3::new(min_x, min_y, min_z), Vector3::new(max_x, max_y, max_z))
    }
}

impl Model for Obstacle {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index < 2);

        let inner = self.inner.borrow();
        inner.pos // TODO: More accurate way of calculating distance from camera.
    }

    fn fill_obstacle(&self, inst_index: u16) -> InstObstacleBuf {
        assert!(inst_index == 1);

        let inner = self.inner.borrow();
        let scale = |size: f32| (size - CORE_OFFSET).max(0.001);
        let f = inner.shrink;
        InstObstacleBuf::fill(&self.tint, &self.add, &Vector3::new((scale(inner.scale.0) * f).max(0.001), scale(inner.scale.1), (scale(inner.scale.2) * f).max(0.001)), &inner.rot, &inner.pos)
    }

    fn fill_fake_glow(&self, inst_index: u16) -> InstFakeGlowBuf {
        assert!(inst_index == 0);

        // Half size of the glow box and the half edge size of the glow.

        let inner = self.inner.borrow();
        let half = |size: f32| (size + GLOW_OFFSET) * 0.5;
        let f = inner.shrink;
        let size = [half(inner.scale.0) * f, half(inner.scale.1), half(inner.scale.2) * f, self.param.edge_size * GLOW_EDGE_SIZE * f];
        InstFakeGlowBuf::fill(&self.glow_color, &size, &inner.rot, &inner.pos)
    }
}

// Outer normal of the face of the box (half extents half, centered) that the point on its surface
// lies on, like Beat Saber's ObstacleSaberSparkleEffectManager.FindBoxSurfaceRotation: the axis
// where |p| - extent is largest, the forward axis first, then up, then the side (Beat Saber z, y,
// x; here y is forward, z up).
pub fn box_face_normal(p: &Vector3<f32>, half: &[f32; 3]) -> Vector3<f32> {
    let d = [p.x.abs() - half[0], p.y.abs() - half[1], p.z.abs() - half[2]];
    let sign = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };

    if d[1] >= d[2] {
        if d[1] >= d[0] {
            Vector3::new(0.0, sign(p.y), 0.0)
        } else {
            Vector3::new(sign(p.x), 0.0, 0.0)
        }
    } else if d[2] >= d[0] {
        Vector3::new(0.0, 0.0, sign(p.z))
    } else {
        Vector3::new(sign(p.x), 0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_normals() {
        let half = [0.5, 1.0, 1.5];
        assert_eq!(box_face_normal(&Vector3::new(0.5, 0.2, 0.3), &half), Vector3::new(1.0, 0.0, 0.0));
        assert_eq!(box_face_normal(&Vector3::new(-0.5, 0.2, 0.3), &half), Vector3::new(-1.0, 0.0, 0.0));
        assert_eq!(box_face_normal(&Vector3::new(0.1, -1.0, 0.3), &half), Vector3::new(0.0, -1.0, 0.0));
        assert_eq!(box_face_normal(&Vector3::new(0.1, 0.2, 1.5), &half), Vector3::new(0.0, 0.0, 1.0));
        // Edge (forward and side face equally far): forward wins like in Beat Saber.
        assert_eq!(box_face_normal(&Vector3::new(0.5, 1.0, 0.0), &half), Vector3::new(0.0, 1.0, 0.0));
    }
}
