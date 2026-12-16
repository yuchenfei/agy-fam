use std::{path::Path, time::Duration};

use chrono::Utc;
use protocol::{
    AdminDeviceView, AdminMemberView, MemberIdentity, Role, SettingsView,
    DEFAULT_PROBE_STALE_CYCLES, DEFAULT_SYNC_INTERVAL_MINUTES, MAX_PROBE_STALE_CYCLES,
    MIN_PROBE_STALE_CYCLES,
};
use rand::Rng;
use rusqlite::{params, types::Type, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, SESSION_SECONDS};

pub struct BootstrapAdmin {
    pub name: String,
    pub web_token: Option<String>,
    pub ingest_token: Option<String>,
}

pub struct GeneratedAdminTokens {
    pub web_token: Option<String>,
    pub ingest_token: Option<String>,
}

pub struct Database {
    pub(crate) conn: Connection,
}

pub(crate) fn now() -> i64 {
    Utc::now().timestamp()
}

pub(crate) fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub(crate) fn random_token() -> String {
    hex::encode(rand::rng().random::<[u8; 32]>())
}

pub(crate) fn member_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::BadRequest("member name must not be blank".into()));
    }
    Ok(name)
}

// Persist enum names using the protocol's serde representation.
pub(crate) fn enum_name(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

pub(crate) fn parse_enum<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let name: String = row.get(index)?;
    serde_json::from_value(serde_json::Value::String(name))
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(err)))
}

pub(crate) fn member_view(row: &Row<'_>) -> rusqlite::Result<AdminMemberView> {
    Ok(AdminMemberView {
        id: row.get(0)?,
        name: row.get(1)?,
        role: parse_enum(row, 2)?,
        enabled: row.get(3)?,
        created_at: row.get(4)?,
        username: row.get(5)?,
        has_password: row.get(6)?,
        google_email: row.get(7)?,
    })
}

pub(crate) fn identity(row: &Row<'_>) -> rusqlite::Result<MemberIdentity> {
    Ok(MemberIdentity {
        id: row.get(0)?,
        name: row.get(1)?,
        role: parse_enum(row, 2)?,
        username: row.get(3)?,
        needs_credential_setup: row.get(4)?,
        google_email: row.get(5)?,
    })
}

pub(crate) fn insert_member(
    conn: &Connection,
    name: &str,
    role: Role,
    web_token: &str,
    ingest_token: &str,
) -> Result<AdminMemberView, Error> {
    Ok(conn.query_row(
        "INSERT INTO members (name, role, web_token_hash, ingest_token_hash, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5) RETURNING id, name, role, enabled, created_at, username, password_hash IS NOT NULL, google_email",
        params![
            member_name(name)?,
            enum_name(role),
            token_hash(web_token),
            token_hash(ingest_token),
            now()
        ],
        member_view,
    )?)
}

pub(crate) fn settings(conn: &Connection) -> rusqlite::Result<SettingsView> {
    conn.query_row(
        "SELECT v.value, CAST(u.value AS INTEGER), CAST(q.value AS INTEGER), CAST(p.value AS INTEGER),
                a.value = 'true'
         FROM settings v CROSS JOIN settings u CROSS JOIN settings q CROSS JOIN settings p CROSS JOIN settings a
         WHERE a.key = 'auto_update_agents' AND v.key = 'visibility_mode' AND u.key = 'usage_interval_minutes'
           AND q.key = 'quota_interval_minutes' AND p.key = 'probe_stale_cycles'",
        [],
        |row| {
            let quota_interval_minutes = row.get::<_, u32>(2)?;
            let probe_stale_cycles = row.get::<_, u32>(3)?;
            Ok(SettingsView {
                auto_update_agents: row.get(4)?,
                visibility_mode: parse_enum(row, 0)?,
                usage_interval_minutes: row.get(1)?,
                quota_interval_minutes,
                probe_stale_cycles,
                probe_stale_minutes: quota_interval_minutes * probe_stale_cycles,
            })
        },
    )
}

impl Database {
    pub fn open(
        path: impl AsRef<Path>,
        admin: BootstrapAdmin,
    ) -> Result<(Self, GeneratedAdminTokens), Error> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        match version {
            0 => {
                tx.execute_batch(include_str!("schema.sql"))?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            1 => {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS sessions (
                        token_hash TEXT PRIMARY KEY NOT NULL,
                        member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
                        expires_at INTEGER NOT NULL
                    );
                    CREATE INDEX IF NOT EXISTS sessions_by_member ON sessions(member_id);
                    CREATE INDEX IF NOT EXISTS sessions_by_expiry ON sessions(expires_at);",
                )?;
                // Convert the old minute threshold using the historical 10-minute cadence.
                tx.execute(
                    "INSERT OR IGNORE INTO settings (key, value) VALUES
                         ('auto_update_agents', 'true'),
                         ('usage_interval_minutes', ?1),
                         ('quota_interval_minutes', ?1),
                         ('probe_stale_cycles', COALESCE((
                             SELECT MAX(?2, MIN(?3, minutes / 10 + (minutes % 10 > 0)))
                             FROM (SELECT CAST(value AS INTEGER) AS minutes
                                   FROM settings WHERE key = 'probe_stale_minutes')
                         ), ?4))",
                    params![
                        DEFAULT_SYNC_INTERVAL_MINUTES,
                        MIN_PROBE_STALE_CYCLES,
                        MAX_PROBE_STALE_CYCLES,
                        DEFAULT_PROBE_STALE_CYCLES,
                    ],
                )?;
            }
            _ => return Err(Error::SchemaVersion(version)),
        }

