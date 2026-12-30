//! The recording library: what is in the raw output folder, without loading
//! whole recordings. No UI here; see `recordings_panel.rs`.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use acr_recorder::export::{rkyv_format, sqlite_export};
use acr_recorder::notes;
use acr_recorder::stage_run::StageResult;
use chrono::{DateTime, Local, Utc};

/// A recording written to more recently than this may still be in progress.
const IN_USE_WINDOW: Duration = Duration::from_secs(10);

/// Shown in the list for a recording without a label or notes; also found by the search.
pub(crate) const INCOMPLETE: &str = "Incomplete run";

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Recording {
    /// The physics `.rkyv` file.
    pub(crate) path: PathBuf,
    pub(crate) started: Option<DateTime<Utc>>,
    pub(crate) track: String,
    pub(crate) car: String,
    pub(crate) duration_secs: f64,
    /// All files of the recording together.
    pub(crate) size_bytes: u64,
    pub(crate) has_csv: bool,
    pub(crate) has_ld: bool,
    pub(crate) in_database: bool,
    pub(crate) label: String,
    pub(crate) notes: String,
    /// An automatic stage run that ended before the end of the stage.
    pub(crate) incomplete: bool,
    /// Nothing was recorded. A file with data that can't be read is not empty.
    pub(crate) empty: bool,
    /// Why the file or its notes can't be read.
    pub(crate) problem: Option<String>,
}

