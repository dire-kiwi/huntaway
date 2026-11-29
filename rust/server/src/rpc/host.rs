//! `host.*` (apps/server/src/rpc/host.ts): what the host says of itself, its settings, its folders.

use huntaway_protocol::domain::DefaultPrompts;
use huntaway_protocol::rpc::host;

use super::{Registry, answer};
use crate::settings::{self, folders};

/// The instructions a project without its own gives an agent as a task moves across the board
/// (apps/server/src/prompts/projectDefaults.ts): when it starts, when its work is reviewed and when it is merged.
pub const DEFAULT_START: &str = "Start working on this task.";
pub const DEFAULT_REVIEW: &str = "Look for correctness problems: bugs, crashes, data loss, security holes, a broken build or tests, and anything that doesn't do what the task asks. Read the surrounding code where you need to. If you have a code review skill or command (such as /code-review), use it.";
pub const DEFAULT_MERGE: &str = "Commit any outstanding work, then merge its pull request if it has one (e.g. with the gh tools' pr_merge), otherwise merge the branch directly. Follow the project's own merge instructions (e.g. in CLAUDE.md) and resolve any conflicts.";

pub fn register(r: &mut Registry) {
    r.method::<host::Info, _, _>(|call, ()| async move {
        let server = &call.server;
        answer(
            server
                .board
                .host_settings()
                .map(|s| server.about.info(s.role.map(|r| r.as_str()))),
        )
    });
    r.method::<host::Settings, _, _>(|call, ()| async move {
        answer(call.server.board.host_settings())
    });
    r.method::<host::UpdateSettings, _, _>(|call, p| async move {
        answer(settings::update(&call.server.db, &p.patch))
    });
    // What is known without fetching: usage isn't fetched on this host yet, so `refresh` changes nothing.
    r.method::<host::Usage, _, _>(|call, _| async move { answer(call.server.board.usage()) });
    r.method::<host::ListDirs, _, _>(|call, p| async move {
        let home = call.server.config.home.to_string_lossy().into_owned();
        answer(folders::list(p.path.as_deref(), &home))
    });
    // The texts themselves: nothing to ask a service (6.12).
    r.method::<host::DefaultPrompts, _, _>(|_, ()| async move {
        answer(Ok::<_, crate::board::Fail>(DefaultPrompts {
            start_prompt: DEFAULT_START.into(),
            review_prompt: DEFAULT_REVIEW.into(),
            merge_prompt: DEFAULT_MERGE.into(),
        }))
    });
}
