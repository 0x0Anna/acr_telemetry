# Machine-readable status (`--status-json`)

With `--status-json`, a tool prints one JSON object per line on **stdout** each time its state changes. The human-readable messages on stderr stay the same, and without the flag nothing is written to stdout. The launcher uses this for its status texts.

Supported by `acr_recorder` (also with `--motec`), `acr_motec`, `acr_telemetry_bridge`, `acr_track_match` and `acr_analysis_export`. For the last one, `--serve` must stay the first argument.

```json
{"v":1,"tool":"acr_recorder","state":"recording","ts":"2026-12-29T10:15:00.123Z","message":"Recording","data":{"file":"C:\\telemetry_raw\\acc_physics_1.rkyv","track":"Alsace","car":"SkodaFabiaRSRally2"}}
```

| Key | Type | Meaning |
|-----|------|---------|
| `v` | number | Schema version, currently 1. Raised only for incompatible changes. |
| `tool` | string | Program name |
| `state` | string | See below |
| `ts` | string | Time of the change, RFC 3339 UTC |
| `message` | string | Short English text, may be empty |
| `data` | object | Details for the state, may be empty |

| `state` | Meaning | `data` |
|---------|---------|--------|
| `starting` | Process is up | recorder, motec: `file`, `stop_file`; no `file` with `auto_stage_recording` |
| `waiting` | Waiting for the game | track match: `stop_file` |
| `connected` | Connected to the game | track match: `track`, `car` |
| `idle` | Connected, but no driving data for 1 s (menu, pause) | |
| `recording` | Samples are being written. Sent again when the file or track changes | recorder: `file`, `track`, `car`; motec: `file` |
| `saved` | A stage run was saved; recording goes on or waits. Not a state change | recorder with `auto_stage_recording`: `file`, `result` |
| `running` | Server is up | bridge: `rate_hz`, `http`, `udp`, `stop_file`; analysis: `port`, `url`, `stop_file` |
| `track_locked` | Track identified | `track`, `car` |
| `armed` | A stage run is armed or under way | `track`, `car` |
| `busy` | Working on one request; `running` follows | analysis: `recording_id` |
| `stopping` | Stop requested | |
| `stopped` | Ended normally; last line | |
| `warning` | A problem that doesn't end the process. Not a state change | bridge: `http`; analysis: `recording_id` |
| `error` | Ended by an error; last line | |

Readers should ignore keys and states they don't know, and lines that aren't JSON objects. A process that is killed or crashes writes no last line.

Creating the file named by `stop_file` stops the tool.
