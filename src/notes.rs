//! Notes and annotations: acr_stop signals stop; acr_notes and acr_<field> are read on stop,
//! merged with parsed annotations (from #marker X# and [elapsed Ys] in acr_notes), and written
//! as a single <stem>.notes.json file. Grafana can use the annotations table for annotation layers.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Max size we read per file (avoid DoS from a buggy or malicious writer).
const NOTES_MAX_BYTES: usize = 64 * 1024;

/// Field names that have corresponding acr_<field> files (same as recording_notes columns except "notes").
pub const RECORDING_NOTES_FIELDS: &[&str] = &[
    "laptime",
    "result",
    "driver_impression",
    "tested_parameters",
    "conditions",
    "setup_notes",
    "session_goal",
    "incident",
];

pub const NOTES_FILENAME: &str = "acr_notes";
const ELAPSED_FILENAME: &str = "acr_elapsed_secs";
const SCRIPT_PATHS_FILENAME: &str = "acr_paths.txt";

/// One annotation: point in time (time_offset_sec) or range (time_end_sec). Grafana uses time/timeEnd in ms.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    /// Seconds since recording start (used as 1000000000 + time_offset_sec for Grafana time axis).
    pub time_offset_sec: f64,
    /// Optional end of region (seconds); if null, annotation is a point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_end_sec: Option<f64>,
    /// Display text.
    pub text: String,
    /// Tag for filtering (e.g. "good", "aborted").
    pub tag: String,
}

/// Root structure of <stem>.notes.json (written by recorder, read by acr_export).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordingNotesJson {
    #[serde(default)]
    pub recording_start_utc: String,
    #[serde(default)]
    pub recording_end_utc: String,
    /// Short name for the recording, set in the launcher or by acr_export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// How an automatically recorded stage run ended: see `stage_run::StageResult`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_result: Option<String>,
    /// Free-form notes text.
    #[serde(default)]
    pub notes: String,
    /// Field name -> content (from acr_<field> files).
    #[serde(default)]
    pub fields: HashMap<String, String>,
    /// Annotations for Grafana (point or range).
    #[serde(default)]
    pub annotations: Vec<Annotation>,
}

/// Call at recorder start: delete acr_notes, acr_elapsed_secs, and all acr_<field> in `dir`.
pub fn reset_notes_at_start(dir: &Path) -> std::io::Result<()> {
    let remove = |name: &str| {
        let p = dir.join(name);
        if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    };
    remove(NOTES_FILENAME);
    remove(ELAPSED_FILENAME);
    for f in RECORDING_NOTES_FIELDS {
        remove(&format!("acr_{}", f));
    }
    Ok(())
}

/// Write current elapsed seconds to dir/acr_elapsed_secs for batch scripts.
pub fn write_elapsed_secs(dir: &Path, elapsed_secs: u64) -> std::io::Result<()> {
    let p = dir.join(ELAPSED_FILENAME);
    std::fs::write(p, elapsed_secs.to_string())
}

/// Tell the marker scripts in `batch/` which folder and stop file this recorder
/// uses. They always look in the default folder, since they can't know which
/// config file the recorder was started with.
pub fn write_script_paths(default_dir: &Path, notes_dir: &Path, stop_file: &Path) -> std::io::Result<()> {
    let full = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let text = format!("notes_dir={}\r\nstop_file={}\r\n", full(notes_dir).display(), full(stop_file).display());
    std::fs::create_dir_all(default_dir)?;
    std::fs::write(default_dir.join(SCRIPT_PATHS_FILENAME), text)
}

/// Read up to NOTES_MAX_BYTES from a path, return trimmed string.
fn read_file_trim(path: &Path) -> std::io::Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut f = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity(NOTES_MAX_BYTES.min(4096));
    let mut buf = [0u8; 4096];
    let mut total = 0usize;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let take = (NOTES_MAX_BYTES - total).min(n);
        raw.extend_from_slice(&buf[..take]);
        total += take;
        if total >= NOTES_MAX_BYTES {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw).trim_end().to_string();
    Ok(if text.is_empty() { None } else { Some(text) })
}

