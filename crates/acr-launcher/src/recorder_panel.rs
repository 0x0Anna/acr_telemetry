//! Record tab (unit C of docs/plans/acr-launcher-v1.md): load/edit/save
//! `acr_recorder.toml`, and start/stop a recording by spawning either
//! `acr_recorder.exe` (rkyv) or `acr_motec.exe` (direct-to-MoTeC, "no
//! rkyv") depending on the "Record directly to MoTeC" toggle — mirroring
//! the existing `acr_recorder --motec` / `acr_motec` binary duality.
//!
//! Follows the same shape described for the (not-yet-built, at the time
//! this unit landed) export panel: `pub(crate) fn init(window, state)`
//! wires up callbacks, a background thread reads `process::stream_output`
//! output and posts updates back onto the UI thread via
//! `slint::invoke_from_event_loop`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::chime::{RunChime, Tool};
use crate::process;
use crate::status_pill::{StatusTracker, Update};
use crate::{AppState, AppWindow};

pub(crate) fn init(window: &AppWindow, state: Rc<RefCell<AppState>>) {
    sync_config_to_ui(window, &state.borrow().config);

    {
        let state = state.clone();
        let window_weak = window.as_weak();
        window.on_recorder_save(move || {
            let Some(window) = window_weak.upgrade() else {
                return;
            };
            let mut app_state = state.borrow_mut();
            let warning = apply_ui_to_config(&window, &mut app_state.config);
            match save_config(&app_state.config) {
                Ok(path) => {
                    let mut status = format!("Saved to {}", path.display());
                    if let Some(w) = warning {
                        status = format!("{status} ({w})");
                    }
                    if window.get_recorder_running() {
                        // The recorder reads its settings only when it starts.
                        status.push_str("\nApplies the next time recording starts. Press Stop to end recording now.");
                    }
                    window.set_recorder_status_text(status.into());
                    // The Recordings tab reads the settings to show the new folder.
                    drop(app_state);
                    window.invoke_recordings_refresh();
                }
                Err(e) => window.set_recorder_status_text(format!("Save failed: {e}").into()),
            }
        });
    }

    {
        let state = state.clone();
        let window_weak = window.as_weak();
        window.on_recorder_start(move || {
            let Some(window) = window_weak.upgrade() else {
                return;
            };

            if window.get_recorder_running() {
                // Already have a child streaming; ignore a double-click.
                return;
            }

            let warning = {
                let mut app_state = state.borrow_mut();
                let warning = apply_ui_to_config(&window, &mut app_state.config);
                if let Err(e) = save_config(&app_state.config) {
                    window.set_recorder_status_text(format!("Save failed: {e}").into());
                    return;
                }
                warning
            };

            window.invoke_recordings_refresh();
            start_recording(&window, warning);
        });
    }

    {
        let state = state.clone();
        let window_weak = window.as_weak();
        window.on_recorder_stop(move || {
            let Some(window) = window_weak.upgrade() else {
                return;
            };
            let cfg = state.borrow().config.clone();
            let stop_path = acr_recorder::config::resolve_stop_file_path(&cfg.recorder);
            match std::fs::write(&stop_path, b"") {
                Ok(()) => {
                    window.set_recorder_status_pill("Stopping…".into());
                    append_log(&window, &format!("Wrote stop file: {}", stop_path.display()));
                }
                Err(e) => {
                    window.set_recorder_status_text(
                        format!("Failed to write stop file: {e}").into(),
                    );
                }
            }
        });
    }
}

/// With automatic stage recording on, start the recorder together with the
/// launcher, unless `start_with_launcher` is off; it waits for the game and then for each stage. Call when all
/// panels are set up. Not if one is running already: both would record.
pub(crate) fn start_if_automatic(window: &AppWindow, state: &Rc<RefCell<AppState>>) {
    if !starts_with_launcher(&state.borrow().config.recorder) {
        return;
    }
    if process::is_process_running(process::platform_binary_name("acr_recorder.exe")) {
        window.set_recorder_status_text(
            "acr_recorder is already running outside this launcher, so it was not started again.".into(),
        );
        return;
    }
    start_recording(window, None);
}

fn starts_with_launcher(cfg: &acr_recorder::config::RecorderConfig) -> bool {
    cfg.auto_stage_recording && cfg.start_with_launcher
}

