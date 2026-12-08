//! `tasks.document` (apps/server/src/rpc/taskDocuments.ts), on `huntaway_assistant::docs::TaskDocuments`; the
//! assistant's morning brief (`label: "brief"`) on `huntaway_assistant::assistant::brief::Brief`.

use huntaway_assistant::docs::DocumentError;
use huntaway_protocol::contracts::DocumentLabel;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::task_documents::{Document, TaskDocumentLabel};

use super::pens::board_fail;
use super::{Registry, answer, die, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<Document, _, _>(|call, p| async move {
        let label = match p.label {
            Some(TaskDocumentLabel::Brief) => {
                let brief = &call.server.assistant().brief;
                return answer(brief.document(&p.id, p.version).map_err(board_fail));
            }
            Some(l) => DocumentLabel::parse(l.as_str()),
            None => None,
        };
        match call.server.documents.get(&p.id, label, p.version) {
            Ok(doc) => success(doc),
            Err(DocumentError::TaskNotFound(id)) => fail(RpcError::NotFound {
                what: "task".into(),
                id,
            }),
            Err(DocumentError::VersionNotFound { version, .. }) => fail(RpcError::NotFound {
                what: "version".into(),
                id: version.to_string(),
            }),
            Err(DocumentError::Defect(d)) => die(d),
        }
    });
}
