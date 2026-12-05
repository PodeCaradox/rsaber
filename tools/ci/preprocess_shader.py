#!/usr/bin/env python3
"""Replace the placeholders of rsaber shaders (see ModelRenderer) for validation with naga."""

import os
import sys

UNI = """
struct Uni {
    light_pos: vec3<f32>,
    _unused1: f32,
    cam_pos: vec3<f32>,
    _unused2: f32,
    view_m: array<mat4x4<f32>, 2>,
}

@group(0) @binding(0) var<uniform> uni: Uni;
"""

path = sys.argv[1]
shader_dir = os.path.dirname(os.path.abspath(path))

with open(os.path.join(shader_dir, "common.wgsl")) as f:
    common = f.read()

with open(path) as f:
    source = f.read()

for key, value in (("#COMMON#", common), ("#UNI#", UNI), ("#VIEW_INDEX_DEF#", ""), ("#VIEW_INDEX_VAL#", "0")):
    source = source.replace(key, value)

sys.stdout.write(source)
