//! What a task's agent made to be read.

use super::*;
use crate::scenes::documents;

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

#[test]
fn a_task_whose_plan_is_ready_opens_on_it() {
    let mut rt = app("plan");
    assert!(there(&rt, "document/page"));
    for said in ["Beside the web board", "Chosen", "Not chosen", "Draw the columns", "huntaway-client"] {
        assert!(shows(&rt, said), "{said}");
    }
    assert!(!there(&rt, "document/more"), "nothing of it needs a browser");
    click(&mut rt, "document/thread");
    assert!(!there(&rt, "document/page"));
    change(&mut rt.state, TASK, |t| t.document_at = None);
    settle(&mut rt);
    assert!(!there(&rt, "task/tab/plan"), "it has none yet");
}

#[test]
fn a_part_that_is_folded_opens() {
    let mut rt = app("plan");
    let (x, y) = middle(&rt, "document/page");
    rt.wheel(x, y, -5000.0);
    settle(&mut rt);
    assert!(!shows(&rt, "A web view, for one."));
    let fold = shown(&rt).into_iter().find(|e| e.text.as_deref() == Some("What Rune lacks")).expect("the fold").rect;
    rt.pointer_move(fold[0] + 5.0, fold[1] + 5.0);
    rt.pointer_down(fold[0] + 5.0, fold[1] + 5.0);
    rt.pointer_up(fold[0] + 5.0, fold[1] + 5.0);
    settle(&mut rt);
    assert!(shows(&rt, "A web view, for one."));
}

#[test]
fn an_older_version_is_picked_and_left() {
    let mut rt = app("board");
    documents::plan_version(&mut rt.state, 2);
    settle(&mut rt);
    assert!(shows(&rt, "v3 · 4m ago (latest)"));
    click(&mut rt, "document/versions-trigger");
    click(&mut rt, "version/2");
    assert!(shows(&rt, "v2 · 24m ago") && !shows(&rt, "(latest)"));
    click(&mut rt, "document/latest");
    assert!(shows(&rt, "v3 · 4m ago (latest)"));
}

#[test]
fn a_documents_source_is_shown_and_copied() {
    let mut rt = app("diagram");
    let had = rune::clipboard::memory();
    rt.use_clipboard(&had);
    assert!(!shows(&rt, "A->>S: rpc.call"));
    click(&mut rt, "document/raw");
    assert!(shows(&rt, "A->>S: rpc.call"));
    click(&mut rt, "document/copy");
    assert!(had.text().is_some_and(|text| text.starts_with("sequenceDiagram")));
}

#[test]
fn a_diagram_is_zoomed_and_fitted() {
    let mut rt = app("diagram");
    click(&mut rt, "document/zoom-in");
    assert!(shows(&rt, "150%"));
    click(&mut rt, "document/zoom-out");
    assert!(shows(&rt, "100%"));
    click(&mut rt, "document/fit");
    assert!(shows(&rt, "Fit"));
}

#[test]
fn the_last_reply_is_read_beside_the_document() {
    let mut rt = app("plan");
    assert!(!shows(&rt, "Trying again."));
    click(&mut rt, "document/summary");
    assert!(shows(&rt, "Trying again."));
    change(&mut rt.state, TASK, |t| t.running = true);
    settle(&mut rt);
    assert!(shows(&rt, "Working…") && !shows(&rt, "Trying again."), "it isn't the last one any more");
    assert!(there(&rt, "document/page"), "the task stays on the tab it opened on");
}
