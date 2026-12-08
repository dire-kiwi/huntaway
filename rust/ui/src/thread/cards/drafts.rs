//! The "Show outgoing mail and events as drafts" experiment (`draft_cards`; draftCards.tsx and drafts.ts): a prompt for a
//! tool a person reads as a message, drawn as that message. A mail is sent (Send, the prompt's Allow) or discarded
//! (Deny), and on Claude Code edited first: its To, Cc, Bcc, Subject and body go back as the tool's input
//! (`permissions.answer`'s `input`). An event is added or changed, or discarded. Always allow stays where it is.
//!
//! The tool names and arguments are workspace-mcp's (the assistant's Google server): `send_gmail_message`,
//! `draft_gmail_message` and `manage_event` (and the older event tools). Anything else, or an input that doesn't read
//! as one, is no draft: the card is the usual one.

use chrono::{Datelike, NaiveDate};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use super::super::ThreadView;
use super::super::model::PromptData;
use super::prompts::{prompt_rule, skipped_line};
use super::{Tone, attention, error_line, id, outcome, t, tinted};
use crate::frames::{FrameDoc, frame};

/// A mail as the agent would send it (or save as a draft).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MailDraft {
    /// `draft_gmail_message`: saved as a draft, not sent.
    draft: bool,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
    html: bool,
    /// A reply in this thread.
    thread: Option<String>,
    /// A forward of this message (the body is a note above it).
    forward: Option<String>,
    attachments: Vec<String>,
}

/// A calendar event as the agent would make it, or what it would change of one.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EventDraft {
    create: bool,
    title: String,
    start: String,
    end: String,
    zone: String,
    attendees: Vec<String>,
    location: String,
    description: String,
    meet: bool,
    recurrence: Vec<String>,
    event: Option<String>,
    /// An update's changes, by name ("the title", "the time"…).
    changes: Vec<&'static str>,
}

