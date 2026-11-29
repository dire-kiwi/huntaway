//! `tasks.fanout` and `tasks.pickFanout` (apps/server/src/rpc/fanout.ts; 6.11, R7.14): comparing and picking among
//! tasks made from one prompt (`huntaway_git::fanout`). A pick stops the others' runs through the runs area's `Runs`
//! and expires their prompts through `Permissions`.

use std::sync::Arc;

use huntaway_git::fanout::{FanoutRuns, NoRuns};
use huntaway_git::github_access::BoxFut;
use huntaway_protocol::rpc::fanout as f;
use huntaway_runs::permissions::Permissions;
use huntaway_runs::service::Runs;
use huntaway_store::rows::permission::ExpireScope;

use super::pens::board_fail;
use super::{Registry, answer};

/// The runs area's runs and the prompts' permissions, as a pick stops them.
struct ServerRuns {
    runs: Arc<Runs>,
    permissions: Arc<Permissions>,
}

impl FanoutRuns for ServerRuns {
    fn is_running(&self, task: &str) -> bool {
        self.runs.is_running(task)
    }

    fn abort<'a>(&'a self, task: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            if let Err(e) = self.runs.abort(task).await {
                tracing::warn!(module = "fanout", "stopping {task}'s run: {e:?}");
            }
        })
    }

    fn expire_prompts(&self, task: &str) {
        let _ = self
            .permissions
            .expire_for(&ExpireScope::Task(task.to_owned()));
    }
}

pub fn register(r: &mut Registry) {
    r.method::<f::Fanout, _, _>(|call, p| async move {
        answer(
            call.server
                .git()
                .fanout
                .facts(&p.id)
                .await
                .map_err(board_fail),
        )
    });
    r.method::<f::PickFanout2, _, _>(|call, p| async move {
        let runs: Box<dyn FanoutRuns> = match call.server.runs() {
            Some(area) => Box::new(ServerRuns {
                runs: area.runs.clone(),
                permissions: call.server.permissions.clone(),
            }),
            None => Box::new(NoRuns),
        };
        answer(
            call.server
                .git()
                .fanout
                .pick(runs.as_ref(), &p.id, &p.pick)
                .await
                .map_err(board_fail),
        )
    });
}