/// True if line is voicenote format but timestamp is outside (possibly padded) window.
fn is_voicenote_outside_window(line: &str, window_start: &str, window_end: &str) -> bool {
    let line = line.trim();
    let Some(tab_pos) = line.find('\t') else {
        return false;
    };
    let ts_str = line[..tab_pos].trim();
    let voice_utc = match chrono::DateTime::parse_from_rfc3339(ts_str).ok() {
        Some(v) => v,
        None => return false,
    };
    let start_utc = match chrono::DateTime::parse_from_rfc3339(window_start).ok() {
        Some(s) => s,
        None => return false,
    };
    let end_utc = match chrono::DateTime::parse_from_rfc3339(window_end).ok() {
        Some(e) => e,
        None => return false,
    };
    let voice_ts = voice_utc.with_timezone(&chrono::Utc);
    let start_ts = start_utc.with_timezone(&chrono::Utc);
    let end_ts = end_utc.with_timezone(&chrono::Utc);
    voice_ts < start_ts || voice_ts > end_ts
}

/// Parse acr_voicenote line: "ISO8601\ttext". Returns annotation params if within window.
/// recording_start_utc is used for time_offset_sec; window_start/end for filtering.
fn parse_voicenote_line(
    line: &str,
    recording_start_utc: &str,
    window_start: &str,
    window_end: &str,
) -> Option<Annotation> {
    let line = line.trim();
    let Some(tab_pos) = line.find('\t') else {
        return None;
    };
    let (ts_str, text) = line.split_at(tab_pos);
    let text = text[1..].trim();
    if text.is_empty() {
        return None;
    }
    let voice_utc = chrono::DateTime::parse_from_rfc3339(ts_str.trim()).ok()?;
    let rec_start = chrono::DateTime::parse_from_rfc3339(recording_start_utc).ok()?;
    let win_start = chrono::DateTime::parse_from_rfc3339(window_start).ok()?;
    let win_end = chrono::DateTime::parse_from_rfc3339(window_end).ok()?;
    let voice_ts = voice_utc.with_timezone(&chrono::Utc);
    let rec_start_ts = rec_start.with_timezone(&chrono::Utc);
    let win_start_ts = win_start.with_timezone(&chrono::Utc);
    let win_end_ts = win_end.with_timezone(&chrono::Utc);
    if voice_ts < win_start_ts || voice_ts > win_end_ts {
        return None;
    }
    let time_offset_sec = (voice_ts - rec_start_ts).num_milliseconds() as f64 / 1000.0;
    Some(Annotation {
        time_offset_sec,
        time_end_sec: None,
        text: text.to_string(),
        tag: "voicenote".to_string(),
    })
}

/// Parse one line: extract [elapsed Ns] (-> time_offset_sec) and #marker TAG# (-> tag). Returns (time_offset_sec, tag, text) only when the line contains #marker (so pure notes lines are not turned into annotations).
fn parse_annotation_line(line: &str) -> Option<(f64, String, String)> {
    let line = line.trim();
    if line.is_empty() || !line.contains("#marker ") {
        return None;
    }
    let mut time_offset_sec = 0.0_f64;
    let mut tag = String::from("marker");

    // [elapsed Ns] or [elapsed N s]
    if let Some(start) = line.find("[elapsed ") {
        let rest = &line[start + 9..];
        let end = rest.find(']').unwrap_or(rest.len());
        let num_str = rest[..end].trim().trim_end_matches('s').trim();
        if let Ok(n) = num_str.parse::<f64>() {
            time_offset_sec = n;
        }
    }
    // #marker TAG#
    if let Some(start) = line.find("#marker ") {
        let rest = &line[start + 8..];
        let end = rest.find('#').unwrap_or(rest.len());
        tag = rest[..end].trim().to_string();
        if tag.is_empty() {
            tag = "marker".into();
        }
    }

    let text = tag.clone();
    Some((time_offset_sec, tag, text))
}

/// True if a marker line starts with a time, `[2026-12-30 17:01:46]` in local
/// time, that is not within the recording. All runs of a session share one
/// `acr_notes`, and `[elapsed Ns]` alone doesn't say which run is meant.
fn is_marker_of_another_run(line: &str, recording_start_utc: &str, recording_end_utc: &str) -> bool {
    use chrono::{DateTime, Duration, Local, NaiveDateTime, TimeZone};
    let marked = line
        .trim()
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .and_then(|(time, _)| NaiveDateTime::parse_from_str(time.trim(), "%Y-%m-%d %H:%M:%S").ok())
        .and_then(|time| Local.from_local_datetime(&time).earliest());
    let (Some(marked), Ok(start), Ok(end)) = (
        marked,
        DateTime::parse_from_rfc3339(recording_start_utc),
        DateTime::parse_from_rfc3339(recording_end_utc),
    ) else {
        return false;
    };
    // The marker's time has whole seconds only.
    let rounding = Duration::seconds(1);
    marked < start - rounding || marked > end + rounding
}

/// Seconds to extend the notes window before recording start and after recording end.
const NOTES_WINDOW_PADDING_SECS: i64 = 10;

