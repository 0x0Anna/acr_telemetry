//! Shared "wait for ACC/AC Rally shared memory" helper, used by both the
//! rkyv recording path (`main.rs`) and the MoTeC-live path (`motec_live.rs`)
//! so neither crashes when the game hasn't created its shared-memory
//! segments yet.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use acc_shared_memory_rs::{ACCError, ACCSharedMemory};
use serde_json::Value;

use crate::status::{self, State};

fn stop_requested(stop_path: &Path) -> bool {
    if stop_path.exists() {
        let _ = std::fs::remove_file(stop_path);
        true
    } else {
        false
    }
}

/// Block until ACC shared memory is available, `running` is cleared
/// (Ctrl+C), or the stop file appears. Returns `Ok(None)` if stopped
/// before connecting.
pub fn open_or_wait(
    running: &AtomicBool,
    stop_path: &Path,
) -> Result<Option<ACCSharedMemory>, Box<dyn std::error::Error>> {
    let poll = Duration::from_millis(500);
    let mut waiting = false;
    let mut last_msg = std::time::Instant::now() - Duration::from_secs(10);

    loop {
        if !running.load(Ordering::Relaxed) || stop_requested(stop_path) {
            eprintln!("Stopped before ACC shared memory became available.");
            return Ok(None);
        }

        match ACCSharedMemory::new() {
            Ok(acc) => {
                eprintln!("Connected to ACC shared memory.");
                status::emit(State::Connected, "Connected to the game", Value::Null);
                return Ok(Some(acc));
            }
            Err(ACCError::SharedMemoryNotAvailable) => {
                if !waiting {
                    waiting = true;
                    status::emit(State::Waiting, "Waiting for the game", Value::Null);
                }
                if last_msg.elapsed() >= Duration::from_secs(5) {
                    eprintln!("Waiting for ACC shared memory (start ACC / enter a session)…");
                    last_msg = std::time::Instant::now();
                }
                std::thread::sleep(poll);
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Turns "was there a live frame just now?" into `recording` / `idle` changes.
/// Going idle takes a second without live frames, so a short gap in the
/// game's updates is not reported.
#[derive(Default)]
pub struct Activity {
    recording: bool,
    reported: bool,
    last_live: Option<std::time::Instant>,
}

impl Activity {
    pub fn is_recording(&self) -> bool {
        self.recording
    }

    /// `Some(true)` when recording (re)starts, `Some(false)` when it pauses.
    pub fn observe(&mut self, live: bool, now: std::time::Instant) -> Option<bool> {
        if live {
            self.last_live = Some(now);
        }
        let since = *self.last_live.get_or_insert(now);
        let recording = live || (self.recording && now - since < Duration::from_secs(1));
        let changed = recording != self.recording
            || (!self.reported && !recording && now - since >= Duration::from_secs(1));
        if !changed {
            return None;
        }
        self.recording = recording;
        self.reported = true;
        Some(recording)
    }
}

/// Whether a frame holds live driving data. ACC reports this in the graphics status (Live or Replay). Assetto Corsa
/// Rally never fills that status (it stays Off for the whole session), so there the physics decides: the page goes
/// flat at zero once the stage is left (menu, results), and a live car always has fuel or revs.
pub fn frame_is_live(data: &acc_shared_memory_rs::ACCMap) -> bool {
    is_live_values(data.graphics.status, data.physics.fuel, data.physics.rpm)
}

/// The decision behind [`frame_is_live`], on the raw fields so it can be unit-tested.
fn is_live_values(status: acc_shared_memory_rs::enums::AccStatus, fuel: f32, rpm: i32) -> bool {
    status.is_active() || fuel > 0.0 || rpm > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use acc_shared_memory_rs::enums::AccStatus;

    #[test]
    fn activity_reports_changes_once_and_ignores_short_gaps() {
        let t0 = std::time::Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut a = Activity::default();
        assert_eq!(a.observe(false, at(0)), None);
        assert_eq!(a.observe(false, at(1000)), Some(false));
        assert_eq!(a.observe(false, at(5000)), None);
        assert_eq!(a.observe(true, at(5100)), Some(true));
        assert_eq!(a.observe(true, at(5103)), None);
        assert_eq!(a.observe(false, at(5500)), None);
        assert_eq!(a.observe(true, at(5600)), None);
        assert_eq!(a.observe(false, at(6599)), None);
        assert_eq!(a.observe(false, at(6600)), Some(false));
    }

    #[test]
    fn live_status_counts_as_live_regardless_of_physics() {
        assert!(is_live_values(AccStatus::Live, 0.0, 0));
        assert!(is_live_values(AccStatus::Replay, 0.0, 0));
    }

    #[test]
    fn off_status_with_fuel_or_revs_is_live() {
        // Assetto Corsa Rally: status stays Off, physics is the only signal.
        assert!(is_live_values(AccStatus::Off, 42.0, 0));
        assert!(is_live_values(AccStatus::Off, 0.0, 3000));
    }

    #[test]
    fn flat_physics_with_off_status_is_not_live() {
        // Menu / results screens: physics goes flat at zero.
        assert!(!is_live_values(AccStatus::Off, 0.0, 0));
    }

    #[test]
    fn pause_status_with_flat_physics_is_not_live() {
        assert!(!is_live_values(AccStatus::Pause, 0.0, 0));
    }
}
