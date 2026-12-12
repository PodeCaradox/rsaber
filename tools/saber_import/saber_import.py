#!/usr/bin/env python3
"""Converts custom sabers of Beat Saber (.saber files of the CustomSabers / CustomSabersLite /
Saber Factory mods, e.g. from ModelSaber) into saber packs for rsaber.

Bring your own sabers: the packs are for personal use only, don't commit or redistribute them.

    python3 saber_import.py <file.saber or folder with .saber files> <environments dir>

The packs are written to <environments dir>/sabers/<name>/ (saber.json, saber.bin and PNG
textures), next to the imported environments, so they are installed together with them.

A .saber file is a Unity asset bundle with the prefab "_CustomSaber": the GameObjects LeftSaber
and RightSaber (meshes along +z, the hand at the origin), CustomTrail components (PointStart,
PointEnd, TrailMaterial, colorType, TrailColor, MultiplierColor, Length) and a SaberDescriptor
(SaberName, AuthorName, CoverImage). The materials use custom shaders, which rsaber can't run:
they are approximated (see material_entry()).

Requires Python 3.8+ and Pillow (pip install pillow) for the textures.
"""

import argparse
import json
import math
import os
import re
import struct
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "bs_env_import"))

from unityreader import Environment, decode_mesh  # noqa: E402

PACK_FORMAT = 1
SABERS_DIR = "sabers"
MAX_TEXTURE_SIZE = 512

CLASS_GAMEOBJECT = 1
CLASS_TRANSFORM = 4
CLASS_TEXTURE2D = 28
CLASS_SPRITE = 213
COVER_SIZE = 256  # [px] longest side of the exported cover
CLASS_MESHRENDERER = 23
CLASS_MESHFILTER = 33
CLASS_MONOBEHAVIOUR = 114
CLASS_SKINNEDMESHRENDERER = 137

# Meshes of Unity's built-in resources ("Library/unity default resources"), by path id.
BUILTIN_MESHES = {10202: "cube", 10206: "cylinder", 10207: "sphere", 10208: "capsule", 10209: "plane", 10210: "quad"}

# Unity BlendMode
BLEND_ZERO, BLEND_ONE, BLEND_SRC_ALPHA, BLEND_ONE_MINUS_SRC_ALPHA = 0, 1, 5, 10

# Shaders which need the rendered frame (distortion, screen displacement): not drawn, like Beat
# Saber's mobile quality preset (screen displacement off).
SKIPPED_SHADERS = re.compile(r"distort|displac|grab|refract|blur", re.I)
# Unlit shaders (the color as is), the others get simple lighting.
UNLIT_SHADERS = re.compile(r"unlit|glow|trail|particle|sprite|additive|transparent|matcap|blade|emiss|hologram|neon|ui/|tron", re.I)
LIT_GLOW = re.compile(r"(?<!un)lit glow", re.I)
MATCAP_SHADERS = re.compile(r"matcap", re.I)


# --- Math --------------------------------------------------------------------

def qmul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz)


def qrot(q, v):
    x, y, z, w = q
    vx, vy, vz = v
    tx = 2.0 * (y * vz - z * vy)
    ty = 2.0 * (z * vx - x * vz)
    tz = 2.0 * (x * vy - y * vx)
    return (vx + w * tx + y * tz - z * ty, vy + w * ty + z * tx - x * tz, vz + w * tz + x * ty - y * tx)


