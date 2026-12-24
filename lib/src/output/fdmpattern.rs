// Fragment density maps for foveated rendering (Vulkan VK_EXT_fragment_density_map): the levels
// and the density pattern. The pattern doesn't depend on Vulkan, so it can be tested everywhere
// (see xrfdm.rs for the Vulkan side).
//
// Beat Saber (Quest builds) has the levels of Unity's FoveatedRenderingLevel: Off, Low, Medium,
// High, HighTop (BeatSaber.Settings.QuestSettings.foveatedRenderingGameplay / ...Menu), the
// defaults are HighTop in the gameplay and Off in the menu (SettingPresets.DefaultQuestSettings).
// The patterns below aren't Meta's exact maps (they aren't documented), they follow the same
// idea: full density in the middle, then rings with 2x1, 2x2, 4x2 and 4x4 pixels per fragment.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FoveationLevel {
    Off,
    Low,
    Medium,
    High,
    HighTop, // High, with the sharp area moved up (the lower part of the view is coarser).
}

pub const FOVEATION_LEVELS: [FoveationLevel; 5] = [FoveationLevel::Off, FoveationLevel::Low, FoveationLevel::Medium, FoveationLevel::High, FoveationLevel::HighTop];

// Beat Saber defaults (SettingPresets.DefaultQuestSettings: foveatedRenderingGameplay = 4,
// foveatedRenderingMenu = 0).
pub const DEFAULT_GAMEPLAY_LEVEL: u32 = 4;
pub const DEFAULT_MENU_LEVEL: u32 = 0;

impl FoveationLevel {
    pub fn from_index(index: u32) -> Self {
        FOVEATION_LEVELS[(index as usize).min(FOVEATION_LEVELS.len() - 1)]
    }

    pub fn get_name(self) -> &'static str {
        match self {
            Self::Off => "Aus",
            Self::Low => "Niedrig",
            Self::Medium => "Mittel",
            Self::High => "Hoch",
            Self::HighTop => "Hoch (oben)",
        }
    }

    // Distances from the center (1 = from the center to the edge of the view) where the next
    // coarser stage (see STAGES) starts.
    fn thresholds(self) -> &'static [f32] {
        match self {
            Self::Off => &[],
            Self::Low => &[0.65, 0.95],
            Self::Medium => &[0.5, 0.75, 1.0],
            Self::High | Self::HighTop => &[0.4, 0.6, 0.85, 1.1],
        }
    }

    // Offset of the center (normalized image coordinates, y down).
    fn center_offset(self) -> [f32; 2] {
        match self {
            Self::HighTop => [0.0, -0.08],
            _ => [0.0, 0.0],
        }
    }
}

// Density (x, y) of the stages as UNORM8: 1, 1/2, 1/4. The fragment area is 1 / density; 127
// and 63 (slightly below 1/2 and 1/4) make sure that the areas are 2 and 4 pixels also on
// implementations that use the largest supported area not above 1 / density.
pub const FULL_DENSITY: u8 = 255;
const STAGES: [[u8; 2]; 5] = [[255, 255], [127, 255], [127, 127], [63, 127], [63, 63]];

// Size of the density map for a render size and texel size (one texel covers texel x texel
// pixels).
pub fn map_size(render_size: u32, texel_size: u32) -> u32 {
    render_size.div_ceil(texel_size.max(1)).max(1)
}

// Texel size of the density map: 32 pixels, within the limits of the implementation
// (VkPhysicalDeviceFragmentDensityMapPropertiesEXT, powers of two).
pub fn texel_size(min: u32, max: u32) -> u32 {
    32u32.clamp(min.max(1), max.max(min.max(1)))
}

