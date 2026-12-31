//! Configuration loading for acr_recorder, acr_export, and acr_telemetry_bridge.

use std::path::{Path, PathBuf};

use crate::color_config::ColorConfig;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, Default)]
pub struct Config {
    #[serde(default)]
    pub recorder: RecorderConfig,
    #[serde(default)]
    pub export: ExportConfig,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct BridgeConfig {
    /// Update rate in Hz (1–60).
    #[serde(default = "default_bridge_rate")]
    pub rate_hz: u64,
    /// UDP target: "HOST:PORT" (e.g. "192.168.1.255:9000" for broadcast). Empty = disabled.
    #[serde(default)]
    pub udp_target: Option<String>,
    /// HTTP server address (e.g. "0.0.0.0:8080"). Empty string = disabled.
    #[serde(default = "default_http_addr")]
    pub http_addr: String,
    /// Temperature unit: "c" (Celsius), "f" (Fahrenheit), "k" (Kelvin). ACC uses Kelvin internally.
    #[serde(default = "default_temperature_unit")]
    pub temperature_unit: String,
    /// Dashboard slots: list of field IDs or { field, label? }. Order = display order.
    /// Fields: water_temp, road_temp, air_temp, fuel, tyre_fl, tyre_fr, tyre_rl, tyre_rr,
    /// brake_fl, brake_fr, brake_rl, brake_rr, speed_kmh, gear, rpm
    #[serde(default = "default_dashboard_slots")]
    pub dashboard_slots: Vec<DashboardSlot>,
    /// Dashboard coloring: palette and per-field thresholds. Omit to use defaults or load from telemetry_color.toml (fallback).
    #[serde(default)]
    pub telemetry_colors: Option<ColorConfig>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum DashboardSlot {
    Field(String),
    WithLabel { field: String, label: Option<String> },
}

impl DashboardSlot {
    pub fn field_id(&self) -> &str {
        match self {
            Self::Field(s) => s,
            Self::WithLabel { field, .. } => field,
        }
    }
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Field(_) => None,
            Self::WithLabel { label, .. } => label.as_deref(),
        }
    }
}

fn default_dashboard_slots() -> Vec<DashboardSlot> {
    vec![
        DashboardSlot::Field("water_temp".into()),
        DashboardSlot::Field("road_temp".into()),
        DashboardSlot::Field("air_temp".into()),
        DashboardSlot::Field("fuel".into()),
        DashboardSlot::Field("tyre_fl".into()),
        DashboardSlot::Field("tyre_fr".into()),
        DashboardSlot::Field("tyre_rl".into()),
        DashboardSlot::Field("tyre_rr".into()),
        DashboardSlot::Field("brake_fl".into()),
        DashboardSlot::Field("brake_fr".into()),
        DashboardSlot::Field("brake_rl".into()),
        DashboardSlot::Field("brake_rr".into()),
        DashboardSlot::Field("speed_kmh".into()),
        DashboardSlot::Field("gear".into()),
        DashboardSlot::Field("rpm".into()),
    ]
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            rate_hz: default_bridge_rate(),
            udp_target: None,
            http_addr: default_http_addr(),
            temperature_unit: default_temperature_unit(),
            dashboard_slots: default_dashboard_slots(),
            telemetry_colors: None,
        }
    }
}


fn default_bridge_rate() -> u64 {
    5
}

fn default_http_addr() -> String {
    "0.0.0.0:8080".into()
}

