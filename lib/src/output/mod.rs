use std::cmp::Reverse;
use std::env;
use std::num::NonZeroU32;

use cgmath::{Matrix, Matrix3, Matrix4, Quaternion, Vector3};
use wgpu::{Adapter, Features, Limits, TextureFormat, TextureView};

mod output_device;
pub use output_device::*;

#[cfg_attr(not(feature = "xr"), allow(dead_code))]
mod saberpose;

#[cfg_attr(not(feature = "xr"), allow(dead_code))]
pub mod fdmpattern;

// Whether a level is played (foveated rendering uses the gameplay level then, otherwise the menu
// level, like Beat Saber's foveatedRenderingGameplay / foveatedRenderingMenu).
pub static GAMEPLAY_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Rotation of the head in game space (head frame: x right, y forward, z up) from the view matrix
// of the head (game space -> OpenXR head space: x right, y up, -z forward).
pub fn head_rot_of_head_m(head_m: &Matrix4<f32>) -> Quaternion<f32> {
    let m = Matrix3::from_cols(head_m.x.truncate(), head_m.y.truncate(), head_m.z.truncate());
    // OpenXR head space -> rsaber head frame: (x, y, z) -> (x, -z, y).
    let c = Matrix3::new(
        1.0, 0.0, 0.0,
        0.0, 0.0, 1.0,
        0.0, -1.0, 0.0,
    );
    Quaternion::from((c * m).transpose())
}

#[cfg(test)]
mod head_rot_tests {
    use super::*;
    use cgmath::{Deg, InnerSpace, Rotation3};

    // Game -> OpenXR (the matrix of xr.rs).
    fn my_to_openxr() -> Matrix4<f32> {
        Matrix4::new(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0)
    }

    #[test]
    fn head_rotation() {
        // Looking forward: no rotation.
        let q = head_rot_of_head_m(&my_to_openxr());
        assert!((q * Vector3::unit_y() - Vector3::unit_y()).magnitude() < 1e-5);
        assert!((q * Vector3::unit_z() - Vector3::unit_z()).magnitude() < 1e-5);

        // Head turned by 90 degrees to the left (around the game z axis): the view matrix has the
        // inverse rotation; forward becomes -x.
        let turn = Quaternion::from_angle_z(Deg(90.0));
        let head_m = my_to_openxr() * Matrix4::from(turn).transpose();
        let q = head_rot_of_head_m(&head_m);
        assert!((q * Vector3::unit_y() - Vector3::new(-1.0, 0.0, 0.0)).magnitude() < 1e-5, "{:?}", q * Vector3::unit_y());
    }
}

pub fn set_gameplay_active(active: bool) {
    GAMEPLAY_ACTIVE.store(active, std::sync::atomic::Ordering::Relaxed);
}

cfg_select! {
    feature = "window" => {
        mod window;
        pub use window::{WindowBegin, WindowOutput};
    },
    _ => {},
}

cfg_select! {
    feature = "xr" => {
        mod xr;
        mod xrfdm;
        pub use xr::XROutput;
    },
    _ => {},
}

const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
const NEAR_Z: f32 = 0.1;
const FAR_Z: f32 = 100.0;
const MAX_SAMPLE_COUNT: u32 = 4;
const ENV_MSAA: &str = "RSABER_MSAA"; // Upper limit for MSAA sample count, e.g. "2" (1 = MSAA off).

pub type ViewMat = [[f32; 4]; 4];

pub struct OutputInfo {
    color_format: TextureFormat,
    depth_format: TextureFormat,
    sample_count: u32,
    view_len: u32,
    diags: Vec<String>,
}

impl OutputInfo {
    fn new(color_format: TextureFormat, depth_format: TextureFormat, sample_count: u32, view_len: u32, diags: Vec<String>) -> Self {
        assert!(sample_count > 0);
        assert!(view_len > 0);

        Self {
            color_format,
            depth_format,
            sample_count,
            view_len,
            diags,
        }
    }

