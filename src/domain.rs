use std::fmt;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::generated::catalog::MediaKind;

/// A calendar date without a timezone, as recorded by the camera or derived
/// from the file modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl CaptureDate {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
            return None;
        }
        let max_day = days_in_month(year, month);
        if day > max_day {
            return None;
        }
        Some(Self { year, month, day })
    }
}

impl fmt::Display for CaptureDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// One supported image discovered on the card, with the metadata needed by
/// the layout and transfer planner.
#[derive(Debug, Clone)]
pub struct MediaFile {
    pub source_path: PathBuf,
    /// Path relative to the card root, used for deterministic ordering and display.
    pub relative_source: PathBuf,
    pub file_name: String,
    pub size: u64,
    pub modified: SystemTime,
    pub kind: MediaKind,
    pub camera: String,
    pub capture_date: CaptureDate,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_calendar_dates() {
        assert!(CaptureDate::new(2026, 12, 17).is_some());
        assert!(CaptureDate::new(2024, 2, 29).is_some());
        assert!(CaptureDate::new(2025, 2, 29).is_none());
        assert!(CaptureDate::new(2026, 13, 1).is_none());
        assert!(CaptureDate::new(0, 1, 1).is_none());
        assert!(CaptureDate::new(2026, 4, 31).is_none());
    }

    #[test]
    fn formats_dates_as_iso() {
        let date = CaptureDate::new(2026, 2, 3).unwrap();
        assert_eq!(date.to_string(), "2026-02-03");
    }
}
