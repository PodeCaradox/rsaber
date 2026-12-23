// Textured meshes of an environment (Beat Saber: Custom/CustomParticles or Custom/Rain on a mesh
// renderer), see render/model/repo/texmesh.rs: flipbooks (Pyro's and Prodigy's crowd), textures
// switched by events (TextureIntSwitchEventEffect: Britney's tube, DaftPunk's visor texts) and
// Billie's rain.

use crate::environment::fogenv::gamma_to_linear;
use crate::environment::pack::{PackTexMesh, PackTexMeshMask, PackTexSwitch};
use crate::render::model::{InstShaderType, TEXMESH_CLIP, TEXMESH_HEIGHT_FOG, TEXMESH_SQUARE_ALPHA, TexMeshLook};

// PackTexMesh::kind, 0: added to the frame.
pub const TEXMESH_KIND_MAX: u32 = 1;
pub const TEXMESH_KIND_CLIP: u32 = 2;
pub const TEXMESH_KIND_RAIN: u32 = 3;

pub fn shader_of(kind: u32) -> InstShaderType {
    match kind {
        TEXMESH_KIND_MAX => InstShaderType::TexMeshMax,
        TEXMESH_KIND_CLIP => InstShaderType::TexMeshClip,
        TEXMESH_KIND_RAIN => InstShaderType::Rain,
        _ => InstShaderType::TexMeshAdd,
    }
}

// Cell of a flipbook (columns, rows, cells per second, cells shown only once) at time t with the
// position in the cell as the fraction, like flipbook_frame() of pn_envlit.wgsl.
fn flipbook_frame(t: f32, flipbook: &[f32; 4]) -> f32 {
    let frame = t * flipbook[2];
    let count = (flipbook[0] * flipbook[1]).trunc();
    if frame < count {
        return frame;
    }

    let loop_count = (count - flipbook[3]).trunc();
    loop_count * ((frame - flipbook[3]) / loop_count).fract() + flipbook[3]
}

// Scale and offset of the texture coordinates of a flipbook, layer of the frame relative to the
// first channel (a cell holds four frames in its channels).
fn flipbook_cell(t: f32, flipbook: &[f32; 4]) -> ([f32; 4], u32) {
    let frame = flipbook_frame(t, flipbook);
    let column = frame.floor() % flipbook[0];
    let row = flipbook[1] - 1.0 - (frame / flipbook[0]).floor();

    ([1.0 / flipbook[0], 1.0 / flipbook[1], column / flipbook[0], row / flipbook[1]], ((frame - frame.floor()) * 4.0).min(3.0) as u32)
}

// Scale and offset moved by pan (texture coordinates per second, before the scale).
fn panned(st: &[f32; 4], pan: &[f32; 2], t: f32) -> [f32; 4] {
    // The textures repeat.
    [st[0], st[1], st[2] + (t * pan[0] * st[0]).fract(), st[3] + (t * pan[1] * st[1]).fract()]
}

// Color of the material: linear, alpha.
pub fn base_color(pack: &PackTexMesh) -> [f32; 4] {
    let c = &pack.color;
    [gamma_to_linear(c[0]), gamma_to_linear(c[1]), gamma_to_linear(c[2]), c[3]]
}

// Instance data (see InstTexMeshBuf). layer: texture (switched) or the one of the material,
// time_offset: _TimeOffset set by a float FX event, color: _Color (linear, alpha).
pub fn get_look(pack: &PackTexMesh, layer_opt: Option<u32>, ts: f32, time_offset_opt: Option<f32>, color: &[f32; 4]) -> TexMeshLook {
    let color = [color[0] * pack.intensity, color[1] * pack.intensity, color[2] * pack.intensity, color[3]];
    let layer = layer_opt.unwrap_or(pack.tex);

    if pack.kind == TEXMESH_KIND_RAIN {
        return [pack.st, [0.0; 4], [0.0; 4], color, [0.0; 4], [layer as f32, -1.0, -1.0, 0.0], pack.params, pack.params2];
    }

    let t = if pack.freeze { 0.0 } else { ts } + time_offset_opt.unwrap_or(pack.time_offset);

    let (st, layer) = match &pack.flipbook {
        Some(flipbook) => {
            let (st, channel) = flipbook_cell(t.max(0.0), flipbook);
            (st, layer + channel)
        },
        None => (panned(&pack.st, &pack.pan, t), layer),
    };
    let mask = |mask: &Option<PackTexMeshMask>| mask.as_ref().map_or(([1.0, 1.0, 0.0, 0.0], -1.0, 0.0), |mask| (panned(&mask.st, &mask.pan, t), mask.tex as f32, mask.strength));
    let (mask_st, mask_layer, mask_strength) = mask(&pack.mask);
    let (mask2_st, mask2_layer, mask2_strength) = mask(&pack.mask2);

    let mut flags = 0;
    if pack.square {
        flags |= TEXMESH_SQUARE_ALPHA;
    }
    if pack.height_fog {
        flags |= TEXMESH_HEIGHT_FOG;
    }
    if pack.kind == TEXMESH_KIND_CLIP {
        flags |= TEXMESH_CLIP;
    }

    [
        st,
        mask_st,
        mask2_st,
        color,
        pack.fog,
        [layer as f32, mask_layer, mask2_layer, flags as f32],
        [mask_strength, mask2_strength, pack.white_boost, pack.remap.min(0.999)],
        [pack.alpha_mul, pack.cutout, pack.mip_bias.exp2(), 0.0],
    ]
}

