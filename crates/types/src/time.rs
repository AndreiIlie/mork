//! Shared UTC civil-date conversions (Howard Hinnant's algorithm).

/// Days since 1970-01-01 UTC for a proleptic Gregorian `(year, month, day)`.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let within = year.rem_euclid(400);
    let doy = (153 * (month + if month <= 2 { 9 } else { -3 }) + 2) / 5 + day - 1;
    era * 146_097 + within * 365 + within / 4 - within / 100 + doy - 719_468
}

/// Proleptic Gregorian `(year, month, day)` UTC from days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, u32::try_from(m).unwrap_or(0), u32::try_from(d).unwrap_or(0))
}

/// UTC civil `(year, month, day, hour, minute, second)` from epoch milliseconds.
pub fn civil_from_ms(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let as_u32 = |v: i64| u32::try_from(v).unwrap_or(0);
    (y, m, d, as_u32(rem / 3600), as_u32(rem % 3600 / 60), as_u32(rem % 60))
}
