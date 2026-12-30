//! Best times tab: the player's best result in each of the game's challenges,
//! read from `PlayerDataSaveSlot.sav`. Read-only.
//!
//! The layout was worked out from a real 0.7 save with 46 results and is not
//! documented by the game. The results are a list inside a larger payload:
//!
//! ```text
//! u32      result count, then per result:
//!   FString  challenge id (e.g. "HafrenSouth_Full_F_Night")
//!   u8       opaque (1 to 3; perhaps the medal)
//!   FString  "/Script/acr"
//!   FString  "RaceEventChallengeResultDataTime" or "...Position"
//!   u32      opaque (0)
//!   u32      size in bytes of the property list that follows:
//!     FString "Value", FString "FloatProperty" (seconds) or "IntProperty",
//!     u32 opaque (0), u32 value size (4), u8 opaque (0), value, FString "None"
//!   i64      .NET DateTime ticks (UTC)
//! ```
//!
//! No car is stored with a result.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::savegame::{self, Reader};
use crate::{background, setups_panel, AppWindow, BestTimeRow};

const SCRIPT: &str = "/Script/acr";
const TIME: &str = "RaceEventChallengeResultDataTime";
const POSITION: &str = "RaceEventChallengeResultDataPosition";
/// A result with an empty id and no property list.
const MIN_RESULT_BYTES: usize = 4 + 1 + 4 + 4 + 8 + 8;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Score {
    Seconds(f32),
    /// Finishing position, in challenges against others.
    Position(i32),
}

#[derive(Debug, Clone, PartialEq)]
struct Best {
    challenge: String,
    score: Score,
    set_unix_secs: i64,
}

pub(crate) fn init(window: &AppWindow) {
    let window_weak = window.as_weak();
    window.on_best_times_reload(move || {
        if let Some(window) = window_weak.upgrade() {
            load(&window);
        }
    });
    load(window);
}

fn load(window: &AppWindow) {
    let Some(path) = save_path().filter(|p| p.is_file()) else {
        window.set_best_times_status("No player save found.".into());
        return;
    };
    window.set_best_times_status("Reading…".into());
    background::run(window, move || read(&path), show);
}

fn save_path() -> Option<PathBuf> {
    Some(setups_panel::default_save_path()?.with_file_name("PlayerDataSaveSlot.sav"))
}

fn show(window: &AppWindow, result: Result<Vec<Best>, String>) {
    let (mut all, status) = match result {
        Ok(all) if all.is_empty() => (all, "The save holds no challenge results.".into()),
        Ok(all) => {
            let status = format!("{} results", all.len());
            (all, status)
        }
        Err(e) => (Vec::new(), e),
    };
    all.sort_by(|a, b| a.challenge.cmp(&b.challenge));
    let rows: Vec<BestTimeRow> = all.iter().map(row).collect();
    window.set_best_times_rows(ModelRc::new(VecModel::from(rows)));
    window.set_best_times_status(status.into());
}

