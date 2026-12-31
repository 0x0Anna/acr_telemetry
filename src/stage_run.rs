//! Automatic stage recording: where one stage run ends and the next begins,
//! which runs are kept, and for how long.
//!
//! Assetto Corsa Rally sends no "stage started" or "stage finished" signal. What
//! can be seen is that the physics go flat outside a stage (menu, results,
//! pause; see [`crate::acc_wait::frame_is_live`]), that the distance goes back
//! to the start after a restart, and where other runs of the stage ended; see
//! [`crate::stage_ends`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::notes;
use crate::recorder::recording_files;
use crate::stage_ends::{is_restart, Driven, StageEnds};

/// Automatic recordings are named `<prefix><unix time>.rkyv`. Retention only
/// ever deletes files with this prefix.
pub const FILE_PREFIX: &str = "acr_stage_";
/// Key in `.notes.json` that says how the run ended.
pub const RESULT_KEY: &str = "stage_result";

/// A finished run is closed after this long without driving data.
const END_GRACE: Duration = Duration::from_secs(15);
/// A step in the distance beyond this between two frames is not driving.
pub(crate) const JUMP_M: f32 = 20.0;
/// Slower than this is standing.
const DRIVING_KMH: f32 = 1.0;
/// Longest time one sample can stand for, so that a gap is not driving time.
const MAX_SAMPLE_GAP: Duration = Duration::from_millis(100);

/// What a live frame says about the stage.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub track: String,
    pub car: String,
    /// Position on the whole route; a stage can start anywhere on it.
    pub distance_m: f32,
    pub route_m: f32,
    pub speed_kmh: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageResult {
    Finished,
    /// Restarted, left or stopped before the end of the stage.
    Incomplete,
    /// The game reported no distance, or it is not known where the stage ends.
    Unknown,
}

impl StageResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Incomplete => "incomplete",
            Self::Unknown => "unknown",
        }
    }
}

/// A run that has ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub result: StageResult,
    /// Time spent moving.
    pub moving: Duration,
    pub driven: Driven,
}

impl Ended {
    pub fn distance_m(&self) -> f32 {
        self.driven.end_m - self.driven.start_m
    }
}

/// What to do with a frame: first close the run that ended, if any, then open a
/// new one if `start`, then store the frame if it was live.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub ended: Option<Ended>,
    pub start: bool,
}

struct Run {
    car: String,
    driven: Driven,
    last_m: f32,
    moving: Duration,
    last_live: Instant,
}

impl Run {
    fn new(frame: &Frame, now: Instant) -> Self {
        Self {
            car: frame.car.clone(),
            driven: Driven {
                track: frame.track.clone(),
                start_m: frame.distance_m,
                end_m: frame.distance_m,
                route_m: frame.route_m,
            },
            last_m: frame.distance_m,
            moving: Duration::ZERO,
            last_live: now,
        }
    }

    fn is_continued_by(&self, frame: &Frame, now: Instant, min_driven: Duration) -> bool {
        let changed = |old: &str, new: &str| !old.is_empty() && !new.is_empty() && old != new;
        // Right after loading, the names can still be those of the stage before.
        if self.moving >= min_driven
            && (changed(&self.driven.track, &frame.track) || changed(&self.car, &frame.car))
        {
            return false;
        }
        if is_restart(self.driven.start_m, self.last_m, frame.distance_m) {
            return false;
        }
        now - self.last_live < END_GRACE || (frame.distance_m - self.last_m).abs() <= JUMP_M
    }

    fn add(&mut self, frame: &Frame, now: Instant) {
        if frame.speed_kmh.abs() > DRIVING_KMH {
            self.moving += (now - self.last_live).min(MAX_SAMPLE_GAP);
        }
        self.last_live = now;
        self.last_m = frame.distance_m;
        let driven = &mut self.driven;
        if self.moving.is_zero() {
            // Right after loading, the distance can still be an old one.
            driven.start_m = frame.distance_m;
            driven.end_m = frame.distance_m;
        }
        driven.end_m = driven.end_m.max(frame.distance_m);
        if frame.route_m > 0.0 {
            driven.route_m = frame.route_m;
        }
        for (own, new) in [(&mut driven.track, &frame.track), (&mut self.car, &frame.car)] {
            if !new.is_empty() && own != new {
                own.clone_from(new);
            }
        }
    }
}