/// Load notes and annotations from acr_notes, filtered by recording time range.
/// Window is extended by 10 seconds before start and after end to avoid losing notes at boundaries.
/// Returns (notes_text, annotations). Used by acr_export when .notes.json has empty content.
pub fn load_notes_from_acr_notes(
    notes_dir: &Path,
    recording_start_utc: &str,
    recording_end_utc: &str,
) -> std::io::Result<(String, Vec<Annotation>)> {
    let notes_path = notes_dir.join(NOTES_FILENAME);
    let notes_body = read_file_trim(&notes_path)?.unwrap_or_default();

    // Extend window by padding to capture notes at boundaries
    let (window_start, window_end) = {
        let start_dt = chrono::DateTime::parse_from_rfc3339(recording_start_utc).ok();
        let end_dt = chrono::DateTime::parse_from_rfc3339(recording_end_utc).ok();
        match (start_dt, end_dt) {
            (Some(s), Some(e)) => {
                let pad = chrono::Duration::seconds(NOTES_WINDOW_PADDING_SECS);
                let ws = (s - pad).with_timezone(&chrono::Utc).to_rfc3339();
                let we = (e + pad).with_timezone(&chrono::Utc).to_rfc3339();
                (ws, we)
            }
            _ => (recording_start_utc.to_string(), recording_end_utc.to_string()),
        }
    };

    let mut annotations: Vec<Annotation> = Vec::new();
    let mut notes_lines: Vec<&str> = Vec::new();
    for line in notes_body.lines() {
        if let Some(ann) = parse_voicenote_line(line, recording_start_utc, &window_start, &window_end)
        {
            annotations.push(ann);
        } else if is_voicenote_outside_window(line, &window_start, &window_end) {
            continue; // Voicenote outside window – skip
        } else if let Some((time_offset_sec, tag, text)) = parse_annotation_line(line) {
            if is_marker_of_another_run(line, recording_start_utc, recording_end_utc) {
                continue;
            }
            annotations.push(Annotation {
                time_offset_sec,
                time_end_sec: None,
                text,
                tag,
            });
        } else {
            notes_lines.push(line);
        }
    }
    annotations.sort_by(|a, b| {
        a.time_offset_sec
            .partial_cmp(&b.time_offset_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let notes_body = notes_lines.join("\n");
    Ok((notes_body, annotations))
}

/// `<stem>.notes.json` next to a recording.
pub fn notes_json_path(rkyv_path: &Path) -> std::path::PathBuf {
    let stem = rkyv_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    rkyv_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!("{stem}.notes.json"))
}

/// Read `<stem>.notes.json`. `Ok(None)` when the recording has none.
pub fn read_notes_json(rkyv_path: &Path) -> std::io::Result<Option<RecordingNotesJson>> {
    match std::fs::read_to_string(notes_json_path(rkyv_path)) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Change some keys of `<stem>.notes.json` and keep all others, including ones
/// this version doesn't know. Creates the file if the recording has none. A
/// file that isn't a JSON object is left alone and reported as an error.
pub fn update_notes_json(
    rkyv_path: &Path,
    change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
) -> std::io::Result<()> {
    let invalid = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    let path = notes_json_path(rkyv_path);
    let mut root = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))?,
        // Programs that read this file expect these three keys.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({
            "recording_start_utc": "",
            "recording_end_utc": "",
            "notes": "",
        }),
        Err(e) => return Err(e),
    };
    let map = root
        .as_object_mut()
        .ok_or_else(|| invalid("not a JSON object".into()))?;
    change(map);
    let text = serde_json::to_string_pretty(&root).map_err(|e| invalid(e.to_string()))?;
    // Replace in one step, so an interrupted write can't lose the notes.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Set the label and the notes text; an empty label removes it.
pub fn save_label_and_notes(rkyv_path: &Path, label: &str, notes: &str) -> std::io::Result<()> {
    update_notes_json(rkyv_path, |map| {
        let label = label.trim();
        if label.is_empty() {
            map.remove("label");
        } else {
            map.insert("label".into(), label.into());
        }
        map.insert("notes".into(), notes.trim().into());
    })
}

