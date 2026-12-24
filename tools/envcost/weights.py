#!/usr/bin/env python3
"""Static cost of the fragment shaders of the environments, the weights of envcost.py.

Usage: weights.py [<directory with naga, spirv-opt, spirv-dis>]

Every shader (and the variants of pn_envlit.wgsl, see EnvLitParam::get_variant()) is compiled
with naga and spirv-opt -O, then the arithmetic instructions and the texture samples are counted.
These are SPIR-V counts, not instructions of the Adreno compiler: good for "did an unused feature
drop out of the variant" and for comparing shaders, not for milliseconds.
"""

import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
SHADERS = os.path.join(ROOT, "lib", "asset", "shader")
TEX_COST = 15  # One texture sample counts like this many instructions.
UNIT = 140.0  # Weight 1: a lit surface with fog (125 instructions, 1 sample).

# No work: declarations, moves, control flow.
FREE = {"OpLabel", "OpFunctionEnd", "OpReturn", "OpFunction", "OpVariable", "OpBranch", "OpSelectionMerge", "OpLoopMerge", "OpAccessChain", "OpInBoundsAccessChain", "OpCompositeExtract", "OpCompositeConstruct", "OpVectorShuffle"}

BASE = 0x8000000F  # Specialized, diffuse, specular, fog, height fog
VARIANTS = {
    "lit": BASE, "lit no fog": 0x80000003, "+lightmap": BASE | 0x10, "+probe": BASE | 0x20, "+probe+box": BASE | 0x60,
    "+vertex ms": BASE | 0x80, "+emission texture": BASE | 0x100, "+emission vertex": BASE | 0x200, "+emission noise": BASE | 0x300,
    "+dirt": BASE | 0x400, "+antiflicker": BASE | 0x800, "+em. distortion": BASE | 0x1100, "+em. mask": BASE | 0x2100,
    "+em. masks 1, 2": BASE | 0x6100, "+em. gradient": BASE | 0x8100, "+spectrogram": BASE | 0x10000, "+em. flipbook": BASE | 0x40100,
    "+em. tex, FX": BASE | 0x1000100, "+em. tex, uv1": BASE | 0x800100, "+em. masks, all": BASE | 0x1806100, "+displacement": BASE | 0x2010000,
    "+detail": BASE | 0x80000, "+point light": BASE | 0x100000, "+rim light": BASE | 0x400000, "generic": 0,
}
OTHERS = ["pn_fire", "pn_lightning", "pn_rain", "pn_spectro", "pn_texmesh", "pn_phongc", "p_envglow", "p_glow", "p_particle", "p_bloom", "p_menusmoke", "p_fogring", "pn_obstacleglow", "pn_customsaber", "bg_fog"]


def count(path, defines, tmp):
    source = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "ci", "preprocess_shader.py"), path, *defines], capture_output=True, text=True, check=True).stdout
    wgsl, spv, opt = (os.path.join(tmp, name) for name in ("x.wgsl", "x.spv", "x.opt.spv"))
    with open(wgsl, "w") as f:
        f.write(source)
    res = []
    for stage, entry in (("vertex", "vs_main"), ("fragment", "fs_main")):
        subprocess.run(["naga", wgsl, spv, "--shader-stage", stage, "--entry-point", entry], capture_output=True, check=True)
        subprocess.run(["spirv-opt", "--target-env=vulkan1.1", "-O", spv, "-o", opt], capture_output=True, check=True)
        text = subprocess.run(["spirv-dis", "--no-color", opt], capture_output=True, text=True, check=True).stdout
        ops = [re.sub(r"^\s*(%\S+ = )?", "", line).split(" ")[0] for line in text[text.index("OpFunction "):].split("\n") if line.strip()]
        tex = sum(op.startswith("OpImageSample") or op == "OpImageFetch" for op in ops)
        res.append((sum(op not in FREE for op in ops), tex))
    return res


def main():
    if len(sys.argv) > 1:
        os.environ["PATH"] = sys.argv[1] + os.pathsep + os.environ["PATH"]
    print("%-18s %14s %14s %6s" % ("shader", "vs ops, tex", "fs ops, tex", "weight"))
    with tempfile.TemporaryDirectory() as tmp:
        rows = [(name, "pn_envlit", ["#ENVLIT_VARIANT#=const VARIANT: u32 = %du;" % value]) for name, value in VARIANTS.items()]
        rows += [(name, name, []) for name in OTHERS]
        for name, shader, defines in rows:
            (vs, vs_tex), (fs, fs_tex) = count(os.path.join(SHADERS, shader + ".wgsl"), defines, tmp)
            print("%-18s %10d, %2d %10d, %2d %6.2f" % (name, vs, vs_tex, fs, fs_tex, (fs + TEX_COST * fs_tex) / UNIT))


if __name__ == "__main__":
    main()
