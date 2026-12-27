use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::env;
use std::ffi::CString;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ash::vk::Handle;
use cgmath::{Angle, Deg, Matrix4, Quaternion, Rad, Rotation3, SquareMatrix, Vector2, Vector3, Zero};
use wgpu::{DeviceDescriptor, Extent3d, Features, Instance, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView};

#[cfg(target_os = "android")]
use android_activity::AndroidApp;

use crate::{APP_NAME, APP_VERSION_MAJOR, APP_VERSION_MINOR, APP_VERSION_PATCH, Main};
use crate::scene::{SceneInput, ScenePose, ScenePoseScroll};
use crate::output::saberpose::{ControllerKind, saber_pose};
use crate::output::fdmpattern::{self, FoveationLevel};
use crate::output::xrfdm::{FdmChoice, FdmSupport, Foveation};
use crate::output::{DEPTH_FORMAT, NEAR_Z, FAR_Z, Frame, OutputDevice, OutputDeviceRc, OutputInfo, ViewMat, get_default_features, get_default_limits, get_sample_count};

type OutputViewMat = [ViewMat; 2];

const XR_VALVE_FRAME_CONTROLLER_INTERACTION_EXTENSION_NAME: &[u8] = b"XR_VALVE_frame_controller_interaction\0"; // See https://partner.steamgames.com/doc/steamframe/engines/custom .

const VALVE_VENDOR_ID: u32 = 10462; // 0x28de
const MAX_DISPLAY_LEAD_NS: i64 = 100_000_000; // Upper bound for (predicted display time - now), to reject bogus values.

// Analog trigger thresholds: selecting works with a half pressed trigger.
const TRIGGER_PRESS: f32 = 0.35;
const TRIGGER_RELEASE: f32 = 0.2;

// Environment variables to tune the output without recompiling:
// - RSABER_RESOLUTION: render size per eye, e.g. "2160x2160".
// - RSABER_REFRESH_RATE: requested display refresh rate [Hz], e.g. "120" (only if the runtime allows switching).
const ENV_RESOLUTION: &str = "RSABER_RESOLUTION";
const ENV_SABER_POSE: &str = "RSABER_SABER_POSE"; // "aim": older rsaber saber pose (aim pose, 45 degrees).
const ENV_REFRESH_RATE: &str = "RSABER_REFRESH_RATE";
const ENV_FOVEATION: &str = "RSABER_FOVEATION"; // "0": no foveated rendering, "own": own density maps (not the runtime's).

const WGPU_FORMATS: [TextureFormat; 2] = [TextureFormat::Bgra8UnormSrgb, TextureFormat::Rgba8UnormSrgb];
const NOTRUNNING_SLEEP: f32 = 0.1; // [s]
const MY_TO_OPENXR_M: Matrix4<f32> = Matrix4::new( // my -> openxr
    1.0, 0.0, 0.0, 0.0,
    0.0, 0.0, -1.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 0.0, 1.0
);
const SCROLL_SPEED: f32 = 1000.0; // [pixels/s]

pub struct XROutput {
    color_views: Box<[TextureView]>,
    width: u32,
    height: u32,
    xr_session: openxr::Session<openxr::Vulkan>,
    output_device: OutputDeviceRc,
    inner: RefCell<Inner>,
    xr_space: openxr::Space,
    xr_action_set: openxr::ActionSet,
    xr_left_space: openxr::Space,
    xr_right_space: openxr::Space,
    xr_left_click: openxr::Action<bool>,
    xr_right_click: openxr::Action<bool>,
    xr_left_trigger: openxr::Action<f32>,
    xr_right_trigger: openxr::Action<f32>,
    xr_trigger_pressed: Cell<(bool, bool)>, // Trigger state with hysteresis (left, right).
    xr_pause: openxr::Action<bool>,
    xr_left_scroll: XRScroll,
    xr_right_scroll: XRScroll,
    xr_left_haptic: openxr::Action<openxr::Haptic>,
    xr_right_haptic: openxr::Action<openxr::Haptic>,
    xr_time_conv: bool, // Is xr_inst.now() usable? See calc_display_instant().
    xr_inst: openxr::Instance,
    legacy_pose: bool,
    profile_kinds: [(openxr::Path, ControllerKind); 3],
    hand_paths: [openxr::Path; 2],
    // Foveated rendering (see xrfdm.rs).
    wgpu_device: wgpu::Device,
    swapchain_images: Vec<ash::vk::Image>,
    foveation: RefCell<Option<Foveation>>,
    fb_profiles: Vec<openxr::FoveationProfileFB>, // Runtime maps: profile per level (Off .. HighTop).
    fb_level: Cell<Option<FoveationLevel>>, // Level of the runtime maps that is set.
    xr_eye_gaze: Option<(openxr::Action<openxr::Posef>, openxr::Space)>,
}

struct Inner {
    state: State,
    event_buf: openxr::EventDataBuffer,
    origin_opt: Option<Origin>,
    prev_ts_opt: Option<Instant>,
    xr_waiter: openxr::FrameWaiter,
    xr_stream: openxr::FrameStream<openxr::Vulkan>,
    xr_swapchain: openxr::Swapchain<openxr::Vulkan>,
    exit_requested: bool, // xrRequestExitSession called (quit from the main menu).
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Stopped,
    Ready,
    Visible,
    Focused,
    Exit,
}

struct Origin {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
}

impl Origin {
    // The origin moved and rotated by the room adjustment of the settings (Beat Saber:
    // "Raum anpassen", room center and rotation of the play space).
    fn adjusted(&self, play_space: &crate::settings::PlaySpace) -> Origin {
        let [x, y, z] = play_space.room_center;

        Origin {
            pos: self.pos + self.rot * Vector3::new(x, y, z),
            rot: self.rot * Quaternion::from_angle_z(Deg(play_space.room_rotation)),
        }
    }
}

#[expect(clippy::large_enum_variant)]
enum Begin<'a> {
    NoRender,
    Frame((XRFrame<'a>, Option<XRPose>, Option<XRPose>, Option<Instant>)),
}

struct XRScroll {
    x: openxr::Action<f32>,
    y: openxr::Action<f32>,
}

#[expect(non_camel_case_types)]
enum XRHardware {
    Generic,
    Oculus_Quest2,
    Sony_PlayStationVR2,
    Valve_SteamFrame,
}

impl XRHardware {
    fn get_name(&self) -> &'static str {
        match self {
            Self::Generic => "Generic",
            Self::Oculus_Quest2 => "Meta Quest 2",
            Self::Sony_PlayStationVR2 => "Sony PlayStation VR2",
            Self::Valve_SteamFrame => "Valve Steam Frame",
        }
    }
}

