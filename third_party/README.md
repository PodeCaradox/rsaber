# Patched third-party crates

## wgpu-hal 30.0.1 (fragment density maps)

`wgpu-hal/` is wgpu-hal 30.0.1 from crates.io (MIT / Apache-2.0, see `LICENSE.MIT` and
`LICENSE.APACHE`), used through `[patch.crates-io]` in the workspace `Cargo.toml`. The only
changes are in `src/vulkan/` and add fragment density maps (Vulkan
`VK_EXT_fragment_density_map`) for foveated rendering, which wgpu doesn't support. rsaber uses them
in `lib/src/output/xrfdm.rs`.

Removed from the crate: the `examples/` directory and its `[[example]]` entries in `Cargo.toml`,
`Cargo.lock`.

Changes (all marked with "rsaber patch" in the code):

- `vulkan/mod.rs`
  - `RenderPassKey`: new field `fragment_density_map: bool`.
  - New `pub const FRAGMENT_DENSITY_MAP_FORMAT` (`R8G8_UNORM`).
  - New struct `FragmentDensityMaps` (neutral map, map per render target image, identities of the
    map views) and the field `DeviceShared::fragment_density_maps`.
  - `MAX_TOTAL_ATTACHMENTS` + 1 (room for the map attachment).
- `vulkan/adapter.rs`: `DeviceShared` construction initializes `fragment_density_maps`.
- `vulkan/device.rs`
  - `make_render_pass`: with `fragment_density_map`, an attachment (`FRAGMENT_DENSITY_MAP_FORMAT`,
    load/store don't care, layout `FRAGMENT_DENSITY_MAP_OPTIMAL_EXT`) is added after all other
    attachments and `VkRenderPassFragmentDensityMapCreateInfoEXT` is chained.
  - `create_render_pipeline`: the compatible render pass of multiview pipelines has the map
    attachment once maps are enabled (render pass compatibility, the validation layers check it).
  - New `impl DeviceShared`: `fragment_density_map_enabled`, `fragment_density_map_view`,
    `fragment_density_map_for`.
  - New public API on `vulkan::Device`: `fragment_density_map_extension_enabled`,
    `enable_fragment_density_map(neutral_view)`, `fragment_density_map_enabled`,
    `set_fragment_density_map(target_image, Option<view>)`.
- `vulkan/command.rs` (`begin_render_pass`): multiview render passes get the map registered for
  the image of the first color attachment or its resolve target, otherwise the neutral map; the
  map view is added to the framebuffer (and a dummy clear value).

How it works: once `enable_fragment_density_map` was called (before any multiview pipeline is
created), every multiview render pass and pipeline has the map attachment, so they stay compatible.
Maps are found by the target image, since wgpu-core records the render passes into Vulkan only at
the end of the command encoder.

To update wgpu: take the new wgpu-hal from crates.io (same version as wgpu), copy it over
`wgpu-hal/`, remove the examples again and re-apply the changes above (search the old copy for
"rsaber patch").
