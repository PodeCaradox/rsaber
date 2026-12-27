"""Characters of the BTS environment (Beat Saber: BTSCharacterSpawnController), exported from the
user's own installation: which character appears with which animation, its skinned meshes, the
animation clips (sampled, one transform per bone and frame) and the timeline of the spawn effect.

Written next to env.json: characters.json (index) and characters.bin (vertices, indices, tracks,
textures), read by rsaber only for the levels with these events."""

import base64
import json
import math
import os
import struct
import zlib

CLASS_TRANSFORM = 4
CLASS_MATERIAL = 21
CLASS_ANIMATION_CLIP = 74
CLASS_ANIMATOR = 95
CLASS_ASSETBUNDLE = 142
CLASS_SKINNED_RENDERER = 137
CLASS_PARTICLES = 198
CLASS_PARTICLE_RENDERER = 199

TEXTURE_SIZE = 512
FORMAT_BC7 = 25

# Nodes of the spawner which its timeline switches on and off.
SWITCHED = ("FlyingPlatform", "LaserLight", "FloorGlow", "CharacterRibbons")


def first_second(entries):
    return [(e["first"], e["second"]) if isinstance(e, dict) else tuple(e) for e in entries]


def curve_hash(path):
    """Hash of a transform path or property name in the bindings of a clip."""
    return zlib.crc32(path.encode("utf-8"))


# --- Mecanim clips -----------------------------------------------------------

class Clip:
    """Curves of an AnimationClip as built for the player (streamed cubic segments, dense samples,
    constants)."""

    def __init__(self, clip):
        muscle = clip["m_MuscleClip"]
        data = muscle["m_Clip"]["data"]
        streamed, self.dense = data["m_StreamedClip"], data["m_DenseClip"]
        self.constant = data.get("m_ConstantClip", {}).get("data", [])
        self.name = clip["m_Name"]
        self.start, self.stop = muscle["m_StartTime"], muscle["m_StopTime"]
        self.rate = clip["m_SampleRate"]
        self.loop = bool(muscle.get("m_LoopTime", 0))
        self.streamed_count, self.dense_count = streamed["curveCount"], self.dense["m_CurveCount"]
        self.keys = [[] for _ in range(self.streamed_count)]  # (time, c3, c2, c1, c0)

        raw = struct.pack("<{}I".format(len(streamed["data"])), *streamed["data"])
        pos = 0
        while pos + 8 <= len(raw):
            t, count = struct.unpack_from("<fi", raw, pos)
            pos += 8
            for _ in range(count):
                index, *coeffs = struct.unpack_from("<i4f", raw, pos)
                pos += 20
                self.keys[index].append((t, *coeffs))

        # (path hash, class id, attribute, first curve, number of curves)
        self.bindings = []
        index = 0
        for b in clip["m_ClipBindingConstant"]["genericBindings"]:
            width = {1: 3, 2: 4, 3: 3, 4: 3}.get(b["attribute"], 1) if b["typeID"] == CLASS_TRANSFORM else 1
            self.bindings.append((b["path"], b["typeID"], b["attribute"], index, width))
            index += width
        if index != self.streamed_count + self.dense_count + len(self.constant):
            raise ValueError("Curves of the clip {} don't match its bindings".format(self.name))

    def value(self, index, t):
        if index < self.streamed_count:
            key = self.keys[index][0]
            for k in self.keys[index]:
                if k[0] > t + 1e-6:
                    break
                key = k
            dt = t - key[0] if key[0] > -1e30 else 0.0
            return ((key[1] * dt + key[2]) * dt + key[3]) * dt + key[4]
        index -= self.streamed_count
        if index < self.dense_count:
            frames = self.dense["m_FrameCount"]
            f = min(max((t - self.dense["m_BeginTime"]) * self.dense["m_SampleRate"], 0.0), frames - 1)
            i = int(f)
            j = min(i + 1, frames - 1)
            a, b = (self.dense["m_SampleArray"][k * self.dense_count + index] for k in (i, j))
            return a + (b - a) * (f - i)
        return self.constant[index - self.dense_count]

    def segments(self, index):
        """Cubic segments [time, c3, c2, c1, c0] of a streamed curve, the first one from the start on."""
        if index >= self.streamed_count:
            return [[0.0, 0.0, 0.0, 0.0, round(self.value(index, 0.0), 6)]]
        out = []
        for k in self.keys[index]:
            t = k[0] if k[0] > -1e30 else -1.0e9
            c = [0.0, 0.0, 0.0] if k[0] <= -1e30 else [round(v, 6) for v in k[1:4]]
            out.append([round(t, 6)] + c + [round(k[4], 6)])
        return out


