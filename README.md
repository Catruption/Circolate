# Circolate

Circolate is a low-end type tracker-player for all types of source files like FLP, VGM, and MIDI, turning them into a readable language (HALOTEXT) that can be more easily edited and shared.

Halotext can support just about anything, but FLP conversion is still a little early cause FL Studio is very obtuse and I'm not a producer.

This project really is one of my long-standing dreams, is filled with a lot of my past, and will become my future. I hope you enjoy it and it becomes your angel too.

[![Circolate Demo](https://img.youtube.com/vi/bj--WA7TyZQ/0.jpg)](https://www.youtube.com/watch?v=bj--WA7TyZQ)

## What it does

*   **Plays and converts** VGM, MIDI, FLP, and plain audio files into `.halo.txt` (Halotext).
*   **Finds BPM from audio** (MP3/OGG/WAV/FLAC), including tempo ramps and resets, for use in a blank Halotext tempo map.
*   **Renders deterministically** to FLAC/WAV from the TUI, `play`, or `export`.
*   **Visualizes** playback in the terminal with a TUI, spiral visualizer, and braille waveforms.
*   **Connects** to VS Code and Kate for a live, auto-scrolling playhead while you edit.
*   **Archives** projects into portable `.hlz` files (which are just zipped folders with a manifest).

## Building

Requires the VST3 SDK built at `/opt/vst3sdk` (or set `VST3_SDK` to your SDK path):

```bash
git clone --recursive https://github.com/steinbergmedia/vst3sdk.git /opt/vst3sdk
cd /opt/vst3sdk
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DSMTG_ENABLE_VST3_HOSTING_EXAMPLES=OFF \
    -DSMTG_ENABLE_VST3_PLUGIN_EXAMPLES=OFF \
    -DSMTG_ENABLE_VSTGUI_SUPPORT=OFF
cmake --build build --target sdk_hosting sdk_common sdk pluginterfaces base
```

Then build Circolate:

```bash
cargo build --release
```

### Fish shell command

To make `circolate` available as a fish function without editing any paths by hand:

```bash
./target/release/circolate install --fish-command
```

This writes `~/.config/fish/functions/circolate.fish` (or
`$XDG_CONFIG_HOME/fish/functions/circolate.fish`) pointing at the exact binary
that ran the command. Re-run it after moving or rebuilding the binary.

## Working with audio

`circolate bpm song.mp3` reports the tempo found directly in the audio, with
splits where the beat grid resets. The detector fits a beat grid using low,
mid and high onset cues together, so fast hats are treated as subdivisions of
the kick/bass pulse rather than as new beats. `--json` prints the full tempo
curve, and `--min` / `--max` change the 60–200 BPM quarter-note search range.

`circolate export song.mp3` writes a blank Halotext bundle containing that
tempo grid. Add `--with-audio` to embed the source audio, `--metronome` to add
clicks on detected beats, and `--render=out.flac` to render audio instead of
writing a bundle. `--render` uses FLAC for `.flac` paths and 16-bit PCM WAV for
any other extension. Live mixer changes in the TUI never affect offline
renders.

## Development Notes

This project was built as a directed collaboration with AI. The architecture, language design (Halotext), visualizer, and overall project direction are human-designed. AI was used as a pair-programmer to assist with boilerplate, refactoring, and Rust implementation details.
