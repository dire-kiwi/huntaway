//! `attachments.*` (apps/server/src/rpc/attachments.ts): uploads and downloads as JSON with base64 data
//! (`huntaway_board::attachments`). The TS server has no other route for them.

use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::attachments::{Get, GetPayload, Upload, UploadPayload};

use super::pens::board_fail;
use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.unary(
        Upload::TAG,
        Upload::SCOPE,
        |call, p: UploadPayload| async move {
            // Up to 10 MiB decoded and written: off the runtime's threads.
            let areas = call.server.areas.clone();
            let saved =
                tokio::task::spawn_blocking(move || areas.attachments_upload(&p.name, &p.data))
                    .await
                    .unwrap_or_else(|e| Err(huntaway_board::Fail::Defect(e.to_string())));
            answer(saved.map_err(board_fail))
        },
    );
    r.unary(Get::TAG, Get::SCOPE, |call, p: GetPayload| async move {
        let areas = call.server.areas.clone();
        let got = tokio::task::spawn_blocking(move || areas.attachments_get(&p.id, &p.name))
            .await
            .unwrap_or_else(|e| Err(huntaway_board::Fail::Defect(e.to_string())));
        answer(got.map_err(board_fail))
    });
}
