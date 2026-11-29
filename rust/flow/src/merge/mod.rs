//! The merge queue and what follows from tasks landing on others (apps/server/src/merge, and tasks/MergeFacts.ts,
//! tasks/StackThreads.ts; docs/plan/06-server.md, Merge): `decide` (the lane rules), `request`
//! (what a merge request says), `sets` (sets across repositories landing together), `gate` (`MergeGate`), `merges`
//! (`Merges`), `targets` and `merge_targets` (`MergeTargets`: where held tasks go, whole-stack merges, restacks the
//! agent is asked for), `facts` (the git and GitHub facts a task's move reads), and `stack_threads`
//! (`StackThreads`). A stack's title is huntaway-agents' (`titles::stack`, R3.6).

pub mod decide;
pub mod facts;
pub mod gate;
pub mod merge_targets;
pub mod merges;
pub mod request;
pub mod sets;
pub mod stack_threads;
pub mod targets;
