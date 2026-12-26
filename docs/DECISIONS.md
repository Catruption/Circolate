# Design decisions

One line per decision, plain English. Update as decisions change.

## Format identity

- Halotext is the source of truth for: song structure, arrangement, notes, instrument references, and FX chain structure.
- Halotext is NOT the source of truth for: audio content, VST state blobs, images, soundfonts.
- Binary content stays as files: `.wav`, `.mp3`, `.flac`, `.sf2`, `.state`, `.jpg`, `.png`.

## Sections and brackets

- `{ }` = declaration sections (`Config`, `Fallbacks`, `BlockArray`). Line-oriented.
- `[ ]` = measure-sequential sections (`BlockList`, part bodies, `Lyrics`). Each line is one measure of song time.
- Gutter in the editor: line numbers inside `{ }`, cumulative measure numbers inside `[ ]`.

## Sample and instrument references

- Sample files use `.wav` extension but may be FLAC, MP3, or OGG internally. The extension is advisory; the decoder content-sniffs.
- VST reference form: `ƒ'<sidecar_stem>.vst3'` where `<sidecar_stem>` is the `.instrument` file's stem (e.g., `MODO_BASS.instrument` → `ƒ'MODO_BASS.vst3'`). This is the **intent name** — what the part was originally meant to play.
- VST sidecar lookup: `MODO_BASS.instrument` carries `Plugin: 'TAL-NoiseMaker'` meaning TAL-NoiseMaker actually loads in its place. The loader aliases `MODO_BASS.vst3` → sidecar → `plugin_path`, so playback uses TAL-NoiseMaker.
- VST paths are resolved in exactly one place: `deps::registry::paths::effective()`, consumed by `PluginTable`. `CIRCOLATE_PLUGIN_PATH` / `VST3_PATH` override the configured search paths. The default roots include only `plugins/` and `plugins/vst3`, resolved relative to the repo/install root. Git-ignored local stashes are never built in; opt into them with `CIRCOLATE_PLUGIN_PATH`, `VST3_PATH`, or a user root set in `CIRCOLATE_USER_ROOT` / `directories.json`. A sidecar's `Plugin:` is either a canonical name or a **relative** bundle path (`plugins/Foo.vst3`); both are resolved through the same Circolate search roots, with a packaged `plugins/` copy taking priority. Absolute paths are rejected before any filesystem access. Generated sidecars and converter warnings never emit an absolute VST, SF2, state, or artifact path. A legacy recorded `Path:` is parsed but never used for loading, embedding, or `requires.json`.
- One VST host is instantiated per `iid`. Aliases (`Sawer.vst3`, `Surge XT.vst3`, sidecar path) share that host; only the canonical `part.sample_path` is registered in the mixer so per-part faders and mute/solo work.
- SF2 alias specs (`X.sf2#6` and `samples/X.sf2#6`) share one `iid` and one engine, registered under the canonical `part.sample_path`. The continuous SF2 mix pass reads `part_volume` through that mapping.
- The canonical mixer key everywhere — note scheduling, chip patch banks, VST/SF2 iid registration, and TUI headers — is `part.sample_path`, not the halotext call name. It has one accessor, `player::mixer_key(part)`; call names are only for patch-source lookup. A parsed part header `%vol` now feeds `HalotextPart::default_vol` when a note omits its own `%`.
- Every installer returns a typed `InstallCounts`/`InstallReport`. `loaded` counts instantiated hosts/engines, never map aliases; `failures` carries reasons so the render summary and future CLI output read from the same truth instead of re-deriving counts from logs.
- `mixer::state::MixerState` is the single mutable mixer-state container (volume, mute, solo, shim bypass). `part_volume` and `mute` are now thin TUI facades over its global instance; live playback clones that handle, while `render_offline` constructs a fresh default. Audio readers in the engine, chip player, voices, VST and SF2 mix passes all use the injected handle, so a render depends on the project rather than on stale UI fader state.
- A shim is identified by `(line, target)`, the same pair shown in the tracker. Right-clicking the `@` marker bypasses the whole visible chain; left-click expands it, and right-clicking an expanded shim bypasses just that one. Bypass lives in `MixerState` (cleared by `c`, absent from offline renders), and the engine consults it per shim in `process_shims`: a disabled shim leaves its scratch buffer untouched so the dry signal passes to the next stage. Shim hosts are keyed by line as well as target/settings so one line's bypass never silences the same effect on another line.
- SF2 reference form: `ƒ'instruments/X.instrument'` (sidecar form) **for now**. Flattening to `ƒ'X.sf2'(preset)` deferred — loader needs preset-aware lookup by basename.
- Sample reference form: `ƒ'X.wav'` (bare filename). Loader aliases bare filenames to the corresponding `samples.json` entry, so both `ƒ'X.wav'` and `ƒ'samples/X.wav'` resolve to the same sample during migration.