impl Recording {
    pub(crate) fn name(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub(crate) fn date_text(&self) -> String {
        self.started.map_or_else(String::new, |t| {
            t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
        })
    }

    pub(crate) fn exported_text(&self) -> String {
        [(self.has_csv, "CSV"), (self.has_ld, "LD"), (self.in_database, "DB")]
            .iter()
            .filter(|(done, _)| *done)
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Every word of `query` occurs somewhere in the recording's texts.
    fn matches(&self, query: &str) -> bool {
        let text = [
            self.name(),
            self.date_text(),
            self.track.clone(),
            self.car.clone(),
            self.label.clone(),
            self.notes.clone(),
            if self.incomplete { INCOMPLETE.into() } else { String::new() },
        ]
        .join("\n")
        .to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

/// Where exports go; decides the "exported" state.
#[derive(Debug, Clone)]
pub(crate) struct Folders {
    pub(crate) raw_dir: PathBuf,
    /// `[export] output_dir`; `None` means next to the recording.
    pub(crate) export_dir: Option<PathBuf>,
    pub(crate) database: PathBuf,
}

impl Folders {
    pub(crate) fn from_config(cfg: &acr_recorder::config::Config) -> Self {
        use acr_recorder::config::resolve_path;
        let export_dir = cfg.export.output_dir.trim();
        Self {
            raw_dir: resolve_path(&cfg.recorder.raw_output_dir),
            export_dir: (!export_dir.is_empty()).then(|| resolve_path(export_dir)),
            database: resolve_path(&cfg.export.sqlite_db_path),
        }
    }

    /// The file `acr_export --csv` writes for `recording` (`csv` or `ld`).
    pub(crate) fn exported_file(&self, recording: &Path, extension: &str) -> PathBuf {
        let mut name = recording.file_stem().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(extension);
        match &self.export_dir {
            Some(dir) => dir.join(name),
            None => recording.with_file_name(name),
        }
    }
}

/// List all recordings in the raw folder. Damaged ones are listed with a
/// `problem`.
pub(crate) fn scan(folders: &Folders) -> Result<Vec<Recording>, String> {
    let entries = std::fs::read_dir(&folders.raw_dir)
        .map_err(|e| format!("Can't read {}: {e}", folders.raw_dir.display()))?;
    // A locked or foreign database only costs the "DB" mark.
    let in_database = sqlite_export::exported_source_files(&folders.database).unwrap_or_default();
    Ok(entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_physics_recording(p))
        .map(|p| read_recording(p, folders, &in_database))
        .collect())
}

fn is_physics_recording(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".rkyv") && !name.ends_with(".graphics.rkyv") && !name.starts_with('.') && path.is_file()
}

fn read_recording(path: PathBuf, folders: &Folders, in_database: &HashSet<String>) -> Recording {
    let mut r = Recording::default();
    match rkyv_format::summarize_physics(&path) {
        Ok(summary) => {
            r.duration_secs = summary.duration_secs;
            r.empty = summary.samples == 0 && !summary.cut_off;
            if r.empty {
                r.problem = Some("Empty: no driving data".into());
            } else if summary.samples == 0 {
                r.problem = Some("Cut off: no readable data".into());
            }
        }
        Err(e) => r.problem = Some(format!("Unreadable recording: {e}")),
    }
    if let Some(statics) = rkyv_format::load_statics(&path) {
        r.track = statics.track.trim().to_string();
        r.car = statics.car_model.trim().to_string();
    }
    let mut start = String::new();
    match notes::read_notes_json(&path) {
        Ok(Some(n)) => {
            r.label = n.label.unwrap_or_default();
            r.notes = n.notes;
            r.incomplete = n.stage_result.as_deref() == Some(StageResult::Incomplete.as_str());
            start = n.recording_start_utc;
        }
        Ok(None) => {}
        Err(e) => {
            r.problem.get_or_insert(format!("Unreadable notes file: {e}"));
        }
    }
    r.started = parse_time(&start)
        .or_else(|| rkyv_format::load_created_at(&path).as_deref().and_then(parse_time))
        .or_else(|| modified(&path).map(DateTime::<Utc>::from));
    r.size_bytes = files_of(&path)
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    r.has_csv = is_up_to_date(&folders.exported_file(&path, "csv"), &path);
    r.has_ld = is_up_to_date(&folders.exported_file(&path, "ld"), &path);
    r.in_database = in_database.contains(path.file_name().unwrap_or_default().to_string_lossy().as_ref());
    r.path = path;
    r
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text.trim()).ok().map(|t| t.with_timezone(&Utc))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// `export` exists and is not older than `recording` (a ring slot is
/// overwritten under the same name).
pub(crate) fn is_up_to_date(export: &Path, recording: &Path) -> bool {
    match (modified(export), modified(recording)) {
        (Some(export), Some(recording)) => export >= recording,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortKey {
    Date,
    Track,
    Car,
    Duration,
    Size,
    Exported,
    Label,
}

impl SortKey {
    /// The names used by the column headers in `app.slint`.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "date" => Self::Date,
            "track" => Self::Track,
            "car" => Self::Car,
            "duration" => Self::Duration,
            "size" => Self::Size,
            "exported" => Self::Exported,
            "label" => Self::Label,
            _ => return None,
        })
    }

    fn compare(self, a: &Recording, b: &Recording) -> Ordering {
        let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
        match self {
            Self::Date => a.started.cmp(&b.started),
            Self::Track => text(&a.track, &b.track),
            Self::Car => text(&a.car, &b.car),
            Self::Duration => a.duration_secs.total_cmp(&b.duration_secs),
            Self::Size => a.size_bytes.cmp(&b.size_bytes),
            Self::Exported => a.exported_text().cmp(&b.exported_text()),
            Self::Label => text(&a.label, &b.label),
        }
    }
}

/// The recordings to show. Equal ones are ordered newest first.
pub(crate) fn select<'a>(
    all: &'a [Recording],
    query: &str,
    key: SortKey,
    descending: bool,
) -> Vec<&'a Recording> {
    let mut shown: Vec<&Recording> = all.iter().filter(|r| r.matches(query)).collect();
    shown.sort_by(|a, b| {
        let order = key.compare(a, b);
        let order = if descending { order.reverse() } else { order };
        order
            .then_with(|| b.started.cmp(&a.started))
            .then_with(|| a.path.cmp(&b.path))
    });
    shown
}

pub(crate) use acr_recorder::recorder::recording_files as files_of;

/// Delete exactly `files`, a list from [`files_of`] that the user confirmed.
/// Nothing is deleted if another program has one of them open, or if the physics
/// file, which goes first, can't be deleted. After that the rest is attempted
/// even if one fails. The error says what was deleted and what is left.
pub(crate) fn delete(files: &[PathBuf], now: SystemTime) -> Result<(), String> {
    let recently_written = files.iter().any(|f| {
        modified(f).is_some_and(|t| now.duration_since(t).unwrap_or_default() < IN_USE_WINDOW)
            && !f.to_string_lossy().ends_with(".notes.json")
    });
    if recently_written {
        return Err("Nothing was deleted: the recording was written to a few seconds ago and may still be running.".into());
    }
    for file in files {
        if let Some(e) = held_open(file) {
            return Err(format!("Nothing was deleted: {}: {e}", file_name(file)));
        }
    }
    let mut deleted = Vec::new();
    let mut left = Vec::new();
    for (i, file) in files.iter().enumerate() {
        match std::fs::remove_file(file) {
            Ok(()) => deleted.push(file_name(file)),
            Err(e) if i == 0 => {
                return Err(format!("Nothing was deleted: {}: {e}", file_name(file)));
            }
            Err(e) => left.push(format!("{} ({e})", file_name(file))),
        }
    }
    if left.is_empty() {
        return Ok(());
    }
    Err(format!("Deleted {}. Not deleted: {}", deleted.join(", "), left.join(", ")))
}

