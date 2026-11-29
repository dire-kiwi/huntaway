//! A pen (packages/contracts/src/pen.ts): a profile's named set of tasks, shown as a tab of its board.

use serde::{Deserialize, Serialize};

use super::js_number;

/// The colours a pen can have; a stored one not among them reads as the first (`penColorOf`).
pub const PEN_COLORS: [&str; 10] = [
    "blue", "orange", "green", "pink", "violet", "teal", "amber", "red", "lime", "indigo",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pen {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    #[serde(with = "js_number")]
    pub position: f64,
    pub active: bool,
    pub thread_id: Option<String>,
    /// One of [`PEN_COLORS`].
    pub color: String,
    pub created_at: String,
    pub updated_at: String,
    pub task_count: i64,
}
