//! Recordings tab: the recordings in the raw output folder, with export, label
//! and notes editing, delete, and "Open in Shakedown Engineer". The logic is in
//! `recordings.rs`; file work runs through `background::run`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::export_panel::{build_invocations, ExportInput};
use crate::recordings::{self, Folders, Recording, SortKey};
use crate::{background, process, sde, AppState, AppWindow, RecordingRow};

/// The last scan. Behind a mutex because background results arrive through
/// `Send` closures; only the UI thread ever locks it.
#[derive(Default)]
struct Library {
    all: Vec<Recording>,
    /// Scans started. An older scan that finishes late is dropped.
    scans: u64,
    selected: Option<PathBuf>,
    /// Files listed in the delete question.
    delete_files: Vec<PathBuf>,
}

type Shared = Arc<Mutex<Library>>;

fn lock(library: &Shared) -> MutexGuard<'_, Library> {
    library.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn init(window: &AppWindow, state: Rc<RefCell<AppState>>) {
    let library = Shared::default();

    // Every callback needs the same three things.
    macro_rules! on {
        ($register:ident, |$window:ident, $state:ident, $library:ident $(, $arg:ident)*| $body:expr) => {{
            let window_weak = window.as_weak();
            let state = state.clone();
            let library = library.clone();
            window.$register(move |$($arg),*| {
                let Some(window) = window_weak.upgrade() else { return };
                let ($window, $state, $library) = (&window, &state, &library);
                $body
            });
        }};
    }

    on!(on_recordings_refresh, |window, state, library| refresh(window, state, library));
    on!(on_recordings_view_changed, |window, _state, library| show_rows(window, library));
    on!(on_recordings_sort_by, |window, _state, library, column| {
        // The same column again reverses; dates start with the newest.
        let descending = if window.get_recordings_sort() == column {
            !window.get_recordings_descending()
        } else {
            column == "date"
        };
        window.set_recordings_sort(column);
        window.set_recordings_descending(descending);
        show_rows(window, library);
    });
    on!(on_recordings_select, |window, _state, library, path| {
        if has_unsaved_notes(window) {
            window.set_recordings_status("Save or revert the notes of this recording first.".into());
            return;
        }
        lock(library).selected = Some(PathBuf::from(path.as_str()));
        window.set_recordings_status("".into());
        show_selection(window, library);
    });
    on!(on_recordings_open_folder, |_window, state, _library| {
        let folder = Folders::from_config(&state.borrow().config).raw_dir;
        process::open_external(&folder.to_string_lossy());
    });
    on!(on_recordings_revert_notes, |window, _state, library| show_selection(window, library));
    on!(on_recordings_save_notes, |window, _state, library| save_notes(window, library));
    on!(on_recordings_export, |window, state, library, sqlite| {
        if let Some(recording) = selection(library) {
            export(window, state, &recording, sqlite, false);
        }
    });
    on!(on_recordings_open_in_sde, |window, state, library| open_in_sde(window, state, library));
    on!(on_recordings_delete, |window, _state, library| ask_delete(window, library));
    on!(on_recordings_delete_cancel, |window, _state, library| end_delete(window, library));
    on!(on_recordings_delete_confirm, |window, _state, library| delete(window, library));

    refresh(window, &state, &library);
}

fn selection(library: &Shared) -> Option<Recording> {
    let l = lock(library);
    let path = l.selected.as_ref()?;
    l.all.iter().find(|r| r.path == *path).cloned()
}

fn has_unsaved_notes(window: &AppWindow) -> bool {
    window.get_recordings_label() != window.get_recordings_saved_label()
        || window.get_recordings_notes() != window.get_recordings_saved_notes()
}

