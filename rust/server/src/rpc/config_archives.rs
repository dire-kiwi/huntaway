//! `configs.exportArchive` and `configs.importArchive` (apps/server/src/rpc/configArchives.ts; 6.11, R7.14): an agent
//! config's login and settings, exported and imported (`huntaway_board::archives`).

use huntaway_protocol::rpc::config_archives as c;

use super::pens::board_fail;
use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.method::<c::ExportArchive, _, _>(|call, p| async move {
        answer(
            call.server
                .archives
                .export_archive(&p.id)
                .await
                .map_err(board_fail),
        )
    });
    r.method::<c::ImportArchive, _, _>(|call, p| async move {
        answer(
            call.server
                .archives
                .import_archive(&p.id, &p.archive, p.overwrite.unwrap_or(false))
                .await
                .map_err(board_fail),
        )
    });
}
