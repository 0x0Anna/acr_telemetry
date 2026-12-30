//! Machine-readable status lines (`--status-json`).
//!
//! With the flag, a tool prints one JSON object per line on **stdout** whenever
//! its state changes. Human-readable stderr output is the same with or without
//! it. The schema is documented in `docs/STATUS_JSON.md`; the launcher parses
//! the lines with [`StatusLine::parse`].
//!
//! ```json
//! {"v":1,"tool":"acr_recorder","state":"recording","ts":"2026-12-29T10:15:00.123Z","message":"...","data":{}}
//! ```

use std::io::Write;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The command-line flag that switches the output on.
pub const FLAG: &str = "--status-json";

/// Schema version written as `v`. Raised only for incompatible changes; new
/// states and new `data` keys are not incompatible.
pub const SCHEMA_VERSION: u32 = 1;

/// What a tool is doing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The process is up and has read its arguments and configuration.
    Starting,
    /// Waiting for the game's shared memory or its first frame.
    Waiting,
    /// Connected to the game's shared memory.
    Connected,
    /// Connected, but the game sends no driving data (menu, results, pause).
    Idle,
    /// Samples are being written.
    Recording,
    /// A recording file was completed. Not a state change.
    Saved,
    /// A server or live loop is up.
    Running,
    /// A stage run is armed and will be timed.
    Armed,
    /// The current track was identified.
    TrackLocked,
    /// Working on one request; the previous state resumes afterwards.
    Busy,
    /// A stop was requested.
    Stopping,
    /// Finished normally. The last line of a successful run.
    Stopped,
    /// A problem that doesn't end the process. Not a state change.
    Warning,
    /// The process ends because of an error. The last line of a failed run.
    Error,
    /// A state this build doesn't know (written by a newer tool).
    #[serde(other)]
    Unknown,
}

/// One status line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusLine {
    pub v: u32,
    pub tool: String,
    pub state: State,
    /// RFC 3339, UTC.
    pub ts: String,
    #[serde(default)]
    pub message: String,
    /// State-specific details; empty when there are none.
    #[serde(default)]
    pub data: Map<String, Value>,
}

impl StatusLine {
    /// Parse one line of a tool's stdout. `None` for anything that isn't a
    /// status line of a schema version this build understands.
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        if !line.starts_with('{') {
            return None;
        }
        serde_json::from_str::<Self>(line)
            .ok()
            .filter(|s| s.v == SCHEMA_VERSION)
    }

    /// A string from `data`.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.data.get(key).and_then(Value::as_str)
    }
}

static TOOL: OnceLock<&'static str> = OnceLock::new();

/// Switch status output on if `args` contains [`FLAG`]. Until then, and
/// without the flag, [`emit`] does nothing.
pub fn init(tool: &'static str, args: &[String]) {
    if args.iter().any(|a| a == FLAG) {
        let _ = TOOL.set(tool);
    }
}

/// Write one status line. `data` is a `serde_json::json!({...})` object, or
/// `Value::Null` for none. Write errors are ignored: a reader that went away
/// must not stop a recording.
pub fn emit(state: State, message: impl Into<String>, data: Value) {
    let Some(tool) = TOOL.get() else { return };
    let line = StatusLine {
        v: SCHEMA_VERSION,
        tool: (*tool).to_string(),
        state,
        ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        message: message.into(),
        data: match data {
            Value::Object(map) => map,
            _ => Map::new(),
        },
    };
    if let Ok(json) = serde_json::to_string(&line) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{json}").and_then(|()| out.flush());
    }
}

/// Run a tool's main function and report how it ended as `stopped` or
/// `error`. `result` is returned unchanged.
pub fn finish(result: Result<(), Box<dyn std::error::Error>>) -> Result<(), Box<dyn std::error::Error>> {
    match &result {
        Ok(()) => emit(State::Stopped, "", Value::Null),
        Err(e) => emit(State::Error, e.to_string(), Value::Null),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_round_trips() {
        let line = StatusLine {
            v: SCHEMA_VERSION,
            tool: "acr_recorder".into(),
            state: State::TrackLocked,
            ts: "2026-12-29T10:15:00.123Z".into(),
            message: "with \"quotes\"\nand a newline".into(),
            data: json!({"track": "Alsace"}).as_object().unwrap().clone(),
        };
        let text = serde_json::to_string(&line).unwrap();
        assert!(!text.contains('\n'));
        assert!(text.contains("\"state\":\"track_locked\""));
        let back = StatusLine::parse(&text).unwrap();
        assert_eq!(back, line);
        assert_eq!(back.text("track"), Some("Alsace"));
        assert_eq!(back.text("car"), None);
    }

    #[test]
    fn newer_states_and_fields_are_tolerated() {
        let s = StatusLine::parse(r#"{"v":1,"tool":"t","state":"dancing","ts":"x","extra":5}"#).unwrap();
        assert_eq!(s.state, State::Unknown);
        assert!(s.message.is_empty() && s.data.is_empty());
    }

    #[test]
    fn other_output_is_not_a_status_line() {
        for line in [
            "",
            "Recording to: x.rkyv",
            "{",
            "{}",
            r#"{"v":2,"tool":"t","state":"running","ts":"x"}"#,
            r#"[1,2]"#,
        ] {
            assert_eq!(StatusLine::parse(line), None, "{line}");
        }
    }
}