/// Push `cfg.recorder`'s fields into the Record tab's editable properties.
/// Called once at startup (before any callback is wired up) to pre-fill
/// the form from the on-disk `acr_recorder.toml`.
fn sync_config_to_ui(window: &AppWindow, cfg: &acr_recorder::config::Config) {
    let r = &cfg.recorder;
    window.set_recorder_raw_output_dir(r.raw_output_dir.clone().into());
    window.set_recorder_notes_dir(r.notes_dir.clone().unwrap_or_default().into());
    window.set_recorder_record_graphics(r.record_graphics);
    window.set_recorder_auto_stage(r.auto_stage_recording);
    window.set_recorder_start_with_launcher(r.start_with_launcher);
    window.set_recorder_save_incomplete(r.save_incomplete);
    window.set_recorder_retention_days(r.retention_days.to_string().into());
    window.set_recorder_ring_mode(r.ring_mode);
    window.set_recorder_ring_slots(r.ring_slots.to_string().into());
    window.set_recorder_ring_prefix(r.ring_prefix.clone().into());
    window.set_recorder_motec_profile(cfg.export.motec.profile.clone().into());
}

/// Read the Record tab's editable properties back into `cfg.recorder`.
/// Leaves fields the panel doesn't expose (distance-reset tuning, etc.)
/// untouched. Returns a warning to surface alongside the save/start
/// status if `ring_slots` didn't parse — the old value is kept rather
/// than silently discarding the user's edit without saying so.
fn apply_ui_to_config(window: &AppWindow, cfg: &mut acr_recorder::config::Config) -> Option<String> {
    let r = &mut cfg.recorder;
    r.raw_output_dir = window.get_recorder_raw_output_dir().to_string();

    let notes = window.get_recorder_notes_dir().to_string();
    r.notes_dir = if notes.trim().is_empty() {
        None
    } else {
        Some(notes)
    };

    r.record_graphics = window.get_recorder_record_graphics();
    r.auto_stage_recording = window.get_recorder_auto_stage();
    r.start_with_launcher = window.get_recorder_start_with_launcher();
    r.save_incomplete = window.get_recorder_save_incomplete();
    r.ring_mode = window.get_recorder_ring_mode();

    let mut warnings = Vec::new();
    let days_text = window.get_recorder_retention_days().to_string();
    match days_text.trim().parse::<u32>() {
        Ok(days) => r.retention_days = days,
        Err(_) => {
            // Show what applies: this setting deletes files.
            window.set_recorder_retention_days(r.retention_days.to_string().into());
            warnings.push(format!(
                "days to keep \"{days_text}\" isn't a whole number; kept {}",
                r.retention_days
            ));
        }
    }
    let slots_text = window.get_recorder_ring_slots().to_string();
    match slots_text.parse::<usize>() {
        Ok(slots) => r.ring_slots = slots.max(2),
        Err(_) => {
            warnings.push(format!(
                "ring slots \"{slots_text}\" isn't a number; kept {}",
                r.ring_slots
            ));
        }
    }

    let prefix = window.get_recorder_ring_prefix().to_string();
    if !prefix.trim().is_empty() {
        r.ring_prefix = prefix;
    }

    let profile = window.get_recorder_motec_profile().to_string();
    if !profile.trim().is_empty() {
        cfg.export.motec.profile = profile;
    }

    (!warnings.is_empty()).then(|| warnings.join("; "))
}

/// Where `acr_recorder.toml` is written back to: next to the launcher's
/// own executable, matching `load_config`'s first (and, per the README's
/// existing convention of keeping all `acr_*.exe` together, expected)
/// search path.
fn config_file_path() -> PathBuf {
    acr_recorder::config::base_dir()
        .map(|dir| dir.join("acr_recorder.toml"))
        .unwrap_or_else(|| PathBuf::from("acr_recorder.toml"))
}

/// Write only the fields the Record and Export tabs edit into the on-disk
/// `acr_recorder.toml` via `toml_edit`, rather than round-tripping the whole
/// `Config` through `toml::to_string_pretty`. Every other key/table/comment
/// already in the file (like distance-reset tuning) passes through untouched.
pub(crate) fn save_config(cfg: &acr_recorder::config::Config) -> std::io::Result<PathBuf> {
    let path = config_file_path();
    let mut doc = crate::launcher_config::load_document(&path)?;
    // With a value of the wrong type the tools fall back to defaults, and so did
    // the form; saving would replace the user's settings with those.
    check_settings(&doc.to_string()).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} has an error and was not changed: {e}", path.display()),
        )
    })?;
    patch_document(&mut doc, cfg).map_err(|table| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("[{table}] in {} is not a table", path.display()),
        )
    })?;
    crate::launcher_config::replace_file(&path, &doc.to_string())?;
    Ok(path)
}

