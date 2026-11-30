//! Interactive replies (HE-77; A2ui.tsx, A2uiView.tsx and catalog.tsx): an agent's reply with `<a2ui>` blocks is its
//! Markdown and its blocks, each drawn from the thread's one `ThreadSurfaces` (huntaway-a2ui: a later block can update
//! an earlier one's surface), with A2UI's basic catalog (v1.0) in the board's own controls. A click on a surface sends
//! the agent the user's message `action_message` writes (`tasks.send`); the surface is locked from then until the
//! agent draws it again. A user's message that holds clicks shows them as the clicks, with what they sent behind each.
//!
//! The binder is `@a2ui/web_core`'s, as far as the catalog's components use it: a value bound to the data (`{"@path"}`,
//! relative inside a template), a function call (`{"@call"}`: the basic catalog's checks, `formatString`, `and`, `or`,
//! `not`, `@index`; the formatting ones give their value back), a component's `checks` (whether it's valid, and the
//! first message), a template's children (`{componentId, path}`), and a control's value written back to the data.
//! What isn't drawn: a video or a sound written into the block (a link to it, as one from the web is).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, Styled, Window, div, prelude::*, px,
};
use huntaway_a2ui::express::processor::Surface;
use huntaway_a2ui::thread::BlockView;
use huntaway_a2ui::{
    Action, Segment, ThreadEntry, ThreadSurfaces, action_message, clicks_of, segments,
};
use huntaway_a11y::A11yExt as _;
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_widgets::controls::{Button, Checkbox, Variant};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use super::super::ThreadView;
use super::super::model::Row;
use super::super::tools::code_block;
use super::{id, t};

/// How deep a surface's components may nest before the rest isn't drawn.
const MAX_DEPTH: usize = 50;
/// The most children a template makes.
const MAX_CHILDREN: usize = 10_000;

/// The thread's interactive replies: its surfaces, and what the controls on them keep.
#[derive(Default)]
pub(in crate::thread) struct A2ui {
    surfaces: Option<ThreadSurfaces>,
    entries: Vec<ThreadEntry>,
    /// A Tabs' tab shown, by its component (and template base).
    tabs: HashMap<String, usize>,
    /// The Modal open: its surface and component (and base).
    modal: Option<(String, String, String)>,
    /// The blocks whose source is shown (a block that doesn't draw), and the clicks opened to what they sent.
    opened: HashSet<String>,
    /// Each data-bound field: its surface, data path and whether it holds a number.
    bindings: HashMap<String, (String, String, bool)>,
    /// The fields made read-only, their surface locked.
    read_only: HashSet<String>,
    /// Where each slider's track was drawn.
    sliders: HashMap<String, gpui::Bounds<gpui::Pixels>>,
}

// ---------- the binder ----------

/// Whether `v` is a value to work out: a data binding or a function call.
fn is_dynamic(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        o.contains_key("@path")
            || o.contains_key("path")
            || o.contains_key("@call")
            || o.contains_key("call")
    })
}

/// A data path, `path` relative to `base` unless it starts at the root.
fn abs_path(path: &str, base: &str) -> String {
    if path.starts_with('/') {
        return path.to_owned();
    }
    let base = base.trim_end_matches('/');
    match path {
        "" | "." => {
            if base.is_empty() {
                "/".into()
            } else {
                base.to_owned()
            }
        }
        p => format!("{base}/{p}"),
    }
}

/// The surface and the template base its values are worked out in.
struct Scope<'a> {
    surface: &'a Surface,
    base: &'a str,
}

