// Textured meshes of an environment (Beat Saber: Custom/CustomParticles or Custom/Rain on a mesh
// renderer), see render/model/repo/texmesh.rs: flipbooks (Pyro's and Prodigy's crowd), textures
// switched by events (TextureIntSwitchEventEffect: Britney's tube, DaftPunk's visor texts) and
// Billie's rain, glows in the color of a light (chevrons, light glows, laser sources; the ones with
// more features have their own shader with variants, see get_glow_look()).

use cgmath::{InnerSpace, Matrix3, Quaternion, Vector3};

use crate::environment::fogenv::gamma_to_linear;
use crate::environment::pack::{PackGlow, PackTexMesh, PackTexMeshMask, PackTexSwitch};
use crate::render::model::{GLOW_ALIGN, GLOW_ALIGN_SQUARE, GLOW_BOOST, GLOW_CLIP, GLOW_CURVE, GLOW_DISTORT, GLOW_FOG, GLOW_FRAMES, GLOW_GRADIENT, GLOW_HEIGHT_FOG, GLOW_MASK, GLOW_MASK2, GLOW_MASK2_MASKED_ADD, GLOW_MASK2_UV1, GLOW_MASK_ADD, GLOW_MASK_CLAMP, GLOW_MASK_MASKED_ADD, GLOW_MASK_UV1, GLOW_PIXELATE, GLOW_SECOND, GLOW_SPECTRO, GLOW_SQUARE_ALPHA, GLOW_TEXTURE, GLOW_TEXTURE_MIRROR, GLOW_TEXTURE_RGB, GLOW_VERTEX_ALPHA, GLOW_VERTEX_RED, GLOW_VERTEX_RGB, GLOW_VERTEX_SQUARE, GLOW_WRAP, InstShaderType, TEXMESH_ALIGN, TEXMESH_ALIGN_SQUARE, TEXMESH_CLIP, TEXMESH_HEIGHT_FOG, TEXMESH_MASK_ADD, TEXMESH_SQUARE_ALPHA, TEXMESH_SRC_ALPHA, TexMeshLook};

// PackTexMesh::kind, 0: added to the frame.
pub const TEXMESH_KIND_MAX: u32 = 1;
pub const TEXMESH_KIND_CLIP: u32 = 2;
pub const TEXMESH_KIND_RAIN: u32 = 3;
pub const TEXMESH_KIND_GLOW: u32 = 4; // See PackGlow.