// Density map with one layer per view: two bytes (density x, y) per texel, layer by layer, row by
// row. centers: center of the sharp area per view, normalized image coordinates (0..1, x right, y
// down).
pub fn density_map(width: u32, height: u32, centers: &[[f32; 2]], level: FoveationLevel) -> Vec<u8> {
    let thresholds = level.thresholds();
    let offset = level.center_offset();
    let mut data = Vec::with_capacity((width * height * 2) as usize * centers.len());

    for center in centers {
        let cx = center[0] + offset[0];
        let cy = center[1] + offset[1];

        for y in 0..height {
            for x in 0..width {
                let u = (x as f32 + 0.5) / width as f32;
                let v = (y as f32 + 0.5) / height as f32;
                let dx = (u - cx) * 2.0;
                let dy = (v - cy) * 2.0;
                let dist = (dx * dx + dy * dy).sqrt();

                let stage = thresholds.iter().filter(|threshold| dist > **threshold).count();
                data.extend_from_slice(&STAGES[stage.min(STAGES.len() - 1)]);
            }
        }
    }

    data
}

// Normalized image coordinates (0..1, x right, y down) of a direction in view space (x right, y
// up, -z forward) for the field of view of the view (angles in radians, left and down negative).
// None if the direction doesn't point forward.
pub fn view_center(dir: [f32; 3], fov: [f32; 4]) -> Option<[f32; 2]> {
    let [left, right, up, down] = fov;

    if dir[2] >= -1.0e-3 {
        return None;
    }

    let tan_x = dir[0] / -dir[2];
    let tan_y = dir[1] / -dir[2];

    let (tan_l, tan_r, tan_u, tan_d) = (left.tan(), right.tan(), up.tan(), down.tan());

    if tan_r - tan_l <= 0.0 || tan_u - tan_d <= 0.0 {
        return None;
    }

    let u = (tan_x - tan_l) / (tan_r - tan_l);
    let v = (tan_u - tan_y) / (tan_u - tan_d);
    Some([u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)])
}

// Centers are quantized, so a limited number of maps is needed (the maps are created once, see
// xrfdm.rs). Returns the cell and the center of the cell.
pub const CENTER_CELLS: u32 = 16;

pub fn quantize_center(center: [f32; 2]) -> ([u8; 2], [f32; 2]) {
    let cell = center.map(|value| ((value.clamp(0.0, 1.0) * CENTER_CELLS as f32) as u32).min(CENTER_CELLS - 1) as u8);
    let quantized = cell.map(|cell| (cell as f32 + 0.5) / CENTER_CELLS as f32);
    (cell, quantized)
}

