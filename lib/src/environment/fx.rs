// Float FX of the light groups (Beat Saber: FloatFxGroup and its effect targets): the value of
// an element (see lightgroups::eval_float()) sets material properties, scales transforms,
// switches objects on and off or scales the points of the signed distance field of the
// emission.
//
// Like Beat Saber, every element starts with the value 0 (FloatFxEventHandler), except for
// groups which are only triggered (TriggerFloatFxGroupEffect): they keep the scene's state until
// their first event and have no transitions.

use cgmath::Vector3;

use crate::animcurve::{self, Key};
use crate::render::model::{Color, envlit_fx_vertex_only, ENVLIT_FX_DISPLACEMENT_AXIS, ENVLIT_FX_DISPLACEMENT_STRENGTH, ENVLIT_FX_DISTORTION_STRENGTH, ENVLIT_FX_FRAGMENT_SLOTS, ENVLIT_FX_SLOTS};

use crate::environment::lightgroups::{self, FloatFxEvent, LightGroupEvents};
use crate::environment::lookup::LookupValue;
use crate::environment::pack::{Pack, PackFxKind};

// Runtime objects of a pack renderer.
#[derive(Clone, Copy)]
pub enum FxRenderer {
    Lit(usize), // Index of the renderer instance (lit surface).
    Other(usize), // Renderer instance without material properties.
    Glow(usize), // Index of the glow instance.
}

struct SwitchOption {
    threshold: f32,
    renderers: Box<[usize]>,
    glows: Box<[usize]>,
    tubes: Box<[usize]>,
    active: bool, // State before the first value (trigger only).
}

enum FxKind {
    Material {
        renderers: Box<[(usize, usize)]>, // (renderer instance, index of the value, see FxOutput)
        mul: f32,
        bounds: [f32; 2],
        step_opt: Option<[f32; 2]>,
    },
    GlowWidth {
        tubes: Box<[usize]>,
        mul: f32,
        bounds: [f32; 2],
    },
    Scale {
        node: usize,
        scale: Vector3<f32>,
        bounds: [f32; 2],
    },
    Switch {
        pair: bool,
        options: Box<[SwitchOption]>,
    },
    Move {
        node: usize,
        start: Vector3<f32>,
        dir: Vector3<f32>,
    },
    Collider {
        collider: usize,
    },
    Sdf {
        point: usize,
        scale: f32,
        bounds: [f32; 2],
    },
    EmissionAlpha {
        renderers: Box<[usize]>,
        color: [f32; 3], // linear
    },
    SpectroMultiplier {
        animator: usize,
    },
    Vector4 {
        renderers: Box<[usize]>,
        vector: usize, // 0: _MainTex_ST, 1: _CustomPadding
        index: usize,
        default: [f32; 4],
    },
    Displacement {
        renderers: Box<[(usize, [usize; 3])]>, // (renderer instance, index of the values x, y, z)
        ranges: [f32; 3],
        curves: [Box<[Key]>; 3],
    },
    // Value for the cubes moved by a 3D texture (see lookup.rs).
    Lookup {
        index: usize,
    },
}

// Slot of a material property of a renderer (the existing one or a free one): the properties of the
// fragment shader are in the first ENVLIT_FX_FRAGMENT_SLOTS slots, those which only the vertex
// shader reads are taken from the end.
fn slot_of(props: &mut [u32; ENVLIT_FX_SLOTS], prop: u32) -> Option<usize> {
    let free = |index: &usize| props[*index] == 0;
    let index = props.iter().position(|p| *p == prop).or_else(|| if envlit_fx_vertex_only(prop) {
        (0..ENVLIT_FX_SLOTS).rev().find(free)
    } else {
        (0..ENVLIT_FX_FRAGMENT_SLOTS).find(free)
    })?;
    props[index] = prop;
    Some(index)
}

// VertexDisplacementFloatFxGroupEffectTarget.CalculateDisplacementVector: the axis multiplier
// per axis is curve(value) * range.
pub fn displacement_axis(curves: &[Box<[Key]>; 3], ranges: &[f32; 3], value: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| animcurve::eval(&curves[i], value) * ranges[i])
}

// SpectrogramRowPropertyAnimator.Update: _DisplacementStrength = curve(samples[index]) * multiplier.
struct SpectroAnimator {
    renderers: Box<[(usize, usize)]>, // (renderer instance, index of the value)
    index: usize,
    curve: Box<[Key]>,
    multiplier: f32, // _multiplier of the prefab, until a SpectrogramMultiplierFloatFxEffectTarget sets it
}

