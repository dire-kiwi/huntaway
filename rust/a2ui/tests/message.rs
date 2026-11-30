//! Splitting a reply and the messages a click sends: the TypeScript's answers for the same texts
//! (`tests/fixtures/message.json`, from `scripts/fixtures.mjs`), and the cases of packages/a2ui/test/message.test.ts.

use huntaway_a2ui::message::{
    Action, Segment, action_message, action_of, clicks_of, close_of, has_block, segments,
};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/message.json")).unwrap()
}

fn action_json(a: &Action) -> Value {
    serde_json::to_value(a).unwrap()
}

#[test]
fn segments_are_the_typescripts() {
    for case in fixture()["segments"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let got = serde_json::to_value(segments(text)).unwrap();
        assert_eq!(got, case["segments"], "segments of {text:?}");
        assert_eq!(
            Value::Bool(has_block(text)),
            case["hasBlock"],
            "has_block of {text:?}"
        );
    }
}

#[test]
fn close_of_is_the_typescripts() {
    for case in fixture()["closeOf"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let from = case["from"].as_u64().unwrap() as usize;
        assert_eq!(
            close_of(text, from)
                .map(|c| json!(c))
                .unwrap_or(Value::Null),
            case["close"],
            "close_of({text:?}, {from})"
        );
    }
}

#[test]
fn action_messages_are_the_typescripts() {
    for case in fixture()["actionMessage"].as_array().unwrap() {
        let action: Action = serde_json::from_value(case["action"].clone()).unwrap();
        assert_eq!(
            action_message(&action, case["label"].as_str()),
            case["message"].as_str().unwrap()
        );
    }
}

#[test]
fn clicks_are_the_typescripts() {
    for case in fixture()["clicks"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        assert_eq!(
            serde_json::to_value(clicks_of(text)).unwrap(),
            case["clicks"],
            "clicks_of({text:?})"
        );
        assert_eq!(
            serde_json::to_value(action_of(text)).unwrap(),
            case["action"],
            "action_of({text:?})"
        );
    }
}

// message.test.ts

#[test]
fn leaves_a_reply_without_a_block_as_markdown() {
    assert_eq!(
        segments("Just **text**."),
        vec![Segment::Markdown {
            text: "Just **text**.".into(),
            offset: 0
        }]
    );
}

#[test]
fn splits_prose_and_a_block() {
    let text = "Pick one:\n<a2ui>\nsurface(\"pick\")\nroot = Text(\"Hi\")\n</a2ui>\nThanks.";
    assert_eq!(
        segments(text),
        vec![
            Segment::Markdown {
                text: "Pick one:\n".into(),
                offset: 0
            },
            Segment::A2ui {
                source: "surface(\"pick\")\nroot = Text(\"Hi\")".into(),
                closed: true,
                offset: 10
            },
            Segment::Markdown {
                text: "\nThanks.".into(),
                offset: 58
            },
        ]
    );
}

#[test]
fn keeps_two_blocks_apart() {
    let text = "<a2ui>\nroot = Text(\"a\")\n</a2ui>\nand\n<a2ui>\nroot = Text(\"b\")\n</a2ui>";
    let kinds: Vec<bool> = segments(text)
        .iter()
        .map(|s| matches!(s, Segment::A2ui { .. }))
        .collect();
    assert_eq!(kinds, vec![true, false, true]);
}

#[test]
fn gives_a_block_still_streaming_in_as_unclosed() {
    let s = segments("Here:\n<a2ui>\nroot = Card(Text(\"half");
    assert!(matches!(s[1], Segment::A2ui { closed: false, .. }));
}

#[test]
fn doesnt_end_a_block_at_a_tag_inside_an_express_string_or_comment() {
    let text = "<a2ui>\nroot = Text(\"</a2ui> is the tag\") # not </a2ui> here\nx = Text(\"\"\"\n</a2ui>\n\"\"\")\n</a2ui>\nafter";
    let parts = segments(text);
    let Segment::A2ui {
        source,
        closed: true,
        ..
    } = &parts[0]
    else {
        panic!("{parts:?}")
    };
    assert!(source.ends_with("</a2ui>\n\"\"\")"));
    assert!(matches!(&parts[1], Segment::Markdown { text, .. } if text == "\nafter"));
}

#[test]
fn leaves_a_block_shown_in_a_code_fence_or_mid_line_as_markdown() {
    let fenced =
        "Write it like this:\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>\n```\n~~~md\n<a2ui>\n~~~";
    assert_eq!(
        segments(fenced),
        vec![Segment::Markdown {
            text: fenced.into(),
            offset: 0
        }]
    );
    assert!(!has_block(fenced));
    let inline = "The tag is `<a2ui>`, then the Express.";
    assert_eq!(
        segments(inline),
        vec![Segment::Markdown {
            text: inline.into(),
            offset: 0
        }]
    );
}

