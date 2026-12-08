//! The assistant's Brief tab (`task/Brief.tsx`): the morning brief its routine writes (brief.html, one version a day),
//! and beside it the day's items with a thumbs up and down each, which go into MEMORY.md as preferences
//! (`assistant.briefFeedback`). Without a brief yet, it sets up the routine (`assistant.addBrief`).
//!
//! The brief was written from mail, so its page has no say in the ratings: it's shown in a frame that runs no scripts
//! (crate::frames, its sandbox without `allow-scripts`) and is sent nothing, under a policy that lets nothing load from
//! elsewhere; the ratings are the board's own buttons, outside it.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::contracts::{AutomationList, BriefItem, BriefKind, Weekday};
use huntaway_protocol::domain::Task;
use huntaway_protocol::rpc::task_documents::TaskDocument;
use huntaway_widgets::controls::Button;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::{Reads, decoded, mutate};
use crate::automations::draft::{time_shown, time_typed};
use crate::automations::text::{local_time, locale_string, time_until, trigger_text};
use crate::settings::parts::Para;
use huntaway_a11y::{A11yExt as _, Node, Role};

/// The routine the template makes is called this (the server's brief `NAME`).
pub const BRIEF_NAME: &str = "Morning brief";

/// A rated item's key: its kind and topic, as MEMORY.md keeps one line for each.
pub fn item_key(kind: BriefKind, topic: &str) -> String {
    format!("{}:{topic}", kind.as_str()).to_lowercase()
}

fn store_key(host: &str, task: &str) -> String {
    format!("ia.briefRatings:{host}:{task}")
}

fn kind_label(k: BriefKind) -> &'static str {
    match k {
        BriefKind::Calendar => "Calendar",
        BriefKind::Mail => "Mail",
        BriefKind::Drive => "Drive",
        BriefKind::Board => "Board",
        BriefKind::Other => "Other",
    }
}

