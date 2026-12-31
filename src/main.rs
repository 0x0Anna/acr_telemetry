//! ACC/AC Rally physics recorder at ~333 Hz.
//!
//! Records complete physics data to rkyv format.
//! Ctrl+C or stop file (acr_stop) to stop. Run acr_stop.bat or create the stop file to stop from game.
//!
//! Usage: acr_recorder [--graphics | --no-graphics] [--motec] [--out <dir>]
//!   --graphics: Record GraphicsMap data (~60 Hz); default when record_graphics = true in config.
//!   --no-graphics: Disable graphics recording (overrides config).
//!   --motec: Write a MoTeC LD file on stop (physics only, no rkyv). Same as the `acr_motec` binary.
//!   --status-json: Print state changes as JSON lines on stdout (docs/STATUS_JSON.md).
//!   --out <dir>: With --motec, output directory for the LD file (default: raw_output_dir from config).
//!
//! With `auto_stage_recording = true` in the config it keeps running and writes one file per stage run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use acc_shared_memory_rs::ACCError;

use acr_recorder::{
    acc_wait::{open_or_wait, Activity},
    config, notes,
    record::{GraphicsRecord, PhysicsRecord, StaticsRecord},
    recorder::Recorder,
    stage_ends::StageEnds,
    stage_run::{self, Ended, Frame, StageTracker},
    status::{self, State},
};

static RUNNING: AtomicBool = AtomicBool::new(true);

#[derive(serde::Serialize)]
struct RingState {
    version: u32,
    prefix: String,
    slot_count: usize,
    current_slot: usize,
    previous_slot: usize,
    current_file: String,
    previous_file: String,
    updated_at_utc: String,
}

struct DistanceResetDetector {
    min_prev_m: f32,
    max_curr_m: f32,
    cooldown: Duration,
    last_distance: Option<f32>,
    last_rotation_at: Option<std::time::Instant>,
}

fn statics_has_content(s: &acc_shared_memory_rs::maps::StaticsMap) -> bool {
    !s.track.trim().is_empty()
        || !s.car_model.trim().is_empty()
        || !s.player_name.trim().is_empty()
        || !s.player_surname.trim().is_empty()
        || !s.player_nick.trim().is_empty()
        || s.max_rpm > 0
        || s.max_fuel > 0.0
}

impl DistanceResetDetector {
    fn new(min_prev_m: f32, max_curr_m: f32, cooldown_secs: u64) -> Self {
        Self {
            min_prev_m,
            max_curr_m,
            cooldown: Duration::from_secs(cooldown_secs.max(1)),
            last_distance: None,
            last_rotation_at: None,
        }
    }

