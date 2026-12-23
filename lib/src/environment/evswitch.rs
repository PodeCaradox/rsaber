// Objects of an environment switched on and off by the classic events of the map, like Beat
// Saber:
// - GameObjectIntSwitchEventEffect: lists of objects per event value (e.g. the silhouettes of
//   Queen, event type 40). Initialize: the lists whose value is the default value are active.
//   HandleBBED: the previously active list (or all lists) are switched off, then the list of the
//   event value (the last one with that value, _valueToListMap) is switched on; with
//   _ignoreOnFail, the value -1 is ignored.
// - GameObjectSwitchEventEffect: objects switched by the color boost (e.g. day and night of
//   Billie): ToggleObjects(boostColorsAreOn) activates _activateOnBoostObjects and deactivates
//   _deactivateOnBoostObjects (and the other way round).
// - MeshRendererSwitchEventEffect: renderers switched by an event type (e.g. the rain of Billie):
//   ToggleObjects(value == 1).
// - GameObjectKeywordSwitchEffect: Initialize activates the objects of the items whose keyword
//   the map enables (IsBasicEventSpecialKeywordEnabled: the keywords of
//   basicEventTypesWithKeywords / _specialEventsKeywordFilters), the default object when none.
// Before the first event the objects keep the state of the scene. The state only depends on the
// last event before the time, so it is evaluated directly (seeking works).

use crate::environment::fx::FxRenderer;
use crate::environment::pack::{Pack, PackEventSwitch, PackSwitchSet};

// GameObjectKeywordSwitchEffect.Initialize: the activity of the items (by their keywords) and of
// the default object for the keywords enabled by the map.
pub fn keyword_switch_active(item_keywords: &[&str], map_keywords: &[String]) -> (Vec<bool>, bool) {
    let items: Vec<bool> = item_keywords.iter().map(|keyword| map_keywords.iter().any(|map_keyword| map_keyword == keyword)).collect();
    let any = items.iter().any(|active| *active);
    (items, !any)
}

// Objects of a switched set (runtime instances).
#[derive(Default)]
struct Set {
    renderers: Box<[usize]>,
    glows: Box<[usize]>,
    tubes: Box<[usize]>,
    active: bool, // State of the scene (before the first event).
}

enum Entry {
    Int {
        timeline: Box<[(f32, i32)]>,
        default: i32,
        lists: Box<[(i32, Set)]>,
    },
    Boost {
        timeline: Box<[(f32, bool)]>,
        on: Box<[Set]>,
        off: Box<[Set]>,
    },
    Renderer {
        timeline: Box<[(f32, i32)]>,
        on: Box<[Set]>,
        off: Box<[Set]>,
    },
    // Fixed for the map: (set, active).
    Static(Box<[(Set, bool)]>),
}

pub struct EventSwitches {
    entries: Box<[Entry]>,
    pub renderer_off: Box<[bool]>,
    pub glow_off: Box<[bool]>,
    pub tube_off: Box<[bool]>,
}

// Value of the last event before (or at) ts.
fn last_value<T: Copy>(timeline: &[(f32, T)], ts: f32) -> Option<T> {
    let index = timeline.partition_point(|(event_ts, _)| *event_ts <= ts);
    (index > 0).then(|| timeline[index - 1].1)
}

// Activity of the lists of a GameObjectIntSwitchEventEffect for the value of the last event.
pub fn int_switch_active(list_values: &[i32], default: i32, value_opt: Option<i32>) -> Vec<bool> {
    match value_opt {
        // Initialize: all lists with the default value.
        None => list_values.iter().map(|value| *value == default).collect(),
        Some(value) => {
            // _valueToListMap keeps the last list of a value.
            let index_opt = list_values.iter().rposition(|list_value| *list_value == value);
            (0..list_values.len()).map(|index| Some(index) == index_opt).collect()
        },
    }
}

