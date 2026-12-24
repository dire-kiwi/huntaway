//! Interactive replies: a form as it is filled in, what else a reply can draw, and how a reply stands that was used,
//! drawn again or written wrong.

use serde_json::{Value, json};

use super::talk::put;
use super::{State, TASK, ago, task_ref};
use crate::interactive;

pub(crate) const FORM: &str = r#"surface("release")
$/form/title = "Rune desktop app"
$/form/notes = ""
$/form/channel = ["beta"]
$/form/platforms = ["linux", "mac"]
$/form/signed = true
$/form/share = 25
$/form/when = "2026-11-20T09:30:00Z"
title = TextField("Title", $/form/title, "What is it called?", "shortText", checks=[?required("Give it a title")])
notes = TextField("Notes", $/form/notes, "What changed", "longText")
channel = ChoicePicker("Channel", "mutuallyExclusive", [{label: "Stable", value: "stable"}, {label: "Beta", value: "beta"}, {label: "Nightly", value: "nightly"}], $/form/channel)
platforms = ChoicePicker("Platforms", "multipleSelection", [{label: "Linux", value: "linux"}, {label: "macOS", value: "mac"}, {label: "Windows", value: "win"}], $/form/platforms, "chips")
signed = CheckBox("Sign the packages", $/form/signed)
share = Slider("Share of people who get it first", 0, 100, $/form/share, 20)
when = DateTimeInput($/form/when, true, true, label="When")
sides = Row([Column([channel], weight=1), Column([platforms, signed], weight=1)], align="start")
save = Button(Text("Release it"), "primary", Event("release", {title: $/form/title, channel: $/form/channel, share: $/form/share}))
later = Button(Text("Not now"), "borderless", Event("later", {}))
root = Card(Column([Text("**Release** the desktop app"), title, notes, sides, share, when, Row([save, later])]))"#;

pub(crate) const CARDS: &str = r#"surface("cards")
$/checks = [{name: "lint", state: "passed", icon: "check"}, {name: "e2e", state: "failed on hosts", icon: "error"}, {name: "ui", state: "still running", icon: "refresh"}]
line = Row([Icon($icon), Text($name), Text($state, "caption")])
checks = List(_template($/checks, line))
about = Column([Text("The checks of `HE-179`, *as they are now*."), Text("Asked a minute ago", "caption"), Image("https://example.com/plan.png", "The plan as a picture")])
more = Modal(Button(Row([Icon("info"), Text("What failed")]), action=Event("open")), Column([Text("`hosts.test.ts` lost its socket after 23 s."), Button(Text("Run it again"), "primary", Event("rerun", {test: "hosts"}))]))
root = Card(Column([Tabs([{title: "Checks", child: checks}, {title: "About", child: about}]), Divider(), Row([more, Button(Text("Open the run"), "default", openUrl("https://example.com/runs/1"))])]))"#;

fn block(source: &str) -> String {
    format!("<a2ui>\n{source}\n</a2ui>")
}

fn reply(id: &str, text: &str) -> Value {
    json!({ "id": id, "type": "assistant_message", "created_at": ago(5), "text": text })
}

fn asked(id: &str, text: &str) -> Value {
    json!({ "id": id, "type": "user_message", "created_at": ago(6), "text": text })
}

fn act(label: &str, surface: &str, name: &str, context: &Value) -> String {
    let action = json!({ "surfaceId": surface, "name": name, "sourceComponentId": "b", "context": context });
    format!("{label}\n\n```a2ui-action\n{action}\n```")
}

pub(crate) fn form(s: &mut State) {
    let text = format!("Fill this in and I'll release it.\n{}\nNothing goes out before you press the button.", block(FORM));
    put(s, json!([asked("legacy:40", "Release the app"), reply("legacy:41", &text)]), json!([]));
}

pub(crate) fn cards(s: &mut State) {
    put(s, json!([asked("legacy:40", "How are the checks?"), reply("legacy:41", &block(CARDS))]), json!([]));
}

/// The dialog that the card opens.
pub(super) fn dialog(s: &mut State) {
    cards(s);
    interactive::open(s, &task_ref(TASK), "cards", "more");
}

/// Blocks that were used, drawn again, deleted, cut short and written wrong.
pub(crate) fn stands(s: &mut State) {
    let pick = |id: &str, more: &str, said: &str| {
        block(&format!("surface(\"{id}\"{more})\nroot = Card(Row([Text(\"{said}\"), Button(Text(\"Yes\"), \"primary\", Event(\"yes\", {{}}))]))"))
    };
    put(
        s,
        json!([
            reply("legacy:41", &pick("one", "", "Shall I merge it?")),
            asked("legacy:42", &act("Clicked “Yes”", "one", "yes", &json!({ "branch": "main", "squash": true }))),
            reply("legacy:43", &format!("{}\n{}", pick("two", "", "And tag it?"), pick("three", "", "Or wait?"))),
            reply("legacy:44", &format!("{}\n{}", pick("two", ", update=true", "And tag it as 1.0?"), block("deleteSurface(\"three\")"))),
            reply("legacy:45", &block("surface(\"four\")\nroot = Crad(Text(\"Hi\"))")),
            reply("legacy:46", "<a2ui>\nsurface(\"five\")\nroot = Text(\"Hi"),
        ]),
        json!([]),
    );
    crate::thread::toggle(s, &task_ref(TASK), "legacy:42#0");
}
