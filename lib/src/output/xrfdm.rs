// Foveated rendering with fragment density maps (Vulkan VK_EXT_fragment_density_map) for the XR
// output. wgpu doesn't support fragment density maps, rsaber uses a patched wgpu-hal (see
// third_party/README.md): every multiview render pass gets a fragment density map attachment,
// the map is chosen by the image of the first color attachment (registered below) or the neutral
// map (full density) is used.
//
// Two sources of maps:
// - Runtime: the OpenXR runtime hands out one map per swapchain image (XR_FB_foveation +
//   XR_FB_foveation_vulkan + XR_FB_swapchain_update_state), the level is set with a foveation
//   profile (see xr.rs).
// - Own: rsaber creates the maps (fdmpattern.rs), centered straight ahead or, with eye tracking
//   (XR_EXT_eye_gaze_interaction), where the player looks. The maps never change after they are
//   created (the implementation reads them while the command buffer is recorded), a set of
//   quantized centers is kept instead. A new map is uploaded in the background, until it is ready
//   the nearest map is used (waiting for the GPU in the middle of a song would drop frames).

use std::collections::HashMap;
use std::ffi::CStr;

use ash::vk;

use super::fdmpattern::{self, FoveationLevel};

// How many own maps are kept (each map is small, e.g. 68 x 68 x 2 layers x 2 bytes).
const MAX_MAPS: usize = 64;

// Maps that are no longer used are destroyed after this many frames (they can still be used by
// frames in flight).
const RETIRE_FRAMES: u64 = 8;

// What the Vulkan implementation supports.
#[derive(Clone, Copy, Debug)]
pub struct FdmSupport {
    pub min_texel: [u32; 2],
    pub max_texel: [u32; 2],
}

impl FdmSupport {
    // Checks the extension, the features (fragmentDensityMap and, since wgpu's images aren't
    // subsampled, fragmentDensityMapNonSubsampledImages) and the format. Err: the reason why it
    // can't be used.
    pub fn query(vk_inst: &ash::Instance, phys_dev: vk::PhysicalDevice) -> Result<Self, &'static str> {
        let has_ext = unsafe { vk_inst.enumerate_device_extension_properties(phys_dev) }
            .map(|props| props.iter().any(|prop| prop.extension_name_as_c_str().is_ok_and(|name| name == ash::ext::fragment_density_map::NAME)))
            .unwrap_or(false);

        if !has_ext {
            return Err("Vulkan-Treiber ohne VK_EXT_fragment_density_map");
        }

        let mut fdm_features = vk::PhysicalDeviceFragmentDensityMapFeaturesEXT::default();
        let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut fdm_features);
        unsafe { vk_inst.get_physical_device_features2(phys_dev, &mut features) };

        if fdm_features.fragment_density_map == vk::FALSE {
            return Err("fragmentDensityMap nicht unterstützt");
        }

        if fdm_features.fragment_density_map_non_subsampled_images == vk::FALSE {
            return Err("fragmentDensityMapNonSubsampledImages nicht unterstützt");
        }

        let format_props = unsafe { vk_inst.get_physical_device_format_properties(phys_dev, wgpu::hal::vulkan::FRAGMENT_DENSITY_MAP_FORMAT) };

        if !format_props.optimal_tiling_features.contains(vk::FormatFeatureFlags::FRAGMENT_DENSITY_MAP_EXT) {
            return Err("R8G8_UNORM nicht als Dichtekarte nutzbar");
        }

        let mut fdm_props = vk::PhysicalDeviceFragmentDensityMapPropertiesEXT::default();
        let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut fdm_props);
        unsafe { vk_inst.get_physical_device_properties2(phys_dev, &mut props) };

        Ok(Self {
            min_texel: [fdm_props.min_fragment_density_texel_size.width, fdm_props.min_fragment_density_texel_size.height],
            max_texel: [fdm_props.max_fragment_density_texel_size.width, fdm_props.max_fragment_density_texel_size.height],
        })
    }

    pub fn extension_name() -> &'static CStr {
        ash::ext::fragment_density_map::NAME
    }

    // Features to enable at device creation (add to the pNext chain of VkDeviceCreateInfo).
    pub fn device_features() -> vk::PhysicalDeviceFragmentDensityMapFeaturesEXT<'static> {
        vk::PhysicalDeviceFragmentDensityMapFeaturesEXT::default()
            .fragment_density_map(true)
            .fragment_density_map_non_subsampled_images(true)
    }
}

