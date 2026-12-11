//! Shared JSON payloads for the agy-fam API.

mod dashboard;
mod ingest;
mod members;

pub use dashboard::*;
pub use ingest::*;
pub use members::*;

pub const PROTOCOL_VERSION: u32 = 1;

pub const MIN_SYNC_INTERVAL_MINUTES: u32 = 3;
pub const MAX_SYNC_INTERVAL_MINUTES: u32 = 60;
pub const DEFAULT_SYNC_INTERVAL_MINUTES: u32 = 10;

pub const MIN_PROBE_STALE_CYCLES: u32 = 2;
pub const MAX_PROBE_STALE_CYCLES: u32 = 10;
pub const DEFAULT_PROBE_STALE_CYCLES: u32 = 3;

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Returns the start of the epoch-aligned bucket containing `ts_sec`.
///
/// # Panics
///
/// Panics if `width_sec` is nonpositive or the bucket start cannot fit in an `i64`.
pub fn bucket_floor(ts_sec: i64, width_sec: i64) -> i64 {
    assert!(width_sec > 0, "bucket width must be positive");
    ts_sec
        .checked_sub(ts_sec.rem_euclid(width_sec))
        .expect("bucket start is outside the i64 range")
}

#[cfg(test)]
mod tests;
