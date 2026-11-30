//! Bounded text extraction and UTC formatting for diagnoses.
use super::*;

pub(super) fn bounded(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty()).then(|| value.chars().take(MAX_MESSAGE_CHARS).collect())
}

pub(super) fn scalar_string(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Number(number) => Some(number.clone()),
        _ => None,
    }
}

pub(super) fn window_scope(text: &str) -> Option<String> {
    [
        ("weekly/monthly", "weekly/monthly"),
        ("weekly (7-day)", "weekly"),
        ("7-day", "weekly"),
        ("5-hour", "5-hour window"),
        ("weekly", "weekly"),
        ("monthly", "monthly"),
        ("daily", "daily"),
    ]
    .iter()
    .find(|(needle, _)| text.contains(needle))
    .map(|(_, label)| (*label).to_string())
}

/// The clause after `marker`, up to the sentence end. Used for provider
/// wall-clock strings that have no machine form.
pub(super) fn after_marker(message: Option<&str>, marker: &str) -> Option<String> {
    let message = message?;
    let start = message.to_ascii_lowercase().find(marker)? + marker.len();
    let tail = message.get(start..)?.trim();
    let value = tail.split(['.', ',', ';']).next().unwrap_or(tail).trim();
    (!value.is_empty()).then(|| value.chars().take(64).collect())
}

pub(super) fn first_url(message: Option<&str>) -> Option<String> {
    let message = message?;
    let start = message.find("https://")?;
    let url = message[start..]
        .chars()
        .take_while(|character| !character.is_whitespace())
        .collect::<String>();
    let url = url.trim_end_matches(['.', ',', ')']).to_string();
    (!url.is_empty()).then_some(url)
}

/// Epoch seconds -> `2026-09-19 08:14 UTC`, the inverse of the calendar walk in
/// `failure.rs`, so a deadline prints as a date instead of a bare integer.
pub(super) fn format_utc(timestamp: u64) -> String {
    let mut days = timestamp / 86_400;
    let seconds = timestamp % 86_400;
    let mut year = 1970_i32;
    loop {
        let length = if crate::routing::failure::leap_year(year) {
            366
        } else {
            365
        };
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let mut month = 1_u32;
    while month < 12 {
        let length = crate::routing::failure::days_in_month(year, month) as u64;
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{:02} {:02}:{:02} UTC",
        days + 1,
        seconds / 3_600,
        (seconds % 3_600) / 60
    )
}

/// `2026-09-17 15:56:16` (or with a `T`) read in a zone `offset` seconds from
/// UTC. Used only for provider stamps that carry no timezone at all; a stamp
/// that names its zone never reaches here.
pub(super) fn naive_local_timestamp(value: &str, offset: i64) -> Option<u64> {
    let value = value.trim();
    let (date, time) = value.split_once([' ', 'T'])?;
    let mut date = date.split('-');
    let year = date.next()?.parse::<i32>().ok()?;
    let month = date.next()?.parse::<u32>().ok()?;
    let day = date.next()?.parse::<u32>().ok()?;
    if date.next().is_some() {
        return None;
    }
    let mut time = time.trim().split(':');
    let hour = time.next()?.parse::<u32>().ok()?;
    let minute = time.next()?.parse::<u32>().ok()?;
    let second = time.next().unwrap_or("0").split('.').next()?;
    let second = second.parse::<u32>().ok()?;
    if time.next().is_some() {
        return None;
    }
    let local = crate::routing::failure::unix_timestamp(year, month, day, hour, minute, second)?;
    local.checked_sub(offset as u64).or_else(|| {
        // West of UTC: the local instant is later than the same clock in UTC.
        (offset < 0).then(|| local.saturating_add(offset.unsigned_abs()))
    })
}