pub fn spectro_animator_value(curve: &[Key], sample: f32, multiplier: f32) -> f32 {
    multiplier * animcurve::eval(curve, sample)
}

// CombineGroupIdToVector4FloatFxGroupEffectTarget: the first value of one of its groups sets the
// whole vector, the components without a value have the default.
fn set_vector_component(vector: &mut Option<[f32; 4]>, default: &[f32; 4], index: usize, value_opt: Option<f32>) {
    if let Some(value) = value_opt {
        vector.get_or_insert(*default)[index] = value;
    }
}

struct FxTarget {
    timeline: usize,
    trigger: bool,
    constant: Option<f32>,
    kind: FxKind,
}

// Results of an update, applied by the runtime.
pub struct FxOutput {
    pub renderer_props: Box<[[u32; ENVLIT_FX_SLOTS]]>, // Material properties (ENVLIT_FX_*) per lit renderer instance.
    pub renderer_values: Box<[[Option<f32>; ENVLIT_FX_SLOTS]]>,
    pub renderer_off: Box<[bool]>,
    pub glow_off: Box<[bool]>,
    pub tube_off: Box<[bool]>,
    pub scales: Box<[Option<Vector3<f32>>]>, // Local scale per animated node.
    pub positions: Box<[Option<Vector3<f32>>]>, // Local position per animated node (MoveInDirectionEffect).
    pub glow_width_end: Box<[Option<f32>]>, // End width of the baked glow per tube (Parametric3SliceSpriteWidthEndFloatFxEffectTarget).
    pub emission: Box<[Option<[f32; 4]>]>, // Emission color per lit renderer instance (linear, alpha), AlphaFloatFxGroupEffectTarget.
    pub collider_values: Box<[Option<f32>]>, // Value of the ColliderEventEffect per collider (None: its start value).
    pub spectro_multipliers: Box<[Option<f32>]>, // Multiplier per spectrogram animator (None: the prefab's).
    pub vectors: Box<[[Option<[f32; 4]>; 2]]>, // _MainTex_ST, _CustomPadding per lit renderer instance (None: of the material).
    pub sdf_points: [[f32; 4]; 3],
    pub lookup: Box<[Option<LookupValue>]>, // Values of the targets of the 3D texture lookup, in the order of the pack.
}

pub struct FxState {
    targets: Box<[FxTarget]>,
    animators: Box<[SpectroAnimator]>,
    timelines: Box<[Box<[FloatFxEvent]>]>,
    sdf_base: [[f32; 4]; 3],
    pub output: FxOutput,
}

// Value of a material property: FloatMaterialPropertyEffectTarget clamp(value * mul, bounds),
// StepFloatMaterialPropertyEffectTarget Floor(value / factor) * size.
pub fn material_value(value: f32, mul: f32, bounds: [f32; 2], step_opt: Option<[f32; 2]>) -> f32 {
    match step_opt {
        Some([factor, size]) => (value / factor).floor() * size,
        None => (value * mul).clamp(bounds[0], bounds[1].max(bounds[0])),
    }
}

// AlphaFloatFxGroupEffectTarget.SetValue: _staticColor.ColorWithAlpha(value), not clamped.
pub fn emission_alpha(color: &[f32; 3], value: f32) -> [f32; 4] {
    [color[0], color[1], color[2], value]
}