struct MapImage {
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

// Upload of a map which is still running on the GPU.
struct MapUpload {
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
}

// Key of an own map: level and the quantized center of each view.
type MapKey = (FoveationLevel, [[u8; 2]; 2]);

pub struct Foveation {
    vk_dev: ash::Device,
    vk_queue: vk::Queue,
    cmd_pool: vk::CommandPool,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    map_size: [u32; 2],
    texel: [u32; 2],
    neutral: MapImage,
    maps: HashMap<MapKey, (MapImage, u64)>, // With the frame of the last use.
    pending_opt: Option<(MapKey, MapImage, MapUpload)>, // One new map at a time.
    retired: Vec<(MapImage, u64)>, // With the frame when it was retired.
    runtime_views: Vec<vk::ImageView>, // Views of the runtime's maps, by swapchain image index.
    bound: Vec<vk::Image>, // Render targets which have a map registered.
    frame: u64,
    _keep_alive: Box<dyn std::any::Any>, // Keeps the Vulkan device alive (see xr.rs DropGuard).
}

impl Foveation {
    // Creates the neutral map and enables fragment density maps in wgpu-hal. Must be called
    // before any multiview pipeline or render pass is created.
    #[expect(clippy::too_many_arguments)]
    pub fn new(vk_inst: &ash::Instance, vk_dev: &ash::Device, phys_dev: vk::PhysicalDevice, queue_family_index: u32, support: &FdmSupport, render_size: [u32; 2], hal_dev: &wgpu::hal::vulkan::Device, keep_alive: Box<dyn std::any::Any>) -> Result<Self, vk::Result> {
        let vk_queue = unsafe { vk_dev.get_device_queue(queue_family_index, 0) };
        let cmd_pool = unsafe {
            vk_dev.create_command_pool(&vk::CommandPoolCreateInfo::default()
                .queue_family_index(queue_family_index)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT | vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)
        }?;
        let mem_props = unsafe { vk_inst.get_physical_device_memory_properties(phys_dev) };

        let texel = [0, 1].map(|axis| fdmpattern::texel_size(support.min_texel[axis], support.max_texel[axis]));
        let map_size = [0, 1].map(|axis| fdmpattern::map_size(render_size[axis], texel[axis]));

        let mut fov = Self {
            vk_dev: vk_dev.clone(),
            vk_queue,
            cmd_pool,
            mem_props,
            map_size,
            texel,
            neutral: MapImage { image: vk::Image::null(), memory: vk::DeviceMemory::null(), view: vk::ImageView::null() },
            maps: HashMap::new(),
            pending_opt: None,
            retired: Vec::new(),
            runtime_views: Vec::new(),
            bound: Vec::new(),
            frame: 0,
            _keep_alive: keep_alive,
        };

        // The neutral map is used by all other multiview render passes (e.g. the fog prepass),
        // so it has to cover the largest render target (the render size): at least
        // ceil(size / maxFragmentDensityTexelSize) texels, the size of the own maps is enough.
        let neutral_size = map_size;
        let data = vec![fdmpattern::FULL_DENSITY; (neutral_size[0] * neutral_size[1] * 2 * 2) as usize];
        let (neutral, upload) = fov.create_map(neutral_size, &data)?;
        fov.neutral = neutral;
        fov.finish_upload(upload)?;

        unsafe { hal_dev.enable_fragment_density_map(fov.neutral.view) };

        Ok(fov)
    }

