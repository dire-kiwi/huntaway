//! Git: the tasks' branches and worktrees.

pub mod base;
pub mod changes;
pub mod checkpoints;
pub mod facts;
pub mod files;
pub mod rebase;
pub mod relocation;
pub mod remote;
pub mod restack;
pub mod run;
pub mod scripts;
pub mod stacks;
pub mod start;
pub mod status_scripts;
pub mod symbols;
pub mod tree;
pub mod uncommitted;
pub mod upstream;
pub mod view;
pub mod worktrees;

#[cfg(test)]
pub mod tests;
