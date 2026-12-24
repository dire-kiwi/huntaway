use serde_json::{Map, Value, json};

use super::*;
use crate::compile::compile;
use crate::message::{Segment, segments};

fn fixture(name: &str) -> Vec<Value> {
    let path = format!("{}/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Compares what each case gives with what the TypeScript gave, and says every difference at once.
fn same(cases: impl IntoIterator<Item = (String, Value, Value)>) {
    let wrong: Vec<String> = cases
        .into_iter()
        // As text: the order of the keys counts.
        .map(|(case, ours, theirs)| (case, ours.to_string(), theirs.to_string()))
        .filter(|(_, ours, theirs)| ours != theirs)
        .map(|(case, ours, theirs)| format!("{case}\n  ours   {ours}\n  theirs {theirs}"))
        .collect();
    assert!(wrong.is_empty(), "{} differ:\n{}", wrong.len(), wrong.join("\n\n"));
}

#[test]
fn sources_compile_to_the_messages_of_the_typescript() {
    same(fixture("compiled").into_iter().map(|case| {
        let source = case["source"].as_str().unwrap().to_string();
        let ours = match compile(&source, "s") {
            Ok(messages) => {
                let lowered = macros::lowered(&messages).map_or_else(|e| json!(e), |m| json!(m));
                json!({ "source": source, "messages": messages, "lowered": lowered })
            }
            Err(error) => json!({ "source": source, "error": error }),
        };
        (source, ours, case)
    }));
}

#[test]
fn a_new_thread_accepts_what_the_typescript_does() {
    same(fixture("applied").into_iter().map(|case| {
        let source = case["source"].as_str().unwrap().to_string();
        let done = compile(&source, "s").and_then(|messages| surface::Board::default().check(&messages));
        let ours = match done {
            Ok(()) => json!({ "source": source, "ok": true }),
            Err(error) => json!({ "source": source, "error": error }),
        };
        (source, ours, case)
    }));
}

fn entry(value: &Value) -> Entry {
    let of = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    if value["kind"] == "block" { Entry::Block { key: of("key"), source: of("source") } } else { Entry::Action { key: of("key"), surface: of("surfaceId") } }
}

fn viewed(view: &View) -> Value {
    match view {
        View::Failed { error, missing: None } => json!({ "ok": false, "error": error }),
        View::Failed { error, missing } => json!({ "ok": false, "error": error, "missing": missing }),
        View::Drawn { surfaces, superseded, removed } => {
            let surfaces: Vec<Value> = surfaces.iter().map(|s| json!({ "id": s.id, "answered": s.answered, "sending": s.sending })).collect();
            json!({ "ok": true, "surfaces": surfaces, "superseded": superseded, "removed": removed })
        }
    }
}

#[test]
fn a_thread_keeps_its_surfaces_as_the_typescript_does() {
    let mut cases = Vec::new();
    for (i, steps) in fixture("threads").into_iter().enumerate() {
        let mut thread = Surfaces::default();
        for (j, step) in steps.as_array().unwrap().iter().enumerate() {
            let entries: Vec<Entry> = step["entries"].as_array().unwrap().iter().map(entry).collect();
            thread.sync(&entries);
            let views: Vec<View> = entries.iter().filter_map(|e| if let Entry::Block { key, .. } = e { thread.view(key) } else { None }).collect();
            let mut data = Vec::new();
            for view in &views {
                if let View::Drawn { surfaces, .. } = view {
                    data.extend(surfaces.iter().map(|s| json!({ "id": s.id, "data": thread.surface(&s.id).unwrap().data.all() })));
                }
            }
            let ours = json!({ "entries": step["entries"], "views": views.iter().map(viewed).collect::<Vec<_>>(), "data": data });
            cases.push((format!("thread {i}, step {j}"), ours, step.clone()));
        }
    }
    same(cases);
}

fn data(value: &Value) -> Data {
    let mut data = Data::default();
    data.set("/", Some(value.clone())).unwrap();
    data
}

/// What the TypeScript's binder shows of a component: its properties resolved, and its checks' answers.
fn seen(component: &Component, scope: Scope) -> Map<String, Value> {
    let kind = &catalog::find(catalog::BASIC).unwrap().components[&component.kind];
    let mut out = Map::new();
    if component.props.contains_key("checks") {
        let problems = scope.problems(component);
        let errors: Vec<&str> = problems.iter().filter(|p| !p.warning).map(|p| p.message.as_str()).collect();
        out.insert("isValid".into(), json!(errors.is_empty()));
        out.insert("validationErrors".into(), json!(errors));
    }
    for (name, value) in &component.props {
        let children = kind.props.get(name).is_some_and(|s| catalog::holds(s) == catalog::Holds::Children) && value.is_object();
        let shown = if children {
            Some(scope.children(value).iter().map(|c| json!({ "id": c.id, "basePath": c.path })).collect())
        } else if name == "checks" {
            Some(value.clone())
        } else {
            scope.resolve(value)
        };
        if let Some(shown) = shown {
            out.insert(name.clone(), shown);
        }
    }
    out
}

#[test]
fn properties_resolve_as_in_the_typescript() {
    same(fixture("values").into_iter().map(|mut case| {
        let props = case["props"].as_object().unwrap().clone();
        let component = Component { id: "c".into(), kind: case["component"].as_str().unwrap().into(), catalog: catalog::BASIC.into(), props };
        let data = data(&case["data"]);
        let ours = seen(&component, Scope { data: &data, path: case["path"].as_str().unwrap() });
        let mut theirs = case["seen"].take();
        theirs.as_object_mut().unwrap().shift_remove("validationResults");
        // An action is a function there, and left out of the file.
        let ours: Map<String, Value> = ours.into_iter().filter(|(k, _)| k != "action").collect();
        (case.to_string(), Value::Object(ours), theirs)
    }));
}

#[test]
fn a_press_sends_what_the_typescript_sends() {
    same(fixture("presses").into_iter().map(|case| {
        let data = data(&case["data"]);
        let ours = match (Scope { data: &data, path: case["path"].as_str().unwrap() }).press(&case["action"]) {
            Some(Pressed::Event(Event { name, context, message })) => {
                let mut event = json!({ "name": name });
                if case["action"]["event"].get("context").is_some() {
                    event["context"] = Value::Object(context);
                }
                if let Some(message) = message {
                    event["userMessage"] = json!(message);
                }
                json!({ "event": event })
            }
            _ => Value::Null,
        };
        (case.to_string(), ours, case["sent"].clone())
    }));
}

#[test]
fn a_link_is_opened_only_when_the_board_opens_its_kind() {
    let data = data(&json!({ "at": "https://example.com/a" }));
    let press = |url: Value| Scope::root(&data).press(&json!({ "functionCall": { "@call": "openUrl", "catalogId": catalog::BASIC, "args": { "url": url } } }));
    assert_eq!(press(json!({ "@path": "/at" })), Some(Pressed::Open("https://example.com/a".into())));
    assert_eq!(press(json!("mailto:a@example.com")), Some(Pressed::Open("mailto:a@example.com".into())));
    for url in ["file:///etc/passwd", "javascript:alert(1)", "/settings", "https:"] {
        assert_eq!(press(json!(url)), None, "{url}");
    }
}

fn block(key: &str, source: &str) -> Entry {
    Entry::Block { key: key.into(), source: source.into() }
}

const FIELD: &str = "surface(\"s\")\n$/v = \"\"\nroot = TextField(\"L\", $/v)";

fn typed(thread: &Surfaces) -> Value {
    thread.surface("s").unwrap().data.get("/v").cloned().unwrap_or_default()
}

#[test]
fn what_was_typed_outlives_an_older_page_coming_in() {
    let mut thread = Surfaces::default();
    thread.sync(&[block("m2@0", FIELD)]);
    assert!(thread.set("s", "/v", json!("mine")));
    thread.sync(&[block("m1@0", "root = Text(\"earlier\")"), block("m2@0", FIELD)]);
    assert_eq!(typed(&thread), "mine");
    // The same surface drawn by another block is another one.
    thread.sync(&[block("m1@0", FIELD)]);
    assert_eq!(typed(&thread), "");
}

#[test]
fn a_click_on_its_way_ends_when_the_thread_shows_it_or_the_agent_draws_again() {
    let shown = |thread: &Surfaces, key: &str| match thread.view(key) {
        Some(View::Drawn { surfaces, .. }) => surfaces.first().map(|s| (s.answered, s.sending)),
        _ => None,
    };
    let click = Entry::Action { key: "m2#0".into(), surface: "s".into() };
    let again = block("m3@0", "surface(\"s\", update=true)\n$/v = \"x\"");
    let mut thread = Surfaces::default();
    thread.sync(&[block("m1@0", FIELD)]);
    thread.send("s", true);
    assert_eq!(shown(&thread, "m1@0"), Some((false, true)));
    // An older page plays the block again: the click is still on its way.
    thread.sync(&[block("m0@0", "root = Text(\"x\")"), block("m1@0", FIELD)]);
    assert_eq!(shown(&thread, "m1@0"), Some((false, true)));
    thread.sync(&[block("m0@0", "root = Text(\"x\")"), block("m1@0", FIELD), click.clone()]);
    assert_eq!(shown(&thread, "m1@0"), Some((true, false)));
    thread.send("s", true);
    thread.sync(&[block("m0@0", "root = Text(\"x\")"), block("m1@0", FIELD), click, again]);
    assert_eq!(shown(&thread, "m3@0"), Some((false, false)));
}

#[test]
fn a_reply_is_checked_block_by_block_after_the_ones_before() {
    let reply = "Here:\n\n<a2ui>\nsurface(\"a\")\nroot = Text(\"x\")\n</a2ui>\n\nand\n\n<a2ui>\nsurface(\"b\", update=true)\nroot = Text(\"y\")\n</a2ui>\n";
    assert_eq!(check(reply, &[]), Checked::Failed { block: 2, error: "Surface not found for message: b".into() });
    let before = ["surface(\"b\")\nroot = Text(\"first\")".to_string()];
    assert_eq!(check(reply, &before), Checked::Drawn { blocks: 2, surfaces: vec!["a".into(), "b".into()] });
    assert_eq!(check("root = Text(\"bare\")", &[]), Checked::Drawn { blocks: 1, surfaces: vec!["reply-block-0".into()] });
    assert_eq!(check("```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>\n```", &[]), Checked::Failed { block: 1, error: NOT_A_BLOCK.into() });
    let unclosed = "<a2ui>\nroot = Text(\"x\")\n</a2ui>\n<a2ui>\nroot = Text(\"y\")";
    assert_eq!(check(unclosed, &[]), Checked::Failed { block: 2, error: "The block has no closing </a2ui> line.".into() });
}

#[test]
fn the_rules_name_every_component_and_macro() {
    let text = rules();
    let missing = catalog::catalogs().iter().flat_map(|c| c.components.keys()).filter(|name| !text.contains(&format!("{name}(")));
    assert_eq!(missing.collect::<Vec<_>>(), Vec::<&String>::new());
    assert!(text.contains("```a2ui-action"));
}

/// A reply's parts: a block as its source and whether it is closed, the rest as its text.
fn parts(text: &str) -> Vec<(String, Option<bool>)> {
    let part = |s| match s {
        Segment::Markdown { text, .. } => (text, None),
        Segment::Block { source, closed, .. } => (source, Some(closed)),
    };
    segments(text).into_iter().map(part).collect()
}

fn prose(text: &str) -> (String, Option<bool>) {
    (text.to_string(), None)
}

fn drawn(source: &str) -> (String, Option<bool>) {
    (source.to_string(), Some(true))
}

#[test]
fn a_reply_is_prose_and_blocks() {
    assert_eq!(parts("Just **text**."), [prose("Just **text**.")]);
    let text = "Pick one:\n<a2ui>\nsurface(\"pick\")\nroot = Text(\"Hi\")\n</a2ui>\nThanks.";
    assert_eq!(parts(text), [prose("Pick one:\n"), drawn("surface(\"pick\")\nroot = Text(\"Hi\")"), prose("\nThanks.")]);
    assert!(matches!(segments(text)[1], Segment::Block { offset: 10, .. }));
    let two = "<a2ui>\nroot = Text(\"a\")\n</a2ui>\nand\n<a2ui>\nroot = Text(\"b\")\n</a2ui>";
    assert_eq!(parts(two), [drawn("root = Text(\"a\")"), prose("\nand\n"), drawn("root = Text(\"b\")")]);
    assert_eq!(parts("Here:\n<a2ui>\nroot = Card(Text(\"half")[1].1, Some(false));
}

#[test]
fn a_tag_in_a_string_a_comment_or_a_code_fence_is_text() {
    let text = "<a2ui>\nroot = Text(\"</a2ui> is the tag\") # not </a2ui> here\nx = Text(\"\"\"\n</a2ui>\n\"\"\")\n</a2ui>\nafter";
    let read = parts(text);
    assert!(read[0].0.ends_with("</a2ui>\n\"\"\")") && read[0].1 == Some(true), "{read:?}");
    assert_eq!(read[1], prose("\nafter"));
    for text in ["Write it like this:\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>\n```\n~~~md\n<a2ui>\n~~~", "The tag is `<a2ui>`, then the Express."] {
        assert_eq!(parts(text), [prose(text)]);
        assert!(!message::has_block(text));
    }
    let after = parts("```js\nconst a = \"<a2ui>\"\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>");
    assert_eq!(after[1], drawn("root = Text(\"x\")"));
    let raw = "root = Text(r\"a\\\") </a2ui>";
    assert_eq!(message::close_of(raw, 0), raw.find("</a2ui>"));
    let comment = parts("<a2ui>\nsurface(\"c\")\n-- say \"hi\nroot = Text(\"x\")\n</a2ui>\nAfter");
    assert_eq!(comment[0], drawn("surface(\"c\")\n-- say \"hi\nroot = Text(\"x\")"));
}

#[test]
fn a_block_that_leaves_a_string_open_ends_at_the_tag_anyway() {
    let read = parts("<a2ui>\nsurface(\"c\")\nroot = Text(\"5\" tall\")\n</a2ui>\nAfter text");
    assert_eq!((read[0].1, read[1].clone()), (Some(true), prose("\nAfter text")));
}

fn action(surface: &str, name: &str, context: Value) -> message::Action {
    message::Action { surface: surface.into(), name: name.into(), source: "b1".into(), context: context.as_object().unwrap().clone() }
}

#[test]
fn a_click_goes_to_the_agent_as_text_and_is_read_back() {
    let pick = action("pick", "choose", json!({ "option": "b", "n": 2 }));
    let text = message::action_message(&pick, Some("Chose B"));
    assert!(text.starts_with("Chose B\n\n```a2ui-action\n"), "{text}");
    let click = message::action_of(&text).unwrap();
    assert_eq!((click.label.as_str(), &click.action), ("Chose B", &pick));
    assert_eq!(message::action_of(&message::action_message(&pick, None)).unwrap().label, "Chose “choose”");
    assert_eq!(message::action_of(&message::action_message(&pick, Some("Two\nlines"))).unwrap().label, "Two lines");
    for text in ["hello", "x\n\n```a2ui-action\nnot json\n```", "x\n\n```a2ui-action\n{\"name\":\"a\"}\n```"] {
        assert!(message::action_of(text).is_none(), "{text}");
    }
}

#[test]
fn clicks_come_with_what_was_written_after_them() {
    let (a, b) = (action("s", "save", json!({ "x": 1 })), action("t", "skip", json!({})));
    let (clicks, rest) = message::clicks_of(&format!("{}\n\nalso rename it", message::action_message(&a, Some("Clicked “Save”")))).unwrap();
    assert_eq!((clicks[0].label.as_str(), &clicks[0].action, rest.as_str()), ("Clicked “Save”", &a, "also rename it"));
    let two = format!("{}\n\n{}", message::action_message(&a, None), message::action_message(&b, None));
    let (clicks, rest) = message::clicks_of(&two).unwrap();
    assert_eq!((clicks.iter().map(|c| c.action.surface.as_str()).collect::<Vec<_>>(), rest.as_str()), (vec!["s", "t"], ""));
    assert!(message::action_of(&format!("{}\n\nalso", message::action_message(&a, None))).is_none());
    assert!(message::clicks_of("no clicks here").is_none());
}

#[test]
fn what_is_too_deep_or_too_much_is_refused() {
    // Within half the stack that an app's first thread has.
    std::thread::Builder::new().stack_size(4 << 20).spawn(too_deep_or_too_much).unwrap().join().unwrap();
}

fn too_deep_or_too_much() {
    let refused = |source: &str| compile(source, "s").and_then(|m| surface::Board::default().check(&m)).unwrap_err();
    let nested = |open: &str, close: &str, n: usize| format!("{}\"x\"{}", open.repeat(n), close.repeat(n));
    for (open, close) in [("[", "]"), ("{a: ", "}"), ("?length(", ")"), ("Card(", ")"), ("formatString(value=", ")")] {
        for n in [60, 159, 160, 50_000] {
            let why = refused(&format!("$/a = {}\nroot = {}", nested(open, close, n), nested(open, close, n)));
            assert_eq!(why.contains("nested more than 160 deep"), n > 159, "{open} {n}: {why}");
        }
    }
    // Never closed.
    assert!(refused(&format!("root = {}", "[".repeat(50_000))).contains("nested more than 160 deep"));
    // Through variables: a long chain of them, and one that doubles each time.
    let chain = |first: &str, of: fn(usize) -> String, n: usize| (1..=n).fold(first.to_string(), |all, i| format!("{all}\nv{i} = {}", of(i - 1)));
    for (chain, why) in [
        (chain("v0 = 1", |i| format!("[v{i}]"), 9_000), "Values are nested more than 160 deep."),
        (chain("v0 = 1", |i| format!("[v{i}, v{i}]"), 60), "There are more than 100000 values, with each variable's value where it is used."),
        ("v0 = [v1]\nv1 = [v2]\nv2 = [v0]".into(), "Variable 'v2' refers to itself through its own value."),
    ] {
        let last = chain.lines().count() - 1;
        assert_eq!(refused(&format!("{chain}\n$/a = v{last}\nroot = Text(\"x\")")), why);
        // What nothing uses is no matter.
        assert!(compile(&format!("{chain}\nroot = Text(\"x\")"), "s").is_ok());
    }
    // Paths make a map in another for each segment.
    let path = |n: usize| "/a".repeat(n);
    let mut data = Data::default();
    assert!(data.set(&path(100), Some(json!(1))).is_ok() && data.get(&path(100)).is_some());
    assert!(data.set(&path(101), Some(json!(1))).unwrap_err().ends_with("it has more than 100 segments."));
    assert!(refused(&format!("${} = 1\nroot = Text(\"x\")", path(50_000))).ends_with("it has more than 100 segments."));
}
