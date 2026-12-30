//! Recordings tab: the recordings in the raw output folder, with export, label
//! and notes editing, delete, and "Open in Shakedown Engineer". The logic is in
//! `recordings.rs`; file work runs through `background::run`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::export_panel::{build_invocations, ExportInput};
use crate::recordings::{self, Doomed, Folders, Recording, SortKey};
use crate::{background, process, sde, AppState, AppWindow, RecordingRow};

/// The last scan. Behind a mutex because background results arrive through
/// `Send` closures; only the UI thread ever locks it.
#[derive(Default)]
struct Library {
    all: Vec<Recording>,
    /// Scans started. An older scan that finishes late is dropped.
    scans: u64,
    selected: Option<PathBuf>,
    /// Recordings with a tick. Only ones in the list: a search that hides a
    /// recording also unticks it, so nothing out of sight gets deleted.
    ticked: HashSet<PathBuf>,
    /// What the delete question is about.
    doomed: Vec<Doomed>,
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
    on!(on_recordings_view_changed, |window, _state, library| search_changed(window, library));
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
    on!(on_recordings_tick, |window, _state, library, path| tick(window, library, path.as_str()));
    on!(on_recordings_tick_all, |window, _state, library, on| tick_all(window, library, on));
    on!(on_recordings_delete, |window, _state, library| ask_delete(window, library, false));
    on!(on_recordings_delete_empty, |window, _state, library| ask_delete(window, library, true));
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
    if !may_show_folder(window, &folders.raw_dir) {
        return;
    }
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
            drop_stale_question(window, &library);
            show_rows(window, &library);
            // Don't overwrite what the user is typing.
            if selection(&library).is_none() || !has_unsaved_notes(window) {
                show_selection(window, &library);
            }
        },
    );
}

/// A search unticks what it hides, so a question about those is off.
fn search_changed(window: &AppWindow, library: &Shared) {
    end_delete(window, library);
    show_rows(window, library);
}

/// Another folder has other recordings, so unsaved notes would be lost.
fn may_show_folder(window: &AppWindow, folder: &Path) -> bool {
    let shown = window.get_recordings_folder();
    if shown.is_empty() || Path::new(shown.as_str()) == folder {
        return true;
    }
    if !has_unsaved_notes(window) {
        // What it says is about the old folder.
        window.set_recordings_status("".into());
        return true;
    }
    window.set_recordings_status(
        "Still showing the old folder: save or revert the notes of this recording, then refresh.".into(),
    );
    false
}

/// A delete question about recordings that are no longer listed is off.
fn drop_stale_question(window: &AppWindow, library: &Shared) {
    let stale = {
        let l = lock(library);
        l.doomed.iter().any(|d| !l.all.iter().any(|r| r.path == d.path))
    };
    if stale {
        end_delete(window, library);
    }
}

fn show_rows(window: &AppWindow, library: &Shared) {
    let mut guard = lock(library);
    let l = &mut *guard;
    let key = SortKey::from_name(&window.get_recordings_sort()).unwrap_or(SortKey::Date);
    let shown = recordings::select(
        &l.all,
        &window.get_recordings_search(),
        key,
        window.get_recordings_descending(),
    );
    window.set_recordings_count(format!("{} of {}", shown.len(), l.all.len()).into());
    let in_list: HashSet<&PathBuf> = shown.iter().map(|r| &r.path).collect();
    l.ticked.retain(|path| in_list.contains(path));
    let rows: Vec<RecordingRow> =
        shown.into_iter().map(|r| RecordingRow { ticked: l.ticked.contains(&r.path), ..row(r) }).collect();
    window.set_recordings_rows(ModelRc::new(VecModel::from(rows)));
    window.set_recordings_empty_count(count(l.all.iter().filter(|r| r.empty)));
    show_ticked(window, l);
}

fn count<T>(items: impl Iterator<Item = T>) -> i32 {
    i32::try_from(items.count()).unwrap_or(i32::MAX)
}

fn show_ticked(window: &AppWindow, l: &Library) {
    window.set_recordings_ticked_count(count(l.ticked.iter()));
    let size: u64 = l.all.iter().filter(|r| l.ticked.contains(&r.path)).map(|r| r.size_bytes).sum();
    window.set_recordings_ticked_size(recordings::size_text(size).into());
}

/// Tick or untick one recording. The rows stay, so the list keeps its place.
fn tick(window: &AppWindow, library: &Shared, path: &str) {
    end_delete(window, library);
    let mut l = lock(library);
    let on = !l.ticked.remove(Path::new(path));
    if on {
        l.ticked.insert(PathBuf::from(path));
    }
    set_ticks(window, |row| if row.path == path { on } else { row.ticked });
    show_ticked(window, &l);
}