fn check_settings(text: &str) -> Result<(), String> {
    toml::from_str::<acr_recorder::config::Config>(text)
        .map(|_| ())
        .map_err(|e| e.message().to_string())
}

/// The error is the name of a key that should be a table and isn't.
fn patch_document(
    doc: &mut toml_edit::DocumentMut,
    cfg: &acr_recorder::config::Config,
) -> Result<(), &'static str> {
    use toml_edit::{table, value};

    let recorder = doc["recorder"].or_insert(table()).as_table_like_mut().ok_or("recorder")?;
    recorder.insert("raw_output_dir", value(cfg.recorder.raw_output_dir.clone()));
    match &cfg.recorder.notes_dir {
        Some(dir) => {
            recorder.insert("notes_dir", value(dir.clone()));
        }
        None => {
            recorder.remove("notes_dir");
        }
    }
    recorder.insert("record_graphics", value(cfg.recorder.record_graphics));
    recorder.insert("auto_stage_recording", value(cfg.recorder.auto_stage_recording));
    recorder.insert("start_with_launcher", value(cfg.recorder.start_with_launcher));
    recorder.insert("save_incomplete", value(cfg.recorder.save_incomplete));
    recorder.insert("retention_days", value(i64::from(cfg.recorder.retention_days)));
    recorder.insert("ring_mode", value(cfg.recorder.ring_mode));
    recorder.insert("ring_slots", value(cfg.recorder.ring_slots as i64));
    recorder.insert("ring_prefix", value(cfg.recorder.ring_prefix.clone()));

    let export = doc["export"].or_insert(table()).as_table_like_mut().ok_or("export")?;
    export.insert("sqlite_db_path", value(cfg.export.sqlite_db_path.clone()));
    export.insert("output_dir", value(cfg.export.output_dir.clone()));
    let motec = export
        .entry("motec")
        .or_insert(table())
        .as_table_like_mut()
        .ok_or("export.motec")?;
    motec.insert("profile", value(cfg.export.motec.profile.clone()));
    Ok(())
}

/// Spawn the chosen binary (`acr_motec.exe` if "Record directly to
/// MoTeC" is checked, `acr_recorder.exe` otherwise) and start tailing its
/// output into the log panel / status pill. `config_warning` (e.g. an
/// unparseable ring-slots value) is logged once recording starts rather
/// than shown in `status_text`, which this function clears immediately
/// below.
fn start_recording(window: &AppWindow, config_warning: Option<String>) {
    let motec_mode = window.get_recorder_motec_mode();
    let binary_name = if motec_mode {
        "acr_motec.exe"
    } else {
        "acr_recorder.exe"
    };
    let binary_path = process::resolve_binary(binary_name);

    let child = match process::spawn_hidden(&binary_path, &[acr_recorder::status::FLAG]) {
        Ok(child) => child,
        Err(e) => {
            window.set_recorder_status_text(
                format!("Failed to start {binary_name}: {e}").into(),
            );
            return;
        }
    };

    window.set_recorder_log_text("".into());
    window.set_recorder_status_text("".into());
    window.set_recorder_status_pill("Starting…".into());
    window.set_recorder_writing(false);
    window.set_recorder_running(true);
    append_log(window, &format!("Started {binary_name}"));
    if let Some(w) = config_warning {
        append_log(window, &format!("Warning: {w}"));
    }

    let window_weak = window.as_weak();
    std::thread::spawn(move || {
        let mut tracker = StatusTracker::new(legacy_status);
        let mut chime = RunChime::new(Tool::Recording);
        let result = process::wait_for_output(child, |is_stderr, line| {
            let window_weak = window_weak.clone();
            let update = tracker.observe(is_stderr, line);
            if let Some(chime) = chime.observe(&update) {
                chime.play();
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = window_weak.upgrade() {
                    apply_status(&window, update);
                }
            });
        });
        chime.exited(result.exit_code).play();

        let window_weak = window_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(window) = window_weak.upgrade() {
                window.set_recorder_running(false);
                window.set_recorder_writing(false);
                let line = match result.exit_code {
                    Some(code) => format!("Process exited (code {code})"),
                    None => "Process exited".to_string(),
                };
                append_log(&window, &line);
                if window.get_recorder_status_pill() != "Stopped" {
                    window.set_recorder_status_pill("Stopped".into());
                }
                window.invoke_recordings_refresh();
            }
        });
    });
}

