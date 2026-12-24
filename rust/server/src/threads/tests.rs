use super::*;
use crate::platform::row::Rows;
use crate::testing::board;
use futures_util::StreamExt;

fn said(text: &str) -> Meta {
    Meta { user_text: Some(text.into()), ..Meta::default() }
}
fn agent(t: &Tx<'_>, task: &str, parts: &[&str]) -> Res<i64> {
    let (n, _) = write(t, task, |n, _| {
        let mut out = Written::default();
        for (i, part) in parts.iter().enumerate() {
            out.add(json!({"id": format!("legacy:{n}:{i}"), "type": "assistant_message", "text": part}));
        }
        out
    })?;
    Ok(n)
}

#[tokio::test]
async fn a_window_brings_what_its_items_need() {
    let app = board().await;
    app.thread("t");
    app.tx(|t| {
        let mut out = Written::default();
        out.add(json!({"id": "sub", "type": "tool_call", "name": "Agent", "kind": "subagent", "status": "running", "input": {}}));
        for n in 0..5 {
            out.add(json!({"id": format!("i{n}"), "type": "assistant_message", "text": "x", "parent_id": "sub"}));
        }
        append(t, "t", out)?;
        open_request(t, "t", json!({"type": "approval", "id": "r", "tool_call_id": "i0"}))?;
        Ok(())
    })
    .unwrap();
    let state = Value::Object(app.read(|t| store::window(t, "t", 2)).unwrap());
    let ids = |v: &Value| v["items"].as_array().unwrap().iter().map(|i| text(i, "id").to_owned()).collect::<Vec<_>>();
    assert_eq!(ids(&state), ["sub", "i0", "i3", "i4"]);
    assert_eq!((state["start"].clone(), state["context"].clone(), state["seq"].clone()), (json!(4), json!([0, 1]), json!(7)));
    assert_eq!(state["requests"][0]["id"], "r");
    let page = page(&app, "t", 4, 2).unwrap();
    assert_eq!((ids(&page), page["start"].clone()), (vec!["sub".into(), "i1".into(), "i2".into()], json!(2)));
    assert!(app.tx(|t| resolve_request(t, "t", "r", &json!({"behavior": "allow"}))).unwrap());
    assert!(!app.tx(|t| resolve_request(t, "t", "r", &json!({"behavior": "allow"}))).unwrap());
    assert!(app.read(|t| store::open_requests(t, "t")).unwrap().is_empty());
}

#[tokio::test]
async fn what_happens_is_told_after_what_was_there() {
    let app = board().await;
    app.thread("t");
    app.tx(|t| notice(t, "t", "info", "One")).unwrap();
    let Answer::Stream(mut told) = watch(&app, "t".into(), 100, None) else { panic!() };
    let first = told.next().await.unwrap().unwrap();
    assert_eq!((text(&first, "type"), text(&first["items"][0], "text"), text(&first["thread"], "status")), ("snapshot", "One", "idle"));
    preview(&app, "t", "Hel");
    assert_eq!(told.next().await.unwrap().unwrap()["text"], "Hel");
    app.tx(|t| notice(t, "t", "info", "Two")).unwrap();
    let next = told.next().await.unwrap().unwrap();
    assert_eq!((next["seq"].clone(), text(&next["item"], "text")), (json!(2), "Two"));
    // Someone who comes back is told what they missed, when it is still here.
    let Answer::Stream(mut back) = watch(&app, "t".into(), 100, Some(1)) else { panic!() };
    assert_eq!(back.next().await.unwrap().unwrap()["seq"], 2);
    let Answer::Stream(mut gone) = watch(&app, "nothing".into(), 100, None) else { panic!() };
    assert_eq!(gone.next().await.unwrap().unwrap_err(), not_found("task", "nothing"));
}

#[tokio::test]
async fn the_todos_are_the_tasks_until_they_are_done() {
    let app = board().await;
    app.thread("t");
    let todo = |status: &str| {
        let mut out = Written::default();
        out.add(json!({"id": format!("c-{status}"), "type": "tool_call", "kind": "todo", "name": "TodoWrite", "status": "completed", "input": {},
            "todos": [{"text": "Do it", "status": status}]}));
        app.tx(|t| append(t, "t", out)).unwrap();
        app.read(|t| repo::need(t, "t")).unwrap().todos
    };
    assert_eq!(todo("in_progress"), [Todo { text: "Do it".into(), status: TodoStatus::InProgress }]);
    assert!(todo("completed").is_empty());
}

#[tokio::test]
async fn what_was_said_is_read_back() {
    let app = board().await;
    app.thread("t");
    app.tx(|t| {
        user_message(t, "t", "Start", Meta { auto: true, ..Meta::default() }, false)?;
        agent(t, "t", &["Which", "one?"])?;
        user_message(t, "t", "with more\n\nThe first", said("The first"), false)?;
        user_message(t, "t", "Please", Meta::default(), false)?;
        agent(t, "t", &["Done"])?;
        let end = write(t, "t", |n, _| {
            let mut out = Written::default();
            out.add(json!({"id": write_id(n), "type": "turn_result", "ok": true}));
            out
        })?;
        assert_eq!(readers::last_assistant_text(t, "t")?.as_deref(), Some("Done"));
        let all = readers::user_replies(t, "t", None)?;
        assert_eq!(all.replies, [(Some("Which\none?".into()), "The first".into()), (None, "Please".into())]);
        assert_eq!(all.since.as_deref(), Some("Done"));
        let last = readers::user_replies(t, "t", Some(1))?;
        assert_eq!((last.replies, last.earlier), (vec![(None, "Please".into())], 1));
        assert!(store::moved_on(t, "t", 2)? && !store::moved_on(t, "t", end.0)?);
        user_message(t, "t", "And now?", Meta::default(), false)?;
        assert_eq!(readers::said_since_asked(t, "t")?, None);
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn a_thread_with_half_a_pair_in_it_opens() {
    let app = board().await;
    app.thread("t");
    app.tx(|t| {
        agent(t, "t", &["whole", "cut"])?;
        open_request(t, "t", json!({"type": "question", "id": "q", "title": "cut"}))?;
        // As JavaScript writes text it cut in the middle of an emoji.
        t.run("UPDATE thread_items SET data = replace(data, 'cut', 'cut \\ud83d')", [])?;
        t.run("UPDATE thread_requests SET data = replace(data, 'cut', 'cut \\ud83d')", [])
    })
    .unwrap();
    let Answer::Stream(mut told) = watch(&app, "t".into(), 100, None) else { panic!() };
    let first = told.next().await.unwrap().unwrap();
    assert_eq!((text(&first["items"][0], "text"), text(&first["items"][1], "text")), ("whole", "cut \u{fffd}"));
    assert_eq!(app.read(|t| store::open_questions(t, "t")).unwrap()[0]["title"], "cut \u{fffd}");
}
