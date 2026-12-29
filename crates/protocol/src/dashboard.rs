use crate::{OsKind, QuotaPoolSnapshot, VisibilityMode};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeRange {
    #[serde(rename = "5h")]
    Hours5,
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "30d")]
    Days30,
}

impl TimeRange {
    pub const fn seconds(self) -> i64 {
        match self {
            Self::Hours5 => 5 * 60 * 60,
            Self::Days7 => 7 * 24 * 60 * 60,
            Self::Days30 => 30 * 24 * 60 * 60,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("time range must be one of 5h, 7d, or 30d")]
pub struct ParseTimeRangeError;

impl FromStr for TimeRange {
    type Err = ParseTimeRangeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "5h" => Ok(Self::Hours5),
            "7d" => Ok(Self::Days7),
            "30d" => Ok(Self::Days30),
            _ => Err(ParseTimeRangeError),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeStatus {
    pub stale: bool,
    pub device_id: Option<String>,
    pub last_seen_at: Option<i64>,
    pub stale_after_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaPoolView {
    #[serde(flatten)]
    pub snapshot: QuotaPoolSnapshot,
    pub captured_at: i64,
    pub source_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_estimate: Option<PoolCapacityEstimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixed_5h_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_5h_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_7d_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refills_5h: Vec<QuotaRefill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refills_7d: Vec<QuotaRefill>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCapacityEstimate {
    pub model: String,
    pub sample_usd: f64,
    pub share_pct: f64,
    /// `None` when the model has insufficient independent variance / sample (< $2 or beta <= 0).
    pub weekly_usd: Option<f64>,
    pub monthly_usd: Option<f64>,
    /// Fitted 7d percentage drop per $1 (when `weekly_usd.is_some()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_per_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapacityResidual {
    /// Actual settled net 7d drop minus NNLS predicted drop (percentage points).
    pub net_pct: f64,
    /// `net_pct / settled_drop_7d_pct * 100.0`.
    pub share_pct: f64,
    /// Sum of 7d drops in settled episodes with zero reported pool USD.
    pub idle_drop_pct: f64,
    /// True when `share_pct > 5.0 || idle_drop_pct >= 1.0`.
    pub suspect_untracked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolCapacityEstimate {
    /// Settled net 7d percentage drop across included 7d cycles.
    pub settled_drop_7d_pct: f64,
    /// Total priced family usage USD aligned to the settled window(s).
    pub reported_usd: f64,
    /// Number of settled episodes used for NNLS regression.
    pub episode_count: u32,
    /// True when `settled_drop_7d_pct >= 3.0 && reported_usd >= 1.0`.
    pub sufficient: bool,
    /// Mixed weekly equivalent USD (`reported_usd / settled_drop_7d_pct * 100.0`), `None` if `!sufficient`.
    pub mixed_weekly_usd: Option<f64>,
    /// `mixed_weekly_usd * 30.0 / 7.0`, `None` if `!sufficient`.
    pub mixed_monthly_usd: Option<f64>,
    /// True when any non-empty bucket in the settled window had no price (`est_cost_usd IS NULL`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_unpriced: bool,
    /// Settled cutoff timestamp (Unix seconds).
    pub settled_until: i64,
    /// Per-model NNLS estimates sorted by `sample_usd` descending.
    #[serde(default)]
    pub models: Vec<ModelCapacityEstimate>,
    /// Populated ONLY when viewer is `Role::Admin`; `None` for non-admin members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual: Option<CapacityResidual>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    pub thinking_tokens: i64,
    pub request_count: i64,
    pub est_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

impl UsageTotals {
    /// Total usage with thinking tokens already included in the output count.
    pub fn total_tokens(&self) -> i64 {
        self.input_tokens + self.cached_tokens + self.output_tokens
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberUsageSummary {
    /// The server can omit identity fields for an anonymous aggregate.
    pub member_id: Option<i64>,
    pub member_name: Option<String>,
    pub is_self: bool,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaRefill {
    pub at: i64,
    pub added_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaCycle {
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub previous: Option<i64>,
    pub next: Option<i64>,
    pub current: bool,
    pub incomplete: bool,
    pub used_pct: Option<f64>,
    pub refills: Vec<QuotaRefill>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DashboardSummaryResponse {
    pub range: TimeRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<QuotaCycle>,
    pub visibility_mode: VisibilityMode,
    pub probe_status: ProbeStatus,
    pub quota_pools: Vec<QuotaPoolView>,
    #[serde(default)]
    pub quota_history: Vec<Observation>,
    pub members: Vec<MemberUsageSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceBreakdown {
    pub source: String,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelBreakdown {
    pub model: String,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceBreakdown {
    pub device_id: String,
    pub device_name: String,
    pub os: OsKind,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeSeriesPoint {
    pub bucket_start: i64,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DashboardMeResponse {
    pub range: TimeRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<QuotaCycle>,
    pub totals: UsageTotals,
    pub by_source: Vec<SourceBreakdown>,
    pub by_model: Vec<ModelBreakdown>,
    #[serde(default)]
    pub pilot_by_model: Vec<ModelBreakdown>,
    pub by_device: Vec<DeviceBreakdown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<DashboardTrend>,
    pub time_series: Vec<TimeSeriesPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallGuideResponse {
    pub macos_command: String,
    pub windows_command: String,
    pub linux_command: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DashboardPool {
    Gemini,
    Claude,
}

impl DashboardPool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini",
            Self::Claude => "Claude & GPT",
        }
    }
}

#[derive(Deserialize)]
pub struct RangeQuery {
    pub range: Option<TimeRange>,
    pub pool: Option<DashboardPool>,
    pub cycle: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrendAmount {
    pub tokens: i64,
    pub requests: i64,
    pub usd: Option<f64>,
    pub partial: bool,
}

impl From<UsageTotals> for TrendAmount {
    fn from(value: UsageTotals) -> Self {
        Self {
            tokens: value.total_tokens(),
            requests: value.request_count,
            usd: value.est_cost_usd,
            partial: value.partial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolUsage {
    pub pool: String,
    pub at: i64,
    pub member_id: Option<i64>,
    pub member_name: Option<String>,
    pub is_self: bool,
    pub model: Option<String>,
    pub amount: TrendAmount,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub at: i64,
    #[serde(flatten)]
    pub snapshot: QuotaPoolSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DashboardTrend {
    pub viewer_id: i64,
    pub visibility_mode: VisibilityMode,
    pub start: i64,
    pub end: i64,
    pub base_seconds: i64,
    pub sample_seconds: u32,
    pub stale_seconds: u32,
    pub usage: Vec<PoolUsage>,
    pub unassigned: TrendAmount,
    pub history: Vec<Observation>,
}
