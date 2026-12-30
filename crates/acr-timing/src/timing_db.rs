use std::path::Path;
use std::sync::OnceLock;

use rusqlite::{Connection, params};

use crate::sector_leg_stats::SectorLegStatsSnapshot;
use crate::timing_correlation::CorrelationConfig;

#[derive(Debug, Clone)]
pub struct SplitRecord<'a> {
    pub track_name: &'a str,
    pub car_model: &'a str,
    pub direction: &'a str,
    pub from_sector: i32,
    pub to_sector: i32,
    pub duration_sec: f64,
    pub distance_m: f64,
    pub stats: Option<SectorLegStatsSnapshot>,
}

static CORRELATION_CFG: OnceLock<CorrelationConfig> = OnceLock::new();

/// Called once at program start (from loaded `acr_timing.toml` `[correlation]`).
pub fn set_correlation_config(cfg: CorrelationConfig) {
    let _ = CORRELATION_CFG.set(cfg);
}

fn correlation_cfg() -> &'static CorrelationConfig {
    CORRELATION_CFG.get_or_init(CorrelationConfig::default)
}

fn migrate_split_stats_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    for sql in [
        "ALTER TABLE sector_splits ADD COLUMN throttle_open_pct REAL",
        "ALTER TABLE sector_splits ADD COLUMN max_slip_angle REAL",
        "ALTER TABLE sector_splits ADD COLUMN max_slip_ratio REAL",
        "ALTER TABLE sector_splits ADD COLUMN min_slip_ratio REAL",
        "ALTER TABLE sector_splits ADD COLUMN entry_speed_kmh REAL",
        "ALTER TABLE sector_splits ADD COLUMN exit_speed_kmh REAL",
        "ALTER TABLE pending_splits ADD COLUMN throttle_open_pct REAL",
        "ALTER TABLE pending_splits ADD COLUMN max_slip_angle REAL",
        "ALTER TABLE pending_splits ADD COLUMN max_slip_ratio REAL",
        "ALTER TABLE pending_splits ADD COLUMN min_slip_ratio REAL",
        "ALTER TABLE pending_splits ADD COLUMN entry_speed_kmh REAL",
        "ALTER TABLE pending_splits ADD COLUMN exit_speed_kmh REAL",
    ] {
        let _ = conn.execute(sql, []);
    }
    Ok(())
}

pub fn open_or_create(path: &Path) -> Result<Connection, Box<dyn std::error::Error>> {
    // SQLite creates the file but not its folder.
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "busy_timeout", 5000i64)?;
    conn.execute_batch(
        r#"
CREATE TABLE IF NOT EXISTS sector_splits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at_utc TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    track_name TEXT NOT NULL,
    car_model TEXT NOT NULL,
    direction TEXT NOT NULL,
    from_sector INTEGER NOT NULL,
    to_sector INTEGER NOT NULL,
    duration_sec REAL NOT NULL,
    distance_m REAL NOT NULL,
    throttle_open_pct REAL,
    max_slip_angle REAL,
    max_slip_ratio REAL,
    min_slip_ratio REAL,
    entry_speed_kmh REAL,
    exit_speed_kmh REAL
);

CREATE TABLE IF NOT EXISTS pending_splits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at_utc TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    track_name TEXT NOT NULL,
    car_model TEXT NOT NULL,
    direction TEXT NOT NULL,
    from_sector INTEGER NOT NULL,
    to_sector INTEGER NOT NULL,
    duration_sec REAL NOT NULL,
    distance_m REAL NOT NULL,
    throttle_open_pct REAL,
    max_slip_angle REAL,
    max_slip_ratio REAL,
    min_slip_ratio REAL,
    entry_speed_kmh REAL,
    exit_speed_kmh REAL
);

CREATE INDEX IF NOT EXISTS idx_sector_splits_lookup
ON sector_splits(track_name, car_model, direction, from_sector, to_sector, duration_sec);

CREATE INDEX IF NOT EXISTS idx_pending_splits_track
ON pending_splits(track_name, created_at_utc);
"#,
    )?;
    migrate_split_stats_columns(&conn)?;
    crate::timing_correlation::ensure_schema(&conn)?;
    Ok(conn)
}

const SPLIT_INSERT_COLS: &str = r#"
    track_name, car_model, direction, from_sector, to_sector, duration_sec, distance_m,
    throttle_open_pct, max_slip_angle, max_slip_ratio, min_slip_ratio, entry_speed_kmh, exit_speed_kmh
"#;

fn refresh_correlation_after_split(conn: &Connection, rec: &SplitRecord<'_>) {
    match crate::timing_correlation::refresh_leg(conn, rec, correlation_cfg()) {
        Ok(n) if n > 0 => {
            eprintln!(
                "timing_factors: updated {} row(s) for [{}]→[{}] {}",
                n, rec.from_sector, rec.to_sector, rec.track_name
            );
        }
        Ok(_) => {}
        Err(e) => eprintln!("timing correlation: {e}"),
    }
}

