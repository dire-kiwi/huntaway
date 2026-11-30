//! What the follower does with each line of a run's output (`RunOutput`, apps/server/src/runs/RunOutput.ts;
//! docs/plan/07-agents.md, Following). The Claude and Codex pieces supply the real handler (R3.2); [`LogOutput`] logs
//! and drops, for tests of the follower and a server without a driver.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::Run;
use crate::repo::RunRepo;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type HandleError = Box<dyn std::error::Error + Send + Sync>;

/// `handling` a line of output, polled on a stack grown for it when the line is deep JSON
/// ([`json_text::on_stack_for_async`](huntaway_store::json_text::on_stack_for_async)): an agent's line nests up to
/// 1024 levels (a tool's input, as it came), and what's done with it (decoded, translated into thread items with
/// typed conversions, written, handed to the hooks, dropped) recurses on it, which overflowed a debug build's worker
/// stack and aborted the server, and again on every restart, which reads the line again.
pub fn on_stack_for_line<'a, T: 'a>(line: &str, handling: BoxFuture<'a, T>) -> BoxFuture<'a, T> {
    let depth = huntaway_store::json_text::depth_of_text(line);
    if huntaway_store::json_text::is_deep(depth) {
        Box::pin(huntaway_store::json_text::on_stack_for_async(
            depth, handling,
        ))
    } else {
        handling
    }
}

pub trait RunOutput: Send + Sync + 'static {
    /// One line of a run's output (stream-json for Claude, JSON-RPC for Codex), in order; `end` is the byte offset
    /// after it. The handler saves `end` as the run's offset in the transaction that records what the line says, so a
    /// line read again after a crash isn't applied twice; its effects outside the database may happen again. A line it
    /// can't handle it logs and skips; an error it returns the follower logs, saving the offset and going on with the
    /// next line. `run` is the run as it was when following began.
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>>;

    /// The lines of a chunk read at once, each with the offset after it: as `handle` one by one, but several to a
    /// transaction. None when the handler takes them one at a time (the follower then calls `handle`).
    fn handle_chunk<'a>(
        &'a self,
        _run: &'a Run,
        _lines: &'a [(String, u64)],
    ) -> Option<BoxFuture<'a, Result<(), HandleError>>> {
        None
    }

    /// The follower stopped following `run` (it exited, was stopped, or the server is stopping): what the handler kept
    /// for it goes.
    fn released(&self, _run: &Run) {}
}

/// Each line logged at debug level and dropped, its offset saved (`RunOutput.layerLog`).
pub struct LogOutput {
    repo: Arc<RunRepo>,
}

impl LogOutput {
    pub fn new(repo: Arc<RunRepo>) -> LogOutput {
        LogOutput { repo }
    }
}

impl RunOutput for LogOutput {
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>> {
        Box::pin(async move {
            let shown: String = line.chars().take(200).collect();
            tracing::debug!(
                module = "runs",
                "run={} output not handled: {shown}",
                run.id
            );
            self.repo.save_offset(&run.id, end, None)?;
            Ok(())
        })
    }
}
