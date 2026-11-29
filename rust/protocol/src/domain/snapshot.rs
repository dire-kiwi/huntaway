//! `board.watch`'s snapshot (packages/contracts/src/events.ts, `BoardSnapshot`): everything the board holds for this
//! host, read in one transaction at `seq`.

use serde::{Deserialize, Serialize};

use super::{AgentConfig, Approval, HostSettings, Pen, Profile, Project, Task, Usage};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "snapshot")]
pub struct BoardSnapshot {
    pub seq: i64,
    pub profiles: Vec<Profile>,
    pub configs: Vec<AgentConfig>,
    pub projects: Vec<Project>,
    pub archived_projects: Vec<Project>,
    /// Every task of the host but routine threads, archived projects' tasks included.
    pub tasks: Vec<Task>,
    pub pens: Vec<Pen>,
    pub settings: HostSettings,
    pub usage: Vec<Usage>,
    /// The board's own approvals waiting for the user, oldest first.
    pub approvals: Vec<Approval>,
}
