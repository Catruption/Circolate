# GUI Editor Ideas

Status: design notes for a future native Circolate editor. This is not an
implemented spec; it captures the direction to prototype against.

## Why a GUI

Halotext remains a good terminal-friendly player/format: lightweight, text,
and easy to inspect. The shape editor is different. It needs a real canvas for
pixel-accurate curve editing, measure grids, waveform context, playhead sync,
and property overlays. Braille/terminal curves are only suitable as a small
read-only preview, not as the editor.

The editor should be a native GUI window. The existing CLI/TUI stays the
lightweight player.

## Core model

The editor separates **gesture** from **sound source**.

- **Shape**: continuous Bezier curves over musical time (measures/beats).
  The shape is the musical intent and can continue through silence.
- **Source regions**: clip-like markers placed on the shape: instrument,
  sample, silence, or another source. Regions assign what realizes the shape
  without breaking it.
- **Triggers**: note/sample onsets. A region must define whether a boundary
  retriggers or continues an existing voice.

This is similar to video clip editing on a linear timeline, except the edited
gesture is a curve over that timeline.

## View

One window, one timeline, one playhead, two modes:

- **Listen**: lightweight playback/inspection view.
- **Shape**: edit curves, regions, markers, and pattern instances.

The same transport, ruler, selection, zoom, and current time/measure/BPM readout
are shared by both modes. A detached popout can be added later, but it should be
the same view detached, not a separate editor with its own timeline.

## Time and structure

Halotext's measure system is the main organizing strength.

- **Measure-first ruler**: bars/beats (`1.1`, `1.2`, `2.1`...) are the primary
  grid. Patterns snap to measures.
- **Two time readings, one playhead**: musical time (measures) and real time
  (seconds). Tempo ramps/resets change real duration while measure structure
  stays intact.
- **Sections/loop blocks**: named measure ranges (`intro`, `loop A`, `reset`)
  visible on the ruler.
- **Tempo**: shown as a selected overlay/curve or event detail, not a permanent
  lane. Tempo belongs to the song timeline and can be edited at any measure.

## Lanes and shared events

Instruments get lanes/regions. Song-wide properties do not get their own full
tracks by default.

- **Ruler/event strip**: tempo changes, resets/loops, section markers, lyrics,
  filters, cues, and other shared events are attached to measures/beats.
- **Optional pinned Song/Event strip**: a collapsible strip under the ruler for
  dense projects. It holds non-instrument events together.
- **Scope rule**: shared/global = measure-attached event; instrument-specific =
  pattern/region override on that instrument.

## Patterns

- A **pattern** is a reusable block with length in measures (for example 4
  bars), edited in the shape view.
- Arrangement is done by placing **instances** on instrument lanes, snapped to
  measures.
- Instances may have local **overrides** (instrument/sample, pitch, filter,
  attachments, etc.).

Overrides must stay visible and non-destructive:

- right-click for speed, inspector for clarity
- badges/chips on overridden instances
- base-vs-override diff with reset
- "make unique" (detach) and "push to pattern"

## Property language

Properties can use curves, but they should not all look identical. Same curve
engine underneath, different visual language on top.

- **Pitch**: position/path (main Bezier line).
- **Volume**: mass/weight (filled envelope/bar height).
- **Pan**: distance from center line.
- **Cutoff**: opening/closing boundary/ceiling.
- **Resonance**: edge sharpness/glow at the cutoff, not another big spline.

Rules:

- show one active property in edit mode; others hidden or faint ghosts
- defaults invisible unless deviated from
- instrument/pattern base is normal; placed instance changes are overrides

## Cycles / modulation

Support procedural modulation for vibration/cycles:

- **Modes**: bounce/reflect, wrap/loop (phase reset), one-shot.
- **Controls**: rate (beats/measure or Hz), range/depth, phase/start, end,
  fade-out, asymmetry.
- **Bake**: convert procedural cycles into editable per-cycle points. Baking is
  explicit and non-destructive.

Default to measure-synced rate/end so modulation lines up with Halotext
structure.

## Editing ergonomics

Avoid graph-editor failure modes:

- auto-frame selection
- always-visible measure grid
- one curve/lane/property at a time
- no 0-10000 default axis
- drag points directly; numbers secondary
- immediate playback feedback

Useful macro edits before node-level editing: transpose, stretch/compress to N
measures, scale energy, duplicate every N bars, mirror contour.

## Format direction

Do not force the new gestural model into Halotext.

- **Halotext**: portable/legacy/analyzable event format. Keeps measures,
  tempo maps, lyrics, events, rendered structure, and export/playback value.