    fn should_rotate(&mut self, current_distance: f32) -> bool {
        let previous = self.last_distance.replace(current_distance);
        let Some(previous_distance) = previous else {
            return false;
        };
        if previous_distance < self.min_prev_m || current_distance > self.max_curr_m {
            return false;
        }
        if let Some(last_rotation_at) = self.last_rotation_at {
            if last_rotation_at.elapsed() < self.cooldown {
                return false;
            }
        }
        self.last_rotation_at = Some(std::time::Instant::now());
        true
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    ctrlc_handler();

    let args: Vec<String> = std::env::args().collect();
    status::init("acr_recorder", &args);
    status::finish(run(&args))
}

/// `data` of a `recording` status line.
fn recording_details(path: &Path, statics: Option<&StaticsRecord>) -> serde_json::Value {
    serde_json::json!({
        "file": path.to_string_lossy(),
        "track": statics.map_or("", |s| s.track.trim()),
        "car": statics.map_or("", |s| s.car_model.trim()),
    })
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.iter().any(|a| a == "--motec") {
        return acr_recorder::motec_live::run(
            acr_recorder::motec_live::Options {
                out_dir: acr_recorder::motec_live::parse_out_dir(args),
            },
            &RUNNING,
        );
    }

    let cli_graphics = args.iter().any(|a| a == "--graphics");
    let cli_no_graphics = args.iter().any(|a| a == "--no-graphics");

    let cfg = config::load_config();
    if cfg!(windows) {
        // Before any recording mode starts, so that the scripts work in all of them.
        let notes_dir = config::resolve_notes_dir(&cfg.recorder);
        let stop_path = config::resolve_stop_file_path(&cfg.recorder);
        let default_dir = config::default_notes_dir();
        if let Err(e) = acr_recorder::notes::write_script_paths(&default_dir, &notes_dir, &stop_path) {
            eprintln!("The marker scripts may write to the wrong folder: {e}");
        }
    }
    let record_graphics = if cli_no_graphics {
        false
    } else if cli_graphics {
        true
    } else {
        cfg.recorder.record_graphics
    };

    if record_graphics {
        eprintln!("GraphicsMap recording enabled (~60 Hz, for Grafana/distance_traveled)");
    }
    if cfg.recorder.auto_stage_recording {
        return run_auto(&cfg, record_graphics);
    }
    let ring_mode = cfg.recorder.ring_mode;
    let slot_count = cfg.recorder.ring_slots.max(2);
    let ring_prefix = cfg.recorder.ring_prefix.trim();
    let ring_prefix = if ring_prefix.is_empty() { "acc_ring" } else { ring_prefix };
    let output_path = if ring_mode {
        ring_slot_path(&cfg, ring_prefix, 0)?
    } else {
        output_path(&cfg)?
    };
    let ring_state_path = ring_state_path(&cfg, ring_prefix);
    let notes_dir = config::resolve_notes_dir(&cfg.recorder);
    let stop_path = fresh_stop_path(&cfg);
    let _ = std::fs::create_dir_all(&notes_dir);
    // Notes are no longer handled by recorder; acr_export reads acr_notes when exporting
    let mut start_time = chrono::Utc::now();
    eprintln!("Recording to: {}", output_path.display());
    if ring_mode {
        eprintln!("Ring mode enabled: {} slots, prefix '{}'", slot_count, ring_prefix);
    }
    eprintln!("Ctrl+C to stop, or run acr_stop.bat / create {} to stop from game.", stop_path.display());

    status::emit(
        State::Starting,
        "",
        serde_json::json!({
            "file": output_path.to_string_lossy(),
            "stop_file": stop_path.to_string_lossy(),
        }),
    );

    let Some(mut acc) = open_or_wait(&RUNNING, &stop_path)? else {
        return Ok(());
    };

    // Capture statics once at start
    let mut statics = acc.read_shared_memory()?
        .map(|data| StaticsRecord::from_statics(&data.statics));
    
    if ring_mode {
        clear_slot_notes(&output_path);
    }
    let mut recorder = Recorder::new(&output_path, statics.as_ref(), record_graphics)?;
    let mut current_output_path = output_path.clone();
    let mut current_slot: usize = 0;
    let mut previous_slot: usize = slot_count.saturating_sub(1);
    if ring_mode {
        write_ring_state(
            &ring_state_path,
            ring_prefix,
            slot_count,
            current_slot,
            previous_slot,
            &slot_file_name(ring_prefix, current_slot),
            &slot_file_name(ring_prefix, previous_slot),
        );
    }
    let mut reset_detector = DistanceResetDetector::new(
        cfg.recorder.distance_reset_min_prev_m,
        cfg.recorder.distance_reset_max_curr_m,
        cfg.recorder.distance_reset_cooldown_secs,
    );

    let poll_interval = acr_recorder::recorder::poll_interval();
    let idle_sleep = Duration::from_millis(16); // when no data (e.g. menu), sleep longer to reduce CPU/input lag
    const IDLE_THRESHOLD: u32 = 20; // after this many consecutive Nones, use idle_sleep instead of poll_interval
    let mut consecutive_none = 0u32;
    let mut last_print = std::time::Instant::now();
    let mut last_elapsed_write = std::time::Instant::now();
    let mut last_graphics_capture = std::time::Instant::now();
    let mut last_statics_debug = std::time::Instant::now();
    let graphics_interval = Duration::from_millis(16); // ~60 Hz

    let mut activity = Activity::default();

    while RUNNING.load(Ordering::Relaxed) && !stop_requested(&stop_path) {
        let frame = acc.read_shared_memory()?;
        let live = frame.as_ref().is_some_and(acr_recorder::acc_wait::frame_is_live);
        match activity.observe(live, std::time::Instant::now()) {
            Some(true) => status::emit(
                State::Recording,
                "Recording",
                recording_details(&current_output_path, statics.as_ref()),
            ),
            Some(false) => status::emit(State::Idle, "No driving data from the game", serde_json::Value::Null),
            None => {}
        }
        if let Some(data) = frame {
            let statics_missing = statics.is_none();
            let track_missing = statics
                .as_ref()
                .map_or(true, |s| s.track.trim().is_empty());
            let incoming_has_content = statics_has_content(&data.statics);
            let incoming_has_track = !data.statics.track.trim().is_empty();
            if (statics_missing && incoming_has_content) || (track_missing && incoming_has_track) {
                statics = Some(StaticsRecord::from_statics(&data.statics));
                if let Err(e) = acr_recorder::format_meta::write_format_metadata(
                    &current_output_path,
                    statics.as_ref(),
                ) {
                    eprintln!("Could not refresh metadata statics: {}", e);
                } else {
                    let track = data.statics.track.trim();
                    if track.is_empty() {
                        eprintln!("Captured statics without track yet (car_model={})", data.statics.car_model);
                    } else {
                        eprintln!("Resolved track from statics: {}", track);
                        if activity.is_recording() {
                            status::emit(
                                State::Recording,
                                "Recording",
                                recording_details(&current_output_path, statics.as_ref()),
                            );
                        }
                    }
                }
            } else if track_missing && last_statics_debug.elapsed() >= Duration::from_secs(10) {
                eprintln!(
                    "Waiting for non-empty statics.track (raw='{}', car_model='{}')",
                    data.statics.track,
                    data.statics.car_model
                );
                last_statics_debug = std::time::Instant::now();
            }
            // The shared memory block stays mapped (and readable) for as long
            // as the game process is open, but its physics fields go flat at
            // zero once the session leaves Live/Replay — main menu, post-stage
            // results, or paused with no car loaded. Recording those samples
            // anyway is what produced .ld exports whose second half (or more)
            // was a dead flatline: the game stayed open and the recorder kept
            // appending zeroed physics for however long it took the driver to
            // notice and hit stop. Skip the sample instead, same as a `None`
            // read, so only genuine driving ends up in the export.
            if !live {
                consecutive_none = consecutive_none.saturating_add(1);
                let sleep = if consecutive_none >= IDLE_THRESHOLD {
                    idle_sleep
                } else {
                    poll_interval
                };
                std::thread::sleep(sleep);
                continue;
            }
            consecutive_none = 0;

            let record = PhysicsRecord::from_physics(&data.physics, recorder.elapsed().as_secs_f64());
            recorder.record(record)?;

            // Record graphics at ~60 Hz (time-based) - only if enabled
            if record_graphics && last_graphics_capture.elapsed() >= graphics_interval {
                let graphics_record = GraphicsRecord::from_graphics(&data.graphics);
                recorder.record_graphics(graphics_record)?;
                last_graphics_capture = std::time::Instant::now();
            }

            if ring_mode && record_graphics && cfg.recorder.rotate_on_distance_reset {
                let distance = data.graphics.distance_traveled;
                if reset_detector.should_rotate(distance) {
                    previous_slot = current_slot;
                    current_slot = (current_slot + 1) % slot_count;
                    let next_path = ring_slot_path(&cfg, ring_prefix, current_slot)?;
                    save_times(&current_output_path, start_time);
                    start_time = chrono::Utc::now();
                    clear_slot_notes(&next_path);
                    recorder = Recorder::new(&next_path, statics.as_ref(), record_graphics)?;
                    current_output_path = next_path;
                    write_ring_state(
                        &ring_state_path,
                        ring_prefix,
                        slot_count,
                        current_slot,
                        previous_slot,
                        &slot_file_name(ring_prefix, current_slot),
                        &slot_file_name(ring_prefix, previous_slot),
                    );
                    eprintln!(
                        "Ring rotate: slot {} -> {} (distance reset: {:.1}m)",
                        previous_slot,
                        current_slot,
                        distance
                    );
                    status::emit(
                        State::Recording,
                        "Recording",
                        recording_details(&current_output_path, statics.as_ref()),
                    );
                }
            }

            // Write elapsed secs for batch scripts (e.g. acr_note_good.bat) about once per second
            if last_elapsed_write.elapsed() >= Duration::from_secs(1) {
                let _ = acr_recorder::notes::write_elapsed_secs(&notes_dir, recorder.elapsed().as_secs());
                last_elapsed_write = std::time::Instant::now();
            }
            // Progress every 5 seconds
            if last_print.elapsed() >= Duration::from_secs(5) {
                let elapsed = recorder.elapsed().as_secs_f64();
                let rate = recorder.sample_count() as f64 / elapsed.max(0.001);
                eprintln!(
                    "{:.0}s | {} samples | {:.0} Hz",
                    elapsed,
                    recorder.sample_count(),
                    rate
                );
                last_print = std::time::Instant::now();
            }
        } else {
            consecutive_none = consecutive_none.saturating_add(1);
            // Idle (e.g. menu): sleep longer to reduce CPU usage and keyboard lag
            let sleep = if consecutive_none >= IDLE_THRESHOLD {
                idle_sleep
            } else {
                poll_interval
            };
            std::thread::sleep(sleep);
        }
    }

    status::emit(State::Stopping, "Writing the recording", serde_json::Value::Null);
    recorder.flush()?;
    save_times(&current_output_path, start_time);
    eprintln!(
        "Done. Recorded {} samples in {:.1}s",
        recorder.sample_count(),
        recorder.elapsed().as_secs_f64()
    );

    Ok(())
}

/// Path of the stop file, after removing one left from before.
fn fresh_stop_path(cfg: &config::Config) -> PathBuf {
    let mut stop_path = config::resolve_stop_file_path(&cfg.recorder);
    if stop_path.is_relative() {
        if let Ok(cwd) = std::env::current_dir() {
            stop_path = cwd.join(stop_path);
        }
    }
    if stop_path.exists() {
        let _ = std::fs::remove_file(&stop_path);
    }
    stop_path
}

/// The file of the stage run being driven.
struct StageFile {
    recorder: Recorder,
    path: PathBuf,
    statics: StaticsRecord,
    started: chrono::DateTime<chrono::Utc>,
    last_graphics: std::time::Instant,
}

impl StageFile {
    fn create(dir: &Path, statics: StaticsRecord, graphics: bool) -> std::io::Result<Self> {
        let started = chrono::Utc::now();
        let path = stage_run::new_recording_path(dir, started.timestamp().unsigned_abs());
        let recorder = Recorder::new(&path, Some(&statics), graphics)?;
        eprintln!("Stage run started: {}", path.display());
        Ok(Self { recorder, path, statics, started, last_graphics: std::time::Instant::now() })
    }