class Trs:
    """Affine transform as 3x4 matrix (rows), Unity space."""

    def __init__(self, m=None):
        self.m = m or [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]

    @staticmethod
    def of_transform(tr):
        p, r, s = tr["m_LocalPosition"], tr["m_LocalRotation"], tr["m_LocalScale"]
        q = (r["x"], r["y"], r["z"], r["w"])
        cols = [qrot(q, (s["x"], 0.0, 0.0)), qrot(q, (0.0, s["y"], 0.0)), qrot(q, (0.0, 0.0, s["z"]))]
        return Trs([[cols[0][i], cols[1][i], cols[2][i], (p["x"], p["y"], p["z"])[i]] for i in range(3)])

    def mul(self, o):
        a, b = self.m, o.m
        return Trs([[sum(a[i][k] * b[k][j] for k in range(3)) + (a[i][3] if j == 3 else 0.0) for j in range(4)] for i in range(3)])

    def point(self, v):
        m = self.m
        return tuple(m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3] for i in range(3))

    def normal(self, n):
        # Inverse transpose of the 3x3 part.
        m = self.m
        a, b, c = m[0][:3], m[1][:3], m[2][:3]
        det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        if abs(det) < 1e-12:
            return (0.0, 1.0, 0.0)
        cof = [[b[1] * c[2] - b[2] * c[1], -(b[0] * c[2] - b[2] * c[0]), b[0] * c[1] - b[1] * c[0]],
               [-(a[1] * c[2] - a[2] * c[1]), a[0] * c[2] - a[2] * c[0], -(a[0] * c[1] - a[1] * c[0])],
               [a[1] * b[2] - a[2] * b[1], -(a[0] * b[2] - a[2] * b[0]), a[0] * b[1] - a[1] * b[0]]]
        r = tuple(cof[i][0] * n[0] + cof[i][1] * n[1] + cof[i][2] * n[2] for i in range(3))
        ln = math.sqrt(sum(x * x for x in r)) or 1.0
        return tuple(x / ln for x in r)


# Saber space of rsaber: like the imported Beat Saber saber (x, -y, z of Unity), the blade along +z.

def to_saber(v):
    return (v[0], -v[1], v[2])


def srgb_to_linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def color4(d, default=(1.0, 1.0, 1.0, 1.0)):
    if not isinstance(d, dict):
        return default
    return (d.get("r", default[0]), d.get("g", default[1]), d.get("b", default[2]), d.get("a", default[3]))


def linear4(c):
    # Unity colors are gamma (sRGB), rsaber works with linear colors.
    return [round(srgb_to_linear(max(0.0, c[0])), 5), round(srgb_to_linear(max(0.0, c[1])), 5), round(srgb_to_linear(max(0.0, c[2])), 5), round(c[3], 5)]


# --- Built-in meshes ---------------------------------------------------------