impl Scope<'_> {
    fn get(&self, path: &str) -> Value {
        self.surface
            .get(&abs_path(path, self.base))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `v` worked out: a binding's data, a call's answer, an object's or list's members in turn; else `v`.
    fn resolve(&self, v: &Value) -> Value {
        self.resolve_at(v, 0)
    }

    fn resolve_at(&self, v: &Value, depth: usize) -> Value {
        if depth > MAX_DEPTH {
            return Value::Null;
        }
        match v {
            Value::Object(o) if is_dynamic(v) => {
                if let Some(p) = o
                    .get("@path")
                    .or_else(|| o.get("path"))
                    .and_then(Value::as_str)
                {
                    return self.get(p);
                }
                let name = o
                    .get("@call")
                    .or_else(|| o.get("call"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args = o
                    .get("args")
                    .map(|a| self.resolve_at(a, depth + 1))
                    .unwrap_or(Value::Null);
                self.call(name, &args)
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), self.resolve_at(v, depth + 1)))
                    .collect(),
            ),
            Value::Array(a) => {
                Value::Array(a.iter().map(|v| self.resolve_at(v, depth + 1)).collect())
            }
            _ => v.clone(),
        }
    }

    /// The basic catalog's functions (and `@index`).
    fn call(&self, name: &str, args: &Value) -> Value {
        let arg = |k: &str| args.get(k).cloned().unwrap_or(Value::Null);
        let num = |k: &str| args.get(k).and_then(Value::as_f64);
        let valid = |ok: bool, message: &str| {
            if ok {
                json!({ "valid": true })
            } else {
                json!({ "valid": false, "message": message })
            }
        };
        match name {
            "required" => {
                let v = arg("value");
                let ok = !(v.is_null()
                    || v.as_str() == Some("")
                    || v.as_array().is_some_and(Vec::is_empty));
                valid(ok, "This field is required.")
            }
            "regex" => {
                let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
                let text = text_of(&arg("value"));
                match regex::Regex::new(pattern) {
                    Ok(re) => valid(re.is_match(&text), "Value does not match required pattern."),
                    Err(_) => valid(false, "Value does not match required pattern."),
                }
            }
            "length" => {
                let v = arg("value");
                let len = v
                    .as_str()
                    .map(|s| s.encode_utf16().count())
                    .or_else(|| v.as_array().map(Vec::len))
                    .unwrap_or(0) as f64;
                match (num("min"), num("max")) {
                    (Some(min), _) if len < min => {
                        json!({ "valid": false, "message": format!("Minimum length is {}.", js_num(min)) })
                    }
                    (_, Some(max)) if len > max => {
                        json!({ "valid": false, "message": format!("Maximum length is {}.", js_num(max)) })
                    }
                    _ => json!({ "valid": true }),
                }
            }
            "numeric" => {
                let v = arg("value");
                let n = v
                    .as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()));
                match (n, num("min"), num("max")) {
                    (None, _, _) => {
                        json!({ "valid": false, "message": "Value must be a valid number." })
                    }
                    (Some(n), Some(min), _) if n < min => {
                        json!({ "valid": false, "message": format!("Minimum value is {}.", js_num(min)) })
                    }
                    (Some(n), _, Some(max)) if n > max => {
                        json!({ "valid": false, "message": format!("Maximum value is {}.", js_num(max)) })
                    }
                    _ => json!({ "valid": true }),
                }
            }
            "email" => {
                let ok = arg("value").as_str().is_some_and(is_email);
                valid(
                    ok,
                    "Please enter a valid email address (e.g. user@example.com).",
                )
            }
            "and" => Value::Bool(list(&arg("values")).iter().all(truthy)),
            "or" => Value::Bool(list(&arg("values")).iter().any(truthy)),
            "not" => Value::Bool(!truthy(&arg("value"))),
            "formatString" => Value::String(self.format_string(&text_of(&arg("value")))),
            "formatNumber" | "formatCurrency" | "formatDate" => {
                Value::String(text_of(&arg("value")))
            }
            "pluralize" => {
                let n = num("value").unwrap_or(0.);
                let pick = if n == 1. { arg("one") } else { arg("other") };
                Value::String(text_of(&pick))
            }
            "@index" | "index" => {
                let last = self.base.rsplit('/').next().unwrap_or("");
                last.parse::<f64>().map_or(Value::Null, |n| json!(n))
            }
            _ => Value::Null,
        }
    }

    /// `formatString`: `${path}` replaced by the data's value there.
    fn format_string(&self, template: &str) -> String {
        let mut out = String::new();
        let mut rest = template;
        while let Some(at) = rest.find("${") {
            out.push_str(&rest[..at]);
            let after = &rest[at + 2..];
            match after.find('}') {
                Some(end) => {
                    let path = after[..end].trim();
                    out.push_str(&text_of(&self.get(path)));
                    rest = &after[end + 1..];
                }
                None => {
                    out.push_str(&rest[at..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// A component's checks: whether it's valid, and the messages of the checks it fails.
    fn checks(&self, props: &Map<String, Value>) -> (bool, Vec<String>) {
        let mut errors = vec![];
        for rule in list(props.get("checks").unwrap_or(&Value::Null)) {
            let condition = rule.get("condition").unwrap_or(&rule);
            let message = rule
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let path_bound = condition.get("@path").is_some() && condition.get("@call").is_none();
            let got = self.resolve(condition);
            let (ok, said) = match got.as_object().filter(|o| o.contains_key("valid")) {
                Some(o) => (
                    truthy(o.get("valid").unwrap_or(&Value::Null)),
                    o.get("message").and_then(Value::as_str).map(str::to_owned),
                ),
                None => (truthy(&got), None),
            };
            if !ok {
                let msg = if path_bound {
                    said.or(message)
                } else {
                    message.or(said)
                };
                errors.push(msg.unwrap_or_else(|| "Validation failed".into()));
            }
        }
        (errors.is_empty(), errors)
    }

    /// A component's children: ids, or a template's (`{componentId, path}`), each with the data path it's drawn at.
    fn children(&self, v: Option<&Value>) -> Vec<(String, String)> {
        match v {
            Some(Value::Array(ids)) => ids
                .iter()
                .filter_map(|c| match c {
                    Value::String(s) => Some((s.clone(), self.base.to_owned())),
                    Value::Object(o) => Some((
                        o.get("id")?.as_str()?.to_owned(),
                        o.get("basePath")
                            .and_then(Value::as_str)
                            .unwrap_or(self.base)
                            .to_owned(),
                    )),
                    _ => None,
                })
                .collect(),
            Some(Value::Object(o)) => {
                let (Some(cid), Some(path)) = (
                    o.get("componentId").and_then(Value::as_str),
                    o.get("path").and_then(Value::as_str),
                ) else {
                    return vec![];
                };
                let at = abs_path(path, self.base);
                let n = self
                    .surface
                    .get(&at)
                    .and_then(Value::as_array)
                    .map_or(0, |a| a.len().min(MAX_CHILDREN));
                (0..n)
                    .map(|i| (cid.to_owned(), format!("{}/{i}", at.trim_end_matches('/'))))
                    .collect()
            }
            _ => vec![],
        }
    }
}

fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// JavaScript's truthiness, and a check's result by its `valid`.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0. && !n.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Object(o) if o.contains_key("valid") => {
            truthy(o.get("valid").unwrap_or(&Value::Null))
        }
        _ => true,
    }
}

/// A number as JavaScript writes it.
fn js_num(n: f64) -> String {
    if n.fract() == 0. && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A value as text (`String(v)`; nothing for none).
fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => js_num(n.as_f64().unwrap_or(0.)),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// `^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$`.
fn is_email(s: &str) -> bool {
    let Some((user, domain)) = s.split_once('@') else {
        return false;
    };
    let user_ok = !user.is_empty()
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    user_ok
        && !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
}

/// What a DateTimeInput shows in its field (dates.ts' `forInput`).
fn for_input(kind: &str, value: &str) -> String {
    let t = value.find('T');
    let take = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    match kind {
        "time" => take(t.map_or(value, |t| &value[t + 1..]), 5),
        "date" => take(value, 10),
        _ => match t {
            None if value.is_empty() => String::new(),
            None => format!("{}T00:00", take(value, 10)),
            Some(_) => take(value, 16),
        },
    }
}

/// The board's icon for a catalog icon's name (catalog.tsx' `ICONS`).
fn icon_for(name: &str) -> Icon {
    match name {
        "accountCircle" => Icon::CircleUser,
        "add" => Icon::Plus,
        "arrowBack" => Icon::ArrowLeft,
        "arrowForward" => Icon::ArrowRight,
        "attachFile" => Icon::Paperclip,
        "calendarToday" => Icon::Calendar,
        "call" => Icon::Phone,
        "camera" => Icon::Camera,
        "check" => Icon::Check,
        "close" => Icon::X,
        "delete" => Icon::Trash2,
        "download" => Icon::Download,
        "edit" => Icon::Pencil,
        "event" => Icon::CalendarDays,
        "error" => Icon::CircleAlert,
        "fastForward" => Icon::FastForward,
        "favorite" => Icon::Heart,
        "favoriteOff" => Icon::HeartOff,
        "folder" => Icon::Folder,
        "help" => Icon::CircleHelp,
        "home" => Icon::House,
        "info" => Icon::Info,
        "locationOn" => Icon::MapPin,
        "lock" => Icon::Lock,
        "lockOpen" => Icon::LockOpen,
        "mail" => Icon::Mail,
        "menu" => Icon::Menu,
        "moreVert" => Icon::EllipsisVertical,
        "moreHoriz" => Icon::Ellipsis,
        "notificationsOff" => Icon::BellOff,
        "notifications" => Icon::Bell,
        "pause" => Icon::Pause,
        "payment" => Icon::CreditCard,
        "person" => Icon::User,
        "phone" => Icon::Smartphone,
        "photo" => Icon::Image,
        "play" => Icon::Play,
        "print" => Icon::Printer,
        "refresh" => Icon::RefreshCw,
        "rewind" => Icon::Rewind,
        "search" => Icon::Search,
        "send" => Icon::Send,
        "settings" => Icon::Settings,
        "share" => Icon::Share2,
        "shoppingCart" => Icon::ShoppingCart,
        "skipNext" => Icon::SkipForward,
        "skipPrevious" => Icon::SkipBack,
        "star" => Icon::Star,
        "starHalf" => Icon::StarHalf,
        "starOff" => Icon::StarOff,
        "stop" => Icon::Square,
        "upload" => Icon::Upload,
        "visibility" => Icon::Eye,
        "visibilityOff" => Icon::EyeOff,
        "volumeDown" => Icon::Volume1,
        "volumeMute" => Icon::VolumeX,
        "volumeOff" => Icon::VolumeOff,
        "volumeUp" => Icon::Volume2,
        "warning" => Icon::TriangleAlert,
        _ => Icon::Circle,
    }
}

/// Grows in a Row or Column by its `weight`, as the catalog says.
fn grow(d: Div, props: &Map<String, Value>) -> Div {
    match props.get("weight").and_then(Value::as_f64) {
        Some(w) => {
            let mut d = d.flex_basis(px(0.)).min_w_0();
            d.style().flex_grow = Some(w as f32);
            d
        }
        None => d,
    }
}

fn justify(d: Div, v: Option<&str>) -> Div {
    match v {
        Some("center") => d.justify_center(),
        Some("end") => d.justify_end(),
        Some("spaceBetween") => d.justify_between(),
        Some("spaceAround") => d.justify_around(),
        Some("spaceEvenly") => d.justify_evenly(),
        Some("start") => d.justify_start(),
        _ => d,
    }
}

fn align(d: Div, v: Option<&str>) -> Div {
    match v {
        Some("start") => d.items_start(),
        Some("center") => d.items_center(),
        Some("end") => d.items_end(),
        Some("stretch") => d.items_stretch(),
        _ => d,
    }
}

fn str_prop<'a>(props: &'a Map<String, Value>, k: &str) -> &'a str {
    props.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A field's label (`text-xs font-medium text-muted`).
fn label(text: &str) -> Option<AnyElement> {
    (!text.is_empty()).then(|| {
        div()
            .text_tw_xs()
            .medium()
            .text_color(theme::muted())
            .child(huntaway_a11y::text(text.to_owned()))
            .into_any_element()
    })
}

/// A field's first error, once it's not valid.
fn field_error(valid: bool, errors: &[String]) -> Option<AnyElement> {
    errors.first().filter(|_| !valid).map(|e| {
        div()
            .text_tw_xs()
            .text_color(tw::red_400())
            .child(huntaway_a11y::text(e.clone()))
            .into_any_element()
    })
}

/// A link to media on the web (`MediaLink`): never loaded, as a URL can carry a secret out.
fn media_link(url: &str, what: &str, said: &str) -> AnyElement {
    let safe = url.starts_with("http://") || url.starts_with("https://");
    let url = url.to_owned();
    t(13., 19.5)
        .id(id(format!("media:{url}")))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(theme::accent())
        .hover(|s| s.underline())
        .when(safe, |d| {
            d.on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &url))
        })
        .child(icon(Icon::ExternalLink, 13., theme::accent()))
        .child(huntaway_a11y::text(if said.is_empty() {
            what.to_owned()
        } else {
            said.to_owned()
        }))
        .into_any_element()
}