    /// Close the file, and delete it if the run is not to be kept.
    fn close(mut self, ended: &Ended, ends: &mut StageEnds, cfg: &config::RecorderConfig) -> std::io::Result<()> {
        self.recorder.flush()?;
        self.recorder.flush_graphics()?;
        // Windows can't delete a file that is still open.
        drop(self.recorder);
        save_times(&self.path, self.started);
        let result = ended.result.as_str();
        if let Err(e) = notes::update_notes_json(&self.path, |map| {
            map.insert(stage_run::RESULT_KEY.into(), result.into());
        }) {
            eprintln!("Note: could not save the stage result: {e}");
        }
        let min = Duration::from_secs(cfg.min_stage_secs.into());
        if ended.moving >= min {
            let dir = self.path.parent().unwrap_or(Path::new("."));
            ends.record(dir, &self.path, &ended.driven);
        }
        let discard = stage_run::discard_reason(ended, min, cfg.save_incomplete);
        if let Some(reason) = discard.filter(|_| !stage_run::has_user_notes(&self.path)) {
            eprintln!("Stage run discarded: {reason}");
            if let Err(e) = stage_run::delete_recording(&self.path) {
                eprintln!("Could not delete {}: {e}", self.path.display());
            }
            return Ok(());
        }
        eprintln!(
            "Stage run saved: {} ({result}, {:.0} s driven, {:.0} m)",
            self.path.display(),
            ended.moving.as_secs_f64(),
            ended.distance_m()
        );
        status::emit(
            State::Saved,
            "Stage run saved",
            serde_json::json!({ "file": self.path.to_string_lossy(), "result": result }),
        );
        Ok(())
    }
}

fn delete_expired(dir: &Path, days: u32) {
    match stage_run::expired_recordings(dir, days, std::time::SystemTime::now()) {
        Ok(expired) => {
            for path in expired {
                match stage_run::delete_recording(&path) {
                    Ok(()) => eprintln!("Deleted after {days} days (retention_days): {}", path.display()),
                    Err(e) => eprintln!("Could not delete {}: {e}", path.display()),
                }
            }
        }
        Err(e) => eprintln!("Could not look for old recordings in {}: {e}", dir.display()),
    }
}

/// Automatic stage recording: run until stopped, with one file per stage run.
fn run_auto(cfg: &config::Config, record_graphics: bool) -> Result<(), Box<dyn std::error::Error>> {
    let rec = &cfg.recorder;
    let dir = config::resolve_path(&rec.raw_output_dir);
    std::fs::create_dir_all(&dir)?;
    let notes_dir = config::resolve_notes_dir(rec);
    let _ = std::fs::create_dir_all(&notes_dir);
    let stop_path = fresh_stop_path(cfg);
    eprintln!("Automatic stage recording to: {}", dir.display());
    if rec.ring_mode {
        eprintln!("ring_mode is ignored while auto_stage_recording is on.");
    }
    eprintln!("Ctrl+C to stop, or run acr_stop.bat / create {} to stop from game.", stop_path.display());
    status::emit(State::Starting, "", serde_json::json!({ "stop_file": stop_path.to_string_lossy() }));
    // Before anything is deleted, so that the first time it sees all recordings.
    let ends = StageEnds::load(&dir);
    delete_expired(&dir, rec.retention_days);

    let Some(mut acc) = open_or_wait(&RUNNING, &stop_path)? else {
        return Ok(());
    };

    let mut tracker = StageTracker::new(Duration::from_secs(rec.min_stage_secs.into()), ends);
    let mut file: Option<StageFile> = None;
    let mut activity = Activity::default();
    let mut idle_since = std::time::Instant::now();
    let mut last_elapsed_write = std::time::Instant::now();

    while RUNNING.load(Ordering::Relaxed) && !stop_requested(&stop_path) {
        // A replay is not a run. Only ACC reports one; see `frame_is_live`.
        let frame = acc.read_shared_memory()?.filter(|data| {
            acr_recorder::acc_wait::frame_is_live(data)
                && data.graphics.status != acc_shared_memory_rs::enums::AccStatus::Replay
        });
        let now = std::time::Instant::now();
        let stage_frame = frame.as_ref().map(|data| Frame {
            track: data.statics.track.trim().to_string(),
            car: data.statics.car_model.trim().to_string(),
            distance_m: data.graphics.distance_traveled,
            route_m: data.statics.track_spline_length,
            speed_kmh: data.physics.speed_kmh,
        });
        let step = tracker.observe(stage_frame.as_ref(), now);
        if let Some(ended) = step.ended {
            if let Some(file) = file.take() {
                file.close(&ended, &mut tracker.ends, rec)?;
            }
            delete_expired(&dir, rec.retention_days);
        }
        let mut report = false;
        if let Some(data) = &frame {
            if step.start {
                file = Some(StageFile::create(&dir, StaticsRecord::from_statics(&data.statics), record_graphics)?);
                report = true;
            }
        }
        match activity.observe(frame.is_some(), now) {
            Some(true) => report = true,
            Some(false) => status::emit(State::Idle, "Waiting for a stage", serde_json::Value::Null),
            None => {}
        }

        let (Some(data), Some(file)) = (&frame, &mut file) else {
            // As in `run`: after a while without data, sleep longer to save CPU.
            let idle = now - idle_since > Duration::from_millis(20);
            std::thread::sleep(if idle { Duration::from_millis(16) } else { acr_recorder::recorder::poll_interval() });
            continue;
        };
        idle_since = now;

        // The names and the length can arrive after the first frames.
        let s = &data.statics;
        let new = |old: &str, new: &str| !new.trim().is_empty() && old != new;
        if new(&file.statics.track, &s.track)
            || new(&file.statics.car_model, &s.car_model)
            || (s.track_spline_length > 0.0 && file.statics.track_spline_length != s.track_spline_length)
        {
            file.statics = StaticsRecord::from_statics(s);
            if let Err(e) = acr_recorder::format_meta::write_format_metadata(&file.path, Some(&file.statics)) {
                eprintln!("Could not refresh metadata statics: {e}");
            }
            report = true;
        }
        if report {
            status::emit(State::Recording, "Recording", recording_details(&file.path, Some(&file.statics)));
        }

        // Same order and 16 ms rule as in `run`; `export::distance` relies on it.
        let elapsed = file.recorder.elapsed();
        file.recorder.record(PhysicsRecord::from_physics(&data.physics, elapsed.as_secs_f64()))?;
        if record_graphics && file.last_graphics.elapsed() >= Duration::from_millis(16) {
            file.recorder.record_graphics(GraphicsRecord::from_graphics(&data.graphics))?;
            file.last_graphics = std::time::Instant::now();
        }
        if last_elapsed_write.elapsed() >= Duration::from_secs(1) {
            let _ = notes::write_elapsed_secs(&notes_dir, elapsed.as_secs());
            last_elapsed_write = std::time::Instant::now();
        }
    }

    status::emit(State::Stopping, "Closing the recording", serde_json::Value::Null);
    if let (Some(ended), Some(file)) = (tracker.finish(), file) {
        file.close(&ended, &mut tracker.ends, rec)?;
    }
    eprintln!("Done. Automatic stage recording stopped.");
    Ok(())
}

/// Save start and end (now) of the recording that is being closed.
fn save_times(path: &Path, start: chrono::DateTime<chrono::Utc>) {
    let end = chrono::Utc::now();
    if let Err(e) = acr_recorder::notes::save_recording_times(path, &start.to_rfc3339(), &end.to_rfc3339()) {
        eprintln!("Note: could not save recording times: {}", e);
    }
}

fn clear_slot_notes(path: &Path) {
    if let Err(e) = acr_recorder::notes::clear_slot_notes(path) {
        eprintln!("Note: could not remove the old notes of this slot: {}", e);
    }
}

fn output_path(cfg: &config::Config) -> Result<PathBuf, ACCError> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| ACCError::InvalidData(e.to_string()))?
        .as_secs();
    let name = format!("acc_physics_{}.rkyv", secs);
    let dir = config::resolve_path(&cfg.recorder.raw_output_dir);
    std::fs::create_dir_all(&dir).map_err(|e| ACCError::InvalidData(e.to_string()))?;
    Ok(dir.join(name))
}

