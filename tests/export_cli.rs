//! Runs the real `acr_export` on synthetic recordings.

use std::path::Path;
use std::process::{Command, Stdio};

use acr_recorder::record::test_support::{statics_record, write_recording};
use acr_recorder::test_dir::TestDir;

/// Run in `dir`, so a developer's own config or database isn't picked up from
/// the working directory. Returns stderr.
fn export(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_acr_export"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{stderr}");
    stderr
}

/// Split one CSV line the RFC 4180 way.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                out.last_mut().unwrap().push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

#[test]
fn csv_has_session_details_and_distance() {
    let dir = TestDir::new("cli_csv");
    let rec = dir.path().join("run.rkyv");
    write_recording(&rec, Some(&statics_record("Alsace", "Fabia \"RS\", Rally2", "Alex", "Berg", "")), 20.0).unwrap();
    let out = dir.path().to_str().unwrap();
    export(dir.path(), &[rec.to_str().unwrap(), "--csv", "--output-dir", out, "--no-prompt"]);

    let csv = std::fs::read_to_string(dir.path().join("run.csv")).unwrap();
    let rows: Vec<Vec<String>> = csv.lines().map(fields).collect();
    assert_eq!(rows[1][..2], ["Venue", "Alsace"]);
    assert_eq!(rows[2][..2], ["Vehicle", "Fabia \"RS\", Rally2"]);
    assert_eq!(rows[3][..2], ["Driver", "Alex Berg"]);
    let names = &rows[14];
    assert_eq!(names.last().unwrap(), "distance_traveled");
    assert_eq!(rows[15].last().unwrap(), "m");
    let data = &rows[16..];
    assert_eq!(data.len(), 6660);
    assert!(data.iter().all(|r| r.len() == names.len()));
    for r in data.iter().skip(10) {
        let (t, d): (f64, f64) = (r[0].parse().unwrap(), r.last().unwrap().parse().unwrap());
        assert!((d - 25.0 * t).abs() < 0.5, "{d} m at {t} s");
    }
    // The graphics export has quoted text of its own.
    let graphics = std::fs::read_to_string(dir.path().join("run.graphics.csv")).unwrap();
    assert!(graphics.contains(r#"damp, ""greasy"""#));
    assert!(dir.path().join("run.ld").exists());
}

#[test]
fn csv_without_graphics_has_no_distance_column() {
    let dir = TestDir::new("cli_nogfx");
    let rec = dir.path().join("run.rkyv");
    write_recording(&rec, None, 2.0).unwrap();
    std::fs::remove_file(dir.path().join("run.graphics.rkyv")).unwrap();
    let out = dir.path().to_str().unwrap();
    export(dir.path(), &[rec.to_str().unwrap(), "--csv", "--output-dir", out]);
    let csv = std::fs::read_to_string(dir.path().join("run.csv")).unwrap();
    assert!(!csv.contains("distance_traveled"));
    assert!(csv.contains(r#""Venue","AC Rally""#));
}

#[test]
fn sqlite_without_prompts_keeps_the_notes_file() {
    let dir = TestDir::new("cli_sqlite");
    let rec = dir.path().join("run.rkyv");
    write_recording(&rec, None, 2.0).unwrap();
    let notes = dir.path().join("run.notes.json");
    let before = serde_json::json!({
        "recording_start_utc": "2026-11-21T05:15:53Z",
        "recording_end_utc": "2026-11-21T05:20:53Z",
        "label": "Softer rear",
        "notes": "understeer",
        "fields": {"laptime": "3:01"},
        "annotations": [{"time_offset_sec": 1.0, "text": "jump", "tag": "voice"}],
        "extra": 7,
    });
    std::fs::write(&notes, before.to_string()).unwrap();
    let db = dir.path().join("t.db");
    let stderr = export(dir.path(), &[rec.to_str().unwrap(), "--sqlite", db.to_str().unwrap(), "--no-prompt"]);
    assert!(!stderr.contains("Recording label ["), "{stderr}");

    let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&notes).unwrap()).unwrap();
    for key in ["recording_start_utc", "label", "notes", "fields", "extra"] {
        assert_eq!(after[key], before[key], "{key}");
    }
    let voice = |v: &serde_json::Value| {
        v["annotations"].as_array().unwrap().iter().filter(|a| a["tag"] == "voice").count()
    };
    assert_eq!(voice(&after), 1);

    let conn = rusqlite::Connection::open(&db).unwrap();
    let label: String = conn.query_row("SELECT label FROM recordings", [], |r| r.get(0)).unwrap();
    assert_eq!(label, "Softer rear");
    let exported = acr_recorder::export::sqlite_export::exported_source_files(&db).unwrap();
    assert!(exported.contains("run.rkyv"));
}

#[test]
fn a_damaged_recording_fails_with_a_message() {
    let dir = TestDir::new("cli_bad");
    let rec = dir.path().join("bad.rkyv");
    std::fs::write(&rec, b"ACCRnonsense that is not a recording").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_acr_export"))
        .current_dir(dir.path())
        .args([rec.to_str().unwrap(), "--csv"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && !stderr.contains("panicked"), "{stderr}");
}