fn default_temperature_unit() -> String {
    "c".into()
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct RecorderConfig {
    /// Directory for raw .rkyv recordings (relative to executable directory or absolute).
    #[serde(default = "default_raw_output_dir")]
    pub raw_output_dir: String,
    /// Path to stop file. Creating this file signals acr_recorder to exit.
    /// Relative to executable directory or absolute. Empty = %APPDATA%/acr_telemetry/acr_stop (Windows) or ~/.config/acr_telemetry/acr_stop (Linux).
    #[serde(default)]
    pub stop_file_path: Option<String>,
    /// Directory for acr_notes and acr_elapsed_secs (batch scripts). Empty = %APPDATA%/acr_telemetry.
    #[serde(default)]
    pub notes_dir: Option<String>,
    /// Record GraphicsMap data (~60 Hz) alongside physics. Used for Grafana (e.g. distance_traveled).
    #[serde(default = "default_record_graphics")]
    pub record_graphics: bool,
    /// Keep running and write one file per stage run. Takes the place of ring mode.
    #[serde(default)]
    pub auto_stage_recording: bool,
    /// Automatic stage recording: acr_launcher starts the recorder when it opens.
    #[serde(default = "default_start_with_launcher")]
    pub start_with_launcher: bool,
    /// Automatic stage recording: keep runs that ended before the end of the stage.
    #[serde(default = "default_save_incomplete")]
    pub save_incomplete: bool,
    /// Automatic stage recording: discard runs with less driving time than this.
    #[serde(default = "default_min_stage_secs")]
    pub min_stage_secs: u32,
    /// Automatic stage recording: delete its recordings after this many days,
    /// unless they have a label or notes. 0 = keep them all.
    #[serde(default)]
    pub retention_days: u32,
    /// Enable ring mode: recorder runs continuously and rotates between slot files.
    #[serde(default)]
    pub ring_mode: bool,
    /// Number of ring slot files to keep (minimum 2 when ring mode is enabled).
    #[serde(default = "default_ring_slots")]
    pub ring_slots: usize,
    /// Prefix for ring slot files and state file.
    #[serde(default = "default_ring_prefix")]
    pub ring_prefix: String,
    /// Rotate to next ring slot when distance_traveled resets near lap start.
    #[serde(default = "default_rotate_on_distance_reset")]
    pub rotate_on_distance_reset: bool,
    /// Previous distance must be >= this value to consider a reset valid.
    #[serde(default = "default_distance_reset_min_prev_m")]
    pub distance_reset_min_prev_m: f32,
    /// Current distance must be <= this value to consider a reset valid.
    #[serde(default = "default_distance_reset_max_curr_m")]
    pub distance_reset_max_curr_m: f32,
    /// Minimum seconds between two rotations to avoid duplicate triggers.
    #[serde(default = "default_distance_reset_cooldown_secs")]
    pub distance_reset_cooldown_secs: u64,
}

fn default_record_graphics() -> bool {
    true
}

fn default_start_with_launcher() -> bool {
    true
}

fn default_save_incomplete() -> bool {
    true
}

fn default_min_stage_secs() -> u32 {
    10
}

fn default_ring_slots() -> usize {
    8
}

fn default_ring_prefix() -> String {
    "acc_ring".into()
}

fn default_rotate_on_distance_reset() -> bool {
    true
}

fn default_distance_reset_min_prev_m() -> f32 {
    200.0
}

fn default_distance_reset_max_curr_m() -> f32 {
    30.0
}

fn default_distance_reset_cooldown_secs() -> u64 {
    8
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            raw_output_dir: default_raw_output_dir(),
            stop_file_path: None,
            notes_dir: None,
            record_graphics: true,
            auto_stage_recording: false,
            start_with_launcher: default_start_with_launcher(),
            save_incomplete: default_save_incomplete(),
            min_stage_secs: default_min_stage_secs(),
            retention_days: 0,
            ring_mode: false,
            ring_slots: default_ring_slots(),
            ring_prefix: default_ring_prefix(),
            rotate_on_distance_reset: default_rotate_on_distance_reset(),
            distance_reset_min_prev_m: default_distance_reset_min_prev_m(),
            distance_reset_max_curr_m: default_distance_reset_max_curr_m(),
            distance_reset_cooldown_secs: default_distance_reset_cooldown_secs(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ExportConfig {
    /// Default export method: "csv" or "sqlite"
    #[serde(default = "default_export_method")]
    pub default_method: String,
    /// Default path for SQLite database (relative to executable directory or absolute).
    #[serde(default = "default_sqlite_path")]
    pub sqlite_db_path: String,
    /// Directory for CSV/LD/SHP export outputs (relative to executable directory or
    /// absolute). Empty = same directory as the source .rkyv file (previous behavior).
    #[serde(default)]
    pub output_dir: String,
    #[serde(default)]
    pub motec: MotecExportConfig,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            default_method: default_export_method(),
            sqlite_db_path: default_sqlite_path(),
            output_dir: String::new(),
            motec: MotecExportConfig::default(),
        }
    }
}

/// MoTeC `.ld` export (acr_export, acr_motec, acr_recorder --motec).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct MotecExportConfig {
    /// Profile name: TOML file `motec_profiles/<profile>.toml` (e.g. `rally`, `rbr`).
    #[serde(default = "default_motec_profile")]
    pub profile: String,
    /// Optional directory for profile TOMLs (relative to exe dir). Empty = `motec_profiles/` next to exe.
    #[serde(default)]
    pub profiles_dir: String,
}

impl Default for MotecExportConfig {
    fn default() -> Self {
        Self {
            profile: default_motec_profile(),
            profiles_dir: String::new(),
        }
    }
}

