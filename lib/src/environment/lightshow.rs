// Light show: evaluates the basic light events of a map like Beat Saber's
// LightSwitchEventEffect (on, flash, fade, transition, color boost).

use crate::environment::pack::{PackColorRef, PackColors, PackLightSwitch};
use crate::render::model::Color;
use crate::settings::EnvEffects;
use crate::songinfo::EnvColors;

const FLASH_DURATION: f32 = 0.6; // [s]
const FADE_DURATION: f32 = 1.5; // [s]
const STROBE_FILTER_FADE_DURATION: f32 = 3.0; // [s]

const NORMAL_ALPHA: f32 = 0.75;
const HIGHLIGHT_ALPHA: f32 = 1.0;

// Linear color + intensity (alpha).
pub type Rgba = [f32; 4];

#[derive(Clone)]
pub struct EnvPalette {
    env0: [f32; 3],
    env1: [f32; 3],
    envw: [f32; 3],
    env0_boost: [f32; 3],
    env1_boost: [f32; 3],
    envw_boost: [f32; 3],
    supports_boost: bool,
    saber: [[f32; 3]; 2], // Saber colors of the color scheme (linear), see with_saber_colors().
}

impl EnvPalette {
    // Colors of the map have priority over the default colors of the environment.
    pub fn new(pack_colors: &PackColors, map_colors: &EnvColors) -> Self {
        let pick = |map_color_opt: Option<Color>, pack_color: &[f32; 3]| {
            map_color_opt.map_or_else(|| Color::from_srgb_float(pack_color[0], pack_color[1], pack_color[2]).0, |color| color.0)
        };

        let env0 = pick(map_colors.env0_opt, &pack_colors.env0);
        let env1 = pick(map_colors.env1_opt, &pack_colors.env1);

        // If the map has its own colors, but no boost colors, then boost uses the normal colors.

        let has_map_colors = map_colors.env0_opt.is_some() || map_colors.env1_opt.is_some();

        Self {
            env0,
            env1,
            envw: pick(map_colors.envw_opt, &pack_colors.envw),
            env0_boost: map_colors.env0_boost_opt.map(|color| color.0).unwrap_or(if has_map_colors { env0 } else { Color::from_srgb_float(pack_colors.env0_boost[0], pack_colors.env0_boost[1], pack_colors.env0_boost[2]).0 }),
            env1_boost: map_colors.env1_boost_opt.map(|color| color.0).unwrap_or(if has_map_colors { env1 } else { Color::from_srgb_float(pack_colors.env1_boost[0], pack_colors.env1_boost[1], pack_colors.env1_boost[2]).0 }),
            envw_boost: Color::from_srgb_float(pack_colors.envw_boost[0], pack_colors.envw_boost[1], pack_colors.envw_boost[2]).0,
            supports_boost: pack_colors.supports_boost || map_colors.env0_boost_opt.is_some(),
            // Beat Saber's default saber colors, until with_saber_colors() sets the scheme's.
            saber: [Color::from_srgb_float(0.784, 0.078, 0.078).0, Color::from_srgb_float(0.157, 0.557, 0.824).0],
        }
    }

    // Saber colors of the color scheme (linear), e.g. for StaticOverridableSpriteColor.
    pub fn with_saber_colors(mut self, left: [f32; 3], right: [f32; 3]) -> Self {
        self.saber = [left, right];
        self
    }

    // ColorManager.ColorForType(ColorType): 0 saber A, 1 saber B, otherwise black.
    pub fn get_saber_color(&self, color_type: i32) -> [f32; 3] {
        match color_type {
            0 => self.saber[0],
            1 => self.saber[1],
            _ => [0.0; 3],
        }
    }

    // Color of a light group event: 0 = color 0, 1 = color 1, 2 = white (Beat Saber ColorManager).
    pub fn get_type_color(&self, color_type: i32, boost: bool) -> [f32; 3] {
        let boost = boost && self.supports_boost;
        match (color_type, boost) {
            (1, false) => self.env1,
            (1, true) => self.env1_boost,
            (2, false) => self.envw,
            (2, true) => self.envw_boost,
            (_, false) => self.env0,
            (_, true) => self.env0_boost,
        }
    }

    // Environment color of the color scheme: 0 = env0, 1 = env1, 2 = env0 boost, 3 = env1 boost.
    pub fn get_env_color(&self, index: i32, boost: bool) -> [f32; 3] {
        let boost = boost && self.supports_boost;
        match index {
            1 => if boost { self.env1_boost } else { self.env1 },
            2 => self.env0_boost,
            3 => self.env1_boost,
            _ => if boost { self.env0_boost } else { self.env0 },
        }
    }

