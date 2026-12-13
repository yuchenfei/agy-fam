use crate::OsKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Member,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityMode {
    Transparent,
    AnonymousOthers,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberIdentity {
    pub id: i64,
    pub name: String,
    pub role: Role,
    pub username: Option<String>,
    #[serde(default)]
    pub google_email: Option<String>,
    pub needs_credential_setup: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupCredentialsRequest {
    pub username: String,
    pub password: String,
    pub name: Option<String>,
    pub google_email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateProfileRequest {
    pub username: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub google_email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RotateIngestTokenResponse {
    pub ingest_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginResponse {
    pub member: MemberIdentity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminMemberView {
    pub id: i64,
    pub name: String,
    pub role: Role,
    pub enabled: bool,
    pub created_at: i64,
    pub username: Option<String>,
    #[serde(default)]
    pub google_email: Option<String>,
    pub has_password: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResetLoginResponse {
    pub member: AdminMemberView,
    pub web_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateMemberRequest {
    pub name: String,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateMemberResponse {
    pub member: AdminMemberView,
    pub web_token: String,
    pub ingest_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateMemberRequest {
    pub name: Option<String>,
    pub role: Option<Role>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateMemberResponse {
    pub member: AdminMemberView,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminDeviceView {
    pub id: String,
    pub member_id: i64,
    pub device_name: String,
    pub os: OsKind,
    pub agent_version: String,
    pub is_quota_probe: bool,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalSettings {
    #[serde(default = "default_auto_update_agents")]
    pub auto_update_agents: bool,
    pub visibility_mode: VisibilityMode,
    pub usage_interval_minutes: u32,
    pub quota_interval_minutes: u32,
    pub probe_stale_cycles: u32,
    pub probe_stale_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateSettingsRequest {
    #[serde(default)]
    pub auto_update_agents: Option<bool>,
    pub visibility_mode: Option<VisibilityMode>,
    pub usage_interval_minutes: Option<u32>,
    pub quota_interval_minutes: Option<u32>,
    pub probe_stale_cycles: Option<u32>,
}

pub type SettingsView = GlobalSettings;

fn default_auto_update_agents() -> bool {
    true
}