impl XROutput {
    pub fn new<T: openxr::PlatformInfo>(xr_entry: openxr::Entry, xr_platform_info: &T) -> Self {
        // This code is based on:
        // - https://openxr-tutorial.com/index.html
        // - https://github.com/rust-mobile/rust-android-examples/blob/main/na-openxr-wgpu/src/lib.rs
        // - https://github.com/philpax/wgpu-openxr-example
        // Foveated rendering (also eye tracked): see xrfdm.rs.

        let app_version_major: u8 = APP_VERSION_MAJOR.parse().unwrap();
        let app_version_minor: u8 = APP_VERSION_MINOR.parse().unwrap();
        let app_version_patch: u8 = APP_VERSION_PATCH.parse().unwrap();

        let app_version = (app_version_major as u32) << 24 | (app_version_minor as u32) << 16 | app_version_patch as u32;

        let wgpu_hal_flags = wgpu::InstanceFlags::default();

        // Use fullly qualified names for Vulkan/OpenXR, since they have
        // similar named structs.

        // Load Vulkan.

        let vk_entry = unsafe { ash::Entry::load() }.expect("Unable to load Vulkan");
        let drop_guard = Arc::new(Mutex::new(DropGuard::new(vk_entry.clone())));

        // Create OpenXR instance:
        // - Don't let OpenXR to create vulkan instance and device (khr_vulkan_enable2).
        // - Instead, we create it manually (khr_vulkan_enable), since we need to tell
        //   wgpu which extensions are actually enabled.
        
        let xr_app_info = openxr::ApplicationInfo {
            application_name: APP_NAME,
            application_version: app_version,
            engine_name: APP_NAME,
            engine_version: app_version,
            ..Default::default()
        };

        let xr_ext_avail = xr_entry.enumerate_extensions().expect("Unable to query OpenXR extensions");

        // Foveated rendering: which ways does the runtime offer (for the diagnostics, see below)?
        // rsaber attaches fragment density maps to its render passes with a patched wgpu-hal
        // (see xrfdm.rs): the runtime's maps (XR_FB_foveation_vulkan) or its own maps, the
        // Steam Frame runtime may also inject maps with its Vulkan layer (fdm_injection).
        let xr_foveation: Vec<&str> = [
            (xr_ext_avail.fb_foveation, "XR_FB_foveation"),
            (xr_ext_avail.fb_foveation_vulkan, "XR_FB_foveation_vulkan"),
            (xr_ext_avail.meta_foveation_eye_tracked, "XR_META_foveation_eye_tracked"),
            (xr_ext_avail.varjo_foveated_rendering, "XR_VARJO_foveated_rendering"),
            (xr_ext_avail.htc_foveation, "XR_HTC_foveation"),
            (xr_ext_avail.ext_eye_gaze_interaction, "XR_EXT_eye_gaze_interaction"),
        ].into_iter().filter_map(|(avail, name)| avail.then_some(name)).collect();

        let mut xr_ext = openxr::ExtensionSet::default();
        xr_ext.khr_vulkan_enable = true;

        if xr_ext_avail.fb_display_refresh_rate {
            xr_ext.fb_display_refresh_rate = true;
        }

        // Foveated rendering: the runtime's fragment density maps (if offered) and eye gaze.

        let foveation_env = env::var(ENV_FOVEATION).unwrap_or_default();
        let foveation_wanted = foveation_env.trim() != "0";
        let fb_foveation = foveation_wanted && foveation_env.trim() != "own" && xr_ext_avail.fb_foveation && xr_ext_avail.fb_foveation_vulkan && xr_ext_avail.fb_swapchain_update_state;

        if fb_foveation {
            xr_ext.fb_foveation = true;
            xr_ext.fb_foveation_vulkan = true;
            xr_ext.fb_swapchain_update_state = true;
        }

        if foveation_wanted && xr_ext_avail.ext_eye_gaze_interaction {
            xr_ext.ext_eye_gaze_interaction = true;
        }

        // Used to request sustained high CPU/GPU clock levels, see below.

        if xr_ext_avail.ext_performance_settings {
            xr_ext.ext_performance_settings = true;
        }

        // Used to convert OpenXR time to system time, see calc_display_instant().

        cfg_select! {
            target_os = "windows" => {
                let xr_time_conv = xr_ext_avail.khr_win32_convert_performance_counter_time;
                xr_ext.khr_win32_convert_performance_counter_time = xr_time_conv;
            },
            _ => {
                let xr_time_conv = xr_ext_avail.khr_convert_timespec_time;
                xr_ext.khr_convert_timespec_time = xr_time_conv;
            },
        }

        // For the time being, OpenXR rust binding doesn't support Steam Frame interaction
        // profile extension natively, so we have to use ExtensionSet->other.
        // TODO: On openxr upgrade, check if it is supporting extension.

        if let Some(ext_name) = xr_ext_avail.other.iter().find(|ext_name| *ext_name == XR_VALVE_FRAME_CONTROLLER_INTERACTION_EXTENSION_NAME) {
            xr_ext.other.push(ext_name.to_vec());
        }

        #[cfg(target_os = "android")]
        {
            xr_ext.khr_android_create_instance = true;
        }

        let xr_inst = xr_entry.create_instance(&xr_app_info, &xr_ext, &[], xr_platform_info).expect("Unable to create OpenXR instance");
        let xr_system = xr_inst.system(openxr::FormFactor::HEAD_MOUNTED_DISPLAY).expect("OpenXR system() failed, make sure the headset is connected");

        // TODO: Use array/hashmap to search for tweaks.
        let xr_system_prop = xr_inst.system_properties(xr_system).expect("OpenXR system_properties() failed");
        let xr_hardware = if xr_system_prop.vendor_id == 10291 && xr_system_prop.system_name == "Oculus Quest2" {
            XRHardware::Oculus_Quest2
        } else if xr_system_prop.vendor_id == VALVE_VENDOR_ID && xr_system_prop.system_name == "SteamVR/OpenXR : playstation_vr2" {
            XRHardware::Sony_PlayStationVR2
        } else if xr_system_prop.vendor_id == VALVE_VENDOR_ID && (xr_system_prop.system_name.to_lowercase().contains("frame") || cfg!(target_arch = "aarch64")) {
            // The system name reported on Steam Frame is not documented, so in addition treat
            // SteamVR on arm64 (= running standalone on the headset) as Steam Frame.

            XRHardware::Valve_SteamFrame
        } else {
            XRHardware::Generic
        };

        // Check Vulkan/OpenXR compatibility.

        let xr_gfx_req = xr_inst.graphics_requirements::<openxr::Vulkan>(xr_system).expect("OpenXR graphics_requirements() failed");
        let vk_version = unsafe { vk_entry.try_enumerate_instance_version() }.expect("Vulkan try_enumerate_instance_version() failed").unwrap_or(ash::vk::API_VERSION_1_0);
        let vk_version_conv = openxr::Version::new(ash::vk::api_version_major(vk_version).try_into().unwrap(), ash::vk::api_version_minor(vk_version).try_into().unwrap(), ash::vk::api_version_patch(vk_version));

        // TODO: versions on my system: vk_version_conv = 1.4.309, xr_gfx_req.max_api_version_supported = 1.2.0
        // So at the moment, don't check for max_api_version_supported.

        if vk_version_conv < xr_gfx_req.min_api_version_supported {
            panic!("Vulkan version {} mismatch, OpenXR min supported version = {}", vk_version_conv, xr_gfx_req.min_api_version_supported);
        }

        // Create Vulkan instance:
        // - Query wgpu required extensions.
        // - Query OpenXR required extensions.

        let vk_app_name = CString::new(APP_NAME).unwrap();

        let vk_app_info = ash::vk::ApplicationInfo::default()
            .application_name(&vk_app_name)
            .application_version(app_version)
            .engine_name(&vk_app_name)
            .engine_version(app_version);

        let wgpu_exts = wgpu::hal::vulkan::Instance::desired_extensions(&vk_entry, vk_version, wgpu_hal_flags).expect("wgpu desired_extensions() failed").into_iter().map(|s| s.to_str().unwrap());
        let xr_exts_str = xr_inst.vulkan_legacy_instance_extensions(xr_system).expect("OpenXR vulkan_legacy_instance_extensions() failed");
        let xr_exts = xr_exts_str.split_ascii_whitespace();

        let exts: HashSet<_> = HashSet::from_iter(wgpu_exts.chain(xr_exts)); // Deduplicate.
        let exts_c: Box<[_]> = exts.into_iter().map(|s| CString::new(s).unwrap()).collect();
        let exts_c_ptr: Box<[_]> = exts_c.iter().map(|s| s.as_ptr()).collect();

        let vk_inst_create_info = ash::vk::InstanceCreateInfo::default()
            .application_info(&vk_app_info)
            .enabled_extension_names(&exts_c_ptr);

        let vk_inst = unsafe { vk_entry.create_instance(&vk_inst_create_info, None) }.expect("Unable to create Vulkan instance");
        drop_guard.lock().unwrap().set_vk_inst(vk_inst.clone());

        // Get suitable Vulkan physical device.

        let vk_phys_dev_handle = unsafe { xr_inst.vulkan_graphics_device(xr_system, vk_inst.handle().as_raw() as _) }.expect("OpenXR vulkan_graphics_device() failed");
        let vk_phys_dev = ash::vk::PhysicalDevice::from_raw(vk_phys_dev_handle as _);

        // Fragment density maps of the Vulkan driver and foveation layers (diagnostics).
        let vk_fdm = unsafe { vk_inst.enumerate_device_extension_properties(vk_phys_dev) }.map(|props| props.iter().any(|prop| prop.extension_name_as_c_str().is_ok_and(|name| name == ash::ext::fragment_density_map::NAME))).unwrap_or(false);
        let fdm_support = if foveation_wanted { FdmSupport::query(&vk_inst, vk_phys_dev) } else { Err("ausgeschaltet (RSABER_FOVEATION=0)") };
        let vk_fovea_layers: Vec<String> = unsafe { vk_entry.enumerate_instance_layer_properties() }.unwrap_or_default().iter()
            .filter_map(|prop| prop.layer_name_as_c_str().ok().map(|name| name.to_string_lossy().into_owned()))
            .filter(|name| { let name = name.to_lowercase(); name.contains("fdm") || name.contains("fovea") || name.contains("density") })
            .collect();

        // Find graphics queue.

        let vk_queue_families = unsafe { vk_inst.get_physical_device_queue_family_properties(vk_phys_dev) };
        let vk_queue_family_index = vk_queue_families
            .into_iter()
            .enumerate()
            .find_map(|(family_index, family)| {
                if family.queue_flags.contains(ash::vk::QueueFlags::GRAPHICS) {
                    Some(family_index.try_into().unwrap())
                } else {
                    None
                }
            })
            .expect("Unable to find suitable graphics queue");

        let vk_queue_create_info = ash::vk::DeviceQueueCreateInfo::default()
            .queue_family_index(vk_queue_family_index)
            .queue_priorities(&[1.0]);
        let vk_queue_create_infos = [vk_queue_create_info];

        // Init wgpu.

        let wgpu_hal_exts: Vec<_> = exts_c.into_iter().map(|s| Box::leak(Box::new(s)).as_c_str()).collect(); // TODO: How to do it without leak?

        cfg_select! {
            target_os = "android" => {
                let android_sdk_version = AndroidApp::sdk_version().try_into().unwrap();
            },
            _ => {
                let android_sdk_version = 0;
            },
        }

        // Dummy closure is created to hold drop_guard.

        let drop_callback: Option<wgpu::hal::DropCallback> = {
            let drop_guard = Arc::clone(&drop_guard);
            Some(Box::new(move || { let _ = Arc::strong_count(&drop_guard); }))
        };
        let wgpu_hal_inst = unsafe { wgpu::hal::vulkan::Instance::from_raw(vk_entry, vk_inst.clone(), vk_version, android_sdk_version, None, wgpu_hal_exts, wgpu_hal_flags, Default::default(), false, drop_callback) }.expect("wgpu from_raw() failed");
        let wgpu_hal_adapter = wgpu_hal_inst.expose_adapter(vk_phys_dev).expect("wgpu expose_adapter() failed");

        // Create Vulkan device:
        // - Query wgpu required extensions.
        // - Query OpenXR required extensions.

        let wgpu_features = get_default_features() | Features::MULTIVIEW | Features::MULTISAMPLE_ARRAY | (wgpu_hal_adapter.features & Features::TEXTURE_COMPRESSION_BC);

        let wgpu_exts = wgpu_hal_adapter.adapter.required_device_extensions(wgpu_features).into_iter().map(|s| s.to_str().unwrap());
        let xr_exts_str = xr_inst.vulkan_legacy_device_extensions(xr_system).expect("OpenXR vulkan_legacy_device_extensions() failed");
        let xr_exts = xr_exts_str.split_ascii_whitespace();

        let mut exts: HashSet<_> = HashSet::from_iter(wgpu_exts.chain(xr_exts)); // Deduplicate.
        exts.insert(ash::khr::multiview::NAME.to_str().unwrap()); // TODO: Why do we need it to put multiview into exts, since we have it in wgpu_features?

        if fdm_support.is_ok() {
            exts.insert(FdmSupport::extension_name().to_str().unwrap());
        }
        let exts_c: Box<[_]> = exts.iter().map(|s| CString::new(*s).unwrap()).collect();
        let exts_c_ptr: Box<[_]> = exts_c.iter().map(|s| s.as_ptr()).collect();

        let vk_dev_create_info = ash::vk::DeviceCreateInfo::default()
            .queue_create_infos(&vk_queue_create_infos)
            .enabled_extension_names(&exts_c_ptr);

        let wgpu_phys_exts: Box<[_]> = exts_c.into_iter().map(|s| Box::leak(Box::new(s)).as_c_str()).collect(); // TODO: How to do it without leak?
        let mut wgpu_phys_features = wgpu_hal_adapter.adapter.physical_device_features(&wgpu_phys_exts, wgpu_features);
        let vk_dev_create_info2 = wgpu_phys_features.add_to_device_create(vk_dev_create_info);
        let mut fdm_features = FdmSupport::device_features();
        let vk_dev_create_info2 = if fdm_support.is_ok() { vk_dev_create_info2.push_next(&mut fdm_features) } else { vk_dev_create_info2 };

        let vk_dev = unsafe { vk_inst.create_device(vk_phys_dev, &vk_dev_create_info2, None) }.expect("Vulkan create_device() failed");
        drop_guard.lock().unwrap().set_vk_dev(vk_dev.clone());

        // Create OpenXR session.

        let xr_session_create_info = openxr::vulkan::SessionCreateInfo {
            instance: vk_inst.handle().as_raw() as _,
            physical_device: vk_phys_dev_handle,
            device: vk_dev.handle().as_raw() as _,
            queue_family_index: vk_queue_family_index,
            queue_index: 0,
        };

        let (xr_session, xr_waiter, xr_stream) = unsafe { xr_inst.create_session_with_guard::<openxr::Vulkan>(xr_system, &xr_session_create_info, Box::new(Arc::clone(&drop_guard))) }.expect("Unable to create OpenXR session");

        // Set display refresh rate to max (or to the one closest to RSABER_REFRESH_RATE).
        // Note: SteamVR (incl. Steam Frame) only exposes the refresh rate which is currently in use,
        // so there the rate (e.g. 144 Hz) has to be selected in the headset settings. The request is
        // a no-op then, but we still learn the actual rate for the diagnostics.

        let mut refresh_rate_opt = None;

        if xr_ext.fb_display_refresh_rate {
            let rates = xr_session.enumerate_display_refresh_rates().unwrap_or_default();
            let wanted_rate_opt = env::var(ENV_REFRESH_RATE).ok().and_then(|value| value.trim().parse::<f32>().ok());

            let rate_opt = match wanted_rate_opt {
                Some(wanted_rate) => rates.iter().copied().min_by(|rate1, rate2| (rate1 - wanted_rate).abs().total_cmp(&(rate2 - wanted_rate).abs())),
                None => rates.iter().copied().reduce(f32::max),
            };

            // Failure is not fatal, we just keep running at the current rate.

            refresh_rate_opt = match rate_opt {
                Some(rate) if xr_session.request_display_refresh_rate(rate).is_ok() => Some(rate),
                _ => xr_session.get_display_refresh_rate().ok(),
            };
        }

        // At 144 Hz there are only 6.9 ms per frame, so ask the runtime to keep CPU and GPU at the
        // highest sustainable clock levels instead of letting it start in a power saving state.

        let mut perf_level_set = false;

        if let Some(perf_settings) = xr_inst.exts().ext_performance_settings.as_ref() { // Only loaded if the extension is enabled.
            let results = [openxr::sys::PerfSettingsDomainEXT::CPU, openxr::sys::PerfSettingsDomainEXT::GPU].map(|domain| {
                let result = unsafe { (perf_settings.perf_settings_set_performance_level)(xr_session.as_raw(), domain, openxr::sys::PerfSettingsLevelEXT::SUSTAINED_HIGH) };
                result == openxr::sys::Result::SUCCESS
            });

            perf_level_set = results.into_iter().all(|ok| ok);
        }

        // Query color formats.

        let xr_formats = xr_session.enumerate_swapchain_formats().expect("OpenXR enumerate_swapchain_formats() failed");
        let mut format_info = None;

        for xr_format in xr_formats { // TODO: how to figure out wgpu TextureFormat from raw format?
            format_info = WGPU_FORMATS.iter().find_map(|wgpu_format| {
                if wgpu_hal_adapter.adapter.texture_format_as_raw(*wgpu_format).as_raw() == xr_format as i32 {
                    Some((xr_format, *wgpu_format))
                } else {
                    None
                }
            });

            if format_info.is_some() {
                break;
            }
        }

        let format_info = format_info.expect("Unable to select swapchain format");
        let color_format = format_info.1;

        // Create wgpu device.

        // Dummy closure is created to hold drop_guard.

        let drop_callback: Option<wgpu::hal::DropCallback> = {
            let drop_guard = Arc::clone(&drop_guard);
            Some(Box::new(move || { let _ = Arc::strong_count(&drop_guard); }))
        };
        let wgpu_hal_dev = unsafe { wgpu_hal_adapter.adapter.device_from_raw(vk_dev.clone(), drop_callback, &wgpu_phys_exts, wgpu_features, &Default::default(), &Default::default(), vk_queue_family_index, 0) }.expect("wgpu device_from_raw() failed");
        
        let wgpu_inst = unsafe { Instance::from_hal::<wgpu::hal::vulkan::Api>(wgpu_hal_inst) };
        let wgpu_adapter = unsafe { wgpu_inst.create_adapter_from_hal(wgpu_hal_adapter) };

        let mut wgpu_limits = get_default_limits();
        wgpu_limits.max_multiview_view_count = 2;

        let device_desc = DeviceDescriptor {
            required_features: wgpu_features,
            required_limits: wgpu_limits,
            ..Default::default()
        };
        let (device, queue) = unsafe { wgpu_adapter.create_device_from_hal(wgpu_hal_dev, &device_desc) }.expect("wgpu create_device_from_hal() failed");

        let adapter_info = device.adapter_info();
        let mut diags = vec![
            format!("Adapter: {}", adapter_info.name),
            format!("Driver: {}/{}", adapter_info.driver, adapter_info.driver_info),
            format!("XR: {}/{}", xr_system_prop.vendor_id, xr_system_prop.system_name),
        ];

        // Setup swapchain.

        let xr_views = xr_inst.enumerate_view_configuration_views(xr_system, openxr::ViewConfigurationType::PRIMARY_STEREO).expect("OpenXR enumerate_view_configuration_views() failed");
        assert!(xr_views.len() == 2); // Make sure we have stereo configuration.
        assert!(xr_views[0] == xr_views[1]);

        let xr_view = &xr_views[0];
        let mut width = xr_view.recommended_image_rect_width;
        let mut height = xr_view.recommended_image_rect_height;

        match xr_hardware {
            XRHardware::Oculus_Quest2 => {
                // Tweak Quest 2 resolution from default (1440x1584) to maximum.

                width = 1832;
                height = 1920;
            },
            XRHardware::Sony_PlayStationVR2 => {
                // Tweak view size, since OpenXR reported values are incorrect:
                // - recommended_image_rect_width: 4080
                // - recommended_image_rect_height: 4160

                width = 2000;
                height = 2040;
            },
            XRHardware::Valve_SteamFrame => {
                // Like Beat Saber (Unity XR: the recommended size times the render scale 1.0):
                // the runtime recommendation, which follows SteamVR's (automatic) render
                // resolution. Before, rsaber always rendered at the native panel resolution
                // (2160 x 2160 per eye), which costs much more GPU time. RSABER_RESOLUTION (see
                // below) overrides it, e.g. "2160x2160".
            },
            _ => (),
        }

        // Render scale like Beat Saber (setting "Auflösung", QualitySettings.vrResolutionScale).

        let max_size = [xr_view.max_image_rect_width, xr_view.max_image_rect_height];
        let _ = crate::settings::BASE_RENDER_SIZE.set(([width, height], max_size));
        [width, height] = crate::settings::scaled_render_size([width, height], max_size, crate::settings::Settings::get().render_scale);

        if let Some((env_width, env_height)) = env::var(ENV_RESOLUTION).ok().and_then(|value| parse_resolution(&value)) {
            width = env_width;
            height = env_height;
        }

        width = width.min(xr_view.max_image_rect_width);
        height = height.min(xr_view.max_image_rect_height);

        let xr_swapchain_create_info = openxr::SwapchainCreateInfo {
            create_flags: openxr::SwapchainCreateFlags::EMPTY,
            usage_flags: openxr::SwapchainUsageFlags::COLOR_ATTACHMENT,
            format: format_info.0,
            sample_count: 1,
            width,
            height,
            face_count: 1,
            array_size: 2,
            mip_count: 1,
        };

        // With the runtime's fragment density maps, the swapchain is created with foveation
        // (falls back to a normal swapchain and own maps).
        let foveated_swapchain_opt = if fb_foveation && fdm_support.is_ok() { create_foveated_swapchain(&xr_session, &xr_swapchain_create_info).ok() } else { None };

        let (xr_swapchain, xr_swapchain_imgs, fb_maps) = match foveated_swapchain_opt {
            Some(swapchain) => swapchain,
            None => {
                let xr_swapchain = xr_session.create_swapchain(&xr_swapchain_create_info).expect("OpenXR create_swapchain() failed");
                let xr_swapchain_imgs = xr_swapchain.enumerate_images().expect("OpenXR enumerate_images() failed");
                (xr_swapchain, xr_swapchain_imgs, Vec::new())
            },
        };
        let swapchain_images: Vec<ash::vk::Image> = xr_swapchain_imgs.iter().map(|raw| ash::vk::Image::from_raw(*raw)).collect();

        let wgpu_color_descr_hal = wgpu::hal::TextureDescriptor {
            label: None,
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: color_format,
            usage: wgpu::wgt::TextureUses::COLOR_TARGET,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: vec![],
        };

        let wgpu_color_descr = TextureDescriptor {
            label: None,
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: color_format,
            usage: TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };

        let wgpu_hal_dev = unsafe { device.as_hal::<wgpu::hal::vulkan::Api>().unwrap() };

        // Foveated rendering: enable the fragment density maps in wgpu-hal (before any pipeline
        // is created).

        let mut fb_profiles = Vec::new();

        let foveation_opt = match &fdm_support {
            Ok(support) if wgpu_hal_dev.fragment_density_map_extension_enabled() => {
                let keep_alive: Box<dyn std::any::Any> = Box::new(Arc::clone(&drop_guard));

                match Foveation::new(&vk_inst, &vk_dev, vk_phys_dev, vk_queue_family_index, support, [width, height], &wgpu_hal_dev, keep_alive) {
                    Ok(mut foveation) => {
                        if !fb_maps.is_empty() && foveation.set_runtime_maps(&fb_maps).is_ok() {
                            fb_profiles = fdmpattern::FOVEATION_LEVELS.iter().filter_map(|level| xr_session.create_foveation_profile(Some(fb_level_profile(*level))).ok()).collect();

                            if fb_profiles.len() != fdmpattern::FOVEATION_LEVELS.len() {
                                fb_profiles.clear(); // Own maps then.
                            }
                        }

                        Some(foveation)
                    },
                    Err(_) => None,
                }
            },
            _ => None,
        };

        let color_views = xr_swapchain_imgs.into_iter().map(|texture_raw| {
            let texture_handle = ash::vk::Image::from_raw(texture_raw);
            let texture_hal = unsafe { wgpu_hal_dev.texture_from_raw(texture_handle, &wgpu_color_descr_hal, Some(Box::new(|| {})), wgpu::hal::vulkan::TextureMemory::External) }; // Don't take ownership of the texture. // TODO: use dropguard?
            let texture = unsafe { device.create_texture_from_hal::<wgpu::hal::vulkan::Api>(texture_hal, &wgpu_color_descr, wgpu::wgt::TextureUses::UNINITIALIZED) };
            texture.create_view(&Default::default())
        }).collect();

        let sample_count = get_sample_count(&wgpu_adapter, color_format);

        // Setup input.

        let xr_space = xr_session.create_reference_space(openxr::ReferenceSpaceType::STAGE, openxr::Posef::IDENTITY).expect("OpenXR create_reference_space() failed");

        let xr_action_set = xr_inst.create_action_set("input", "Input", 0).expect("OpenXR create_action_set() failed");

        let xr_left_action = xr_action_set.create_action::<openxr::Posef>("left_hand", "Left Hand", &[]).expect("OpenXR create_action() failed");
        let xr_right_action = xr_action_set.create_action::<openxr::Posef>("right_hand", "Right Hand", &[]).expect("OpenXR create_action() failed");

        let xr_left_click = xr_action_set.create_action::<bool>("left_click", "Left Click", &[]).expect("OpenXR create_action() failed");
        let xr_right_click = xr_action_set.create_action::<bool>("right_click", "Right Click", &[]).expect("OpenXR create_action() failed");

        // Analog trigger: selects already when the trigger is pressed halfway (like in Beat
        // Saber), the full press (click) of the Steam Frame trigger is not needed.

        let xr_left_trigger = xr_action_set.create_action::<f32>("left_trigger", "Left Trigger", &[]).expect("OpenXR create_action() failed");
        let xr_right_trigger = xr_action_set.create_action::<f32>("right_trigger", "Right Trigger", &[]).expect("OpenXR create_action() failed");

        let xr_left_scroll_x = xr_action_set.create_action::<f32>("left_scroll_x", "Left Scroll X", &[]).expect("OpenXR create_action() failed");
        let xr_left_scroll_y = xr_action_set.create_action::<f32>("left_scroll_y", "Left Scroll Y", &[]).expect("OpenXR create_action() failed");
        let xr_right_scroll_x = xr_action_set.create_action::<f32>("right_scroll_x", "Right Scroll X", &[]).expect("OpenXR create_action() failed");
        let xr_right_scroll_y = xr_action_set.create_action::<f32>("right_scroll_y", "Right Scroll Y", &[]).expect("OpenXR create_action() failed");

        // Pause button (X button): opens the pause menu during a level. The trigger doesn't
        // pause, so it can't interrupt the play.

        let xr_pause = xr_action_set.create_action::<bool>("pause", "Pause", &[]).expect("OpenXR create_action() failed");

        // Eye gaze (eye tracked foveated rendering), if the runtime supports it.

        let xr_eye_gaze_action_opt = if xr_ext.ext_eye_gaze_interaction && foveation_opt.is_some() && eye_gaze_supported(&xr_inst, xr_system) {
            xr_action_set.create_action::<openxr::Posef>("eye_gaze", "Eye Gaze", &[]).ok()
        } else {
            None
        };

        let xr_left_haptic = xr_action_set.create_action::<openxr::Haptic>("left_haptic", "Left Haptic", &[]).expect("OpenXR create_action() failed");
        let xr_right_haptic = xr_action_set.create_action::<openxr::Haptic>("right_haptic", "Right Haptic", &[]).expect("OpenXR create_action() failed");

        // Register known interaction profiles.

        let xr_left_hand = "/user/hand/left";
        let xr_right_hand = "/user/hand/right";

        let mut xr_ok = false;

        // Saber pose like Beat Saber: the grip pose with the default offset of the controller
        // manufacturer (see saberpose.rs). RSABER_SABER_POSE=aim: the older rsaber pose (aim
        // pose turned by 45 degrees).
        let legacy_pose = env::var(ENV_SABER_POSE).is_ok_and(|v| v == "aim");
        let pose_path = if legacy_pose { "/input/aim/pose" } else { "/input/grip/pose" };
        let profile_kinds = [
            (xr_inst.string_to_path("/interaction_profiles/oculus/touch_controller").expect("OpenXR string_to_path() failed"), ControllerKind::Oculus),
            (xr_inst.string_to_path("/interaction_profiles/valve/frame_controller_valve").expect("OpenXR string_to_path() failed"), ControllerKind::Valve),
            (xr_inst.string_to_path("/interaction_profiles/valve/index_controller").expect("OpenXR string_to_path() failed"), ControllerKind::Valve),
        ];
        let hand_paths = [
            xr_inst.string_to_path("/user/hand/left").expect("OpenXR string_to_path() failed"),
            xr_inst.string_to_path("/user/hand/right").expect("OpenXR string_to_path() failed"),
        ];

        for (interaction_profile, aim, click, scroll_opt, haptic, trigger_opt, pause_paths) in [ // TODO: use const structs here
            // Generic
            (
                "/khr/simple_controller",
                pose_path,
                "/input/select/click",
                None,
                "/output/haptic",
                None,
                &["/user/hand/left/input/menu/click", "/user/hand/right/input/menu/click"][..], // No X button.
            ),

            // Oculus_Quest2
            // Sony_PlayStationVR2: SteamVR PSVR2: It doesn't have dedicated interaction profile, but it can emulate oculus/touch_controller.
            (
                "/oculus/touch_controller",
                pose_path,
                "/input/trigger/value",
                Some(("/input/thumbstick/x", "/input/thumbstick/y")),
                "/output/haptic",
                Some("/input/trigger/value"),
                &["/user/hand/left/input/x/click"][..], // X is on the left Touch controller.
            ),

            // Valve_SteamFrame
            (
                "/valve/frame_controller_valve",
                pose_path,
                "/input/trigger/click",
                Some(("/input/thumbstick/x", "/input/thumbstick/y")),
                "/output/haptic",
                Some("/input/trigger/value"),
                // The Steam Frame controllers have A, B, X and Y on the right controller (the
                // left one has a d-pad), see partner.steamgames.com/doc/steamhardware/steamframe/input.
                &["/user/hand/right/input/x/click"][..],
            ),
        ] {
            let mut interaction_bindings = vec![
                openxr::Binding::new(
                    &xr_left_action,
                    xr_inst.string_to_path(&format!("{}{}", xr_left_hand, aim)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_right_action,
                    xr_inst.string_to_path(&format!("{}{}", xr_right_hand, aim)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_left_click,
                    xr_inst.string_to_path(&format!("{}{}", xr_left_hand, click)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_right_click,
                    xr_inst.string_to_path(&format!("{}{}", xr_right_hand, click)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_left_haptic,
                    xr_inst.string_to_path(&format!("{}{}", xr_left_hand, haptic)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_right_haptic,
                    xr_inst.string_to_path(&format!("{}{}", xr_right_hand, haptic)).expect("OpenXR string_to_path() failed"),
                ),
            ];

            if let Some(scroll) = scroll_opt {
                let mut scroll_interaction_bindings = vec![
                    openxr::Binding::new(
                        &xr_left_scroll_x,
                        xr_inst.string_to_path(&format!("{}{}", xr_left_hand, scroll.0)).expect("OpenXR string_to_path() failed"),
                    ),
                    openxr::Binding::new(
                        &xr_left_scroll_y,
                        xr_inst.string_to_path(&format!("{}{}", xr_left_hand, scroll.1)).expect("OpenXR string_to_path() failed"),
                    ),
                    openxr::Binding::new(
                        &xr_right_scroll_x,
                        xr_inst.string_to_path(&format!("{}{}", xr_right_hand, scroll.0)).expect("OpenXR string_to_path() failed"),
                    ),
                    openxr::Binding::new(
                        &xr_right_scroll_y,
                        xr_inst.string_to_path(&format!("{}{}", xr_right_hand, scroll.1)).expect("OpenXR string_to_path() failed"),
                    ),
                ];

                interaction_bindings.append(&mut scroll_interaction_bindings);
            }

            let profile_path = xr_inst.string_to_path(&format!("/interaction_profiles{}", interaction_profile)).expect("OpenXR string_to_path() failed");

            // Optional bindings: the analog trigger and the pause button. Try with both first,
            // if the runtime doesn't accept them, then with fewer.

            let trigger_bindings: Vec<openxr::Binding> = trigger_opt.map(|trigger| vec![
                openxr::Binding::new(
                    &xr_left_trigger,
                    xr_inst.string_to_path(&format!("{}{}", xr_left_hand, trigger)).expect("OpenXR string_to_path() failed"),
                ),
                openxr::Binding::new(
                    &xr_right_trigger,
                    xr_inst.string_to_path(&format!("{}{}", xr_right_hand, trigger)).expect("OpenXR string_to_path() failed"),
                ),
            ]).unwrap_or_default();

            let pause_bindings: Vec<openxr::Binding> = pause_paths.iter().map(|path| openxr::Binding::new(
                &xr_pause,
                xr_inst.string_to_path(path).expect("OpenXR string_to_path() failed"),
            )).collect();

            let mut ok = false;

            for (with_trigger, with_pause) in [(true, true), (true, false), (false, true), (false, false)] {
                if (with_trigger && trigger_bindings.is_empty()) || (with_pause && pause_bindings.is_empty()) {
                    continue;
                }

                let mut bindings = interaction_bindings.clone();

                if with_trigger {
                    bindings.extend(trigger_bindings.iter().cloned());
                }

                if with_pause {
                    bindings.extend(pause_bindings.iter().cloned());
                }

                if xr_inst.suggest_interaction_profile_bindings(profile_path, &bindings).is_ok() {
                    ok = true;
                    break;
                }
            }

            xr_ok |= ok;
        }

        if !xr_ok {
            panic!("No supported OpenXR interaction profile found");
        }

        let xr_eye_gaze_action_opt = xr_eye_gaze_action_opt.filter(|action| {
            let profile = xr_inst.string_to_path("/interaction_profiles/ext/eye_gaze_interaction").expect("OpenXR string_to_path() failed");
            let path = xr_inst.string_to_path("/user/eyes_ext/input/gaze_ext/pose").expect("OpenXR string_to_path() failed");
            xr_inst.suggest_interaction_profile_bindings(profile, &[openxr::Binding::new(action, path)]).is_ok()
        });

        let xr_left_scroll = XRScroll {
            x: xr_left_scroll_x,
            y: xr_left_scroll_y,
        };

        let xr_right_scroll = XRScroll {
            x: xr_right_scroll_x,
            y: xr_right_scroll_y,
        };

        xr_session.attach_action_sets(&[&xr_action_set]).expect("OpenXR attach_action_sets() failed");

        let xr_left_space = xr_left_action.create_space(&xr_session, openxr::Path::NULL, openxr::Posef::IDENTITY).expect("OpenXR create_space() failed");
        let xr_right_space = xr_right_action.create_space(&xr_session, openxr::Path::NULL, openxr::Posef::IDENTITY).expect("OpenXR create_space() failed");
        let xr_eye_gaze = xr_eye_gaze_action_opt.and_then(|action| {
            let space = action.create_space(&xr_session, openxr::Path::NULL, openxr::Posef::IDENTITY).ok()?;
            Some((action, space))
        });

        diags.push(format!("Hardware profile: {}", xr_hardware.get_name()));
        diags.push(format!(
            "Foveation: OpenXR {}, Vulkan fragment density map: {}, layers: {}, MSAA target {}",
            if xr_foveation.is_empty() { "none".to_string() } else { xr_foveation.join("/") },
            if vk_fdm { "yes" } else { "no" },
            if vk_fovea_layers.is_empty() { "none".to_string() } else { vk_fovea_layers.join("/") },
            if sample_count > 1 { "separate from the swapchain (resolved into it)" } else { "none (drawn into the swapchain)" },
        ));
        diags.push(match (&foveation_opt, &fdm_support) {
            (Some(foveation), _) => {
                let [map_w, map_h] = foveation.get_map_size();
                let [texel_w, texel_h] = foveation.get_texel();

                format!(
                    "Foveated Rendering: {}, Eye-Tracking: {}",
                    if fb_profiles.is_empty() {
                        format!("eigene Dichtekarten (VK_EXT_fragment_density_map, {map_w}x{map_h} Texel zu {texel_w}x{texel_h} px)")
                    } else {
                        "Dichtekarten der Laufzeit (XR_FB_foveation)".to_string()
                    },
                    if xr_eye_gaze.is_some() { "verfügbar" } else { "nicht verfügbar" },
                )
            },
            (None, Err(reason)) => format!("Foveated Rendering nicht aktiv: {reason}"),
            (None, Ok(_)) => "Foveated Rendering nicht aktiv: Dichtekarten konnten nicht erstellt werden".to_string(),
        });
        diags.push(format!("Render size: {}x{} per eye (recommended: {}x{}), MSAA: {}x", width, height, xr_view.recommended_image_rect_width, xr_view.recommended_image_rect_height, sample_count));
        diags.push(format!(
            "Refresh rate: {}, CPU/GPU level: {}",
            refresh_rate_opt.map_or_else(|| "unknown".to_string(), |rate| format!("{rate:.0} Hz")),
            if perf_level_set { "sustained high" } else { "runtime default" },
        ));

        for diag in diags.iter() {
            eprintln!("rsaber: {diag}");
        }

        let output_info = OutputInfo::new(color_format, DEPTH_FORMAT, sample_count, 2, diags);
        let output_device = Rc::new(OutputDevice::new(&device, &queue, output_info));

        Self {
            color_views,
            width,
            height,
            xr_session,
            output_device,
            inner: RefCell::new(Inner {
                state: State::Stopped,
                event_buf: openxr::EventDataBuffer::new(),
                origin_opt: None, // Recenter on startup.
                prev_ts_opt: None,
                xr_waiter,
                xr_stream,
                xr_swapchain,
                exit_requested: false,
            }),
            xr_space,
            xr_action_set,
            xr_left_space,
            xr_right_space,
            xr_left_click,
            xr_right_click,
            xr_left_trigger,
            xr_right_trigger,
            xr_trigger_pressed: Cell::new((false, false)),
            xr_pause,
            xr_left_scroll,
            xr_right_scroll,
            xr_left_haptic,
            xr_right_haptic,
            xr_time_conv,
            xr_inst,
            legacy_pose,
            profile_kinds,
            hand_paths,
            wgpu_device: device,
            swapchain_images,
            foveation: RefCell::new(foveation_opt),
            fb_profiles,
            fb_level: Cell::new(None),
            xr_eye_gaze,
        }
    }

    pub fn get_width(&self) -> u32 {
        self.width
    }

    pub fn get_height(&self) -> u32 {
        self.height
    }

    pub fn get_output_device(&self) -> OutputDeviceRc {
        Rc::clone(&self.output_device)
    }

    pub fn poll(&self, main: &Main) -> bool {
        // This is a common main loop method, which is shared by all VR targets.

        let inner = &mut *self.inner.borrow_mut();

        let old_state = inner.state;
        assert!(!matches!(old_state, State::Exit)); // Once exited, no more poll is possible.

        self.poll_impl(inner);

        // Quit from the main menu: the runtime ends the session (STOPPING, then EXITING).
        if crate::scene::quit_requested() && !inner.exit_requested && matches!(inner.state, State::Ready | State::Visible | State::Focused) {
            inner.exit_requested = true;
            if self.xr_session.request_exit().is_err() {
                inner.state = State::Exit;
            }
        }

        let new_state = inner.state;

        match new_state {
            State::Stopped => {
                thread::sleep(Duration::from_secs_f32(NOTRUNNING_SLEEP));
            },
            State::Ready | State::Visible | State::Focused => {
                match self.begin(inner) {
                    Begin::NoRender => (),
                    Begin::Frame((frame, pose_l_opt, pose_r_opt, display_instant_opt)) => {
                        let scene_input = SceneInput {
                            pose_l_opt: pose_l_opt.as_ref().map(|pose| pose as &dyn ScenePose),
                            pose_r_opt: pose_r_opt.as_ref().map(|pose| pose as &dyn ScenePose),
                            head_pos_opt: Some(*frame.get_cam_pos()),
                            head_rot_opt: Some(crate::output::head_rot_of_head_m(frame.get_head_m())),
                            display_instant_opt,
                            focused: matches!(new_state, State::Focused),
                        };

                        main.render(frame, &scene_input);
                    },
                }
            },
            State::Exit => {
                return false;
            },
        }
        
        if old_state != new_state {
            let audio_engine = main.get_audio_engine();

            if matches!(new_state, State::Focused) {
                audio_engine.start();
            } else {
                audio_engine.pause();
            }
        }

        true
    }

    fn poll_impl(&self, inner: &mut Inner) {
        while let Some(event) = self.xr_inst.poll_event(&mut inner.event_buf).expect("OpenXR poll_event() failed") {
            match event {
                openxr::Event::SessionStateChanged(event) => {
                    match event.state() {
                        openxr::SessionState::READY => {
                            self.xr_session.begin(openxr::ViewConfigurationType::PRIMARY_STEREO).expect("OpenXR begin() failed");
                            inner.state = State::Ready;
                        },
                        openxr::SessionState::STOPPING => {
                            self.xr_session.end().expect("OpenXR end() failed");
                            inner.state = State::Stopped;
                        },
                        openxr::SessionState::FOCUSED => {
                            inner.state = State::Focused;
                        },
                        openxr::SessionState::VISIBLE => {
                            inner.state = State::Visible;
                        },
                        openxr::SessionState::EXITING | openxr::SessionState::LOSS_PENDING => {
                            inner.state = State::Exit;
                        },
                        _ => (),
                    }
                },
                openxr::Event::ReferenceSpaceChangePending(_) => {
                    inner.origin_opt = None;
                },
                openxr::Event::InstanceLossPending(_) => {
                    inner.state = State::Exit;
                },
                _ => (),
            }
        }
    }

    fn begin<'a>(&'a self, inner: &'a mut Inner) -> Begin<'a> {
        let xr_stream = &mut inner.xr_stream;

        let frame_state = inner.xr_waiter.wait().expect("OpenXR wait() failed");
        xr_stream.begin().expect("OpenXR begin() failed");

        let display_t = frame_state.predicted_display_time;

        if !frame_state.should_render { // See openxr::SessionState::SYNCHRONIZED.
            xr_stream.end(display_t, openxr::EnvironmentBlendMode::OPAQUE, &[]).expect("OpenXR end() failed");
            return Begin::NoRender;
        }

        let display_instant_opt = self.calc_display_instant(display_t);

        // Acquire next image from swapchain.

        let xr_swapchain = &mut inner.xr_swapchain;
        let color_index = xr_swapchain.acquire_image().expect("OpenXR acquire_image() failed");
        xr_swapchain.wait_image(openxr::Duration::INFINITE).expect("OpenXR wait_image() failed");
        let color_view = self.color_views[color_index as usize].clone();

        // Calculate view matrices.

        let (_, views) = self.xr_session.locate_views(openxr::ViewConfigurationType::PRIMARY_STEREO, display_t, &self.xr_space).expect("OpenXR locate_views() failed");
        assert!(views.len() == 2);

        let mut view_calc_m = [Matrix4::zero(), Matrix4::zero()];
        let mut cam_pos = Vector3::zero();
        let mut xr_cam_pos = Vector3::zero(); // OpenXR space
        let mut yaw = Vector2::zero();

        for (view, view_calc_m_single) in views.iter().zip(view_calc_m.iter_mut()) {
            let pose = view.pose;

            // We are doing the pose matrix inversion manually, since it is trivial.

            let pos = pose.position;
            let pos_m = Matrix4::from_translation(Vector3::new(-pos.x, -pos.y, -pos.z));

            let rot = pose.orientation;
            let rot_m = Matrix4::from(Quaternion::new(rot.w, rot.x, rot.y, rot.z).conjugate());

            let cam_m = rot_m * pos_m;
            let proj_m = perspective(&view.fov, NEAR_Z, FAR_Z);
            *view_calc_m_single = proj_m * cam_m;

            // Camera position is the averaged position of the two views.

            cam_pos.x += pos.x / 2.0;
            cam_pos.y -= pos.z / 2.0;
            cam_pos.z += pos.y / 2.0;
            xr_cam_pos += Vector3::new(pos.x, pos.y, pos.z) / 2.0;

            let dir = Quaternion::new(rot.w, rot.x, -rot.z, rot.y) * Vector3::new(0.0, 1.0, 0.0);
            yaw += dir.truncate() / 2.0;
        }

        // Head (center between the eyes), with the orientation of the first view.

        let head_rot = views[0].pose.orientation;
        let head_cam_m = Matrix4::from(Quaternion::new(head_rot.w, head_rot.x, head_rot.y, head_rot.z).conjugate()) * Matrix4::from_translation(-xr_cam_pos);

        // If recenter requested, then we need to calculate origin transformation, which
        // is transforming from game space to xr space:
        // - Position: taken from headset position.
        // - Rotation: taken from headset yaw.

        if inner.origin_opt.is_none() {
            let angle = yaw.x.atan2(yaw.y);

            let origin = Origin {
                pos: Vector3::new(cam_pos.x, cam_pos.y, 0.0),
                rot: Quaternion::from_angle_z(Rad(-angle)),
            };

            inner.origin_opt = Some(origin);
        }

        let mut view_m = [Matrix4::zero().into(), Matrix4::zero().into()];

        let play_space = crate::settings::Settings::get_play_space();
        let origin = &inner.origin_opt.as_ref().unwrap().adjusted(&play_space);
        let origin_calc_m = MY_TO_OPENXR_M * Matrix4::from_translation(origin.pos) * Matrix4::from(origin.rot);

        for (view_calc_m_single, view_m_single) in view_calc_m.iter().zip(view_m.iter_mut()) {
            *view_m_single = (view_calc_m_single * origin_calc_m).into();
        }

        let head_m = head_cam_m * origin_calc_m;

        // Camera position in game space.

        if let Some(inv_origin_calc_m) = origin_calc_m.invert() {
            let pos = inv_origin_calc_m * xr_cam_pos.extend(1.0);
            cam_pos = pos.truncate();
        }

        // Handle input.

        self.xr_session.sync_actions(&[(&self.xr_action_set).into()]).expect("OpenXR sync_actions() failed");

        let focused = matches!(inner.state, State::Focused);
        let mut ts_diff = 0.0;

        if !focused {
            inner.prev_ts_opt = None;
        } else {
            let ts: Instant = Instant::now();

            if let Some(prev_ts) = inner.prev_ts_opt {
                ts_diff = ts.duration_since(prev_ts).as_secs_f32();
            }

            inner.prev_ts_opt = Some(ts);
        }

        let left_location = self.xr_left_space.locate(&self.xr_space, display_t).expect("OpenXR locate() failed");
        let right_location = self.xr_right_space.locate(&self.xr_space, display_t).expect("OpenXR locate() failed");

        let click_l = self.xr_left_click.state(&self.xr_session, openxr::Path::NULL).expect("OpenXR state() failed").current_state;
        let click_r = self.xr_right_click.state(&self.xr_session, openxr::Path::NULL).expect("OpenXR state() failed").current_state;

        // Trigger pressed halfway counts as click (with hysteresis).

        let trigger_l = self.xr_left_trigger.state(&self.xr_session, openxr::Path::NULL).map_or(0.0, |state| state.current_state);
        let trigger_r = self.xr_right_trigger.state(&self.xr_session, openxr::Path::NULL).map_or(0.0, |state| state.current_state);

        let (pressed_l, pressed_r) = self.xr_trigger_pressed.get();
        let pressed_l = if pressed_l { trigger_l > TRIGGER_RELEASE } else { trigger_l > TRIGGER_PRESS };
        let pressed_r = if pressed_r { trigger_r > TRIGGER_RELEASE } else { trigger_r > TRIGGER_PRESS };
        self.xr_trigger_pressed.set((pressed_l, pressed_r));

        // Firm click: the click of the trigger (or button), without the half press.

        let firm_l = click_l;
        let firm_r = click_r;

        let click_l = click_l || pressed_l;
        let click_r = click_r || pressed_r;

        let scroll_l = self.calc_scroll(&self.xr_left_scroll, ts_diff);
        let scroll_r = self.calc_scroll(&self.xr_right_scroll, ts_diff);

        let pause = self.xr_pause.state(&self.xr_session, openxr::Path::NULL).is_ok_and(|state| state.current_state);

        let pose_l_opt = self.calc_pose(focused, origin, &left_location, (click_l, firm_l), pause, scroll_l, &self.xr_left_haptic, 0);
        let pose_r_opt = self.calc_pose(focused, origin, &right_location, (click_r, firm_r), pause, scroll_r, &self.xr_right_haptic, 1);

        
        self.update_foveation(xr_swapchain.as_raw(), color_index as usize, &views, display_t);

        let frame = XRFrame::new(xr_swapchain, xr_stream, &self.xr_space, self.width, self.height, display_t, views, color_view, view_m, cam_pos, head_m);
        Begin::Frame((frame, pose_l_opt, pose_r_opt, display_instant_opt))
    }

    // Foveated rendering: chooses the fragment density map of this frame (level of the gameplay
    // or the menu, runtime maps or own maps, eye gaze) and registers it for the render targets.
    fn update_foveation(&self, swapchain_raw: openxr::sys::Swapchain, color_index: usize, views: &[openxr::View], display_t: openxr::Time) {
        let mut foveation_opt = self.foveation.borrow_mut();

        let Some(foveation) = foveation_opt.as_mut() else {
            return;
        };

        let (level_gameplay, level_menu, eye_tracked) = crate::settings::Settings::get_foveation();
        let gameplay = crate::output::GAMEPLAY_ACTIVE.load(std::sync::atomic::Ordering::Relaxed);
        let level = FoveationLevel::from_index(if gameplay { level_gameplay } else { level_menu });

        // Gaze direction in the reference space (-z of the gaze pose).

        let gaze_opt = if eye_tracked && let Some((_, space)) = &self.xr_eye_gaze {
            space.locate(&self.xr_space, display_t).ok()
                .filter(|location| location.location_flags.contains(openxr::SpaceLocationFlags::ORIENTATION_VALID | openxr::SpaceLocationFlags::ORIENTATION_TRACKED))
                .map(|location| {
                    let rot = location.pose.orientation;
                    Quaternion::new(rot.w, rot.x, rot.y, rot.z) * Vector3::new(0.0, 0.0, -1.0)
                })
        } else {
            None
        };

        let choice = if level == FoveationLevel::Off {
            None
        } else if gaze_opt.is_none() && !self.fb_profiles.is_empty() && foveation.has_runtime_maps() {
            if self.fb_level.get() != Some(level) {
                let index = fdmpattern::FOVEATION_LEVELS.iter().position(|l| *l == level).unwrap_or(0);

                if set_fb_profile(&self.xr_inst, swapchain_raw, &self.fb_profiles[index]) {
                    self.fb_level.set(Some(level));
                }
            }

            Some(FdmChoice::Runtime(color_index))
        } else {
            // Own maps: centered where the player looks, otherwise straight ahead.

            let mut centers = [[0.5, 0.5]; 2];

            for (view, center) in views.iter().zip(centers.iter_mut()) {
                let rot = view.pose.orientation;
                let view_rot = Quaternion::new(rot.w, rot.x, rot.y, rot.z);
                let dir = gaze_opt.map_or(Vector3::new(0.0, 0.0, -1.0), |gaze| view_rot.conjugate() * gaze);
                let fov = [view.fov.angle_left, view.fov.angle_right, view.fov.angle_up, view.fov.angle_down];

                if let Some(view_center) = fdmpattern::view_center([dir.x, dir.y, dir.z], fov) {
                    *center = view_center;
                }
            }

            Some(FdmChoice::Own(level, centers))
        };

        // Render targets: the swapchain images and the registered targets (multisample buffer).

        let mut targets = self.swapchain_images.clone();

        for texture in self.output_device.get_foveated_targets() {
            if let Some(texture_hal) = unsafe { texture.as_hal::<wgpu::hal::vulkan::Api>() } {
                targets.push(unsafe { texture_hal.raw_handle() });
            }
        }

        if let Some(hal_dev) = unsafe { self.wgpu_device.as_hal::<wgpu::hal::vulkan::Api>() } {
            foveation.update(&hal_dev, &targets, choice);
        }
    }

    fn calc_display_instant(&self, display_t: openxr::Time) -> Option<Instant> {
        // Convert the predicted display time of the frame to Instant, so scenes can animate for the
        // moment when the frame is actually visible (the controller poses are predicted for that
        // moment as well). This is done by sampling both clocks at (nearly) the same time.

        if !self.xr_time_conv {
            return None;
        }

        let now = Instant::now();
        let xr_now = self.xr_inst.now().ok()?;

        let lead = (display_t.as_nanos() - xr_now.as_nanos()).clamp(0, MAX_DISPLAY_LEAD_NS);
        Some(now + Duration::from_nanos(lead.try_into().unwrap()))
    }

    fn calc_scroll(&self, scroll: &XRScroll, ts_diff: f32) -> ScenePoseScroll {
        let calc = |action: &openxr::Action<f32>| {
            let state = action.state(&self.xr_session, openxr::Path::NULL).expect("OpenXR state() failed");

            if state.is_active {
                SCROLL_SPEED * ts_diff * state.current_state
            } else {
                0.0
            }
        };

        (
            -calc(&scroll.x),
            calc(&scroll.y),
        )
    }

    // Manufacturer of the controller of a hand (Beat Saber: UnityXRController.manufacturer), from
    // the interaction profile the runtime uses.
    fn controller_kind(&self, hand: usize) -> ControllerKind {
        let Ok(profile) = self.xr_session.current_interaction_profile(self.hand_paths[hand]) else {
            return ControllerKind::Unknown;
        };

        self.profile_kinds.iter().find(|(path, _)| *path == profile).map_or(ControllerKind::Unknown, |(_, kind)| *kind)
    }

    #[expect(clippy::too_many_arguments)]
    fn calc_pose(&self, focused: bool, origin: &Origin, location: &openxr::SpaceLocation, click: (bool, bool), pause: bool, scroll: ScenePoseScroll, haptic: &openxr::Action<openxr::Haptic>, hand: usize) -> Option<XRPose> {
        if focused && location.location_flags.contains(openxr::SpaceLocationFlags::POSITION_VALID | openxr::SpaceLocationFlags::ORIENTATION_VALID) {
            let offset = Quaternion::from_angle_x(Deg(-45.0));

            let xr_pos = location.pose.position;
            let xr_rot = location.pose.orientation;

            // We need the inverse of the origin transformation, since we are
            // transforming from xr space to game space.

            let origin_rot_inv = origin.rot.conjugate();

            let pos = origin_rot_inv * (Vector3::new(xr_pos.x, -xr_pos.z, xr_pos.y) - origin.pos); // inverse(origin.rot) * inverse(origin.pos) * xr_pos
            let rot = origin_rot_inv * Quaternion::new(xr_rot.w, xr_rot.x, -xr_rot.z, xr_rot.y);

            let (pos, rot) = if self.legacy_pose {
                (pos, rot * offset)
            } else {
                saber_pose(pos, rot, self.controller_kind(hand), hand == 0)
            };

            Some(XRPose::new(&pos, &rot, click, pause, scroll, self.xr_session.clone(), haptic.clone()))
        } else {
            None
        }
    }
}

struct DropGuard {
    vk_inst: Option<ash::Instance>,
    vk_dev: Option<ash::Device>,
    _vk_entry: ash::Entry, // Make sure it is dropped last.
}

impl DropGuard {
    fn new(vk_entry: ash::Entry) -> Self {
        Self {
            vk_inst: None,
            vk_dev: None,
            _vk_entry: vk_entry,
        }
    }

    fn set_vk_inst(&mut self, vk_inst: ash::Instance) {
        assert!(self.vk_inst.is_none());
        self.vk_inst = Some(vk_inst);
    }

    fn set_vk_dev(&mut self, vk_dev: ash::Device) {
        assert!(self.vk_dev.is_none());
        self.vk_dev = Some(vk_dev);
    }
}

impl Drop for DropGuard {
    fn drop(&mut self) {
        // Implementation notes:
        // - OpenXR/wgpu are not going to take the ownership of the Vulkan handles created in XROutput->new().
        // - DropGuard is wrapped into an Arc, which is referenced by drop guards of OpenXR/wgpu. The handles
        //   are actually dropped, once the Arc reference count reaches 0.

        if let Some(vk_dev) = &self.vk_dev {
            // From https://docs.rs/ash/latest/ash/struct.Instance.html#method.create_device :
            // The application must not destroy the parent Instance object before first destroying the returned Device child object. Device does not implement drop semantics and can only be destroyed via destroy_device().
            
            unsafe { vk_dev.destroy_device(None) };
        }

        if let Some(vk_inst) = &self.vk_inst {
            // From https://docs.rs/ash/latest/ash/struct.Entry.html#method.create_instance :
            // Instance does not implement drop semantics and can only be destroyed via destroy_instance().
            
            unsafe { vk_inst.destroy_instance(None) };
        }

        // From https://docs.rs/ash/latest/ash/struct.Entry.html#method.load :
        // No Vulkan functions loaded directly or indirectly from this Entry may be called after it is dropped.
    }
}

struct XRFrame<'a> {
    xr_swapchain: &'a mut openxr::Swapchain<openxr::Vulkan>,
    xr_stream: &'a mut openxr::FrameStream<openxr::Vulkan>,
    xr_space: &'a openxr::Space,
    width: u32,
    height: u32,
    display_t: openxr::Time,
    views: Vec<openxr::View>,
    color_view: TextureView,
    view_m: OutputViewMat,
    cam_pos: Vector3<f32>,
    head_m: Matrix4<f32>,
}

impl<'a> XRFrame<'a> {
    #[expect(clippy::too_many_arguments)]
    fn new(xr_swapchain: &'a mut openxr::Swapchain<openxr::Vulkan>, xr_stream: &'a mut openxr::FrameStream<openxr::Vulkan>, xr_space: &'a openxr::Space, width: u32, height: u32, display_t: openxr::Time, views: Vec<openxr::View>, color_view: TextureView, view_m: OutputViewMat, cam_pos: Vector3<f32>, head_m: Matrix4<f32>) -> Self {
        Self {
            xr_swapchain,
            xr_stream,
            xr_space,
            width,
            height,
            display_t,
            views,
            color_view,
            view_m,
            cam_pos,
            head_m,
        }
    }
}

impl<'a> Frame for XRFrame<'a> {
    fn get_color_view(&self) -> &TextureView {
        &self.color_view
    }

    fn get_cam_pos(&self) -> &Vector3<f32> {
        &self.cam_pos
    }

    fn get_view_m(&self) -> &[u8] {
        bytemuck::cast_slice(&self.view_m)
    }

    fn get_head_m(&self) -> &Matrix4<f32> {
        &self.head_m
    }

    fn end(self) {
        self.xr_swapchain.release_image().expect("OpenXR release_image() failed");

        let rect = openxr::Rect2Di { // TODO: Precreate this object?
            offset: openxr::Offset2Di {
                x: 0,
                y: 0,
            },
            extent: openxr::Extent2Di {
                width: self.width.try_into().unwrap(),
                height: self.height.try_into().unwrap(),
            }
        };

        let views = [
            openxr::CompositionLayerProjectionView::new()
                .pose(self.views[0].pose)
                .fov(self.views[0].fov)
                .sub_image(openxr::SwapchainSubImage::new()
                    .swapchain(self.xr_swapchain)
                    .image_array_index(0)
                    .image_rect(rect)
                ),
            openxr::CompositionLayerProjectionView::new()
                .pose(self.views[1].pose)
                .fov(self.views[1].fov)
                .sub_image(openxr::SwapchainSubImage::new()
                    .swapchain(self.xr_swapchain)
                    .image_array_index(1)
                    .image_rect(rect)
                ),
        ];

        let layer = openxr::CompositionLayerProjection::new()
            .space(self.xr_space)
            .views(&views);

        self.xr_stream.end(self.display_t, openxr::EnvironmentBlendMode::OPAQUE, &[&layer]).expect("OpenXR end() failed");
    }
}

struct XRPose {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    click: bool,
    firm_click: bool,
    pause: bool,
    scroll: ScenePoseScroll,
    xr_session: openxr::Session<openxr::Vulkan>,
    haptic: openxr::Action<openxr::Haptic>,
}

impl XRPose {
    fn new(pos: &Vector3<f32>, rot: &Quaternion<f32>, (click, firm_click): (bool, bool), pause: bool, scroll: ScenePoseScroll, xr_session: openxr::Session<openxr::Vulkan>, haptic: openxr::Action<openxr::Haptic>) -> Self {
        Self {
            pos: *pos,
            rot: *rot,
            click,
            firm_click,
            pause,
            scroll,
            xr_session,
            haptic,
        }
    }
}

impl ScenePose for XRPose {
    fn get_pos(&self) -> &Vector3<f32> {
        &self.pos
    }

    fn get_rot(&self) -> &Quaternion<f32> {
        &self.rot
    }

    fn get_click(&self) -> bool {
        self.click
    }

    fn get_firm_click(&self) -> bool {
        self.firm_click
    }

    fn get_pause_button(&self) -> bool {
        self.pause
    }

    fn get_scroll(&self) -> ScenePoseScroll {
        self.scroll
    }

    fn get_render(&self) -> bool {
        true
    }

    fn apply_haptic(&self) {
        if !crate::settings::Settings::haptics_enabled() {
            return;
        }

        let event = openxr::HapticVibration::new().duration(openxr::Duration::MIN_HAPTIC).frequency(openxr::FREQUENCY_UNSPECIFIED).amplitude(1.0);
        self.haptic.apply_feedback(&self.xr_session, openxr::Path::NULL, &event).expect("OpenXR apply_feedback() failed");
    }

    fn apply_haptic_preset(&self, duration: f32, amplitude: f32) {
        // Beat Saber HapticFeedbackManager.PlayHapticFeedback: nothing with haptic feedback off.
        if !crate::settings::Settings::haptics_enabled() {
            return;
        }

        let nanos = (duration.max(0.0) * 1.0e9) as i64;
        let event = openxr::HapticVibration::new().duration(openxr::Duration::from_nanos(nanos)).frequency(openxr::FREQUENCY_UNSPECIFIED).amplitude(amplitude.clamp(0.0, 1.0));
        let _ = self.haptic.apply_feedback(&self.xr_session, openxr::Path::NULL, &event); // Haptics are best effort.
    }
}

fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    // Parse "<width>x<height>", e.g. "2160x2160".

    let (width, height) = value.trim().split_once(['x', 'X'])?;
    let width: u32 = width.trim().parse().ok()?;
    let height: u32 = height.trim().parse().ok()?;

    (width > 0 && height > 0).then_some((width, height))
}

fn perspective(fov: &openxr::Fovf, near: f32, far: f32) -> Matrix4<f32> {
    // Calculate projection matrix.
    // Taken from https://github.com/KhronosGroup/OpenXR-SDK/blob/main/src/common/xr_linear.h->XrMatrix4x4f_CreateProjectionFov.
    // The matrix has been tweaked for Reverse-Z.

    let tan_left = Rad(fov.angle_left).tan();
    let tan_right = Rad(fov.angle_right).tan();
    let tan_up = Rad(fov.angle_up).tan();
    let tan_down = Rad(fov.angle_down).tan();

    let tan_width = tan_right - tan_left;
    let tan_height = tan_up - tan_down;

    Matrix4::new(
        2.0 / tan_width, 0.0, 0.0, 0.0,
        0.0, 2.0 / tan_height, 0.0, 0.0,
        (tan_right + tan_left) / tan_width, (tan_up + tan_down) / tan_height, near / (far - near), -1.0,
        0.0, 0.0, (far * near) / (far - near), 0.0
    )
}

// Foveated rendering with the runtime's fragment density maps (XR_FB_foveation_vulkan): creates
// the swapchain with foveation and returns it with its images and the density map (image and
// size) of each swapchain image.
#[expect(clippy::type_complexity)]
fn create_foveated_swapchain(session: &openxr::Session<openxr::Vulkan>, info: &openxr::SwapchainCreateInfo<openxr::Vulkan>) -> Result<(openxr::Swapchain<openxr::Vulkan>, Vec<u64>, Vec<(ash::vk::Image, [u32; 2])>), openxr::sys::Result> {
    let fp = session.instance().fp();

    let mut foveation_info = openxr::sys::SwapchainCreateInfoFoveationFB {
        ty: openxr::sys::SwapchainCreateInfoFoveationFB::TYPE,
        next: std::ptr::null_mut(),
        flags: openxr::sys::SwapchainCreateFoveationFlagsFB::FRAGMENT_DENSITY_MAP,
    };

    let create_info = openxr::sys::SwapchainCreateInfo {
        ty: openxr::sys::SwapchainCreateInfo::TYPE,
        next: &mut foveation_info as *mut _ as *const _,
        create_flags: info.create_flags,
        usage_flags: info.usage_flags,
        format: info.format as i64,
        sample_count: info.sample_count,
        width: info.width,
        height: info.height,
        face_count: info.face_count,
        array_size: info.array_size,
        mip_count: info.mip_count,
    };

    let mut handle = <openxr::sys::Swapchain as openxr::sys::Handle>::NULL;
    let result = unsafe { (fp.create_swapchain)(session.as_raw(), &create_info, &mut handle) };

    if result != openxr::sys::Result::SUCCESS {
        return Err(result);
    }

    let swapchain = unsafe { openxr::Swapchain::from_raw(session.clone(), handle) };

    let mut count = 0;
    let result = unsafe { (fp.enumerate_swapchain_images)(handle, 0, &mut count, std::ptr::null_mut()) };

    if result != openxr::sys::Result::SUCCESS || count == 0 {
        return Err(result);
    }

    let mut foveation_imgs: Vec<openxr::sys::SwapchainImageFoveationVulkanFB> = (0..count).map(|_| openxr::sys::SwapchainImageFoveationVulkanFB {
        ty: openxr::sys::SwapchainImageFoveationVulkanFB::TYPE,
        next: std::ptr::null_mut(),
        image: 0,
        width: 0,
        height: 0,
    }).collect();

    let mut imgs: Vec<openxr::sys::SwapchainImageVulkanKHR> = foveation_imgs.iter_mut().map(|foveation_img| openxr::sys::SwapchainImageVulkanKHR {
        ty: openxr::sys::SwapchainImageVulkanKHR::TYPE,
        next: foveation_img as *mut _ as *mut _,
        image: 0,
    }).collect();

    let result = unsafe { (fp.enumerate_swapchain_images)(handle, count, &mut count, imgs.as_mut_ptr() as *mut openxr::sys::SwapchainImageBaseHeader) };

    if result != openxr::sys::Result::SUCCESS || foveation_imgs.iter().any(|img| img.image == 0) {
        return Err(result);
    }

    let images = imgs.iter().map(|img| img.image as u64).collect();
    let maps = foveation_imgs.iter().map(|img| (ash::vk::Image::from_raw(img.image as u64), [img.width, img.height])).collect();

    Ok((swapchain, images, maps))
}

// Foveation profile of the runtime for a level (Meta: HighTop is High with the center moved up).
fn fb_level_profile(level: FoveationLevel) -> openxr::FoveationLevelProfile {
    openxr::FoveationLevelProfile {
        level: match level {
            FoveationLevel::Off => openxr::FoveationLevelFB::NONE,
            FoveationLevel::Low => openxr::FoveationLevelFB::LOW,
            FoveationLevel::Medium => openxr::FoveationLevelFB::MEDIUM,
            FoveationLevel::High | FoveationLevel::HighTop => openxr::FoveationLevelFB::HIGH,
        },
        vertical_offset: if level == FoveationLevel::HighTop { 10.0 } else { 0.0 },
        dynamic: openxr::FoveationDynamicFB::DISABLED,
    }
}

fn set_fb_profile(xr_inst: &openxr::Instance, swapchain: openxr::sys::Swapchain, profile: &openxr::FoveationProfileFB) -> bool {
    let Some(fp) = xr_inst.exts().fb_swapchain_update_state.as_ref() else {
        return false;
    };

    let state = openxr::sys::SwapchainStateFoveationFB {
        ty: openxr::sys::SwapchainStateFoveationFB::TYPE,
        next: std::ptr::null_mut(),
        flags: openxr::sys::SwapchainStateFoveationFlagsFB::EMPTY,
        profile: profile.as_raw(),
    };

    let result = unsafe { (fp.update_swapchain)(swapchain, &state as *const _ as *const openxr::sys::SwapchainStateBaseHeaderFB) };
    result == openxr::sys::Result::SUCCESS
}

// XR_EXT_eye_gaze_interaction: does the system support eye gaze?
fn eye_gaze_supported(xr_inst: &openxr::Instance, system: openxr::SystemId) -> bool {
    let mut gaze = openxr::sys::SystemEyeGazeInteractionPropertiesEXT {
        ty: openxr::sys::SystemEyeGazeInteractionPropertiesEXT::TYPE,
        next: std::ptr::null_mut(),
        supports_eye_gaze_interaction: false.into(),
    };

    let mut props: openxr::sys::SystemProperties = unsafe { std::mem::zeroed() };
    props.ty = openxr::sys::SystemProperties::TYPE;
    props.next = &mut gaze as *mut _ as *mut _;

    let result = unsafe { (xr_inst.fp().get_system_properties)(xr_inst.as_raw(), system, &mut props) };
    result == openxr::sys::Result::SUCCESS && bool::from(gaze.supports_eye_gaze_interaction)
}
