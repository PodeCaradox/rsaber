# Environment GPU cost estimate

Rough estimate of how many fragments the environment packs (tools/bs_env_import) cost in the
scene pass: one eye, 100° field of view, head at 1.7 m looking forward, the animated nodes at
rest, lights on. Opaque surfaces are counted twice (all fragments, and the visible ones, which
is what the GPU shades when the surfaces are drawn front to back), additive glows (tube glows,
emissive meshes, tube cores) where they pass the depth test. Values are multiples of the
screen area; "cost" weights the fragments by the shader features (lightmap, probe, ...).

```
gcc -O3 -o rast rast.c -lm
CULL=1 python3 envcost.py <environments dir> ./rast
```

CULL=1: back faces of lit surfaces are culled (materials with _Cull Back), CULL=0: all faces.
It is an estimate for comparing environments, not a measurement.
