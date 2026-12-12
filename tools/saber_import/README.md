# Custom sabers for rsaber (bring your own)

rsaber can show custom sabers of the Beat Saber mods CustomSabers / CustomSabersLite /
Saber Factory (`.saber` files, e.g. from ModelSaber). This repository contains no sabers: the
tool converts **your own** `.saber` files into saber packs. The packs are for personal use only,
don't commit or redistribute them.

Requirements: Python 3.8+ and Pillow (`pip install pillow`).

```
python saber_import.py "<file.saber or folder with .saber files>" <environments dir>
```

The packs are written to `<environments dir>/sabers/<file name>/`, next to the imported Beat
Saber environments (see `tools/bs_env_import`), so they are installed together with them. In
rsaber the saber is selected in the settings (SPIELEROPTIONEN, "Säbel").

What is supported:

- The meshes of LeftSaber and RightSaber (also Unity's built-in cube, sphere, cylinder, capsule,
  quad and plane), active objects only.
- Materials are approximated, the custom shaders can't run in rsaber: color (`_Color`, the saber
  color for materials with `_CustomColors`, or `_Glow` / `_Bloom` like the mods), the main
  texture (`_MainTex` with tiling), simple lighting for lit shaders, matcap shaders (`_Matcap`),
  transparent and additive materials (from the blend mode of the shader).
- Shaders that need the rendered frame (distortion, screen displacement) are not drawn, like
  Beat Saber's mobile quality preset.
- All CustomTrails of each saber: their points (PointStart, PointEnd, also beside the blade),
  length (`Length` frames at 30 Hz) and color (`colorType`, `TrailColor`, `MultiplierColor`),
  drawn with Beat Saber's trail texture (the trail material is not used).
- The cover (SaberDescriptor `CoverImage`, a texture or a sprite) as `cover.png`, shown in the
  saber selection.
- The hit detection uses the default blade, like the mods.

Not supported: animations, particle systems, event effects (EventManager), compressed meshes,
skinned mesh deformation, normal maps and other shader effects.