## Setup, directories, and diagnostics

- `deps::layout` is the one human-facing catalogue of Circolate directories. `circolate install` creates every user/cache/checkout root and writes first-run helpers; shipped system roots are reported but never created. A configured user root is never auto-created, so a typo stays visible in `doctor` instead of silently becoming a directory.
- Circolate-owned settings live in one localshare tree (`~/.local/share/circolate`): `directories.json`, `player_settings.json`, `fallbacks.json` overrides and the managed `plugins/`, `soundfonts/`, `halotexts/`, `instruments/`, `samples/`, `patches/` and `covers/` folders. The old XDG config paths are still read as fallbacks so existing installs keep their settings; nothing is written there any more.
- `directories.json` has one optional `user_root` (also settable with `CIRCOLATE_USER_ROOT`). Its subdirectories mirror the localshare tree exactly, so it can be copied between machines. Old per-type arrays are still read for compatibility but are never written again. The CLI `directories` command and the idle menu edit this single setting. Plugin roots still flow only through `deps::registry::paths::effective()` / `PluginTable`; `vendor/` is not a plugin source and recorded absolute `Path:` fields remain untrusted.
- `fallbacks.json` uses the same layered lookup: user root, localshare, then shipped system data. Plugin paths and fallback rules the user needs to set manually can live in the portable root instead of under `/usr/share`.
- `circolate doctor` is the read-only pre-flight: it prints the full directory inventory, plugin/SoundFont counts by root, fallback targets, config files and relevant environment. `circolate test --deps` is an alias for the same scan, and `circolate paths` prints just the catalogue. `--strict` makes `doctor` exit non-zero when nothing usable is present.
- CLAP plugins are hosted through `hosting::clap` and share `hosting::plugin::PluginHost` with VST3, so instruments, insert chains, shims and master effects accept both. A single `.clap` library can hold many plugins; the scanner lists its descriptors and resolves a plugin by id or display name. `plugins/lynx/` in the user plugins tree is the drop folder for the LYNX Plugins pack; LYNX's clean-room FL engines stay inside LYNX SHARE, so the pack provides LYNX-named substitutes, not exact Fruity effects.
- Editable roots and always-checked roots are shown separately. The idle menu and `circolate directories` show the one user root as editable, and list built-in plugin, SoundFont, halotext, sample and chip roots below it, using `effective_candidates()` / `soundfont_roots()` as their source. Those paths are valid drop locations without copying files or editing JSON; anything inside the user root or a legacy root is filtered out so each location appears once. Source-checkout roots are excluded from this user-facing list: they remain available to the scanner during development, but their absolute paths are machine-specific. TUI users can scroll the built-in list with PgUp/PgDn or `[`/`]`.
- The idle menu has no hardcoded navigation bound. Its lower panel shows the live log bus; selecting EDIT DIRS opens a nested submenu that replaces it with the directories editor (Esc/q returns to the main menu). Each option carries one selectable argument, cycled with Left/Right and shown beside its label; only that argument is passed when Enter runs the option. INSTALL DIRS, DOCTOR and FETCH PLUGINS run in background threads and report through structured log events, never `println!`/`eprintln!`: the menu passes `--log-only` so details land in the idle log panel, while headless CLI calls keep their terminal output. The TUI raises the `deps` log category to Info so those events are visible. While editing the user root, Left/Right/Home/End instead move a visible insertion cursor; Enter/Esc still save and leave edit mode.
- Logs are mode-dependent: interactive sessions use a ring buffer consumed by the log overlay, headless commands use stderr, and either mode can append TSV via `--log-file` or `CIRCOLATE_LOG_FILE`. Every emitted key is registered in `src/log/spec.rs`; `docs/LOGS.md` is generated from that table.
- Live playback logs the chosen audio device, source open, parse counts and typed install summary. Offline renders log start, duration, realtime factor, peak and clipping. Speed changes are logged instead of being visible only in the perf overlay. Renders still depend only on project state: TUI faders are never inherited by `render_offline`.

