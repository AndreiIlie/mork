//! Names the engine makes from state: a job's id (1.4.2).

use mork_types::{AgentKey, JobId};

pub use mork_types::time::civil_from_ms;

/// `<yyyymmdd-hhmmss>-<owner>-<4 hex>`, the owner's `/` made `-`.
pub fn job_id(now_ms: i64, owner: &AgentKey, salt: u16) -> JobId {
    let (y, mo, d, h, mi, s) = civil_from_ms(now_ms);
    let owner = owner.as_str().replace('/', "-");
    JobId::new(format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}-{owner}-{salt:04x}"))
}

/// An RFC 3339 instant in epoch milliseconds, also accepting the space separator in provider reports.
pub fn rfc3339_ms(text: &str) -> Option<i64> {
    let n = |range| digits(text.get(range)?);
    let bytes = text.as_bytes();
    let separators = [(4, b'-'), (7, b'-'), (13, b':'), (16, b':')];
    if !separators.iter().all(|(i, c)| bytes.get(*i) == Some(c)) || !matches!(bytes.get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    let (year, month, day) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let days = mork_types::time::days_from_civil(year, month, day);
    let (y, m, d, ..) = civil_from_ms(days * 86_400_000);
    if (y, i64::from(m), i64::from(d)) != (year, month, day) {
        return None;
    }
    let (hour, minute, second) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let tail = text.get(19..)?;
    let (fraction, zone) = tail.split_at(tail.find(['Z', 'z', '+', '-'])?);
    let millis = if fraction.is_empty() { 0 } else { fraction_ms(fraction.strip_prefix('.')?)? };
    let seconds = (days * 24 + hour) * 3600 + (minute - offset_minutes(zone)?) * 60 + second;
    Some(seconds * 1000 + millis)
}

fn digits(text: &str) -> Option<i64> {
    text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok())?
}

fn fraction_ms(fraction: &str) -> Option<i64> {
    if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(fraction.bytes().chain([b'0'; 2]).take(3).fold(0, |v, b| v * 10 + i64::from(b - b'0')))
}

fn offset_minutes(zone: &str) -> Option<i64> {
    if zone.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let [sign @ (b'+' | b'-'), _, _, b':', _, _] = zone.as_bytes() else { return None };
    let (hour, minute) = (digits(zone.get(1..3)?)?, digits(zone.get(4..6)?)?);
    let total = hour * 60 + minute;
    (hour <= 23 && minute <= 59).then_some(if *sign == b'+' { total } else { -total })
}