# --- Addressables ------------------------------------------------------------

def catalog_paths(catalog):
    """Asset GUID -> asset path, from the catalog of the Addressables."""
    keys, buckets, entries = (base64.b64decode(catalog[k]) for k in ("m_KeyDataString", "m_BucketDataString", "m_EntryDataString"))
    ids, prefixes = catalog["m_InternalIds"], catalog.get("m_InternalIdPrefixes") or []

    def internal_id(index):
        s = ids[index]
        if prefixes and "#" in s:
            prefix, rest = s.split("#", 1)
            return prefixes[int(prefix)] + rest
        return s

    out = {}
    count, pos = struct.unpack_from("<i", buckets)[0], 4
    for _ in range(count):
        offset, n = struct.unpack_from("<ii", buckets, pos)
        first = struct.unpack_from("<i", buckets, pos + 8)[0] if n else -1
        pos += 8 + 4 * n
        if keys[offset] == 0 and n:  # ASCII string
            length = struct.unpack_from("<i", keys, offset + 1)[0]
            if length == 32:
                key = keys[offset + 5:offset + 5 + length].decode("ascii", "replace")
                out[key] = internal_id(struct.unpack_from("<i", entries, 4 + 28 * first)[0])
    return out


# --- Scene -------------------------------------------------------------------

def find(scene):
    """Node of the spawner, None in the other environments."""
    return next((n for n in scene.nodes if any(name == "BTSCharacterSpawnController" for name, _ in n.comps)), None)


def comp_of(node, wanted):
    return next((comp for name, comp in node.comps if name == wanted), None)


def prepare(scene):
    """The objects of the spawner are switched by its timeline: exported like active objects. Returns
    the nodes moved by the spawner (they become animated nodes)."""
    root = find(scene)
    if root is None:
        return []

    def activate(node):
        node.active = True
        for child in node.children:
            activate(child)

    def visit(node):
        if node.name in SWITCHED and not node.active:
            activate(node)
        else:
            for child in node.children:
                visit(child)

    visit(root)
    wrapper = scene.node_of_pptr(comp_of(root, "BeatmapObjectsAvoidance"), comp_of(root, "BeatmapObjectsAvoidance")["_towardsPlayerWrapperTransform"])
    effect = next(comp for n in scene.nodes for name, comp in n.comps if name == "BTSCharacterSpawnEventEffect")
    scale_wrapper = scene.node_of_pptr(effect, effect["_characterWrapper"])
    platform = next(c for c in wrapper.children if c.name == "FlyingPlatform")
    ribbons = next(c for c in root.children if c.name == "CharacterRibbons")
    scene.clamped_ribbons = {id(comp) for n in ribbons.children for _, comp in n.comps}
    scene.characters = {"root": root, "wrapper": wrapper, "scale_wrapper": scale_wrapper, "platform": platform, "effect": effect}
    return [root, wrapper, platform, scale_wrapper.parent]


def _timeline(scene, root):
    """Clips of the tracks of the spawn timeline: {track name: [(start, duration, asset)]}."""
    controller = comp_of(root, "BTSCharacterSpawnAnimationController")
    director = controller["__file"].deref(controller["_spawnCharacterPlayableDirector"])
    asset = director["__file"].deref(director["m_PlayableAsset"])
    f, tracks = asset["__file"], {}
    for ref in asset["m_Tracks"]:
        track = f.deref(ref)
        tracks[track["m_Name"]] = sorted(((c["m_Start"], c["m_Duration"], f.deref(c["m_Asset"])) for c in track.get("m_Clips", [])), key=lambda c: c[0])
    return asset["m_FixedDuration"], tracks


def _windows(tracks, name):
    return [[round(start, 5), round(start + duration, 5)] for start, duration, _ in tracks[name]]


