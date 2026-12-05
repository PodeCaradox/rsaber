// Creates the models of an imported environment and animates them according
// to the events of the map.

use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Vector3, Zero};

use crate::environment::lightshow::{EnvPalette, LightShow, Rgba};
use crate::environment::pack::{PackData, PackGroup};
use crate::render::model::{Color, EnvMesh, EnvMeshData, EnvMeshParam, ModelRegistry, PhongParam, TubeLight, TubeLightParam};
use crate::settings::EnvEffects;

const ENV_PHONG_PARAM: PhongParam = PhongParam::new(0.6, 0.5, 0.25, 24.0);

const TUBE_GAIN: f32 = 0.55; // Brightness of light tubes.
const TUBE_GLOW: f32 = 0.55; // Intensity of the glow around light tubes.
const SURFACE_GAIN: f32 = 0.12; // How much the lights color the surfaces (approximation of baked lighting).
const MIN_VISIBLE: f32 = 0.004;

const CAR_JUMP_VELOCITY: f32 = 2.0; // [m/s]
const G: f32 = 9.81; // [m/s2]

struct RendererInst {
    model: Rc<EnvMesh>,
    base: [f32; 3],
    lights: Box<[(usize, f32)]>, // (slot index, weight)
    pos: Vector3<f32>,
    group_opt: Option<usize>,
}

struct TubeInst {
    model: Rc<TubeLight>,
    slot_opt: Option<usize>,
    gain: f32,
    pos: Vector3<f32>,
    group_opt: Option<usize>,
}

enum GroupAnim {
    CarJump {
        jumps: Box<[(f32, f32)]>, // (ts, velocity)
    },
    SinMove {
        start: Vector3<f32>,
        end: Vector3<f32>,
        events: Box<[(f32, i32)]>, // (ts, speed)
        start_value_offset: f32,
    },
    Static,
}

pub struct EnvRuntime {
    show: LightShow,
    slots: Box<[i32]>, // Light ids
    states: Vec<Rgba>, // [slot index]
    renderers: Box<[RendererInst]>,
    tubes: Box<[TubeInst]>,
    groups: Box<[GroupAnim]>,
    offsets: Vec<Vector3<f32>>, // [group index]
}

impl EnvRuntime {
    // events: (ts, event type, value, float value), sorted by ts.
    pub fn new(model_reg: &mut ModelRegistry, pack_data: PackData, palette: &EnvPalette, events: &[(f32, i32, i32, f32)], boost_events: Vec<(f32, bool)>, effects: EnvEffects) -> Self {
        let pack = pack_data.pack;

        let show = LightShow::new(&pack.light_switch, palette, events, boost_events, effects);

        let mut slots: Vec<i32> = show.get_light_ids().collect();
        slots.sort_unstable();
        slots.dedup();

        let get_slot = |light_id: i32| slots.binary_search(&light_id).ok();
        let get_group = |group: i32| usize::try_from(group).ok().filter(|group| *group < pack.groups.len());

        // Meshes.

        let mesh_data = Rc::new(EnvMeshData {
            vertex_data: pack_data.vertex_data,
            index_data: pack_data.index_data,
            submeshes: pack.meshes.iter().map(|mesh| (mesh.index_start, mesh.index_count, mesh.vertex_start as i32)).collect(),
        });

        let renderers = if !pack.meshes.is_empty() {
            Box::from_iter(pack.renderers.iter().map(|renderer| {
                let model = model_reg.create(EnvMeshParam::new(Rc::clone(&mesh_data), renderer.mesh as u16, &ENV_PHONG_PARAM));

                let pos = to_vec(&renderer.pos);
                model.set_transform(&to_vec(&renderer.scale), &to_quat(&renderer.rot), &pos);
                model.set_visible(true);

                let base = Color::from_srgb_float(renderer.color[0], renderer.color[1], renderer.color[2]).0;
                model.set_color(&Color(base));

                RendererInst {
                    model,
                    base,
                    lights: Box::from_iter(renderer.lights.iter().filter_map(|(light_id, weight)| get_slot(*light_id).map(|slot| (slot, *weight)))),
                    pos,
                    group_opt: get_group(renderer.group),
                }
            }))
        } else {
            Box::from([])
        };

        // Light tubes.

        let tubes = Box::from_iter(pack.tubes.iter().map(|tube| {
            let model = model_reg.create(TubeLightParam::new());

            // Radius of the glow around the tube, thin lasers get a wider glow (like the
            // baked glow in Beat Saber).

            let radius = tube.width * 0.5;
            let glow_radius = if tube.thin {
                radius * 3.0 + 0.12
            } else {
                radius * 3.0 + 0.06
            };

            let length = tube.length.max(0.01);
            let core = (radius / glow_radius).clamp(0.02, 0.9);
            let end_fade = (glow_radius / length).min(0.5);
            let glow = TUBE_GLOW * (0.5 + 0.5 * tube.bloom.clamp(0.0, 3.0) / 3.0);

            let pos = to_vec(&tube.pos);
            model.set_transform(&Vector3::new(glow_radius, glow_radius, length), &to_quat(&tube.rot), &pos);
            model.set_glow_param([core, glow, 0.35 + tube.white, end_fade]);
            model.set_visible(false);

            TubeInst {
                model,
                slot_opt: get_slot(tube.light_id),
                gain: TUBE_GAIN * tube.intensity,
                pos,
                group_opt: get_group(tube.group),
            }
        }));

        // Animated groups.

        let groups = Box::from_iter(pack.groups.iter().enumerate().map(|(group_index, group)| {
            match group {
                PackGroup::CarJump { event, values, randomness, min_delay } => {
                    let mut jumps = Vec::new();
                    let mut last_ts = f32::NEG_INFINITY;

                    for (ts, event_type, value, _) in events {
                        if event_type == event && values.contains(value) && ts - last_ts >= *min_delay {
                            let random = pseudo_random(group_index as u32, jumps.len() as u32) * 2.0 - 1.0;
                            jumps.push((*ts, CAR_JUMP_VELOCITY * (1.0 + random * randomness.max(0.05) * 2.0)));
                            last_ts = *ts;
                        }
                    }

                    GroupAnim::CarJump {
                        jumps: jumps.into_boxed_slice(),
                    }
                },
                PackGroup::SinMove { event, start, end, start_value_offset } => GroupAnim::SinMove {
                    start: to_vec(start),
                    end: to_vec(end),
                    events: Box::from_iter(events.iter().filter(|(_, event_type, _, _)| event_type == event).map(|(ts, _, value, _)| (*ts, *value))),
                    start_value_offset: *start_value_offset,
                },
                PackGroup::Other => GroupAnim::Static,
            }
        }));

        let slots_len = slots.len();
        let groups_len = groups.len();

        Self {
            show,
            slots: slots.into_boxed_slice(),
            states: vec![[0.0; 4]; slots_len],
            renderers,
            tubes,
            groups,
            offsets: vec![Vector3::zero(); groups_len],
        }
    }

