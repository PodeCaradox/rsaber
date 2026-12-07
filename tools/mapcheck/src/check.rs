// Loads maps like the game (net::localsong) and compares the parsed content with the raw JSON,
// so lost content (dropped notes, unparsed event boxes, unknown keys) shows up.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
#[cfg(feature = "zip")]
use zip::ZipArchive;

use crate::asset::{AssetManagerRc, MemAssetManager};
use crate::lightbox::BoxType;
use crate::songinfo::SongInfo;

const INFO_FILENAME: &str = "info.dat";

// Keys of difficulty/lightshow files that rsaber reads.
const USED_KEYS: &[&str] = &[
    // v2
    "_version", "_notes", "_obstacles", "_events", "_sliders", "_customData",
    // v3
    "version", "colorNotes", "bombNotes", "obstacles", "burstSliders", "sliders", "basicBeatmapEvents",
    "colorBoostBeatmapEvents", "bpmEvents", "lightColorEventBoxGroups", "lightRotationEventBoxGroups",
    "lightTranslationEventBoxGroups", "vfxEventBoxGroups", "_fxEventsCollection", "customData",
    // v4 difficulty
    "colorNotesData", "bombNotesData", "obstaclesData", "chains", "chainsData", "arcs", "arcsData",
    "njsEvents", "njsEventData",
    // v4 lightshow
    "basicEvents", "basicEventsData", "colorBoostEvents", "colorBoostEventsData", "eventBoxGroups",
    "indexFilters", "lightColorEventBoxes", "lightColorEvents", "lightRotationEventBoxes",
    "lightRotationEvents", "lightTranslationEventBoxes", "lightTranslationEvents", "fxEventBoxes",
    "floatFxEvents",
];

// Keys that are intentionally not used (game modes, editor data).
const IGNORED_KEYS: &[(&str, &str)] = &[
    ("rotationEvents", "90/360 degree mode"),
    ("spawnRotations", "90/360 degree mode"),
    ("spawnRotationsData", "90/360 degree mode"),
    ("waypoints", "editor/compatibility data"),
    ("_waypoints", "editor/compatibility data"),
    ("basicEventTypesWithKeywords", "keywords of special events 40-43 (events are loaded, environment effects for them are not imported)"),
    ("_specialEventsKeywordFilters", "keywords of special events 40-43 (events are loaded, environment effects for them are not imported)"),
    ("_BPMChanges", "editor data (Beat Saber uses BPM events)"),
    ("_bookmarks", "editor data"),
    ("Stats", "editor data"),
    ("useNormalEventsAsCompatibleEvents", "compatibility flag"),
    ("_fxEventsCollection", ""),
];

#[derive(Default)]
pub struct Report {
    pub maps: usize,
    pub failed: Vec<(String, String)>, // (map, error)
    pub lost: Vec<(String, String)>, // (map, what)
    pub unknown_keys: BTreeMap<String, usize>, // Non-empty keys rsaber doesn't read -> number of files.
    pub versions: BTreeMap<String, usize>,
    pub details: String,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "maps: {}, failed: {}, lost content: {}", self.maps, self.failed.len(), self.lost.len());
        let _ = writeln!(s, "difficulty versions: {:?}", self.versions);
        for (map, error) in &self.failed {
            let _ = writeln!(s, "FAIL {}: {}", map, error);
        }
        for (map, what) in &self.lost {
            let _ = writeln!(s, "LOST {}: {}", map, what);
        }
        for (key, count) in &self.unknown_keys {
            let reason = IGNORED_KEYS.iter().find(|(k, _)| k == key).map_or("NOT USED", |(_, r)| *r);
            let _ = writeln!(s, "key {} in {} files: {}", key, count, reason);
        }
        s
    }
}

// Collects maps: a path is a map if it's a zip or a folder with Info.dat, otherwise its entries
// are searched (recursively).
pub fn collect_maps(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let has_info = fs::read_dir(path).map(|entries| entries.flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(INFO_FILENAME))).unwrap_or(false);

        if has_info {
            out.push(path.to_path_buf());
            return;
        }

        let mut entries: Vec<PathBuf> = fs::read_dir(path).map(|entries| entries.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        entries.sort();

        for entry in entries {
            collect_maps(&entry, out);
        }
    } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        out.push(path.to_path_buf());
    }
}

// Like net::localsong::MapSource::read_all().
pub fn read_map(path: &Path) -> Result<HashMap<String, Arc<[u8]>>, String> {
    let mut content = HashMap::new();

    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|e| e.to_string())?.flatten() {
            let entry_path = entry.path();
            if entry_path.is_file() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let buf = fs::read(&entry_path).map_err(|e| e.to_string())?;
                content.insert(format!("/{}", name), Arc::from(buf));
            }
        }
    } else {
        read_zip(path, &mut content)?;
    }

    Ok(content)
}