/// The error if another program keeps `file` from being deleted.
#[cfg(windows)]
fn held_open(file: &Path) -> Option<std::io::Error> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 7;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let opened = std::fs::OpenOptions::new().access_mode(DELETE).share_mode(SHARE_ALL).open(file);
    opened.err().filter(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
}

/// Elsewhere an open file can be deleted.
#[cfg(not(windows))]
fn held_open(_file: &Path) -> Option<std::io::Error> {
    None
}

/// A recording to delete, with the files the user was asked about.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Doomed {
    pub(crate) path: PathBuf,
    pub(crate) files: Vec<PathBuf>,
    /// Picked because it is empty: keep it if it no longer is.
    pub(crate) only_if_empty: bool,
}

/// Delete several recordings, each as [`delete`] does; one that fails doesn't
/// stop the others. Returns what to tell the user.
pub(crate) fn delete_all(doomed: &[Doomed], now: SystemTime) -> String {
    let mut deleted = 0;
    let mut kept = Vec::new();
    for d in doomed {
        let result = if d.only_if_empty && !is_empty(&d.path) {
            Err("Nothing was deleted: it is not empty any more.".into())
        } else {
            delete(&d.files, now)
        };
        match result {
            Ok(()) => deleted += 1,
            Err(e) => kept.push((file_name(&d.path), e)),
        }
    }
    match (doomed.len(), kept.as_slice()) {
        (_, []) if deleted == 1 => "Deleted.".into(),
        (_, []) => format!("Deleted {deleted} recordings."),
        (1, [(_, e)]) => e.clone(),
        (all, [(name, e), rest @ ..]) => {
            let more = if rest.is_empty() { String::new() } else { format!(" (and {} more)", rest.len()) };
            format!("Deleted {deleted} of {all} recordings. {name}{more}: {e}")
        }
    }
}