// Layers selected by the events (time, event type, value): TextureIntSwitchEventEffect, the texture
// of the default value before the first event and for unknown values.
pub struct TexSwitch {
    default_opt: Option<u32>,
    timeline: Box<[(f32, Option<u32>)]>,
    fails: bool, // Reset when the level failed (events 0 to 15 with the value -1).
}

impl TexSwitch {
    pub fn new(pack: &PackTexSwitch, events: &[(f32, i32, i32)]) -> Self {
        let layer_of = |value: i32| pack.values.iter().find(|(v, _)| *v == value).map(|(_, layer)| *layer);
        let default_opt = layer_of(pack.default);

        Self {
            default_opt,
            timeline: events.iter().filter(|(_, event, _)| *event == pack.event).map(|(ts, _, value)| (*ts, layer_of(*value).or(default_opt))).collect(),
            fails: (0..=15).contains(&pack.event),
        }
    }

    pub fn eval(&self, ts: f32, failed: bool) -> Option<u32> {
        if failed && self.fails {
            return self.default_opt;
        }

        match self.timeline.partition_point(|(event_ts, _)| *event_ts <= ts) {
            0 => self.default_opt,
            count => self.timeline[count - 1].1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flipbook() {
        // Pyro's crowd: 1 column, 2 rows, 3 cells per second.
        let f = [1.0, 2.0, 3.0, 0.0];
        assert_eq!(flipbook_cell(0.0, &f), ([1.0, 0.5, 0.0, 0.5], 0)); // The first row is at the top.
        assert_eq!(flipbook_cell(0.1, &f).1, 1); // Frame 0.3: channel g.
        assert_eq!(flipbook_cell(0.5, &f), ([1.0, 0.5, 0.0, 0.0], 2)); // Frame 1.5: second row, channel b.
        assert_eq!(flipbook_cell(0.75, &f), ([1.0, 0.5, 0.0, 0.5], 1)); // Frame 2.25 = 0.25.

        // The first cell is shown only once.
        let f = [2.0, 2.0, 1.0, 1.0];
        assert!((flipbook_frame(3.5, &f) - 3.5).abs() < 1e-5);
        assert!((flipbook_frame(4.5, &f) - 1.5).abs() < 1e-5);
        assert_eq!(flipbook_cell(1.0, &f).0, [0.5, 0.5, 0.5, 0.5]);
    }

    #[test]
    fn texture_switch() {
        let pack = PackTexSwitch { event: 12, default: 0, values: vec![(0, 5), (3, 7)] };
        let switch = TexSwitch::new(&pack, &[(1.0, 12, 3), (2.0, 11, 0), (3.0, 12, 99)]);
        assert_eq!(switch.eval(0.0, false), Some(5));
        assert_eq!(switch.eval(1.0, false), Some(7));
        assert_eq!(switch.eval(2.5, false), Some(7));
        assert_eq!(switch.eval(3.0, false), Some(5)); // Unknown value: default.
        assert_eq!(switch.eval(2.5, true), Some(5));
    }

    #[test]
    fn frozen_panning() {
        // Britney's tube: only _TimeOffset moves the texture.
        let pack: PackTexMesh = serde_json::from_str(r#"{"kind": 1, "tex": 2, "st": [17, 8, -2, 1], "pan": [-0.05, 0], "freeze": true, "color": [1, 1, 1, 1]}"#).expect("texture mesh");
        let look = get_look(&pack, Some(4), 100.0, None, &[1.0; 4]);
        assert_eq!(look[0], [17.0, 8.0, -2.0, 1.0]);
        assert_eq!(look[5][0], 4.0);
        let look = get_look(&pack, None, 100.0, Some(1.0), &[1.0; 4]);
        assert!((look[0][2] + 2.85).abs() < 1e-5);
        assert_eq!(look[5][0], 2.0);
    }
}
