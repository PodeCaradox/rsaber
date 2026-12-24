#!/usr/bin/env python3
# Rough GPU cost estimate of the imported environment packs (one eye, player head at the
# origin, 1.7 m, looking forward), see README.md. Usage: envcost.py <environments dir> <rast binary>
import json, os, struct, subprocess, sys
import numpy as np

ENV_DIR, RAST = sys.argv[1], sys.argv[2]
VERTEX_SIZE = 24
HEAD = np.array([0.0, 0.0, 1.7], np.float32)

# Opaque categories first.
CATS = ["lit", "lit+probe", "phong", "rings", "crowd", "glowmesh", "tubeglow", "tubecore", "texmesh", "bars", "sprites", "rectglow", "particles", "smoke", "fire", "lightning"]
CAT = {name: index for index, name in enumerate(CATS)}
OPAQUE = range(0, 5)
BLEND = range(5, len(CATS))
EVENT = (CAT["fire"], CAT["lightning"]) # Only while the song starts them

# Weights: SPIR-V instructions + 15 per texture sample, 1 = lit surface with fog (weights.py).
# Blended fragments: + 0.1 for the read-modify-write.
BLEND_COST = 0.1
W_GLOWMESH, W_TUBEGLOW, W_TUBECORE, W_TEXMESH, W_RAIN = 0.19, 0.62, 0.21, 1.35, 0.49
W_BAR, W_RECT, W_POINT, W_SMOKE, W_RING, W_FIRE, W_LIGHTNING, W_BG = 0.31, 0.43, 0.65, 0.24, 0.19, 0.46, 0.29, 0.25
W_SPRITE = 0.3


def quat_rot(q, v):
    x, y, z, w = q
    qv = np.array([x, y, z], np.float32)
    t = 2.0 * np.cross(qv, v)
    return v + w * t + np.cross(qv, t)


def quat_mul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return [aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx, aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]


def to_cam(p):
    d = p - HEAD
    return np.stack([d[..., 0], d[..., 2], d[..., 1]], -1)


def mesh_tris(pack, verts, idx, mesh_i):
    m = pack["meshes"][mesh_i]
    i = idx[m["index_start"]:m["index_start"] + m["index_count"]].astype(np.int64) + m["vertex_start"]
    return verts[i].reshape(-1, 3, 3)


def place(tris, scale, rot, pos):
    v = tris.reshape(-1, 3) * np.array(scale, np.float32)
    v = quat_rot(rot, v) + np.array(pos, np.float32)
    return v.reshape(-1, 3, 3)


# Weight of the shader variant of a surface (EnvLitParam::get_variant()).
def surface_weight(mat):
    if mat is None:
        return W_GLOWMESH
    w = 1.0 if mat.get("fog") else 0.59
    if mat.get("lightmap"): w += 0.44
    if mat.get("probe"): w += 0.64 + (0.15 if mat.get("box") else 0.0)
    if mat.get("vertex_ms"): w += 0.02
    if mat.get("dirt"): w += 0.29
    if mat.get("detail"): w += 0.31
    if mat.get("antiflicker"): w += 0.14
    if mat.get("light2"): w += 0.08
    if mat.get("spectrogram"): w += 0.0 if mat["spectrogram"].get("displace") else -0.30
    e = mat.get("emission")
    if e:
        w += {1: 0.44, 2: 0.16, 3: 0.57}.get(e.get("mode"), 0.0)
        if e.get("distortion"): w += 0.27
        if e.get("mask"): w += 0.32
        if e.get("mask2"): w += 0.29
        if e.get("gradient"): w += 0.28
        if e.get("flipbook"): w += 0.50
    return w


# 2: back faces culled (EnvMeshData: _Cull Back and not mirrored), 0: both sides.
def cull_code(mat, scale):
    return 2 if mat and mat.get("cull", 0) == 2 and scale[0] * scale[1] * scale[2] > 0 else 0


def quad(center, u, v):
    a, b, c, d = center - u - v, center + u - v, center + u + v, center - u + v
    return np.array([[a, b, c], [a, c, d]], np.float32)