/// Scan the raw folder in the background and show the result.
fn refresh(window: &AppWindow, state: &Rc<RefCell<AppState>>, library: &Shared) {
    let folders = Folders::from_config(&state.borrow().config);
    let scan = {
        let mut l = lock(library);
        l.scans += 1;
        l.scans
    };
    window.set_recordings_folder(folders.raw_dir.to_string_lossy().into_owned().into());
    window.set_recordings_scanning(true);
    let library = library.clone();
    background::run(
        window,
        move || recordings::scan(&folders),
        move |window, result| {
            {
                let mut l = lock(&library);
                if l.scans != scan {
                    return;
                }
                l.all = match result {
                    Ok(all) => all,
                    Err(e) => {
                        window.set_recordings_status(e.into());
                        Vec::new()
                    }
                };
            }
            window.set_recordings_scanning(false);
            show_rows(window, &library);
            // Don't overwrite what the user is typing.
            if selection(&library).is_none() || !has_unsaved_notes(window) {
                show_selection(window, &library);
            }
        },
    );
}

fn show_rows(window: &AppWindow, library: &Shared) {
    let l = lock(library);
    let key = SortKey::from_name(&window.get_recordings_sort()).unwrap_or(SortKey::Date);
    let shown = recordings::select(
        &l.all,
        &window.get_recordings_search(),
        key,
        window.get_recordings_descending(),
    );
    window.set_recordings_count(format!("{} of {}", shown.len(), l.all.len()).into());
    let rows: Vec<RecordingRow> = shown.into_iter().map(row).collect();
    window.set_recordings_rows(ModelRc::new(VecModel::from(rows)));
}

fn row(r: &Recording) -> RecordingRow {
    RecordingRow {
        path: r.path.to_string_lossy().into_owned().into(),
        date: r.date_text().into(),
        track: r.track.as_str().into(),
        car: r.car.as_str().into(),
        duration: recordings::duration_text(r.duration_secs).into(),
        size: recordings::size_text(r.size_bytes).into(),
        exported: r.exported_text().into(),
        label: match (&r.problem, r.label.is_empty()) {
            (Some(problem), _) => format!("⚠ {problem}"),
            (None, false) => r.label.clone(),
            (None, true) => r.notes.lines().next().unwrap_or_default().to_string(),
        }
        .into(),
    }
}

/// Fill the details below the list from the selected recording.
fn show_selection(window: &AppWindow, library: &Shared) {
    end_delete(window, library);
    let recording = selection(library);
    if recording.is_none() {
        lock(library).selected = None;
    }
    let r = recording.unwrap_or_default();
    window.set_recordings_selected(r.path.to_string_lossy().into_owned().into());
    set_notes(window, &r.label, &r.notes);
}

fn set_notes(window: &AppWindow, label: &str, notes: &str) {
    window.set_recordings_label(label.into());
    window.set_recordings_saved_label(label.into());
    window.set_recordings_notes(notes.into());
    window.set_recordings_saved_notes(notes.into());
}

fn save_notes(window: &AppWindow, library: &Shared) {
    let Some(recording) = selection(library) else { return };
    let label = window.get_recordings_label().trim().to_string();
    let notes = window.get_recordings_notes().trim().to_string();
    let library = library.clone();
    background::run(
        window,
        {
            let (path, label, notes) = (recording.path.clone(), label.clone(), notes.clone());
            move || acr_recorder::notes::save_label_and_notes(&path, &label, &notes)
        },
        move |window, result| {
            if let Err(e) = result {
                window.set_recordings_status(format!("Could not save the notes: {e}").into());
                return;
            }
            let still_selected = {
                let mut l = lock(&library);
                if let Some(r) = l.all.iter_mut().find(|r| r.path == recording.path) {
                    r.label = label.clone();
                    r.notes = notes.clone();
                }
                l.selected.as_ref() == Some(&recording.path)
            };
            if still_selected {
                set_notes(window, &label, &notes);
            }
            window.set_recordings_status("Notes saved.".into());
            show_rows(window, &library);
        },
    );
}