impl EventDraft {
    /// Whether the card has the event itself: a new one, or a change's new values.
    pub(super) fn shown(&self) -> bool {
        self.create || !self.changes.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Draft {
    Mail(MailDraft),
    Event(EventDraft),
}

const MAIL_TOOLS: &[&str] = &["send_gmail_message", "draft_gmail_message"];
const EVENT_TOOLS: &[&str] = &[
    "manage_event",
    "create_event",
    "modify_event",
    "update_event",
];

/// What an event update changes, named as the card names them.
const CHANGES: &[(&str, &[&str])] = &[
    ("the title", &["summary"]),
    ("the time", &["start_time", "end_time"]),
    (
        "the time zone",
        &["timezone", "start_timezone", "end_timezone"],
    ),
    ("the attendees", &["attendees"]),
    ("the place", &["location"]),
    ("the description", &["description"]),
    (
        "the video call",
        &[
            "add_google_meet",
            "conference_data",
            "conference_provider",
            "conference_uri",
        ],
    ),
    ("how it repeats", &["recurrence"]),
    ("the reminders", &["reminders", "use_default_reminders"]),
    ("the attachments", &["attachments"]),
    ("whether it shows as busy", &["transparency"]),
    ("who can see it", &["visibility"]),
    ("its colour", &["color_id"]),
    (
        "what guests can do",
        &[
            "guests_can_modify",
            "guests_can_invite_others",
            "guests_can_see_other_guests",
        ],
    ),
];

/// A tool's own name, without its MCP server's `mcp__<server>__`.
fn bare(tool: &str) -> &str {
    tool.strip_prefix("mcp__")
        .and_then(|rest| rest.find("__").map(|at| &rest[at + 2..]))
        .filter(|s| !s.is_empty())
        .unwrap_or(tool)
}

static NO_FIELDS: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

fn fields(x: &Value) -> &Map<String, Value> {
    x.as_object().unwrap_or(&NO_FIELDS)
}

/// Codex asks for an MCP tool with its arguments beside its question (`{message, arguments}`): the arguments.
fn tool_args(input: &Value) -> &Map<String, Value> {
    let f = fields(input);
    if f.get("message").is_some_and(Value::is_string) && f.contains_key("arguments") {
        fields(&f["arguments"])
    } else {
        f
    }
}

fn string(a: &Map<String, Value>, k: &str) -> Option<String> {
    a.get(k).and_then(Value::as_str).map(str::to_owned)
}

fn text(a: &Map<String, Value>, k: &str) -> String {
    string(a, k)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn list(a: &Map<String, Value>, k: &str) -> Vec<Value> {
    a.get(k)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Attendees as workspace-mcp takes them: addresses, objects with `email`, or a mix.
fn people(x: Option<&Value>) -> Vec<String> {
    let all: Vec<String> = match x {
        Some(Value::String(s)) => s.split(',').map(str::to_owned).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|p| match p {
                Value::String(s) => s.clone(),
                other => other
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            })
            .collect(),
        _ => vec![],
    };
    all.into_iter()
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty())
        .collect()
}

fn attachment_name(a: &Value) -> String {
    if let Some(s) = a.as_str() {
        return s.to_owned();
    }
    let f = fields(a);
    let name = text(f, "filename");
    if !name.is_empty() {
        return name;
    }
    let path = text(f, "path");
    if let Some(last) = path.rsplit('/').next().filter(|l| !l.is_empty()) {
        return last.to_owned();
    }
    let url = text(f, "url");
    if !url.is_empty() {
        return url;
    }
    "an attachment".into()
}

/// The draft a prompt for `tool` with `input` is, if it's one (`draftOf`).
pub(super) fn draft_of(tool: &str, input: &Value) -> Option<Draft> {
    let name = bare(tool);
    let a = tool_args(input);
    if MAIL_TOOLS.contains(&name) {
        let forward = Some(text(a, "forward_message_id")).filter(|s| !s.is_empty());
        let thread = Some(text(a, "thread_id")).filter(|s| !s.is_empty());
        let to = text(a, "to");
        // A mail with nobody to send it to, nothing to say and nothing it replies to or forwards isn't one to show.
        if to.is_empty()
            && text(a, "subject").is_empty()
            && text(a, "body").is_empty()
            && forward.is_none()
            && thread.is_none()
        {
            return None;
        }
        return Some(Draft::Mail(MailDraft {
            draft: name == "draft_gmail_message",
            to,
            cc: text(a, "cc"),
            bcc: text(a, "bcc"),
            subject: string(a, "subject").unwrap_or_default(),
            body: string(a, "body").unwrap_or_default(),
            html: a.get("body_format").and_then(Value::as_str) == Some("html"),
            thread,
            forward,
            attachments: list(a, "attachments").iter().map(attachment_name).collect(),
        }));
    }
    if EVENT_TOOLS.contains(&name) {
        let given = text(a, "action").to_lowercase();
        let action = match name {
            "manage_event" => given.as_str(),
            "create_event" => "create",
            _ => "update",
        };
        if action != "create" && action != "update" {
            return None;
        }
        let has = |k: &str| a.get(k).is_some_and(|v| !v.is_null());
        let changes = if action == "update" {
            CHANGES
                .iter()
                .filter(|(_, keys)| keys.iter().any(|k| has(k)))
                .map(|(label, _)| *label)
                .collect()
        } else {
            vec![]
        };
        let or = |a1: String, b: String| if a1.is_empty() { b } else { a1 };
        let zones = [
            or(text(a, "start_timezone"), text(a, "timezone")),
            or(text(a, "end_timezone"), text(a, "timezone")),
        ];
        let zone = if zones[0] == zones[1] {
            zones[0].clone()
        } else {
            zones
                .iter()
                .filter(|z| !z.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" \u{2192} ")
        };
        let event = EventDraft {
            create: action == "create",
            title: text(a, "summary"),
            start: text(a, "start_time"),
            end: text(a, "end_time"),
            zone,
            attendees: people(a.get("attendees")),
            location: text(a, "location"),
            description: string(a, "description").unwrap_or_default(),
            meet: a.get("add_google_meet") == Some(&Value::Bool(true)),
            recurrence: list(a, "recurrence")
                .iter()
                .filter_map(Value::as_str)
                .filter(|r| !r.is_empty())
                .map(str::to_owned)
                .collect(),
            event: Some(text(a, "event_id")).filter(|s| !s.is_empty()),
            changes,
        };
        if event.create && event.title.is_empty() && event.start.is_empty() {
            return None;
        }
        return Some(Draft::Event(event));
    }
    None
}

// ---------- times ----------

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

struct Moment {
    day: String,
    time: Option<String>,
    offset: Option<String>,
}

/// An RFC 3339 time (or a date) as it's written, on its own clock: not moved to the viewer's.
fn moment(s: &str) -> Option<Moment> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::\d{2}(?:\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?)?$",
        )
        .expect("a pattern")
    });
    let m = RE.captures(s)?;
    let n = |i: usize| m.get(i).map(|g| g.as_str());
    let date = NaiveDate::from_ymd_opt(
        n(1)?.parse().ok()?,
        n(2)?.parse().ok()?,
        n(3)?.parse().ok()?,
    )?;
    let day = format!(
        "{} {} {} {}",
        WEEKDAYS[date.weekday().num_days_from_sunday() as usize],
        date.day(),
        MONTHS[date.month0() as usize],
        date.year()
    );
    let offset = n(6).map(|off| {
        if off == "Z" {
            "UTC".to_owned()
        } else if off.len() == 5 {
            format!("UTC{}:{}", &off[..3], &off[3..])
        } else {
            format!("UTC{off}")
        }
    });
    Some(Moment {
        day,
        time: n(4).map(|h| format!("{h}:{}", n(5).unwrap_or("00"))),
        offset,
    })
}