/// Splits the game's frames into stage runs.
pub struct StageTracker {
    /// Add each run that is kept, to learn where the stages end.
    pub ends: StageEnds,
    min_driven: Duration,
    run: Option<Run>,
}

impl StageTracker {
    pub fn new(min_driven: Duration, ends: StageEnds) -> Self {
        Self { ends, min_driven, run: None }
    }

    /// `frame` is `None` while there is no driving data.
    pub fn observe(&mut self, frame: Option<&Frame>, now: Instant) -> Step {
        let Some(frame) = frame else {
            let over = self.run.as_ref().is_some_and(|run| {
                // A run not known to be finished may only be paused. It stays open
                // until the next driving data shows whether it goes on.
                now - run.last_live >= END_GRACE
                    && (run.moving < self.min_driven
                        || run.driven.end_m <= run.driven.start_m
                        || self.ends.result(&run.driven) == StageResult::Finished)
            });
            return Step { ended: if over { self.finish() } else { None }, start: false };
        };
        match &mut self.run {
            Some(run) if run.is_continued_by(frame, now, self.min_driven) => {
                run.add(frame, now);
                Step::default()
            }
            _ => {
                let ended = self.finish();
                self.run = Some(Run::new(frame, now));
                Step { ended, start: true }
            }
        }
    }

    /// End the current run, if there is one.
    pub fn finish(&mut self) -> Option<Ended> {
        self.run.take().map(|run| Ended {
            result: self.ends.result(&run.driven),
            moving: run.moving,
            driven: run.driven,
        })
    }
}

/// Why a run is not kept, or `None` to keep it.
pub fn discard_reason(ended: &Ended, min_driven: Duration, save_incomplete: bool) -> Option<String> {
    if ended.moving < min_driven {
        return Some(format!(
            "only {:.1} s driven (min_stage_secs = {})",
            ended.moving.as_secs_f64(),
            min_driven.as_secs()
        ));
    }
    (!save_incomplete && ended.result == StageResult::Incomplete).then(|| {
        format!("incomplete, ended after {:.0} m (save_incomplete = false)", ended.distance_m())
    })
}

/// A name for a new automatic recording that is not taken yet.
pub fn new_recording_path(dir: &Path, unix_secs: u64) -> PathBuf {
    (unix_secs..)
        .map(|secs| dir.join(format!("{FILE_PREFIX}{secs}.rkyv")))
        .find(|path| !path.exists())
        .expect("a free file name")
}

/// The user gave the recording a label or notes, or its notes can't be read.
pub fn has_user_notes(recording: &Path) -> bool {
    match notes::read_notes_json(recording) {
        Ok(None) => false,
        Ok(Some(n)) => {
            n.label.is_some_and(|l| !l.trim().is_empty())
                || !n.notes.trim().is_empty()
                || !n.fields.is_empty()
                || !n.annotations.is_empty()
        }
        Err(_) => true,
    }
}