        let columns = {
            let mut statement = tx.prepare("PRAGMA table_info(members)")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if !columns.iter().any(|column| column == "username") {
            tx.execute("ALTER TABLE members ADD COLUMN username TEXT", [])?;
        }
        if !columns.iter().any(|column| column == "password_hash") {
            tx.execute("ALTER TABLE members ADD COLUMN password_hash TEXT", [])?;
        }
        if !columns.iter().any(|column| column == "google_email") {
            tx.execute("ALTER TABLE members ADD COLUMN google_email TEXT", [])?;
        }
        tx.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_members_username ON members(username) WHERE username IS NOT NULL",
            [],
        )?;

        let mut generated = GeneratedAdminTokens {
            web_token: None,
            ingest_token: None,
        };
        let has_members = tx.query_row("SELECT EXISTS(SELECT 1 FROM members)", [], |row| {
            row.get::<_, bool>(0)
        })?;
        if !has_members {
            let get_token = |provided: Option<String>, generated: &mut Option<String>| {
                provided.unwrap_or_else(|| generated.insert(random_token()).clone())
            };
            let web_token = get_token(admin.web_token, &mut generated.web_token);
            let ingest_token = get_token(admin.ingest_token, &mut generated.ingest_token);
            if web_token.trim().is_empty()
                || ingest_token.trim().is_empty()
                || web_token == ingest_token
            {
                return Err(Error::BadRequest(
                    "bootstrap tokens must be nonblank and distinct".into(),
                ));
            }
            insert_member(&tx, &admin.name, Role::Admin, &web_token, &ingest_token)?;
        }
        tx.commit()?;
        Ok((Self { conn }, generated))
    }

    pub(crate) fn verify_web_token(&self, token: &str) -> Result<MemberIdentity, Error> {
        let member = self
            .conn
            .query_row(
                "SELECT id, name, role, username, password_hash IS NULL, google_email
             FROM members WHERE enabled = 1 AND web_token_hash = ?1",
                [token_hash(token)],
                identity,
            )
            .optional()?
            .ok_or(Error::Unauthorized)?;
        if !member.needs_credential_setup {
            return Err(Error::AccountConfigured);
        }
        Ok(member)
    }

    pub(crate) fn rotate_ingest_token(&self, id: i64) -> Result<String, Error> {
        let token = random_token();
        let changed = self.conn.execute(
            "UPDATE members SET ingest_token_hash = ?2 WHERE id = ?1",
            params![id, token_hash(&token)],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        Ok(token)
    }

    pub(crate) fn devices(&self, member_id: Option<i64>) -> rusqlite::Result<Vec<AdminDeviceView>> {
        let mut statement = self.conn.prepare(
            "SELECT id, member_id, device_name, os, agent_version, is_quota_probe, last_seen_at
             FROM devices WHERE ?1 IS NULL OR member_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([member_id], |row| {
            Ok(AdminDeviceView {
                id: row.get(0)?,
                member_id: row.get(1)?,
                device_name: row.get(2)?,
                os: parse_enum(row, 3)?,
                agent_version: row.get(4)?,
                is_quota_probe: row.get(5)?,
                last_seen_at: row.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub(crate) fn verify_session(&self, hash: &str) -> Result<(MemberIdentity, bool), Error> {
        let now = now();
        let (member, expires_at) = self.conn.query_row(
            "SELECT m.id, m.name, m.role, m.username, m.password_hash IS NULL, m.google_email, s.expires_at
             FROM sessions s JOIN members m ON m.id = s.member_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND m.enabled = 1",
            params![hash, now],
            |row| Ok((identity(row)?, row.get::<_, i64>(6)?)),
        ).optional()?.ok_or(Error::Unauthorized)?;
        let renewed = expires_at <= now + SESSION_SECONDS / 2
            && self.conn.execute(
                "UPDATE sessions SET expires_at = ?1 WHERE token_hash = ?2 AND expires_at = ?3",
                params![now + SESSION_SECONDS, hash, expires_at],
            )? == 1;
        Ok((member, renewed))
    }
}

pub(crate) fn revoke_sessions(
    conn: &Connection,
    member_id: i64,
    keep_hash: Option<&str>,
) -> Result<(), Error> {
    conn.execute(
        "DELETE FROM sessions WHERE member_id = ?1 AND token_hash IS NOT ?2",
        params![member_id, keep_hash],
    )?;
    Ok(())
}
