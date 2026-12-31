# acr_launcher

A window for the command line tools in this repo. It starts them, shows what they are doing and edits their settings. The tools also work without it.

Keep `acr_launcher.exe` in the same folder as the other tools. Build it with `cargo build --release -p acr_launcher`.

## Tabs

| Tab | What it does |
|---|---|
| Status | Shows whether the game runs, and starts it |
| Record | Starts and stops `acr_recorder`, and edits its settings |
| Recordings | Lists recordings: search, sort, label, notes, export, delete one or several, open in Shakedown Engineer |
| Export | Runs `acr_export` to CSV or SQLite |
| Hotkeys | Binds a key or controller button to recording and to Track Match |
| Track Match | Runs `acr_track_match`, live or on a recording |
| Plot Recording | Runs `acr_plot_recording` |
| Grip Estimator | Runs `acr_grip_estimator` |
| Telemetry Bridge | Starts and stops the [bridge](BRIDGE.md) |
| Analysis Export | Runs `acr_analysis_export` once, or as the server the Grafana dashboard links to (port 9876) |
| Best times | Lists your best result in each of the game's challenges, from its save; read-only |
| Setups | Shows the setups saved in the game; read-only |

There is no tab for `acr_timing`: it is the same program as `acr_track_match`, without pacenotes.

Closing the launcher also stops the tools it started, by writing their stop files. A recording ends normally.

## Hotkeys

One key or button starts and stops: it always does the opposite of the current state.

- **Keyboard:** choose a key, with Ctrl, Alt or Shift if you like, then **Set**. It works while the game has the focus.
- **Controller or button box** (Windows only): press **Bind**, then the button.

## Automatic recording

On the Record tab, tick **Record every stage automatically**. After you press **Start**, each stage run becomes its own recording until you press **Stop**. The lamp is amber while it waits for a stage and red while it writes one.

- **Start with the launcher**: start recording each time the launcher opens. Untick it to always press **Start** yourself.
- **Save incomplete runs**: also keep runs known to have been restarted or left before the end of the stage. On a stage where the end is not known yet, all runs are kept. They show as "Incomplete run" in the Recordings tab, and searching for "incomplete" finds them.
- **Days to keep**: older automatic recordings are deleted, except those with a label or notes. 0 keeps them all.

Ticking a box changes nothing until you press **Save settings** or **Start**. A recorder that is already running keeps its settings until its next start. Details are in [RECORDER.md](RECORDER.md#automatic-stage-recording).

## Recordings

- **Delete…** deletes the ticked recordings, or the selected one if none is ticked. The box in the header ticks the whole list. A search unticks what it hides.
- **Delete empty…** deletes every recording in the folder that has no driving data, also those a search hides. A file of 0 bytes counts as empty; recordings that are damaged or cut off do not.

Both ask first. They remove a recording's `.rkyv`, `.graphics.rkyv`, `.json` and `.notes.json`; exported files and database rows stay. Nothing is deleted while `acr_recorder` runs, or if the recording was written to in the last 10 seconds or another program has one of its files open.

## Setups

Reads `%LOCALAPPDATA%\acr\Saved\SaveGames\CarSetupsDataSaveSlot.sav`; choose the file yourself if it is elsewhere. To compare or change setups, open them in [Shakedown Engineer](https://github.com/0x0Anna/shakedown-engineer).

**Open in Shakedown Engineer** looks for `sde-app` next to the launcher, or at the path you set there.

## Settings files

- **`acr_launcher.toml`**: the launcher's own settings, next to the launcher.
- **`acr_recorder.toml`**: shared with the command line tools. The Record and Export tabs change only their own keys and keep your comments.
- **`acr_telemetry_bridge.toml`**: updated when the bridge is started from its tab.
