use std::cell::RefCell;

use cgmath::{InnerSpace, One, Quaternion, Vector3, Zero};
use wgpu::{BufferUsages, FilterMode, TextureFormat};
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{InstShaderImplType, InstShaderType, InstWindowBuf, Mesh, Model, ModelFactory, ModelHandle, SamplerId, Submesh, TextureId, VertexPos, VertexShaderType, SABER_DIR, get_default_primitive_state};
use crate::scene::ScenePose;
use crate::ui::{UIEvent, UIManagerRc, UIWindow};
use crate::ui::slintimpl;

const SIZE: f32 = 0.5;
const SEGMENTS: usize = 32;

pub struct WindowParam<F> {
    width: u32,
    height: u32,
    func: F,
}

impl<F: FnOnce() -> C + Send + 'static, C: slintimpl::ComponentHandle + 'static> WindowParam<F> {
    pub fn new(width: u32, height: u32, func: F) -> Self {
        assert!(width > 0 && height > 0);

        Self {
            width,
            height,
            func,
        }
    }    
}

impl<F: FnOnce() -> C + Send + 'static, C: slintimpl::ComponentHandle + 'static> ModelFactory for WindowParam<F> {
    type Model = Window;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // We don't have .obj file for window, calculate mesh.

        // A strip of columns, so that curved windows (see p_window.wgsl) can be bent.

        let mut vertexes = Vec::with_capacity((SEGMENTS + 1) * 2);
        for i in 0..=SEGMENTS {
            let x = -SIZE + 2.0 * SIZE * i as f32 / SEGMENTS as f32;
            vertexes.push(VertexPos { pos: [x, 0.0, -SIZE] });
            vertexes.push(VertexPos { pos: [x, 0.0, SIZE] });
        }

        let mut indexes: Vec<u16> = Vec::with_capacity(SEGMENTS * 6);
        for i in 0..SEGMENTS as u16 {
            let b = i * 2;
            indexes.extend_from_slice(&[b, b + 2, b + 1, b + 2, b + 3, b + 1]);
        }

        let submesh = Submesh::new(0, indexes.len() as u32, 0, get_default_primitive_state(), InstShaderType::Window); // 0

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

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], ui_manager: UIManagerRc) -> Self::Model {
        Window::new(self, handle, output_device, inst_sh_impls, ui_manager)
    }
}

pub struct Window {
    handle: ModelHandle,
    sampler_id: SamplerId,
    texture_id: TextureId,
    ui_window: UIWindow,
    width_px: u32,
    inner: RefCell<Inner>,
}

struct Inner {
    scale: (f32, f32),
    opacity: f32,
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    curve_radius: f32,
    fog_background: bool,
    shown_opt: Option<std::time::Instant>, // Start of the present transition (set_visible_animated).
    hidden_opt: Option<std::time::Instant>, // Start of the dismiss transition (set_visible_animated).
    direction: f32, // moveOffsetMultiplier of the transition (1: forward, -1: back).
}

// Present transition of Beat Saber's view controllers (HMUI.ViewControllerTransitionHelpers:
// DoHorizontalTransition, AnimationCoroutine): 0.4 s, Easing.OutQuart, the canvas alpha goes from
// 0 to 1 and the view moves in from 2 UI units (moveOffset = 2 x moveOffsetMultiplier) on its x axis.
pub const PRESENT_TRANSITION_DURATION: f32 = 0.4;
pub const PRESENT_TRANSITION_OFFSET: f32 = 2.0; // [UI units]

// Dismissing (DoHorizontalTransition, toDismissViewController): at the same time and with the same
// easing the alpha goes from its value to 0 (Mathf.Lerp(baseCanvasGroupAlpha, 0, t)) and the view
// moves out by -moveOffset x t; then the view is deactivated (ImmediateTransition).
//
// DoPresentTransition uses the moveOffsetMultiplier 1, DoDismissTransition (going back) -1: the
// views move in the other direction.

fn present_offset(direction: f32) -> f32 {
    PRESENT_TRANSITION_OFFSET * direction // [UI units] moveOffset
}

pub fn present_transition(elapsed: f32) -> f32 {
    let t = (elapsed / PRESENT_TRANSITION_DURATION).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(4) // Easing.OutQuart
}