def _particles(scene, node, windows, helpers, pack_dir):
    """Burst of the shards (a cone volume emitting stretched billboards)."""
    ps = next(c for name, c in node.comps if name == CLASS_PARTICLES)
    psr = next(c for name, c in node.comps if name == CLASS_PARTICLE_RENDERER)
    init, shape, emission = ps["InitialModule"], ps["ShapeModule"], ps["EmissionModule"]
    minmax, light = helpers["minmax"], comp_of(node, "ParticleSystemLightWithId")
    bursts = emission.get("m_Bursts", [])
    if shape.get("type") != 8 or psr.get("m_RenderMode") != 1 or len(bursts) != 1 or minmax(emission.get("rateOverTime")) != (0.0, 0.0) or light is None:
        print("  {}: particles of the characters not supported".format(scene.sf.name))
        return None
    mat = psr["__file"].deref(psr["m_Materials"][0])
    props = {k: dict(first_second(mat["m_SavedProperties"][k])) for k in ("m_Floats", "m_Colors", "m_TexEnvs")}
    tex = mat["__file"].deref(props["m_TexEnvs"]["_MainTex"]["m_Texture"])
    w, h, alpha = helpers["texture_alpha"](scene.env, tex)
    helpers["write_tex_r8"](os.path.join(pack_dir, "ptex_shard.tex"), w, h, alpha)
    alpha_keys, color_keys = helpers["gradient_keys"](ps["ColorModule"]["gradient"]["maxGradient"])
    linear = helpers["srgb_to_linear"]
    f, tint = props["m_Floats"], props["m_Colors"]["_Color"]
    r = lambda v: round(v, 5)
    return {
        "start": windows[0][0], "count": int(bursts[0]["countCurve"]["scalar"]),
        "life": [r(v) for v in minmax(init["startLifetime"])], "speed": [r(v) for v in minmax(init["startSpeed"])], "size": [r(v) for v in minmax(init["startSize"])],
        "radius": r(shape["radius"]["value"]), "angle": r(shape["angle"]), "length": r(shape["length"]), "thickness": r(shape["radiusThickness"]),
        "random_dir": r(shape["randomDirectionAmount"]),
        "speed_curve": helpers["curve_keys"](ps["VelocityModule"]["speedModifier"]),
        "velocity_scale": r(psr["m_VelocityScale"]), "length_scale": r(psr["m_LengthScale"]),
        "alpha": r(init["startColor"].get("maxColor", {"a": 1.0})["a"]), "light": light["_ID"],
        "alpha_keys": [[r(t), r(a)] for t, a in alpha_keys], "color_keys": [[r(k[0])] + [r(linear(c)) for c in k[1:]] for k in color_keys],
        "tint": [r(linear(tint[k]) * f.get("_Intensity", 1.0)) for k in "rgb"] + [r(tint["a"])],
        "alpha_mul": r(f.get("_AlphaMultiplier", 1.0)), "boost": [r(f.get("_BaseColorBoost", 1.0)), r(f.get("_BaseColorBoostThreshold", 0.0))],
        "tex": "ptex_shard.tex", "node": node,
    }


class _Bin:
    def __init__(self):
        self.data = bytearray()

    def add(self, data):
        while len(self.data) % 4:
            self.data.append(0)
        offset = len(self.data)
        self.data += data
        return offset