fn ring_state_path(cfg: &config::Config, ring_prefix: &str) -> PathBuf {
    let dir = config::resolve_path(&cfg.recorder.raw_output_dir);
    dir.join(format!("{}.state.json", ring_prefix))
}

fn slot_file_name(ring_prefix: &str, slot: usize) -> String {
    format!("{}_slot_{:02}.rkyv", ring_prefix, slot)
}

fn ring_slot_path(cfg: &config::Config, ring_prefix: &str, slot: usize) -> Result<PathBuf, ACCError> {
    let dir = config::resolve_path(&cfg.recorder.raw_output_dir);
    std::fs::create_dir_all(&dir).map_err(|e| ACCError::InvalidData(e.to_string()))?;
    Ok(dir.join(slot_file_name(ring_prefix, slot)))
}

fn write_ring_state(
    path: &Path,
    ring_prefix: &str,
    slot_count: usize,
    current_slot: usize,
    previous_slot: usize,
    current_file: &str,
    previous_file: &str,
) {
    let state = RingState {
        version: 1,
        prefix: ring_prefix.to_string(),
        slot_count,
        current_slot,
        previous_slot,
        current_file: current_file.to_string(),
        previous_file: previous_file.to_string(),
        updated_at_utc: chrono::Utc::now().to_rfc3339(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&state) {
        let _ = std::fs::write(path, json);
    }
}

fn stop_requested(stop_path: &Path) -> bool {
    if stop_path.exists() {
        let _ = std::fs::remove_file(stop_path);
        true
    } else {
        false
    }
}

fn ctrlc_handler() {
    ctrlc::set_handler(|| {
        RUNNING.store(false, Ordering::Relaxed);
    })
    .expect("could not set Ctrl+C handler");
}

#[cfg(test)]
mod tests {
    use super::*;
    use acr_recorder::record::test_support::statics_record;
    use acr_recorder::recorder::recording_files;
    use acr_recorder::test_dir::TestDir;
    use acr_recorder::stage_ends::Driven;
    use stage_run::StageResult;

    #[test]
    fn a_closed_stage_run_is_kept_or_deleted_by_the_settings() {
        let dir = TestDir::new("stage_file");
        let close = |result, save_incomplete, label: &str| {
            let file = StageFile::create(dir.path(), statics_record("Alsace", "Fabia", "", "", ""), true).unwrap();
            let path = file.path.clone();
            assert_eq!(recording_files(&path).len(), 3);
            if !label.is_empty() {
                notes::save_label_and_notes(&path, label, "").unwrap();
            }
            let cfg = config::RecorderConfig { save_incomplete, ..Default::default() };
            let ended = Ended { result, moving: Duration::from_secs(60), driven: Driven::default() };
            file.close(&ended, &mut StageEnds::default(), &cfg).unwrap();
            path
        };
        let kept = [
            close(StageResult::Finished, false, ""),
            close(StageResult::Incomplete, true, ""),
            // Labelled while driving: the user wants it.
            close(StageResult::Incomplete, false, "Jump test"),
        ];
        let gone = close(StageResult::Incomplete, false, "");
        for path in &kept {
            assert_eq!(recording_files(path).len(), 4);
        }
        assert!(recording_files(&gone).is_empty());
        let n = notes::read_notes_json(&kept[1]).unwrap().unwrap();
        assert_eq!(n.stage_result.as_deref(), Some("incomplete"));
        assert!(!n.recording_end_utc.is_empty());
    }
}