/// When an event is, as its own clock and zone say (`eventWhen`): "Mon 16 Nov 2026, 14:00 – 15:00
/// (Pacific/Auckland)", an all-day event's days, or the times as given if they don't read.
fn event_when(e: &EventDraft) -> String {
    if e.start.is_empty() && e.end.is_empty() {
        return String::new();
    }
    let s = moment(&e.start);
    let t = moment(&e.end);
    if (!e.start.is_empty() && s.is_none()) || (!e.end.is_empty() && t.is_none()) {
        let both: Vec<&str> = [e.start.as_str(), e.end.as_str()]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        return both.join(" \u{2013} ")
            + &if e.zone.is_empty() {
                String::new()
            } else {
                format!(" ({})", e.zone)
            };
    }
    let zone = if e.zone.is_empty() {
        s.as_ref()
            .and_then(|m| m.offset.clone())
            .or_else(|| t.as_ref().and_then(|m| m.offset.clone()))
            .unwrap_or_default()
    } else {
        e.zone.clone()
    };
    let z = if zone.is_empty() {
        String::new()
    } else {
        format!(" ({zone})")
    };
    match (&s, &t) {
        (Some(s), Some(t)) if s.time.is_none() && t.time.is_none() => {
            // All day: the end date is exclusive.
            if s.day == t.day {
                format!("{}, all day", s.day)
            } else {
                format!("{} \u{2013} {} (all day, to the end before)", s.day, t.day)
            }
        }
        (Some(s), Some(t)) => {
            let (st, tt) = (
                s.time.clone().unwrap_or_default(),
                t.time.clone().unwrap_or_default(),
            );
            if s.day == t.day {
                format!("{}, {st} \u{2013} {tt}{z}", s.day)
            } else {
                format!("{}, {st} \u{2013} {}, {tt}{z}", s.day, t.day)
            }
        }
        _ => {
            let (word, one) = match (&s, &t) {
                (Some(s), _) => ("From", s),
                (None, Some(t)) => ("Until", t),
                _ => return String::new(),
            };
            format!(
                "{word} {}{}{z}",
                one.day,
                one.time
                    .as_ref()
                    .map(|x| format!(", {x}"))
                    .unwrap_or_default()
            )
        }
    }
}

// ---------- editing ----------

/// What of a mail the card edits.
#[derive(Clone, Debug, PartialEq)]
struct MailEdit {
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
}

impl MailEdit {
    fn of(m: &MailDraft) -> Self {
        Self {
            to: m.to.clone(),
            cc: m.cc.clone(),
            bcc: m.bcc.clone(),
            subject: m.subject.clone(),
            body: m.body.clone(),
        }
    }
    fn get(&self, k: &str) -> &str {
        match k {
            "to" => &self.to,
            "cc" => &self.cc,
            "bcc" => &self.bcc,
            "subject" => &self.subject,
            _ => &self.body,
        }
    }
}

const EDITED: [&str; 5] = ["to", "cc", "bcc", "subject", "body"];

/// The input the tool runs with once mail `was` (asked with `input`) is edited to `edit`: its own, with the fields
/// edited (an address emptied left out). None when nothing changed (`editedInput`).
fn edited_input(input: &Value, was: &MailDraft, edit: &MailEdit) -> Option<Value> {
    let before = MailEdit::of(was);
    if EDITED.iter().all(|k| edit.get(k) == before.get(k)) {
        return None;
    }
    let mut next = fields(input).clone();
    for k in EDITED {
        if edit.get(k) == before.get(k) {
            continue;
        }
        if edit.get(k).is_empty() && k != "body" && k != "subject" {
            next.remove(k);
        } else {
            next.insert(k.into(), json!(edit.get(k)));
        }
    }
    Some(Value::Object(next))
}

// ---------- HTML ----------

