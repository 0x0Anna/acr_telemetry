# acr_recorder – configuration and behaviour

**acr_recorder** reads **Assetto Corsa Competizione** or **Assetto Corsa Rally** shared memory and writes high-rate telemetry to **`.rkyv`** files (plus optional sidecars). This page covers **where configuration lives**, **CLI overrides**, **sampling rates** (what is fixed vs what follows the game), and the main **`[recorder]`** options.

The same TOML file also holds **`[export]`** defaults for **acr_export**; see [EXPORT.md](EXPORT.md) for export-only keys.

---

## Configuration file location

Settings are read from the first file that exists, in this order:

1. `acr_recorder.toml` next to the **acr_recorder** executable  
2. `acr_recorder.toml` in the **current working directory**  
3. `config.toml` under the OS config directory: `~/.config/acr_recorder/config.toml` (Linux) or equivalent via `dirs` on Windows  

Copy and edit **`config-examples/acr_recorder.toml`** as a starting point.

Relative paths in the TOML are resolved against the **executable’s directory** (with a fallback to the current working directory if the exe path is unavailable). See `resolve_path` in the crate’s `config` module.

---

## Sampling rates (physics vs graphics)

These rates are **not** user-configurable in the TOML; they follow the recorder implementation and the game.

| Stream | Nominal rate | Notes |
|--------|----------------|--------|
| **Physics** | **~333 Hz** | Matches the ACC/AC Rally physics map update rate. Each successful shared-memory read appends one physics sample. The `.rkyv` header stores `333` as the declared sample rate. |
| **Graphics** | **~60 Hz** | When enabled, a graphics snapshot is taken at most about every **16 ms** while live data is present (time-based in the main loop), aligned with typical GraphicsMap cadence. The sidecar header stores `60` as the declared rate. |

The recorder can be started before the game: it waits for the shared memory. Samples are written only while the car is live. ACC reports this in its graphics status; AC Rally never fills that status, so there a sample counts as live when the car has fuel or revs. Menus and results screens are left out.

When the game is not providing data, the loop backs off (longer sleeps after repeated empty reads) to reduce CPU use and input lag.

**Progress output:** about every 5 seconds the recorder prints elapsed time, sample count, and an **effective Hz** (samples divided by elapsed wall time). That number should sit near **333** while you are on track with steady updates.

---

## Command-line flags

```text
acr_recorder [--graphics | --no-graphics] [--motec] [--status-json]
```

| Flag | Effect |
|------|--------|
| **`--no-graphics`** | **Disables** writing `*.graphics.rkyv`, regardless of `record_graphics` in config. Use this to save disk space or if you do not need distance/time-in-lap style channels from graphics. |
| **`--motec`** | Writes a MoTeC `.ld` directly instead of `.rkyv`; see [MOTEC.md](MOTEC.md). |
| **`--status-json`** | Prints state changes as JSON lines on stdout; see [STATUS_JSON.md](STATUS_JSON.md). |
| **`--graphics`** | **Forces** graphics recording **on**, even if `record_graphics = false` in config. |

If neither graphics flag is passed, the value comes from **`record_graphics`** in **`[recorder]`** (default **`true`**).

When graphics recording is on, stderr notes that GraphicsMap recording is enabled (~60 Hz, useful for Grafana / `distance_traveled`, etc.).

---

## `[recorder]` options (TOML)

