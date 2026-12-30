//! Session details for the MoTeC CSV and `.ld` headers.

use crate::record::StaticsRecord;

/// Header values taken from a recording's sidecars. `None` means unknown;
/// each writer then uses its own fixed text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportMeta {
    pub venue: Option<String>,
    pub vehicle: Option<String>,
    pub driver: Option<String>,
    /// Recording start (RFC 3339) for Log Date / Log Time.
    pub recording_start_utc: Option<String>,
}

impl ExportMeta {
    pub fn new(statics: Option<&StaticsRecord>, recording_start_utc: Option<&str>) -> Self {
        Self {
            venue: statics.and_then(|s| clean(&s.track)),
            vehicle: statics.and_then(|s| clean(&s.car_model)),
            driver: statics.and_then(driver_name),
            recording_start_utc: recording_start_utc.map(str::to_string),
        }
    }
}

/// First and last name, or the nickname when both are empty.
fn driver_name(s: &StaticsRecord) -> Option<String> {
    clean(&format!("{} {}", s.player_name, s.player_surname)).or_else(|| clean(&s.player_nick))
}

/// One line of text without control characters or repeated spaces; `None` when
/// nothing is left. The game leaves statics empty until a stage is loaded.
fn clean(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::test_support::statics_record;

    #[test]
    fn fills_the_header_from_statics() {
        let meta = ExportMeta::new(
            Some(&statics_record("Alsace", "Skoda Fabia", "Alex", "Berg", "al")),
            Some("2026-11-21T05:15:53Z"),
        );
        assert_eq!(meta.venue.as_deref(), Some("Alsace"));
        assert_eq!(meta.vehicle.as_deref(), Some("Skoda Fabia"));
        assert_eq!(meta.driver.as_deref(), Some("Alex Berg"));
        assert_eq!(meta.recording_start_utc.as_deref(), Some("2026-11-21T05:15:53Z"));
    }

    #[test]
    fn empty_values_are_unknown_and_the_nickname_is_a_fallback() {
        let meta = ExportMeta::new(Some(&statics_record(" ", "\0\0", "", " ", "al")), None);
        assert_eq!(meta.venue, None);
        assert_eq!(meta.vehicle, None);
        assert_eq!(meta.driver.as_deref(), Some("al"));
        assert_eq!(ExportMeta::new(None, None), ExportMeta::default());
    }

    #[test]
    fn line_breaks_cannot_split_a_header_row() {
        let meta = ExportMeta::new(Some(&statics_record("Col\r\nde  Turini", "", "", "", "")), None);
        assert_eq!(meta.venue.as_deref(), Some("Col de Turini"));
    }
}
