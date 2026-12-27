# Beat Saber environments for rsaber (bring your own assets)

rsaber can show the environments of Beat Saber (geometry, light tubes, light
groups and some effects), but it doesn't contain any Beat Saber data. This tool
reads the environments from **your own** Beat Saber installation and writes
environment packs for rsaber. The packs are for personal use only: don't commit
or redistribute them.

Requirements: Python 3.8+ and Pillow (`pip install pillow`) for the textures of
the surfaces (dirt, emission, masks, gradients) and the BC7 textures of the baked
lighting. Without Pillow the environments are imported without these textures.

Optional: `ffmpeg` in the PATH or the Python package `opencv-python` for the videos of
the Pyro environment (converted into images, about 60 MB). Without them its screens show
the cover of the song.

```
python3 bs_env_import.py "<Beat Saber dir>" <output dir> [EnvironmentName ...]
python3 bs_env_import.py "<Beat Saber dir>" --list
```

Example (Windows, Steam):

```
python bs_env_import.py "C:\Program Files (x86)\Steam\steamapps\common\Beat Saber" environments InterscopeEnvironment
```

rsaber looks for packs in (first match wins):

- `RSABER_ENVS` (list of directories),
- `environments` next to the rsaber executable,
- `~/.local/share/rsaber/environments` (Linux) or `%APPDATA%\rsaber\environments` (Windows).

Besides the environments the tool writes the note/saber models (`models/`), the
hit sounds (`sounds/`), the menu music (`sounds/Menu.ogg`, the default clip of the
menu's song preview player, repackaged without re-encoding), the sounds of the results
(`sounds/LevelCleared.ogg` on a new highscore, `sounds/Fireworks1.ogg` .. `Fireworks6.ogg`
of the fireworks) and the main menu logo
(`ui/logo.png`, from the menu scene `maincore_scenes_all_*.bundle`) to the output directory.

A pack is used, if its name matches the environment of the map (`_environmentName`
in Info.dat). In the player options of the menu, the environment and the
environment colors can be switched off.

Supported so far: environments with the classic light setup (light switch
effects), e.g. InterscopeEnvironment. Rings and rotating lasers (e.g. the default
environment) are not supported yet.

## Purchased DLC songs

`bs_dlc_import.py` converts the purchased music packs (folder `DLC/Levels` of
the Beat Saber installation) into map zip files, which rsaber lists like other
local maps (put them into the `maps` folder next to the executable). Only for
the own use, the files must not be shared.

```
python bs_dlc_import.py "<Beat Saber dir>" <output dir> [song folder names ...]
```

- Song infos (name, artist, mapper, BPM, environment) are read from the pack
  bundles of the game, the beatmaps and light shows (v4) from the DLC bundles.
- The audio is stored by FMOD (FSB5, Vorbis). It is repackaged into Ogg Vorbis
  without re-encoding; the Vorbis setup headers are taken from the
  `UnityPlayer.dll` of the installation.
- Already imported songs are skipped. Covers are not imported yet.