| Key | Default (if omitted) | Meaning |
|-----|----------------------|---------|
| **`raw_output_dir`** | `telemetry_raw` (relative to exe/CWD) | Directory for `.rkyv` output. Created if missing. |
| **`notes_dir`** | OS default notes area (`%APPDATA%\acr_telemetry` on Windows, `~/.config/acr_telemetry` on Linux) | Where **`acr_elapsed_secs`**, stop helpers, and integration files used with **acr_export** / batch scripts live. |
| **`stop_file_path`** | Default stop file under the config-dir `acr_telemetry` folder | If this file **exists**, the recorder stops and removes it. Override to put `acr_stop` somewhere else. |
| **`record_graphics`** | `true` | Enables **`<stem>.graphics.rkyv`** alongside each physics file (unless overridden by CLI). |
| **`auto_stage_recording`** | `false` | If **`true`**, keeps running and writes one file per stage run; see [Automatic stage recording](#automatic-stage-recording). `ring_mode` is then ignored. |
| **`start_with_launcher`** | `true` | Automatic only: `acr_launcher` starts the recorder when it opens. |
| **`save_incomplete`** | `true` | Automatic only: keep runs known to have ended before the end of the stage. |
| **`min_stage_secs`** | `10` | Automatic only: discard runs with less driving time than this. Standing doesn't count. |
| **`retention_days`** | `0` | Automatic only: delete automatic recordings after this many days. `0` keeps them all. |
| **`ring_mode`** | `false` | If **`true`**, writes rotating slot files **`<prefix>_slot_NN.rkyv`** instead of a single timestamped `acc_physics_<unix>.rkyv` per run. |
| **`ring_slots`** | `8` | Number of ring slots (clamped to at least **2** when ring mode is on). Oldest slot is overwritten after wrap-around. |
| **`ring_prefix`** | `acc_ring` | Prefix for slot filenames and **`<prefix>.state.json`** (current/previous slot metadata). |
| **`rotate_on_distance_reset`** | `true` | In ring mode **with** graphics: advance to the next slot when **`distance_traveled`** drops from a high value to a low value (lap-style reset), subject to the thresholds below. |
| **`distance_reset_min_prev_m`** | `200.0` | Previous `distance_traveled` must be ≥ this (metres) to count as a valid reset. |
| **`distance_reset_max_curr_m`** | `30.0` | Current `distance_traveled` must be ≤ this (metres) after the drop. |
| **`distance_reset_cooldown_secs`** | `8` | Minimum seconds between two automatic rotations (avoids double triggers). |

### One-shot vs ring output files

- **Normal mode:** `acc_physics_<unix_timestamp>.rkyv` under `raw_output_dir`, plus optional `acc_physics_<ts>.graphics.rkyv` and metadata `*.json` as implemented in the recorder.  
- **Ring mode:** files like `acc_ring_slot_00.rkyv` … `acc_ring_slot_07.rkyv` and **`acc_ring.state.json`** for tooling to see active slots.

- **Automatic stage recording:** `acr_stage_<unix_timestamp>.rkyv` per run, with the same sidecars.

---

## Automatic stage recording

With **`auto_stage_recording = true`** the recorder waits for a stage, records it, and waits for the next one until it is stopped.

The game does not report the start or finish of a stage, so the recorder works them out:

- **Start:** the first driving data, normally at the start line.
- **End:** 15 s without driving data (results, menu), a restart (the distance goes back to the start), another stage or car, or stopping the recorder.
- **Finished:** the run ended where the stage ends. The game doesn't say where that is (`track_spline_length` is the whole route, and most stages are a part of it), so the recorder learns it: finished runs all end within a few metres of each other.
  - Two runs ended at the farthest place any run of the stage got to: that is the end. Runs ending within 200 m of it are **finished**.
  - A run that ended more than 200 m before the farthest one is **incomplete**.
  - Otherwise the result is **unknown**, and the run is always kept. This is normal for the first finish on a stage; the next one also corrects the result of the first.
  - A run over at least 90 % of the whole route is finished without any of this.

The ends are kept in **`acr_stage_ends.json`** in `raw_output_dir`. It is made from the recordings there the first time, and can be deleted to make it again.

A pause does not split a run. Because a pause and leaving the stage look the same, the file of a run that is not known to be finished stays open until driving goes on, another run starts, or the recorder is stopped.

The result is saved as **`stage_result`** (`finished`, `incomplete` or `unknown`) in `<stem>.notes.json`.

**What gets deleted:** runs shorter than `min_stage_secs`, runs that are incomplete when they end if `save_incomplete = false`, and runs older than `retention_days`. Age counts from the last write to the `.rkyv`, and is checked when the recorder starts and after each run. Never deleted: recordings with a label or notes, recordings made without automatic mode, exported files and database rows.

A run cut off by a crash keeps everything up to about the last second. It has no `stage_result` and counts as neither finished nor incomplete.

Not available with `--motec` / `acr_motec`.

---

## Stopping the recorder

- **Ctrl+C** in the terminal  
- Create the **stop file** (default path printed at startup); **`acr_stop.bat`** in **`batch/`** creates it in the configured notes area  

On startup, an existing stop file at the resolved path is **removed** so a stale stop does not exit immediately.

---

## Output sidecars and metadata

For each physics file, the recorder can create:

- **`<stem>.json`** – format / statics metadata (refreshed when statics such as track name become available)  
- **`<stem>.graphics.rkyv`** – when graphics recording is enabled  
- **`<stem>.notes.json`** – recording start/end times on stop (used together with **acr_export**; see [EXPORT.md](EXPORT.md) and the main [README](../README.md))  

Which graphics/statics fields are populated depends on the game; see [GRAPHICS_STATICS_FIELDS.md](GRAPHICS_STATICS_FIELDS.md).

---

## Related documentation

- **[STATUS_JSON.md](STATUS_JSON.md)** – **`--status-json`**: state changes as JSON lines for other programs  
- **[EXPORT.md](EXPORT.md)** – **acr_export**, SQLite vs CSV/LD, batch skip rules  
- **[FIELDS.md](FIELDS.md)** – channel list for physics (and related data)  
- **[MOTEC.md](MOTEC.md)** – why keeping graphics on helps LD export  
- **[BRIDGE.md](BRIDGE.md)** – live telemetry (**acr_telemetry_bridge**), not the recorder  
