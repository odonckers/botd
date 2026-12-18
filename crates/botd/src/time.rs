//! How the command line writes an instant or a span, so each reads the same
//! wherever it prints.

use std::time::Duration;

use botd_client::protocol::ActivityTime;

/// A time as `2026-06-01 12:00:01`, in UTC, from milliseconds since the
/// epoch.
pub(crate) fn utc(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days since 1970-01-01 to a calendar date, by Howard Hinnant's method.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// An instant as `2026-06-01 12:00:01.234`, in UTC, from the server's RFC
/// 3339 text. Text of another shape is kept as it is.
pub(crate) fn clock(at: &ActivityTime) -> String {
    let at = at.as_str();
    let Some((date, rest)) = at.split_once('T') else {
        return at.to_owned();
    };
    let time = rest.split(['+', 'Z']).next().unwrap_or(rest);
    let (whole, fraction) = time.split_once('.').unwrap_or((time, ""));
    let millis: String = fraction.chars().chain("000".chars()).take(3).collect();
    format!("{date} {whole}.{millis}")
}

/// A span's length as its largest two units, such as `250ms`, `1.25s`,
/// `2m03s` or `1h05m`.
pub(crate) fn length(ms: f64) -> String {
    let ms = ms.max(0.0);
    if ms < 1000.0 {
        return format!("{ms:.0}ms");
    }
    let seconds = ms / 1000.0;
    if seconds < 60.0 {
        return format!("{seconds:.2}s");
    }
    let whole = Duration::try_from_secs_f64(seconds).map_or(0, |d| d.as_secs());
    if whole < 3600 {
        return format!("{}m{:02}s", whole / 60, whole % 60);
    }
    format!("{}h{:02}m", whole / 3600, whole % 3600 / 60)
}

/// A duration in milliseconds as its largest whole unit, such as `3h`.
pub(crate) fn age(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_in_utc_to_the_second() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_800_000_000_999), "2027-01-15 08:00:00");
        // A leap day, and the second before a year ends.
        assert_eq!(utc(1_709_164_800_000), "2024-02-29 00:00:00");
        assert_eq!(utc(1_735_689_599_000), "2024-12-31 23:59:59");
        assert_eq!(utc(-1000), "1969-12-31 23:59:59");
    }

    #[test]
    fn a_time_reads_to_the_millisecond_in_utc() {
        let clock = |text: &str| clock(&ActivityTime::parse(text).unwrap());
        assert_eq!(
            clock("2026-06-01T12:00:01.234567+00:00"),
            "2026-06-01 12:00:01.234"
        );
        assert_eq!(
            clock("2026-06-01T12:00:01.5+00:00"),
            "2026-06-01 12:00:01.500"
        );
        assert_eq!(clock("2026-06-01T12:00:01Z"), "2026-06-01 12:00:01.000");
        assert_eq!(clock("2026-06-01"), "2026-06-01");
    }

    #[test]
    fn a_length_uses_its_largest_units() {
        assert_eq!(length(0.4), "0ms");
        assert_eq!(length(250.0), "250ms");
        assert_eq!(length(1250.0), "1.25s");
        assert_eq!(length(123_000.0), "2m03s");
        assert_eq!(length(3_900_000.0), "1h05m");
        assert_eq!(length(-5.0), "0ms");
    }

    #[test]
    fn an_age_is_its_largest_whole_unit() {
        assert_eq!(age(-5), "0s");
        assert_eq!(age(59_999), "59s");
        assert_eq!(age(60_000), "1m");
        assert_eq!(age(7_200_000), "2h");
        assert_eq!(age(172_800_000), "2d");
    }
}