def _skinned_mesh(mesh, helpers, out):
    """Skinned mesh: vertices with 44 bytes like the other meshes (rsaber's VertexPosNormalExt):
    position, normal, uv0, the 4 bones packed into the 2 floats of uv1 (b0 + 256 * b1), the weights in
    the color."""
    m = helpers["decode_mesh"](mesh, mesh["__file"])
    if m.get("bone_weights") is None and m.get("bone_indices") is None:
        raise ValueError("Mesh {} has no bones".format(mesh["m_Name"]))
    vertices = bytearray()
    for i, (p, n, uv, bones) in enumerate(zip(m["positions"], m["normals"], m["uv0"], m["bone_indices"])):
        weights = m["bone_weights"][i] if m.get("bone_weights") else (1.0,)
        weights, bones = (tuple(weights) + (0.0,) * 4)[:4], (tuple(int(b) for b in bones) + (0,) * 4)[:4]
        total = sum(weights) or 1.0
        # Rounded so that the sum stays 1.
        w = [int(round(v / total * 255)) for v in weights]
        w[w.index(max(w))] += 255 - sum(w)
        vertices += struct.pack("<10f4B", p[0], p[2], p[1], n[0], n[2], n[1], uv[0], uv[1], bones[0] + 256 * bones[1], bones[2] + 256 * bones[3], *w)
    parts, indices = [], []
    for sub in m["submeshes"]:
        parts.append([len(indices), len(sub)])
        indices += sub
    bind = []
    for b in mesh["m_BindPose"]:
        bind += [b["e{}{}".format(r, c)] for r in range(3) for c in range(4)]
    return {
        "vertices": [out.add(vertices), len(m["positions"])],
        "indices": [out.add(struct.pack("<{}H".format(len(indices)), *indices)), len(indices)],
        "parts": parts,
        "bind": [out.add(struct.pack("<{}f".format(len(bind)), *bind)), len(mesh["m_BindPose"])],
    }


def _clip_entry(clip, out):
    """Clip sampled at its rate. tracks: [path hash, position, rotation, scale], each [offset, frames]
    (1 frame: constant) or null; Unity's space."""
    frames = int(round((clip.stop - clip.start) * clip.rate)) + 1
    times = [clip.start + i / clip.rate for i in range(frames)]
    tracks = {}
    for path, class_id, attribute, first, width in clip.bindings:
        if class_id != CLASS_TRANSFORM:
            continue  # Root motion of the animator (not applied: Animator.applyRootMotion is off).
        if attribute not in (1, 2, 3):
            raise ValueError("Clip {}: attribute {} not supported".format(clip.name, attribute))
        rows = [[clip.value(first + c, t) for c in range(width)] for t in times]
        if attribute == 2:
            for row in rows:
                length = math.sqrt(sum(c * c for c in row)) or 1.0
                row[:] = [c / length for c in row]
        if all(abs(a - b) < 1e-6 for row in rows for a, b in zip(row, rows[0])):
            rows = rows[:1]
        data = struct.pack("<{}f".format(len(rows) * width), *(c for row in rows for c in row))
        tracks.setdefault(path, [path, None, None, None])[attribute] = [out.add(data), len(rows)]
    return {"name": clip.name, "rate": clip.rate, "length": round(clip.stop - clip.start, 6), "loop": clip.loop, "tracks": list(tracks.values())}