/// Delete a recording's files, the physics file first: if that fails, nothing
/// else is touched.
pub fn delete_recording(recording: &Path) -> std::io::Result<()> {
    for file in recording_files(recording) {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

/// The automatic recordings in `dir` that were last written more than `days`
/// days ago and have no label or notes. 0 days: none.
pub fn expired_recordings(dir: &Path, days: u32, now: SystemTime) -> std::io::Result<Vec<PathBuf>> {
    if days == 0 {
        return Ok(Vec::new());
    }
    let max_age = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
    let mut expired = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_stage_run = name
            .strip_prefix(FILE_PREFIX)
            .and_then(|rest| rest.strip_suffix(".rkyv"))
            .is_some_and(|time| !time.is_empty() && time.bytes().all(|b| b.is_ascii_digit()));
        let is_old = || {
            entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > max_age))
        };
        if is_stage_run && is_old() && !has_user_notes(&path) {
            expired.push(path);
        }
    }
    expired.sort();
    Ok(expired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use StageResult::*;

    const MIN: Duration = Duration::from_secs(10);

    /// Drives a tracker with a made-up clock, 10 frames per second at 100 m/s.
    struct Sim {
        tracker: StageTracker,
        now: Instant,
        frame: Frame,
        starts: usize,
        ended: Vec<Ended>,
    }

    impl Sim {
        fn new() -> Self {
            let frame = Frame {
                track: "Alsace".into(),
                car: "Fabia".into(),
                route_m: 5000.0,
                ..Frame::default()
            };
            Self { tracker: StageTracker::new(MIN, StageEnds::default()), now: Instant::now(), frame, starts: 0, ended: Vec::new() }
        }

        fn step(&mut self, live: bool) {
            self.now += Duration::from_millis(100);
            let step = self.tracker.observe(live.then_some(&self.frame), self.now);
            self.starts += usize::from(step.start);
            self.ended.extend(step.ended);
        }

        fn drive_to(&mut self, metres: f32) {
            self.frame.speed_kmh = 360.0;
            while self.frame.distance_m < metres {
                self.frame.distance_m += 10.0;
                self.step(true);
            }
        }

        fn stand(&mut self, secs: u32) {
            self.frame.speed_kmh = 0.0;
            (0..secs * 10).for_each(|_| self.step(true));
        }

        fn flat(&mut self, secs: u32) {
            (0..secs * 10).for_each(|_| self.step(false));
        }

        fn results(&self) -> Vec<StageResult> {
            self.ended.iter().map(|e| e.result).collect()
        }
    }

    #[test]
    fn a_finished_stage_ends_on_the_results_screen() {
        let mut s = Sim::new();
        s.flat(60);
        assert_eq!(s.starts, 0);
        s.stand(5);
        s.drive_to(4900.0);
        s.flat(14);
        assert!(s.ended.is_empty());
        s.flat(2);
        assert_eq!((s.starts, s.results()), (1, vec![Finished]));
        assert!(s.ended[0].moving > Duration::from_secs(45) && s.ended[0].moving < Duration::from_secs(50));
        s.flat(60);
        assert_eq!(s.ended.len(), 1);

        s.frame.distance_m = 0.0;
        s.drive_to(4900.0);
        assert_eq!(s.starts, 2);
    }

    #[test]
    fn a_restart_begins_a_new_run() {
        let mut s = Sim::new();
        s.drive_to(1500.0);
        s.frame.distance_m = 0.0;
        s.drive_to(4900.0);
        assert_eq!((s.starts, s.results()), (2, vec![Unknown]));
        assert_eq!(s.tracker.finish().unwrap().result, Finished);
        assert!(s.tracker.finish().is_none());
    }

    /// As recorded in the game: part of a longer route, 8421 m to 14082 m.
    #[test]
    fn a_stage_in_the_middle_of_the_route_is_split_and_judged() {
        let dir = TestDir::new("middle_of_route");
        let mut s = Sim::new();
        s.frame.route_m = 18677.0;
        let session = |s: &mut Sim, name: &str| {
            s.frame.distance_m = 8421.0;
            s.stand(5);
            s.drive_to(10300.0);
            s.flat(3);
            s.frame.distance_m = 8421.0;
            s.stand(5);
            s.drive_to(12000.0);
            s.flat(60);
            s.drive_to(14082.0);
            s.flat(60);
            let finished = s.ended.pop_if(|e| e.driven.end_m > 14000.0).or_else(|| s.tracker.finish()).unwrap();
            let restarted = s.ended.pop().unwrap();
            for (run, part) in [(&restarted, "a"), (&finished, "b")] {
                s.tracker.ends.record(dir.path(), &dir.path().join(format!("{name}{part}.rkyv")), &run.driven);
            }
            assert!(s.ended.is_empty());
            [restarted.result, finished.result]
        };
        assert_eq!(session(&mut s, "first"), [Unknown, Unknown]);
        assert_eq!(session(&mut s, "second"), [Incomplete, Finished]);
        assert_eq!(s.starts, 4);
    }

    #[test]
    fn a_long_pause_does_not_split_the_run() {
        let mut s = Sim::new();
        s.drive_to(1500.0);
        s.flat(600);
        s.drive_to(4900.0);
        assert_eq!((s.starts, s.ended.len()), (1, 0));
        assert_eq!(s.tracker.finish().unwrap().result, Finished);
    }

    #[test]
    fn a_stage_that_was_left_ends_with_the_next_one() {
        for (track, distance) in [("Alsace", 0.0), ("Wales", 0.0), ("Wales", 1500.0)] {
            let mut s = Sim::new();
            s.drive_to(1500.0);
            s.flat(60);
            assert!(s.ended.is_empty());
            s.frame.track = track.into();
            s.frame.distance_m = distance;
            s.step(true);
            assert_eq!((s.starts, s.results()), (2, vec![Unknown]), "{track} {distance}");
        }
    }

    #[test]
    fn recovering_the_car_and_late_names_do_not_split_the_run() {
        let mut s = Sim::new();
        s.frame.track = String::new();
        s.stand(2);
        s.frame.track = "Alsace".into();
        s.drive_to(1500.0);
        s.frame.distance_m = 1450.0;
        s.drive_to(4900.0);
        assert_eq!((s.starts, s.ended.len()), (1, 0));
    }

    #[test]
    fn without_a_distance_the_result_is_unknown_and_kept() {
        let mut s = Sim::new();
        s.frame.speed_kmh = 100.0;
        (0..200).for_each(|_| s.step(true));
        s.flat(16);
        assert_eq!(s.results(), [Unknown]);
        assert_eq!(discard_reason(&s.ended[0], MIN, false), None);
    }

    #[test]
    fn standing_is_not_driving_and_incomplete_runs_are_optional() {
        let mut s = Sim::new();
        s.stand(120);
        s.flat(16);
        assert!(discard_reason(&s.ended[0], MIN, true).unwrap().contains("min_stage_secs"));

        let driven = Driven { start_m: 500.0, end_m: 2000.0, ..Driven::default() };
        let run = |result| Ended { result, moving: MIN, driven: driven.clone() };
        assert_eq!(discard_reason(&run(Incomplete), MIN, true), None);
        assert!(discard_reason(&run(Incomplete), MIN, false).unwrap().contains("after 1500 m"));
        assert_eq!(discard_reason(&run(Finished), MIN, false), None);
    }

    #[test]
    fn retention_takes_only_old_stage_runs_without_notes() {
        let dir = TestDir::new("retention");
        let path = |name: &str| dir.path().join(name);
        let old = SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
        let make = |name: &str, time: SystemTime| {
            std::fs::write(path(name), b"x").unwrap();
            std::fs::File::options().write(true).open(path(name)).unwrap().set_modified(time).unwrap();
        };
        for name in [
            "acr_stage_1.rkyv",
            "acr_stage_1.graphics.rkyv",
            "acr_stage_1.json",
            "acr_stage_1.csv",
            "acr_stage_2.rkyv",
            "acr_stage_3.rkyv",
            "acr_stage_4.rkyv",
            "acr_stage_best.rkyv",
            "acc_physics_1.rkyv",
        ] {
            make(name, old);
        }
        make("acr_stage_5.rkyv", SystemTime::now());
        notes::save_recording_times(&path("acr_stage_1.rkyv"), "a", "b").unwrap();
        notes::save_label_and_notes(&path("acr_stage_2.rkyv"), "Softer", "").unwrap();
        notes::save_label_and_notes(&path("acr_stage_3.rkyv"), "", "good run").unwrap();
        std::fs::write(path("acr_stage_4.notes.json"), "{ damaged").unwrap();

        let now = SystemTime::now();
        assert!(expired_recordings(dir.path(), 0, now).unwrap().is_empty());
        assert!(expired_recordings(dir.path(), 32, now).unwrap().is_empty());
        let expired = expired_recordings(dir.path(), 30, now).unwrap();
        assert_eq!(expired, [path("acr_stage_1.rkyv")]);

        delete_recording(&expired[0]).unwrap();
        assert!(recording_files(&expired[0]).is_empty());
        assert!(path("acr_stage_1.csv").exists());
        assert_eq!(new_recording_path(dir.path(), 1), path("acr_stage_1.rkyv"));
        assert_eq!(new_recording_path(dir.path(), 2), path("acr_stage_6.rkyv"));
    }
}
