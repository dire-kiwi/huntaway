//! Tool calls as the thread shows them (apps/web/src/components/task/thread/tools.tsx): what each tool did in a few
//! words (`tool_meta`), and its input and result when its row is opened (`tool_input`, `code_block`).

use std::rc::Rc;

use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, div, px,
    rgb,
};
use huntaway_markdown::inline::Breaks;
use huntaway_markdown::select::{Area, untabbed};
use huntaway_widgets::Icon;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use serde_json::Value;

use super::model::{field, list_of, shown};
use super::text::{Drift, Look, frac_text};

/// A tool call's icon, its verb and what it was done to.
pub struct ToolMeta {
    pub icon: Icon,
    pub label: String,
    pub summary: String,
}

fn string_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    field(v, k)?.as_str()
}

/// `p` relative to `cwd`, when it's inside it.
fn rel(p: Option<&str>, cwd: Option<&str>) -> String {
    let p = p.unwrap_or("");
    match cwd {
        Some(cwd) if !cwd.is_empty() => p
            .strip_prefix(cwd)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or(p)
            .to_owned(),
        _ => p.to_owned(),
    }
}

fn meta(icon: Icon, label: &str, summary: String) -> ToolMeta {
    ToolMeta {
        icon,
        label: label.to_owned(),
        summary,
    }
}

/// `toolMeta`: the icon, verb and summary of a call of `name` with `input`.
pub fn tool_meta(name: &str, input: &Value, cwd: Option<&str>) -> ToolMeta {
    let i = input;
    let path = |k| rel(string_of(i, k), cwd);
    match name {
        "Bash" => return meta(Icon::Terminal, "Ran", shown(field(i, "command"))),
        "Read" => return meta(Icon::FileText, "Read", path("file_path")),
        "Edit" | "MultiEdit" => return meta(Icon::Pencil, "Edited", path("file_path")),
        "Write" => return meta(Icon::Pencil, "Wrote", path("file_path")),
        "ApplyPatch" => {
            let changes = list_of(field(i, "changes"));
            let kind = |c: &Value| string_of(c, "kind").unwrap_or("").to_owned();
            let label = if !changes.is_empty() && changes.iter().all(|c| kind(c) == "add") {
                "Wrote"
            } else if changes.iter().all(|c| kind(c) == "delete") {
                "Deleted"
            } else {
                "Edited"
            };
            let summary = changes
                .iter()
                .map(|c| rel(string_of(c, "path"), cwd))
                .collect::<Vec<_>>()
                .join(", ");
            return meta(Icon::Pencil, label, summary);
        }
        "NotebookEdit" => return meta(Icon::Pencil, "Edited", path("notebook_path")),
        "Grep" => {
            let p = string_of(i, "path").filter(|p| !p.is_empty());
            let at = p.map_or(String::new(), |p| format!("  in {}", rel(Some(p), cwd)));
            return meta(
                Icon::Search,
                "Searched",
                format!("{}{at}", shown(field(i, "pattern"))),
            );
        }
        "Glob" => return meta(Icon::Search, "Listed", shown(field(i, "pattern"))),
        "WebFetch" => return meta(Icon::Globe, "Fetched", shown(field(i, "url"))),
        "WebSearch" => return meta(Icon::Globe, "Searched web", shown(field(i, "query"))),
        "Task" | "Agent" => return meta(Icon::Bot, "Subagent", shown(field(i, "description"))),
        "TodoWrite" => {
            let n = list_of(field(i, "todos")).len();
            return meta(Icon::ListChecks, "Updated todos", format!("{n} items"));
        }
        _ => {}
    }
    // The board's own server; mcp__issue_agent__ is its name before the rename to Huntaway.
    let board = name
        .strip_prefix("mcp__huntaway__")
        .or_else(|| name.strip_prefix("mcp__issue_agent__"));
    if let Some(tool) = board {
        if tool == "html_preview" {
            let w = field(i, "width");
            let summary = if w.is_none() {
                String::new()
            } else {
                format!("{}px wide", shown(w))
            };
            return meta(Icon::Eye, "Previewed a page", summary);
        }
        if tool == "html_render" {
            return meta(Icon::Eye, "Showed a page", shown(field(i, "title")));
        }
        let (title, question) = (shown(field(i, "title")), shown(field(i, "question")));
        let more = if !title.is_empty() {
            format!("  \u{201c}{title}\u{201d}")
        } else if !question.is_empty() {
            format!("  {question}")
        } else {
            String::new()
        };
        return meta(Icon::LayoutGrid, "Board", format!("{tool}{more}"));
    }
    if let Some(tool) = name.strip_prefix("mcp__docs__") {
        let what = string_of(i, "title").or_else(|| string_of(i, "slug"));
        let more = what.map_or(String::new(), |w| format!("  \u{201c}{w}\u{201d}"));
        return meta(Icon::BookOpen, "Docs", format!("{tool}{more}"));
    }
    // HE-148, HE-153: the run's images server.
    let images = name
        .strip_prefix("mcp__")
        .and_then(|n| n.strip_prefix(huntaway_shared::images::IMAGES_SERVER))
        .and_then(|n| n.strip_prefix("__"));
    if let Some(tool) = images {
        let label = match tool {
            huntaway_shared::images::GENERATE_IMAGE_TOOL => "Generated an image",
            huntaway_shared::images::EDIT_IMAGE_TOOL => "Edited an image",
            _ => "Images",
        };
        let mut summary = shown(field(i, "title"));
        if summary.is_empty() && label == "Images" {
            summary = tool.to_owned();
        }
        return meta(Icon::Image, label, summary);
    }
    if let Some(tool) = name.strip_prefix("mcp__desktop__") {
        let label = match tool {
            "health" => "Checked the desktop",
            "apps" => "Listed apps",
            "windows" => "Listed windows",
            "read" => "Read a window",
            "screen" => "Looked",
            "zoom" => "Zoomed in",
            "verify" => "Verified",
            "op_status" => "Looked up",
            "act" => "Acted",
            "launch" => "Launched",
            "clipboard" => "Clipboard",
            _ => "Desktop",
        };
        return meta(Icon::Monitor, label, desktop_summary(tool, i));
    }
    let label = name
        .strip_prefix("mcp__")
        .unwrap_or(name)
        .replace("__", " · ");
    meta(Icon::Wrench, &label, String::new())
}

