# SYNTH.md — Circolate's own software sound format

## Why this exists

`.chip` models **old silicon**. `.patch` describes what a note does **on that
silicon**. That is a fidelity problem: registers, variants, quirks, bit widths,
and hardware captures. The silicon cannot be extended.

Trying to make `.chip` behave like programmable code — general capability
negotiation, "rendition" for requirements the hardware can't satisfy, `native`
escape hatches — is a fool's errand. Every stretch leaks: warnings,
approximations, special cases, and a vocabulary that grows to paper over
hardware limits.

`.synth` is the software-native counterpart: instruments and effects authored
for **Circolate's own Rust DSP engine**. No hardware model, no register tables,
no VST/CLAP ABI, no external binaries.

## Format boundaries

| Format | Owns | Goal |
|---|---|---|
| `.chip` | hardware model of one chip | faithful emulation |
| `.patch` / `.bank` | chip sounds, VGM lifting, provenance | play existing chip material |
| `.synth` | Circolate-native instruments & effects | sounds we author and build |
| VST3 host | installed third-party plugins | opt-in compatibility |

`.patch` stays chip-scoped. Nothing in `.synth` requires a `.chip` backend, and
nothing in `.chip` needs to grow a general synth vocabulary.

## Rules

1. **Data, never code.** A builder validates and emits `.synth` files; the
   runtime interprets a small, fixed primitive vocabulary compiled into Rust
   (`crates/circolate/src/synth/dsp.rs`). No DLL, no per-block conversion.
2. **Strict like `CHIP.md`.** Unknown directives, unknown keys and out-of-range
   values are errors, not skipped. Version on the first directive (`synth 1`).
3. **Honest names.** A `.synth` effect is a Circolate effect (e.g. `Circolate
   Reverb`), never a claim to be bit-exact `Fruity Reeverb 2`. The original FL
   plugin reference stays intact in fidelity/Halotext as provenance.
4. **Small vocabulary first.** Extend only when a real song needs a primitive.

## Grammar (v1 — effects)

```
synth 1

name    <string>
author  <string>
license <string>
kind    effect

stage   <primitive>
          <param> <value>
```

Comments start with `#` and may precede `synth 1`. Strings may be quoted
(when they contain spaces) or a single token. Strict parameter vocabulary per
primitive:

| Primitive | Parameters |
|---|---|
| `gain` | `level_db` (-60..24) |
| `eq` | `low_db`, `mid_db`, `high_db` (-18..18) |
| `filter` | `cutoff` (20..20000), `q` (0.1..20), `kind` (`lp`\|`hp`\|`bp`) |
| `drive` | `amount` (0..1) |
| `limiter` | `ceiling` (0.1..1), `release` (0.005..0.5) |
| `delay` | `time` (0.001..2), `feedback` (0..0.95), `mix` (0..1) |
| `reverb` | `size` (0.05..1), `decay` (0..0.98), `damp` (0..1), `mix` (0..1) |
| `width` | `amount` (0..2) |
| `flipnote_speaker` | `preset` (0..7), `drive_db` (-12..40), `hiss` (0..200), `out_db` (-24..12), `auto_level` (0\|1), `gate_db` (-90..0), `low_hz` (-1..4000), `high_hz` (-1..4000), `presence_db` (-12..12), `sparkle` (0..200), `alias` (0..100) |

`flipnote_speaker` is a mono in/out primitive ported from the canonical DSP in
`FlipnoteSpeaker/src/flipnote_speaker.c` (ISC, Cashmere): 32720 Hz ADC
resample, DC blocker, speaker EQ, gated mic hiss, fixed gain, int16 hard clip,
optional 3.7 kHz anti-alias blend, point-sample to 8180 Hz (HF folds down),
IMA ADPCM round trip (predictor 0, step 0), step-scaled grain, zero-order hold
and band-limited resample to host rate. Stereo input is downmixed to mono and
duplicated, like the LV2 wrapper. Verified bit-exact against the original C
LADSPA reference across presets and control settings (within f32 output
rounding, ≤ 6e-8). This is compiled Rust code from source, not a loaded `.so`.

`kind: instrument` is reserved, not yet implemented: voices still come from
samples, VST3, SF2 and `.chip`.

## Shipped role effects

Data files in `share/synth/` are embedded into the binary so playback works
with a missing data directory. Each definition is named after the original
effect it stands in for (e.g. `Fruity Reeverb 2`, `Fruity Parametric EQ 2`)
and carries `origin` + `credit` fields, so the source name stays visible even
when the original VST3 is missing. These are honest Circolate-native role
substitutes, not bit-exact emulations.

`crates/circolate/src/synth/library.rs:resolve_name` matches a shim target by
normalized name/slug (so `Fruity_Parametric_EQ_2` resolves to the
`Fruity Parametric EQ 2` definition). User overrides in layered `synth/`
directories take priority by name.

One shipped definition is a **source-faithful port** rather than a role
substitute: `Flipnote Speaker` (`share/synth/flipnote_speaker.synth`) carries
the upstream ISC credit and the exact eleven controls of your FlipnoteSpeaker
project, compiled into the `flipnote_speaker` primitive. It does not require
`bin/flipnote_speaker.so` or any system plugin install.

No definition exists for plugins whose semantics are unknown (`OTT`,
`iZotope Trash 2`, `Stutter Edit 2`, `MAutoPitch`) — those stay unresolved
shims. Set `CIRCOLATE_VST_SHIMS=1` to opt back into the old VST3 fallback
mapping for comparison.

Native chains go through the same shim chain routing, mixer bypass state and
4-second idle-tail gating as VST3 shims.

## Builder

`circolate synth build <dir> [--out FILE.synthpack]` walks `.synth` source
folders, parses strictly (unknown directives/keys/ranges fail), checks for
duplicate names, and optionally emits a JSON `.synthpack` bundle.
`circolate synth list` prints loaded definitions.

- Touches `.bank`/`.patch` only as chip material, never as `.synth` input.
- **Never** attempts to translate binary VSTs into `.synth`.

## Guardrail

The failure mode to avoid is turning `.synth` into a general-purpose modular
DSP DSL that grows as fast as the shim layer did. Fixed primitives, strict
validation, honest names, and one owner.
