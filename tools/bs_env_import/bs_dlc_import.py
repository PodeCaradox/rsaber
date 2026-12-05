#!/usr/bin/env python3
"""Imports the songs of Beat Saber (Original Soundtrack, Extras, Camellia) and the purchased
DLC songs (music packs) as rsaber maps, with the covers of the songs and packs.

Only for the own use: the songs are read from the own Beat Saber installation, nothing of it
is part of rsaber. Each song is written as a zip file (like the maps from beatsaver.com):
Info.dat (v4), the beatmaps and light shows, AudioData.dat and the song as Ogg Vorbis.

Usage:
    python bs_dlc_import.py <Beat Saber folder> <output folder> [song ids...]

Example (Windows):
    python bs_dlc_import.py "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Beat Saber" ..\\..\\dlc

Songs which were already imported are skipped (delete the zip file to import it again).
"""

import argparse
import glob
import gzip
import io
import json
import os
import re
import sys
import time
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from unityreader import Environment  # noqa: E402
import fsb5ogg  # noqa: E402

try:
    from PIL import Image  # Optional: covers (BC7 textures).
except ImportError:
    Image = None

CLASS_TEXT_ASSET = 49
CLASS_AUDIO_CLIP = 83
CLASS_MONOBEHAVIOUR = 114

DIFFICULTIES = ["Easy", "Normal", "Hard", "Expert", "ExpertPlus"]

# Beat Saber: note jump speed, if the map doesn't define it (BeatmapDifficultyMethods).
DEFAULT_NJS = [10.0, 10.0, 10.0, 12.0, 16.0]

SONG_FILENAME = "song.ogg"
AUDIO_DATA_FILENAME = "AudioData.dat"
COVER_FILENAME = "cover.jpg"
PACK_COVER_FILENAME = "pack.jpg"
COVER_SIZE = 256

# Written as zip comment, older imports are imported again.
IMPORT_VERSION = b"rsaber-dlc 2"

# Unity texture formats, decoded with Pillow ("bcn" decoder).
BCN_FORMATS = {10: 1, 12: 3, 25: 7} # DXT1, DXT5, BC7


def script_name(sf, mb):
    try:
        ms = sf.deref(mb.get("m_Script"))
    except Exception:
        return None
    return ms.get("m_ClassName") if ms is not None else None


def mono_behaviours(env):
    for sf in list(env.files.values()):
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_MONOBEHAVIOUR:
                continue
            try:
                mb = sf.read(path_id)
            except Exception:
                continue
            yield sf, mb, script_name(sf, mb)


