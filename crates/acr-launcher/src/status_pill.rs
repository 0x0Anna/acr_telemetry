//! Turns a long-running tool's output into status pill updates.
//!
//! Current tools are started with `--status-json` and report their state as
//! JSON lines on stdout (`acr_recorder::status`). Older ones ignore the flag, so
//! until the first such line arrives, each panel's text matching on the
//! human-readable output (`legacy`) decides instead.

use acr_recorder::status::{State, StatusLine};

/// What to change in a panel after one line of output.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Update {
    /// New pill text.
    pub(crate) pill: Option<String>,
    /// A problem to show below the pill.
    pub(crate) problem: Option<String>,
    /// A recording was completed; there may be more to come.
    pub(crate) saved: bool,
    /// Line to append to the log.
    pub(crate) log: Option<String>,
}

impl Update {
    pub(crate) fn pill(text: &str) -> Option<Self> {
        Some(Self { pill: Some(text.into()), ..Self::default() })
    }

    pub(crate) fn problem(text: &str) -> Option<Self> {
        Some(Self { problem: Some(text.into()), ..Self::default() })
    }
}

pub(crate) struct StatusTracker {
    legacy: fn(&str) -> Option<Update>,
    structured: bool,
}

impl StatusTracker {
    pub(crate) fn new(legacy: fn(&str) -> Option<Update>) -> Self {
        Self { legacy, structured: false }
    }

    pub(crate) fn observe(&mut self, is_stderr: bool, line: &str) -> Update {
        if !is_stderr && let Some(status) = StatusLine::parse(line) {
            self.structured = true;
            return from_status(&status);
        }
        let mut update = if self.structured {
            Update::default()
        } else {
            (self.legacy)(line).unwrap_or_default()
        };
        update.log = Some(line.to_string());
        update
    }
}

fn from_status(status: &StatusLine) -> Update {
    let details = |keys: &[&str]| -> String {
        keys.iter()
            .filter_map(|k| status.text(k))
            .filter(|v| !v.is_empty())
            .map(|v| format!(" · {v}"))
            .collect()
    };
    let pill = match status.state {
        State::Starting => "Starting…".to_string(),
        State::Waiting => "Waiting for ACC/AC Rally…".into(),
        State::Connected => "Connected".into(),
        // With automatic stage recording, idle is waiting for the next stage.
        State::Idle if status.message == "Waiting for a stage" => status.message.clone(),
        State::Idle => "Connected, no driving data".into(),
        State::Recording => format!("Recording{}", details(&["track", "car"])),
        State::Running => "Running".into(),
        State::Armed => format!("Session armed{}", details(&["track"])),
        State::TrackLocked => format!("Track locked{}", details(&["track"])),
        State::Busy => status.message.clone(),
        State::Stopping => "Stopping…".into(),
        State::Stopped => "Stopped".into(),
        State::Error => "Failed".into(),
        State::Saved | State::Warning | State::Unknown => String::new(),
    };
    let is_problem = matches!(status.state, State::Warning | State::Error);
    Update {
        pill: (!pill.is_empty()).then_some(pill),
        problem: is_problem.then(|| status.message.clone()),
        saved: status.state == State::Saved,
        log: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy(line: &str) -> Option<Update> {
        line.contains("Recording to:").then(|| Update::pill("Recording")).flatten()
    }

    fn json(state: &str, rest: &str) -> String {
        format!(r#"{{"v":1,"tool":"t","state":"{state}","ts":"x"{rest}}}"#)
    }

    #[test]
    fn older_tools_use_the_text_matching() {
        let mut t = StatusTracker::new(legacy);
        let u = t.observe(true, "Recording to: a.rkyv");
        assert_eq!(u.pill.as_deref(), Some("Recording"));
        assert_eq!(u.log.as_deref(), Some("Recording to: a.rkyv"));
        assert_eq!(t.observe(true, "something else").pill, None);
    }

    #[test]
    fn structured_lines_take_over_and_stay_out_of_the_log() {
        let mut t = StatusTracker::new(legacy);
        let u = t.observe(false, &json("recording", r#","data":{"track":"Alsace","car":""}"#));
        assert_eq!(u.pill.as_deref(), Some("Recording · Alsace"));
        assert_eq!(u.log, None);
        // Text matching is off now, but the line is still logged.
        let u = t.observe(true, "Recording to: a.rkyv");
        assert_eq!((u.pill, u.log.is_some()), (None, true));
    }

    #[test]
    fn problems_are_shown_and_unknown_states_change_nothing() {
        let mut t = StatusTracker::new(legacy);
        let u = t.observe(false, &json("warning", r#","message":"port in use""#));
        assert_eq!((u.pill, u.problem.as_deref()), (None, Some("port in use")));
        let u = t.observe(false, &json("error", r#","message":"no game""#));
        assert_eq!((u.pill.as_deref(), u.problem.as_deref()), (Some("Failed"), Some("no game")));
        assert_eq!(t.observe(false, &json("dancing", "")), Update::default());
    }

    #[test]
    fn a_saved_run_leaves_the_pill_alone() {
        let u = StatusTracker::new(legacy).observe(false, &json("saved", r#","data":{"file":"a.rkyv"}"#));
        assert_eq!(u, Update { saved: true, ..Update::default() });
    }

    #[test]
    fn json_on_stderr_is_only_text() {
        let mut t = StatusTracker::new(legacy);
        assert!(t.observe(true, &json("recording", "")).log.is_some());
    }
}