/// The ratings kept in this browser (`loadRated`): what isn't "up" or "down" is left out.
pub fn parse_rated(raw: Option<&str>) -> BTreeMap<String, String> {
    type Kept = serde_json::Map<String, serde_json::Value>;
    // The React page keeps them in the same place, where a topic cut in an emoji is a lone surrogate.
    raw.and_then(|r| huntaway_protocol::json_text::from_str::<Kept>(r).ok())
        .map(|m| {
            m.into_iter()
                .filter_map(|(k, v)| {
                    v.as_str()
                        .filter(|s| *s == "up" || *s == "down")
                        .map(|s| (k, s.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What the brief's frame shows of its page (`briefDoc`): its scripts and what could load or go elsewhere by itself
/// taken out (`script, noscript, meta[http-equiv], base, iframe, frame, frameset, object, embed, portal, link,
/// template`), every `on…` and `formaction` attribute, links opening in a new tab, then a policy that lets nothing load
/// from elsewhere. The React page parses the page with the browser's DOMParser; this reads its tags as the HTML parser
/// does where it matters: quoted attribute values (a `>` in one), comments (`<!-->` is a whole one), and the text of
/// `script`, `style` and the like, which isn't markup.
pub fn brief_doc(html: &str) -> String {
    let csp = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'";
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><base target=\"_blank\">{}",
        clean_html(html)
    )
}

/// Elements taken out with what's in them (`meta` only with an `http-equiv`).
const DROPPED: [&str; 12] = [
    "script", "noscript", "meta", "base", "iframe", "frame", "frameset", "object", "embed",
    "portal", "link", "template",
];
/// Elements with no end tag.
const VOID: [&str; 6] = ["meta", "base", "frame", "embed", "link", "img"];
/// Elements whose content is text up to their end tag, not markup.
const RAW: [&str; 8] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];

struct Tag<'a> {
    name: String,
    end: bool,
    attrs: Vec<(&'a str, Option<&'a str>)>,
    self_closing: bool,
    /// Where it ends (after its `>`).
    to: usize,
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// The tag at `at` (a `<` and a letter, or `</` and a letter).
fn read_tag(s: &str, at: usize) -> Tag<'_> {
    let b = s.as_bytes();
    let mut i = at + 1;
    let end = b.get(i) == Some(&b'/');
    if end {
        i += 1;
    }
    let start = i;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    let name = s[start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < b.len()
            && (b[i].is_ascii_whitespace() || (b[i] == b'/' && b.get(i + 1) != Some(&b'>')))
        {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i] == b'>' {
            i += 1;
            break;
        }
        if b[i] == b'/' {
            self_closing = true;
            i += 2;
            break;
        }
        let n0 = i;
        i += 1;
        while i < b.len()
            && !b[i].is_ascii_whitespace()
            && b[i] != b'>'
            && b[i] != b'/'
            && b[i] != b'='
        {
            i += 1;
        }
        let attr = &s[n0..i];
        i = skip_space(b, i);
        if b.get(i) != Some(&b'=') {
            attrs.push((attr, None));
            continue;
        }
        i = skip_space(b, i + 1);
        let value = match b.get(i) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let v0 = i + 1;
                let close = s[v0..].find(q as char).map_or(s.len(), |k| v0 + k);
                i = (close + 1).min(s.len());
                &s[v0..close]
            }
            _ => {
                let v0 = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                &s[v0..i]
            }
        };
        attrs.push((attr, Some(value)));
    }
    Tag {
        name,
        end,
        attrs,
        self_closing,
        to: i.min(s.len()),
    }
}

/// Where the end tag `</name` at or after `from` starts, in any case (the end of `s` if none).
fn end_tag(s: &str, from: usize, name: &str) -> usize {
    let lower = s[from..].to_ascii_lowercase();
    let want = format!("</{name}");
    let mut k = 0;
    while let Some(f) = lower[k..].find(&want) {
        let at = k + f;
        let after = lower.as_bytes().get(at + want.len());
        if after.is_none_or(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'/') {
            return from + at;
        }
        k = at + 1;
    }
    s.len()
}

/// Past the end of the element whose start tag ends at `from`: its matching end tag, counting those nested in it.
fn past_element(s: &str, from: usize, name: &str) -> usize {
    if RAW.contains(&name) {
        let at = end_tag(s, from, name);
        return if at >= s.len() {
            s.len()
        } else {
            read_tag(s, at).to
        };
    }
    let b = s.as_bytes();
    let (mut depth, mut i) = (1, from);
    while i < b.len() {
        if b[i] == b'<'
            && b.get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'/')
        {
            let t = read_tag(s, i);
            if t.name == name {
                if t.end {
                    depth -= 1;
                    if depth == 0 {
                        return t.to;
                    }
                } else if !t.self_closing {
                    depth += 1;
                }
            }
            i = t.to.max(i + 1);
        } else {
            i += 1;
        }
    }
    s.len()
}

/// How long the comment at `at` (`<!--`) is: `<!-->` and `<!--->` end at once, else at `-->` or `--!>`.
fn comment_len(s: &str, at: usize) -> usize {
    let rest = &s[at + 4..];
    if rest.starts_with('>') {
        5
    } else if rest.starts_with("->") {
        6
    } else {
        let close = [
            rest.find("-->").map(|k| k + 3),
            rest.find("--!>").map(|k| k + 4),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(rest.len());
        4 + close
    }
}

/// The page with what `briefDoc` takes out taken out: see [`brief_doc`].
fn clean_html(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            let next = s[i..].find('<').map_or(s.len(), |k| i + k);
            out.push_str(&s[i..next]);
            i = next;
            continue;
        }
        if s[i..].starts_with("<!--") {
            let len = comment_len(s, i);
            out.push_str(&s[i..i + len]);
            i += len;
            continue;
        }
        if s[i..].starts_with("<!") || s[i..].starts_with("<?") {
            let close = s[i..].find('>').map_or(s.len(), |k| i + k + 1);
            out.push_str(&s[i..close]);
            i = close;
            continue;
        }
        let starts_tag = b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic())
            || (b.get(i + 1) == Some(&b'/')
                && b.get(i + 2).is_some_and(|c| c.is_ascii_alphabetic()));
        if !starts_tag {
            out.push('<');
            i += 1;
            continue;
        }
        let t = read_tag(s, i);
        let dropped = DROPPED.contains(&t.name.as_str())
            && (t.name != "meta"
                || t.attrs
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case("http-equiv")));
        if dropped {
            i = if t.end || t.self_closing || VOID.contains(&t.name.as_str()) {
                t.to
            } else {
                past_element(s, t.to, &t.name)
            };
            continue;
        }
        if t.end {
            out.push_str(&s[i..t.to]);
            i = t.to;
            continue;
        }
        let link = t.name == "a" || t.name == "area";
        out.push('<');
        out.push_str(&t.name);
        for (name, value) in &t.attrs {
            let n = name.to_ascii_lowercase();
            if n.starts_with("on") || n == "formaction" || (link && (n == "target" || n == "rel")) {
                continue;
            }
            out.push(' ');
            out.push_str(name);
            if let Some(v) = value {
                out.push_str("=\"");
                out.push_str(&v.replace('"', "&quot;"));
                out.push('"');
            }
        }
        if link {
            out.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
        }
        if t.self_closing {
            out.push_str(" /");
        }
        out.push('>');
        i = t.to;
        if RAW.contains(&t.name.as_str()) && !t.self_closing {
            let close = end_tag(s, i, &t.name);
            out.push_str(&s[i..close]);
            i = close;
        }
    }
    out
}

