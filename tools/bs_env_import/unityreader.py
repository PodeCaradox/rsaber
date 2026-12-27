"""Minimal, dependency-free reader for Unity asset bundles (UnityFS) and
serialized files with embedded type trees.

Only what is needed to read Beat Saber environment scenes is implemented:
- UnityFS bundles with LZ4/LZ4HC/LZMA/uncompressed blocks,
- serialized files version >= 17 with type trees,
- generic type-tree driven object deserialization,
- mesh vertex/index decoding (uncompressed meshes).

This file contains no game data. It is used by bs_env_import.py to read the
environment assets from the user's own Beat Saber installation.
"""

import io
import lzma
import os
import struct

# --- LZ4 -------------------------------------------------------------------

def lz4_block_decompress(src, uncompressed_size):
    dst = bytearray()
    i = 0
    n = len(src)

    while i < n:
        token = src[i]
        i += 1

        lit = token >> 4
        if lit == 15:
            while True:
                b = src[i]
                i += 1
                lit += b
                if b != 255:
                    break

        dst += src[i:i + lit]
        i += lit

        if i >= n:
            break

        off = src[i] | (src[i + 1] << 8)
        i += 2

        ml = token & 15
        if ml == 15:
            while True:
                b = src[i]
                i += 1
                ml += b
                if b != 255:
                    break
        ml += 4

        start = len(dst) - off
        if off >= ml:
            dst += dst[start:start + ml]
        else:
            pattern = dst[start:]
            dst += (pattern * (ml // off + 1))[:ml]

    if len(dst) != uncompressed_size:
        raise ValueError("LZ4 size mismatch: {} != {}".format(len(dst), uncompressed_size))

    return bytes(dst)


def decompress_block(data, flags, uncompressed_size):
    comp = flags & 0x3F
    if comp == 0:
        return data
    if comp == 1:
        # Unity LZMA: 5 byte props + raw stream.
        props = data[:5]
        lc = props[0] % 9
        rem = props[0] // 9
        lp = rem % 5
        pb = rem // 5
        dict_size = struct.unpack("<I", props[1:5])[0]
        filt = [{"id": lzma.FILTER_LZMA1, "lc": lc, "lp": lp, "pb": pb, "dict_size": dict_size}]
        dec = lzma.LZMADecompressor(format=lzma.FORMAT_RAW, filters=filt)
        return dec.decompress(data[5:], uncompressed_size)
    if comp in (2, 3):
        return lz4_block_decompress(data, uncompressed_size)
    raise ValueError("Unsupported compression: {}".format(comp))


# --- Binary reader -----------------------------------------------------------

class Reader:
    def __init__(self, data, pos=0, big_endian=True):
        self.data = data
        self.pos = pos
        self.set_endian(big_endian)

    def set_endian(self, big_endian):
        self.e = ">" if big_endian else "<"

    def unpack(self, fmt):
        fmt = self.e + fmt
        size = struct.calcsize(fmt)
        v = struct.unpack_from(fmt, self.data, self.pos)
        self.pos += size
        return v

    def u8(self):
        v = self.data[self.pos]
        self.pos += 1
        return v

    def bool(self):
        return self.u8() != 0

    def i16(self):
        return self.unpack("h")[0]

    def u16(self):
        return self.unpack("H")[0]

    def i32(self):
        return self.unpack("i")[0]

    def u32(self):
        return self.unpack("I")[0]

    def i64(self):
        return self.unpack("q")[0]

    def u64(self):
        return self.unpack("Q")[0]

    def f32(self):
        return self.unpack("f")[0]

    def bytes(self, n):
        v = self.data[self.pos:self.pos + n]
        if len(v) != n:
            raise EOFError("Unexpected end of data")
        self.pos += n
        return v

    def cstr(self):
        end = self.data.index(b"\0", self.pos)
        v = self.data[self.pos:end].decode("utf-8", "replace")
        self.pos = end + 1
        return v

    def align(self, n=4):
        self.pos = (self.pos + n - 1) // n * n


# --- UnityFS bundle ----------------------------------------------------------

class BundleFile:
    def __init__(self, path):
        self.path = path
        with open(path, "rb") as f:
            data = f.read()

        r = Reader(data)
        sig = r.cstr()
        if sig != "UnityFS":
            raise ValueError("Not a UnityFS bundle: {}".format(sig))

        self.format = r.u32()
        self.unity_version = r.cstr()
        self.unity_revision = r.cstr()
        _size = r.i64()
        comp_info_size = r.u32()
        uncomp_info_size = r.u32()
        flags = r.u32()

        if self.format >= 7:
            r.align(16)

        if flags & 0x80:  # Blocks info at the end.
            info_pos = len(data) - comp_info_size
            info_data = data[info_pos:info_pos + comp_info_size]
        else:
            info_data = r.bytes(comp_info_size)

        info = decompress_block(info_data, flags, uncomp_info_size)
        ir = Reader(info)
        ir.bytes(16)  # uncompressedDataHash
        blocks = []
        for _ in range(ir.i32()):
            usize = ir.u32()
            csize = ir.u32()
            bflags = ir.u16()
            blocks.append((usize, csize, bflags))

        nodes = []
        for _ in range(ir.i32()):
            offset = ir.i64()
            size = ir.i64()
            nflags = ir.u32()
            path = ir.cstr()
            nodes.append((offset, size, nflags, path))

        if flags & 0x200:  # BlockInfoNeedPaddingAtStart
            r.align(16)

        if flags & 0x80 == 0:
            pass  # Data follows blocks info, r.pos is already there.

        out = bytearray()
        pos = r.pos
        for usize, csize, bflags in blocks:
            out += decompress_block(data[pos:pos + csize], bflags, usize)
            pos += csize

        self.files = {}
        for offset, size, _nflags, path in nodes:
            self.files[path] = bytes(out[offset:offset + size])


# --- Type tree ---------------------------------------------------------------

COMMON_STRINGS = [
    "AABB", "AnimationClip", "AnimationCurve", "AnimationState", "Array", "Base", "BitField", "bitset", "bool", "char",
    "ColorRGBA", "Component", "data", "deque", "double", "dynamic_array", "FastPropertyName", "first", "float", "Font",
    "GameObject", "Generic Mono", "GradientNEW", "GUID", "GUIStyle", "int", "list", "long long", "map", "Matrix4x4f",
    "MdFour", "MonoBehaviour", "MonoScript", "m_ByteSize", "m_Curve", "m_EditorClassIdentifier", "m_EditorHideFlags",
    "m_Enabled", "m_ExtensionPtr", "m_GameObject", "m_Index", "m_IsArray", "m_IsStatic", "m_MetaFlag", "m_Name",
    "m_ObjectHideFlags", "m_PrefabInternal", "m_PrefabParentObject", "m_Script", "m_StaticEditorFlags", "m_Type",
    "m_Version", "Object", "pair", "PPtr<Component>", "PPtr<GameObject>", "PPtr<Material>", "PPtr<MonoBehaviour>",
    "PPtr<MonoScript>", "PPtr<Object>", "PPtr<Prefab>", "PPtr<Sprite>", "PPtr<TextAsset>", "PPtr<Texture>",
    "PPtr<Texture2D>", "PPtr<Transform>", "Prefab", "Quaternionf", "Rectf", "RectInt", "RectOffset", "second", "set",
    "short", "size", "SInt16", "SInt32", "SInt64", "SInt8", "staticvector", "string", "TextAsset", "TextMesh", "Texture",
    "Texture2D", "Transform", "TypelessData", "UInt16", "UInt32", "UInt64", "UInt8", "unsigned int",
    "unsigned long long", "unsigned short", "vector", "Vector2f", "Vector3f", "Vector4f", "m_ScriptingClassIdentifier",
    "Gradient", "Type*", "int2_storage", "int3_storage", "BoundsInt", "m_CorrespondingSourceObject",
    "m_PrefabInstance", "m_PrefabAsset", "FileSize", "Hash128", "RenderingLayerMask",
]


def _build_common():
    table = {}
    off = 0
    for s in COMMON_STRINGS:
        table[off] = s
        off += len(s) + 1
    return table


COMMON = _build_common()

PRIMITIVES = {
    "bool": "?", "char": "b", "SInt8": "b", "UInt8": "B",
    "SInt16": "h", "short": "h", "UInt16": "H", "unsigned short": "H",
    "SInt32": "i", "int": "i", "UInt32": "I", "unsigned int": "I", "Type*": "I",
    "SInt64": "q", "long long": "q", "UInt64": "Q", "unsigned long long": "Q", "FileSize": "Q",
    "float": "f", "double": "d",
}


class TypeNode:
    __slots__ = ("type", "name", "byte_size", "level", "meta_flag", "children")

    def __init__(self, type_, name, byte_size, level, meta_flag):
        self.type = type_
        self.name = name
        self.byte_size = byte_size
        self.level = level
        self.meta_flag = meta_flag
        self.children = []


def read_type_tree_blob(r, version):
    node_count = r.i32()
    str_size = r.i32()
    raw = []
    for _ in range(node_count):
        _ver = r.u16()
        level = r.u8()
        _flags = r.u8()
        type_off = r.u32()
        name_off = r.u32()
        byte_size = r.i32()
        _index = r.i32()
        meta = r.i32()
        if version >= 19:
            r.u64()
        raw.append((level, type_off, name_off, byte_size, meta))
    sbuf = r.bytes(str_size)

    def get_str(off):
        if off & 0x80000000:
            return COMMON.get(off & 0x7FFFFFFF, "?{}".format(off & 0x7FFFFFFF))
        end = sbuf.index(b"\0", off)
        return sbuf[off:end].decode("utf-8", "replace")

    nodes = [TypeNode(get_str(t), get_str(n), b, l, m) for (l, t, n, b, m) in raw]

    # Build hierarchy.
    stack = []
    root = None
    for node in nodes:
        while stack and stack[-1].level >= node.level:
            stack.pop()
        if stack:
            stack[-1].children.append(node)
        else:
            root = node
        stack.append(node)

    return root


class SerializedType:
    def __init__(self):
        self.class_id = 0
        self.script_type_index = -1
        self.tree = None
        self.class_name = None  # For ref types ([SerializeReference]): class, namespace, assembly.
        self.namespace = None
        self.assembly = None


class ObjectInfo:
    __slots__ = ("path_id", "byte_start", "byte_size", "type", "class_id")


class SerializedFile:
    def __init__(self, name, data, env):
        self.name = name
        self.data = data
        self.env = env

        r = Reader(data)
        _meta_size = r.u32()
        _file_size = r.u32()
        self.version = r.u32()
        data_offset = r.u32()

        if self.version < 17:
            raise ValueError("Unsupported serialized file version {}".format(self.version))

        endian = r.u8()
        r.bytes(3)
        if self.version >= 22:
            _meta_size = r.u32()
            _file_size = r.i64()
            data_offset = r.i64()
            r.i64()

        r.set_endian(endian != 0)

        self.unity_version = r.cstr()
        self.target_platform = r.i32()
        self.enable_type_tree = r.bool()

        self.types = [self._read_type(r, False) for _ in range(r.i32())]

        self.objects = {}
        for _ in range(r.i32()):
            r.align(4)
            o = ObjectInfo()
            o.path_id = r.i64()
            o.byte_start = (r.i64() if self.version >= 22 else r.u32()) + data_offset
            o.byte_size = r.u32()
            type_id = r.i32()
            o.type = self.types[type_id]
            o.class_id = o.type.class_id
            self.objects[o.path_id] = o

        self.script_types = []
        for _ in range(r.i32()):
            file_index = r.i32()
            r.align(4)
            ident = r.i64()
            self.script_types.append((file_index, ident))

        self.externals = []
        for _ in range(r.i32()):
            r.cstr()
            r.bytes(16)
            r.i32()
            self.externals.append(r.cstr())

        self.ref_types = []
        if self.version >= 20:
            for _ in range(r.i32()):
                self.ref_types.append(self._read_type(r, True))

        self.endian_big = endian != 0
        self._cache = {}

    def _read_type(self, r, is_ref):
        t = SerializedType()
        t.class_id = r.i32()
        r.bool()  # stripped
        t.script_type_index = r.i16()
        if (is_ref and t.script_type_index >= 0) or t.class_id == 114:
            r.bytes(16)  # script id
        r.bytes(16)  # old type hash
        if self.enable_type_tree:
            t.tree = read_type_tree_blob(r, self.version)
            if self.version >= 21:
                if is_ref:
                    t.class_name = r.cstr()
                    t.namespace = r.cstr()
                    t.assembly = r.cstr()
                else:
                    n = r.i32()
                    for _ in range(n):
                        r.i32()
        return t

    def read(self, path_id):
        if path_id in self._cache:
            return self._cache[path_id]
        o = self.objects[path_id]
        if o.type.tree is None:
            raise ValueError("No type tree")
        r = Reader(self.data, o.byte_start, self.endian_big)
        v = read_node(r, o.type.tree, self)
        if isinstance(v, dict):
            v["__class_id"] = o.class_id
            v["__path_id"] = path_id
            v["__file"] = self
        self._cache[path_id] = v
        return v

    def resolve(self, pptr):
        """Return (file, path_id) or None for a PPtr dict."""
        if not isinstance(pptr, dict):
            return None
        file_id = pptr.get("m_FileID", 0)
        path_id = pptr.get("m_PathID", 0)
        if path_id == 0:
            return None
        if file_id == 0:
            return (self, path_id)
        ext = self.externals[file_id - 1]
        f = self.env.find_file(ext)
        if f is None:
            return None
        return (f, path_id)

    def deref(self, pptr):
        res = self.resolve(pptr)
        if res is None:
            return None
        f, path_id = res
        if path_id not in f.objects:
            return None
        try:
            return f.read(path_id)
        except Exception:
            return None


def read_node(r, node, sf):
    t = node.type
    fmt = PRIMITIVES.get(t)
    if fmt is not None and not node.children:
        v = r.unpack(fmt)[0]
    elif t == "string":
        size = r.i32()
        v = r.bytes(size)
        try:
            v = v.decode("utf-8")
        except UnicodeDecodeError:
            pass # Binary data (e.g. TextAsset with gzip data): keep the bytes.
        if node.children and node.children[0].meta_flag & 0x4000:
            r.align(4)
    elif t == "TypelessData":
        size = r.i32()
        v = r.bytes(size)
    elif node.children and node.children[0].type == "Array":
        v = read_array(r, node.children[0], sf)
    elif t == "Array":
        v = read_array(r, node, sf)
    elif t == "ManagedReferencesRegistry":
        v = read_references(r, node, sf)
    else:
        v = {}
        for c in node.children:
            v[c.name] = read_node(r, c, sf)

    if node.meta_flag & 0x4000:
        r.align(4)

    return v


def read_references(r, node, sf):
    """[SerializeReference] objects (registry version 2): {"version": 2, "RefIds": [{"rid", "type", "data"}]}.
    The data layout of each object comes from the ref types of the serialized file."""
    version = r.i32()
    if version != 2:
        raise NotImplementedError("ManagedReferencesRegistry version {}".format(version))
    ref_ids = next((c for c in node.children if c.name == "RefIds"), None)
    elem = ref_ids.children[0].children[1] if ref_ids is not None and ref_ids.children and ref_ids.children[0].type == "Array" else None
    if elem is None:
        raise NotImplementedError("ManagedReferencesRegistry layout")
    rid_node = next(c for c in elem.children if c.name == "rid")
    type_node = next(c for c in elem.children if c.name == "type")
    objects = []
    for _ in range(r.i32()):
        rid = read_node(r, rid_node, sf)
        ref_type = read_node(r, type_node, sf)
        data = {}
        cls, ns, asm = ref_type.get("class", ""), ref_type.get("ns", ""), ref_type.get("asm", "")
        if cls:
            tree = next((t.tree for t in sf.ref_types if t.class_name == cls and t.namespace == ns and t.assembly == asm), None)
            if tree is None:
                raise NotImplementedError("Unknown reference type {}".format(cls))
            data = read_node(r, tree, sf)
        objects.append({"rid": rid, "type": ref_type, "data": data})
    return {"version": version, "RefIds": objects}


def get_reference(obj, ptr):
    """Object of a [SerializeReference] field ({"rid": n}) of a read object, or None."""
    rid = (ptr or {}).get("rid")
    for key, value in obj.items():
        if isinstance(value, dict) and "RefIds" in value:
            for ref in value["RefIds"]:
                if ref["rid"] == rid:
                    return ref
    return None


def read_array(r, arr_node, sf):
    size = r.i32()
    elem = arr_node.children[1]
    fmt = PRIMITIVES.get(elem.type)
    if fmt is not None and not elem.children:
        if elem.type in ("UInt8", "char", "SInt8") and fmt in ("B", "b"):
            v = r.bytes(size)
        else:
            v = list(r.unpack("{}{}".format(size, fmt))) if size else []
    else:
        v = [read_node(r, elem, sf) for _ in range(size)]
    if arr_node.meta_flag & 0x4000:
        r.align(4)
    return v


# --- Environment (set of loaded files) --------------------------------------

class Environment:
    def __init__(self):
        self.files = {}      # lower-case name -> SerializedFile
        self.resources = {}  # lower-case name -> bytes (resS)

    def load_bundle(self, path):
        b = BundleFile(path)
        for name, data in b.files.items():
            lname = name.lower()
            if lname.endswith(".ress") or lname.endswith(".resource"):
                self.resources[lname] = data
                continue
            try:
                self.files[lname] = SerializedFile(name, data, self)
            except Exception as e:  # Not a serialized file.
                self.resources[lname] = data
        return b

    def load_serialized(self, path):
        with open(path, "rb") as f:
            data = f.read()
        name = os.path.basename(path)
        self.files[name.lower()] = SerializedFile(name, data, self)
        res = path + ".resS"
        if os.path.exists(res):
            with open(res, "rb") as f:
                self.resources[os.path.basename(res).lower()] = f.read()

    def find_file(self, ext_path):
        name = ext_path.replace("\\", "/").split("/")[-1].lower()
        return self.files.get(name)

    def get_resource(self, path):
        name = path.replace("\\", "/").split("/")[-1].lower()
        return self.resources.get(name)


# --- Mesh decoding -----------------------------------------------------------

VERTEX_FORMAT = {
    # format id -> (struct char, size, normalize divisor or None)
    0: ("f", 4, None),
    1: ("e", 2, None),
    2: ("B", 1, 255.0),
    3: ("b", 1, 127.0),
    4: ("H", 2, 65535.0),
    5: ("h", 2, 32767.0),
    6: ("B", 1, None),
    7: ("b", 1, None),
    8: ("H", 2, None),
    9: ("h", 2, None),
    10: ("I", 4, None),
    11: ("i", 4, None),
}


def decode_mesh(mesh, sf):
    """Return dict with positions, normals (optional), submeshes (list of index lists)."""
    vd = mesh["m_VertexData"]
    vcount = vd["m_VertexCount"]
    channels = vd["m_Channels"]

    data = vd.get("m_DataSize", b"")
    if not data:
        stream = mesh.get("m_StreamData", {})
        if stream and stream.get("size", 0) > 0:
            res = sf.env.get_resource(stream["path"])
            if res is None:
                raise ValueError("Missing stream data {}".format(stream["path"]))
            off = stream["offset"]
            data = res[off:off + stream["size"]]

    if mesh.get("m_MeshCompression", 0):
        raise ValueError("Compressed meshes are not supported")

    # Stream layout.
    stream_count = 1 + max((c["stream"] for c in channels if c["dimension"] > 0), default=0)
    strides = [0] * stream_count
    for c in channels:
        if c["dimension"] > 0:
            fmt = VERTEX_FORMAT[c["format"]]
            strides[c["stream"]] = max(strides[c["stream"]], c["offset"] + fmt[1] * (c["dimension"] & 0xF))
    offsets = []
    off = 0
    for s in range(stream_count):
        offsets.append(off)
        off += vcount * strides[s]
        off = (off + 15) // 16 * 16

    def read_channel(idx):
        if idx >= len(channels):
            return None
        c = channels[idx]
        dim = c["dimension"] & 0xF
        if dim == 0:
            return None
        ch, size, norm = VERTEX_FORMAT[c["format"]]
        base = offsets[c["stream"]] + c["offset"]
        stride = strides[c["stream"]]
        out = []
        fmt = "<" + ch * dim
        for i in range(vcount):
            v = struct.unpack_from(fmt, data, base + i * stride)
            if norm:
                v = tuple(x / norm for x in v)
            out.append(v)
        return out

    positions = read_channel(0)
    normals = read_channel(1)
    tangents = read_channel(2)
    colors = read_channel(3)
    uv0 = read_channel(4)
    uv1 = read_channel(5)
    uv2 = read_channel(6)
    bone_weights = read_channel(12)
    bone_indices = read_channel(13)

    ib = mesh["m_IndexBuffer"]
    if isinstance(ib, list):
        ib = bytes(ib)
    is32 = mesh.get("m_IndexFormat", 0) == 1
    isize = 4 if is32 else 2
    ifmt = "<I" if is32 else "<H"

    submeshes = []
    for sm in mesh["m_SubMeshes"]:
        first = sm["firstByte"] // isize
        count = sm["indexCount"]
        topo = sm.get("topology", 0)
        base_vertex = sm.get("baseVertex", 0)
        idx = struct.unpack_from("<{}{}".format(count, ifmt[1]), ib, first * isize)
        idx = [i + base_vertex for i in idx]
        if topo == 2:  # Quads -> triangles.
            tri = []
            for q in range(0, len(idx) - 3, 4):
                a, b, c, d = idx[q:q + 4]
                tri += [a, b, c, a, c, d]
            idx = tri
        elif topo != 0:
            idx = []  # Lines/points are ignored.
        submeshes.append(idx)

    return {
        "positions": positions or [],
        "normals": normals,
        "tangents": tangents,
        "colors": colors,
        "uv0": uv0,
        "uv1": uv1,
        "uv2": uv2,
        "bone_weights": bone_weights,
        "bone_indices": bone_indices,
        "submeshes": submeshes,
    }