/// An image written into the block (a `data:` URL).
fn data_image(url: &str) -> Option<Arc<gpui::Image>> {
    let rest = url.strip_prefix("data:")?;
    let (head, data) = rest.split_once(',')?;
    let format = match head.split(';').next()?.to_ascii_lowercase().as_str() {
        "image/png" => gpui::ImageFormat::Png,
        "image/jpeg" | "image/jpg" => gpui::ImageFormat::Jpeg,
        "image/gif" => gpui::ImageFormat::Gif,
        "image/webp" => gpui::ImageFormat::Webp,
        "image/svg+xml" => gpui::ImageFormat::Svg,
        _ => return None,
    };
    let bytes = if head.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?
    } else {
        data.as_bytes().to_vec()
    };
    Some(Arc::new(gpui::Image::from_bytes(format, bytes)))
}

impl ThreadView {
    /// The thread's closed blocks and the user's clicks, in order, brought into its surfaces (`entriesOf`, `sync`).
    pub(in crate::thread) fn sync_surfaces(&mut self) {
        let mut entries = vec![];
        for row in &self.model.items {
            match &**row {
                Row::Text { key, text } if text.contains("<a2ui>") => {
                    for s in segments(text) {
                        if let Segment::A2ui {
                            source,
                            closed: true,
                            offset,
                        } = s
                        {
                            entries.push(ThreadEntry::Block {
                                key: format!("{key}@{offset}"),
                                source,
                            });
                        }
                    }
                }
                Row::User { key, text, .. } if text.contains("```a2ui-action") => {
                    for (i, c) in clicks_of(text)
                        .map(|c| c.clicks)
                        .unwrap_or_default()
                        .into_iter()
                        .enumerate()
                    {
                        entries.push(ThreadEntry::Action {
                            key: format!("{key}#{i}"),
                            surface_id: c.action.surface_id,
                        });
                    }
                }
                _ => {}
            }
        }
        let a = &mut self.cards.a2ui;
        if entries.is_empty() && a.surfaces.is_none() {
            return;
        }
        if a.entries != entries || a.surfaces.is_none() {
            a.surfaces
                .get_or_insert_with(ThreadSurfaces::board)
                .sync(&entries);
            a.entries = entries;
        }
    }

    /// An agent's reply that has `<a2ui>` blocks (`Reply`), `key` its row's key.
    pub(super) fn render_reply(
        &mut self,
        key: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parts = segments(text);
        if let [Segment::Markdown { .. }] = parts.as_slice() {
            return self.markdown(key, text, cx).into_any_element();
        }
        let mut out = div().min_w_0().flex().flex_col();
        for p in parts {
            out = match p {
                Segment::Markdown { text, offset } => {
                    out.child(self.markdown(&format!("{key}/md@{offset}"), &text, cx))
                }
                Segment::A2ui {
                    source,
                    closed,
                    offset,
                } => out.child(self.a2ui_block(key, offset, &source, closed, window, cx)),
            };
        }
        out.into_any_element()
    }

