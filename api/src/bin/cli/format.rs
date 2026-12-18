//! How values are printed.

use chrono::{DateTime, Local};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn relative(epoch_secs: u64) -> String {
    let now = now_secs();
    let secs = now.saturating_sub(epoch_secs);
    if secs < 120 {
        format!("{}s ago", secs)
    } else if secs < 7200 {
        format!("{}m ago", secs / 60)
    } else if secs < 172_800 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

/// Absolute datetime in the system local timezone (honors the `TZ` env var) plus the
/// raw Unix timestamp and a relative suffix, e.g.
/// `2026-06-12 14:30 +10:00 (1749716200, 2h ago)`.
pub(super) fn fmt_ts(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => format!(
            "{} ({}, {})",
            dt.with_timezone(&Local).format("%Y-%m-%d %H:%M %Z"),
            epoch_secs,
            relative(epoch_secs)
        ),
        None => epoch_secs.to_string(),
    }
}

pub(super) fn opt_ts(epoch_secs: Option<u64>) -> String {
    epoch_secs.map(fmt_ts).unwrap_or_else(|| "-".to_string())
}

/// Compact local datetime for a table cell, e.g. `2026-08-27 18:02`. Unlike [`fmt_ts`]
/// it drops the raw epoch and relative suffix, which are too wide for a table that
/// already has a column to spare.
pub(super) fn short_ts(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => dt
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => epoch_secs.to_string(),
    }
}

/// Local calendar date only, e.g. `2025-01-02`.
pub(super) fn short_date(epoch_secs: u64) -> String {
    match DateTime::from_timestamp(epoch_secs as i64, 0) {
        Some(dt) => dt.with_timezone(&Local).format("%Y-%m-%d").to_string(),
        None => epoch_secs.to_string(),
    }
}

pub(super) fn opt_str(s: &Option<String>) -> String {
    s.clone().unwrap_or_else(|| "-".to_string())
}

pub(super) fn opt_num(n: Option<u64>) -> String {
    n.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string())
}

/// Append `(decoded)` to a value, where `decoded` comes from a lookup map.
pub(super) fn decorate(value: &str, name: Option<&String>) -> String {
    match name {
        Some(n) => format!("{} ({})", value, n),
        None => value.to_string(),
    }
}

pub(super) fn bool_str(b: bool) -> String {
    if b { "true" } else { "false" }.to_string()
}

/// Quote a CSV field only if it needs it (contains a comma, quote, or newline),
/// doubling any embedded quotes per RFC 4180.
pub(super) fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// RFC 3339 rendering of an epoch-seconds timestamp, for machine-readable CSV output
/// (unlike `fmt_ts`, which is tuned for a human reading a terminal).
pub(super) fn iso_ts(epoch_secs: u64) -> String {
    DateTime::from_timestamp(epoch_secs as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| epoch_secs.to_string())
}