def builtin_mesh(kind):
    """Positions, normals, uvs, triangles of Unity's primitive meshes (same sizes)."""
    pos, nrm, uv, tris = [], [], [], []

    def quad(a, b, c, d, n, uvs=((0, 0), (1, 0), (1, 1), (0, 1))):
        base = len(pos)
        pos.extend([a, b, c, d])
        nrm.extend([n] * 4)
        uv.extend(uvs)
        tris.extend([(base, base + 2, base + 1), (base, base + 3, base + 2)])

    if kind == "cube":
        h = 0.5
        for axis in range(3):
            for sign in (-1.0, 1.0):
                n = [0.0, 0.0, 0.0]
                n[axis] = sign
                u = [0.0, 0.0, 0.0]
                u[(axis + 1) % 3] = h
                v = [0.0, 0.0, 0.0]
                v[(axis + 2) % 3] = h
                c = [x * h for x in n]
                pts = [tuple(c[i] + su * u[i] + sv * v[i] for i in range(3)) for su, sv in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
                if sign < 0:
                    pts = [pts[0], pts[3], pts[2], pts[1]]
                quad(*pts, tuple(n))
    elif kind in ("quad", "plane"):
        if kind == "quad":
            quad((-0.5, -0.5, 0.0), (-0.5, 0.5, 0.0), (0.5, 0.5, 0.0), (0.5, -0.5, 0.0), (0.0, 0.0, -1.0))
        else:
            quad((-5.0, 0.0, -5.0), (-5.0, 0.0, 5.0), (5.0, 0.0, 5.0), (5.0, 0.0, -5.0), (0.0, 1.0, 0.0))
    elif kind in ("sphere", "capsule", "cylinder"):
        seg, rings = 24, 12
        r = 0.5
        if kind == "cylinder":
            for i in range(seg + 1):
                a = 2.0 * math.pi * i / seg
                x, z = math.cos(a), math.sin(a)
                pos.extend([(x * r, -1.0, z * r), (x * r, 1.0, z * r)])
                nrm.extend([(x, 0.0, z)] * 2)
                uv.extend([(i / seg, 0.0), (i / seg, 1.0)])
            for i in range(seg):
                b = i * 2
                tris.extend([(b, b + 1, b + 2), (b + 1, b + 3, b + 2)])
            for y, ny in ((1.0, 1.0), (-1.0, -1.0)):
                center = len(pos)
                pos.append((0.0, y, 0.0))
                nrm.append((0.0, ny, 0.0))
                uv.append((0.5, 0.5))
                for i in range(seg + 1):
                    a = 2.0 * math.pi * i / seg
                    pos.append((math.cos(a) * r, y, math.sin(a) * r))
                    nrm.append((0.0, ny, 0.0))
                    uv.append((0.5 + 0.5 * math.cos(a), 0.5 + 0.5 * math.sin(a)))
                for i in range(seg):
                    t = (center, center + 1 + i + 1, center + 1 + i) if ny > 0 else (center, center + 1 + i, center + 1 + i + 1)
                    tris.append(t)
        else:
            half = 0.5 if kind == "capsule" else 0.0
            for j in range(rings + 1):
                phi = math.pi * j / rings
                ny, ry = math.cos(phi), math.sin(phi)
                offset = half if j <= rings // 2 else -half
                for i in range(seg + 1):
                    a = 2.0 * math.pi * i / seg
                    n = (ry * math.cos(a), ny, ry * math.sin(a))
                    pos.append((n[0] * r, n[1] * r + offset, n[2] * r))
                    nrm.append(n)
                    uv.append((i / seg, 1.0 - j / rings))
            for j in range(rings):
                for i in range(seg):
                    a = j * (seg + 1) + i
                    b = a + seg + 1
                    tris.extend([(a, a + 1, b), (a + 1, b + 1, b)])
    return pos, nrm, uv, tris


# --- Reading the bundle ------------------------------------------------------

class Saber:
    def __init__(self, path):
        self.env = Environment()
        self.env.load_bundle(path)
        self.sf = None
        for sf in self.env.files.values():
            for o in sf.objects.values():
                if o.class_id == CLASS_GAMEOBJECT:
                    go = sf.read(o.path_id)
                    if go.get("m_Name") == "_CustomSaber":
                        self.sf = sf
                        self.root = go
                        break
            if self.sf is not None:
                break
        if self.sf is None:
            raise ValueError("No _CustomSaber prefab")

    def deref(self, owner, pptr):
        f = owner["__file"] if isinstance(owner, dict) and "__file" in owner else self.sf
        return f.deref(pptr)

    def components(self, go):
        out = []
        for c in go["m_Component"]:
            comp = self.deref(go, c["component"])
            if comp is not None:
                out.append(comp)
        return out

    def transform(self, go):
        for comp in self.components(go):
            if comp["__class_id"] in (CLASS_TRANSFORM, 224):
                return comp
        return None

    def children(self, go):
        tr = self.transform(go)
        out = []
        for ch in tr["m_Children"]:
            ctr = self.deref(tr, ch)
            if ctr is not None:
                cgo = self.deref(ctr, ctr["m_GameObject"])
                if cgo is not None:
                    out.append(cgo)
        return out

    def child(self, go, name):
        for c in self.children(go):
            if c["m_Name"] == name:
                return c
        return None

    def script_name(self, mb):
        script = self.deref(mb, mb.get("m_Script"))
        return script.get("m_ClassName") if script else None

    def behaviours(self, go, class_name):
        return [c for c in self.components(go) if c["__class_id"] == CLASS_MONOBEHAVIOUR and self.script_name(c) == class_name]

    def walk(self, go, parent_trs, active, out):
        """(GameObject, transform relative to the saber root, active) of the hierarchy."""
        trs = parent_trs.mul(Trs.of_transform(self.transform(go)))
        active = active and bool(go.get("m_IsActive", 1))
        out.append((go, trs, active))
        for c in self.children(go):
            self.walk(c, trs, active, out)
        return out


# --- Materials ---------------------------------------------------------------

def mat_props(mat):
    sp = mat.get("m_SavedProperties", {})
    floats = {}
    for f in sp.get("m_Floats", []):
        floats[f["first"]] = f["second"]
    colors = {}
    for c in sp.get("m_Colors", []):
        colors[c["first"]] = c["second"]
    texs = {}
    for t in sp.get("m_TexEnvs", []):
        texs[t["first"]] = t["second"]
    return floats, colors, texs


def shader_info(saber, mat):
    """Name, blending (src, dst), z write of the first pass that draws (not the shadow caster)."""
    shader = saber.deref(mat, mat.get("m_Shader"))
    if shader is None:
        return "", (BLEND_ONE, BLEND_ZERO), True, None
    pf = shader.get("m_ParsedForm") or {}
    name = pf.get("m_Name") or shader.get("m_Name", "")
    floats, _, _ = mat_props(mat)

    def val(prop):
        ref = prop.get("name", "<noninit>")
        if ref and ref != "<noninit>" and ref in floats:
            return floats[ref]
        return prop.get("val", 0.0)

    queue = None
    for ss in pf.get("m_SubShaders", [])[:1]:
        tags = {t["first"].upper(): t["second"] for t in ss.get("m_Tags", {}).get("tags", [])}
        queue = tags.get("QUEUE")
        for p in ss.get("m_Passes", []):
            st = p.get("m_State")
            if st is None:
                continue
            ptags = {t["first"].upper(): t["second"].upper() for t in st.get("m_Tags", {}).get("tags", [])}
            if ptags.get("LIGHTMODE") in ("SHADOWCASTER", "META", "DEFERRED", "FORWARDADD"):
                continue
            b = st["rtBlend0"]
            return name, (int(val(b["srcBlend"])), int(val(b["destBlend"]))), val(st["zWrite"]) > 0.5, queue
    return name, (BLEND_ONE, BLEND_ZERO), True, queue


def uses_saber_color(floats, keywords):
    # CustomSabers: materials with _CustomColors > 0 get the saber color (_Color), without
    # _CustomColors those with _Glow > 0 or _Bloom > 0.
    if "_CUSTOMCOLORS_ON" in keywords:
        return True
    if "_CustomColors" in floats:
        return floats["_CustomColors"] > 0.0
    return floats.get("_Glow", 0.0) > 0.0 or floats.get("_Bloom", 0.0) > 0.0


class TextureStore:
    def __init__(self, saber, out_dir):
        self.saber = saber
        self.out_dir = out_dir
        self.files = {}

    def has(self, tex_env):
        if tex_env is None:
            return False
        tex = self.saber.deref(self.saber.root, tex_env.get("m_Texture"))
        return tex is not None and tex.get("__class_id") == CLASS_TEXTURE2D

    def add(self, tex_env):
        if tex_env is None:
            return None
        tex = self.saber.deref(self.saber.root, tex_env.get("m_Texture"))
        if tex is None or tex.get("__class_id") != CLASS_TEXTURE2D:
            return None
        key = (id(tex["__file"]), tex["__path_id"])
        if key in self.files:
            return self.files[key]
        from bs_env_import import _texture_rgba_image  # noqa: E402 (needs Pillow)
        img = _texture_rgba_image(self.saber.env, tex)
        if img is None:
            self.files[key] = None
            return None
        w, h = img.size
        scale = max(w, h) / MAX_TEXTURE_SIZE
        if scale > 1.0:
            img = img.resize((max(1, int(w / scale)), max(1, int(h / scale))))
        name = "tex{}.png".format(len([f for f in self.files.values() if f]))
        img.save(os.path.join(self.out_dir, name))
        self.files[key] = name
        return name


def material_entry(saber, mat, textures):
    """Approximation of a material: None (not drawn) or dict with
    mode: 0 opaque, 1 alpha blending, 2 added to the frame;
    lit: simple lighting; matcap: the texture is a matcap; color (linear rgba);
    saber_color: the color is the saber color; texture: PNG file name, st: uv scale/offset;
    alpha_tex: the texture is a mask (its red channel is the alpha)."""
    name, (src, dst), zwrite, queue = shader_info(saber, mat)
    floats, colors, texs = mat_props(mat)
    keywords = set((mat.get("m_ShaderKeywords") or "").split()) | set(mat.get("m_ValidKeywords") or [])

    if SKIPPED_SHADERS.search(name) or "CUSTOM_GRAB" in keywords:
        return None

    if dst == BLEND_ONE:
        mode = 2
    elif dst == BLEND_ONE_MINUS_SRC_ALPHA or (src == BLEND_SRC_ALPHA and dst != BLEND_ZERO):
        mode = 1
    else:
        mode = 0

    matcap = bool(MATCAP_SHADERS.search(name))
    alpha_tex = False
    if matcap and "_Matcap" in texs:
        tex_env = texs["_Matcap"]
    elif textures.has(texs.get("_MainTex")):
        tex_env = texs["_MainTex"]
    elif mode != 0 and textures.has(texs.get("_AlphaTex")):
        # Transparent shaders with only a mask (e.g. BeatSaber/Animated Transparent).
        tex_env = texs["_AlphaTex"]
        alpha_tex = True
    else:
        tex_env = None
    texture = textures.add(tex_env)
    st = [1.0, 1.0, 0.0, 0.0]
    if tex_env is not None and not matcap:
        s, o = tex_env.get("m_Scale", {}), tex_env.get("m_Offset", {})
        st = [s.get("x", 1.0), s.get("y", 1.0), o.get("x", 0.0), o.get("y", 0.0)]

    color = color4(colors.get("_Color"))
    if "_Color" not in colors and "_TintColor" in colors:
        color = color4(colors["_TintColor"])

    return {
        "mode": mode,
        "lit": bool(LIT_GLOW.search(name)) or not UNLIT_SHADERS.search(name),
        "matcap": matcap and texture is not None,
        "alpha_tex": alpha_tex and texture is not None,
        "color": linear4(color),
        "saber_color": uses_saber_color(floats, keywords),
        "texture": texture,
        "st": [round(x, 5) for x in st],
    }


# --- Export ------------------------------------------------------------------

class MeshStore:
    def __init__(self):
        self.vertices = bytearray()
        self.indices = bytearray()
        self.vertex_count = 0
        self.index_count = 0

    def add(self, pos, nrm, uv, tris):
        if not tris or len(pos) > 65535:
            return None
        used = sorted({i for t in tris for i in t})
        if len(used) > 65535:
            return None
        remap = {old: new for new, old in enumerate(used)}
        for old in used:
            p, n, t = pos[old], nrm[old], uv[old]
            # VertexPosNormalExt: pos, normal, uv0, uv1, color (44 bytes).
            self.vertices += struct.pack("<10f4B", p[0], p[1], p[2], n[0], n[1], n[2], t[0], t[1], 0.0, 0.0, 255, 255, 255, 255)
        idx = [remap[i] for t in tris for i in t]
        self.indices += struct.pack("<{}H".format(len(idx)), *idx)
        if len(idx) % 2:
            self.indices += struct.pack("<H", 0)
        entry = {"vertex_start": self.vertex_count, "vertex_count": len(used), "index_start": self.index_count, "index_count": len(idx)}
        self.vertex_count += len(used)
        self.index_count += len(idx) + len(idx) % 2
        return entry


def mesh_data(saber, owner, mesh_pptr):
    """Positions, normals, uvs and submesh triangles of a mesh (Unity mesh space)."""
    if mesh_pptr is None or mesh_pptr.get("m_PathID", 0) == 0:
        return None
    path_id = mesh_pptr.get("m_PathID")
    if mesh_pptr.get("m_FileID", 0) != 0 and path_id in BUILTIN_MESHES:
        pos, nrm, uv, tris = builtin_mesh(BUILTIN_MESHES[path_id])
        return pos, nrm, uv, [tris]
    mesh = saber.deref(owner, mesh_pptr)
    if mesh is None:
        return None
    try:
        m = decode_mesh(mesh, mesh["__file"])
    except Exception as e:
        print("    Mesh {}: {}".format(mesh.get("m_Name"), e))
        return None
    pos = [p[:3] for p in m["positions"]]
    nrm = [n[:3] for n in m["normals"]] if m["normals"] else [(0.0, 1.0, 0.0)] * len(pos)
    uv = [t[:2] for t in m["uv0"]] if m["uv0"] else [(0.0, 0.0)] * len(pos)
    subs = [[tuple(s[i:i + 3]) for i in range(0, len(s) - 2, 3)] for s in m["submeshes"]]
    return pos, nrm, uv, subs


def export_side(saber, side_go, store, textures, materials):
    parts = []
    nodes = saber.walk(side_go, Trs(), True, [])
    # The saber root itself is the hand: its own transform is not used (see rel()).

    def rel(trs):
        # trs relative to the root (the root's transform is the first factor).
        r = Trs.of_transform(saber.transform(side_go))
        # Invert r (affine).
        m = r.m
        a = [row[:3] for row in m]
        det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0])
        if abs(det) < 1e-12:
            return trs
        inv = [[(a[(j + 1) % 3][(i + 1) % 3] * a[(j + 2) % 3][(i + 2) % 3] - a[(j + 1) % 3][(i + 2) % 3] * a[(j + 2) % 3][(i + 1) % 3]) / det for j in range(3)] for i in range(3)]
        t = [m[i][3] for i in range(3)]
        it = [-(inv[i][0] * t[0] + inv[i][1] * t[1] + inv[i][2] * t[2]) for i in range(3)]
        return Trs([inv[i] + [it[i]] for i in range(3)]).mul(trs)

    for go, trs, active in nodes:
        if not active:
            continue
        local = rel(trs)
        for comp in saber.components(go):
            cid = comp["__class_id"]
            if cid not in (CLASS_MESHRENDERER, CLASS_SKINNEDMESHRENDERER):
                continue
            if not comp.get("m_Enabled", 1):
                continue
            if cid == CLASS_MESHRENDERER:
                mf = next((c for c in saber.components(go) if c["__class_id"] == CLASS_MESHFILTER), None)
                if mf is None:
                    continue
                data = mesh_data(saber, mf, mf.get("m_Mesh"))
            else:
                data = mesh_data(saber, comp, comp.get("m_Mesh"))
            if data is None:
                continue
            pos, nrm, uv, subs = data
            pos = [to_saber(local.point(p)) for p in pos]
            nrm = [to_saber(local.normal(n)) for n in nrm]
            for index, mat_pptr in enumerate(comp.get("m_Materials", [])):
                if index >= len(subs):
                    break
                mat = saber.deref(comp, mat_pptr)
                if mat is None:
                    continue
                key = (id(mat["__file"]), mat["__path_id"])
                if key not in materials:
                    materials[key] = material_entry(saber, mat, textures)
                entry = materials[key]
                if entry is None:
                    continue
                mesh = store.add(pos, nrm, uv, subs[index])
                if mesh is None:
                    continue
                parts.append(dict(mesh, material=entry, name="{}/{}".format(go["m_Name"], mat.get("m_Name", ""))))

    trails = []
    for go, trs, active in nodes:
        for trail in saber.behaviours(go, "CustomTrail"):
            start = saber.deref(trail, trail.get("PointStart"))
            end = saber.deref(trail, trail.get("PointEnd"))
            if start is None or end is None:
                continue

            def point_of(tr):
                tgo = saber.deref(tr, tr["m_GameObject"])
                for g, t, _ in nodes:
                    if g["__path_id"] == tgo["__path_id"]:
                        return to_saber(rel(t).point((0.0, 0.0, 0.0)))
                return None

            ps, pe = point_of(start), point_of(end)
            if ps is None or pe is None:
                continue
            trail_mat = saber.deref(trail, trail.get("TrailMaterial"))
            mat_saber_color = False
            if trail_mat is not None:
                floats, _, _ = mat_props(trail_mat)
                keywords = set((trail_mat.get("m_ShaderKeywords") or "").split())
                mat_saber_color = uses_saber_color(floats, keywords)
            # CustomSabers ColorType: 0 left saber, 1 right saber, 2 custom color (TrailColor).
            color_type = int(trail.get("colorType", 2))
            trails.append({
                "start": [round(x, 5) for x in ps],
                "end": [round(x, 5) for x in pe],
                # CustomSabersLite: Length in frames at 30 Hz.
                "duration": round(max(1, int(trail.get("Length", 20))) / 30.0, 4),
                "color_type": color_type if not mat_saber_color else -1,
                "color": linear4(color4(trail.get("TrailColor"))),
                "multiplier": linear4(color4(trail.get("MultiplierColor"))),
            })
    return {"parts": parts, "trails": trails}


