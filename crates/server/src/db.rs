use std::{collections::HashMap, path::Path, time::Duration};

use chrono::Utc;
use protocol::{AdminMemberView, MemberIdentity, Role};
use rand::Rng;
use rusqlite::{params, types::Type, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;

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
    pub(crate) sessions: HashMap<String, Session>,
}

pub(crate) struct Session {
    pub member_id: i64,
    pub expires_at: i64,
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
    })
}

fn identity(row: &Row<'_>) -> rusqlite::Result<MemberIdentity> {
    Ok(MemberIdentity {
        id: row.get(0)?,
        name: row.get(1)?,
        role: parse_enum(row, 2)?,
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
         VALUES (?1, ?2, ?3, ?4, 1, ?5) RETURNING id, name, role, enabled, created_at",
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
            1 => {}
            _ => return Err(Error::SchemaVersion(version)),
        }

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
        Ok((
            Self {
                conn,
                sessions: HashMap::new(),
            },
            generated,
        ))
    }

    pub(crate) fn verify_web_token(&self, token: &str) -> Result<MemberIdentity, Error> {
        self.conn
            .query_row(
                "SELECT id, name, role FROM members WHERE enabled = 1 AND web_token_hash = ?1",
                [token_hash(token)],
                identity,
            )
            .optional()?
            .ok_or(Error::Unauthorized)
    }

    pub(crate) fn verify_session(&self, token: &str) -> Result<MemberIdentity, Error> {
        let session = self
            .sessions
            .get(&token_hash(token))
            .filter(|session| session.expires_at > now())
            .ok_or(Error::Unauthorized)?;
        self.conn
            .query_row(
                "SELECT id, name, role FROM members WHERE enabled = 1 AND id = ?1",
                [session.member_id],
                identity,
            )
            .optional()?
            .ok_or(Error::Unauthorized)
    }
}
