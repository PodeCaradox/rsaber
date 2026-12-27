"""Videos of an environment (Beat Saber: VideoProjectionEffect, the screens of Pyro), converted from
the user's own installation: 128 x 128 pixels, 16 frames per second, one file per video with the
frames as JPEG images, so rsaber needs no video decoder.

Needs a video decoder for the import: ffmpeg (in the PATH) or the Python package opencv-python. Without
them the screens show the cover of the song like for the levels without a video."""

import json
import os
import re
import shutil
import struct
import subprocess
import tempfile

from bts_characters import catalog_paths, first_second

CLASS_ASSETBUNDLE = 142
QUALITY = 4  # ffmpeg -q:v (2 best .. 31), about 2 KB per frame


def _frames_ffmpeg(path):
    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg is None:
        return None
    data = subprocess.run([ffmpeg, "-v", "error", "-i", path, "-an", "-vf", "format=yuvj420p", "-q:v", str(QUALITY), "-f", "image2pipe", "-c:v", "mjpeg", "-"],
                          stdout=subprocess.PIPE, stdin=subprocess.DEVNULL, check=True).stdout
    # The images follow each other: start 0xffd8ff, end 0xffd9.
    starts = [m.start() for m in re.finditer(b"\xff\xd8\xff", data)] + [len(data)]
    return [data[a:b] for a, b in zip(starts, starts[1:])]


def _frames_opencv(path):
    try:
        import cv2
    except ImportError:
        return None
    video, frames = cv2.VideoCapture(path), []
    while True:
        ok, image = video.read()
        if not ok:
            return frames
        frames.append(cv2.imencode(".jpg", image, [cv2.IMWRITE_JPEG_QUALITY, 88])[1].tobytes())


def _write_video(path, width, height, rate, frames):
    """"RVD1", width, height, frame rate (f32), number of frames, offsets (one more than frames), images."""
    offsets = [0]
    for frame in frames:
        offsets.append(offsets[-1] + len(frame))
    with open(path, "wb") as f:
        f.write(b"RVD1" + struct.pack("<2IfI", width, height, rate, len(frames)) + struct.pack("<{}I".format(len(offsets)), *offsets))
        for frame in frames:
            f.write(frame)


def _export_clips(env, bs_dir, pack_dir, model):
    with open(os.path.join(bs_dir, "Beat Saber_Data", "StreamingAssets", "aa", "catalog.json")) as f:
        guids = catalog_paths(json.load(f))
    clips = {}
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id == CLASS_ASSETBUNDLE:
                for name, info in first_second(sf.read(path_id)["m_Container"]):
                    if name.lower().endswith(".mp4"):
                        clips[name.lower()] = (sf, info["asset"])

    out, total = [], 0
    for ref in model["_videoClipsWithId"]:
        found = clips.get(guids.get(ref["_videoAssetReference"]["m_AssetGUID"], "").lower())
        clip = found[0].deref(found[1]) if found is not None else None
        if clip is None:
            print("  Video {} not found".format(ref["_id"]))
            continue
        resource = clip["m_ExternalResources"]
        data = env.get_resource(resource["m_Source"])
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "video.mp4")
            with open(source, "wb") as f:
                f.write(data[resource["m_Offset"]:resource["m_Offset"] + resource["m_Size"]])
            frames = _frames_ffmpeg(source)
            if frames is None:
                frames = _frames_opencv(source)
        if frames is None:
            print("  Videos skipped: neither ffmpeg nor the Python package opencv-python found")
            return []
        if not frames:
            print("  Video {} can't be decoded".format(clip["m_Name"]))
            continue
        name = "video_{}.bin".format(ref["_id"])
        _write_video(os.path.join(pack_dir, name), clip["Width"], clip["Height"], clip["m_FrameRate"], frames)
        total += sum(len(frame) for frame in frames)
        out.append([ref["_id"], name])
    print("  Videos: {}, {:.1f} MB".format(len(out), total / 1e6))
    return out


def export(scene, store, bs_dir, pack_dir, helpers):
    """Entry "video" of the pack: the mesh of the screens, how it is drawn and the videos by the value of
    the event which selects them; None without screens."""
    for node in scene.nodes:
        effect = next((comp for name, comp in node.comps if name == "VideoProjectionEffect"), None)
        player = next((comp for name, comp in node.comps if name == "SongTimeSyncedVideoPlayer"), None)
        if effect is None or player is None or not node.active:
            continue
        renderer = next(comp for name, comp in node.comps if name == 23)
        mesh_filter = next(comp for name, comp in node.comps if name == 33)
        mesh = mesh_filter["__file"].deref(mesh_filter["m_Mesh"])
        mat = renderer["__file"].deref(renderer["m_Materials"][0])
        keywords = set(helpers["material_keywords"](mat))
        if mesh is None or scene.shader_name(mat) != "Custom/CustomParticles" or not {"MAIN_TEXTURE", "TEXTURE_COLOR"} <= keywords \
                or keywords - {"MAIN_TEXTURE", "TEXTURE_COLOR", "SQUARE_ALPHA", "HEIGHT_FOG", "_FOGTYPE_ALPHA", "_MASKBLEND_ADD"}:
            print("  {}: screens of the videos not supported".format(scene.sf.name))
            return None
        floats = helpers["mat_props"](mat, "m_Floats")
        f = lambda name, default: round(floats.get(name, default), 6)
        model = effect["__file"].deref(effect["_videoProjectionDataModel"])
        return {
            "event": effect["_videoEventType"], "light": player["_ID"], "mesh": store.add(mesh),
            "pos": helpers["to_rs_v"](node.pos), "rot": helpers["to_rs_q"](node.rot), "scale": helpers["to_rs_s"](node.scale),
            "square": "SQUARE_ALPHA" in keywords, "alpha_mul": f("_AlphaMultiplier", 1.0), "intensity": f("_Intensity", 1.0),
            "fog": [f("_FogStartOffset", 0.0), f("_FogScale", 1.0), f("_FogHeightScale", 1.0), f("_FogHeightOffset", 0.0)] if "_FOGTYPE_ALPHA" in keywords else None,
            "height_fog": "HEIGHT_FOG" in keywords,
            "prepass": any(name == "BloomPrePassBackgroundNonLightRenderer" and comp.get("m_Enabled", 1) for name, comp in node.comps),
            "clips": _export_clips(scene.env, bs_dir, pack_dir, model) if model is not None else [],
        }
    return None