impl FxState {
    // renderers: runtime objects of the pack renderers, renderer_count, glow_count: number of
    // renderer and glow instances.
    pub fn new(pack: &Pack, events: &LightGroupEvents, renderers: &[FxRenderer], renderer_count: usize, glow_count: usize) -> Option<Self> {
        if pack.fx_targets.is_empty() && pack.sdf_points.is_empty() && pack.spectro_animators.is_empty() {
            return None;
        }

        let mut renderer_props = vec![[0u32; ENVLIT_FX_SLOTS]; renderer_count];

        let animators = Box::from_iter(pack.spectro_animators.iter().map(|animator| SpectroAnimator {
            renderers: Box::from_iter(animator.renderers.iter().filter_map(|pack_renderer| match renderers.get(*pack_renderer as usize).copied() {
                Some(FxRenderer::Lit(renderer)) => slot_of(&mut renderer_props[renderer], if animator.distortion { ENVLIT_FX_DISTORTION_STRENGTH } else { ENVLIT_FX_DISPLACEMENT_STRENGTH }).map(|index| (renderer, index)),
                _ => None,
            })),
            index: (animator.index as usize).min(63),
            curve: Box::from_iter(animator.curve.iter().map(|k| Key::new(k[0], k[1], k[2], k[3]))),
            multiplier: animator.multiplier,
        }));
        let mut timelines = Vec::new();
        let mut targets = Vec::new();
        let mut lookup_count = 0;

        for target in pack.fx_targets.iter() {
            let kind = match &target.kind {
                PackFxKind::Material { renderers: pack_renderers, prop, mul, bounds, step } => {
                    let mut list = Vec::new();

                    for pack_renderer in pack_renderers.iter() {
                        let Some(FxRenderer::Lit(renderer)) = renderers.get(*pack_renderer as usize).copied() else {
                            continue;
                        };

                        if let Some(index) = slot_of(&mut renderer_props[renderer], *prop) {
                            list.push((renderer, index));
                        }
                    }

                    FxKind::Material {
                        renderers: list.into_boxed_slice(),
                        mul: *mul,
                        bounds: *bounds,
                        step_opt: step.filter(|[factor, _]| factor.abs() > 1.0e-9),
                    }
                },
                PackFxKind::GlowWidth { tubes, mul, bounds } => FxKind::GlowWidth {
                    tubes: Box::from_iter(tubes.iter().map(|tube| *tube as usize).filter(|tube| *tube < pack.tubes.len())),
                    mul: *mul,
                    bounds: *bounds,
                },
                PackFxKind::Scale { node, scale, bounds } => FxKind::Scale {
                    node: *node as usize,
                    scale: Vector3::new(scale[0], scale[1], scale[2]),
                    bounds: *bounds,
                },
                PackFxKind::Switch { pair, options } => FxKind::Switch {
                    pair: *pair,
                    options: Box::from_iter(options.iter().map(|option| {
                        let mut lits = Vec::new();
                        let mut glows = Vec::new();
                        for pack_renderer in option.renderers.iter() {
                            match renderers.get(*pack_renderer as usize) {
                                Some(FxRenderer::Lit(index)) | Some(FxRenderer::Other(index)) => lits.push(*index),
                                Some(FxRenderer::Glow(index)) => glows.push(*index),
                                None => (),
                            }
                        }

                        SwitchOption {
                            threshold: option.threshold,
                            renderers: lits.into_boxed_slice(),
                            glows: glows.into_boxed_slice(),
                            tubes: Box::from_iter(option.tubes.iter().map(|tube| *tube as usize)),
                            active: option.active,
                        }
                    })),
                },
                PackFxKind::Move { node, start, dir } => FxKind::Move {
                    node: *node as usize,
                    start: Vector3::new(start[0], start[1], start[2]),
                    dir: Vector3::new(dir[0], dir[1], dir[2]),
                },
                PackFxKind::Collider { collider } => FxKind::Collider { collider: *collider as usize },
                PackFxKind::Sdf { point, scale, bounds } => FxKind::Sdf {
                    point: *point as usize,
                    scale: *scale,
                    bounds: *bounds,
                },
                PackFxKind::EmissionAlpha { renderers: pack_renderers, color } => FxKind::EmissionAlpha {
                    renderers: Box::from_iter(pack_renderers.iter().filter_map(|pack_renderer| match renderers.get(*pack_renderer as usize) {
                        Some(FxRenderer::Lit(index)) => Some(*index),
                        _ => None,
                    })),
                    color: Color::from_srgb_float(color[0], color[1], color[2]).0,
                },
                PackFxKind::SpectroMultiplier { animator } => FxKind::SpectroMultiplier {
                    animator: *animator as usize,
                },
                PackFxKind::Displacement { renderers: pack_renderers, ranges, curves } => {
                    let mut list = Vec::new();
                    for pack_renderer in pack_renderers.iter() {
                        let Some(FxRenderer::Lit(renderer)) = renderers.get(*pack_renderer as usize).copied() else {
                            continue;
                        };
                        let slots = ENVLIT_FX_DISPLACEMENT_AXIS.map(|prop| slot_of(&mut renderer_props[renderer], prop));
                        if let [Some(x), Some(y), Some(z)] = slots {
                            list.push((renderer, [x, y, z]));
                        }
                    }
                    FxKind::Displacement {
                        renderers: list.into_boxed_slice(),
                        ranges: *ranges,
                        curves: curves.clone().map(|keys| Box::from_iter(keys.iter().map(|k| Key::new(k[0], k[1], k[2], k[3])))),
                    }
                },
                PackFxKind::Vector4 { renderers: pack_renderers, padding, index, default } => FxKind::Vector4 {
                    renderers: Box::from_iter(pack_renderers.iter().filter_map(|pack_renderer| match renderers.get(*pack_renderer as usize).copied() {
                        Some(FxRenderer::Lit(renderer)) => Some(renderer),
                        _ => None,
                    })),
                    vector: *padding as usize,
                    index: (*index as usize).min(3),
                    default: *default,
                },
                PackFxKind::LookupPreset { .. } | PackFxKind::LookupParam { .. } | PackFxKind::LookupMaterial { .. } => {
                    lookup_count += 1;
                    FxKind::Lookup { index: lookup_count - 1 }
                },
                PackFxKind::Unknown => continue,
            };

            targets.push(FxTarget {
                timeline: timelines.len(),
                trigger: target.trigger,
                constant: target.constant,
                kind,
            });
            timelines.push(events.floats.get(&(target.group, target.element)).cloned().unwrap_or_else(|| Box::from([])));
        }

        let mut sdf_base = [[0.0f32; 4]; 3];
        for (base, point) in sdf_base.iter_mut().zip(pack.sdf_points.iter()) {
            *base = [point.pos[0], point.pos[1], point.pos[2], point.sqrt_radius];
        }

        Some(Self {
            targets: targets.into_boxed_slice(),
            animators,
            timelines: timelines.into_boxed_slice(),
            sdf_base,
            output: FxOutput {
                renderer_values: vec![[None; ENVLIT_FX_SLOTS]; renderer_count].into_boxed_slice(),
                renderer_props: renderer_props.into_boxed_slice(),
                renderer_off: vec![false; renderer_count].into_boxed_slice(),
                glow_off: vec![false; glow_count].into_boxed_slice(),
                tube_off: vec![false; pack.tubes.len()].into_boxed_slice(),
                scales: vec![None; pack.anim_nodes.len()].into_boxed_slice(),
                positions: vec![None; pack.anim_nodes.len()].into_boxed_slice(),
                glow_width_end: vec![None; pack.tubes.len()].into_boxed_slice(),
                emission: vec![None; renderer_count].into_boxed_slice(),
                collider_values: vec![None; pack.colliders.len()].into_boxed_slice(),
                spectro_multipliers: vec![None; pack.spectro_animators.len()].into_boxed_slice(),
                vectors: vec![[None; 2]; renderer_count].into_boxed_slice(),
                sdf_points: sdf_base,
                lookup: vec![None; lookup_count].into_boxed_slice(),
            },
        })
    }

