# Open work

*Updated 2026-12-30.* What is left to do in this repo. The files in [plans/](plans/) are records of finished work and are not kept up to date; where they differ, this list applies. Setup editing, analysis and run comparison belong to [shakedown-engineer](https://github.com/0x0Anna/shakedown-engineer/blob/main/PROJECT_PLAN.md).

## Next

1. **Finish the Windows checks** in the [handoff plan](plans/feature-comparison-and-windows-handoff.md#acr_telemetry-untested-on-windows). The text above its table says what is done.
2. **Stage previews**: photo and route map per stage, read from the player's own game files. The handoff plan describes the technique. Drawing the route from `reference_tracks/` or a recording needs neither Windows nor game files, so it can come first.
3. **Personal best times** per stage and car, to show beside a run.

2 and 3 supply the stage list and personal bests planned in shakedown-engineer.

## Known gaps

- **Automatic stage recording** has not been tried in the game. To check: menu data stays flat, `distance_traveled` restarts at 0, and `track_spline_length` is the length of the stage driven on every stage (confirmed on one). If it is longer, finished runs count as incomplete.
- **Distance** needs graphics recording to be on (`record_graphics`).
- The game's stage clock was empty in the graphics recording when only the first sector was driven.
- **MoTeC:** the fields of the graphics recording (lap, session, flags, weather, pit; about 70) are not exported to `.ld`.
- **MoTeC profiles:** which newer channels the `rally` and `rbr` profiles carry has not been checked line by line.
- **Grafana:** `grafana/ANNOTATIONS.md` does not say that the "Driver annotations" switch shows the recorder's markers, while `acr_analysis_export` reads Grafana's own annotations.
- **`docs/TIMING_OPERATING_MODES.md`** is in German and names the repo it was first written for.
- **`acr-voicenote`** is not built or tested by CI.

## Upkeep

- CI runs only tests. `cargo fmt --check` would change over 100 files, and clippy reports warnings in most crates but no errors, so both need a cleanup before CI can require them.
- There is no Dependabot configuration, so dependencies fall behind shakedown-engineer's. The same versions in both repos also let them share compiled dependencies locally.
