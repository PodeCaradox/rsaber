// Saber effects like in Beat Saber: the fake glows of the saber (without bloom post-processing)
// and the saber trail (SaberTrail, SaberTrailRenderer, TrailElementCollection).

use std::rc::Rc;
use std::time::Instant;

use cgmath::{InnerSpace, Quaternion, Vector3, Zero};

use crate::render::model::{BsModels, Color, CustomTrailDef, ModelRegistry, SABER_DIR, SaberGlow, SaberGlowParam, SaberGlowType, TrailParam, TrailSegment};

// Beat Saber: SaberTrail of BasicSaberModel.
const TRAIL_DURATION: f32 = 0.4; // [s] _trailDuration
const SAMPLING_FREQUENCY: f32 = 120.0; // [Hz] _samplingFrequency
const GRANULARITY: usize = 45; // _granularity: rows of the trail mesh
const WHITE_SECTION_MAX_DURATION: f32 = 0.03; // [s] _whiteSectionMaxDuration
// Samples: ceil(_samplingFrequency * _trailDuration) + 3 (51 for Beat Saber's trail).
fn capacity(duration: f32) -> usize {
    (SAMPLING_FREQUENCY * duration).ceil() as usize + 3
}

// Blade along the saber [m] (Beat Saber: bottom and top of the blade, the trail width is the
// distance).
const BLADE_BOTTOM: f32 = 0.0;
const BLADE_TOP: f32 = 1.0;

pub struct SaberFx {
    glows: Vec<Rc<SaberGlow>>, // None for custom sabers (they have their own glow).
    trails: Vec<Trail>,
}

// One trail of the saber (Beat Saber's SaberTrail; custom sabers can have several CustomTrails).
struct Trail {
    start: Instant,
    color: [f32; 4], // Trail color: linear, alpha
    duration: f32, // [s] Trail duration
    bottom: Vector3<f32>, // [m] Bottom and top of the trail in saber space (CustomTrail
    top: Vector3<f32>,    // PointStart/PointEnd, also beside the blade)
    capacity: usize,
    segments: Box<[Rc<TrailSegment>]>,
    elements: TrailElements,
    sampling_opt: Option<Sampling>, // None: the trail is reset.
}

struct Sampling {
    last_element_time: f32,
    prev_time: f32,
    prev_bottom: Vector3<f32>,
    prev_top: Vector3<f32>,
}

impl SaberFx {
    // custom_trails_opt: the trails of a custom saber (CustomTrail, all of them, with the Beat
    // Saber trail texture), None: Beat Saber's saber.
    pub fn new(model_reg: &mut ModelRegistry, color: &Color, models_opt: Option<Rc<BsModels>>, custom_trails_opt: Option<&[CustomTrailDef]>) -> Self {
        let glows = match custom_trails_opt {
            None => Vec::from([SaberGlowType::Blade, SaberGlowType::Handle].map(|glow_type| model_reg.create(SaberGlowParam::new(glow_type, color).with_models(models_opt.clone())))),
            Some(_) => Vec::new(),
        };

        // Alpha of the trail tint: Beat Saber "Intensität der Säbelspur" (default 0.5).
        let intensity = crate::settings::Settings::get().saber_trail_intensity.clamp(0.0, 1.0);
        let saber_color = [color.0[0], color.0[1], color.0[2], intensity];

        let trails = match custom_trails_opt {
            None => Vec::from([Trail::new(model_reg, saber_color, TRAIL_DURATION, SABER_DIR.normalize() * BLADE_BOTTOM, SABER_DIR.normalize() * BLADE_TOP)]),
            Some(trails) => trails.iter().map(|trail| {
                let rgba = trail.color_opt.unwrap_or([color.0[0], color.0[1], color.0[2], 1.0]);
                let color = [rgba[0] * trail.multiplier[0], rgba[1] * trail.multiplier[1], rgba[2] * trail.multiplier[2], intensity * rgba[3] * trail.multiplier[3]];
                Trail::new(model_reg, color, trail.duration, Vector3::from(trail.start), Vector3::from(trail.end))
            }).collect(),
        };

        Self {
            glows,
            trails,
        }
    }

    pub fn update(&mut self, pose_opt: Option<(&Vector3<f32>, &Quaternion<f32>)>) {
        let Some((pos, rot)) = pose_opt else {
            for glow in self.glows.iter() {
                glow.set_visible(false);
            }

            for trail in self.trails.iter_mut() {
                trail.hide();
            }

            return;
        };

        // Fake glows.

        for glow in self.glows.iter() {
            glow.set_pose(pos, rot);
            glow.set_visible(true);
        }

        for trail in self.trails.iter_mut() {
            trail.update(pos, rot);
        }
    }
}

