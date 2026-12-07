use std::path::{Path, PathBuf};
use std::sync::Arc;

use mapcheck::asset::{AssetManagerRc, MemAssetManager};
use mapcheck::check::{check_paths, read_map};
use mapcheck::lightbox::BoxType;
use mapcheck::songinfo::SongInfo;

fn manifest_path(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn load_fixture(name: &str) -> SongInfo {
    let content = read_map(&manifest_path(&format!("tests/fixtures/{}", name))).expect("read");
    let asset_mgr: AssetManagerRc = Arc::new(MemAssetManager::new(content));
    SongInfo::load(asset_mgr).expect("Info.dat")
}

// All maps of lib/testmap load completely.
#[test]
fn testmaps() {
    let report = check_paths(&[manifest_path("../../lib/testmap")]);
    println!("{}\n{}", report.details, report.summary());
    assert!(report.maps >= 7);
    assert!(report.failed.is_empty(), "{}", report.summary());
    assert!(report.lost.is_empty(), "{}", report.summary());
}

#[test]
fn fixtures() {
    let report = check_paths(&[manifest_path("tests/fixtures")]);
    println!("{}\n{}", report.details, report.summary());
    assert!(report.failed.is_empty(), "{}", report.summary());
    assert!(report.lost.is_empty(), "{}", report.summary());
}

#[test]
fn v3_event_boxes() {
    let song_info = load_fixture("v3boxes");
    let beatmap = song_info.get_beatmap_infos()[0].load().expect("beatmap");

    // Objects with malformed modded custom data are kept.
    assert_eq!(beatmap.get_notes().len(), 3);
    assert_eq!(beatmap.get_bombs().len(), 1);
    assert_eq!(beatmap.get_obstacles().len(), 1);

    let groups = beatmap.get_event_box_groups();
    assert_eq!(groups.len(), 4);

    let color = groups.iter().find(|g| g.box_type == BoxType::Color).expect("color group");
    assert_eq!(color.group_id, 0);
    let color_box = &color.boxes[0];
    assert_eq!(color_box.filter.kind, 1);
    assert_eq!(color_box.beat_type, 1);
    assert!(color_box.affect_first);
    assert_eq!(color_box.ease, 1); // Linear.
    assert_eq!(color_box.events.len(), 3);
    assert_eq!(color_box.events[0].ease, 0); // Instant.
    assert_eq!(color_box.events[1].ease, 1); // Transition.
    assert_eq!(color_box.events[1].strobe_frequency, 4);
    assert!(color_box.events[2].use_previous); // Extend.

    let rotation = groups.iter().find(|g| g.box_type == BoxType::Rotation).expect("rotation group");
    let rotation_box = &rotation.boxes[0];
    assert_eq!(rotation_box.param, 45.0);
    assert_eq!(rotation_box.axis, 1);
    assert!(rotation_box.flip);
    assert!(rotation_box.filter.reversed);
    assert_eq!(rotation_box.events[0].rotation, 90.0);
    assert_eq!(rotation_box.events[0].loops, 1);
    assert_eq!(rotation_box.events[0].direction, 1);

    let translation = groups.iter().find(|g| g.box_type == BoxType::Translation).expect("translation group");
    let translation_box = &translation.boxes[0];
    assert_eq!(translation_box.ease, 0); // -1: none.
    assert_eq!(translation_box.events[0].translation, 2.5);
    assert!(translation_box.events[1].use_previous);

    // VFX: index 7 doesn't exist and is skipped.
    let fx = groups.iter().find(|g| g.box_type == BoxType::FloatFx).expect("fx group");
    assert_eq!(fx.boxes[0].events.len(), 2);
    assert_eq!(fx.boxes[0].events[0].value, 0.25);
    assert_eq!(fx.boxes[0].events[1].ease, 5); // InQuad.

    // Sorted by beat.
    assert!(groups.windows(2).all(|w| w[0].beat <= w[1].beat));
}

#[test]
fn v2_content() {
    let song_info = load_fixture("v2arcs");
    let beatmap = song_info.get_beatmap_infos()[0].load().expect("beatmap");

    assert_eq!(beatmap.get_notes().len(), 2);
    assert_eq!(beatmap.get_bombs().len(), 1);
    assert_eq!(beatmap.get_obstacles().len(), 1);
    assert_eq!(beatmap.get_boost_events().len(), 1);
}

#[test]
fn v4_lightshow() {
    let mut maps = Vec::new();
    mapcheck::check::collect_maps(&manifest_path("../../lib/testmap"), &mut maps);

    let mut found = false;
    for map in maps {
        let asset_mgr: AssetManagerRc = Arc::new(MemAssetManager::new(read_map(&map).expect("read")));
        let song_info = SongInfo::load(asset_mgr).expect("Info.dat");

        for beatmap_info in song_info.get_beatmap_infos() {
            let beatmap = beatmap_info.load().expect("beatmap");
            if !beatmap.get_events().is_empty() && beatmap_info.get_filename().ends_with(".beatmap.dat") {
                found = true; // Light events of the separate lightshow file are loaded.
            }
        }
    }
    assert!(found);
}