    pub fn get_map_size(&self) -> [u32; 2] {
        self.map_size
    }

    pub fn get_texel(&self) -> [u32; 2] {
        self.texel
    }

    // Maps of the runtime (XR_FB_foveation_vulkan), one per swapchain image: creates the views.
    pub fn set_runtime_maps(&mut self, images: &[(vk::Image, [u32; 2])]) -> Result<(), vk::Result> {
        for (image, _) in images {
            let view = self.create_view(*image)?;
            self.runtime_views.push(view);
        }

        Ok(())
    }

    pub fn has_runtime_maps(&self) -> bool {
        !self.runtime_views.is_empty()
    }

    // Called once per frame before rendering: registers the map for the render targets (images
    // of the multisample buffer and the swapchain, see OutputDevice::get_foveated_targets).
    // choice: None: no foveation, Some(Runtime(index)): the runtime's map of the swapchain image,
    // Some(Own(level, centers)): an own map.
    pub fn update(&mut self, hal_dev: &wgpu::hal::vulkan::Device, targets: &[vk::Image], choice: Option<FdmChoice>) {
        self.frame += 1;

        let view_opt = match choice {
            None => None,
            Some(FdmChoice::Runtime(index)) => self.runtime_views.get(index).copied(),
            Some(FdmChoice::Own(level, centers)) => {
                if level == FoveationLevel::Off {
                    None
                } else {
                    self.own_map(level, centers)
                }
            },
        };

        for image in self.bound.drain(..) {
            if !targets.contains(&image) || view_opt.is_none() {
                unsafe { hal_dev.set_fragment_density_map(image, None) };
            }
        }

        if let Some(view) = view_opt {
            for image in targets {
                unsafe { hal_dev.set_fragment_density_map(*image, Some(view)) };
            }

            self.bound.extend_from_slice(targets);
        }

        // Destroy maps which are no longer used by frames in flight.

        let frame = self.frame;
        let (old, keep): (Vec<_>, Vec<_>) = self.retired.drain(..).partition(|(_, retired)| frame >= retired + RETIRE_FRAMES);
        self.retired = keep;

        for (map, _) in old {
            self.destroy_map(map);
        }
    }

    fn own_map(&mut self, level: FoveationLevel, centers: [[f32; 2]; 2]) -> Option<vk::ImageView> {
        self.poll_upload();

        let quantized = centers.map(fdmpattern::quantize_center);
        let key = (level, quantized.map(|(cell, _)| cell));

        if !self.maps.contains_key(&key) && self.pending_opt.is_none() {
            let data = fdmpattern::density_map(self.map_size[0], self.map_size[1], &quantized.map(|(_, center)| center), level);

            if let Ok((map, upload)) = self.create_map(self.map_size, &data) {
                self.pending_opt = Some((key, map, upload));
            }
        }

        // The map of the key or, until it is ready, the nearest one of the level. The first map
        // of a level is waited for (start, changed setting, menu <-> song).

        let find = |maps: &HashMap<MapKey, (MapImage, u64)>| fdmpattern::nearest_map(&key.1, maps.keys().filter(|(map_level, _)| *map_level == level).map(|(_, cells)| *cells));

        let cells_opt = match find(&self.maps) {
            None => {
                self.wait_upload();

                if !self.maps.contains_key(&key) {
                    // The upload was the one of another level.
                    let data = fdmpattern::density_map(self.map_size[0], self.map_size[1], &quantized.map(|(_, center)| center), level);

                    if let Ok((map, upload)) = self.create_map(self.map_size, &data) {
                        self.pending_opt = Some((key, map, upload));
                        self.wait_upload();
                    }
                }

                find(&self.maps)
            },
            cells_opt => cells_opt,
        };

        let (map, last_use) = self.maps.get_mut(&(level, cells_opt?))?;
        *last_use = self.frame;
        Some(map.view)
    }

