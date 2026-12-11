#!/usr/bin/env python3
# Rough GPU cost estimate of the imported environment packs (one eye, player head at the
# origin, 1.7 m, looking forward), see rast.c. Usage: envcost.py <environments dir> <rast binary>
import json, os, struct, subprocess, sys
import numpy as np

ENV_DIR, RAST = sys.argv[1], sys.argv[2]
VERTEX_SIZE = 24
HEAD = np.array([0.0, 0.0, 1.7], np.float32)

CATS = ["lit", "lit+probe", "phong", "rings", "glowmesh", "tubeglow", "tubecore"]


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


def surface_weight(mat):
    if mat is None:
        return 1.0
    w = 1.0
    if mat.get("lightmap"): w += 0.4
    if mat.get("probe"): w += 0.6
    if mat.get("box"): w += 0.4
    if mat.get("emission"): w += 0.2
    if mat.get("dirt"): w += 0.2
    if mat.get("fog"): w += 0.2
    return w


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


def analyse(name):
    d = os.path.join(ENV_DIR, name)
    pack = json.load(open(os.path.join(d, "env.json")))
    data = open(os.path.join(d, "env.bin"), "rb").read()
    vc, ic = pack["vertex_count"], pack["index_count"]
    verts = np.frombuffer(data, np.float32, vc * 6).reshape(vc, 6)[:, :3] if vc else np.zeros((0, 3), np.float32)
    idx = np.frombuffer(data, np.uint16, ic, vc * VERTEX_SIZE) if ic else np.zeros(0, np.uint16)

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

    def add(tris, blended, cat, weight):
        recs.append((tris, blended, cat, weight))
        draws[cat] += 1
        tri_counts[cat] += len(tris)

    for r in pack["renderers"]:
        if not pack["meshes"]:
            break
        sc, ro, po = xf(r)
        tris = place(mesh_tris(pack, verts, idx, r["mesh"]), sc, ro, po)
        mat = r.get("mat")
        if r.get("emissive"):
            add(tris, 1, 4, 0.6)
        elif mat is None:
            add(tris, 0, 2, 1.0)
        else:
            add(tris, 2 if ("probe" in mat and sc[0] * sc[1] * sc[2] > 0) else 0, 1 if mat.get("probe") else 0, surface_weight(mat))

    for rs in pack.get("rings", []):
        for i in range(rs["count"]):
            z = rs["offset_z"] + i * rs["init_step"]
            base = np.array(rs["base_pos"], np.float32) + quat_rot(rs["base_rot"], np.array([0, z, 0], np.float32))
            for m in rs["meshes"]:
                tris = place(mesh_tris(pack, verts, idx, m["mesh"]), m["scale"], quat_mul(rs["base_rot"], m["rot"]), base + quat_rot(rs["base_rot"], np.array(m["pos"], np.float32)))
                sc = m["scale"]
                add(tris, 2 if (m.get("mat") and "probe" in m["mat"] and sc[0] * sc[1] * sc[2] > 0) else 0, 3, surface_weight(m.get("mat")))
            for t in rs.get("tubes", []):
                pass

    for t in pack["tubes"]:
        tsc, tro, pos = xf(t)
        axis = quat_rot(tro, np.array([0, 0, 1], np.float32))
        g = t.get("baked_glow")
        if g:
            center = g.get("center", 0.0)
            cap = g["half_width"] * 2.0
            s = pos + axis * (-center * g["length"] - cap * 0.5)
            e = pos + axis * ((1.0 - center) * g["length"] + cap * 0.5)
            q = billboard_quad(s, e, g["half_width"] * max(g["width_start"], g["width_end"]))
            if q is not None:
                add(q, 1, 5, 0.5)
            # core of the tube
            q = billboard_quad(pos, pos + axis * t["length"], t["width"] * 0.5)
            if q is not None:
                add(q, 1, 6, 0.3)
        else:
            gr = t["width"] * 0.5 * 3.0 + (0.12 if t["thin"] else 0.06)
            q = billboard_quad(pos, pos + axis * t["length"], gr)
            if q is not None:
                add(q, 1, 6, 0.3)

    # rast input
    n = sum(len(t) for t, _, _, _ in recs)
    buf = bytearray(struct.pack("<i", n))
    for tris, blended, cat, w in recs:
        cam = to_cam(tris.astype(np.float32)).reshape(-1, 9).astype(np.float32)
        extra = np.zeros((len(cam), 3), np.float32)
        rec = np.zeros(len(cam), dtype=[("v", "<f4", 9), ("b", "<i4"), ("c", "<i4"), ("w", "<f4")])
        rec["v"] = cam
        rec["b"] = blended
        rec["c"] = cat
        rec["w"] = w
        buf += rec.tobytes()
    out = subprocess.run([RAST, "100", os.environ.get("CULL","0")], input=bytes(buf), capture_output=True, check=True).stdout.decode()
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
        try:
            pack, rows, draws, tris = analyse(name)
        except Exception as e:
            print(name, "error", e, file=sys.stderr)
            continue
        opaque_vis = sum(rows[c][1] for c in (0, 1, 2, 3))
        opaque_all = sum(rows[c][0] for c in (0, 1, 2, 3))
        blend = sum(rows[c][2] for c in (4, 5, 6))
        cost = sum(rows[c][3] for c in range(len(CATS)))
        # background: drawn where nothing opaque is (after bs-scene)
        bg = max(0.0, 1.0 - opaque_vis)
        cost += bg * 0.3
        results.append((cost, name, opaque_vis, opaque_all, blend, rows, sum(draws), sum(tris), draws, len(pack["tubes"]), sum(p.get("max", 0) for p in pack.get("particles", []))))
    results.sort(reverse=True)
    print("rank env cost opaque_vis opaque_all blended draws tris tubes particles_max | blended per cat glowmesh/tubeglow/tubecore | lit+probe vis")
    for i, (cost, name, ov, oa, bl, rows, dr, tr, draws, tubes, pmax) in enumerate(results):
        print("%2d %-28s %5.2f %5.2f %5.2f %5.2f %5d %7d %5d %5d | %4.2f %4.2f %4.2f | %4.2f" % (i + 1, name, cost, ov, oa, bl, dr, tr, tubes, pmax, rows[4][2], rows[5][2], rows[6][2], rows[1][1]))


main()
