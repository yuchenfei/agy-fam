use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsKind {
    Macos,
    Windows,
    Linux,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceMeta {
    pub device_id: String,
    pub device_name: String,
    pub os: OsKind,
    pub agent_version: String,
    pub is_quota_probe: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageBucketInput {
    pub source: String,
    pub model: String,
    pub bucket_start: i64,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    pub thinking_tokens: i64,
    pub request_count: i64,
    pub est_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestUsageRequest {
    pub protocol_version: u32,
    pub device: DeviceMeta,
    pub buckets: Vec<UsageBucketInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPolicy {
    pub usage_interval_minutes: u32,
    pub quota_interval_minutes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub auto_update: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestUsageResponse {
    pub accepted_buckets: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_policy: Option<SyncPolicy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaPoolSnapshot {
    pub pool_name: String,
    pub remaining_5h_pct: Option<f64>,
    pub reset_5h_at: Option<i64>,
    pub remaining_7d_pct: Option<f64>,
    pub reset_7d_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestQuotaRequest {
    pub protocol_version: u32,
    pub device: DeviceMeta,
    pub captured_at: i64,
    pub pools: Vec<QuotaPoolSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestQuotaResponse {
    pub accepted_pools: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    #[error("device_id must not be blank")]
    EmptyDeviceId,
    #[error("buckets[{index}].{field} must not be blank")]
    EmptyBucketField { index: usize, field: &'static str },
    #[error("buckets[{index}].{field} must be nonnegative")]
    NegativeBucketCount { index: usize, field: &'static str },
    #[error("pools[{index}].pool_name must not be blank")]
    EmptyPoolName { index: usize },
    #[error("pools[{index}].{field} must be between 0 and 100 inclusive")]
    InvalidQuotaPercent { index: usize, field: &'static str },
}

impl DeviceMeta {
    fn validate(&self) -> Result<(), ValidationError> {
        if self.device_id.trim().is_empty() {
            return Err(ValidationError::EmptyDeviceId);
        }
        Ok(())
    }
}

impl IngestUsageRequest {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.device.validate()?;
        for (index, bucket) in self.buckets.iter().enumerate() {
            for (field, value) in [("source", &bucket.source), ("model", &bucket.model)] {
                if value.trim().is_empty() {
                    return Err(ValidationError::EmptyBucketField { index, field });
                }
            }
            for (field, count) in [
                ("input_tokens", bucket.input_tokens),
                ("cached_tokens", bucket.cached_tokens),
                ("output_tokens", bucket.output_tokens),
                ("thinking_tokens", bucket.thinking_tokens),
                ("request_count", bucket.request_count),
            ] {
                if count < 0 {
                    return Err(ValidationError::NegativeBucketCount { index, field });
                }
            }
        }
        Ok(())
    }
}

impl IngestQuotaRequest {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.device.validate()?;
        for (index, pool) in self.pools.iter().enumerate() {
            if pool.pool_name.trim().is_empty() {
                return Err(ValidationError::EmptyPoolName { index });
            }
            for (field, percent) in [
                ("remaining_5h_pct", pool.remaining_5h_pct),
                ("remaining_7d_pct", pool.remaining_7d_pct),
            ] {
                if let Some(value) = percent {
                    if !(0.0..=100.0).contains(&value) {
                        return Err(ValidationError::InvalidQuotaPercent { index, field });
                    }
                }
            }
        }
        Ok(())
    }
}
