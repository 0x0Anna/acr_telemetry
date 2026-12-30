# acr_export – Export rkyv telemetry to CSV, MoTeC LD, or SQLite

`acr_export` reads raw `.rkyv` files produced by **acr_recorder** and exports them to:

- **SQLite** – for use with Grafana (recommended for analysis). Fills `recordings`, `physics`, `statics`, `graphics`, `recording_notes`, and `annotations`.
- **CSV** – MoTeC-style CSV plus a separate graphics CSV if a `.graphics.rkyv` sidecar exists.
- **MoTeC LD** – always written when exporting to CSV (single-file mode). Channel names come from **`[export.motec] profile`** and `motec_profiles/<profile>.toml` (built-in: `rbr`, `rally`, `all_data`).

You must choose **either** `--csv` or `--sqlite`; they cannot be combined in one run.

---

## Usage

```text
acr_export [--rawDir] [<input.rkyv|directory>] [--csv | --sqlite [db_path]] [--output-dir DIR] [--no-prompt]
```

- **Single file:** pass a path to one `.rkyv` file.
- **Batch (directory):** pass a directory path; all `.rkyv` files inside it are exported (files named `*.graphics.rkyv` are ignored as input; they are used as sidecars when present).
- **Batch (config):** use `--rawDir` (or `--raw-dir`) to use the **raw_output_dir** from `acr_recorder.toml` as the directory. No path argument needed.

If you omit both `--csv` and `--sqlite`, the tool uses the **default_method** from config (`"csv"` or `"sqlite"`). If no config is found, the default is CSV.

---

## Options

| Option | Description |
|--------|-------------|
| `--rawDir` / `--raw-dir` | Use the configured **raw_output_dir** as the input directory (batch mode). Skips files that are already exported (see below). |
| `--csv` | Export to CSV and MoTeC LD. Single file: writes `<stem>.csv`, optionally `<stem>.graphics.csv`, and `<stem>.ld`. |
| `--sqlite [path]` | Export to SQLite. If **path** is omitted, uses **sqlite_db_path** from config (default `telemetry.db`). Path is relative to CWD or absolute. |
| `--output-dir DIR` | Write CSV/LD/SHP files to **DIR** instead of next to the `.rkyv`. Overrides `[export] output_dir`. |
| `--no-prompt` | Never ask about notes, label or tags (SQLite export). Uses what pressing Enter at every prompt gives: all notes included, the saved label from `.notes.json` or else the suggested one, no extra tags. The launcher always passes it. |

**Config:** `acr_recorder.toml` in the current working directory (e.g. repo root or `bin/` if you run from there) or `~/.config/acr_recorder/config.toml`. Example: copy from **`config-examples/acr_recorder.toml`** and set `raw_output_dir` and `sqlite_db_path`.

Relevant keys under `[export]`:

- **default_method** – `"csv"` or `"sqlite"` (used when you don’t pass `--csv` / `--sqlite`).
- **sqlite_db_path** – default SQLite path (e.g. `telemetry.db` or `c:\telemetry\telemetry.db`).
- **output_dir** – directory for CSV/LD/SHP files. Empty (default) = next to the `.rkyv`.

---

## Batch mode and skip rules

In batch mode (directory or `--rawDir`), the tool **skips** a file to avoid duplicate work:

- **SQLite:** skips if a recording with the same **source_file** (the `.rkyv` filename) already exists in the database.
- **CSV:** skips if a `<stem>.csv` file already exists in the output directory.

So you can re-run `acr_export --rawDir --sqlite` after new recordings; only new `.rkyv` files are exported.

---

## Input files and sidecars

For each `<stem>.rkyv` file, the exporter expects (optional):

