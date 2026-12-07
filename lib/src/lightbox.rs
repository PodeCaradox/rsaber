// Event boxes of the newer Beat Saber lighting system ("v3 lights"): event box groups
// distribute color, rotation, translation and float FX events over the elements of a light
// group of the environment. The boxes are unpacked into events per element at runtime
// (see environment::lightgroups), because this needs the light groups of the environment.

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxType {
    Color,
    Rotation,
    Translation,
    FloatFx, // Values of effects (material properties, scales, switches, ...)
}

pub struct EventBoxGroup {
    pub beat: f32,
    pub group_id: i32,
    pub box_type: BoxType,
    pub boxes: Vec<EventBox>,
}

pub struct EventBox {
    pub filter: IndexFilterData,
    pub beat_param: f32, // Beat distribution
    pub beat_type: i32, // 1: wave, 2: step
    pub param: f32, // Distribution of brightness, rotation or translation
    pub param_type: i32,
    pub affect_first: bool,
    pub ease: i32, // Ease type of the distribution
    pub axis: i32, // Rotation and translation: 0 = x, 1 = y, 2 = z
    pub flip: bool,
    pub events: Vec<BoxEvent>,
}

#[derive(Clone, Copy, Default)]
pub struct IndexFilterData {
    pub kind: i32, // 1: division, 2: step and offset
    pub param0: i32,
    pub param1: i32,
    pub reversed: bool,
    pub chunks: i32,
    pub random: i32, // Flags: 1 = keep order, 2 = random elements
    pub seed: i32,
    pub limit: f32,
    pub limit_affects: i32, // Flags: 1 = duration, 2 = distribution
}

// Base event of a box (fields depend on the box type).
#[derive(Clone, Copy, Default)]
pub struct BoxEvent {
    pub beat: f32, // Relative to the group
    pub use_previous: bool,
    pub ease: i32, // Beat Saber EaseType, 0 = none (no transition)
    // Color
    pub color_type: i32, // 0: color 0, 1: color 1, 2: white
    pub brightness: f32,
    pub strobe_frequency: i32, // [1/beat]
    pub strobe_brightness: f32,
    pub strobe_fade: bool,
    // Rotation
    pub rotation: f32, // [deg]
    pub loops: i32,
    pub direction: i32, // 0: automatic, 1: clockwise, 2: counter clockwise
    // Translation
    pub translation: f32,
    // Float FX
    pub value: f32,
}

// Ease type of the beatmap files -> Beat Saber EaseType (Tweening).
pub fn convert_ease_type(value: i32) -> i32 {
    match value {
        0 => 1, // Linear
        1 => 5, // InQuad
        2 => 6, // OutQuad
        3 => 7, // InOutQuad
        19..=30 => value + 1, // Circ, Back, Elastic, Bounce
        100..=102 => value - 68, // Beat Saber variants
        _ => 0, // None
    }
}

fn convert_distribution_type(value: i32) -> i32 {
    if value == 1 { 1 } else { 2 }
}

fn int(value: &Value, key: &str) -> i32 {
    value.get(key).and_then(|v| v.as_f64()).map_or(0, |v| v as i32)
}

fn float(value: &Value, key: &str) -> f32 {
    value.get(key).and_then(|v| v.as_f64()).map_or(0.0, |v| v as f32)
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(|v| v.as_array()).map(|v| v.as_slice()).unwrap_or(&[])
}

