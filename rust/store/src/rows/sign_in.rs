//! `sign_ins` (apps/server/src/spaces/SignInRepo.ts, HE-48): a profile's saved logins for Spaces. Statements only;
//! the spaces area decides. The password column is read here alone, by [`password`]: every other select leaves it
//! out, so no row the board sends can carry it.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// A sign-in as the board shows it: every column but the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRow {
    pub id: String,
    pub profile_id: String,
    pub origin: String,
    pub login_url: String,
    pub username: String,
    pub label: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub last_used_at: Option<String>,
}

/// A new row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSignInRow {
    pub id: String,
    pub profile_id: String,
    pub origin: String,
    pub login_url: String,
    pub username: String,
    pub password: String,
    pub label: Option<String>,
    pub at: String,
}

/// What an update sets; a field left out (None) stays.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignInSet {
    /// A new sign-in page, with its origin: `(origin, login_url)`.
    pub page: Option<(String, String)>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Some(None) clears it.
    pub label: Option<Option<String>>,
    pub at: String,
}

const SELECT: &str = "SELECT id, profile_id, origin, login_url, username, label, created_at, updated_at, last_used_at FROM sign_ins";

impl SignInRow {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(SignInRow {
            id: row.get("id")?,
            profile_id: row.get("profile_id")?,
            origin: row.get("origin")?,
            login_url: row.get("login_url")?,
            username: row.get("username")?,
            label: row.get("label")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            last_used_at: row.get("last_used_at")?,
        })
    }
}

/// A profile's sign-ins (every profile's when None), by site then username.
pub fn list(conn: &Connection, profile: Option<&str>) -> Result<Vec<SignInRow>> {
    let rows = match profile {
        None => conn
            .prepare_cached(&format!("{SELECT} ORDER BY origin, username"))?
            .query_map([], SignInRow::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        Some(p) => conn
            .prepare_cached(&format!(
                "{SELECT} WHERE profile_id = ?1 ORDER BY origin, username"
            ))?
            .query_map([p], SignInRow::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<SignInRow>> {
    Ok(conn
        .prepare_cached(&format!("{SELECT} WHERE id = ?1"))?
        .query_row([id], SignInRow::from_row)
        .optional()?)
}

/// A profile's sign-ins for `origin`.
pub fn for_origin(conn: &Connection, profile: &str, origin: &str) -> Result<Vec<SignInRow>> {
    Ok(conn
        .prepare_cached(&format!(
            "{SELECT} WHERE profile_id = ?1 AND origin = ?2 ORDER BY username"
        ))?
        .query_map([profile, origin], SignInRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The sign-in's password, if it's there.
pub fn password(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT password FROM sign_ins WHERE id = ?1")?
        .query_row([id], |r| r.get(0))
        .optional()?)
}

pub fn insert(conn: &Connection, r: &NewSignInRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO sign_ins (id, profile_id, origin, login_url, username, password, label, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
    )?
    .execute(params![
        r.id,
        r.profile_id,
        r.origin,
        r.login_url,
        r.username,
        r.password,
        r.label,
        r.at
    ])?;
    Ok(())
}

/// Whether there was one to change.
pub fn update(conn: &Connection, id: &str, set: &SignInSet) -> Result<bool> {
    let (origin, login_url) = match &set.page {
        Some((o, u)) => (Some(o.as_str()), Some(u.as_str())),
        None => (None, None),
    };
    let changed = conn
        .prepare_cached(
            "UPDATE sign_ins SET
               origin = COALESCE(?2, origin),
               login_url = COALESCE(?3, login_url),
               username = COALESCE(?4, username),
               password = COALESCE(?5, password),
               label = CASE WHEN ?6 = 1 THEN ?7 ELSE label END,
               updated_at = ?8
             WHERE id = ?1 RETURNING id",
        )?
        .query_map(
            params![
                id,
                origin,
                login_url,
                set.username,
                set.password,
                i64::from(set.label.is_some()),
                set.label.clone().flatten(),
                set.at
            ],
            |r| r.get::<_, String>(0),
        )?
        .count();
    Ok(changed > 0)
}

pub fn used(conn: &Connection, id: &str, at: &str) -> Result<()> {
    conn.prepare_cached("UPDATE sign_ins SET last_used_at = ?2 WHERE id = ?1")?
        .execute([id, at])?;
    Ok(())
}

/// Whether there was one to delete.
pub fn remove(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("DELETE FROM sign_ins WHERE id = ?1")?
        .execute([id])?
        > 0)
}