/// Remove the notes of the recording a ring slot held before. Call when the slot
/// is opened for a new one, so they don't end up on the wrong run.
pub fn clear_slot_notes(rkyv_path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(notes_json_path(rkyv_path)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Write the recording's start and end time to `<stem>.notes.json` when the
/// recorder stops. A label or note added meanwhile is kept, if the notes of an
/// earlier recording in the same file were cleared at the start
/// ([`clear_slot_notes`]); otherwise all of them are replaced.
pub fn save_recording_times(
    rkyv_path: &Path,
    recording_start_utc: &str,
    recording_end_utc: &str,
) -> std::io::Result<()> {
    update_notes_json(rkyv_path, |map| {
        let earlier = map
            .get("recording_start_utc")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|start| !start.is_empty() && start != recording_start_utc);
        if earlier {
            map.clear();
            map.insert("notes".into(), "".into());
        }
        map.insert("recording_start_utc".into(), recording_start_utc.into());
        map.insert("recording_end_utc".into(), recording_end_utc.into());
    })
}

/// Called when recording stops: read acr_notes and acr_<field>, build RecordingNotesJson (with parsed annotations), write <stem>.notes.json, then delete all acr_* files.
#[allow(dead_code)] // Kept for reference; acr_export now handles notes
pub fn save_notes_to_json(
    rkyv_path: &Path,
    notes_dir: &Path,
    recording_start_utc: &str,
    recording_end_utc: &str,
) -> std::io::Result<()> {
    let stem = rkyv_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let parent = rkyv_path.parent().unwrap_or(Path::new("."));

    let notes_path = notes_dir.join(NOTES_FILENAME);
    let notes_body = read_file_trim(&notes_path)?.unwrap_or_default();

    let mut annotations: Vec<Annotation> = Vec::new();
    let mut notes_lines: Vec<&str> = Vec::new();
    for line in notes_body.lines() {
        if let Some(ann) = parse_voicenote_line(
            line,
            recording_start_utc,
            recording_start_utc,
            recording_end_utc,
        ) {
            annotations.push(ann);
        } else if let Some((time_offset_sec, tag, text)) = parse_annotation_line(line) {
            annotations.push(Annotation {
                time_offset_sec,
                time_end_sec: None,
                text,
                tag,
            });
        } else {
            notes_lines.push(line);
        }
    }
    annotations.sort_by(|a, b| a.time_offset_sec.partial_cmp(&b.time_offset_sec).unwrap_or(std::cmp::Ordering::Equal));
    let notes_body = notes_lines.join("\n");

    let mut fields: HashMap<String, String> = HashMap::new();
    for field in RECORDING_NOTES_FIELDS {
        let src = notes_dir.join(format!("acr_{}", field));
        if let Ok(Some(text)) = read_file_trim(&src) {
            fields.insert((*field).to_string(), text);
        }
        let _ = std::fs::remove_file(&src);
    }

    let payload = RecordingNotesJson {
        recording_start_utc: recording_start_utc.to_string(),
        recording_end_utc: recording_end_utc.to_string(),
        label: None,
        stage_result: None,
        notes: notes_body,
        fields,
        annotations,
    };

    let json_path = parent.join(format!("{}.notes.json", stem));
    let json_bytes = serde_json::to_string_pretty(&payload).map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
    })?;
    std::fs::write(&json_path, json_bytes)?;

    let _ = std::fs::remove_file(notes_path);
    let _ = std::fs::remove_file(notes_dir.join(ELAPSED_FILENAME));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn markers_go_to_the_run_they_were_made_in() {
        use chrono::{DateTime, Duration, Local, Utc};
        let dir = TestDir::new("marker_runs");
        let start: DateTime<Utc> = "2026-12-30T20:00:00.5Z".parse().unwrap();
        let line = |secs: i64, elapsed: i64, tag: &str| {
            let at = (start + Duration::seconds(secs)).with_timezone(&Local);
            format!("[{}] [elapsed {elapsed}s] #marker {tag}#\r\n", at.format("%Y-%m-%d %H:%M:%S"))
        };
        // Two runs of 60 s, the second right after the first.
        let text = line(0, 0, "first")
            + &line(30, 30, "good")
            + &line(65, 5, "bad")
            + "[elapsed 7s] #marker untimed#\r\n";
        std::fs::write(dir.path().join(NOTES_FILENAME), text).unwrap();
        let tags = |from: i64, to: i64| {
            let at = |s: i64| (start + Duration::seconds(s)).to_rfc3339();
            let (_, found) = load_notes_from_acr_notes(dir.path(), &at(from), &at(to)).unwrap();
            found.into_iter().map(|a| (a.tag, a.time_offset_sec)).collect::<Vec<_>>()
        };
        let own = |tag: &str, t: f64| (tag.to_string(), t);
        assert_eq!(tags(0, 60), [own("first", 0.0), own("untimed", 7.0), own("good", 30.0)]);
        assert_eq!(tags(60, 120), [own("bad", 5.0), own("untimed", 7.0)]);
    }

    #[test]
    fn scripts_get_full_paths() {
        let dir = TestDir::new("script_paths");
        let default_dir = dir.path().join("default");
        write_script_paths(&default_dir, Path::new("my notes"), &dir.path().join("stop")).unwrap();
        let text = std::fs::read_to_string(default_dir.join(SCRIPT_PATHS_FILENAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let notes = Path::new(lines[0].strip_prefix("notes_dir=").unwrap());
        assert!(notes.is_absolute() && notes.ends_with("my notes"), "{text}");
        assert_eq!(lines[1], format!("stop_file={}", dir.path().join("stop").display()));
    }

    #[test]
    fn editing_keeps_every_other_key() {
        let dir = TestDir::new("notes");
        let rec = dir.path().join("a.rkyv");
        let original = serde_json::json!({
            "recording_start_utc": "2026-11-21T05:15:53Z",
            "recording_end_utc": "2026-11-21T05:20:53Z",
            "notes": "old",
            "fields": {"result": "P1"},
            "annotations": [{"time_offset_sec": 1.5, "text": "jump", "tag": "good"}],
            "from_the_future": {"x": [1, 2]},
        });
        std::fs::write(notes_json_path(&rec), original.to_string()).unwrap();

        save_label_and_notes(&rec, " Softer rear ", "line 1\nline \"2\"").unwrap();
        let text = std::fs::read_to_string(notes_json_path(&rec)).unwrap();
        let mut expected = original;
        expected["label"] = "Softer rear".into();
        expected["notes"] = "line 1\nline \"2\"".into();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap(), expected);

        let read = read_notes_json(&rec).unwrap().unwrap();
        assert_eq!(read.label.as_deref(), Some("Softer rear"));
        assert_eq!(read.annotations.len(), 1);

        save_label_and_notes(&rec, "", "").unwrap();
        assert_eq!(read_notes_json(&rec).unwrap().unwrap().label, None);
        // No temporary file stays behind.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_missing_file_is_created_and_a_damaged_one_is_kept() {
        let dir = TestDir::new("notes_new");
        let rec = dir.path().join("b.rkyv");
        assert!(read_notes_json(&rec).unwrap().is_none());
        save_label_and_notes(&rec, "x", "y").unwrap();
        assert_eq!(read_notes_json(&rec).unwrap().unwrap().notes, "y");

        for bad in ["{ not json", "[1]"] {
            std::fs::write(notes_json_path(&rec), bad).unwrap();
            assert!(save_label_and_notes(&rec, "x", "y").is_err());
            assert_eq!(std::fs::read_to_string(notes_json_path(&rec)).unwrap(), bad);
        }
    }

    #[test]
    fn a_reused_slot_starts_without_the_old_notes_and_keeps_new_ones() {
        let dir = TestDir::new("notes_slot");
        let rec = dir.path().join("slot.rkyv");
        clear_slot_notes(&rec).unwrap();
        save_label_and_notes(&rec, "Softer rear", "run A").unwrap();
        save_recording_times(&rec, "2026-01-01T10:00:00Z", "2026-01-01T10:05:00Z").unwrap();

        clear_slot_notes(&rec).unwrap();
        assert!(read_notes_json(&rec).unwrap().is_none());
        save_label_and_notes(&rec, "Stiffer rear", "").unwrap();
        save_recording_times(&rec, "2026-01-02T10:00:00Z", "2026-01-02T10:05:00Z").unwrap();
        assert_eq!(read_notes_json(&rec).unwrap().unwrap().label.as_deref(), Some("Stiffer rear"));
    }

    #[test]
    fn recording_times_keep_new_notes_and_drop_those_of_an_earlier_run() {
        let dir = TestDir::new("notes_times");
        let rec = dir.path().join("c.rkyv");
        save_label_and_notes(&rec, "while driving", "").unwrap();
        save_recording_times(&rec, "2026-01-01T10:00:00Z", "2026-01-01T10:05:00Z").unwrap();
        let n = read_notes_json(&rec).unwrap().unwrap();
        assert_eq!(n.label.as_deref(), Some("while driving"));
        assert_eq!(n.recording_end_utc, "2026-01-01T10:05:00Z");

        save_recording_times(&rec, "2026-01-02T10:00:00Z", "2026-01-02T10:05:00Z").unwrap();
        let n = read_notes_json(&rec).unwrap().unwrap();
        assert_eq!((n.label, n.recording_start_utc.as_str()), (None, "2026-01-02T10:00:00Z"));
    }
}