fn row(b: &Best) -> BestTimeRow {
    BestTimeRow {
        challenge: b.challenge.replace('_', " ").into(),
        result: match b.score {
            Score::Seconds(s) => time_text(f64::from(s)),
            Score::Position(p) => format!("Position {p}"),
        }
        .into(),
        date: DateTime::from_timestamp(b.set_unix_secs, 0)
            .map_or_else(String::new, |t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
            .into(),
    }
}

/// `3:25.755`
fn time_text(secs: f64) -> String {
    let ms = (secs * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn read(path: &Path) -> Result<Vec<Best>, String> {
    parse(&savegame::read_save(path, "not an AC Rally player save")?)
}

fn parse(bytes: &[u8]) -> Result<Vec<Best>, String> {
    if !bytes.starts_with(b"GVAS") {
        return Err("not an AC Rally player save".into());
    }
    let Some(start) = list_start(bytes) else { return Ok(Vec::new()) };
    let mut r = Reader::at(bytes, start);
    let count = r.count(MIN_RESULT_BYTES)?;
    let mut all = Vec::new();
    for _ in 0..count {
        let challenge = r.fstring()?;
        r.skip(1)?;
        if r.fstring()? != SCRIPT {
            return Err("the results in the save have an unknown layout".into());
        }
        let kind = r.fstring()?;
        r.skip(4)?;
        let size = r.u32()? as usize;
        let mut value = Reader::at(r.take(size)?, 0);
        let set_unix_secs = savegame::unix_secs(r.i64()?);
        // Another kind of result is left out; its size says where the next one is.
        if let Some(score) = read_score(&kind, &mut value)? {
            all.push(Best { challenge, score, set_unix_secs });
        }
    }
    Ok(all)
}

fn read_score(kind: &str, r: &mut Reader<'_>) -> Result<Option<Score>, String> {
    if kind != TIME && kind != POSITION {
        return Ok(None);
    }
    let (name, property) = (r.fstring()?, r.fstring()?);
    r.skip(4 + 4 + 1)?;
    let bits = r.u32()?;
    Ok(match (kind, name.as_str(), property.as_str()) {
        (TIME, "Value", "FloatProperty") => {
            Some(f32::from_bits(bits)).filter(|s| s.is_finite() && *s > 0.0).map(Score::Seconds)
        }
        (POSITION, "Value", "IntProperty") => Some(Score::Position(bits.cast_signed())),
        _ => None,
    })
}

/// Where the result count is. Nothing names the list, so it is found by its
/// first result: the count and the challenge id stand right before "/Script/acr".
fn list_start(bytes: &[u8]) -> Option<usize> {
    let marker =
        [savegame::fstring_bytes(SCRIPT), savegame::fstring_bytes("RaceEventChallengeResultData")].concat();
    // Without the length and the final NUL of the second text, which differ.
    let script = &marker[..4 + SCRIPT.len() + 1];
    let kind = &marker[script.len() + 4..marker.len() - 1];
    let first = (0..bytes.len()).find(|&at| {
        bytes[at..].starts_with(script)
            && bytes.get(at + script.len() + 4..).is_some_and(|rest| rest.starts_with(kind))
    })?;
    let id_end = first.checked_sub(1)?;
    (2..200usize).find_map(|len| {
        let id = id_end.checked_sub(len + 4)?;
        let stored = Reader::at(bytes, id).u32().ok()?;
        (stored as usize == len && bytes[id_end - 1] == 0).then(|| id.checked_sub(4)).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savegame::fstring_bytes;

    fn result(id: &str, kind: &str, property: &str, value: [u8; 4]) -> Vec<u8> {
        let mut list = [fstring_bytes("Value"), fstring_bytes(property)].concat();
        list.extend([0, 0, 0, 0, 4, 0, 0, 0, 0]);
        list.extend(value);
        list.extend(fstring_bytes("None"));
        let mut out = fstring_bytes(id);
        out.push(2);
        out.extend(fstring_bytes(SCRIPT));
        out.extend(fstring_bytes(kind));
        out.extend([0; 4]);
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(list);
        out.extend(639_000_000_000_000_000_i64.to_le_bytes());
        out
    }

    fn save(results: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"GVAS".to_vec();
        out.extend([0xAA; 40]);
        out.extend(fstring_bytes("GreeceS4LoutrakiFullForward"));
        out.extend([0; 12]);
        out.extend((results.len() as u32).to_le_bytes());
        out.extend(results.concat());
        out.extend([3, 0, 0, 0]);
        out
    }

    #[test]
    fn reads_times_and_positions_and_skips_other_kinds() {
        let bytes = save(&[
            result("HafrenSouth_Full_F", TIME, "FloatProperty", 205.755_f32.to_le_bytes()),
            result("New", "RaceEventChallengeResultDataScore", "IntProperty", [9, 0, 0, 0]),
            result("Munster_Full_F_SS", POSITION, "IntProperty", 8_i32.to_le_bytes()),
        ]);
        let all = parse(&bytes).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].score, Score::Seconds(205.755));
        assert_eq!(all[1].score, Score::Position(8));
        let shown = row(&all[0]);
        assert_eq!((shown.challenge.as_str(), shown.result.as_str()), ("HafrenSouth Full F", "3:25.755"));
        assert!(shown.date.starts_with("2025-"), "{}", shown.date);
        assert_eq!(row(&all[1]).result, "Position 8");
    }

    #[test]
    fn no_results_other_files_and_damage() {
        assert_eq!(parse(&save(&[])), Ok(Vec::new()));
        assert!(parse(b"something else").is_err());
        let whole = save(&[result("Livigno_Full_F", TIME, "FloatProperty", 66.7_f32.to_le_bytes())]);
        for end in 4..whole.len() {
            let _ = parse(&whole[..end]); // never panics
        }
        assert!(parse(&whole[..whole.len() - 6]).is_err());
    }

    #[test]
    fn times_round_up_into_the_next_minute() {
        assert_eq!(time_text(66.709), "1:06.709");
        assert_eq!(time_text(59.9996), "1:00.000");
    }

    /// The player's own save, where there is one.
    #[test]
    fn the_real_save_parses() {
        let Some(path) = save_path().filter(|p| p.is_file()) else { return };
        let all = read(&path).unwrap();
        println!("{} results", all.len());
        assert!(all.iter().all(|b| !b.challenge.is_empty() && b.set_unix_secs > 1_700_000_000));
    }
}
