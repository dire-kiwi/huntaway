//! Huntaway's board (docs/plan/rust/01-crates.md, `huntaway-board`): the areas of apps/server/src it holds (projects,
//! tasks, pens, attachments; settings, profiles and threads come with their tasks), each as the TypeScript has it:
//! the rules as pure functions of the rows they read (`tasks::decide`), and a service that takes the entity's lock,
//! reads, decides, commits in one transaction with its events, and offers the change to the reactor after the commit
//! (docs/plan/01-architecture.md, the five patterns).
//!
//! - `tasks`: the task rules (`decide`, `checks`, `lanes`, `sets`, `pen_checks`, `reminders`), the columns a change
//!   writes, the repository (`repo`) and the service (`service::Tasks`).
//! - `projects`, `pens`, `attachments`: their services.
//! - `asana`: Asana's API (a profile's token, the link dialog's search); `fake-asana` is its fake.
//! - `usage`: the agent configs' subscription usage (`usage::Usages`), fetched and kept in memory.
//! - `wire`: rows as their wire types.
//! - `workflow_facts`: the seam the workflows area reads a task's workflows through (`WorkflowFacts`).
//!
//! Errors are the contract's ([`Fail::Error`] with an `RpcError`) or a defect ([`Fail::Defect`]: a database that can't
//! be read, a row that doesn't decode), which the RPC answers as a `Die`.

pub mod archives;
pub mod areas;
pub mod asana;
pub mod attachments;
pub mod claude_login;
pub mod git;
pub mod pens;
pub mod projects;
pub mod tasks;
pub mod usage;
pub mod wire;
pub mod workflow_facts;

pub use areas::Areas;

use huntaway_protocol::errors::RpcError;

/// Why a change failed: an error the method answers with, or a defect.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<huntaway_store::Error> for Fail {
    fn from(e: huntaway_store::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

/// The time now as the TypeScript writes it (`DateTime.formatIso`: milliseconds, `Z`).
pub fn now() -> String {
    huntaway_store::columns::now_timestamp()
}

/// A new id (`SecureRandom.uuidV4`).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
