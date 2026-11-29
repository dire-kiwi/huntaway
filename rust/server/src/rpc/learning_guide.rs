//! `learning.guide`, `learning.ask`… (apps/server/src/rpc/learningGuide.ts; HE-137, docs/plan/16-learning.md, "The
//! guide"): a subject's guide, its questions, its editors' files and their language servers. The area refuses while
//! the experiment is off.

use huntaway_protocol::rpc::learning_guide as g;

use super::pens::board_fail;
use super::{Registry, Reply, answer, success};

fn board<A: serde::Serialize>(r: Result<A, huntaway_board::Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

fn void(r: Result<(), huntaway_board::Fail>) -> Reply {
    match r {
        Ok(()) => success(()),
        Err(e) => answer::<()>(Err(board_fail(e))),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<g::Guide, _, _>(|call, p| async move { board(call.server.learning.guide(&p.id)) });
    r.method::<g::Ask, _, _>(|call, p| async move {
        board(call.server.learning.ask_guide(&p.id, &p.question).await)
    });
    r.method::<g::Reply, _, _>(|call, p| async move {
        board(call.server.learning.reply(&p.id, &p.text).await)
    });
    r.method::<g::Resolve, _, _>(|call, p| async move {
        board(call.server.learning.resolve(&p.id, p.resolved))
    });
    r.method::<g::RemoveComment, _, _>(|call, p| async move {
        void(call.server.learning.remove_comment(&p.id))
    });
    r.method::<g::File, _, _>(
        |call, p| async move { board(call.server.learning.file(&p.id, &p.file)) },
    );
    r.method::<g::SaveFile, _, _>(|call, p| async move {
        board(call.server.learning.save_file(&p.id, &p.file, &p.content))
    });
    r.method::<g::ResetFile, _, _>(|call, p| async move {
        board(call.server.learning.reset_file(&p.id, &p.file))
    });
    r.method::<g::LanguageServer, _, _>(|call, p| async move {
        board(
            call.server
                .learning
                .language_server(&p.id, &p.language)
                .await,
        )
    });
}
