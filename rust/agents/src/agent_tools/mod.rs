//! Skills and MCP servers for agents (apps/server/src/agents/AgentTools.ts, `agentTools/`, `BuiltinSkills.ts`,
//! `configEnv.ts`; docs/plan/06-server.md "As built in 6.4"; HE-141, R7.2). The plain parts are their own modules,
//! the service is [`service::AgentTools`].

pub mod builtin;
pub mod config_env;
pub mod effective;
pub mod files;
pub mod output_styles;
pub mod service;
pub mod source_plan;
pub mod task_skills;
pub mod validation;

pub use service::{AgentTools, ThreadSkillsOwner, ToolError};