impl Window {
    fn new<F: FnOnce() -> C + Send + 'static, C: slintimpl::ComponentHandle + 'static>(param: WindowParam<F>, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], ui_manager: UIManagerRc) -> Self {
        let inst_window = if let InstShaderImplType::Window(inst_window) = &mut inst_sh_impls[0] {
            inst_window
        } else {
            panic!("Shader mismatch");
        };

        let width = param.width;
        let height = param.height;

        let sampler = output_device.create_sampler(&OutputSamplerDesc {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let sampler_id = inst_window.add_sampler(&sampler);

        let texture = output_device.create_texture(width, height, 1, 1, TextureFormat::Rgba8UnormSrgb);
        let texture_id = inst_window.add_texture(&texture.create_view(&Default::default()));

        let ui_window = ui_manager.create_window(width, height, param.func, texture);

        Self {
            handle,
            sampler_id,
            texture_id,
            ui_window,
            width_px: width,
            inner: RefCell::new(Inner {
                scale: (1.0, 1.0),
                opacity: 1.0,
                pos: Vector3::zero(),
                rot: Quaternion::one(),
                curve_radius: 0.0,
                fog_background: false,
                shown_opt: None,
                hidden_opt: None,
                direction: 1.0,
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.inner.borrow_mut().hidden_opt = None;
        self.handle.set_visible(0, visible);
    }

    // Like set_visible(), but like a Beat Saber view controller a window that becomes visible
    // fades and moves in, a window that is hidden fades and moves out (present and dismiss
    // transitions, see present_transition()). A window that is moving out gets no input.
    pub fn set_visible_animated(&self, visible: bool) {
        self.set_visible_direction(visible, 1.0);
    }

    // Going back (DismissViewController, DismissFlowCoordinator): the other direction.
    pub fn set_visible_back(&self, visible: bool) {
        self.set_visible_direction(visible, -1.0);
    }

    fn set_visible_direction(&self, visible: bool, direction: f32) {
        self.finish_hide();
        if visible != self.is_visible() {
            self.inner.borrow_mut().direction = direction;
        }
        if visible {
            if !self.is_visible() {
                self.inner.borrow_mut().shown_opt = Some(std::time::Instant::now());
            }
            self.set_visible(true);
        } else if self.is_visible() {
            self.inner.borrow_mut().hidden_opt = Some(std::time::Instant::now());
        }
    }

    // Hides the window when its dismiss transition is over (called with every pointer update).
    fn finish_hide(&self) {
        let done = self.inner.borrow().hidden_opt.is_some_and(|hidden| hidden.elapsed().as_secs_f32() >= PRESENT_TRANSITION_DURATION);
        if done {
            self.set_visible(false);
        }
    }

    // Visible and not moving out.
    pub fn is_visible(&self) -> bool {
        self.handle.get_visible(0) && self.inner.borrow().hidden_opt.is_none()
    }

    pub fn set_scale(&self, scale_x: f32, scale_z: f32) {
        self.inner.borrow_mut().scale = (scale_x, scale_z);
    }

    // Opacity 0..1 (e.g. for fading flying texts).
    pub fn set_opacity(&self, opacity: f32) {
        self.inner.borrow_mut().opacity = opacity.clamp(0.0, 1.0);
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }

    pub fn set_rot(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot = *rot;
    }

    // Bends the window on a cylinder of the radius (m) like Beat Saber's curved screens; the
    // edges come toward the viewer. 0: flat.
    pub fn set_curve_radius(&self, radius: f32) {
        self.inner.borrow_mut().curve_radius = radius.max(0.0);
    }

    // The black background of the window shows the bloom fog behind it (Beat Saber: the UI material
    // UIFogBG, e.g. of the keyboard).
    pub fn set_fog_background(&self, fog_background: bool) {
        self.inner.borrow_mut().fog_background = fog_background;
    }

    pub fn intersect(&self, pose: &dyn ScenePose) -> Option<(f32, f32, f32)> { // TODO: introduce struct for return type?
        // Test for visibility.

        self.finish_hide();
        if !self.is_visible() {
            return None;
        }

        // Calculate line-plane intersection, see https://en.wikipedia.org/wiki/Line%E2%80%93plane_intersection .

        let inner = self.inner.borrow();

        // 1) Check if the pose is pointing to the window facing toward us.

        let l = pose.get_rot() * SABER_DIR.normalize();
        let n = inner.rot * Vector3::new(0.0, -1.0, 0.0);

        let ln_dot = cgmath::dot(l, n);
        if ln_dot >= 0.0 && inner.curve_radius <= 0.0 {
            return None;
        }

        let (scale_x, scale_z) = inner.scale;
        let r = inner.curve_radius;

        if r > 0.0 {
            // Curved window: intersect with the cylinder (axis Z through (0, -r) in window
            // space, see p_window.wgsl).

            let inv = inner.rot.conjugate();
            let o = inv * (pose.get_pos() - inner.pos);
            let dir = inv * l;

            let (cx, cy) = (0.0_f32, -r);
            let (ox, oy) = (o.x - cx, o.y - cy);
            let a = dir.x * dir.x + dir.y * dir.y;
            if a <= 1e-8 {
                return None;
            }
            let b = 2.0 * (ox * dir.x + oy * dir.y);
            let c = ox * ox + oy * oy - r * r;
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return None;
            }
            let sq = disc.sqrt();

            // The window is the part of the cylinder in front (cos > 0); from inside the
            // cylinder that is the far intersection.
            for d in [(-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a)] {
                if d <= 0.0 {
                    continue;
                }
                let p = o + dir * d;
                let (px, py) = (p.x - cx, p.y - cy);
                if py <= 0.0 {
                    continue;
                }
                let s = px.atan2(py) * r + scale_x / 2.0;
                let z = p.z + scale_z / 2.0;
                if (0.0..scale_x).contains(&s) && (0.0..scale_z).contains(&z) {
                    return Some((d, s / scale_x, 1.0 - z / scale_z));
                }
            }

            return None;
        }

        // 2) Calculate distance.

        let p0 = &inner.pos;
        let l0 = pose.get_pos();

        let d = cgmath::dot(p0 - l0, n) / ln_dot;
        if d <= 0.0 {
            return None;
        }

        // 3) Calculate intersection point on XZ plane.

        let p = l0 + l * d;
        let p = inner.rot.conjugate() * (p - p0) + Vector3::new(scale_x / 2.0, 0.0, scale_z / 2.0); // p - p0: apply inverse transformation of p0 to p.
        let (p_x, p_z) = (p.x, p.z);

        // 4) Do AABB test.

        if (0.0..scale_x).contains(&p_x) && (0.0..scale_z).contains(&p_z) {
            Some((d, p_x / scale_x, 1.0 - p_z / scale_z))
        } else {
            None
        }
    }

    pub fn as_weak<C: slintimpl::ComponentHandle + 'static>(&self) -> slintimpl::Weak<C> {
        self.ui_window.as_weak()
    }

    pub fn handle_event(&self, event: UIEvent) {
        self.ui_window.handle_event(event);
    }
}

impl Model for Window {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);

        self.inner.borrow().pos
    }

    fn fill_window(&self, inst_index: u16) -> InstWindowBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        // The window is flat (y = 0), so the y scale carries the opacity to the shader.

        let px_size = inner.scale.0 / self.width_px.max(1) as f32;
        let (opacity, pos) = match (inner.hidden_opt, inner.shown_opt) {
            (Some(hidden), _) => {
                let p = present_transition(hidden.elapsed().as_secs_f32());
                let offset = inner.rot * Vector3::new(-present_offset(inner.direction) * 10.0 * px_size * p, 0.0, 0.0);
                (inner.opacity * (1.0 - p), inner.pos + offset)
            },
            (None, Some(shown)) => {
                let p = present_transition(shown.elapsed().as_secs_f32());
                // 2 UI units = 2 x 10 px of the window texture along the window's x axis.
                let offset = inner.rot * Vector3::new(present_offset(inner.direction) * 10.0 * px_size * (1.0 - p), 0.0, 0.0);
                (inner.opacity * p, inner.pos + offset)
            },
            (None, None) => (inner.opacity, inner.pos),
        };

        InstWindowBuf::fill(self.sampler_id, self.texture_id, &Vector3::new(inner.scale.0, opacity, inner.scale.1), &inner.rot, &pos, inner.curve_radius, inner.fog_background)
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    #[test]
    fn present_transition_like_beat_saber() {
        assert_eq!(present_transition(0.0), 0.0);
        assert!((present_transition(0.2) - (1.0 - 0.5f32.powi(4))).abs() < 1.0e-6); // OutQuart at half time.
        assert_eq!(present_transition(0.4), 1.0);
        assert_eq!(present_transition(1.0), 1.0);
    }

    #[test]
    fn dismiss_moves_back() {
        assert_eq!(present_offset(1.0), 2.0);
        assert_eq!(present_offset(-1.0), -2.0);
    }
}