    fn get(&self, name: &str) -> Option<[f32; 3]> {
        match name {
            "env0" => Some(self.env0),
            "env1" => Some(self.env1),
            "envw" => Some(self.envw),
            "env0_boost" => Some(self.env0_boost),
            "env1_boost" => Some(self.env1_boost),
            "envw_boost" => Some(self.envw_boost),
            _ => None,
        }
    }

    pub(crate) fn resolve(&self, color_ref_opt: &Option<PackColorRef>, def_name: &str, def_alpha: f32) -> Rgba {
        if let Some(color_ref) = color_ref_opt {
            let mul = color_ref.mul;

            if let Some(base) = &color_ref.base && let Some(color) = self.get(base) {
                return [color[0] * mul[0], color[1] * mul[1], color[2] * mul[2], mul[3]];
            }

            if let Some(color) = color_ref.color {
                let color = Color::from_srgb_float(color[0], color[1], color[2]).0;
                return [color[0], color[1], color[2], mul[3]];
            }
        }

        let color = self.get(def_name).unwrap();
        [color[0], color[1], color[2], def_alpha]
    }
}

struct GroupColors {
    // Index: 0 = color 0 (red/left), 1 = color 1 (blue/right), 2 = white.
    normal: [Rgba; 3],
    highlight: [Rgba; 3],
    normal_boost: [Rgba; 3],
    highlight_boost: [Rgba; 3],
}

#[derive(Clone, Copy)]
struct GroupEvent {
    ts: f32,
    value: i32,
    float_value: f32,
}

struct LightGroup {
    light_id: i32,
    event_type: i32,
    off_intensity: f32,
    on_start: bool,
    colors: GroupColors,
    events: Box<[GroupEvent]>,
    index_opt: Option<usize>, // Current event: last event with ts <= current ts.
}

pub struct LightShow {
    groups: Box<[LightGroup]>,
    boost_events: Box<[(f32, bool)]>,
    boost_index_opt: Option<usize>,
    effects: EnvEffects,
    prev_ts: f32,
}

impl LightShow {
    // events: (ts, event type, value, float value), sorted by ts.
    pub fn new(switches: &[PackLightSwitch], palette: &EnvPalette, events: &[(f32, i32, i32, f32)], boost_events: Vec<(f32, bool)>, effects: EnvEffects) -> Self {
        let groups = Box::from_iter(switches.iter().map(|switch| {
            let res = |color_ref_opt: &Option<PackColorRef>, def_name: &str, def_alpha: f32| palette.resolve(color_ref_opt, def_name, def_alpha);

            let normal0 = res(&switch.color0, "env0", NORMAL_ALPHA);
            let normal1 = res(&switch.color1, "env1", NORMAL_ALPHA);
            let highlight0 = res(&switch.highlight0, "env0", HIGHLIGHT_ALPHA);
            let highlight1 = res(&switch.highlight1, "env1", HIGHLIGHT_ALPHA);
            let normal0_boost = res(&switch.color0_boost, "env0_boost", NORMAL_ALPHA);
            let normal1_boost = res(&switch.color1_boost, "env1_boost", NORMAL_ALPHA);
            let highlight0_boost = res(&switch.highlight0_boost, "env0_boost", HIGHLIGHT_ALPHA);
            let highlight1_boost = res(&switch.highlight1_boost, "env1_boost", HIGHLIGHT_ALPHA);

            let white = |color: &[f32; 3], alpha: f32| [color[0], color[1], color[2], alpha];

            let colors = GroupColors {
                normal: [normal0, normal1, white(&palette.envw, normal1[3])],
                highlight: [highlight0, highlight1, white(&palette.envw, highlight1[3])],
                normal_boost: [normal0_boost, normal1_boost, white(&palette.envw_boost, normal1_boost[3])],
                highlight_boost: [highlight0_boost, highlight1_boost, white(&palette.envw_boost, highlight1_boost[3])],
            };

            let group_events = Box::from_iter(events.iter().filter(|(_, event_type, _, _)| *event_type == switch.event).map(|(ts, _, value, float_value)| GroupEvent {
                ts: *ts,
                value: *value,
                float_value: *float_value,
            }));

            LightGroup {
                light_id: switch.light_id,
                event_type: switch.event,
                off_intensity: switch.off_intensity,
                on_start: switch.on_start,
                colors,
                events: group_events,
                index_opt: None,
            }
        }));

        let boost_events = if palette.supports_boost {
            boost_events.into_boxed_slice()
        } else {
            Box::from([])
        };

        Self {
            groups,
            boost_events,
            boost_index_opt: None,
            effects,
            prev_ts: f32::NEG_INFINITY,
        }
    }

