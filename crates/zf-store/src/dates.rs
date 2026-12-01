// SPDX-License-Identifier: AGPL-3.0-or-later
//! Calendar helpers and the date fallback for logs without GPS time.
//!
//! A flight controller without GPS has no clock, so neither the log nor its file time says when
//! the flight happened. People commonly keep such logs in folders named by date; that name is
//! the next best source.

use std::path::Path;

/// Where a flight's start time came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartSource {
    /// GPS time in the log. Exact.
    Gps,
    /// A date given by the user at import.
    User,
    /// A date found in the file's path. Day only.
    Path,
}

impl StartSource {
    pub fn as_str(self) -> &'static str {
        match self {
            StartSource::Gps => "gps",
            StartSource::User => "user",
            StartSource::Path => "path",
        }
    }
}

/// Days since 1970-01-01 of a calendar date (proleptic Gregorian), after Howard Hinnant.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// Unix microseconds of a UTC date and time, or `None` when it is not a real date.
fn unix_us(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> Option<i64> {
    let valid = (1980..=2100).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day)
        && (0..24).contains(&hour)
        && (0..60).contains(&minute);
    valid.then(|| {
        (days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60) * 1_000_000
    })
}

/// Calendar year of a Unix timestamp in seconds.
pub(crate) fn year_of_unix(seconds: i64) -> i64 {
    let z = seconds.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(month <= 2)
}

