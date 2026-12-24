//! Pure rules over the model: one file for each of apps/mobile/src/logic, and `kanban`, `timeline` and `tools` for what
//! only the desktop's board and thread show.

pub mod approval;
pub mod badges;
pub mod board;
pub mod connect;
pub mod context;
pub mod details;
pub mod flows;
pub mod graph;
pub mod kanban;
pub mod message;
pub mod pages;
pub mod patch;
pub mod pens;
pub mod query;
pub mod relations;
pub mod review;
pub mod rows;
pub mod stacks;
pub mod thread;
pub mod time;
pub mod timeline;
pub mod tools;
pub mod turns;
