//! Where stages end, learned from the runs driven on them.
//!
//! `track_spline_length` is the length of the whole route, and most stages are
//! only a part of it: Greece Zeli goes from 6080 m to 12070 m of 12218 m. The
//! game does not say where a stage ends. But it stops sending driving data
//! shortly after the finish, always within a few metres of the same place, so
//! the farthest place where runs end is the end of the stage.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::export::{rkyv_format::load_statics, rkyv_reader::read_graphics_rkyv};
use crate::notes;
use crate::stage_run::{StageResult, JUMP_M, RESULT_KEY};

/// In the folder with the recordings. It outlives them, so that deleting old
/// recordings does not make the recorder forget where stages end.
pub const FILE_NAME: &str = "acr_stage_ends.json";

/// Runs of one stage start within this distance of each other.
const SAME_START_M: f32 = 30.0;
/// Finished runs end within this distance of each other.
const SAME_END_M: f32 = 25.0;
/// The finish line is some way before the place where the data stops.
const FINISH_ZONE_M: f32 = 200.0;
/// Share of the whole route that must be driven for a run to be finished on a
/// stage whose end is not known yet.
const WHOLE_ROUTE_SHARE: f32 = 0.9;
/// Shorter routes are not believed.
const MIN_ROUTE_M: f32 = 100.0;