    /// One block of a reply (`A2uiBlock`).
    fn a2ui_block(
        &mut self,
        row: &str,
        offset: usize,
        source: &str,
        closed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{row}@{offset}");
        if !closed {
            return self.blocked(
                &key,
                "The block has no closing </a2ui> line: the reply ended before it.",
                source,
                cx,
            );
        }
        let ours = self
            .cards
            .a2ui
            .entries
            .iter()
            .any(|e| matches!(e, ThreadEntry::Block { key: k, .. } if *k == key));
        if !ours {
            // A subagent's reply: its surfaces would be nobody's to answer.
            return code_block(format!("a2ui-src:{key}"), source, 320., false, None);
        }
        let view = self
            .cards
            .a2ui
            .surfaces
            .as_ref()
            .and_then(|s| s.block(&key));
        let note = |text: &str| {
            div()
                .my(px(4.))
                .text_tw_xs()
                .italic()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(text.to_owned()))
                .into_any_element()
        };
        match view {
            None => div()
                .my(px(8.))
                .h(px(64.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.4))
                .into_any_element(),
            Some(BlockView::Failed {
                missing: Some(_), ..
            }) if self.more() => div()
                .my(px(4.))
                .flex()
                .flex_wrap()
                .text_tw_xs()
                .italic()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(
                    "This changes an interactive reply from earlier in the thread.\u{a0}",
                ))
                .child(
                    div()
                        .id(id(format!("{key}:earlier")))
                        .text_color(theme::muted())
                        .underline()
                        .hover(|s| s.text_color(theme::fg()))
                        .on_click(cx.listener(|v, _, _, cx| v.load_older(cx)))
                        .child(huntaway_a11y::text("Load earlier messages")),
                )
                .into_any_element(),
            Some(BlockView::Failed { error, .. }) => self.blocked(&key, &error, source, cx),
            Some(BlockView::Drawn {
                superseded: true, ..
            }) => note("Interactive reply updated below"),
            Some(BlockView::Drawn { removed: true, .. }) => note("Interactive reply removed"),
            Some(BlockView::Drawn { surfaces, .. }) if surfaces.is_empty() => {
                div().into_any_element()
            }
            Some(BlockView::Drawn { surfaces, .. }) => {
                let mut out = div().my(px(8.)).flex().flex_col().gap(px(8.));
                for s in surfaces {
                    let locked = s.answered || s.sending;
                    let Some(root) = self
                        .cards
                        .a2ui
                        .surfaces
                        .as_ref()
                        .and_then(|all| all.surface(&s.id))
                        .map(|surface| surface.root_id.clone())
                    else {
                        continue;
                    };
                    let drawn = self.a2ui_component(&s.id, &root, "", locked, true, 0, window, cx);
                    let status = if s.sending {
                        Some((
                            Some(spinner(11., theme::faint()).into_any_element()),
                            "Sending to the agent\u{2026}",
                        ))
                    } else if s.answered {
                        Some((
                            Some(icon(Icon::Check, 11., theme::faint()).into_any_element()),
                            "Sent to the agent",
                        ))
                    } else {
                        None
                    };
                    let surface_node = huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                        .key(format!("a2ui:{}", s.id))
                        .attr("data-a2ui-surface", s.id.clone());
                    let mut lock_node = huntaway_a11y::Node::new(huntaway_a11y::Role::Generic);
                    if locked {
                        lock_node = lock_node.attr("inert", "");
                    }
                    out = out.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .when(locked, |d| d.opacity(0.55))
                                    .child(drawn)
                                    .a11y(lock_node),
                            )
                            .when_some(status, |d, (mark, said)| {
                                d.child(
                                    t(11.5, 17.25)
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_color(theme::faint())
                                        .children(mark)
                                        .child(huntaway_a11y::text(said)),
                                )
                            })
                            .a11y(surface_node),
                    );
                }
                out.into_any_element()
            }
        }
    }

    /// A block that doesn't draw: what's wrong, its source behind a click (`Blocked`).
    fn blocked(
        &mut self,
        key: &str,
        error: &str,
        source: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.cards.a2ui.opened.contains(key);
        let k = key.to_owned();
        t(12.5, 18.75)
            .my(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(alpha(tw::amber_500(), 0.3))
            .bg(alpha(tw::amber_500(), 0.05))
            .p(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::fg())
                    .child(icon(Icon::CircleAlert, 13., tw::amber_400()))
                    .child(huntaway_a11y::text(
                        "This interactive reply couldn't be drawn",
                    )),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(error.to_owned())),
            )
            .child(
                div()
                    .id(id(format!("{key}:source")))
                    .mt(px(8.))
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::muted()))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.cards.a2ui.opened.remove(&k) {
                            v.cards.a2ui.opened.insert(k.clone());
                        }
                        cx.notify();
                    }))
                    .child(huntaway_a11y::text(format!(
                        "{} Its source",
                        if open { "\u{25be}" } else { "\u{25b8}" }
                    ))),
            )
            .when(open, |d| {
                d.child(div().mt(px(6.)).child(code_block(
                    format!("a2ui-src:{key}"),
                    source,
                    320.,
                    false,
                    None,
                )))
            })
            .into_any_element()
    }

    /// Component `cid` of surface `sid`, drawn at data path `base`. `locked`: a click on its surface was sent;
    /// `actions`: its buttons send theirs (not inside a Modal's trigger, which only opens it).
    #[allow(clippy::too_many_arguments)]
    fn a2ui_component(
        &mut self,
        sid: &str,
        cid: &str,
        base: &str,
        locked: bool,
        actions: bool,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if depth > MAX_DEPTH {
            return div().into_any_element();
        }
        let Some(surface) = self
            .cards
            .a2ui
            .surfaces
            .as_ref()
            .and_then(|s| s.surface(sid))
            .cloned()
        else {
            return div().into_any_element();
        };
        let Some(comp) = surface.components.get(cid).cloned() else {
            return div().into_any_element();
        };
        let scope = Scope {
            surface: &surface,
            base,
        };
        let raw = &comp.properties;
        let prop = |k: &str| raw.get(k).map(|v| scope.resolve(v)).unwrap_or(Value::Null);
        let text = |k: &str| text_of(&prop(k));
        let (valid, errors) = scope.checks(raw);
        let name = format!("a2ui|{sid}|{cid}|{base}");
        let child =
            |v: &mut Self, id_: &str, base: &str, window: &mut Window, cx: &mut Context<Self>| {
                v.a2ui_component(sid, id_, base, locked, actions, depth + 1, window, cx)
            };
        match comp.ty.as_str() {
            "Text" => {
                let said = text("text");
                if str_prop(raw, "variant") == "caption" {
                    grow(div().text_tw_xs().text_color(theme::muted()), raw)
                        .child(huntaway_a11y::text(said))
                        .into_any_element()
                } else {
                    let md = self.markdown(&format!("a2ui/{sid}/{cid}{base}"), &said, cx);
                    grow(div().min_w_0(), raw).child(md).into_any_element()
                }
            }
            "Image" => {
                let url = text("url");
                match data_image(&url) {
                    Some(image) => {
                        let mut img = gpui::img(image).max_w_full().rounded(px(6.));
                        img = match str_prop(raw, "variant") {
                            "icon" => img.size(px(24.)),
                            "avatar" => img.size(px(36.)).rounded_full(),
                            "smallFeature" => img.max_h(px(96.)),
                            "mediumFeature" => img.max_h(px(192.)),
                            "largeFeature" => img.max_h(px(320.)),
                            "header" => img.max_h(px(160.)).w_full(),
                            _ => img,
                        };
                        img.into_any_element()
                    }
                    None => media_link(&url, "Image", &text("description")),
                }
            }
            "Icon" => icon(icon_for(&text("name")), 16., theme::muted())
                .flex_none()
                .into_any_element(),
            "Video" => media_link(&text("url"), "Video", ""),
            "AudioPlayer" => media_link(&text("url"), "Audio", &text("description")),
            "Row" | "Column" | "List" => {
                let kids = scope.children(raw.get("children"));
                let mut d = match comp.ty.as_str() {
                    "Row" => align(
                        div().flex().min_w_0().flex_wrap().gap(px(8.)),
                        Some(match str_prop(raw, "align") {
                            "" => "center",
                            a => a,
                        }),
                    ),
                    "Column" => align(
                        div().flex().flex_col().min_w_0().gap(px(10.)),
                        Some(str_prop(raw, "align")),
                    ),
                    _ => {
                        let horizontal = str_prop(raw, "direction") == "horizontal";
                        align(
                            div()
                                .flex()
                                .min_w_0()
                                .gap(px(8.))
                                .map(|d| if horizontal { d } else { d.flex_col() }),
                            Some(str_prop(raw, "align")),
                        )
                    }
                };
                d = justify(d, Some(str_prop(raw, "justify")));
                for (k, b) in kids {
                    d = d.child(child(self, &k, &b, window, cx));
                }
                grow(d, raw).into_any_element()
            }
            "Card" => {
                let inner = raw
                    .get("child")
                    .and_then(Value::as_str)
                    .map(|c| child(self, c, base, window, cx));
                grow(
                    div()
                        .min_w_0()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(alpha(theme::panel(), 0.6))
                        .p(px(12.)),
                    raw,
                )
                .children(inner)
                .into_any_element()
            }
            "Divider" => {
                if str_prop(raw, "axis") == "vertical" {
                    div()
                        .w(px(1.))
                        .self_stretch()
                        .bg(theme::line())
                        .into_any_element()
                } else {
                    grow(div().h(px(1.)).w_full().bg(theme::line()), raw).into_any_element()
                }
            }
            "Tabs" => {
                let tabs: Vec<Value> = list(raw.get("tabs").unwrap_or(&Value::Null))
                    .into_iter()
                    .filter(Value::is_object)
                    .collect();
                let at = self
                    .cards
                    .a2ui
                    .tabs
                    .get(&name)
                    .copied()
                    .unwrap_or(0)
                    .min(tabs.len().saturating_sub(1));
                let mut bar = div()
                    .mb(px(8.))
                    .flex()
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(theme::line());
                for (i, tab) in tabs.iter().enumerate() {
                    let n = name.clone();
                    bar = bar.child(
                        t(13., 19.5)
                            .id(id(format!("{name}:tab{i}")))
                            .mb(px(-1.))
                            .border_b_2()
                            .px(px(10.))
                            .py(px(6.))
                            .map(|d| {
                                if i == at {
                                    d.border_color(theme::accent()).text_color(theme::fg())
                                } else {
                                    d.border_color(gpui::transparent_black())
                                        .text_color(theme::muted())
                                        .hover(|s| s.text_color(theme::fg()))
                                }
                            })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.cards.a2ui.tabs.insert(n.clone(), i);
                                cx.notify();
                            }))
                            .child(text_of(
                                &scope.resolve(tab.get("title").unwrap_or(&Value::Null)),
                            )),
                    );
                }
                let shown = tabs
                    .get(at)
                    .and_then(|t| t.get("child"))
                    .and_then(Value::as_str)
                    .map(|c| child(self, c, base, window, cx));
                grow(div().min_w_0(), raw)
                    .child(bar)
                    .children(shown)
                    .into_any_element()
            }
            "Modal" => {
                let trigger = raw.get("trigger").and_then(Value::as_str).map(|c| {
                    self.a2ui_component(sid, c, base, locked, false, depth + 1, window, cx)
                });
                let open = !locked
                    && self
                        .cards
                        .a2ui
                        .modal
                        .as_ref()
                        .is_some_and(|(s, c, b)| s == sid && c == cid && b == base);
                let content = open.then(|| {
                    raw.get("content")
                        .and_then(Value::as_str)
                        .map(|c| child(self, c, base, window, cx))
                });
                let (s1, c1, b1) = (sid.to_owned(), cid.to_owned(), base.to_owned());
                let this = self.entity.clone();
                grow(div(), raw)
                    .child(
                        div()
                            .id(id(format!("{name}:trigger")))
                            .when(!locked, |d| {
                                d.on_click(cx.listener(move |v, _, _, cx| {
                                    v.cards.a2ui.modal = Some((s1.clone(), c1.clone(), b1.clone()));
                                    cx.notify();
                                }))
                            })
                            .children(trigger),
                    )
                    .when_some(content, |d, content| {
                        d.child(
                            huntaway_widgets::modal::Modal::new(
                                id(format!("{name}:modal")),
                                "",
                                move |_, cx| {
                                    let _ = this.update(cx, |v, cx| {
                                        v.cards.a2ui.modal = None;
                                        cx.notify();
                                    });
                                },
                            )
                            .child(
                                div().children(content).a11y(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                                        .attr("data-a2ui-modal", ""),
                                ),
                            ),
                        )
                    })
                    .into_any_element()
            }
            "Button" => {
                let child_id = raw.get("child").and_then(Value::as_str);
                let words = child_id
                    .and_then(|c| surface.components.get(c))
                    .filter(|c| c.ty == "Text" && str_prop(&c.properties, "variant") != "caption")
                    .map(|c| {
                        text_of(&scope.resolve(c.properties.get("text").unwrap_or(&Value::Null)))
                    });
                let inner = match words {
                    // A Text in a button: one line of the Markdown's paragraph (prose-sm: 14px on 24px, in the
                    // text colour), which needs no width to lay out.
                    Some(words) => Some(
                        huntaway_widgets::text::sized_text(
                            window,
                            words,
                            theme::SANS,
                            14.,
                            gpui::FontWeight::NORMAL,
                        )
                        .text_size(px(14.))
                        .line_height(px(24.))
                        .text_color(theme::fg())
                        .into_any_element(),
                    ),
                    None => child_id.map(|c| child(self, c, base, window, cx)),
                };
                let variant = match str_prop(raw, "variant") {
                    "primary" => Variant::Primary,
                    "borderless" => Variant::Ghost,
                    _ => Variant::Secondary,
                };
                let (s, c, b) = (sid.to_owned(), cid.to_owned(), base.to_owned());
                let live = actions && !locked;
                let mut button = Button::new(id(format!("{name}:button")))
                    .small()
                    .variant(variant)
                    .disabled(!valid)
                    .children(inner);
                if live {
                    button = button
                        .on_click(cx.listener(move |v, _, _, cx| v.a2ui_dispatch(&s, &c, &b, cx)));
                }
                grow(div().flex(), raw).child(button).into_any_element()
            }
            "TextField" => {
                let variant = str_prop(raw, "variant").to_owned();
                let value = text("value");
                let placeholder = text("placeholder");
                let path = raw
                    .get("value")
                    .and_then(|v| v.get("@path").or_else(|| v.get("path")))
                    .and_then(Value::as_str)
                    .map(|p| abs_path(p, base));
                let field_label = text("label");
                let input = self.a2ui_input(
                    &name,
                    sid,
                    path,
                    variant == "number",
                    &value,
                    locked,
                    window,
                    cx,
                    |w, cx| {
                        let i = if variant == "longText" {
                            TextArea::new(w, cx).with_style(InputStyle {
                                min_lines: 3,
                                ..InputStyle::textarea()
                            })
                        } else {
                            TextInput::new(w, cx)
                                .with_style(InputStyle::field())
                                .with_password(variant == "obscured")
                        };
                        i.with_placeholder(placeholder).with_label(field_label)
                    },
                );
                let area = variant == "longText";
                grow(div().min_w_0().flex().flex_col().gap(px(6.)), raw)
                    .children(label(&text("label")))
                    // A text area sits on its line's baseline in the label, the line's descent under it.
                    .child(div().when(area, |d| d.pb(px(5.6))).child(input))
                    .children(field_error(valid, &errors))
                    .into_any_element()
            }
            "DateTimeInput" => {
                let date = raw.get("enableDate").and_then(Value::as_bool) != Some(false);
                let time = raw.get("enableTime").and_then(Value::as_bool) == Some(true);
                let kind = if date && time {
                    "datetime-local"
                } else if time {
                    "time"
                } else {
                    "date"
                };
                let shown = for_input(kind, &text("value"));
                let path = raw
                    .get("value")
                    .and_then(|v| v.get("@path").or_else(|| v.get("path")))
                    .and_then(Value::as_str)
                    .map(|p| abs_path(p, base));
                let hint = match kind {
                    "time" => "hh:mm",
                    "date" => "yyyy-mm-dd",
                    _ => "yyyy-mm-ddThh:mm",
                };
                let input = self.a2ui_input(
                    &name,
                    sid,
                    path,
                    false,
                    &shown,
                    locked,
                    window,
                    cx,
                    move |w, cx| {
                        TextInput::new(w, cx)
                            .with_style(InputStyle::field())
                            .with_placeholder(hint)
                    },
                );
                grow(div().min_w_0().flex().flex_col().gap(px(6.)), raw)
                    .children(label(&text("label")))
                    .child(input)
                    .children(field_error(valid, &errors))
                    .into_any_element()
            }
            "CheckBox" => {
                self.line(19.5);
                let on = prop("value") == Value::Bool(true);
                let path = raw
                    .get("value")
                    .and_then(|v| v.get("@path").or_else(|| v.get("path")))
                    .and_then(Value::as_str)
                    .map(|p| abs_path(p, base));
                let this = self.entity.clone();
                let s = sid.to_owned();
                // A `<label>`: a click anywhere on it ticks the box.
                grow(
                    t(13., 19.5)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(theme::fg()),
                    raw,
                )
                .id(id(format!("{name}:label")))
                .when(!locked, |d| {
                    d.on_click(move |_, _, cx| {
                        if let Some(path) = &path {
                            let _ =
                                this.update(cx, |v, cx| v.a2ui_set(&s, path, Value::Bool(!on), cx));
                        }
                    })
                })
                .child(Checkbox::new(id(format!("{name}:check")), on))
                .child(text("label"))
                .children(field_error(valid, &errors))
                .into_any_element()
            }
            "ChoicePicker" => {
                self.a2ui_choices(&name, sid, raw, &scope, valid, &errors, locked, window, cx)
            }
            "Slider" => self.a2ui_slider(&name, sid, raw, &scope, locked, cx),
            other => div()
                .text_tw_xs()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(format!("({other})")))
                .into_any_element(),
        }
    }

    /// A data-bound field (`name`), its text kept to the data's while it isn't being typed in.
    #[allow(clippy::too_many_arguments)]
    fn a2ui_input(
        &mut self,
        name: &str,
        sid: &str,
        path: Option<String>,
        number: bool,
        value: &str,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        make: impl FnOnce(&mut Window, &mut Context<TextInput>) -> TextInput,
    ) -> AnyElement {
        let start = value.to_owned();
        let input = self.card_input(name.to_owned(), window, cx, move |w, cx| {
            make(w, cx).with_text(&start)
        });
        if let Some(path) = path {
            self.cards
                .a2ui
                .bindings
                .insert(name.to_owned(), (sid.to_owned(), path, number));
        }
        input.update(cx, |i, cx| {
            if !i.is_focused(window) && i.text() != value {
                i.set_text(value, cx);
            }
        });
        // Locked, it takes nothing typed (`inert`), but looks as it did: the surface is faded as a whole.
        if self.cards.a2ui.read_only.contains(name) != locked {
            input.update(cx, |i, cx| i.set_read_only(locked, cx));
            if locked {
                self.cards.a2ui.read_only.insert(name.to_owned());
            } else {
                self.cards.a2ui.read_only.remove(name);
            }
        }
        input.into_any_element()
    }

    /// A data-bound field changed: its text into the data.
    pub(super) fn a2ui_input_changed(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((sid, path, number)) = self.cards.a2ui.bindings.get(name).cloned() else {
            return;
        };
        let text = self.input_text(name, cx);
        let value = if number && !text.is_empty() {
            text.trim()
                .parse::<f64>()
                .map_or(Value::String(text.clone()), |n| json!(n))
        } else {
            Value::String(text)
        };
        self.a2ui_set(&sid, &path, value, cx);
    }

    /// Writes `value` at `path` of surface `sid`'s data.
    fn a2ui_set(&mut self, sid: &str, path: &str, value: Value, cx: &mut Context<Self>) {
        if let Some(s) = self
            .cards
            .a2ui
            .surfaces
            .as_mut()
            .and_then(|all| all.surface_mut(sid))
        {
            let _ = s.set(path, Some(value));
        }
        cx.notify();
    }

    /// `ChoicePicker`: chips, or a list of radios or checkboxes; a filter over them when it's filterable.
    #[allow(clippy::too_many_arguments)]
    fn a2ui_choices(
        &mut self,
        name: &str,
        sid: &str,
        raw: &Map<String, Value>,
        scope: &Scope,
        valid: bool,
        errors: &[String],
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options: Vec<Value> = list(&scope.resolve(raw.get("options").unwrap_or(&Value::Null)))
            .into_iter()
            .filter(Value::is_object)
            .collect();
        let selected: Vec<String> = list(&scope.resolve(raw.get("value").unwrap_or(&Value::Null)))
            .iter()
            .map(text_of)
            .collect();
        let multi = str_prop(raw, "variant") == "multipleSelection";
        let chips = str_prop(raw, "displayStyle") == "chips";
        let path = raw
            .get("value")
            .and_then(|v| v.get("@path").or_else(|| v.get("path")))
            .and_then(Value::as_str)
            .map(|p| abs_path(p, scope.base));
        let filterable = raw.get("filterable").and_then(Value::as_bool) == Some(true);
        let filter_name = format!("{name}|filter");
        let filter = filterable.then(|| {
            self.card_input(filter_name.clone(), window, cx, |w, cx| {
                TextInput::new(w, cx)
                    .with_style(InputStyle::field())
                    .with_placeholder("Filter")
            })
        });
        let typed = self.input_text(&filter_name, cx).to_lowercase();
        if chips {
            self.line(18.75);
        }
        let mut list_el = if chips {
            div().flex().flex_wrap().gap(px(6.))
        } else {
            div().flex().flex_col().gap(px(4.))
        };
        for (i, o) in options.iter().enumerate() {
            let value = text_of(o.get("value").unwrap_or(&Value::Null));
            let said = match text_of(o.get("label").unwrap_or(&Value::Null)) {
                l if l.is_empty() => value.clone(),
                l => l,
            };
            if !typed.is_empty() && !said.to_lowercase().contains(&typed) {
                continue;
            }
            let on = selected.contains(&value);
            let next: Vec<String> = if multi {
                if on {
                    selected.iter().filter(|v| **v != value).cloned().collect()
                } else {
                    selected.iter().cloned().chain([value.clone()]).collect()
                }
            } else {
                vec![value.clone()]
            };
            let (s, p) = (sid.to_owned(), path.clone());
            let pick = move |v: &mut ThreadView, cx: &mut Context<ThreadView>| {
                if let Some(p) = &p {
                    v.a2ui_set(&s, p, json!(next), cx);
                }
            };
            if chips {
                list_el = list_el.child(
                    t(12.5, 18.75)
                        .id(id(format!("{name}:o{i}")))
                        .rounded_full()
                        .border_1()
                        .px(px(10.))
                        .py(px(4.))
                        .map(|d| {
                            if on {
                                d.border_color(alpha(theme::accent(), 0.6))
                                    .bg(alpha(theme::accent(), 0.15))
                                    .text_color(theme::fg())
                            } else {
                                d.border_color(theme::line())
                                    .bg(theme::panel())
                                    .text_color(theme::muted())
                            }
                        })
                        .when(!locked, |d| {
                            d.hover(|s| s.text_color(theme::fg()))
                                .on_click(cx.listener(move |v, _, _, cx| pick(v, cx)))
                        })
                        .child(huntaway_a11y::text(said)),
                );
            } else {
                let mark = if multi {
                    Checkbox::new(id(format!("{name}:c{i}")), on).into_any_element()
                } else {
                    // The browser's radio, in the page's dark scheme.
                    div()
                        .size(px(13.))
                        .flex_none()
                        .rounded_full()
                        .map(|d| {
                            if on {
                                d.bg(theme::accent()).child(
                                    div()
                                        .m(px(3.5))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(gpui::rgb(0x3b3b3b)),
                                )
                            } else {
                                d.border_1()
                                    .border_color(gpui::rgb(0x858585))
                                    .bg(gpui::rgb(0x3b3b3b))
                            }
                        })
                        .into_any_element()
                };
                list_el = list_el.child(
                    t(13., 19.5)
                        .id(id(format!("{name}:o{i}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(theme::fg())
                        .when(!locked, |d| {
                            d.on_click(cx.listener(move |v, _, _, cx| pick(v, cx)))
                        })
                        .child(mark)
                        .child(huntaway_a11y::text(said)),
                );
            }
        }
        let legend = text_of(&scope.resolve(raw.get("label").unwrap_or(&Value::Null)));
        grow(div().min_w_0().flex().flex_col().gap(px(6.)), raw)
            .when(!legend.is_empty(), |d| {
                d.child(
                    div()
                        .mb(px(0.))
                        .text_tw_xs()
                        .medium()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(legend)),
                )
            })
            .children(filter)
            .child(list_el)
            .children(field_error(valid, errors))
            .into_any_element()
    }

    /// `Slider`: its label and value, and a track a click or drag sets.
    fn a2ui_slider(
        &mut self,
        name: &str,
        sid: &str,
        raw: &Map<String, Value>,
        scope: &Scope,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = |k: &str, d: f64| {
            scope
                .resolve(raw.get(k).unwrap_or(&Value::Null))
                .as_f64()
                .filter(|v| v.is_finite())
                .unwrap_or(d)
        };
        let (min, max, steps) = (n("min", 0.), n("max", 100.), n("steps", 0.));
        let value_v = scope.resolve(raw.get("value").unwrap_or(&Value::Null));
        let value = value_v.as_f64().unwrap_or(min);
        let frac = if max > min {
            ((value - min) / (max - min)).clamp(0., 1.)
        } else {
            0.
        };
        let path = raw
            .get("value")
            .and_then(|v| v.get("@path").or_else(|| v.get("path")))
            .and_then(Value::as_str)
            .map(|p| abs_path(p, scope.base));
        let set_at = {
            let (name, s, path) = (name.to_owned(), sid.to_owned(), path.clone());
            move |v: &mut ThreadView, x: gpui::Pixels, cx: &mut Context<ThreadView>| {
                let (Some(b), Some(path)) = (v.cards.a2ui.sliders.get(&name).copied(), &path)
                else {
                    return;
                };
                let f = (f32::from(x - b.origin.x) / f32::from(b.size.width)).clamp(0., 1.) as f64;
                let mut to = min + f * (max - min);
                if steps > 0. {
                    let step = (max - min) / steps;
                    to = min + ((to - min) / step).round() * step;
                }
                v.a2ui_set(&s, path, json!(to), cx);
            }
        };
        let set_down = set_at.clone();
        let this = self.entity.clone();
        let key = name.to_owned();
        let track = div()
            .id(id(format!("{name}:track")))
            .relative()
            .h(px(16.))
            .w_full()
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = this.update(cx, |v, _| {
                            v.cards.a2ui.sliders.insert(key.clone(), bounds);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left_0()
                    .right_0()
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme::line_strong()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left_0()
                    .h(px(4.))
                    .w(gpui::relative(frac as f32))
                    .rounded_full()
                    .bg(theme::accent_strong()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(1.))
                    .left(gpui::relative(frac as f32))
                    .ml(px(-7.))
                    .size(px(14.))
                    .rounded_full()
                    .bg(theme::accent_strong()),
            )
            .when(!locked, |d| {
                d.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |v, e: &gpui::MouseDownEvent, _, cx| {
                        set_down(v, e.position.x, cx)
                    }),
                )
                .on_mouse_move(cx.listener(
                    move |v, e: &gpui::MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(gpui::MouseButton::Left) {
                            set_at(v, e.position.x, cx)
                        }
                    },
                ))
            });
        grow(div().min_w_0().flex().flex_col().gap(px(6.)), raw)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_tw_xs()
                    .medium()
                    .text_color(theme::muted())
                    .child(text_of(
                        &scope.resolve(raw.get("label").unwrap_or(&Value::Null)),
                    ))
                    .child(text_of(&value_v)),
            )
            .child(track)
            .into_any_element()
    }

    /// A click on a button of surface `sid`: its event sent to the agent as the user's message (`send`), the surface
    /// locked until the thread has it; a function call (`openUrl`) done here.
    fn a2ui_dispatch(&mut self, sid: &str, cid: &str, base: &str, cx: &mut Context<Self>) {
        let Some(surface) = self
            .cards
            .a2ui
            .surfaces
            .as_ref()
            .and_then(|s| s.surface(sid))
            .cloned()
        else {
            return;
        };
        let Some(comp) = surface.components.get(cid) else {
            return;
        };
        let scope = Scope {
            surface: &surface,
            base,
        };
        let Some(action) = comp.properties.get("action") else {
            return;
        };
        let Some(event) = action.get("event") else {
            // `functionCall`/`@call`: openUrl is the one that does something.
            let call = action.get("functionCall").unwrap_or(action);
            if call
                .get("@call")
                .or_else(|| call.get("call"))
                .and_then(Value::as_str)
                == Some("openUrl")
            {
                let url = text_of(
                    &scope.resolve(
                        call.get("args")
                            .and_then(|a| a.get("url"))
                            .unwrap_or(&Value::Null),
                    ),
                );
                if url.starts_with("http://") || url.starts_with("https://") {
                    huntaway_widgets::links::open_url(cx, &url);
                }
            }
            return;
        };
        let name = event
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        // A binding to data that isn't there is `undefined`, which JSON leaves out.
        let missing = |v: &Value| {
            v.get("@path")
                .or_else(|| v.get("path"))
                .and_then(Value::as_str)
                .is_some_and(|p| surface.get(&abs_path(p, base)).is_none())
        };
        let context: Map<String, Value> = event
            .get("context")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter(|(_, v)| !missing(v))
                    .map(|(k, v)| (k.clone(), scope.resolve(v)))
                    .collect()
            })
            .unwrap_or_default();
        // The line the message starts with: the button's text, when it has one.
        let said = comp
            .properties
            .get("child")
            .and_then(Value::as_str)
            .and_then(|c| surface.components.get(c))
            .and_then(|c| c.properties.get("text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| format!("Clicked \u{201c}{t}\u{201d}"));
        let text = action_message(
            &Action {
                surface_id: sid.to_owned(),
                name,
                source_component_id: cid.to_owned(),
                context,
            },
            said.as_deref(),
        );
        let Some(task) = self.task.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        if let Some(all) = self.cards.a2ui.surfaces.as_mut() {
            all.set_sending(sid, true);
        }
        cx.notify();
        let (client, host, sid) = (self.client.clone(), self.host.clone(), sid.to_owned());
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            let sent = client
                .mutate(&host, "tasks.send", json!({ "id": task, "text": text }))
                .await;
            if sent.is_err() {
                let _ = this.update(cx, |v, cx| {
                    if let Some(all) = v.cards.a2ui.surfaces.as_mut() {
                        all.set_sending(&sid, false);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A user's message that holds clicks on surfaces (`ActionText`): each click, with what it sent when opened, then
    /// the message's other text.
    pub(in crate::thread) fn render_clicks(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, String)> {
        if !text.contains("```a2ui-action") {
            return None;
        }
        let found = clicks_of(text)?;
        let mut out = div().flex().flex_col().gap(px(6.));
        for (i, c) in found.clicks.iter().enumerate() {
            let k = format!("click:{key}#{i}");
            let open = self.cards.a2ui.opened.contains(&k);
            let said = if c.label.is_empty() {
                c.action.name.clone()
            } else {
                c.label.clone()
            };
            let k2 = k.clone();
            let detail = open.then(|| {
                let lines: Vec<String> = c
                    .action
                    .context
                    .iter()
                    .map(|(k, v)| {
                        format!(
                            "{k}: {}",
                            v.as_str().map_or_else(|| v.to_string(), str::to_owned)
                        )
                    })
                    .collect();
                t(12., 18.)
                    .mt(px(6.))
                    .text_color(theme::muted())
                    .child(if lines.is_empty() {
                        div()
                            .mono()
                            .child(huntaway_a11y::text(c.action.name.clone()))
                            .into_any_element()
                    } else {
                        code_block(format!("{k}:ctx"), &lines.join("\n"), 320., false, None)
                    })
            });
            out = out.child(
                div()
                    .child(
                        div()
                            .id(id(k.clone()))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                if !v.cards.a2ui.opened.remove(&k2) {
                                    v.cards.a2ui.opened.insert(k2.clone());
                                }
                                cx.notify();
                            }))
                            .child(icon(Icon::MousePointerClick, 13., theme::faint()))
                            .child(huntaway_a11y::text(said))
                            .a11y(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                    .title("What it sent the agent"),
                            ),
                    )
                    .children(detail)
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                            .attr("data-a2ui-action", c.action.surface_id.clone()),
                    ),
            );
        }
        Some((out.into_any_element(), found.rest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_out_paths_and_dates() {
        assert_eq!(abs_path("/a/b", "/items/0"), "/a/b");
        assert_eq!(abs_path("name", "/items/0"), "/items/0/name");
        assert_eq!(abs_path("", "/items/0"), "/items/0");
        assert_eq!(abs_path("x", ""), "/x");
        assert_eq!(for_input("date", "2026-03-14T00:00:00Z"), "2026-03-14");
        assert_eq!(for_input("time", "2026-03-14T09:30:00Z"), "09:30");
        assert_eq!(
            for_input("datetime-local", "2026-03-14"),
            "2026-03-14T00:00"
        );
        assert!(is_email("a.b@example.com"));
        assert!(!is_email("a@b"));
    }

    #[test]
    fn binds_a_surface_as_the_renderer_does() {
        let mut t = ThreadSurfaces::board();
        let src = "surface(\"f\")\n$/form/name = \"Ivan\"\nname = TextField(\"Name\", $/form/name, checks=[?required])\nsend = Button(Text(\"Go\"), action=Event(\"go\", {name: $/form/name}))\nroot = Column([name, send])\n";
        t.sync(&[ThreadEntry::Block {
            key: "m@0".into(),
            source: src.into(),
        }]);
        let s = t.surface("f").unwrap().clone();
        let scope = Scope {
            surface: &s,
            base: "",
        };
        let name = &s.components["name"].properties;
        assert_eq!(scope.resolve(&name["value"]), json!("Ivan"));
        assert_eq!(scope.checks(name), (true, vec![]));
        let ctx = scope.resolve(&s.components["send"].properties["action"]["event"]["context"]);
        assert_eq!(ctx, json!({ "name": "Ivan" }));
        let mut empty = s.clone();
        empty.set("/form/name", Some(json!(""))).unwrap();
        let scope = Scope {
            surface: &empty,
            base: "",
        };
        assert_eq!(
            scope.checks(name),
            (false, vec!["Required check failed".to_owned()])
        );
        assert_eq!(
            scope
                .children(Some(&s.components["root"].properties["children"]))
                .len(),
            2
        );
    }

    #[test]
    fn makes_a_templates_children() {
        let mut t = ThreadSurfaces::board();
        let src = "surface(\"l\")\n$/items = [{n: \"a\"}, {n: \"b\"}]\nitem = Text($n)\nroot = List(_template($/items, item))\n";
        t.sync(&[ThreadEntry::Block {
            key: "m@0".into(),
            source: src.into(),
        }]);
        let s = t.surface("l").unwrap().clone();
        let scope = Scope {
            surface: &s,
            base: "",
        };
        let kids = scope.children(s.components[&s.root_id].properties.get("children"));
        assert_eq!(
            kids,
            vec![
                ("item".to_owned(), "/items/0".to_owned()),
                ("item".to_owned(), "/items/1".to_owned())
            ]
        );
        let inner = Scope {
            surface: &s,
            base: "/items/1",
        };
        assert_eq!(
            inner.resolve(&s.components["item"].properties["text"]),
            json!("b")
        );
    }
}
