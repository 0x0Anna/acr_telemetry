//! Version-aware rkyv readers driven by binary header + companion `.json` (see `format_meta`).

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rkyv::de::deserializers::SharedDeserializeMap;
use rkyv::util::AlignedVec;
use rkyv::Deserialize;

use crate::format_meta::{
    self, FormatMetadataDoc, GRAPHICS_RECORD_SCHEMA_V1, GRAPHICS_RECORD_SCHEMA_V2,
    PHYSICS_RECORD_SCHEMA_V1, PHYSICS_RECORD_SCHEMA_V2, PHYSICS_RECORD_SCHEMA_V3,
};
use crate::record::disk_v2::PhysicsRecordDiskV2;
use crate::record::v1::{GraphicsRecordV1, PhysicsRecordV1};
use crate::record::{GraphicsRecord, PhysicsRecord, StaticsRecord};

pub const PHYSICS_MAGIC: &[u8; 4] = b"ACCR";
pub const GRAPHICS_MAGIC: &[u8; 4] = b"ACCG";
/// Magic, version, sample rate and reserved bytes.
const HEADER_LEN: u64 = 16;

struct FileHeader {
    binary_version: u16,
    sample_rate_hz: u32,
}

fn companion_json_path(rkyv_path: &Path) -> PathBuf {
    let name = rkyv_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let base = name
        .strip_suffix(".graphics.rkyv")
        .or_else(|| name.strip_suffix(".rkyv"))
        .unwrap_or(name);
    rkyv_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{base}.json"))
}

fn read_file_header(reader: &mut BufReader<File>, expected_magic: &[u8; 4]) -> std::io::Result<FileHeader> {
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if magic != *expected_magic {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid magic: expected {expected_magic:?}, got {magic:?}"),
        ));
    }
    let mut version = [0u8; 2];
    reader.read_exact(&mut version)?;
    let binary_version = u16::from_le_bytes(version);
    let mut sample_rate = [0u8; 4];
    reader.read_exact(&mut sample_rate)?;
    let sample_rate_hz = u32::from_le_bytes(sample_rate);
    reader.read_exact(&mut [0u8; 6])?;
    Ok(FileHeader {
        binary_version,
        sample_rate_hz,
    })
}

fn load_sidecar(rkyv_path: &Path) -> std::io::Result<FormatMetadataDoc> {
    let json_path = companion_json_path(rkyv_path);
    if json_path.is_file() {
        format_meta::read_format_metadata(&json_path)
    } else {
        Ok(FormatMetadataDoc::inferred_from_binary_only(
            rkyv_path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
        ))
    }
}

fn resolve_physics_schema(header: &FileHeader, meta: &FormatMetadataDoc) -> std::io::Result<u32> {
  let schema = meta
        .physics_record_schema
        .unwrap_or_else(|| meta.infer_physics_schema(header.binary_version));
    meta.validate_physics(header.binary_version, schema)?;
    Ok(schema)
}

fn resolve_graphics_schema(header: &FileHeader, meta: &FormatMetadataDoc) -> std::io::Result<u32> {
    let schema = meta
        .graphics_record_schema
        .unwrap_or_else(|| meta.infer_graphics_schema(header.binary_version));
    meta.validate_graphics(header.binary_version, schema)?;
    Ok(schema)
}