fn is_empty(path: &Path) -> bool {
    rkyv_format::summarize_physics(path).is_ok_and(|s| s.samples == 0 && !s.cut_off)
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub(crate) fn duration_text(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub(crate) fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{:.2} GB", mb / 1000.0)
    } else {
        format!("{mb:.1} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acr_recorder::record::test_support::{statics_record, write_recording};
    use acr_recorder::test_dir::TestDir;

    fn folders(dir: &TestDir) -> Folders {
        Folders {
            raw_dir: dir.path().to_path_buf(),
            export_dir: None,
            database: dir.path().join("telemetry.db"),
        }
    }

    fn later() -> SystemTime {
        SystemTime::now() + Duration::from_secs(60)
    }

    #[test]
    fn scan_reads_details_and_survives_damaged_files() {
        let dir = TestDir::new("scan");
        let good = dir.path().join("acc_physics_1.rkyv");
        write_recording(&good, Some(&statics_record("Alsace", "Fabia", "A", "", "")), 3.0).unwrap();
        notes::save_label_and_notes(&good, "Softer", "understeer").unwrap();
        write_recording(&dir.path().join("bare.rkyv"), None, 1.0).unwrap();
        std::fs::remove_file(dir.path().join("bare.json")).unwrap();
        std::fs::write(dir.path().join("broken.rkyv"), b"nonsense").unwrap();
        // Only the file header, as when recording stops before driving starts.
        let header = &std::fs::read(&good).unwrap()[..16];
        std::fs::write(dir.path().join("empty.rkyv"), header).unwrap();
        std::fs::copy(dir.path().join("acc_physics_1.json"), dir.path().join("empty.json")).unwrap();
        // Ends inside the first chunk: there is data, but none that can be read.
        std::fs::write(dir.path().join("cut.rkyv"), &std::fs::read(&good).unwrap()[..200]).unwrap();
        std::fs::copy(dir.path().join("acc_physics_1.json"), dir.path().join("cut.json")).unwrap();
        // The recorder was killed before it wrote anything.
        std::fs::write(dir.path().join("zero.rkyv"), b"").unwrap();
        std::fs::write(dir.path().join("other.txt"), b"x").unwrap();

        let all = scan(&folders(&dir)).unwrap();
        let find = |name: &str| all.iter().find(|r| r.name() == name).unwrap();
        assert_eq!(all.len(), 6);
        let r = find("acc_physics_1");
        assert_eq!((r.track.as_str(), r.car.as_str()), ("Alsace", "Fabia"));
        assert_eq!((r.label.as_str(), r.notes.as_str()), ("Softer", "understeer"));
        assert!((r.duration_secs - 3.0).abs() < 0.02, "{}", r.duration_secs);
        assert!(r.started.is_some() && r.problem.is_none() && r.size_bytes > 100_000);
        assert_eq!(r.exported_text(), "");
        assert!(find("bare").started.is_some());
        assert!(find("broken").problem.is_some());
        assert!(find("empty").problem.as_deref().unwrap().starts_with("Empty"));
        assert!(find("cut").problem.as_deref().unwrap().starts_with("Cut off"));
        let mut empty: Vec<String> = all.iter().filter(|r| r.empty).map(Recording::name).collect();
        empty.sort();
        assert_eq!(empty, ["empty", "zero"]);
        // Looking at the database must not create it.
        assert!(!dir.path().join("telemetry.db").exists());
    }

    #[test]
    fn scan_of_a_missing_folder_is_an_error() {
        let dir = TestDir::new("missing");
        let mut f = folders(&dir);
        f.raw_dir = dir.path().join("nope");
        assert!(scan(&f).unwrap_err().contains("nope"));
    }

    #[test]
    fn exports_count_only_when_newer_than_the_recording() {
        let dir = TestDir::new("exports");
        let rec = dir.path().join("a.rkyv");
        std::fs::write(&rec, b"x").unwrap();
        let mut f = folders(&dir);
        assert_eq!(f.exported_file(&rec, "csv"), dir.path().join("a.csv"));
        let csv = f.exported_file(&rec, "csv");
        assert!(!is_up_to_date(&csv, &rec));
        std::fs::write(&csv, b"x").unwrap();
        assert!(is_up_to_date(&csv, &rec));
        std::fs::File::options().write(true).open(&rec).unwrap().set_modified(later()).unwrap();
        assert!(!is_up_to_date(&csv, &rec));
        f.export_dir = Some(PathBuf::from("out"));
        assert_eq!(f.exported_file(&rec, "ld"), Path::new("out").join("a.ld"));
    }

    fn rec(name: &str, day: u32, track: &str, secs: f64) -> Recording {
        Recording {
            path: PathBuf::from(format!("{name}.rkyv")),
            started: parse_time(&format!("2026-12-{day:02}T12:00:00Z")),
            track: track.into(),
            car: "Fabia".into(),
            duration_secs: secs,
            ..Recording::default()
        }
    }

    #[test]
    fn search_and_sort() {
        let mut all = vec![rec("a", 1, "Alsace", 90.0), rec("b", 3, "wales", 30.0), rec("c", 2, "Alsace", 60.0)];
        all[1].label = "Wet test".into();
        let names = |q: &str, k, d| -> Vec<String> { select(&all, q, k, d).iter().map(|r| r.name()).collect() };
        assert_eq!(names("", SortKey::Date, true), ["b", "c", "a"]);
        assert_eq!(names("", SortKey::Duration, false), ["b", "c", "a"]);
        assert_eq!(names("", SortKey::Track, false), ["c", "a", "b"]);
        assert_eq!(names("", SortKey::Track, true), ["b", "c", "a"]);
        assert_eq!(names("fabia WET", SortKey::Date, true), ["b"]);
        all[2].incomplete = true;
        let names = |q: &str, k, d| -> Vec<String> { select(&all, q, k, d).iter().map(|r| r.name()).collect() };
        assert_eq!(names("incomplete", SortKey::Date, true), ["c"]);
        assert!(names("fabia dry", SortKey::Date, true).is_empty());
        for key in ["date", "track", "car", "duration", "size", "exported", "label"] {
            assert!(SortKey::from_name(key).is_some());
        }
        assert_eq!(SortKey::from_name("x"), None);
    }

    #[test]
    fn delete_removes_only_the_recordings_own_files() {
        let dir = TestDir::new("delete");
        let own = ["r.rkyv", "r.graphics.rkyv", "r.json", "r.notes.json"];
        let others = ["r.csv", "r.ld", "r2.rkyv", "r.jsonl", "r.graphics.csv", "r_1.json"];
        for f in own.iter().chain(&others) {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let files = files_of(&dir.path().join("r.rkyv"));
        assert_eq!(files, own.map(|f| dir.path().join(f)));

        // Just written: refused, and nothing is gone.
        assert!(delete(&files, SystemTime::now()).is_err());
        assert_eq!(files_of(&dir.path().join("r.rkyv")).len(), 4);

        delete(&files, later()).unwrap();
        assert!(files_of(&dir.path().join("r.rkyv")).is_empty());
        for f in others {
            assert!(dir.path().join(f).exists(), "{f}");
        }
    }

    #[test]
    fn deleting_several_goes_on_after_a_failure_and_keeps_what_is_not_empty() {
        let dir = TestDir::new("delete_all");
        let path = |name: &str| dir.path().join(name);
        write_recording(&path("driven.rkyv"), None, 1.0).unwrap();
        for name in ["e1", "e2"] {
            let header = &std::fs::read(path("driven.rkyv")).unwrap()[..16];
            std::fs::write(path(&format!("{name}.rkyv")), header).unwrap();
            std::fs::copy(path("driven.json"), path(&format!("{name}.json"))).unwrap();
        }
        let doomed = |name: &str, only_if_empty| {
            let path = path(name);
            Doomed { files: files_of(&path), path, only_if_empty }
        };
        // Data arrived between the question and the answer.
        let all = [doomed("driven.rkyv", true), doomed("e1.rkyv", true), doomed("e2.rkyv", true)];
        let text = delete_all(&all, later());
        assert!(text.starts_with("Deleted 2 of 3 recordings. driven.rkyv: Nothing was deleted"), "{text}");
        assert!(path("driven.rkyv").exists() && path("driven.json").exists());
        assert!(!path("e1.rkyv").exists() && !path("e2.json").exists());

        assert_eq!(delete_all(&[doomed("driven.rkyv", false)], later()), "Deleted.");
        assert!(!path("driven.rkyv").exists());
    }

    #[test]
    fn a_failed_delete_says_what_is_gone_and_what_is_left() {
        let dir = TestDir::new("delete_fails");
        let path = |name: &str| dir.path().join(name);
        for f in ["r.rkyv", "r.notes.json"] {
            std::fs::write(path(f), b"x").unwrap();
        }
        // A folder can't be removed as a file.
        std::fs::create_dir(path("r.json")).unwrap();
        let now = later();
        let e = delete(&[path("r.json"), path("r.rkyv")], now).unwrap_err();
        assert!(e.starts_with("Nothing was deleted: r.json"), "{e}");
        assert!(path("r.rkyv").exists());

        let e = delete(&[path("r.rkyv"), path("r.json"), path("r.notes.json")], now).unwrap_err();
        assert!(e.starts_with("Deleted r.rkyv, r.notes.json. Not deleted: r.json ("), "{e}");
        assert!(!path("r.rkyv").exists() && !path("r.notes.json").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_open_elsewhere_keeps_the_whole_recording() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TestDir::new("delete_held_open");
        for f in ["r.rkyv", "r.json", "r.notes.json"] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let files = files_of(&dir.path().join("r.rkyv"));
        // Others may read and write it, but not delete it.
        let open = std::fs::OpenOptions::new().read(true).share_mode(3).open(dir.path().join("r.json")).unwrap();
        let e = delete(&files, later()).unwrap_err();
        assert!(e.starts_with("Nothing was deleted: r.json: "), "{e}");
        assert_eq!(files_of(&dir.path().join("r.rkyv")), files);

        drop(open);
        delete(&files, later()).unwrap();
        assert!(files_of(&dir.path().join("r.rkyv")).is_empty());
    }

    #[test]
    fn texts() {
        assert_eq!(duration_text(0.0), "0:00");
        assert_eq!(duration_text(599.6), "10:00");
        assert_eq!(duration_text(3725.0), "1:02:05");
        assert_eq!(size_text(1_500_000), "1.5 MB");
        assert_eq!(size_text(2_340_000_000), "2.34 GB");
    }
}
