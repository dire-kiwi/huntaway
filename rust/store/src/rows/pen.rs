//! `pens`: a profile's named sets of tasks, shown as tabs (`PenRepo`, packages/contracts/src/pen.ts).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::json::PenColor;
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::bit;

/// A `pens` row: every column, and how many tasks (not review threads) are in it, worked out as the TypeScript's
/// `task_count` (ignored by writes).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PenRow {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub position: f64,
    pub active: bool,
    /// A colour column read leniently: text that isn't a colour (a pen from before colours) reads as the first, `blue`.
    pub color: PenColor,
    pub thread_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub task_count: i64,
}

/// The columns in table order.
pub const COLUMNS: &[&str] = &[
    "id",
    "profile_id",
    "name",
    "position",
    "active",
    "color",
    "thread_id",
    "created_at",
    "updated_at",
];

const SELECT: &str = "SELECT p.id, p.profile_id, p.name, p.position, p.active, p.thread_id, p.color, p.created_at, p.updated_at,
  (SELECT COUNT(*) FROM tasks t WHERE t.pen_id = p.id AND t.kind = 'task') AS task_count
FROM pens p";

impl PenRow {
    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let color: String = row.get("color")?;
        Ok(PenRow {
            id: row.get("id")?,
            profile_id: row.get("profile_id")?,
            name: row.get("name")?,
            position: row.get("position")?,
            active: bit(row, "active")?,
            color: PenColor::parse(&color).unwrap_or(PenColor::Blue),
            thread_id: row.get("thread_id")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            task_count: row.get("task_count")?,
        })
    }

    fn write(&self, conn: &Connection, sql: &str) -> Result<()> {
        conn.prepare_cached(sql)?.execute(params![
            self.id,
            self.profile_id,
            self.name,
            self.position,
            self.active,
            self.color,
            self.thread_id,
            self.created_at,
            self.updated_at,
        ])?;
        Ok(())
    }
}

/// A profile's pens, in tab order.
pub fn of_profile(conn: &Connection, profile_id: &str) -> Result<Vec<PenRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "{SELECT} WHERE p.profile_id = ?1 ORDER BY p.position, p.created_at"
    ))?;
    let rows = statement
        .query_map([profile_id], PenRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Every pen, by profile and tab order (`PenRepo.all`).
pub fn all(conn: &Connection) -> Result<Vec<PenRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "{SELECT} ORDER BY p.profile_id, p.position, p.created_at"
    ))?;
    let rows = statement
        .query_map([], PenRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<PenRow>> {
    Ok(conn
        .prepare_cached(&format!("{SELECT} WHERE p.id = ?1"))?
        .query_row([id], PenRow::from_row)
        .optional()?)
}

pub fn insert(conn: &Connection, pen: &PenRow) -> Result<()> {
    pen.write(conn, &insert_sql("pens", COLUMNS))
}

/// Writes every column of the pen.
pub fn update(conn: &Connection, pen: &PenRow) -> Result<()> {
    pen.write(conn, &update_sql("pens", COLUMNS))
}