def export(scene, bs_dir, pack_dir, helpers, anim_of, renderers, renderer_nodes, tube_nodes, sprite_nodes):
    """Entry "characters" of the pack (spawn effect), and the files of the characters."""
    info = getattr(scene, "characters", None)
    if info is None:
        return None
    root, wrapper = info["root"], info["wrapper"]
    avoidance = comp_of(root, "BeatmapObjectsAvoidance")
    controller = comp_of(root, "BTSCharacterSpawnAnimationController")
    duration, tracks = _timeline(scene, root)
    under = lambda node, top: node is top or (node.parent is not None and under(node.parent, top))
    index_under = lambda nodes, top: [i for i, n in enumerate(nodes) if n is not None and under(n, top)]
    child = lambda top, name: next(n for n in top.children if n.name == name)
    laser, floor = child(wrapper, "LaserLight"), child(wrapper, "FloorGlow")
    ribbons = child(root, "CharacterRibbons")

    # Curves of the animated tracks by the path below the animator and the property.
    prop_hash = {name: curve_hash(name) for name in ("m_Color.a", "_color.a", "m_IsActive", "_value", "_vector.z")}
    rim = "CharacterWrapper/PropertyBlockAnimators/"
    names = {
        ("FlyingPlatform", 3): "platform_scale", ("CharacterWrapper", 3): "character_scale",
        ("FloorGlow", prop_hash["m_IsActive"]): "floor_active", ("FloorGlow", prop_hash["m_Color.a"]): "floor_alpha",
        ("LaserLight", prop_hash["m_IsActive"]): "laser_active", ("LaserLight", prop_hash["_color.a"]): "laser_alpha",
        (rim + "RimLightEdgeStartAnimator", prop_hash["_value"]): "rim_edge", (rim + "RimLightIntensityAnimator", prop_hash["_value"]): "rim_intensity",
        ("", prop_hash["_vector.z"]): "ribbon_offset",
    }
    names = {(curve_hash(path), attribute): name for (path, attribute), name in names.items()}

    def track_curves(name):
        out = []
        for start, length, asset in tracks[name]:
            clip = Clip(asset["__file"].deref(asset["m_Clip"]))
            curves = {}
            for path, _, attribute, first, width in clip.bindings:
                key = names.get((path, attribute))
                if key is None:
                    print("  {}: animated property {}/{} not supported".format(clip.name, path, attribute))
                    continue
                order = (0, 2, 1) if width == 3 else (0,)  # rsaber axes
                curves[key] = [clip.segments(first + c) for c in order]
            out.append({"start": round(start, 5), "length": round(min(length, clip.stop - clip.start), 5), "curves": curves})
        return out

    st = comp_of(ribbons, "MaterialPropertyBlockVectorAnimator")["_vector"]
    # The scale of the ribbons' parent applies to its axes, the ribbons are turned: lengths of their axes.
    parent_scale = [ribbons.tr["m_LocalScale"][c] for c in "xyz"]
    for i in index_under(renderer_nodes, ribbons):
        tr = renderer_nodes[i].tr
        q, own = [tr["m_LocalRotation"][c] for c in "xyzw"], [tr["m_LocalScale"][c] for c in "xyz"]
        axes = [helpers["qrot"](q, e) for e in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))]
        lengths = [own[k] * math.sqrt(sum((parent_scale[c] * axes[k][c]) ** 2 for c in range(3))) for k in range(3)]
        renderers[i]["scale"] = [round(lengths[k], 5) for k in (0, 2, 1)]

    shard_node = child(wrapper, "ShardParticles")
    shards = _particles(scene, shard_node, _windows(tracks, "ParticleControlTrack"), helpers, pack_dir)
    if shards is not None:
        anim, rel = anim_of(shards.pop("node"))
        shards.update(helpers["rs_trs"](rel))
        shards["anim"] = anim
    scale_wrapper = info["scale_wrapper"]
    character_anim, rel = anim_of(scale_wrapper)
    effect = info["effect"]
    entry = {
        "event": 40, "ahead": round(effect["_animationStartAheadTime"], 5), "duration": round(duration, 5),
        "appear_end": round(controller["_appearAnimationEndTime"], 5), "disappear_start": round(controller["_disappearAnimationStartTime"], 5),
        "z_offset": round(avoidance["_zOffset"], 5), "y_offset": round(avoidance["_yOffset"], 5), "gravity": [round(avoidance["_gravity"][c], 5) for c in "xy"],
        "root": anim_of(root)[0], "wrapper": anim_of(wrapper)[0], "platform": anim_of(info["platform"])[0], "character": character_anim,
        "character_trs": helpers["rs_trs"](rel), "character_on": _windows(tracks, "CharacterActivationTrack")[0],
        "light": comp_of(child(child(scale_wrapper.parent, "PropertyBlockAnimators"), "RimLightColorSetter"), "InstancedMaterialLightWithId")["_ID"],
        "platform_renderers": index_under(renderer_nodes, info["platform"]), "platform_on": _windows(tracks, "FlyingPlatformActivationTrack"),
        "ribbon_renderers": index_under(renderer_nodes, ribbons), "ribbon_on": _windows(tracks, "CharacterRibbonsActivationTrack"),
        "ribbon_st": [round(st[c], 5) for c in "xyzw"], "ribbon_clips": track_curves("CharacterRibbonsAnimationTrack"),
        "laser": index_under(tube_nodes, laser), "floor": index_under(sprite_nodes, floor),
        "clips": track_curves("PillarAnimationTrack"),
    }
    if shards is not None:
        entry["shards"] = shards

    index = _export_characters(scene, bs_dir, pack_dir, helpers)
    if index is None:
        return None
    entry["file"] = index
    return entry