    pub fn update(&mut self, ts: f32) {
        let output = &mut self.output;
        output.sdf_points = self.sdf_base;
        output.vectors.fill([None; 2]);

        for target in self.targets.iter() {
            let timeline = &self.timelines[target.timeline];

            // Trigger only: the value of the last event, no transitions.
            let value_opt = if target.constant.is_some() {
                target.constant
            } else if target.trigger {
                let index = timeline.partition_point(|event| event.time <= ts);
                (index > 0).then(|| lightgroups::eval_float(&timeline[index - 1..index], ts)).flatten()
            } else {
                Some(lightgroups::eval_float(timeline, ts).unwrap_or(0.0))
            };

            match &target.kind {
                FxKind::Material { renderers, mul, bounds, step_opt } => {
                    let value_opt = value_opt.map(|value| material_value(value, *mul, *bounds, *step_opt));
                    for (renderer, index) in renderers.iter() {
                        output.renderer_values[*renderer][*index] = value_opt;
                    }
                },
                FxKind::GlowWidth { tubes, mul, bounds } => {
                    // Before the first event of a trigger group the width of the scene stays.
                    let value_opt = value_opt.map(|value| (value * mul).clamp(bounds[0], bounds[1].max(bounds[0])));
                    for tube in tubes.iter() {
                        output.glow_width_end[*tube] = value_opt;
                    }
                },
                FxKind::Scale { node, scale, bounds } => {
                    if let Some(scales) = output.scales.get_mut(*node) {
                        *scales = value_opt.map(|value| *scale * value.clamp(bounds[0], bounds[1].max(bounds[0])));
                    }
                },
                FxKind::Switch { pair, options } => {
                    // Beat Saber: SwitchGameObjectArrayEffectTarget, SwitchGameObjectEffectTarget.
                    let mut found = false;
                    for (index, option) in options.iter().enumerate().rev() {
                        let active = match value_opt {
                            Some(value) if *pair => (value.abs() < 1e-5) == (index == 0),
                            Some(value) => {
                                if !found && value >= option.threshold {
                                    found = true;
                                    true
                                } else {
                                    false
                                }
                            },
                            None => option.active,
                        };

                        for renderer in option.renderers.iter() {
                            if let Some(off) = output.renderer_off.get_mut(*renderer) {
                                *off = !active;
                            }
                        }
                        for glow in option.glows.iter() {
                            if let Some(off) = output.glow_off.get_mut(*glow) {
                                *off = !active;
                            }
                        }
                        for tube in option.tubes.iter() {
                            if let Some(off) = output.tube_off.get_mut(*tube) {
                                *off = !active;
                            }
                        }
                    }
                },
                FxKind::Move { node, start, dir } => {
                    // Beat Saber: MoveInDirectionEffect.Move (no bounds). Before the first event of
                    // a trigger group the scene position stays.
                    if let Some(position) = output.positions.get_mut(*node) {
                        *position = value_opt.map(|value| *start + *dir * value);
                    }
                },
                FxKind::EmissionAlpha { renderers, color } => {
                    // Before the first event of a trigger group the emission of the scene stays.
                    let emission_opt = value_opt.map(|value| emission_alpha(color, value));
                    for renderer in renderers.iter() {
                        if let Some(emission) = output.emission.get_mut(*renderer) {
                            *emission = emission_opt;
                        }
                    }
                },
                FxKind::Collider { collider } => {
                    // Beat Saber: ColliderEventEffect.SetValue / TriggerValue store the value (read
                    // by TubeBloomPrePassLightReflectionEffect). Before the first event of a
                    // trigger group the start value stays.
                    if let Some(slot) = output.collider_values.get_mut(*collider) {
                        *slot = value_opt;
                    }
                },
                FxKind::Displacement { renderers, ranges, curves } => {
                    // Beat Saber: OnEnable sets the vector for the value 0.
                    let axis = displacement_axis(curves, ranges, value_opt.unwrap_or(0.0));
                    for (renderer, slots) in renderers.iter() {
                        for i in 0..3 {
                            output.renderer_values[*renderer][slots[i]] = Some(axis[i]);
                        }
                    }
                },
                FxKind::Vector4 { renderers, vector, index, default } => {
                    for renderer in renderers.iter() {
                        set_vector_component(&mut output.vectors[*renderer][*vector], default, *index, value_opt);
                    }
                },
                FxKind::SpectroMultiplier { animator } => {
                    // Before the first event of a trigger group the prefab's multiplier stays.
                    if let Some(multiplier) = output.spectro_multipliers.get_mut(*animator) {
                        *multiplier = value_opt;
                    }
                },
                FxKind::Lookup { index } => {
                    output.lookup[*index] = value_opt.map(|value| LookupValue {
                        event: timeline.partition_point(|event| event.time <= ts),
                        value,
                        tween: !target.trigger && lightgroups::is_float_tween(timeline, ts),
                    });
                },
                FxKind::Sdf { point, scale, bounds } => {
                    if let (Some(value), Some(sdf_point)) = (value_opt, output.sdf_points.get_mut(*point)) {
                        // Beat Saber: FloatSDFPointScaleEffect sets SDFPoint.sqrtRadius.
                        sdf_point[3] = scale * value.clamp(bounds[0], bounds[1].max(bounds[0]));
                    }
                },
            }
        }
    }
}