/// `t` cut to `n` characters (UTF-16 units, as JavaScript's), with an ellipsis.
fn clip(t: &str, n: usize) -> String {
    let units: Vec<u16> = t.encode_utf16().collect();
    if units.len() > n {
        format!("{}\u{2026}", String::from_utf16_lossy(&units[..n - 1]))
    } else {
        t.to_owned()
    }
}

/// One step of a desktop `act` call, in a few words.
fn step_says(step: &Value) -> String {
    let a = field(step, "args").unwrap_or(&Value::Null);
    let t = match field(step, "tool") {
        None | Some(Value::Null) => "?".to_owned(),
        v => shown(v),
    };
    match (
        t.as_str(),
        string_of(a, "text"),
        field(a, "value"),
        field(a, "key"),
        field(a, "keys"),
    ) {
        ("type_text" | "type", Some(text), ..) => {
            format!("type \u{201c}{}\u{201d}", clip(text, 40))
        }
        ("set_value", _, Some(v), ..) if !v.is_null() => {
            format!("set \u{201c}{}\u{201d}", clip(&shown(Some(v)), 40))
        }
        ("press_key" | "press", _, _, Some(k), _) if !shown(Some(k)).is_empty() => {
            format!("press {}", shown(Some(k)))
        }
        ("hotkey", _, _, _, Some(Value::Array(keys))) => {
            format!(
                "press {}",
                keys.iter()
                    .map(|k| shown(Some(k)))
                    .collect::<Vec<_>>()
                    .join("+")
            )
        }
        _ => t.replace('_', " "),
    }
}

