#!/usr/bin/env python3
"""Replace the placeholders of rsaber shaders (see ModelRenderer) for validation with naga.

Usage: preprocess_shader.py <shader> [#PLACEHOLDER#=value ...]
"""

import os
import re
import sys

path = sys.argv[1]
shader_dir = os.path.dirname(os.path.abspath(path))
root_dir = os.path.abspath(os.path.join(shader_dir, "..", "..", ".."))

with open(os.path.join(shader_dir, "common.wgsl")) as f:
    common = f.read()

# The uniform template is taken from ModelRenderer, so it is always in sync.
with open(os.path.join(root_dir, "lib", "src", "render", "model", "modelrender.rs")) as f:
    m = re.search(r'const UNI_TMPL: &str = "(.*?)";', f.read(), re.S)
    uni = m.group(1).replace("#VIEW_LEN#", "2")

with open(path) as f:
    source = f.read()

placeholders = [("#COMMON#", common), ("#UNI#", uni), ("#VIEW_INDEX_DEF#", ""), ("#VIEW_INDEX_VAL#", "0")]
for arg in sys.argv[2:]:
    key, _, value = arg.partition("=")
    placeholders.append((key, value))

# Generic variant of the environment shader (see EnvLitParam::get_variant()), if not given.
if not any(key == "#ENVLIT_VARIANT#" for key, _ in placeholders):
    placeholders.append(("#ENVLIT_VARIANT#", "const VARIANT: u32 = 0u;"))

for key, value in placeholders:
    source = source.replace(key, value)

sys.stdout.write(source)
