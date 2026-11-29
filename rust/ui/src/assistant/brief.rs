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
    raw.and_then(|r| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(r).ok())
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
/// taken out, then a policy that lets nothing load from elsewhere, and links in a new tab. The React page parses the
/// page with the browser's DOMParser; this takes the elements out by their tags (the frame runs no scripts either way).
pub fn brief_doc(html: &str) -> String {
    let drop = regex::Regex::new(
        r"(?is)<(script|noscript|iframe|frame|frameset|object|embed|portal|template)\b.*?</\s*(script|noscript|iframe|frame|frameset|object|embed|portal|template)\s*>|<(script|noscript|meta\s+http-equiv|base|iframe|frame|frameset|object|embed|portal|link|template)\b[^>]*>",
    )
    .expect("a valid pattern");
    let on = regex::Regex::new(r#"(?i)\s(on[a-z]+|formaction)\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)"#)
        .expect("a valid pattern");
    let cleaned = drop.replace_all(html, "");
    let cleaned = on.replace_all(&cleaned, "");
    let csp = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'";
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><base target=\"_blank\">{cleaned}"
    )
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
        let before = self.rated.clone();
        let rating = if before.get(&key).map(String::as_str) == Some(pressed) {
            "clear"
        } else {
            pressed
        };
        if rating == "clear" {
            self.rated.remove(&key);
        } else {
            self.rated.insert(key, rating.to_owned());
        }
        self.save_rated();
        let payload = json!({
            "profile_id": self.profile_id,
            "rating": rating,
            "kind": item.kind,
            "topic": item.topic,
            "text": item.title,
        });
        let host = self.host.clone();
        mutate(
            &self.client,
            &host,
            "assistant.briefFeedback",
            payload,
            cx,
            move |v, r, _| match r {
                Ok(_) => v.err = None,
                Err(why) => {
                    v.err = why.map(|w| format!("That rating wasn't saved: {w}"));
                    v.rated = before;
                    v.save_rated();
                }
            },
        );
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
                    )),
            );
        }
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
                    .map(|e| div().text_px(12.).text_color(tw::red_400()).child(e)),
            )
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
                        .child(
                            div()
                                .text_px(11.5)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(format!("{} · {}", kind_label(it.kind), it.topic))),
                        ),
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
                        .tooltip(huntaway_widgets::tooltip::text(tip))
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
                        )),
                );
            }
            list = list.child(row);
        }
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
                .child(e)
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
                    .child(
                        huntaway_a11y::text("The brief is a page of its own: open the board in a browser to read it."),
                    )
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
}