def export_cover(saber, descriptor, out_dir):
    """SaberDescriptor.CoverImage (a Texture2D, or a Sprite in newer saber versions) as cover.png,
    None if there is none."""
    if descriptor is None:
        return None
    pptr = descriptor.get("CoverImage") or descriptor.get("coverImage")
    if not pptr or not pptr.get("m_PathID"):
        return None
    obj = saber.deref(descriptor, pptr)
    if obj is None:
        return None
    try:
        from bs_env_import import _texture_rgba_image, _sprite_render_data  # noqa: E402 (needs Pillow)
        from PIL import Image
    except ImportError:
        return None
    if obj.get("__class_id") == CLASS_TEXTURE2D:
        img = _texture_rgba_image(saber.env, obj)
        if img is None:
            return None
        img = img.transpose(Image.FLIP_TOP_BOTTOM)  # Unity rows start at the bottom.
    elif obj.get("__class_id") == CLASS_SPRITE:
        rd = _sprite_render_data(obj)
        if rd is None:
            return None
        tex, rect, _ = rd
        img = _texture_rgba_image(saber.env, tex)
        if img is None:
            return None
        x0, y0 = int(round(rect["x"])), int(round(rect["y"]))
        w, h = int(round(rect["width"])), int(round(rect["height"]))
        img = img.crop((x0, y0, x0 + w, y0 + h)).transpose(Image.FLIP_TOP_BOTTOM)
    else:
        return None
    w, h = img.size
    scale = max(w, h) / COVER_SIZE
    if scale > 1.0:
        img = img.resize((max(1, int(w / scale)), max(1, int(h / scale))))
    img.save(os.path.join(out_dir, "cover.png"))
    return "cover.png"


