#!/usr/bin/env python3
"""Import Beat Saber environments for rsaber from YOUR OWN Beat Saber installation.

Bring your own assets: this tool and rsaber don't contain any Beat Saber data.
The environment geometry and light setup is read from the local Beat Saber
installation and written to an rsaber environment pack (env.json + env.bin),
which is meant for personal use only. Don't redistribute the generated packs.

Usage:
    python3 bs_env_import.py "<Beat Saber dir>" <output dir> [EnvironmentName ...]
    python3 bs_env_import.py "<Beat Saber dir>" --list

Example:
    python3 bs_env_import.py "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Beat Saber" environments InterscopeEnvironment

The output dir is e.g. "environments" next to the rsaber executable.
No third party Python packages are needed.
"""

import argparse
import glob
import json
import math
import os
import re
import struct
import sys
import time
import wave

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import bts_characters  # noqa: E402
import crunch  # noqa: E402
import env_video  # noqa: E402
from unityreader import Environment, decode_mesh, get_reference  # noqa: E402

FORMAT = 1

DEFAULT_ENVS = [
    # Classic lighting (basic events)
    "DefaultEnvironment", "OriginsEnvironment", "TriangleEnvironment", "NiceEnvironment", "BigMirrorEnvironment",
    "DragonsEnvironment", "KDAEnvironment", "MonstercatEnvironment", "CrabRaveEnvironment", "PanicEnvironment",
    "RocketEnvironment", "GreenDayEnvironment", "GreenDayGrenadeEnvironment", "TimbalandEnvironment", "FitBeatEnvironment",
    "LinkinParkEnvironment", "BTSEnvironment", "KaleidoscopeEnvironment", "InterscopeEnvironment", "SkrillexEnvironment",
    "BillieEnvironment", "HalloweenEnvironment", "Halloween2Environment", "GagaEnvironment", "GlassDesertEnvironment",
    # Light groups (event boxes)
    "WeaveEnvironment", "PyroEnvironment", "EDMEnvironment", "TheSecondEnvironment", "LizzoEnvironment",
    "TheWeekndEnvironment", "RockMixtapeEnvironment", "Dragons2Environment", "Panic2Environment", "QueenEnvironment",
    "LinkinPark2Environment", "TheRollingStonesEnvironment", "LatticeEnvironment", "DaftPunkEnvironment", "HipHopEnvironment",
    "ColliderEnvironment", "BritneyEnvironment", "Monstercat2Environment", "MetallicaEnvironment", "ColdplayEnvironment",
    "HipHopMixtape2Environment", "ProdigyEnvironment", "Halloween2026Environment", "GridEnvironment", "PrismEnvironment",
]

# Scene name -> bundle name prefix, if they differ.
# Scene name -> bundle prefix, for scenes whose bundle is named differently.
SCENE_ALIASES = {
    "DefaultEnvironment": "thefirstenvironment",
    "GreenDayGrenadeEnvironment": "greendayenvironment",
    "Halloween2Environment": "halloweenenvironment",
}

COLOR_SO_NAMES = {
    "EnvironmentColor0": "env0",
    "EnvironmentColor1": "env1",
    "EnvironmentColorW": "envw",
    "EnvironmentColor0Boost": "env0_boost",
    "EnvironmentColor1Boost": "env1_boost",
    "EnvironmentColorWBoost": "envw_boost",
}

SKIP_SHADERS = {
    "Custom/SetDepthOnly",
    "Custom/TransparentNeonLight",
    "Custom/Parametric3SliceSprite",
    "Custom/ParametricBoxFakeGlow",
    "Custom/UnlitSpectrogram",
}

# Shaders of meshes which glow in the color of a light (additive), only imported if a light
# colors them. Soft glow quads (names below) are left out, the light tubes have a glow.
EMISSIVE_SHADERS = {
    "Custom/CustomParticles",
    "Custom/TransparentNeonLight",
    "Custom/SimpleLightning",
}
GLOW_NAMES = ("glow", "flare", "bloom", "halo")

# Components which mark a game object (and its children) as not static geometry.
SKIP_SUBTREE_COMPONENTS = {
    "CoreGameHUDController",
    "GameEnergyUIPanel",
}

# Shaders of the spectrograms (Spectrogram component, see spectrogram_renderers()).
SPECTROGRAM_SHADERS = {"Custom/Spectrogram"}

SKIP_OBJECT_COMPONENTS = {
    "ParametricBoxController",
    "Parametric3SliceSpriteController",
    "DisableWhenMirrorIsEnabled",
    "RectangleFakeGlow",
}

CLASS_GAMEOBJECT = 1
CLASS_TRANSFORM = 4
CLASS_MESHRENDERER = 23
CLASS_MESHFILTER = 33
CLASS_CUBEMAP = 89
CLASS_MONOBEHAVIOUR = 114
CLASS_PARTICLESYSTEMRENDERER = 199
CLASS_SPRITERENDERER = 212
CLASS_CANVAS = 223
CLASS_RECTTRANSFORM = 224
CLASS_ASSETBUNDLE = 142


# --- Math (Unity space: x right, y up, z forward, left-handed) ----------------

def qmul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def qrot(q, v):
    x, y, z, w = q
    vx, vy, vz = v
    tx = 2 * (y * vz - z * vy)
    ty = 2 * (z * vx - x * vz)
    tz = 2 * (x * vy - y * vx)
    return (
        vx + w * tx + (y * tz - z * ty),
        vy + w * ty + (z * tx - x * tz),
        vz + w * tz + (x * ty - y * tx),
    )


def qinv(q):
    return (-q[0], -q[1], -q[2], q[3])


def vadd(a, b):
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def vsub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def vmul(a, b):
    return (a[0] * b[0], a[1] * b[1], a[2] * b[2])


def vscale(a, s):
    return (a[0] * s, a[1] * s, a[2] * s)


def vdot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def vlen(a):
    return math.sqrt(vdot(a, a))


def qnorm(q):
    n = math.sqrt(sum(c * c for c in q)) or 1.0
    return tuple(c / n for c in q)


# Conversion to rsaber space (x right, y forward, z up, right-handed).

def to_rs_v(v):
    return [round(v[0], 5), round(v[2], 5), round(v[1], 5)]


def to_rs_q(q):
    q = qnorm(q)
    return [round(-q[0], 6), round(-q[2], 6), round(-q[1], 6), round(q[3], 6)]


def to_rs_s(s):
    return [round(s[0], 5), round(s[2], 5), round(s[1], 5)]


def seg_dist(p, a, b):
    ab = vsub(b, a)
    t = vdot(vsub(p, a), ab) / max(vdot(ab, ab), 1e-9)
    t = min(1.0, max(0.0, t))
    return vlen(vsub(p, vadd(a, vscale(ab, t))))


def vec3(d):
    return (d["x"], d["y"], d["z"])


def quat(d):
    return (d["x"], d["y"], d["z"], d["w"])


def rgb(d):
    return [round(d["r"], 5), round(d["g"], 5), round(d["b"], 5)]


# --- Scene -------------------------------------------------------------------

class Node:
    __slots__ = ("go", "tr", "name", "pos", "rot", "scale", "active", "parent", "comps", "children")


class Scene:
    def __init__(self, env, sf):
        self.env = env
        self.sf = sf
        self.nodes = []
        self.by_transform = {}  # (file name, path id) -> Node
        self.by_go = {}
        self.shader_names = {}

        for path_id, o in sf.objects.items():
            if o.class_id in (CLASS_TRANSFORM, CLASS_RECTTRANSFORM):
                tr = sf.read(path_id)
                if tr["m_Father"]["m_PathID"] == 0:
                    self._walk(tr, None, (0, 0, 0), (0, 0, 0, 1), (1, 1, 1), True, 0)

    def cls(self, mb):
        ms = mb["__file"].deref(mb.get("m_Script"))
        if ms is not None and ms.get("m_ClassName"):
            return ms["m_ClassName"]
        if "_width" in mb and "_length" in mb and "_center" in mb:
            return "TubeBloomPrePassLight"
        return "?"

    def _walk(self, tr, parent, ppos, prot, pscale, pactive, depth):
        f = tr["__file"]
        go = f.deref(tr["m_GameObject"])
        if go is None:
            return

        lpos = vec3(tr["m_LocalPosition"])
        lrot = quat(tr["m_LocalRotation"])
        lscale = vec3(tr["m_LocalScale"])

        n = Node()
        n.go = go
        n.tr = tr
        n.name = go["m_Name"]
        n.pos = vadd(ppos, qrot(prot, vmul(pscale, lpos)))
        n.rot = qnorm(qmul(prot, lrot))
        n.scale = vmul(pscale, lscale)
        # The scene root is activated by Beat Saber at runtime.
        n.active = pactive and (go["m_IsActive"] or depth == 0)
        n.parent = parent
        n.children = []
        n.comps = []

        gf = go["__file"]
        for c in go["m_Component"]:
            comp = gf.deref(c["component"])
            if comp is None:
                continue
            cid = comp["__class_id"]
            name = self.cls(comp) if cid == CLASS_MONOBEHAVIOUR else cid
            n.comps.append((name, comp))

        self.nodes.append(n)
        self.by_transform[(f.name, tr["__path_id"])] = n
        self.by_go[(gf.name, go["__path_id"])] = n
        if parent is not None:
            parent.children.append(n)

        for ch in tr["m_Children"]:
            ctr = f.deref(ch)
            if ctr is not None:
                self._walk(ctr, n, n.pos, n.rot, n.scale, n.active, depth + 1)

    def node_of_pptr(self, owner, pptr):
        """Node of a PPtr to a Transform, GameObject or Component."""
        obj = owner["__file"].deref(pptr)
        if obj is None:
            return None
        cid = obj["__class_id"]
        if cid in (CLASS_TRANSFORM, CLASS_RECTTRANSFORM):
            return self.by_transform.get((obj["__file"].name, obj["__path_id"]))
        if cid == CLASS_GAMEOBJECT:
            return self.by_go.get((obj["__file"].name, obj["__path_id"]))
        go = obj["__file"].deref(obj.get("m_GameObject"))
        if go is None:
            return None
        return self.by_go.get((go["__file"].name, go["__path_id"]))

    def shader_name(self, mat):
        key = (mat["__file"].name, mat["m_Shader"]["m_PathID"])
        if key not in self.shader_names:
            name = ""
            try:
                sh = mat["__file"].deref(mat["m_Shader"])
                if sh:
                    name = sh.get("m_ParsedForm", {}).get("m_Name", "") or sh.get("m_Name", "")
            except Exception:
                pass
            self.shader_names[key] = name
        return self.shader_names[key]


def is_under(node, pred):
    while node is not None:
        if pred(node):
            return True
        node = node.parent
    return False


def has_comp(node, names):
    return any(name in names for name, _ in node.comps)


def spectrogram_renderers(scene):
    """Mesh renderers driven by a Spectrogram component (Beat Saber: Spectrogram._meshRenderers,
    the 64 values of BasicSpectrogramData as the float array _SpectrogramData) or a
    SpectrogramRow (one value, _dataIndex): (file name, path id) -> data index (-1: array)."""
    res = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name not in ("Spectrogram", "SpectrogramRow") or not comp.get("m_Enabled", 1):
                continue
            index = -1 if name == "Spectrogram" else int(comp.get("_dataIndex", 0))
            for pptr in comp.get("_meshRenderers", []):
                r = comp["__file"].deref(pptr)
                if r is not None:
                    res[(r["__file"].name, r["__path_id"])] = index
    return res


def mat_props(mat, kind):
    res = {}
    for p in mat["m_SavedProperties"][kind]:
        res[p["first"]] = p["second"]
    return res


# --- Import ------------------------------------------------------------------

def find_bundle_dir(bs_dir):
    cands = glob.glob(os.path.join(bs_dir, "Beat Saber_Data", "StreamingAssets", "aa", "*"))
    cands = [c for c in cands if os.path.isdir(c) and glob.glob(os.path.join(c, "*_scenes_all_*.bundle"))]
    if not cands:
        raise SystemExit("Beat Saber bundles not found below {}".format(bs_dir))
    return cands[0]


def find_bundle(bundle_dir, prefix, kind):
    res = glob.glob(os.path.join(bundle_dir, "{}_{}_all_*.bundle".format(prefix, kind)))
    return res[0] if res else None


def scene_bundles(bundle_dir):
    """Map scene name -> bundle prefix by looking at the bundle file names."""
    res = {}
    for path in glob.glob(os.path.join(bundle_dir, "*environment_scenes_all_*.bundle")):
        prefix = os.path.basename(path).split("_scenes_all_")[0]
        res[prefix] = path
    return res


def color_ref(scene, owner, pptr):
    """Resolve a ColorSO reference to {"base": name, "mul": [r, g, b, a]} or {"color": [...]}."""
    so = owner["__file"].deref(pptr)
    if so is None:
        return None
    mul = [1.0, 1.0, 1.0, 1.0]
    if "_baseColor" in so:
        m = so.get("_multiplierColor")
        if m:
            mul = [m["r"], m["g"], m["b"], m["a"]]
        so = so["__file"].deref(so["_baseColor"])
        if so is None:
            return None
    name = so.get("m_Name", "")
    if name in COLOR_SO_NAMES:
        return {"base": COLOR_SO_NAMES[name], "mul": [round(x, 5) for x in mul]}
    c = so.get("_color")
    if c:
        return {"color": [round(c["r"] * mul[0], 5), round(c["g"] * mul[1], 5), round(c["b"] * mul[2], 5)], "mul": [1, 1, 1, round(c["a"] * mul[3], 5)]}
    return None


def find_color_scheme(env, wanted_name=None):
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_MONOBEHAVIOUR:
                continue
            try:
                mb = sf.read(path_id)
            except Exception:
                continue
            if "_colorScheme" in mb and isinstance(mb["_colorScheme"], dict) and "_saberAColor" in mb["_colorScheme"]:
                if wanted_name and mb.get("m_Name") != wanted_name:
                    continue
                cs = mb["_colorScheme"]
                return {
                    "saber_a": rgb(cs["_saberAColor"]),
                    "saber_b": rgb(cs["_saberBColor"]),
                    "obstacle": rgb(cs["_obstaclesColor"]),
                    "env0": rgb(cs["_environmentColor0"]),
                    "env1": rgb(cs["_environmentColor1"]),
                    "envw": rgb(cs.get("_environmentColorW", cs["_environmentColor1"])),
                    "env0_boost": rgb(cs["_environmentColor0Boost"]),
                    "env1_boost": rgb(cs["_environmentColor1Boost"]),
                    "envw_boost": rgb(cs.get("_environmentColorWBoost", cs["_environmentColor1Boost"])),
                    "supports_boost": bool(cs.get("_supportsEnvironmentColorBoost", 0)),
                }
    return None


# EnvironmentInfoSO._environmentSizeData of the environment (floor, ceiling and track lane
# type). Beat Saber: EnvironmentSceneSetup.InstallBindings sets the global _TrackLaneYPosition
# to -100 for track lane type 0 and to 0 for type 1 (arcs are squeezed into 0.15..3 m then).
def find_env_size(env, serialized_name):
    found = None
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_MONOBEHAVIOUR:
                continue
            try:
                mb = sf.read(path_id)
            except Exception:
                continue
            size = mb.get("_environmentSizeData")
            if not isinstance(size, dict) or "_serializedName" not in mb:
                continue
            entry = {"floor_type": int(size.get("_floorType", 0)), "ceiling_type": int(size.get("_ceilingType", 0)), "track_lane_type": int(size.get("_trackLaneType", 0))}
            if mb.get("_serializedName") == serialized_name:
                return entry
            if found is None:
                found = entry
    return found


# Default colors of Beat Saber's default color scheme (from bsmg.wiki).
FALLBACK_COLORS = {
    "saber_a": [0.7843137, 0.07843138, 0.07843138],
    "saber_b": [0.1568627, 0.5568627, 0.8235294],
    "obstacle": [1.0, 0.1882353, 0.1882353],
    "env0": [0.85, 0.08499997, 0.08499997],
    "env1": [0.1882353, 0.675294, 1.0],
    "envw": [0.7254902, 0.7254902, 0.7254902],
    "env0_boost": [0.85, 0.08499997, 0.08499997],
    "env1_boost": [0.1882353, 0.675294, 1.0],
    "envw_boost": [0.7254902, 0.7254902, 0.7254902],
    "supports_boost": False,
}


# Unity's built-in Quad (see MeshStore.add_builtin_quad), as a stand-in mesh object.
BUILTIN_QUAD = {"m_Name": "Quad", "m_VertexData": {"m_VertexCount": 4},
                "m_LocalAABB": {"m_Center": {"x": 0, "y": 0, "z": 0}, "m_Extent": {"x": 0.5, "y": 0.5, "z": 0}}}


def builtin_mesh_id(owner, pptr):
    """Path id of a mesh in Unity's built-in resources ("Library/unity default resources"), or
    None."""
    if not pptr or not pptr.get("m_FileID"):
        return None
    externals = getattr(owner["__file"], "externals", None) or []
    index = pptr["m_FileID"] - 1
    if 0 <= index < len(externals):
        path = getattr(externals[index], "path", externals[index])
        if isinstance(path, str) and path.endswith("unity default resources"):
            return pptr.get("m_PathID")
    return None


def color_array_index(u, v, offset):
    """Entry of the color array of a vertex (Beat Saber COLOR_ARRAY: round_ne(uv1.x * 10 +
    uv1.y + _ColorsArrayOffset), the offset is added in the vertex shader)."""
    x = u * 10.0 + v + offset
    r = round(x)  # Python rounds half to even like round_ne.
    return int(r)


def color_array_renderers(scene):
    """ColorArrayLightWithIds: a color per light id in a material array (_ColorsArray), the
    renderers of its i-th MaterialPropertyBlockController get the offset i * (lights /
    controllers) (SetColorArrayOffsetToMaterialPropertyBlocks). Returns {(file, path id of the
    renderer): (offset, [light id per entry])}."""
    out = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "ColorArrayLightWithIds":
                continue
            ids = [e.get("_lightId", -1) for e in comp.get("_colorArrayLightWithIds", [])]
            ctrls = comp.get("_materialPropertyBlockControllers", [])
            if not ids or not ctrls:
                continue
            step = len(ids) // len(ctrls)
            for i, pptr in enumerate(ctrls):
                ctrl = comp["__file"].deref(pptr)
                if ctrl is None:
                    continue
                for rp in ctrl.get("_renderers", []):
                    r = ctrl["__file"].deref(rp)
                    if r is not None:
                        out[(r["__file"].name, r["__path_id"])] = (i * step, ids)
    return out


def property_block_floats(scene, names):
    """Values of the float properties names set by a MaterialPropertyValuesSetter: {(file, path id of
    the renderer): {name: value}}."""
    out = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "MaterialPropertyValuesSetter":
                continue
            values = {e["_propertyName"]: float(e["value"]) for e in comp.get("_floats") or [] if e.get("_propertyName") in names}
            ctrl = comp["__file"].deref(comp.get("_materialPropertyBlockController")) if values else None
            for rp in (ctrl or {}).get("_renderers", []):
                r = ctrl["__file"].deref(rp)
                if r is not None:
                    out.setdefault((r["__file"].name, r["__path_id"]), {}).update(values)
    return out


def mesh_packing_ids(scene):
    """_MeshPackingId of the renderers set by a MaterialPropertyValuesSetter (as float or int):
    {(file, path id of the renderer): id}."""
    out = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "MaterialPropertyValuesSetter":
                continue
            value = next((e.get("value") for key in ("_floats", "_ints") for e in comp.get(key) or [] if e.get("_propertyName") == "_MeshPackingId"), None)
            ctrl = comp["__file"].deref(comp.get("_materialPropertyBlockController")) if value is not None else None
            for rp in (ctrl or {}).get("_renderers", []):
                r = ctrl["__file"].deref(rp)
                if r is not None:
                    out[(r["__file"].name, r["__path_id"])] = float(value)
    return out


def sub_mesh(m, tris):
    """Decoded mesh with the triangles tris (vertex indices) only."""
    remap = {}
    sub_idx = [remap.setdefault(i, len(remap)) for i in tris]
    order = sorted(remap, key=remap.get)
    sub = {"positions": [m["positions"][i] for i in order], "normals": None, "submeshes": [sub_idx]}
    for name in ("normals", "uv0", "uv1", "colors"):
        if m.get(name):
            sub[name] = [m[name][i] for i in order]
    return sub


class MeshStore:
    def __init__(self):
        self.meshes = []
        self.index = {}
        self.vertices = bytearray()
        self.vertex_ext = bytearray()  # uv0, uv1 (lightmap), color (RGBA8) per vertex
        self.indices = bytearray()
        self.vertex_count = 0
        self.index_count = 0

    def add_builtin_quad(self):
        """Unity's built-in Quad mesh ("Library/unity default resources", path id 10210): 1 x 1
        in the xy plane facing -z, uv 0..1 (e.g. HipHop's boombox decals)."""
        key = ("unity default resources", 10210)
        if key in self.index:
            return self.index[key]
        m = {"positions": [(-0.5, -0.5, 0.0), (0.5, -0.5, 0.0), (-0.5, 0.5, 0.0), (0.5, 0.5, 0.0)],
             "normals": [(0.0, 0.0, -1.0)] * 4,
             "uv0": [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)],
             "submeshes": [[0, 2, 3, 0, 3, 1]]}  # Clockwise seen from -z (Unity's front faces).
        return self._add(key, m, BUILTIN_QUAD)

    def add(self, mesh_obj):
        key = (mesh_obj["__file"].name, mesh_obj["__path_id"])
        if key in self.index:
            return self.index[key]
        return self._add(key, decode_mesh(mesh_obj, mesh_obj["__file"]), mesh_obj)

    def add_packed(self, mesh_obj, packing_id):
        """Part of a mesh with several packed parts (MESH_PACKING, disassembled SimpleLit vertex
        shader): the vertices with |uv1.y - _MeshPackingId| > 0.1 collapse to the origin, so only
        the triangles of the part are visible. Unity: without UV1 the shader gets UV0."""
        key = (mesh_obj["__file"].name, mesh_obj["__path_id"], "packed", packing_id)
        if key in self.index:
            return self.index[key]
        m = decode_mesh(mesh_obj, mesh_obj["__file"])
        uv = m.get("uv1") or m.get("uv0")
        if not uv:
            return self.add(mesh_obj)
        idx = [i for sub in m["submeshes"] for i in sub]
        tris = [i for t in range(0, len(idx) - 2, 3) if all(abs(uv[i][1] - packing_id) <= 0.1 for i in idx[t:t + 3]) for i in idx[t:t + 3]]
        if not tris:
            self.index[key] = None
            return None
        return self._add(key, sub_mesh(m, tris), mesh_obj)

    def add_color_array_parts(self, mesh_obj, offset):
        """Parts of a mesh by the entry of a color array (Beat Saber COLOR_ARRAY, disassembled
        Custom/CustomParticles: index = round(uv1.x * 10 + uv1.y + _ColorsArrayOffset)), each
        with its own vertices. Returns {entry index: mesh index}."""
        key = (mesh_obj["__file"].name, mesh_obj["__path_id"], "color_array", offset)
        if key in self.index:
            return self.index[key]
        m = decode_mesh(mesh_obj, mesh_obj["__file"])
        uv1 = m.get("uv1")
        parts = {}
        if uv1:
            idx = [i for sub in m["submeshes"] for i in sub]
            for t in range(0, len(idx) - 2, 3):
                tri = idx[t:t + 3]
                u = uv1[tri[0]]
                entry = color_array_index(u[0], u[1], offset)
                parts.setdefault(entry, []).extend(tri)
        result = {}
        for entry, tris in sorted(parts.items()):
            result[entry] = self._add(key + (entry,), sub_mesh(m, tris), mesh_obj)
        self.index[key] = result
        return result

    def add_spectro_parts(self, mesh_obj, offset, fog, mask_strength):
        """Parts of a mesh with a color array and SPECTROGRAM_COLOR, four array entries each (see
        pn_spectro.wgsl): uv1 = uv2 (spectrogram index / 63, threshold), color.r = the entry in
        the part, normal = fog height offset, fog height scale (0: no fog), mask strength.
        Returns [(mesh index, [array entries])]."""
        key = (mesh_obj["__file"].name, mesh_obj["__path_id"], "spectro", offset, tuple(fog), mask_strength)
        if key in self.index:
            return self.index[key]
        m = decode_mesh(mesh_obj, mesh_obj["__file"])
        result = []
        uv1, uv2 = m.get("uv1"), m.get("uv2")
        if uv1 and uv2:
            entries = {}
            idx = [i for sub in m["submeshes"] for i in sub]
            for t in range(0, len(idx) - 2, 3):
                tri = idx[t:t + 3]
                entries.setdefault(color_array_index(uv1[tri[0]][0], uv1[tri[0]][1], offset), []).append(tri)
            order = sorted(entries)
            for start in range(0, len(order), 4):
                part = order[start:start + 4]
                remap, tris = {}, []
                for local, entry in enumerate(part):
                    for tri in entries[entry]:
                        tris += [remap.setdefault((i, local), len(remap)) for i in tri]
                verts = sorted(remap, key=remap.get)
                sub = {
                    "positions": [m["positions"][i] for i, _ in verts],
                    "normals": [(fog[0], mask_strength, fog[1])] * len(verts),  # Written as x, z, y.
                    "uv0": [m["uv0"][i] for i, _ in verts] if m.get("uv0") else None,
                    "uv1": [uv2[i] for i, _ in verts],
                    "colors": [(local / 255.0, 1.0, 1.0, 1.0) for _, local in verts],
                    "submeshes": [tris],
                }
                result.append((self._add(key + (start,), sub, mesh_obj), part))
        self.index[key] = result
        return result

    def add_spectro_glow(self, mesh_obj, strength_axes):
        """Mesh of a glow with SPATIAL_DISPLACEMENT by a white texture and _SPECTROGRAM_FULL (see
        glow_entry): the normal is the movement of the vertex by the value 1 (normalized(tangent +
        cross(tangent, normal) + normal) * _DisplacementAxes * _DisplacementStrength), uv1 = uv2
        (x: coordinate in the spectrogram). None without normals and tangents."""
        key = (mesh_obj["__file"].name, mesh_obj["__path_id"], "spectro_glow", tuple(strength_axes))
        if key in self.index:
            return self.index[key]
        m = decode_mesh(mesh_obj, mesh_obj["__file"])
        if not (m["normals"] and m["tangents"] and m["uv2"]):
            self.index[key] = None
            return None
        moves = []
        for n, t in zip(m["normals"], m["tangents"]):
            b = (t[1] * n[2] - t[2] * n[1], t[2] * n[0] - t[0] * n[2], t[0] * n[1] - t[1] * n[0])
            d = tuple(t[k] + b[k] + n[k] for k in range(3))
            length = vlen(d) or 1.0
            moves.append(tuple(d[k] / length * strength_axes[k] for k in range(3)))
        return self._add(key, dict(m, normals=moves, uv1=m["uv2"]), mesh_obj)

    def _add(self, key, m, mesh_obj):
        pos = m["positions"]
        nrm = m["normals"]
        if not pos or len(pos) > 65535:
            self.index[key] = None
            return None

        idx = []
        for sub in m["submeshes"]:
            idx += sub
        if not idx:
            self.index[key] = None
            return None

        uv0, uv1, colors = m.get("uv0"), m.get("uv1"), m.get("colors")
        for i, p in enumerate(pos):
            n = nrm[i] if nrm else (0.0, 1.0, 0.0)
            self.vertices += struct.pack("<6f", p[0], p[2], p[1], n[0], n[2], n[1])
            t0 = uv0[i] if uv0 else (0.0, 0.0)
            t1 = uv1[i] if uv1 else t0  # Unity: without UV1 the lightmap uses UV0.
            c = colors[i] if colors else (1.0, 1.0, 1.0, 1.0)
            c = tuple(c) + (1.0,) * (4 - len(c))
            self.vertex_ext += struct.pack("<4f4B", t0[0], t0[1], t1[0], t1[1], *(max(0, min(255, int(round(v * 255)))) for v in c[:4]))
        self.indices += struct.pack("<{}H".format(len(idx)), *idx)
        if len(idx) % 2:
            self.indices += struct.pack("<H", 0)  # Keep 4 byte alignment.

        aabb = mesh_obj.get("m_LocalAABB", {})
        entry = {
            "name": mesh_obj.get("m_Name", ""),
            "vertex_start": self.vertex_count,
            "vertex_count": len(pos),
            "index_start": self.index_count,
            "index_count": len(idx),
            "center": vec3(aabb["m_Center"]) if aabb else (0, 0, 0),
            "extent": vec3(aabb["m_Extent"]) if aabb else (0, 0, 0),
        }
        self.vertex_count += len(pos)
        self.index_count += len(idx) + (len(idx) % 2)
        self.meshes.append(entry)
        self.index[key] = len(self.meshes) - 1
        return self.index[key]


# --- Light groups (Beat Saber lighting with event boxes, "v3 lights") ---------

def compose(a, b):
    """Transform a (pos, rot, scale) followed by b, like Unity (lossy scale)."""
    return (vadd(a[0], qrot(a[1], vmul(a[2], b[0]))), qnorm(qmul(a[1], b[1])), vmul(a[2], b[2]))


IDENTITY = ((0, 0, 0), (0, 0, 0, 1), (1, 1, 1))


def local_of(node):
    tr = node.tr
    return (vec3(tr["m_LocalPosition"]), quat(tr["m_LocalRotation"]), vec3(tr["m_LocalScale"]))


def chain(top, node):
    """Composition of the local transforms below top (exclusive) down to node (inclusive)."""
    path = []
    while node is not None and node is not top:
        path.append(node)
        node = node.parent
    t = IDENTITY
    for n in reversed(path):
        t = compose(t, local_of(n))
    return t


def rs_trs(t):
    return {"pos": to_rs_v(t[0]), "rot": to_rs_q(t[1]), "scale": to_rs_s(t[2])}


# --- Legacy Animation clips --------------------------------------------------------

CLASS_ANIMATION = 111
ANIM_WRAP = {0: "once", 1: "once", 2: "loop", 4: "pingpong", 8: "clamp"}


def _curve_eval(keys, t, comp):
    """Unity AnimationCurve.Evaluate (Hermite, non-weighted) of one component of a curve."""
    def val(k):
        v = k["value"]
        return v[comp] if isinstance(v, dict) else v

    def slope(k, name):
        v = k[name]
        return v[comp] if isinstance(v, dict) else v

    if not keys:
        return None
    if t <= keys[0]["time"]:
        return val(keys[0])
    if t >= keys[-1]["time"]:
        return val(keys[-1])
    for k0, k1 in zip(keys, keys[1:]):
        if k0["time"] <= t <= k1["time"]:
            dt = k1["time"] - k0["time"]
            if dt <= 1e-9:
                return val(k1)
            m0, m1 = slope(k0, "outSlope"), slope(k1, "inSlope")
            if math.isinf(m0) or math.isinf(m1) or math.isnan(m0) or math.isnan(m1):
                return val(k0)  # Stepped key.
            x = (t - k0["time"]) / dt
            x2, x3 = x * x, x * x * x
            return ((2 * x3 - 3 * x2 + 1) * val(k0) + (x3 - 2 * x2 + x) * m0 * dt
                    + (-2 * x3 + 3 * x2) * val(k1) + (x3 - x2) * m1 * dt)
    return val(keys[-1])


def _find_path(node, path):
    n = node
    for part in [p for p in (path or "").split("/") if p]:
        n = next((c for c in n.children if c.name == part), None)
        if n is None:
            return None
    return n


def collect_anim_clips(scene):
    """Legacy Animation clips of the active objects that play (m_PlayAutomatically, or started by
    RandomAnimationStartTime: a random normalized start time). Baked per animated transform at the
    sample rate of the clip, in rsaber space: [{"_node", "rate", "length", "wrap", "random",
    "pos"/"rot"/"scale": frames or missing}]."""
    random_anims = set()
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name == "RandomAnimationStartTime" and comp.get("m_Enabled", 1):
                a = comp["__file"].deref(comp.get("_animation"))
                if a is not None:
                    random_anims.add((a["__file"].name, a["__path_id"]))

    clips = []
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != CLASS_ANIMATION or not comp.get("m_Enabled", 1):
                continue
            key = (comp["__file"].name, comp["__path_id"])
            random = key in random_anims
            if not comp.get("m_PlayAutomatically", 0) and not random:
                continue
            clip = comp["__file"].deref(comp.get("m_Animation"))
            if clip is None or not clip.get("m_Legacy", 0) or clip.get("m_Compressed", 0):
                continue
            rate = float(clip.get("m_SampleRate", 60.0)) or 60.0
            wrap = comp.get("m_WrapMode", 0) or clip.get("m_WrapMode", 0)
            channels = {}  # id(target) -> (target, {"pos"|"rot"|"euler"|"scale": keys})
            length = 0.0
            for field, channel in (("m_PositionCurves", "pos"), ("m_RotationCurves", "rot"), ("m_EulerCurves", "euler"), ("m_ScaleCurves", "scale")):
                for c in clip.get(field, []):
                    keys = (c.get("curve") or {}).get("m_Curve", [])
                    if not keys:
                        continue
                    if any(k.get("weightedMode", 0) for k in keys):
                        print("  Animation clip {}: weighted keys not supported".format(clip.get("m_Name")))
                    target = _find_path(node, c.get("path"))
                    if target is None:
                        continue
                    channels.setdefault(id(target), (target, {}))[1][channel] = keys
                    length = max(length, keys[-1]["time"])
            if length <= 0.0:
                continue
            frames = int(round(length * rate)) + 1
            for target, curves in channels.values():
                lpos, lrot, lscale = local_of(target)
                entry = {"_node": target, "rate": round(rate, 5), "length": round(length, 6), "wrap": ANIM_WRAP.get(wrap, "loop"), "random": random}
                times = [min(i / rate, length) for i in range(frames)]
                if "pos" in curves:
                    entry["pos"] = [to_rs_v(tuple(_curve_eval(curves["pos"], t, c) for c in "xyz")) for t in times]
                if "rot" in curves:
                    entry["rot"] = [to_rs_q(tuple(_curve_eval(curves["rot"], t, c) for c in "xyzw")) for t in times]
                elif "euler" in curves:
                    entry["rot"] = [to_rs_q(_euler_q({c: _curve_eval(curves["euler"], t, c) for c in "xyz"})) for t in times]
                if "scale" in curves:
                    entry["scale"] = [to_rs_s(tuple(_curve_eval(curves["scale"], t, c) for c in "xyz")) for t in times]
                clips.append(entry)
    return clips


def fx_switch_nodes(scene):
    """Ids of the objects switched by float FX events (SwitchGameObjectEffectTarget,
    SwitchGameObjectArrayEffectTarget)."""
    ids = set()
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name == "SwitchGameObjectEffectTarget":
                ptrs = [comp.get("_gameObject01"), comp.get("_gameObject02")]
            elif name == "SwitchGameObjectArrayEffectTarget":
                ptrs = [o.get("gameObject") for o in comp.get("gameObjects", []) if isinstance(o, dict)]
            else:
                continue
            ids.update(id(sn) for sn in (scene.node_of_pptr(comp, ptr) for ptr in ptrs) if sn is not None)
    return ids


def export_light_groups(scene):
    """Light groups with their color, rotation and translation elements. Beat Saber sets the local
    rotation (rotation groups) and the local position (translation groups) of the element
    transforms directly, these transforms become animated nodes."""

    groups = {}  # group id -> entry (several LightGroup components can share a LightGroupSO)
    lg_by_path = {}
    # Objects switched on by float FX events (inactive in the scene): their groups work too.
    switch_nodes = fx_switch_nodes(scene)

    def live(node):
        return node.active or switch_active(node, switch_nodes)

    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "LightGroup":
                continue
            so = comp["__file"].deref(comp.get("_lightGroupSO"))
            if so is None:
                continue
            if so.get("_groupId", -1) in groups:
                lg_by_path[(comp["__file"].name, comp["__path_id"])] = groups[so["_groupId"]]
                continue
            count = so.get("_numberOfElements", 0)
            entry = {
                "id": so.get("_groupId", -1),
                "start_light_id": so.get("_startLightId", 0),
                "count": count,
                "color_count": count,
                "rotation_counts": [count, count, count],
                "translation_counts": [count, count, count],
                "color": False,
            }
            provider = get_reference(so, so.get("_countProvider"))
            if provider is not None and provider["type"].get("class"):
                counts = provider_counts(provider)
                if counts is None:
                    print("  Light group {}: count provider {} not supported: {}".format(entry["id"], provider["type"]["class"], json.dumps(provider["data"], default=str)[:300]))
                else:
                    entry.update(counts)
            if entry["id"] < 0:
                continue
            groups[entry["id"]] = entry
            lg_by_path[(comp["__file"].name, comp["__path_id"])] = entry

    def group_of_ptr(owner, ptr):
        comp = owner["__file"].deref(ptr)
        if comp is None:
            return None
        return lg_by_path.get((comp["__file"].name, comp["__path_id"]))

    anim_index = {}  # id(node) -> anim node index (assigned later)
    anim_order = []
    rotation_targets = []
    translation_targets = []

    def add_anim(node):
        if id(node) not in anim_index:
            anim_index[id(node)] = None
            anim_order.append(node)

    for node in scene.nodes:
        if not live(node):
            continue
        for name, comp in node.comps:
            if name == "LightColorGroup":
                g = group_of_ptr(comp, comp.get("_lightGroup"))
                if g is not None:
                    g["color"] = True
            elif name == "WhiteColorOrAlphaGroupEffectManager":
                # Color events with the manager's color, white stays white (Lizzo's rainbow).
                c = comp.get("_color") or {}
                for ptr in comp.get("_lightGroup", []):
                    g = group_of_ptr(comp, ptr)
                    if g is not None:
                        g["color"] = True
                        g["default_color"] = [round(c.get(k, 1.0), 5) for k in ("r", "g", "b", "a")]
            elif name == "LightRotationGroup":
                g = group_of_ptr(comp, comp.get("_lightGroup"))
                if g is None:
                    continue
                for axis, key in enumerate(("_xTransforms", "_yTransforms", "_zTransforms")):
                    mirror = bool(comp.get("_mirror" + "XYZ"[axis], 0))
                    for element, ptr in enumerate(comp.get(key, [])):
                        tn = scene.node_of_pptr(comp, ptr)
                        if tn is None:
                            continue
                        add_anim(tn)
                        rotation_targets.append({"group": g["id"], "element": element, "axis": axis, "_node": tn, "mirror": mirror})
            elif name == "LightTranslationGroup":
                g = group_of_ptr(comp, comp.get("_lightGroup"))
                if g is None:
                    continue
                lists = [comp.get(k, []) for k in ("_xTransforms", "_yTransforms", "_zTransforms")]
                for element in range(g["count"]):
                    for axis in range(3):
                        if element >= len(lists[axis]):
                            continue
                        tn = scene.node_of_pptr(comp, lists[axis][element])
                        if tn is None:
                            continue
                        c = "xyz"[axis]
                        limits = comp.get("_{}TranslationLimits".format(c), {"x": -1.0, "y": 1.0})
                        dist = comp.get("_{}DistributionLimits".format(c), {"x": -1.0, "y": 1.0})
                        add_anim(tn)
                        translation_targets.append({
                            "group": g["id"], "element": element, "axis": axis, "_node": tn,
                            "mirror": bool(comp.get("_mirror" + c.upper(), 0)),
                            "limits": [round(limits["x"], 5), round(limits["y"], 5)],
                            "dist_limits": [round(dist["x"], 5), round(dist["y"], 5)],
                        })

    # Transforms moved by the spectrogram (TransformSpectrogram.Update): local position =
    # default position without the axis + direction * Lerp(_minPosition, _maxPosition, sample),
    # sample = ProcessedSamples[index % 64], index = RoundToInt(i / (n - 1) * 63 * _scale)
    # (_scaleSamples) or i.

    spectro_targets = []
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "TransformSpectrogram" or not comp.get("m_Enabled", 1):
                continue
            axis = int(comp.get("_axis", 1))
            if axis not in (0, 1, 2):
                continue
            ptrs = comp.get("_transforms", [])
            n = len(ptrs)
            for i, ptr in enumerate(ptrs):
                tn = scene.node_of_pptr(comp, ptr)
                if tn is None:
                    continue
                if comp.get("_scaleSamples", 1):
                    # Mathf.RoundToInt: to even on .5 like Python's round(); one transform: 0 / 0.
                    index = int(round(i / (n - 1) * 63.0 * comp.get("_scale", 1.0))) if n > 1 else 0
                else:
                    index = i
                default = list(vec3(tn.tr["m_LocalPosition"]))
                default[axis] = 0.0
                add_anim(tn)
                spectro_targets.append({
                    "_node": tn,
                    "axis": axis,
                    "index": index % 64,
                    "min": round(comp.get("_minPosition", 0.0), 5),
                    "max": round(comp.get("_maxPosition", 1.0), 5),
                    "default": [round(v, 5) for v in default],
                })

    # Float FX (FloatFxGroup): the targets of the elements, see collect_fx_targets().

    fx_targets = []
    for node in scene.nodes:
        if not live(node):
            continue
        for name, comp in node.comps:
            if name != "FloatFxGroup":
                continue
            g = group_of_ptr(comp, comp.get("_lightGroup"))
            if g is None:
                continue
            targets = comp.get("_targets", [])
            g["fx_count"] = max(g.get("fx_count", 0), len(targets))
            trigger = bool(comp.get("_isTriggerOnly", 0))
            for element, ptr in enumerate(targets):
                for entry in fx_target_entries(scene, comp["__file"].deref(ptr)):
                    if entry["kind"] == "vector4":
                        # The light group of the value selects the component.
                        entry["index"] = entry.pop("_groups").get(g["id"], -1)
                        if not 0 <= entry["index"] <= 3:
                            continue
                    entry.update({"group": g["id"], "element": element})
                    if trigger:
                        entry["trigger"] = True
                    if entry["kind"] in ("scale", "move"):
                        add_anim(entry["_node"])
                    fx_targets.append(entry)

    # CopyPosition (CopyPositionUpdater, LateUpdate): a node following the world position of a
    # source that moves (under an animated node, e.g. Lattice's cubes) becomes an animated node.
    copy_pairs = []
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "CopyPosition":
                continue
            src = scene.node_of_pptr(comp, comp.get("source"))
            a = src
            while a is not None and id(a) not in anim_index:
                a = a.parent
            if src is not None and a is not None:
                add_anim(src)
                add_anim(node)
                copy_pairs.append((node, src))

    # Nodes moved by the runtime (the characters of BTS, see bts_characters.py).
    for node in getattr(scene, "moved_nodes", []):
        add_anim(node)

    # Animated nodes, parents first (scene.nodes is in depth first order).
    order = {id(n): i for i, n in enumerate(scene.nodes)}
    # Legacy Animation clips (Animation component, played automatically or by
    # RandomAnimationStartTime): the animated transforms become animated nodes.
    scene.anim_clips = collect_anim_clips(scene)
    for clip in scene.anim_clips:
        add_anim(clip["_node"])

    anim_order.sort(key=lambda n: order[id(n)])
    anim_nodes = []
    for index, node in enumerate(anim_order):
        anim_index[id(node)] = index
    for node in anim_order:
        parent = node.parent
        while parent is not None and id(parent) not in anim_index:
            parent = parent.parent
        pre = chain(parent, node.parent) if node.parent is not None else IDENTITY
        if parent is not None and node.parent is parent:
            pre = IDENTITY
        entry = {"parent": anim_index[id(parent)] if parent is not None else -1}
        entry.update({"pre_" + k: v for k, v in rs_trs(pre).items()})
        entry.update(rs_trs(local_of(node)))
        anim_nodes.append(entry)

    for node, src in copy_pairs:
        anim_nodes[anim_index[id(node)]]["copy_pos"] = anim_index[id(src)]

    for t in rotation_targets + translation_targets + spectro_targets:
        t["node"] = anim_index[id(t.pop("_node"))]
    for t in fx_targets:
        if t["kind"] in ("scale", "move"):
            t["node"] = anim_index[id(t.pop("_node"))]
    for clip in scene.anim_clips:
        clip["node"] = anim_index[id(clip.pop("_node"))]

    def anim_of(node):
        """Nearest animated node (the node itself or an ancestor) and the transform relative to it."""
        n = node
        while n is not None and id(n) not in anim_index:
            n = n.parent
        if n is None:
            return -1, None
        return anim_index[id(n)], chain(n, node)

    light_groups = sorted(groups.values(), key=lambda g: g["id"])
    return light_groups, anim_nodes, rotation_targets, translation_targets, anim_of, fx_targets, spectro_targets


# Material properties which float FX events can set (rsaber: ENVLIT_FX_*).
FX_PROPS = {
    "_EmissionBrightness": 1,
    "_TimeOffset": 2,
    "_EmissionGradientPosition": 3,
    "_SDFNoiseScale": 4,
    "_SDFNoiseIntensity": 5,
    "_EmissionMaskIntensity": 6,
    "_SecondaryEmissionMaskIntensity": 7,
    "_EmissionGradientIntensity": 8,
    "_SDFPointIntensity": 9,
    "_SDFNegativeIntensity": 10,
    "_DisplacementStrength": 11,
    "_OcclusionDetailIntensity": 16,
    "_MaskStrength": 17,
    "_DissolveProgress": 18,
}

_fx_unsupported = set()


def _bounds(comp, default):
    b = comp.get("_valueBounds") or {}
    return [round(b.get("x", default[0]), 6), round(b.get("y", default[1]), 6)]


def fx_target_entries(scene, tc, depth=0):
    """Entries of a float FX target (FloatFxGroupEffectTarget): material property of renderers
    ("_nodes", resolved later), local scale of transforms ("_node"), switched objects
    ("_options": [(threshold, node)]), SDF point radius ("_point")."""
    if tc is None or depth > 4:
        return []
    cls = scene.cls(tc)
    if cls == "FloatFxGroupEffectCollectionTarget":
        return [e for ptr in tc.get("_floatFxGroupEffectTargets", []) for e in fx_target_entries(scene, tc["__file"].deref(ptr), depth + 1)]
    if cls in ("FloatArrayMaterialPropertyEffectTarget", "FloatMaterialPropertyEffectTarget"):
        prop = FX_PROPS.get(tc.get("_propertyName"))
        if prop is None:
            _fx_unsupported.add("{} {}".format(cls, tc.get("_propertyName")))
            return []
        ptrs = tc.get("_materialPropertyBlockControllers", []) if cls.startswith("FloatArray") else [tc.get("_materialPropertyBlockController")]
        nodes = []
        for ptr in ptrs:
            ctrl = tc["__file"].deref(ptr)
            if ctrl is None:
                continue
            for rp in ctrl.get("_renderers", []):
                rn = scene.node_of_pptr(ctrl, rp)
                if rn is not None:
                    nodes.append(rn)
        if not nodes:
            return []
        return [{"kind": "material", "_nodes": nodes, "prop": prop, "mul": round(tc.get("_granularityMultiplier", 1.0), 6), "bounds": _bounds(tc, (0.0, 1.0))}]
    if cls == "StepFloatMaterialPropertyEffectTarget":
        # SetFloat(Floor(value / _stepFactor) * _stepSize), no bounds (e.g. _TimeOffset of the
        # tube display of Britney, the panels of Monstercat2).
        prop = FX_PROPS.get(tc.get("_propertyName"))
        ctrl = tc["__file"].deref(tc.get("_materialPropertyBlockController"))
        factor = tc.get("_stepFactor", 1.0)
        if prop is None or ctrl is None or abs(factor) < 1e-9:
            _fx_unsupported.add("{} {}".format(cls, tc.get("_propertyName")))
            return []
        nodes = [rn for rn in (scene.node_of_pptr(ctrl, rp) for rp in ctrl.get("_renderers", [])) if rn is not None]
        if not nodes:
            return []
        return [{"kind": "material", "_nodes": nodes, "prop": prop, "step": [round(factor, 6), round(tc.get("_stepSize", 1.0), 6)], "bounds": [-1.0e9, 1.0e9]}]
    if cls == "ColliderEventEffect":
        # Value of the collider (SetValue / TriggerValue), read by
        # TubeBloomPrePassLightReflectionEffect (resolved in export_collisions()).
        col = tc["__file"].deref(tc.get("_effectCollider"))
        if col is None:
            return []
        return [{"kind": "collider", "_collider": (col["__file"].name, col["__path_id"])}]
    if cls == "Parametric3SliceSpriteWidthEndFloatFxEffectTarget":
        # widthEnd of the baked glow sprite of a tube = Clamp(value * _valueMultiplier,
        # _valueBounds) (e.g. the spot lasers of Britney).
        sprite = tc["__file"].deref(tc.get("_parametric3SliceSpriteController"))
        if sprite is None:
            return []
        return [{"kind": "glow_width", "_sprite": (sprite["__file"].name, sprite["__path_id"]), "mul": round(tc.get("_valueMultiplier", 1.0), 6), "bounds": _bounds(tc, (0.0, 1.0))}]
    if cls == "FloatLocalScaleEffect":
        nodes = [n for n in (scene.node_of_pptr(tc, p) for p in tc.get("_transforms", [])) if n is not None]
        if not nodes:
            return []
        # Beat Saber: the start scale is the local scale of the last transform (Awake).
        start = to_rs_s(vec3(nodes[-1].tr["m_LocalScale"]))
        return [{"kind": "scale", "_node": n, "scale": [round(c, 6) for c in start], "bounds": _bounds(tc, (1.0, 10.0))} for n in nodes]
    if cls == "MoveInDirectionEffect":
        # Local position = start + value * move scale * normalized(start - move origin) (Awake,
        # Move).
        n = scene.node_of_pptr(tc, tc.get("_transform"))
        if n is None:
            return []
        start = vec3(n.tr["m_LocalPosition"])
        d = vsub(start, vec3(tc.get("_moveOrigin", {"x": 0, "y": 0, "z": 0})))
        length = math.sqrt(sum(c * c for c in d))
        d = vscale(d, 1.0 / length) if length > 1e-5 else (0.0, 0.0, 0.0)
        return [{"kind": "move", "_node": n, "start": to_rs_v(start), "dir": to_rs_v(vscale(d, tc.get("_moveScale", 1.0)))}]
    if cls == "SwitchGameObjectArrayEffectTarget":
        options = [(round(o.get("threshold", 0.0), 6), scene.node_of_pptr(tc, o.get("gameObject"))) for o in tc.get("gameObjects", []) if isinstance(o, dict)]
        return [{"kind": "switch", "_options": options}]
    if cls == "SwitchGameObjectEffectTarget":
        options = [(0.0, scene.node_of_pptr(tc, tc.get("_gameObject01"))), (0.0, scene.node_of_pptr(tc, tc.get("_gameObject02")))]
        return [{"kind": "switch", "pair": True, "_options": options}]
    if cls == "SpectrogramMultiplierFloatFxEffectTarget":
        # SetValue and TriggerValue: _spectrogram.SetMultiplier(value) (a
        # SpectrogramRowPropertyAnimator, see export_spectro_animators).
        animator = tc["__file"].deref(tc.get("_spectrogram"))
        if animator is None:
            return []
        return [{"kind": "spectro_multiplier", "_animator": (animator["__file"].name, animator["__path_id"])}]
    if cls == "CombineGroupIdToVector4FloatFxGroupEffectTarget":
        # SetValue, TriggerValue: _data (at first _defaultValue)[index of the light group] = value,
        # then the whole vector is set (DaftPunk's visor texts, see texmesh_entry).
        padding = {"_MainTex_ST": False, "_CustomPadding": True}.get(tc.get("_propertyName"))
        ctrl = tc["__file"].deref(tc.get("_materialPropertyBlockController"))
        if padding is None or ctrl is None:
            _fx_unsupported.add("{} {}".format(cls, tc.get("_propertyName")))
            return []
        nodes = [rn for rn in (scene.node_of_pptr(ctrl, rp) for rp in ctrl.get("_renderers", [])) if rn is not None]
        groups = {}
        for e in tc.get("_lightGroupsToIndices", []):
            group = tc["__file"].deref(e.get("lightGroup"))
            if group is not None:
                groups[group.get("_groupId", -1)] = int(e.get("index", 0))
        if not nodes or not groups:
            return []
        d = tc.get("_defaultValue") or {}
        return [{"kind": "vector4", "_nodes": nodes, "_groups": groups, "padding": padding, "default": [round(d.get(k, 0.0), 6) for k in ("x", "y", "z", "w")]}]
    if cls == "VertexDisplacementFloatFxGroupEffectTarget":
        # _DisplacementAxisMultiplier = (x curve(value) * range x, y curve(value) * range y,
        # z curve(value) * range z) (CalculateDisplacementVector, e.g. Lattice's cubes).
        ctrl = tc["__file"].deref(tc.get("_displacementController"))
        if ctrl is None:
            return []
        nodes = [rn for rn in (scene.node_of_pptr(ctrl, rp) for rp in ctrl.get("_renderers", [])) if rn is not None]
        curves = [[[round(k.get(f, 0.0), 6) for f in ("time", "value", "inSlope", "outSlope")]
                   for k in (tc.get(c) or {}).get("m_Curve", []) if isinstance(k, dict)]
                  for c in ("_xAnimationCurve", "_zAnimationCurve", "_yAnimationCurve")]  # rsaber axes
        if not nodes or not all(curves):
            return []
        ranges = tc.get("_displacementRanges") or {}
        return [{"kind": "displacement", "_nodes": nodes, "ranges": [round(ranges.get(k, 0.0), 6) for k in ("x", "z", "y")], "curves": curves}]
    if cls == "AlphaFloatFxGroupEffectTarget":
        # SetColor(_staticColor.ColorWithAlpha(value)) on the property of the controllers'
        # renderers (The Rolling Stones' lips: _EmissionTexColor).
        if tc.get("_property") not in ("_EmissionTexColor", "_EmissionColor"):
            _fx_unsupported.add("{} {}".format(cls, tc.get("_property")))
            return []
        nodes = []
        for ptr in tc.get("_materialPropertyBlockControllers", []):
            ctrl = tc["__file"].deref(ptr)
            if ctrl is None:
                continue
            nodes.extend(rn for rn in (scene.node_of_pptr(ctrl, rp) for rp in ctrl.get("_renderers", [])) if rn is not None)
        if not nodes:
            return []
        return [{"kind": "emission_alpha", "_nodes": nodes, "color": rgb(tc.get("_staticColor") or {"r": 1.0, "g": 1.0, "b": 1.0})}]
    if cls == "FloatTextureProcessor3DPresetEffectTarget":
        return [{"kind": "lookup_preset", "bounds": _bounds(tc, (0.0, 1.0))}]
    if cls == "FloatTextureProcessor3DParameterEffectTarget":
        return [{"kind": "lookup_param", "param": int(tc.get("_parameter", 0)), "channel": int(tc.get("_channel", 0)), "bounds": _bounds(tc, (0.0, 1.0))}]
    if cls == "FloatTextureProcessor3DMaterialSwitchEffectTarget":
        return [{"kind": "lookup_material", "_target": (tc["__file"].name, tc["__path_id"]), "bounds": _bounds(tc, (-10.0, 10.0))}]
    if cls == "FloatSDFPointScaleEffect":
        point = tc["__file"].deref(tc.get("_colorPoints"))
        if point is None:
            return []
        return [{"kind": "sdf", "_point": (point["__file"].name, point["__path_id"]), "bounds": _bounds(tc, (1.0, 10.0))}]
    _fx_unsupported.add(cls)
    return []


# Scriptable bool values (BoolSO) of the conditional components, as rsaber renders the scene:
# without Beat Saber's post-processing (rsaber: baked glows, like the mobile preset).
CONDITION_VALUES = {
    "MainEffectContainer.PostProcessEnabled": False,
}
# The same values by path id, if the asset of the value isn't loaded with the scene.
CONDITION_PATH_IDS = {
    5671090308547440912: "MainEffectContainer.PostProcessEnabled",
}
_conditions_unknown = set()


def _condition_value(comp):
    ptr = comp.get("_value") or {}
    so = comp["__file"].deref(ptr)
    name = so.get("m_Name") if so is not None else CONDITION_PATH_IDS.get(ptr.get("m_PathID"))
    if name not in CONDITION_VALUES:
        _conditions_unknown.add(str(name or ptr.get("m_PathID")))
        return None
    return CONDITION_VALUES[name]


def export_song_audio(scene, env, bs_dir, pack_dir):
    """Clips of EnvironmentStartEndSongAudioEffect (Lattice, Pyro, Queen, RockMixtape): played at
    the song start, 6 s (_songFinishedAheadTime) before the end and on a fail. Writes the clips
    into the pack (personal use only) and returns the pack entry or None."""
    player_dll = os.path.join(bs_dir, "UnityPlayer.dll")
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "EnvironmentStartEndSongAudioEffect" or not comp.get("m_Enabled", 1):
                continue
            entry = {
                "ahead": round(comp.get("_songFinishedAheadTime", 6.0), 4),
                "start_nonzero": bool(comp.get("_playStartSongForNonZeroStartSongTime", 0)),
            }
            count = 0
            for key, field, vfield in (("start", "_songStartAudioClips", "_songStartAudioClipVolume"),
                                       ("finished", "_songFinishedAudioClips", "_songFinishedAudioClipVolume"),
                                       ("failed", "_songFailedAudioClips", "_songFailedAudioClipVolume")):
                files = []
                for i, ptr in enumerate(comp.get(field, [])):
                    clip = comp["__file"].deref(ptr)
                    stem = "song_{}{}".format(key, i)
                    if clip is None or not os.path.isfile(player_dll) or not _write_clip_ogg(env, clip, player_dll, pack_dir, stem):
                        continue
                    if os.path.isfile(os.path.join(pack_dir, stem + ".ogg")):
                        files.append(stem + ".ogg")
                    elif os.path.isfile(os.path.join(pack_dir, stem + ".wav")):
                        files.append(stem + ".wav")
                entry[key] = files
                entry[key + "_volume"] = round(comp.get(vfield, 0.5), 4)
                count += len(files)
            return entry if count else None
    return None


def apply_scene_conditions(scene):
    """Changes of the scene made by components in Awake, applied to the scene data (the scene is
    walked again afterwards if this returns True):
    - ConditionalActivation: SetActive(_activateOnFalse ? !value : value),
    - ConditionalMove: localPosition += _offset if (_activateOnFalse == 0) == value,
    - ConditionalMaterialSwitcher: the renderer gets _material1 if value, else _material0,
    - Mirror: the renderer gets _noMirrorMaterial. Beat Saber uses it with the mirror settings off
      and low, low is the preset of the PC version for mobile GPUs (kStandaloneMobileGPU, chosen
      for Qualcomm Adreno like in the Steam Frame), the material in the scene is only the one
      which the editor saved last (sometimes the mirror, sometimes not),
    - CopyPosition (static source): position = source.position (CopyPositionUpdater, every frame;
      a source moved at runtime is not followed)."""
    changed = False
    for node in scene.nodes:
        if not node.active:
            continue  # Awake runs when the object is activated (also for disabled components).
        for name, comp in node.comps:
            if not isinstance(name, str):
                continue
            if name == "ConditionalActivation":
                value = _condition_value(comp)
                if value is None:
                    continue
                active = (not value) if comp.get("_activateOnFalse", 0) else value
                if bool(node.go.get("m_IsActive", 1)) != active:
                    node.go["m_IsActive"] = 1 if active else 0
                    changed = True
            elif name == "ConditionalMove":
                value = _condition_value(comp)
                if value is None or (comp.get("_activateOnFalse", 0) == 0) != value:
                    continue
                off = vec3(comp.get("_offset", {"x": 0, "y": 0, "z": 0}))
                lp = node.tr["m_LocalPosition"]
                node.tr["m_LocalPosition"] = {"x": lp["x"] + off[0], "y": lp["y"] + off[1], "z": lp["z"] + off[2]}
                changed = True
            elif name == "ConditionalMaterialSwitcher":
                value = _condition_value(comp)
                renderer = comp["__file"].deref(comp.get("_renderer"))
                mat = comp.get("_material1" if value else "_material0")
                if value is None or renderer is None or mat is None or not renderer.get("m_Materials"):
                    continue
                if comp["__file"] is not renderer["__file"]:
                    continue  # The material pointer is relative to the component's file.
                renderer["m_Materials"][0] = mat
                changed = True
            elif name == "Mirror":
                renderer = comp["__file"].deref(comp.get("_renderer"))
                mat = comp.get("_noMirrorMaterial")
                if not comp.get("m_Enabled", 1) or renderer is None or mat is None or comp["__file"].deref(mat) is None:
                    continue
                if comp["__file"] is not renderer["__file"] or not renderer.get("m_Materials"):
                    continue
                if renderer["m_Materials"][0] != mat:
                    renderer["m_Materials"][0] = mat
                    changed = True
            elif name == "CopyPosition":
                src = scene.node_of_pptr(comp, comp.get("source"))
                if src is None or node.parent is None:
                    continue
                parent = node.parent
                local = qrot(qinv(parent.rot), vsub(src.pos, parent.pos))
                local = tuple(c / (sc if abs(sc) > 1e-9 else 1.0) for c, sc in zip(local, parent.scale))
                node.tr["m_LocalPosition"] = {"x": local[0], "y": local[1], "z": local[2]}
                changed = True
    return changed


def export_sdf_points(scene):
    """Points of the signed distance field of the emission (SDFArrayManager, at most 3 are used
    by the shader): position, sqrt radius (< 0: negative). Returns (points, (file, path id) ->
    index)."""
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "SDFArrayManager":
                continue
            points = []
            index = {}
            for ptr in comp.get("_sdfPointArray", [])[:3]:
                point = comp["__file"].deref(ptr)
                pn = scene.node_of_pptr(comp, ptr)
                if point is None or pn is None:
                    continue
                index[(point["__file"].name, point["__path_id"])] = len(points)
                points.append({"pos": to_rs_v(pn.pos), "sqrt_radius": round(point.get("_sqrtRadius", 1.0), 6)})
            return points, index
    return [], {}


def random_value_targets(scene):
    """MaterialPropertyBlockControllerRandomValueSetter (e.g. the train windows of HipHop): a random
    value Random.Range(_min, _max) for a material property at Start, as constant float FX targets
    (rsaber draws the random value once at the import, Beat Saber at every level start)."""
    import random
    rng = random.Random(1)
    out = []
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "MaterialPropertyBlockControllerRandomValueSetter" or not comp.get("m_Enabled", 1):
                continue
            prop = FX_PROPS.get(comp.get("_propertyName"))
            ctrl = comp["__file"].deref(comp.get("_materialPropertyBlockController"))
            if prop is None or ctrl is None:
                _fx_unsupported.add("{} {}".format(name, comp.get("_propertyName")))
                continue
            nodes = [rn for rn in (scene.node_of_pptr(ctrl, rp) for rp in ctrl.get("_renderers", [])) if rn is not None]
            if nodes:
                lo, hi = comp.get("_min", 0.0), comp.get("_max", 1000.0)
                out.append({"kind": "material", "_nodes": nodes, "prop": prop, "bounds": [-1.0e9, 1.0e9], "group": -1, "element": -1,
                            "constant": round(lo + (hi - lo) * rng.random(), 4)})
    return out


_mixes_unsupported = set()


def export_light_mixes(scene, renderer_nodes, renderers):
    """MaterialLightWithIds (a RuntimeLightWithIds) on the emission color of a renderer (e.g.
    Halloween2's pumpkins and trees), its rim light or private point light (Halloween2's skeleton
    hands, DaftPunk's wall): its light ids with intensities and the mix parameters, see
    matlights.rs. _Color only of a textured mesh (Billie's rain, see texmesh_entry). Also
    MixedLightsColorSetterRuntimeLightWithIds: the mixed color * _lightMultiplier is set by a
    MaterialPropertyBlockColorSetter (DaftPunk's side lasers, Lattice's cubes)."""
    renderer_of = {}
    for index, rn in enumerate(renderer_nodes):
        renderer_of.setdefault(id(rn), []).append(index)
    out = []
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name not in ("MaterialLightWithIds", "MixedLightsColorSetterRuntimeLightWithIds"):
                continue
            setter = None
            if name == "MaterialLightWithIds":
                prop = comp.get("_colorProperty", "_Color")
                rns = [scene.node_of_pptr(comp, comp.get("_meshRenderer"))]
                mr = comp["__file"].deref(comp.get("_meshRenderer"))
            else:
                setter = comp["__file"].deref(comp.get("_materialPropertyBlockColorSetter"))
                ctrl = setter["__file"].deref(setter.get("_materialPropertyBlockController")) if setter is not None else None
                if ctrl is None or setter.get("_inverseAlpha", 0) or not ctrl.get("_renderers"):
                    continue
                prop = setter.get("_property", "")
                rns = [scene.node_of_pptr(ctrl, p) for p in ctrl["_renderers"]]
                mr = ctrl["__file"].deref(ctrl["_renderers"][0])
            targets = [i for rn in rns if rn is not None for i in renderer_of.get(id(rn), [])]
            texmesh = prop == "_Color" and bool(targets) and all("texmesh" in renderers[i] for i in targets)  # Billie's rain
            if prop not in ("_EmissionTexColor", "_EmissionColor", "_RimLightColor", "_PrivatePointLightColor") and not texmesh:
                _mixes_unsupported.add(prop)
                continue
            if mr is None or not targets:
                continue
            lights = [[int(e.get("_lightId", -1)), round(e.get("_intensity", 1.0), 5)] for e in comp.get("_lightIntensityData", [])
                      if isinstance(e, dict) and not e.get("_usesCompositeId", 0) and e.get("_lightId", -1) >= 0]
            if not lights:
                continue
            base = [1.0, 1.0, 1.0, 1.0]
            mats = [m for m in (mr["__file"].deref(p) for p in mr.get("m_Materials", [])) if m is not None]
            if mats:
                c = mat_props(mats[0], "m_Colors").get(prop)
                if c:
                    base = [round(c.get(k, 1.0), 5) for k in ("r", "g", "b", "a")]
            out.append({
                "renderers": targets,
                "second": prop in ("_RimLightColor", "_PrivatePointLightColor"),  # light2 of the material
                "multiplier": round(comp.get("_lightMultiplier", 1.0), 5) if setter is not None else 1.0,
                "multiply_with_alpha": bool(setter.get("_multiplyWithAlpha", 0)) if setter is not None else False,
                "lights": lights,
                "intensity": round(comp.get("_intensity", 1.0), 5),
                "max_intensity": round(comp.get("_maxIntensity", 1.0), 5),
                "multiply_color_by_alpha": bool(comp.get("_multiplyColorByAlpha", 1)),
                "mix_type": int(comp.get("_mixType", 0)),
                "set_alpha_only": bool(comp.get("_setAlphaOnly", 0)),
                "alpha_into_color": bool(comp.get("_alphaIntoColor", 0)),
                "set_color_only": bool(comp.get("_setColorOnly", 0)),
                "base": base,
            })
    return out


def export_spectro_animators(scene, renderer_nodes):
    """SpectrogramRowPropertyAnimator: every frame _propertyName = _animationCurve(
    ProcessedSamples[_dataIndex]) * _multiplier on the renderers of its property block controller
    (e.g. _DisplacementStrength of Monstercat2's teeth). Returns the pack entries and the index of
    each animator by (file name, path id)."""
    renderer_of = {}
    for index, rn in enumerate(renderer_nodes):
        renderer_of.setdefault(id(rn), []).append(index)
    out, index_of = [], {}
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "SpectrogramRowPropertyAnimator" or not comp.get("m_Enabled", 1):
                continue
            # _DistortionStrength: the distortion of the emission texture (DISTORTION_SIMPLE,
            # _DISTORTION_TARGET_EMISSIONTEX, e.g. Monstercat2's screens).
            prop = comp.get("_propertyName")
            if prop not in ("_DisplacementStrength", "_DistortionStrength"):
                _fx_unsupported.add("{} {}".format(name, prop))
                continue
            ctrl = comp["__file"].deref(comp.get("_materialPropertyBlockController"))
            if ctrl is None:
                continue
            renderers = sorted({i for rp in ctrl.get("_renderers", []) for i in renderer_of.get(id(scene.node_of_pptr(ctrl, rp)), [])})
            if not renderers:
                continue
            curve = [[round(k.get(f, 0.0), 6) for f in ("time", "value", "inSlope", "outSlope")]
                     for k in (comp.get("_animationCurve") or {}).get("m_Curve", []) if isinstance(k, dict)]
            index_of[(comp["__file"].name, comp["__path_id"])] = len(out)
            out.append({"renderers": renderers, "index": max(0, min(63, int(comp.get("_dataIndex", 0)))), "curve": curve,
                        "multiplier": round(comp.get("_multiplier", 5.0), 6), "distortion": prop == "_DistortionStrength"})
    return out, index_of


def resolve_fx_targets(fx_targets, renderer_nodes, tube_nodes, sdf_index, animator_index=None):
    """Pack entries of the float FX targets: renderers and tubes by index."""
    renderer_of = {}
    for index, rn in enumerate(renderer_nodes):
        renderer_of.setdefault(id(rn), []).append(index)

    def under(n, root):
        while n is not None:
            if n is root:
                return True
            n = n.parent
        return False

    out = []
    for t in fx_targets:
        t = dict(t)
        kind = t["kind"]
        if kind in ("material", "emission_alpha", "displacement", "vector4"):
            t["renderers"] = sorted({i for n in t.pop("_nodes") for i in renderer_of.get(id(n), [])})
            if not t["renderers"]:
                continue
        elif kind == "switch":
            options = []
            for threshold, sn in t.pop("_options"):
                if sn is None:
                    options.append({"threshold": threshold})
                    continue
                options.append({
                    "threshold": threshold,
                    "renderers": [i for i, rn in enumerate(renderer_nodes) if under(rn, sn)],
                    "tubes": [i for i, tn in enumerate(tube_nodes) if under(tn, sn)],
                    "active": bool(sn.active),
                })
            t["options"] = options
        elif kind == "glow_width":
            sprite = t.pop("_sprite")
            tubes = []
            for i, tn in enumerate(tube_nodes):
                for name, comp in tn.comps:
                    if name != "TubeBloomPrePassLight" or comp.get("_overrideChildrenWidth", 0):
                        continue  # Refresh overwrites the width of the sprite then.
                    sp = comp["__file"].deref(comp.get("_dynamic3SliceSprite"))
                    if sp is not None and (sp["__file"].name, sp["__path_id"]) == sprite:
                        tubes.append(i)
            if not tubes:
                continue
            t["tubes"] = tubes
        elif kind == "sdf":
            point = sdf_index.get(t.pop("_point"))
            if point is None:
                continue
            t["point"] = point
        elif kind == "spectro_multiplier":
            animator = (animator_index or {}).get(t.pop("_animator"))
            if animator is None:
                continue
            t["animator"] = animator
        out.append(t)
    return out


def collect_event_switches(scene):
    """Objects switched by the classic events (GameObjectIntSwitchEventEffect,
    GameObjectSwitchEventEffect, MeshRendererSwitchEventEffect) and by the special event keywords
    of the map (GameObjectKeywordSwitchEffect). Returns the raw entries (with
    nodes), the ids of the switched nodes (exported although inactive) and the path ids of the
    switched renderers (exported although disabled)."""
    entries, node_ids, renderer_ids = [], set(), set()

    def nodes_of(comp, ptrs):
        out = []
        for ptr in ptrs or []:
            n = scene.node_of_pptr(comp, ptr)
            if n is not None:
                out.append(n)
                node_ids.add(id(n))
        return out

    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if not isinstance(name, str) or not comp.get("m_Enabled", 1):
                continue
            if name == "GameObjectIntSwitchEventEffect":
                lists = [{"value": int(entry.get("value", 0)), "_nodes": nodes_of(comp, entry.get("gameObjects"))}
                         for entry in comp.get("_gameObjectsValueLists", []) if isinstance(entry, dict)]
                entries.append({"kind": "int", "event": int(comp.get("_beatmapEventType", 0)), "default": int(comp.get("_defaultValue", 0)),
                                "ignore_on_fail": bool(comp.get("_ignoreOnFail", 0)), "lists": lists})
            elif name == "GameObjectSwitchEventEffect":
                entries.append({"kind": "boost", "_on": nodes_of(comp, comp.get("_activateOnBoostObjects")),
                                "_off": nodes_of(comp, comp.get("_deactivateOnBoostObjects"))})
            elif name == "GameObjectKeywordSwitchEffect":
                # Objects shown when the map enables a special event keyword (e.g. HipHop's
                # boombox logo); the default object when none is enabled (Initialize).
                items = [{"keyword": str(item.get("keyword", "")), "_nodes": nodes_of(comp, [item.get("gameObject")])}
                         for item in comp.get("_gameObjectKeywordItems", []) if isinstance(item, dict)]
                entries.append({"kind": "keyword", "_default": nodes_of(comp, [comp.get("_defaultGameObject")]), "items": items})
            elif name == "MeshRendererSwitchEventEffect":
                def renderers_of(ptrs):
                    out = []
                    for ptr in ptrs or []:
                        r = comp["__file"].deref(ptr)
                        rn = scene.node_of_pptr(comp, ptr)
                        if r is None or rn is None:
                            continue
                        renderer_ids.add(r["__path_id"])
                        out.append((rn, bool(r.get("m_Enabled", 1))))
                    return out
                entries.append({"kind": "renderer", "event": int(comp.get("_beatmapEvent", 0)), "_on": renderers_of(comp.get("_activateOnBoostRenderers")),
                                "_off": renderers_of(comp.get("_deactivateOnBoostRenderers"))})
    return entries, node_ids, renderer_ids


def export_lookup(scene, renderer_nodes, renderers, tubes, anim_nodes, fx_targets):
    """Cubes moved by a 3D texture (Grid): TextureProcessor3D animates a texture with a texel per
    cube (GridElementController, _LookupGridElementIndex), the vertex shader of the materials with
    TEXTURE3D_LOOKUP moves, scales and turns the cube and scales its emission with it. The runtime
    evaluates the texel of every cube (see lookup.rs). Resolves the targets of the float FX events
    ("lookup_material": the index of its set) or returns None (without the processor)."""
    processor = next((c for n in scene.nodes if n.active for name, c in n.comps if name == "TextureProcessor3D" and c.get("m_Enabled", 1)), None)
    if processor is None:
        fx_targets[:] = [t for t in fx_targets if not t["kind"].startswith("lookup_")]
        return None

    def channel(c):
        return [int(c.get("_computeKernel", 0)), int(c.get("_inputTextureIndex", 0))] + [
            round(c.get(k, 0.0), 6) for k in ("_speed", "_spatialScale", "_phase", "_param1", "_param2", "_outputOffset")]

    def vec4(cols, name):
        c = cols.get(name) or {}
        return [round(c.get(k, 0.0), 6) for k in "rgba"]

    def with_parents(indices):
        out = set()
        for i in indices:
            while i >= 0 and i not in out:
                out.add(i)
                i = anim_nodes[i]["parent"]
        return out

    textures = []
    for ptr in processor.get("_inputTextures", []):
        tex = processor["__file"].deref(ptr)
        px = _texture_channel(scene.env, tex, "r") if tex is not None else None
        textures.append({"width": px[0], "height": px[1], "values": list(px[2])} if px is not None else {"width": 1, "height": 1, "values": [0]})

    used = {id(n): i for i, n in enumerate(renderer_nodes)}
    sets, set_index, size = [], {}, [1.0, 1.0, 1.0]
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "FloatTextureProcessor3DMaterialSwitchEffectTarget":
                continue
            mats = []
            for ptr in comp.get("_materialArray", []):
                mat = comp["__file"].deref(ptr)
                floats, cols = mat_props(mat, "m_Floats"), mat_props(mat, "m_Colors")
                size = vec4(cols, "_LookupGridSize")[:3]
                mats.append({
                    "scale": [round(floats.get(k, 1.0), 6) for k in (
                        "_LookupXYZDisplacementScale", "_LookupRadialDisplacementScale", "_LookupMaxScale", "_LookupRotationMultiplier", "_LookupEmissiveModulationStrength")],
                    "mapping": [vec4(cols, k) for k in (
                        "_LookupXDisplacementMapping", "_LookupYDisplacementMapping", "_LookupZDisplacementMapping", "_LookupRadialDisplacementMapping",
                        "_LookupScaleMapping", "_LookupRotationMapping", "_LookupEmissiveMapping")],
                })
            elements = []
            for ptr in comp.get("_gridElementControllers", []):
                ctrl = comp["__file"].deref(ptr)
                if ctrl is None:
                    continue
                rn = scene.node_of_pptr(ctrl, ctrl.get("_gridElementRenderer"))
                anchor = scene.node_of_pptr(ctrl, ctrl.get("_gridPivotAnchor"))
                index = used.get(id(rn))
                if index is None or anchor is None:
                    continue
                elements.append({"renderer": index, "index": [int(round(v)) for v in vec3(ctrl["_idVector"])], "pivot": to_rs_v(anchor.pos)})
            # Animated nodes which only move these cubes: not evaluated while the cubes are hidden.
            own = {e["renderer"] for e in elements}
            nodes = with_parents(renderers[i].get("anim", -1) for i in own)
            nodes -= with_parents([r.get("anim", -1) for i, r in enumerate(renderers) if i not in own] + [t.get("anim", -1) for t in tubes]
                                  + [n.get("copy_pos", -1) for n in anim_nodes])
            set_index[(comp["__file"].name, comp["__path_id"])] = len(sets)
            sets.append({"materials": mats, "elements": elements, "nodes": sorted(nodes)})

    out = []
    for t in fx_targets:
        if t["kind"] == "lookup_material":
            t["set"] = set_index[t.pop("_target")]
        out.append(t)
    fx_targets[:] = out
    return {
        "size": [int(processor.get(k, 1)) for k in ("_rowSize", "_columnSize", "_depthSize")],
        "grid_size": size,
        "preset": int(processor.get("_activePresetIndex", 0)),
        "presets": [[channel(p.get("channel" + c, {})) for c in "ABCD"] for p in processor.get("_presetArray", [])],
        "textures": textures,
        "sets": sets,
    }


def resolve_event_switches(entries, renderer_nodes, tube_nodes):
    """Pack entries of the event switches: renderers and tubes by index (see evswitch.rs)."""
    def under(n, root):
        while n is not None:
            if n is root:
                return True
            n = n.parent
        return False

    def node_set(sn):
        return {"renderers": [i for i, rn in enumerate(renderer_nodes) if under(rn, sn)],
                "tubes": [i for i, tn in enumerate(tube_nodes) if under(tn, sn)],
                "active": bool(sn.active)}

    out = []
    for e in entries:
        kind = e["kind"]
        if kind == "int":
            lists = []
            for entry in e["lists"]:
                sets = [node_set(sn) for sn in entry["_nodes"]]
                lists.append({"value": entry["value"], "renderers": sorted({i for st in sets for i in st["renderers"]}),
                              "tubes": sorted({i for st in sets for i in st["tubes"]})})
            if any(entry["renderers"] or entry["tubes"] for entry in lists):
                out.append({"kind": "int", "event": e["event"], "default": e["default"], "ignore_on_fail": e["ignore_on_fail"], "lists": lists})
        elif kind == "boost":
            on, off = [node_set(sn) for sn in e["_on"]], [node_set(sn) for sn in e["_off"]]
            if any(st["renderers"] or st["tubes"] for st in on + off):
                out.append({"kind": "boost", "on": on, "off": off})
        elif kind == "keyword":
            items = [{"keyword": item["keyword"], "sets": [node_set(sn) for sn in item["_nodes"]]} for item in e["items"]]
            default = [node_set(sn) for sn in e["_default"]]
            if any(st["renderers"] or st["tubes"] for st in default + [st for item in items for st in item["sets"]]):
                out.append({"kind": "keyword", "default": default, "items": items})
        elif kind == "renderer":
            def renderer_sets(items):
                return [{"renderers": [i for i, rn in enumerate(renderer_nodes) if rn is n], "active": enabled and bool(n.active)} for n, enabled in items]
            on, off = renderer_sets(e["_on"]), renderer_sets(e["_off"])
            if any(st["renderers"] for st in on + off):
                out.append({"kind": "renderer", "event": e["event"], "on": on, "off": off})
    return out


def reflection_bounce_nodes(scene):
    """Ids of the nodes of the bounce tubes of TubeBloomPrePassLightReflectionEffect."""
    ids = set()
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "TubeBloomPrePassLightReflectionEffect" or not comp.get("m_Enabled", 1):
                continue
            for data in comp.get("_tubeBloomPrePassLightBounces", []):
                bn = scene.node_of_pptr(comp, data.get("light"))
                if bn is not None:
                    ids.add(id(bn))
    return ids


def switch_active(node, switch_ids):
    """Like node.active, but objects switched by float FX events count as active."""
    n = node
    while n is not None:
        if not n.go["m_IsActive"] and id(n) not in switch_ids and n.parent is not None:
            return False
        n = n.parent
    return True


def provider_counts(provider):
    """Element counts of a count provider (LightGroupCountProviderDefault / ...Composite)."""
    data = provider.get("data", {})
    cls = provider["type"].get("class")
    if cls == "LightGroupCountProviderDefault" and isinstance(data.get("_count"), int):
        c = data["_count"]
        return {"count": c, "color_count": c, "rotation_counts": [c, c, c], "translation_counts": [c, c, c]}
    sets = data.get("_sets")
    if cls != "LightGroupCountProviderComposite" or not isinstance(sets, list):
        return None
    color = 0
    rotation = [0, 0, 0]
    translation = [0, 0, 0]
    for s in sets:
        c = s.get("_count", s.get("count", 0)) if isinstance(s, dict) else 0
        color = max(color, c)
        for axis in range(3):
            rotation[axis] = max(rotation[axis], c)
            translation[axis] = max(translation[axis], c)
    return {"color_count": color, "rotation_counts": rotation, "translation_counts": translation}


def material_lights(scene):
    """Renderers colored by lights (MaterialLightWithId, InstancedMaterialLightWithId):
    id(renderer node) -> [(light id, intensity, color property)]. How the color of the light is
    set (Beat Saber: ColorWasSet of the light, SetColor of the MaterialPropertyBlockColorSetter)
    is stored in scene.light_opts[(id(renderer node), light id, property)]:
    [alpha multiplier, min alpha, rgb mode (0: color, 1: * light alpha, 2: * alpha), rgb
    multiplier, saturate alpha, setter: rgb * alpha]."""
    res = {}
    scene.light_opts = {}
    switch_nodes = fx_switch_nodes(scene)
    for node in scene.nodes:
        if not node.active and not switch_active(node, switch_nodes):
            continue
        for name, comp in node.comps:
            if name == "MaterialLightWithId":
                rn = scene.node_of_pptr(comp, comp.get("_meshRenderer"))
                if rn is not None:
                    lid, prop = comp.get("_ID", -1), comp.get("_colorProperty", "_Color")
                    res.setdefault(id(rn), []).append((lid, comp.get("_alphaIntensity", 1.0), prop))
                    scene.light_opts[(id(rn), lid, prop)] = [
                        round(comp.get("_alphaIntensity", 1.0), 5), 0.0,
                        1 if comp.get("_multiplyColorWithAlpha", 0) else 0,
                        round(comp.get("_colorMultiplier", 1.0), 5) if comp.get("_multiplyColor", 0) else 1.0,
                        False, False,
                    ]
            elif name == "InstancedMaterialLightWithId":
                setter = comp["__file"].deref(comp.get("_materialPropertyBlockColorSetter"))
                ctrl = setter["__file"].deref(setter.get("_materialPropertyBlockController")) if setter is not None else None
                if ctrl is None:
                    continue
                for ptr in ctrl.get("_renderers", []):
                    rn = scene.node_of_pptr(ctrl, ptr)
                    if rn is not None:
                        lid, prop = comp.get("_ID", -1), setter.get("_property", "_Color")
                        res.setdefault(id(rn), []).append((lid, comp.get("_intensity", 1.0), prop))
                        scene.light_opts[(id(rn), lid, prop)] = [
                            round(comp.get("_intensity", 1.0), 5), round(comp.get("_minAlpha", 0.0), 5),
                            int(comp.get("_multiplyColorByAlpha", 0)), 1.0,
                            bool(comp.get("_saturateIntensity", 0)), bool(setter.get("_multiplyWithAlpha", 0)),
                        ]
    return res


MAX_BLOOM_PREPASS_LIGHT_TYPE = "MaxBloomPrePassLightType"


# Textures of the baked glows of the scene being exported (see baked_glow_entry), written as one
# atlas glow.tex next to env.json: the textures (64 x 128 in Beat Saber: LaserGlowSprite0, ...)
# stacked in v, the index of a glow is its slot in the atlas.
_GLOW_TEXTURES = {"env": None, "list": [], "index": {}}
GLOW_TEX_SIZE = (64, 128)


def _float_prop(mat, name, default):
    for entry in mat["m_SavedProperties"]["m_Floats"] if mat is not None else []:
        if entry["first"] == name:
            return entry["second"]
    return default


def baked_glow_entry(tube, length, scale):
    """Baked glow of a light tube (Beat Saber: TubeBloomPrePassLight._dynamic3SliceSprite, a
    Parametric3SliceSpriteController, used without bloom post-processing or with
    _forceUseBakedGlow), with the values TubeBloomPrePassLight.Refresh sets, or None."""
    sprite = tube["__file"].deref(tube.get("_dynamic3SliceSprite"))
    if sprite is None:
        return None
    go = sprite["__file"].deref(sprite.get("m_GameObject"))
    mat = _renderer_material(go) if go is not None else None
    tex = _main_tex(mat)
    env = _GLOW_TEXTURES["env"]
    if tex is None or env is None:
        return None
    key = (id(tex["__file"]), tex.get("m_Name"), tex["m_Width"], tex["m_Height"])
    if key not in _GLOW_TEXTURES["index"]:
        alpha = _texture_alpha(env, tex)
        if alpha is None:
            return None
        _GLOW_TEXTURES["index"][key] = len(_GLOW_TEXTURES["list"])
        _GLOW_TEXTURES["list"].append(alpha)

    s = max(scale[0], scale[2])
    width = tube.get("_width", 0.5) * s * tube.get("_bakedGlowWidthScale", 1.0)
    if tube.get("_overrideChildrenLength", 0):
        glow_length = (tube["_length"] + (width if tube.get("_addWidthToLength", 0) else 0.0)) * scale[1]
    else:
        glow_length = sprite.get("length", 1.0) * scale[1]
    if tube.get("_overrideChildrenWidth", 0):
        widths = (tube.get("_startWidth", 1.0), tube.get("_endWidth", 1.0))
    else:
        widths = (sprite.get("widthStart", 1.0), sprite.get("widthEnd", 1.0))
    if tube.get("_overrideChildrenAlpha", 0):
        alphas = (tube.get("_startAlpha", 1.0), tube.get("_endAlpha", 1.0))
    else:
        alphas = (sprite.get("alphaStart", 1.0), sprite.get("alphaEnd", 1.0))
    tr = _transform_of(go)
    offset = tr["m_LocalPosition"]["y"] * scale[1] if tr is not None else 0.0
    kws = material_keywords(mat)
    return {
        "tex": _GLOW_TEXTURES["index"][key],
        "half_width": round(width * sprite.get("_widthMultiplier", 1.0), 5),  # _SizeParams.x
        "length": round(glow_length, 4),
        "offset": round(offset, 4),
        "width_start": round(widths[0], 4),
        "width_end": round(widths[1], 4),
        "alpha_start": round(alphas[0], 4),
        "alpha_end": round(alphas[1], 4),
        "alpha_mul": round(tube.get("_colorAlphaMultiplier", 1.0) * tube.get("_fakeBloomIntensityMultiplier", 1.0), 4),
        "min_alpha": round(tube.get("_minAlpha", 0.0), 4) if tube.get("_limitAlpha", 0) else 0.0,
        "cap_uv": round(_float_prop(mat, "_CapUVSize", 0.25), 4),
        "white_boost": round(_float_prop(mat, "_WhiteBoostMultiplier", 1.0), 4),
        "center": round(tube.get("_center", 0.0), 4),
        "alpha_width": "ALPHA_WIDTH_SCALE" in kws,
        "square_alpha": "SQUARE_ALPHA" in kws,
        "billboard": "ENABLE_Y_AXIS_BILLBOARD" in kws,
        # 0: none, 1: _WHITEBOOSTTYPE_MAINEFFECT, 2: _WHITEBOOSTTYPE_ALWAYS
        "white_boost_type": 2 if "_WHITEBOOSTTYPE_ALWAYS" in kws else (1 if "_WHITEBOOSTTYPE_MAINEFFECT" in kws else 0),
        # _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset
        "fog": [round(_float_prop(mat, name, default), 4) for name, default in (("_FogStartOffset", 0.0), ("_FogScale", 1.0), ("_FogHeightScale", 1.0), ("_FogHeightOffset", 0.0))],
        "force": bool(tube.get("_forceUseBakedGlow", 0)),
    }


def _resample_r8(w, h, px, nw, nh):
    """Nearest resampling of an 8-bit image."""
    if (w, h) == (nw, nh):
        return bytes(px)
    out = bytearray(nw * nh)
    for y in range(nh):
        sy = min(h - 1, y * h // nh)
        for x in range(nw):
            out[y * nw + x] = px[sy * w + min(w - 1, x * w // nw)]
    return bytes(out)


def write_glow_textures(pack_dir):
    """glow.tex: alpha (R8) of the textures of the baked glows, stacked (see _GLOW_TEXTURES).
    Returns (file name, count) or None."""
    texs = _GLOW_TEXTURES["list"]
    if not texs:
        return None
    w, h = GLOW_TEX_SIZE
    atlas = b"".join(_resample_r8(tw, th, px, w, h) for tw, th, px in texs)
    _write_tex_r8(os.path.join(pack_dir, "glow.tex"), w, h * len(texs), atlas)
    return "glow.tex", len(texs)


def tube_entry(node, comp, pos, rot, scale, light_id=None):
    """Light tube (TubeBloomPrePassLightWithId) at the given transform, None if invalid.
    With light_id, comp is the TubeBloomPrePassLight itself (a tube without id, e.g. the menu logo)."""
    tube = comp if light_id is not None else comp["__file"].deref(comp.get("_tubeBloomPrePassLight"))
    if tube is None:
        return None
    length = tube["_length"] * scale[1]
    center = tube["_center"]
    start = vadd(pos, qrot(rot, (0, -center * length, 0)))
    light_type = tube["__file"].deref(tube.get("_lightType"))
    entry = {
        "light_id": light_id if light_id is not None else comp["_ID"],
        "pos": to_rs_v(start),
        "rot": to_rs_q(rot),
        "length": round(length, 4),
        "width": round(tube["_width"] * max(scale[0], scale[2]), 4),
        "intensity": round(tube.get("_colorAlphaMultiplier", 1.0), 4),
        "bloom": round(tube.get("_bloomFogIntensityMultiplier", 1.0), 4),
        "thin": bool(tube.get("_forceUseBakedGlow", 0)),
        "white": round(tube.get("_boostToWhite", 0.0), 4),
        "group": -1,
        "_seg": (start, vadd(pos, qrot(rot, (0, (1 - center) * length, 0)))),
    }
    # Line of the light in the bloom pre-pass (the source of the colored fog).
    prepass = {
        "width_mul": round(tube.get("_lightWidthMultiplier", 1.0), 4),
        "start_width": round(tube.get("_startWidth", 1.0), 4),
        "end_width": round(tube.get("_endWidth", 1.0), 4),
        "start_alpha": round(tube.get("_startAlpha", 1.0), 4),
        "end_alpha": round(tube.get("_endAlpha", 1.0), 4),
        "max": bool(light_type is not None and light_type.get("m_Name") == MAX_BLOOM_PREPASS_LIGHT_TYPE),
    }
    if tube.get("_limitAlpha", 0):
        prepass["alpha_range"] = [round(tube.get("_minAlpha", 0.0), 4), round(tube.get("_maxAlpha", 1.0), 4)]
    entry["prepass"] = prepass
    glow = baked_glow_entry(tube, length, scale)
    if glow is not None:
        entry["baked_glow"] = glow
        # Tube core (ParametricBoxController, drawn with the baked glow too), missing: only the glow.
        entry["core"] = tube["__file"].deref(tube.get("_parametricBoxController")) is not None
    return entry


def material_keywords(mat):
    kws = mat.get("m_ValidKeywords") or []
    if isinstance(kws, str):
        kws = kws.split()
    sk = mat.get("m_ShaderKeywords")
    if isinstance(sk, str) and sk:
        kws = list(kws) + sk.split()
    return set(kws)


def srgb3(c, default):
    return [round(c[k], 4) for k in ("r", "g", "b")] if c is not None else default


def vec4_xyz(c):
    """Vector property (stored like a color) -> (x, y, z)."""
    if c is None:
        return (0.0, 0.0, 0.0)
    return (c.get("r", 0.0), c.get("g", 0.0), c.get("b", 0.0))


def _texture_rgb(env, tex):
    """RGB of all mip levels (and faces) of a texture, rows as stored by Unity:
    (width, height, mip count, face count, bytes) or None."""
    w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
    mips = max(1, tex.get("m_MipCount", 1))
    faces = 6 if tex["__class_id"] == CLASS_CUBEMAP else 1
    data = _texture_data(env, tex)
    if data is None:
        return None

    def mip_len(m):
        mw, mh = max(1, w >> m), max(1, h >> m)
        if fmt in (10, 12, 25):
            return ((mw + 3) // 4) * ((mh + 3) // 4) * (8 if fmt == 10 else 16)
        return mw * mh * {3: 3, 4: 4}.get(fmt, 0)

    if fmt not in (3, 4, 10, 12, 25):
        return None
    face_len = sum(mip_len(m) for m in range(mips))
    if len(data) < faces * face_len:
        return None

    out = bytearray()
    for face in range(faces):
        off = face * face_len
        for m in range(mips):
            mw, mh = max(1, w >> m), max(1, h >> m)
            raw = bytes(data[off:off + mip_len(m)])
            off += mip_len(m)
            if fmt == 3:
                out += raw
            elif fmt == 4:
                out += b"".join(raw[i:i + 3] for i in range(0, len(raw), 4))
            elif fmt == 10:
                rgba = _decode_dxt1(raw, mw, mh)
                out += b"".join(rgba[i:i + 3] for i in range(0, len(rgba), 4))
            else:
                try:
                    from PIL import Image
                except ImportError:
                    return None
                bw, bh = (mw + 3) // 4 * 4, (mh + 3) // 4 * 4
                img = Image.frombytes("RGBA", (bw, bh), raw, "bcn", 3 if fmt == 12 else 7).crop((0, 0, mw, mh))
                out += img.convert("RGB").tobytes()

    out = bytes(out)
    if tex.get("m_ColorSpace", 1) == 0:
        # Linear texture: stored as sRGB like the others (rsaber samples them as sRGB).
        def to_srgb(v):
            return v * 12.92 if v <= 0.0031308 else 1.055 * v ** (1.0 / 2.4) - 0.055
        out = out.translate(bytes(max(0, min(255, int(round(255.0 * to_srgb(i / 255.0))))) for i in range(256)))
    return w, h, mips, faces, out


# Largest size of the baked reflections (the smaller mip levels are kept, see export_baked).
MAX_PROBE_SIZE = 256


def _write_rgb_texture(path, tex_rgb, max_size=None):
    """Texture file: "RTX2", width, height, mip count, face count, skipped mip levels, then RGB8
    (sRGB) face by face, each face with all mip levels."""
    w, h, mips, faces, data = tex_rgb
    skip = 0
    if max_size is not None:
        while (w >> skip) > max_size and skip + 1 < mips:
            skip += 1

    out = bytearray(b"RTX2" + struct.pack("<IIIII", max(1, w >> skip), max(1, h >> skip), mips - skip, faces, skip))
    face_len = sum(max(1, w >> m) * max(1, h >> m) * 3 for m in range(mips))
    skip_len = sum(max(1, w >> m) * max(1, h >> m) * 3 for m in range(skip))
    for face in range(faces):
        out += data[face * face_len + skip_len:(face + 1) * face_len]
    with open(path, "wb") as f:
        f.write(out)


def _light_intensity_data(comp):
    """Entries of _lightIntensityData with a plain light id (composite ids of light groups are
    not used by the environments)."""
    out = []
    for ref in comp.get("_lightIntensityData", []):
        d = comp["__file"].deref(ref) if isinstance(ref, dict) and "m_PathID" in ref else ref
        if isinstance(d, dict) and d.get("_lightId", -1) >= 0 and not d.get("_usesCompositeId", 0):
            out.append(d)
    return out


# Textures of the surfaces (dirt, emission): one texture array per environment, every texture
# resized to TEX_ARRAY_SIZE (square), RGBA8 (sRGB) with all mip levels (needs Pillow).
TEX_ARRAY_SIZE = 512
TEX_ARRAY_FILE = "textures.tex"
TEX_ARRAY_MAX_LAYERS = 64


def _texture_rgba_image(env, tex):
    """Mip level 0 of a 2D texture as PIL RGBA image (sRGB), rows as stored by Unity
    (texture coordinate v = 0 is the first row), None if not supported."""
    try:
        from PIL import Image
    except ImportError:
        return None
    w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
    data = _texture_data(env, tex)
    if data is None or w <= 0 or h <= 0:
        return None
    data = bytes(data)
    try:
        if fmt == 29:  # Crunched DXT5
            fmt, data = 12, crunch.decode_dxt5(data)[2]
        if fmt == 1:  # Alpha8
            a = Image.frombytes("L", (w, h), data[:w * h])
            img = Image.merge("RGBA", (Image.new("L", (w, h), 255),) * 3 + (a,))
        elif fmt == 63:  # R8
            r = Image.frombytes("L", (w, h), data[:w * h])
            img = Image.merge("RGBA", (r, r, r, Image.new("L", (w, h), 255)))
        elif fmt == 3:  # RGB24
            img = Image.frombytes("RGB", (w, h), data[:w * h * 3]).convert("RGBA")
        elif fmt == 4:  # RGBA32
            img = Image.frombytes("RGBA", (w, h), data[:w * h * 4])
        elif fmt == 5:  # ARGB32
            img = Image.frombytes("RGBA", (w, h), data[:w * h * 4], "raw", "ARGB")
        elif fmt == 7:  # RGB565 (little endian, e.g. Monstercat2's CatHead)
            img = Image.frombytes("RGB", (w, h), data[:w * h * 2], "raw", "BGR;16").convert("RGBA")
        elif fmt == 10:  # DXT1
            img = Image.frombytes("RGBA", (w, h), _decode_dxt1(data, w, h)[:w * h * 4])
        elif fmt in (26, 27):  # BC4, BC5 (e.g. Monstercat2's screen), never sRGB
            bw, bh = (w + 3) // 4 * 4, (h + 3) // 4 * 4
            size = (bw // 4) * (bh // 4) * (8 if fmt == 26 else 16)
            img = Image.frombytes("L" if fmt == 26 else "RGB", (bw, bh), data[:size], "bcn", 4 if fmt == 26 else 5).crop((0, 0, w, h))
            r, g = (img, Image.new("L", (w, h), 0)) if fmt == 26 else img.split()[:2]
            img = Image.merge("RGBA", (r, g, Image.new("L", (w, h), 0), Image.new("L", (w, h), 255)))
        elif fmt in (12, 25):  # DXT5, BC7
            bw, bh = (w + 3) // 4 * 4, (h + 3) // 4 * 4
            size = (bw // 4) * (bh // 4) * 16
            img = Image.frombytes("RGBA", (bw, bh), data[:size], "bcn", 3 if fmt == 12 else 7).crop((0, 0, w, h))
        elif fmt in (15, 18):  # RHalf, RFloat (e.g. Britney's GradientVeritcalTemp), 0..1
            values = struct.unpack_from("<{}{}".format(w * h, "e" if fmt == 15 else "f"), data)
            r = Image.frombytes("L", (w, h), bytes(int(round(255.0 * min(1.0, max(0.0, v)))) for v in values))
            img = Image.merge("RGBA", (r, r, r, Image.new("L", (w, h), 255)))
        else:
            return None
    except Exception:
        return None

    if tex.get("m_ColorSpace", 1) == 0 or fmt in (15, 18, 26, 27):
        # Linear texture: stored as sRGB like the others (rsaber samples them as sRGB).
        def to_srgb(v):
            return v * 12.92 if v <= 0.0031308 else 1.055 * v ** (1.0 / 2.4) - 0.055
        lut = [max(0, min(255, int(round(255.0 * to_srgb(i / 255.0))))) for i in range(256)]
        r, g, b, a = img.split()
        img = Image.merge("RGBA", (r.point(lut), g.point(lut), b.point(lut), a))
    return img


NOISE3D_FILE = "noise3d.tex"


class Noise3DStore:
    """3D noise texture of the emission (Beat Saber: _SDFNoiseTex), one per environment: "RTX4",
    width, height, depth, then the red channel (R8) of mip level 0."""

    def __init__(self, env):
        self.env = env
        self.key = None
        self.data = None

    def add(self, mat, prop):
        """True, if the texture is the noise texture of the environment."""
        entry = next((e for e in mat["m_SavedProperties"]["m_TexEnvs"] if e["first"] == prop), None)
        tex = mat["__file"].deref(entry["second"]["m_Texture"]) if entry is not None else None
        if tex is None or tex.get("__class_id") != 117:
            return False
        key = (tex["__file"].name, tex["__path_id"])
        if self.key is not None:
            return key == self.key
        w, h, d, fmt = tex.get("m_Width", 0), tex.get("m_Height", 0), tex.get("m_Depth", 0), tex.get("m_Format")
        bpp = {1: 1, 63: 1, 3: 3, 4: 4, 5: 4}.get(fmt)
        data = _texture_data(self.env, tex)
        if bpp is None or data is None or not (0 < w <= 256 and 0 < h <= 256 and 0 < d <= 256) or len(data) < w * h * d * bpp:
            return False
        first = 1 if fmt == 5 else 0  # ARGB32: red is the second byte
        r = bytes(data[first:w * h * d * bpp:bpp])
        if tex.get("m_ColorSpace", 1) == 1:
            # sRGB texture: stored linear (rsaber samples it as R8).
            def to_linear(v):
                return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4
            r = r.translate(bytes(max(0, min(255, int(round(255.0 * to_linear(i / 255.0))))) for i in range(256)))
        self.key = key
        self.data = (w, h, d, r)
        return True

    def write(self, pack_dir):
        if self.data is None:
            return None
        w, h, d, r = self.data
        with open(os.path.join(pack_dir, NOISE3D_FILE), "wb") as f:
            f.write(b"RTX4" + struct.pack("<III", w, h, d) + r)
        return NOISE3D_FILE


class TextureStore:
    """Textures of the environment surfaces, see TEX_ARRAY_SIZE."""

    def __init__(self, env):
        self.env = env
        self.index = {}  # (file, path id) -> layer or None
        self.layers = []  # PIL images

    def add(self, mat, prop):
        """Layer of a texture of a material (property name), None if not available."""
        entry = next((e for e in mat["m_SavedProperties"]["m_TexEnvs"] if e["first"] == prop), None)
        tex = mat["__file"].deref(entry["second"]["m_Texture"]) if entry is not None else None
        if tex is None or tex.get("__class_id") != 28:
            return None
        key = (tex["__file"].name, tex["__path_id"])
        if key not in self.index:
            img = _texture_rgba_image(self.env, tex) if len(self.layers) < TEX_ARRAY_MAX_LAYERS else None
            if img is None:
                self.index[key] = None
            else:
                from PIL import Image
                # Enlarged like the GPU samples the texture (bilinear), reduced with Lanczos.
                for axis in (0, 1):
                    size = list(img.size)
                    if size[axis] != TEX_ARRAY_SIZE:
                        filt = Image.BILINEAR if size[axis] < TEX_ARRAY_SIZE else Image.LANCZOS
                        size[axis] = TEX_ARRAY_SIZE
                        img = img.resize(tuple(size), filt)
                self.index[key] = len(self.layers)
                self.layers.append(img)
        return self.index[key]

    @staticmethod
    def st(mat, prop):
        """Scale and offset of the texture coordinates of a texture property."""
        entry = next((e for e in mat["m_SavedProperties"]["m_TexEnvs"] if e["first"] == prop), None)
        if entry is None:
            return [1.0, 1.0, 0.0, 0.0]
        sc, of = entry["second"]["m_Scale"], entry["second"]["m_Offset"]
        return [round(sc["x"], 6), round(sc["y"], 6), round(of["x"], 6), round(of["y"], 6)]

    def write(self, pack_dir):
        """Texture array file: "RTX3", size, mip count, layer count, then RGBA8 (sRGB) layer by
        layer, each layer with all mip levels. Returns the file name or None."""
        if not self.layers:
            return None
        from PIL import Image
        size = TEX_ARRAY_SIZE
        mips = size.bit_length()
        out = bytearray(b"RTX3" + struct.pack("<III", size, mips, len(self.layers)))
        for img in self.layers:
            level = img
            for m in range(mips):
                s = max(1, size >> m)
                if level.size != (s, s):
                    level = level.resize((s, s), Image.BOX)
                out += level.tobytes()
        with open(os.path.join(pack_dir, TEX_ARRAY_FILE), "wb") as f:
            f.write(out)
        return TEX_ARRAY_FILE


def export_baked(scene, pack_dir):
    """Baked lighting of the environment (Beat Saber: BakedLightDataLoader, BakedReflectionProbe):
    2 lightmaps and 2 reflection probe cube maps whose color channels are the light of up to 6
    bake ids (lightmap1.tex, lightmap2.tex, probe1.tex, probe2.tex) and the lights of the bake
    ids (colored by the light show): one LightmapLightWithIds per bake id (newer environments)
    or one LightmapLightsWithIds for all bake ids (older environments)."""
    env = scene.env
    loader = probe = None
    bake_lights = []
    bake_light_sets = []
    for node in scene.nodes:
        for cls, comp in node.comps:
            if cls == "BakedLightDataLoader":
                loader = (node, comp)
            elif cls == "BakedReflectionProbe":
                probe = (node, comp)
            elif cls == "LightmapLightWithIds" and node.active:
                bake_lights.append({
                    "bake_id": comp.get("_bakeId", 0),
                    "mix": comp.get("_mixType", 0),
                    "intensity": round(comp.get("_intensity", 1.0), 5),
                    "probe_intensity": round(comp.get("_probeIntensity", 1.0), 5),
                    "lights": [[d["_lightId"], round(d.get("_intensity", 1.0), 5), round(d.get("_probeHighlightsIntensityMultiplier", 1.0), 5)] for d in _light_intensity_data(comp)],
                })
            elif cls == "LightmapLightsWithIds" and node.active:
                bake_light_sets.append({
                    "max_total": round(comp.get("_maxTotalIntensity", 1.0), 5),
                    "lights": [[d["_lightId"], d.get("_bakeId", 0), round(d.get("_intensity", 1.0), 5), round(d.get("_weight", 0.0), 5)] for d in _light_intensity_data(comp)],
                })

    if not bake_lights and not bake_light_sets:
        return None  # Without bake ids the baked light is black.

    out = {"bake_lights": sorted(bake_lights, key=lambda b: b["bake_id"])}
    if bake_light_sets:
        out["bake_light_sets"] = bake_light_sets

    if loader is not None:
        so = loader[1]["__file"].deref(loader[1].get("_lightmapData"))
        files = []
        for i, key in enumerate(("_lightmap1", "_lightmap2")):
            tex = so["__file"].deref(so.get(key)) if so is not None else None
            rgb = _texture_rgb(env, tex) if tex is not None else None
            if rgb is not None:
                _write_rgb_texture(os.path.join(pack_dir, "lightmap%d.tex" % (i + 1)), rgb)
                files.append("lightmap%d.tex" % (i + 1))
            else:
                files.append("")
        if any(files):
            out["lightmaps"] = files

    if probe is not None:
        node, comp = probe
        so = comp["__file"].deref(comp.get("_reflectionProbeData"))
        files = []
        for i, key in enumerate(("_reflectionProbeCubemap1", "_reflectionProbeCubemap2")):
            tex = so["__file"].deref(so.get(key)) if so is not None else None
            rgb = _texture_rgb(env, tex) if tex is not None else None
            if rgb is not None:
                _write_rgb_texture(os.path.join(pack_dir, "probe%d.tex" % (i + 1)), rgb, MAX_PROBE_SIZE)
                files.append("probe%d.tex" % (i + 1))
            else:
                files.append("")
        if any(files):
            size = vec3(comp.get("_size", {"x": 0, "y": 0, "z": 0}))
            center = vadd(node.pos, vec3(comp.get("_offset", {"x": 0, "y": 0, "z": 0})))
            lo = to_rs_v(vsub(center, vscale(size, 0.5)))
            hi = to_rs_v(vadd(center, vscale(size, 0.5)))
            out["probe"] = {
                "cubemaps": files,
                "pos": to_rs_v(node.pos),
                "min": [min(a, b) for a, b in zip(lo, hi)],
                "max": [max(a, b) for a, b in zip(lo, hi)],
            }

    return out


def srgb4(c, default):
    return [round(c[k], 4) for k in ("r", "g", "b", "a")] if c is not None else default


# Textures with metallic, emission, occlusion and smoothness in their channels and the reflection
# colored by the vertex color (Custom/SimpleLit, disassembled for DaftPunk's helmets). The other
# materials with a part of these keywords have other shader variants.
MPM_KEYWORDS = {"METAL_SMOOTHNESS_TEXTURE", "_METALLIC_TEXTURE_MPM_R", "_SMOOTHNESS_TEXTURE_MPM_A", "OCCLUSION", "_OCCLUSION_SOURCE_MPM_B",
                "_EMISSIONTEXTURE_SIMPLE", "_EMISSION_TEXTURE_SOURCE_MPM_G", "_EMISSIONCOLORTYPE_WHITEBOOST", "ENABLE_EMISSION_ANGLE_DISAPPEAR",
                "OCCLUSION_BEFORE_EMISSION", "_VERTEXMODE_COLOR"}


def is_mpm(kws):
    return MPM_KEYWORDS <= set(kws) and not any(k in kws for k in ("DIFFUSE", "SPECULAR", "LIGHTMAP"))


def material_mpm(kws, fl, layer):
    out = {
        "tex": layer,
        "grayscale": round(fl.get("_ReflectionProbeGrayscale", 0.0), 5),
        "white_offset": round(fl.get("_WhiteOffset", 0.0), 5),
        "colored_metal": round(fl.get("_ColoredMetalMultiplier", 0.0), 5),
        "occlusion": round(fl.get("_OcclusionIntensity", 1.0), 5),
        "threshold_angle": round(fl.get("_ThresholdAngle", 0.0), 5),
    }
    if "ENABLE_RIM_DIM" in kws:
        # Darker and less smooth where the surface is seen from the side (Helmet01).
        out["rim"] = [round(fl.get("_Rim" + k, 0.0), 5) for k in ("Scale", "Offset", "Darkening", "Smoothness", "CameraDistanceOffset", "CameraDistanceScale")]
    return out


def material_dissolve(kws, fl, col):
    """Dissolve of a surface along an axis (world space, from the origin of the renderer): nothing
    is drawn where dot(position, axis * sign(progress)) < start + |progress| * (end - start), next
    to it the color saturate(1 - distance * falloff)^3 * alpha is mixed in. None if none."""
    if not {"DISSOLVE", "DISSOLVE_COLOR", "DISSOLVE_PROGRESS", "_DISSOLVE_SPACE_WORLD_CENTERED"} <= set(kws) or "DISSOLVE_TEXTURE" in kws:
        return None
    if fl.get("_InvertDissolve", 0.0) > 0.5 or fl.get("_CutColorBacksideFalloff", 1.0) != 1.0:
        print("  Inverted dissolve or another falloff of the back side is not supported")
        return None
    c = col.get("_DissolveColor") or {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}
    return {
        "axis": to_rs_v(vec4_xyz(col.get("_DissolveAxisVector"))),
        "progress": round(fl.get("_DissolveProgress", 0.0), 5),
        "range": [round(fl.get("_DissolveStartValue", 0.0), 5), round(fl.get("_DissolveEndValue", 1.0), 5)],
        "falloff": round(fl.get("_CutColorFalloff", 1.0), 5),
        "color": [round(c[k], 5) for k in ("r", "g", "b", "a")],
        "intensity": round(fl.get("_DissolveColorIntensity", 1.0), 5),
    }


def emission_mode(mat, kws=None):
    """Source of the emission of Custom/SimpleLit supported by rsaber: 1 emission texture
    (_EMISSIONTEXTURE_SIMPLE), 3 3D noise (_EMISSION_TEXTURE_SOURCE_SDF), 2 vertex color
    (_VERTEXMODE_EMISSION), 0 none."""
    kws = material_keywords(mat) if kws is None else kws
    if "_EMISSIONTEXTURE_FLIPBOOK" in kws and "FLIPBOOK_BLENDING_OFF" in kws:
        return 1  # See material_emission.
    if is_mpm(kws):
        return 1  # Green channel of the texture, see material_mpm.
    if "_EMISSIONTEXTURE_SIMPLE" in kws:
        if "_EMISSION_TEXTURE_SOURCE_SDF" in kws:
            return 3
        if "_EMISSION_TEXTURE_SOURCE_FILL" in kws or "_EMISSION_TEXTURE_SOURCE_MPM_G" in kws:
            return 0
        return 1
    if "_VERTEXMODE_EMISSION" in kws:
        return 2
    return 0


def _uv2(c, default):
    return [round(c["r"], 6), round(c["g"], 6)] if c is not None else default


def material_emission(scene, mat, kws, fl, col, light_entries):
    """Emission of Custom/SimpleLit (see emission_mode), None if none: the emission (2 channels)
    of the source, distorted (DISTORTION_SIMPLE, _DISTORTION_TARGET_EMISSIONTEX), masked
    (EMISSION_MASK, SECONDARY_EMISSION_MASK) and times the brightness gives the color (or the
    coordinate in a gradient texture, _EMISSIONCOLORTYPE_GRADIENT), without the SDF points and
    the float FX events of the light groups. light_entries: lights of the renderer [(light id,
    intensity, property, options)] (see material_lights)."""
    mode = emission_mode(mat, kws)
    if mode == 0:
        return None
    textures = getattr(scene, "textures", None)
    if mode == 2:
        prop = "_EmissionColor"
        out = {
            "mode": 2,
            "threshold": round(fl.get("_EmissionThreshold", 0.0), 5),
            "strength": round(fl.get("_EmissionStrength", 1.0), 5),
        }
    else:
        prop = "_EmissionTexColor"
        if textures is None:
            return None
        out = {
            "mode": mode,
            "uv_mul": _uv2(col.get("_InputUvMultiplier"), [1.0, 1.0]),
            "brightness": round(fl.get("_EmissionBrightness", 1.0), 5),
        }
        if mode == 1:
            mpm = is_mpm(kws)
            tex_prop = "_MetalSmoothnessTex" if mpm else "_EmissionTex"
            layer = textures.add(mat, tex_prop)
            if layer is None:
                return None
            out["tex"] = layer
            out["st"] = TextureStore.st(mat, tex_prop)
            out["speed"] = [0.0, 0.0] if mpm else _uv2(col.get("_EmissionTexSpeed"), [0.0, 0.0])
            if "_SECONDARY_UVS_IMPORT" in kws and "SECONDARY_UVS_EMISSION" in kws:
                out["uv1"] = True
            if "_EMISSIONTEXTURE_FLIPBOOK" in kws:
                # Flipbook without blending (RockMixtape's screens, disassembled): the cells of the
                # texture (columns, rows) are shown speed per second (song time with
                # _CUSTOM_TIME_SONG_TIME), each quarter of a cell in one channel (r, g, b, a). The
                # first nonloopable frames are only shown once. Vertices with uv.x + uv.y <= 0.01
                # don't glow. The uv is not multiplied nor moved by _EmissionTexSpeed.
                out["speed"] = [0.0, 0.0]
                out["uv_mul"] = [1.0, 1.0]
                out["flipbook"] = [round(fl.get("_FlipbookColumns", 1.0), 5), round(fl.get("_FlipbookRows", 1.0), 5),
                                   round(fl.get("_FlipbookSpeed", 1.0), 5), round(fl.get("_FlipbookNonloopableFrames", 0.0), 5)]
            if "DISTORTION_SIMPLE" in kws and "_DISTORTION_TARGET_EMISSIONTEX" in kws:
                layer = textures.add(mat, "_DistortionTex")
                if layer is not None:
                    out["distortion"] = {
                        "tex": layer,
                        "st": TextureStore.st(mat, "_DistortionTex"),
                        "panning": _uv2(col.get("_DistortionPanning"), [0.0, 0.0]),
                        "strength": round(fl.get("_DistortionStrength", 0.0), 5),
                        "axes": _uv2(col.get("_DistortionAxes"), [1.0, 1.0]),
                    }
        else:
            noise = getattr(scene, "noise3d", None)
            if noise is None or not noise.add(mat, "_SDFNoiseTex"):
                return None
            out["noise_scale"] = round(fl.get("_SDFNoiseScale", 1.0), 6)
            out["noise_offset"] = [round(c, 5) for c in vec4_xyz(col.get("_SDFNoiseOffset"))]
            out["noise_panning"] = [round(c, 5) for c in vec4_xyz(col.get("_SDFNoisePanning"))]
            out["noise_intensity"] = round(fl.get("_SDFNoiseIntensity", 1.0), 5)
            # SDF points (SDFArrayManager, see export_sdf_points): intensity of positive and
            # negative points.
            out["sdf"] = [round(fl.get("_SDFPointIntensity", 0.0), 5), round(fl.get("_SDFNegativeIntensity", 0.0), 5)]
        # Masks: emission * lerp(1, mask, intensity) or emission + mask * intensity (add). Masked add
        # isn't used: Prodigy's materials with it have no second mask.
        masks = (
            ("mask", "EMISSION_MASK", "_EmissionMask", "_MASKBLEND_ADD", "_MASKBLEND_MASKED_ADD"),
            ("mask2", "SECONDARY_EMISSION_MASK", "_SecondaryEmissionMask", "_SECONDARY_MASK_BLEND_ADD", "_SECONDARY_MASK_BLEND_MASKED_ADD"),
        )
        for key, kw, tex_prop, add_kw, masked_add_kw in masks:
            if kw not in kws:
                continue
            layer = textures.add(mat, tex_prop)
            if layer is None:
                continue
            out[key] = {
                "tex": layer,
                "st": TextureStore.st(mat, tex_prop),
                "speed": _uv2(col.get(tex_prop + "Speed"), [0.0, 0.0]),
                "intensity": round(fl.get(tex_prop + "Intensity", 1.0), 5),
                "add": add_kw in kws or masked_add_kw in kws,
            }
            if "_SECONDARY_UVS_IMPORT" in kws and "SECONDARY_UVS_" + ("EMISSION_MASK" if key == "mask" else "EMISSION_MASK2") in kws:
                # The second texture coordinates of the mesh, without _InputUvMultiplier (disassembled).
                out[key]["uv1"] = True
        if "_EMISSIONCOLORTYPE_GRADIENT" in kws:
            layer = textures.add(mat, "_EmissionGradientTex")
            if layer is not None:
                out["gradient"] = {
                    "tex": layer,
                    "st": TextureStore.st(mat, "_EmissionGradientTex"),
                    "pos": round(fl.get("_EmissionGradientPosition", 0.5) % 1.0, 5),
                    "speed": round(fl.get("_EmissionGradientPanningSpeed", 0.0), 5),
                    "intensity": round(fl.get("_EmissionGradientIntensity", 1.0), 5),
                    "alpha": fl.get("_EmissionGradientAffectsAlpha", 0.0) > 0.5,
                }
        if "_CUSTOM_TIME_FREEZE" in kws:
            out["time_freeze"] = True
        if fl.get("_TimeOffset", 0.0):
            out["time_offset"] = round(fl["_TimeOffset"], 5)
    out["color"] = srgb4(col.get(prop), [0.0, 0.0, 0.0, 1.0])
    out["fog_suppression"] = round(fl.get("_EmissionFogSuppression" if mode == 1 and is_mpm(kws) else "_MainEffectFogSuppression", 0.0), 5)
    light = next((e for e in light_entries if e[2] == prop), None)
    if light is not None:
        out["light"] = [light[0]] + list(light[3] or [round(light[1], 5), 0.0, 0, 1.0, False, False])
    if mode == 1 and "flipbook" in out and "_VERTEXMODE_EMISSION" in kws:
        # Also the emission of the vertex color. Only one emission color per instance: supported if
        # both are set by the same light with another alpha multiplier (RockMixtape's screens).
        light2 = next((e for e in light_entries if e[2] == "_EmissionColor"), None)
        opts, opts2 = (light[3] if light else None), (light2[3] if light2 else None)
        if opts and opts2 and light[0] == light2[0] and list(opts)[1:] == list(opts2)[1:] and opts[1] == 0.0 and not any(opts[k] for k in (2, 4, 5)) and opts[0] > 0.0:
            out["vertex"] = [round(fl.get("_EmissionThreshold", 0.0), 5), round(fl.get("_EmissionStrength", 1.0), 5), round(opts2[0] / opts[0], 5)]
        else:
            print("  Material {}: the vertex color emission is not supported".format(mat.get("m_Name")))
    return out


def uv_random_groups(scene):
    """Random _AdditiveUVOffset of the renderers (Metallica's pillars): a
    MaterialPropertyBlockControllerArrayRandomValueSetter sets one random vector between min and
    max when it starts on all its controllers. {(file, path id of the renderer): {group, min, max}}."""
    out, group = {}, 0
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "MaterialPropertyBlockControllerArrayRandomValueSetter" or comp.get("_propertyName") != "_AdditiveUVOffset" or not node.active:
                continue
            mn, mx = comp["_min"], comp["_max"]
            entry = {"group": group, "min": [round(mn["x"], 5), round(mn["y"], 5)], "max": [round(mx["x"], 5), round(mx["y"], 5)]}
            group += 1
            for cp in comp.get("_materialPropertyBlockControllers", []):
                ctrl = comp["__file"].deref(cp)
                for rp in (ctrl or {}).get("_renderers", []):
                    r = ctrl["__file"].deref(rp)
                    if r is not None:
                        out[(r["__file"].name, r["__path_id"])] = entry
    return out


def material_second_light(kws, fl, col, light_entries):
    """Second color of a surface besides the emission, None if none (disassembled SimpleLit):
    - PRIVATE_POINT_LIGHT: diffuse light max(dot(n, l), 0) / distance^2 *
      _PrivatePointLightIntensity * _PrivatePointLightColor of a point (POINT_LIGHT_IS_LOCAL: in
      object space).
    - _RIMLIGHT_LERP: the color is mixed with _RimLightColor * its alpha * _RimLightIntensity by
      smoothstep((1 - |dot(n, view)| - _RimLightEdgeStart) / (1 - _RimLightEdgeStart)).
    The color (linear) of the material or a light."""
    if "PRIVATE_POINT_LIGHT" in kws and "DIFFUSE" in kws:
        prop = "_PrivatePointLightColor"
        out = {
            "kind": 2 if "POINT_LIGHT_IS_LOCAL" in kws else 1,
            "pos": to_rs_v(vec4_xyz(col.get("_PrivatePointLightPosition"))),
            "intensity": round(fl.get("_PrivatePointLightIntensity", 1.0), 5),
        }
        color = srgb4(col.get(prop), [0.0, 0.0, 0.0, 0.0])  # HDR property: already linear.
    elif "_RIMLIGHT_LERP" in kws and "DIRECTIONAL_RIM" not in kws and "RIMLIGHT_INVERT" not in kws:
        prop = "_RimLightColor"
        out = {
            "kind": 3,
            "edge": round(fl.get("_RimLightEdgeStart", 0.0), 5),
            "intensity": round(fl.get("_RimLightIntensity", 1.0), 5),
        }
        color = srgb4(col.get(prop), [0.0, 0.0, 0.0, 0.0])
        color = [round(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4, 6) for c in color[:3]] + color[3:]
    else:
        return None
    out["color"] = color
    light = next((e for e in light_entries if e[2] == prop), None)
    if light is not None:
        out["light"] = [light[0]] + list(light[3] or [round(light[1], 5), 0.0, 0, 1.0, False, False])
    return out


def material_entry(scene, mat, light_entries=(), uv_random=False):
    """Shading of a surface like Beat Saber's environment shader (Custom/SimpleLit):
    ambient + 5 directional lights (diffuse, specular) + reflections + bloom fog.
    light_entries: lights of the renderer, see material_emission. uv_random: the renderer has a
    random _AdditiveUVOffset (see uv_random_groups)."""
    shader = scene.shader_name(mat)
    kws = material_keywords(mat)
    fl = mat_props(mat, "m_Floats")
    col = mat_props(mat, "m_Colors")
    textures = getattr(scene, "textures", None)

    if shader == "Custom/SimpleLit":
        entry = {
            "color": srgb3(col.get("_Color"), [1.0, 1.0, 1.0]),
            "nominal": srgb3(col.get("_NominalDiffuseLevel"), [0.0, 0.0, 0.0]),
            "ambient_mul": round(fl.get("_AmbientMultiplier", 1.0), 4),
            "ambient_min": round(fl.get("_AmbientMinimalValue", 0.0), 4),
            "diffuse": "DIFFUSE" in kws,
            "specular": "SPECULAR" in kws,
            "smoothness": round(fl.get("_Smoothness", 0.5), 4),
            "metallic": round(fl.get("_Metallic", 0.0), 4),
            "specular_intensity": round(fl.get("_SpecularIntensity", 1.0), 4),
            "reflection": round(fl.get("_ReflectionProbeIntensity", 1.0), 4) if "REFLECTION_PROBE" in kws else 0.0,
            "fog": "FOG" in kws,
            "height_fog": "HEIGHT_FOG" in kws,
            "fog_start": round(fl.get("_FogStartOffset", 0.0), 4),
            "fog_scale": round(fl.get("_FogScale", 1.0), 4),
            "fog_height_scale": round(fl.get("_FogHeightScale", 1.0), 4),
            "fog_height_offset": round(fl.get("_FogHeightOffset", 0.0), 4),
            # Baked lighting (see export_baked): lightmap colored by the lights, reflection probe
            # (box projection), metallic and smoothness scaled by the vertex color (r, a).
            "lightmap": "LIGHTMAP" in kws,
            # Without MULTIPLY_REFLECTIONS (only DaftPunk's Helmet02) only with the reflection of
            # material_mpm.
            "probe": "REFLECTION_PROBE" in kws and ("MULTIPLY_REFLECTIONS" in kws or is_mpm(kws)),
            "box": "REFLECTION_PROBE_BOX_PROJECTION" in kws,
            "box_size_offset": to_rs_s(vec4_xyz(col.get("_ReflectionProbeBoxProjectionSizeOffset"))) if "REFLECTION_PROBE_BOX_PROJECTION_OFFSET" in kws else [0.0, 0.0, 0.0],
            "box_pos_offset": to_rs_v(vec4_xyz(col.get("_ReflectionProbeBoxProjectionPositionOffset"))) if "REFLECTION_PROBE_BOX_PROJECTION_OFFSET" in kws else [0.0, 0.0, 0.0],
            "vertex_ms": "_VERTEXMODE_METALSMOOTHNESS" in kws,
            # Unity CullMode (0 off, 1 front, 2 back), rsaber doesn't draw the back faces with 2.
            "cull": int(fl.get("_Cull", 0)),
        }
        # Dirt texture (OCCLUSION): the lit color is multiplied by 1 + intensity * (dirt - 1).
        if "OCCLUSION" in kws and not any(k.startswith("_OCCLUSION_SOURCE") for k in kws) and textures is not None:
            layer = textures.add(mat, "_DirtTex")
            if layer is not None:
                uvm = col.get("_InputUvMultiplier", {"r": 1.0, "g": 1.0})
                st = TextureStore.st(mat, "_DirtTex")
                uv1 = "_SECONDARY_UVS_IMPORT" in kws and "SECONDARY_UVS_OCCLUSION" in kws
                entry["dirt"] = {
                    "tex": layer,
                    "st": st if uv1 else [round(st[0] * uvm["r"], 6), round(st[1] * uvm["g"], 6), st[2], st[3]],
                    "intensity": round(fl.get("_OcclusionIntensity", 1.0), 5),
                }
                if uv1:
                    entry["dirt"]["uv1"] = True  # Prodigy's runway
        # Secondary texture coordinates (_SECONDARY_UVS_ADDITIVE_OFFSET, disassembled): uv0 *
        # _InputUvMultiplier + _AdditiveUVOffset, for the textures with their SECONDARY_UVS_*
        # keyword. The offset of the material, or random (see uv_random_groups).
        second = material_second_light(kws, fl, col, light_entries)
        if second is not None:
            entry["light2"] = second
        additive = "_SECONDARY_UVS_ADDITIVE_OFFSET" in kws
        offset = [0.0, 0.0] if uv_random else _uv2(col.get("_AdditiveUVOffset"), [0.0, 0.0])

        def add_offset(st):
            return [st[0], st[1], round((st[2] + offset[0] * st[0]) % 1.0, 6), round((st[3] + offset[1] * st[1]) % 1.0, 6)]

        # Detail texture (OCCLUSION_DETAIL): the color is multiplied by 1 + intensity * (detail - 1),
        # with OCCLUSION_BEFORE_EMISSION without the emission.
        if "OCCLUSION_DETAIL" in kws and textures is not None and (additive or "SECONDARY_UVS_OCCLUSION_DETAIL" not in kws) \
                and (fl.get("_OcclusionDetailIntensity", 1.0) != 0.0 or uv_random):  # Metallica's pillars: 0, set by float FX events.
            layer = textures.add(mat, "_DirtDetailTex")
            if layer is not None:
                secondary = "SECONDARY_UVS_OCCLUSION_DETAIL" in kws
                st = TextureStore.st(mat, "_DirtDetailTex")
                if secondary:
                    st = add_offset(st)
                uvm = _uv2(col.get("_InputUvMultiplier"), [1.0, 1.0])
                if uvm == [1.0, 1.0] or not (secondary and uv_random):
                    entry["detail"] = {
                        "tex": layer,
                        "st": [round(st[0] * uvm[0], 6), round(st[1] * uvm[1], 6), st[2], st[3]],
                        "intensity": round(fl.get("_OcclusionDetailIntensity", 1.0), 5),
                        "before_emission": "OCCLUSION_BEFORE_EMISSION" in kws,
                        "additive": secondary and uv_random,
                    }
        emission = material_emission(scene, mat, kws, fl, col, light_entries)
        if emission is not None and emission["mode"] == 1 and additive and "SECONDARY_UVS_EMISSION" in kws:
            emission["st"] = add_offset(emission["st"])
            emission["additive"] = uv_random
        if emission is not None:
            entry["emission"] = emission
            if emission["mode"] == 1 and is_mpm(kws):
                entry["mpm"] = material_mpm(kws, fl, emission["tex"])
        dissolve = material_dissolve(kws, fl, col)
        if dissolve is not None and "detail" not in entry and "light2" not in entry:
            entry["dissolve"] = dissolve
        # Smoothness reduced where the normal changes fast (less flickering reflections).
        if "SPECULAR_ANTIFLICKER" in kws:
            entry["antiflicker"] = [round(fl.get("_AntiflickerDistanceOffset", 0.0), 5), round(fl.get("_AntiflickerDistanceScale", 1.0), 5), round(fl.get("_AntiflickerStrength", 0.0), 5)]
        # Displaced vertices (_VERTEXMODE_DISPLACEMENT, disassembled vertex shader): vertex +=
        # normal * value * vertex color b * _DisplacementStrength * _DisplacementAxisMultiplier
        # (object space), shaded as usual. value: the spectrogram (_SPECTROGRAM_FLAT, set by a
        # SpectrogramRow), else 1 (index -3); the strength can be set by a
        # SpectrogramRowPropertyAnimator (e.g. Monstercat2's teeth).
        # Spatial and bidirectional (Lattice's cubes, Coldplay's ribbons): vertex += (vertex color
        # rgb * 2 - 1) * _DisplacementAxisMultiplier * _DisplacementStrength [* mask texture].
        # Not supported: spatial only (Queen's tunnel bricks: vertex color * strength^2, strength
        # 0.0003, not visible).
        # With _VERTEXDISPLACEMENT_MASK_SOURCE_3D_TEXTURE (Coldplay's spheres) the displacement
        # along the normal is multiplied by a 3D noise texture at the world position.
        spectro = "_SPECTROGRAM_FLAT" in kws and fl.get("_UseSpectrogram", 1.0) > 0.5
        plain = not any(k in kws for k in ("VERTEXDISPLACEMENT_MASK", "DISPLACEMENT_BIDIRECTIONAL", "DISPLACEMENT_SPATIAL")) and not any(k.startswith("_VERTEXDISPLACEMENT_MASK_SOURCE") for k in kws)
        if "_VERTEXMODE_DISPLACEMENT" in kws and (spectro or plain):
            axis = vec4_xyz(col.get("_DisplacementAxisMultiplier") or {"r": 1.0, "g": 1.0, "b": 1.0, "a": 0.0})
            strength = round(fl.get("_DisplacementStrength", 1.0), 5)
            entry["spectrogram"] = {"peak": to_rs_v(axis), "strength": strength, "falloff": True, "displace": True}
            if not spectro:
                entry["spectrogram"]["index"] = -3
        elif "_VERTEXMODE_DISPLACEMENT" in kws and "DISPLACEMENT_SPATIAL" in kws and "DISPLACEMENT_BIDIRECTIONAL" in kws \
                and not any(k.startswith("_VERTEXDISPLACEMENT_MASK_SOURCE") for k in kws):
            axis = vec4_xyz(col.get("_DisplacementAxisMultiplier") or {"r": 1.0, "g": 1.0, "b": 1.0, "a": 0.0})
            sp = {"peak": to_rs_v(axis), "strength": round(fl.get("_DisplacementStrength", 1.0), 6), "falloff": True, "displace": True, "spatial": True, "index": -3}
            layer = textures.add(mat, "_VertexDisplacementMask") if "VERTEXDISPLACEMENT_MASK" in kws and textures is not None else None
            if "VERTEXDISPLACEMENT_MASK" not in kws or layer is not None:
                if layer is not None:
                    sp["mask"] = {
                        "tex": layer,
                        "st": TextureStore.st(mat, "_VertexDisplacementMask"),
                        "speed": _uv2(col.get("_VertexDisplacementMaskSpeed"), [0.0, 0.0]) + [0.0],
                        "mul": round(fl.get("_VertexDisplacementMaskMultiplier", 1.0), 5),
                        "offset": round(fl.get("_VertexDisplacementMaskOffset", 0.0), 5),
                    }
                entry["spectrogram"] = sp
        elif "_VERTEXMODE_DISPLACEMENT" in kws and "VERTEXDISPLACEMENT_MASK" in kws and "_VERTEXDISPLACEMENT_MASK_SOURCE_3D_TEXTURE" in kws \
                and "DISPLACEMENT_SPATIAL" not in kws and "DISPLACEMENT_BIDIRECTIONAL" not in kws:
            noise = getattr(scene, "noise3d", None)
            if noise is not None and noise.add(mat, "_VertexDisplacement3DTexture"):
                axis = vec4_xyz(col.get("_DisplacementAxisMultiplier") or {"r": 1.0, "g": 1.0, "b": 1.0, "a": 0.0})
                entry["spectrogram"] = {
                    "peak": to_rs_v(axis), "strength": round(fl.get("_DisplacementStrength", 1.0), 6), "falloff": True, "displace": True, "index": -3,
                    "mask": {
                        "noise": True,
                        "st": [round(c, 6) for c in vec4_xyz(col.get("_VertexDisplacement3DTexOffset"))] + [round(fl.get("_VertexDisplacement3DTexScale", 1.0), 6)],
                        "speed": [round(c, 6) for c in vec4_xyz(col.get("_VertexDisplacement3DTexPanning"))],
                        "mul": round(fl.get("_VertexDisplacementMaskMultiplier", 1.0), 5),
                        "offset": round(fl.get("_VertexDisplacementMaskOffset", 0.0), 5),
                    },
                }
        return entry

    if shader in SPECTROGRAM_SHADERS:
        # Beat Saber Custom/Spectrogram (disassembled): the vertices move down by
        # (1 - _SpectrogramData[uv.x * 63]) * _PeakOffset * uv.y (object space), shaded like
        # SimpleLit without ambient light, reflections and bloom fog (diffuse * _Color * 0.96 (1 -
        # metallic) + specular * lerp(0.04, diffuse * _Color, metallic) * _SpecularIntensity), then
        # mixed with 0.1 below the height fog (1 - smoothstep((y - (start + height)) / height)).
        peak = vec4_xyz(col.get("_PeakOffset"))
        return {
            "color": srgb3(col.get("_Color"), [1.0, 1.0, 1.0]),
            "nominal": [0.0, 0.0, 0.0],
            "diffuse": "DIFFUSE" in kws,
            "specular": "SPECULAR" in kws,
            "smoothness": round(fl.get("_Smoothness", 0.5), 4),
            "metallic": round(fl.get("_Metallic", 0.0), 4),
            "specular_intensity": round(fl.get("_SpecularIntensity", 1.0), 4),
            "cull": int(fl.get("_Cull", 0)),
            "spectrogram": {"peak": to_rs_v(peak), "falloff": "LIGHT_FALLOFF" in kws},
        }

    if shader == "Custom/Mirror":
        # Mirror floor: lightmap * tint (Beat Saber also adds the mirrored scene, which rsaber
        # approximates with the reflections of the lights) * dirt texture, fogged.
        entry = {
            "color": srgb3(col.get("_TintColor"), [1.0, 1.0, 1.0]),
            "nominal": [0.0, 0.0, 0.0],
            "ambient_mul": 1.0,
            "ambient_min": 0.0,
            "diffuse": False,
            "specular": False,
            "smoothness": 0.8,
            "metallic": round(fl.get("_Metallic", 0.0), 4),
            "specular_intensity": 1.0,
            "reflection": 0.5,
            "fog": True,
            "height_fog": False,
            "fog_start": round(fl.get("_FogStartOffset", 0.0), 4),
            "fog_scale": round(fl.get("_FogScale", 1.0), 4),
            "fog_height_scale": 1.0,
            "fog_height_offset": 0.0,
            "lightmap": "LIGHTMAP" in kws,
        }
        if not entry["lightmap"]:
            entry["diffuse"] = entry["specular"] = True
        if "ENABLE_DIRT" in kws and textures is not None:
            layer = textures.add(mat, "_DirtTex")
            if layer is not None:
                entry["dirt"] = {
                    "tex": layer,
                    "st": TextureStore.st(mat, "_DirtTex"),
                    "intensity": round(fl.get("_DirtIntensity", 1.0), 5),
                }
        return entry

    # Other shaders (water, ...): their color with reflections, fogged.
    base = col.get("_TintColor") if shader == "Custom/Mirror" else None
    if base is None:
        base = col.get("_Color")
    return {
        "color": srgb3(base, [0.5, 0.5, 0.5]),
        "nominal": [0.0, 0.0, 0.0],
        "ambient_mul": 1.0,
        "ambient_min": 0.0,
        "diffuse": True,
        "specular": True,
        "smoothness": round(min(fl.get("_Smoothness", fl.get("_Glossiness", 0.5)), 0.95), 4),
        "metallic": round(fl.get("_Metallic", 0.0), 4),
        "specular_intensity": round(fl.get("_SpecularIntensity", 1.0), 4),
        "reflection": 0.5,
        "fog": True,
        "height_fog": bool(fl.get("_EnableHeightFog", 0)),
        "fog_start": round(fl.get("_FogStartOffset", 0.0), 4),
        "fog_scale": round(fl.get("_FogScale", 1.0), 4),
        "fog_height_scale": round(fl.get("_FogHeightScale", 1.0), 4),
        "fog_height_offset": round(fl.get("_FogHeightOffset", 0.0), 4),
    }


def light_mix(comp):
    """Light ids of a RuntimeLightWithIds (DirectionalLightWithIds, ...TintColorWithLightId)."""
    ids = [[d.get("_lightId", -1), round(d.get("_intensity", 1.0), 5)] for d in comp.get("_lightIntensityData", [])]
    return {
        "ids": [i for i in ids if i[0] >= 0],
        "mix": comp.get("_mixType", 0),
        "mul_alpha": bool(comp.get("_multiplyColorByAlpha", 1)),
        "intensity": round(comp.get("_intensity", 1.0), 4),
        "max_intensity": round(comp.get("_maxIntensity", 1.0), 4),
    }


def _euler_q(e):
    """Unity Quaternion.Euler (degrees): z, then x, then y."""
    def axis_q(axis, deg):
        h = math.radians(deg) / 2
        v = [0.0, 0.0, 0.0]
        v[axis] = math.sin(h)
        return (v[0], v[1], v[2], math.cos(h))
    return qmul(axis_q(1, e.get("y", 0.0)), qmul(axis_q(0, e.get("x", 0.0)), axis_q(2, e.get("z", 0.0))))


def _minmax(v, default=0.0):
    """MinMaxCurve as (min, max): constant or random between two constants."""
    if not isinstance(v, dict):
        return (default, default)
    state = v.get("minMaxState", 0)
    mx = v.get("scalar", default)
    if state == 3:
        return (v.get("minScalar", mx), mx)
    if state == 0:
        return (mx, mx)
    return None  # Curves are not supported.


def _minmax_curve_keys(v):
    """MinMaxCurve in the curve mode as keys [time, value * scalar, in slope, out slope]
    (constant: one key), None for other modes. Weighted keys are not supported."""
    if not isinstance(v, dict):
        return None
    state = v.get("minMaxState", 0)
    scalar = v.get("scalar", 1.0)
    if state == 0:
        return [[0.0, round(scalar, 6), 0.0, 0.0]]
    if state != 1:
        return None
    keys = v.get("maxCurve", {}).get("m_Curve", [])
    if not keys or any(k.get("weightedMode", 0) for k in keys):
        return None
    def fin(x):
        return x if math.isfinite(x) else 0.0  # Stepped tangents (infinite) are not supported.
    return [[round(k["time"], 6), round(k["value"] * scalar, 6), round(fin(k["inSlope"]) * scalar, 6), round(fin(k["outSlope"]) * scalar, 6)] for k in keys]


def _gradient_keys(g):
    """Unity Gradient -> ([(t, a)], [(t, r, g, b)])."""
    alphas = [(g.get("atime%d" % i, 0) / 65535.0, g["key%d" % i]["a"]) for i in range(g.get("m_NumAlphaKeys", 0))]
    colors = [(g.get("ctime%d" % i, 0) / 65535.0, g["key%d" % i]["r"], g["key%d" % i]["g"], g["key%d" % i]["b"]) for i in range(g.get("m_NumColorKeys", 0))]
    return alphas, colors


def export_particles(scene):
    """Dust (DustPS): simple particle systems with additive soft dots (material with the
    shader Custom/CustomParticles), emitted in a sphere or hemisphere."""
    out = []
    for n in scene.nodes:
        if not n.active or not n.name.startswith("DustPS"):
            continue
        ps = next((c for x, c in n.comps if x == 198), None)
        psr = next((c for x, c in n.comps if x == 199), None)
        if ps is None or psr is None or not psr.get("m_Enabled", 1):
            continue
        init, shape, emission = ps.get("InitialModule", {}), ps.get("ShapeModule", {}), ps.get("EmissionModule", {})
        shape_type = shape.get("type")
        if not shape.get("enabled") or shape_type not in (0, 2) or not emission.get("enabled", True):
            continue
        rate, life, speed, size = _minmax(emission.get("rateOverTime")), _minmax(init.get("startLifetime")), _minmax(init.get("startSpeed")), _minmax(init.get("startSize"))
        if None in (rate, life, speed, size) or init.get("size3D") or init.get("gravityModifier", {}).get("scalar", 0.0):
            continue

        start = init.get("startColor", {})
        if start.get("minMaxState", 0) != 0:
            continue
        color = start.get("maxColor", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})

        alpha_keys, color_keys = [], []
        col_module = ps.get("ColorModule", {})
        if col_module.get("enabled"):
            grad = col_module.get("gradient", {})
            if grad.get("minMaxState") == 1:
                alpha_keys, color_keys = _gradient_keys(grad.get("maxGradient", {}))

        mat = psr["__file"].deref(psr["m_Materials"][0]) if psr.get("m_Materials") else None
        if mat is None:
            continue
        sh = mat["__file"].deref(mat["m_Shader"])
        if sh is None or sh["m_ParsedForm"]["m_Name"] != "Custom/CustomParticles":
            continue
        kws = material_keywords(mat)
        floats = {e["first"]: e["second"] for e in mat["m_SavedProperties"]["m_Floats"]}
        tint = next((e["second"] for e in mat["m_SavedProperties"]["m_Colors"] if e["first"] == "_Color"), {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})

        if "VERTEX_COLOR" not in kws:
            # The particle colors are not used.
            color = {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}
            alpha_keys, color_keys = [], []

        def linear(c):
            return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

        # Emission positions: shape space (unit sphere * radius, dome along +z) -> world.
        # The shape scale applies after the shape rotation, so Beat Saber's dust (rotated
        # hemisphere, scale y 0.5) reaches high into the sky like in the game.
        srot = _euler_q(shape.get("m_Rotation", {}))
        spos = shape.get("m_Position", {"x": 0.0, "y": 0.0, "z": 0.0})
        sscale = shape.get("m_Scale", {"x": 1.0, "y": 1.0, "z": 1.0})
        spos = (spos["x"], spos["y"], spos["z"])
        sscale = (sscale["x"], sscale["y"], sscale["z"])

        def to_world(v, point):
            local = vmul(sscale, qrot(srot, v))
            if point:
                local = vadd(spos, local)
            w = qrot(n.rot, vmul(n.scale, local))
            return vadd(n.pos, w) if point else w

        cols = [to_world(e, False) for e in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))]
        origin = to_world((0.0, 0.0, 0.0), True)
        matrix = []
        for axis in (0, 2, 1):  # rsaber x, y, z = Unity x, z, y
            matrix += [round(cols[0][axis], 6), round(cols[1][axis], 6), round(cols[2][axis], 6), round(origin[axis], 5)]

        out.append({
            # MoveAndRotateWithMainCamera: the emitter keeps its offset to the main camera (the
            # dust of the game environments moves with the head, its particles stay in the world).
            "follow_camera": any(x == "MoveAndRotateWithMainCamera" for x, _ in n.comps),
            "hemisphere": shape_type == 2,
            "matrix": matrix,
            "radius": round(shape.get("radius", {}).get("value", 1.0), 5),
            "thickness": round(shape.get("radiusThickness", 1.0), 5),
            "rate": round(rate[1], 5),
            "max": int(init.get("maxNumParticles", 1000)),
            "life": [round(life[0], 5), round(life[1], 5)],
            "speed": [round(speed[0], 5), round(speed[1], 5)],
            "size": [round(size[0], 5), round(size[1], 5)],
            "color": [round(color[k], 5) for k in "rgba"],
            "alpha_keys": [[round(t, 5), round(a, 5)] for t, a in alpha_keys],
            "color_keys": [[round(c, 5) for c in key] for key in color_keys],
            "tint": [round(linear(tint[k]), 5) for k in "rgb"] + [round(tint["a"], 5)],
            "alpha_mul": round(floats.get("_AlphaMultiplier", 1.0), 5),
            "intensity": round(floats.get("_Intensity", 1.0), 5),
            "square_alpha": "SQUARE_ALPHA" in kws,
        })
    return out


def _srgb_to_linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


# Unity ParticleSystemShapeType (serialized ShapeModule.type) -> rsaber shape.
_TEX_PARTICLE_SHAPES = {0: "sphere", 2: "hemisphere", 5: "box", 18: "rect"}


def export_tex_particles(scene, pack_dir):
    """Particle systems driven by a light or by events (Beat Saber: ParticleSystemLightWithId,
    ParticleSystemEventEffect), e.g. the falling light bars of Dragons/Dragons2/Origins and the
    stars of DaftPunk/BTS. Custom/CustomParticles with MAIN_TEXTURE, drawn as textured quads
    (mesh particles with a quad mesh, or billboards). See particles.rs."""
    drivers, emit_events = {}, {}
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if not isinstance(name, str) or not comp.get("m_Enabled", 1):
                continue
            if name == "ParticleSystemLightWithId" and comp.get("_ID", -1) >= 0:
                driver = {"kind": "light", "id": comp["_ID"], "intensity": round(comp.get("_intensity", 1.0), 5),
                          "min_alpha": round(comp.get("_minAlpha", 0.0), 5), "set_color_only": bool(comp.get("_setColorOnly", 0))}
            elif name == "ParticleSystemLightWithIds":
                # RuntimeLightWithIds: colors of several lights mixed (max or add), see rsaber's
                # PackParticleDriver::Lights.
                ids = [[d.get("_lightId", -1), round(d.get("_intensity", 1.0), 5)] for d in comp.get("_lightIntensityData", []) if not d.get("_usesCompositeId", 0)]
                driver = {"kind": "lights", "ids": [i for i in ids if i[0] >= 0], "mix": comp.get("_mixType", 0),
                          "mul_alpha": bool(comp.get("_multiplyColorByAlpha", 1)), "intensity": round(comp.get("_intensity", 1.0), 5),
                          "max_intensity": round(comp.get("_maxIntensity", 1.0), 5), "min_alpha": round(comp.get("_minAlpha", 0.0), 5),
                          "set_color_only": bool(comp.get("_setColorOnly", 0))}
                if not driver["ids"]:
                    continue
            elif name == "ParticleSystemContinuousEventEffect":
                # Play (event value 1) or stop emitting (other values) by a beatmap event.
                for ref in comp.get("_particleSystems", []):
                    ps_node = scene.node_of_pptr(comp, ref)
                    if ps_node is not None:
                        emit_events[id(ps_node)] = comp.get("_beatmapEvent", 0)
                continue
            elif name == "ParticleSystemEventEffect":
                driver = {"kind": "event", "event": comp.get("_colorEvent", 0), "on_start": bool(comp.get("_lightOnStart", 0))}
                for key, out in (("_lightColor0", "color0"), ("_lightColor1", "color1"), ("_highlightColor0", "highlight0"), ("_highlightColor1", "highlight1")):
                    ref = color_ref(scene, comp, comp.get(key))
                    if ref is not None:
                        driver[out] = ref
            else:
                continue
            ps_node = scene.node_of_pptr(comp, comp.get("_particleSystem"))
            if ps_node is not None:
                drivers[id(ps_node)] = driver

    # Sub emitters (birth): the parent particle system emits moving emitters, the sub system emits
    # at their positions (e.g. the stars of BTS from StarEmitterPS with noise).
    parents = {}
    for node in scene.nodes:
        ps = next((c for x, c in node.comps if x == 198), None)
        if ps is None or not node.active or not ps.get("SubModule", {}).get("enabled"):
            continue
        for sub in ps["SubModule"].get("subEmitters", []):
            sub_ps = ps["__file"].deref(sub.get("emitter"))
            sub_node = scene.by_go.get((sub_ps["__file"].name, sub_ps["m_GameObject"]["m_PathID"])) if sub_ps is not None else None
            if sub_node is not None and sub.get("type", 0) == 0:
                parents[id(sub_node)] = (node, ps)

    out, textures = [], {}
    for n in scene.nodes:
        driver = drivers.get(id(n))
        if driver is None or not n.active:
            continue
        ps = next((c for x, c in n.comps if x == 198), None)
        psr = next((c for x, c in n.comps if x == 199), None)
        if ps is None or psr is None or not psr.get("m_Enabled", 1) or not ps.get("playOnAwake", True):
            continue
        init, shape, emission = ps.get("InitialModule", {}), ps.get("ShapeModule", {}), ps.get("EmissionModule", {})
        if not emission.get("enabled", 1):
            # E.g. Billie's SplashMesh (sub emitter of the rain ripples): the emission module is
            # off and no component switches it on, so there are never particles.
            print("  {}: particle system {} has no emission".format(scene.sf.name, n.name))
            continue
        kind = _TEX_PARTICLE_SHAPES.get(shape.get("type")) if shape.get("enabled") else None
        rate, life, speed, size = _minmax(emission.get("rateOverTime")), _minmax(init.get("startLifetime")), _minmax(init.get("startSpeed")), _minmax(init.get("startSize"))
        roll = _minmax(init.get("startRotation"))
        # 3D start rotation: billboards only use the z rotation (startRotation), so it is only
        # unsupported for meshes with x or y rotations.
        rot3d = init.get("rotation3D") and psr.get("m_RenderMode", 0) not in (0, 1, 2, 3) and any(
            _minmax(init.get(k)) != (0.0, 0.0) for k in ("startRotationX", "startRotationY"))
        if kind is None or None in (rate, life, speed, size, roll) or init.get("size3D") or rot3d or init.get("gravityModifier", {}).get("scalar", 0.0):
            print("  {}: particle system {} not supported".format(scene.sf.name, n.name))
            continue
        if emission.get("m_Bursts") or any(ps.get(m, {}).get("enabled") for m in ("NoiseModule", "RotationModule", "ForceModule", "ClampVelocityModule")):
            print("  {}: particle system {} uses unsupported modules".format(scene.sf.name, n.name))
            continue
        subs = [ps["__file"].deref(e.get("emitter")) for e in ps["SubModule"].get("subEmitters", [])] if ps.get("SubModule", {}).get("enabled") else []
        if any(s is not None and s.get("EmissionModule", {}).get("enabled", 1) for s in subs):
            print("  {}: sub emitters of particle system {} are not supported (skipped)".format(scene.sf.name, n.name))
        size_keys = None
        size_mod = ps.get("SizeModule", {})
        if size_mod.get("enabled"):
            # Size over the lifetime: a curve (times the scalar), for both axes of the quad.
            size_keys = _minmax_curve_keys(size_mod.get("curve"))
            if size_keys is None:
                print("  {}: size over the lifetime of particle system {} not supported".format(scene.sf.name, n.name))
                continue
            if size_mod.get("separateAxes"):
                size_keys_y = _minmax_curve_keys(size_mod.get("y"))
                if size_keys_y is None:
                    continue
            else:
                size_keys_y = size_keys

        mode = psr.get("m_RenderMode", 0)
        mesh = psr["__file"].deref(psr.get("m_Mesh")) if psr.get("m_Mesh", {}).get("m_PathID") else None
        if mode == 0:
            quad, align = [1.0, 1.0], "view"
        elif mode == 2:
            quad, align = [1.0, 1.0], "horizontal"  # Horizontal billboard: lying flat (world xz plane).
        elif mode == 4 and mesh is not None and mesh.get("m_VertexData", {}).get("m_VertexCount") == 4 and psr.get("m_RenderAlignment") == 2:
            ext = mesh["m_LocalAABB"]["m_Extent"]
            quad, align = [ext["x"] * 2.0, ext["y"] * 2.0], "local"
        else:
            print("  {}: render mode of particle system {} not supported".format(scene.sf.name, n.name))
            continue

        mat = psr["__file"].deref(psr["m_Materials"][0]) if psr.get("m_Materials") else None
        if mat is None or scene.shader_name(mat) != "Custom/CustomParticles":
            continue
        kws = material_keywords(mat)
        sp = mat["m_SavedProperties"]
        floats = {e["first"]: e["second"] for e in sp["m_Floats"]}
        tint = next((e["second"] for e in sp["m_Colors"] if e["first"] == "_Color"), {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
        tex = next((mat["__file"].deref(e["second"]["m_Texture"]) for e in sp["m_TexEnvs"] if e["first"] == "_MainTex"), None)
        if tex is None or "MAIN_TEXTURE" not in kws:
            continue
        tex_name = "ptex_" + re.sub(r"[^a-z0-9]+", "_", tex.get("m_Name", "tex").lower())
        if tex_name not in textures:
            texel = _texture_rgba(scene.env, tex)
            if texel is None:
                continue
            w, h, rgba = texel
            # Beat Saber (disassembled Custom/CustomParticles, MAIN_TEXTURE): only the alpha of the
            # texture is used, a = x * sat(x) with x = alpha * tex.a (SQUARE_ALPHA), rgb = _Intensity *
            # _Color * vertex color * a. rsaber's quads square one channel: t = tex.a.
            px = bytes(rgba[i * 4 + 3] for i in range(w * h))
            _write_tex_r8(os.path.join(pack_dir, tex_name + ".tex"), w, h, px)
            textures[tex_name] = True

        linear = psr.get("m_ApplyActiveColorSpace", True)
        conv = _srgb_to_linear if linear else (lambda c: c)
        start = init.get("startColor", {})
        color = start.get("maxColor", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}) if start.get("minMaxState", 0) == 0 else {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}
        alpha_keys, color_keys = [], []
        col_module = ps.get("ColorModule", {})
        if col_module.get("enabled") and col_module.get("gradient", {}).get("minMaxState") == 1:
            alpha_keys, color_keys = _gradient_keys(col_module["gradient"].get("maxGradient", {}))

        # Shape space -> world (rsaber axes), like export_particles.
        srot = _euler_q(shape.get("m_Rotation", {}))
        spos = vec3(shape.get("m_Position", {"x": 0.0, "y": 0.0, "z": 0.0}))
        sscale = vec3(shape.get("m_Scale", {"x": 1.0, "y": 1.0, "z": 1.0}))

        def to_world(v, point):
            local = vmul(sscale, qrot(srot, v))
            if point:
                local = vadd(spos, local)
            w = qrot(n.rot, vmul(n.scale, local))
            return vadd(n.pos, w) if point else w

        cols = [to_world(e, False) for e in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))]
        origin = to_world((0.0, 0.0, 0.0), True)
        matrix = []
        for axis in (0, 2, 1):
            matrix += [round(cols[0][axis], 6), round(cols[1][axis], 6), round(cols[2][axis], 6), round(origin[axis], 5)]
        # Local space of the system (velocity over the lifetime with inWorldSpace off).
        laxes = [qrot(n.rot, e) for e in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))]
        axes = []
        for axis in (0, 2, 1):
            axes += [round(laxes[0][axis], 6), round(laxes[1][axis], 6), round(laxes[2][axis], 6)]

        entry = {
            "shape": kind,
            "matrix": matrix,
            "axes": axes,
            "radius": round(shape.get("radius", {}).get("value", 1.0), 5),
            "thickness": round(shape.get("radiusThickness", 1.0), 5),
            "random_dir": round(shape.get("randomDirectionAmount", 0.0), 5),
            "rate": round(rate[1], 5),
            "max": int(init.get("maxNumParticles", 1000)),
            "duration": round(ps.get("lengthInSec", 5.0), 5),
            "prewarm": bool(ps.get("prewarm", False)) and bool(ps.get("looping", True)),
            "life": [round(life[0], 5), round(life[1], 5)],
            "speed": [round(speed[0], 5), round(speed[1], 5)],
            "size": [round(size[0], 5), round(size[1], 5)],
            "roll": [round(roll[0], 5), round(roll[1], 5)],
            "color": [round(conv(color[k]), 5) for k in "rgb"] + [round(color["a"], 5)],
            "alpha_keys": [[round(t, 5), round(a, 5)] for t, a in alpha_keys],
            "color_keys": [[round(k[0], 5)] + [round(conv(c), 5) for c in k[1:]] for k in color_keys],
            "tint": [round(_srgb_to_linear(tint[k]) * floats.get("_Intensity", 1.0), 5) for k in "rgb"] + [round(tint["a"], 5)],
            "alpha_mul": round(floats.get("_AlphaMultiplier", 1.0), 5),
            "tex": tex_name + ".tex",
            "max_size": round(psr.get("m_MaxParticleSize", 0.5), 5),
            "quad": [round(quad[0], 5), round(quad[1], 5)],
            "align": align,
            "rot": to_rs_q(n.rot),
            "boost": [round(floats.get("_BaseColorBoost", 1.0), 5), round(floats.get("_BaseColorBoostThreshold", 0.1), 5)] if "_WHITEBOOSTTYPE_ALWAYS" in kws else [0.0, 0.0],
            "driver": driver,
        }
        if id(n) in parents:
            emitter = _sub_emitter_parent(scene, *parents[id(n)])
            if emitter is not None:
                entry["emitter"] = emitter
        if size_keys is not None:
            entry["size_curve"] = size_keys
            entry["size_curve_y"] = size_keys_y
        if id(n) in emit_events:
            entry["emit_event"] = emit_events[id(n)]
        colors = {e["first"]: e["second"] for e in sp["m_Colors"]}
        if "DISSOLVE" in kws:
            # Faded along an axis of the world (Unity's particle vertices are in world space):
            # a *= sat(sign * (dot(pos, normalize(axis)) - _DissolveOffset) * width + 0.5).
            ax = colors.get("_DissolveAxisVector", {"r": 0.0, "g": 0.0, "b": 1.0})
            ln = math.sqrt(ax["r"] ** 2 + ax["g"] ** 2 + ax["b"] ** 2) or 1.0
            entry["dissolve"] = [round(ax["r"] / ln, 6), round(ax["b"] / ln, 6), round(ax["g"] / ln, 6),
                                 round(floats.get("_DissolveOffset", 0.0), 5), round(floats.get("_DissolveGradientWidth", 1.0), 5),
                                 -1.0 if floats.get("_InvertDissolve", 0.0) > 0.5 else 1.0]
        if "HEIGHT_FOG" in kws and "_FOGTYPE_ALPHA" in kws:
            # Height fog (alpha): _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset.
            entry["height_fog"] = [round(floats.get(k, d), 5) for k, d in (("_FogStartOffset", 0.0), ("_FogScale", 1.0), ("_FogHeightScale", 1.0), ("_FogHeightOffset", 0.0))]
        vel = ps.get("VelocityModule", {})
        if vel.get("enabled"):
            vx, vy, vz = _minmax(vel.get("x")), _minmax(vel.get("y")), _minmax(vel.get("z"))
            mod = _minmax(vel.get("speedModifier"), 1.0)
            if None in (vx, vy, vz, mod) or any(_minmax(vel.get(k)) not in ((0.0, 0.0), None) for k in ("orbitalX", "orbitalY", "orbitalZ", "radial")):
                print("  {}: velocity of particle system {} not supported".format(scene.sf.name, n.name))
                continue
            entry["velocity"] = [[round(vx[0] * mod[1], 5), round(vy[0] * mod[1], 5), round(vz[0] * mod[1], 5)],
                                 [round(vx[1] * mod[1], 5), round(vy[1] * mod[1], 5), round(vz[1] * mod[1], 5)]]
            entry["velocity_world"] = bool(vel.get("inWorldSpace", False))
        uv = ps.get("UVModule", {})
        if uv.get("enabled"):
            frame = _minmax(uv.get("frameOverTime"))
            if uv.get("mode", 0) != 0 or uv.get("animationType", 0) != 0 or frame is None:
                print("  {}: texture sheet of particle system {} not supported".format(scene.sf.name, n.name))
                continue
            entry["tiles"] = [int(uv.get("tilesX", 1)), int(uv.get("tilesY", 1))]
            entry["frame"] = [round(frame[0], 5), round(frame[1], 5)]  # Random constant frame (0..1 over the sheet).
        out.append(entry)
    return out


def _sub_emitter_parent(scene, n, ps):
    """Parent of a birth sub emitter: its particles are only emitters (moving points), see rsaber's
    PackEmitter. None if its modules are not supported."""
    init, shape, emission = ps.get("InitialModule", {}), ps.get("ShapeModule", {}), ps.get("EmissionModule", {})
    kind = _TEX_PARTICLE_SHAPES.get(shape.get("type")) if shape.get("enabled") else None
    rate, life, speed = _minmax(emission.get("rateOverTime")), _minmax(init.get("startLifetime")), _minmax(init.get("startSpeed"))
    if kind is None or None in (rate, life, speed) or emission.get("m_Bursts") or init.get("gravityModifier", {}).get("scalar", 0.0):
        print("  {}: sub emitter parent {} not supported".format(scene.sf.name, n.name))
        return None
    srot = _euler_q(shape.get("m_Rotation", {}))
    spos = vec3(shape.get("m_Position", {"x": 0.0, "y": 0.0, "z": 0.0}))
    sscale = vec3(shape.get("m_Scale", {"x": 1.0, "y": 1.0, "z": 1.0}))

    def to_world(v, point):
        local = vmul(sscale, qrot(srot, v))
        if point:
            local = vadd(spos, local)
        w = qrot(n.rot, vmul(n.scale, local))
        return vadd(n.pos, w) if point else w

    cols = [to_world(e, False) for e in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))]
    origin = to_world((0.0, 0.0, 0.0), True)
    matrix = []
    for axis in (0, 2, 1):
        matrix += [round(cols[0][axis], 6), round(cols[1][axis], 6), round(cols[2][axis], 6), round(origin[axis], 5)]
    emitter = {
        "shape": kind,
        "matrix": matrix,
        "radius": round(shape.get("radius", {}).get("value", 1.0), 5),
        "thickness": round(shape.get("radiusThickness", 1.0), 5),
        "rate": round(rate[1], 5),
        "max": int(init.get("maxNumParticles", 10)),
        "duration": round(ps.get("lengthInSec", 5.0), 5),
        "prewarm": bool(ps.get("prewarm", False)) and bool(ps.get("looping", True)),
        "life": [round(life[0], 5), round(life[1], 5)],
        "speed": [round(speed[0], 5), round(speed[1], 5)],
    }
    noise = ps.get("NoiseModule", {})
    if noise.get("enabled"):
        strength = _minmax(noise.get("strength"))
        scroll = _minmax(noise.get("scrollSpeed"))
        if strength is not None:
            emitter["noise"] = [round(strength[0], 5), round(strength[1], 5), round(noise.get("frequency", 0.5), 5), round(scroll[1] if scroll else 0.0, 5)]
    return emitter


def _fire_texture(env, mat, pack_dir, index):
    """Flipbook texture of a fire material, written as "RTX5" (RGBA8, linear, all mip levels):
    the _MainTex (frames in the channels R, G, B, A of each cell) on top of the _ColorGradient,
    stacked in v. The gradient takes the rows h .. h + g (g = h / 16, at least 4), so the mip levels
    stay apart (see pn_fire.wgsl). Returns (file, main rows, gradient rows) or None."""
    try:
        from PIL import Image
    except ImportError:
        return None
    tex = _tex_env(mat, "_MainTex")
    if tex is None:
        return None
    rgba = _texture_rgba(env, tex)
    if rgba is None:
        img = _texture_rgba_image(env, tex)
        if img is None:
            return None
        rgba = (img.width, img.height, img.tobytes())
    w, h, data = rgba
    img = Image.frombytes("RGBA", (w, h), data)
    if max(w, h) > 2048:
        k = 2048.0 / max(w, h)
        w, h = max(1, int(w * k)), max(1, int(h * k))
        img = img.resize((w, h), Image.BOX)
    if tex.get("m_ColorSpace", 1) == 1:
        # sRGB texture: Unity samples rgb converted to linear (alpha unchanged).
        lut = [int(round(255.0 * (((i / 255.0) / 12.92) if i / 255.0 <= 0.04045 else ((i / 255.0 + 0.055) / 1.055) ** 2.4))) for i in range(256)]
        r, g, b, a = img.split()
        img = Image.merge("RGBA", (r.point(lut), g.point(lut), b.point(lut), a))

    g_rows = max(4, h // 16)
    grad = Image.new("RGBA", (w, g_rows), (255, 255, 255, 255))
    gtex = _tex_env(mat, "_ColorGradient")
    if gtex is not None:
        gimg = _texture_rgba_image(env, gtex)
        if gimg is not None:
            if gtex.get("m_ColorSpace", 1) == 1:
                lut = [int(round(255.0 * (((i / 255.0) / 12.92) if i / 255.0 <= 0.04045 else ((i / 255.0 + 0.055) / 1.055) ** 2.4))) for i in range(256)]
                r, gg, b, a = gimg.split()
                gimg = Image.merge("RGBA", (r.point(lut), gg.point(lut), b.point(lut), a))
            grad = gimg.resize((w, g_rows), Image.BILINEAR)

    comp = Image.new("RGBA", (w, h + g_rows))
    comp.paste(img, (0, 0))  # Rows as stored by Unity: v = 0 is the first row.
    comp.paste(grad, (0, h))

    levels = [comp.tobytes()]
    mw, mh = comp.width, comp.height
    cur = comp
    while mw > 1 or mh > 1:
        mw, mh = max(1, mw // 2), max(1, mh // 2)
        cur = cur.resize((mw, mh), Image.BOX)
        levels.append(cur.tobytes())
    name = "fire_{}.tex".format(index)
    with open(os.path.join(pack_dir, name), "wb") as f:
        f.write(b"RTX5" + struct.pack("<3I", comp.width, comp.height, len(levels)))
        for level in levels:
            f.write(level)
    return name, h, g_rows


def export_mesh_particles(scene, store):
    """Mesh particle systems started by events (Beat Saber: ParticleSystemEmitEventEffect with the
    prefab of ParticleSystemEmitEventEffectInstaller, the balloons of Lizzo), see
    meshparticles.rs. Their Custom/SimpleLit material is shaded like the other surfaces."""
    prefab = None
    for node in scene.nodes:
        for name, comp in node.comps:
            if name == "ParticleSystemEmitEventEffectInstaller" and node.active:
                prefab = comp["__file"].deref(comp.get("_particleSystemEventControllerPrefab"))
    ps = prefab["__file"].deref(prefab.get("_particleSystem")) if prefab is not None else None
    if ps is None:
        return []

    f = ps["__file"]
    go = f.deref(ps["m_GameObject"])
    psr = next((c for c in (f.deref(e["component"]) for e in go["m_Component"]) if c is not None and f.objects[c["__path_id"]].class_id == CLASS_PARTICLESYSTEMRENDERER), None)
    tr = next((c for c in (f.deref(e["component"]) for e in go["m_Component"]) if c is not None and f.objects[c["__path_id"]].class_id == 4), None)
    label = "{}: mesh particles {}".format(scene.sf.name, go.get("m_Name"))

    init, shape, emission = ps["InitialModule"], ps["ShapeModule"], ps["EmissionModule"]
    vel, rotation, noise = ps.get("VelocityModule", {}), ps.get("RotationModule", {}), ps.get("NoiseModule", {})
    handled = {"InitialModule", "ShapeModule", "EmissionModule", "VelocityModule", "RotationModule", "NoiseModule", "CollisionModule"}
    problems = [k for k, v in ps.items() if k.endswith("Module") and k not in handled and isinstance(v, dict) and v.get("enabled")]
    # The collision with planes does nothing without planes (the plane of the prefab isn't set).
    collision = ps.get("CollisionModule", {})
    if collision.get("enabled") and (collision.get("type", 0) != 0 or any((p or {}).get("m_PathID") for p in collision.get("m_Planes", []))):
        problems.append("CollisionModule")
    bursts = emission.get("m_Bursts", [])
    if psr is None or psr.get("m_RenderMode") != 4 or psr.get("m_RenderAlignment") != 1 or any(psr.get("m_Pivot", {}).get(k) for k in "xyz"):
        problems.append("renderer")
    if len(bursts) != 1 or bursts[0].get("time") or bursts[0].get("cycleCount", 1) != 1 or _minmax(emission.get("rateOverTime")) != (0.0, 0.0):
        problems.append("emission")
    if not shape.get("enabled") or shape.get("type") != 4 or shape.get("radiusThickness", 1.0) != 1.0:
        problems.append("shape")
    if tr is not None and (vec3(tr["m_LocalPosition"]) != (0, 0, 0) or vec3(tr["m_LocalScale"]) != (1, 1, 1) or abs(tr["m_LocalRotation"]["w"]) != 1.0):
        problems.append("transform")

    def r2(v, digits=6):
        mm = _minmax(v)
        if mm is None:
            problems.append("curve")
            return [0.0, 0.0]
        return [round(mm[0], digits), round(mm[1], digits)]

    def keys(curve, scalar):
        return [[round(k["time"], 6), round(k["value"] * scalar, 6), round(k["inSlope"] * scalar, 6), round(k["outSlope"] * scalar, 6)] for k in curve.get("m_Curve", [])]

    mod = vel.get("speedModifier", {}) if vel.get("enabled") else {}
    if mod.get("minMaxState") == 2:
        speed_mod = [keys(mod["minCurve"], mod["minScalar"]), keys(mod["maxCurve"], mod["scalar"])]
    else:
        c = r2(mod) if mod else [1.0, 1.0]
        speed_mod = [[[0.0, v, 0.0, 0.0]] for v in c]
    size3d, rot3d = bool(init.get("size3D")), bool(init.get("rotation3D"))
    rot_on = rotation.get("enabled")
    zero = [0.0, 0.0]
    mat = next((m for m in (f.deref(p) for p in (psr or {}).get("m_Materials", [])) if m is not None), None)
    mesh = f.deref(psr.get("m_Mesh")) if psr is not None else None
    if mat is None or mesh is None or scene.shader_name(mat) != "Custom/SimpleLit":
        problems.append("material")
    entry = {
        "count": int(_minmax(bursts[0].get("countCurve"))[1]) if bursts else 0,
        "life": round((_minmax(init["startLifetime"]) or (0.0, 5.0))[1], 5),
        "speed": r2(init["startSpeed"]),
        "size": [r2(init["startSize"]), r2(init["startSizeY"]), r2(init["startSizeZ"])] if size3d else [r2(init["startSize"])] * 3,
        "uniform": not size3d,
        "start_rot": [r2(init["startRotationX"]) if rot3d else zero, r2(init["startRotationY"]) if rot3d else zero, r2(init["startRotation"])],
        "rot_speed": ([r2(rotation["x"]), r2(rotation["y"])] if rot_on and rotation.get("separateAxes") else [zero, zero]) + [r2(rotation["curve"]) if rot_on else zero],
        "velocity": [r2(vel[k]) for k in "xyz"] if vel.get("enabled") else [zero] * 3,
        "speed_mod": speed_mod,
        "gravity": r2(init.get("gravityModifier"))[1],
        "radius": round(shape.get("radius", {}).get("value", 1.0), 5),
        "angle": round(shape.get("angle", 0.0), 5),
        "shape_rot": [round(v, 6) for v in _euler_q(shape.get("m_Rotation", {}))],
    }
    if noise.get("enabled"):
        if noise.get("separateAxes") or noise.get("remapEnabled") or noise.get("sizeAmount", {}).get("scalar", 0.0):
            problems.append("noise")
        entry["noise"] = {"strength": r2(noise["strength"])[1], "frequency": round(noise["frequency"], 6), "scroll": r2(noise["scrollSpeed"])[1],
                          "octaves": int(noise["octaves"]), "octave_mul": round(noise["octaveMultiplier"], 6), "octave_scale": round(noise["octaveScale"], 6),
                          "position": r2(noise["positionAmount"])[1], "rotation": r2(noise["rotationAmount"])[1]}
    if problems:
        print("  {} not supported: {}".format(label, ", ".join(sorted(set(problems)))))
        return []

    entry["mesh"] = store.add(mesh)
    if entry["mesh"] is None:
        return []
    entry["mat"] = material_entry(scene, mat)
    out = []
    for node in scene.nodes:
        for name, comp in node.comps:
            if name == "ParticleSystemEmitEventEffect" and node.active:
                parent = scene.node_of_pptr(comp, comp.get("_particleSystemParentTransform")) or node
                # Unity's space (see meshparticles.rs).
                out.append(dict(entry, event=int(comp.get("_beatmapEvent", -1)), max=int(comp.get("_particleSystemMaxSpawnedSystems", 4)),
                                pos=[round(v, 5) for v in parent.pos], rot=[round(v, 6) for v in parent.rot]))
    return out


# Keywords of the Custom/CustomParticles materials drawn as a textured mesh (texmesh_entry), the
# others of the shader stay with the other paths.
TEXMESH_KEYWORDS = {"FLIPBOOK_BLENDING_OFF", "HEIGHT_FOG", "MAIN_TEXTURE", "NOISE_DITHERING", "SQUARE_ALPHA", "TEXTURE_FLIPBOOK",
                    "_CUSTOM_TIME_SONG_TIME", "_CUSTOM_TIME_FREEZE", "_CUTOUTTYPE_ALPHA_CLIP", "_FOGTYPE_LERP", "_FOGTYPE_ALPHA", "_MASK2BLEND_ADD",
                    "MASK", "MASK2", "MASK_RED_IS_ALPHA", "MASK2_RED_IS_ALPHA", "_WHITEBOOSTTYPE_MAINEFFECT", "REMAP_WHITEBOOST_START",
                    "_ALPHACHANNEL_RED", "CUSTOM_WRAPPING", "MIPMAP_BIAS",
                    "DISTORTION_TARGET_MASK"}  # Without DISTORTION_* no effect.
# In addition for the glows colored by a light (texmesh_glow).
GLOW_KEYWORDS = {"_WHITEBOOSTTYPE_ALWAYS", "_MASKBLEND_ADD", "VIEW_ALIGN_DISAPPEAR", "_BILLBOARD_FULL", "_BILLBOARD_CAMERA_FACING",
                 "VERTEX_COLOR", "_VERTEXCHANNELS_A", "VERTEX_RED_IS_ALPHA", "VERTEX_SQUARE_ALPHA"}


def texmesh_glow(kws, fl, mesh):
    """Values of a glow with Custom/CustomParticles, which doesn't only draw its texture
    (disassembled shader), or None if not supported:
    - billboard: 1 parallel to the view plane, 2 facing the eye (_BILLBOARD_FULL,
      _BILLBOARD_CAMERA_FACING: x, y of the vertex * _BillboardScale around the origin of the
      object, without its rotation and scale),
    - align (VIEW_ALIGN_DISAPPEAR): the glow fades out seen from the side, factor and offset of the
      cosine (squared),
    - facing: direction of the visible side of a flat mesh with culling."""
    if mesh is None:
        return None
    if "VERTEX_COLOR" in kws and mesh is not BUILTIN_QUAD:
        channels = mesh.get("m_VertexData", {}).get("m_Channels", [])
        if len(channels) > 3 and channels[3].get("dimension", 0):
            return None  # Without vertex colors Unity uses white.
    out = {}
    if kws & {"_BILLBOARD_FULL", "_BILLBOARD_CAMERA_FACING"}:
        out["billboard"] = 1 if "_BILLBOARD_FULL" in kws else 2
        out["billboard_scale"] = round(fl.get("_BillboardScale", 1.0), 6)
        return None if "VIEW_ALIGN_DISAPPEAR" in kws else out
    if "VIEW_ALIGN_DISAPPEAR" in kws:
        if "MASK2" in kws:
            return None
        factor = fl.get("_ViewAlignFactor", 1.0)
        out["align"] = [round(factor, 6), round(fl.get("_ViewAlignOffset", 0.0) + (1.0 if factor < 0.0 else 0.0), 6)]
        out["align_square"] = fl.get("_SquareAngleForViewAlignDisappear", 0.0) == 1.0
    cull = int(fl.get("_CullMode", 0.0))
    if cull:
        if mesh is BUILTIN_QUAD:
            normal = (0.0, 0.0, -1.0)
        else:
            m = decode_mesh(mesh, mesh["__file"])
            pos, idx = m["positions"], [i for sub in m["submeshes"] for i in sub]
            normals = []
            for t in range(0, len(idx) - 2, 3):
                a, b, c = (pos[i] for i in idx[t:t + 3])
                u, v = vsub(b, a), vsub(c, a)
                n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])  # Unity: clockwise front faces
                length = vlen(n)
                if length > 1e-9:
                    normals.append(vscale(n, 1.0 / length))
            if not normals or any(vdot(n, normals[0]) < 0.999 for n in normals):
                return None  # Only flat meshes.
            normal = normals[0]
        out["facing"] = to_rs_v(normal if cull == 2 else vscale(normal, -1.0))
    return out


# Keywords of the glows of glow_entry() (in addition to TEXMESH_KEYWORDS and GLOW_KEYWORDS).
GLOW_MESH_KEYWORDS = {"_MASKBLEND_MASKED_ADD", "_MASK2BLEND_MASKED_ADD", "SECONDARY_UVS_MASK", "SECONDARY_UVS_MASK2", "_SECONDARY_UVS_IMPORT",
                      "DISTORTION_SIMPLE", "SECONDARY_COLOR", "TEXTURE_COLOR", "COLOR_GRADIENT", "PIXELATE", "SPATIAL_DISPLACEMENT",
                      "_SPECTROGRAM_FULL", "_CURVE_VERTICES_AROUND_Z"}
_glows_unsupported = set()


def _texture_wrap(mat, prop):
    """Wrap modes u, v of a texture of a material (0: repeat, 1: clamp, 2: mirror)."""
    tex = _tex_env(mat, prop)
    s = (tex or {}).get("m_TextureSettings") or {}
    return s.get("m_WrapU", 0), s.get("m_WrapV", 0)


def glow_entry(scene, mr, mat, light_entries, mesh, store):
    """Glow with Custom/CustomParticles in the color of a light, whose features texmesh_entry()
    doesn't have (disassembled shader, see pn_glowmesh.wgsl): (texmesh entry, mesh index) or None if
    not supported (with a message)."""
    if scene.shader_name(mat) != "Custom/CustomParticles" or mesh is None:
        return None
    light = next((e for e in light_entries if e[2] == "_Color"), None)
    if light is None:
        return None
    kws, fl, col = set(material_keywords(mat)), mat_props(mat, "m_Floats"), mat_props(mat, "m_Colors")
    f = lambda name, default=0.0: round(fl.get(name, default), 6)
    textures = scene.texmesh_textures

    def unsupported(what):
        _glows_unsupported.add("{} ({})".format(mat.get("m_Name"), what))

    if (fl.get("_BlendSrcFactor"), fl.get("_BlendDstFactor"), fl.get("_BlendOp", 0.0)) != (1.0, 1.0, 0.0):
        return unsupported("blend mode")
    extra = kws - TEXMESH_KEYWORDS - GLOW_KEYWORDS - GLOW_MESH_KEYWORDS
    extra |= kws & {"_BILLBOARD_FULL", "_BILLBOARD_CAMERA_FACING", "_FOGTYPE_LERP", "MIPMAP_BIAS", "REMAP_WHITEBOOST_START"}
    if "MASK2" in kws:
        extra |= kws & {"_MASK2BLEND_ADD"}
    if extra:
        return unsupported(", ".join(sorted(extra)))
    if "CUSTOM_WRAPPING" in kws and any(_uv2(col.get("_CustomPadding"), [0.0, 0.0])):
        return unsupported("_CustomPadding")

    # A white pixel is no texture.
    main = _tex_env(mat, "_MainTex")
    if main is not None and main["m_Width"] * main["m_Height"] == 1:
        rgba = _texture_rgba_image(scene.env, main)
        if rgba is not None and rgba.getpixel((0, 0)) == (255, 255, 255, 255):
            kws.discard("MAIN_TEXTURE")
    has_tex, flipbook, clip = "MAIN_TEXTURE" in kws, "TEXTURE_FLIPBOOK" in kws, "_CUTOUTTYPE_ALPHA_CLIP" in kws
    gradient, spectro = "COLOR_GRADIENT" in kws, "SPATIAL_DISPLACEMENT" in kws and "_SPECTROGRAM_FULL" in kws
    distort = "DISTORTION_SIMPLE" in kws and has_tex
    second = "SECONDARY_COLOR" in kws
    blend_frames = flipbook and "FLIPBOOK_BLENDING_OFF" not in kws
    align = "VIEW_ALIGN_DISAPPEAR" in kws
    pan = lambda name: _uv2(col.get(name), [0.0, 0.0])
    glow = {"cull": int(fl.get("_CullMode", 0.0)), "no_tex": not has_tex, "no_fog": "_FOGTYPE_ALPHA" not in kws}

    # Values which share their place in the instance data, see PackTexMesh::is_glow_valid().
    if sum(("MASK2" in kws, align, second)) > 1 or sum((distort, gradient, blend_frames, clip)) > 1 or (distort and align) or (spectro and "MASK" in kws):
        return unsupported("combination of keywords")
    if ("PIXELATE" in kws and not blend_frames) or (("TEXTURE_COLOR" in kws) and flipbook and not gradient) or ((distort or second) and flipbook):
        return unsupported("combination of keywords")
    boost = f("_QuestWhiteboostMultiplier", 1.0) if kws & {"_WHITEBOOSTTYPE_MAINEFFECT", "_WHITEBOOSTTYPE_ALWAYS"} else 0.0
    if second and not 0.0 <= boost <= 255.0:
        return unsupported("_QuestWhiteboostMultiplier")

    def add_layers(prop, channels):
        return textures.add_group(_tex_env(mat, prop), channels)

    # Texture.
    layer = 0
    if has_tex:
        if flipbook:
            layer = add_layers("_MainTex", range(4))
        elif "TEXTURE_COLOR" in kws and not gradient:
            # The color of the texture, its alpha as alpha (disassembled with _ALPHACHANNEL_RED).
            layer = add_layers("_MainTex", range(4))
            glow["tex_color"] = True
        else:
            layer = textures.add(mat, "_MainTex", 0 if "_ALPHACHANNEL_RED" in kws else 3)
        if layer is None:
            return unsupported("_MainTex")
        wrap = _texture_wrap(mat, "_MainTex")
        if wrap == (2, 2):
            glow["mirror"] = True
        elif id(mr) in getattr(scene, "clamped_ribbons", ()) and wrap == (1, 1):
            # The runtime moves the clamped texture once along the mesh (ribbons of BTS).
            glow["wrap"] = True
            glow["clamped"] = [layer]
    if gradient:
        glow["gradient"] = {"tex": add_layers("_ColorGradient", range(3)), "pos": f("_GradientPosition"), "speed": f("_GradientPanningSpeed")}
        if glow["gradient"]["tex"] is None:
            return unsupported("_ColorGradient")
    if distort:
        axes = col.get("_DistortionAxes", {"r": 1.0, "g": 1.0})
        glow["distort"] = {"tex": add_layers("_DistortionTex", range(2)), "st": TextureStore.st(mat, "_DistortionTex"), "pan": pan("_DistortionPanning"),
                           "strength": f("_DistortionStrength"), "axes": [round(axes["r"], 6), round(axes["g"], 6)]}
        if glow["distort"]["tex"] is None:
            return unsupported("_DistortionTex")
    if second:
        c = col.get("_SecondaryColor", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
        glow["second"] = {"tex": textures.add(mat, "_SecondaryColorTex", 0), "st": TextureStore.st(mat, "_SecondaryColorTex"), "pan": pan("_SecondaryColorPanning"),
                          "color": [round(c[k], 5) for k in ("r", "g", "b", "a")]}
        if glow["second"]["tex"] is None:
            return unsupported("_SecondaryColorTex")
        entry = next((e for e in light_entries if e[2] == "_SecondaryColor"), None)
        if entry is not None:
            glow["second"]["light"] = [entry[0]] + list(entry[3] or [round(entry[1], 5), 0.0, 0, 1.0, False, False])
    if blend_frames:
        glow["blend_frames"] = True
        if "PIXELATE" in kws:
            glow["pixelate"] = _uv2(col.get("_PixelateResolution"), [64.0, 64.0])
    if clip:
        glow["clip"] = True

    out = {
        "kind": 4, "tex": layer, "st": TextureStore.st(mat, "_MainTex") if has_tex else [1.0, 1.0, 0.0, 0.0], "pan": pan("_UvPanning"),
        "freeze": "_CUSTOM_TIME_FREEZE" in kws, "time_offset": f("_TimeOffset"),
        "square": "SQUARE_ALPHA" in kws, "fog": [f("_FogStartOffset"), f("_FogScale", 1.0), f("_FogHeightScale", 1.0), f("_FogHeightOffset")],
        "height_fog": "HEIGHT_FOG" in kws and not glow["no_fog"], "alpha_mul": f("_AlphaMultiplier", 1.0), "cutout": f("_Cutout") if clip else 0.0,
        "white_boost": boost, "intensity": f("_Intensity", 1.0),
    }
    if flipbook:
        out["flipbook"] = [f("_FlipbookColumns", 1.0), f("_FlipbookRows", 1.0), f("_FlipbookSpeed", 1.0), f("_FlipbookNonloopableFrames")]
    if align:
        factor = fl.get("_ViewAlignFactor", 1.0)
        out["align"] = [round(factor, 6), round(fl.get("_ViewAlignOffset", 0.0) + (1.0 if factor < 0.0 else 0.0), 6)]
        out["align_square"] = fl.get("_SquareAngleForViewAlignDisappear", 0.0) == 1.0

    # Masks.
    for name, kw, prop in (("mask", "MASK", "_Mask"), ("mask2", "MASK2", "_Mask2")):
        if kw not in kws:
            continue
        mask = textures.add(mat, prop + "Tex", 0 if kw + "_RED_IS_ALPHA" in kws else 3)
        if mask is None:
            return unsupported(prop + "Tex")
        out[name] = {"tex": mask, "st": TextureStore.st(mat, prop + "Tex"), "pan": pan(prop + "Panning"), "strength": f(prop + "Strength", 1.0)}
        glow[name + "_blend"] = 2 if "_{}BLEND_MASKED_ADD".format(kw) in kws else 1 if "_{}BLEND_ADD".format(kw) in kws else 0
        glow[name + "_uv1"] = "_SECONDARY_UVS_IMPORT" in kws and "SECONDARY_UVS_" + kw in kws
        if name == "mask" and _texture_wrap(mat, prop + "Tex") == (1, 1):
            glow["mask_clamp"] = True

    # Vertex colors (Unity: white without).
    data = decode_mesh(mesh, mesh["__file"]) if mesh is not BUILTIN_QUAD else {}
    if "VERTEX_COLOR" in kws and data.get("colors"):
        glow["vertex_alpha"] = 2 if "VERTEX_SQUARE_ALPHA" in kws else 1
        glow["vertex_red"] = "VERTEX_RED_IS_ALPHA" in kws
        glow["vertex_rgb"] = "_VERTEXCHANNELS_A" not in kws

    # Vertexes moved by the spectrogram.
    if spectro:
        white = _tex_env(mat, "_DisplacementTex")
        rgba = _texture_rgba_image(scene.env, white) if white is not None and white["m_Width"] * white["m_Height"] == 1 else None
        if rgba is None or rgba.getpixel((0, 0))[:3] != (255, 255, 255):
            return unsupported("_DisplacementTex")
        axes = vec4_xyz(col.get("_DisplacementAxes") or {"r": 1.0, "g": 1.0, "b": 1.0, "a": 0.0})
        mesh_index = store.add_spectro_glow(mesh, [round(a * fl.get("_DisplacementStrength", 0.0), 6) for a in axes])
        values = scene.uv3_values.get((mr["__file"].name, mr["__path_id"]), {})
        glow["spectro"] = [round(values.get("_UV3Scale", fl.get("_UV3Scale", 1.0)), 6), round(values.get("_UV3Offset", fl.get("_UV3Offset", 0.0)), 6)]
        glow["curve"] = "_CURVE_VERTICES_AROUND_Z" in kws
    else:
        if "_SPECTROGRAM_FULL" in kws or "_CURVE_VERTICES_AROUND_Z" in kws:
            return unsupported("_SPECTROGRAM_FULL without SPATIAL_DISPLACEMENT")
        if "SPATIAL_DISPLACEMENT" in kws:
            # The auroras: their mesh has neither normals nor tangents, the direction depends on
            # what Unity gives the shader for them, which isn't part of the data. Drawn without.
            if data.get("normals") or data.get("tangents"):
                return unsupported("SPATIAL_DISPLACEMENT")
            print("  {}: SPATIAL_DISPLACEMENT of {} left out (mesh without normals)".format(scene.sf.name, mat.get("m_Name")))
        mesh_index = store.add_builtin_quad() if mesh is BUILTIN_QUAD else store.add(mesh)
    if mesh_index is None:
        return unsupported("mesh")

    c = col.get("_Color", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
    out["color"] = [round(c[k], 5) for k in ("r", "g", "b", "a")]
    out["light"] = [light[0]] + list(light[3] or [round(light[1], 5), 0.0, 0, 1.0, False, False])
    flags = scene.light_flags.get((mr["__file"].name, mr["__path_id"], light[0], "_Color"), {})
    if flags.get("unsupported"):
        return unsupported("light: " + flags["unsupported"])
    if flags.get("alpha_only"):
        glow["alpha_only"] = True
    if flags.get("color_only"):
        glow["color_only"] = True
    if flags.get("off_at_zero"):
        glow["min_alpha"] = 0.01  # MaterialPropertyBlockColorSetter: SetRendererState(alpha > 0.01)
    out["glow"] = glow
    return out, mesh_index


def light_flags(scene):
    """Rare options of the lights of the renderers (see material_lights): {(file, path id of the
    renderer, light id, property): {"alpha_only": MaterialLightWithId._setAlphaOnly (the color of the
    material stays), "color_only": _setColorOnly (the alpha of the material stays), "off_at_zero": MaterialPropertyBlockColorSetter._disableOnZeroAlpha}}."""
    out = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name == "MaterialLightWithId":
                r = comp["__file"].deref(comp.get("_meshRenderer"))
                if r is not None:
                    flags = out.setdefault((r["__file"].name, r["__path_id"], comp.get("_ID", -1), comp.get("_colorProperty", "_Color")), {})
                    if comp.get("_setAlphaOnly", 0):
                        flags["alpha_only"] = True
                    elif comp.get("_alphaIntoColor", 0):
                        flags["unsupported"] = "_alphaIntoColor"
                    elif comp.get("_setColorOnly", 0):
                        flags["color_only"] = True
            elif name == "InstancedMaterialLightWithId":
                setter = comp["__file"].deref(comp.get("_materialPropertyBlockColorSetter"))
                ctrl = setter["__file"].deref(setter.get("_materialPropertyBlockController")) if setter is not None else None
                for ptr in (ctrl or {}).get("_renderers", []):
                    r = ctrl["__file"].deref(ptr)
                    if r is not None and setter.get("_disableOnZeroAlpha", 0):
                        out.setdefault((r["__file"].name, r["__path_id"], comp.get("_ID", -1), setter.get("_property", "_Color")), {})["off_at_zero"] = True
    return out


def texture_switches(scene):
    """TextureIntSwitchEventEffect (Britney's tube, the visor texts of DaftPunk): the last event of
    _beatmapEventType selects the texture of _texturePropertyName by its value, the texture of
    _defaultIndex without an event and for unknown values. {(file, path id of the renderer):
    (event type, default value, {value: texture}, component)}."""
    out = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "TextureIntSwitchEventEffect" or comp.get("_texturePropertyName") != "_MainTex" or not comp.get("m_Enabled", 1):
                continue
            ctrl = comp["__file"].deref(comp.get("_materialPropertyBlockController"))
            values = {int(e["value"]): e["texture"] for e in comp.get("_textureValueTuples", [])}
            for rp in (ctrl or {}).get("_renderers", []):
                r = ctrl["__file"].deref(rp)
                if r is not None:
                    out[(r["__file"].name, r["__path_id"])] = (comp["_beatmapEventType"], comp.get("_defaultIndex", 0), values, comp)
    return out


class TexMeshTextures:
    """Texture channels of the textured meshes (texmesh_entry) of an environment: a R8 texture
    array, each layer is one linear channel (sRGB colors converted), resized to the largest texture
    (at most 1024, TEXMESH_COMMON for larger outliers of a switch)."""

    def __init__(self, env):
        self.env = env
        self.index = {}  # (file, path id, channel) -> layer
        self.layers = []  # (PIL L image, counts for the size)

    def add_group(self, tex, channels):
        """Consecutive layers of the channels, the first one or None."""
        layers = [self.add_texture(tex, c) for c in channels]
        if None not in layers and layers != list(range(layers[0], layers[0] + len(layers))):
            # Some channels already have a layer elsewhere.
            layers = [self.add_texture(tex, c, group=len(channels)) for c in channels]
        return None if None in layers else layers[0]

    def add_texture(self, tex, channel, size_counts=True, group=0):
        if tex is None or tex.get("__class_id") != 28:
            return None
        key = (tex["__file"].name, tex["__path_id"], channel) + ((group,) if group else ())
        if key not in self.index:
            img = _texture_rgba_image(self.env, tex)
            if img is None:
                return None
            layer = img.getchannel("RGBA"[channel])
            if channel < 3:  # Linear textures are stored as sRGB too.
                layer = layer.point([round(255 * (c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4)) for c in (i / 255 for i in range(256))])
            self.index[key] = len(self.layers)
            self.layers.append((layer, size_counts))
        return self.index[key]

    def add(self, mat, prop, channel):
        entry = next((e for e in mat["m_SavedProperties"]["m_TexEnvs"] if e["first"] == prop), None)
        return self.add_texture(mat["__file"].deref(entry["second"]["m_Texture"]) if entry is not None else None, channel)

    def write(self, pack_dir, needed=False):
        """File texmesh.tex: "RTX6", width, height, mip count, layer count, then R8 layer by layer,
        each with all mip levels. None without layers, if not needed."""
        from PIL import Image
        if not self.layers:
            if not needed:
                return None
            self.layers.append((Image.new("L", (1, 1), 255), True))  # Only glows without texture (Halloween2026)
        sizes = [img.size for img, counts in self.layers if counts] or [(256, 256)]
        w, h = (min(1024, max(s[axis] for s in sizes)) for axis in (0, 1))
        mips = max(w, h).bit_length()
        out = bytearray(b"RTX6" + struct.pack("<IIII", w, h, mips, len(self.layers)))
        for img, _ in self.layers:
            for axis, size in ((0, w), (1, h)):
                # Enlarged like the GPU samples the texture (bilinear), reduced with Lanczos.
                if img.size[axis] != size:
                    img = img.resize((size, img.size[1]) if axis == 0 else (img.size[0], size), Image.BILINEAR if img.size[axis] < size else Image.LANCZOS)
            for m in range(mips):
                s = (max(1, w >> m), max(1, h >> m))
                if img.size != s:
                    img = img.resize(s, Image.BOX)
                out += img.tobytes()
        with open(os.path.join(pack_dir, "texmesh.tex"), "wb") as f:
            f.write(out)
        return "texmesh.tex"


def texmesh_entry(scene, mr, mat, light_entries, switches, mesh=None):
    """Textured mesh with Custom/CustomParticles or Custom/Rain (derived from the disassembled
    shaders, see pn_texmesh.wgsl, pn_rain.wgsl): Pyro's and Prodigy's crowd, Britney's tube,
    DaftPunk's visor texts, Billie's rain, glows colored by a light. None if not supported."""
    shader = scene.shader_name(mat)
    if shader not in ("Custom/CustomParticles", "Custom/Rain"):
        return None
    kws, fl, col = set(material_keywords(mat)), mat_props(mat, "m_Floats"), mat_props(mat, "m_Colors")
    f = lambda name, default=0.0: round(fl.get(name, default), 6)
    key = (mr["__file"].name, mr["__path_id"])
    textures = scene.texmesh_textures

    if shader == "Custom/Rain":
        if not {"VERTEX_COLOR", "TEXTURE_COLOR", "_FOGTYPE_COLOR", "VERTEX_SQUARE_ALPHA", "_ALPHACHANNEL_RED"} <= kws or fl.get("_BlendDstFactor") != 1.0 or any(_uv2(col.get("_UvPanning"), [0.0, 0.0])):
            return None
        layer = textures.add(mat, "_MainTex", 0)  # Gray
        if layer is None:
            return None
        out = {
            "kind": 3, "tex": layer, "st": TextureStore.st(mat, "_MainTex"),
            "params": [f("_Speed"), f("_Height", 1.0), f("_AlphaFromFog"), f("_AlphaMultiplier", 1.0)],
            "params2": [f("_BottomFadeScale", 1.0), f("_BottomEnd"), f("_TopEnd"), f("_TopFadeScale", 1.0)],
        }
    else:
        clip = "_CUTOUTTYPE_ALPHA_CLIP" in kws
        flipbook = "TEXTURE_FLIPBOOK" in kws
        blend = (fl.get("_BlendSrcFactor"), fl.get("_BlendDstFactor"), fl.get("_BlendOp", 0.0))
        kind = {(1.0, 1.0, 0.0): 0, (1.0, 1.0, 4.0): 1, (1.0, 10.0, 0.0): 2}.get(blend)
        glow = None
        if not flipbook and not clip and key not in switches and any(e[2] == "_Color" for e in light_entries):
            glow = texmesh_glow(kws, fl, mesh)
            if glow is None or ("MASK2" in kws and "_MASK2BLEND_ADD" in kws):
                return None
            if blend == (5.0, 1.0, 0.0):  # SrcAlpha, one
                kind, glow["src_alpha"] = 0, True
        if kws - (TEXMESH_KEYWORDS if glow is None else TEXMESH_KEYWORDS | GLOW_KEYWORDS) or "MAIN_TEXTURE" not in kws or kind is None or flipbook != ("FLIPBOOK_BLENDING_OFF" in kws):
            return None
        if glow is None and (clip != (kind == 2) or clip != ("_FOGTYPE_LERP" in kws) or (not flipbook and key not in switches)):
            return None
        if "_FOGTYPE_LERP" in kws and not clip:
            return None
        if "CUSTOM_WRAPPING" in kws and any(_uv2(col.get("_CustomPadding"), [0.0, 0.0])):
            return None
        channel = 0 if "_ALPHACHANNEL_RED" in kws else 3
        if flipbook:
            # Four frames per cell, one per channel.
            layers = [textures.add(mat, "_MainTex", c) for c in range(4)]
            layer = layers[0]
            if None in layers or layers != list(range(layer, layer + 4)):
                return None
        else:
            layer = textures.add(mat, "_MainTex", channel)
            if layer is None:
                return None
        fog = [f("_FogStartOffset"), f("_FogScale", 1.0), f("_FogHeightScale", 1.0), f("_FogHeightOffset")]
        out = {
            "kind": kind, "tex": layer, "st": TextureStore.st(mat, "_MainTex"),
            "pan": _uv2(col.get("_UvPanning"), [0.0, 0.0]),
            "freeze": "_CUSTOM_TIME_FREEZE" in kws, "time_offset": f("_TimeOffset"),
            "square": "SQUARE_ALPHA" in kws, "fog": fog, "height_fog": "HEIGHT_FOG" in kws,
            "alpha_mul": f("_AlphaMultiplier", 1.0), "cutout": f("_Cutout") if clip else 0.0,
            "white_boost": f("_QuestWhiteboostMultiplier", 1.0) if kws & {"_WHITEBOOSTTYPE_MAINEFFECT", "_WHITEBOOSTTYPE_ALWAYS"} else 0.0,
            "remap": f("_WhiteboostRemapStart") if "REMAP_WHITEBOOST_START" in kws else 0.0,
            "mip_bias": f("_MipmapBias") if "MIPMAP_BIAS" in kws else 0.0,
        }
        if glow is not None:
            out.update(glow)
            out["mask_add"] = "MASK" in kws and "_MASKBLEND_ADD" in kws
            if kind == 2:
                out["premul"] = f("_BloomMultiplier", 1.0) if "_WHITEBOOSTTYPE_ALWAYS" in kws else 1.0
            if "_FOGTYPE_ALPHA" not in kws:
                out["fog"], out["height_fog"] = [0.0, 0.0, 1.0, 0.0], False
        if flipbook:
            out["flipbook"] = [f("_FlipbookColumns", 1.0), f("_FlipbookRows", 1.0), f("_FlipbookSpeed", 1.0), f("_FlipbookNonloopableFrames")]
        for name, kw, prop in (("mask", "MASK", "_Mask"), ("mask2", "MASK2", "_Mask2")):
            if kw in kws:
                mask = textures.add(mat, prop + "Tex", 0 if kw + "_RED_IS_ALPHA" in kws else 3)
                if mask is None:
                    return None
                out[name] = {"tex": mask, "st": TextureStore.st(mat, prop + "Tex"), "pan": _uv2(col.get(prop + "Panning"), [0.0, 0.0]), "strength": f(prop + "Strength", 1.0)}
        if key in switches:
            event, default, values, comp = switches[key]
            table, clamped = [], set()
            for value, ptr in sorted(values.items()):
                tex = comp["__file"].deref(ptr)
                # Britney: one 1024 texture, the others have 64.
                big = tex is not None and tex.get("m_Width", 0) > 256
                index = textures.add_texture(tex, channel, not big)
                if index is not None:
                    table.append([value, index])
                    if (tex.get("m_TextureSettings") or {}).get("m_WrapU", 0) == 1:
                        clamped.add(index)
            out["switch"] = {"event": event, "default": default, "values": table}
        if "CUSTOM_WRAPPING" in kws and kind == 0 and key in switches and "MASK2" not in kws and "_FOGTYPE_ALPHA" in kws:
            # Float FX events move the texture and set the distance of its repetitions (DaftPunk's
            # visor texts), see pn_glowmesh.wgsl.
            out["kind"] = 4
            out["glow"] = {"cull": int(fl.get("_CullMode", 0.0)), "wrap": True, "clamped": sorted(clamped)}

    c = col.get("_Color", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
    out["color"] = [round(c[k], 5) for k in ("r", "g", "b", "a")]
    out["intensity"] = f("_Intensity", 1.0)
    light = next((e for e in light_entries if e[2] == "_Color"), None)
    if light is not None:
        out["light"] = [light[0]] + list(light[3] or [round(light[1], 5), 0.0, 0, 1.0, False, False])
    return out


def spectro_entry(scene, mat, mesh, color_array, store):
    """Equalizer (Beat Saber: Custom/CustomParticles with COLOR_ARRAY and SPECTROGRAM_COLOR, e.g.
    the visors of DaftPunk, RockMixtape's runway): the spectrogram switches and scales the cells
    of the mesh, each in the color of a light. None if not supported (with a message)."""
    offset, ids = color_array
    kws = material_keywords(mat)
    fl, col = mat_props(mat, "m_Floats"), mat_props(mat, "m_Colors")

    def f(name, default=0.0):
        return round(fl.get(name, default), 6)

    problems = []
    main = _tex_env(mat, "_MainTex")
    if main is not None and main["m_Width"] * main["m_Height"] > 1:
        problems.append("_MainTex")
    extra = kws - {"COLOR_ARRAY", "SPECTROGRAM_COLOR", "MAIN_TEXTURE", "MASK", "SQUARE_ALPHA", "HEIGHT_FOG", "_ALPHACHANNEL_RED", "_FOGTYPE_ALPHA",
                   "_WHITEBOOSTTYPE_ALWAYS", "_WHITEBOOSTTYPE_MAINEFFECT", "REMAP_WHITEBOOST_START"}
    problems += sorted(extra)
    if "SQUARE_ALPHA" not in kws:
        problems.append("without SQUARE_ALPHA")
    if fl.get("_BlendOp", 0.0) not in (0.0, 4.0) or fl.get("_BlendSrcFactor") != 1.0 or fl.get("_BlendDstFactor") != 1.0:
        problems.append("blend mode")
    # REMAP_WHITEBOOST_START: (alpha - start) / (1 - start); with the start 1 there is no boost.
    remap = "REMAP_WHITEBOOST_START" in kws
    if remap and fl.get("_WhiteboostRemapStart", 0.0) < 1.0:
        problems.append("_WhiteboostRemapStart")
    mask = _tex_env(mat, "_MaskTex") if "MASK" in kws else None
    mask_st = next((e["second"] for e in mat["m_SavedProperties"]["m_TexEnvs"] if e["first"] == "_MaskTex"), None)
    if mask is not None and mask_st is not None:
        st = [mask_st["m_Scale"][k] for k in ("x", "y")] + [mask_st["m_Offset"][k] for k in ("x", "y")]
        if st != [1.0, 1.0, 0.0, 0.0] or any((col.get("_MaskPanning") or {}).get(k) for k in ("r", "g")):
            problems.append("_MaskTex_ST")
    if problems:
        print("  {}: equalizer material {} not supported: {}".format(scene.sf.name, mat.get("m_Name"), ", ".join(problems)))
        return None

    main_red = 1.0
    if main is not None:
        rgba = _texture_rgba_image(scene.env, main)
        main_red = _srgb_to_linear(rgba.getpixel((0, 0))[0] / 255.0) if rgba is not None else 1.0
    fog = (f("_FogHeightOffset"), f("_FogHeightScale", 1.0)) if "HEIGHT_FOG" in kws else (0.0, 0.0)
    parts = store.add_spectro_parts(mesh, offset, fog, f("_MaskStrength", 1.0) if mask is not None else 0.0)
    parts = [{"mesh": mi, "lights": [ids[e] if 0 <= e < len(ids) else -1 for e in entries]} for mi, entries in parts if mi is not None]
    if not parts:
        return None
    entry = {
        "parts": parts,
        "base": f("_SpectrogramBaseValue"),
        "range": f("_SpectrogramRange"),
        "intensity": f("_Intensity", 1.0),
        "alpha_mul": round(f("_AlphaMultiplier", 1.0) * main_red, 6),
        "white_boost": f("_QuestWhiteboostMultiplier", 1.0) if kws & {"_WHITEBOOSTTYPE_ALWAYS", "_WHITEBOOSTTYPE_MAINEFFECT"} and not remap else 0.0,
        "max": fl.get("_BlendOp", 0.0) == 4.0,  # BlendOp.Max
    }
    if mask is not None:
        entry["_mask"] = mask
    return entry


def export_spectro_masks(scene, pack_dir, renderers):
    """Mask textures of the equalizers ("RTX5", the alpha is used)."""
    names = {}
    for entry in renderers:
        spectro = entry.get("spectro")
        mask = spectro.pop("_mask", None) if spectro else None
        if mask is None:
            continue
        key = (mask["__file"].name, mask["__path_id"])
        if key not in names:
            img = _texture_rgba_image(scene.env, mask)
            if img is None:
                print("  {}: mask {} of an equalizer not supported".format(scene.sf.name, mask.get("m_Name")))
                names[key] = ""
            else:
                names[key] = "spectro_mask_{}.tex".format(len(names))
                levels = [img]
                while max(levels[-1].size) > 1:
                    levels.append(levels[-1].resize((max(1, levels[-1].width // 2), max(1, levels[-1].height // 2))))
                with open(os.path.join(pack_dir, names[key]), "wb") as fh:
                    fh.write(b"RTX5" + struct.pack("<3I", img.width, img.height, len(levels)))
                    for level in levels:
                        fh.write(level.tobytes())
        spectro["mask"] = names[key]


def lightning_entry(scene, node, mat, anim_of, group_of):
    """Lightning with a moving end (Beat Saber: Custom/SimpleLightning with ENABLE_TARGET_POINT,
    MaterialPropertyBlockPositionUpdater sets _TargetPoint to the position of a transform every
    frame), None for other meshes."""
    if scene.shader_name(mat) != "Custom/SimpleLightning" or "ENABLE_TARGET_POINT" not in material_keywords(mat):
        return None
    comp = next((c for name, c in node.comps if name == "MaterialPropertyBlockPositionUpdater" and c.get("_property") == "_TargetPoint"), None)
    target = scene.node_of_pptr(comp, comp.get("_targetTransform")) if comp is not None else None
    if target is None:
        return None
    fl = mat_props(mat, "m_Floats")
    setter = next((c for name, c in node.comps if name == "MaterialPropertyBlockColorSetter"), {})

    def look(fl):
        def f(name):
            return round(fl.get(name, 0.0), 6)

        return {
            "extrude": f("_Extrude"),
            "small": [f("_NoiseSmallScale"), f("_SmallScaleNoiseScrollingSpeed"), f("_SmallScaleNoiseStrength")],
            "big": [f("_NoiseBigScale"), f("_BigScaleNoiseScrollingSpeed"), f("_BigScaleNoiseStrength")],
            "x_strength": f("_XNoiseOffsetStrength"),
            "edge_fade": f("_EdgeFadeStrength"),
            "color_boost": f("_ColorBoost"),
            "white_boost": f("_WhiteBoost"),
        }

    entry = {"target": to_rs_v(target.pos), **look(fl), "hide_off": bool(setter.get("_disableOnZeroAlpha"))}
    if "ENABLE_TIME_OFFSET" in material_keywords(mat):
        entry["time_offset"] = round(fl.get("_TimeOffset", 0.0), 6)  # Without the time, see float FX (_TimeOffset).

    # Also drawn into the bloom pre-pass (the light of the fog) before the blur, with its own material.
    nonlight = next((c for name, c in node.comps if name == "BloomPrePassBackgroundNonLightRenderer"), None)
    if nonlight is not None and nonlight.get("_executionTimeType") == 1 and nonlight.get("_useCustomMaterial"):
        fog_mat = nonlight["__file"].deref(nonlight.get("_customMaterial"))
        if fog_mat is not None and scene.shader_name(fog_mat) == "Custom/SimpleLightning":
            entry["fog"] = look(mat_props(fog_mat, "m_Floats"))
    anim, rel = anim_of(target)
    if anim >= 0:
        entry["target"] = to_rs_v(rel[0])
        entry["target_anim"] = anim
    elif group_of(target) >= 0:
        entry["target_group"] = group_of(target)
    return entry


LIGHTNING_MAIN_ROWS = 64
LIGHTNING_NOISE_SIZE = 512
LIGHTNING_ROWS = 768


def export_lightning_texture(scene, pack_dir, renderers, renderer_nodes):
    """Texture of the lightnings ("RTX5", 512 x 768): rows 0..64 the profile over the width of the
    strip (_MainTex, sampled with uv.yx; 32 or 64 texels, stretched), clamped up to row 128, rows 128..640
    _NoiseTex; the rest is the clamped profile again. _TimingTex (one row, point sampling) goes to
    the JSON. Returns {tex, timing} or None. All lightnings of Beat Saber share these textures."""
    try:
        from PIL import Image
    except ImportError:
        return None
    result, key = None, None
    for entry, node in zip(renderers, renderer_nodes):
        if "lightning" not in entry:
            continue
        mat = _node_material(node)
        texs = [_tex_env(mat, name) for name in ("_MainTex", "_NoiseTex", "_TimingTex")]
        if any(t is None for t in texs):
            print("  {}: lightning {} without textures".format(scene.sf.name, node.name))
            continue
        names = tuple(t.get("m_Name") for t in texs)
        if key is not None:
            if names != key:
                print("  {}: lightning {} with other textures ({}) not supported".format(scene.sf.name, node.name, ", ".join(names)))
            continue
        main, noise = [_texture_rgba_image(scene.env, t) for t in texs[:2]]
        timing = _texture_channel(scene.env, texs[2], "r")
        if main is None or noise is None or timing is None or main.height > LIGHTNING_MAIN_ROWS or noise.size != (LIGHTNING_NOISE_SIZE,) * 2:
            print("  {}: textures of lightning {} not supported".format(scene.sf.name, node.name))
            continue
        # The mesh reaches both columns (uv.y 0 and 1), they are the same but for the last bit.
        main = main.convert("RGBA").resize((1, main.height), Image.BOX).resize((1, LIGHTNING_MAIN_ROWS), Image.BILINEAR).resize((LIGHTNING_NOISE_SIZE, LIGHTNING_MAIN_ROWS), Image.NEAREST)
        comp = Image.new("RGBA", (LIGHTNING_NOISE_SIZE, LIGHTNING_ROWS))
        comp.paste(main, (0, 0))
        last = main.crop((0, LIGHTNING_MAIN_ROWS - 1, LIGHTNING_NOISE_SIZE, LIGHTNING_MAIN_ROWS))
        first = main.crop((0, 0, LIGHTNING_NOISE_SIZE, 1))
        comp.paste(last.resize((LIGHTNING_NOISE_SIZE, 64), Image.NEAREST), (0, 64))
        comp.paste(noise.convert("RGBA"), (0, 128))
        comp.paste(first.resize((LIGHTNING_NOISE_SIZE, 128), Image.NEAREST), (0, 640))
        name = "lightning.tex"
        with open(os.path.join(pack_dir, name), "wb") as f:
            f.write(b"RTX5" + struct.pack("<3I", comp.width, comp.height, 5))  # 5 mip levels: 4 rows of the profile
            for mip in range(5):
                f.write(comp.resize((comp.width >> mip, comp.height >> mip), Image.BOX).tobytes())
        key = names
        result = {"tex": name, "timing": [round(v / 255.0, 6) for v in timing[2][:timing[0]]]}
    return result


def _node_material(node):
    """First material of the MeshRenderer of a node, None without it."""
    mr = next((c for cn, c in node.comps if cn == CLASS_MESHRENDERER), None)
    if mr is None:
        return None
    return next((m for m in (mr["__file"].deref(ref) for ref in mr.get("m_Materials", [])) if m is not None), None)


def export_fire_effects(scene, store, pack_dir, renderers_out, renderer_nodes, anim_of, group_of):
    """Fire of Pyro and Metallica (Beat Saber: BurstFireEffect, ContinuousFireEffect): flipbook
    meshes (Custom/CustomParticles with TEXTURE_FLIPBOOK and _CUSTOM_TIME_SONG_TIME) started by the
    color events of a light group element. The bloom renderers only draw into the bloom pre-pass
    (off without post-processing); their curve drives the light with _lightId (fog, lightmap), the
    private point light of the pipes (Pyro) and the emission of the lamps (Metallica).
    Returns (fires, fire_mats)."""
    fires, mats, mat_index = [], [], {}
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name not in ("BurstFireEffect", "ContinuousFireEffect") or not comp.get("m_Enabled", 1):
                continue
            ctl = comp["__file"].deref(comp.get("_flipBookPropertyBlockController"))
            if ctl is None:
                continue
            renderers = []
            for ref in ctl.get("_renderers", []):
                mr = ctl["__file"].deref(ref)
                rn = scene.node_of_pptr(ctl, ref)
                if mr is None or rn is None:
                    continue
                mf = next((c for cn, c in rn.comps if cn == CLASS_MESHFILTER), None)
                mesh = mf["__file"].deref(mf.get("m_Mesh")) if mf is not None else None
                ms = [mr["__file"].deref(m) for m in mr.get("m_Materials", [])]
                mat = next((m for m in ms if m is not None), None)
                if mesh is None or mat is None or scene.shader_name(mat) != "Custom/CustomParticles":
                    continue
                kws = material_keywords(mat)
                if "TEXTURE_FLIPBOOK" not in kws:
                    print("  {}: fire material {} without TEXTURE_FLIPBOOK not supported".format(scene.sf.name, mat.get("m_Name")))
                    continue
                key = (mat["__file"].name, mat["__path_id"])
                if key not in mat_index:
                    tex = _fire_texture(scene.env, mat, pack_dir, len(mats))
                    if tex is None:
                        print("  {}: texture of fire material {} not supported".format(scene.sf.name, mat.get("m_Name")))
                        continue
                    fl = {f["first"]: f["second"] for f in mat["m_SavedProperties"]["m_Floats"]}
                    col = mat_props(mat, "m_Colors")
                    entry = {  # _Color is set by the effect: (1, 1, 1, alpha).
                        "tex": tex[0], "rows_main": tex[1], "rows_gradient": tex[2],
                        "cols": fl.get("_FlipbookColumns", 1.0), "rows": fl.get("_FlipbookRows", 1.0),
                        "nonloop": fl.get("_FlipbookNonloopableFrames", 0.0), "speed": fl.get("_FlipbookSpeed", 1.0),
                        "alpha_mul": round(fl.get("_AlphaMultiplier", 1.0), 5), "intensity": round(fl.get("_Intensity", 1.0), 5),
                        "gradient": [round(fl.get("_GradientPosition", 0.5), 5), round(fl.get("_GradientPanningSpeed", 0.0), 5)],
                        "blend": "FLIPBOOK_BLENDING_OFF" not in kws,
                        "vertex_alpha": "VERTEX_COLOR" in kws,
                        "square_alpha": "SQUARE_ALPHA" in kws,
                        "billboard_y": "_BILLBOARD_Y_AXIS" in kws,
                        "white_boost": round(fl.get("_QuestWhiteboostMultiplier", 1.0), 5) if kws & {"_WHITEBOOSTTYPE_ALWAYS", "_WHITEBOOSTTYPE_MAINEFFECT"} else 0.0,
                        "time_offset": round(fl.get("_TimeOffset", 0.0), 5),
                    }
                    if "DISSOLVE" in kws:
                        ax = col.get("_DissolveAxisVector", {"r": 0.0, "g": 1.0, "b": 0.0})
                        # Object space axis, Unity (x, y, z) -> rsaber (x, z, y) like the vertices.
                        entry["dissolve"] = [ax["r"], ax["b"], ax["g"], fl.get("_DissolveOffset", 0.0),
                                             fl.get("_DissolveGradientWidth", 1.0), 1.0 if fl.get("_InvertDissolve", 0.0) > 0.5 else 0.0]
                    mat_index[key] = len(mats)
                    mats.append(entry)
                try:
                    mesh_i = store.add(mesh)
                except Exception as e:
                    print("  Fire mesh {} skipped: {}".format(mesh.get("m_Name"), e))
                    continue
                if mesh_i is None:
                    continue
                entry = {"mesh": mesh_i, "mat": mat_index[key], "pos": to_rs_v(rn.pos), "rot": to_rs_q(rn.rot), "scale": to_rs_s(rn.scale)}
                anim, rel = anim_of(rn)
                if anim >= 0:
                    entry.update(rs_trs(rel))
                    entry["anim"] = anim
                elif group_of(rn) >= 0:
                    entry["group"] = group_of(rn)
                renderers.append(entry)
            if not renderers:
                continue
            burst = name == "BurstFireEffect"
            fire = {"kind": "burst" if burst else "continuous", "group": comp.get("_groupId", -1), "element": comp.get("_elementId", -1),
                    "renderers": renderers}
            if burst:
                fire["fade_out"] = round(comp.get("_fadeOutDuration", 1.0), 5)
                fire["curve"] = _curve_keys(comp.get("_flipbookFadeOutCurve"))
                fire["bloom_curve"] = _curve_keys(comp.get("_bloomFadeOutCurve"))
            else:
                fire["fade_in"] = round(comp.get("_fadeInDuration", 1.0), 5)
                fire["fade_out"] = round(comp.get("_fadeOutDuration", 1.0), 5)
                fire["sustain"] = round(comp.get("_sustainDuration", 1.0), 5)
                fire["curve"] = _curve_keys(comp.get("_flipbookSustainCurve"))
                fire["bloom_curve"] = _curve_keys(comp.get("_bloomSustainCurve"))
            # FireEffect.NotifyAlphaWasChanged: the light gets the color with the alpha of the bloom.
            light = comp["__file"].deref(comp.get("_customLightColorContribution"))
            if comp.get("_contributeCustomLightColor") and light is not None and comp.get("_lightId", -1) >= 0:
                c = light.get("_color", {})
                fire["light"] = {"id": comp["_lightId"], "color": [round(c.get(k, 0.0), 5) for k in ("r", "g", "b")]}
            # _PrivatePointLightColor or _EmissionTexColor of these renderers: color * alpha.
            use_emission = bool(comp.get("_useEmissionColor"))
            ctl = comp["__file"].deref(comp.get("_emissionTextureColorPropertyBlockController" if use_emission else "_privatePointLightPropertyBlockController"))
            nodes = [scene.node_of_pptr(ctl, ref) for ref in ctl.get("_renderers", [])] if ctl is not None else []
            lit = [i for i, n in enumerate(renderer_nodes) if any(n is t for t in nodes)]
            if lit:
                c = comp.get("_pointLightColor", {})
                fire["lit"] = {"renderers": lit, "emission": use_emission, "color": [round(c.get(k, 0.0), 5) for k in ("r", "g", "b", "a")]}
            fires.append(fire)
    return fires, mats


def export_unlit_spectrograms(scene):
    """Spectrograms with Custom/UnlitSpectrogram (Interscope, LinkinPark): a transparent bar mask
    (disassembled: a = _Color.a where 1 - uv.y >= 1 - (_SpectrogramData[uv.x * 63] + 0.05) *
    _SpectrogramScale, rgb = _Color, both faded to the fog color and alpha 0 by the bloom fog;
    blended with the material's _BlendSrcFactor/_BlendDstFactor). The meshes are strips of quads
    with a constant uv.x and uv.y from 0 (inner edge) to 1 (outer edge), so each quad is exported
    as its inner edge (center, along) and the vector to the outer edge (world, rsaber axes); the
    visible part grows from the inner edge."""
    specs = spectrogram_renderers(scene)
    out = []
    for n in scene.nodes:
        if not n.active:
            continue
        mr = next((c for x, c in n.comps if x == 23), None)
        mf = next((c for x, c in n.comps if x == 33), None)
        if mr is None or mf is None or not mr.get("m_Enabled", 1) or specs.get((mr["__file"].name, mr["__path_id"])) != -1:
            continue
        mat = mr["__file"].deref(mr["m_Materials"][0]) if mr.get("m_Materials") else None
        if mat is None or scene.shader_name(mat) != "Custom/UnlitSpectrogram":
            continue
        mesh = mf["__file"].deref(mf["m_Mesh"])
        try:
            m = decode_mesh(mesh, mesh["__file"])
        except ValueError as e:
            print("  {}: spectrogram {}: {}".format(scene.sf.name, n.name, e))
            continue
        pos, uv = m["positions"], m["uv0"]
        if not uv:
            continue
        fl = {e["first"]: e["second"] for e in mat["m_SavedProperties"]["m_Floats"]}
        col = next((e["second"] for e in mat["m_SavedProperties"]["m_Colors"] if e["first"] == "_Color"), {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0})
        if (fl.get("_BlendSrcFactor"), fl.get("_BlendDstFactor")) != (5.0, 10.0):
            print("  {}: blending of spectrogram {} not supported".format(scene.sf.name, n.name))
            continue

        def world(v):
            return to_rs_v(vadd(n.pos, qrot(n.rot, vmul(n.scale, v))))

        quads = []
        for tri_list in m["submeshes"]:
            # Group the vertices of each quad: two triangles sharing two vertices.
            for i in range(0, len(tri_list) - 5, 6):
                ids = sorted(set(tri_list[i:i + 6]))
                if len(ids) != 4:
                    continue
                inner = [j for j in ids if uv[j][1] < 0.5]
                outer = [j for j in ids if uv[j][1] >= 0.5]
                if len(inner) != 2 or len(outer) != 2:
                    continue
                a0, a1 = world(pos[inner[0]]), world(pos[inner[1]])
                center = [(a0[c] + a1[c]) / 2.0 for c in range(3)]
                outer_c = [(world(pos[outer[0]])[c] + world(pos[outer[1]])[c]) / 2.0 for c in range(3)]
                along = [a1[c] - a0[c] for c in range(3)]
                out_v = [outer_c[c] - center[c] for c in range(3)]
                uv_out = (uv[outer[0]][1] + uv[outer[1]][1]) / 2.0
                index = max(0, min(63, int(uv[inner[0]][0] * 63.0)))  # ftou(uv.x * 63)
                quads.append([round(x, 5) for x in center + along + out_v] + [round(uv_out, 5), index])
        if quads:
            out.append({
                "color": [round(_srgb_to_linear(col[k]), 5) for k in "rgb"] + [round(col["a"], 5)],
                "scale": round(fl.get("_SpectrogramScale", 1.0), 5),
                "quads": quads,
            })
    return out


def _texture_rgba(env, tex):
    """RGBA of a texture (mip 0, rows as stored by Unity), (width, height, bytes) or None."""
    w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
    data = _texture_data(env, tex)
    if data is None:
        return None
    if fmt == 4:  # RGBA32
        return w, h, bytes(data[:w * h * 4])
    if fmt == 1:  # Alpha8
        return w, h, b"".join(bytes((255, 255, 255, a)) for a in data[:w * h])
    if fmt in (10, 12, 25):  # DXT1, DXT5, BC7
        try:
            from PIL import Image
        except ImportError:
            return None
        size = ((w + 3) // 4) * ((h + 3) // 4) * (8 if fmt == 10 else 16)
        img = Image.frombytes("RGBA", (w, h), bytes(data[:size]), "bcn", {10: 1, 12: 3, 25: 7}[fmt])
        return w, h, img.tobytes()
    return None


def export_fog(scene):
    """Parameters of the bloom fog (BloomFogEnvironment)."""
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name == "BloomFogEnvironment":
                params = comp["__file"].deref(comp.get("_fogParams"))
                if params is not None:
                    return {
                        "attenuation": round(params.get("attenuation", 0.002), 6),
                        "offset": round(params.get("offset", 0.0), 4),
                        "height_start": round(params.get("heightFogStartY", -300.0), 4),
                        "height_height": round(params.get("heightFogHeight", 10.0), 4),
                    }
    return None


def export_sky(scene):
    """Sky gradient added to the bloom fog (BloomPrePassBackgroundColorsGradient)."""
    for node in scene.nodes:
        if not node.active:
            continue
        comps = dict((name, comp) for name, comp in node.comps if isinstance(name, str))
        grad = comps.get("BloomPrePassBackgroundColorsGradient")
        if grad is None:
            continue
        elements = []
        for e in grad.get("_elements", []):
            c = e.get("color", {})
            elements.append({
                "color": [round(c.get(k, 0.0), 4) for k in ("r", "g", "b", "a")],
                "t": round(e.get("startT", 0.0), 4),
                "exp": round(e.get("exp", 1.0), 4),
            })
        tint = grad.get("_tintColor", {"r": 1, "g": 1, "b": 1, "a": 1})
        sky = {
            "elements": elements,
            "tint": [round(tint.get(k, 1.0), 4) for k in ("r", "g", "b", "a")],
        }
        scheme = comps.get("BloomPrePassBackgroundColorsGradientFromColorSchemeColors")
        if scheme is not None:
            # Element colors from the color scheme: [index, env color (0: env0, 1: env1, 2: env0 boost, 3: env1 boost), intensity]
            sky["scheme"] = [[i, e.get("environmentColor", 0), round(e.get("intensity", 1.0), 4)] for i, e in enumerate(scheme.get("_elements", [])) if e.get("loadFromColorScheme", 0)]
        tint_light = comps.get("BloomPrePassBackgroundColorsGradientTintColorWithLightId")
        if tint_light is not None:
            sky["tint_light"] = light_mix(tint_light)
            if tint_light.get("_useGrayscale", 0):
                sky["tint_light"]["grayscale"] = round(tint_light.get("grayscaleFactor", 0.0), 4)
        tint_ids = comps.get("BloomPrePassBackgroundColorsGradientTintColorWithLightIds")
        if tint_ids is not None and tint_ids.get("_ID", -1) >= 0:
            sky["tint_light"] = {"ids": [[tint_ids["_ID"], 1.0]], "mix": 1, "mul_alpha": True, "intensity": 1.0, "max_intensity": 1.0}
        return sky
    return None


def export_fake_mirror(scene):
    """Mirror setting "low" of Beat Saber (FakeMirrorObjectsInstaller, FakeMirrorSettings): the
    notes, bombs and walls are drawn a second time below the floor and shine through the floor
    mirror (additive floor material). They are only drawn where the stencil is set by the
    SetDepthOnly meshes (DisableWhenMirrorIsEnabled): rects [x0, y0, x1, y1, height]."""
    settings = None
    installer = False
    rects = []
    for node in scene.nodes:
        if not node.active:
            continue
        comps = dict((name, comp) for name, comp in node.comps)
        installer |= "FakeMirrorObjectsInstaller" in comps
        settings = comps.get("FakeMirrorSettings", settings)
        if "DisableWhenMirrorIsEnabled" not in comps:
            continue
        mf = comps.get(CLASS_MESHFILTER)
        mesh = mf["__file"].deref(mf.get("m_Mesh")) if mf is not None else None
        if mesh is None:
            continue
        c, e = vec3(mesh["m_LocalAABB"]["m_Center"]), vec3(mesh["m_LocalAABB"]["m_Extent"])
        pts = []
        for i in range(8):
            v = [(c[k] + (e[k] if i >> k & 1 else -e[k])) * node.scale[k] for k in range(3)]
            pts.append(to_rs_v([a + b for a, b in zip(qrot(node.rot, v), node.pos)]))
        rects.append([min(p[0] for p in pts), min(p[1] for p in pts), max(p[0] for p in pts), max(p[1] for p in pts), max(p[2] for p in pts)])
    if not installer or settings is None or not rects:
        return None
    entry = {
        "transparency": round(settings.get("_fakeMirrorTransparency", 0.1), 5),
        "rects": rects,
    }
    if settings.get("_useVertexDistortion", 0):
        # Noise scale, strength, scale of the distance; direction (rsaber axes).
        entry["distortion"] = [round(settings.get(k, d), 5) for k, d in (("_vertexDistortionNoiseScale", 1.5), ("_vertexDistortionStrength", 0.08), ("_vertexDistortionZposMultiplier", 0.1))]
        entry["distortion_dir"] = to_rs_v(vec3(settings["_vertexDistortionDirectionality"]))
    return entry


def export_dir_lights(scene):
    """Beat Saber's directional lights (max. 5, see LightManager), colored by light ids."""
    res = []
    for node in scene.nodes:
        if not node.active:
            continue
        comps = dict((name, comp) for name, comp in node.comps if isinstance(name, str))
        light = comps.get("DirectionalLight")
        if light is None:
            continue
        c = light.get("color", {})
        entry = {
            "name": node.name,
            "pos": to_rs_v(node.pos),
            "dir": to_rs_v(vscale(qrot(node.rot, (0, 0, 1)), -1)),
            "radius": round(light.get("radius", 100.0), 4),
            "intensity": round(light.get("intensity", 1.0), 4),
            "color": [round(c.get(k, 0.0), 4) for k in ("r", "g", "b", "a")],
        }
        ids = comps.get("DirectionalLightWithIds")
        if ids is not None:
            entry["lights"] = light_mix(ids)
        res.append(entry)
        if len(res) == 5:
            break
    return res


def walk_prefab(scene, root_tr):
    """Nodes of a prefab, relative to its root (the root transform itself is replaced at runtime)."""
    sub = Scene.__new__(Scene)
    sub.env = scene.env
    sub.sf = root_tr["__file"]
    sub.nodes = []
    sub.by_transform = {}
    sub.by_go = {}
    sub.shader_names = scene.shader_names
    for ch in root_tr["m_Children"]:
        ctr = root_tr["__file"].deref(ch)
        if ctr is not None:
            sub._walk(ctr, None, (0, 0, 0), (0, 0, 0, 1), (1, 1, 1), True, 1)
    return sub.nodes


def export_rings(scene, store):
    """Track lane rings (TrackLaneRingsManager): ring prefab, spacing and the rotation (spin)
    and position (zoom) effects."""

    comps_by_name = {}
    for node in scene.nodes:
        for name, comp in node.comps:
            comps_by_name.setdefault(name, []).append((node, comp))

    def refers(comp, key, target):
        ptr = comp.get(key) or {}
        return ptr.get("m_PathID") == target["__path_id"]

    rings = []
    for node, manager in comps_by_name.get("TrackLaneRingsManager", []):
        if not node.active:
            continue

        prefab = manager["__file"].deref(manager.get("_trackLaneRingPrefab"))
        if prefab is None:
            continue
        go = prefab["__file"].deref(prefab.get("m_GameObject"))
        root_tr = None
        for c in (go or {}).get("m_Component", []):
            comp = go["__file"].deref(c["component"])
            if comp is not None and comp["__class_id"] in (CLASS_TRANSFORM, CLASS_RECTTRANSFORM):
                root_tr = comp
        if root_tr is None:
            continue

        nodes = walk_prefab(scene, root_tr)

        ring_tubes = []
        for pn in nodes:
            if not pn.active:
                continue
            for name, comp in pn.comps:
                if name == "TubeBloomPrePassLightWithId":
                    t = tube_entry(pn, comp, pn.pos, pn.rot, pn.scale)
                    if t is not None:
                        ring_tubes.append(t)

        ring_meshes = []
        for pn in nodes:
            if not pn.active or has_comp(pn, SKIP_OBJECT_COMPONENTS):
                continue
            mr = next((c for name, c in pn.comps if name == CLASS_MESHRENDERER), None)
            mf = next((c for name, c in pn.comps if name == CLASS_MESHFILTER), None)
            if mr is None or mf is None or not mr.get("m_Enabled", 1):
                continue
            mats = [m for m in (mr["__file"].deref(m) for m in mr.get("m_Materials", [])) if m is not None]
            if not mats or any(scene.shader_name(m) in SKIP_SHADERS for m in mats):
                continue
            mesh = mf["__file"].deref(mf.get("m_Mesh"))
            if mesh is None:
                continue
            try:
                mesh_index = store.add(mesh)
            except Exception:
                continue
            if mesh_index is None:
                continue

            col = mat_props(mats[0], "m_Colors")
            base = col.get("_Color", {"r": 0.5, "g": 0.5, "b": 0.5})
            emis = col.get("_EmissionColor", {"r": 0, "g": 0, "b": 0})
            color = [max(0.02, min(1.0, base[k] * 0.22 + emis[k] * 0.08)) for k in ("r", "g", "b")]

            me = store.meshes[mesh_index]
            center = vadd(pn.pos, qrot(pn.rot, vmul(pn.scale, me["center"])))
            weights = {}
            for t in ring_tubes:
                d = seg_dist(center, *t["_seg"])
                w = t["intensity"] * min(1.0, t["width"] * 2.5 + 0.2) / (1.0 + (d / 6.0) ** 2)
                weights[t["light_id"]] = weights.get(t["light_id"], 0.0) + w

            ring_meshes.append({
                "mesh": mesh_index,
                "pos": to_rs_v(pn.pos),
                "rot": to_rs_q(pn.rot),
                "scale": to_rs_s(pn.scale),
                "color": [round(c, 4) for c in color],
                "lights": [[lid, round(min(1.5, w), 4)] for lid, w in sorted(weights.items()) if w > 0.02],
                "mat": material_entry(scene, mats[0]),
            })

        for t in ring_tubes:
            del t["_seg"]

        # Beat Saber places ring i at offset + forward * i * step and then animates the local
        # z position (the rings are children of the manager or in the scene root).
        step = manager.get("_ringPositionStep", 1.0)
        if manager.get("_spawnAsChildren", 0):
            base_pos, base_rot, offset_z, init_step = node.pos, node.rot, 0.0, step
        else:
            forward = qrot(node.rot, (0, 0, 1))
            base_pos, base_rot, offset_z, init_step = (node.pos[0], node.pos[1], 0.0), (0, 0, 0, 1), node.pos[2], step * forward[2]

        entry = {
            "count": manager.get("_ringCount", 0),
            "base_pos": to_rs_v(base_pos),
            "base_rot": to_rs_q(base_rot),
            "offset_z": round(offset_z, 4),
            "init_step": round(init_step, 4),
            "meshes": ring_meshes,
            "tubes": ring_tubes,
        }

        for _, effect in comps_by_name.get("TrackLaneRingsRotationEffect", []):
            if not refers(effect, "_trackLaneRingsManager", manager):
                continue
            entry["startup"] = {
                "angle": effect.get("_startupRotationAngle", 0.0),
                "step": effect.get("_startupRotationStep", 0.0),
                "propagation": effect.get("_startupRotationPropagationSpeed", 1),
                "flexy": effect.get("_startupRotationFlexySpeed", 1.0),
            }
            for _, spawner in comps_by_name.get("TrackLaneRingsRotationEffectSpawner", []):
                if refers(spawner, "_trackLaneRingsRotationEffect", effect):
                    entry["spin"] = {
                        "event": spawner.get("_beatmapEventType", 8),
                        "rotation": spawner.get("_rotation", 0.0),
                        "step": spawner.get("_rotationStep", 0.0),
                        "step_type": spawner.get("_rotationStepType", 0),
                        "propagation": spawner.get("_rotationPropagationSpeed", 1),
                        "flexy": spawner.get("_rotationFlexySpeed", 1.0),
                    }

        for _, spawner in comps_by_name.get("TrackLaneRingsPositionStepEffectSpawner", []):
            if refers(spawner, "_trackLaneRingsManager", manager):
                entry["zoom"] = {
                    "event": spawner.get("_beatmapEventType", 9),
                    "min_step": spawner.get("_minPositionStep", 1.0),
                    "max_step": spawner.get("_maxPositionStep", 1.0),
                    "speed": spawner.get("_moveSpeed", 1.0),
                }

        if entry["count"] > 0 and (ring_meshes or ring_tubes):
            rings.append(entry)

    return rings


def scene_file_of(env, bundle, scene_name):
    """Serialized file of a scene. A scene bundle can contain several scenes, the AssetBundle
    object maps the scene paths to the files (m_SceneHashes)."""
    scene_files = [env.files[name.lower()] for name in bundle.files if name.lower() in env.files]
    for sf in scene_files:
        for pid, o in sf.objects.items():
            if o.class_id != CLASS_ASSETBUNDLE:
                continue
            for entry in sf.read(pid).get("m_SceneHashes", []):
                path, cab = entry.get("first", ""), entry.get("second", "")
                stem = os.path.splitext(os.path.basename(path))[0]
                if stem.lower() == scene_name.lower() and cab.lower() in env.files:
                    return env.files[cab.lower()]
    # Fallback: the serialized file with the most game objects.
    return max(scene_files, key=lambda sf: sum(1 for o in sf.objects.values() if o.class_id == CLASS_GAMEOBJECT))


def all_scene_names(bundle_dir):
    """Names of all environment scenes of the installation (from the scene paths in the
    AssetBundle objects of the scene bundles), e.g. "WeaveEnvironment"."""
    names = set()
    for path in sorted(scene_bundles(bundle_dir).values()):
        try:
            env = Environment()
            bundle = env.load_bundle(path)
            for name in bundle.files:
                sf = env.files.get(name.lower())
                if sf is None:
                    continue
                for pid, o in sf.objects.items():
                    if o.class_id != CLASS_ASSETBUNDLE:
                        continue
                    for entry in sf.read(pid).get("m_SceneHashes", []):
                        stem = os.path.splitext(os.path.basename(entry.get("first", "")))[0]
                        if stem.lower().endswith("environment"):
                            names.add(stem)
        except Exception as e:
            print("  {}: {}".format(os.path.basename(path), e))
    return sorted(names)


# Menu environment (Beat Saber: MainMenu scene, DefaultMenuEnvironment and MenuEnvironmentCore,
# the dust around the camera), imported as the pack MenuEnvironment. The floor (BasicMenuGround)
# and the fog ring are drawn by rsaber itself (they change with the menu lights).
MENU_ENV_NAME = "MenuEnvironment"
MENU_ENV_ROOTS = ("DefaultMenuEnvironment", "MenuEnvironmentCore", "DustPS")
# The logo (DefaultMenuEnvironment/Logo: sprites, neon tubes, the flickering E with sparks) is part
# of the pack (see export_platform and export_logo_flicker); ui/logo.png (export_logo) stays the
# 2D fallback of rsaber's main menu window.
MENU_ENV_SKIP = ("BasicMenuGround", "MenuFogRing", "MenuFogRing (1)")
# Light ids of the menu tubes without id (the neon letters of the logo): static colors.
MENU_STATIC_LIGHT_ID = 1000


def static_light_switch(light_id, srgb, intensity):
    """A light which is on from the start with a fixed color (no event of the map switches it:
    event -1). The light show uses color1 for lights which are on at the start."""
    color = {"color": [round(srgb[0], 5), round(srgb[1], 5), round(srgb[2], 5)], "mul": [1.0, 1.0, 1.0, round(intensity, 5)]}
    return {"event": -1, "light_id": light_id, "off_intensity": 0.0, "on_start": True, "color0": color, "color1": color}


def menu_light_switches(scene):
    """Colors of the menu lights: the default preset of the MenuLightsManager
    (DefaultMenuLightsPreset: light id -> color of a ColorSO x intensity)."""
    res = []
    for n in scene.nodes:
        for name, comp in n.comps:
            if name != "MenuLightsManager":
                continue
            preset = comp["__file"].deref(comp.get("_defaultPreset"))
            if preset is None:
                continue
            for pair in preset.get("_lightIdColorPairs", []):
                c = pair.get("color", {})
                if pair.get("_useScriptableObjectColor", 1):
                    so = preset["__file"].deref(pair.get("baseColor"))
                    c = (so or {}).get("_color", c)
                res.append(static_light_switch(pair["lightId"], (c.get("r", 0.0), c.get("g", 0.0), c.get("b", 0.0)), pair.get("intensity", 1.0) * c.get("a", 1.0)))
    return res


def export_hydraulic_car(scene, node, jump):
    """A car of Interscope (HydraulicCarJumpEffect, HydraulicCarSuspensionEffect on the car):
    rigid bodies of the body and the wheels with the spring joints between them. The body moves
    up and pitches, the wheels move up (constraints of the rigid bodies), see carphys.rs."""
    body_node = scene.node_of_pptr(jump, jump.get("_rigidbody"))
    if body_node is None:
        return None
    body_rb = next((c for x, c in body_node.comps if x == 54), None)
    if body_rb is None:
        return None
    susp = next((c for x, c in node.comps if x == "HydraulicCarSuspensionEffect"), None)
    susp_joint = (susp or {}).get("_springJoint", {}).get("m_PathID")

    def local_in_car(n):
        # Position in the space of the car (the transform of the effect).
        return qrot(qinv(node.rot), vsub(n.pos, node.pos))

    body_pos = local_in_car(body_node)
    joints = []
    wheel_nodes = []
    for x, j in body_node.comps:
        if x != 145:
            continue
        wn = scene.node_of_pptr(j, j.get("m_ConnectedBody"))
        wrb = next((c for y, c in wn.comps if y == 54), None) if wn is not None else None
        if wn is None or wrb is None:
            continue
        wp = local_in_car(wn)
        joints.append({
            "anchor": [round(c, 5) for c in vec3(j["m_Anchor"])],
            "connected_anchor": [round(c, 5) for c in vec3(j["m_ConnectedAnchor"])],
            "spring": round(j.get("m_Spring", 0.0), 5),
            "damper": round(j.get("m_Damper", 0.0), 5),
            "min": round(j.get("m_MinDistance", 0.0), 5),
            "max": round(j.get("m_MaxDistance", 0.0), 5),
            "tolerance": round(j.get("m_Tolerance", 0.025), 5),
            "suspension": j.get("__path_id") == susp_joint,
            "wheel_pos": [round(c, 5) for c in wp],
            "wheel_mass": round(wrb.get("m_Mass", 1.0), 5),
            "wheel_radius": round(next((c.get("m_Radius", 0.0) * max(wn.scale) for y, c in wn.comps if y == 135), 0.0), 5),
            "wheel_drag": round(wrb.get("m_LinearDamping", 0.0), 5),
        })
        wheel_nodes.append(wn)

    # The floor collider of the car (BoxCollider): the wheels lie on its top.
    floor_y = 0.0
    for n in scene.nodes:
        if n.parent is node:
            box = next((c for y, c in n.comps if y == 65), None)
            if box is not None:
                floor_y = local_in_car(n)[1] + (box["m_Center"]["y"] + box["m_Size"]["y"] * 0.5) * n.scale[1]

    front_index = max(range(len(joints)), key=lambda i: joints[i]["anchor"][2]) if joints else -1
    axis = qrot(node.rot, (1, 0, 0))
    body = {
        "kind": "car",
        "jump_event": jump["_event"],
        "jump_values": list(jump.get("_eventValues", [])),
        "impulse": round(vec3(jump["_impulse"])[1], 5),
        "randomness": round(jump.get("_randomness", 0.0), 5),
        "min_delay": round(jump.get("_minDelayBetweenEvents", 0.0), 5),
        "force_z": round(vec3(jump.get("_position", {"x": 0, "y": 0, "z": 0}))[2] - body_pos[2], 5),
        "contract_event": (susp or {}).get("_contractEvent", -1),
        "contract_values": list((susp or {}).get("_contractEventValues", [])),
        "contract": round((susp or {}).get("_contractDistance", 0.3), 5),
        "expand_event": (susp or {}).get("_expandEvent", -1),
        "expand_values": list((susp or {}).get("_expandEventValues", [])),
        "expand": round((susp or {}).get("_expandDistance", 0.4), 5),
        "mass": round(body_rb.get("m_Mass", 1.0), 5),
        "angular_drag": round(body_rb.get("m_AngularDamping", 0.05), 5),
        "body_y": round(body_pos[1], 5),
        "body_z": round(body_pos[2], 5),
        "floor_y": round(floor_y, 5),
        "joints": joints,
        "front": front_index,
        "pivot": to_rs_v(body_node.pos),
        "axis": to_rs_v(axis),
    }
    return {"body": body, "_body": body_node, "_front": wheel_nodes[front_index] if front_index >= 0 and wheel_nodes[front_index] is not body_node else None}


def import_env(bs_dir, bundle_dir, scene_name, out_dir, shared_env_cache):
    menu = scene_name == MENU_ENV_NAME
    if menu:
        bundles = sorted(glob.glob(os.path.join(bundle_dir, "maincore_scenes_all_*.bundle")))
        scene_bundle = bundles[0] if bundles else None
    else:
        prefix = SCENE_ALIASES.get(scene_name, scene_name.lower())
        scene_bundle = find_bundle(bundle_dir, prefix, "scenes")
    if scene_bundle is None:
        print("  Scene bundle for {} not found, skipped.".format(scene_name))
        return False

    t0 = time.time()
    env = Environment()
    for path in shared_env_cache:
        env.load_bundle(path)
    bundle = env.load_bundle(scene_bundle)
    assets_bundle = None if menu else find_bundle(bundle_dir, prefix, "assets")
    if assets_bundle:
        env.load_bundle(assets_bundle)
    videos_bundle = None if menu else find_bundle(bundle_dir, prefix + "videos", "assets")
    if videos_bundle:
        env.load_bundle(videos_bundle)

    scene_sf = scene_file_of(env, bundle, "MainMenu" if menu else scene_name)
    scene = Scene(env, scene_sf)
    if apply_scene_conditions(scene):
        scene = Scene(env, scene_sf)
    static_switches = []
    if menu:
        def in_menu_env(n):
            while n is not None:
                if n.name in MENU_ENV_SKIP:
                    return False
                if n.name in MENU_ENV_ROOTS:
                    return True
                n = n.parent
            return False
        scene.nodes = [n for n in scene.nodes if in_menu_env(n)]
        static_switches = menu_light_switches(scene)
    _GLOW_TEXTURES.update({"env": env, "list": [], "index": {}})
    scene.moved_nodes = [] if menu else bts_characters.prepare(scene)

    colors = None
    env_size = None
    if assets_bundle:
        env_assets = Environment()
        env_assets.load_bundle(assets_bundle)
        colors = find_color_scheme(env_assets)
        env_size = find_env_size(env_assets, scene_name)
    if colors is None:
        colors = dict(FALLBACK_COLORS)

    store = MeshStore()
    renderers = []
    tubes = []
    groups = []
    light_switch = []
    node_group = {}  # id(node) -> group index (applies to the subtree)
    rotate_pairs = [0]

    def group_of(node):
        while node is not None:
            g = node_group.get(id(node))
            if g is not None:
                return g
            node = node.parent
        return -1

    # Effects which move parts of the environment.

    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name == "LightSwitchEventEffect":
                entry = {
                    "event": comp["_event"],
                    "light_id": comp["_lightsID"],
                    "off_intensity": round(comp.get("_offColorIntensity", 0.0), 5),
                    "on_start": bool(comp.get("_lightOnStart", 0)),
                }
                for key, out in (("_lightColor0", "color0"), ("_lightColor1", "color1"), ("_highlightColor0", "highlight0"), ("_highlightColor1", "highlight1"),
                                 ("_lightColor0Boost", "color0_boost"), ("_lightColor1Boost", "color1_boost"), ("_highlightColor0Boost", "highlight0_boost"), ("_highlightColor1Boost", "highlight1_boost")):
                    ref = color_ref(scene, comp, comp.get(key))
                    if ref is not None:
                        entry[out] = ref
                light_switch.append(entry)

            elif name == "HydraulicCarJumpEffect":
                car = export_hydraulic_car(scene, node, comp)
                if car is not None:
                    groups.append(car["body"])
                    node_group[id(car["_body"])] = len(groups) - 1
                    if car["_front"] is not None:
                        groups.append({"kind": "car_wheel", "car": len(groups) - 1})
                        node_group[id(car["_front"])] = len(groups) - 1

            elif name == "SmoothStepPositionGroupEventEffect":
                # Element i: local position = i * (movement vector * step size * value + base
                # offset) (SetPosition), tweened to the next event of the type; the elements stay
                # where they are until the first event.
                for index, ptr in enumerate(comp.get("_elements", [])):
                    en = scene.node_of_pptr(comp, ptr)
                    if en is None or id(en) in node_group:
                        continue
                    prot = en.parent.rot if en.parent else (0, 0, 0, 1)
                    pscale = en.parent.scale if en.parent else (1, 1, 1)
                    to_world = lambda v: qrot(prot, vmul(pscale, v))
                    step = vscale(vec3(comp.get("_movementVector", {"x": 0, "y": 1, "z": 0})), comp.get("_stepSize", 1.0) * index)
                    base = vsub(vscale(vec3(comp.get("_baseOffset", {"x": 0, "y": 0, "z": 0})), index), vec3(en.tr["m_LocalPosition"]))
                    groups.append({
                        "kind": "step_group",
                        "event": comp.get("_event", -1),
                        "step": to_rs_v(to_world(step)),
                        "base": to_rs_v(to_world(base)),
                        "clamp": bool(comp.get("_clampValue", 0)),
                        "min": int(comp.get("_eventValueMin", 0)),
                        "max": int(comp.get("_eventValueMax", 1)),
                    })
                    node_group[id(en)] = len(groups) - 1

            elif name == "MovementBeatmapEventEffect":
                # Local position = start + offset; the offset moves to the offset of the movement
                # data (same type index of the event modulo the count) with LerpUnclamped(cur,
                # target, fixed dt * speed) per physics step (FixedUpdate).
                offsets = [vec3(m.get("_localPositionOffset", {"x": 0, "y": 0, "z": 0})) for m in comp.get("_movementData", []) if isinstance(m, dict)]
                if offsets:
                    for ptr in comp.get("_transforms", []):
                        tn = scene.node_of_pptr(comp, ptr)
                        if tn is None or id(tn) in node_group:
                            continue
                        prot = tn.parent.rot if tn.parent else (0, 0, 0, 1)
                        pscale = tn.parent.scale if tn.parent else (1, 1, 1)
                        groups.append({
                            "kind": "movement",
                            "event": comp.get("_beatmapEventType", -1),
                            "speed": round(comp.get("_transitionSpeed", 1.0), 5),
                            "offsets": [to_rs_v(qrot(prot, vmul(pscale, o))) for o in offsets],
                        })
                        node_group[id(tn)] = len(groups) - 1

            elif name == "FloatingTransformEffect":
                # Position = origin + TransformDirection(Scale(point, position multiplier)),
                # point = sin((offset + t) * frequency) * amplitude per axis (random values from
                # the ranges, Refresh; Beat Saber takes the max of the z amplitude from x).
                if id(node) not in node_group and not comp.get("_rotationTransform", {}).get("m_PathID"):
                    def rng(key):
                        r = comp.get(key, {"x": 0.1, "y": 0.3})
                        return [round(r.get("x", 0.1), 5), round(r.get("y", 0.3), 5)]
                    amp_z = [rng("_zAmplitude")[0], rng("_xAmplitude")[1]]
                    mul = vec3(comp.get("_positionMultiplier", {"x": 1, "y": 1, "z": 1}))
                    groups.append({
                        "kind": "floating",
                        "amplitude": [rng("_xAmplitude"), rng("_yAmplitude"), amp_z],
                        "frequency": [rng("_xFrequency"), rng("_yFrequency"), rng("_zFrequency")],
                        "axes": [to_rs_v(vscale(qrot(node.rot, a), m)) for a, m in (((1, 0, 0), mul[0]), ((0, 1, 0), mul[1]), ((0, 0, 1), mul[2]))],
                    })
                    node_group[id(node)] = len(groups) - 1

            elif name == "SmoothStepPositionEventEffect":
                # Position = start + movement vector * step size * (value - 4) in the parent space
                # (GetPositionForValue), tweened to the next event of the type (InOutCubic).
                prot = node.parent.rot if node.parent else (0, 0, 0, 1)
                pscale = node.parent.scale if node.parent else (1, 1, 1)
                step = qrot(prot, vmul(pscale, vmul(vec3(comp.get("_movementVector", {"x": 0, "y": 1, "z": 0})), (comp.get("_stepSize", 1.0),) * 3)))
                groups.append({
                    "kind": "smooth_step",
                    "event": comp.get("_event", -1),
                    "step": to_rs_v(step),
                    "clamp": bool(comp.get("_clampValue", 0)),
                    "min": int(comp.get("_eventValueMin", 0)),
                    "max": int(comp.get("_eventValueMax", 1)),
                })
                node_group[id(node)] = len(groups) - 1

            elif name == "LightPairSinMoveEventEffect":
                for side, ev_key, tr_key in (("l", "_eventL", "_transformL"), ("r", "_eventR", "_transformR")):
                    tn = scene.node_of_pptr(comp, comp.get(tr_key))
                    if tn is None:
                        continue
                    prot = tn.parent.rot if tn.parent else (0, 0, 0, 1)
                    pscale = tn.parent.scale if tn.parent else (1, 1, 1)
                    start = qrot(prot, vmul(pscale, vec3(comp["_startPositionOffset"])))
                    end = qrot(prot, vmul(pscale, vec3(comp["_endPositionOffset"])))
                    groups.append({
                        "kind": "sin_move",
                        "side": side,
                        "event": comp[ev_key],
                        "switch_event": comp.get("_switchOverrideRandomValuesEvent", -1),
                        "start": to_rs_v(start),
                        "end": to_rs_v(end),
                        "start_value_offset": round(comp.get("_startValueOffset", 0.0), 5),
                    })
                    node_group[id(tn)] = len(groups) - 1

            elif name in ("LightPairRotationEventEffect", "LightRotationEventEffect"):
                pair = name == "LightPairRotationEventEffect"
                pairs = [("l", "_eventL", "_transformL"), ("r", "_eventR", "_transformR")] if pair else [("", "_event", "_transform")]
                pair_id = rotate_pairs[0] if pair else -1
                if pair:
                    rotate_pairs[0] += 1
                for side, ev_key, tr_key in pairs:
                    tn = scene.node_of_pptr(comp, comp.get(tr_key)) if tr_key in comp else node
                    if tn is None or ev_key not in comp:
                        continue
                    axis = qrot(tn.rot, vec3(comp.get("_rotationVector", {"x": 0, "y": 1, "z": 0})))
                    start_angle = comp.get("_startRotation", 0.0) if pair else 0.0
                    z_offset = node.pos[2] * comp.get("_zPositionAngleOffsetScale", 1.0) if pair and comp.get("_useZPositionForAngleOffset", 0) else 0.0
                    groups.append({
                        "kind": "rotate",
                        "side": side,
                        "event": comp[ev_key],
                        "switch_event": comp.get("_switchOverrideRandomValuesEvent", -1),
                        "pivot": to_rs_v(tn.pos),
                        "axis": to_rs_v(axis),
                        "pair": pair_id,
                        "start_angle": round(-start_angle if side == "r" else start_angle, 4),
                        "speed_mul": round(comp.get("_rotationSpeedMultiplier", 1.0), 4),
                        "z_offset": round(z_offset, 4),
                    })
                    node_group[id(tn)] = len(groups) - 1

    light_groups, anim_nodes, rotation_targets, translation_targets, anim_of, fx_targets, spectro_targets = export_light_groups(scene)
    switch_ids = {id(sn) for t in fx_targets if t["kind"] == "switch" for _, sn in t["_options"] if sn is not None}
    event_switches, event_switch_nodes, event_switch_renderers = collect_event_switches(scene)
    keyword_switch_nodes = {id(n) for e in event_switches if e["kind"] == "keyword"
                            for n in e["_default"] + [n for item in e["items"] for n in item["_nodes"]]}
    switch_ids |= event_switch_nodes
    # The bounce tubes of the laser reflections are inactive in the scene (activated by
    # TubeBloomPrePassLightWithHitPoint.SetActive): exported, the runtime shows them.
    switch_ids |= reflection_bounce_nodes(scene)
    renderer_nodes = []
    tube_nodes = []

    # Lights (tubes).

    static_tube_ids = {}  # id(node) -> light id (menu: tubes without id)
    for node in scene.nodes:
        if not menu or not node.active or has_comp(node, ("TubeBloomPrePassLightWithId",)):
            continue
        for name, comp in node.comps:
            if name != "TubeBloomPrePassLight" or "_color" not in comp:
                continue
            light_id = MENU_STATIC_LIGHT_ID + len(static_tube_ids)
            static_tube_ids[id(node)] = light_id
            c = comp["_color"]
            static_switches.append(static_light_switch(light_id, (c["r"], c["g"], c["b"]), comp.get("_colorAlphaMultiplier", 1.0) * c.get("a", 1.0)))
            t = tube_entry(node, comp, node.pos, node.rot, node.scale, light_id)
            if t is not None:
                # The neon tubes of the logo have a MeshRenderer but no MeshFilter: Beat Saber draws
                # nothing for them, they only light the bloom pre-pass (the glow in the fog).
                if not any(name == CLASS_MESHFILTER for name, _ in node.comps):
                    t["mesh"] = False
                tubes.append(t)
                tube_nodes.append(node)

    for node in scene.nodes:
        if not node.active and not switch_active(node, switch_ids):
            continue
        for name, comp in node.comps:
            if name != "TubeBloomPrePassLightWithId":
                continue
            t = tube_entry(node, comp, node.pos, node.rot, node.scale)
            if t is None:
                continue
            t["group"] = group_of(node)
            anim, rel = anim_of(node)
            if anim >= 0:
                tr = tube_entry(node, comp, *rel)
                t["pos"], t["rot"], t["anim"] = tr["pos"], tr["rot"], anim
            tl = comp["__file"].deref(comp.get("_tubeBloomPrePassLight"))
            t["_tl"] = (tl["__file"].name, tl["__path_id"]) if tl is not None else None
            t["_node"] = node
            tubes.append(t)
            tube_nodes.append(node)

    # Static geometry.

    mat_lights = material_lights(scene)
    for node in scene.nodes:
        light_id = static_tube_ids.get(id(node))
        if light_id is not None:
            mat_lights.setdefault(id(node), []).append((light_id, 1.0, "_Color"))
    scene.textures = TextureStore(env)
    scene.noise3d = Noise3DStore(env)
    spectro_renderers = spectrogram_renderers(scene)
    color_arrays = color_array_renderers(scene)
    packing_ids = mesh_packing_ids(scene)
    uv_randoms = uv_random_groups(scene)
    scene.texmesh_textures = TexMeshTextures(env)
    scene.uv3_values = property_block_floats(scene, ("_UV3Scale", "_UV3Offset"))
    scene.light_flags = light_flags(scene)
    # Hit points of the lasers with collisions: sprites placed by the runtime, see export_collisions().
    hit_nodes = {id(hn) for node in scene.nodes if node.active for name, comp in node.comps if name == "TubeBloomPrePassLightCollisionEffect" and comp.get("m_Enabled", 1)
                 for hn in [scene.node_of_pptr(comp, comp.get("_hitPointGameObject"))] if hn is not None}
    tex_switches = texture_switches(scene)

    for node in scene.nodes:
        if not node.active and not switch_active(node, switch_ids):
            continue
        if has_comp(node, SKIP_OBJECT_COMPONENTS) or id(node) in hit_nodes:
            continue
        if is_under(node, lambda n: has_comp(n, SKIP_SUBTREE_COMPONENTS) or any(name == CLASS_CANVAS for name, _ in n.comps)):
            continue

        mr = next((c for name, c in node.comps if name == CLASS_MESHRENDERER), None)
        mf = next((c for name, c in node.comps if name == CLASS_MESHFILTER), None)
        if mr is None or mf is None or not (mr.get("m_Enabled", 1) or mr.get("__path_id") in event_switch_renderers):
            continue

        mats = [mr["__file"].deref(m) for m in mr.get("m_Materials", [])]
        mats = [m for m in mats if m is not None]
        if not mats:
            continue

        mesh = mf["__file"].deref(mf.get("m_Mesh"))
        # Built-in quads only for the keyword switched objects (e.g. HipHop's boombox decals);
        # elsewhere they are glows and laser sources drawn by other paths.
        builtin_quad = (mesh is None and builtin_mesh_id(mf, mf.get("m_Mesh")) == 10210
                        and ("TEXTURE_FLIPBOOK" in material_keywords(mats[0]) or is_under(node, lambda n: id(n) in keyword_switch_nodes)))
        if builtin_quad:
            mesh = BUILTIN_QUAD
        glow_quad = mesh is None and builtin_mesh_id(mf, mf.get("m_Mesh")) == 10210 and scene.shader_name(mats[0]) == "Custom/CustomParticles"
        if mesh is None and not glow_quad:
            continue

        # ColorArrayLightWithIds on a Custom/CustomParticles mesh (e.g. Panic2's windows,
        # RockMixtape's mountain glows): each part of the mesh glows in the color of its entry,
        # drawn as one emissive renderer per entry. With SPECTROGRAM_COLOR (equalizers) the
        # spectrogram also scales the color, see spectro_entry().
        ca = color_arrays.get((mr["__file"].name, mr["__path_id"])) if mesh is not None else None
        if ca is not None and scene.shader_name(mats[0]) == "Custom/CustomParticles" and "SPECTROGRAM_COLOR" in material_keywords(mats[0]):
            spectro = spectro_entry(scene, mats[0], mesh, ca, store)
            if spectro is not None:
                entry = {"name": node.name, "mesh": spectro["parts"][0]["mesh"], "pos": to_rs_v(node.pos), "rot": to_rs_q(node.rot), "scale": to_rs_s(node.scale),
                         "color": [0.02, 0.02, 0.02], "lights": [], "group": group_of(node), "spectro": spectro}
                anim, rel = anim_of(node)
                if anim >= 0:
                    entry.update(rs_trs(rel))
                    entry["anim"] = anim
                renderers.append(entry)
                renderer_nodes.append(node)
            continue
        # Textured meshes (crowd, texture switches, rain, glows), see texmesh_entry().
        tex_mesh = BUILTIN_QUAD if mesh is None and builtin_mesh_id(mf, mf.get("m_Mesh")) == 10210 else mesh
        light_entries = [(lid, inten, prop, scene.light_opts.get((id(node), lid, prop))) for lid, inten, prop in mat_lights.get(id(node), []) if lid >= 0]
        texmesh = texmesh_entry(scene, mr, mats[0], light_entries, tex_switches, tex_mesh) if ca is None else None
        glow = glow_entry(scene, mr, mats[0], light_entries, tex_mesh, store) if ca is None and texmesh is None else None
        if texmesh is not None or glow is not None:
            try:
                if glow is not None:
                    texmesh, mesh_index = glow
                else:
                    mesh_index = store.add_builtin_quad() if tex_mesh is BUILTIN_QUAD else store.add(mesh)
            except Exception as e:
                print("  Mesh {} skipped: {}".format(tex_mesh.get("m_Name"), e))
                mesh_index = None
            if mesh_index is not None:
                entry = {"name": node.name, "mesh": mesh_index, "pos": to_rs_v(node.pos), "rot": to_rs_q(node.rot), "scale": to_rs_s(node.scale),
                         "color": [0.02, 0.02, 0.02], "lights": [], "group": group_of(node), "texmesh": texmesh}
                anim, rel = anim_of(node)
                if anim >= 0:
                    entry.update(rs_trs(rel))
                    entry["anim"] = anim
                renderers.append(entry)
                renderer_nodes.append(node)
            continue
        if mesh is None:
            continue
        if builtin_quad and not is_under(node, lambda n: id(n) in keyword_switch_nodes):
            continue
        if ca is not None and scene.shader_name(mats[0]) == "Custom/CustomParticles" and "SPECTROGRAM_COLOR" not in material_keywords(mats[0]):
            offset, ids = ca
            try:
                parts = store.add_color_array_parts(mesh, offset)
            except Exception as e:
                print("  Mesh {} skipped: {}".format(mesh.get("m_Name"), e))
                parts = {}
            anim, rel = anim_of(node)
            for entry_index, mesh_index in sorted(parts.items()):
                if mesh_index is None or not 0 <= entry_index < len(ids) or ids[entry_index] < 0:
                    continue
                part = {
                    "name": "{} {}".format(node.name, entry_index),
                    "mesh": mesh_index,
                    "pos": to_rs_v(node.pos),
                    "rot": to_rs_q(node.rot),
                    "scale": to_rs_s(node.scale),
                    "color": [0.02, 0.02, 0.02],
                    "lights": [],
                    "group": group_of(node),
                    "emissive": [ids[entry_index], 1.0],
                }
                if anim >= 0:
                    part.update(rs_trs(rel))
                    part["anim"] = anim
                renderers.append(part)
                renderer_nodes.append(node)
            continue

        # SimpleLit with COLOR_ARRAY (e.g. Monstercat2's head lights, disassembled: the array
        # color replaces _EmissionTexColor): one renderer per entry with its light on the
        # emission; otherwise one part (the whole mesh).
        parts_list = [(None, [])]
        if ca is not None and scene.shader_name(mats[0]) == "Custom/SimpleLit":
            offset, ids = ca
            try:
                ca_parts = store.add_color_array_parts(mesh, offset)
            except Exception as e:
                print("  Mesh {} skipped: {}".format(mesh.get("m_Name"), e))
                ca_parts = {}
            parts_list = [(mi, [(ids[ei], 1.0, "_EmissionTexColor")]) for ei, mi in sorted(ca_parts.items())
                          if mi is not None and 0 <= ei < len(ids) and ids[ei] >= 0]
        for part_mesh, part_lights in parts_list:
            node_lights = [(lid, inten, prop) for lid, inten, prop in mat_lights.get(id(node), []) if lid >= 0] + part_lights
            emissive = None
            if scene.shader_name(mats[0]) in EMISSIVE_SHADERS:
                emissive = next(([lid, round(inten, 4)] for lid, inten, prop in node_lights if prop in ("_Color", "_TintColor")), None)
                label = "{} {}".format(node.name, mesh.get("m_Name", "")).lower()
                vertex_count = (mesh.get("m_VertexData") or {}).get("m_VertexCount", 0)
                if emissive is None or (vertex_count <= 8 and any(g in label for g in GLOW_NAMES)):
                    continue  # Soft glow quads are left out.
            elif any(scene.shader_name(m) in SKIP_SHADERS for m in mats):
                continue
            try:
                if part_mesh is not None:
                    mesh_index = part_mesh
                elif builtin_quad:
                    mesh_index = store.add_builtin_quad()
                elif "MESH_PACKING" in material_keywords(mats[0]):
                    packing_id = packing_ids.get((mr["__file"].name, mr["__path_id"]), mat_props(mats[0], "m_Floats").get("_MeshPackingId", 0.0))
                    mesh_index = store.add_packed(mesh, packing_id)
                else:
                    mesh_index = store.add(mesh)
            except Exception as e:
                print("  Mesh {} skipped: {}".format(mesh.get("m_Name"), e))
                continue
            if mesh_index is None:
                continue

            col = mat_props(mats[0], "m_Colors")
            base = col.get("_Color", {"r": 0.5, "g": 0.5, "b": 0.5})
            emis = col.get("_EmissionColor", {"r": 0, "g": 0, "b": 0})
            tint = col.get("_TintColor")
            if tint is not None and scene.shader_name(mats[0]) == "Custom/Mirror":
                base = tint
            color = [max(0.02, min(1.0, base[k] * 0.22 + emis[k] * 0.08)) for k in ("r", "g", "b")]

            me = store.meshes[mesh_index]
            center = vadd(node.pos, qrot(node.rot, vmul(node.scale, me["center"])))
            radius = vlen(vmul(node.scale, me["extent"]))

            weights = {}
            for t in tubes:
                d = seg_dist(center, *t["_seg"])
                r0 = 3.0 + 0.5 * radius
                w = t["intensity"] * min(1.0, t["width"] * 2.5 + 0.2) / (1.0 + (d / r0) ** 2)
                weights[t["light_id"]] = weights.get(t["light_id"], 0.0) + w
            weights = {lid: min(1.5, w) for lid, w in weights.items()}
            emission_prop = {1: "_EmissionTexColor", 2: "_EmissionColor", 3: "_EmissionTexColor"}.get(emission_mode(mats[0]) if scene.shader_name(mats[0]) == "Custom/SimpleLit" else 0)
            for lid, inten, prop in node_lights:
                # The light colors the emission (texture) or lights the mesh like a point light.
                if prop == emission_prop:
                    continue  # Emission of the material (see material_emission).
                if prop in ("_EmissionTexColor", "_EmissionColor"):
                    weights[lid] = weights.get(lid, 0.0) + 4.0 * inten
                elif "PointLight" in prop:
                    weights[lid] = weights.get(lid, 0.0) + 2.0 * inten
            lights = [[lid, round(w, 4)] for lid, w in sorted(weights.items()) if w > 0.02]

            entry = {
                "name": node.name,
                "mesh": mesh_index,
                "pos": to_rs_v(node.pos),
                "rot": to_rs_q(node.rot),
                "scale": to_rs_s(node.scale),
                "color": [round(c, 4) for c in color],
                "lights": lights,
                "group": group_of(node),
            }
            if mr.get("m_LightmapIndex", 0xFFFF) < 0xFFFE:
                st = mr.get("m_LightmapTilingOffset", {})
                entry["lightmap_st"] = [round(st.get(k, d), 6) for k, d in (("x", 1.0), ("y", 1.0), ("z", 0.0), ("w", 0.0))]
            lightning = lightning_entry(scene, node, mats[0], anim_of, group_of) if emissive is not None else None
            if lightning is not None:
                lightning["light"] = emissive
                entry["lightning"] = lightning
                entry["lights"] = []
            elif emissive is not None:
                entry["emissive"] = emissive
                entry["lights"] = []
            else:
                mat = material_entry(scene, mats[0], [(lid, inten, prop, scene.light_opts.get((id(node), lid, prop))) for lid, inten, prop in node_lights],
                                     uv_random=(mr["__file"].name, mr["__path_id"]) in uv_randoms)
                if any((mat.get(k) or {}).get("additive") for k in ("detail", "emission")):
                    entry["uv_random"] = uv_randoms[(mr["__file"].name, mr["__path_id"])]
                if "spectrogram" in mat:
                    # Data index: -1 the array (Spectrogram), >= 0 one value (SpectrogramRow), -2 not
                    # driven by a spectrogram (the values stay 0).
                    if mat["spectrogram"].get("index") != -3:
                        mat["spectrogram"]["index"] = spectro_renderers.get((mr["__file"].name, mr["__path_id"]), -2)
                color_light = next(([lid, round(inten, 4)] for lid, inten, prop in node_lights if prop == "_Color"), None)
                if color_light is not None:
                    mat["color_light"] = color_light
                entry["mat"] = mat
            anim, rel = anim_of(node)
            if anim >= 0:
                entry.update(rs_trs(rel))
                entry["anim"] = anim
            renderers.append(entry)
            renderer_nodes.append(node)

    rings = export_rings(scene, store)

    sdf_points, sdf_index = export_sdf_points(scene)
    spectro_animators, animator_index = export_spectro_animators(scene, renderer_nodes)
    fx_targets = resolve_fx_targets(fx_targets + random_value_targets(scene), renderer_nodes, tube_nodes, sdf_index, animator_index)
    event_switches = resolve_event_switches(event_switches, renderer_nodes, tube_nodes)
    lookup = export_lookup(scene, renderer_nodes, renderers, tubes, anim_nodes, fx_targets)
    light_mixes = export_light_mixes(scene, renderer_nodes, renderers)
    if _glows_unsupported:
        print("  Glows without texture (not supported): {}".format(", ".join(sorted(_glows_unsupported))))
        _glows_unsupported.clear()
    if _mixes_unsupported:
        print("  MaterialLightWithIds properties not supported: {}".format(", ".join(sorted(_mixes_unsupported))))
        _mixes_unsupported.clear()
    if _fx_unsupported:
        print("  Float FX targets not supported: {}".format(", ".join(sorted(_fx_unsupported))))
        _fx_unsupported.clear()
    if _conditions_unknown:
        print("  Conditions with unknown values (left as in the scene): {}".format(", ".join(sorted(_conditions_unknown))))
        _conditions_unknown.clear()

    pack_dir = os.path.join(out_dir, scene_name)
    os.makedirs(pack_dir, exist_ok=True)
    colliders, hit_sprites, reflections, collider_index = export_collisions(scene, pack_dir, tubes, group_of, anim_of)
    # Float FX targets of the ColliderEventEffects: the collider by index (dropped without it).
    resolved = []
    for t in fx_targets:
        if t.get("kind") == "collider":
            index = collider_index.get(t.pop("_collider"))
            if index is None or "reflect" not in colliders[index]:
                continue  # Not exported, or no ColliderEventEffect registered (inactive).
            t["collider"] = index
        resolved.append(t)
    fx_targets = resolved

    for t in tubes:
        del t["_seg"]
        t.pop("_tl", None)
        t.pop("_node", None)
    for m in store.meshes:
        del m["center"]
        del m["extent"]

    version = ""
    vfile = os.path.join(bs_dir, "BeatSaberVersion.txt")
    if os.path.exists(vfile):
        with open(vfile) as f:
            version = f.read().strip()

    mesh_particles = export_mesh_particles(scene, store)
    export_spectro_masks(scene, pack_dir, renderers)
    lightning_tex = export_lightning_texture(scene, pack_dir, renderers, renderer_nodes)
    video = None if menu else env_video.export(scene, store, bs_dir, pack_dir, {
        "material_keywords": material_keywords, "mat_props": mat_props, "to_rs_v": to_rs_v, "to_rs_q": to_rs_q, "to_rs_s": to_rs_s,
    })
    fires, fire_mats = export_fire_effects(scene, store, pack_dir, renderers, renderer_nodes, anim_of, group_of)

    pack = {
        "format": FORMAT,
        "name": scene_name,
        "source": "Beat Saber {}".format(version).strip(),
        "note": "Imported from a local Beat Saber installation for personal use. Do not redistribute.",
        "colors": colors,
        "vertex_count": store.vertex_count,
        "index_count": store.index_count,
        "meshes": store.meshes,
        "renderers": renderers,
        "tubes": tubes,
        "light_switch": light_switch + static_switches,
        "groups": groups,
        "rings": rings,
        "light_groups": light_groups,
        "anim_nodes": anim_nodes,
        "anim_clips": scene.anim_clips,
        "rotation_targets": rotation_targets,
        "translation_targets": translation_targets,
        "spectrogram_targets": spectro_targets,
        "fx_targets": fx_targets,
        "sdf_points": sdf_points,
        "fog": export_fog(scene),
        "sky": export_sky(scene),
        "dir_lights": export_dir_lights(scene),
        "particles": export_particles(scene),
        "tex_particles": export_tex_particles(scene, pack_dir),
        "unlit_spectrograms": export_unlit_spectrograms(scene),
        "vertex_ext": True,
    }

    if colliders:
        pack["colliders"] = colliders
    if video is not None:
        pack["video"] = video
    if mesh_particles:
        pack["mesh_particles"] = mesh_particles
    if lightning_tex is not None:
        pack["lightning_tex"] = lightning_tex
    if fires:
        pack["fires"] = fires
        pack["fire_mats"] = fire_mats

    if env_size is not None:
        pack["size"] = env_size

    baked = export_baked(scene, pack_dir)
    if baked is not None:
        pack["baked"] = baked
    tex_file = scene.textures.write(pack_dir)
    if tex_file is not None:
        pack["textures"] = tex_file
    noise_file = scene.noise3d.write(pack_dir)
    if noise_file is not None:
        pack["noise3d"] = noise_file
    texmesh_file = scene.texmesh_textures.write(pack_dir, any("texmesh" in r for r in renderers))
    if texmesh_file:
        pack["texmesh_tex"] = texmesh_file
    logo_sprites = {} if menu else None
    sprite_nodes = {}
    rect_glows, sprite_lights = export_platform(scene, pack_dir, logo_sprites, anim_of, sprite_nodes)
    # Hit points of the lasers with collisions (sprites placed by the runtime, see
    # export_collisions()): appended to the sprites, the tubes get their index.
    for tube_index, sprite in hit_sprites:
        pack["tubes"][tube_index]["collision"]["hit"]["sprite"] = len(sprite_lights)
        sprite_lights.append(sprite)
    for r in reflections:
        for e in [r] + r["bounces"]:
            hit = e.get("hit")
            if hit is not None:
                hit["sprite"] = len(sprite_lights)
                sprite_lights.append(hit.pop("_sprite"))
    if reflections:
        pack["reflections"] = reflections
    if rect_glows:
        pack["rect_glows"] = rect_glows
    if sprite_lights:
        pack["sprite_lights"] = sprite_lights
    if light_mixes:
        pack["material_light_mixes"] = light_mixes
    if spectro_animators:
        pack["spectro_animators"] = spectro_animators
    if menu:
        flicker = export_logo_flicker(scene, static_tube_ids, logo_sprites)
        if flicker is not None:
            pack["flicker"] = flicker
    if event_switches:
        pack["event_switches"] = event_switches
    if lookup is not None:
        pack["lookup"] = lookup
    if not menu:
        fake_mirror = export_fake_mirror(scene)
        if fake_mirror is not None:
            pack["fake_mirror"] = fake_mirror
        song_audio = export_song_audio(scene, env, bs_dir, pack_dir)
        if song_audio is not None:
            pack["song_audio"] = song_audio
    characters = bts_characters.export(scene, bs_dir, pack_dir, {
        "decode_mesh": decode_mesh, "texture_data": _texture_data, "texture_alpha": _texture_alpha, "write_tex_r8": _write_tex_r8,
        "material_keywords": material_keywords, "srgb_to_linear": _srgb_to_linear, "minmax": _minmax, "curve_keys": _minmax_curve_keys,
        "gradient_keys": _gradient_keys, "rs_trs": rs_trs, "qrot": qrot,
    }, anim_of, renderers, renderer_nodes, tube_nodes, [sprite_nodes.get(i) for i in range(len(sprite_lights))])
    if characters is not None:
        pack["characters"] = characters
    glow_atlas = write_glow_textures(pack_dir)
    if glow_atlas is not None:
        pack["glow_texture"], pack["glow_texture_count"] = glow_atlas
    with open(os.path.join(pack_dir, "env.bin"), "wb") as f:
        f.write(store.vertices)
        f.write(store.indices)
        f.write(store.vertex_ext)
    with open(os.path.join(pack_dir, "env.json"), "w") as f:
        json.dump(pack, f, indent=1)

    print("  {}: {} meshes, {} renderers, {} lights, {} light switches, {} effects, {} ring sets, {} light groups, {} animated nodes ({:.1f}s)".format(
        scene_name, len(store.meshes), len(renderers), len(tubes), len(light_switch), len(groups), len(rings), len(light_groups), len(anim_nodes), time.time() - t0))
    return True



# --- Lasers with collisions (TubeBloomPrePassLightCollisionEffect) -------------

CLASS_BOXCOLLIDER = 65
CLASS_SPHERECOLLIDER = 135
CLASS_MESHCOLLIDER = 64
COLLIDERS_FILE = "colliders.bin"


def qconj(q):
    return (-q[0], -q[1], -q[2], q[3])


def _texture_channel(env, tex, channel):
    """One channel ("r" or "a") of a texture (mip 0, rows as stored by Unity), (width, height,
    bytes) or None."""
    if channel == "a":
        return _texture_alpha(env, tex)
    w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
    data = _texture_data(env, tex)
    if data is None:
        return None
    if fmt == 1:  # Alpha8: no red channel (Unity reads 0)
        return w, h, bytes(w * h)
    if fmt in (63, 9):  # R8, R16 (high byte)
        return (w, h, bytes(data[:w * h])) if fmt == 63 else (w, h, bytes(data[1:w * h * 2:2]))
    if fmt == 3:  # RGB24
        return w, h, bytes(data[0:w * h * 3:3])
    if fmt == 4:  # RGBA32
        return w, h, bytes(data[0:w * h * 4:4])
    if fmt == 5:  # ARGB32
        return w, h, bytes(data[1:w * h * 4:4])
    if fmt in (10, 12, 25, 26):  # DXT1, DXT5, BC7, BC4
        try:
            from PIL import Image
        except ImportError:
            return None
        n = {10: 1, 12: 3, 25: 7, 26: 4}[fmt]
        block = 8 if fmt in (10, 26) else 16
        size = ((w + 3) // 4) * ((h + 3) // 4) * block
        mode = "L" if fmt == 26 else "RGBA"
        img = Image.frombytes(mode, (w, h), bytes(data[:size]), "bcn", n)
        return w, h, img.tobytes() if fmt == 26 else img.tobytes()[0::4]
    return None


def _curve_keys(curve):
    """Keys of an AnimationCurve: [time, value, in slope, out slope] (see animcurve.rs)."""
    return [[round(k["time"], 6), round(k["value"], 6), round(k.get("inSlope", 0.0), 6), round(k.get("outSlope", 0.0), 6)]
            for k in (curve or {}).get("m_Curve", [])]


def _collision_hit(scene, pack_dir, comp, scale):
    """Hit point of a laser (TubeBloomPrePassLightCollisionEffect._hitPointGameObject): a quad
    (Custom/CustomParticles) at the hit point turned to the normal, its alpha set by
    _hitPointDistanceToAlphaCurve through an InstancedMaterialLightWithId. (hit entry, sprite) or
    None."""
    hit_node = scene.node_of_pptr(comp, comp.get("_hitPointGameObject"))
    frame_node = scene.node_of_pptr(comp, comp.get("_hitPointTransform"))
    light = comp["__file"].deref(comp.get("_hitPointLightWithId"))
    if hit_node is None or light is None or light.get("_ID", -1) < 0:
        return None
    mr = next((c for name, c in hit_node.comps if name == CLASS_MESHRENDERER), None)
    mf = next((c for name, c in hit_node.comps if name == CLASS_MESHFILTER), None)
    if mr is None:
        return None
    mats = [mr["__file"].deref(m) for m in mr.get("m_Materials", [])]
    mat = next((m for m in mats if m is not None), None)
    if mat is None:
        return None
    mesh = mf["__file"].deref(mf.get("m_Mesh")) if mf is not None else None
    if mesh is not None and mesh.get("m_Name") not in ("Quad", ""):
        return None  # Only Unity's quad (1 x 1 in the local xy plane) is supported.
    kws = material_keywords(mat)
    tex = _tex_env(mat, "_MainTex")
    if tex is None:
        return None
    channel = "r" if "_ALPHACHANNEL_RED" in kws else "a"
    px = _texture_channel(scene.env, tex, channel)
    if px is None:
        return None
    w, h, data = px
    tex_name = "hit_" + re.sub(r"[^a-z0-9]+", "_", tex.get("m_Name", "tex").lower()) + ".tex"
    path = os.path.join(pack_dir, tex_name)
    if not os.path.exists(path):
        # The sprite path squares the texture (SQUARE_ALPHA), this material doesn't: square root.
        _write_tex_r8(path, w, h, bytes(int(round(math.sqrt(v / 255.0) * 255.0)) for v in data))
    floats = mat_props(mat, "m_Floats")
    rel = chain(frame_node, hit_node) if frame_node is not None else local_of(hit_node)
    setter = light["__file"].deref(light.get("_materialPropertyBlockColorSetter"))
    entry = {
        "light": {
            "id": light["_ID"],
            "min_alpha": round(light.get("_minAlpha", 0.0), 5),
            "multiply_color_by_alpha": int(light.get("_multiplyColorByAlpha", 0)),
            "set_color_only": bool(light.get("_setColorOnly", 0)),
            "saturate": bool(light.get("_saturateIntensity", 0)),
            "hdr": bool(light.get("_hdr", 0)),
        },
        "mul_alpha": bool(setter.get("_multiplyWithAlpha", 0)) if setter else False,
        "hide_zero": bool(setter.get("_disableOnZeroAlpha", 0)) if setter else False,
        "alpha_mul": round(floats.get("_AlphaMultiplier", 1.0), 5),
        "curve": _curve_keys(comp.get("_hitPointDistanceToAlphaCurve")),
        # Quad center in the frame of the hit point (Unity: z along the normal).
        "offset": to_rs_v(vmul(scale, rel[0])),
    }
    sprite = {
        "tex": tex_name,
        "pos": [0.0, 0.0, 0.0],
        "rot": [0.0, 0.0, 0.0, 1.0],
        "size": [round(rel[2][0] * scale[0], 5), round(rel[2][1] * scale[1], 5)],
        "pivot": [0.5, 0.5],
        "color": [1.0, 1.0, 1.0, 1.0],
        "blend": "add" if floats.get("_BlendDstFactor", 10.0) == 1.0 else "premul",
        "hit": True,
    }
    return entry, sprite


def export_collisions(scene, pack_dir, tubes, group_of, anim_of):
    """Lasers shortened by the environment (Beat Saber: TubeBloomPrePassLightCollisionEffect and
    its updater): a ray from the effect transform along its up axis, as long as the tube (times the
    local scale y of _scaleTransform with _useScale), against the colliders of
    _environmentLayerMask (triggers too, no back faces). On a hit the tube is shortened to the hit
    and the hit point quad is placed there.
    - tubes[i]["collision"]: origin and direction of the ray in the frame of the tube (rsaber, from
      the start of the tube), the length of the ray, the layer mask, the hit point.
    - colliders: boxes, spheres and meshes (triangles in colliders.bin) of the layers, with their
      transform (relative to the animated node or in the space of the group).
    Lasers reflected by colliders (TubeBloomPrePassLightReflectionEffect): the ray from the
    effect along its up axis, the main tube and the bounce tubes with their hit points, see
    PackReflection; a collider with a registered ColliderEventEffect (active) gets its start value
    ("reflect"), the float FX targets of the effects get the collider index.
    Returns (colliders, [(tube index, hit sprite)], reflections, collider index by key)."""
    effects = {}
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name != "TubeBloomPrePassLightCollisionEffect" or not comp.get("m_Enabled", 1):
                continue
            tl = comp["__file"].deref(comp.get("_tubeBloomPrePassLight"))
            if tl is not None:
                effects[(tl["__file"].name, tl["__path_id"])] = (node, comp, tl)
    reflection_effects = [(node, comp) for node in scene.nodes if node.active for name, comp in node.comps
                          if name == "TubeBloomPrePassLightReflectionEffect" and comp.get("m_Enabled", 1)]
    if not effects and not reflection_effects:
        return [], [], [], {}

    masks = 0
    hits = []
    for index, t in enumerate(tubes):
        e = effects.get(t.get("_tl"))
        tube_node = t.get("_node")
        if e is None or tube_node is None:
            continue
        node, comp, tl = e
        mask = int(comp.get("_environmentLayerMask", {}).get("m_Bits", 0))
        if mask == 0:
            continue
        masks |= mask
        start = t["_seg"][0]
        inv = qconj(tube_node.rot)
        origin = qrot(inv, vsub(node.pos, start))
        direction = qrot(inv, qrot(node.rot, (0.0, 1.0, 0.0)))
        scale = (1.0, 1.0, 1.0)
        if comp.get("_useScale", 0):
            sn = scene.node_of_pptr(comp, comp.get("_scaleTransform")) or node
            scale = vec3(sn.tr["m_LocalScale"])
        entry = {
            "origin": to_rs_v(origin),
            "dir": to_rs_v(direction),
            "dist": round(tl["_length"] * scale[1], 5),
            "mask": mask,
        }
        if comp.get("_showHitPoint", 0):
            hit = _collision_hit(scene, pack_dir, comp, scale)
            if hit is not None:
                entry["hit"] = hit[0]
                hits.append((index, hit[1]))
        t["collision"] = entry

    # Reflections: the tubes by their TubeBloomPrePassLight.
    tube_of = {t.get("_tl"): index for index, t in enumerate(tubes) if t.get("_tl") is not None}
    reflections = []
    for node, comp in reflection_effects:
        mask = int(comp.get("_environmentLayerMask", {}).get("m_Bits", 0))
        main = comp.get("_mainTubeBloomPrePassLight") or {}
        ml = comp["__file"].deref(main.get("light"))
        mi = tube_of.get((ml["__file"].name, ml["__path_id"])) if ml is not None else None
        if mask == 0 or mi is None or tubes[mi].get("_node") is None:
            continue
        masks |= mask
        tube_node = tubes[mi]["_node"]
        start = tubes[mi]["_seg"][0]
        inv = qconj(tube_node.rot)

        def with_hit(entry, data):
            if not data.get("showHitPoint", 0):
                return
            adapter = {
                "__file": comp["__file"],
                "_hitPointGameObject": data.get("hitPointGameObject"),
                "_hitPointTransform": data.get("hitPointTransform"),
                "_hitPointLightWithId": data.get("hitPointLightWithId"),
                "_hitPointDistanceToAlphaCurve": data.get("hitPointDistanceToAlphaCurve"),
            }
            hit = _collision_hit(scene, pack_dir, adapter, (1.0, 1.0, 1.0))
            if hit is not None:
                entry["hit"] = dict(hit[0], _sprite=hit[1])

        entry = {
            "tube": mi,
            "origin": to_rs_v(qrot(inv, vsub(node.pos, start))),
            "dir": to_rs_v(qrot(inv, qrot(node.rot, (0.0, 1.0, 0.0)))),
            "mask": mask,
            "bounces": [],
        }
        with_hit(entry, main)
        for data in comp.get("_tubeBloomPrePassLightBounces", []):
            bl = comp["__file"].deref(data.get("light"))
            bi = tube_of.get((bl["__file"].name, bl["__path_id"])) if bl is not None else None
            if bi is None:
                break  # The chain stops at a tube that isn't exported.
            bounce = {"tube": bi, "center": round(bl.get("_center", 0.0), 5)}
            with_hit(bounce, data)
            entry["bounces"].append(bounce)
        reflections.append(entry)

    # ColliderEventEffect registered in Start (active objects): the start value per collider.
    event_values = {}
    for node in scene.nodes:
        if not node.active:
            continue
        for name, comp in node.comps:
            if name == "ColliderEventEffect" and comp.get("m_Enabled", 1):
                col = comp["__file"].deref(comp.get("_effectCollider"))
                if col is not None:
                    event_values.setdefault((col["__file"].name, col["__path_id"]), float(comp.get("_value", 0.0)))

    # Colliders of the layers of the effects (Physics.Raycast: also triggers).
    colliders = []
    collider_index = {}
    tris = []
    mesh_tris = {}
    for node in scene.nodes:
        if not node.active:
            continue
        layer = node.go.get("m_Layer", 0)
        if not (masks >> layer) & 1:
            continue
        for name, comp in node.comps:
            if name not in (CLASS_BOXCOLLIDER, CLASS_SPHERECOLLIDER, CLASS_MESHCOLLIDER) or not comp.get("m_Enabled", 1):
                continue
            entry = {"layer": layer}
            if name == CLASS_BOXCOLLIDER:
                size = vec3(comp.get("m_Size", {"x": 1, "y": 1, "z": 1}))
                entry.update({"kind": "box", "center": to_rs_v(vec3(comp.get("m_Center", {"x": 0, "y": 0, "z": 0}))), "half": to_rs_s(vscale(size, 0.5))})
            elif name == CLASS_SPHERECOLLIDER:
                entry.update({"kind": "sphere", "center": to_rs_v(vec3(comp.get("m_Center", {"x": 0, "y": 0, "z": 0}))), "radius": round(comp.get("m_Radius", 0.5), 5)})
            else:
                mesh = comp["__file"].deref(comp.get("m_Mesh"))
                if mesh is None:
                    continue
                key = (mesh["__file"].name, mesh["__path_id"])
                if key not in mesh_tris:
                    m = decode_mesh(mesh, mesh["__file"])
                    pos = m["positions"]
                    first = len(tris)
                    for sub in m["submeshes"]:
                        for i in range(0, len(sub) - 2, 3):
                            a, b_, c = (pos[sub[i]], pos[sub[i + 1]], pos[sub[i + 2]])
                            # rsaber space (x, z, y): the swap keeps Unity's clockwise front faces.
                            tris.append((a[0], a[2], a[1], b_[0], b_[2], b_[1], c[0], c[2], c[1]))
                    mesh_tris[key] = (first, len(tris) - first)
                first, count = mesh_tris[key]
                if count == 0:
                    continue
                entry.update({"kind": "mesh", "tri_start": first, "tri_count": count})
            anim, rel = anim_of(node)
            if anim >= 0:
                entry.update(rs_trs(rel))
                entry["anim"] = anim
            else:
                entry.update(rs_trs((node.pos, node.rot, node.scale)))
            entry["group"] = group_of(node)
            key = (comp["__file"].name, comp["__path_id"])
            if key in event_values:
                entry["reflect"] = round(event_values[key], 5)
            collider_index[key] = len(colliders)
            colliders.append(entry)

    if tris:
        with open(os.path.join(pack_dir, COLLIDERS_FILE), "wb") as f:
            f.write(b"RCL1" + struct.pack("<I", len(tris)))
            for tri in tris:
                f.write(struct.pack("<9f", *tri))
    elif os.path.exists(os.path.join(pack_dir, COLLIDERS_FILE)):
        os.remove(os.path.join(pack_dir, COLLIDERS_FILE))
    return colliders, hits, reflections, collider_index


# --- Player platform: rectangle glow and sprites with a light -----------------

def _cone_sparks(scene, node):
    """Particle system of the sparks of the flickering E (EFlickering/SparksUp, SparksDown):
    emitted by FlickeringNeonSign only (ParticleSystem.Emit), cone shape, material Sparkle."""
    ps = next((c for x, c in node.comps if x == 198), None)
    psr = next((c for x, c in node.comps if x == 199), None)
    if ps is None or psr is None or not psr.get("m_Enabled", 1):
        return None
    init, shape = ps.get("InitialModule", {}), ps.get("ShapeModule", {})
    if not shape.get("enabled") or shape.get("type") != 4:  # Cone (emitted from the base)
        return None
    life, speed, size = _minmax(init.get("startLifetime")), _minmax(init.get("startSpeed")), _minmax(init.get("startSize"))
    start = init.get("startColor", {})
    if None in (life, speed, size) or start.get("minMaxState", 0) != 0:
        return None
    color = start.get("maxColor", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
    alpha_keys = []
    col_module = ps.get("ColorModule", {})
    if col_module.get("enabled"):
        grad = col_module.get("gradient", {})
        if grad.get("minMaxState") == 1:
            alpha_keys, _ = _gradient_keys(grad.get("maxGradient", {}))
    srot = qmul(node.rot, _euler_q(shape.get("m_Rotation", {})))
    return {
        "pos": to_rs_v(node.pos),
        "dir": to_rs_v(qrot(srot, (0.0, 0.0, 1.0))),  # Cone axis (Unity: local +z)
        "angle": round(shape.get("angle", 25.0), 5),
        "radius": round(shape.get("radius", {}).get("value", 1.0), 5),
        "life": [round(life[0], 5), round(life[1], 5)],
        "speed": [round(speed[0], 5), round(speed[1], 5)],
        "size": round(size[1], 5),
        "gravity": round(init.get("gravityModifier", {}).get("scalar", 0.0) * 9.81, 5),
        "color": [round(color[k], 5) for k in "rgba"],  # sRGB, used as it is (particle renderer)
        "alpha_keys": [[round(t, 5), round(a, 5)] for t, a in alpha_keys],
        "velocity_scale": round(psr.get("m_VelocityScale", 0.0), 5),
        "length_scale": round(psr.get("m_LengthScale", 1.0), 5),
    }


def export_logo_flicker(scene, static_tube_ids, logo_sprites):
    """The flickering E of the menu logo (FlickeringNeonSign): its tube light (static light id), its
    sprite (index in sprite_lights), the delays and the spark particle systems (2..7 particles each
    when the E turns on, Random.Range(2, 8))."""
    for node in scene.nodes:
        for name, comp in node.comps:
            if name != "FlickeringNeonSign":
                continue
            sprite_node = scene.node_of_pptr(comp, comp.get("_flickeringSprite"))
            light_node = scene.node_of_pptr(comp, comp.get("_light"))
            if sprite_node is None or light_node is None or id(sprite_node) not in logo_sprites or id(light_node) not in static_tube_ids:
                return None
            sparks = []
            for pptr in comp.get("_particleSystems", []):
                pn = scene.node_of_pptr(comp, pptr)
                spec = _cone_sparks(scene, pn) if pn is not None else None
                if spec is not None:
                    sparks.append(spec)
            return {
                "light_id": static_tube_ids[id(light_node)],
                "sprite": logo_sprites[id(sprite_node)],
                "on_delay": [round(comp.get("_minOnDelay", 0.05), 5), round(comp.get("_maxOnDelay", 0.4), 5)],
                "off_delay": [round(comp.get("_minOffDelay", 0.05), 5), round(comp.get("_maxOffDelay", 0.4), 5)],
                "emit": [2, 7],
                "sparks": sparks,
            }
    return None


def _in_logo(node):
    """Sprites of the menu without a light: the logo and the feet icon at the place of the player
    (PlayersPlace/MenuFeet; its version texts aren't imported)."""
    while node is not None:
        if node.name in ("Logo", "MenuFeet"):
            return True
        node = node.parent
    return False


def _sprite_blend(scene, sr):
    """Blending of a sprite (Custom/CustomParticles): "add" (blend One One, e.g. AfterGeometrySprite
    of the logo) with the white boost (_WHITEBOOSTTYPE_ALWAYS: _BaseColorBoost, threshold) or
    "premul" (One OneMinusSrcAlpha, e.g. NoGlowNoFogSprite)."""
    mats = sr.get("m_Materials") or []
    mat = sr["__file"].deref(mats[0]) if mats else None
    if mat is None:
        return "premul", None
    floats = mat_props(mat, "m_Floats")
    blend = "add" if floats.get("_BlendDstFactor", 10.0) == 1.0 else "premul"
    boost = None
    # _WHITEBOOSTTYPE_MAINEFFECT (BakedGlowSprite of the MenuFeet): also without post-processing.
    if material_keywords(mat) & {"_WHITEBOOSTTYPE_ALWAYS", "_WHITEBOOSTTYPE_MAINEFFECT"}:
        boost = [round(floats.get("_BaseColorBoost", 1.0), 5), round(floats.get("_BaseColorBoostThreshold", 0.1), 5)]
    return blend, boost


def export_platform(scene, pack_dir, logo_sprites=None, anim_of=None, sprite_nodes=None):
    """Glowing rectangle around the platform and sprites lit by a light (PlayersPlace of most
    environments):
    - rect_glows: RectangleFakeGlow (Custom/ParametricBoxFakeGlow, texture ObstacleFakeGlow like the
      walls) with RectangleFakeGlowLightWithId: half size, half edge size (_SizeParams), the base
      color and the light (id, min alpha, alpha multiplier).
    - sprite_lights: SpriteRenderer (Custom/CustomParticles) with SpriteLightWithId, e.g. the feet
      icon: the sprite (alpha texture in the pack, size and pivot), the color of the renderer and the
      light (SpriteLightWithId fields). Only sprites of the whole texture are supported."""
    rect_glows = []
    sprite_lights = []
    textures = {}

    for node in scene.nodes:
        if not node.active:
            continue
        comps = dict(node.comps)

        glow = comps.get("RectangleFakeGlow")
        if glow is not None:
            light = comps.get("RectangleFakeGlowLightWithId")
            size = glow.get("_size", {"x": 1.0, "y": 1.0})
            col = glow.get("_color", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
            entry = {
                "pos": to_rs_v(node.pos),
                "rot": to_rs_q(node.rot),
                # Unity: the rectangle in the local xy plane, rsaber: xz.
                "half_size": [round(size["x"] * 0.5, 5), round(size["y"] * 0.5, 5)],
                "half_edge": round(glow.get("_edgeSize", 0.1) * 0.5, 5),
                "color": [round(col[k], 5) for k in ("r", "g", "b", "a")],
            }
            if light is not None and light.get("_ID", -1) >= 0:
                entry["light"] = [light["_ID"], round(light.get("_minAlpha", 0.0), 5), round(light.get("_alphaMul", 1.0), 5)]
            rect_glows.append(entry)

        light = comps.get("SpriteLightWithId")
        if light is not None and light.get("_ID", -1) < 0:
            light = None
        # Without a light: the sprites of the menu logo (static colors, see export_logo_flicker).
        plain = light is None and logo_sprites is not None and CLASS_SPRITERENDERER in comps and _in_logo(node)
        if light is not None or plain:
            sr = None
            for c in node.go["m_Component"]:
                comp = node.go["__file"].deref(c["component"])
                if comp is not None and comp["__class_id"] == 212:
                    sr = comp
            entry = _sprite_entry(scene, node, sr, pack_dir, textures)
            if entry is None:
                continue
            if plain:
                logo_sprites[id(node)] = len(sprite_lights)
                sprite_lights.append(entry)
                continue
            entry["light"] = _sprite_light_params(light)
            _sprite_anim(entry, node, anim_of)
            if sprite_nodes is not None:
                sprite_nodes[len(sprite_lights)] = node
            sprite_lights.append(entry)

        # StaticOverridableSpriteColor (RockMixtape's feet): the saber color of the scheme.
        soc = comps.get("StaticOverridableSpriteColor")
        if soc is not None and light is None and not plain:
            sr = soc["__file"].deref(soc.get("_spriteRenderer"))
            sn = scene.node_of_pptr(soc, soc.get("_spriteRenderer")) if sr is not None else None
            if sr is not None and sn is not None:
                entry = _sprite_entry(scene, sn, sr, pack_dir, textures)
                if entry is not None:
                    entry["scheme_color"] = {
                        "color_type": int(soc.get("_colorType", 0)),
                        "intensity": round(soc.get("_intensity", 1.0), 5),
                        "min_alpha": round(soc.get("_minAlpha", 0.0), 5),
                    }
                    _sprite_anim(entry, sn, anim_of)
                    sprite_lights.append(entry)

        # SpriteArrayLightWithId (Halloween2026, TheWeeknd): the same light for several sprite
        # renderers. ColorWasSet: with _setColorOnly all sprites get the alpha of the first one.
        array_light = comps.get("SpriteArrayLightWithId")
        if array_light is not None and array_light.get("_ID", -1) >= 0:
            for ptr in array_light.get("_spriteRenderers", []):
                sr = array_light["__file"].deref(ptr)
                sn = scene.node_of_pptr(array_light, ptr)
                if sr is None or sn is None or not sn.active:
                    continue
                entry = _sprite_entry(scene, sn, sr, pack_dir, textures)
                if entry is not None:
                    entry["light"] = _sprite_light_params(array_light)
                    first = array_light["__file"].deref(array_light["_spriteRenderers"][0])
                    if entry["light"]["set_color_only"] and first is not None:
                        entry["color"][3] = round(first["m_Color"]["a"], 4)
                    _sprite_anim(entry, sn, anim_of)
                    sprite_lights.append(entry)

    return rect_glows, sprite_lights


def _sprite_anim(entry, node, anim_of):
    """A sprite under an animated node (e.g. the buildings of TheWeeknd moved by light group
    translations): its transform relative to that node."""
    if anim_of is None:
        return
    anim, rel = anim_of(node)
    if anim >= 0:
        trs = rs_trs(rel)
        entry["pos"], entry["rot"], entry["anim"] = trs["pos"], trs["rot"], anim


def _sprite_light_params(light):
    """Fields of SpriteLightWithId / SpriteArrayLightWithId (ColorWasSet)."""
    return {
        "id": light["_ID"],
        "intensity": round(light.get("_intensity", 1.0), 5),
        "min_alpha": round(light.get("_minAlpha", 0.0), 5),
        "multiply_color_by_alpha": int(light.get("_multiplyColorByAlpha", 0)),
        "set_color_only": bool(light.get("_setColorOnly", 0)),
        "set_alpha_only": bool(light.get("_setAlphaOnly", 0)),
        "hide_if_alpha_out_of_range": bool(light.get("_hideIfAlphaOutOfRange", 0)),
        "hide_alpha_range": [round(light.get("_hideAlphaRangeMin", 0.0), 5), round(light.get("_hideAlphaRangeMax", 1.0), 5)],
    }


def _sprite_entry(scene, node, sr, pack_dir, textures):
    """Sprite of a SpriteRenderer (alpha texture written into the pack, size, pivot, color, blend)
    or None (disabled, or not the whole texture)."""
    sprite = sr["__file"].deref(sr.get("m_Sprite")) if sr is not None else None
    if sprite is None or not sr.get("m_Enabled", 1):
        return None
    rd = sprite["m_RD"]
    tex = sprite["__file"].deref(rd.get("texture"))
    rect = sprite["m_Rect"]
    if tex is None or (rect["width"], rect["height"]) != (tex["m_Width"], tex["m_Height"]):
        return None
    name = "sprite_" + re.sub(r"[^a-z0-9]+", "_", sprite.get("m_Name", "sprite").lower())
    if name not in textures:
        alpha = _texture_alpha(scene.env, tex)
        if alpha is None:
            return None
        w, h, px = alpha
        _write_tex_r8(os.path.join(pack_dir, name + ".tex"), w, h, px)
        textures[name] = True
    ppu = sprite.get("m_PixelsToUnits", 100.0)
    pivot = sprite.get("m_Pivot", {"x": 0.5, "y": 0.5})
    col = sr.get("m_Color", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
    entry = {
        "tex": name + ".tex",
        "pos": to_rs_v(node.pos),
        "rot": to_rs_q(node.rot),
        # Size of the sprite in the local xy plane (Unity) times the scale of the node.
        "size": [round(rect["width"] / ppu * node.scale[0], 5), round(rect["height"] / ppu * node.scale[1], 5)],
        "pivot": [round(pivot["x"], 5), round(pivot["y"], 5)],
        "color": [round(col[k], 5) for k in ("r", "g", "b", "a")],
    }
    blend, boost = _sprite_blend(scene, sr)
    if blend != "premul":
        entry["blend"] = blend
    if boost is not None:
        entry["boost"] = boost
    return entry

# --- Sounds -------------------------------------------------------------------

SOUND_NAMES = re.compile(r"^(HitShortLeft|HitShortRight|HitLongLeft|HitLongRight|BadCut)\d+$")


def fsb5_pcm16(data):
    """Raw PCM16 data of the first sample of an FSB5 container."""
    if data[:4] != b"FSB5":
        raise ValueError("Not an FSB5 container")
    version, _num_samples, sample_headers_size, name_table_size, data_size, mode = struct.unpack_from("<6I", data, 4)
    if mode != 2:
        raise ValueError("Not PCM16 (mode {})".format(mode))
    header_size = 0x3C if version == 1 else 0x40
    raw = struct.unpack_from("<Q", data, header_size)[0]
    data_offset = ((raw >> 6) & 0x0FFFFFFF) * 16
    data_start = header_size + sample_headers_size + name_table_size
    return data[data_start + data_offset:data_start + data_size]


def export_sounds(shared_bundles, out_dir):
    """Hit sounds (PCM) as WAV files: out_dir/sounds/<name>.wav"""
    env = Environment()
    for path in shared_bundles:
        env.load_bundle(path)

    sound_dir = os.path.join(out_dir, "sounds")
    count = 0

    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != 83:  # AudioClip
                continue
            try:
                clip = sf.read(path_id)
            except Exception:
                continue

            name = clip.get("m_Name", "")
            if not SOUND_NAMES.match(name) or clip.get("m_CompressionFormat") != 0:
                continue

            res = clip.get("m_Resource", {})
            data = env.get_resource(res.get("m_Source", ""))
            if data is None:
                continue

            try:
                pcm = fsb5_pcm16(data[res["m_Offset"]:res["m_Offset"] + res["m_Size"]])
            except Exception as e:
                print("  Sound {} skipped: {}".format(name, e))
                continue

            os.makedirs(sound_dir, exist_ok=True)
            with wave.open(os.path.join(sound_dir, name + ".wav"), "wb") as w:
                w.setnchannels(max(1, clip.get("m_Channels", 1)))
                w.setsampwidth(2)
                w.setframerate(clip.get("m_Frequency", 44100))
                w.writeframes(pcm)
            count += 1

    print("  Hit sounds: {} exported".format(count))


# --- Models (notes, bombs, sabers) -------------------------------------------

def _node_of(env, go_name):
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_GAMEOBJECT:
                continue
            try:
                go = sf.read(path_id)
            except Exception:
                continue
            if go.get("m_Name") == go_name:
                return go
    return None


def _node_with_script(env, go_name, class_name):
    """Game object with the name and a MonoBehaviour of the class (e.g. the prefab of the game)."""
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_GAMEOBJECT:
                continue
            try:
                go = sf.read(path_id)
            except Exception:
                continue
            if go.get("m_Name") != go_name:
                continue
            for c in go["m_Component"]:
                comp = sf.deref(c["component"])
                if comp is not None and comp["__class_id"] == CLASS_MONOBEHAVIOUR:
                    script = comp["__file"].deref(comp.get("m_Script"))
                    if script is not None and script.get("m_ClassName") == class_name:
                        return go
    return None


def _bomb_debris_mesh(env):
    """Mesh of the debris of the bomb explosion: BombExplosionEffect->_debrisPS, the mesh of its
    ParticleSystemRenderer."""
    go = _node_with_script(env, "BombExplosionEffect", "BombExplosionEffect")
    if go is None:
        return None
    for c in go["m_Component"]:
        comp = go["__file"].deref(c["component"])
        if comp is None or comp["__class_id"] != CLASS_MONOBEHAVIOUR or "_debrisPS" not in comp:
            continue
        ps = comp["__file"].deref(comp["_debrisPS"])
        ps_go = ps["__file"].deref(ps["m_GameObject"]) if ps is not None else None
        if ps_go is None:
            continue
        for pc in ps_go["m_Component"]:
            renderer = ps_go["__file"].deref(pc["component"])
            if renderer is not None and renderer["__class_id"] == CLASS_PARTICLESYSTEMRENDERER and renderer.get("m_Mesh"):
                return renderer["__file"].deref(renderer["m_Mesh"])
    return None


def _transform_of(go):
    for c in go["m_Component"]:
        comp = go["__file"].deref(c["component"])
        if comp is not None and comp["__class_id"] in (CLASS_TRANSFORM, CLASS_RECTTRANSFORM):
            return comp
    return None


def _mesh_of(go):
    for c in go["m_Component"]:
        comp = go["__file"].deref(c["component"])
        if comp is not None and comp["__class_id"] == CLASS_MESHFILTER:
            return comp["__file"].deref(comp.get("m_Mesh"))
    return None


def _child(go, name):
    tr = _transform_of(go)
    for ch in tr["m_Children"]:
        ctr = tr["__file"].deref(ch)
        if ctr is None:
            continue
        cgo = ctr["__file"].deref(ctr["m_GameObject"])
        if cgo is not None and cgo["m_Name"] == name:
            return cgo
    return None


def _mesh_tris(go, extra_transforms):
    """Vertices (Unity space, transformed by the local transform of go and extra_transforms) and triangles."""
    mesh = _mesh_of(go)
    if mesh is None:
        return None
    m = decode_mesh(mesh, mesh["__file"])
    transforms = [_transform_of(go)] + extra_transforms
    pos = []
    nrm = []
    for i, p in enumerate(m["positions"]):
        v = p[:3]
        n = m["normals"][i][:3] if m["normals"] else (0.0, 1.0, 0.0)
        for tr in transforms:
            rot = quat(tr["m_LocalRotation"])
            v = vadd(qrot(rot, vmul(vec3(tr["m_LocalScale"]), v)), vec3(tr["m_LocalPosition"]))
            n = qrot(rot, n)
        pos.append(v)
        nrm.append(n)
    tris = []
    for sub in m["submeshes"]:
        tris += [tuple(sub[i:i + 3]) for i in range(0, len(sub) - 2, 3)]
    return pos, nrm, tris


def _rgb565(c):
    r, g, b = (c >> 11) & 31, (c >> 5) & 63, c & 31
    return ((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2))


def _decode_dxt1(data, w, h):
    """DXT1 (BC1) blocks -> RGBA8, rows in the order of the blocks."""
    out = bytearray(w * h * 4)
    p = 0
    for by in range(max(1, (h + 3) // 4)):
        for bx in range(max(1, (w + 3) // 4)):
            c0, c1, bits = struct.unpack_from("<HHI", data, p)
            p += 8
            a, b = _rgb565(c0), _rgb565(c1)
            if c0 > c1:
                pal = (bytes(a + (255,)), bytes(b + (255,)),
                       bytes(tuple((2 * a[i] + b[i]) // 3 for i in range(3)) + (255,)),
                       bytes(tuple((a[i] + 2 * b[i]) // 3 for i in range(3)) + (255,)))
            else:
                pal = (bytes(a + (255,)), bytes(b + (255,)), bytes(tuple((a[i] + b[i]) // 2 for i in range(3)) + (255,)), bytes(4))
            for py in range(4):
                y = by * 4 + py
                if y >= h:
                    break
                for px in range(4):
                    x = bx * 4 + px
                    if x >= w:
                        break
                    o = (y * w + x) * 4
                    out[o:o + 4] = pal[(bits >> (2 * (py * 4 + px))) & 3]
    return bytes(out)


def _texture_data(env, tex):
    sd = tex.get("m_StreamData") or {}
    if sd.get("size"):
        res = env.get_resource(sd.get("path", ""))
        if res is None:
            return None
        return bytes(res[sd["offset"]:sd["offset"] + sd["size"]])
    data = tex.get("image data")
    return bytes(data) if data else None


def _texture_alpha(env, tex):
    """Alpha channel of a texture (mip 0, rows as stored by Unity), (width, height, bytes) or None."""
    w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
    data = _texture_data(env, tex)
    if data is None:
        return None
    if fmt == 29:  # Crunched DXT5
        try:
            fmt, data = 12, crunch.decode_dxt5(data)[2]
        except ValueError:
            return None
    if fmt == 1:  # Alpha8
        return w, h, bytes(data[:w * h])
    if fmt == 4:  # RGBA32
        return w, h, bytes(data[3:w * h * 4:4])
    if fmt == 5:  # ARGB32
        return w, h, bytes(data[0:w * h * 4:4])
    if fmt in (12, 25):  # DXT5, BC7
        try:
            from PIL import Image
        except ImportError:
            return None
        size = ((w + 3) // 4) * ((h + 3) // 4) * 16
        img = Image.frombytes("RGBA", (w, h), bytes(data[:size]), "bcn", 3 if fmt == 12 else 7)
        return w, h, img.tobytes()[3::4]
    return None


def _mips_r8(w, h, px):
    """Mip levels of an 8-bit image (2x2 box filter)."""
    mips = [bytes(px)]
    while w > 1 or h > 1:
        nw, nh = max(1, w // 2), max(1, h // 2)
        src, dst = mips[-1], bytearray(nw * nh)
        for y in range(nh):
            y0, y1 = min(2 * y, h - 1) * w, min(2 * y + 1, h - 1) * w
            for x in range(nw):
                x0, x1 = min(2 * x, w - 1), min(2 * x + 1, w - 1)
                dst[y * nw + x] = (src[y0 + x0] + src[y0 + x1] + src[y1 + x0] + src[y1 + x1] + 2) // 4
        mips.append(bytes(dst))
        w, h = nw, nh
    return mips


def export_note_glows(env, note_cube, store, model_dir):
    """Glows on the front of the notes (Beat Saber: NoteArrowGlow, NoteCircleGlow with the
    shader Custom/CustomParticles): quads (UV in the normal) and the alpha of their textures
    (note_arrow_glow.tex, note_circle_glow.tex: "RTX1", width, height, mip count, R8 data)."""
    done = []
    for go_name, mesh_name in (("NoteArrowGlow", "note_arrow_glow"), ("NoteCircleGlow", "note_circle_glow")):
        go = _child(note_cube, go_name)
        tr = _transform_of(go) if go is not None else None
        if tr is None:
            continue

        tex = None
        for c in go["m_Component"]:
            mr = go["__file"].deref(c["component"])
            if mr is None or mr["__class_id"] != CLASS_MESHRENDERER:
                continue
            for m in mr.get("m_Materials", []):
                mat = mr["__file"].deref(m)
                if mat is None:
                    continue
                for entry in mat["m_SavedProperties"]["m_TexEnvs"]:
                    if entry["first"] == "_MainTex":
                        tex = mat["__file"].deref(entry["second"]["m_Texture"])
        alpha = _texture_alpha(env, tex) if tex is not None else None
        if alpha is None:
            continue

        w, h, px = alpha
        mips = _mips_r8(w, h, px)
        with open(os.path.join(model_dir, mesh_name + ".tex"), "wb") as f:
            f.write(b"RTX1" + struct.pack("<III", w, h, len(mips)))
            for mip in mips:
                f.write(mip)

        # Unity's quad (-0.5..0.5, facing -z) in the space of the note (unit size, see to_note).
        lp, lr, ls = tr["m_LocalPosition"], tr["m_LocalRotation"], tr["m_LocalScale"]
        pos, uvs = [], []
        for qx, qy in ((-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)):
            v = qrot((lr["x"], lr["y"], lr["z"], lr["w"]), (qx * ls["x"], qy * ls["y"], 0.0))
            v = (v[0] + lp["x"], v[1] + lp["y"], v[2] + lp["z"])
            pos.append((v[0] * 2.0, v[2] * 2.0, v[1] * 2.0))
            uvs.append((qx + 0.5, qy + 0.5, 0.0))
        store.add(mesh_name, pos, uvs, [(0, 1, 2), (2, 1, 3)], normalize=False)
        done.append(go_name)
    return done


def export_note_reflection(env, note_cube, model_dir):
    """Reflection cube map of the note material (Custom/NoteHD): notes_reflection.bin =
    "RCUB", size, mip count, then RGBA8 (sRGB) face by face (+x, -x, +y, -y, +z, -z in Unity
    axes), each face with all mip levels."""
    tex = None
    for c in note_cube["m_Component"]:
        mr = note_cube["__file"].deref(c["component"])
        if mr is None or mr["__class_id"] != CLASS_MESHRENDERER:
            continue
        for m in mr.get("m_Materials", []):
            mat = mr["__file"].deref(m)
            if mat is None:
                continue
            for entry in mat["m_SavedProperties"]["m_TexEnvs"]:
                t = mat["__file"].deref(entry["second"]["m_Texture"])
                if t is not None and t["__class_id"] == CLASS_CUBEMAP:
                    tex = t
                    break
    if tex is None:
        print("  Note reflection: not found")
        return False

    size, mips, fmt = tex["m_Width"], max(1, tex.get("m_MipCount", 1)), tex["m_TextureFormat"]
    data = _texture_data(env, tex)
    if fmt not in (3, 4, 10) or data is None or tex["m_Height"] != size:
        print("  Note reflection: unsupported texture (format {})".format(fmt))
        return False

    def mip_len(m):
        ms = max(1, size >> m)
        if fmt == 10:
            return ((ms + 3) // 4) ** 2 * 8
        return ms * ms * (3 if fmt == 3 else 4)

    face_len = sum(mip_len(m) for m in range(mips))
    if len(data) < 6 * face_len:
        print("  Note reflection: incomplete texture data")
        return False

    out = bytearray(b"RCUB" + struct.pack("<II", size, mips))
    for face in range(6):
        off = face * face_len
        for m in range(mips):
            ms = max(1, size >> m)
            raw = data[off:off + mip_len(m)]
            off += mip_len(m)
            if fmt == 10:
                out += _decode_dxt1(raw, ms, ms)
            elif fmt == 4:
                out += raw
            else:
                out += b"".join(raw[i:i + 3] + b"\xff" for i in range(0, len(raw), 3))

    with open(os.path.join(model_dir, "notes_reflection.bin"), "wb") as f:
        f.write(out)
    return True


def _main_tex(mat):
    """Texture _MainTex of a material or None."""
    if mat is None:
        return None
    for entry in mat["m_SavedProperties"]["m_TexEnvs"]:
        if entry["first"] == "_MainTex":
            return mat["__file"].deref(entry["second"]["m_Texture"])
    return None


def _renderer_material(go):
    """First material of the mesh renderer of go or None."""
    for c in go["m_Component"]:
        mr = go["__file"].deref(c["component"])
        if mr is not None and mr["__class_id"] == CLASS_MESHRENDERER:
            for m in mr.get("m_Materials", []):
                mat = mr["__file"].deref(m)
                if mat is not None:
                    return mat
    return None


def _script_of(go, class_name):
    """MonoBehaviour of the class on go or None."""
    for c in go["m_Component"]:
        comp = go["__file"].deref(c["component"])
        if comp is not None and comp["__class_id"] == CLASS_MONOBEHAVIOUR:
            script = comp["__file"].deref(comp.get("m_Script"))
            if script is not None and script.get("m_ClassName") == class_name:
                return comp
    return None


def _write_tex_r8(path, w, h, px):
    """8-bit texture: "RTX1", width, height, mip count, R8 data of all mip levels."""
    mips = _mips_r8(w, h, px)
    with open(path, "wb") as f:
        f.write(b"RTX1" + struct.pack("<III", w, h, len(mips)))
        for mip in mips:
            f.write(mip)


def export_fake_glows(env, saber, model_dir):
    """Textures of the fake glows (Beat Saber without bloom post-processing, i.e.
    MainEffectContainer.PostProcessEnabled = false): saber_glow.tex (FakeGlow0 of the saber,
    Custom/Parametric3SliceSprite) and obstacle_glow.tex (ObstacleMaterialSetter._fakeGlowLWMaterial,
    Custom/ParametricBoxFakeGlow), the alpha of the textures like the note glows."""
    texs = []

    fake_glow = _child(saber, "FakeGlow0") if saber is not None else None
    texs.append(("saber_glow", "saber glow", _main_tex(_renderer_material(fake_glow)) if fake_glow is not None else None))

    obstacle = _node_with_script(env, "Obstacle", "ObstacleController") or _node_of(env, "Obstacle")
    setter = _script_of(obstacle, "ObstacleMaterialSetter") if obstacle is not None else None
    mat = setter["__file"].deref(setter.get("_fakeGlowLWMaterial")) if setter is not None else None
    texs.append(("obstacle_glow", "obstacle glow", _main_tex(mat)))

    done = []
    for name, label, tex in texs:
        alpha = _texture_alpha(env, tex) if tex is not None else None
        if alpha is None:
            print("  Models: {} texture not found".format(label))
            continue
        w, h, px = alpha
        _write_tex_r8(os.path.join(model_dir, name + ".tex"), w, h, px)
        done.append(label)
    return done


def export_chain_arc_models(env, store, model_dir):
    """Chain links and arcs (Beat Saber: BurstSliderNote, the slider prefabs):
    - note_slice_l, note_slice_r: halves of the link (CubeNoteSliceHD) in the space of the notes.
    - link_circle: quad of the dot on the link (NoteCircleGlow, the texture of the note dot).
    - arc_noise.tex: the noise of the arcs (SliderCrossedStrips: _MainTex MistNoise, DXT1). The
      material has _ALPHACHANNEL_RED: the red channel is the alpha of the strips."""
    done = []

    for go_name in ("ShortSlider", "LongSlider", "MediumSlider"):
        slider = _node_of(env, go_name)
        renderer = _child(slider, "Slider_MeshRenderer") if slider is not None else None
        tex = _main_tex(_renderer_material(renderer)) if renderer is not None else None
        if tex is None:
            continue
        w, h, fmt = tex["m_Width"], tex["m_Height"], tex["m_TextureFormat"]
        data = _texture_data(env, tex)
        if data is None or fmt not in (3, 4, 10):
            print("  Models: arc noise texture unsupported (format {})".format(fmt))
            break
        if fmt == 10:
            rgba = _decode_dxt1(data[:((w + 3) // 4) * ((h + 3) // 4) * 8], w, h)
            red = bytes(rgba[0::4])
        else:
            step = 3 if fmt == 3 else 4
            red = bytes(data[0:w * h * step:step])
        _write_tex_r8(os.path.join(model_dir, "arc_noise.tex"), w, h, red)
        done.append("arc noise")
        break

    link = _node_of(env, "BurstSliderNote")
    cube = _child(link, "NoteCube") if link is not None else None
    mesh = _mesh_of(cube) if cube is not None else None
    if mesh is not None:
        m = decode_mesh(mesh, mesh["__file"])
        pos = [(p[0] * 2.0, p[2] * 2.0, p[1] * 2.0) for p in m["positions"]]
        nrm = [(n[0], n[2], n[1]) for n in (m["normals"] or [(0.0, 1.0, 0.0)] * len(pos))]
        tris = []
        for sub in m["submeshes"]:
            tris += [tuple(sub[i:i + 3]) for i in range(0, len(sub) - 2, 3)]
        store.add("note_slice_l", pos, nrm, [t for t in tris if sum(pos[i][0] for i in t) < 0])
        store.add("note_slice_r", pos, nrm, [t for t in tris if sum(pos[i][0] for i in t) >= 0])
        done.append("link")

        # Unity's quad (-0.5..0.5, facing -z) like the glows of the notes (UV in the normal).
        circle = _child(cube, "Circle")
        tr = _transform_of(circle) if circle is not None else None
        if tr is not None:
            lp, lr, ls = tr["m_LocalPosition"], tr["m_LocalRotation"], tr["m_LocalScale"]
            qpos, uvs = [], []
            for qx, qy in ((-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)):
                v = qrot((lr["x"], lr["y"], lr["z"], lr["w"]), (qx * ls["x"], qy * ls["y"], 0.0))
                v = (v[0] + lp["x"], v[1] + lp["y"], v[2] + lp["z"])
                qpos.append((v[0] * 2.0, v[2] * 2.0, v[1] * 2.0))
                uvs.append((qx + 0.5, qy + 0.5, 0.0))
            store.add("link_circle", qpos, uvs, [(0, 1, 2), (2, 1, 3)], normalize=False)

    return done


class ModelStore:
    def __init__(self):
        self.vertices = bytearray()
        self.indices = bytearray()
        self.vertex_count = 0
        self.index_count = 0
        self.meshes = {}

    def add(self, name, pos, nrm, tris, normalize=True):
        if not tris or len(pos) > 65535:
            return
        used = sorted({i for t in tris for i in t})
        remap = {old: new for new, old in enumerate(used)}
        for old in used:
            p = pos[old]
            n = nrm[old]
            ln = (math.sqrt(n[0] ** 2 + n[1] ** 2 + n[2] ** 2) or 1.0) if normalize else 1.0
            self.vertices += struct.pack("<6f", p[0], p[1], p[2], n[0] / ln, n[1] / ln, n[2] / ln)
        idx = [remap[i] for t in tris for i in t]
        self.indices += struct.pack("<{}H".format(len(idx)), *idx)
        if len(idx) % 2:
            self.indices += struct.pack("<H", 0)
        self.meshes[name] = {"vertex_start": self.vertex_count, "vertex_count": len(used), "index_start": self.index_count, "index_count": len(idx)}
        self.vertex_count += len(used)
        self.index_count += len(idx) + len(idx) % 2


def export_models(shared_bundles, bundle_dir, out_dir):
    """Note, bomb and saber models: out_dir/models/models.json + models.bin (rsaber coordinates)."""
    env = Environment()
    for path in shared_bundles + sorted(glob.glob(os.path.join(bundle_dir, "core_assets_all_*.bundle"))) + sorted(glob.glob(os.path.join(bundle_dir, "maincore_assets_all_*.bundle"))):
        env.load_bundle(path)

    store = ModelStore()

    # Notes: unit size like the rsaber cube (Beat Saber: 0.5 m), x right, y depth
    # (the front is -y), z up.

    def to_note(v, scale):
        return (v[0] * scale, v[2] * scale, v[1] * scale)

    note = _node_of(env, "NormalGameNote")
    note_cube = None
    if note is not None:
        cube = _child(note, "NoteCube")
        note_cube = cube
        body = _mesh_tris(cube, []) if cube is not None else None
        if body is not None:
            pos, nrm, tris = body
            # Mesh space of the cube without its own transform.
            pos = [to_note(p, 2.0) for p in decode_mesh(_mesh_of(cube), _mesh_of(cube)["__file"])["positions"]]
            nrm = [to_note(n, 1.0) for n in (decode_mesh(_mesh_of(cube), _mesh_of(cube)["__file"])["normals"] or [(0, 1, 0)] * len(pos))]
            left = [t for t in tris if sum(pos[i][0] for i in t) < 0]
            right = [t for t in tris if sum(pos[i][0] for i in t) >= 0]
            store.add("note_body_l", pos, nrm, left)
            store.add("note_body_r", pos, nrm, right)

            arrow = _child(cube, "NoteArrow")
            if arrow is not None:
                a = _mesh_tris(arrow, [])
                if a is not None:
                    apos = [to_note(p, 2.0) for p in a[0]]
                    anrm = [to_note(n, 1.0) for n in a[1]]
                    # Slightly in front of the cube surface.
                    apos = [(p[0], min(p[1], -0.505), p[2]) for p in apos]
                    store.add("note_arrow", apos, anrm, a[2])

        # Chain head (prefab BurstSliderHeadNote): its own body mesh, the note cut off below
        # (CubeNoteSmoothHD of the head: y from -0.04 to 0.2474 instead of +-0.2474), same
        # arrow, glows and colliders as the normal note.
        head = _node_of(env, "BurstSliderHeadNote")
        head_cube = _child(head, "NoteCube") if head is not None else None
        head_mesh = _mesh_of(head_cube) if head_cube is not None else None
        if head_mesh is not None:
            hm = decode_mesh(head_mesh, head_mesh["__file"])
            hpos = [to_note(p, 2.0) for p in hm["positions"]]
            hnrm = [to_note(n, 1.0) for n in (hm["normals"] or [(0, 1, 0)] * len(hpos))]
            htris = []
            for sub in hm["submeshes"]:
                htris += [tuple(sub[i:i + 3]) for i in range(0, len(sub) - 2, 3)]
            store.add("note_head_l", hpos, hnrm, [t for t in htris if sum(hpos[i][0] for i in t) < 0])
            store.add("note_head_r", hpos, hnrm, [t for t in htris if sum(hpos[i][0] for i in t) >= 0])

        # Dot: disc on the front face (the original is a glow sprite).
        seg = 32
        dpos = [(0.0, -0.505, 0.0)] + [(0.15 * math.cos(2 * math.pi * k / seg), -0.505, 0.15 * math.sin(2 * math.pi * k / seg)) for k in range(seg)]
        dnrm = [(0.0, -1.0, 0.0)] * len(dpos)
        dtris = [(0, 1 + k, 1 + (k + 1) % seg) for k in range(seg)]  # Facing the player (-y).
        store.add("note_dot", dpos, dnrm, dtris)

    # Bomb of the game (BombNoteController, the mesh is in the child "Mesh"): unit size like the
    # notes (the size of Beat Saber times 2).
    bomb = _node_with_script(env, "BombNote", "BombNoteController") or _node_of(env, "BombNote")
    bomb_mesh = ((_child(bomb, "Mesh") if _mesh_of(bomb) is None else None) or bomb) if bomb is not None else None
    if bomb_mesh is not None:
        b = _mesh_tris(bomb_mesh, [])
        if b is not None:
            store.add("bomb", [to_note(p, 2.0) for p in b[0]], [to_note(n, 1.0) for n in b[1]], b[2])

    # Debris of the bomb explosion (BombExplosionEffect, mesh particles of _debrisPS): meters.
    debris = _bomb_debris_mesh(env)
    if debris is not None:
        m = decode_mesh(debris, debris["__file"])
        pos = [to_note(p[:3], 1.0) for p in m["positions"]]
        nrm = [to_note(n[:3], 1.0) for n in m["normals"]] if m["normals"] else [(0.0, 0.0, 1.0)] * len(pos)
        tris = [tuple(sub[i:i + 3]) for sub in m["submeshes"] for i in range(0, len(sub) - 2, 3)]
        store.add("bomb_debris", pos, nrm, tris)

    # Saber: along +z (0..1 m), mirrored from the left-handed Unity space.

    saber = _node_of(env, "BasicSaberModel")
    if saber is not None:
        basic = _child(saber, "BasicSaber")
        if basic is not None:
            parts = {}
            for name in ("SaberHandle", "SaberBlade", "SaberGlowingEdges"):
                go = _child(basic, name)
                parts[name] = _mesh_tris(go, []) if go is not None else None

            def to_saber(v):
                return (v[0], -v[1], v[2])

            if parts["SaberHandle"] is not None:
                p, n, t = parts["SaberHandle"]
                store.add("saber_handle", [to_saber(x) for x in p], [to_saber(x) for x in n], t)

            # Blade (Custom/SaberBlade) and glowing edges (Custom/GlowingInstancedLW) are shaded
            # differently, so they are separate meshes. saber_ray (both) is for older rsaber builds.
            for name, mesh_name in (("SaberBlade", "saber_blade"), ("SaberGlowingEdges", "saber_edges")):
                if parts[name] is not None:
                    p, n, t = parts[name]
                    store.add(mesh_name, [to_saber(x) for x in p], [to_saber(x) for x in n], t)

            ray_pos, ray_nrm, ray_tris = [], [], []
            for name in ("SaberBlade", "SaberGlowingEdges"):
                if parts[name] is not None:
                    p, n, t = parts[name]
                    base = len(ray_pos)
                    ray_pos += [to_saber(x) for x in p]
                    ray_nrm += [to_saber(x) for x in n]
                    ray_tris += [(a + base, b + base, c + base) for a, b, c in t]
            store.add("saber_ray", ray_pos, ray_nrm, ray_tris)

    if not store.meshes:
        print("  Models: not found")
        return

    model_dir = os.path.join(out_dir, "models")
    os.makedirs(model_dir, exist_ok=True)

    glows = export_note_glows(env, note_cube, store, model_dir) if note_cube is not None else []
    glows += export_fake_glows(env, saber, model_dir)
    chain_arc = export_chain_arc_models(env, store, model_dir)

    with open(os.path.join(model_dir, "models.bin"), "wb") as f:
        f.write(store.vertices)
        f.write(store.indices)
    with open(os.path.join(model_dir, "models.json"), "w") as f:
        json.dump({"format": FORMAT, "vertex_count": store.vertex_count, "index_count": store.index_count, "meshes": store.meshes,
                   "note": "Imported from a local Beat Saber installation for personal use. Do not redistribute."}, f, indent=1)

    names = sorted(store.meshes)
    if note_cube is not None and export_note_reflection(env, note_cube, model_dir):
        names.append("note reflection")
    if glows:
        names.append("glow textures (%s)" % ", ".join(glows))
    if chain_arc:
        names.append("chains and arcs (%s)" % ", ".join(chain_arc))

    print("  Models: {}".format(", ".join(names)))


def _sprite_logo_parts(go, ox=0.0, oy=0.0, parts=None):
    """Sprites (SpriteRenderer) below go: (texture, sRGB color, center x, center y in units, pixels per unit)."""
    if parts is None:
        parts = []
    tr = _transform_of(go)
    x = ox + tr["m_LocalPosition"]["x"]
    y = oy + tr["m_LocalPosition"]["y"]
    for c in go["m_Component"]:
        comp = go["__file"].deref(c["component"])
        if comp is None or comp["__class_id"] != CLASS_SPRITERENDERER:
            continue
        sprite = comp["__file"].deref(comp.get("m_Sprite"))
        if sprite is None:
            continue
        tex = sprite["__file"].deref(sprite["m_RD"]["texture"])
        col = comp.get("m_Color", {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0})
        parts.append((tex, (col["r"], col["g"], col["b"], col["a"]), x, y, sprite.get("m_PixelsToUnits", 100.0), go.get("m_Name", "")))
    for ch in tr["m_Children"]:
        ctr = tr["__file"].deref(ch)
        cgo = ctr["__file"].deref(ctr["m_GameObject"]) if ctr is not None else None
        if cgo is not None and cgo.get("m_IsActive", True):
            _sprite_logo_parts(cgo, x, y, parts)
    return parts


def export_logo(shared_bundles, bundle_dir, out_dir):
    """Main menu logo (DefaultMenuEnvironment/Logo: the BAT, E and SABER sprites, tinted like in the
    menu) as one PNG: out_dir/ui/logo.png. Personal use only, never commit it."""
    try:
        from PIL import Image
    except ImportError:
        print("  Logo skipped: Pillow is not installed")
        return
    env = Environment()
    for path in shared_bundles + sorted(glob.glob(os.path.join(bundle_dir, "maincore_assets_all_*.bundle"))) + sorted(glob.glob(os.path.join(bundle_dir, "maincore_scenes_all_*.bundle"))):
        env.load_bundle(path)

    logo = None
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_GAMEOBJECT:
                continue
            try:
                go = sf.read(path_id)
            except Exception:
                continue
            if go.get("m_Name") == "Logo" and any(_child(go, n) is not None for n in ("BatLogo", "SaberLogo")):
                logo = go
                break
        if logo is not None:
            break
    if logo is None:
        print("  Logo not found")
        return

    parts = []
    tr = _transform_of(logo)
    for ch in tr["m_Children"]:
        ctr = tr["__file"].deref(ch)
        cgo = ctr["__file"].deref(ctr["m_GameObject"]) if ctr is not None else None
        if cgo is not None:
            _sprite_logo_parts(cgo, 0.0, 0.0, parts)
    def tint(img, col):
        r, g, b, a = img.split()
        lum = img.convert("L")
        return Image.merge("RGBA", tuple(lum.point(lambda v, m=m: int(v * m + 0.5)) for m in col[:3]) + (a.point(lambda v: int(v * col[3] + 0.5)),))

    # The E flickers (FlickeringNeonSign.SetOn(false): sprite color black), second image with the
    # E off: ui/logo_e_off.png.
    imgs, imgs_off = [], []
    for tex, col, x, y, ppu, name in parts:
        img = _texture_rgba_image(env, tex) if tex is not None else None
        if img is None:
            continue
        img = img.transpose(Image.FLIP_TOP_BOTTOM)  # Unity rows start at the bottom.
        imgs.append((tint(img, col), x * ppu, y * ppu))
        imgs_off.append((tint(img, (0.0, 0.0, 0.0, 1.0)) if name == "LogoE" else imgs[-1][0], x * ppu, y * ppu))
    if not imgs:
        print("  Logo sprites not readable")
        return

    min_x = min(px - im.width / 2 for im, px, py in imgs)
    max_x = max(px + im.width / 2 for im, px, py in imgs)
    min_y = min(py - im.height / 2 for im, px, py in imgs)
    max_y = max(py + im.height / 2 for im, px, py in imgs)
    def compose(items):
        canvas = Image.new("RGBA", (int(round(max_x - min_x)), int(round(max_y - min_y))), (0, 0, 0, 0))
        for im, px, py in items:
            canvas.alpha_composite(im, (int(round(px - im.width / 2 - min_x)), int(round(max_y - (py + im.height / 2)))))
        return canvas
    canvas = compose(imgs)
    bbox = canvas.getbbox() or (0, 0, canvas.width, canvas.height)
    canvas = canvas.crop(bbox)
    canvas_off = compose(imgs_off).crop(bbox)

    ui_dir = os.path.join(out_dir, "ui")
    os.makedirs(ui_dir, exist_ok=True)
    canvas.save(os.path.join(ui_dir, "logo.png"))
    canvas_off.save(os.path.join(ui_dir, "logo_e_off.png"))
    print("  Logo: {}x{} (and the flickering E off)".format(canvas.width, canvas.height))


CLASS_SPRITE = 213

# UI sprites of Beat Saber's menu used by rsaber's menu (exported as out_dir/ui/icons/<name>.png):
# - modifier icons (GameplayModifierParamsSO._icon, GameplayModifiersPanelController),
# - main menu cards and small round buttons (MainMenuViewController: ButtonSpriteSwap normal and
#   highlight sprites, ImageOverlay sprites).
UI_SPRITES = [
    "NoFailIcon", "OneLifeIcon", "FourLivesIcon", "NoBombsIcon", "NoObstaclesIcon", "NoArrowsIcon",
    "GhostNotes", "DisappearingArrows", "SmallNotesIcon", "ProModeIcon", "PreciseAnglesIcon", "ZenIcon",
    "SlowerSongIcon", "FasterSongIcon", "SuperFastSongIcon",
    "SoloButton", "SoloHighlightButton", "SoloButtonOverlay",
    "OnlineButton", "OnlineHighlightButton", "OnlineButtonOverlay",
    "CampaignButton", "CampaignHighlightButton", "CampaignButtonOverlay",
    "LocalPartyButton", "LocalPartyHighlightButton", "LocalPartyButtonOverlay",
    "OptionsButton", "OptionsHighlightButton", "HelpButton", "HelpHighlightButton",
    "EditorButton", "EditorHighlightButton", "ExitButton", "ExitHighlightButton",
    # Level params of the level details (StandardLevelDetailView BeatmapParamsPanel).
    "NPSIcon", "GameNoteIcon", "ObstacleIcon", "BombIcon",
    # Spinner of the LoadingControl (LoadingContainer/LoadingIndicator).
    "LoadingIndicator",
]


def _sprite_render_data(sprite):
    """(texture, rect, settingsRaw) of a sprite, also for sprites packed into a SpriteAtlas
    (m_RenderDataMap entry of the sprite's m_RenderDataKey)."""
    sf = sprite["__file"]
    rd = sprite["m_RD"]
    tex = sf.deref(rd["texture"]) if rd["texture"].get("m_PathID") else None
    if tex is not None:
        return tex, rd["textureRect"], rd.get("settingsRaw", 0)
    atlas_ref = sprite.get("m_SpriteAtlas")
    if not atlas_ref or not atlas_ref.get("m_PathID"):
        return None
    atlas = sf.deref(atlas_ref)
    if atlas is None:
        return None
    key = sprite["m_RenderDataKey"]
    for entry in atlas["m_RenderDataMap"]:
        if entry["first"]["first"] == key["first"] and entry["first"]["second"] == key["second"]:
            data = entry["second"]
            atex = atlas["__file"].deref(data["texture"])
            if atex is None:
                return None
            return atex, data["textureRect"], data.get("settingsRaw", 0)
    return None


def export_ui_sprites(shared_bundles, bundle_dir, out_dir):
    """Menu sprites (UI_SPRITES) as PNGs: out_dir/ui/icons/<name>.png. Personal use only, never
    commit them."""
    try:
        from PIL import Image
    except ImportError:
        print("  UI sprites skipped: Pillow is not installed")
        return
    env = Environment()
    for path in shared_bundles + sorted(glob.glob(os.path.join(bundle_dir, "maincore_assets_all_*.bundle"))) + sorted(glob.glob(os.path.join(bundle_dir, "core_assets_all_*.bundle"))) + sorted(glob.glob(os.path.join(bundle_dir, "maincore_scenes_all_*.bundle"))):
        env.load_bundle(path)

    wanted = set(UI_SPRITES)
    found = {}
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_SPRITE:
                continue
            try:
                sprite = sf.read(path_id)
            except Exception:
                continue
            name = sprite.get("m_Name")
            if name in wanted and name not in found:
                found[name] = sprite

    icon_dir = os.path.join(out_dir, "ui", "icons")
    os.makedirs(icon_dir, exist_ok=True)
    atlas_cache = {}
    done = []
    for name in UI_SPRITES:
        sprite = found.get(name)
        if sprite is None:
            continue
        rd = _sprite_render_data(sprite)
        if rd is None:
            continue
        tex, rect, settings = rd
        key = id(tex)
        if key not in atlas_cache:
            atlas_cache[key] = _texture_rgba_image(env, tex)
        img = atlas_cache[key]
        if img is None:
            continue
        # Unity rows start at the bottom: rect y counts from the bottom.
        x0, y0 = int(round(rect["x"])), int(round(rect["y"]))
        w, h = int(round(rect["width"])), int(round(rect["height"]))
        part = img.crop((x0, y0, x0 + w, y0 + h)).transpose(Image.FLIP_TOP_BOTTOM)
        rotation = (settings >> 2) & 0xF if settings & 1 else 0  # SpritePackingRotation of packed sprites.
        if rotation == 1:
            part = part.transpose(Image.FLIP_LEFT_RIGHT)
        elif rotation == 2:
            part = part.transpose(Image.FLIP_TOP_BOTTOM)
        elif rotation == 3:
            part = part.transpose(Image.ROTATE_180)
        elif rotation == 4:
            part = part.transpose(Image.ROTATE_270)
        part.save(os.path.join(icon_dir, name + ".png"))
        done.append(name)

    missing = [name for name in UI_SPRITES if name not in done]
    print("  UI sprites: {} of {}{}".format(len(done), len(UI_SPRITES), " (missing: {})".format(", ".join(missing)) if missing else ""))


def _tex_env(mat, name):
    """Texture of a material property or None."""
    if mat is None:
        return None
    for entry in mat["m_SavedProperties"]["m_TexEnvs"]:
        if entry["first"] == name and entry["second"]["m_Texture"].get("m_PathID"):
            return mat["__file"].deref(entry["second"]["m_Texture"])
    return None


def export_menu_textures(shared_bundles, bundle_dir, out_dir):
    """Textures of Beat Saber's menu environment (DefaultMenuEnvironment) as out_dir/models/*.tex:
    - menu_fog_ring.tex: MenuFogRing (material MenuFogRing, Custom/CustomParticles with SQUARE_ALPHA,
      _AlphaMultiplier 2; InstancedMaterialLightWithId _intensity 3, light alpha 1). The alpha is
      stored squared like the shader does it before the bloom pre-pass blurs it:
      a = 6 * tex.a, saturate(a) * a, stored / 6, so that the mip levels are the blurred values.
    - menu_floor_dirt.tex: _DirtTex (Concrete, red, linear) of the MenuFloor material
      (Custom/SimpleLit, occlusion = 1 - _OcclusionIntensity + _OcclusionIntensity * dirt).
    - menu_smoke.tex: _MainTex (SmokeParticle, R8) of the BigSmokeParticle material of
      MenuEnvironmentCore/BigSmokePS (Custom/CustomParticles with _ALPHACHANNEL_RED: alpha = red).
    - move_back.tex: _MainTex (MoveBack, alpha) of the MoveBackWall material (wall in front of the
      player in the game).
    Personal use only, never commit them."""
    try:
        from PIL import Image
    except ImportError:
        print("  Menu textures skipped: Pillow is not installed")
        return
    env = Environment()
    for path in shared_bundles + sorted(glob.glob(os.path.join(bundle_dir, "maincore_assets_all_*.bundle"))) + sorted(glob.glob(os.path.join(bundle_dir, "maincore_scenes_all_*.bundle"))):
        env.load_bundle(path)

    ring_mat = floor_mat = smoke_mat = wall_mat = None
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != CLASS_GAMEOBJECT:
                continue
            try:
                go = sf.read(path_id)
            except Exception:
                continue
            name = go.get("m_Name")
            if ring_mat is None and name == "MenuFogRing (1)" and _script_of(go, "InstancedMaterialLightWithId") is not None:
                ring_mat = _renderer_material(go)
            elif floor_mat is None and name == "BasicMenuGround":
                mat = _renderer_material(go)
                if mat is not None and mat.get("m_Name") == "MenuFloor":
                    floor_mat = mat
            elif wall_mat is None and name == "MoveBackWall":
                wall_mat = _renderer_material(go)
            elif smoke_mat is None and name == "BigSmokePS":
                for c in go["m_Component"]:
                    psr = go["__file"].deref(c["component"])
                    if psr is not None and psr["__class_id"] == CLASS_PARTICLESYSTEMRENDERER and psr.get("m_Materials"):
                        smoke_mat = psr["__file"].deref(psr["m_Materials"][0])
        if ring_mat is not None and floor_mat is not None and smoke_mat is not None and wall_mat is not None:
            break

    model_dir = os.path.join(out_dir, "models")
    os.makedirs(model_dir, exist_ok=True)
    done = []

    tex = _main_tex(ring_mat)
    alpha = _texture_alpha(env, tex) if tex is not None else None
    if alpha is not None:
        w, h, px = alpha
        mult = 2.0 * 3.0  # _AlphaMultiplier * light alpha * _intensity
        def sq(v):
            a = mult * v / 255.0
            return int(round(255.0 * min(a, 1.0) * a / mult))
        lut = bytes(sq(i) for i in range(256))
        _write_tex_r8(os.path.join(model_dir, "menu_fog_ring.tex"), w, h, bytes(px).translate(lut))
        done.append("fog ring")

    tex = _tex_env(floor_mat, "_DirtTex")
    img = _texture_rgba_image(env, tex) if tex is not None else None
    if img is not None:
        r = img.split()[0].tobytes()
        if tex.get("m_ColorSpace", 1) == 1:  # sRGB: stored linear
            def to_linear(v):
                return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4
            r = r.translate(bytes(max(0, min(255, int(round(255.0 * to_linear(i / 255.0))))) for i in range(256)))
        _write_tex_r8(os.path.join(model_dir, "menu_floor_dirt.tex"), img.width, img.height, r)
        done.append("floor dirt")

    tex = _main_tex(smoke_mat)
    img = _texture_rgba_image(env, tex) if tex is not None else None
    if img is not None:
        _write_tex_r8(os.path.join(model_dir, "menu_smoke.tex"), img.width, img.height, img.split()[0].tobytes())
        done.append("smoke")

    tex = _main_tex(wall_mat)
    alpha = _texture_alpha(env, tex) if tex is not None else None
    if alpha is not None:
        _write_tex_r8(os.path.join(model_dir, "move_back.tex"), alpha[0], alpha[1], bytes(alpha[2]))
        done.append("move back wall")

    print("  Menu textures: {}".format(", ".join(done) if done else "not found"))


def export_menu_music(bs_dir, bundle_dir, out_dir):
    """Menu music: the default clip of the SongPreviewPlayer in the main menu scene (AudioClip
    "Menu", FMOD/Vorbis) as Ogg Vorbis without re-encoding, plus its length:
    out_dir/sounds/Menu.ogg and Menu.json. Personal use only, never commit it."""
    import fsb5ogg

    player_dll = os.path.join(bs_dir, "UnityPlayer.dll")
    if not os.path.isfile(player_dll):
        print("  Menu music skipped: UnityPlayer.dll not found")
        return

    env = Environment()
    for path in sorted(glob.glob(os.path.join(bundle_dir, "maincore_scenes_all_*.bundle"))):
        env.load_bundle(path)

    clip = None
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != 114:  # MonoBehaviour
                continue
            try:
                mb = sf.read(path_id)
            except Exception:
                continue
            if "_defaultAudioClip" not in mb or "_crossFadeToDefaultSpeed" not in mb:  # SongPreviewPlayer
                continue
            clip = sf.deref(mb["_defaultAudioClip"])
            if clip is not None:
                break
        if clip is not None:
            break
    if clip is None:
        print("  Menu music not found")
        return

    res = clip.get("m_Resource", {})
    data = env.get_resource(res.get("m_Source", ""))
    if data is None:
        print("  Menu music skipped: audio data missing")
        return

    fsb = bytes(data[res["m_Offset"]:res["m_Offset"] + res["m_Size"]])
    ogg, _ = fsb5ogg.fsb5_to_ogg(fsb, fsb5ogg.SetupHeaders(player_dll))

    sound_dir = os.path.join(out_dir, "sounds")
    os.makedirs(sound_dir, exist_ok=True)
    with open(os.path.join(sound_dir, "Menu.ogg"), "wb") as f:
        f.write(ogg)
    with open(os.path.join(sound_dir, "Menu.json"), "w") as f:
        json.dump({"name": clip.get("m_Name", ""), "length": clip.get("m_Length", 0.0)}, f)
    print("  Menu music: {} ({:.1f} s)".format(clip.get("m_Name", ""), clip.get("m_Length", 0.0)))


def _write_clip_ogg(env, clip, player_dll, sound_dir, stem):
    """Writes an AudioClip (FMOD/Vorbis) as Ogg Vorbis without re-encoding plus its length:
    sound_dir/stem.ogg and stem.json. Returns False if its audio data is missing."""
    import fsb5ogg

    res = clip.get("m_Resource", {})
    data = env.get_resource(res.get("m_Source", ""))
    if data is None:
        return False

    fsb = bytes(data[res["m_Offset"]:res["m_Offset"] + res["m_Size"]])
    os.makedirs(sound_dir, exist_ok=True)
    try:
        ogg, _ = fsb5ogg.fsb5_to_ogg(fsb, fsb5ogg.SetupHeaders(player_dll))
        with open(os.path.join(sound_dir, stem + ".ogg"), "wb") as f:
            f.write(ogg)
    except ValueError:
        # Short sounds are stored as PCM (FSB5 mode 2): WAV.
        import wave
        with wave.open(os.path.join(sound_dir, stem + ".wav"), "wb") as w:
            w.setnchannels(max(1, clip.get("m_Channels", 1)))
            w.setsampwidth(2)
            w.setframerate(clip.get("m_Frequency", 44100))
            w.writeframes(fsb5_pcm16(fsb))
    with open(os.path.join(sound_dir, stem + ".json"), "w") as f:
        json.dump({"name": clip.get("m_Name", ""), "length": clip.get("m_Length", 0.0)}, f)
    return True


def export_results_sounds(bs_dir, bundle_dir, out_dir):
    """Sounds of the results after a level: the clip played on a new highscore
    (ResultsViewController._levelClearedAudioClip "LevelCleared") and the explosion clips of the
    fireworks (FireworkItemController._explosionClips "Fireworks1".."Fireworks6"):
    out_dir/sounds/LevelCleared.ogg, Fireworks1.ogg, ... (plus .json with the length).
    Personal use only, never commit them."""
    player_dll = os.path.join(bs_dir, "UnityPlayer.dll")
    if not os.path.isfile(player_dll):
        print("  Results sounds skipped: UnityPlayer.dll not found")
        return

    env = Environment()
    for pattern in ("maincore_scenes_all_*.bundle", "maincore_assets_all_*.bundle", "sharedassets_assets_all_*.bundle", "core_assets_all_*.bundle"):
        for path in sorted(glob.glob(os.path.join(bundle_dir, pattern))):
            env.load_bundle(path)

    cleared = None
    fireworks = []
    clicks = []  # BasicUIAudioManager._clickSounds (menu buttons)
    for sf in env.files.values():
        for path_id, o in sf.objects.items():
            if o.class_id != 114:  # MonoBehaviour
                continue
            try:
                mb = sf.read(path_id)
            except Exception:
                continue
            if cleared is None and "_levelClearedAudioClip" in mb and "_goodCutsPercentageText" in mb:  # ResultsViewController
                cleared = sf.deref(mb["_levelClearedAudioClip"])
            if not fireworks and "_explosionClips" in mb and "_lightFlashDuration" in mb:  # FireworkItemController
                fireworks = [c for c in (sf.deref(ref) for ref in mb["_explosionClips"]) if c is not None]
            if not clicks and "_clickSounds" in mb and "_minPitch" in mb:  # BasicUIAudioManager
                clicks = [c for c in (sf.deref(ref) for ref in mb["_clickSounds"]) if c is not None]

    sound_dir = os.path.join(out_dir, "sounds")
    written = []
    if cleared is not None and _write_clip_ogg(env, cleared, player_dll, sound_dir, "LevelCleared"):
        written.append("LevelCleared")
    for i, clip in enumerate(fireworks):
        if _write_clip_ogg(env, clip, player_dll, sound_dir, "Fireworks{}".format(i + 1)):
            written.append(clip.get("m_Name", ""))
    for i, clip in enumerate(clicks):
        if _write_clip_ogg(env, clip, player_dll, sound_dir, "UIClick{}".format(i + 1)):
            written.append("UIClick{}".format(i + 1))
    print("  Results and menu sounds: {}".format(", ".join(written) if written else "not found"))


def main():
    ap = argparse.ArgumentParser(description="Import Beat Saber environments from your own installation for rsaber (personal use).")
    ap.add_argument("bs_dir", help="Beat Saber installation directory")
    ap.add_argument("out_dir", nargs="?", default="environments", help="Output directory (default: environments)")
    ap.add_argument("envs", nargs="*", help="Environment scene names (default: {})".format(", ".join(DEFAULT_ENVS)))
    ap.add_argument("--list", action="store_true", help="List available environment bundles")
    ap.add_argument("--all", action="store_true", help="Import all environments of the installation")
    args = ap.parse_args()

    bundle_dir = find_bundle_dir(args.bs_dir)

    if args.list:
        for prefix in sorted(scene_bundles(bundle_dir)):
            print(prefix)
        return

    shared = sorted(glob.glob(os.path.join(bundle_dir, "sharedassets_assets_all_*.bundle")))
    # Player platform (PlayersPlace) meshes and materials.
    shared_env = shared + sorted(glob.glob(os.path.join(bundle_dir, "maincore_assets_all_*.bundle")))

    envs = args.envs or DEFAULT_ENVS
    if args.all:
        envs = all_scene_names(bundle_dir) or DEFAULT_ENVS
    ok = 0
    print("Importing {} from {} ...".format(", ".join(envs), bundle_dir))
    for name in envs:
        try:
            if import_env(args.bs_dir, bundle_dir, name, args.out_dir, shared_env):
                ok += 1
        except Exception as e:
            print("  {} failed: {}".format(name, e))
    try:
        import_env(args.bs_dir, bundle_dir, MENU_ENV_NAME, args.out_dir, shared_env)
    except Exception as e:
        print("  {} failed: {}".format(MENU_ENV_NAME, e))
    try:
        export_models(shared, bundle_dir, args.out_dir)
    except Exception as e:
        print("  Models failed: {}".format(e))

    try:
        export_sounds(shared, args.out_dir)
    except Exception as e:
        print("  Hit sounds failed: {}".format(e))

    try:
        export_logo(shared, bundle_dir, args.out_dir)
    except Exception as e:
        print("  Logo failed: {}".format(e))

    try:
        export_ui_sprites(shared, bundle_dir, args.out_dir)
    except Exception as e:
        print("  UI sprites failed: {}".format(e))

    try:
        export_menu_textures(shared, bundle_dir, args.out_dir)
    except Exception as e:
        print("  Menu textures failed: {}".format(e))

    try:
        export_menu_music(args.bs_dir, bundle_dir, args.out_dir)
    except Exception as e:
        print("  Menu music failed: {}".format(e))

    try:
        export_results_sounds(args.bs_dir, bundle_dir, args.out_dir)
    except Exception as e:
        print("  Results sounds failed: {}".format(e))

    print("Done: {} of {} environments imported to {}".format(ok, len(envs), os.path.abspath(args.out_dir)))


if __name__ == "__main__":
    main()