pub fn shader_of(kind: u32) -> InstShaderType {
    match kind {
        TEXMESH_KIND_MAX => InstShaderType::TexMeshMax,
        TEXMESH_KIND_CLIP => InstShaderType::TexMeshClip,
        TEXMESH_KIND_RAIN => InstShaderType::Rain,
        TEXMESH_KIND_GLOW => InstShaderType::GlowMesh,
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
    linear_color(&pack.color)
}

pub fn linear_color(c: &[f32; 4]) -> [f32; 4] {
    [gamma_to_linear(c[0]), gamma_to_linear(c[1]), gamma_to_linear(c[2]), c[3]]
}

// Instance data (see InstTexMeshBuf). layer: texture (switched) or the one of the material,
// time_offset, mask_strength: _TimeOffset, _MaskStrength set by float FX events, color: _Color
// (linear, alpha).
pub fn get_look(pack: &PackTexMesh, layer_opt: Option<u32>, ts: f32, time_offset_opt: Option<f32>, mask_strength_opt: Option<f32>, color: &[f32; 4]) -> TexMeshLook {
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
    let mask_strength = mask_strength_opt.unwrap_or(mask_strength);
    let (mut mask2_st, mask2_layer, mask2_strength) = mask(&pack.mask2);

    let mut flags = 0;
    if pack.square {
        flags |= TEXMESH_SQUARE_ALPHA;
    }
    if pack.height_fog {
        flags |= TEXMESH_HEIGHT_FOG;
    }
    if pack.kind == TEXMESH_KIND_CLIP && pack.premul.is_none() {
        flags |= TEXMESH_CLIP;
    }
    if pack.mask_add {
        flags |= TEXMESH_MASK_ADD;
    }
    if pack.src_alpha {
        flags |= TEXMESH_SRC_ALPHA;
    }
    if let Some([factor, offset]) = pack.align {
        // Never together with a second mask.
        flags |= if pack.align_square { TEXMESH_ALIGN | TEXMESH_ALIGN_SQUARE } else { TEXMESH_ALIGN };
        mask2_st = [factor, offset, 0.0, 0.0];
    }

    [
        st,
        mask_st,
        mask2_st,
        color,
        pack.fog,
        [layer as f32, mask_layer, mask2_layer, flags as f32],
        [mask_strength, mask2_strength, pack.white_boost, pack.remap.min(0.999)],
        [pack.alpha_mul, pack.cutout, pack.mip_bias.exp2(), pack.premul.unwrap_or(0.0)],
    ]
}

// Shader variant of a glow (GLOW_*): glows with the same keywords share it.
pub fn glow_variant(pack: &PackTexMesh, glow: &PackGlow) -> u32 {
    let mut variant = 0;
    let mut add = |used: bool, feature: u32| if used {
        variant |= feature;
    };

    add(!glow.no_tex, GLOW_TEXTURE);
    add(pack.square, GLOW_SQUARE_ALPHA);
    add(!glow.no_fog, GLOW_FOG);
    add(!glow.no_fog && pack.height_fog, GLOW_HEIGHT_FOG);
    add(pack.white_boost != 0.0, GLOW_BOOST);
    add(glow.mirror, GLOW_TEXTURE_MIRROR);
    add(glow.tex_color, GLOW_TEXTURE_RGB);
    add(glow.gradient.is_some(), GLOW_GRADIENT);
    if pack.mask.is_some() {
        add(true, GLOW_MASK);
        add(glow.mask_blend == 1, GLOW_MASK_ADD);
        add(glow.mask_blend == 2, GLOW_MASK_MASKED_ADD);
        add(glow.mask_uv1, GLOW_MASK_UV1);
        add(glow.mask_clamp, GLOW_MASK_CLAMP);
    }
    if pack.mask2.is_some() {
        add(true, GLOW_MASK2);
        add(glow.mask2_blend == 2, GLOW_MASK2_MASKED_ADD);
        add(glow.mask2_uv1, GLOW_MASK2_UV1);
    }
    if pack.align.is_some() {
        add(true, GLOW_ALIGN);
        add(pack.align_square, GLOW_ALIGN_SQUARE);
    }
    if glow.vertex_alpha > 0 {
        add(true, GLOW_VERTEX_ALPHA);
        add(glow.vertex_alpha == 2, GLOW_VERTEX_SQUARE);
        add(glow.vertex_red, GLOW_VERTEX_RED);
    }
    add(glow.vertex_rgb, GLOW_VERTEX_RGB);
    add(glow.distort.is_some(), GLOW_DISTORT);
    add(glow.second.is_some(), GLOW_SECOND);
    add(glow.blend_frames, GLOW_FRAMES);
    add(glow.pixelate.is_some(), GLOW_PIXELATE);
    add(glow.clip, GLOW_CLIP);
    add(glow.spectro.is_some(), GLOW_SPECTRO);
    add(glow.curve, GLOW_CURVE);
    add(glow.wrap, GLOW_WRAP);

    variant
}

// Values set by events.
#[derive(Default)]
pub struct GlowFx {
    pub time_offset_opt: Option<f32>,
    pub mask_strength_opt: Option<f32>,
    pub distort_strength_opt: Option<f32>,
    pub st_opt: Option<[f32; 4]>,
    pub padding_opt: Option<[f32; 4]>,
}

// Instance data of a glow, see VertexIn of pn_glowmesh.wgsl. layer_opt: switched texture, color, second_color: linear, alpha.
pub fn get_glow_look(pack: &PackTexMesh, glow: &PackGlow, layer_opt: Option<u32>, ts: f32, fx: &GlowFx, color: &[f32; 4], second_color: &[f32; 4]) -> TexMeshLook {
    let t = if pack.freeze { 0.0 } else { ts } + fx.time_offset_opt.unwrap_or(pack.time_offset);
    let scaled = |color: &[f32; 4], alpha: f32| [color[0] * pack.intensity, color[1] * pack.intensity, color[2] * pack.intensity, alpha];

    let mut look = [[0.0; 4]; 8];
    let mut layers = [layer_opt.unwrap_or(pack.tex), 0, 0, 0]; // Texture, mask, mask 2 or second color, distortion, gradient or next frame
    look[0] = panned(&pack.st, &pack.pan, t);
    look[3] = scaled(color, color[3]);
    look[4] = pack.fog;
    look[6] = [0.0, 0.0, pack.white_boost, pack.alpha_mul];

    if let Some(flipbook) = &pack.flipbook {
        let (st, channel) = flipbook_cell(t.max(0.0), flipbook);
        look[0] = st;
        if glow.blend_frames {
            // The 4 frames of a cell fade into each other, the last one is reached at its end.
            let pos = flipbook_frame(t.max(0.0), flipbook).fract() * 3.0;
            let first = pos.floor().min(2.0);
            layers[0] += first as u32;
            layers[3] = layers[0] + 1;
            look[7][0] = pos - first;
            if let Some(resolution) = &glow.pixelate {
                look[7][1] = flipbook[0] * resolution[0];
                look[7][2] = flipbook[1] * resolution[1];
            }
        } else {
            layers[0] += channel;
        }
    }

    if let Some(mask) = &pack.mask {
        look[1] = panned(&mask.st, &mask.pan, t);
        layers[1] = mask.tex;
        look[6][0] = fx.mask_strength_opt.unwrap_or(mask.strength);
    }
    if let Some(mask) = &pack.mask2 {
        look[2] = panned(&mask.st, &mask.pan, t);
        layers[2] = mask.tex;
        look[6][1] = mask.strength;
    }
    if let Some([factor, offset]) = pack.align {
        look[2] = [factor, offset, 0.0, 0.0];
    }
    if let Some([scale, offset]) = glow.spectro {
        look[1] = [scale, offset, 0.0, 0.0];
    }

    if let Some(second) = &glow.second {
        // The larger alpha counts.
        look[2] = panned(&second.st, &second.pan, t);
        look[3][3] = color[3].max(second_color[3]) * pack.alpha_mul;
        layers[2] = second.tex;
        let second_color = scaled(second_color, 0.0);
        look[6] = [look[6][0], second_color[0], second_color[1], second_color[2]];
    }
    if let Some(distort) = &glow.distort {
        look[7] = panned(&distort.st, &[distort.pan[0] * 0.1, distort.pan[1] * 0.1], t);
        layers[3] = distort.tex;
        let strength = fx.distort_strength_opt.unwrap_or(distort.strength) * 0.2;
        look[5][2] = strength * distort.axes[0];
        look[5][3] = strength * distort.axes[1];
    }
    if let Some(gradient) = &glow.gradient {
        layers[3] = gradient.tex;
        look[7][0] = (gradient.pos + gradient.speed * t / 20.0).rem_euclid(1.0);
    }
    if glow.clip {
        look[7][0] = pack.cutout;
    }
    if glow.wrap {
        // The texture doesn't repeat after 1, so the offset must not be reduced.
        let st = fx.st_opt.unwrap_or(pack.st);
        look[0] = [st[0], st[1], st[2] + t * pack.pan[0] * st[0], st[3] + t * pack.pan[1] * st[1]];
        let padding = fx.padding_opt.unwrap_or([0.0; 4]);
        look[7] = [padding[0], padding[1], pack.remap.min(0.999), pack.mip_bias.exp2()];
        look[5][2] = glow.clamped.contains(&layers[0]) as u32 as f32;
    }

    // The second color takes the place of the white boost multiplier (steps of 1 / 256).
    look[5][0] = (layers[0] | if glow.second.is_some() { ((pack.white_boost * 256.0).round() as u32) << 8 } else { 0 }) as f32;
    look[5][1] = (layers[1] | (layers[2] << 8) | (layers[3] << 16)) as f32; // Exact, less than 2^24
    look
}

// Bounding sphere of a glow bent around the y axis (GLOW_CURVE): the radius of a vertex stays |x|.
pub fn curved_bounds(positions: impl Iterator<Item = Vector3<f32>>) -> (Vector3<f32>, f32) {
    let (radius, min, max) = positions.fold((0.0f32, f32::MAX, f32::MIN), |(radius, min, max), pos| (radius.max(pos.x.abs()), min.min(pos.y), max.max(pos.y)));
    if min > max {
        return (Vector3::new(0.0, 0.0, 0.0), 0.0);
    }

    (Vector3::new(0.0, (min + max) * 0.5, 0.0), radius.hypot((max - min) * 0.5))
}

// Scale and rotation of a billboard at pos (the flat mesh is in the xz plane): parallel to the
// view plane (_BILLBOARD_FULL) or turned to the eye (_BILLBOARD_CAMERA_FACING).
pub fn billboard(pack: &PackTexMesh, eye: &Vector3<f32>, eye_rot_opt: Option<&Quaternion<f32>>, pos: &Vector3<f32>) -> (Vector3<f32>, Quaternion<f32>) {
    let scale = Vector3::new(pack.billboard_scale, 0.0, pack.billboard_scale);
    if let Some(eye_rot) = eye_rot_opt && pack.billboard == 1 {
        return (scale, *eye_rot);
    }

    let forward = pos - eye;
    let right = forward.cross(Vector3::unit_z());
    if right.magnitude2() < 1.0e-8 {
        return (scale, Quaternion::new(1.0, 0.0, 0.0, 0.0));
    }
    let (forward, right) = (forward.normalize(), right.normalize());
    (scale, Quaternion::from(Matrix3::from_cols(right, forward, right.cross(forward))))
}

// The eye sees the visible side of a flat mesh with culling.
pub fn is_front(facing: &[f32; 3], eye: &Vector3<f32>, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> bool {
    let normal = Vector3::new(facing[0] * scale.x.signum(), facing[1] * scale.y.signum(), facing[2] * scale.z.signum());
    (rot * normal).dot(eye - pos) > 0.0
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
        let look = get_look(&pack, Some(4), 100.0, None, None, &[1.0; 4]);
        assert_eq!(look[0], [17.0, 8.0, -2.0, 1.0]);
        assert_eq!(look[5][0], 4.0);
        let look = get_look(&pack, None, 100.0, Some(1.0), None, &[1.0; 4]);
        assert!((look[0][2] + 2.85).abs() < 1e-5);
        assert_eq!(look[5][0], 2.0);
    }

    #[test]
    fn glow() {
        // Grid's laser sources: faded seen from the side, only the back of the quad is visible.
        let pack: PackTexMesh = serde_json::from_str(r#"{"kind": 0, "tex": 2, "st": [1, 1, 0, 0], "align": [1.5, 0.1], "align_square": true, "facing": [0, 1, 0], "mask": {"tex": 1, "st": [1, 1, 0, 0], "pan": [0, 0], "strength": 1}, "mask_add": true, "color": [1, 1, 1, 1]}"#).expect("texture mesh");
        let look = get_look(&pack, None, 0.0, None, Some(0.25), &[1.0; 4]);
        assert_eq!(look[2], [1.5, 0.1, 0.0, 0.0]);
        assert_eq!(look[5][3] as u32, TEXMESH_ALIGN | TEXMESH_ALIGN_SQUARE | TEXMESH_MASK_ADD);
        assert_eq!(look[6][0], 0.25);

        let (one, no_rot, pos) = (Vector3::new(1.0, 1.0, 1.0), Quaternion::new(1.0, 0.0, 0.0, 0.0), Vector3::new(0.0, 10.0, 0.0));
        let facing = pack.facing.expect("facing");
        assert!(!is_front(&facing, &Vector3::new(0.0, 0.0, 1.7), &one, &no_rot, &pos));
        assert!(is_front(&facing, &Vector3::new(0.0, 20.0, 1.7), &one, &no_rot, &pos));
    }

    #[test]
    fn premultiplied_glow() {
        // Pyro's light bloom: blended with its alpha, no alpha clip.
        let pack: PackTexMesh = serde_json::from_str(r#"{"kind": 2, "tex": 0, "st": [1, 1, 0, 0], "premul": 0.5, "color": [1, 1, 1, 1]}"#).expect("texture mesh");
        let look = get_look(&pack, None, 0.0, None, None, &[1.0; 4]);
        assert_eq!((look[5][3] as u32 & TEXMESH_CLIP, look[7][3]), (0, 0.5));
    }

    fn glow_pack(json: &str) -> PackTexMesh {
        serde_json::from_str(json).expect("glow")
    }

    fn glow_look(pack: &PackTexMesh, ts: f32, fx: &GlowFx) -> TexMeshLook {
        get_glow_look(pack, pack.glow.as_ref().expect("glow"), None, ts, fx, &[1.0, 0.5, 0.0, 0.5], &[0.0, 0.25, 1.0, 0.75])
    }

    #[test]
    fn glow_variants() {
        // Glows with the same keywords share the variant, only the values differ.
        let a = glow_pack(r#"{"kind": 4, "tex": 0, "st": [1, 1, 0, 0], "square": true, "white_boost": 1, "color": [1, 1, 1, 1], "alpha_mul": 0.8, "mask2": {"tex": 1, "st": [5, 0.2, 0, 0]}, "glow": {"no_fog": true, "mask2_blend": 2, "vertex_alpha": 2}}"#);
        let b = glow_pack(r#"{"kind": 4, "tex": 3, "st": [3, 1, 0, 0], "square": true, "white_boost": 0.5, "color": [1, 0, 1, 1], "alpha_mul": 0.2, "mask2": {"tex": 2, "st": [5, 0.2, 0, 0]}, "glow": {"no_fog": true, "mask2_blend": 2, "vertex_alpha": 2}}"#);
        let variant = |pack: &PackTexMesh| glow_variant(pack, pack.glow.as_ref().expect("glow"));
        assert_eq!(variant(&a), GLOW_TEXTURE | GLOW_SQUARE_ALPHA | GLOW_BOOST | GLOW_MASK2 | GLOW_MASK2_MASKED_ADD | GLOW_VERTEX_ALPHA | GLOW_VERTEX_SQUARE);
        assert_eq!(variant(&a), variant(&b));

        // Without mask the settings of the mask don't make another variant.
        let c = glow_pack(r#"{"kind": 4, "tex": 0, "st": [1, 1, 0, 0], "color": [1, 1, 1, 1], "glow": {"mask_blend": 2, "mask_uv1": true}}"#);
        assert_eq!(variant(&c), GLOW_TEXTURE | GLOW_FOG);
    }

    #[test]
    fn glow_second_color_and_distortion() {
        // Coldplay's moonrise: frozen, only _TimeOffset moves the textures.
        let pack = glow_pack(r#"{"kind": 4, "tex": 7, "st": [3, 0.5, 1.4, 0], "pan": [0.01, 0.5], "freeze": true, "white_boost": 1, "alpha_mul": 1.7, "intensity": 2.5, "color": [1, 1, 1, 1],
            "mask": {"tex": 3, "st": [1, 1.1, 0, 0.25], "strength": 1},
            "glow": {"distort": {"tex": 200, "st": [20, 0.2, 0, 0], "pan": [0.1, 0.3], "strength": 0.2, "axes": [1, 0.5]}, "second": {"tex": 9, "st": [2, 1, 0, 0], "pan": [0, 0.1], "color": [1, 1, 0, 1]}}}"#);
        let look = glow_look(&pack, 100.0, &GlowFx::default());
        assert_eq!(look[0], [3.0, 0.5, 1.4, 0.0]);
        assert!((look[3][3] - 0.75 * 1.7).abs() < 1e-6); // The larger alpha
        assert_eq!(&look[3][..3], &[2.5, 1.25, 0.0]);
        assert_eq!(look[6], [1.0, 0.0, 0.625, 2.5]);
        assert_eq!(look[5][0] as u32, 7 | (256 << 8)); // White boost 1
        assert_eq!(look[5][1] as u32, 3 | (9 << 8) | (200 << 16));
        assert!((look[5][2] - 0.04).abs() < 1e-6 && (look[5][3] - 0.02).abs() < 1e-6);

        let look = glow_look(&pack, 100.0, &GlowFx { time_offset_opt: Some(2.0), mask_strength_opt: Some(0.5), distort_strength_opt: Some(1.0), ..Default::default() });
        assert!((look[0][3] - 0.5).abs() < 1e-6);
        assert!((look[7][2] - 0.4).abs() < 1e-5); // 2 s * 0.1 * 20 * 0.1
        assert_eq!(look[6][0], 0.5);
        assert!((look[5][2] - 0.2).abs() < 1e-6);
        assert!((look[2][3] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn glow_frames_and_gradient() {
        // Pyro's runway: 4 x 4 cells, 2 per second, the channels fade: (1 - 3 f, 1 - |3 f - 1|, ...).
        let pack = glow_pack(r#"{"kind": 4, "tex": 2, "st": [1, 1, 0, 0], "flipbook": [4, 4, 2, 0], "color": [1, 1, 1, 1], "glow": {"blend_frames": true, "pixelate": [50, 30]}}"#);
        for (ts, first, weight) in [(0.0, 0, 0.0), (0.1, 0, 0.6), (0.25, 1, 0.5), (0.45, 2, 0.7)] {
            let look = glow_look(&pack, ts, &GlowFx::default());
            assert_eq!((look[5][0] as u32, look[5][1] as u32 >> 16), (2 + first, 3 + first));
            assert!((look[7][0] - weight).abs() < 1e-5);
            assert_eq!(&look[7][1..3], &[200.0, 120.0]);
        }

        // Pyro's logo: the gradient moves by 30 / 20 per second.
        let pack = glow_pack(r#"{"kind": 4, "tex": 0, "st": [1, 1, 0, 0], "flipbook": [5, 5, 6, 0], "color": [1, 1, 1, 1], "glow": {"gradient": {"tex": 4, "pos": 0.5, "speed": 30}}}"#);
        let look = glow_look(&pack, 1.0, &GlowFx::default());
        assert!(look[7][0].abs() < 1e-5 || (look[7][0] - 1.0).abs() < 1e-5);
        assert_eq!(look[5][1] as u32, 4 << 16);
    }

    #[test]
    fn glow_wrapping() {
        // DaftPunk's visor texts: the texture is switched, events move it and set the padding.
        let pack = glow_pack(r#"{"kind": 4, "tex": 5, "st": [0.2, 0.79, 2.08, 0], "remap": 0.2, "mip_bias": -1, "color": [1, 1, 1, 1], "glow": {"wrap": true, "clamped": [6]}}"#);
        let glow = pack.glow.as_ref().expect("glow");
        let look = get_glow_look(&pack, glow, None, 0.0, &GlowFx::default(), &[1.0; 4], &[0.0; 4]);
        assert_eq!((look[0], look[7]), ([0.2, 0.79, 2.08, 0.0], [0.0, 0.0, 0.2, 0.5]));
        assert_eq!((look[5][0], look[5][2]), (5.0, 0.0));
        let fx = GlowFx { st_opt: Some([0.2, 0.79, -3.5, 0.0]), padding_opt: Some([1.5, 0.0, 0.0, 0.0]), ..Default::default() };
        let look = get_glow_look(&pack, glow, Some(6), 0.0, &fx, &[1.0; 4], &[0.0; 4]);
        assert_eq!((look[0][2], look[7][0]), (-3.5, 1.5));
        assert_eq!((look[5][0], look[5][2]), (6.0, 1.0));
    }

    #[test]
    fn curved_glow() {
        // LinkinPark2's tunnel: y (Unity) becomes the angle around the axis.
        let (center, radius) = curved_bounds([Vector3::new(-1.0, -0.5, 0.0), Vector3::new(-1.0, 1.5, 1.5)].into_iter());
        assert_eq!(center, Vector3::new(0.0, 0.5, 0.0));
        assert!((radius - 2.0f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn billboards() {
        let pack: PackTexMesh = serde_json::from_str(r#"{"kind": 0, "tex": 0, "st": [1, 1, 0, 0], "billboard": 2, "billboard_scale": 5, "color": [1, 1, 1, 1]}"#).expect("texture mesh");
        let (eye, pos) = (Vector3::new(1.0, 2.0, 1.7), Vector3::new(4.0, 6.0, 1.7));
        let (scale, rot) = billboard(&pack, &eye, None, &pos);
        assert_eq!(scale, Vector3::new(5.0, 0.0, 5.0));
        // The normal (y) points along the view direction, z stays up.
        assert!((rot * Vector3::unit_y() - Vector3::new(0.6, 0.8, 0.0)).magnitude() < 1e-5);
        assert!((rot * Vector3::unit_z() - Vector3::unit_z()).magnitude() < 1e-5);
    }
}