    // Device without a GPU (wgpu's noop backend), with the features, limits and formats of the XR
    // output: wgpu validates everything like on the headset, nothing is drawn.
    #[cfg(test)]
    pub fn new_noop_device() -> (wgpu::Device, wgpu::Queue, OutputDeviceRc) {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
        instance_desc.backends = wgpu::Backends::NOOP;
        instance_desc.backend_options.noop.enable = true;
        let instance = wgpu::Instance::new(instance_desc);

        let adapter = runtime.block_on(instance.request_adapter(&Default::default())).expect("Unable to request adapter");
        let (device, queue) = runtime.block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: get_default_features() | Features::MULTIVIEW | Features::MULTISAMPLE_ARRAY,
            required_limits: Limits { max_multiview_view_count: 2, ..get_default_limits(&adapter.limits()) },
            ..Default::default()
        })).expect("Unable to request device");

        let output_info = Self::new(TextureFormat::Rgba8UnormSrgb, DEPTH_FORMAT, MAX_SAMPLE_COUNT, 2, Vec::new());
        let output_device = std::rc::Rc::new(OutputDevice::new(&device, &queue, output_info));
        (device, queue, output_device)
    }

    pub fn get_color_format(&self) -> TextureFormat {
        // Swapchain texture format.

        self.color_format
    }

    pub fn get_depth_format(&self) -> TextureFormat {
        // Depth-buffer format.

        self.depth_format
    }

    pub fn get_sample_count(&self) -> u32 {
        // Sample count for MSAA.

        self.sample_count
    }

    pub fn get_view_len(&self) -> u32 {
        // Number of views:
        // - For non-stereo rendering, it is 1.
        // - For stereo (multiview) rendering, it is 2.

        self.view_len
    }

    pub fn get_view_mask(&self) -> Option<NonZeroU32> {
        NonZeroU32::new(if self.view_len == 1 { 0 } else { (1 << self.view_len) - 1 })
    }

    pub fn get_diags(&self) -> &[String] {
        &self.diags
    }
}

pub trait Frame {
    // Get current swapchain texture.
    fn get_color_view(&self) -> &TextureView;

    // Get camera position.
    fn get_cam_pos(&self) -> &Vector3<f32>; // TODO: For stereo rendering, is a single cam_pos (used for lighting calcs) sufficient?

    // Get view matrix.
    fn get_view_m(&self) -> &[u8];

    // Get head matrix: world -> view space of the head (center between the eyes),
    // right-handed with -z forward.
    fn get_head_m(&self) -> &Matrix4<f32>;

    // Frame rendering has been finished.
    fn end(self);
}

fn get_default_features() -> Features {
    Features::default() |
    Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING |
    Features::TEXTURE_BINDING_ARRAY |
    Features::TIMESTAMP_QUERY |
    Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
}

// Windows (textures of the UI) of a scene, all of them are in one binding array (see InstWindow). A
// level has 16 flying texts, the HUD with 14 windows, the performance display and the pause menu.
const MAX_WINDOWS: u32 = 64;

fn get_default_limits(adapter_limits: &Limits) -> Limits {
    // These are arbitrary limits, change them if needed. wgpu ends the application with an error,
    // if a scene needs more (checked by headless.rs).

    Limits {
        max_binding_array_elements_per_shader_stage: MAX_WINDOWS.min(adapter_limits.max_binding_array_elements_per_shader_stage),
        max_binding_array_sampler_elements_per_shader_stage: 16.min(adapter_limits.max_binding_array_sampler_elements_per_shader_stage),
        ..Default::default()
    }
}

fn get_sample_count(adapter: &Adapter, color_format: TextureFormat) -> u32 {
    // MSAA is cheap on tile based GPUs (e.g. Adreno), since the multisampled attachments are
    // resolved on-chip. Still, it can be lowered with RSABER_MSAA to trade quality for GPU time.

    // Upper limit: RSABER_MSAA or the setting "Kantenglättung" (like Beat Saber's
    // antiAliasingLevel, 4 on standalone headsets).
    let max_sample_count = env::var(ENV_MSAA).ok().and_then(|value| value.trim().parse::<u32>().ok()).filter(|count| *count > 0)
        .unwrap_or_else(|| crate::settings::Settings::get().antialiasing.clamp(1, MAX_SAMPLE_COUNT));

    let mut sample_counts = adapter.get_texture_format_features(color_format).flags.supported_sample_counts();
    sample_counts.sort_unstable_by_key(|count| Reverse(*count));

    sample_counts.into_iter().find(|count| *count <= max_sample_count).unwrap_or(1)
}
