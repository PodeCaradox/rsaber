// Saber effects like in Beat Saber: glowing blade and saber trail.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

use cgmath::{InnerSpace, Quaternion, Vector3};

use crate::render::model::{Color, ModelRegistry, SABER_DIR, TrailParam, TrailSegment, TubeLight, TubeLightParam};

const TRAIL_DURATION: f32 = 0.32; // [s] (Beat Saber: SaberTrail._trailDuration)
const TRAIL_WHITE_DURATION: f32 = 0.03; // [s] (Beat Saber: SaberTrail._whiteSectionMaxDuration)
const TRAIL_SEGMENTS: usize = 64;
const TRAIL_GAIN: f32 = 0.75;

const BLADE_BOTTOM: f32 = 0.08; // [m] along the saber
const BLADE_TOP: f32 = 1.0; // [m]
const BLADE_GLOW_RADIUS: f32 = 0.04; // [m]
const BLADE_GAIN: f32 = 0.9;

pub struct SaberFx {
    start: Instant,
    color: Color,
    blade: Rc<TubeLight>,
    segments: Box<[Rc<TrailSegment>]>,
    samples: VecDeque<(f32, Vector3<f32>, Vector3<f32>)>, // (ts, bottom, top), newest first
}

impl SaberFx {
    pub fn new(model_reg: &mut ModelRegistry, color: &Color) -> Self {
        let blade = model_reg.create(TubeLightParam::new());
        blade.set_glow_param([0.3, 0.9, 1.0, 0.03]);
        blade.set_color(&Color([color.0[0] * BLADE_GAIN, color.0[1] * BLADE_GAIN, color.0[2] * BLADE_GAIN]));

        let segments = Box::from_iter((0..TRAIL_SEGMENTS).map(|_| model_reg.create(TrailParam::new())));

        Self {
            start: Instant::now(),
            color: *color,
            blade,
            segments,
            samples: VecDeque::with_capacity(TRAIL_SEGMENTS + 1),
        }
    }

    pub fn update(&mut self, pose_opt: Option<(&Vector3<f32>, &Quaternion<f32>)>) {
        let Some((pos, rot)) = pose_opt else {
            self.blade.set_visible(false);
            self.samples.clear();

            for segment in self.segments.iter() {
                segment.set_visible(false);
            }

            return;
        };

        let ts = self.start.elapsed().as_secs_f32();
        let dir = rot * SABER_DIR.normalize();
        let bottom = pos + dir * BLADE_BOTTOM;
        let top = pos + dir * BLADE_TOP;

        // Blade.

        self.blade.set_transform(&Vector3::new(BLADE_GLOW_RADIUS, BLADE_GLOW_RADIUS, BLADE_TOP - BLADE_BOTTOM), rot, &bottom);
        self.blade.set_visible(true);

        // Trail.

        self.samples.push_front((ts, bottom, top));

        while self.samples.len() > TRAIL_SEGMENTS + 1 || self.samples.back().is_some_and(|(sample_ts, _, _)| ts - *sample_ts > TRAIL_DURATION) && self.samples.len() > 1 {
            self.samples.pop_back();
        }

        let color = self.color;

        for (i, segment) in self.segments.iter().enumerate() {
            if i + 1 < self.samples.len() {
                let (ts0, bottom0, top0) = self.samples[i];
                let (ts1, bottom1, top1) = self.samples[i + 1];

                let alpha0 = calc_alpha(ts - ts0);
                let alpha1 = calc_alpha(ts - ts1);

                segment.set(&[bottom0.into(), top0.into(), bottom1.into(), top1.into()], &color, &[alpha0, alpha1, calc_white(ts - ts0), calc_white(ts - ts1)]);
                segment.set_visible(alpha0 > 0.001);
            } else {
                segment.set_visible(false);
            }
        }
    }
}

fn calc_alpha(age: f32) -> f32 {
    let f = 1.0 - (age / TRAIL_DURATION).clamp(0.0, 1.0);
    f * f * TRAIL_GAIN
}

fn calc_white(age: f32) -> f32 {
    (1.0 - age / TRAIL_WHITE_DURATION).clamp(0.0, 1.0)
}