impl EventSwitches {
    // events: (ts, event type, value) of the map, sorted by ts; boost_events: (ts, on);
    // keywords: the special event keywords of the map.
    pub fn new(pack: &Pack, renderers: &[FxRenderer], renderer_count: usize, glow_count: usize, events: &[(f32, i32, i32)], boost_events: &[(f32, bool)], keywords: &[String]) -> Option<Self> {
        if pack.event_switches.is_empty() {
            return None;
        }

        let make_set = |set: &PackSwitchSet| {
            let mut lits = Vec::new();
            let mut glows = Vec::new();
            for pack_renderer in set.renderers.iter() {
                match renderers.get(*pack_renderer as usize) {
                    Some(FxRenderer::Lit(index)) | Some(FxRenderer::Other(index)) => lits.push(*index),
                    Some(FxRenderer::Glow(index)) => glows.push(*index),
                    None => (),
                }
            }

            Set {
                renderers: lits.into_boxed_slice(),
                glows: glows.into_boxed_slice(),
                tubes: Box::from_iter(set.tubes.iter().map(|tube| *tube as usize).filter(|tube| *tube < pack.tubes.len())),
                active: set.active,
            }
        };

        let timeline_of = |event_type: i32, ignore: Option<i32>| -> Box<[(f32, i32)]> {
            Box::from_iter(events.iter().filter(|(_, t, value)| *t == event_type && Some(*value) != ignore).map(|(ts, _, value)| (*ts, *value)))
        };

        let entries = Box::from_iter(pack.event_switches.iter().filter_map(|switch| match switch {
            PackEventSwitch::Int { event, default, ignore_on_fail, lists } => Some(Entry::Int {
                timeline: timeline_of(*event, ignore_on_fail.then_some(-1)),
                default: *default,
                lists: Box::from_iter(lists.iter().map(|list| (list.value, make_set(&list.set)))),
            }),
            PackEventSwitch::Boost { on, off } => Some(Entry::Boost {
                timeline: Box::from(boost_events),
                on: Box::from_iter(on.iter().map(make_set)),
                off: Box::from_iter(off.iter().map(make_set)),
            }),
            PackEventSwitch::Renderer { event, on, off } => Some(Entry::Renderer {
                timeline: timeline_of(*event, None),
                on: Box::from_iter(on.iter().map(make_set)),
                off: Box::from_iter(off.iter().map(make_set)),
            }),
            PackEventSwitch::Keyword { default, items } => {
                let item_keywords: Vec<&str> = items.iter().map(|item| item.keyword.as_str()).collect();
                let (items_active, default_active) = keyword_switch_active(&item_keywords, keywords);
                let mut sets = Vec::new();
                for (item, active) in items.iter().zip(items_active) {
                    sets.extend(item.sets.iter().map(|set| (make_set(set), active)));
                }
                sets.extend(default.iter().map(|set| (make_set(set), default_active)));
                Some(Entry::Static(sets.into_boxed_slice()))
            },
            PackEventSwitch::Unknown => None,
        }));

        Some(Self {
            entries,
            renderer_off: vec![false; renderer_count].into_boxed_slice(),
            glow_off: vec![false; glow_count].into_boxed_slice(),
            tube_off: vec![false; pack.tubes.len()].into_boxed_slice(),
        })
    }

    // fail_ts_opt: the events after the fail are dropped, the events 0..15 get the value 0.
    pub fn update(&mut self, ts: f32, fail_ts_opt: Option<f32>) {
        self.renderer_off.fill(false);
        self.glow_off.fill(false);
        self.tube_off.fill(false);

        let ts_events = fail_ts_opt.map_or(ts, |fail_ts| fail_ts.min(ts));
        let failed = fail_ts_opt.is_some_and(|fail_ts| ts >= fail_ts);

        let mut apply = |set: &Set, active: bool| {
            if !active {
                for index in set.renderers.iter() {
                    self.renderer_off[*index] = true;
                }
                for index in set.glows.iter() {
                    self.glow_off[*index] = true;
                }
                for index in set.tubes.iter() {
                    self.tube_off[*index] = true;
                }
            }
        };

        for entry in self.entries.iter() {
            match entry {
                Entry::Int { timeline, default, lists } => {
                    let values: Vec<i32> = lists.iter().map(|(value, _)| *value).collect();
                    let active = int_switch_active(&values, *default, last_value(timeline, ts_events));
                    for ((_, set), active) in lists.iter().zip(active) {
                        apply(set, active);
                    }
                },
                Entry::Boost { timeline, on, off } => {
                    let boost_opt = last_value(timeline, ts_events);
                    for set in on.iter() {
                        apply(set, boost_opt.unwrap_or(set.active));
                    }
                    for set in off.iter() {
                        apply(set, boost_opt.map_or(set.active, |boost| !boost));
                    }
                },
                Entry::Renderer { timeline, on, off } => {
                    // FailStopSong: the basic events of the lights (0..15) with the value 0.
                    let value_opt = if failed { Some(0) } else { last_value(timeline, ts_events) };
                    let flag_opt = value_opt.map(|value| value == 1);
                    for set in on.iter() {
                        apply(set, flag_opt.unwrap_or(set.active));
                    }
                    for set in off.iter() {
                        apply(set, flag_opt.map_or(set.active, |flag| !flag));
                    }
                },
                Entry::Static(sets) => {
                    for (set, active) in sets.iter() {
                        apply(set, *active);
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_switch() {
        // Initialize: the lists of the default value.
        assert_eq!(int_switch_active(&[0, 1, 2], 0, None), vec![true, false, false]);
        assert_eq!(int_switch_active(&[0, 0, 1], 0, None), vec![true, true, false]);
        // An event: only the (last) list of its value.
        assert_eq!(int_switch_active(&[0, 1, 2], 0, Some(2)), vec![false, false, true]);
        assert_eq!(int_switch_active(&[1, 1, 2], 0, Some(1)), vec![false, true, false]);
        // Unknown value: all lists off.
        assert_eq!(int_switch_active(&[0, 1, 2], 0, Some(7)), vec![false, false, false]);
    }

    #[test]
    fn keyword_switch() {
        // No keyword enabled: only the default object.
        assert_eq!(keyword_switch_active(&["Abra-abracadabra"], &[]), (vec![false], true));
        // The keyword of an item: the item, not the default.
        let keywords = vec!["Other".to_string(), "Abra-abracadabra".to_string()];
        assert_eq!(keyword_switch_active(&["Abra-abracadabra", "X"], &keywords), (vec![true, false], false));
    }

    #[test]
    fn last_event() {
        let timeline = [(1.0, 3), (2.0, 4)];
        assert_eq!(last_value(&timeline, 0.5), None);
        assert_eq!(last_value(&timeline, 1.0), Some(3));
        assert_eq!(last_value(&timeline, 5.0), Some(4));
    }
}