/// Run `acr_export` for one recording; with `then_open`, open the CSV in
/// Shakedown Engineer afterwards.
fn export(
    window: &AppWindow,
    state: &Rc<RefCell<AppState>>,
    recording: &Recording,
    sqlite: bool,
    then_open: bool,
) {
    if window.get_recordings_busy() {
        return;
    }
    if sqlite && recording.in_database {
        window.set_recordings_status("Already in the database.".into());
        return;
    }
    let config = state.borrow().config.clone();
    let folders = Folders::from_config(&config);
    let csv = folders.exported_file(&recording.path, "csv");
    let database = folders.database.to_string_lossy().into_owned();
    let invocations = build_invocations(
        &ExportInput::File(recording.path.clone()),
        !sqlite,
        sqlite,
        &database,
        config.export.output_dir.trim(),
    );
    let done = if sqlite {
        format!("Added to {database}")
    } else {
        format!("Wrote {}", csv.display())
    };
    let app = window.get_sde_app_path().to_string();

    window.set_recordings_busy(true);
    window.set_recordings_status(format!("Exporting {}…", recording.name()).into());
    background::run(
        window,
        move || -> Result<(), String> {
            let binary = process::resolve_binary("acr_export.exe");
            for args in &invocations {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let result = process::run_and_wait(&binary, &args, |_, _| {})
                    .map_err(|e| format!("Could not start {}: {e}", binary.display()))?;
                if !result.succeeded() {
                    return Err(result.failure_message("acr_export"));
                }
            }
            if then_open { sde::open(&app, &csv) } else { Ok(()) }
        },
        move |window, result| {
            window.set_recordings_busy(false);
            window.set_recordings_status(result.map_or_else(|e| e, |()| done).into());
            window.invoke_recordings_refresh();
        },
    );
}

fn open_in_sde(window: &AppWindow, state: &Rc<RefCell<AppState>>, library: &Shared) {
    let Some(recording) = selection(library) else { return };
    let csv = Folders::from_config(&state.borrow().config).exported_file(&recording.path, "csv");
    if !recordings::is_up_to_date(&csv, &recording.path) {
        export(window, state, &recording, false, true);
        return;
    }
    let status = match sde::open(&window.get_sde_app_path(), &csv) {
        Ok(()) => format!("Opened {}", csv.display()),
        Err(e) => e,
    };
    window.set_recordings_status(status.into());
}

/// First step of deleting: name the files and ask.
fn ask_delete(window: &AppWindow, library: &Shared) {
    let Some(recording) = selection(library) else { return };
    if window.get_recorder_running() {
        window.set_recordings_status("Stop recording before deleting.".into());
        return;
    }
    let files = recordings::files_of(&recording.path);
    window.set_recordings_delete_question(delete_question(&files).into());
    lock(library).delete_files = files;
}

fn delete_question(files: &[PathBuf]) -> String {
    let names: Vec<String> = files.iter().map(|f| recordings::file_name(f)).collect();
    format!(
        "Permanently delete {}? Exported files and database entries are kept.",
        names.join(", ")
    )
}

fn end_delete(window: &AppWindow, library: &Shared) {
    lock(library).delete_files.clear();
    window.set_recordings_delete_question("".into());
}

/// Second step: delete exactly the files that were named.
fn delete(window: &AppWindow, library: &Shared) {
    let files = std::mem::take(&mut lock(library).delete_files);
    window.set_recordings_delete_question("".into());
    if files.is_empty() {
        return;
    }
    if window.get_recorder_running() {
        window.set_recordings_status("Stop recording before deleting.".into());
        return;
    }
    // The recording's unsaved notes go with it.
    window.invoke_recordings_revert_notes();
    background::run(
        window,
        move || recordings::delete(&files, SystemTime::now()),
        |window, result| {
            window.set_recordings_status(result.map_or_else(|e| e, |()| "Deleted.".into()).into());
            window.invoke_recordings_refresh();
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_question_names_every_file() {
        let q = delete_question(&[PathBuf::from("/raw/a.rkyv"), PathBuf::from("/raw/a.json")]);
        assert!(q.contains("a.rkyv, a.json?"), "{q}");
    }

    #[test]
    fn rows_show_the_problem_the_label_or_the_first_note_line() {
        let mut r = Recording { notes: "first\nsecond".into(), ..Recording::default() };
        assert_eq!(row(&r).label, "first");
        r.label = "Softer".into();
        assert_eq!(row(&r).label, "Softer");
        r.problem = Some("bad".into());
        assert_eq!(row(&r).label, "⚠ bad");
    }
}