- **`<stem>.json`** – format contract (`binary_file_version`, `physics_record_schema`, `graphics_record_schema`, field catalog). **All** rkyv readers use this with the binary header via `export::rkyv_format` (not raw `PhysicsRecord` deserialize).
- **`<stem>.graphics.rkyv`** – graphics recording (~60 Hz). Created by default by acr_recorder (config: `record_graphics = true` in `acr_recorder.toml`). If present, exported to SQLite (graphics table) or to `<stem>.graphics.csv` when using CSV.
- **`<stem>.notes.json`** – written by the recorder on stop (recording start/end times only) and by acr_export (notes, annotations, tags). acr_export reads **acr_notes** from the notes directory when there is no user content yet; it filters by recording time (10 s padding) and interactively prompts: include notes, edit/delete, set recording label (suggested from first 5 voice notes), add tags. Output goes to `recording_notes`, `annotations`, and tag tables (`acr_telemetry_tags`, `acr_tag_lookup`). Sync annotations (e.g. `sync_air_temp_gt_0`, `sync_speed_gt_0`) appear as vertical lines on Grafana dashboards. An optional `label` and the notes text can also be edited in the launcher's Recordings tab; keys that a tool doesn't know are kept. See [Recording notes](../README.md#recording-notes-voice--manual) and [Grafana annotations](../grafana/ANNOTATIONS.md).

### Format versions (rkyv & SQLite)

- **SQLite:** New columns are added via `ALTER TABLE … ADD COLUMN` when exporting, so existing `telemetry.db` files pick up fields such as `statics.track_spline_length`, extra `graphics.*` slots, and `physics.tyre_temp_extra_*` without recreating the DB.
- **rkyv:** Header `version` 1 = record schema v1 (`record::v1`), version 2 = current layout. Readers upgrade v1 → current in memory. New recordings use header version 2; sidecar JSON `format_version` 2 lists schemas. When adding fields, bump `RKYV_BINARY_VERSION_*` / `*_RECORD_SCHEMA_*` in `format_meta.rs` and add `record::vN`.
- **Docs:** [GRAPHICS_STATICS_FIELDS.md](GRAPHICS_STATICS_FIELDS.md) describes graphics/statics/SQLite alignment; vendor `GRAPHICS_MAP.md` / `STATICS_MAP.md` / `PHYSICS_MAP.md` describe ACC shared-memory fields.

---

## CSV and LD contents

**Header.** Taken from the session details in `<stem>.json` when the game provided them:

| CSV row | LD field | Source | Without it |
|---------|----------|--------|------------|
| `Venue` | venue | `track` | CSV `AC Rally`, LD `Telemetry` |
| `Vehicle` | vehicle id | `car_model` | CSV `Telemetry`, LD `AC Rally` |
| `Driver` | driver | first and last name, else nickname | CSV empty, LD `ACR` |

`Log Date` and `Log Time` are the recording's start in local time, from `<stem>.notes.json`, or the export time when that file is missing. Duration comes from the recorded capture times.

**Units** are those the game delivers: temperatures in K, suspension travel in m, slip angle in rad, tyre pressure in psi, steering −1…1. CSV files exported before the 2026-11-21 fixes label several of these wrongly and have wrong dates; export them again.

Every CSV field is quoted, and a quote inside a field is doubled (RFC 4180).

**`distance_traveled`** (m) is the last column of the physics CSV. It comes from the graphics recording, which has no timestamps of its own. The exporter repeats the recorder's rule for when a graphics sample is taken (at least 16 ms after the previous one) on the physics capture times, and interpolates between the matched samples. Expect errors of about one graphics interval (16 ms, or 0.5 m at 110 km/h). The column is **left out**, with the reason on stderr, when

- there is no `.graphics.rkyv` file,
- the game reported no distance,
- the number of graphics samples differs from the expected number by more than 1 %, or
- the car positions in the two recordings disagree by more than 0.25 s.

A restart or teleport shows as a step.

---

## Examples

Export a single file to SQLite (DB path from config or default):

```bash
acr_export telemetry_raw/acc_physics_1771667046.rkyv --sqlite
```

Export the same file to a specific database:

```bash
acr_export telemetry_raw/acc_physics_1771667046.rkyv --sqlite c:\telemetry\telemetry.db
```

Export all recordings in the configured raw directory to SQLite (batch; skips already exported):

```bash
acr_export --rawDir --sqlite
```

Export a directory to CSV (and LD) using default method from config:

```bash
acr_export telemetry_raw --csv
```

Export a single file to CSV/LD (default when no config or default_method is csv):

```bash
acr_export telemetry_raw/acc_physics_1771667046.rkyv
```

---

## Output summary

| Mode | Output |
|------|--------|
| **SQLite** | One database; each run **appends** new recordings. Tables: `recordings`, `physics`, `statics`, `graphics`, `recording_notes`, `annotations`, `acr_telemetry_tags`, `acr_tag_lookup`. |
| **CSV** | Per `.rkyv`: `<stem>.csv`, optionally `<stem>.graphics.csv`, and `<stem>.ld`, next to the input or in `output_dir`. |

The tool prints the **recording_id** for each new SQLite export so you can use it in Grafana.