- **New project format**: editor-native state. Keeps Bezier shapes,
  modulators/cycles, source regions, pattern instances/overrides, baked points,
  and UI-relevant metadata.

Paths between them:

- import Halotext/audio into a simple project baseline
- compile/export project to Halotext and/or rendered audio

## Suggested backend

- **Workspace split**: keep `circolate` (CLI/TUI/formats/timing/player) and add
  `circolate-gui` (native editor).
- **GUI stack**: `eframe` + `egui`, custom `Painter` canvas for the timeline.
- **Renderer**: start with `glow` (OpenGL), not `wgpu`.
- **Audio sync**: reuse Circolate player/timing/render code; UI talks to audio
  over channels with one playhead source of truth.

The small HTML prototype at `/tmp/opencode/shape-editor-prototype.html` is only
an interaction sketch; the real editor should be native.

## Prototype status

`crates/circolate-gui` is a native `eframe`/`egui` prototype of the direction
above. It currently has:

- one measure-first timeline with a draggable playhead and BPM/bar/seconds
  readout
- **Listen** and **Shape** modes that share transport, ruler, playhead, zoom and
  audio; Listen shows changed curves read-only
- timeline **zoom and pan**: wheel zooms around the pointer, Shift+wheel or
  horizontal wheel pans, toolbar buttons for zoom in/out, Fit whole scope, and
  Frame selection (auto-frame the selected point, curve or instance; key `F`,
  `Home` fits). Bar and beat grid stays visible and thins out when zoomed far
  out
- **undo/redo** (toolbar buttons, `Ctrl+Z`, `Ctrl+Shift+Z` / `Ctrl+Y`): every
  edit is one step, including point drags, handle drags, instance moves,
  inspector fields and text edits; a drag or typing session counts as one step
- per-property Bezier curves (**pitch**, **volume**, **pan**, **cutoff**,
  **resonance**) with one active property at a time and faint ghosts for the
  other changed properties
- distinct visual languages: pitch line/path, volume filled mass, pan offset
  from the center line, cutoff ceiling boundary, resonance glow on the cutoff
  edge; defaults stay hidden until they deviate
- procedural **cycles** per property (bounce/reflect, wrap/loop, one-shot;
  rate in beats per cycle or in Hz — the unit switch keeps the speed and Hz
  follows the tempo; depth, phase, end bar, fade-out, asymmetry) with an
  explicit non-destructive **Bake to points** / **Unbake** (bake samples denser
  for fast cycles)
- macro edits: transpose (pitch), mirror contour, scale energy, fit to N bars,
  duplicate every N bars
- source regions under the shape (instrument / sample / silence) with a
  retrigger / continue setting per boundary: click a region to cycle its
  source, right-click to toggle retrigger, or add/edit/remove regions
  (kind, start, end, retrigger) in the inspector
- a Song/Event strip with editable tempo/marker chips (drag to move; label,
  bar and BPM editable in the inspector)
- named **sections** on the ruler above the plot (`intro`, `loop A`, `reset`,
  `loop B` by default); loop blocks are tinted and marked `[loop]`; click to
  select, add/edit/remove in the inspector
- **patterns** (named, length in bars, own curves/cycles) and placed
  **instances** on instrument lanes, with non-destructive **overrides**
  (instrument, sample, transpose, volume, pan, cutoff, attachments), chips on
  overridden blocks, base-vs-override diff, reset, **Make unique**, **Push to
  pattern** (transpose/volume/pan/cutoff become pattern curve edits; source and
  attachment overrides cannot live on a pattern, so a push clears them and the
  status line says so). Right-click an instance for quick actions: reset,
  make unique, push to pattern, edit pattern, transpose ±1, delete. Patterns
  can be added (switches to the new pattern) and deleted (with their instances)
- editor-native **project save/load** as JSON (`Project::to_json` /
  `Project::from_json`, with version check and normalization)
- audio loading through the Circolate core, including real waveform display,
  BPM/split analysis, and simple mono preview playback via `cpal`

The GUI source is split into `main.rs` (entry), `model.rs` (project model,
curves, cycles, patterns, JSON), `audio.rs` (preview playback/waveform), and
`app.rs` (canvas drawing, interactions, inspector).

Halotext import/export, multi-lane patterns in one view (pattern editing is a
scope switch on the same timeline), and shape-driven audio rendering/playback
(the transport plays a loaded audio file; shapes do not make sound yet) are
still next steps.

Canvas bands from top to bottom: top toolbar (mode, scope, property, audio,
zoom), Song/Event strip caption and tempo chips, sections strip, plot (grid,
waveform, instance lanes, curves, playhead), bar numbers, region strip, status
bar.