def decode_sprite(env, sf, pptr):
    """Image of a sprite (also from sprite atlases) as JPEG bytes, None if not possible."""

    if Image is None:
        return None

    sprite = sf.deref(pptr)
    if sprite is None:
        return None

    f = sprite["__file"]
    rd = sprite.get("m_RD", {})
    tex_pptr = rd.get("texture", {})
    rect = rd.get("textureRect")
    settings = rd.get("settingsRaw", 0)

    if not tex_pptr.get("m_PathID") and sprite.get("m_SpriteAtlas", {}).get("m_PathID"):
        atlas = f.deref(sprite["m_SpriteAtlas"])
        key = sprite.get("m_RenderDataKey")
        for entry in (atlas or {}).get("m_RenderDataMap", []):
            k, v = (entry[0], entry[1]) if isinstance(entry, (list, tuple)) else (entry.get("first"), entry.get("second"))
            if k == key:
                tex_pptr = v.get("texture", {})
                rect = v.get("textureRect")
                settings = v.get("settingsRaw", 0)
                break

    tex = f.deref(tex_pptr)
    if tex is None or rect is None:
        return None

    width, height = tex["m_Width"], tex["m_Height"]
    fmt = tex["m_TextureFormat"]
    data = tex.get("image data") or b""

    if not data:
        stream = tex.get("m_StreamData") or {}
        resource = env.get_resource(stream.get("path", ""))
        if resource is None:
            return None
        data = resource[stream["offset"]:stream["offset"] + stream["size"]]

    # Region of the sprite (Unity textures start at the bottom).

    x0 = int(rect["x"]) // 4 * 4
    y0 = int(rect["y"]) // 4 * 4
    x1 = min(width, -(-int(rect["x"] + rect["width"]) // 4) * 4)
    y1 = min(height, -(-int(rect["y"] + rect["height"]) // 4) * 4)
    if x1 <= x0 or y1 <= y0:
        return None

    if fmt in BCN_FORMATS:
        block_size = 8 if fmt == 10 else 16
        blocks_x = (width + 3) // 4
        rows = []
        for by in range(y0 // 4, y1 // 4):
            start = (by * blocks_x + x0 // 4) * block_size
            rows.append(data[start:start + (x1 - x0) // 4 * block_size])
        img = Image.frombytes("RGBA", (x1 - x0, y1 - y0), b"".join(rows), "bcn", BCN_FORMATS[fmt])
    elif fmt in (3, 4):
        bpp = 3 if fmt == 3 else 4
        rows = [data[(y * width + x0) * bpp:(y * width + x1) * bpp] for y in range(y0, y1)]
        img = Image.frombytes("RGB" if bpp == 3 else "RGBA", (x1 - x0, y1 - y0), b"".join(rows))
    else:
        return None

    img = img.transpose(Image.Transpose.FLIP_TOP_BOTTOM)

    rotation = (settings >> 2) & 0xF if settings & 1 else 0
    if rotation == 1:
        img = img.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
    elif rotation == 2:
        img = img.transpose(Image.Transpose.FLIP_TOP_BOTTOM)
    elif rotation == 3:
        img = img.transpose(Image.Transpose.ROTATE_180)
    elif rotation == 4:
        img = img.transpose(Image.Transpose.ROTATE_90)

    img = img.convert("RGB")
    img.thumbnail((COVER_SIZE, COVER_SIZE))

    out = io.BytesIO()
    img.save(out, "JPEG", quality=90)
    return out.getvalue()


def unload_bundle(env, bundle):
    for name in bundle.files:
        env.files.pop(name.lower(), None)
        env.resources.pop(name.lower(), None)


def load_level_metadata(bundle_dir):
    """Song name, artist, mapper, BPM, environment, cover and music pack of all levels (from the
    pack bundles of the game, the covers are in the shared assets)."""

    levels = {}
    env = Environment()

    for path in glob.glob(os.path.join(bundle_dir, "sharedassets_assets_all_*.bundle")):
        print("  Shared assets (covers) ...", flush=True)
        env.load_bundle(path)

    paths = sorted(glob.glob(os.path.join(bundle_dir, "*_pack_assets_all_*.bundle")))

    for i, path in enumerate(paths):
        print("  Metadata %d/%d: %s" % (i + 1, len(paths), os.path.basename(path).split("_pack_")[0]), flush=True)

        try:
            bundle = env.load_bundle(path)
        except Exception as e:
            print("    skipped (%s)" % e)
            continue

        pack_files = {name.lower() for name in bundle.files}
        level_by_path = {}
        packs = []
        pack_orders = {}

        for sf, mb, name in mono_behaviours(env):
            if sf.name.lower() not in pack_files:
                continue

            if name == "BeatmapLevelPackSO":
                packs.append((sf, mb))
            elif name == "PackDefinitionSO":
                pack_pptr = mb.get("_beatmapLevelPack", {})
                pack_orders[pack_pptr.get("m_PathID")] = mb.get("_order", 0)
            elif name == "BeatmapLevelSO":
                def env_name(value):
                    return value.get("_environmentName", "") if isinstance(value, dict) else ""

                sets = []
                for preview_set in mb.get("_previewDifficultyBeatmapSets", []):
                    sets.append([{
                        "difficulty": d.get("_difficulty", 0),
                        "env_idx": d.get("_environmentNameIdx", 0),
                        "color_scheme_idx": d.get("_beatmapColorSchemeIdx", 0),
                        "njs": d.get("_noteJumpMovementSpeed", 0.0),
                        "offset": d.get("_noteJumpStartBeatOffset", 0.0),
                    } for d in preview_set.get("_previewDifficultyBeatmaps", [])])

                try:
                    cover = decode_sprite(env, sf, mb.get("_coverImage"))
                except Exception:
                    cover = None

                level = {
                    "song_name": mb.get("_songName", ""),
                    "song_sub_name": mb.get("_songSubName", ""),
                    "song_author": mb.get("_songAuthorName", ""),
                    "level_author": mb.get("_levelAuthorName", ""),
                    "bpm": mb.get("_beatsPerMinute", 0.0),
                    "lufs": mb.get("_integratedLufs", 0.0),
                    "preview_start": mb.get("_previewStartTime", 0.0),
                    "preview_duration": mb.get("_previewDuration", 10.0),
                    "duration": mb.get("_songDuration", 0.0),
                    "environment": env_name(mb.get("_environmentName")),
                    "environment_all_directions": env_name(mb.get("_allDirectionsEnvironmentName")),
                    "environments": [env_name(e) for e in mb.get("_environmentNames", [])],
                    "sets": sets,
                    "cover": cover,
                    "pack": None,
                    "pack_index": 0,
                }

                levels[mb.get("_levelID", "")] = level
                level_by_path[mb["__path_id"]] = level

        # Music packs (like the pack selection of Beat Saber).

        for sf, mb in packs:
            collection = sf.deref(mb.get("_beatmapLevelCollection"))
            if collection is None:
                continue

            try:
                cover = decode_sprite(env, sf, mb.get("_coverImage"))
            except Exception:
                cover = None

            pack = {
                "id": mb.get("_packID", ""),
                "name": mb.get("_packName", ""),
                "order": pack_orders.get(mb["__path_id"], 0),
                "cover": cover,
            }

            for index, level_pptr in enumerate(collection.get("_beatmapLevels", [])):
                level = level_by_path.get(level_pptr.get("m_PathID"))
                if level is not None and level["pack"] is None:
                    level["pack"] = pack
                    level["pack_index"] = index  # Position in the pack (song order of Beat Saber).

        unload_bundle(env, bundle)

    return levels


def text_asset_bytes(sf, pptr):
    asset = sf.deref(pptr)
    if asset is None:
        return None, None

    data = asset.get("m_Script")
    if isinstance(data, str):
        data = data.encode("utf-8")

    return asset.get("m_Name", ""), data


def gunzip(name, data):
    return gzip.decompress(data) if name.endswith(".gz") else data


def strip_gz(name):
    return name[:-3] if name.endswith(".gz") else name


def safe_filename(name):
    return re.sub(r"[^A-Za-z0-9 ._-]+", "", name).strip() or "song"


class NotASong(Exception):
    """Level of the game which isn't a song (e.g. test levels)."""


def out_path_of(meta, out_dir):
    title = meta["song_name"] + (" " + meta["song_sub_name"] if meta["song_sub_name"] else "")
    return os.path.join(out_dir, safe_filename("%s - %s" % (meta["song_author"], title)) + ".zip")


def pack_custom_data(meta):
    """Info.dat customData with the music pack of the song (see rsaber's LocalSong)."""
    pack = meta["pack"]
    return {
        "rsaber": {
            "pack": {
                "id": pack["id"],
                "name": pack["name"],
                "order": pack["order"],
                "index": meta.get("pack_index", 0),
                "coverImageFilename": PACK_COVER_FILENAME if pack["cover"] else "",
            },
        },
    }


def update_pack_info(out_path, meta):
    """Updates the music pack in Info.dat of an imported song (e.g. the song order of a newer
    import), without importing the song again. Returns True, if the file was changed."""
    if meta.get("pack") is None:
        return False

    with zipfile.ZipFile(out_path) as zf:
        info_dat = json.loads(zf.read("Info.dat"))
        if info_dat.get("customData") == pack_custom_data(meta):
            return False
        entries = [(item, zf.read(item.filename)) for item in zf.infolist()]
        comment = zf.comment

    info_dat["customData"] = pack_custom_data(meta)

    tmp_path = out_path + ".tmp"
    with zipfile.ZipFile(tmp_path, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.comment = comment
        for item, data in entries:
            if item.filename == "Info.dat":
                data = json.dumps(info_dat, indent=2).encode("utf-8")
            zf.writestr(zipfile.ZipInfo(item.filename, date_time=item.date_time), data, compress_type=item.compress_type)
    os.replace(tmp_path, out_path)
    return True


def is_imported(out_path, bundle_path):
    """True, if the song was already imported (by this version of the import)."""
    if not os.path.exists(out_path) or os.path.getmtime(out_path) < os.path.getmtime(bundle_path):
        return False
    try:
        with zipfile.ZipFile(out_path) as zf:
            return zf.comment == IMPORT_VERSION
    except Exception:
        return False


def import_level(bundle_path, meta_by_id, setup_headers, out_dir, builtin=False):
    env = Environment()
    bundle = env.load_bundle(bundle_path)

    level_data = None
    level_sf = None
    for sf, mb, name in mono_behaviours(env):
        if name == "BeatmapLevelDataSO":
            level_data = mb
            level_sf = sf
            break

    if level_data is None:
        raise ValueError("no level data")

    level_id = level_data.get("m_Name", "")
    if level_id.endswith("BeatmapLevelData"):
        level_id = level_id[:-len("BeatmapLevelData")]

    meta = meta_by_id.get(level_id)
    if meta is None:
        lower = {k.lower(): v for k, v in meta_by_id.items()}
        meta = lower.get(level_id.lower())
    if meta is None:
        if builtin:
            raise NotASong(level_id)
        raise ValueError("no metadata for %s" % level_id)

    if builtin and (meta["pack"] is None or meta["pack"]["id"] == "Debug"):
        raise NotASong(level_id)

    out_path = out_path_of(meta, out_dir)
    if is_imported(out_path, bundle_path):
        return out_path, False

    files = {}

    # Audio: the FSB5 sound bank of the AudioClip (stored in the .resource file of the bundle).

    clip = level_sf.deref(level_data["_audioClip"])
    if clip is None:
        raise ValueError("audio clip missing")

    resource = clip["m_Resource"]
    resource_name = resource["m_Source"].split("/")[-1]
    resource_data = bundle.files.get(resource_name)
    if resource_data is None:
        resource_data = next((v for k, v in bundle.files.items() if k.lower() == resource_name.lower()), None)
    if resource_data is None:
        raise ValueError("audio resource missing")

    resource_data = resource_data if isinstance(resource_data, (bytes, bytearray)) else resource_data.data
    fsb = bytes(resource_data[resource["m_Offset"]:resource["m_Offset"] + resource["m_Size"]])
    ogg, duration = fsb5ogg.fsb5_to_ogg(fsb, setup_headers)
    files[SONG_FILENAME] = ogg

    # Audio data (BPM).

    name, data = text_asset_bytes(level_sf, level_data["_audioDataAsset"])
    if data is None:
        raise ValueError("audio data missing")
    files[AUDIO_DATA_FILENAME] = gunzip(name, data)

    # Beatmaps and light shows.

    environments = meta["environments"] or [meta["environment"] or "DefaultEnvironment"]
    all_directions_env_idx = None

    difficulty_beatmaps = []
    for set_index, beatmap_set in enumerate(level_data.get("_difficultyBeatmapSets", [])):
        characteristic = beatmap_set.get("_beatmapCharacteristicSerializedName", "Standard")
        preview = meta["sets"][set_index] if set_index < len(meta["sets"]) else []

        for beatmap in beatmap_set.get("_difficultyBeatmaps", []):
            difficulty = beatmap.get("_difficulty", 0)
            difficulty_name = DIFFICULTIES[difficulty] if 0 <= difficulty < len(DIFFICULTIES) else "Expert"
            info = next((p for p in preview if p["difficulty"] == difficulty), {})

            name, data = text_asset_bytes(level_sf, beatmap["_beatmapAsset"])
            if data is None:
                continue
            beatmap_filename = "%s%s.dat" % (characteristic if characteristic != "Standard" else "", difficulty_name)
            files[beatmap_filename] = gunzip(name, data)

            lightshow_filename = ""
            if beatmap.get("_lightshowAsset"):
                name, data = text_asset_bytes(level_sf, beatmap["_lightshowAsset"])
                if data is not None:
                    lightshow_filename = strip_gz(name).replace(".lightshow", "Lightshow") + ".dat"
                    files[lightshow_filename] = gunzip(name, data)

            env_idx = info.get("env_idx", 0)
            if characteristic in ("360Degree", "90Degree") and meta["environment_all_directions"]:
                if all_directions_env_idx is None:
                    environments.append(meta["environment_all_directions"])
                    all_directions_env_idx = len(environments) - 1
                env_idx = all_directions_env_idx

            njs = info.get("njs", 0.0) or DEFAULT_NJS[min(max(difficulty, 0), 4)]

            entry = {
                "characteristic": characteristic,
                "difficulty": difficulty_name,
                "beatmapAuthors": {"mappers": [meta["level_author"]] if meta["level_author"] else [], "lighters": []},
                "environmentNameIdx": env_idx,
                "beatmapColorSchemeIdx": info.get("color_scheme_idx", 0),
                "noteJumpMovementSpeed": njs,
                "noteJumpStartBeatOffset": info.get("offset", 0.0),
                "beatmapDataFilename": beatmap_filename,
            }
            if lightshow_filename:
                entry["lightshowDataFilename"] = lightshow_filename
            difficulty_beatmaps.append(entry)

    if not difficulty_beatmaps:
        raise ValueError("no beatmaps")

    info_dat = {
        "version": "4.0.1",
        "song": {
            "title": meta["song_name"],
            "subTitle": meta["song_sub_name"],
            "author": meta["song_author"],
        },
        "audio": {
            "songFilename": SONG_FILENAME,
            "songDuration": meta["duration"] or duration,
            "audioDataFilename": AUDIO_DATA_FILENAME,
            "bpm": meta["bpm"],
            "lufs": meta["lufs"],
            "previewStartTime": meta["preview_start"],
            "previewDuration": meta["preview_duration"],
        },
        "songPreviewFilename": SONG_FILENAME,
        "coverImageFilename": COVER_FILENAME if meta["cover"] else "",
        "environmentNames": environments,
        "colorSchemes": [],
        "difficultyBeatmaps": difficulty_beatmaps,
    }

    if meta["cover"]:
        files[COVER_FILENAME] = meta["cover"]

    pack = meta["pack"]
    if pack is not None:
        # Music pack (rsaber shows the packs like the pack selection of Beat Saber).

        info_dat["customData"] = pack_custom_data(meta)

        if pack["cover"]:
            files[PACK_COVER_FILENAME] = pack["cover"]

    files["Info.dat"] = json.dumps(info_dat, indent=2).encode("utf-8")

    tmp_path = out_path + ".tmp"
    with zipfile.ZipFile(tmp_path, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.comment = IMPORT_VERSION
        for filename, data in files.items():
            compress = zipfile.ZIP_STORED if filename in (SONG_FILENAME, COVER_FILENAME, PACK_COVER_FILENAME) else zipfile.ZIP_DEFLATED
            zf.writestr(zipfile.ZipInfo(filename, date_time=(2020, 1, 1, 0, 0, 0)), data, compress_type=compress)
    os.replace(tmp_path, out_path)

    return out_path, True


def main():
    parser = argparse.ArgumentParser(description="Imports the songs of Beat Saber (OST, Extras, DLC) as rsaber maps (only for the own use).")
    parser.add_argument("beat_saber_dir", help="Beat Saber installation folder")
    parser.add_argument("out_dir", help="Output folder for the map zip files")
    parser.add_argument("songs", nargs="*", help="Only these songs (folder names in DLC/Levels or file names in BeatmapLevelsData)")
    args = parser.parse_args()

    bs_dir = args.beat_saber_dir
    levels_dir = os.path.join(bs_dir, "DLC", "Levels")
    builtin_dir = os.path.join(bs_dir, "Beat Saber_Data", "StreamingAssets", "BeatmapLevelsData")
    bundle_dir = os.path.join(bs_dir, "Beat Saber_Data", "StreamingAssets", "aa", "StandaloneWindows64")
    player_dll = os.path.join(bs_dir, "UnityPlayer.dll")

    for path in (bundle_dir, player_dll):
        if not os.path.exists(path):
            sys.exit("Not found: %s" % path)

    os.makedirs(args.out_dir, exist_ok=True)

    # Songs: (name, bundle, built-in). The songs of the game (OST, Extras, Camellia) are in
    # StreamingAssets/BeatmapLevelsData, the purchased DLC songs in DLC/Levels.

    sources = []
    if os.path.isdir(builtin_dir):
        for f in sorted(os.listdir(builtin_dir)):
            if os.path.isfile(os.path.join(builtin_dir, f)):
                sources.append((f, os.path.join(builtin_dir, f), True))
    if os.path.isdir(levels_dir):
        for d in sorted(os.listdir(levels_dir)):
            bundles = sorted(f for f in glob.glob(os.path.join(levels_dir, d, "*")) if os.path.isfile(f))
            if bundles:
                sources.append((d, bundles[0], False))

    if args.songs:
        wanted = {s.lower() for s in args.songs}
        sources = [source for source in sources if source[0].lower() in wanted]

    print("Beat Saber: %d songs of the game, %d DLC songs" % (sum(1 for s in sources if s[2]), sum(1 for s in sources if not s[2])))
    print("Reading the song infos ...")
    t0 = time.time()
    meta_by_id = load_level_metadata(bundle_dir)
    print("  %d songs known (%.0fs)" % (len(meta_by_id), time.time() - t0))

    if Image is None:
        print("  Hinweis: ohne Pillow (pip install pillow) werden keine Covers importiert.")

    setup_headers = fsb5ogg.SetupHeaders(player_dll)

    # The level id is the name of the song file or folder: already imported songs are skipped
    # without reading them.
    meta_by_lower_id = {k.lower(): v for k, v in meta_by_id.items()}

    imported = skipped = failed = updated = 0
    for i, (name, bundle_path, builtin) in enumerate(sources):
        meta = meta_by_lower_id.get(name.lower())
        if meta is not None and is_imported(out_path_of(meta, args.out_dir), bundle_path):
            try:
                if update_pack_info(out_path_of(meta, args.out_dir), meta):
                    updated += 1
            except Exception as e:
                print("[%d/%d] %s: FEHLER %s" % (i + 1, len(sources), name, e), flush=True)
            skipped += 1
            continue

        try:
            out_path, done = import_level(bundle_path, meta_by_id, setup_headers, args.out_dir, builtin)
        except NotASong:
            continue
        except Exception as e:
            failed += 1
            print("[%d/%d] %s: FEHLER %s" % (i + 1, len(sources), name, e), flush=True)
            continue

        if done:
            imported += 1
            print("[%d/%d] %s" % (i + 1, len(sources), os.path.basename(out_path)), flush=True)
        else:
            skipped += 1

    print("Fertig: %d importiert, %d schon vorhanden (%d davon aktualisiert), %d Fehler (%.0fs)" % (imported, skipped, updated, failed, time.time() - t0))


if __name__ == "__main__":
    main()
