use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::SystemTime;

use chrono::Datelike;
use exif::{Exif, In, Reader, Tag, Value};

use crate::domain::CaptureDate;
use crate::generated::metadata::{MetadataFacts, resolve_camera, resolve_capture_date};

/// Camera label and capture date ready for layout planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedMetadata {
    pub camera: String,
    pub capture_date: CaptureDate,
}

/// Reads EXIF facts from `path`, applies the generated resolution policy and
/// falls back to the file modification time and `Unknown Camera`.
///
/// Metadata failures never fail the scan.
pub fn extract_metadata(path: &Path, modified: SystemTime) -> ExtractedMetadata {
    let facts = read_facts(path, modified);
    let camera = resolve_camera(&facts);
    let capture_date = resolve_capture_date(&facts)
        .or_else(|| date_from_system_time(modified))
        .unwrap_or(CaptureDate {
            year: 1970,
            month: 1,
            day: 1,
        });
    ExtractedMetadata {
        camera,
        capture_date,
    }
}

/// Gathers raw facts for the generated metadata policy.
pub fn read_facts(path: &Path, modified: SystemTime) -> MetadataFacts {
    let mut facts = MetadataFacts {
        file_modified: date_from_system_time(modified),
        ..MetadataFacts::default()
    };

    let Some(exif) = read_exif(path) else {
        return facts;
    };

    facts.make = ascii_value(&exif, Tag::Make);
    facts.model = ascii_value(&exif, Tag::Model);
    facts.date_time_original = exif_date(&exif, Tag::DateTimeOriginal);
    facts.create_date = exif_date(&exif, Tag::DateTimeDigitized);
    facts.modify_date = exif_date(&exif, Tag::DateTime);
    facts
}

fn read_exif(path: &Path) -> Option<Exif> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    Reader::new().read_from_container(&mut reader).ok()
}

fn ascii_value(exif: &Exif, tag: Tag) -> Option<String> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let raw = match &field.value {
        Value::Ascii(values) => values
            .first()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .unwrap_or_default(),
        _ => field.display_value().to_string(),
    };
    let cleaned = raw
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string();
    if cleaned.is_empty() { None } else { Some(cleaned) }
}

fn exif_date(exif: &Exif, tag: Tag) -> Option<CaptureDate> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    match &field.value {
        Value::Ascii(values) => {
            let bytes = values.first()?;
            let text = String::from_utf8_lossy(bytes);
            let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            parse_exif_date(trimmed)
        }
        _ => parse_exif_date(&field.display_value().to_string()),
    }
}

/// Parses the leading calendar date of an EXIF timestamp such as
/// `2026:12:17 22:15:25`. Both `:` and `-` date separators are accepted.
pub fn parse_exif_date(text: &str) -> Option<CaptureDate> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let separator = bytes[4];
    if !(separator == b':' || separator == b'-') || bytes[7] != separator {
        return None;
    }
    let year = digits(&bytes[0..4])? as i32;
    let month = digits(&bytes[5..7])? as u8;
    let day = digits(&bytes[8..10])? as u8;
    CaptureDate::new(year, month, day)
}

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0u32;
    for byte in bytes {
        value = value * 10 + u32::from(byte - b'0');
    }
    Some(value)
}

/// Converts a filesystem timestamp to a calendar date in the local timezone.
pub fn date_from_system_time(time: SystemTime) -> Option<CaptureDate> {
    let datetime: chrono::DateTime<chrono::Local> = time.into();
    let date = datetime.date_naive();
    CaptureDate::new(date.year(), date.month() as u8, date.day() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn parses_exif_timestamps() {
        assert_eq!(
            parse_exif_date("2026:12:17 22:15:25"),
            CaptureDate::new(2026, 12, 17)
        );
        assert_eq!(
            parse_exif_date("2026-12-17"),
            CaptureDate::new(2026, 12, 17)
        );
        assert_eq!(parse_exif_date("0000:00:00 00:00:00"), None);
        assert_eq!(parse_exif_date("not a date"), None);
        assert_eq!(parse_exif_date("2026:02:30 10:00:00"), None);
    }

    #[test]
    fn reads_exif_facts_and_resolves_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sony.jpg");
        fs::write(&path, include_bytes!("../tests/fixtures/sony_exif.jpg")).unwrap();
        let modified = UNIX_EPOCH + Duration::from_secs(1_780_000_000);

        let facts = read_facts(&path, modified);
        assert_eq!(facts.make.as_deref(), Some("SONY"));
        assert_eq!(facts.model.as_deref(), Some("ILCE-7C"));
        assert_eq!(facts.date_time_original, CaptureDate::new(2026, 12, 17));
        assert_eq!(facts.create_date, CaptureDate::new(2026, 12, 16));
        assert_eq!(facts.modify_date, CaptureDate::new(2026, 12, 15));
        assert_eq!(facts.file_modified, date_from_system_time(modified));

        let metadata = extract_metadata(&path, modified);
        assert_eq!(metadata.camera, "SONY ILCE-7C");
        assert_eq!(metadata.capture_date, CaptureDate::new(2026, 12, 17).unwrap());
    }

    #[test]
    fn missing_exif_falls_back_to_mtime_and_unknown_camera() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.jpg");
        fs::write(&path, b"not really a jpeg").unwrap();
        let modified = UNIX_EPOCH + Duration::from_secs(1_780_000_000);

        let facts = read_facts(&path, modified);
        assert!(facts.make.is_none());
        assert!(facts.model.is_none());
        assert_eq!(facts.file_modified, date_from_system_time(modified));

        let metadata = extract_metadata(&path, modified);
        assert_eq!(metadata.camera, "Unknown Camera");
        assert_eq!(metadata.capture_date, date_from_system_time(modified).unwrap());
    }

    #[test]
    fn converts_system_time_directly() {
        let time = UNIX_EPOCH + Duration::from_secs(1_780_000_000);
        let date = date_from_system_time(time).unwrap();
        assert!(CaptureDate::new(date.year, date.month, date.day).is_some());
    }
}
