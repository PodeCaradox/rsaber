# rsaber – Steam Frame edition

A Beat Saber clone written in Rust, tuned to run **natively and standalone on the Valve Steam Frame**
(ARM64, 120/144 Hz). This fork of [bandipapa/rsaber](https://github.com/bandipapa/rsaber) aims to look and
play like Beat Saber: same note movement, cut rules and scoring, menus, results screen, environments and
lighting, while being written from scratch in Rust and optimised for the Frame (foveated rendering with eye
tracking, shader variants, culling).

> **No Beat Saber content is included.** rsaber contains no Beat Saber code, models, environments, sounds,
> fonts, logos or songs. If you own Beat Saber, the importers in `tools/` read these assets from **your own
> installation** and convert them for rsaber, for personal use only. Never share or upload the imported files.
> Without the import rsaber still works with its own simple models and maps from BeatSaver.

## Features

- Notes, chains, arcs, bombs and walls move, light up and are scored like in Beat Saber (rules derived from
  the game's behaviour and covered by unit tests).
- Beat Saber menus: main menu, level selection with packs, playlists, difficulties and characteristics,
  modifiers with score multipliers, player options, colour schemes, pause menu, results screen with
  highscores and fireworks.
- All Beat Saber environments with their light shows, baked lighting and laser glows (imported, see below).
- Purchased Beat Saber music packs (DLC) can be imported as maps.
- Custom sabers (`.saber` files of the CustomSabers mod) can be imported.
- BeatSaver: search with filters like BetterSongSearch (hide maps you have, ranked, NPS, NJS, BPM, length,
  rating, upload date, tags, …), download buttons and multi-download, user playlists (`.bplist`).
- Local maps (BeatSaver zips or Beat Saber `CustomLevels` folders) and `.bplist` playlists.
- Steam Frame: foveated rendering (fragment density maps, follows your eyes), render scale and MSAA
  settings, audio latency measurement (also for Bluetooth headphones), debug view with GPU time per pass.

## Installation on the Steam Frame

### What you need

- A Steam Frame with **Developer Mode** enabled and a password set for SSH (headset settings → Developer).
  The SSH user is `steamos`, the host name is usually `frame` or `frame.local` (or use the IP address).
- A PC in the same network with an SSH client (Windows: Settings → System → Optional features →
  "OpenSSH Client"; Linux/macOS: built in).
- Optional, for the Beat Saber assets: Beat Saber (Steam, PC version) installed on that PC, and
  [Python 3](https://www.python.org/) with Pillow (`py -3 -m pip install pillow` on Windows,
  `python3 -m pip install pillow` elsewhere).

### Windows (helper scripts)

1. Download this repository (Code → Download ZIP, branch `steam-frame-144hz`) and unpack it, or
   `git clone -b steam-frame-144hz https://github.com/PodeCaradox/rsaber.git`.
2. Open `tools\frame\windows` and run, by double click:
   1. `1-import-beat-saber-assets.cmd` – imports environments, models, sounds, menu art and custom sabers
      from your Beat Saber installation into `frame-data\environments` (takes a few minutes).
   2. `2-import-dlc-songs.cmd` – optional: converts the music packs you bought into maps (`frame-data\dlc`).
   3. `3-install-on-frame.cmd` – downloads the latest Steam Frame build and copies it with your maps and
      the imported data to the Frame. Enter the Developer Mode password when asked.
   4. `4-copy-dlc-songs-to-frame.cmd` – optional: copies the imported DLC songs to the Frame.
   5. `5-get-log-from-frame.cmd` – fetches `rsaber.log` from the Frame for bug reports.
3. Start **rsaber** from the Steam library on the Frame (the installer adds it; otherwise
   Steam → Add a Game → Add a Non-Steam Game → rsaber).

To update rsaber later, run `3-install-on-frame.cmd` again. Put your own maps (BeatSaver zips or map folders)
into `frame-data\maps` before installing, or copy them to `~/Applications/rsaber/maps` on the Frame.

### Path to your Beat Saber installation

The import scripts use the default Steam location
`C:\Program Files (x86)\Steam\steamapps\common\Beat Saber`. If Beat Saber is elsewhere (another Steam
library, another drive), the script asks for the folder. You can also pass it as the first argument, e.g.

```
1-import-beat-saber-assets.cmd "D:\SteamLibrary\steamapps\common\Beat Saber"
2-import-dlc-songs.cmd "D:\SteamLibrary\steamapps\common\Beat Saber"
```

or change `BS_DEFAULT` in `tools\frame\windows\_common.cmd`. To find the folder: Steam → right click
Beat Saber → Manage → Browse local files. It is the folder that contains `Beat Saber.exe` and
`Beat Saber_Data`. On Linux (Proton) it is usually `~/.local/share/Steam/steamapps/common/Beat Saber`.

### Linux / macOS (manual)

```
git clone -b steam-frame-144hz https://github.com/PodeCaradox/rsaber.git && cd rsaber
BS="$HOME/.local/share/Steam/steamapps/common/Beat Saber"     # your Beat Saber folder
mkdir -p frame-data/maps frame-data/environments
python3 tools/bs_env_import/bs_env_import.py "$BS" frame-data/environments --all
python3 tools/bs_env_import/bs_dlc_import.py "$BS" frame-data/maps                # optional: DLC songs
python3 tools/saber_import/saber_import.py ~/my-sabers frame-data/environments    # optional: .saber files
curl -fL -o frame-data/rsaber_pcvr_linux_arm64 \
  https://github.com/PodeCaradox/rsaber/releases/download/frame-latest/rsaber_pcvr_linux_arm64
cp tools/frame/install-on-frame.sh frame-data/
tar -cf - frame-data | ssh steamos@frame \
  'U=$HOME/Applications/rsaber.upload; rm -rf $U; mkdir -p $U; tar -xf - -C $U; bash $U/frame-data/install-on-frame.sh; rm -rf $U'
```

### Where things are on the Frame

| Path (on the Frame)                       | Content                                              |
|-------------------------------------------|------------------------------------------------------|
| `~/Applications/rsaber/`                  | program, `rsaber.sh` start script, `rsaber.log`       |
| `~/Applications/rsaber/maps/`             | local maps and imported DLC songs                    |
| `~/Applications/rsaber/environments/`     | imported Beat Saber data (environments, models, sounds, `sabers/`) |
| `~/Applications/rsaber/playlists/`        | `.bplist` playlists                                  |

## Usage notes

- **Pause:** X button (Steam Frame controller), the pause menu leads back to the menu.
- **Custom sabers:** player options → "Säbel". Import them with step 1 (from `<Beat Saber>\CustomSabers` or
  `frame-data\sabers`) or `tools/saber_import`.
- **Audio latency:** the latency of the sound system is compensated automatically. For Bluetooth headphones,
  use "Latenz messen" (tap along with the clicks) or set it manually with "Audiolatenz überschreiben".
- **Performance:** graphics settings → "Debug-Ansicht" shows the GPU time per pass; "Foveated Rendering",
  "Eye-Tracking-Foveation", "Rendering-Maßstab" and "Antialiasing (MSAA)" trade quality for speed.
- **Not yet implemented:** game modes One Saber, No Arrows, 90°/360°, Lawless, Lightshow, Legacy; online,
  campaign and party mode; online leaderboards.

## Building

The Steam Frame build (`rsaber_pcvr_linux_arm64`) is built by GitHub Actions (`.github/workflows/steam-frame.yml`)
on every push and published as the rolling release
[`frame-latest`](https://github.com/PodeCaradox/rsaber/releases/tag/frame-latest) (binary only, no game data).
To build it yourself on an ARM64 Linux machine: `cd pcvr && cargo build --release`. The Vulkan HAL of wgpu is
patched for foveated rendering, see `third_party/README.md`. Unit tests: `cargo test --release -p rsaber_lib --lib`.

## Credits and legal

- rsaber by [bandipapa](https://github.com/bandipapa/rsaber), this fork adds the Steam Frame edition.
- Beat Saber is a trademark of Beat Games. This project is not affiliated with or endorsed by Beat Games or Meta.
  It contains no Beat Saber assets; the import tools only convert files from a copy you own, for your own use.
- Maps from [BeatSaver](https://beatsaver.com/) belong to their mappers.

---

# Original rsaber README

## rsaber: Beat Saber clone written in Rust

## State

We are really at the beginning. At least, the colored notes are already moving and there is a basic collision detection logic :).
As there are no built-in levels, they are fetched from https://beatsaver.com/.

Screenshots

<img src="https://raw.githubusercontent.com/bandipapa/rsaber/refs/tags/v0.7.0/doc/menu1.jpg" width="300" height="163">
<img src="https://raw.githubusercontent.com/bandipapa/rsaber/refs/tags/v0.7.0/doc/menu2.jpg" width="300" height="163">
<img src="https://raw.githubusercontent.com/bandipapa/rsaber/refs/tags/v0.7.0/doc/game1.jpg" width="300" height="163">
<img src="https://raw.githubusercontent.com/bandipapa/rsaber/refs/tags/v0.7.0/doc/game2.jpg" width="300" height="163">
<img src="https://raw.githubusercontent.com/bandipapa/rsaber/refs/tags/v0.7.0/doc/game3.jpg" width="300" height="163" alt="Dance With The Dead - Scar [Wallmap]">

## Platform Support

<table>
  <tr>
    <th>Subdirectory</th>
    <th>Tested devices</th>
    <th><a href="https://github.com/bandipapa/rsaber/releases/">Pre-compiled binary</a></th>
  </tr>

  <tr>
    <td>android</td>
    <td>Meta Quest 2</td>
    <td>rsaber_android.apk</td>
  </tr>

  <tr>
    <td rowspan="2">pc (runs in a window, useful for debugging)</td>
    <td>Linux</td>
    <td>rsaber_pc_linux_x64</td>
  </tr>

  <tr>
    <td>Windows</td>
    <td>rsaber_pc_windows_x64.exe</td>
  </tr>

  <tr>
    <td rowspan="2">pcvr</td>
    <td>Valve Steam Frame (not tested - experimental build)</td>
    <td>rsaber_pcvr_linux_arm64</td>
  </tr>

  <tr>
    <td>Windows (SteamVR/OpenXR): <a href="https://www.playstation.com/en-us/support/hardware/pc-prepare-ps-vr2/">Sony PlayStation VR2</a></td>
    <td>rsaber_pcvr_windows_x64.exe</td>
  </tr>
</table>

Actually, any headset with OpenXR support + Vulkan API is supposed to work.

## Supported Audio Backends

| OS      | Backend  |
|---------|----------|
| Android | AAudio   |
| Linux   | PipeWire |
| Windows | Wasapi   |

## Build From Source

If you prefer, you can compile rsaber from sources. First of all, you need to have [rust toolchain](https://rustup.rs/) installed.

### android

Prerequisite:
- Install Android Studio, then go to SDK Manager and install:
  - SDK Platforms -> API level: see ANDROID_SDK_LEVEL below
  - SDK Tools -> NDK

- Setup rust toolchain, replace username as needed:
  ```
  rustup target add aarch64-linux-android
  cargo install cargo-ndk
  set JAVA_HOME=c:\Program Files\Android\Android Studio\jbr
  set ANDROID_HOME=c:\Users\<username>\AppData\Local\Android\Sdk
  set ANDROID_SDK_LEVEL=34
  ```

Clone repo, connect Quest to PC, then build in debug mode & run:
```
git clone https://github.com/bandipapa/rsaber.git
cd rsaber\android\build
gradlew runDebug
```

Building in release mode can be done by setting ANDROID_KEYSTORE, ANDROID_KEYSTORE_PW, ANDROID_KEYALIAS, ANDROID_KEYALIAS_PW
environment variables, and execute:
```
gradlew runRelease
```

### pc

Build & run:
```
cargo install rsaber_pc
rsaber_pc
```

### pcvr

Prerequisite:
- cmake is needed to build OpenXR loader, go to https://cmake.org/, and install it.

Build & run:
```
cargo install rsaber_pcvr
rsaber_pcvr
```

### Steam Frame (standalone)

The pcvr target runs natively on the headset (rsaber_pcvr_linux_arm64, built by the `steam-frame` workflow on every push).
When it detects a Steam Frame, it:

- renders at the native panel resolution (2160x2160 per eye) with 4x MSAA,
- asks the runtime for sustained high CPU/GPU clock levels (XR_EXT_performance_settings),
- places notes for the predicted display time of each frame, so they move smoothly at high refresh rates and match the predicted saber poses.

SteamVR only exposes the currently active refresh rate to applications, so select 144 Hz (experimental) in the headset settings.
The about window shows the detected hardware profile, render size and refresh rate; the stats window shows the GPU time per frame
(budget at 144 Hz: 6944 µs).

Tuning via environment variables (e.g. as launch options: `RSABER_MSAA=2 %command%`):

| Variable            | Example   | Effect                                                     |
|---------------------|-----------|------------------------------------------------------------|
| RSABER_RESOLUTION   | 1920x1920 | Render size per eye                                        |
| RSABER_MSAA         | 2         | Maximum MSAA sample count (1 = off)                        |
| RSABER_REFRESH_RATE | 120       | Requested refresh rate (if the runtime allows switching)   |
| RSABER_MAPS         | ~/Maps    | Directories with local maps (see below), separated like PATH |

## Local Maps

Besides searching beatsaver.com, maps can be played from disk (e.g. offline). Copy the zip file as downloaded from
beatsaver.com, or an unzipped map folder (as in Beat Saber's CustomLevels), into one of these directories:

- `maps` next to the executable (e.g. a portable installation on Steam Frame),
- Linux: `~/.local/share/rsaber/maps` (or `$XDG_DATA_HOME/rsaber/maps`),
- Windows: `%APPDATA%\rsaber\maps`,

or point `RSABER_MAPS` to your own directories. Local maps are shown on top of the search results with a `[Local]` prefix,
filtered by the query (title, artist and mapper). Only maps which rsaber can read are listed.

## BeatSaver Playlists

In the BeatSaver tab of the level selection, "PLAYLISTS" shows the public playlists of a BeatSaver user (enter the
user name in the search field, the last users are remembered). Open a playlist to see its maps; "ÜBERNEHMEN" saves it
as `.bplist` into the playlists folder (an already imported playlist is updated), "ÜBERNEHMEN + LADEN" also downloads
its maps which are not in the maps folder yet. The playlist then appears with the own playlists.

## Suggested Reading

- [Essence of linear algebra (excellent stuff, highly recommended)](https://www.youtube.com/watch?v=fNk_zzaMoSs&list=PLZHQObOWTQDPD3MizzM2xVFitgF8hE_ab)
- [Learn OpenGL (still relevant, even we use WebGPU)](https://learnopengl.com/)
- [WebGPU Fundamentals](https://webgpufundamentals.org/)
- [Learn Wgpu](https://sotrh.github.io/learn-wgpu/)
- [rust wgpu](https://docs.rs/wgpu/latest/wgpu/)
- [Normal Transformation](https://paroj.github.io/gltut/Illumination/Tut09%20Normal%20Transformation.html)

## Credits

- Some assets were taken from the excellent [ArcViewer](https://github.com/AllPoland/ArcViewer).

## TODO

- Have the option to dump/read assets from local files (this is for modders who don't want to recompile)


### Beat Saber environments (bring your own assets)

The environments of Beat Saber (geometry, light tubes and light show) can be
imported from your own Beat Saber installation with
[tools/bs_env_import](tools/bs_env_import/README.md). No Beat Saber data is part
of this repository, the imported packs are for personal use only.
