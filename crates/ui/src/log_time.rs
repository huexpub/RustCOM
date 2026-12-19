//! Log timestamp formatting and column sizing. Times are display-only; raw capture data is unchanged.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// `YY/MM/DD HH:MM:SS.mmm` (including the date/time separator and decimal point).
pub(super) const WALL_TIME_CHARS: usize = 21;
/// Relative timestamps reserve six second digits: `999999.999` (about 11.57 days).
pub(super) const ELAPSED_SECOND_DIGITS: usize = 6;
/// Consolas at the 12 px timestamp style advances ~6.6 logical px per glyph; use 7 px for safety.
const MONO_CHAR_PX: f32 = 7.0;
const COLUMN_PAD_PX: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TimeMode {
    /// Seconds and milliseconds since capture start, e.g. `0045.999`.
    #[default]
    Elapsed,
    /// Local wall clock to millisecond precision, e.g. `26/12/19 19:30:41.111`.
    Wall,
}

impl TimeMode {
    pub(super) fn column_chars(self, latest_elapsed: Duration) -> usize {
        match self {
            Self::Elapsed => elapsed_chars(latest_elapsed),
            Self::Wall => WALL_TIME_CHARS,
        }
    }

    pub(super) fn column_width(self, latest_elapsed: Duration) -> Pixels {
        column_width(self.column_chars(latest_elapsed))
    }
}

fn decimal_digits(value: u128) -> usize {
    value
        .checked_ilog10()
        .map_or(1, |digits| digits as usize + 1)
}

pub(super) fn elapsed_chars(elapsed: Duration) -> usize {
    decimal_digits(elapsed.as_millis() / 1000).max(ELAPSED_SECOND_DIGITS) + 4 // decimal point and three millisecond digits
}

pub(super) fn column_width(chars: usize) -> Pixels {
    px((chars as f32 * MONO_CHAR_PX).ceil() + COLUMN_PAD_PX)
}

pub(super) fn format_elapsed(elapsed: Duration) -> String {
    let millis = elapsed.as_millis();
    format!("{:06}.{:03}", millis / 1000, millis % 1000)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WallClock {
    pub(super) year: i32,
    pub(super) month: u8,
    pub(super) day: u8,
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) second: u8,
    pub(super) millisecond: u16,
}

pub(super) fn format_wall(parts: WallClock) -> String {
    format!(
        "{:02}/{:02}/{:02} {:02}:{:02}:{:02}.{:03}",
        parts.year.rem_euclid(100),
        parts.month,
        parts.day,
        parts.hour,
        parts.minute,
        parts.second,
        parts.millisecond
    )
}

#[cfg(windows)]
pub(super) fn local_wall_clock(timestamp: SystemTime) -> WallClock {
    use std::mem::zeroed;
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };

    const WINDOWS_TO_UNIX_SECONDS: u64 = 11_644_473_600;
    let since_epoch = timestamp.duration_since(UNIX_EPOCH).unwrap_or_default();
    let intervals = since_epoch
        .as_secs()
        .saturating_add(WINDOWS_TO_UNIX_SECONDS)
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(since_epoch.subsec_nanos()) / 100);
    let file_time = FILETIME {
        dwLowDateTime: intervals as u32,
        dwHighDateTime: (intervals >> 32) as u32,
    };
    // SAFETY: both output structures are initialized zero and written by Win32.
    let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = unsafe { (zeroed(), zeroed()) };
    // SAFETY: `file_time` is a valid FILETIME and `utc` is writable.
    let utc_ok = unsafe { FileTimeToSystemTime(&file_time, &mut utc) } != 0;
    // SAFETY: a null timezone uses the current system timezone; both inputs are valid.
    let local_ok = utc_ok
        && unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } != 0;
    let selected = if local_ok { local } else { utc };
    WallClock {
        year: i32::from(selected.wYear),
        month: selected.wMonth as u8,
        day: selected.wDay as u8,
        hour: selected.wHour as u8,
        minute: selected.wMinute as u8,
        second: selected.wSecond as u8,
        millisecond: selected.wMilliseconds,
    }
}