/// What a mail's HTML body may load in its frame (drafts.ts' `MAIL_CSP`): its own inline styles, and images and fonts
/// in data: URLs; no scripts, no remote images, no frames, forms or base.
const MAIL_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; frame-src 'none'; form-action 'none'; base-uri 'none'";

/// A mail's HTML body as its frame's document: the policy first, then the mail on a white page, links in a new tab.
fn mail_frame_doc(html: &str) -> String {
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{MAIL_CSP}\"><base target=\"_blank\"><style>html{{background:#fff;color:#202124;font:14px/1.5 system-ui,sans-serif}}body{{margin:12px}}</style>\n{html}"
    )
}

/// The frame of a mail's HTML body (`HtmlBody`): sandboxed without scripts, of the page's origin only so it can be
/// sized (it can do nothing with that), loading nothing from elsewhere.
fn mail_frame(id_: String, html: &str) -> AnyElement {
    let doc = FrameDoc {
        srcdoc: mail_frame_doc(html).into(),
        src: "".into(),
        allow: "".into(),
        title: "The mail's body".into(),
        sandbox: "allow-same-origin allow-popups allow-popups-to-escape-sandbox".into(),
        referrer_policy: "no-referrer".into(),
        color_scheme: "light".into(),
        board_links: false,
    };
    div()
        .w_full()
        .h(px(120.))
        .rounded_b(px(6.))
        .bg(gpui::white())
        .child(frame(id_, doc).w_full().h(px(120.)))
        .into_any_element()
}

/// "the title, the time and the place".
fn listed(xs: &[&str]) -> String {
    match xs.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_owned(),
        None => String::new(),
    }
}

/// A row of a mail's or an event's: its label, and what it says.
fn row(label: impl IntoElement, wide: bool, value: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .py(px(2.))
        .child(
            t(11.5, 17.25)
                .flex_none()
                .text_color(theme::faint())
                .when(wide, |d| d.w(px(56.)))
                .when(!wide, |d| d.w(px(16.)).self_center())
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(value))
}

impl ThreadView {
    /// A prompt drawn as the mail or event it is (`DraftCard`).
    pub(super) fn render_draft(
        &mut self,
        key: &str,
        data: &PromptData,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match draft {
            Draft::Mail(mail) => self.render_mail(key, data, &mail, window, cx),
            Draft::Event(event) => self.render_event(key, data, &event, cx),
        }
    }

    /// What became of a draft, once it's settled (`Settled`).
    fn settled(data: &PromptData, allowed: &str) -> AnyElement {
        let (tone, said) = match data.status.as_str() {
            "allowed" => (Tone::Good, allowed.to_owned()),
            "denied" => (Tone::Bad, "discarded".to_owned()),
            "skipped" => (Tone::Bad, "not sent".to_owned()),
            other => (Tone::Plain, other.to_owned()),
        };
        outcome(tone, said)
    }