#[cfg(not(feature = "zip"))]
fn read_zip(_path: &Path, _content: &mut HashMap<String, Arc<[u8]>>) -> Result<(), String> {
    Err("built without zip support".to_string())
}

#[cfg(feature = "zip")]
fn read_zip(path: &Path, content: &mut HashMap<String, Arc<[u8]>>) -> Result<(), String> {
    {
        let mut zip = ZipArchive::new(File::open(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let names: Vec<String> = zip.file_names().map(|n| n.map(|n| n.to_string())).collect::<Result<_, _>>().map_err(|e| e.to_string())?;

        let prefix = names.iter()
            .filter_map(|name| {
                let split = name.len().checked_sub(INFO_FILENAME.len())?;
                let (prefix, filename) = (name.get(..split)?, name.get(split..)?);
                (filename.eq_ignore_ascii_case(INFO_FILENAME) && (prefix.is_empty() || prefix.ends_with('/'))).then_some(prefix.to_string())
            })
            .min_by_key(|prefix| prefix.len())
            .unwrap_or_default();

        for name in names {
            if let Some(filename) = name.strip_prefix(prefix.as_str()) && !filename.is_empty() && !filename.ends_with('/') {
                let mut file = zip.by_name(&name).map_err(|e| e.to_string())?;
                let mut buf = Vec::new();
                file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                content.insert(format!("/{}", filename.to_lowercase()), Arc::from(buf));
            }
        }
    }

    Ok(())
}

fn len(value: &Value, key: &str) -> usize {
    value.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

fn parse(content: &HashMap<String, Arc<[u8]>>, filename: &str) -> Option<Value> {
    let buf = content.get(&format!("/{}", filename.to_lowercase()))?;
    let text = str::from_utf8(buf).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn count_boxes(groups: &[crate::lightbox::EventBoxGroup], box_type: BoxType) -> (usize, usize) {
    let groups_of_type = groups.iter().filter(|g| g.box_type == box_type);
    let events = groups.iter().filter(|g| g.box_type == box_type).flat_map(|g| &g.boxes).map(|b| b.events.len()).sum();
    (groups_of_type.count(), events)
}

pub fn check_map(path: &Path, report: &mut Report) {
    report.maps += 1;
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().to_string());

    let content = match read_map(path) {
        Ok(content) => content,
        Err(e) => {
            report.failed.push((name, format!("read: {}", e)));
            return;
        },
    };

    let asset_mgr: AssetManagerRc = Arc::new(MemAssetManager::new(content.clone()));

    let song_info = match SongInfo::load(Arc::clone(&asset_mgr)) {
        Ok(song_info) => song_info,
        Err(e) => {
            report.failed.push((name, format!("Info.dat: {:?}", e)));
            return;
        },
    };

    if let Err(e) = song_info.get_bpm_info() {
        report.failed.push((name.clone(), format!("bpm info/audio: {:?}", e)));
    }

    // Raw difficulty filenames of Info.dat (v2: _beatmapFilename, v4: beatmapDataFilename + lightshowDataFilename).
    let raw_info = parse(&content, INFO_FILENAME).unwrap_or(Value::Null);
    let mut raw_files: Vec<(String, Option<String>)> = Vec::new();
    for set in raw_info.get("_difficultyBeatmapSets").and_then(Value::as_array).into_iter().flatten() {
        for diff in set.get("_difficultyBeatmaps").and_then(Value::as_array).into_iter().flatten() {
            if let Some(f) = diff.get("_beatmapFilename").and_then(Value::as_str) {
                raw_files.push((f.to_string(), None));
            }
        }
    }
    for diff in raw_info.get("difficultyBeatmaps").and_then(Value::as_array).into_iter().flatten() {
        if let Some(f) = diff.get("beatmapDataFilename").and_then(Value::as_str) {
            raw_files.push((f.to_string(), diff.get("lightshowDataFilename").and_then(Value::as_str).map(String::from)));
        }
    }

    let beatmap_infos = song_info.get_beatmap_infos();
    if beatmap_infos.is_empty() {
        report.failed.push((name.clone(), "no playable difficulty".to_string()));
    }

    let _ = writeln!(report.details, "{}", name);

    for beatmap_info in beatmap_infos {
        let label = format!("{}/{:?}", beatmap_info.get_characteristic(), i32::from(beatmap_info.get_difficulty()));

        let beatmap = match beatmap_info.load() {
            Ok(beatmap) => beatmap,
            Err(e) => {
                report.failed.push((name.clone(), format!("{}: {:?}", label, e)));
                continue;
            },
        };

        let notes = beatmap.get_notes().len();
        let bombs = beatmap.get_bombs().len();
        let obstacles = beatmap.get_obstacles().len();
        let chains = beatmap.get_chains().len();
        let sliders = beatmap.get_sliders().len();
        let groups = beatmap.get_event_box_groups();

        let _ = writeln!(report.details, "  {} env={} notes={} bombs={} obstacles={} chains={} arcs={} events={} boost={} boxes(c/r/t/fx)={:?}/{:?}/{:?}/{:?} bpm={} njs={}",
            label, beatmap_info.get_environment_name(), notes, bombs, obstacles, chains, sliders,
            beatmap.get_events().len(), beatmap.get_boost_events().len(),
            count_boxes(groups, BoxType::Color), count_boxes(groups, BoxType::Rotation),
            count_boxes(groups, BoxType::Translation), count_boxes(groups, BoxType::FloatFx),
            beatmap.get_bpm_events().len(), beatmap.get_njs_events().len());

        if notes + bombs + obstacles == 0 && beatmap_info.get_characteristic() != "Lightshow" {
            report.lost.push((name.clone(), format!("{}: empty beatmap", label)));
        }
    }

    // Raw comparison per difficulty file.

    raw_files.sort();
    raw_files.dedup();

    for (filename, lightshow_opt) in raw_files {
        let Some(value) = parse(&content, &filename) else {
            continue; // Missing/broken files are reported by the loader above.
        };

        let version = value.get("version").or_else(|| value.get("_version")).and_then(Value::as_str).unwrap_or("none").to_string();
        let major = version.chars().next().unwrap_or('2');
        *report.versions.entry(version.clone()).or_default() += 1;

        let mut files = vec![value.clone()];
        if let Some(lightshow) = &lightshow_opt && lightshow != &filename && let Some(lightshow_value) = parse(&content, lightshow) {
            files.push(lightshow_value);
        }

        for file in &files {
            if let Value::Object(map) = file {
                for (key, v) in map {
                    let non_empty = match v {
                        Value::Array(a) => !a.is_empty(),
                        Value::Object(o) => !o.is_empty() && key != "customData" && key != "_customData",
                        Value::Null => false,
                        _ => false,
                    };
                    if non_empty && (!USED_KEYS.contains(&key.as_str()) || IGNORED_KEYS.iter().any(|(k, r)| k == key && !r.is_empty())) {
                        *report.unknown_keys.entry(key.clone()).or_default() += 1;
                    }
                }
            }
        }

        // Expected counts (Beat Saber drops objects only with invalid lines/types).
        let (raw_notes, raw_bombs) = match major {
            '4' | '3' => (len(&value, "colorNotes"), len(&value, "bombNotes")),
            _ => {
                let notes = value.get("_notes").and_then(Value::as_array).cloned().unwrap_or_default();
                let bombs = notes.iter().filter(|n| n.get("_type").and_then(Value::as_i64) == Some(3)).count();
                (notes.len() - bombs, bombs)
            },
        };

        let raw_groups = match major {
            '3' => len(&value, "lightColorEventBoxGroups") + len(&value, "lightRotationEventBoxGroups") + len(&value, "lightTranslationEventBoxGroups") + len(&value, "vfxEventBoxGroups"),
            '4' => files.iter().skip(1).map(|f| len(f, "eventBoxGroups")).sum(),
            _ => 0,
        };

        // Find the loaded beatmap of this file.
        for beatmap_info in beatmap_infos {
            if !beatmap_info_matches(beatmap_info, &filename) {
                continue;
            }
            let Ok(beatmap) = beatmap_info.load() else {
                continue;
            };

            let notes = beatmap.get_notes().len();
            let bombs = beatmap.get_bombs().len();
            let groups = beatmap.get_event_box_groups().len();

            if notes < raw_notes {
                report.lost.push((name.clone(), format!("{} (v{}): {} of {} notes dropped", filename, version, raw_notes - notes, raw_notes)));
            }
            if bombs < raw_bombs {
                report.lost.push((name.clone(), format!("{} (v{}): {} of {} bombs dropped", filename, version, raw_bombs - bombs, raw_bombs)));
            }
            if groups < raw_groups {
                report.lost.push((name.clone(), format!("{} (v{}): {} of {} event box groups dropped", filename, version, raw_groups - groups, raw_groups)));
            }
            break;
        }
    }
}

fn beatmap_info_matches(beatmap_info: &crate::songinfo::BeatmapInfo, filename: &str) -> bool {
    beatmap_info.get_filename().eq_ignore_ascii_case(filename)
}

pub fn check_paths(paths: &[PathBuf]) -> Report {
    let mut maps = Vec::new();
    for path in paths {
        collect_maps(path, &mut maps);
    }

    let mut report = Report::default();
    for map in maps {
        check_map(&map, &mut report);
    }
    report
}