# Quad facing the eye.
def facing_quad(center, half_w, half_h):
    d = HEAD - center
    n = np.linalg.norm(d)
    if n < 1e-3:
        return None
    side = np.cross(d / n, np.array([0, 0, 1], np.float32))
    side = side / max(np.linalg.norm(side), 1e-6)
    return quad(center, side * half_w, np.cross(side, d / n) * half_h)


# Renderers and tubes which are off before the first event (event_switches, keyword sets).
def hidden_objects(pack):
    renderers, tubes = set(), set()

    def walk(o):
        if isinstance(o, dict):
            if o.get("active") is False and ("renderers" in o or "tubes" in o):
                renderers.update(o.get("renderers", []))
                tubes.update(o.get("tubes", []))
            for v in o.values():
                walk(v)
        elif isinstance(o, list) and o and isinstance(o[0], (dict, list)):
            for v in o:
                walk(v)
    walk(pack.get("event_switches", []))
    return renderers, tubes


def billboard_quad(start, end, half_w):
    axis = end - start
    mid = (start + end) * 0.5
    to_eye = HEAD - mid
    side = np.cross(axis, to_eye)
    n = np.linalg.norm(side)
    if n < 1e-6:
        return None
    side = side / n * half_w
    a, b, c, d = start - side, start + side, end + side, end - side
    return np.array([[a, b, c], [a, c, d]], np.float32)


# Zero rows at the start, end of each glow texture ("RTX1": width, height, mips, R8), like
# glow_tex_trims() of envglow.rs (only mip 0 here): these parts of the caps are not drawn.
def glow_trims(path, count):
    if not count or not os.path.exists(path):
        return []
    data = open(path, "rb").read()
    width, height, _ = struct.unpack("<III", data[4:16])
    tex = np.frombuffer(data, np.uint8, width * height, 16).reshape(height, width)
    rows = height // count
    trims = []
    for i in range(count):
        used = np.where(tex[i * rows:(i + 1) * rows].max(1) > 0)[0]
        trims.append((max(used[0] - 0.5, 0.0) / rows, max(rows - used[-1] - 1.5, 0.0) / rows) if len(used) else (0.0, 0.0))
    return trims