/// What a desktop call did, in a few words.
fn desktop_summary(tool: &str, input: &Value) -> String {
    let some = |k| field(input, k).filter(|v| !v.is_null());
    let place = match some("pid") {
        Some(pid) => {
            let w =
                some("window_id").map_or(String::new(), |w| format!(", window {}", shown(Some(w))));
            format!("pid {}{w}", shown(Some(pid)))
        }
        None => String::new(),
    };
    match tool {
        "act" => {
            let steps = list_of(field(input, "steps"));
            let listed = steps
                .iter()
                .take(4)
                .map(step_says)
                .collect::<Vec<_>>()
                .join(", ");
            if steps.len() > 4 {
                format!("{listed}, \u{2026} ({} steps)", steps.len())
            } else {
                listed
            }
        }
        "launch" => shown(
            some("name")
                .or_else(|| some("launch_path"))
                .or_else(|| some("bundle_id")),
        ),
        "clipboard" => match string_of(input, "text") {
            Some(t) => format!("copy \u{201c}{}\u{201d}", clip(t, 40)),
            None => "read".into(),
        },
        "read" => {
            let q = shown(some("query"));
            if q.is_empty() {
                place
            } else {
                format!("\u{201c}{q}\u{201d} in {place}")
            }
        }
        "screen" => {
            if place.is_empty() {
                "the whole desktop".into()
            } else {
                place
            }
        }
        "op_status" => shown(some("op_id")),
        "windows" => match some("app") {
            Some(app) if !shown(Some(app)).is_empty() => shown(Some(app)),
            _ => place,
        },
        _ => place,
    }
}

/// A code block's line: 12px on 1.45.
const LINE: f32 = 17.4;

/// Where Chromium puts an edge at `y`: the nearest pixel, a half down.
pub fn snap(y: f32) -> f32 {
    (y + 0.001).round()
}

/// Tools whose input already shows the change, so only an error result is worth showing.
pub fn is_edit_tool(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "ApplyPatch")
}

/// The code blocks' and diffs' background (`bg-[#0c0c10]`).
fn code_bg() -> Hsla {
    rgb(0x0c0c10).into()
}

/// A `<pre>` of the thread's: the mono at 12px on 1.45, in a bordered box (`CodeBlock`). `max`: its most height
/// (`max-h-80` is 320px, `max-h-64` 256px), scrolled past that; `error`: in red. Its text can be selected, and wraps
/// (`whitespace-pre-wrap break-words`).
pub fn code_block(
    id: impl Into<SharedString>,
    text: &str,
    max: f32,
    error: bool,
    drift: Option<&Drift>,
) -> AnyElement {
    let color: Hsla = if error {
        tw::red_300().into()
    } else {
        rgb(0xc9c9d6).into()
    };
    let id: SharedString = id.into();
    let body: AnyElement = if text.is_empty() {
        div()
            .text_color(theme::faint())
            .child(huntaway_a11y::text("(empty)"))
            .into_any_element()
    } else {
        let look = Look::new(theme::MONO, 12., LINE, color).breaks(Breaks::Always);
        let text = frac_text(text.to_owned(), look).at_most(max - 18.);
        match drift {
            Some(d) => text.drift(d),
            None => text,
        }
        .selectable(format!("code:{id}"))
        .into_any_element()
    };
    div()
        .id(gpui::ElementId::Name(id))
        .max_h(px(max))
        .overflow_y_scroll()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(code_bg())
        .p(px(8.))
        .mono()
        .text_size(px(12.))
        .line_height(px(17.4))
        .text_color(color)
        .child(body)
        .into_any_element()
}