## Fallbacks

- `share/fallbacks.json` is NOT a sidecar. It's a global registry with download/install scripts. It survives.
- `requires.json` is a per-project *export* of that registry. It gets replaced by the `Fallbacks { }` section.
- `Fallbacks { }` keys match reference keys (`<sidecar_stem>.vst3`). Values are the substitute plugin (`<plugin>.vst3`).
- `Gain:` on a fallback is a loudness compensation for the substitution, not the original plugin's gain.
- **Gap (deferred)**: loader doesn't consult `Fallbacks` when a sidecar's `plugin_path` fails. If the substituted plugin isn't installed, playback fails. VST absorption project will fix.
- **Gap (deferred)**: original plugin preference. Even if `MODO_BASS` is installed, the sidecar's `plugin_path` (`TAL-NoiseMaker`) is used. VST absorption project will store intent separately and prefer original if installed.

## Sample file format

- `.wav` extension is advisory. Content-sniffing handles FLAC/MP3/OGG.
- Loop points are stored in the halotext (`loop: A..B` on the `ƒ` reference) because FLAC has no standard loop metadata and pack-exported WAVs often lack `smpl` chunks.
- Loop migration: deferred. `samples.json` carries loop data until the `loop:` halotext field ships.

## Effects

- Shims are attached to calls today. Moving them to definitions is a later refactor.
- Empty shims (`@<ƒEQ2()>`) mean "there's an EQ in the chain, dial it." Not malformed; settings are unknowable for Fruity natives.
- Comma-chained shims (`@<ƒEQ2(), ƒReverb2()>`) are equivalent to consecutive `@<...>@<...>`. Both parse; the comma form is preferred for readability.

## Soundfont presets

- Reference form: `ƒ'X.sf2'(preset)`, or `ƒ'X.sf2'(bank, preset)` when bank ≠ 0.
- A `root:` named arg overrides the sf2's declared sample root: `ƒ'X.sf2'(0, root: 48)`.

## Chips

- `.chip` and `.patch` are NOT halotext. They stay their own format.
- Hardware definitions (`share/chip/*.chip.txt`) ship read-only with the release inside the share data tree; they are never generated into localshare. User-authored chip patches live in localshare `patches/` (or `<user root>/patches/`).
- Chip semantic parameters (`pitch`, `amp`, `filter`) are an additive layer on the existing format, not a redesign.
- Patches can be semantic, native, or hybrid. Semantic patches are portable across chips.

## Deferred

- SF2 reference flattening (`ƒ'instruments/X.instrument'` → `ƒ'X.sf2'(preset)`).
- Sample loop migration (`samples.json` loops → `loop: A..B` in halotext).
- Filesystem walk for sample discovery (replaces `samples.json` reading).
- VST absorption (`Instruments {}` section, `.instrument` files gone).
- `fidelity.json` absorption (project-dependent, `Carol Roll` needs per-channel state preserved).
- `Include` for multi-file projects — designed, not implemented.
- Cross-measure "move scattered notes" — cut-paste-fix until painful.
- Operators (`+ - * ± ^ :count`) — format supports, playback doesn't.
- Format-on-save — command exists (`Ctrl+Shift+I`), not auto-on-save.

## Shape editor (circolate-gui)

