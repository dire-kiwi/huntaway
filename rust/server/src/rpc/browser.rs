//! `browser.*` (apps/server/src/rpc/browser.ts), on `huntaway_machine::browser::Browsers` (the server's `browsers`):
//! a ticket for a task's browser's socket (`GET /api/browser/<ticket>`, `http.rs`) as a viewer of its stream
//! (`browser.open`, `operate`) or as the desktop app's pane (`browser.pane`, `terminal`), and its page now
//! (`browser.status`, `read`).

use huntaway_machine::browser::{BrowserError, ViewStart};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::browser::{
    BrowserPage, BrowserRole, BrowserTicket, Open, Pane, Status,
};

use super::{Registry, Reply, die, fail, success};

fn reply<A: serde::Serialize>(r: Result<A, BrowserError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(BrowserError::TaskNotFound(id)) => fail(RpcError::NotFound {
            what: "task".into(),
            id,
        }),
        Err(other) => die(other.reason()),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<Open, _, _>(|call, p| async move {
        let start = ViewStart {
            width: p.width,
            height: p.height,
            url: p.url,
        };
        reply(
            call.server
                .browsers
                .ticket(&p.task_id, BrowserRole::View, start)
                .map(|ticket| BrowserTicket { ticket }),
        )
    });
    r.method::<Pane, _, _>(|call, p| async move {
        reply(
            call.server
                .browsers
                .ticket(&p.task_id, BrowserRole::Desktop, ViewStart::default())
                .map(|ticket| BrowserTicket { ticket }),
        )
    });
    r.method::<Status, _, _>(|call, p| async move {
        let b = &call.server.browsers;
        reply(b.task_exists(&p.task_id).map(|()| {
            b.state(&p.task_id).map(|s| BrowserPage {
                url: s.url,
                title: s.title,
                loading: s.loading,
            })
        }))
    });
}