#[cfg(not(windows))]
pub(super) fn local_wall_clock(timestamp: SystemTime) -> WallClock {
    // Non-Windows builds fall back to UTC. The desktop product currently targets Windows.
    let since_epoch = timestamp.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since_epoch.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    WallClock {
        year: year as i32,
        month: month as u8,
        day: day as u8,
        hour: (of_day / 3600) as u8,
        minute: ((of_day % 3600) / 60) as u8,
        second: (of_day % 60) as u8,
        millisecond: (since_epoch.subsec_nanos() / 1_000_000) as u16,
    }
}

pub(super) fn format_wall_time(timestamp: SystemTime) -> String {
    format_wall(local_wall_clock(timestamp))
}

pub(super) fn format_time(mode: TimeMode, elapsed: Duration, timestamp: SystemTime) -> String {
    match mode {
        TimeMode::Elapsed => format_elapsed(elapsed),
        TimeMode::Wall => format_wall_time(timestamp),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TimeMode, WALL_TIME_CHARS, WallClock, elapsed_chars, format_elapsed, format_wall,
        format_wall_time,
    };
    use gpui::px;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn elapsed_spans_six_digits_and_grows_automatically() {
        assert_eq!(format_elapsed(Duration::ZERO), "000000.000");
        assert_eq!(format_elapsed(Duration::from_millis(45_999)), "000045.999");
        assert_eq!(
            format_elapsed(Duration::from_millis(999_999_999)),
            "999999.999"
        );
        let long = Duration::from_secs(1_000_000);
        assert_eq!(format_elapsed(long), "1000000.000");
        assert_eq!(elapsed_chars(Duration::ZERO), 10);
        assert_eq!(elapsed_chars(Duration::from_millis(999_999_999)), 10);
        assert_eq!(elapsed_chars(long), 11);
        assert!(
            TimeMode::Elapsed.column_width(long) > TimeMode::Elapsed.column_width(Duration::ZERO)
        );
    }

    #[test]
    fn wall_format_matches_example_and_has_fixed_length() {
        let parts = WallClock {
            year: 2026,
            month: 12,
            day: 19,
            hour: 19,
            minute: 30,
            second: 41,
            millisecond: 111,
        };
        let text = format_wall(parts);
        assert_eq!(text, "26/12/19 19:30:41.111");
        assert_eq!(text.len(), WALL_TIME_CHARS);
        let century = format_wall(WallClock {
            year: 2100,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
            millisecond: 6,
        });
        assert_eq!(century, "00/01/02 03:04:05.006");
        assert_eq!(century.len(), WALL_TIME_CHARS);
    }

    #[test]
    fn widths_cover_content_and_wall_is_wider_than_elapsed() {
        let elapsed = TimeMode::Elapsed.column_width(Duration::from_secs(45));
        let wall = TimeMode::Wall.column_width(Duration::from_secs(45));
        assert_eq!(TimeMode::Elapsed.column_chars(Duration::from_secs(45)), 10);
        assert_eq!(TimeMode::Wall.column_chars(Duration::from_secs(45)), 21);
        assert!(elapsed >= px(70.));
        assert!(wall >= px(147.));
        assert!(wall > elapsed);
    }

    #[test]
    fn wall_time_uses_21_character_display_for_system_time() {
        let formatted = format_wall_time(UNIX_EPOCH);
        assert_eq!(formatted.len(), WALL_TIME_CHARS);
        assert_eq!(formatted.as_bytes()[2], b'/');
        assert_eq!(formatted.as_bytes()[5], b'/');
        assert_eq!(formatted.as_bytes()[8], b' ');
        assert_eq!(formatted.as_bytes()[11], b':');
        assert_eq!(formatted.as_bytes()[14], b':');
        assert_eq!(formatted.as_bytes()[17], b'.');
        assert!(
            formatted
                .bytes()
                .enumerate()
                .all(|(index, byte)| match index {
                    2 | 5 => byte == b'/',
                    8 => byte == b' ',
                    11 | 14 => byte == b':',
                    17 => byte == b'.',
                    _ => byte.is_ascii_digit(),
                })
        );
    }
}
