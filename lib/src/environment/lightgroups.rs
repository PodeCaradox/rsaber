// Light groups ("v3 lights"): unpacks the event boxes of a map into events per element
// of the light groups of the environment and evaluates the color, rotation, translation and
// float FX values (effects like material properties, scales and switches) of the elements over
// time.
//
// Follows Beat Saber: index filters (incl. random order and limits), beat and value
// distribution, box groups which cut off the events of earlier groups, events which
// use the previous value, transitions with easing and strobes.

use std::collections::{HashMap, HashSet};

pub use crate::ease::ease;

use crate::environment::lightshow::Rgba;
use crate::environment::pack::PackLightGroup;
use crate::lightbox::{BoxType, EventBox, EventBoxGroup, IndexFilterData};

#[derive(Clone, Copy)]
pub struct ColorEvent {
    pub time: f32,
    use_previous: bool,
    ease: i32,
    pub color_type: i32,
    pub brightness: f32,
    strobe_frequency: i32, // [1/beat]
    strobe_brightness: f32,
    strobe_fade: bool,
    beat_duration: f32, // [s] at the time of the event
}

// (time, brightness) of the events; events with "use previous" have the brightness of the
// previous event (LightColorBeatmapEventData.CopyBrightnessAndColorFrom).
pub fn get_brightnesses(events: &[ColorEvent]) -> Vec<(f32, f32)> {
    let mut brightness = 0.0;
    events.iter().map(|event| {
        if !event.use_previous {
            brightness = event.brightness;
        }
        (event.time, brightness)
    }).collect()
}

#[derive(Clone, Copy)]
pub struct RotationEvent {
    pub time: f32,
    use_previous: bool,
    ease: i32,
    rotation: f32, // [deg]
    loops: i32,
    direction: i32,
}

#[derive(Clone, Copy)]
pub struct TranslationEvent {
    pub time: f32,
    use_previous: bool,
    ease: i32,
    translation: f32,
    distribution: f32,
}

#[derive(Clone, Copy)]
pub struct FloatFxEvent {
    pub time: f32,
    use_previous: bool,
    ease: i32,
    value: f32,
}

// Events per element: (group id, element) for colors and float FX, (group id, element, axis)
// else.
#[derive(Default)]
pub struct LightGroupEvents {
    pub colors: HashMap<(i32, i32), Box<[ColorEvent]>>,
    pub rotations: HashMap<(i32, i32, i32), Box<[RotationEvent]>>,
    pub translations: HashMap<(i32, i32, i32), Box<[TranslationEvent]>>,
    pub floats: HashMap<(i32, i32), Box<[FloatFxEvent]>>,
}

