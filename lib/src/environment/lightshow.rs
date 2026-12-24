// Light show: evaluates the basic light events of a map like Beat Saber's
// LightSwitchEventEffect (on, flash, fade, transition, color boost). filter_events() prepares the
// events for the environment effects setting (BeatmapDataStrobeFilterTransform,
// DefaultEnvironmentEventsFactory).

use crate::environment::pack::{PackColorRef, PackColors, PackLightSwitch};
use crate::render::model::Color;
use crate::settings::EnvEffects;
use crate::songinfo::EnvColors;

const FLASH_DURATION: f32 = 0.6; // [s]
const FADE_DURATION: f32 = 1.5; // [s]
const STROBE_TIME: f32 = 0.1; // [s] Events closer to each other are a strobe (strobe filter).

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

    // Color assets of the environments: "env0" is the asset EnvironmentColor0. EnvironmentColorManager
    // of Beat Saber's game scenes sets the color 0 of the color scheme to the asset EnvironmentColor1
    // and the color 1 to EnvironmentColor0 (also the boost colors, without boost colors to the normal
    // ones), so the event values 1..4 (asset 0) are the right color.
    fn get(&self, name: &str) -> Option<[f32; 3]> {
        match name {
            "env0" => Some(self.get_type_color(1, false)),
            "env1" => Some(self.get_type_color(0, false)),
            "envw" => Some(self.get_type_color(2, false)),
            "env0_boost" => Some(self.get_type_color(1, true)),
            "env1_boost" => Some(self.get_type_color(0, true)),
            "envw_boost" => Some(self.get_type_color(2, true)),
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
    // [without, with boost][color type], color type: 0 = asset 0, 1 = asset 1, 2 = white.
    normal: [[Rgba; 3]; 2],
    highlight: [[Rgba; 3]; 2],
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum TweenEase {
    Linear,
    OutCubic,
    OutExpo,
}

// Color tween started by an event (LightSwitchEventEffect._colorTween and the alternative colors for
// the other boost state).
#[derive(Clone, Copy)]
struct Tween {
    ts: f32,
    colors: [(Rgba, Rgba); 2], // [without, with boost] (from, to)
    duration: f32, // [s] 0: the color doesn't change.
    ease: TweenEase,
}

impl Tween {
    fn fixed(ts: f32, colors: [Rgba; 2]) -> Self {
        Self {
            ts,
            colors: colors.map(|color| (color, color)),
            duration: 0.0,
            ease: TweenEase::Linear,
        }
    }

    fn get(&self, ts: f32, boost: bool) -> Rgba {
        let (from, to) = self.colors[boost as usize];

        if ts - self.ts >= self.duration {
            return to;
        }

        let t = ((ts - self.ts) / self.duration).max(0.0);

        let t = match self.ease {
            TweenEase::Linear => t,
            TweenEase::OutCubic => ease_out_cubic(t),
            TweenEase::OutExpo => ease_out_expo(t),
        };

        lerp(&from, &to, t)
    }
}

struct LightGroup {
    light_id: i32,
    start: Tween, // Before the first event (LightSwitchEventEffect.GetDefaultColors)
    tweens: Box<[Tween]>,
    index_opt: Option<usize>, // Current tween: last one with ts <= current ts.
}

// Event of the map: (ts, event type, value, float value).
type BasicEvent = (f32, i32, i32, f32);

// LightSwitchEventEffect.HandleColorChangeBeatmapEvent for all events of a light.
fn create_tweens(events: &[BasicEvent], colors: &GroupColors, start: &Tween, off_intensity: f32) -> Box<[Tween]> {
    let normal = |value: i32, float_value: f32| [0, 1].map(|boost: usize| scale_alpha(colors.normal[boost][get_color_type(value)], float_value));
    let highlight = |value: i32, float_value: f32| [0, 1].map(|boost: usize| scale_alpha(colors.highlight[boost][get_color_type(value)], float_value));
    let pairs = |from: [Rgba; 2], to: [Rgba; 2]| [(from[0], to[0]), (from[1], to[1])];

    let mut tweens: Vec<Tween> = Vec::new();

    for (index, (ts, _, value, float_value)) in events.iter().enumerate() {
        let (ts, value, float_value) = (*ts, *value, *float_value);
        let last = tweens.last().unwrap_or(start);

        let mut tween = match value {
            // Off: the last color.
            0 => Tween::fixed(ts, last.colors.map(|(_, to)| with_alpha(to, off_intensity * float_value))),
            1 | 5 | 9 | 4 | 8 | 12 => Tween::fixed(ts, normal(value, float_value)),
            2 | 6 | 10 => Tween { // Flash
                ts,
                colors: pairs(highlight(value, float_value), normal(value, float_value)),
                duration: FLASH_DURATION,
                ease: TweenEase::OutCubic,
            },
            3 | 7 | 11 | -1 => Tween { // Flash and fade to black
                ts,
                colors: pairs(highlight(value, float_value), normal(value, 1.0).map(|color| with_alpha(color, off_intensity * float_value))),
                duration: FADE_DURATION,
                ease: TweenEase::OutExpo,
            },
            _ => continue,
        };

        // CheckNextEventForFade: transition to the next event (not after a flash).

        if tween.duration <= 0.0 && let Some((next_ts, _, next_value, next_float_value)) = events.get(index + 1) && matches!(next_value, 4 | 8 | 12) {
            let to = normal(*next_value, *next_float_value);

            let from = match value {
                0 => to.map(|color| with_alpha(color, 0.0)),
                _ => normal(value, float_value),
            };

            tween.colors = pairs(from, to);
            tween.duration = next_ts - ts;
        }

        tweens.push(tween);
    }

    tweens.into_boxed_slice()
}

pub struct LightShow {
    groups: Box<[LightGroup]>,
    boost_events: Box<[(f32, bool)]>,
    boost_index_opt: Option<usize>,
    prev_ts: f32,
}

impl LightShow {
    // events: (ts, event type, value, float value), sorted by ts, see filter_events().
    pub fn new(switches: &[PackLightSwitch], palette: &EnvPalette, events: &[BasicEvent], boost_events: Vec<(f32, bool)>) -> Self {
        let groups = Box::from_iter(switches.iter().map(|switch| {
            let res = |color_ref_opt: &Option<PackColorRef>, def_name: &str, def_alpha: f32| palette.resolve(color_ref_opt, def_name, def_alpha);
            // White: ColorManager.ColorForType.
            let white = [false, true].map(|boost| {
                let color = palette.get_type_color(2, boost);
                [color[0], color[1], color[2], 1.0]
            });

            let colors = GroupColors {
                normal: [
                    [res(&switch.color0, "env0", NORMAL_ALPHA), res(&switch.color1, "env1", NORMAL_ALPHA), white[0]],
                    [res(&switch.color0_boost, "env0_boost", NORMAL_ALPHA), res(&switch.color1_boost, "env1_boost", NORMAL_ALPHA), white[1]],
                ],
                highlight: [
                    [res(&switch.highlight0, "env0", HIGHLIGHT_ALPHA), res(&switch.highlight1, "env1", HIGHLIGHT_ALPHA), white[0]],
                    [res(&switch.highlight0_boost, "env0_boost", HIGHLIGHT_ALPHA), res(&switch.highlight1_boost, "env1_boost", HIGHLIGHT_ALPHA), white[1]],
                ],
            };

            let start = Tween::fixed(f32::NEG_INFINITY, [0, 1].map(|boost: usize| {
                let color = colors.normal[boost][0];
                if switch.on_start { color } else { with_alpha(color, switch.off_intensity) }
            }));

            let group_events = Vec::from_iter(events.iter().filter(|(_, event_type, _, _)| *event_type == switch.event).copied());

            LightGroup {
                light_id: switch.light_id,
                tweens: create_tweens(&group_events, &colors, &start, switch.off_intensity),
                start,
                index_opt: None,
            }
        }));

        Self {
            groups,
            boost_events: boost_events.into_boxed_slice(),
            boost_index_opt: None,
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
            group.index_opt = advance(&group.tweens, group.index_opt, ts, rewind, |tween| tween.ts);
        }

        self.boost_index_opt = advance(&self.boost_events, self.boost_index_opt, ts, rewind, |event| event.0);
    }

    // State of all groups with the given light id (the brightest one wins).
    pub fn get_state(&self, light_id: i32, ts: f32) -> Rgba {
        let boost = self.is_boost();

        let mut state = [0.0; 4];
        for group in self.groups.iter().filter(|group| group.light_id == light_id) {
            let tween = group.index_opt.map_or(&group.start, |index| &group.tweens[index]);
            let group_state = tween.get(ts, boost);

            if group_state[3] > state[3] {
                state = group_state;
            }
        }

        state
    }
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    [color[0], color[1], color[2], alpha]
}

fn scale_alpha(color: Rgba, factor: f32) -> Rgba {
    [color[0], color[1], color[2], color[3] * factor]
}

// Beat Saber: BeatmapDataStrobeFilterTransform.StrobeStreakData.
#[derive(Clone, Copy, Default)]
struct StrobeStreak {
    original_opt: Option<BasicEvent>, // Set: active
    start_ts: f32,
    last_ts: f32,
    start_color: usize,
    last_color: usize,
    last_on: bool,
    found_color: bool,
}

impl StrobeStreak {
    fn is_on(value: i32) -> bool {
        value > 0 && !matches!(value, 3 | 7 | 11)
    }

    fn start(&mut self, event: BasicEvent) {
        let (ts, _, value, _) = event;

        self.original_opt = Some(event);
        self.last_on = Self::is_on(value);
        self.last_ts = ts;
        self.start_ts = ts;
        self.found_color = value != 0;

        if value != 0 {
            self.last_color = get_color_type(value);
            self.start_color = self.last_color;
        }
    }

    fn add(&mut self, (ts, _, value, _): BasicEvent) {
        self.last_ts = ts;
        self.last_color = get_color_type(value);
        self.last_on = Self::is_on(value);

        if !self.found_color && value != 0 {
            self.start_color = self.last_color;
            self.found_color = true;
        }
    }
}

// Basic events and boost events for the environment effects setting (sorted by ts).
// - Strobe filter: fast series of events of a light are replaced by their start (light on) and their
//   end (light on or fade to black).
// - No effects: no events of the map, the lights of the events 0 and 4 are on.
pub fn filter_events(events: &[BasicEvent], boost_events: Vec<(f32, bool)>, effects: EnvEffects) -> (Vec<BasicEvent>, Vec<(f32, bool)>) {
    match effects {
        EnvEffects::All => (events.to_vec(), boost_events),
        EnvEffects::None => (vec![(0.0, 0, 1, 1.0), (0.0, 4, 1, 1.0)], Vec::new()),
        EnvEffects::StrobeFilter => {
            const ON: [i32; 3] = [1, 5, 9];
            const FADE: [i32; 3] = [3, 7, 11];

            let mut streaks = [StrobeStreak::default(); 5];
            let mut result: Vec<BasicEvent> = Vec::with_capacity(events.len());

            for &event in events {
                let (ts, event_type, value, float_value) = event;

                // IsCoreLightIntensityChangeEvent, HasLightFadeEventDataValue
                if !(0..=4).contains(&event_type) || matches!(value, 4 | 8 | 12) {
                    result.push(event);
                    continue;
                }

                let streak = &mut streaks[event_type as usize];

                if let Some(original) = streak.original_opt {
                    if ts - streak.last_ts < STROBE_TIME {
                        streak.add(event);
                        continue;
                    }

                    if streak.start_ts != streak.last_ts {
                        let end = if streak.last_on { ON[streak.last_color] } else { FADE[streak.last_color] };
                        result.push((streak.start_ts, event_type, ON[streak.start_color], float_value));
                        result.push((streak.last_ts, event_type, end, float_value));
                    } else {
                        result.push(original);
                    }
                }

                streak.start(event);
            }

            result.extend(streaks.iter().filter_map(|streak| streak.original_opt));
            result.sort_by(|a, b| a.0.total_cmp(&b.0));
            (result, boost_events)
        },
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

// BeatmapEventDataLightsExtensions.GetLightColorTypeFromEventDataValue: 5..8 asset 1, 9..12 white,
// otherwise asset 0.
fn get_color_type(value: i32) -> usize {
    match value {
        5..=8 => 1,
        9..=12 => 2,
        _ => 0,
    }
}

fn lerp(a: &Rgba, b: &Rgba, f: f32) -> Rgba {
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

#[cfg(test)]
mod tests {
    use super::*;

    const N0: Rgba = [1.0, 0.0, 0.0, 0.75];
    const N1: Rgba = [0.0, 0.0, 1.0, 0.75];
    const W: Rgba = [1.0; 4];

    fn tweens(events: &[(f32, i32, f32)], off: f32) -> Box<[Tween]> {
        let bright = |color: Rgba| with_alpha(color, 1.0);
        let boost = |color: Rgba| [0.0, 1.0, color[2], color[3]];
        let colors = GroupColors {
            normal: [[N0, N1, W], [boost(N0), boost(N1), W]],
            highlight: [[bright(N0), bright(N1), W], [bright(boost(N0)), bright(boost(N1)), W]],
        };
        let events = Vec::from_iter(events.iter().map(|(ts, value, float_value)| (*ts, 0, *value, *float_value)));
        create_tweens(&events, &colors, &Tween::fixed(f32::NEG_INFINITY, [with_alpha(N0, off); 2]), off)
    }

    // LightSwitchEventEffect: values 1..4 use the asset 0, 5..8 the asset 1.
    #[test]
    fn light_switch_on_flash_fade() {
        let t = tweens(&[(0.0, 1, 1.0), (1.0, 6, 0.5), (2.0, 3, 1.0), (4.0, 0, 1.0), (5.0, -1, 1.0)], 0.2);

        assert_eq!(t[0].get(0.5, false), N0);
        assert_eq!(t[0].get(0.5, true), [0.0, 1.0, 0.0, 0.75]);

        // Flash: highlight -> normal color in 0.6 s, scaled by the float value.
        assert_eq!(t[1].get(1.0, false), [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(t[1].get(1.6, false), [0.0, 0.0, 1.0, 0.375]);

        // Fade to the off intensity (not multiplied by the alpha of the color) in 1.5 s.
        assert_eq!(t[2].get(2.0, false), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(t[2].get(3.5, false), [1.0, 0.0, 0.0, 0.2]);

        // Off keeps the last color.
        assert_eq!(t[3].get(4.0, false), [1.0, 0.0, 0.0, 0.2]);
        assert_eq!((t[4].duration, t[4].ease), (FADE_DURATION, TweenEase::OutExpo));
    }

    // LightSwitchEventEffect.CheckNextEventForFade.
    #[test]
    fn light_switch_transition() {
        let t = tweens(&[(0.0, 1, 1.0), (2.0, 8, 1.0), (3.0, 0, 1.0), (4.0, 4, 0.5), (5.0, 2, 1.0), (6.0, 4, 1.0)], 0.0);

        assert_eq!(t[0].get(1.0, false), [0.5, 0.0, 0.5, 0.75]);
        assert_eq!(t[1].get(2.5, false), N1);
        // From off: the color of the next event fades in.
        assert_eq!(t[2].get(3.5, false), [1.0, 0.0, 0.0, 0.1875]);
        // A flash isn't changed by the following transition event.
        assert_eq!(t[4].duration, FLASH_DURATION);
        assert_eq!(t[4].get(5.9, false), N0);
    }

    // BeatmapDataStrobeFilterTransform.CreateTransformedData.
    #[test]
    fn strobe_filter() {
        let events = [(0.0, 1, 1, 1.0), (0.05, 1, 0, 1.0), (0.1, 1, 6, 1.0), (0.15, 1, 0, 1.0), (1.0, 1, 5, 0.8), (1.0, 8, 3, 1.0), (2.0, 1, 3, 1.0)];
        let (result, _) = filter_events(&events, Vec::new(), EnvEffects::StrobeFilter);

        // The last event of the strobe is off: fade to black with the color type of the value 0.
        assert_eq!(result, vec![(0.0, 1, 1, 0.8), (0.15, 1, 3, 0.8), (1.0, 8, 3, 1.0), (1.0, 1, 5, 0.8), (2.0, 1, 3, 1.0)]);

        let (all, _) = filter_events(&events, Vec::new(), EnvEffects::All);
        assert_eq!(all, events.to_vec());
    }

    // DefaultEnvironmentEventsFactory.InsertDefaultEvents.
    #[test]
    fn no_effects() {
        let (events, boosts) = filter_events(&[(1.0, 2, 6, 1.0)], vec![(1.0, true)], EnvEffects::None);
        assert_eq!(events, vec![(0.0, 0, 1, 1.0), (0.0, 4, 1, 1.0)]);
        assert!(boosts.is_empty());
    }
}