    pub fn update(&mut self, ts: f32) {
        self.show.update(ts);

        for (state, light_id) in self.states.iter_mut().zip(self.slots.iter()) {
            *state = self.show.get_state(*light_id, ts);
        }

        // Animations.

        for (offset, group) in self.offsets.iter_mut().zip(self.groups.iter()) {
            *offset = match group {
                GroupAnim::CarJump { jumps } => {
                    let index = jumps.partition_point(|(jump_ts, _)| *jump_ts <= ts);
                    if index > 0 {
                        let (jump_ts, velocity) = jumps[index - 1];
                        let dt = ts - jump_ts;
                        Vector3::new(0.0, 0.0, (velocity * dt - 0.5 * G * dt * dt).max(0.0))
                    } else {
                        Vector3::zero()
                    }
                },
                GroupAnim::SinMove { start, end, events, start_value_offset } => {
                    let index = events.partition_point(|(event_ts, _)| *event_ts <= ts);
                    let phase = if index > 0 {
                        let (event_ts, speed) = events[index - 1];
                        let phase0 = if speed == 0 {
                            *start_value_offset
                        } else {
                            pseudo_random(index as u32, 7) * std::f32::consts::TAU
                        };

                        phase0 + speed as f32 * 0.5 * (ts - event_ts)
                    } else {
                        *start_value_offset
                    };

                    *start + (*end - *start) * (0.5 + 0.5 * phase.sin())
                },
                GroupAnim::Static => Vector3::zero(),
            };
        }

        // Light tubes.

        for tube in self.tubes.iter() {
            let state = tube.slot_opt.map_or([0.0; 4], |slot| self.states[slot]);
            let intensity = state[3] * tube.gain;

            if intensity > MIN_VISIBLE {
                tube.model.set_color(&Color([state[0] * intensity, state[1] * intensity, state[2] * intensity]));

                if let Some(group) = tube.group_opt {
                    tube.model.set_pos(&(tube.pos + self.offsets[group]));
                }

                tube.model.set_visible(true);
            } else {
                tube.model.set_visible(false);
            }
        }

        // Surfaces: base color + light of the nearby tubes.

        for renderer in self.renderers.iter() {
            let mut color = renderer.base;

            for (slot, weight) in renderer.lights.iter() {
                let state = &self.states[*slot];
                let f = state[3] * weight * SURFACE_GAIN;

                color[0] += state[0] * f;
                color[1] += state[1] * f;
                color[2] += state[2] * f;
            }

            renderer.model.set_color(&Color(color));

            if let Some(group) = renderer.group_opt {
                renderer.model.set_pos(&(renderer.pos + self.offsets[group]));
            }
        }
    }
}

fn to_vec(v: &[f32; 3]) -> Vector3<f32> {
    Vector3::new(v[0], v[1], v[2])
}

fn to_quat(q: &[f32; 4]) -> Quaternion<f32> {
    let q = Quaternion::new(q[3], q[0], q[1], q[2]);
    let magnitude = q.magnitude();

    if magnitude > 0.0 {
        q / magnitude
    } else {
        Quaternion::new(1.0, 0.0, 0.0, 0.0)
    }
}

// Deterministic pseudo random number in [0, 1).
fn pseudo_random(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;

    (x >> 8) as f32 / (1 << 24) as f32
}
