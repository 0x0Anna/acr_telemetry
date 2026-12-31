//! Shared library for acr_recorder and acr_export.

pub mod acc_wait;
pub mod app_config;
pub mod config;
pub mod color_config;
pub mod export;
pub mod format_meta;
pub mod notes;
pub mod record;
pub mod recorder;
pub mod motec_live;
pub mod recording_position;
pub mod stage_ends;
pub mod stage_run;
pub mod status;
pub mod track_match_app;
pub mod utc_time;

// Workspace crates (timing / telemetry / pacenotes split for separate release).
pub use acr_telemetry::gis;
pub use acr_timing::{
    self, rtss_osd, split_beep, stage_overall_markers, subtiming, timing_db, track_spline_ref,
};
pub use acr_pacenote::{
    self, pacenote_ambiguous_overlay, pacenote_course, pacenote_voice, win_picker_input,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_dir;
