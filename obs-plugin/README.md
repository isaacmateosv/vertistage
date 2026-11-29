# VertiStage OBS source plugin (optional)

An OBS input source, **"VertiStage Live (shared memory)"**, that shows the reframed 9:16 output
by reading the shared-memory frame ring VertiStage publishes. You only need it if Syphon
(macOS), Spout2 (Windows), v4l2loopback (Linux) or the local SRT stream don't suit you; those
work with a stock OBS install.

## Build

You need CMake ≥ 3.28, a C++17 compiler and an OBS Studio development tree (or SDK) that
provides `libobsConfig.cmake`:

```bash
cmake -S obs-plugin -B build/obs-plugin -DCMAKE_PREFIX_PATH=/path/to/obs-studio/build
cmake --build build/obs-plugin --config Release
cmake --install build/obs-plugin --prefix ~/.config/obs-studio/plugins/vertistage-source   # Linux example
```

On macOS, copy the built `vertistage-source.plugin` to
`~/Library/Application Support/obs-studio/plugins/`; on Windows, copy `vertistage-source.dll`
and the `data` folder into `%ProgramFiles%\obs-studio\obs-plugins\64bit` / `data\obs-plugins`.

## Use

1. In VertiStage, enable the **OBS Plugin (shared memory)** output (CLI: `vertistage-cli run … --shm`).
2. In OBS, add **VertiStage Live (shared memory)** to a scene. The segment name defaults to
   `vertistage-live` and only needs changing when you run several VertiStage instances.

`Connect to OBS → Add VertiStage Source` in the app creates the source for you when the plugin
is installed.

## Protocol

`include/vertistage_shm.h` documents the segment layout and the per-slot sequence-lock read
protocol. `tests/shm_reader_probe.cpp` is a stand-alone reader for checking a running
VertiStage without OBS:

```bash
c++ -std=c++17 -Iobs-plugin/include obs-plugin/src/shm-reader.cpp obs-plugin/tests/shm_reader_probe.cpp -o shm_probe
./shm_probe vertistage-live 30
```