def safe_name(name):
    name = re.sub(r"[^\w .-]+", "", name, flags=re.UNICODE).strip(" .")
    return name or "saber"


def import_saber(path, env_dir):
    saber = Saber(path)
    descriptor = None
    for d in saber.behaviours(saber.root, "SaberDescriptor"):
        descriptor = d
        break
    file_stem = os.path.splitext(os.path.basename(path))[0]
    name = (descriptor or {}).get("SaberName") or file_stem
    author = (descriptor or {}).get("AuthorName") or ""

    out_dir = os.path.join(env_dir, SABERS_DIR, safe_name(file_stem))
    os.makedirs(out_dir, exist_ok=True)
    for f in os.listdir(out_dir):
        if f.endswith(".png") or f in ("saber.json", "saber.bin"):
            os.remove(os.path.join(out_dir, f))

    store = MeshStore()
    textures = TextureStore(saber, out_dir)
    materials = {}
    sides = []
    for side in ("LeftSaber", "RightSaber"):
        go = saber.child(saber.root, side)
        sides.append(export_side(saber, go, store, textures, materials) if go is not None else {"parts": [], "trails": []})

    cover = export_cover(saber, descriptor, out_dir)

    with open(os.path.join(out_dir, "saber.bin"), "wb") as f:
        f.write(store.vertices)
        f.write(store.indices)
    info = {
        "format": PACK_FORMAT,
        "name": name,
        "author": author,
        "cover": cover,
        "vertex_count": store.vertex_count,
        "index_count": store.index_count,
        "sabers": sides,
    }
    with open(os.path.join(out_dir, "saber.json"), "w", encoding="utf-8") as f:
        json.dump(info, f, ensure_ascii=False, indent=1)

    approx = sorted({p["material"]["mode"] for s in sides for p in s["parts"]})
    print("  {} ({}): {} parts, {} trails, {} vertices, modes {}".format(
        name, author or "?", sum(len(s["parts"]) for s in sides), sum(len(s["trails"]) for s in sides), store.vertex_count, approx))
    return out_dir


def main():
    ap = argparse.ArgumentParser(description="Import custom sabers (.saber) for rsaber (personal use only).")
    ap.add_argument("source", help=".saber file or folder with .saber files")
    ap.add_argument("env_dir", nargs="?", default="environments", help="rsaber environments directory (default: environments)")
    args = ap.parse_args()

    files = []
    if os.path.isdir(args.source):
        for f in sorted(os.listdir(args.source)):
            if f.lower().endswith(".saber"):
                files.append(os.path.join(args.source, f))
    else:
        files.append(args.source)

    done = 0
    for path in files:
        print("Importing {} ...".format(os.path.basename(path)))
        try:
            import_saber(path, args.env_dir)
            done += 1
        except Exception as e:
            print("  Failed: {}".format(e))
    print("Done: {} of {} sabers imported to {}".format(done, len(files), os.path.join(os.path.abspath(args.env_dir), SABERS_DIR)))


if __name__ == "__main__":
    main()