/// A diff's lines, each in its colours: removed and added (`EditDiff`, `PatchDiff`). They don't wrap: it scrolls
/// sideways.
fn diff_box(
    lines: Vec<(String, Hsla, Option<Hsla>)>,
    max: Option<f32>,
    id: SharedString,
    drift: &Drift,
) -> AnyElement {
    // Each line as tall as Chromium snaps it where it is.
    let mut at = drift.now() + 9.;
    let heights: Vec<f32> = (0..lines.len())
        .map(|_| {
            let h = snap(at + LINE) - snap(at);
            at += LINE;
            drift.add(LINE - h);
            h
        })
        .collect();
    let texts: Vec<SharedString> = lines.iter().map(|(t, ..)| t.clone().into()).collect();
    let area = Area::new(format!("diff:{id}"), Rc::new(texts));
    let rows = lines
        .into_iter()
        .zip(heights)
        .enumerate()
        .map(|(i, ((text, color, bg), h))| {
            let text = SharedString::from(untabbed(&text).into_owned());
            div()
                .h(px(h))
                .text_color(color)
                .when_some(bg, |d, bg| d.bg(bg))
                .child(area.line(i, StyledText::new(text)))
        });
    let rows = div().whitespace_nowrap().children(rows);
    let mut scroller = div().id(gpui::ElementId::Name(id)).overflow_x_scroll();
    // The wheel scrolls the thread, not the diff sideways.
    scroller.style().restrict_scroll_to_axis = Some(true);
    scroller
        .when_some(max, |d, m| d.max_h(px(m)).overflow_y_scroll())
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(code_bg())
        .p(px(8.))
        .mono()
        .text_size(px(12.))
        .line_height(px(17.4))
        .child(area.wrap(rows))
        .into_any_element()
}

fn removed() -> (Hsla, Option<Hsla>) {
    (tw::red_300().into(), Some(alpha(tw::red_500(), 0.1)))
}

fn added() -> (Hsla, Option<Hsla>) {
    (
        tw::emerald_300().into(),
        Some(alpha(tw::emerald_500(), 0.1)),
    )
}

fn edit_diff(old: &str, new: &str, id: SharedString, drift: &Drift) -> AnyElement {
    let (rc, rb) = removed();
    let (ac, ab) = added();
    let mut lines: Vec<(String, Hsla, Option<Hsla>)> = old
        .split('\n')
        .map(|l| (format!("- {l}"), rc, rb))
        .collect();
    lines.extend(new.split('\n').map(|l| (format!("+ {l}"), ac, ab)));
    diff_box(lines, None, id, drift)
}

/// A unified diff's line's colours.
fn line_tone(l: &str) -> (Hsla, Option<Hsla>) {
    if l.starts_with('+') && !l.starts_with("+++") {
        added()
    } else if l.starts_with('-') && !l.starts_with("---") {
        removed()
    } else if l.starts_with("@@") {
        (theme::faint().into(), None)
    } else {
        (rgb(0xc9c9d6).into(), None)
    }
}

fn patch_diff(change: &Value, id: SharedString, drift: &Drift) -> Div {
    let diff = shown(field(change, "diff"));
    let diff = diff.strip_suffix('\n').unwrap_or(&diff);
    let kind = match string_of(change, "kind") {
        Some("add") => "new ",
        Some("delete") => "deleted ",
        _ => "",
    };
    let moved = match field(change, "move_path") {
        Some(m) if !shown(Some(m)).is_empty() => format!(" \u{2192} {}", shown(Some(m))),
        _ => String::new(),
    };
    div()
        .child(
            div()
                .mb(px(4.))
                .mono()
                .text_size(px(11.5))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "{kind}{}{moved}",
                    shown(field(change, "path"))
                ))),
        )
        .child(diff_box(
            diff.split('\n')
                .map(|l| {
                    let (c, b) = line_tone(l);
                    (l.to_owned(), c, b)
                })
                .collect(),
            Some(320.),
            id,
            drift,
        ))
}

/// A list of objects in a tool's input.
fn objects(v: Option<&Value>) -> impl Iterator<Item = &Value> {
    list_of(v).iter()
}

