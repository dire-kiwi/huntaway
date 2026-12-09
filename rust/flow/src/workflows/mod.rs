//! A project's workflows (apps/server/src/workflows; R7.4): graphs of a task's columns and the steps between them that
//! take it across the board.
//!
//! - [`graph`]: what a graph says and how a run goes through it, pure (graph.ts).
//! - [`check`]: a workflow given, checked and tidied (check.ts); [`read`]: a graph an agent gives, read leniently
//!   (read.ts); [`review_settings`]: a project's Review tab as a workflow (reviewSettings.ts).
//! - [`store`]: the rows as values (WorkflowStore.ts, over `huntaway_store::rows::workflow`).
//! - [`engine`]: the runs (WorkflowEngine.ts and engine/*), with what the prompts, a run's end and the merge queue
//!   read of a task's workflows (`WorkflowFacts`).
//! - [`service`]: changing a project's workflows (Workflows.ts); [`approvals`]: an agent's changes, asked of the user
//!   (WorkflowApprovals.ts).

pub mod approvals;
pub mod check;
pub mod engine;
pub mod graph;
pub mod read;
pub mod review_settings;
pub mod service;
pub mod store;

pub use engine::{FinishDue, WorkflowEngine, WorkflowParts};
pub use service::Workflows;
