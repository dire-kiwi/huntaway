//! `tasks.document` (apps/server/src/rpc/taskDocuments.ts), on `huntaway_assistant::docs::TaskDocuments`. The
//! assistant's morning brief (`label: "brief"`, 6.7's `Brief.document`) comes with the assistant (R7.5): until then
//! it is `Unavailable`.

use huntaway_assistant::docs::DocumentError;
use huntaway_protocol::contracts::DocumentLabel;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::task_documents::{Document, TaskDocumentLabel};

use super::catalog::unavailable_error;
use super::{Registry, die, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<Document, _, _>(|call, p| async move {
        let label = match p.label {
            Some(TaskDocumentLabel::Brief) => return fail(unavailable_error("tasks.document")),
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
