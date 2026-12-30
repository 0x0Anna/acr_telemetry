# What AC Rally 0.7 exposes

What was looked at to find more telemetry than the recorder already gets, so that nobody has to look again. Checked on 2026-11-21 with a raw capture of the shared memory during a stage, while using ABS, brake bias, wipers, lights, the setup menu and hitting something. Save files checked again on 2026-12-30. For the fields themselves see [FIELDS.md](FIELDS.md).

## Shared memory

- The layout is the same as before 0.7: physics is 800 bytes in the ACC field order, and nothing is written past offset 0x31B.
- **Graphics:** only `packet_id`, `current_time_str`, `distance_traveled` and `car_coordinates` ever change. Lap and sector times, TC and ABS level, engine map, wipers, lights, fuel, flags and tyre set stay 0, also when they are used in the car.
- **Statics:** car, track, player name and `track_spline_length`.
- **Physics:** brake bias is the only car setting that shows. `abs` is 0 or 1, not a level. Damage stays 0 after a crash.
- The tyre core temperature stayed at air temperature for this whole run. In other recordings it did rise, to about 60 °C.

The pages were compared 20 times a second, so a value that changed and went back within 50 ms could have been missed.

## No switch turns on more

- The game opens no UDP or TCP port for telemetry, and writes no log.
- `GameUserSettings.ini` holds graphics settings only.
- The packaged config files (`acr/Config/*.ini` in `pakchunk0-Windows.pak`) have no telemetry, UDP or shared memory option. `DebugTelemetryProfiles.ini` picks channels for a debug build of the game.

To read them again: `repak get <pak> acr/Config/DefaultGame.ini`. The pak isn't encrypted. `repak unpack` fails on Windows because of the `../../../` mount point.

The game simulates tyre wear, damage, and TC and engine maps, but its `SharedMemoryWriter` class doesn't publish them. That class is set in the game's assets, not in a config file. Reading that asset (`retoc to-legacy`) is the one lead left. It would show what the writer can publish, not necessarily a way to turn it on.

## Save files

In `%LOCALAPPDATA%\acr\Saved\SaveGames`, all Unreal `GVAS` files with a custom payload:

| File | Holds | Read by |
|---|---|---|
| `CarSetupsDataSaveSlot.sav` | Saved setups. The only place with the ABS and TC levels, and only for saved setups | Launcher, Setups tab (`savegame.rs`) |
| `PlayerDataSaveSlot.sav` | Best result per challenge, without the car | Launcher, Best times tab (`best_times.rs`) |
| | A few event runs with stage, car, sector times and date | Nothing yet |
| `InputPreset*.sav`, `EnhancedInputUserSettings.sav` | Controls | Nothing |