- The editor has one model of the shape: **bend curves**. A segment has one `bend` number in rad/bar and is a circular arc. Positive bends up. Bends clamp at the semicircle limit. There is no Bezier type and no handle pairs. Curves draw as plain lines, with no fill under or above them.
- **Splits are the source of truth.** Each split owns the slice that starts at its time, and the slice carries one instrument name or silence. The old `regions` list is legacy: it loads, but the editor does not use it for display or editing.
- The **first split is pinned at the start** (x = 0). It cannot be dragged or removed. Files with no split at the start get one on load. Old splits without an instrument name load as `default`.
- **Colors:** black background, dark grey grid, light grey key-note Hz labels, white curve nodes, white vertical split lines. A split marker sits on the curve at the split's time: a short vertical line just above the curve (it stops before the curve, so it never clips it), white at the curve and fading to the instrument color at the header. The header node on top shows the split's owner. A split is a short vertical line that crosses the curve: it ends a little below the curve and farther above it. An edge node sits on top of the line. The edge node of a split connects to the next split's edge node with a dotted line that follows the curve, so the two splits read as one slice. Dragging an edge node moves that split (it resizes the slices on both sides). A middle node sits on the dotted line between the two edge nodes, and the slice name (header) sits above the middle node in 14 px text. Dragging the middle node shifts the whole slice (both splits together) inside the room between its neighbors. Slice 0 cannot shift because its first split is pinned at the start. Moving a slice out on its own (transplant) is later. The name is hidden on narrow slices unless that slice is selected.
- **Instrument vs silence:** the default instrument is named `default` and draws as a solid white line. Instrument slices are solid in their instrument color. Silence (empty instrument name) draws as dashed white. So solid white = default instrument, dashed white = silence only.
- **No Listen/Shape modes.** Transport and editing are always available. The bottom source-region strip is removed; the inspector has a splits/instruments list instead.
- **The shape editor shows only the pattern shape and its slices.** Song-level items (tempo/event chips, the section ruler, pattern/instance lanes) are not drawn on the canvas. They are for a song composer, not the pattern editor, and the canvas does not update with edits there. The data stays in the project file and in the inspector lists.
- **Left panel: instrument tree.** Rows are Instruments → Tracks → Patterns, plus a faint "+ blank pattern (loops last)" row at the end of each track. The top `+` opens "Plug instrument into project" with the built-in instrument names (the plugin scan is not wired yet). Right-click an instrument: Create new track / Remove from project. Right-click a track: Create new pattern / Track properties / Delete track. Right-click a pattern: Open in editor / Duplicate / Delete. Clicking a pattern opens it in the editor; clicking an instrument or track shows its settings in the Inspector. Tracks and instruments are stored in the project file next to the existing pattern list; patterns not owned by a track show under "Patterns not in a track".
- **The canvas reads like a music editor.** A ruler above the plot shows bar numbers and beat ticks; bar lines are stronger than beat lines, 16th lines are faint and only show when wide enough. Every other bar has a light band, and the bar under the playhead is warm. The top bar shows the tempo at the playhead, 4/4, bar count, length in seconds, and bar/beat position. While playing, a beat lamp and a playhead glow pulse with the metronome; beat 1 is gold and stronger. A small bar.beat tag sits beside the playhead pointer. Clicking the ruler moves the playhead.
- **Transport matches the player keys:** Right plays forward, Left plays reverse, Space is play/pause, Home stops to the start, `[`/`]` move to the previous/next bar. A second press in the same direction pauses, and fast presses step through 1x, 4x, 16x. Up/Down change preview volume by 5%, M mutes.
- **Mouse map:** left-drag a node moves it; left-drag a curve body bends the segment; double-click a curve adds a node; right-click a node removes it (endpoints stay); right-click a curve or bend grip straightens it; middle-click adds a split; middle-click a split line removes it (not split 0); wheel between splits pushes the left split left or the right split right by one beat step; Ctrl+wheel zooms; Shift+wheel or horizontal wheel pans.

## Shape editor and halotext blending

- Halotext keeps its full blending: it mixes any number of sources, with crossfades and ramps. The editor does not remove or limit this.
- The **pitch curve is the backbone** of the editor and stays simple. Each other backend feature is an **optional curve layer** on the same pattern timeline, using the same bend-curve model and editor controls.
- A layer with **no points set is off**. The backend ignores it, and the frontend does not show it. This matches the rule "unset = ignore".
- Do **not** put blend data on curve nodes. Nodes stay pure (x, y, bend). Extra data on nodes would share handles with pitch and be invisible to the user.
- Do **not** give each feature its own pattern. Layers share one timeline, so they add no lanes and no extra space. Only the active layer is shown for edit; other set layers stay as faint ghosts.
- The editor shows one layer at a time. A blend slice is not edited on the canvas; it is marked with a simple chip (for example "blend: 3") and edited in text or in a small list. Saving from the GUI must keep unknown blend data as-is, so nothing is lost.
- Backend combination stays simple and per sample: offsets add, scale factors multiply, and missing layers add nothing. How note slides draw is decided later; they can use the same curve and points.