/// How far one run went.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Driven {
    pub track: String,
    pub start_m: f32,
    pub end_m: f32,
    /// Length of the whole route, 0 if not known.
    pub route_m: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RunEnd {
    /// Name of the recording, which may be deleted by now.
    file: String,
    end_m: f32,
    route_m: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stage {
    track: String,
    start_m: f32,
    runs: Vec<RunEnd>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StageEnds {
    stages: Vec<Stage>,
}

impl StageEnds {
    /// Read the file in `dir`. Without a usable one, start from the recordings there.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let problem = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(ends) => return ends,
                Err(e) => Some(e.to_string()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(e.to_string()),
        };
        if let Some(problem) = problem {
            eprintln!("Can't read {}, making it again: {problem}", path.display());
        }
        let ends = Self::from_recordings(dir);
        ends.save(dir);
        ends
    }

    fn from_recordings(dir: &Path) -> Self {
        let mut ends = Self::default();
        let Ok(entries) = std::fs::read_dir(dir) else { return ends };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if !name.ends_with(".rkyv") || name.ends_with(".graphics.rkyv") {
                continue;
            }
            let Some(statics) = load_statics(&path) else { continue };
            let Ok((_, graphics)) = read_graphics_rkyv(path.with_extension("graphics.rkyv")) else { continue };
            let mut run: Option<(f32, f32)> = None;
            // A manual recording can hold several tries. The last one counts.
            for m in graphics.iter().map(|g| g.distance_traveled) {
                run = match run {
                    Some((start, end)) if !is_restart(start, end, m) => Some((start, end.max(m))),
                    _ => Some((m, m)),
                };
            }
            if let Some((start_m, end_m)) = run {
                let track = statics.track.trim().to_string();
                ends.add(&name, &Driven { track, start_m, end_m, route_m: statics.track_spline_length });
            }
        }
        ends
    }

    fn save(&self, dir: &Path) {
        let path = dir.join(FILE_NAME);
        let tmp = path.with_extension("json.tmp");
        let saved = serde_json::to_string_pretty(self)
            .map_err(std::io::Error::from)
            .and_then(|text| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = saved {
            eprintln!("Could not save {}: {e}", path.display());
        }
    }

    fn stage(&self, driven: &Driven) -> Option<usize> {
        self.stages
            .iter()
            .position(|s| s.track == driven.track && (s.start_m - driven.start_m).abs() <= SAME_START_M)
    }

    /// Returns the stage. A run that went nowhere says nothing and is left out.
    fn add(&mut self, file: &str, driven: &Driven) -> Option<usize> {
        if driven.track.is_empty() || driven.end_m <= driven.start_m {
            return None;
        }
        let stage = self.stage(driven).unwrap_or_else(|| {
            self.stages.push(Stage { track: driven.track.clone(), start_m: driven.start_m, runs: Vec::new() });
            self.stages.len() - 1
        });
        let runs = &mut self.stages[stage].runs;
        runs.retain(|r| r.file != file);
        runs.push(RunEnd { file: file.into(), end_m: driven.end_m, route_m: driven.route_m });
        Some(stage)
    }

    /// Whether a run that is not in the list got to the end of its stage.
    pub fn result(&self, driven: &Driven) -> StageResult {
        let ends = self.stage(driven).map_or(Vec::new(), |i| self.stages[i].ends());
        judge(driven.start_m, driven.end_m, driven.route_m, ends.into_iter().chain([driven.end_m]))
    }

    /// Remember a run, and correct the result saved with the earlier runs of
    /// the stage where this one shows that it was something else.
    pub fn record(&mut self, dir: &Path, recording: &Path, driven: &Driven) {
        let file = recording.file_name().unwrap_or_default().to_string_lossy();
        let Some(stage) = self.add(&file, driven) else { return };
        self.save(dir);
        let stage = &self.stages[stage];
        for run in stage.runs.iter().filter(|r| r.file != file) {
            let path = dir.join(&run.file);
            let result = judge(stage.start_m, run.end_m, run.route_m, stage.ends()).as_str();
            // Only automatic recordings have a result.
            let saved = notes::read_notes_json(&path).ok().flatten().and_then(|n| n.stage_result);
            if !path.is_file() || saved.is_none_or(|saved| saved == result) {
                continue;
            }
            match notes::update_notes_json(&path, |map| {
                map.insert(RESULT_KEY.into(), result.into());
            }) {
                Ok(()) => eprintln!("Now known to be {result}: {}", path.display()),
                Err(e) => eprintln!("Note: could not save the stage result: {e}"),
            }
        }
    }
}

impl Stage {
    fn ends(&self) -> Vec<f32> {
        self.runs.iter().map(|r| r.end_m).collect()
    }
}

/// `all_ends` are the ends of all runs of the stage, this one included.
fn judge(start_m: f32, end_m: f32, route_m: f32, all_ends: impl IntoIterator<Item = f32>) -> StageResult {
    if end_m <= start_m {
        return StageResult::Unknown;
    }
    let all_ends: Vec<f32> = all_ends.into_iter().collect();
    let farthest = all_ends.iter().copied().fold(end_m, f32::max);
    if end_m < farthest - FINISH_ZONE_M {
        return StageResult::Incomplete;
    }
    let whole_route = route_m >= MIN_ROUTE_M && end_m - start_m >= WHOLE_ROUTE_SHARE * route_m;
    // One run alone may have been left there.
    let confirmed = all_ends.iter().filter(|end| farthest - **end <= SAME_END_M).count() >= 2;
    if whole_route || confirmed {
        StageResult::Finished
    } else {
        StageResult::Unknown
    }
}

/// True if a run that began at `start_m` and is at `last_m` goes on at `now_m`
/// because it was restarted. Recovering the car also moves it back, but not to
/// the start. A recording begun during the stage has its start further on.
pub fn is_restart(start_m: f32, last_m: f32, now_m: f32) -> bool {
    now_m - last_m < -JUMP_M && now_m <= start_m + SAME_START_M
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::test_support::{minimal_graphics_record, statics_record};
    use crate::recorder::Recorder;
    use crate::test_dir::TestDir;
    use StageResult::*;

    fn zeli(end_m: f32) -> Driven {
        Driven { track: "Greece Zeli".into(), start_m: 6080.6, end_m, route_m: 12218.0 }
    }

    #[test]
    fn a_second_finish_shows_where_the_stage_ends() {
        let mut ends = StageEnds::default();
        assert_eq!(ends.result(&zeli(8000.0)), Unknown);
        ends.add("a", &zeli(8000.0));
        assert_eq!(ends.result(&zeli(12070.7)), Unknown);
        ends.add("b", &zeli(12070.7));
        assert_eq!(ends.result(&zeli(12068.4)), Finished);
        // Left between the finish line and the end of the data.
        assert_eq!(ends.result(&zeli(11933.0)), Unknown);
        ends.add("c", &zeli(12072.0));
        assert_eq!(ends.result(&zeli(11933.0)), Finished);
        // Certain even though only the farthest run counts.
        assert_eq!(ends.result(&zeli(11000.0)), Incomplete);
        // Other stages on the same route, and stages with another start.
        assert_eq!(ends.result(&Driven { track: "Greece Other".into(), ..zeli(11000.0) }), Unknown);
        assert_eq!(ends.result(&Driven { start_m: 100.0, ..zeli(9000.0) }), Unknown);
    }

    #[test]
    fn leaving_twice_at_the_same_place_is_corrected_by_a_finish() {
        let mut ends = StageEnds::default();
        ends.add("a", &zeli(8000.0));
        ends.add("b", &zeli(8010.0));
        assert_eq!(ends.result(&zeli(8005.0)), Finished);
        ends.add("c", &zeli(12070.0));
        assert_eq!(ends.result(&zeli(8005.0)), Incomplete);
    }

    #[test]
    fn a_whole_route_needs_no_other_run() {
        let whole = |end_m| Driven { track: "Alsace".into(), start_m: 0.0, end_m, route_m: 5000.0 };
        let ends = StageEnds::default();
        assert_eq!(ends.result(&whole(4900.0)), Finished);
        assert_eq!(ends.result(&whole(3000.0)), Unknown);
        assert_eq!(ends.result(&whole(0.0)), Unknown);
    }

    #[test]
    fn earlier_results_are_corrected_and_the_list_is_kept() {
        let dir = TestDir::new("stage_ends");
        let mut ends = StageEnds::load(dir.path());
        let mut drive = |name: &str, end_m: f32| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            let result = ends.result(&zeli(end_m)).as_str();
            notes::update_notes_json(&path, |map| {
                map.insert(RESULT_KEY.into(), result.into());
            })
            .unwrap();
            ends.record(dir.path(), &path, &zeli(end_m));
            path
        };
        let result = |path: &Path| notes::read_notes_json(path).unwrap().unwrap().stage_result.unwrap();
        let left = drive("acr_stage_1.rkyv", 8000.0);
        assert_eq!(result(&left), "unknown");
        let first = drive("acr_stage_2.rkyv", 12070.7);
        assert_eq!((result(&left).as_str(), result(&first).as_str()), ("incomplete", "unknown"));
        // Deleted recordings still count.
        std::fs::remove_file(&left).unwrap();
        let second = drive("acr_stage_3.rkyv", 12072.0);
        assert_eq!((result(&first).as_str(), result(&second).as_str()), ("finished", "finished"));
        assert_eq!(StageEnds::load(dir.path()).result(&zeli(8000.0)), Incomplete);
    }

    #[test]
    fn the_list_starts_from_the_recordings_there_are() {
        let dir = TestDir::new("stage_ends_scan");
        let make = |name: &str, distances: &[f32]| {
            let mut statics = statics_record("Greece Zeli", "Fabia", "", "", "");
            statics.track_spline_length = 12218.0;
            let mut recorder = Recorder::new(dir.path().join(name), Some(&statics), true).unwrap();
            for m in distances {
                let mut g = minimal_graphics_record();
                g.distance_traveled = *m;
                recorder.record_graphics(g).unwrap();
            }
            recorder.flush().unwrap();
            recorder.flush_graphics().unwrap();
        };
        // The second was begun during a run that was then restarted.
        make("acc_physics_1.rkyv", &[6080.0, 9000.0, 12070.0]);
        make("acc_physics_2.rkyv", &[10000.0, 10100.0, 6081.0, 9000.0, 12071.0]);
        std::fs::write(dir.path().join(FILE_NAME), "{ damaged").unwrap();
        let ends = StageEnds::load(dir.path());
        assert_eq!(ends.stages.len(), 1);
        assert_eq!(ends.result(&zeli(12068.0)), Finished);
        assert!(serde_json::from_str::<StageEnds>(&std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap()).is_ok());
    }

    #[test]
    fn going_back_to_the_start_is_a_restart_and_recovering_is_not() {
        assert!(is_restart(8421.5, 10304.1, 8421.5));
        assert!(is_restart(10474.0, 10473.0, 8422.0));
        assert!(is_restart(0.0, 1500.0, 0.0));
        assert!(!is_restart(8421.5, 10304.1, 10250.0));
        assert!(!is_restart(8421.5, 8430.0, 8421.5));
    }
}
