# Feature comparison and Windows handoff (2026-12-29)

## Ground rules

- **AssettoCorsaRally-Launcher** (source-available, reuse forbidden) and
  **CM-ACR** (MIT) are subjects of a feature comparison only. No code, UI, text
  or images from either goes into `acr_telemetry` or `shakedown-engineer`.
- **acr-quick-drive** is the reference for stage preview technique, below.

## Feature comparison

Taken from the two projects' user documentation, not from running them.
"Library" means done but without a screen yet. The "Our apps" column was brought up
to date on 2026-12-30; open work is in [BACKLOG.md](../BACKLOG.md).

| Feature | ACR Launcher | CM-ACR | Our apps |
|---|---|---|---|
| Telemetry recording and export | – | – | Yes |
| Lap/run graphs, overlays, math channels | – | – | Yes |
| Damper, brake, ABS/TC, balance analysis | – | – | Yes |
| Track map from telemetry, corner list | – | – | Map: yes, and a GeoJSON tool; corners: library |
| Run-to-run time delta and sectors | – | – | Library, `compare_runs` tool |
| Live timing, overlay, phone dashboard | – | – | Yes |
| Recordings library | – | – | Yes (launcher) |
| View saved setups | Yes | Yes | Yes (both apps) |
| Compare two setups | Not documented | Decoded values only | Yes |
| Edit setups and write them to the save | Yes | Brake bias only | Changes the assistant recommends; no free editing |
| Import/export single setups | Yes | Yes | No |
| Setup notes, tags, favourites | Tags, favourites | Notebook, favourites | Notes: library; no tags or favourites |
| Setup revisions linked to runs and driver feedback | Not documented | Notebook with times and comments | Library |
| Stage list with photo and route map | Yes | Local artwork | No, see below |
| Personal times and medals from the save | Yes | – | Best result per challenge (launcher); no medals |
| Pacenote viewing and editing | Yes | – | Pacenote voice/course code only, no editor |
| Start the game | Yes | Not documented | Yes |
| Start directly into a stage | Yes (experimental) | – | No |
| Mod, stage and livery management | Yes | Yes | No |

### Agreed scope (2026-12-29)

Setup management is the key focus: what a rally engineering team produces is a
tuned setup per stage, surface and condition, together with driver feedback.
Analysis, run comparison and maps are evidence for that.

In priority order:

1. Setup development in `shakedown-engineer`: revisions with reasons, per car,
   stage, surface and condition; runs and driver feedback linked to the revision
   driven; revision comparison; coverage of what is approved or missing; service
   sheet export.
2. Stage list with photo and route map, linked to the setups and recordings for
   that stage.
3. Personal best times per stage and car, as a reference beside a run.

Excluded: mod, stage and livery management, quick launch, medals.

Writing setups into the game's save was open then. shakedown-engineer has done it since,
for changes its assistant recommends, and the game loads them.

## Stage previews: technique

Reference: <https://github.com/generaljudas/acr-quick-drive> (`docs/stage-previews.md`,
`preview/`, `build/IndexPreviews.py`), MIT for its original code. Its menu
process (`app/StandaloneMenu.py`) is GPL-3.0-or-later and its bundled
Contour/Remixer parts have their own terms: do not take code from those.

How it works there:

- `DT_TracksVariants` holds texture handles; the first is the panorama photo and
  the third the route map, resolved through `DT_TracksTextures`. Look up by exact
  variant ID, since world and texture names are ambiguous.
- A build-time indexer records, per variant, the pixel format, size, file offset,
  compressed block sizes and SHA-256. The index holds no image data.
- At run time a small Rust helper reads only those byte ranges from the player's
  own game files, verifies the hash, decompresses the Oodle blocks with
  `oozextract` (MIT), decodes BC7/DXT5 with `texture2ddecoder` (MIT or
  Apache-2.0) and returns BGRA pixels.
- The index is valid for one Steam build only (26756580 when read). On a hash
  mismatch the preview is missing and nothing else breaks.

Proposed shape for us:

- A UI-free `acr-stage-preview` crate: `index` parsing, `read_preview(game_dir,
  variant_id, kind) -> Result<Rgba, PreviewError>`, bounds and hash checks before
  decoding. Decode off the UI thread and drop stale requests while browsing.
- Never commit or redistribute decoded game images.
- When game art is unavailable, draw the route from our own data: the shapefiles
  in `reference_tracks/`, or a recording's world position. This part needs no
  Windows machine or game files.

## For the Windows session

Nothing below can be checked on the Linux machine.

1. Build and run both apps; run `cargo test --workspace` in both repos.
2. Record a full stage. Keep the `.rkyv`, `.graphics.rkyv` and `.json` files and
   the CSV export: there is no full-length capture on the Linux machine.
