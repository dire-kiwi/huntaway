//! `admin.telemetry`, `updateTelemetry`, `testTelemetry` and `eventLoop` (apps/server/src/rpc/telemetry.ts): where the
//! host's telemetry goes and how sending is going (`huntaway-platform`'s `Telemetry`), and the runtime's lateness
//! (`Lag`).

use huntaway_protocol::rpc::telemetry as t;

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<t::Telemetry, _, _>(
        |call, ()| async move { success(call.server.telemetry.status()) },
    );
    r.method::<t::UpdateTelemetry, _, _>(|call, p| async move {
        match call.server.telemetry.update(&p.patch) {
            Ok(s) => success(s),
            Err(e) => fail(e),
        }
    });
    r.method::<t::TestTelemetry, _, _>(|call, p| async move {
        match call.server.telemetry.test(&p.patch).await {
            Ok(s) => success(s),
            Err(e) => fail(e),
        }
    });
    r.method::<t::EventLoop, _, _>(|call, p| async move {
        let report = call.server.lag.report();
        if p.reset == Some(true) {
            call.server.lag.reset();
        }
        success(report)
    });
}