def analyse(name):
    d = os.path.join(ENV_DIR, name)
    pack = json.load(open(os.path.join(d, "env.json")))
    data = open(os.path.join(d, "env.bin"), "rb").read()
    vc, ic = pack["vertex_count"], pack["index_count"]
    verts = np.frombuffer(data, np.float32, vc * 6).reshape(vc, 6)[:, :3] if vc else np.zeros((0, 3), np.float32)
    idx = np.frombuffer(data, np.uint16, ic, vc * VERTEX_SIZE) if ic else np.zeros(0, np.uint16)

    trims = glow_trims(os.path.join(d, "glow.tex"), pack.get("glow_texture_count", 0))

    # Rest pose of the animated nodes (runtime.rs: world = parent.then(pre).then(local)).
    def then(a, b):
        sa, ra, pa = a
        sb, rb, pb = b
        return (sa * sb, quat_mul(ra, rb), pa + quat_rot(ra, sa * pb))
    world = []
    for n in pack.get("anim_nodes", []):
        par = world[n["parent"]] if n["parent"] >= 0 else (np.ones(3, np.float32), [0, 0, 0, 1], np.zeros(3, np.float32))
        pre = (np.array(n["pre_scale"], np.float32), n["pre_rot"], np.array(n["pre_pos"], np.float32))
        loc = (np.array(n["scale"], np.float32), n["rot"], np.array(n["pos"], np.float32))
        world.append(then(then(par, pre), loc))

    def xf(obj):
        t = (np.array(obj["scale"] if "scale" in obj else [1, 1, 1], np.float32), obj["rot"], np.array(obj["pos"], np.float32))
        a = obj.get("anim", -1)
        if a is not None and 0 <= a < len(world):
            t = then(world[a], t)
        return t

    recs = []  # (tris world, blended, cat, weight)
    draws = [0] * len(CATS)
    tri_counts = [0] * len(CATS)

    def add(tris, blended, name, weight):
        if tris is None:
            return
        cat = CAT[name]
        recs.append((tris, blended, cat, weight + (BLEND_COST if blended == 1 else 0.0)))
        draws[cat] += 1
        tri_counts[cat] += len(tris)

    hidden_renderers, hidden_tubes = hidden_objects(pack)
    has_mesh = bool(pack["meshes"])

    for index, r in enumerate(pack["renderers"]):
        if not has_mesh or index in hidden_renderers:
            continue
        sc, ro, po = xf(r)
        light, tm, mat = r.get("lightning"), r.get("texmesh"), r.get("mat")
        if light:
            # Strip from the object to the target.
            side = quat_rot(ro, np.array([0, 0, light["extrude"]], np.float32))
            end = np.array(light["target"], np.float32)
            add(np.array([[po - side, po + side, end + side], [po - side, end + side, end - side]], np.float32), 1, "lightning", W_LIGHTNING)
            continue
        tris = place(mesh_tris(pack, verts, idx, r["mesh"]), sc, ro, po)
        if r.get("spectro"):
            add(tris, 1, "bars", W_BAR)
        elif tm:
            if tm["kind"] == 2:
                add(tris, 0, "crowd", W_TEXMESH)
            else:
                add(tris, 1, "texmesh", W_RAIN if tm["kind"] == 3 else W_TEXMESH)
        elif r.get("emissive"):
            add(tris, 1, "glowmesh", W_GLOWMESH)
        elif mat is None:
            add(tris, 0, "phong", W_GLOWMESH)
        else:
            add(tris, cull_code(mat, sc), "lit+probe" if mat.get("probe") else "lit", surface_weight(mat))

    def add_tube(t, tro, pos):
        if not t.get("mesh", True):
            return
        axis = quat_rot(tro, np.array([0, 0, 1], np.float32))
        core = billboard_quad(pos, pos + axis * t["length"], t["width"] * 0.5)
        g = t.get("baked_glow")
        if g:
            center = g.get("center", 0.0)
            cap = g["half_width"] * 2.0
            trim = trims[g["tex"]] if g["tex"] < len(trims) else (0.0, 0.0)
            cap_uv = max(g.get("cap_uv", 0.36), 1e-4)
            t0, t1 = (min(value / cap_uv, 1.0) for value in trim)
            s = pos + axis * (-center * g["length"] - cap * 0.5 + cap * 0.5 * t0)
            e = pos + axis * ((1.0 - center) * g["length"] + cap * 0.5 - cap * 0.5 * t1)
            half_width = g["half_width"] * max(g.get("width_start", 1.0), g.get("width_end", 1.0))
            if g.get("billboard"):
                add(billboard_quad(s, e, half_width), 1, "tubeglow", W_TUBEGLOW)
            else:
                add(quad((s + e) * 0.5, quat_rot(tro, np.array([half_width, 0, 0], np.float32)), (e - s) * 0.5), 1, "tubeglow", W_TUBEGLOW)
            if t.get("core", True):
                add(core, 1, "tubecore", W_TUBECORE)
        else:
            gr = t["width"] * 0.5 * 3.0 + (0.12 if t.get("thin") else 0.06)
            add(billboard_quad(pos, pos + axis * t["length"], gr), 1, "tubecore", W_TUBECORE)

    for rs in pack.get("rings", []):
        for i in range(rs["count"]):
            z = rs["offset_z"] + i * rs["init_step"]
            base = np.array(rs["base_pos"], np.float32) + quat_rot(rs["base_rot"], np.array([0, z, 0], np.float32))
            for m in rs.get("meshes", []):
                tris = place(mesh_tris(pack, verts, idx, m["mesh"]), m["scale"], quat_mul(rs["base_rot"], m["rot"]), base + quat_rot(rs["base_rot"], np.array(m["pos"], np.float32)))
                add(tris, cull_code(m.get("mat"), m["scale"]), "rings", surface_weight(m.get("mat")))
            for t in rs.get("tubes", []):
                add_tube(t, quat_mul(rs["base_rot"], t["rot"]), base + quat_rot(rs["base_rot"], np.array(t["pos"], np.float32)))

    for index, t in enumerate(pack["tubes"]):
        if index not in hidden_tubes:
            _, tro, pos = xf(t)
            add_tube(t, tro, pos)

    for s in pack.get("sprite_lights", []):
        if s.get("hit"):
            continue # Only where a laser hits something
        _, ro, po = xf(s)
        u = quat_rot(ro, np.array([s["size"][0] * 0.5, 0, 0], np.float32))
        v = quat_rot(ro, np.array([0, 0, s["size"][1] * 0.5], np.float32))
        add(quad(po + u * (1.0 - 2.0 * s["pivot"][0]) + v * (1.0 - 2.0 * s["pivot"][1]), u, v), 1, "sprites", W_SPRITE)

    for g in pack.get("rect_glows", []):
        # Frame of 8 quads, the middle is not drawn.
        po, e = np.array(g["pos"], np.float32), g["half_edge"]
        axis = lambda x, z: quat_rot(g["rot"], np.array([x, 0, z], np.float32))
        hx, hz = g["half_size"]
        for sign in (-1.0, 1.0):
            add(quad(po + axis(0, sign * hz), axis(hx + e, 0), axis(0, e)), 1, "rectglow", W_RECT)
            add(quad(po + axis(sign * hx, 0), axis(e, 0), axis(0, hz - e)), 1, "rectglow", W_RECT)

    for sp in pack.get("unlit_spectrograms", []):
        for q in sp["quads"]:
            # Half of the possible height.
            u, v = np.array(q[3:6], np.float32) * 0.5, np.array(q[6:9], np.float32) * 0.25
            add(quad(np.array(q[0:3], np.float32) + v, u, v), 1, "bars", W_SPRITE)

    # Particles: deterministic random positions in the shape, moved for a random age.
    rng = np.random.default_rng(1)

    def particles(p, textured):
        n = int(min(p["max"], p["rate"] * (p["life"][0] + p["life"][1]) * 0.5))
        m = np.array(p["matrix"], np.float32).reshape(3, 4)
        for _ in range(n):
            if p.get("shape") in ("box", "rect"):
                local = rng.uniform(-0.5, 0.5, 3)
                if p["shape"] == "rect":
                    local[2] = 0.0
                direction = np.array([0.0, 0.0, 1.0])
            else:
                direction = rng.normal(size=3)
                direction /= max(np.linalg.norm(direction), 1e-6)
                if p.get("hemisphere") or p.get("shape") == "hemisphere":
                    direction[2] = abs(direction[2])
                local = direction * p["radius"] * (1.0 - p["thickness"] * (1.0 - rng.uniform() ** (1 / 3)))
            age = rng.uniform() * rng.uniform(*sorted(p["life"]))
            pos = m[:, :3] @ local + m[:, 3]
            if p.get("follow_camera"):
                pos = pos + HEAD
            axis = m[:, :3] @ direction
            pos = pos + axis / max(np.linalg.norm(axis), 1e-6) * rng.uniform(*sorted(p["speed"])) * age
            velocity = p.get("velocity")
            if velocity:
                v = rng.uniform(np.minimum(*velocity), np.maximum(*velocity))
                pos = pos + (v if p.get("velocity_world") else np.array(p["axes"], np.float32).reshape(3, 3) @ v) * age
            half = rng.uniform(*sorted(p["size"])) * 0.5
            pos = pos.astype(np.float32)
            if textured and p["align"] == "local":
                add(quad(pos, quat_rot(p["rot"], np.array([p["quad"][0] * half, 0, 0], np.float32)), quat_rot(p["rot"], np.array([0, 0, p["quad"][1] * half], np.float32))), 1, "particles", W_SPRITE)
            else:
                w, h = p["quad"] if textured else (1.0, 1.0)
                if textured and p.get("max_size", 0.0) > 0.0:
                    limit = p["max_size"] * np.linalg.norm(pos - HEAD) * 1.19 # tan(50 deg)
                    half = min(half, limit / max(w, h))
                add(facing_quad(pos, half * w, half * h), 1, "particles", W_SPRITE if textured else W_POINT)

    for p in pack.get("particles", []):
        particles(p, False)
    for p in pack.get("tex_particles", []):
        particles(p, True)

    for fire in pack.get("fires", []):
        for r in fire["renderers"]:
            sc, ro, po = xf(r)
            add(place(mesh_tris(pack, verts, idx, r["mesh"]), sc, ro, po), 1, "fire", W_FIRE)

    if name == "MenuEnvironment":
        # Smoke: 2.5 cubes of 24.5 m on average around the origin (p_menusmoke.wgsl), counted as 5
        # with half the weight, and the fog ring (p_fogring.wgsl).
        for i in range(5):
            a = i * 0.7
            c, si = np.cos(a), np.sin(a)
            x, y, z = (np.array(v, np.float32) * 12.25 for v in ([c, 0, si], [0, 1, 0], [-si, 0, c]))
            for n, u, v in ((x, y, z), (y, z, x), (z, x, y)):
                add(quad(n, u, v), 1, "smoke", (W_SMOKE + BLEND_COST) * 0.5 - BLEND_COST)
                add(quad(-n, u, v), 1, "smoke", (W_SMOKE + BLEND_COST) * 0.5 - BLEND_COST)
        for i in range(32):
            a0, a1 = 2 * np.pi * i / 32, 2 * np.pi * (i + 1) / 32
            p0, p1 = (np.array([8 * np.sin(a), 8 * np.cos(a), -2.0], np.float32) for a in (a0, a1))
            up = np.array([0, 0, 5.0191], np.float32)
            add(np.array([[p0, p1, p1 + up], [p0, p1 + up, p0 + up]], np.float32), 1, "smoke", W_RING)

    # rast input
    n = sum(len(t) for t, _, _, _ in recs)
    buf = bytearray(struct.pack("<i", n))
    for tris, blended, cat, w in recs:
        cam = to_cam(tris.astype(np.float32)).reshape(-1, 9).astype(np.float32)
        rec = np.zeros(len(cam), dtype=[("v", "<f4", 9), ("b", "<i4"), ("c", "<i4"), ("w", "<f4")])
        rec["v"] = cam
        rec["b"] = blended
        rec["c"] = cat
        rec["w"] = w
        buf += rec.tobytes()
    out = subprocess.run([RAST, "100", os.environ.get("CULL", "1")], input=bytes(buf), capture_output=True, check=True).stdout.decode()
    rows = {}
    for line in out.split("\n"):
        if line.strip():
            c, a, v, b, cost = line.split()
            rows[int(c)] = (float(a), float(v), float(b), float(cost))
    return pack, rows, draws, tri_counts