3. On that capture, check car and track names from the statics block, and whether
   `distance_traveled` in the graphics stream is populated.
4. Check that `CarSetupsDataSaveSlot.sav` is found and parsed on the current build.
   Then save one setup, change a single value in the game, save it again, and keep
   a copy of the file after each step. Note the in-game value, unit, minimum,
   maximum and step for each parameter you can: the save holds values only.
   Also compare the car and stage IDs in the save with those in a recording.
5. Previews: note the installed Steam build ID, confirm the texture handles above,
   and generate our own index for that build.
6. Check starting and stopping child processes, hotkeys, and the installer.

### `acr_telemetry`: untested on Windows

None of this repo's Windows code was compiled or run while it was changed. Since then,
Windows CI passes, the launcher opens in debug and release builds, controller buttons and a
keyboard shortcut start a recording with the game in full screen, and real recordings were
exported to CSV and `.ld` (see #8). Rows not covered by that are still open. Line
numbers are as of 2026-12-29; the names are there in case they move. `L/` is
`crates/acr-launcher/src/`.

| Where | Assumed | How to test |
|---|---|---|
| Whole workspace, `.github/workflows/test.yml:41` | It compiles and the tests pass with MSVC | `cargo test --workspace --locked`, then `cargo build --release -p acr_launcher` |
| `L/process.rs:131` `spawn_hidden` | Moving `creation_flags(CREATE_NO_WINDOW)` into a `cfg(windows)` block changed nothing | Start and stop every tool from its tab; no console window may flash |
| `L/process.rs:88` `open_external` | Same `explorer <target>` call as before, now shared by all tabs | Launch AC Rally, Open folder, Open dashboard, Open plot |
| `L/process.rs:207` `is_process_running` | Only gated, not changed; the game is `acr.exe` | The launch button disappears while the game runs |
| `L/process.rs:103` `spawn_detached`, `L/sde.rs:44` `find_app` | `sde-app.exe` lies next to the launcher or at the chosen path; it opens the file given as first argument; it survives closing the launcher | Recordings and Setups tabs: Open in Shakedown Engineer, also with spaces in the path |
| `L/setups_panel.rs:75` `default_save_path` | `%LOCALAPPDATA%\acr\Saved\SaveGames\CarSetupsDataSaveSlot.sav`; elsewhere the user picks the file | Setups tab fills on start; compare names, surface, stage and date with the game. The file's modification time must not change |
| `L/savegame.rs` | Layout known from one 0.7 save | Load a save from the current build, and one written while the game runs **Checked on 2026-12-30** with a current save (7 cars, 26 setups). Still open: one written while the game runs |
| `src/main.rs:93`, `src/status.rs`, `L/status_pill.rs` | The game's status field tells driving from menu and pause; a second without live frames means idle | `acr_recorder --status-json` through menu, stage start, pause, restart, stop: compare with `docs/STATUS_JSON.md` |
| `L/recorder_panel.rs:246`, `L/telemetry_bridge_panel.rs:210`, `L/track_match_panel.rs:221`, `L/analysis_export_panel.rs:203` | Status texts follow the JSON lines; older tools still work by text matching | Run each tab; repeat with the `.exe` files of the last release next to the new launcher |
| `src/export/meta.rs:28` | The game fills track, car and player name | Read rows 2 to 4 of an exported CSV, and the `.ld` details in MoTeC i2 **CSV checked on 2026-12-30:** track, car and driver are filled |
| `src/export/distance.rs:26` | `distance_traveled` is filled, and graphics samples follow the recorder's 16 ms rule | Export a full stage. Either the last column is `distance_traveled` and its end matches the stage length, or stderr says why not; report that reason **Checked on 2026-12-30** on a 65 s recording: the column is there. Still open: a full stage |
| `src/export/distance.rs:100` `check_positions` | `car_coordinates` and tyre contact points use the same axes | A "positions disagree" message on a normal stage means this is wrong |
| `src/notes.rs:288` `update_notes_json` | Renaming over an existing file works while nothing holds it open | Edit label and notes twice; check that other keys in `.notes.json` stay |
| `L/recordings.rs` `delete`, `L/recordings_panel.rs` `recorder_in_the_way` | Nothing is deleted while `acr_recorder` runs, however it was started | Checked on 2026-12-30 with the game running: refused for a recorder started by hand and idle for over 10 s, and for one started from the launcher |
| `ui/app.slint` | Layout holds with Windows fonts and scaling | Recordings tab checked on 2026-12-30: smallest window size, 100 % and 150 % scaling (set in Slint), with the delete question open. Still open: the other tabs |

Not built here, on purpose: starting the game directly into a stage, writing setups,
stage previews, and any search for game files beyond the one path above.
