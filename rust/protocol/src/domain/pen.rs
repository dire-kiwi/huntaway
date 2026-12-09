//! A pen (packages/contracts/src/pen.ts): a profile's named set of tasks, shown as a tab of its board.

pub use crate::contracts::pen::*;

/// The colours a pen can have; a stored one not among them reads as the first (`penColorOf`).
pub const PEN_COLORS: [&str; 10] = [
    "blue", "orange", "green", "pink", "violet", "teal", "amber", "red", "lime", "indigo",
];