def _export_characters(scene, bs_dir, pack_dir, helpers):
    model = next(comp for n in scene.nodes for name, comp in n.comps if name == "BTSCharacterDataModel")
    path = os.path.join(bs_dir, "Beat Saber_Data", "StreamingAssets", "aa", "catalog.json")
    if not os.path.exists(path):
        print("  Characters skipped: {} not found".format(path))
        return None
    with open(path) as f:
        guids = catalog_paths(json.load(f))

    # Assets of the bundle by path and name.
    assets = {}
    for sf in scene.env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_ASSETBUNDLE:
                continue
            for name, info in first_second(sf.read(path_id)["m_Container"]):
                if "environments.bts" in name.lower():
                    assets.setdefault(name.lower(), []).append((sf, info["asset"]))

    out = _Bin()
    meshes, materials, textures, clips = [], [], [], []
    mesh_index, material_index, texture_index, clip_index = {}, {}, {}, {}
    key_of = lambda obj: (obj["__file"].name, obj["__path_id"])

    def add_texture(tex):
        key = key_of(tex)
        if key not in texture_index:
            data = helpers["texture_data"](scene.env, tex)
            mips = tex["m_MipCount"]
            size = sum(max(1, (TEXTURE_SIZE >> m) // 4) ** 2 * 16 for m in range(mips))
            if (tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]) != (TEXTURE_SIZE, TEXTURE_SIZE, FORMAT_BC7) or mips != 10 or len(data) < size:
                raise ValueError("Texture {} has an unexpected format".format(tex["m_Name"]))
            texture_index[key] = len(textures)
            textures.append(out.add(data[:size]))
        return texture_index[key]

    def add_material(mat):
        key = key_of(mat)
        if key not in material_index:
            sp = mat["m_SavedProperties"]
            floats, colors, texs = (dict(first_second(sp[k])) for k in ("m_Floats", "m_Colors", "m_TexEnvs"))
            keywords = set(helpers["material_keywords"](mat))
            wanted = {"DIFFUSE", "DIFFUSE_TEXTURE", "FOG", "METAL_SMOOTHNESS_TEXTURE", "MULTIPLY_REFLECTIONS", "OCCLUSION", "PRIVATE_POINT_LIGHT", "SPECULAR", "_RIMLIGHT_ADDITIVE"}
            if scene.shader_name(mat) != "Custom/SimpleLit" or keywords != wanted:
                raise ValueError("Material {} has unexpected features".format(mat["m_Name"]))
            for name in ("_DiffuseTexture", "_DirtTex"):
                t = texs[name]
                if (t["m_Scale"]["x"], t["m_Scale"]["y"], t["m_Offset"]["x"], t["m_Offset"]["y"]) != (1.0, 1.0, 0.0, 0.0):
                    raise ValueError("Material {} has scaled textures".format(mat["m_Name"]))
            r = lambda name: round(floats[name], 5)
            c = lambda name, k="rgb": [round(colors[name][i], 5) for i in k]
            tex = lambda name: add_texture(mat["__file"].deref(texs[name]["m_Texture"]))
            material_index[key] = len(materials)
            p = colors["_PrivatePointLightPosition"]
            materials.append({
                "diffuse": tex("_DiffuseTexture"), "occlusion": tex("_DirtTex"), "occlusion_intensity": r("_OcclusionIntensity"),
                "color": [round(helpers["srgb_to_linear"](v), 5) for v in c("_Color")],
                "smoothness": r("_Smoothness"), "metallic": r("_Metallic"), "specular": r("_SpecularIntensity"),
                "ambient": [round(max(floats["_AmbientMultiplier"] * v, floats["_AmbientMinimalValue"]), 5) for v in c("_NominalDiffuseLevel")],
                "point": [round(v, 5) for v in (p["r"], p["b"], p["g"])],  # rsaber axes
                "point_color": [round(v * floats["_PrivatePointLightIntensity"], 5) for v in c("_PrivatePointLightColor")],  # HDR: linear
                "rim_bloom": r("_RimLightBloomIntensity"), "fog": [r("_FogStartOffset"), r("_FogScale")],
            })
        return material_index[key]

    prefabs = []
    for ref in model["_prefabsWithIds"]:
        asset_path = guids.get(ref["_prefabAssetReference"]["m_AssetGUID"], "").lower()
        if asset_path not in assets:
            print("  Character {} not found".format(ref["_id"]))
            continue
        sf, ptr = assets[asset_path][0]
        go = sf.deref(ptr)
        components = [sf.deref(c["component"]) for c in go["m_Component"]]
        top = next(c for c in components if c["__class_id"] == CLASS_TRANSFORM)
        switcher = next(c for c in components if "_rendererMaterialsPairs" in c)
        character = next(c for c in components if "_characterName" in c)
        animator = sf.deref(character["_animator"])
        # Alternative materials: (path id of the renderer, material index) -> material.
        alternatives = {(p["_renderer"]["m_PathID"], m["materialIndex"]): m for p in switcher["_rendererMaterialsPairs"] for m in p["_materialPairs"]}

        nodes, by_transform, skins = [], {}, []

        def walk(tr, parent, path):
            # path: below the animator, None above it.
            game_object = sf.deref(tr["m_GameObject"])
            if game_object["__path_id"] == animator["m_GameObject"]["m_PathID"]:
                path = ""
            p, q, s = tr["m_LocalPosition"], tr["m_LocalRotation"], tr["m_LocalScale"]
            node = len(nodes)
            by_transform[tr["__path_id"]] = node
            nodes.append([parent, curve_hash(path) if path is not None else 0] + [round(v[c], 7) for v, cs in ((p, "xyz"), (q, "xyzw"), (s, "xyz")) for c in cs])
            for c in game_object["m_Component"]:
                comp = sf.deref(c["component"])
                if comp["__class_id"] == CLASS_SKINNED_RENDERER and game_object["m_IsActive"] and comp.get("m_Enabled", 1):
                    skins.append(comp)
            for c in tr["m_Children"]:
                ch = sf.deref(c)
                name = sf.deref(ch["m_GameObject"])["m_Name"]
                walk(ch, node, None if path is None else name if path == "" else path + "/" + name)

        walk(top, -1, None)
        renderers = []
        for skin in skins:
            mesh = sf.deref(skin["m_Mesh"])
            key = key_of(mesh)
            if key not in mesh_index:
                mesh_index[key] = len(meshes)
                meshes.append(_skinned_mesh(mesh, helpers, out))
            mats = []
            for slot, m in enumerate(skin["m_Materials"][:len(mesh["m_SubMeshes"])]):
                pair = alternatives.get((skin["__path_id"], slot))
                mat = add_material(sf.deref(pair["defaultMaterial"] if pair else m))
                mats.append([mat, add_material(sf.deref(pair["alternativeMaterial"])) if pair else mat])
            renderers.append({"mesh": mesh_index[key], "bones": [by_transform[b["m_PathID"]] for b in skin["m_Bones"]], "materials": mats})
        prefabs.append({"id": ref["_id"], "nodes": nodes, "renderers": renderers})

    clip_ids = []
    for ref in model["_animationClipsWithIds"]:
        r = ref["_animationClipAssetReference"]
        clip = None
        for sf, ptr in assets.get(guids.get(r["m_AssetGUID"], "").lower(), []):
            o = sf.objects.get(ptr["m_PathID"]) if ptr["m_FileID"] == 0 else None
            if o is not None and o.class_id == CLASS_ANIMATION_CLIP:
                c = sf.read(ptr["m_PathID"])
                if c["m_Name"] == r["m_SubObjectName"]:
                    clip = c
        if clip is None:
            print("  Animation {} ({}) not found".format(ref["_id"], r["m_SubObjectName"]))
            continue
        key = key_of(clip)
        if key not in clip_index:
            clip_index[key] = len(clips)
            clips.append(_clip_entry(Clip(clip), out))
        clip_ids.append([ref["_id"], clip_index[key]])

    index = {"meshes": meshes, "materials": materials, "textures": textures, "texture_size": TEXTURE_SIZE, "prefabs": prefabs, "clips": clips, "clip_ids": clip_ids, "size": len(out.data)}
    with open(os.path.join(pack_dir, "characters.bin"), "wb") as f:
        f.write(out.data)
    with open(os.path.join(pack_dir, "characters.json"), "w") as f:
        json.dump(index, f)
    print("  Characters: {} prefabs, {} meshes, {} materials, {} textures, {} clips, {:.1f} MB".format(
        len(prefabs), len(meshes), len(materials), len(textures), len(clips), len(out.data) / 1e6))
    return "characters.json"
