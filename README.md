# rsaber: Beat Saber clone written in Rust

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