#[test]
fn finds_a_block_after_a_fence_closes() {
    let text = "```js\nconst a = \"<a2ui>\"\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>";
    let kinds: Vec<bool> = segments(text)
        .iter()
        .map(|s| matches!(s, Segment::A2ui { .. }))
        .collect();
    assert_eq!(kinds, vec![false, true]);
}

#[test]
fn skips_raw_strings_which_have_no_escapes() {
    let src = "root = Text(r\"a\\\") </a2ui>";
    assert_eq!(close_of(src, 0), src.find("</a2ui>"));
}

fn action(surface: &str, name: &str, source: &str, context: Value) -> Action {
    Action {
        surface_id: surface.into(),
        name: name.into(),
        source_component_id: source.into(),
        context: context.as_object().unwrap().clone(),
    }
}

#[test]
fn round_trips_the_message_a_click_sends() {
    let a = action("pick", "choose", "b1", json!({ "option": "b", "n": 2 }));
    let text = action_message(&a, Some("Chose B"));
    assert!(text.starts_with("Chose B\n\n```a2ui-action\n"));
    let click = action_of(&text).unwrap();
    assert_eq!(click.label, "Chose B");
    assert_eq!(action_json(&click.action), action_json(&a));
    assert_eq!(
        action_of(&action_message(&a, None)).unwrap().label,
        "Chose “choose”"
    );
}

#[test]
fn reads_no_action_from_any_other_message() {
    assert!(action_of("hello").is_none());
    assert!(action_of("x\n\n```a2ui-action\nnot json\n```").is_none());
    assert!(action_of("x\n\n```a2ui-action\n{\"name\":\"a\"}\n```").is_none());
}

#[test]
fn ends_a_block_whose_express_leaves_a_string_open_at_a_later_close_line() {
    let parts = segments("<a2ui>\nsurface(\"c\")\nroot = Text(\"5\" tall\")\n</a2ui>\nAfter text");
    assert!(matches!(parts[0], Segment::A2ui { closed: true, .. }));
    assert!(matches!(&parts[1], Segment::Markdown { text, .. } if text == "\nAfter text"));
}

#[test]
fn knows_double_dash_line_comments() {
    let parts = segments("<a2ui>\nsurface(\"c\")\n-- say \"hi\nroot = Text(\"x\")\n</a2ui>\nAfter");
    assert!(
        matches!(&parts[0], Segment::A2ui { closed: true, source, .. } if source == "surface(\"c\")\n-- say \"hi\nroot = Text(\"x\")")
    );
}

#[test]
fn reads_a_click_followed_by_text_and_two_clicks_joined() {
    let a = action("s", "save", "b", json!({ "x": 1 }));
    let b = action("t", "skip", "c", json!({}));
    let found = clicks_of(&format!(
        "{}\n\nalso rename it",
        action_message(&a, Some("Clicked “Save”"))
    ))
    .unwrap();
    assert_eq!(found.clicks.len(), 1);
    assert_eq!(found.clicks[0].label, "Clicked “Save”");
    assert_eq!(found.rest, "also rename it");
    let two = clicks_of(&format!(
        "{}\n\n{}",
        action_message(&a, None),
        action_message(&b, None)
    ))
    .unwrap();
    assert_eq!(
        two.clicks
            .iter()
            .map(|c| c.action.surface_id.as_str())
            .collect::<Vec<_>>(),
        vec!["s", "t"]
    );
    assert_eq!(two.rest, "");
    assert!(action_of(&format!("{}\n\nalso", action_message(&a, None))).is_none());
    assert!(clicks_of("no clicks here").is_none());
}

#[test]
fn keeps_a_label_on_one_line() {
    let a = action("s", "save", "b", json!({ "x": 1 }));
    assert_eq!(
        clicks_of(&action_message(&a, Some("Two\nlines")))
            .unwrap()
            .clicks[0]
            .label,
        "Two lines"
    );
}

// A click's JSON is read as JSON.parse reads it: a value an agent cut in the middle of an emoji (a lone surrogate
// escape) is the replacement character, not a click lost (HE-141).
#[test]
fn a_click_with_a_cut_emoji_is_still_a_click() {
    let mut context = serde_json::Map::new();
    context.insert("q".into(), serde_json::Value::String("abc".into()));
    let action = Action {
        surface_id: "s".into(),
        name: "pick".into(),
        source_component_id: "b".into(),
        context,
    };
    let text = action_message(&action, Some("Pick")).replace(r#""abc""#, r#""abc\ud83d""#);
    assert!(text.contains(r"\ud83d"), "{text}");
    let click = action_of(&text).expect("a click");
    assert_eq!(click.action.context["q"], "abc\u{FFFD}");
}