impl FxState {
    // SpectrogramRowPropertyAnimator.Update (every frame, after the float FX): samples are
    // BasicSpectrogramData.ProcessedSamples.
    pub fn update_spectro(&mut self, samples: &[f32; 64]) {
        for (animator, multiplier_opt) in self.animators.iter().zip(self.output.spectro_multipliers.iter()) {
            let value = spectro_animator_value(&animator.curve, samples[animator.index], multiplier_opt.unwrap_or(animator.multiplier));
            for (renderer, index) in animator.renderers.iter() {
                self.output.renderer_values[*renderer][*index] = Some(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{set_vector_component, displacement_axis, emission_alpha, material_value, slot_of, spectro_animator_value};
    use crate::animcurve::Key;

    #[test]
    fn displacement_axis_vector() {
        // The middle keys of Lattice's cubes: x off until 0.5, then up to 1; y triangle at 0.5.
        let x: Box<[Key]> = Box::from([Key::new(0.0, 0.0, 0.0, 0.0), Key::new(0.5, 0.0, 0.0, 2.0), Key::new(1.0, 1.0, 2.0, 2.0)]);
        let y: Box<[Key]> = Box::from([Key::new(0.0, 0.0, -2.0, 2.0), Key::new(0.5, 1.0, 2.0, 0.0), Key::new(1.0, 1.0, 0.0, 2.0)]);
        let curves = [x.clone(), y, x];
        let ranges = [0.2, 0.3, 0.4];
        assert_eq!(displacement_axis(&curves, &ranges, 0.0), [0.0, 0.0, 0.0]);
        let v = displacement_axis(&curves, &ranges, 0.25);
        assert!(v[0].abs() < 1e-6 && (v[1] - 0.15).abs() < 1e-5 && v[2].abs() < 1e-6);
        let v = displacement_axis(&curves, &ranges, 0.75);
        assert!((v[0] - 0.1).abs() < 1e-5 && (v[1] - 0.3).abs() < 1e-5 && (v[2] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn material_property_slots() {
        // Coldplay's ribbons: 5 properties of the fragment shader and the displacement strength.
        let mut props = [0u32; 8];
        for (index, prop) in [2, 3, 4, 5, 7].iter().enumerate() {
            assert_eq!(slot_of(&mut props, *prop), Some(index));
        }
        assert_eq!(slot_of(&mut props, 11), Some(7));
        assert_eq!(slot_of(&mut props, 11), Some(7)); // The same slot again.
        assert_eq!(slot_of(&mut props, 6), None); // No more slots of the fragment shader.
        // Displacement axis (13, 14, 15) of Lattice's cubes.
        let mut props = [0u32; 8];
        assert_eq!([13, 14, 15].map(|prop| slot_of(&mut props, prop)), [Some(7), Some(6), Some(5)]);
    }

    #[test]
    fn spectro_animator() {
        // Monstercat2's teeth: linear curve (0, 0) - (1, 1) with slopes 1, multiplier 1 (prefab).
        let curve = [Key::new(0.0, 0.0, 0.0, 1.0), Key::new(1.0, 1.0, 1.0, 0.0)];
        assert!((spectro_animator_value(&curve, 0.5, 1.0) - 0.5).abs() < 1e-6);
        assert!((spectro_animator_value(&curve, 0.25, 3.0) - 0.75).abs() < 1e-6);
        // Clamped outside of the keys.
        assert!((spectro_animator_value(&curve, 2.0, 2.0) - 2.0).abs() < 1e-6);
        assert!(spectro_animator_value(&curve, 0.5, 0.0).abs() < 1e-6);
    }

    #[test]
    fn emission_alpha_value() {
        // The lips of The Rolling Stones: _staticColor red, the value is the alpha.
        assert_eq!(emission_alpha(&[1.0, 0.0, 0.0], 0.25), [1.0, 0.0, 0.0, 0.25]);
        assert_eq!(emission_alpha(&[1.0, 0.0, 0.0], 0.0)[3], 0.0);
    }

    #[test]
    fn vector_of_groups() {
        // DaftPunk's visor texts: groups 51, 52 set z and w of _MainTex_ST.
        let default = [0.2, 0.79, 0.0, 0.0];
        let mut vector = None;
        set_vector_component(&mut vector, &default, 2, None);
        assert_eq!(vector, None);
        set_vector_component(&mut vector, &default, 3, Some(0.5));
        assert_eq!(vector, Some([0.2, 0.79, 0.0, 0.5]));
        set_vector_component(&mut vector, &default, 2, Some(-2.0));
        assert_eq!(vector, Some([0.2, 0.79, -2.0, 0.5]));
    }

    #[test]
    fn step_material_value() {
        // Britney's tube display: _stepFactor 0.1, _stepSize 0.075.
        assert!((material_value(0.0, 1.0, [0.0, 1.0], Some([0.1, 0.075])) - 0.0).abs() < 1e-6);
        assert!((material_value(0.19, 1.0, [0.0, 1.0], Some([0.1, 0.075])) - 0.075).abs() < 1e-6);
        assert!((material_value(0.35, 1.0, [0.0, 1.0], Some([0.1, 0.075])) - 0.225).abs() < 1e-6);
        // Negative values floor downwards like Mathf.Floor.
        assert!((material_value(-0.05, 1.0, [0.0, 1.0], Some([0.1, 1.0])) + 1.0).abs() < 1e-6);
        // Without a step: multiplier and bounds.
        assert!((material_value(0.5, 4.0, [0.0, 1.0], None) - 1.0).abs() < 1e-6);
        assert!((material_value(0.1, 4.0, [0.0, 1.0], None) - 0.4).abs() < 1e-6);
    }
}
