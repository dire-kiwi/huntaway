//! `analytics.*` (apps/server/src/rpc/analytics.ts): a profile's prompts and runs, contexts, tokens and reviews in a
//! range, and what its projects take up on disk; `huntaway-update`'s `Analytics` and `Disk`.

use huntaway_protocol::rpc::analytics as a;
use huntaway_store::datadir::DataDir;
use huntaway_update::analytics::disk::Disk;
use huntaway_update::analytics::{Analytics, Fail};
use serde::Serialize;

use super::{Call, Registry, Reply, die, fail, success};

fn answer<A: Serialize>(r: Result<A, Fail>) -> Reply {
    match r {
        Ok(v) => success(v),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

fn analytics(call: &Call) -> Analytics {
    Analytics::new(call.server.db.clone())
}

pub fn register(r: &mut Registry) {
    r.method::<a::Report, _, _>(|call, p| async move {
        answer(analytics(&call).report(&p.profile_id, &p.from, &p.to))
    });
    r.method::<a::ContextStats, _, _>(|call, p| async move {
        answer(analytics(&call).context_stats(&p.profile_id, &p.from, &p.to))
    });
    r.method::<a::TokenStats, _, _>(|call, p| async move {
        answer(analytics(&call).token_stats(&p.profile_id, &p.from, &p.to))
    });
    r.method::<a::DiskUsage, _, _>(|call, p| async move {
        let disk = Disk::new(
            call.server.db.clone(),
            DataDir::at(&call.server.config.data_dir),
        );
        answer(disk.report(&p.profile_id).await)
    });
}
