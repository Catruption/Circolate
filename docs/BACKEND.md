# Circolate audio backend — the wiring, honestly

This is the map of what actually makes sound, what is only *discovered*, and
what Circolate owns. It exists so the backend is legible without opening the
perf widget to guess what is running.

## The one audio pipe

`cpal` is the only audio I/O. `cli/play/session.rs` opens one f32 output stream
(48 kHz when the device supports it, buffer <= 2048 frames) and its callback
runs every ~10 ms:

1. Drain `Msg::Batch` / `Msg::Seek` from the loader worker.
2. Call `Engine::render` (`player/engine/mod.rs`) for one block.
3. Soft-clip and write interleaved f32 to cpal.

`cli/play/offline.rs` builds a fresh `Engine` + default mixer state and calls
the same `Engine::render` in blocks. Live mixer state never touches offline
renders, so renders are deterministic.

Threads around that pipe:

| Thread | File | Job |
|---|---|---|
| cpal callback | `cli/play/session.rs` | real-time `Engine::render` |
| loader worker | `cli/play/worker.rs` | reads Halotext ~2 s ahead, sends `Msg` |
| reload watcher | `cli/play/worker.rs` | polls Halotext/sidecar mtimes, swaps project |
| IPC playhead | `cli/play/playhead.rs` | `/tmp/circolate.sock` for the editor |
| rayon audio pool | `player/engine/vst.rs` | parallelises mixer insert chains |
| TUI / GUI main | `tui/app.rs`, `circolate-gui` | draws, polls `perf_snapshot()` once/sec |

## `Engine::render` — six stages per block

1. **Sample voices** (`engine/voices.rs`) — decoded audio from `player/cache.rs`
2. **VST3 instruments, SF2, and mixer insert chains** (`engine/vst.rs`, `hosting/sf2`, `player/inserts.rs`)
3. **Chip players** (`hosting/chip/player.rs`) — `.chip` + `.patch` playback
4. **Shims** (`engine/shims.rs`) — fallback VST3 effects from Halotext `@<ƒ…>` markers
5. **Sanitize + master FX** (`effects.rs` — a VST3 chain from `master_fx.json`, silent unless configured)
6. **Stereo width + speed scaling + soft clip**

`effects.rs` is **not** native DSP. Circolate currently has no native effect
DSP; every effect is a hosted VST3.

## What is discovered vs what can actually load

`deps/plugins.rs` scans four formats and `deps/registry/paths.rs` decides the
roots. On this machine `circolate plugins` lists **115 plugin files**:

- VST3: 45 — **hosted** via `hosting/vst/ffi.rs` → C++ `hosting/vst/shim.cpp` → 15 vendored VST3 SDK `.cpp` files
- LV2: 36 — discovery only
- CLAP: 34 — discovery only
- VST2: 0 — discovery only

Discovery advertising formats we cannot host is a lie to the user. This must
be made explicit in the UI/CLI.

## The effect-path split (source of the 480% shim load)

There are **two** parallel VST3 effect systems doing overlapping work:

- `player/inserts.rs` — mixer inserts from `inserts/*.instrument`, processed
  in parallel through `rayon` in `engine/vst.rs` (`vst 13.6%` on a heavy FLP).
  Slots resolve through the same `ShimEffect` enum as Halotext shims: a
  native `.synth` role effect first, else a VST3 host.
- `player/engine/shims.rs` — Halotext `@<ƒ…>` effect chains installed by
  `player/runtime/install.rs:install_shims`, keyed by `(line, target, params,
  mix, gain, pan)`. Each shim is either `ShimEffect::Native(SynthChain)` (a
  compiled `.synth` role effect) or `ShimEffect::Vst(VstHost)` (fallback VST3).
  `ShimEffect::process_inplace` is the single effect entry point for both
  shims and inserts. Chains whose input has been silent for 4 seconds stop
  processing, preserving reverb/delay tails.