pub fn insert_split(conn: &Connection, rec: &SplitRecord<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let p = stats_params(rec.stats);
    conn.execute(
        &format!("INSERT INTO sector_splits ({SPLIT_INSERT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
        params![
            rec.track_name,
            rec.car_model,
            rec.direction,
            rec.from_sector,
            rec.to_sector,
            rec.duration_sec,
            rec.distance_m,
            p.0,
            p.1,
            p.2,
            p.3,
            p.4,
            p.5,
        ],
    )?;
    refresh_correlation_after_split(conn, rec);
    Ok(())
}

/// Sum of per-leg PB times for `legs` in order. Returns `None` if any leg has no PB yet.
pub fn cumulative_best_time(
    conn: &Connection,
    track_name: &str,
    car_model: &str,
    direction: &str,
    legs: &[(i32, i32)],
) -> Result<Option<f64>, Box<dyn std::error::Error>> {
    if legs.is_empty() {
        return Ok(None);
    }
    let mut sum = 0.0f64;
    for &(from, to) in legs {
        let Some(t) = best_time(conn, track_name, car_model, direction, from, to)? else {
            return Ok(None);
        };
        sum += t;
    }
    Ok(Some(sum))
}

pub fn best_time(
    conn: &Connection,
    track_name: &str,
    car_model: &str,
    direction: &str,
    from_sector: i32,
    to_sector: i32,
) -> Result<Option<f64>, Box<dyn std::error::Error>> {
    let v: Option<f64> = conn.query_row(
        r#"
SELECT MIN(duration_sec)
FROM sector_splits
WHERE track_name = ?1
  AND car_model = ?2
  AND direction = ?3
  AND from_sector = ?4
  AND to_sector = ?5
"#,
        params![track_name, car_model, direction, from_sector, to_sector],
        |r| r.get(0),
    )?;
    Ok(v)
}

pub fn insert_pending_split(conn: &Connection, rec: &SplitRecord<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let p = stats_params(rec.stats);
    conn.execute(
        &format!("INSERT INTO pending_splits ({SPLIT_INSERT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
        params![
            rec.track_name,
            rec.car_model,
            rec.direction,
            rec.from_sector,
            rec.to_sector,
            rec.duration_sec,
            rec.distance_m,
            p.0,
            p.1,
            p.2,
            p.3,
            p.4,
            p.5,
        ],
    )?;
    Ok(())
}

pub fn promote_pending_for_track(conn: &Connection, track_name: &str) -> Result<usize, Box<dyn std::error::Error>> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        &format!(
            "INSERT INTO sector_splits ({SPLIT_INSERT_COLS})
             SELECT {SPLIT_INSERT_COLS}
             FROM pending_splits WHERE track_name = ?1"
        ),
        params![track_name],
    )?;
    let deleted = tx.execute(
        "DELETE FROM pending_splits WHERE track_name = ?1",
        params![track_name],
    )?;
    tx.commit()?;
    if deleted > 0 {
        match crate::timing_correlation::refresh_track(conn, track_name, correlation_cfg()) {
            Ok(n) if n > 0 => eprintln!(
                "timing_factors: refreshed {n} row(s) after promoting {deleted} pending split(s) for {track_name}"
            ),
            Ok(_) => {}
            Err(e) => eprintln!("timing correlation (promote): {e}"),
        }
    }
    Ok(deleted)
}

pub fn promote_all_pending(conn: &Connection) -> Result<usize, Box<dyn std::error::Error>> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        &format!(
            "INSERT INTO sector_splits ({SPLIT_INSERT_COLS})
             SELECT {SPLIT_INSERT_COLS} FROM pending_splits"
        ),
        [],
    )?;
    let deleted = tx.execute("DELETE FROM pending_splits", [])?;
    tx.commit()?;
    if deleted > 0 {
        let tracks: Vec<String> = conn
            .prepare("SELECT DISTINCT track_name FROM sector_splits")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for track in tracks {
            if let Err(e) = crate::timing_correlation::refresh_track(conn, &track, correlation_cfg()) {
                eprintln!("timing correlation (promote all, {track}): {e}");
            }
        }
    }
    Ok(deleted)
}

/// (throttle_open_pct, max_slip_angle, max_slip_ratio, min_slip_ratio, entry_speed_kmh, exit_speed_kmh)
fn stats_params(
    stats: Option<SectorLegStatsSnapshot>,
) -> (
    Option<f64>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
) {
    stats.map_or((None, None, None, None, None, None), |s| {
        (
            Some(s.throttle_open_pct),
            Some(s.max_slip_angle),
            Some(s.max_slip_ratio),
            Some(s.min_slip_ratio),
            Some(s.entry_speed_kmh),
            Some(s.exit_speed_kmh),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_the_folder_of_a_new_database() {
        let root = std::env::temp_dir().join(format!("acr_timing_db_{}", std::process::id()));
        let path = root.join("timing").join("timing.db");
        drop(open_or_create(&path).unwrap());
        assert!(path.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