/// Tick or untick every recording in the list.
fn tick_all(window: &AppWindow, library: &Shared, on: bool) {
    end_delete(window, library);
    let mut l = lock(library);
    l.ticked.clear();
    if on {
        l.ticked.extend(window.get_recordings_rows().iter().map(|row| PathBuf::from(row.path.as_str())));
    }
    set_ticks(window, |_| on);
    show_ticked(window, &l);
}

fn set_ticks(window: &AppWindow, ticked: impl Fn(&RecordingRow) -> bool) {
    let rows = window.get_recordings_rows();
    for i in 0..rows.row_count() {
        let Some(mut row) = rows.row_data(i) else { continue };
        let on = ticked(&row);
        if row.ticked != on {
            row.ticked = on;
            rows.set_row_data(i, row);
        }
    }
}

fn row(r: &Recording) -> RecordingRow {
    RecordingRow {
        ticked: false,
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
            (None, true) if r.notes.is_empty() && r.incomplete => recordings::INCOMPLETE.to_string(),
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

/// Why nothing may be deleted now. A recorder that waits in the menu holds a
/// file that looks like an empty recording, also if it was started by hand.
fn recorder_in_the_way(window: &AppWindow) -> Option<&'static str> {
    if window.get_recorder_running() {
        return Some("Stop recording before deleting.");
    }
    process::is_process_running(process::platform_binary_name("acr_recorder.exe"))
        .then_some("acr_recorder is running outside this launcher. Stop it before deleting.")
}

/// First step of deleting: name the recordings and ask. Takes the empty ones,
/// or the ticked ones, or without any ticks the selected one.
fn ask_delete(window: &AppWindow, library: &Shared, empty: bool) {
    if let Some(reason) = recorder_in_the_way(window) {
        window.set_recordings_status(reason.into());
        return;
    }
    let mut l = lock(library);
    let picked: Vec<&Recording> = l
        .all
        .iter()
        .filter(|r| match (empty, l.ticked.is_empty()) {
            (true, _) => r.empty,
            (false, false) => l.ticked.contains(&r.path),
            (false, true) => l.selected.as_ref() == Some(&r.path),
        })
        .collect();
    if picked.is_empty() {
        return;
    }
    let doomed: Vec<Doomed> = picked
        .iter()
        .map(|r| Doomed { path: r.path.clone(), files: recordings::files_of(&r.path), only_if_empty: empty })
        .collect();
    window.set_recordings_delete_question(delete_question(&picked, &doomed, empty).into());
    l.doomed = doomed;
}

fn delete_question(picked: &[&Recording], doomed: &[Doomed], empty: bool) -> String {
    const NAMED: usize = 3;
    const KEPT: &str = "Exported files and database entries are kept.";
    if let ([_], [one]) = (picked, doomed) {
        let names: Vec<String> = one.files.iter().map(|f| recordings::file_name(f)).collect();
        return format!("Permanently delete {}? {KEPT}", names.join(", "));
    }
    let mut names = picked.iter().take(NAMED).map(|r| r.name()).collect::<Vec<_>>().join(", ");
    if picked.len() > NAMED {
        names.push_str(&format!(" and {} more", picked.len() - NAMED));
    }
    let size = recordings::size_text(picked.iter().map(|r| r.size_bytes).sum());
    let kind = if empty { "empty recordings" } else { "recordings" };
    let with_notes = picked.iter().filter(|r| !r.label.is_empty() || !r.notes.is_empty()).count();
    let notes = if with_notes > 0 {
        format!(" {with_notes} of them with a label or notes.")
    } else {
        String::new()
    };
    format!("Permanently delete {} {kind} ({size})?{notes} {names}. {KEPT}", picked.len())
}

fn end_delete(window: &AppWindow, library: &Shared) {
    lock(library).doomed.clear();
    window.set_recordings_delete_question("".into());
}

/// Second step: delete exactly what was named.
fn delete(window: &AppWindow, library: &Shared) {
    let doomed = std::mem::take(&mut lock(library).doomed);
    window.set_recordings_delete_question("".into());
    if doomed.is_empty() {
        return;
    }
    if let Some(reason) = recorder_in_the_way(window) {
        window.set_recordings_status(reason.into());
        return;
    }
    let library = library.clone();
    background::run(
        window,
        move || recordings::delete_all(&doomed, SystemTime::now()),
        move |window, text| {
            window.set_recordings_status(text.into());
            drop_notes_of_deleted(window, &library);
            window.invoke_recordings_refresh();
        },
    );
}

/// Unsaved notes go with their recording, but stay if it could not be deleted.
fn drop_notes_of_deleted(window: &AppWindow, library: &Shared) {
    let gone = lock(library).selected.as_ref().is_some_and(|path| !path.exists());
    if gone {
        lock(library).selected = None;
        show_selection(window, library);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acr_recorder::test_dir::TestDir;

    fn doomed(r: &Recording) -> Doomed {
        let files = vec![r.path.clone(), r.path.with_extension("json")];
        Doomed { path: r.path.clone(), files, only_if_empty: false }
    }

    #[test]
    fn delete_question_names_every_file_of_one_recording() {
        let r = Recording { path: "/raw/a.rkyv".into(), ..Recording::default() };
        let q = delete_question(&[&r], &[doomed(&r)], false);
        assert!(q.contains("delete a.rkyv, a.json?"), "{q}");
    }

    #[test]
    fn delete_question_for_several_gives_number_size_and_notes() {
        let all: Vec<Recording> = (1..=5)
            .map(|i| Recording {
                path: format!("/raw/r{i}.rkyv").into(),
                size_bytes: 1_000_000,
                label: if i == 2 { "Wet".into() } else { String::new() },
                ..Recording::default()
            })
            .collect();
        let picked: Vec<&Recording> = all.iter().collect();
        let files: Vec<Doomed> = all.iter().map(doomed).collect();
        let q = delete_question(&picked, &files, true);
        assert!(q.contains("5 empty recordings (5.0 MB)? 1 of them with a label or notes. r1, r2, r3 and 2 more."), "{q}");
    }

    /// A window without a display, showing `files` as recordings.
    fn window_with(files: &[PathBuf]) -> (AppWindow, Shared) {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().unwrap();
        let library = Shared::default();
        lock(&library).all =
            files.iter().map(|path| Recording { path: path.clone(), ..Recording::default() }).collect();
        show_rows(&window, &library);
        (window, library)
    }

    fn doom_all(library: &Shared) {
        let mut l = lock(library);
        l.doomed = l.all.iter().map(doomed).collect();
    }

    #[test]
    fn a_search_calls_off_the_delete_question() {
        let (window, library) = window_with(&["/raw/a.rkyv".into(), "/raw/b.rkyv".into()]);
        tick_all(&window, &library, true);
        doom_all(&library);
        window.set_recordings_delete_question("Permanently delete 2 recordings?".into());

        window.set_recordings_search("b".into());
        search_changed(&window, &library);
        assert_eq!(window.get_recordings_delete_question(), "");
        assert!(lock(&library).doomed.is_empty());
        assert_eq!(window.get_recordings_ticked_count(), 1);
    }

    #[test]
    fn another_folder_waits_for_unsaved_notes() {
        let (window, _library) = window_with(&["/raw/a.rkyv".into()]);
        let (old, new) = (Path::new("/raw"), Path::new("/other"));
        assert!(may_show_folder(&window, old), "nothing shown yet");
        window.set_recordings_folder("/raw".into());
        assert!(may_show_folder(&window, new));

        window.set_recordings_notes("not saved".into());
        assert!(may_show_folder(&window, old));
        assert!(!may_show_folder(&window, new));
        assert!(window.get_recordings_status().starts_with("Still showing the old folder"));

        window.set_recordings_notes("".into());
        assert!(may_show_folder(&window, new));
        assert_eq!(window.get_recordings_status(), "");
    }

    #[test]
    fn a_question_about_unlisted_recordings_is_dropped() {
        let (window, library) = window_with(&["/raw/a.rkyv".into()]);
        doom_all(&library);
        window.set_recordings_delete_question("Permanently delete a.rkyv?".into());
        drop_stale_question(&window, &library);
        assert_ne!(window.get_recordings_delete_question(), "");

        lock(&library).all.clear();
        drop_stale_question(&window, &library);
        assert_eq!(window.get_recordings_delete_question(), "");
        assert!(lock(&library).doomed.is_empty());
    }

    #[test]
    fn unsaved_notes_stay_until_their_recording_is_gone() {
        let dir = TestDir::new("panel_unsaved_notes");
        let path = dir.path().join("a.rkyv");
        std::fs::write(&path, b"x").unwrap();
        let (window, library) = window_with(std::slice::from_ref(&path));
        lock(&library).selected = Some(path.clone());
        show_selection(&window, &library);
        window.set_recordings_notes("not saved".into());

        // Just written, so this delete is refused and the recording stays.
        doom_all(&library);
        delete(&window, &library);
        assert_eq!(window.get_recordings_notes(), "not saved");
        drop_notes_of_deleted(&window, &library);
        assert_eq!(window.get_recordings_notes(), "not saved");

        std::fs::remove_file(&path).unwrap();
        drop_notes_of_deleted(&window, &library);
        assert_eq!(window.get_recordings_notes(), "");
        assert_eq!(window.get_recordings_selected(), "");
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