/// The day a version was written, as the picker says it (`Tue, 2 Dec`).
fn day_label(iso: &str) -> String {
    crate::automations::text::millis_of(iso)
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%a, %-d %b")
                .to_string()
        })
        .unwrap_or_default()
}

/// The Brief tab of an assistant (`BriefView`).
pub struct BriefView {
    client: Client,
    store: Option<Store>,
    reads: Reads,
    host: String,
    profile_id: String,
    task_id: String,
    picked: Option<i64>,
    /// The day shown before stays until another picked has been read.
    shown: Option<TaskDocument>,
    rated: BTreeMap<String, String>,
    err: Option<String>,
    running: bool,
    // The template's form.
    time: Entity<TextInput>,
    time_value: String,
    days: Vec<Weekday>,
    adding: bool,
    add_error: Option<String>,
    frames: std::rc::Rc<crate::frames::FrameScope>,
    _subs: Vec<Subscription>,
}

impl BriefView {
    pub fn new(
        client: Client,
        store: Option<Store>,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (host, task_id) = (task.host_id.to_string(), task.id.clone());
        let rated = parse_rated(
            store
                .as_ref()
                .and_then(|s| s.raw(&store_key(&host, &task_id)))
                .as_deref(),
        );
        let time = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.height = Some(px(28.));
            style.font_size = px(12.5);
            style.line_height = px(18.75);
            style.padding.left = px(6.);
            style.padding.right = px(24.);
            style.width = Some(px(100.));
            style.focus_width = None;
            style.ring = None;
            style.focus_border = None;
            TextInput::new(window, cx)
                .with_text(&time_shown("07:30"))
                .with_placeholder("--:-- --")
                .with_aria_label("Time")
                .with_style(style)
        });
        let sub = cx.subscribe(&time, |v: &mut Self, input, e: &InputEvent, cx| {
            if *e == InputEvent::Changed {
                v.time_value = time_typed(&input.read(cx).text()).unwrap_or_default();
                cx.notify();
            }
        });
        let (frames, _events) = crate::frames::FrameScope::new(cx);
        Self {
            reads: Reads::new(client.clone()),
            client,
            store,
            host,
            profile_id: task.profile_id.clone(),
            task_id,
            picked: None,
            shown: None,
            rated,
            err: None,
            running: false,
            time,
            time_value: "07:30".into(),
            days: vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
            ],
            adding: false,
            add_error: None,
            frames,
            _subs: vec![sub],
        }
    }

    fn save_rated(&self) {
        if let Some(s) = &self.store {
            let v = serde_json::to_string(&self.rated).unwrap_or_default();
            s.set_raw(&store_key(&self.host, &self.task_id), Some(&v));
        }
    }

    /// A rating: kept here at once, and taken back if it isn't saved. Pressing a pressed one takes it back.
    fn rate(&mut self, item: &BriefItem, pressed: &'static str, cx: &mut Context<Self>) {
        let key = item_key(item.kind, &item.topic);
        let before = self.rated.get(&key).cloned();
        let rating = if before.as_deref() == Some(pressed) {
            "clear"
        } else {
            pressed
        };
        if rating == "clear" {
            self.rated.remove(&key);
        } else {
            self.rated.insert(key.clone(), rating.to_owned());
        }
        self.save_rated();
        let payload = json!({
            "profile_id": self.profile_id,
            "rating": rating,
            "kind": item.kind,
            "topic": item.topic,
            "text": item.title,
        });
        let (client, host, store) = (self.client.clone(), self.host.clone(), self.store.clone());
        let kept = store_key(&host, &self.task_id);
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "assistant.briefFeedback", payload)
                .await;
            let back = |rated: &mut BTreeMap<String, String>| match &before {
                Some(b) => rated.insert(key.clone(), b.clone()),
                None => rated.remove(&key),
            };
            // Taken back where it's kept too, whether or not the tab is still there.
            if r.is_err()
                && let Some(s) = store
            {
                let mut rated = parse_rated(s.raw(&kept).as_deref());
                back(&mut rated);
                let v = serde_json::to_string(&rated).unwrap_or_default();
                s.set_raw(&kept, Some(&v));
            }
            let _ = this.update(cx, |v, cx| {
                v.err = r.err().and_then(|e| {
                    back(&mut v.rated);
                    let why = crate::task::model::error_text(&e)?;
                    Some(format!("That rating wasn't saved: {why}"))
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_brief(&mut self, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        self.adding = true;
        self.add_error = None;
        let payload =
            json!({"profile_id": self.profile_id, "time": self.time_value, "weekdays": self.days});
        let host = self.host.clone();
        mutate(
            &self.client,
            &host,
            "assistant.addBrief",
            payload,
            cx,
            |v, r, _| {
                v.adding = false;
                if let Err(why) = r {
                    v.add_error = why;
                }
            },
        );
        cx.notify();
    }

    /// `BriefSetup`: the morning brief on the weekdays and at the time picked.
    fn setup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let mut days = div().flex().items_center().gap(px(4.));
        for d in Weekday::ALL {
            let on = self.days.contains(&d);
            let this = this.clone();
            let label = crate::automations::text::day_label(d);
            days = days.child(
                div()
                    .id(SharedString::from(format!("brief-day-{}", d.as_str())))
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .text_px(12.)
                    .when(on, |e| {
                        e.border_color(alpha(theme::accent(), 0.6))
                            .bg(alpha(theme::accent(), 0.15))
                            .text_color(theme::fg())
                    })
                    .when(!on, |e| {
                        e.border_color(theme::line())
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    })
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            if v.days.contains(&d) {
                                v.days.retain(|x| *x != d);
                            } else {
                                v.days = Weekday::ALL
                                    .into_iter()
                                    .filter(|x| *x == d || v.days.contains(x))
                                    .collect();
                            }
                            cx.notify();
                        })
                    })
                    .child(huntaway_widgets::text::sized_text(
                        window,
                        label,
                        theme::SANS,
                        12.,
                        gpui::FontWeight::NORMAL,
                    ))
                    .a11y(Node::new(Role::Button).text(d.as_str()).pressed(on)),
            );
        }
        let days = days.a11y(Node::new(Role::Group).name("Days"));
        let disabled = self.adding || self.time_value.is_empty() || self.days.is_empty();
        let add = {
            let this = this.clone();
            let b = Button::new("brief-add")
                .small()
                .primary()
                .disabled(disabled);
            if self.adding {
                b.child(spinner(12., gpui::white()))
            } else {
                b
            }
            .label("Add the morning brief")
            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.add_brief(cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::line())
            .p(px(20.))
            .text_px(13.)
            .child(div().text_color(theme::fg()).child(huntaway_a11y::text("A morning brief")))
            .child(Para::new(
                "Each morning your assistant reads today's calendar, unread and starred mail, Drive files changed lately and what's waiting for you on the board, writes a brief here, and sends you a short summary. Rate its items with 👍 and 👎, and later briefs follow your ratings. It needs Google (Settings → Assistant) for mail, calendar and Drive; it only reads and drafts.",
                theme::muted(),
                13.,
                19.5,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("At"))
                            .child(
                                div()
                                    .relative()
                                    .child(self.time.clone())
                                    .child(
                                        div()
                                            .absolute()
                                            .right(px(9.))
                                            .top_0()
                                            .bottom_0()
                                            .flex()
                                            .items_center()
                                            .child(icon(Icon::Clock, 11., theme::fg())),
                                    ),
                            ),
                    )
                    .child(days),
            )
            .child(div().flex().child(add))
            .children(
                self.add_error
                    .clone()
                    .map(|e| div().text_px(12.).text_color(tw::red_400()).child(huntaway_a11y::text(e))),
            )
            .a11y(Node::new(Role::Generic).attr("data-testid", "brief-setup"))
            .into_any_element()
    }

    fn items(&mut self, items: &[BriefItem], cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let mut list = div().flex().flex_col();
        for (i, it) in items.iter().enumerate() {
            let r = self.rated.get(&item_key(it.kind, &it.topic)).cloned();
            let mut row = div()
                .flex()
                .items_start()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .when(i > 0, |d| {
                    d.border_t_1().border_color(alpha(theme::line(), 0.6))
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_px(12.5)
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(it.title.clone())),
                        )
                        .child(div().text_px(11.5).text_color(theme::faint()).child(
                            huntaway_a11y::text(format!("{} · {}", kind_label(it.kind), it.topic)),
                        )),
                );
            for v in ["up", "down"] {
                let pressed = r.as_deref() == Some(v);
                let (bg, fg): (Option<Hsla>, Hsla) = match (pressed, v) {
                    (true, "up") => (
                        Some(alpha(tw::emerald_500(), 0.2)),
                        tw::emerald_300().into(),
                    ),
                    (true, _) => (Some(alpha(tw::red_500(), 0.2)), tw::red_300().into()),
                    _ => (None, theme::faint().into()),
                };
                let tip = format!(
                    "{} like this: {}",
                    if v == "up" { "More" } else { "Less" },
                    it.topic
                );
                let (this, item) = (this.clone(), it.clone());
                row = row.child(
                    div()
                        .id(SharedString::from(format!("rate-{v}-{i}")))
                        .flex()
                        .flex_none()
                        .size(px(24.))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .when_some(bg, |d, c| d.bg(c))
                        .when(!pressed, |d| d.hover(|s| s.bg(theme::raised())))
                        .tooltip(huntaway_widgets::tooltip::text(tip.clone()))
                        .on_click(move |_, _, cx| {
                            let item = item.clone();
                            this.update(cx, |b, cx| {
                                b.rate(&item, if v == "up" { "up" } else { "down" }, cx)
                            })
                        })
                        .child(icon(
                            if v == "up" {
                                Icon::ThumbsUp
                            } else {
                                Icon::ThumbsDown
                            },
                            13.,
                            fg,
                        ))
                        .a11y(
                            Node::new(Role::Button)
                                .name(tip.clone())
                                .title(tip.clone())
                                .pressed(pressed),
                        ),
                );
            }
            list = list.child(row.a11y(Node::new(Role::ListItem)));
        }
        let list = list.a11y(Node::new(Role::List));
        div()
            .id("brief-items")
            .w(px(300.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.4))
            .child(
                div()
                    .border_b_1()
                    .border_color(alpha(theme::line(), 0.7))
                    .px(px(12.))
                    .py(px(8.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("Rate its items: 👍 more like this, 👎 less. Each rating is a line in your assistant's memory, by the topic shown.")),
            )
            .when(items.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(12.))
                        .text_px(12.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("This brief has no items to rate.")),
                )
            })
            .child(list)
            .a11y(
                Node::new(Role::Complementary)
                    .name("Rate the brief's items")
                    .attr("data-testid", "brief-items"),
            )
            .into_any_element()
    }
}