    // Color boost state of the last update.
    pub fn is_boost(&self) -> bool {
        self.boost_index_opt.is_some_and(|index| self.boost_events[index].1)
    }

    pub fn get_light_ids(&self) -> impl Iterator<Item = i32> + '_ {
        self.groups.iter().map(|group| group.light_id)
    }

    pub fn update(&mut self, ts: f32) {
        let rewind = ts < self.prev_ts;
        self.prev_ts = ts;

        for group in self.groups.iter_mut() {
            group.index_opt = advance(&group.events, group.index_opt, ts, rewind, |event| event.ts);
        }

        self.boost_index_opt = advance(&self.boost_events, self.boost_index_opt, ts, rewind, |event| event.0);
    }

    // State of all groups with the given light id (the brightest one wins).
    pub fn get_state(&self, light_id: i32, ts: f32) -> Rgba {
        let boost = self.boost_index_opt.is_some_and(|index| self.boost_events[index].1);

        let mut state = [0.0; 4];
        for group in self.groups.iter().filter(|group| group.light_id == light_id) {
            let group_state = self.get_group_state(group, ts, boost);
            if group_state[3] > state[3] {
                state = group_state;
            }
        }

        state
    }

    fn get_group_state(&self, group: &LightGroup, ts: f32, boost: bool) -> Rgba {
        let colors = &group.colors;
        let (normal, highlight) = if boost {
            (&colors.normal_boost, &colors.highlight_boost)
        } else {
            (&colors.normal, &colors.highlight)
        };

        if matches!(self.effects, EnvEffects::None) {
            // No effects: lights are static.

            if group.events.is_empty() && !group.on_start {
                return [0.0; 4];
            }

            return normal[if group.event_type % 2 == 0 { 0 } else { 1 }];
        }

        let Some(index) = group.index_opt else {
            return if group.on_start {
                normal[1]
            } else {
                [0.0; 4]
            };
        };

        let event = &group.events[index];
        let dt = ts - event.ts;
        let ci = get_color_index(event.value);
        let mut state = normal[ci];
        let off = [state[0], state[1], state[2], state[3] * group.off_intensity];

        state = match event.value {
            0 => {
                // Off: keep the color of the light.
                off
            },
            2 | 6 | 10 => match self.effects { // Flash
                EnvEffects::StrobeFilter => state,
                _ => lerp(&highlight[ci], &state, ease_out_cubic(dt / FLASH_DURATION)),
            },
            3 | 7 | 11 => match self.effects { // Fade
                EnvEffects::StrobeFilter => lerp(&state, &off, ease_out_cubic(dt / STROBE_FILTER_FADE_DURATION)),
                _ => lerp(&highlight[ci], &off, ease_out_expo(dt / FADE_DURATION)),
            },
            _ => state, // On, transition target reached, or unknown values.
        };

        state[3] *= event.float_value.max(0.0);

        // Transition: interpolate to the next event, if it is a transition event.

        if let Some(next_event) = group.events.get(index + 1) && matches!(next_event.value, 4 | 8 | 12) && next_event.ts > event.ts {
            let mut target = normal[get_color_index(next_event.value)];
            target[3] *= next_event.float_value.max(0.0);

            let f = ((ts - event.ts) / (next_event.ts - event.ts)).clamp(0.0, 1.0);
            state = lerp(&state, &target, f);
        }

        state
    }
}

// Index of the last item with key <= ts.
fn advance<T, F: Fn(&T) -> f32>(items: &[T], index_opt: Option<usize>, ts: f32, rewind: bool, key: F) -> Option<usize> {
    if rewind {
        let count = items.partition_point(|item| key(item) <= ts);
        return count.checked_sub(1);
    }

    let mut next = index_opt.map_or(0, |index| index + 1);
    let mut index_opt = index_opt;

    while next < items.len() && key(&items[next]) <= ts {
        index_opt = Some(next);
        next += 1;
    }

    index_opt
}

// Beat Saber v2 values: 1-4 blue (environment color 1), 5-8 red (environment color 0), 9-12 white.
fn get_color_index(value: i32) -> usize {
    match value {
        5..=8 => 0,
        9..=12 => 2,
        _ => 1,
    }
}

fn lerp(a: &Rgba, b: &Rgba, f: f32) -> Rgba {
    let f = f.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
        a[3] + (b[3] - a[3]) * f,
    ]
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * t)
    }
}