    // Takes over the pending map if the GPU has finished its upload.
    fn poll_upload(&mut self) {
        // Err (device lost): finish_upload() returns the error too.
        if let Some((_, _, upload)) = &self.pending_opt && !matches!(unsafe { self.vk_dev.get_fence_status(upload.fence) }, Ok(false)) {
            self.wait_upload();
        }
    }

    // Waits for the pending map and takes it over.
    fn wait_upload(&mut self) {
        let Some((key, map, upload)) = self.pending_opt.take() else {
            return;
        };

        if self.finish_upload(upload).is_err() {
            self.destroy_map(map);
            return;
        }

        // Make room: the least recently used map is retired.

        if self.maps.len() >= MAX_MAPS && let Some(oldest) = self.maps.iter().min_by_key(|(_, (_, last_use))| *last_use).map(|(key, _)| *key) {
            let (map, _) = self.maps.remove(&oldest).unwrap();
            self.retired.push((map, self.frame));
        }

        self.maps.insert(key, (map, self.frame));
    }

    // Waits for the upload (returns at once if it is done) and frees its resources.
    fn finish_upload(&self, upload: MapUpload) -> Result<(), vk::Result> {
        unsafe {
            let result = self.vk_dev.wait_for_fences(&[upload.fence], true, u64::MAX);
            self.vk_dev.destroy_fence(upload.fence, None);
            self.vk_dev.free_command_buffers(self.cmd_pool, &[upload.cmd]);
            self.vk_dev.destroy_buffer(upload.buffer, None);
            self.vk_dev.free_memory(upload.memory, None);
            result
        }
    }

    fn find_memory_type(&self, type_bits: u32, flags: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem_props.memory_type_count).find(|index| type_bits & (1 << index) != 0 && self.mem_props.memory_types[*index as usize].property_flags.contains(flags))
    }