impl Render for BriefView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let host = self.host.clone();
        let mut payload = json!({"id": self.task_id, "label": "brief"});
        if let Some(v) = self.picked {
            payload["version"] = json!(v);
        }
        let read = self.reads.get(&host, "tasks.document", payload, cx);
        let (value, doc_err) = decoded::<TaskDocument>(&read);
        if let Some(v) = &value
            && self.shown.as_ref() != Some(v)
        {
            self.shown = Some(v.clone());
        }
        let doc = value.or_else(|| {
            if doc_err.is_none() {
                self.shown.clone()
            } else {
                None
            }
        });
        let routines = self.reads.get(
            &host,
            "automations.list",
            json!({"profile_id": self.profile_id}),
            cx,
        );
        let (list, failed) = decoded::<AutomationList>(&routines);
        self.reads.end();
        let tz = list.as_ref().map(|l| l.time_zone.clone());
        let routine = list
            .as_ref()
            .and_then(|l| l.automations.iter().find(|a| a.name == BRIEF_NAME).cloned());
        let versions = doc.as_ref().map(|d| d.versions.clone()).unwrap_or_default();
        let latest = versions.last().map(|v| v.version);
        let working = routine
            .as_ref()
            .and_then(|r| r.last_run.as_ref())
            .and_then(|r| r.task.as_ref())
            .is_some_and(|t| t.running);
        let shown_err = self.err.clone().or(doc_err.clone()).or(failed);
        let this = cx.entity();

        let mut bar = div()
            .flex()
            .flex_none()
            .h(px(40.))
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .text_px(12.)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .child(icon(Icon::Newspaper, 12., theme::muted()))
                    .child(huntaway_a11y::text("Brief")),
            );
        if !versions.is_empty() {
            let options = versions
                .iter()
                .rev()
                .map(|v| {
                    SelectOption::new(
                        v.version.to_string(),
                        format!(
                            "{}{}",
                            day_label(&v.created_at),
                            if Some(v.version) == latest {
                                " (latest)"
                            } else {
                                ""
                            }
                        ),
                    )
                })
                .collect();
            let value = doc
                .as_ref()
                .and_then(|d| d.version)
                .map(|v| v.to_string())
                .unwrap_or_default();
            let this = this.clone();
            bar = bar.child(
                Select::new("brief-day", value, options)
                    .aria_label("Day")
                    .h(px(24.))
                    .text_px(12.)
                    .on_change(move |v, _, cx| {
                        let v: i64 = v.parse().unwrap_or(0);
                        this.update(cx, |b, cx| {
                            b.picked = (Some(v) != latest).then_some(v);
                            cx.notify();
                        })
                    }),
            );
        }
        if working {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .child(spinner(12., theme::muted()))
                    .child(huntaway_a11y::text("Writing today's…")),
            );
        }
        if let Some(r) = &routine {
            let next = if r.enabled {
                match &r.next_run_at {
                    Some(n) => format!(
                        "Next {} ({})",
                        time_until(n, huntaway_widgets::time::now_ms()),
                        local_time(n)
                    ),
                    None => trigger_text(&r.trigger, tz.as_ref()),
                }
            } else {
                "Paused".into()
            };
            let id = r.id.clone();
            let this = this.clone();
            let run = Button::new("brief-run")
                .small()
                .ghost()
                .disabled(self.running || working)
                .title("Write today's brief now");
            let run = if self.running {
                run.child(spinner(12., theme::muted()))
            } else {
                run.icon(Icon::Play, 12.)
            };
            bar = bar.child(
                div()
                    .ml_auto()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::faint())
                    .child(
                        div()
                            .id("brief-next")
                            .truncate()
                            .when_some(r.next_run_at.clone().filter(|_| r.enabled), |d, n| {
                                d.tooltip(huntaway_widgets::tooltip::text(locale_string(&n)))
                            })
                            .child(huntaway_a11y::text(next)),
                    )
                    .child(run.label("Run now").on_click(move |_, _, cx| {
                        let id = id.clone();
                        this.update(cx, |b, cx| {
                            b.running = true;
                            let client = b.client.clone();
                            let host = b.host.clone();
                            mutate(
                                &client,
                                &host,
                                "automations.run",
                                json!({"id": id}),
                                cx,
                                |b, r, _| {
                                    b.running = false;
                                    b.err = r.err().flatten();
                                },
                            );
                        })
                    })),
            );
        }
        let error = shown_err.map(|e| {
            div()
                .flex_none()
                .bg(alpha(tw::red_500(), 0.1))
                .px(px(12.))
                .py(px(6.))
                .text_px(12.)
                .text_color(tw::red_300())
                .child(huntaway_a11y::text(e))
        });
        let html = doc
            .as_ref()
            .and_then(|d| d.content.as_deref())
            .map(brief_doc);
        let body: AnyElement = if doc.is_none() && doc_err.is_none() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(spinner(16., theme::muted()))
                .into_any_element()
        } else if let Some(html) = html {
            let items = doc
                .as_ref()
                .and_then(|d| d.items.clone())
                .unwrap_or_default();
            let frame: AnyElement = if crate::frames::available(cx) {
                let mut d = crate::frames::FrameDoc::sandboxed(html, "Morning brief");
                d.sandbox = "allow-popups allow-popups-to-escape-sandbox".into();
                d.color_scheme = "normal".into();
                let version = doc.as_ref().and_then(|d| d.version).unwrap_or(0);
                self.frames
                    .wrap(
                        crate::frames::frame(format!("brief-{}-{version}", self.task_id), d)
                            .size_full(),
                    )
                    .into_any_element()
            } else {
                div()
                    .p(px(32.))
                    .text_px(13.)
                    .text_color(gpui::black())
                    .child(huntaway_a11y::text(
                        "The brief is a page of its own: open the board in a browser to read it.",
                    ))
                    .into_any_element()
            };
            div()
                .flex()
                .size_full()
                .min_h_0()
                .child(div().min_w_0().flex_1().h_full().bg(white(1.)).child(frame))
                .child(self.items(&items, cx))
                .into_any_element()
        } else {
            let inner: Option<AnyElement> = match (&list, &routine) {
                (None, _) => None,
                (Some(_), Some(r)) => Some(
                    div()
                        .rounded(px(12.))
                        .border_1()
                        .border_dashed()
                        .border_color(theme::line())
                        .p(px(24.))
                        .text_center()
                        .text_px(13.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "No brief yet. {} runs {}: press Run now for one today.",
                            r.name,
                            trigger_text(&r.trigger, tz.as_ref()).replacen("At", "at", 1)
                        )))
                        .into_any_element(),
                ),
                (Some(_), None) => Some(self.setup(window, cx)),
            };
            div()
                .id("brief-empty")
                .size_full()
                .overflow_y_scroll()
                .child(div().mx_auto().max_w(px(576.)).p(px(32.)).children(inner))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(bar)
            .children(error)
            .child(div().relative().min_h_0().flex_1().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_kept_by_kind_and_topic() {
        assert_eq!(item_key(BriefKind::Mail, "Invoices"), "mail:invoices");
        let r = parse_rated(Some(r#"{"mail:a":"up","x":"sideways","b":1}"#));
        assert_eq!(r.len(), 1);
        assert_eq!(r.get("mail:a").map(String::as_str), Some("up"));
        assert!(parse_rated(Some("[]")).is_empty());
        let cut = parse_rated(Some(r#"{"mail:party \ud83c":"up","mail:a":"down"}"#));
        assert_eq!(cut.get("mail:a").map(String::as_str), Some("down"));
        assert_eq!(cut.len(), 2);
        assert!(parse_rated(None).is_empty());
    }

    #[test]
    fn the_brief_loses_its_scripts() {
        let d = brief_doc(
            r#"<p onclick="x()">Hi</p><script>alert(1)</script><link rel=stylesheet href=//x>"#,
        );
        assert!(d.starts_with("<!doctype html><meta http-equiv=\"Content-Security-Policy\""));
        assert!(d.ends_with("<p>Hi</p>"), "{d}");
    }

    #[test]
    fn the_brief_loses_what_hides_from_a_pattern() {
        // brief.test.mjs' page: a script after an empty comment, an encoded refresh, one with a `>` in an attribute,
        // a link that targets its own frame, an onerror.
        let page = "<!--><script>bad()</script>--><!doctype html><html><head>\
            <meta http-equiv='ref&#114;esh' content='1;url=http://evil.test/encoded'>\
            <meta content='1;url=http://evil.test/?a>' http-equiv='refresh'><meta charset=utf-8>\
            </head><body><h1>Morning brief</h1>\
            <a id=self href='http://evil.test/self' target='_self'>Open it here</a>\
            <img src='x' onerror=\"document.body.dataset.ran='yes'\"><noscript><p>x</p></noscript>\
            <style>a > b { color: red }</style></body></html>";
        let d = clean_html(page);
        assert!(!d.contains("script"), "{d}");
        assert!(
            !d.contains("evil.test/encoded") && !d.contains("evil.test/?a"),
            "{d}"
        );
        assert!(d.contains("<meta charset=\"utf-8\">"), "{d}");
        assert!(
            d.contains(
                "<a id=\"self\" href=\"http://evil.test/self\" target=\"_blank\" rel=\"noopener noreferrer\">"
            ),
            "{d}"
        );
        assert!(d.contains("<img src=\"x\">"), "{d}");
        assert!(!d.contains("noscript"), "{d}");
        assert!(d.contains("<style>a > b { color: red }</style>"), "{d}");
        assert!(d.starts_with("<!-->-->"), "{d}");
    }
}