fn invalid(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

/// Decode one chunk. The bytes are validated first, so a damaged file or a
/// sidecar naming the wrong schema is an error and never undefined behaviour.
fn deserialize_chunk<T>(chunk: &[u8]) -> std::io::Result<Vec<T>>
where
    T: rkyv::Archive,
    <Vec<T> as rkyv::Archive>::Archived: Deserialize<Vec<T>, SharedDeserializeMap>
        + for<'a> rkyv::CheckBytes<rkyv::validation::validators::DefaultValidator<'a>>,
{
    let mut aligned = AlignedVec::with_capacity(chunk.len());
    aligned.extend_from_slice(chunk);
    let archived = rkyv::check_archived_root::<Vec<T>>(&aligned)
        .map_err(|_| invalid("damaged chunk (contents don't match the record schema)"))?;
    let mut map = SharedDeserializeMap::new();
    archived
        .deserialize(&mut map)
        .map_err(|e| invalid(e.to_string()))
}

/// Next length-prefixed chunk, or `None` at the end of the file. A last chunk
/// that is cut off (the recorder or PC died while writing) also ends the file,
/// so everything before it stays readable. `file_len` bounds the allocation
/// when the length itself is damaged.
fn read_chunk(reader: &mut BufReader<File>, file_len: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    if reader.read_exact(&mut len_buf).is_err() {
        return Ok(None);
    }
    let chunk_len = u32::from_le_bytes(len_buf);
    if chunk_len == 0 {
        return Ok(None);
    }
    if u64::from(chunk_len) > file_len {
        return Err(invalid("damaged chunk (length exceeds the file size)"));
    }
    let mut chunk = vec![0u8; chunk_len as usize];
    match reader.read_exact(&mut chunk) {
        Ok(()) => Ok(Some(chunk)),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            eprintln!("Recording is cut off at the end; using the complete part.");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn decode_physics(chunk: &[u8], schema: u32) -> std::io::Result<Vec<PhysicsRecord>> {
    match schema {
        PHYSICS_RECORD_SCHEMA_V1 => {
            let v1: Vec<PhysicsRecordV1> = deserialize_chunk(chunk)?;
            Ok(v1.into_iter().map(PhysicsRecord::from).collect())
        }
        PHYSICS_RECORD_SCHEMA_V2 => {
            let v2: Vec<PhysicsRecordDiskV2> = deserialize_chunk(chunk)?;
            Ok(v2.into_iter().map(PhysicsRecord::from).collect())
        }
        PHYSICS_RECORD_SCHEMA_V3 => deserialize_chunk(chunk),
        other => Err(invalid(format!("unsupported physics_record_schema {other}"))),
    }
}

/// When a recording file was created, from its companion JSON.
pub fn load_created_at(path: impl AsRef<Path>) -> Option<String> {
    load_sidecar(path.as_ref()).ok()?.created_at
}

/// Size and length of a physics recording, from its header, chunk lengths and
/// first and last chunk only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsSummary {
    pub samples: u64,
    /// First to last sample.
    pub duration_secs: f64,
    /// The file ends in the middle of a chunk, which `samples` leaves out.
    pub cut_off: bool,
}

/// Summarize a physics recording without decoding all of it.
pub fn summarize_physics(path: impl AsRef<Path>) -> std::io::Result<PhysicsSummary> {
    let path = path.as_ref();
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        // The recorder ended before it wrote even the header.
        return Ok(PhysicsSummary { samples: 0, duration_secs: 0.0, cut_off: false });
    }
    let meta = load_sidecar(path)?;
    let mut reader = BufReader::new(file);
    let header = read_file_header(&mut reader, PHYSICS_MAGIC)?;
    let schema = resolve_physics_schema(&header, &meta)?;

    // A chunk ends with its archived `Vec`: a relative pointer, then the
    // element count, 4 bytes each.
    let mut samples = 0u64;
    let mut pos = HEADER_LEN;
    let (mut first, mut last) = (None, None);
    let mut word = [0u8; 4];
    while pos + 4 <= file_len {
        reader.seek(SeekFrom::Start(pos))?;
        reader.read_exact(&mut word)?;
        let len = u64::from(u32::from_le_bytes(word));
        // Still being written, or cut off: count the complete chunks.
        if len < 8 || pos + 4 + len > file_len {
            break;
        }
        reader.seek(SeekFrom::Start(pos + len))?;
        reader.read_exact(&mut word)?;
        samples += u64::from(u32::from_le_bytes(word));
        first.get_or_insert(pos);
        last = Some(pos);
        pos += 4 + len;
    }
    let cut_off = pos < file_len;
    let (Some(first), Some(last)) = (first, last) else {
        return Ok(PhysicsSummary { samples: 0, duration_secs: 0.0, cut_off });
    };

    let mut ends = Vec::new();
    for (chunk_pos, want_first) in [(first, true), (last, false)] {
        reader.seek(SeekFrom::Start(chunk_pos))?;
        let chunk = read_chunk(&mut reader, file_len)?.unwrap_or_default();
        let records = decode_physics(&chunk, schema)?;
        ends.extend(if want_first { records.into_iter().next() } else { records.into_iter().last() });
    }
    // Older schemas have no capture times; this derives them from packet ids.
    crate::record::ensure_capture_times(&mut ends, header.sample_rate_hz);
    let duration_secs = match ends.as_slice() {
        [a, b] => (b.capture_time_sec - a.capture_time_sec).max(0.0),
        _ => 0.0,
    };
    Ok(PhysicsSummary { samples, duration_secs, cut_off })
}

/// Load statics from companion JSON (schema v1 or v2).
pub fn load_statics(rkyv_path: &Path) -> Option<StaticsRecord> {
    let meta = load_sidecar(rkyv_path).ok()?;
    let statics_val = meta.statics.clone()?;
    let bv = meta.binary_file_version.unwrap_or(1);
    let schema = meta
        .statics_record_schema
        .unwrap_or_else(|| meta.infer_statics_schema(bv));
    match schema {
        format_meta::STATICS_RECORD_SCHEMA_V1 => {
            serde_json::from_value::<crate::record::v1::StaticsRecordV1>(statics_val)
                .ok()
                .map(Into::into)
        }
        format_meta::STATICS_RECORD_SCHEMA_V2 => serde_json::from_value(statics_val).ok(),
        _ => None,
    }
}

/// Read physics rkyv → current `PhysicsRecord` (v1 upgraded in memory).
pub fn read_physics(
    path: impl AsRef<Path>,
) -> std::io::Result<(u32, u16, Vec<PhysicsRecord>)> {
    let path = path.as_ref();
    let meta = load_sidecar(path)?;
    let f = File::open(path)?;
    let file_len = f.metadata()?.len();
    let mut reader = BufReader::new(f);
    let header = read_file_header(&mut reader, PHYSICS_MAGIC)?;
    let schema = resolve_physics_schema(&header, &meta)?;
    let mut records = Vec::new();
    while let Some(chunk) = read_chunk(&mut reader, file_len)? {
        records.extend(decode_physics(&chunk, schema)?);
    }
    crate::record::ensure_capture_times(&mut records, header.sample_rate_hz);
    Ok((header.sample_rate_hz, header.binary_version, records))
}

/// Read graphics rkyv → current `GraphicsRecord`.
pub fn read_graphics(
    path: impl AsRef<Path>,
) -> std::io::Result<(u32, u16, Vec<GraphicsRecord>)> {
    let path = path.as_ref();
    let physics_json = companion_json_path(path);
    let meta = if physics_json.is_file() {
        format_meta::read_format_metadata(&physics_json)?
    } else {
        load_sidecar(path)?
    };
    let f = File::open(path)?;
    let file_len = f.metadata()?.len();
    let mut reader = BufReader::new(f);
    let header = read_file_header(&mut reader, GRAPHICS_MAGIC)?;
    let schema = resolve_graphics_schema(&header, &meta)?;
    let mut records = Vec::new();
    while let Some(chunk) = read_chunk(&mut reader, file_len)? {
        match schema {
            GRAPHICS_RECORD_SCHEMA_V1 => {
                let chunk_v1: Vec<GraphicsRecordV1> = deserialize_chunk(&chunk)?;
                records.extend(chunk_v1.into_iter().map(GraphicsRecord::from));
            }
            GRAPHICS_RECORD_SCHEMA_V2 => {
                records.extend(deserialize_chunk::<GraphicsRecord>(&chunk)?);
            }
            other => {
                return Err(invalid(format!("unsupported graphics_record_schema {other}")));
            }
        }
    }
    Ok((header.sample_rate_hz, header.binary_version, records))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format_meta::RKYV_BINARY_VERSION_V1;
    use std::path::PathBuf;

    fn calib_physics() -> PathBuf {
        PathBuf::from("telemetry_raw/acc_physics_1778921308.rkyv")
    }

    fn calib_graphics() -> PathBuf {
        PathBuf::from("telemetry_raw/acc_physics_1778921308.graphics.rkyv")
    }

    #[test]
    fn read_v1_calibration_physics() {
        let path = calib_physics();
        if !path.is_file() {
            eprintln!("skip: {} not found", path.display());
            return;
        }
        let (hz, ver, recs) = read_physics(&path).expect("physics");
        assert_eq!(ver, RKYV_BINARY_VERSION_V1);
        assert!(hz >= 300);
        assert!(recs.len() > 10_000, "expected long run, got {}", recs.len());
    }

    #[test]
    fn read_v1_calibration_graphics() {
        let path = calib_graphics();
        if !path.is_file() {
            eprintln!("skip: {} not found", path.display());
            return;
        }
        let (hz, ver, recs) = read_graphics(&path).expect("graphics");
        assert_eq!(ver, RKYV_BINARY_VERSION_V1);
        assert!(hz >= 50);
        assert!(recs.len() > 1_000, "expected graphics samples, got {}", recs.len());
        assert!(recs[100].car_coordinates_x.abs() > 1.0 || recs[100].car_coordinates_z.abs() > 1.0);
    }

    fn synthetic(name: &str, seconds: f64) -> (crate::test_dir::TestDir, PathBuf) {
        let dir = crate::test_dir::TestDir::new(name);
        let path = dir.path().join("rec.rkyv");
        let statics = crate::record::test_support::statics_record("Alsace", "Fabia", "A", "B", "");
        crate::record::test_support::write_recording(&path, Some(&statics), seconds).unwrap();
        (dir, path)
    }

    #[test]
    fn synthetic_recording_round_trips_and_summary_agrees() {
        let (_dir, path) = synthetic("roundtrip", 5.5);
        let (hz, _, physics) = read_physics(&path).unwrap();
        assert_eq!((hz, physics.len()), (333, 1831));
        assert_eq!(physics[1830].packet_id, 1830);
        let (_, _, graphics) = read_graphics(path.with_extension("graphics.rkyv")).unwrap();
        assert!(graphics.len() > 250);
        assert_eq!(graphics[7].track_status, "damp, \"greasy\"");
        assert_eq!(load_statics(&path).unwrap().track, "Alsace");

        let summary = summarize_physics(&path).unwrap();
        assert_eq!(summary.samples, 1831);
        let full = physics[1830].capture_time_sec - physics[0].capture_time_sec;
        assert!((summary.duration_secs - full).abs() < 1e-9);
    }

    #[test]
    fn older_schemas_summarize_through_packet_ids() {
        // Same bytes as a v2 recording: v2 records, no capture time.
        let dir = crate::test_dir::TestDir::new("v2");
        let path = dir.path().join("old.rkyv");
        let mut bytes = b"ACCR".to_vec();
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(333u32.to_le_bytes());
        bytes.extend([0; 6]);
        for start in [0, 333] {
            let records: Vec<PhysicsRecordDiskV2> = (start..start + 333)
                .map(|i| {
                    let mut r = PhysicsRecordDiskV2::blank();
                    r.packet_id = i;
                    r
                })
                .collect();
            let chunk = rkyv::to_bytes::<_, 1024>(&records).unwrap();
            bytes.extend((chunk.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&chunk);
        }
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_physics(&path).unwrap().2.len(), 666);
        let summary = summarize_physics(&path).unwrap();
        assert_eq!(summary.samples, 666);
        assert!((summary.duration_secs - 665.0 / 333.0).abs() < 1e-9);
    }

    #[test]
    fn a_cut_off_recording_keeps_its_complete_chunks() {
        let (_dir, path) = synthetic("cut_off", 5.0);
        let good = std::fs::read(&path).unwrap();
        let all = read_physics(&path).unwrap().2.len();
        std::fs::write(&path, &good[..good.len() - 10]).unwrap();
        let kept = read_physics(&path).unwrap().2.len();
        assert!(kept > 0 && kept < all, "{kept} of {all}");
        assert_eq!(summarize_physics(&path).unwrap().samples, kept as u64);
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let (_dir, path) = synthetic("damaged", 2.5);
        let good = std::fs::read(&path).unwrap();
        let mut seed = 12345u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as usize
        };
        for round in 0..200 {
            let mut bad = good.clone();
            if round % 3 == 0 {
                bad.truncate(next() % good.len());
            }
            for _ in 0..8 {
                if !bad.is_empty() {
                    let at = next() % bad.len().min(if round % 2 == 0 { 64 } else { usize::MAX });
                    bad[at] = next() as u8;
                }
            }
            std::fs::write(&path, &bad).unwrap();
            let _ = read_physics(&path);
            let _ = summarize_physics(&path);
            let _ = read_graphics(&path);
        }
        // Length prefix far beyond the file.
        let mut bad = good.clone();
        bad[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&path, &bad).unwrap();
        assert!(read_physics(&path).is_err());
        assert_eq!(summarize_physics(&path).unwrap().samples, 0);
        // Nothing was written: empty, not damaged. There is still nothing to export.
        std::fs::write(&path, b"").unwrap();
        let summary = summarize_physics(&path).unwrap();
        assert!(summary.samples == 0 && !summary.cut_off);
        assert!(read_physics(&path).is_err());
        std::fs::write(&path, &good[..8]).unwrap();
        assert!(summarize_physics(&path).is_err());
    }

    #[test]
    fn a_sidecar_with_the_wrong_schema_is_an_error() {
        let (_dir, path) = synthetic("wrong_schema", 1.5);
        let json = path.with_extension("json");
        let text = std::fs::read_to_string(&json).unwrap();
        std::fs::write(&json, text.replace("\"physics_record_schema\": 3", "\"physics_record_schema\": 1")).unwrap();
        assert!(read_physics(&path).is_err());
    }

    #[test]
    fn sidecar_resolves_v1_schema() {
        let path = calib_physics();
        if !path.is_file() {
            return;
        }
        let meta = load_sidecar(&path).unwrap();
        assert_eq!(
            meta.infer_physics_schema(RKYV_BINARY_VERSION_V1),
            PHYSICS_RECORD_SCHEMA_V1
        );
    }
}