// Lightshow v4 (Beat Saber omits default values, so all fields default to 0).
pub fn parse_v4(value: &Value) -> Vec<EventBoxGroup> {
    let filters = array(value, "indexFilters");
    let color_boxes = array(value, "lightColorEventBoxes");
    let color_events = array(value, "lightColorEvents");
    let rotation_boxes = array(value, "lightRotationEventBoxes");
    let rotation_events = array(value, "lightRotationEvents");
    let translation_boxes = array(value, "lightTranslationEventBoxes");
    let translation_events = array(value, "lightTranslationEvents");
    let fx_boxes = array(value, "fxEventBoxes");
    let fx_events = array(value, "floatFxEvents");

    let mut groups = Vec::new();

    for raw_group in array(value, "eventBoxGroups") {
        let box_type = match int(raw_group, "t") {
            1 => BoxType::Color,
            2 => BoxType::Rotation,
            3 => BoxType::Translation,
            4 => BoxType::FloatFx,
            _ => continue,
        };

        let mut boxes = Vec::new();

        for raw_box in array(raw_group, "e") {
            let Some(raw_filter) = filters.get(int(raw_box, "f") as usize) else {
                continue;
            };

            let (box_data_opt, event_datas) = match box_type {
                BoxType::Color => (color_boxes.get(int(raw_box, "e") as usize), color_events),
                BoxType::Rotation => (rotation_boxes.get(int(raw_box, "e") as usize), rotation_events),
                BoxType::Translation => (translation_boxes.get(int(raw_box, "e") as usize), translation_events),
                BoxType::FloatFx => (fx_boxes.get(int(raw_box, "e") as usize), fx_events),
            };

            let Some(box_data) = box_data_opt else {
                continue;
            };

            let events = array(raw_box, "l").iter().filter_map(|raw_event| {
                let data = event_datas.get(int(raw_event, "i") as usize)?;

                let mut event = BoxEvent {
                    beat: float(raw_event, "b"),
                    use_previous: int(data, "p") == 1,
                    ease: convert_ease_type(int(data, "e")),
                    ..BoxEvent::default()
                };

                match box_type {
                    BoxType::Color => {
                        event.color_type = int(data, "c").clamp(0, 2);
                        event.brightness = float(data, "b");
                        event.strobe_frequency = int(data, "f");
                        event.strobe_brightness = float(data, "sb");
                        event.strobe_fade = int(data, "sf") == 1;
                    },
                    BoxType::Rotation => {
                        event.rotation = float(data, "r");
                        event.loops = int(data, "l");
                        event.direction = int(data, "d");
                    },
                    BoxType::Translation => {
                        event.translation = float(data, "t");
                    },
                    BoxType::FloatFx => {
                        event.value = float(data, "v");
                    },
                }

                Some(event)
            }).collect();

            boxes.push(EventBox {
                filter: IndexFilterData {
                    kind: int(raw_filter, "f"),
                    param0: int(raw_filter, "p"),
                    param1: int(raw_filter, "t"),
                    reversed: int(raw_filter, "r") == 1,
                    chunks: int(raw_filter, "c"),
                    random: int(raw_filter, "n"),
                    seed: int(raw_filter, "s"),
                    limit: float(raw_filter, "l"),
                    limit_affects: int(raw_filter, "d"),
                },
                beat_param: float(box_data, "w"),
                beat_type: convert_distribution_type(int(box_data, "d")),
                param: float(box_data, "s"),
                param_type: convert_distribution_type(int(box_data, "t")),
                affect_first: int(box_data, "b") == 1,
                ease: convert_ease_type(int(box_data, "e")),
                axis: int(box_data, "a"),
                flip: int(box_data, "f") == 1,
                events,
            });
        }

        groups.push(EventBoxGroup {
            beat: float(raw_group, "b"),
            group_id: int(raw_group, "g"),
            box_type,
            boxes,
        });
    }

    groups
}

fn parse_filter(raw_filter: &Value) -> IndexFilterData {
    IndexFilterData {
        kind: int(raw_filter, "f"),
        param0: int(raw_filter, "p"),
        param1: int(raw_filter, "t"),
        reversed: int(raw_filter, "r") == 1,
        chunks: int(raw_filter, "c"),
        random: int(raw_filter, "n"),
        seed: int(raw_filter, "s"),
        limit: float(raw_filter, "l"),
        limit_affects: int(raw_filter, "d"),
    }
}