## What deletion means

- "Drop X" = X doesn't ship. Not migrated to a new form, just gone.
- `instruments/*.instrument`, `inserts/*.instrument`, `samples.json`, `requires.json`: dropped after their replacements ship.
- `fidelity.json`: dropped after halotext carries its data.

## Editor Integrations & UX (The LSP Blueprint)

*Status: Planned. The parser is stable, but tooling is needed to make editing pleasant.*

### Architecture
- **One Server, Two Clients:** We use a Language Server Protocol (LSP) written in Rust (reusing `spec.rs` and `formats::halotext`). Kate and VS Code get thin plugins (~300 lines each) that just map keystrokes to LSP `workspace/executeCommand` calls.
- **Scope:** The LSP strictly scopes structural queries using the `[ ]` brackets. Commands like "select all C5s" default to the current `[ ]` part body.

### Glyph Input (The Leader Key)
Since Halotext uses non-standard Unicode glyphs (`§, ƒ, ¶, ₨, ¥, ₥, ¢, α, ♪, ♫`), typing them requires a plugin solution.
- **Leader Mode:** `Ctrl+\` (configurable) opens a one-shot glyph input mode.
- **Behavior:** The status bar flashes "GLYPH". The next keypress maps to a glyph (`S` → `§`, `F` → `ƒ`). Unmapped keys cancel the mode. `Esc` cancels. 
- **Discovery:** `Ctrl+Space` opens a standard completion popup listing all fields and their glyphs.
- **Scope:** Only active in `.halo.txt` / `.halotext` files.

### Keybindings & Operations (LSP Custom Commands)
These apply to either the text selection or multi-cursors. 
- **Note Edits:** `Alt+Up/Down` (transpose semitone), `Alt+Shift+Up/Down` (transpose octave).
- **Time Edits:** `Alt+Left/Right` (nudge subdivision), `Alt+./,` (extend/shrink duration).
- **Mix Edits:** `Alt+]/[` (volume ±5%), `Alt+; / '` (pan).
- **Duplication:** `Ctrl+D` (duplicate note in place), `Ctrl+Shift+D` (duplicate after).
- **Macro/Refactor:** `Ctrl+Shift+M` (Extract selection to a new `ƒmotif` definition and replace selection with a call).
- **Formatting:** `Ctrl+Shift+I` (Format-on-save: aligns commas, normalizes whitespace, orders fields. Manual trigger, not automatic).

### Visualizations & Audio Feedback
- **Gutter Numbers:** The editor must override standard line numbers. Inside `[ ]` blocks (BlockList / part bodies), the gutter shows the **measure number**, not the line number. 
- **Absolute Positioning:** Hovering a line inside a part body shows a tooltip: "Part measure 3. Plays at song measures: 4, 12, 36." (Via LSP Hover).
- **The Playhead:** The Circolate player broadcasts `active_notes` via `/tmp/circolate.sock`. The editor highlights the active lines in cyan.
- **Terminal 2-for-1:** Use Kate's built-in terminal panel to run `circolate play`. The playhead runs upward via socket, the terminal handles the live logs.
- **Scroll-on-Value (Kate Only):** Mouse wheel over `%78.1` changes it. (VS Code extensions cannot intercept native mouse events; VS Code uses `Alt+]/[` exclusively).

### Known Limitations
- **VS Code Mouse:** Extensions cannot intercept mouse wheel or click-drag in the Monaco editor. Features like "Alt+Click to select field" and "Scroll wheel to change value" are **Kate-exclusive**.
- **Multi-Cursor:** The LSP will iterate over all active cursors provided by the editor. If Kate's multi-cursor API doesn't expose column positions cleanly, scattered note edits may be limited to VS Code.
- **Current Playhead:** The existing `trackscript_playhead.py` uses PyKDE4 and must be ported to PyQt5/PyQt6 before it works on modern Kate.

### What not to do
- **No Piano Roll overlay:** Do not build a graphical grid. The text *is* the grid. 
- **No Parallel Model:** The plugin must never maintain a hidden list of notes. It reads text, modifies text, writes text. Undo/Redo must be native text undo.
- **No Drag and Drop:** There is no spatial representation of time.