impl LightGroupEvents {
    // Beat Saber: LightColorBeatmapEventData.DisableStrobe for all color events.
    pub fn disable_strobes(&mut self) {
        for event in self.colors.values_mut().flat_map(|events| events.iter_mut()) {
            event.strobe_frequency = 0;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.rotations.is_empty() && self.translations.is_empty() && self.floats.is_empty()
    }
}

// --- .NET System.Random (seeded), used by Beat Saber for random index filters -------

const MBIG: i32 = i32::MAX;
const MSEED: i32 = 161_803_398;

struct NetRandom {
    seeds: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl NetRandom {
    fn new(seed: i32) -> Self {
        let mut seeds = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = MSEED.wrapping_sub(subtraction);
        seeds[55] = mj;

        let mut mk = 1i32;
        for i in 1..55 {
            let ii = (21 * i) % 55;
            seeds[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(MBIG);
            }
            mj = seeds[ii];
        }

        for _ in 1..5 {
            for i in 1..56 {
                seeds[i] = seeds[i].wrapping_sub(seeds[1 + (i + 30) % 55]);
                if seeds[i] < 0 {
                    seeds[i] = seeds[i].wrapping_add(MBIG);
                }
            }
        }

        Self {
            seeds,
            inext: 0,
            inextp: 21,
        }
    }

    fn sample(&mut self) -> f64 {
        self.inext += 1;
        if self.inext >= 56 {
            self.inext = 1;
        }

        self.inextp += 1;
        if self.inextp >= 56 {
            self.inextp = 1;
        }

        let mut value = self.seeds[self.inext].wrapping_sub(self.seeds[self.inextp]);
        if value == MBIG {
            value -= 1;
        }
        if value < 0 {
            value = value.wrapping_add(MBIG);
        }

        self.seeds[self.inext] = value;
        value as f64 * (1.0 / MBIG as f64)
    }

    // Random.Next(maxValue)
    fn next(&mut self, max: i32) -> i32 {
        (self.sample() * max as f64) as i32
    }
}

// --- Index filter -------------------------------------------------------------------

const RANDOM_KEEP_ORDER: i32 = 1;
const RANDOM_ELEMENTS: i32 = 2;
const LIMIT_DURATION: i32 = 1;
const LIMIT_DISTRIBUTION: i32 = 2;

struct IndexFilter {
    start: i32,
    step: i32,
    count: i32,
    group_size: i32,
    random: i32,
    seed: i32,
    chunk_size: i32,
    visible_count: i32,
    limit_affects: i32,
}

fn ceil_to_int(value: f32) -> i32 {
    value.ceil() as i32
}

impl IndexFilter {
    fn new(data: &IndexFilterData, group_size: i32) -> Option<Self> {
        if group_size <= 0 {
            return None;
        }

        let chunk_size = if data.chunks != 0 { ceil_to_int(group_size as f32 / data.chunks as f32) } else { 1 };
        if chunk_size <= 0 {
            return None;
        }

        let count = ceil_to_int(group_size as f32 / chunk_size as f32);

        let (start, step, filter_count) = match data.kind {
            // Division: param0 sections, param1 = section index.
            1 => {
                if data.param0 <= 0 {
                    return None;
                }

                let section = ceil_to_int(count as f32 / data.param0 as f32);
                let (from, to) = if data.reversed {
                    let from = count - section * data.param1 - 1;
                    (from, (from - section + 1).max(0))
                } else {
                    let from = section * data.param1;
                    (from, (count - 1).min(from + section - 1))
                };

                (from, if to - from >= 0 { 1 } else { -1 }, (to - from).abs() + 1)
            },
            // Step and offset: param0 = offset, param1 = step.
            2 => {
                let remaining = count - data.param0;
                if remaining <= 0 {
                    return None;
                }

                let elements = if data.param1 != 0 { ceil_to_int(remaining as f32 / data.param1 as f32) } else { 1 };

                if data.reversed {
                    (count - 1 - data.param0, -data.param1, elements)
                } else {
                    (data.param0, data.param1, elements)
                }
            },
            _ => return None,
        };

        let visible_count = if data.limit == 0.0 || data.limit == 1.0 {
            filter_count
        } else {
            ceil_to_int(filter_count as f32 * data.limit)
        };

        Some(Self {
            start,
            step,
            count: filter_count,
            group_size,
            random: data.random,
            seed: data.seed,
            chunk_size,
            visible_count,
            limit_affects: data.limit_affects,
        })
    }

    // (element id, duration order index, distribution order index)
    fn elements(&self) -> Vec<(i32, i32, i32)> {
        let count = self.count.max(0) as usize;
        let mut values: Vec<i32> = (0..count as i32).map(|i| self.start + i * self.step).collect();

        if self.random != 0 && self.random & RANDOM_KEEP_ORDER == 0 {
            // ShuffleExtensions.Shuffle (inside-out)
            let mut rng = NetRandom::new(self.seed);
            let mut shuffled: Vec<i32> = Vec::with_capacity(count);
            for value in values {
                let j = rng.next(shuffled.len() as i32 + 1) as usize;
                if j >= shuffled.len() {
                    shuffled.push(value);
                } else {
                    let moved = shuffled[j];
                    shuffled.push(moved);
                    shuffled[j] = value;
                }
            }
            values = shuffled;
        }

        let mut order: Vec<i32> = (0..count as i32).collect();
        if self.visible_count > 0 {
            if self.random & RANDOM_ELEMENTS == 0 {
                // TakeWithTombstone
                for (index, value) in order.iter_mut().enumerate() {
                    if index as i32 >= self.visible_count {
                        *value = -1;
                    }
                }
            } else {
                // PickRandomElementsWithTombstone
                let mut rng = NetRandom::new(self.seed);
                let mut picked = 0;
                for (index, value) in order.iter_mut().enumerate() {
                    if rng.next(self.count - index as i32) < self.visible_count - picked {
                        picked += 1;
                    } else {
                        *value = -1;
                    }
                }
            }
        }

        let mut result = Vec::new();
        let mut limited_order_index = 0;

        for (value, index) in values.into_iter().zip(order.into_iter()) {
            if index == -1 {
                continue;
            }

            for local in 0..self.chunk_size {
                let id = value * self.chunk_size + local;
                if id >= self.group_size {
                    break;
                }
                if id < 0 {
                    continue;
                }

                let duration_index = if self.limit_affects & LIMIT_DURATION != 0 { limited_order_index } else { index };
                let distribution_index = if self.limit_affects & LIMIT_DISTRIBUTION != 0 { limited_order_index } else { index };
                result.push((id, duration_index, distribution_index));
            }

            limited_order_index += 1;
        }

        result
    }