/// Reads `YYYY-MM-DD` at the start of `text` (also with `_` or `.` as separator).
fn leading_date(text: &str) -> Option<(i64, i64, i64)> {
    let b = text.as_bytes();
    if b.len() < 10 || !matches!(b[4], b'-' | b'_' | b'.') || b[7] != b[4] {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = &text.get(range)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    Some((number(0..4)?, number(5..7)?, number(8..10)?))
}

/// Parses a date the user typed: `YYYY-MM-DD`, optionally followed by `HH:MM` after a space or
/// `T`. The time is taken as UTC. Returns Unix microseconds.
pub fn parse_user_date(text: &str) -> Option<i64> {
    let text = text.trim();
    let (y, m, d) = leading_date(text)?;
    let rest = text[10..].trim_start_matches(['T', ' ']);
    if rest.is_empty() {
        return unix_us(y, m, d, 0, 0);
    }
    let (hour, minute) = rest.split_once(':')?;
    let minute = minute.split(':').next()?; // seconds, if given, are ignored
    unix_us(y, m, d, hour.parse().ok()?, minute.parse().ok()?)
}

/// Parses a UTC timestamp as cameras write it into video files: `2026-11-29T12:59:27.000000Z`.
/// Returns Unix microseconds. Timestamps with another zone than `Z` are not accepted; a zero
/// date, which some cameras write when their clock was never set, is not either.
pub fn parse_rfc3339_utc(text: &str) -> Option<i64> {
    let text = text.trim();
    let (y, m, d) = leading_date(text)?;
    let time = text
        .get(10..)?
        .strip_prefix(['T', ' '])?
        .strip_suffix('Z')?;
    let (clock, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut parts = clock.split(':');
    let (hour, minute, second) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let second: i64 = second.parse().ok().filter(|s| (0..=60).contains(s))?;
    let micros: i64 = format!("{fraction:0<6}").get(..6)?.parse().ok()?;
    let base = unix_us(y, m, d, hour.parse().ok()?, minute.parse().ok()?)?;
    Some(base + second * 1_000_000 + micros)
}

/// Looks for a date in the file name, then in each folder name from the nearest one upwards.
/// A name counts when it starts with a date or contains one after a separator, as in
/// `2026-11-29`, `2026-11-29 beach` or `flights_2026-11-29`. Returns Unix microseconds of that
/// day's midnight.
pub fn date_from_path(path: &Path) -> Option<i64> {
    path.ancestors()
        .filter_map(|p| p.file_name())
        .find_map(|name| {
            let name = name.to_string_lossy();
            (0..name.len())
                .filter(|&i| name.is_char_boundary(i))
                .filter(|&i| i == 0 || !name.as_bytes()[i - 1].is_ascii_digit())
                .find_map(|i| {
                    let (y, m, d) = leading_date(&name[i..])?;
                    // Not a date when more digits follow, as in a serial number.
                    let after = name.as_bytes().get(i + 10);
                    if after.is_some_and(|c| c.is_ascii_digit()) {
                        return None;
                    }
                    unix_us(y, m, d, 0, 0)
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_US: i64 = 86_400_000_000;

    #[test]
    fn year_from_unix_time() {
        assert_eq!(year_of_unix(0), 1970);
        assert_eq!(year_of_unix(1_764_235_982), 2025);
        assert_eq!(year_of_unix(1_735_689_599), 2024); // 2024-12-31 23:59:59
        assert_eq!(year_of_unix(1_735_689_600), 2025);
        assert_eq!(year_of_unix(951_782_400), 2000); // 2000-02-29
    }

    #[test]
    fn dates_convert_to_unix_time() {
        assert_eq!(unix_us(1980, 1, 1, 0, 0), Some(315_532_800_000_000));
        assert_eq!(unix_us(2026, 11, 29, 0, 0), Some(1_795_910_400_000_000));
        assert_eq!(
            unix_us(2024, 2, 29, 0, 0).map(|us| year_of_unix(us / 1_000_000)),
            Some(2024)
        );
        assert_eq!(unix_us(2026, 2, 29, 0, 0), None);
        assert_eq!(unix_us(2026, 13, 1, 0, 0), None);
    }

    #[test]
    fn finds_the_date_in_a_path() {
        let day = unix_us(2026, 11, 29, 0, 0);
        assert_eq!(
            date_from_path(Path::new("/logs/BFQ-LR4/2026-11-29/00000083.BIN")),
            day
        );
        assert_eq!(
            date_from_path(Path::new("/logs/2026-11-29 beach/sub/83.BIN")),
            day
        );
        assert_eq!(
            date_from_path(Path::new("/logs/flights_2026_11_29/83.BIN")),
            day
        );
        assert_eq!(date_from_path(Path::new("/logs/2026-11-29_83.BIN")), day);
        // The nearest name wins.
        assert_eq!(
            date_from_path(Path::new("/2025-01-01/2026-11-29/83.BIN")),
            day
        );
        // Not dates.
        assert_eq!(
            date_from_path(Path::new("/logs/BFQ-LR4/00000083.BIN")),
            None
        );
        assert_eq!(date_from_path(Path::new("/logs/2026-13-40/83.BIN")), None);
        assert_eq!(date_from_path(Path::new("/logs/12026-11-29/83.BIN")), None);
        assert_eq!(date_from_path(Path::new("/logs/2026-11-291/83.BIN")), None);
    }

    #[test]
    fn parses_camera_timestamps() {
        let base = unix_us(2026, 11, 29, 12, 59).unwrap();
        assert_eq!(
            parse_rfc3339_utc("2026-11-29T12:59:27.000000Z"),
            Some(base + 27_000_000)
        );
        assert_eq!(
            parse_rfc3339_utc("2026-11-29T12:59:27Z"),
            Some(base + 27_000_000)
        );
        assert_eq!(
            parse_rfc3339_utc("2026-11-29T12:59:27.5Z"),
            Some(base + 27_500_000)
        );
        assert_eq!(parse_rfc3339_utc("2026-11-29T12:59:27+01:00"), None);
        assert_eq!(parse_rfc3339_utc("1904-01-01T00:00:00.000000Z"), None);
        assert_eq!(parse_rfc3339_utc("2026-11-29"), None);
    }

    #[test]
    fn parses_what_a_user_types() {
        let day = unix_us(2026, 11, 29, 0, 0).unwrap();
        assert_eq!(parse_user_date("2026-11-29"), Some(day));
        assert_eq!(
            parse_user_date(" 2026-11-29 14:30 "),
            Some(day + (14 * 60 + 30) * 60_000_000)
        );
        assert_eq!(
            parse_user_date("2026-11-29T14:30:59"),
            Some(day + (14 * 60 + 30) * 60_000_000)
        );
        assert_eq!(parse_user_date("2026-11-30"), Some(day + DAY_US));
        assert_eq!(parse_user_date("29.11.2026"), None);
        assert_eq!(parse_user_date("2026-11-29 25:00"), None);
        assert_eq!(parse_user_date("yesterday"), None);
    }
}