impl Trail {
    fn new(model_reg: &mut ModelRegistry, color: [f32; 4], duration: f32, bottom: Vector3<f32>, top: Vector3<f32>) -> Self {
        let segments = Box::from_iter((0..GRANULARITY - 1).map(|_| model_reg.create(TrailParam::new())));

        Self {
            start: Instant::now(),
            color,
            duration,
            bottom,
            top,
            capacity: capacity(duration),
            segments,
            elements: TrailElements::new(capacity(duration)),
            sampling_opt: None,
        }
    }

    fn hide(&mut self) {
        for segment in self.segments.iter() {
            segment.set_visible(false);
        }

        self.sampling_opt = None;
    }

    fn update(&mut self, pos: &Vector3<f32>, rot: &Quaternion<f32>) {
        // Trail (Beat Saber: SaberTrail.LateUpdate): the samples are taken with a fixed
        // frequency, interpolated between the last two frames.

        let time = self.start.elapsed().as_secs_f32();
        let bottom = pos + rot * self.bottom;
        let top = pos + rot * self.top;

        if let Some(sampling) = &mut self.sampling_opt {
            let step = 1.0 / SAMPLING_FREQUENCY;
            let count = ((time - sampling.last_element_time) * SAMPLING_FREQUENCY).floor().max(0.0) as usize;

            // After a long frame, the older samples would be overwritten anyway.

            let skip = count.saturating_sub(self.capacity);
            sampling.last_element_time += skip as f32 * step;

            for _ in skip..count {
                sampling.last_element_time += step;

                let dt = time - sampling.prev_time;
                let lerp = if dt > 0.0 { (time - sampling.last_element_time) / dt } else { 0.0 };
                let sample_bottom = bottom + (sampling.prev_bottom - bottom) * lerp;
                let sample_top = top + (sampling.prev_top - top) * lerp;

                self.elements.set_head(&sample_bottom, &sample_top, sampling.last_element_time);
                self.elements.move_tail_to_head();
            }

            sampling.prev_time = time;
            sampling.prev_bottom = bottom;
            sampling.prev_top = top;
        } else {
            self.elements.init(&bottom, &top, time);
            self.sampling_opt = Some(Sampling {
                last_element_time: time,
                prev_time: time,
                prev_bottom: bottom,
                prev_top: top,
            });
        }

        self.elements.set_head(&bottom, &top, time);
        self.elements.update_distances();

        // Not moving: no trail.

        if self.elements.total_distance < 1.0e-5 {
            for segment in self.segments.iter() {
                segment.set_visible(false);
            }

            return;
        }

        // Rows of the trail mesh (Beat Saber: SaberTrailRenderer.UpdateVertices): along the
        // distance of the samples, white at the newest part (less if the saber is fast).

        let half_width = (self.top - self.bottom).magnitude() * 0.5;
        let mut rows = [(Vector3::zero(), Vector3::zero(), [0.0; 4], 0.0); GRANULARITY]; // (bottom, top, color, v)
        let mut state = LerpState::default();
        let (mut row_pos, mut row_normal, mut row_time) = self.elements.interpolate(0.0, &mut state);

        for (i, row) in rows.iter_mut().enumerate() {
            let age = time - row_time;
            let (next_pos, next_normal, next_time) = self.elements.interpolate((i + 1) as f32 / GRANULARITY as f32, &mut state);

            let color = if age < WHITE_SECTION_MAX_DURATION {
                let white = 1.0 - age / WHITE_SECTION_MAX_DURATION;
                let speed = ((next_pos - row_pos).magnitude() * GRANULARITY as f32 / self.duration).max(2.5);
                let factor = 2.5 / speed * 0.8 + 1.0 - 0.8;

                self.color.map(|c| c + (1.0 - c) * white * factor) // Lerp to white (unclamped).
            } else {
                self.color
            };

            *row = (row_pos - row_normal * half_width, row_pos + row_normal * half_width, color, age / self.duration);

            row_pos = next_pos;
            row_normal = next_normal;
            row_time = next_time;
        }

        for (segment, pair) in self.segments.iter().zip(rows.windows(2)) {
            let (bottom0, top0, color0, v0) = pair[0];
            let (bottom1, top1, color1, v1) = pair[1];

            // Beyond the end of the trail, the texture is transparent.

            if v0 < 1.0 {
                segment.set(&[bottom0.into(), top0.into(), bottom1.into(), top1.into()], &[color0, color1], &[v0, v1]);
                segment.set_visible(true);
            } else {
                segment.set_visible(false);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct TrailElement {
    pos: Vector3<f32>, // Middle of the blade
    normal: Vector3<f32>, // Bottom -> top
    time: f32,
    distance: f32, // From the head
    local_distance: f32, // From the previous element
}

impl TrailElement {
    fn new(bottom: &Vector3<f32>, top: &Vector3<f32>, time: f32) -> Self {
        Self {
            pos: (bottom + top) * 0.5,
            normal: top - bottom,
            time,
            distance: 0.0,
            local_distance: 0.0,
        }
    }
}

#[derive(Default)]
struct LerpState {
    segment_index: usize,
    segment_lerp: f32,
}

// Beat Saber: TrailElementCollection, a ring buffer of the samples, the head (index 0) is the
// current position of the blade.
struct TrailElements {
    elements: Box<[TrailElement]>,
    capacity: usize,
    head_index: usize,
    total_distance: f32,
}

impl TrailElements {
    fn new(capacity: usize) -> Self {
        let element = TrailElement::new(&Vector3::zero(), &Vector3::zero(), 0.0);

        Self {
            elements: vec![element; capacity].into_boxed_slice(),
            capacity,
            head_index: 0,
            total_distance: 0.0,
        }
    }

    fn init(&mut self, bottom: &Vector3<f32>, top: &Vector3<f32>, time: f32) {
        self.elements.fill(TrailElement::new(bottom, top, time));
        self.head_index = 0;
        self.total_distance = 0.0;
    }

    fn get(&self, index: usize) -> &TrailElement {
        &self.elements[(self.head_index + index) % self.capacity]
    }

    fn get_mut(&mut self, index: usize) -> &mut TrailElement {
        &mut self.elements[(self.head_index + index) % self.capacity]
    }

    fn set_head(&mut self, bottom: &Vector3<f32>, top: &Vector3<f32>, time: f32) {
        let head = TrailElement::new(bottom, top, time);
        *self.get_mut(0) = head;

        let next = self.get_mut(1);
        next.local_distance = (next.pos - head.pos).magnitude();
    }

    fn move_tail_to_head(&mut self) {
        self.head_index = (self.head_index + self.capacity - 1) % self.capacity;

        let next = *self.get(1);
        *self.get_mut(0) = TrailElement {
            distance: 0.0,
            local_distance: 0.0,
            ..next
        };
    }

    fn update_distances(&mut self) {
        let mut total = 0.0;

        for index in 0..self.capacity {
            let element = self.get_mut(index);
            total += element.local_distance;
            element.distance = total;
        }

        self.total_distance = total;
    }

    // Position, normal (normalized) and time at t (0..1) of the total distance, a Catmull-Rom
    // spline through the samples. The state is reused for increasing t.
    fn interpolate(&self, t: f32, state: &mut LerpState) -> (Vector3<f32>, Vector3<f32>, f32) {
        self.update_lerp_state(t, state);

        let index = state.segment_index;
        let lerp = state.segment_lerp;

        let e0 = self.get(index.saturating_sub(1));
        let e1 = self.get(index);
        let e2 = self.get((index + 1).min(self.capacity - 1));
        let e3 = self.get((index + 2).min(self.capacity - 1));

        let pos = catmull_rom(e0.pos, e1.pos, e2.pos, e3.pos, lerp);
        let normal = catmull_rom(e0.normal, e1.normal, e2.normal, e3.normal, lerp);
        let normal = if normal.magnitude2() > 1.0e-12 { normal.normalize() } else { SABER_DIR };
        let time = e1.time + (e2.time - e1.time) * lerp.clamp(0.0, 1.0);

        (pos, normal, time)
    }

    fn update_lerp_state(&self, t: f32, state: &mut LerpState) {
        let distance = (t * self.total_distance).min(self.total_distance);

        if distance <= 0.0 {
            state.segment_index = 0;
            state.segment_lerp = 0.0;
            return;
        }

        for index in state.segment_index + 1..self.capacity {
            let element = self.get(index);

            if element.distance >= distance {
                state.segment_index = index - 1;
                state.segment_lerp = if element.local_distance > 0.0 { (distance - element.distance + element.local_distance) / element.local_distance } else { 1.0 };
                return;
            }
        }

        state.segment_index = self.capacity - 2;
        state.segment_lerp = 1.0;
    }
}

// Beat Saber: SplineUtils.Interpolate.
fn catmull_rom(p0: Vector3<f32>, p1: Vector3<f32>, p2: Vector3<f32>, p3: Vector3<f32>, t: f32) -> Vector3<f32> {
    let a = p0 * -0.5 + p1 * 1.5 - p2 * 1.5 + p3 * 0.5;
    let b = p0 - p1 * 2.5 + p2 * 2.0 - p3 * 0.5;
    let c = (p2 - p0) * 0.5;

    ((a * t + b) * t + c) * t + p1
}