    /// A settled draft in a line until it's opened (`Folded`).
    fn folded(&mut self, key: &str, summary: String, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let open_key = format!("{key}/draft-open");
        let open = self.cards.opened.contains(&open_key);
        let line = t(12., 18.)
            .id(id(open_key.clone()))
            .flex()
            .max_w_full()
            .items_center()
            .gap(px(4.))
            .text_color(theme::faint())
            .hover(|s| s.text_color(theme::muted()))
            .on_click(cx.listener(move |v, _, _, cx| {
                if !v.cards.opened.remove(&open_key) {
                    v.cards.opened.insert(open_key.clone());
                }
                cx.notify();
            }))
            .child(div().flex_none().child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            )))
            .child(div().truncate().child(huntaway_a11y::text(summary)))
            .a11y(Node::new(Role::Button).expanded(open))
            .into_any_element();
        (line, open)
    }

    /// The mail's edited fields, while it's being edited (`edit`).
    fn mail_edit(&self, key: &str, cx: &gpui::App) -> Option<MailEdit> {
        if !self.cards.opened.contains(&format!("{key}/mail-edit")) {
            return None;
        }
        let f = |k: &str| self.input_text(&format!("{key}/mail/{k}"), cx);
        Some(MailEdit {
            to: f("to"),
            cc: f("cc"),
            bcc: f("bcc"),
            subject: f("subject"),
            body: f("body"),
        })
    }

    /// The mail as it would go out, or the fields to edit it in (`MailView`).
    fn mail_view(
        &mut self,
        key: &str,
        mail: &MailDraft,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut head = div()
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .py(px(6.));
        if editing {
            for (k, label) in [
                ("to", "To"),
                ("cc", "Cc"),
                ("bcc", "Bcc"),
                ("subject", "Subject"),
            ] {
                let start = MailEdit::of(mail).get(k).to_owned();
                let input = self.card_input(format!("{key}/mail/{k}"), window, cx, move |w, cx| {
                    TextInput::new(w, cx)
                        .with_style(InputStyle::field())
                        .with_text(&start)
                        .with_label(label)
                });
                head = head.child(row(huntaway_a11y::text(label), true, input));
            }
        } else {
            let to: AnyElement = if mail.to.is_empty() {
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(if mail.thread.is_some() {
                        "(the thread's sender)"
                    } else {
                        "(nobody)"
                    }))
                    .into_any_element()
            } else {
                huntaway_a11y::text(mail.to.clone()).into_any_element()
            };
            head = head.child(row(huntaway_a11y::text("To"), true, to));
            if !mail.cc.is_empty() {
                head = head.child(row(
                    huntaway_a11y::text("Cc"),
                    true,
                    huntaway_a11y::text(mail.cc.clone()),
                ));
            }
            if !mail.bcc.is_empty() {
                head = head.child(row(
                    huntaway_a11y::text("Bcc"),
                    true,
                    huntaway_a11y::text(mail.bcc.clone()),
                ));
            }
            let subject: AnyElement = if mail.subject.is_empty() {
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(if mail.forward.is_some() {
                        "Fwd: (its subject)"
                    } else {
                        "(none)"
                    }))
                    .into_any_element()
            } else {
                div()
                    .semibold()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(mail.subject.clone()))
                    .into_any_element()
            };
            head = head.child(row(huntaway_a11y::text("Subject"), true, subject));
        }
        if mail.thread.is_some() {
            head = head.child(row(
                div(),
                true,
                huntaway_a11y::text("A reply in its thread"),
            ));
        }
        if mail.forward.is_some() {
            head = head.child(row(
                div(),
                true,
                huntaway_a11y::text(format!(
                    "Forwards a message{}",
                    if mail.body.is_empty() {
                        ""
                    } else {
                        ", with this note above it"
                    }
                )),
            ));
        }
        let body: AnyElement = if editing {
            let start = mail.body.clone();
            let rows = (start.split('\n').count() + 1).clamp(5, 16);
            let label = if mail.html { "Body (HTML)" } else { "Body" };
            let input = self.card_input(format!("{key}/mail/body"), window, cx, move |w, cx| {
                TextArea::new(w, cx)
                    .with_style(InputStyle {
                        min_lines: rows,
                        ..InputStyle::textarea()
                    })
                    .with_text(&start)
                    .with_label(label)
            });
            div()
                .p(px(8.))
                .child(input)
                .when(mail.html, |d| {
                    d.child(t(11.5, 17.25).mt(px(4.)).text_color(theme::faint()).child(
                        huntaway_a11y::text("The body is HTML: you're editing its markup."),
                    ))
                })
                .into_any_element()
        } else if mail.html && !mail.body.is_empty() {
            mail_frame(format!("mail:{key}"), &mail.body)
        } else {
            div()
                .max_h(px(448.))
                .px(px(12.))
                .py(px(8.))
                .text_color(theme::fg())
                .child(if mail.body.is_empty() {
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("(no body)"))
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .children(mail.body.split('\n').map(|l| {
                            div()
                                .min_h(px(19.5))
                                .child(huntaway_a11y::text(l.to_owned()))
                        }))
                        .into_any_element()
                })
                .into_any_element()
        };
        t(13., 19.5)
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel_2())
            .child(head)
            .child(body)
            .when(!mail.attachments.is_empty(), |d| {
                d.child(
                    t(12., 18.)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .border_t_1()
                        .border_color(theme::line())
                        .px(px(12.))
                        .py(px(6.))
                        .text_color(theme::muted())
                        .child(icon(Icon::Paperclip, 12., theme::faint()))
                        .child(huntaway_a11y::text(mail.attachments.join(", "))),
                )
            })
            .a11y(Node::new(Role::Generic).attr("data-draft", "mail"))
            .into_any_element()
    }

    /// Allow (as `allow`), Always allow (unless a rule asks each time) and Discard, while it waits (`Answers`).
    #[allow(clippy::too_many_arguments)]
    fn draft_answers(
        &mut self,
        key: &str,
        data: &PromptData,
        allow_icon: Icon,
        allow: String,
        input: Option<Value>,
        middle: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.busy(key).is_some();
        let decide = |decision: &'static str| {
            let (k, request, input) = (key.to_owned(), data.request_id.clone(), input.clone());
            cx.listener(move |v: &mut ThreadView, _: &gpui::ClickEvent, _, cx| {
                let answer = match &input {
                    Some(i) if decision != "deny" => json!({ "decision": decision, "input": i }),
                    _ => json!({ "decision": decision }),
                };
                v.answer_prompt(&k, decision, &request, answer, cx);
            })
        };
        div()
            .mt(px(12.))
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(
                Button::new(id(format!("{key}:allow")))
                    .small()
                    .primary()
                    .disabled(busy)
                    .icon(allow_icon, 13.)
                    .label(allow)
                    .on_click(decide("allow")),
            )
            .children(middle)
            .when(data.rule.is_none(), |d| {
                d.child(
                    Button::new(id(format!("{key}:always")))
                        .small()
                        .disabled(busy)
                        .label(format!("Always allow {} for this thread", data.tool_name))
                        .on_click(decide("allow_always")),
                )
            })
            .child(
                Button::new(id(format!("{key}:deny")))
                    .small()
                    .danger()
                    .disabled(busy)
                    .label("Discard")
                    .on_click(decide("deny")),
            )
            .children(self.cards.errors.get(key).map(|e| error_line(e)))
            .into_any_element()
    }

    /// A card's head line: its icon, what it is, who asked, and what became of it.
    fn draft_head(
        &mut self,
        data: &PromptData,
        ico: Icon,
        said: String,
        settled: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = data.status == "pending";
        t(13., 19.5)
            .mb(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(
                ico,
                15.,
                if pending {
                    attention()
                } else {
                    theme::faint().into()
                },
            ))
            .child(
                div()
                    .text_color(if pending { theme::fg() } else { theme::muted() })
                    .child(huntaway_a11y::text(said)),
            )
            .children(self.prompt_from(data, cx))
            .children(settled)
            .into_any_element()
    }

    /// `MailCard`.
    fn render_mail(
        &mut self,
        key: &str,
        data: &PromptData,
        mail: &MailDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = data.status == "pending";
        // Codex's (and an ACP agent's) approval says yes or no: it can't carry an edited mail.
        let editable = !matches!(data.agent.as_deref(), Some("codex" | "acp"));
        let edit = if pending {
            self.mail_edit(key, cx)
        } else {
            None
        };
        let editing = edit.is_some();
        let input = edit
            .as_ref()
            .and_then(|e| edited_input(&data.input, mail, e));
        let asker = match data.agent.as_deref() {
            Some("codex") => "Codex",
            Some("acp") => "The agent",
            _ => "Claude",
        };
        let said = if pending {
            format!(
                "{asker} wants to {}",
                if mail.draft {
                    "save a draft"
                } else {
                    "send a mail"
                }
            )
        } else if mail.draft {
            "A draft".into()
        } else {
            "A mail".into()
        };
        let settled =
            (!pending).then(|| Self::settled(data, if mail.draft { "saved" } else { "sent" }));
        let head = self.draft_head(data, Icon::Mail, said, settled, cx);
        let body: AnyElement = if pending {
            self.mail_view(key, mail, editing, window, cx)
        } else {
            let summary = format!(
                "To {}{}",
                if mail.to.is_empty() {
                    "(nobody)"
                } else {
                    mail.to.as_str()
                },
                if mail.subject.is_empty() {
                    String::new()
                } else {
                    format!(" \u{b7} {}", mail.subject)
                }
            );
            let (line, open) = self.folded(key, summary, cx);
            let pane = open.then(|| self.mail_view(key, mail, false, window, cx));
            div()
                .child(line)
                .children(pane.map(|p| div().mt(px(6.)).child(p)))
                .into_any_element()
        };
        let answers = pending.then(|| {
            let busy = self.busy(key).is_some();
            let middle = editable.then(|| {
                let k = key.to_owned();
                if editing {
                    Button::new(id(format!("{key}:undo")))
                        .small()
                        .ghost()
                        .disabled(busy)
                        .title("Put the mail back as the agent wrote it")
                        .label("Undo edits")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.cards.opened.remove(&format!("{k}/mail-edit"));
                            for f in EDITED {
                                v.cards.inputs.remove(&format!("{k}/mail/{f}"));
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    Button::new(id(format!("{key}:edit")))
                        .small()
                        .disabled(busy)
                        .icon(Icon::Pencil, 13.)
                        .label("Edit")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.cards.opened.insert(format!("{k}/mail-edit"));
                            cx.notify();
                        }))
                        .into_any_element()
                }
            });
            let allow = format!(
                "{}{}",
                if mail.draft { "Save draft" } else { "Send" },
                if input.is_some() { " as edited" } else { "" }
            );
            self.draft_answers(key, data, Icon::Send, allow, input.clone(), middle, cx)
        });
        tinted(pending, false)
            .child(head)
            .child(body)
            .when(pending && input.is_some(), |d| {
                d.child(
                    t(12., 18.)
                        .mt(px(6.))
                        .text_color(attention())
                        .child(huntaway_a11y::text("Edited: it goes as you see it here.")),
                )
            })
            .when(!pending && data.edited, |d| {
                d.child(t(12., 18.).mt(px(6.)).text_color(theme::muted()).child(
                    huntaway_a11y::text(format!(
                        "{} as you edited it.",
                        if data.status == "allowed" {
                            if mail.draft { "Saved" } else { "Sent" }
                        } else {
                            "Allowed"
                        }
                    )),
                ))
            })
            .children(prompt_rule(data, pending))
            .children(skipped_line(&data.status))
            .children(answers)
            .a11y(Node::new(Role::Group).name(if mail.draft {
                "Draft mail"
            } else {
                "Mail to send"
            }))
            .into_any_element()
    }

    /// An event as it would be made, or the parts of one an update sets (`EventView`).
    fn event_view(event: &EventDraft) -> AnyElement {
        let when = event_when(event);
        let labelled = |ico: Icon, label: &'static str| {
            icon(ico, 12., theme::faint()).a11y(Node::new(Role::Image).name(label))
        };
        t(13., 19.5)
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel_2())
            .px(px(12.))
            .py(px(8.))
            .when(!event.title.is_empty(), |d| {
                d.child(
                    t(14., 21.)
                        .mb(px(4.))
                        .semibold()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(event.title.clone())),
                )
            })
            .when(!when.is_empty(), |d| {
                d.child(row(
                    labelled(Icon::Clock, "When"),
                    false,
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(when.clone())),
                ))
            })
            .when(!event.attendees.is_empty(), |d| {
                d.child(row(
                    labelled(Icon::Users, "Attendees"),
                    false,
                    huntaway_a11y::text(event.attendees.join(", ")),
                ))
            })
            .when(!event.location.is_empty(), |d| {
                d.child(row(
                    labelled(Icon::MapPin, "Where"),
                    false,
                    huntaway_a11y::text(event.location.clone()),
                ))
            })
            .when(event.meet, |d| {
                d.child(row(
                    labelled(Icon::Video, "Video call"),
                    false,
                    huntaway_a11y::text("Google Meet"),
                ))
            })
            .when(!event.recurrence.is_empty(), |d| {
                d.child(row(
                    labelled(Icon::Repeat, "Repeats"),
                    false,
                    t(12., 18.)
                        .mono()
                        .child(huntaway_a11y::text(event.recurrence.join(", "))),
                ))
            })
            .when(!event.description.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(6.))
                        .border_t_1()
                        .border_color(theme::line())
                        .pt(px(6.))
                        .text_color(theme::muted())
                        .children(event.description.split('\n').map(|l| {
                            div()
                                .min_h(px(19.5))
                                .child(huntaway_a11y::text(l.to_owned()))
                        })),
                )
            })
            .a11y(Node::new(Role::Generic).attr("data-draft", "event"))
            .into_any_element()
    }

    /// `EventCard`.
    fn render_event(
        &mut self,
        key: &str,
        data: &PromptData,
        event: &EventDraft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = data.status == "pending";
        let create = event.create;
        let asker = match data.agent.as_deref() {
            Some("codex") => "Codex",
            Some("acp") => "The agent",
            _ => "Claude",
        };
        let said = if pending {
            format!(
                "{asker} wants to {}",
                if create {
                    "add an event"
                } else {
                    "change an event"
                }
            )
        } else if create {
            "An event".into()
        } else {
            "A change to an event".into()
        };
        let settled =
            (!pending).then(|| Self::settled(data, if create { "added" } else { "changed" }));
        let head = self.draft_head(
            data,
            if create {
                Icon::CalendarPlus
            } else {
                Icon::CalendarClock
            },
            said,
            settled,
            cx,
        );
        let pane = || {
            div()
                .when(!create, |d| {
                    let changes = if event.changes.is_empty() {
                        "Changes the event".to_owned()
                    } else {
                        format!("Changes {}", listed(&event.changes))
                    };
                    let of = if event.title.is_empty() {
                        event
                            .event
                            .as_ref()
                            .map(|e| format!(" of event {e}"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let end = if event.changes.is_empty() {
                        "."
                    } else {
                        ", to:"
                    };
                    d.child(
                        t(12.5, 18.75)
                            .mb(px(6.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!("{changes}{of}{end}"))),
                    )
                })
                .when(event.shown(), |d| d.child(Self::event_view(event)))
                .into_any_element()
        };
        let body: AnyElement = if pending {
            pane()
        } else {
            let when = event_when(event);
            let summary = [
                if event.title.is_empty() {
                    "(untitled)".to_owned()
                } else {
                    event.title.clone()
                },
                when,
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{b7} ");
            let (line, open) = self.folded(key, summary, cx);
            div()
                .child(line)
                .when(open, |d| d.child(div().mt(px(6.)).child(pane())))
                .into_any_element()
        };
        let answers = pending.then(|| {
            let allow = if create {
                "Add the event"
            } else {
                "Change the event"
            };
            self.draft_answers(key, data, Icon::Check, allow.to_owned(), None, None, cx)
        });
        tinted(pending, false)
            .child(head)
            .child(body)
            .children(prompt_rule(data, pending))
            .children(skipped_line(&data.status))
            .children(answers)
            .a11y(Node::new(Role::Group).name(if create {
                "Event to add"
            } else {
                "Event to change"
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_mail_and_an_event() {
        let mail = draft_of(
            "mcp__google__send_gmail_message",
            &json!({ "to": " kim@example.com ", "subject": "Invoice", "body": "Hi", "body_format": "plain" }),
        );
        let Some(Draft::Mail(m)) = mail else {
            panic!("a mail")
        };
        assert_eq!(
            (m.to.as_str(), m.draft, m.html),
            ("kim@example.com", false, false)
        );
        assert_eq!(
            draft_of("mcp__google__send_gmail_message", &json!({})),
            None
        );
        let event = draft_of(
            "mcp__google__manage_event",
            &json!({ "action": "create", "summary": "1:1 with Sam", "start_time": "2026-11-16T14:00:00", "end_time": "2026-11-16T14:30:00", "timezone": "Pacific/Auckland" }),
        );
        let Some(Draft::Event(e)) = event else {
            panic!("an event")
        };
        assert_eq!(
            event_when(&e),
            "Mon 16 Nov 2026, 14:00 \u{2013} 14:30 (Pacific/Auckland)"
        );
        let update = draft_of(
            "manage_event",
            &json!({ "action": "update", "event_id": "e1", "location": "Queen St" }),
        );
        let Some(Draft::Event(u)) = update else {
            panic!("an update")
        };
        assert_eq!(u.changes, vec!["the place"]);
        // Codex's arguments beside its question.
        assert!(matches!(
            draft_of(
                "send_gmail_message",
                &json!({ "message": "Allow?", "arguments": { "to": "sam@example.com" } })
            ),
            Some(Draft::Mail(_))
        ));
    }

    #[test]
    fn times_read_as_written() {
        let e = |start: &str, end: &str, zone: &str| EventDraft {
            create: true,
            title: String::new(),
            start: start.into(),
            end: end.into(),
            zone: zone.into(),
            attendees: vec![],
            location: String::new(),
            description: String::new(),
            meet: false,
            recurrence: vec![],
            event: None,
            changes: vec![],
        };
        assert_eq!(
            event_when(&e("2026-11-16", "2026-11-17", "")),
            "Mon 16 Nov 2026 \u{2013} Tue 17 Nov 2026 (all day, to the end before)"
        );
        assert_eq!(
            event_when(&e("2026-11-16T09:00:00Z", "", "")),
            "From Mon 16 Nov 2026, 09:00 (UTC)"
        );
        assert_eq!(event_when(&e("tomorrow", "", "")), "tomorrow");
    }

    #[test]
    fn an_edit_changes_only_what_was_edited() {
        let input = json!({ "to": "a@x", "cc": "b@x", "subject": "S", "body": "B", "body_format": "plain" });
        let Some(Draft::Mail(m)) = draft_of("send_gmail_message", &input) else {
            panic!()
        };
        let same = MailEdit::of(&m);
        assert_eq!(edited_input(&input, &m, &same), None);
        let edit = MailEdit {
            cc: String::new(),
            body: "New".into(),
            ..same
        };
        assert_eq!(
            edited_input(&input, &m, &edit),
            Some(json!({ "to": "a@x", "subject": "S", "body": "New", "body_format": "plain" }))
        );
    }
}
