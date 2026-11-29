//! The domain types (packages/contracts/src): what the board's methods take and give.
//!
//! The types themselves are generated into [`crate::contracts`] (one module per TypeScript file, every name also at its
//! root) and re-exported here, with what the contracts have besides schemas: the functions of `threadKind.ts`,
//! `task.ts`, `experiments.ts` and the rest, by hand. The submodules (`domain::task`, `domain::approval`…) keep the
//! paths the server used before the types were generated.
//!
//! Each struct's fields are in its contract schema's order, which is the order Effect's `Schema` encoding writes them
//! in. A field the schema has as `Schema.optional(…)` is an `Option` left out when `None`; one that is
//! `Schema.optional(Schema.NullOr(…))` is an `Option<Option<…>>`, so that absent and `null` stay apart. Numbers the
//! schema has as `Schema.Finite` are written as JavaScript writes them (`1`, not `1.0`): see [`js_number`].

pub mod approval;
pub mod experiments;
pub mod host_settings;
pub mod learning;
pub mod learning_guide;
pub mod pen;
pub mod task;
pub mod thread_kind;
pub mod thread_permission;
pub mod workflow;

pub use crate::contracts::*;
pub use crate::json::{js_number, nullable};

/// `projects.list`'s payload.
pub type ProjectsList = crate::rpc::projects::ListPayload;
/// `projects.get`'s payload.
pub type ProjectsGet = crate::rpc::projects::GetPayload;
/// `tasks.list`'s payload.
pub type TasksList = crate::rpc::tasks::ListPayload;
/// `tasks.get`'s payload: an id, a key (`HE-2`), a former key or `<profile>:<key>`.
pub type TasksGet = crate::rpc::tasks::GetPayload;

/// The paths the server used for these before they were generated.
pub mod profile {
    pub use crate::contracts::*;
}
pub mod project {
    pub use crate::contracts::*;
}
pub mod usage {
    pub use crate::contracts::*;
}
pub mod snapshot {
    pub use crate::contracts::BoardSnapshot;
}

impl Usage {
    /// What is known of a config before its usage was ever fetched.
    pub fn empty(config_id: &str) -> Usage {
        Usage {
            config_id: config_id.to_owned(),
            limits: vec![],
            plan: None,
            updated_at: None,
            error: None,
            out_until: None,
            accounts: None,
        }
    }
}