/// Pill text from the human-readable output, for tools without `--status-json`.
fn legacy_status(line: &str) -> Option<Update> {
    if line.contains("Waiting for ACC shared memory") {
        Update::pill("Waiting for ACC/AC Rally…")
    } else if line.contains("Connected to ACC shared memory") {
        Update::pill("Connected")
    } else if line.contains("Recording to:") {
        Update::pill("Recording")
    } else if line.contains("Done. Recorded") {
        Update::pill("Stopped")
    } else {
        None
    }
}

fn apply_status(window: &AppWindow, update: Update) {
    if update.saved {
        window.invoke_recordings_refresh();
    }
    if let Some(pill) = update.pill {
        window.set_recorder_writing(is_writing(&pill));
        window.set_recorder_status_pill(pill.into());
    }
    if let Some(problem) = update.problem {
        window.set_recorder_status_text(problem.into());
    }
    if let Some(line) = update.log {
        append_log(window, &line);
    }
}

/// Whether the pill says that samples are being written, for the lamp.
fn is_writing(pill: &str) -> bool {
    pill.starts_with("Recording")
}

fn append_log(window: &AppWindow, line: &str) {
    crate::append_line!(window, get_recorder_log_text, set_recorder_log_text, line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_wrong_type_are_refused() {
        assert!(check_settings("").is_ok());
        assert!(check_settings("[recorder]\nraw_output_dir = \"D:/runs\"\n").is_ok());
        let typo = "[recorder]\nraw_output_dir = \"D:/runs\"\nring_slots = \"8\"\n";
        assert!(check_settings(typo).is_err());
    }

    #[test]
    fn saving_changes_the_edited_keys_and_keeps_the_rest() {
        let mut doc: toml_edit::DocumentMut = "# mine\n[recorder]\nring_slots = 3 # few\nother = 1\n[export]\nextra = \"x\"\n"
            .parse()
            .unwrap();
        let mut cfg = acr_recorder::config::Config::default();
        cfg.export.sqlite_db_path = "my.db".into();
        cfg.export.output_dir = "out".into();
        cfg.recorder.auto_stage_recording = true;
        cfg.recorder.start_with_launcher = false;
        cfg.recorder.save_incomplete = false;
        cfg.recorder.retention_days = 30;
        patch_document(&mut doc, &cfg).unwrap();
        let text = doc.to_string();
        assert!(text.contains("# mine") && text.contains("other = 1") && text.contains("extra = \"x\""));
        let read: acr_recorder::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(read.export.sqlite_db_path, "my.db");
        assert_eq!(read.export.output_dir, "out");
        let r = &read.recorder;
        assert!(!r.start_with_launcher);
        assert_eq!((r.auto_stage_recording, r.save_incomplete, r.retention_days), (true, false, 30));
        assert_eq!(read.recorder.ring_slots, cfg.recorder.ring_slots);
    }

    #[test]
    fn only_automatic_recording_starts_with_the_launcher_and_only_if_wanted() {
        let starts = |text: &str| {
            let cfg: acr_recorder::config::Config = toml::from_str(text).unwrap();
            starts_with_launcher(&cfg.recorder)
        };
        assert!(!starts(""));
        assert!(starts("[recorder]\nauto_stage_recording = true\n"));
        assert!(!starts("[recorder]\nauto_stage_recording = true\nstart_with_launcher = false\n"));
        assert!(!starts("[recorder]\nstart_with_launcher = true\n"));
    }

    #[test]
    fn the_lamp_is_red_only_while_samples_are_written() {
        let mut tracker = StatusTracker::new(legacy_status);
        let mut writing = |state: &str, message: &str| {
            let line = format!(r#"{{"v":1,"tool":"t","state":"{state}","ts":"x","message":"{message}"}}"#);
            tracker.observe(false, &line).pill.map(|pill| (is_writing(&pill), pill))
        };
        assert!(!writing("connected", "Connected to the game").unwrap().0);
        assert_eq!(writing("idle", "Waiting for a stage"), Some((false, "Waiting for a stage".into())));
        assert!(writing("recording", "Recording").unwrap().0);
        assert_eq!(writing("saved", "Stage run saved"), None);
        assert!(!writing("stopping", "").unwrap().0);
    }

    #[test]
    fn a_key_in_place_of_a_table_is_an_error_not_a_panic() {
        let mut doc: toml_edit::DocumentMut = "export = 5\n".parse().unwrap();
        assert_eq!(patch_document(&mut doc, &Default::default()), Err("export"));
    }
}