    fn create_view(&self, image: vk::Image) -> Result<vk::ImageView, vk::Result> {
        unsafe {
            self.vk_dev.create_image_view(&vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                .format(wgpu::hal::vulkan::FRAGMENT_DENSITY_MAP_FORMAT)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 2,
                }), None)
        }
    }

    // Creates a map with two layers (one per eye) and uploads the data (layer by layer, two
    // bytes per texel). The map must not be used before the upload is finished (see
    // finish_upload()): the implementation reads it when a render pass is recorded.
    fn create_map(&self, size: [u32; 2], data: &[u8]) -> Result<(MapImage, MapUpload), vk::Result> {
        let dev = &self.vk_dev;

        let image = unsafe {
            dev.create_image(&vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(wgpu::hal::vulkan::FRAGMENT_DENSITY_MAP_FORMAT)
                .extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 })
                .mip_levels(1)
                .array_layers(2)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(vk::ImageUsageFlags::FRAGMENT_DENSITY_MAP_EXT | vk::ImageUsageFlags::TRANSFER_DST)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED), None)
        }?;

        let req = unsafe { dev.get_image_memory_requirements(image) };
        let mem_type = self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|| self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty()))
            .ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)?;
        let memory = unsafe { dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(mem_type), None) }?;
        unsafe { dev.bind_image_memory(image, memory, 0) }?;

        // Staging buffer.

        let buf_size = data.len() as vk::DeviceSize;
        let buffer = unsafe { dev.create_buffer(&vk::BufferCreateInfo::default().size(buf_size).usage(vk::BufferUsageFlags::TRANSFER_SRC).sharing_mode(vk::SharingMode::EXCLUSIVE), None) }?;
        let buf_req = unsafe { dev.get_buffer_memory_requirements(buffer) };
        let buf_type = self.find_memory_type(buf_req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT).ok_or(vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
        let buf_memory = unsafe { dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(buf_req.size).memory_type_index(buf_type), None) }?;

        let result = (|| -> Result<(vk::CommandBuffer, vk::Fence), vk::Result> {
            unsafe {
                dev.bind_buffer_memory(buffer, buf_memory, 0)?;
                let ptr = dev.map_memory(buf_memory, 0, buf_size, vk::MemoryMapFlags::empty())?;
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
                dev.unmap_memory(buf_memory);

                let cmd = dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.cmd_pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))?[0];
                dev.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;

                let range = vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 2,
                };

                let to_transfer = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range);
                dev.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[to_transfer]);

                let region = vk::BufferImageCopy::default()
                    .buffer_offset(0)
                    .image_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 2,
                    })
                    .image_extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 });
                dev.cmd_copy_buffer_to_image(cmd, buffer, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);

                let to_fdm = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::FRAGMENT_DENSITY_MAP_READ_EXT)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::FRAGMENT_DENSITY_MAP_OPTIMAL_EXT)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range);
                dev.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::FRAGMENT_DENSITY_PROCESS_EXT, vk::DependencyFlags::empty(), &[], &[], &[to_fdm]);

                dev.end_command_buffer(cmd)?;

                let fence = dev.create_fence(&vk::FenceCreateInfo::default(), None)?;
                let cmds = [cmd];
                let submit = vk::SubmitInfo::default().command_buffers(&cmds);

                if let Err(err) = dev.queue_submit(self.vk_queue, &[submit], fence) {
                    dev.destroy_fence(fence, None);
                    dev.free_command_buffers(self.cmd_pool, &cmds);
                    return Err(err);
                }

                Ok((cmd, fence))
            }
        })();

        let (cmd, fence) = match result {
            Ok(submitted) => submitted,
            Err(err) => {
                unsafe {
                    dev.destroy_buffer(buffer, None);
                    dev.free_memory(buf_memory, None);
                    dev.destroy_image(image, None);
                    dev.free_memory(memory, None);
                }

                return Err(err);
            },
        };

        let upload = MapUpload { cmd, fence, buffer, memory: buf_memory };

        match self.create_view(image) {
            Ok(view) => Ok((MapImage { image, memory, view }, upload)),
            Err(err) => {
                let _ = self.finish_upload(upload);

                unsafe {
                    dev.destroy_image(image, None);
                    dev.free_memory(memory, None);
                }

                Err(err)
            },
        }
    }

    fn destroy_map(&self, map: MapImage) {
        unsafe {
            self.vk_dev.destroy_image_view(map.view, None);
            self.vk_dev.destroy_image(map.image, None);
            self.vk_dev.free_memory(map.memory, None);
        }
    }
}

impl Drop for Foveation {
    fn drop(&mut self) {
        // The device is idle when the output is dropped (OpenXR session ended).

        unsafe {
            let _ = self.vk_dev.device_wait_idle();
        }

        if let Some((_, map, upload)) = self.pending_opt.take() {
            let _ = self.finish_upload(upload);
            self.destroy_map(map);
        }

        for (map, _) in std::mem::take(&mut self.maps).into_values() {
            self.destroy_map(map);
        }

        for (map, _) in std::mem::take(&mut self.retired) {
            self.destroy_map(map);
        }

        for view in std::mem::take(&mut self.runtime_views) {
            unsafe { self.vk_dev.destroy_image_view(view, None) };
        }

        let neutral = std::mem::replace(&mut self.neutral, MapImage { image: vk::Image::null(), memory: vk::DeviceMemory::null(), view: vk::ImageView::null() });

        if neutral.image != vk::Image::null() {
            self.destroy_map(neutral);
        }

        unsafe { self.vk_dev.destroy_command_pool(self.cmd_pool, None) };
    }
}

#[derive(Clone, Copy, Debug)]
pub enum FdmChoice {
    Runtime(usize),
    Own(FoveationLevel, [[f32; 2]; 2]),
}
