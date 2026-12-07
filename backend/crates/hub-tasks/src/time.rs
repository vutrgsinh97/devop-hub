//! The few time conversions the sources need. Times are milliseconds since the Unix
//! epoch, as everywhere in devops-hub.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// `2026-12-07T08:30:00Z`: what both APIs accept in a filter.
pub(crate) fn format_utc(ms: u64) -> String {
    let seconds = ms / 1000;
    let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// An RFC 3339 time with `Z` or an offset; `None` for anything else or before 1970.
pub(crate) fn parse_rfc3339(text: &str) -> Option<u64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);

    let zone_at = time.find(['Z', '+', '-'])?;
    let (clock, zone) = time.split_at(zone_at);
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = clock.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);

    let offset = if zone == "Z" {
        0
    } else {
        let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
        let value: i64 = digits.parse().ok()?;
        let minutes = value / 100 * 60 + value % 100;
        if zone.starts_with('-') {
            -minutes
        } else {
            minutes
        }
    };
    // Digits beyond milliseconds are dropped.
    let millis: i64 = format!("{fraction:0<3}").get(..3)?.parse().ok()?;
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + (minute - offset) * 60 + second;
    u64::try_from(seconds * 1000 + millis).ok()
}

// Howard Hinnant's algorithms for the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted = (month + 9) % 12;
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_convert_both_ways_with_offsets_and_fractions() {
        let ms = 1_709_210_096_000; // 2024-02-29, a leap day
        assert_eq!(format_utc(ms), "2024-02-29T12:34:56Z");
        assert_eq!(parse_rfc3339("2024-02-29T12:34:56Z"), Some(ms));
        assert_eq!(
            parse_rfc3339("2024-02-29T19:34:56.250+07:00"),
            Some(ms + 250)
        );
        assert_eq!(parse_rfc3339("2024-02-29T07:04:56.5-0530"), Some(ms + 500));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        for wrong in ["", "2024-02-29", "2024-02-29T12:34:56", "yesterdayTZ"] {
            assert_eq!(parse_rfc3339(wrong), None, "{wrong:?}");
        }
    }
}