/// A tool's input as its row shows it opened (`ToolInput`): a command, a diff, a file's content, a todo list, or its
/// JSON.
pub fn tool_input(id: &str, name: &str, input: &Value, drift: &Drift) -> AnyElement {
    let i = input;
    let key = |n: &str| SharedString::from(format!("{id}-{n}"));
    match name {
        "Bash" => code_block(
            key("in"),
            &shown(field(i, "command")),
            320.,
            false,
            Some(drift),
        ),
        "ApplyPatch" => div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(
                objects(field(i, "changes"))
                    .enumerate()
                    .map(|(n, c)| patch_diff(c, key(&format!("p{n}")), drift)),
            )
            .into_any_element(),
        "Edit" => edit_diff(
            &shown(field(i, "old_string")),
            &shown(field(i, "new_string")),
            key("in"),
            drift,
        ),
        "MultiEdit" => div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(objects(field(i, "edits")).enumerate().map(|(n, e)| {
                edit_diff(
                    &shown(field(e, "old_string")),
                    &shown(field(e, "new_string")),
                    key(&format!("e{n}")),
                    drift,
                )
            }))
            .into_any_element(),
        "Write" => code_block(
            key("in"),
            &shown(field(i, "content")),
            256.,
            false,
            Some(drift),
        ),
        "TodoWrite" => todo_list(id, i, drift),
        _ => code_block(key("in"), &pretty_json(i), 320., false, Some(drift)),
    }
}

/// A todo list (TodoWrite's input): ✓ done and struck through, ◐ in progress, ○ to do.
pub fn todo_list(id: &str, input: &Value, drift: &Drift) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(12.5))
        .children(objects(field(input, "todos")).enumerate().map(|(n, t)| {
            let status = string_of(t, "status").unwrap_or("");
            let done = status == "completed";
            let mark = match status {
                "completed" => "\u{2713}",
                "in_progress" => "\u{25d0}",
                _ => "\u{25cb}",
            };
            let color: Hsla = if done {
                theme::faint().into()
            } else {
                theme::fg().into()
            };
            let mut look = Look::new(theme::SANS, 12.5, 18.75, color);
            look.strike = done;
            div()
                .flex()
                .gap(px(8.))
                .text_color(color)
                // The mark on the first line, its own line box not counted: the text sets the row's height.
                .child(
                    div()
                        .flex_none()
                        .h(px(0.))
                        .line_height(px(18.75))
                        .child(huntaway_a11y::text(mark)),
                )
                .child(
                    div().min_w_0().child(
                        frac_text(shown(field(t, "content")), look.normal())
                            .drift(drift)
                            .selectable(format!("todo:{id}:{n}")),
                    ),
                )
        }))
        .into_any_element()
}

/// `JSON.stringify(value, null, 2)`.
pub fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

use gpui::prelude::FluentBuilder as _;
use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn says_what_each_tool_did() {
        let m = tool_meta("Read", &json!({"file_path": "/w/src/a.ts"}), Some("/w"));
        assert_eq!((m.label.as_str(), m.summary.as_str()), ("Read", "src/a.ts"));
        let m = tool_meta(
            "Grep",
            &json!({"pattern": "x", "path": "/w/src"}),
            Some("/w"),
        );
        assert_eq!(m.summary, "x  in src");
        let m = tool_meta("mcp__huntaway__create_task", &json!({"title": "T"}), None);
        assert_eq!(
            (m.label.as_str(), m.summary.as_str()),
            ("Board", "create_task  \u{201c}T\u{201d}")
        );
        let m = tool_meta("mcp__github__get_issue", &json!({}), None);
        assert_eq!(m.label, "github · get_issue");
        let m = tool_meta(
            "mcp__desktop__act",
            &json!({"steps": [{"tool": "type_text", "args": {"text": "hi"}}, {"tool": "hotkey", "args": {"keys": ["ctrl", "s"]}}]}),
            None,
        );
        assert_eq!(m.summary, "type \u{201c}hi\u{201d}, press ctrl+s");
        let image = |tool: &str, input| {
            let m = tool_meta(&format!("mcp__images__{tool}"), &input, None);
            (m.label, m.summary)
        };
        let said = |label: &str, summary: &str| (label.to_owned(), summary.to_owned());
        assert_eq!(
            image("generate_image", json!({"title": "Barn"})),
            said("Generated an image", "Barn")
        );
        assert_eq!(image("edit_image", json!({})), said("Edited an image", ""));
        assert_eq!(
            image("list_images", json!({})),
            said("Images", "list_images")
        );
        let m = tool_meta("TodoWrite", &json!({"todos": [{}, {}]}), None);
        assert_eq!(m.summary, "2 items");
    }
}
