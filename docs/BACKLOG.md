# Open work

*Updated 2026-12-30.* What is left to do in this repo. The files in [plans/](plans/) are records of finished work and are not kept up to date; where they differ, this list applies. Setup editing, analysis and run comparison belong to [shakedown-engineer](https://github.com/0x0Anna/shakedown-engineer/blob/main/PROJECT_PLAN.md).

## Next

1. **Finish the Windows checks** in the [handoff plan](plans/feature-comparison-and-windows-handoff.md#acr_telemetry-untested-on-windows). The text above its table says what is done.
2. **Stage previews**: photo and route map per stage, read from the player's own game files. The handoff plan describes the technique. The route of a recording is not part of this: shakedown-engineer already draws it.
3. **Personal best times beside a run.** The launcher lists the best result per challenge, but the game stores no car with those, and its challenge names are not the stage names in a recording. The event runs in the same save do have stage, car and sector times; their layout is not worked out yet.
4. **Recognise the first finish on a new stage from the player's save.** Automatic stage recording (PR #13) learns where a stage ends from two finishes. Until then the result is `unknown`, and the file stays open until the next run or until the recorder stops. Nothing is lost, and the second finish corrects the first.
   - Lead: `PlayerDataSaveSlot.sav` got an entry about 4 s after the driving data stopped at a finish, with stage, car, class, weather, what looks like the total and sector times in ms, and the local time. Example of the ids: `MonteCarloS2SisteronCut2Forward` is "Monte Carlo Mézien - St. Geniez". This is the layout item 3 needs too.
   - An entry can only confirm a finish. It was found for one of five finishes on 2026-12-30, so a missing one says nothing. To find out: which modes write it, and whether only for a best time.
   - Not reliable on its own: the car coming to rest as the data stops. All finishes look like that, but so do pauses while standing, and nearly so a restart after a crash.

2 and 3 supply the stage list and personal bests planned in shakedown-engineer.

## Known gaps

- **Automatic stage recording**: tried in the game on two stages. A stage driven in the opposite direction has not been tried; the distance has to count up.
- **Distance** needs graphics recording to be on (`record_graphics`).
- The game's stage clock was empty in the graphics recording when only the first sector was driven.
- **MoTeC:** the fields of the graphics recording (lap, session, flags, weather, pit; about 70) are not exported to `.ld`. Not worth doing for AC Rally, which [fills almost none of them](ACR_0.7_DISCOVERY.md).
- **MoTeC profiles:** neither `rally` nor `rbr` carries `distance_traveled`, `brake_bias`, slip angle, or tyre forces. `all_data` does. Adding them needs the channel names those workspaces expect.
- **More channels** (tyre wear, damage, TC level): the only lead left is the game's `SharedMemoryWriter` asset, see [ACR_0.7_DISCOVERY.md](ACR_0.7_DISCOVERY.md).
- **`docs/TIMING_OPERATING_MODES.md`** is in German and names the repo it was first written for.
- **`acr-voicenote`** is not built or tested by CI.

## Upkeep

- CI runs only tests. `cargo fmt --check` would change over 100 files, and clippy reports warnings in most crates but no errors, so both need a cleanup before CI can require them.
- `acr-voicenote` has its own lock file, which Dependabot does not cover.