Before this work, `nightlight4000.flp` emitted 7 identical chains of
`@<ƒFruity_Parametric_EQ_2(), ƒFruity_Wrapper(), ƒFruity_Reeverb_2()>`;
`share/fallbacks.json` mapped those to `lsp-plugins` and `Dragonfly Hall
Reverb`, so every silent channel still ran an EQ and a convolution reverb
~94 times/sec (`shim 480.2%`, 9 overruns). Common roles now resolve to native
`.synth` chains; set `CIRCOLATE_VST_SHIMS=1` for the old VST3 fallback path.

## What Circolate owns

Two owned formats, with a hard boundary between them:

- **`.chip` / `.patch` / `.bank`** (`docs/CHIP.md` v2.1) — old hardware and
  chip music. `.chip` is a faithful **backend model** of one silicon chip
  (registers, variants, quirks); `.patch` describes what a note does on that
  hardware via `requires`; `.bank` collects patches + samples + provenance.
  This is a **fidelity** problem, not a sound-design problem: the silicon
  cannot be extended, so `.chip` must not grow into a general synth host.
  VGM lifting keeps working as a translator.
- **`.synth`** (`docs/SYNTH.md`) — Circolate's software-native instruments and
  effects. A small, fixed vocabulary of Rust DSP primitives, strict grammar,
  honest Circolate names, and a builder that walks source folders and validates
  them. No hardware model, no plugin ABI.

Strict parsers that reject unknown directives/keys rather than silently
ignoring them apply to both.

**Decision:** Circolate's own formats and native DSP are the backbone.
VST3 hosting is a compatibility adapter for third-party instruments/effects,
not the foundation of the audio engine. New capability belongs in `.synth`
first; external plugin formats are opt-in bridges.

## Retirement list (status)

1. **DONE — Gate idle shim chains** — `engine/shims.rs` skips processing after
   4 seconds of silent input, preserving reverb/delay tails.
2. **DONE — native `.synth` role effects (Halotext shims + mixer inserts)** —
   embedded data-driven effects named after the original plugins they stand in for
   (e.g. `Fruity Reeverb 2`, `Fruity Parametric EQ 2`) fill common missing-role
   shims. Each carries `origin`/`credit`; resolution matches by normalized
   name/slug. VST3 fallbacks stay opt-in via `CIRCOLATE_VST_SHIMS=1`. Original
   FL plugin references stay intact in fidelity/Halotext; we never claim
   bit-exactness we have not verified. `Flipnote Speaker` is an exception:
   a source-faithful native port of `FlipnoteSpeaker/src/flipnote_speaker.c`
   (ISC, Cashmere) compiled into the `flipnote_speaker` primitive, verified
   bit-exact against the C reference (≤ 6e-8 output difference).
   `player/inserts.rs` now uses the same `ShimEffect` enum and
   `synth::native_role_def` resolution, so there is one effect path.
3. **DONE — Make plugin discovery honest** — `circolate plugins` labels
   VST3 as hostable and CLAP/LV2/VST2 as discovery-only, and
   `PluginTable::find_any` now resolves only hostable VST3 paths.
4. **DONE — Builder/validator** — `circolate synth build <dir> [--out
   FILE.synthpack]` walks `.synth` source folders, validates strict grammar and
   param ranges, emits a bundle; `circolate synth list` shows loaded defs.
   `.chip`/`.patch`/`.bank` tools stay scoped to hardware validation (`requires`
   against `provides`). Text/data sources only; binary VSTs have no meaningful
   translation into either format.
5. **TODO — Optional crate boundary** — a
   `crates/circolate-audio` with an explicit `Host` trait (`Vst3Host`,
   `NativeEffect`) makes the library/plugin distinction structural rather than
   a convention.

For A/B load measurements, `CIRCOLATE_PERF=1` on `--render` prints the
`PerfSnapshot` (voices / vst / shim / fx load) at the end of the render.

Adding a CLAP host (e.g. for the LYNX Plugins pack) is explicitly **not** on
this list: it adds a second plugin ABI and more wires without addressing any
of the above.