fn ease_v3(value: &Value, key: &str) -> i32 {
    // Missing ease (versions before 3.2) means linear, -1 means none.
    match value.get(key).and_then(|v| v.as_f64()) {
        Some(v) => convert_ease_type(v as i32),
        None => 1,
    }
}

// Beatmap v3: the boxes contain the events directly. VFX boxes reference float events of
// "_fxEventsCollection" by index.
pub fn parse_v3(value: &Value) -> Vec<EventBoxGroup> {
    let mut groups = Vec::new();

    let mut parse_groups = |key: &str, box_type: BoxType| {
        for raw_group in array(value, key) {
            let boxes = array(raw_group, "e").iter().map(|raw_box| {
                let filter = raw_box.get("f").map(parse_filter).unwrap_or_default();

                let (param_key, flip_key, events_key) = match box_type {
                    BoxType::Color => ("r", "", "e"),
                    BoxType::Rotation | BoxType::Translation => ("s", "r", "l"),
                    BoxType::FloatFx => ("s", "", "l"),
                };

                let events = array(raw_box, events_key).iter().filter_map(|raw_event| {
                    match box_type {
                        BoxType::Color => {
                            // Transition: 0 = instant, 1 = transition, 2 = extend.
                            let transition = int(raw_event, "i");
                            Some(BoxEvent {
                                beat: float(raw_event, "b"),
                                use_previous: transition == 2,
                                ease: if transition == 1 { 1 } else { 0 },
                                color_type: int(raw_event, "c").clamp(0, 2),
                                brightness: float(raw_event, "s"),
                                strobe_frequency: int(raw_event, "f"),
                                strobe_brightness: float(raw_event, "sb"),
                                strobe_fade: int(raw_event, "sf") == 1,
                                ..BoxEvent::default()
                            })
                        },
                        BoxType::Rotation => Some(BoxEvent {
                            beat: float(raw_event, "b"),
                            use_previous: int(raw_event, "p") == 1,
                            ease: convert_ease_type(int(raw_event, "e")),
                            rotation: float(raw_event, "r"),
                            loops: int(raw_event, "l"),
                            direction: int(raw_event, "o"),
                            ..BoxEvent::default()
                        }),
                        BoxType::Translation => Some(BoxEvent {
                            beat: float(raw_event, "b"),
                            use_previous: int(raw_event, "p") == 1,
                            ease: convert_ease_type(int(raw_event, "e")),
                            translation: float(raw_event, "t"),
                            ..BoxEvent::default()
                        }),
                        BoxType::FloatFx => {
                            let index = raw_event.as_u64()? as usize;
                            let data = value.get("_fxEventsCollection")
                                .map(|c| array(c, "_fl"))
                                .unwrap_or(&[])
                                .get(index)?;
                            Some(BoxEvent {
                                beat: float(data, "b"),
                                use_previous: int(data, "p") == 1,
                                ease: convert_ease_type(int(data, "i")),
                                value: float(data, "v"),
                                ..BoxEvent::default()
                            })
                        },
                    }
                }).collect();

                EventBox {
                    filter,
                    beat_param: float(raw_box, "w"),
                    beat_type: convert_distribution_type(int(raw_box, "d")),
                    param: float(raw_box, param_key),
                    param_type: convert_distribution_type(int(raw_box, "t")),
                    affect_first: int(raw_box, "b") == 1,
                    ease: ease_v3(raw_box, "i"),
                    axis: int(raw_box, "a"),
                    flip: !flip_key.is_empty() && int(raw_box, flip_key) == 1,
                    events,
                }
            }).collect();

            groups.push(EventBoxGroup {
                beat: float(raw_group, "b"),
                group_id: int(raw_group, "g"),
                box_type,
                boxes,
            });
        }
    };

    parse_groups("lightColorEventBoxGroups", BoxType::Color);
    parse_groups("lightRotationEventBoxGroups", BoxType::Rotation);
    parse_groups("lightTranslationEventBoxGroups", BoxType::Translation);
    parse_groups("vfxEventBoxGroups", BoxType::FloatFx);

    groups.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    groups
}