def main():
    names = sorted(n for n in os.listdir(ENV_DIR) if n.endswith("Environment"))
    results = []
    for name in names:
        pack, rows, draws, tris = analyse(name)
        opaque_vis = sum(rows[c][1] for c in OPAQUE)
        opaque_all = sum(rows[c][0] for c in OPAQUE)
        blend = sum(rows[c][2] for c in BLEND if c not in EVENT)
        event = sum(rows[c][3] for c in EVENT)
        cost = sum(rows[c][3] for c in range(len(CATS))) - event
        cost += max(0.0, 1.0 - opaque_vis) * W_BG # Background: only where nothing opaque is
        results.append((cost + event, cost, name, opaque_vis, opaque_all, blend, rows, sum(draws), sum(tris)))
    results.sort(reverse=True)
    print("rank env                          max  base | opaque: vis  all | blended | inst    tris | largest parts of the cost")
    for i, (cost_max, cost, name, ov, oa, bl, rows, dr, tr) in enumerate(results):
        parts = sorted(((rows[c][3], CATS[c]) for c in range(len(CATS))), reverse=True)[:5]
        text = ", ".join("%s %.2f" % (part, value) for value, part in parts if value >= 0.01)
        print("%2d %-28s %5.2f %5.2f |      %5.2f %5.2f |   %5.2f | %4d %7d | %s" % (i + 1, name, cost_max, cost, ov, oa, bl, dr, tr, text))


main()