fn default_motec_profile() -> String {
    "rbr".into()
}

fn default_raw_output_dir() -> String {
    "telemetry_raw".into()
}

fn default_export_method() -> String {
    "csv".into()
}

fn default_sqlite_path() -> String {
    "telemetry.db".into()
}

/// Load MoTeC live config (`acr_motec`, `acr_recorder --motec`).
/// Tries `acr_motec.toml` first, then falls back to [`load_config`].
pub fn load_motec_config() -> Config {
    for path in motec_config_paths() {
        if path.exists() {
            if let Ok(s) = std::fs::read_to_string(&path) {
                match toml::from_str(&s) {
                    Ok(cfg) => return cfg,
                    Err(e) => eprintln!("Config parse error in {}: {}", path.display(), e),
                }
            }
        }
    }
    load_config()
}

fn motec_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(exe_dir) = base_dir() {
        paths.push(exe_dir.join("acr_motec.toml"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join("acr_motec.toml"));
    }
    if let Some(config_dir) = dirs::config_dir() {
        paths.push(config_dir.join("acr_recorder").join("acr_motec.toml"));
    }
    paths
}

/// Load config from standard locations:
/// 1. acr_recorder.toml next to the executable
/// 2. ./acr_recorder.toml (current working directory)
/// 3. ~/.config/acr_recorder/config.toml
pub fn load_config() -> Config {
    let paths = config_paths();
    for path in paths {
        if path.exists() {
            if let Ok(s) = std::fs::read_to_string(&path) {
                match toml::from_str(&s) {
                    Ok(cfg) => return cfg,
                    Err(e) => eprintln!("Config parse error in {}: {}", path.display(), e),
                }
            }
        }
    }
    Config::default()
}

fn config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(exe_dir) = base_dir() {
        paths.push(exe_dir.join("acr_recorder.toml"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join("acr_recorder.toml"));
    }
    if let Some(config_dir) = dirs::config_dir() {
        paths.push(config_dir.join("acr_recorder").join("config.toml"));
    }
    paths
}

fn bridge_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("acr_telemetry_bridge.toml"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join("acr_telemetry_bridge.toml"));
    }
    if let Some(config_dir) = dirs::config_dir() {
        paths.push(config_dir.join("acr_recorder").join("acr_telemetry_bridge.toml"));
    }
    paths
}

/// Load bridge config from acr_telemetry_bridge.toml.
/// Paths: ./acr_telemetry_bridge.toml, ~/.config/acr_recorder/acr_telemetry_bridge.toml
pub fn load_bridge_config() -> BridgeConfig {
    for path in bridge_config_paths() {
        if path.exists() {
            if let Ok(s) = std::fs::read_to_string(&path) {
                match toml::from_str(&s) {
                    Ok(cfg) => return cfg,
                    Err(e) => eprintln!("Config parse error in {}: {}", path.display(), e),
                }
            }
        }
    }
    BridgeConfig::default()
}

/// Path to the stop file. Creating this file signals acr_recorder to exit.
/// Uses config if set, else platform default (config_dir/acr_telemetry/acr_stop).
pub fn resolve_stop_file_path(cfg: &RecorderConfig) -> PathBuf {
    match &cfg.stop_file_path {
        Some(s) if !s.is_empty() => resolve_path(s),
        _ => dirs::config_dir()
            .map(|d| d.join("acr_telemetry").join("acr_stop"))
            .unwrap_or_else(|| PathBuf::from(".acr_stop")),
    }
}

/// Directory for acr_notes and acr_elapsed_secs (used by batch scripts). Uses config if set, else %APPDATA%/acr_telemetry.
pub fn resolve_notes_dir(cfg: &RecorderConfig) -> PathBuf {
    match &cfg.notes_dir {
        Some(s) if !s.is_empty() => resolve_path(s),
        _ => default_notes_dir(),
    }
}

/// `%APPDATA%/acr_telemetry`: where the batch scripts look first.
pub fn default_notes_dir() -> PathBuf {
    dirs::config_dir().map_or_else(|| PathBuf::from("."), |d| d.join("acr_telemetry"))
}

/// Base directory for resolving relative config paths: executable directory, or CWD if unavailable.
pub fn base_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// Resolve a path (relative or absolute). Relative paths are resolved against the executable's directory (fallback: CWD).
pub fn resolve_path(s: &str) -> PathBuf {
    let p = Path::new(s);
    if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(base) = base_dir().or_else(|| std::env::current_dir().ok()) {
        base.join(p)
    } else {
        p.to_path_buf()
    }
}