// The cells (of both views) nearest to the wanted ones, for the time until their map is ready.
pub fn nearest_map(wanted: &[[u8; 2]; 2], ready: impl Iterator<Item = [[u8; 2]; 2]>) -> Option<[[u8; 2]; 2]> {
    let dist = |cells: &[[u8; 2]; 2]| -> u32 {
        cells.iter().flatten().zip(wanted.iter().flatten()).map(|(a, b)| u32::from(a.abs_diff(*b)).pow(2)).sum()
    };

    // The cells break a tie, so the choice doesn't depend on the order.
    ready.min_by_key(|cells| (dist(cells), *cells))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texel(data: &[u8], width: u32, height: u32, layer: u32, x: u32, y: u32) -> [u8; 2] {
        let index = ((layer * height + y) * width + x) as usize * 2;
        [data[index], data[index + 1]]
    }

    #[test]
    fn size_of_the_map() {
        let data = density_map(68, 70, &[[0.5, 0.5], [0.5, 0.5]], FoveationLevel::High);
        assert_eq!(data.len(), 68 * 70 * 2 * 2);
        assert_eq!(map_size(2160, 32), 68);
        assert_eq!(map_size(2048, 32), 64);
        assert_eq!(texel_size(16, 64), 32);
        assert_eq!(texel_size(64, 256), 64);
        assert_eq!(texel_size(8, 16), 16);
    }

    #[test]
    fn off_is_full_density() {
        let data = density_map(16, 16, &[[0.5, 0.5]], FoveationLevel::Off);
        assert!(data.iter().all(|value| *value == FULL_DENSITY));
    }

    #[test]
    fn full_density_in_the_center_coarser_at_the_edges() {
        for level in [FoveationLevel::Low, FoveationLevel::Medium, FoveationLevel::High, FoveationLevel::HighTop] {
            let data = density_map(64, 64, &[[0.5, 0.5]], level);
            assert_eq!(texel(&data, 64, 64, 0, 32, 32), [255, 255], "{level:?}");

            let corner = texel(&data, 64, 64, 0, 0, 0);
            assert!(corner[0] < 255, "{level:?}");
        }

        // Low never goes below half density.
        let data = density_map(64, 64, &[[0.5, 0.5]], FoveationLevel::Low);
        assert!(data.iter().all(|value| *value >= 127));

        // High reaches a quarter in the corners.
        let data = density_map(64, 64, &[[0.5, 0.5]], FoveationLevel::High);
        assert_eq!(texel(&data, 64, 64, 0, 0, 0), [63, 63]);
    }

    #[test]
    fn density_falls_off_with_the_distance() {
        let data = density_map(64, 64, &[[0.5, 0.5]], FoveationLevel::Medium);
        let mut prev = [255, 255];

        for x in (0..32).rev() {
            let value = texel(&data, 64, 64, 0, x, 32);
            assert!(value[0] <= prev[0] && value[1] <= prev[1]);
            prev = value;
        }
    }

    #[test]
    fn high_top_is_sharper_at_the_top() {
        let data = density_map(64, 64, &[[0.5, 0.5]], FoveationLevel::HighTop);
        let sum = |y: u32| (0..64).map(|x| texel(&data, 64, 64, 0, x, y).iter().map(|v| *v as u32).sum::<u32>()).sum::<u32>();
        assert!(sum(4) > sum(59));
    }

    #[test]
    fn one_center_per_layer() {
        let data = density_map(64, 64, &[[0.2, 0.5], [0.8, 0.5]], FoveationLevel::High);
        assert_eq!(texel(&data, 64, 64, 0, 13, 32), [255, 255]);
        assert_eq!(texel(&data, 64, 64, 1, 51, 32), [255, 255]);
        assert!(texel(&data, 64, 64, 0, 51, 32)[0] < 255);
        assert!(texel(&data, 64, 64, 1, 13, 32)[0] < 255);
    }

    #[test]
    fn center_of_a_direction() {
        let deg = |d: f32| d.to_radians();
        let fov = [deg(-45.0), deg(45.0), deg(45.0), deg(-45.0)];

        let center = view_center([0.0, 0.0, -1.0], fov).unwrap();
        assert!((center[0] - 0.5).abs() < 1.0e-5 && (center[1] - 0.5).abs() < 1.0e-5);

        // Up and to the right: x > 0.5, y < 0.5 (y down).
        let center = view_center([0.3, 0.3, -1.0], fov).unwrap();
        assert!((center[0] - 0.65).abs() < 1.0e-5 && (center[1] - 0.35).abs() < 1.0e-5);

        // Asymmetric field of view (like a left eye): straight ahead is right of the middle.
        let center = view_center([0.0, 0.0, -1.0], [deg(-50.0), deg(40.0), deg(45.0), deg(-45.0)]).unwrap();
        assert!(center[0] > 0.5);

        assert!(view_center([0.0, 0.0, 1.0], fov).is_none());
    }

    #[test]
    fn quantized_centers() {
        let (cell, center) = quantize_center([0.5, 0.0]);
        assert_eq!(cell, [8, 0]);
        assert!((center[0] - 8.5 / 16.0).abs() < 1.0e-6 && (center[1] - 0.5 / 16.0).abs() < 1.0e-6);
        assert_eq!(quantize_center([1.0, 2.0]).0, [15, 15]);
    }

    #[test]
    fn nearest_ready_map() {
        let center = [[8, 8], [7, 8]];
        let left = [[2, 8], [1, 8]];

        assert_eq!(nearest_map(&center, [].into_iter()), None);
        assert_eq!(nearest_map(&left, [center, left].into_iter()), Some(left));
        assert_eq!(nearest_map(&[[4, 8], [3, 8]], [center, left].into_iter()), Some(left));
        assert_eq!(nearest_map(&[[15, 0], [14, 0]], [left, center].into_iter()), Some(center));

        // Same distance: independent of the order.
        let tie = [[5, 8], [4, 8]];
        assert_eq!(nearest_map(&tie, [center, left].into_iter()), nearest_map(&tie, [left, center].into_iter()));
    }
}
