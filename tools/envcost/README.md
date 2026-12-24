# Environment GPU cost estimate

Rough estimate of how many fragments the environment packs (tools/bs_env_import) cost in the
scene pass: one eye, 100° field of view, head at 1.7 m looking forward, the animated nodes at
rest, all lights on. Opaque surfaces are counted twice (all fragments, and the visible ones, which
is what the GPU shades when the surfaces are drawn front to back), everything blended (tube glows,
emissive and textured meshes, equalizers, sprites, particles, the smoke and fog ring of the menu)
where it passes the depth test. Values are multiples of the screen area; the cost weights the
fragments by their shader: 1 = a lit surface with fog.

```
gcc -O3 -o rast rast.c -lm
python3 envcost.py <environments dir> ./rast
python3 weights.py <directory with naga>   # where the weights come from
```

- `base`: everything that is on all the time. `max`: with the effects started by events (fires,
  lightnings) all at once.
- Not counted: hit sprites and reflections of the lasers with collisions (they depend on the
  moving lasers), mesh particles (Lizzo's balloons), objects which are off before the first
  event, the notes, sabers and windows, the fog pre-pass (it costs the same everywhere).
- `CULL=0`: without the back face culling of the lit surfaces.
- All lights on is the worst case: a real song has a part of the tubes on.

It is an estimate for comparing environments, not a measurement. The weights are counted SPIR-V
instructions, not the ones of the Adreno compiler, and MSAA, foveation and bandwidth are ignored.