    fn duration_count(&self) -> i32 {
        if self.limit_affects & LIMIT_DURATION != 0 { self.visible_count } else { self.count }
    }

    fn distribution_count(&self) -> i32 {
        if self.limit_affects & LIMIT_DISTRIBUTION != 0 { self.visible_count } else { self.count }
    }
}

// --- Unpacking ------------------------------------------------------------------------

struct ElementData {
    group: usize,
    box_index: usize,
    distribution_index: i32,
    distribution_count: i32,
    beat_offset: f32,
    start_beat: f32,
}

fn beat_step(event_box: &EventBox, filter: &IndexFilter) -> f32 {
    if event_box.beat_type == 1 {
        // Wave: the whole box (including its events) spans the given beats.
        let last_beat = event_box.events.last().map_or(0.0, |event| event.beat);
        (event_box.beat_param - last_beat).max(0.0) / (filter.duration_count() - 1).max(1) as f32
    } else {
        event_box.beat_param
    }
}

fn value_distribution(event_box: &EventBox, is_first: bool, index: i32, count: i32) -> f32 {
    if !event_box.affect_first && is_first {
        return 0.0;
    }

    if event_box.param_type == 1 {
        event_box.param * ease(index as f32 / (count - 1).max(1) as f32, event_box.ease)
    } else {
        event_box.param * ease(index as f32 / count.max(1) as f32, event_box.ease) * count as f32
    }
}

// beat_to_time: beat -> song time [s] and length of a beat [s] at this time.
pub fn unpack(groups: &[EventBoxGroup], light_groups: &[PackLightGroup], beat_to_time: &dyn Fn(f32) -> Option<(f32, f32)>) -> LightGroupEvents {
    let light_group_of = |id: i32| light_groups.iter().find(|group| group.id == id);

    let mut sorted: Vec<&EventBoxGroup> = groups.iter().filter(|group| light_group_of(group.group_id).is_some()).collect();
    sorted.sort_by(|group1, group2| group1.beat.total_cmp(&group2.beat));

    // Element data per (group id, element, box type, axis), in the order of the box groups.
    let mut chains: HashMap<(i32, i32, u8, i32), Vec<ElementData>> = HashMap::new();

    for (group_index, group) in sorted.iter().enumerate() {
        let light_group = light_group_of(group.group_id).unwrap();
        let mut seen: HashSet<(i32, i32)> = HashSet::new();

        for (box_index, event_box) in group.boxes.iter().enumerate() {
            let axis = event_box.axis.clamp(0, 2) as usize;
            let (type_code, subtype, size) = match group.box_type {
                BoxType::Color => (0u8, 0, if light_group.color_count > 0 { light_group.color_count } else { light_group.count }),
                BoxType::Rotation => (1u8, axis as i32, light_group.rotation_counts[axis]),
                BoxType::Translation => (2u8, axis as i32, light_group.translation_counts[axis]),
                BoxType::FloatFx => (3u8, 0, if light_group.fx_count > 0 { light_group.fx_count } else { light_group.count }),
            };

            let Some(filter) = IndexFilter::new(&event_box.filter, size) else {
                continue;
            };

            let step = beat_step(event_box, &filter);

            for (element, duration_index, distribution_index) in filter.elements() {
                if !seen.insert((element, subtype)) {
                    continue; // The first box of the group wins.
                }

                let beat_offset = step * duration_index as f32;

                chains.entry((group.group_id, element, type_code, subtype)).or_default().push(ElementData {
                    group: group_index,
                    box_index,
                    distribution_index,
                    distribution_count: filter.distribution_count(),
                    beat_offset,
                    start_beat: group.beat + beat_offset,
                });
            }
        }
    }

    let mut colors: HashMap<(i32, i32), Vec<ColorEvent>> = HashMap::new();
    let mut rotations: HashMap<(i32, i32, i32), Vec<RotationEvent>> = HashMap::new();
    let mut translations: HashMap<(i32, i32, i32), Vec<TranslationEvent>> = HashMap::new();
    let mut floats: HashMap<(i32, i32), Vec<FloatFxEvent>> = HashMap::new();

    for ((group_id, element, type_code, subtype), chain) in chains.iter() {
        for (index, data) in chain.iter().enumerate() {
            // The next box group of the same element cuts off the events.
            let max_beat = chain.get(index + 1).map_or(f32::MAX, |next| next.start_beat);

            let group = sorted[data.group];
            let event_box = &group.boxes[data.box_index];
            let direction = if event_box.flip { -1.0 } else { 1.0 };

            for (event_index, event) in event_box.events.iter().enumerate() {
                let distribution = value_distribution(event_box, event_index == 0, data.distribution_index, data.distribution_count);
                let beat = group.beat + event.beat + data.beat_offset;

                match type_code {
                    0 => {
                        if beat >= max_beat {
                            continue;
                        }

                        let Some((time, beat_duration)) = beat_to_time(beat) else {
                            continue;
                        };

                        colors.entry((*group_id, *element)).or_default().push(ColorEvent {
                            time,
                            use_previous: event.use_previous,
                            ease: event.ease,
                            color_type: event.color_type,
                            brightness: event.brightness + distribution,
                            strobe_frequency: event.strobe_frequency,
                            strobe_brightness: event.strobe_brightness,
                            strobe_fade: event.strobe_fade,
                            beat_duration,
                        });
                    },
                    1 => {
                        if beat > max_beat {
                            continue;
                        }

                        let Some((time, _)) = beat_to_time(beat) else {
                            continue;
                        };

                        let extra_loops = (distribution.abs() / 360.0).floor() as i32;
                        let distribution = (distribution.abs() % 360.0) * sign(distribution);

                        rotations.entry((*group_id, *element, *subtype)).or_default().push(RotationEvent {
                            time,
                            use_previous: event.use_previous,
                            ease: event.ease,
                            rotation: (distribution + event.rotation) * direction,
                            loops: event.loops + extra_loops,
                            direction: event.direction,
                        });
                    },
                    3 => {
                        if beat >= max_beat { // Like colors, rotations and translations at the same beat stay.
                            continue;
                        }

                        let Some((time, _)) = beat_to_time(beat) else {
                            continue;
                        };

                        // Beat Saber: FloatFxBeatmapEventDataBox, value + distribution.
                        floats.entry((*group_id, *element)).or_default().push(FloatFxEvent {
                            time,
                            use_previous: event.use_previous,
                            ease: event.ease,
                            value: event.value + distribution,
                        });
                    },
                    _ => {
                        if beat > max_beat {
                            continue;
                        }

                        let Some((time, _)) = beat_to_time(beat) else {
                            continue;
                        };

                        translations.entry((*group_id, *element, *subtype)).or_default().push(TranslationEvent {
                            time,
                            use_previous: event.use_previous,
                            ease: event.ease,
                            translation: event.translation * direction,
                            distribution: distribution * direction,
                        });
                    },
                }
            }
        }
    }

    // Sort by time and resolve the events which use the value of the previous event.

    let colors = colors.into_iter().map(|(key, mut events)| {
        events.sort_by(|event1, event2| event1.time.total_cmp(&event2.time));
        for index in 1..events.len() {
            if events[index].use_previous {
                let previous = events[index - 1];
                let event = &mut events[index];
                event.color_type = previous.color_type;
                event.brightness = previous.brightness;
                event.strobe_frequency = previous.strobe_frequency;
                event.strobe_brightness = previous.strobe_brightness;
                event.strobe_fade = previous.strobe_fade;
            }
        }
        (key, events.into_boxed_slice())
    }).collect();

    let rotations = rotations.into_iter().map(|(key, mut events)| {
        events.sort_by(|event1, event2| event1.time.total_cmp(&event2.time));
        for index in 1..events.len() {
            if events[index].use_previous {
                events[index].rotation = events[index - 1].rotation;
            }
        }
        (key, events.into_boxed_slice())
    }).collect();

    let translations = translations.into_iter().map(|(key, mut events)| {
        events.sort_by(|event1, event2| event1.time.total_cmp(&event2.time));
        for index in 1..events.len() {
            if events[index].use_previous {
                events[index].translation = events[index - 1].translation;
                events[index].distribution = events[index - 1].distribution;
            }
        }
        (key, events.into_boxed_slice())
    }).collect();

    let floats = floats.into_iter().map(|(key, mut events)| {
        events.sort_by(|event1, event2| event1.time.total_cmp(&event2.time));
        for index in 1..events.len() {
            if events[index].use_previous {
                events[index].value = events[index - 1].value;
            }
        }
        (key, events.into_boxed_slice())
    }).collect();

    LightGroupEvents {
        colors,
        rotations,
        translations,
        floats,
    }
}

// --- Evaluation ------------------------------------------------------------------------

// Tween progress (Tweening.Tween.Update).
fn progress(elapsed: f32, duration: f32) -> f32 {
    if duration > 0.0 {
        elapsed.min(duration + 0.001).max(0.0) / duration
    } else {
        1.0
    }
}

// Color of a light element (LightColorEventHandler), None before the first event.
// get_color: color type (0, 1, 2) -> linear rgb, depending on the color boost.
// Color of a color event of a group with WhiteColorOrAlphaGroupEffect (Lizzo's rainbow):
// GetColor returns the default color of the manager, for white (color type 2) the white color of
// the scheme (without boost); its alpha is multiplied with the brightness of the event.
// default_color: linear rgb and alpha, white: the scheme's white (linear).
pub fn white_color_or_alpha(color_type: i32, default_color: &[f32; 4], white: &[f32; 3]) -> ([f32; 3], f32) {
    if color_type == 2 {
        (*white, 1.0)
    } else {
        ([default_color[0], default_color[1], default_color[2]], default_color[3])
    }
}

pub fn eval_color(events: &[ColorEvent], ts: f32, get_color: &dyn Fn(i32) -> [f32; 3]) -> Option<Rgba> {
    eval_color_alpha(events, ts, &|color_type| (get_color(color_type), 1.0))
}

// Like eval_color(), the color of an event with its alpha factor (the brightness is multiplied by it).
pub fn eval_color_alpha(events: &[ColorEvent], ts: f32, get_color: &dyn Fn(i32) -> ([f32; 3], f32)) -> Option<Rgba> {
    let index = events.partition_point(|event| event.time <= ts);
    if index == 0 {
        return None;
    }

    let event = &events[index - 1];
    let next_opt = events.get(index);

    let rgba = |event: &ColorEvent| {
        let (color, alpha) = get_color(event.color_type);
        [color[0], color[1], color[2], event.brightness * alpha]
    };

    let from = rgba(event);

    if let Some(next) = next_opt && next.ease != 0 {
        // Transition to the next event.
        let duration = next.time - event.time;
        let p = progress(ts - event.time, duration);
        let to = rgba(next);
        let t = ease(p, next.ease).clamp(0.0, 1.0); // Color.Lerp
        let color = [
            from[0] + (to[0] - from[0]) * t,
            from[1] + (to[1] - from[1]) * t,
            from[2] + (to[2] - from[2]) * t,
            from[3] + (to[3] - from[3]) * t,
        ];

        if event.strobe_frequency > 0 || next.strobe_frequency > 0 {
            let strobe_brightness = event.strobe_brightness + (next.strobe_brightness - event.strobe_brightness) * p;
            strobe(color, p, duration, event.strobe_frequency as f32 / event.beat_duration, next.strobe_frequency as f32 / event.beat_duration, strobe_brightness, event.strobe_fade)
        } else {
            Some(color)
        }
    } else if event.strobe_frequency > 0 {
        let end = next_opt.map_or(event.time + 1000.0, |next| next.time);
        let duration = end - event.time;
        let frequency = event.strobe_frequency as f32 / event.beat_duration;
        strobe(from, progress(ts - event.time, duration), duration, frequency, frequency, event.strobe_brightness, event.strobe_fade)
    } else {
        Some(from)
    }
}

// Strobe with a linearly changing frequency [Hz] (LightColorEventHandler.SetColor).
fn strobe(color: Rgba, p: f32, duration: f32, frequency0: f32, frequency1: f32, strobe_brightness: f32, fade: bool) -> Option<Rgba> {
    if duration <= 0.0 {
        return Some(color);
    }

    let x = p * duration;
    let w = x * x / (2.0 * duration);
    let phase = (-frequency0 * w + frequency0 * x + frequency1 * w) % 1.0;

    let alpha = if fade {
        let t = ease(1.0 - (phase * 2.0 - 1.0).abs(), 10); // InOutCubic
        color[3] + (strobe_brightness - color[3]) * t
    } else if phase > 0.5 {
        strobe_brightness
    } else {
        color[3]
    };

    Some([color[0], color[1], color[2], alpha])
}

// Rotation angle [deg] of an element axis (LightRotationEventHandler).
pub fn eval_rotation(events: &[RotationEvent], ts: f32) -> f32 {
    let index = events.partition_point(|event| event.time <= ts);
    if index == 0 {
        return 0.0;
    }

    let event = &events[index - 1];
    let current = repeat(event.rotation, 360.0);

    match events.get(index) {
        Some(next) if next.ease != 0 => {
            let target = compute_target_angle(current, repeat(next.rotation, 360.0), next.loops, next.direction);
            let p = progress(ts - event.time, next.time - event.time);
            current + (target - current) * ease(p, next.ease)
        },
        _ => current,
    }
}

fn compute_target_angle(current: f32, target: f32, loops: i32, direction: i32) -> f32 {
    let delta = delta_angle(current, target);

    let (angle, extra) = match direction {
        1 => (if delta >= 0.0 { current + delta } else { current + delta + 360.0 }, loops as f32 * 360.0),
        2 => (if delta <= 0.0 { current + delta } else { current + delta - 360.0 }, -(loops as f32) * 360.0),
        _ => (current + delta, sign(delta) * loops as f32 * 360.0),
    };

    angle + extra
}

// Translation of an element axis (LightTranslationEventHandler).
pub fn eval_translation(events: &[TranslationEvent], ts: f32, limits: [f32; 2], distribution_limits: [f32; 2], mirror: bool) -> f32 {
    let index = events.partition_point(|event| event.time <= ts);
    if index == 0 {
        return 0.0;
    }

    let compute = |event: &TranslationEvent| {
        let sign = if mirror { -1.0 } else { 1.0 };
        let t = (event.translation * sign + 1.0) * 0.5;
        let d = (event.distribution * sign + 1.0) * 0.5;
        limits[0] + (limits[1] - limits[0]) * t + distribution_limits[0] + (distribution_limits[1] - distribution_limits[0]) * d
    };

    let event = &events[index - 1];
    let from = compute(event);

    match events.get(index) {
        Some(next) if next.ease != 0 => {
            let to = compute(next);
            let p = progress(ts - event.time, next.time - event.time);
            from + (to - from) * ease(p, next.ease)
        },
        _ => from,
    }
}

// A transition to the next event is running (FloatFxEventHandler.HandleFloatFxEvent).
pub fn is_float_tween(events: &[FloatFxEvent], ts: f32) -> bool {
    let index = events.partition_point(|event| event.time <= ts);
    index > 0 && events.get(index).is_some_and(|next| next.ease != 0)
}

// Float FX value of an element (FloatFxEventHandler): the value of the last event, a transition
// to the next event if it has an ease type. Before the first event: None (Beat Saber sets 0 at
// the start, except for groups which are only triggered).
pub fn eval_float(events: &[FloatFxEvent], ts: f32) -> Option<f32> {
    let index = events.partition_point(|event| event.time <= ts);
    if index == 0 {
        return None;
    }

    let event = &events[index - 1];

    Some(match events.get(index) {
        Some(next) if next.ease != 0 => {
            let p = progress(ts - event.time, next.time - event.time);
            event.value + (next.value - event.value) * ease(p, next.ease)
        },
        _ => event.value,
    })
}

// Mathf.Sign
fn sign(value: f32) -> f32 {
    if value >= 0.0 { 1.0 } else { -1.0 }
}

// Mathf.Repeat
fn repeat(value: f32, length: f32) -> f32 {
    (value - (value / length).floor() * length).clamp(0.0, length)
}

// Mathf.DeltaAngle
fn delta_angle(current: f32, target: f32) -> f32 {
    let delta = repeat(target - current, 360.0);
    if delta > 180.0 { delta - 360.0 } else { delta }
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::lightbox::BoxEvent;

    #[test]
    fn white_color_or_alpha_like_beat_saber() {
        // Lizzo's rainbow: color 0 and 1 use the manager's color, white the scheme's white; the
        // alpha of the color multiplies the brightness.
        let default = [1.0, 0.5, 0.0, 0.5];
        let white = [0.9, 0.9, 0.9];
        assert_eq!(white_color_or_alpha(0, &default, &white), ([1.0, 0.5, 0.0], 0.5));
        assert_eq!(white_color_or_alpha(1, &default, &white), ([1.0, 0.5, 0.0], 0.5));
        assert_eq!(white_color_or_alpha(2, &default, &white), ([0.9, 0.9, 0.9], 1.0));
    }

    // Two box groups of the same elements: which events of the first one stay at the beat of the
    // second one (Unpack: color and float FX >=, rotation and translation >), and the steps.
    #[test]
    fn unpack_cut_off_by_next_group() {
        let filter = IndexFilterData { kind: 1, param0: 1, param1: 0, ..Default::default() };
        let event = |beat: f32, value: f32| BoxEvent { beat, brightness: value, rotation: value, translation: value, value, ..Default::default() };
        let group = |beat: f32, box_type: BoxType, events: Vec<BoxEvent>| EventBoxGroup {
            beat,
            group_id: 3,
            box_type,
            boxes: Vec::from([EventBox { filter, beat_param: 1.0, beat_type: 1, param: 0.5, param_type: 1, affect_first: true, ease: 0, axis: 0, flip: false, events }]),
        };
        let light_group = PackLightGroup { id: 3, count: 3, color_count: 3, fx_count: 3, rotation_counts: [3; 3], translation_counts: [3; 3], ..Default::default() };

        let unpack_type = |box_type: BoxType| {
            let groups = [group(0.0, box_type, Vec::from([event(0.0, 1.0), event(4.0, 2.0)])), group(4.0, box_type, Vec::from([event(0.0, 3.0)]))];
            unpack(&groups, std::slice::from_ref(&light_group), &|beat| Some((beat * 0.5, 0.5)))
        };

        // Wave: the box is 1 beat long, shorter than its events: all elements at the same time. The
        // brightness increases by 0.5 up to the last element.
        let colors = unpack_type(BoxType::Color).colors;
        assert_eq!(colors[&(3, 0)].iter().map(|event| (event.time, event.brightness)).collect::<Vec<_>>(), [(0.0, 1.0), (2.0, 3.0)]);
        assert_eq!(colors[&(3, 1)][0].brightness, 1.25);
        assert_eq!(colors[&(3, 2)][0].brightness, 1.5);

        let floats = unpack_type(BoxType::FloatFx).floats;
        assert_eq!(floats[&(3, 0)].iter().map(|event| event.value).collect::<Vec<_>>(), [1.0, 3.0]);

        assert_eq!(unpack_type(BoxType::Rotation).rotations[&(3, 0, 0)].len(), 3);
        assert_eq!(unpack_type(BoxType::Translation).translations[&(3, 0, 0)].len(), 3);
    }

    #[test]
    fn net_random_matches_dotnet() {
        // .NET: new Random(0).Next() = 1559595546, new Random(42).Next() = 1434747710.
        let mut rng = NetRandom::new(42);
        let values: Vec<i32> = (0..5).map(|_| rng.next(100)).collect();
        assert_eq!(values, vec![66, 14, 12, 52, 16]);

        let mut rng = NetRandom::new(0);
        assert_eq!((rng.sample() * MBIG as f64).round() as i64, 1_559_595_546);
    }
}
