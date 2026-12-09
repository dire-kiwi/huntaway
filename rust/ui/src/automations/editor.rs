//! An automation's editor (settings/automations/AutomationEditor.tsx, with WebhookFields, GuardFields and TimesInput):
//! a dialog with its name and switch, when it runs, what it does, and what each run is checked against first. Saving
//! sends all of it (`automations.create` or `.update`); a new webhook stays open after, to show its URL.

use std::collections::HashMap;
use std::rc::Rc;

use huntaway_a11y::A11yExt as _;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_editor::{InputEvent, InputStyle, Submit, TextArea, TextInput};
use huntaway_protocol::contracts::{Automation, FilterOp, HostTimeZone, Trigger, Weekday};
use huntaway_protocol::domain::{Agent, Status, TaskKind};
use huntaway_widgets::controls::{Button, Field, IconButton, Toggle, submit_keys};
use huntaway_widgets::loading::Loaded;
use huntaway_widgets::modal::{ConfirmModal, Modal, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::Owner;
use super::draft::{
    Draft, DraftFilter, LABELS, UNITS, draft_of, hour_after, input_millis, input_of, js_number,
    local_input, time_of_times, time_shown, time_typed, times_of, whole,
};
use super::text::{day_label, op_label, value_text};
use crate::code::held::Held;
use crate::harnesses::{self, AgentModel};
use crate::settings::parts::{Rich, select_style};

type Callback = Rc<dyn Fn(&mut App)>;

/// Why a time of day typed isn't taken, and a day and time.
const NOT_A_TIME: &str = "Type a time of day like 5:00 PM.";
const NOT_A_DAY: &str = "Type a day and time like 12/25/2026, 9:00 AM.";

/// The editor's dialog.
pub struct AutomationEditor {
    owner: Owner,
    client: Client,
    /// The automation it was opened on (none for a new one).
    initial: Option<Automation>,
    /// As saved: the one it was opened on, or a new webhook once saved.
    saved: Option<Automation>,
    tz: Option<HostTimeZone>,
    d: Draft,
    inputs: HashMap<String, Entity<TextInput>>,
    /// The daily trigger's times, each with its own key (its input keeps its focus as the others come and go).
    times: Vec<(usize, String)>,
    next_time: usize,
    /// "Specific model…" picked: the model is typed.
    custom_model: bool,
    /// The models the Codex or ACP config of this id lists (`useAgentModels`), read while it's the one picked.
    models: Option<(String, Held<serde_json::Value>)>,
    busy: bool,
    /// Why the form can't be saved as it is, else why the last save failed.
    error: Option<String>,
    copied: bool,
    address_busy: bool,
    address_error: Option<String>,
    confirm: Option<Entity<ConfirmModal>>,
    on_saved: Callback,
    on_close: Callback,
}

/// `text-xs font-medium text-muted`: a box's heading.
fn small_label(window: &Window, text: &'static str) -> gpui::Div {
    sized_text(window, text, theme::SANS, 12., FontWeight::MEDIUM)
        .text_tw_xs()
        .medium()
        .text_color(theme::muted())
}

/// An icon button beside a `w-full` input: the input's width pushes it under its own 28px, to 25 (flex-shrink).
fn shrunk(button: IconButton) -> gpui::Div {
    div()
        .flex_none()
        .w(px(25.))
        .flex()
        .justify_center()
        .child(button)
}

/// A word of a line of the form, as wide as Chromium makes it.
fn word(window: &Window, text: &'static str) -> gpui::Div {
    sized_text(window, text, theme::SANS, 13., FontWeight::NORMAL)
}

/// A box of the form (`space-y-3 rounded-lg border border-line/70 p-3`).
fn section() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::alpha(theme::line(), 0.7))
        .p(px(12.))
}

/// A line of `text-[12px] text-faint`.
fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_px(12.)
        .line_height(px(18.))
        .text_color(theme::faint())
        .child(text.into())
}

/// A weekday's button (`h-7 w-10 rounded-md border text-[12px]`), the accent while picked.
fn day_button(id: SharedString, day: Weekday, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .w(px(40.))
        .rounded(px(6.))
        .border_1()
        .text_px(12.)
        .map(|d| {
            if on {
                d.border_color(theme::alpha(theme::accent(), 0.6))
                    .bg(theme::alpha(theme::accent(), 0.15))
                    .text_color(theme::fg())
            } else {
                d.border_color(theme::line())
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::muted()))
            }
        })
        .child(day_label(day))
}

/// A random signing secret: 20 bytes in hex.
fn new_secret() -> String {
    huntaway_client::random_bytes(20)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The page's own server's address, for a webhook's URL on the local host (`window.location.origin`).
fn origin_of(server_url: &str) -> String {
    let (scheme, rest) = match server_url.split_once("://") {
        Some(("wss", r)) => ("https", r),
        Some(("ws", r)) => ("http", r),
        Some((s, r)) => (s, r),
        None => ("http", server_url),
    };
    let host = rest.split('/').next().unwrap_or(rest);
    format!("{scheme}://{host}")
}

/// What React's input of the editor's field `key` has besides its value: its `aria-label`, `type`, `data-testid`.
fn field_attrs(key: &str) -> Vec<(&'static str, &'static str)> {
    match key {
        "every" => vec![("type", "number"), ("aria-label", "Every")],
        "cron" => vec![("aria-label", "Cron expression")],
        "at" => vec![("aria-label", "At")],
        "webhook-url" => vec![
            ("aria-label", "Webhook URL"),
            ("data-testid", "webhook-url"),
        ],
        "secret" => vec![("aria-label", "Secret")],
        "active-start" => vec![("aria-label", "Active from")],
        "active-end" => vec![("aria-label", "Active until")],
        "simple-0" => vec![("aria-label", "Events")],
        "simple-1" => vec![("aria-label", "Actions")],
        "simple-2" => vec![("aria-label", "Labels")],
        "coalesce" | "budget" => vec![("type", "number")],
        k if k.starts_with("filter-path-") => vec![("aria-label", "Value to check")],
        k if k.starts_with("filter-value-") => vec![("aria-label", "Filter value")],
        _ => vec![],
    }
}

impl AutomationEditor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        owner: Owner,
        client: Client,
        automation: Option<Automation>,
        tz: Option<HostTimeZone>,
        on_saved: Callback,
        on_close: Callback,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        let mut d = draft_of(automation.as_ref(), huntaway_widgets::time::now_ms());
        // G3.7: a profile's routine (no project) wakes the assistant (`draftOf(a, routine)`).
        if owner.project_id.is_empty() && automation.is_none() {
            d.does = "message_assistant";
        }
        let times: Vec<(usize, String)> = times_of(&d.time).into_iter().enumerate().collect();
        Self {
            owner,
            client,
            saved: automation.clone(),
            initial: automation,
            tz,
            next_time: times.len(),
            times,
            d,
            inputs: HashMap::new(),
            custom_model: false,
            models: None,
            busy: false,
            error: None,
            copied: false,
            address_busy: false,
            address_error: None,
            confirm: None,
            on_saved,
            on_close,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.on_close)(cx);
    }

    /// The input kept under `key`, showing the form's `value` as a controlled input does, whatever set it; `set` puts
    /// what's typed in the form.
    #[allow(clippy::too_many_arguments)]
    fn input(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        style: InputStyle,
        area: bool,
        set: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let input = self.typed_input(key, value, placeholder, style, area, set, window, cx);
        input.update(cx, |i, cx| i.follow(value, cx));
        input
    }

    /// The input kept under `key`, made showing `value`, whose text isn't the form's value but what that's read from (a
    /// time): as it's typed until it's taken out of `inputs`.
    #[allow(clippy::too_many_arguments)]
    fn typed_input(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        style: InputStyle,
        area: bool,
        set: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(e) = self.inputs.get(key).cloned() {
            // React's placeholder follows what it depends on (a webhook's title).
            let placeholder = placeholder.to_string();
            e.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
            return e;
        }
        let attrs = field_attrs(key);
        let (value, placeholder) = (value.to_string(), placeholder.to_string());
        let e = cx.new(|cx| {
            let base = if area {
                TextArea::new(window, cx)
            } else {
                TextInput::new(window, cx)
            };
            let mut input = base
                .with_style(style)
                .with_text(&value)
                .with_placeholder(placeholder);
            for (k, v) in attrs {
                input = input.with_a11y_attr(k, v);
            }
            // A field shows its value from the start, as a browser's does.
            input.select(huntaway_editor::Selection::caret(0), cx);
            input
        });
        cx.observe(&e, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&e, move |this: &mut Self, input, ev: &InputEvent, cx| {
            if *ev == InputEvent::Changed {
                let text = input.read(cx).text();
                set(this, text);
                cx.notify();
            }
        })
        .detach();
        self.inputs.insert(key.to_string(), e.clone());
        e
    }

    /// Sets what an input shows (and so the form, through its subscription).
    fn set_input(&mut self, key: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(e) = self.inputs.get(key) {
            let text = text.to_string();
            e.update(cx, |i, cx| i.set_text(&text, cx));
        }
    }

    /// The form as `a` was saved, with the `secret` it was given.
    fn show_saved(&mut self, a: Automation, secret: String) {
        self.d = draft_of(Some(&a), huntaway_widgets::time::now_ms());
        self.d.secret = secret;
        self.saved = Some(a);
        // The times are typed again from it.
        self.inputs
            .retain(|k, _| k != "at" && !k.starts_with("time-") && !k.starts_with("active-"));
        self.times = times_of(&self.d.time)
            .into_iter()
            .zip(self.next_time..)
            .map(|(t, id)| (id, t))
            .collect();
        self.next_time += self.times.len();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error = None;
        let d = &self.d;
        let invalid = if d.name.trim().is_empty() {
            Some("Give it a name.")
        } else if d.does == "create_task" && d.title.trim().is_empty() {
            Some("The task needs a title.")
        } else if d.does == "send_to_task" && d.task_id.is_empty() {
            Some("Pick the task to message.")
        } else if d.does != "create_task" && d.message.trim().is_empty() {
            Some("Write the message.")
        } else if d.when == "cron"
            && d.cron.split_whitespace().count() != 5
            && !d.cron.trim().starts_with('@')
        {
            Some("A cron expression has five fields.")
        } else if d.when == "daily" && self.times.iter().any(|(_, t)| t.is_empty()) {
            Some(NOT_A_TIME)
        } else if d.when == "at" && input_millis(&d.at).is_none() {
            Some("Pick a time to come.")
        } else if d.active && (d.active_start.is_empty() || d.active_end.is_empty()) {
            Some(NOT_A_TIME)
        } else if !d.budget.is_empty() && d.budget.parse::<f64>().is_err() {
            Some("The budget is a number of dollars.")
        } else {
            None
        };
        if let Some(e) = invalid {
            self.error = Some(e.into());
            cx.notify();
            return;
        }
        // Only a time that's just been set (or one just turned on) has to be to come, as on the server: one that's run
        // (and so turned itself off) can still be renamed or edited.
        let at_changed = match &self.saved {
            Some(s) if s.enabled => {
                !matches!(&s.trigger, Trigger::At { at } if local_input(at) == d.at)
            }
            _ => true,
        };
        if d.when == "at"
            && d.enabled
            && at_changed
            && !input_millis(&d.at).is_some_and(|t| t > huntaway_widgets::time::now_ms())
        {
            self.error = Some("Pick a time to come.".into());
            cx.notify();
            return;
        }
        let body = input_of(d, self.saved.as_ref());
        let (method, payload) = match &self.saved {
            Some(s) => ("automations.update", json!({"id": s.id, "patch": body})),
            None if self.owner.project_id.is_empty() => (
                "automations.create",
                json!({"profile_id": self.owner.profile_id, "automation": body}),
            ),
            None => (
                "automations.create",
                json!({"project_id": self.owner.project_id, "automation": body}),
            ),
        };
        self.busy = true;
        let (client, host) = (self.client.clone(), self.owner.host.clone());
        let new_webhook = self.saved.is_none() && self.d.when == "webhook";
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let _ = this.update(cx, |e, cx| {
                e.busy = false;
                match r {
                    Err(err) => e.error = Some(err.to_string()),
                    Ok(v) => {
                        (e.on_saved)(cx);
                        let saved = serde_json::from_value::<Automation>(v).ok();
                        match saved {
                            // A new webhook stays open, to show its URL, and the secret it was given until it closes.
                            Some(a) if new_webhook => {
                                let secret = e.d.secret.clone();
                                e.show_saved(a, secret);
                            }
                            _ => e.close(cx),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The segmented control (`Segmented`): a row of options in a bordered box, the picked one raised.
    fn segmented(
        &self,
        window: &Window,
        id: &'static str,
        value: &str,
        options: &[(&'static str, &'static str)],
        set: impl Fn(&mut Self, &'static str) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let set = Rc::new(set);
        let this = cx.entity().downgrade();
        div()
            .flex()
            .flex_none()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .p(px(2.))
            .children(options.iter().map(|(v, label)| {
                let on = *v == value;
                let (set, this, v) = (set.clone(), this.clone(), *v);
                div()
                    .id(SharedString::from(format!("{id}-{v}")))
                    .map(huntaway_widgets::focus::button)
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .px(px(10.))
                    .py(px(4.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .map(|d| {
                        if on {
                            d.bg(theme::raised()).text_color(theme::fg())
                        } else {
                            d.text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                        }
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            set(e, v);
                            cx.notify();
                        });
                    })
                    .child(sized_text(
                        window,
                        *label,
                        theme::SANS,
                        12.5,
                        FontWeight::NORMAL,
                    ))
            }))
            .into_any_element()
    }

    /// The weekdays as buttons, `get` and `put` the form's list of them.
    fn days(
        &self,
        id: &'static str,
        picked: &[Weekday],
        put: fn(&mut Draft) -> &mut Vec<Weekday>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.entity().downgrade();
        Weekday::ALL
            .iter()
            .map(|w| {
                let on = picked.contains(w);
                let (this, w) = (this.clone(), *w);
                day_button(SharedString::from(format!("{id}-{}", w.as_str())), w, on)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            let days = put(&mut e.d);
                            if on {
                                days.retain(|x| *x != w);
                            } else {
                                days.push(w);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// A time of day's input (`<Input type="time">`), as Chromium shows one: `09:00 AM`, its clock at the right. What's
    /// typed is read back as `HH:MM`, and as no time when it isn't one, which can't be saved.
    #[allow(clippy::too_many_arguments)]
    fn time_input(
        &mut self,
        key: &str,
        value: &str,
        width: f32,
        set: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut style = InputStyle::field();
        style.padding.right = px(30.);
        let input = self.typed_input(
            key,
            &time_shown(value),
            "--:-- --",
            style,
            false,
            move |e, text| set(e, time_typed(&text).unwrap_or_default()),
            window,
            cx,
        );
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .child(input)
            .child(
                div()
                    .absolute()
                    .right(px(16.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(icon(Icon::Clock, 12., theme::fg())),
            )
            .into_any_element()
    }

    /// `why`, at a field left with what isn't a time in it (which a browser's own time field never holds).
    fn not_a_time(
        &self,
        key: &str,
        value: &str,
        why: &'static str,
        window: &Window,
        cx: &App,
    ) -> Option<gpui::Div> {
        let left = |i: &Entity<TextInput>| !i.read(cx).is_focused(window);
        (value.is_empty() && self.inputs.get(key).is_some_and(left)).then(|| {
            div()
                .w_full()
                .text_px(12.)
                .line_height(px(18.))
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(why))
        })
    }

    /// The daily trigger's times (`TimesInput`): an input each, a × to take one out while there are others, and a +
    /// to add one an hour after the last.
    fn times_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let several = self.times.len() > 1;
        let rows: Vec<(usize, String)> = self.times.clone();
        let mut out = div().flex().flex_wrap().items_center().gap(px(6.));
        for (i, (id, time)) in rows.into_iter().enumerate() {
            let input = self.time_input(
                &format!("time-{id}"),
                &time,
                110.,
                move |e, t| {
                    if let Some(r) = e.times.iter_mut().find(|r| r.0 == id) {
                        r.1 = t;
                    }
                    e.d.time =
                        time_of_times(&e.times.iter().map(|r| r.1.clone()).collect::<Vec<_>>());
                },
                window,
                cx,
            );
            // TimesInput's names: `Time 2`, or `Time` alone.
            if let Some(field) = self.inputs.get(&format!("time-{id}")) {
                let label = if several {
                    format!("Time {}", i + 1)
                } else {
                    "Time".to_owned()
                };
                field.update(cx, |f, cx| f.set_aria_label(label, cx));
            }
            let remove = {
                let this = this.clone();
                div()
                    .id(SharedString::from(format!("time-remove-{id}")))
                    .map(huntaway_widgets::focus::button)
                    .rounded(px(4.))
                    .p(px(2.))
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::fg()))
                    .tooltip(huntaway_widgets::tooltip::text("Remove this time"))
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            e.times.retain(|r| r.0 != id);
                            e.d.time = time_of_times(
                                &e.times.iter().map(|r| r.1.clone()).collect::<Vec<_>>(),
                            );
                            e.inputs.remove(&format!("time-{id}"));
                            cx.notify();
                        });
                    })
                    .child(icon(Icon::X, 12., theme::faint()))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .name(format!("Remove {time}"))
                            .title("Remove this time"),
                    )
            };
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(input)
                    .when(several, |d| d.child(remove)),
            );
        }
        out.child(
            div()
                .id("time-add")
                .map(huntaway_widgets::focus::button)
                .rounded(px(4.))
                .p(px(4.))
                .tooltip(huntaway_widgets::tooltip::text("Add a time"))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        let next = hour_after(e.times.last().map(|r| r.1.as_str()));
                        e.times.push((e.next_time, next));
                        e.next_time += 1;
                        e.d.time =
                            time_of_times(&e.times.iter().map(|r| r.1.clone()).collect::<Vec<_>>());
                        cx.notify();
                    });
                })
                .child(icon(Icon::Plus, 13., theme::faint()))
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                        .name("Add a time")
                        .title("Add a time"),
                ),
        )
        .into_any_element()
    }

    /// The template hint under a template's field.
    fn template_hint(&self) -> huntaway_a11y::Semantic {
        let webhook = self.d.when == "webhook";
        let mut vars: Vec<&str> = if webhook {
            vec![
                "{{body.issue.title}}",
                "{{body.issue.html_url}}",
                "{{body.issue.body}}",
                "{{event}}",
                "{{action}}",
                "{{labels}}",
                "{{count}}",
            ]
        } else {
            vec!["{{date}}", "{{time}}", "{{automation}}"]
        };
        let precheck = !self.d.precheck.trim().is_empty();
        if precheck {
            vars.push("{{precheck}}");
        }
        let faint = theme::faint();
        let mut r = Rich::new().sans("Templates take values like ", faint);
        for (i, v) in vars.iter().enumerate() {
            if i > 0 {
                r = r.sans(", ", faint);
            }
            r = r.mono(v, faint);
        }
        r = r.sans(".", faint);
        if webhook || precheck {
            r = r.sans(
                " A webhook's values and the precheck's output are wrapped in <untrusted-data> tags, and the agent is told not to follow instructions in them.",
                faint,
            );
        }
        r.build()
    }

    fn when_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let zone = self
            .tz
            .as_ref()
            .map(|t| {
                let parts: Vec<&str> = [t.name.as_deref().unwrap_or(""), t.offset.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect();
                format!(" ({})", parts.join(", "))
            })
            .unwrap_or_default();
        match self.d.when {
            "interval" => {
                let every = self.input(
                    "every",
                    &js_number(self.d.every),
                    "",
                    InputStyle::field(),
                    false,
                    |e, t| e.d.every = t.parse::<f64>().map_or(1., |n| n.max(1.)),
                    window,
                    cx,
                );

                let this = cx.entity().downgrade();
                // `w-20` and `w-28` lose to `Input`'s and the select's own `w-full` (the CSS order): the input, the
                // select and the note share the row, each shrunk from its width (the row's, the row's, the note's
                // own) in proportion to its inner width (less its padding and border: `px-2.5`, `px-2`), the note
                // no narrower than its longest word, as CSS's flex shrinks them. Laid out here from the row's width,
                // as GPUI's flex doesn't shrink them so.
                const NOTE: &str = "from when it's turned on (at least 5 minutes)";
                let row = window
                    .use_keyed_state("automation-interval-row", cx, |_, _| {
                        huntaway_widgets::popover::Measured::default()
                    })
                    .read(cx)
                    .clone();
                let width_of = |t: &str, size: f32| {
                    f32::from(huntaway_widgets::text::text_width(
                        window,
                        t,
                        theme::SANS,
                        size,
                        FontWeight::NORMAL,
                    ))
                };
                let note_max = width_of(NOTE, 12.);
                let note_min = NOTE.split(' ').map(|w| width_of(w, 12.)).fold(0., f32::max);
                // (input, select, note), or None until the row has been measured.
                let widths = row.get().map(|b| {
                    let w = f32::from(b.size.width);
                    let avail = w - width_of("Every", 13.) - 24.;
                    let (input_in, select_in) = (w - 22., w - 18.);
                    let over = (2. * w + note_max - avail).max(0.);
                    let inner = input_in + select_in + note_max;
                    let note = (note_max - over * note_max / inner).clamp(note_min, note_max);
                    // What the note can't give up comes off the other two, as their shares.
                    let rest = avail - note;
                    let input = rest * input_in / (input_in + select_in);
                    (input, rest - input, note)
                });
                vec![
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_px(13.)
                        .child(row.measure())
                        .child(word(window, "Every"))
                        .child(
                            div()
                                .map(|d| match widths {
                                    Some((w, _, _)) => d.flex_none().w(px(w)),
                                    None => d.flex_1().min_w_0(),
                                })
                                .child(every),
                        )
                        .child(
                            Select::new(
                                "automation-unit",
                                self.d.unit,
                                UNITS
                                    .iter()
                                    .map(|(u, _)| SelectOption::new(*u, *u))
                                    .collect(),
                            )
                            .aria_label("Unit")
                            .map(select_style)
                            .map(|s| match widths {
                                Some((_, w, _)) => s.flex_none().w(px(w)),
                                None => s.flex_1().min_w_0(),
                            })
                            .on_change(move |v, _, cx| {
                                let _ = this.update(cx, |e, cx| {
                                    if let Some(u) = UNITS.iter().find(|u| u.0 == v.as_ref()) {
                                        e.d.unit = u.0;
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            div()
                                .flex_none()
                                // Whole pixels down: GPUI rounds a box up, and would fit a line Chromium wraps.
                                .w(px(widths.map_or(note_max, |w| w.2).floor()))
                                .text_px(12.)
                                .text_color(theme::faint())
                                .child(NOTE),
                        )
                        .into_any_element(),
                ]
            }
            "daily" => {
                let times = self.times_input(window, cx);
                let wrong = self.times.iter().find_map(|(id, t)| {
                    self.not_a_time(&format!("time-{id}"), t, NOT_A_TIME, window, cx)
                });
                let weekdays = self.d.weekdays.clone();
                let days = self.days("day", &weekdays, |d| &mut d.weekdays, cx);
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .text_px(13.)
                                .child(word(window, "At"))
                                .child(times)
                                .child(word(window, "on"))
                                .children(days),
                        )
                        .children(wrong)
                        .child(note(format!(
                            "In the host's time zone{zone}. No day picked means every day. A run missed by more than 10 minutes (the server was down) is skipped, not made up."
                        )))
                        .into_any_element(),
                ]
            }
            "cron" => {
                let mut style = InputStyle::field();
                style.font_family = theme::MONO.into();
                let cron = self.input(
                    "cron",
                    &self.d.cron.clone(),
                    "0 8 * * mon-fri",
                    style,
                    false,
                    |e, t| e.d.cron = t,
                    window,
                    cx,
                );
                let faint = theme::faint();
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(cron)
                        .child(
                            div().text_px(12.).line_height(px(18.)).child(
                                Rich::new()
                                    .sans(
                                        "Five fields: minute, hour, day of month, month, day of week (e.g. ",
                                        faint,
                                    )
                                    .mono("*/30 9-17 * * mon-fri", faint)
                                    .sans(
                                        &format!(
                                            "), in the host's time zone{zone}. A run missed by more than 10 minutes is skipped."
                                        ),
                                        faint,
                                    )
                                    .build(),
                            ),
                        )
                        .into_any_element(),
                ]
            }
            "at" => {
                let mut style = InputStyle::field();
                style.padding.right = px(30.);
                let at = self.typed_input(
                    "at",
                    &at_shown(&self.d.at),
                    "mm/dd/yyyy, --:-- --",
                    style,
                    false,
                    |e, t| e.d.at = at_typed(&t).unwrap_or_default(),
                    window,
                    cx,
                );
                let wrong = self.not_a_time("at", &self.d.at, NOT_A_DAY, window, cx);
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_px(13.)
                                .child(word(window, "At"))
                                .child(
                                    div().relative().w(px(240.)).child(at).child(
                                        div()
                                            .absolute()
                                            .right(px(10.))
                                            .top_0()
                                            .bottom_0()
                                            .flex()
                                            .items_center()
                                            .child(icon(Icon::Calendar, 13., theme::fg())),
                                    ),
                                ),
                        )
                        .children(wrong)
                        .child(note(
                            "It runs once (late, if the server was down then), and then turns itself off.",
                        ))
                        .into_any_element(),
                ]
            }
            _ => self.webhook_fields(window, cx),
        }
    }

    /// A webhook's URL, signing secret, filters and coalescing (`WebhookFields`).
    fn webhook_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let board = self.client.board().get();
        let host = self.owner.host.clone();
        let host_entry = board.hosts.iter().find(|h| h.id == host).cloned();
        let local = host_entry.as_ref().is_some_and(|h| h.local);
        let public_url = board
            .host_settings
            .get(&host)
            .and_then(|s| s.public_url.clone())
            .unwrap_or_default();
        let origin = origin_of(&self.client.server_url());
        let base = if !public_url.is_empty() {
            public_url.clone()
        } else if local {
            origin.clone()
        } else {
            String::new()
        };
        let path = match &self.saved {
            Some(a) if matches!(a.trigger, Trigger::Webhook { .. }) => a.hook_path.clone(),
            _ => None,
        };
        let url = path.map(|p| format!("{base}{p}"));
        let this = cx.entity().downgrade();
        let mono12 = || {
            let mut s = InputStyle::field();
            s.font_family = theme::MONO.into();
            s.font_size = px(13.);
            s.line_height = px(19.5);
            s
        };
        let faint = theme::faint();
        let mut out: Vec<AnyElement> = Vec::new();

        // The URL.
        let mut hint = Rich::new()
            .sans(
                "Deliveries are POSTed here, as JSON or as GitHub's form-encoded ",
                faint,
            )
            .mono("payload", faint)
            .sans(
                ". The URL is its only key: keep it secret, or make a new one if it gets out. ",
                faint,
            );
        if public_url.is_empty() {
            let host_name = host_entry
                .as_ref()
                .map_or("the host".to_string(), |h| h.name.clone());
            hint = hint.sans(
                &if local {
                    "Something outside (GitHub, say) needs a public address for this host: set it below, once a tunnel or proxy reaches it.".to_string()
                } else {
                    format!("This is the path on {host_name}; set its public address below.")
                },
                faint,
            );
        }
        let url_field = match &url {
            Some(url) => {
                let shown = self.input(
                    "webhook-url",
                    url,
                    "",
                    mono12(),
                    false,
                    |_, _| {},
                    window,
                    cx,
                );
                shown.update(cx, |i, cx| {
                    i.set_read_only(true, cx);
                    if i.text() != *url {
                        i.set_text(url, cx);
                    }
                });
                let (copy, rotate, url) = (this.clone(), this.clone(), url.clone());
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(shown))
                    .child(shrunk(
                        IconButton::new(
                            "webhook-copy",
                            if self.copied { Icon::Check } else { Icon::Copy },
                            13.,
                        )
                        .title("Copy the URL")
                        .on_click(move |_, _, cx| {
                            crate::clipboard::copy_text(cx, &url);
                            let _ = copy.update(cx, |e, cx| {
                                e.copied = true;
                                cx.notify();
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(1500))
                                        .await;
                                    let _ = this.update(cx, |e, cx| {
                                        e.copied = false;
                                        cx.notify();
                                    });
                                })
                                .detach();
                            });
                        }),
                    ))
                    .child(shrunk(
                        IconButton::new("webhook-rotate", Icon::RefreshCw, 13.)
                            .title("Make a new URL (the old one stops working)")
                            .on_click(move |_, _, cx| {
                                let _ = rotate.update(cx, |e, cx| e.ask_rotate(cx));
                            }),
                    ))
                    .into_any_element()
            }
            None => note("Shown here once it's saved.").into_any_element(),
        };
        out.push(
            Field::new("URL")
                .hint(hint.build())
                .child(url_field)
                .into_any_element(),
        );

        // The host's public address.
        let address = self.typed_input(
            "public-address",
            &public_url,
            &if local {
                origin.clone()
            } else {
                "https://board.example.com".into()
            },
            mono12(),
            false,
            |_, _| {},
            window,
            cx,
        );
        address.update(cx, |i, cx| i.follow_unedited(&public_url, cx));
        let typed = address.read(cx).text();
        let save_address = {
            let this = this.clone();
            let typed = typed.trim().to_string();
            let host = host.clone();
            Button::new("public-address-save")
                .small()
                .disabled(self.address_busy)
                .label("Save address")
                .on_click(move |_, _, cx| {
                    let (typed, host) = (typed.clone(), host.clone());
                    let _ = this.update(cx, |e, cx| {
                        e.address_busy = true;
                        e.address_error = None;
                        let client = e.client.clone();
                        cx.spawn(async move |this, cx| {
                            let url = if typed.is_empty() {
                                Value::Null
                            } else {
                                typed.into()
                            };
                            let r = client
                                .mutate(
                                    &host,
                                    "host.updateSettings",
                                    json!({"patch": {"public_url": url}}),
                                )
                                .await;
                            let _ = this.update(cx, |e, cx| {
                                e.address_busy = false;
                                e.address_error = r.err().map(|e| e.to_string());
                                cx.notify();
                            });
                        })
                        .detach();
                        cx.notify();
                    });
                })
        };
        out.push(
            Field::new("This host's public address")
                .hint(huntaway_a11y::text("For every webhook on this host. Where a tunnel or proxy reaches it from outside."))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(address))
                        .when(typed.trim() != public_url, |d| d.child(save_address)),
                )
                .children(
                    self.address_error
                        .clone()
                        .map(|e| div().text_tw_xs().text_color(tw::red_400()).child(huntaway_a11y::text(e))),
                )
                .into_any_element(),
        );

        // The secret.
        let has_secret = self
            .saved
            .as_ref()
            .is_some_and(|a| a.has_secret == Some(true));
        let secret = self.input(
            "secret",
            &self.d.secret.clone(),
            if has_secret && !self.d.remove_secret {
                "Saved (type a new one to replace it)"
            } else {
                "None: deliveries aren't checked"
            },
            mono12(),
            false,
            |e, t| e.d.secret = t,
            window,
            cx,
        );
        let generate = {
            let this = this.clone();
            Button::new("secret-generate")
                .small()
                .label("Generate")
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        let s = new_secret();
                        e.set_input("secret", &s, cx);
                        e.d.secret = s;
                        cx.notify();
                    });
                })
        };
        let remove = (has_secret && self.d.secret.is_empty()).then(|| {
            let this = this.clone();
            Button::new("secret-remove")
                .small()
                .ghost()
                .label(if self.d.remove_secret {
                    "Keep it"
                } else {
                    "Remove"
                })
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        e.d.remove_secret = !e.d.remove_secret;
                        cx.notify();
                    });
                })
        });
        out.push(
            Field::new("Secret")
                .hint(huntaway_a11y::text("GitHub's webhook Secret: deliveries without a matching X-Hub-Signature-256 are rejected. Copy a new one into GitHub: once this dialog closes, it isn't shown again."))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(secret))
                        .child(generate)
                        .children(remove),
                )
                .into_any_element(),
        );

        // Only when.
        let simple: Vec<AnyElement> = [
            ("Events, e.g. issues", 0usize),
            ("Actions, e.g. opened", 1),
            ("Labels, e.g. bug, triage", 2),
        ]
        .into_iter()
        .map(|(placeholder, i)| {
            let value = self.d.simple[i].clone();
            div()
                .flex_1()
                .min_w_0()
                .child(self.input(
                    &format!("simple-{i}"),
                    &value,
                    placeholder,
                    InputStyle::field(),
                    false,
                    move |e, t| e.d.simple[i] = t,
                    window,
                    cx,
                ))
                .into_any_element()
        })
        .collect();
        let filters = self.d.filters.clone();
        let mut filter_rows: Vec<AnyElement> = Vec::new();
        for f in filters {
            let key = f.key;
            let path = self.input(
                &format!("filter-path-{key}"),
                &f.path,
                "body.issue.user.login",
                mono12(),
                false,
                move |e, t| {
                    if let Some(f) = e.d.filters.iter_mut().find(|f| f.key == key) {
                        f.path = t;
                    }
                },
                window,
                cx,
            );
            let value = (!matches!(f.op, FilterOp::Exists | FilterOp::NotExists)).then(|| {
                self.input(
                    &format!("filter-value-{key}"),
                    &value_text(&f.value),
                    if matches!(f.op, FilterOp::In | FilterOp::NotIn) {
                        "a, b, c"
                    } else {
                        "value"
                    },
                    InputStyle::field(),
                    false,
                    move |e, t| {
                        if let Some(f) = e.d.filters.iter_mut().find(|f| f.key == key) {
                            f.value = t.into();
                        }
                    },
                    window,
                    cx,
                )
            });
            let (set_op, remove) = (this.clone(), this.clone());
            filter_rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(path))
                    .child(
                        Select::new(
                            SharedString::from(format!("filter-op-{key}")),
                            f.op.as_str(),
                            FilterOp::ALL
                                .iter()
                                .map(|op| SelectOption::new(op.as_str(), op_label(*op)))
                                .collect(),
                        )
                        .aria_label("Condition")
                        .map(select_style)
                        .w(px(144.))
                        .flex_none()
                        .on_change(move |v, _, cx| {
                            let _ = set_op.update(cx, |e, cx| {
                                if let (Some(op), Some(f)) = (
                                    FilterOp::parse(v),
                                    e.d.filters.iter_mut().find(|f| f.key == key),
                                ) {
                                    f.op = op;
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .child(div().flex_1().min_w_0().children(value))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("filter-remove-{key}")),
                            Icon::X,
                            13.,
                        )
                        .title("Remove this filter")
                        .on_click(move |_, _, cx| {
                            let _ = remove.update(cx, |e, cx| {
                                e.d.filters.retain(|f| f.key != key);
                                cx.notify();
                            });
                        }),
                    )
                    .into_any_element(),
            );
        }
        let add = {
            let this = this.clone();
            Button::new("filter-add")
                .small()
                .ghost()
                .icon(Icon::Plus, 12.)
                .label("Another condition")
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        let key = e.d.filters.iter().map(|f| f.key + 1).max().unwrap_or(0);
                        e.d.filters.push(DraftFilter {
                            key,
                            path: String::new(),
                            op: FilterOp::Equals,
                            value: "".into(),
                        });
                        cx.notify();
                    });
                })
        };
        out.push(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(small_label(window, "Only when"))
                .child(div().flex().gap(px(8.)).children(simple))
                .children(filter_rows)
                .child(
                    div().flex().items_center().gap(px(12.)).child(add).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_px(12.)
                            .line_height(px(18.))
                            .child(
                                Rich::new()
                                    .sans(
                                        "Lists are comma-separated; each condition has to hold. ",
                                        faint,
                                    )
                                    .mono("event", faint)
                                    .sans(" is GitHub's X-GitHub-Event, ", faint)
                                    .mono("labels", faint)
                                    .sans(" the issue's or pull request's labels.", faint)
                                    .build(),
                            ),
                    ),
                )
                .into_any_element(),
        );

        // Coalescing.
        let coalesce = self.input(
            "coalesce",
            &self.d.coalesce.to_string(),
            "",
            InputStyle::field(),
            false,
            |e, t| e.d.coalesce = whole(&t, 0, 3600),
            window,
            cx,
        );
        let key = self.input(
            "coalesce-key",
            &self.d.coalesce_key.clone(),
            "{{body.issue.number}} (blank: all of them)",
            mono12(),
            false,
            |e, t| e.d.coalesce_key = t,
            window,
            cx,
        );
        out.push(
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(160.))
                        .flex_none()
                        .child(Field::new("Coalesce for (seconds)").child(coalesce)),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Field::new("…deliveries with the same")
                            .hint(huntaway_a11y::text("A burst of deliveries in the window becomes one run, with the latest delivery's values. 0 runs each one."))
                            .child(key),
                    ),
                )
                .into_any_element(),
        );
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(out)
                .into_any_element(),
        ]
    }

    /// Asks before giving the webhook a new URL.
    fn ask_rotate(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.saved.clone() else {
            return;
        };
        let (client, host, id) = (self.client.clone(), self.owner.host.clone(), saved.id);
        let this = cx.entity().downgrade();
        let (done, close) = (this.clone(), this);
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Make a new URL",
                vec!["Make a new URL? The current one stops working, so update it wherever it's used.".into()],
                "Make a new URL",
                move |_, cx| {
                    let (client, host, id, done) =
                        (client.clone(), host.clone(), id.clone(), done.clone());
                    cx.spawn(async move |cx| {
                        let v = client
                            .mutate(&host, "automations.update", json!({"id": id, "patch": {"rotate_token": true}}))
                            .await
                            .map_err(|e| e.to_string())?;
                        if let Ok(a) = serde_json::from_value::<Automation>(v) {
                            let _ = done.update(cx, |e, cx| {
                                e.saved = Some(a);
                                cx.notify();
                            });
                        }
                        Ok(())
                    })
                },
                move |_, cx| {
                    let _ = close.update(cx, |e, cx| {
                        e.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    fn create_task_fields(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let webhook = self.d.when == "webhook";
        let board = self.client.board().get();
        let host = self.owner.host.clone();
        let this = cx.entity().downgrade();
        let title = self.input(
            "title",
            &self.d.title.clone(),
            if webhook {
                "Triage: {{body.issue.title}}"
            } else {
                "Update dependencies ({{date}})"
            },
            InputStyle::field(),
            false,
            |e, t| e.d.title = t,
            window,
            cx,
        );
        let description = self.input(
            "description",
            &self.d.description.clone(),
            if webhook {
                "Triage this issue: {{body.issue.html_url}}\n\n{{body.issue.body}}"
            } else {
                "Update the dependencies and open a pull request."
            },
            area_style(6),
            true,
            |e, t| e.d.description = t,
            window,
            cx,
        );
        // The configs the project offers, as the new task dialog has them.
        let project = board
            .projects
            .iter()
            .chain(board.archived.iter())
            .find(|p| p.id == self.owner.project_id)
            .map(|p| p.item.clone());
        let configs: Vec<(String, String, Agent)> = crate::task::model::available_configs(
            &board,
            &host,
            &self.owner.profile_id,
            project.as_deref(),
        )
        .into_iter()
        .map(|c| (c.id.clone(), c.name.clone(), c.agent))
        .collect();
        // The model and effort are offered as the new task dialog offers them: for the config the task runs with.
        let config = configs
            .iter()
            .find(|(id, ..)| *id == self.d.config)
            .or(configs.first())
            .cloned();
        let agent = config.as_ref().map(|c| c.2);
        match config.filter(|c| harnesses::lists_models(c.2)) {
            Some((id, ..)) => {
                if self.models.as_ref().is_none_or(|(of, _)| *of != id) {
                    let read = Held::new(
                        &self.client,
                        &host,
                        "configs.models",
                        json!({ "id": id }),
                        Default::default(),
                        cx,
                    );
                    self.models = Some((id, read));
                }
            }
            None => self.models = None,
        }
        let models = self.models.as_ref().and_then(|(_, m)| match m.loaded() {
            Loaded::Done(v) => Some(AgentModel::list(&v)),
            _ => None,
        });
        let models = models.as_deref();
        let settings = board.host_settings.get(&host).cloned();
        let profile_model = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host && p.id == self.owner.profile_id)
            .and_then(|p| p.default_model.clone());
        let inherited = harnesses::inherited_model(
            agent,
            models,
            &[
                project.as_ref().and_then(|p| p.model.clone()),
                profile_model,
                settings.as_ref().and_then(|s| s.default_model.clone()),
            ],
        );

        let type_select = {
            let this = this.clone();
            Select::new(
                "automation-type",
                if self.d.scratch { "scratch" } else { "" },
                vec![
                    SelectOption::new("", "Code task"),
                    SelectOption::new("scratch", "Scratch task"),
                ],
            )
            .map(select_style)
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.d.scratch = v.as_ref() == "scratch";
                    cx.notify();
                });
            })
        };
        let config_field = (configs.len() > 1).then(|| {
            let this = this.clone();
            let agents: Vec<(String, Agent)> = configs.iter().map(|c| (c.0.clone(), c.2)).collect();
            let mut options = vec![SelectOption::new(
                "",
                format!("Project default ({})", configs[0].1),
            )];
            options.extend(
                configs
                    .iter()
                    .map(|(id, name, _)| SelectOption::new(id.clone(), name.clone())),
            );
            Field::new("Agent config").child(
                Select::new("automation-config", self.d.config.clone(), options)
                    .map(select_style)
                    .on_change(move |v, _, cx| {
                        // Models and efforts are the agent's own, so picking another agent starts them over.
                        let picked = agents
                            .iter()
                            .find(|(id, _)| **id == **v)
                            .or(agents.first())
                            .map(|(_, a)| *a);
                        let _ = this.update(cx, |e, cx| {
                            e.d.config = v.to_string();
                            if picked != agent {
                                e.d.model.clear();
                                e.d.effort.clear();
                                e.custom_model = false;
                            }
                            cx.notify();
                        });
                    }),
            )
        });
        let model = if self.custom_model {
            let fresh = !self.inputs.contains_key("model");
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(13.);
            style.height = Some(px(28.));
            let input = self.input(
                "model",
                &self.d.model.clone(),
                match agent {
                    Some(Agent::Codex) => "model id, e.g. gpt-6.1-sol",
                    Some(Agent::Acp) => "model id, as the agent lists it",
                    _ => "model id, e.g. claude-opus-5-5",
                },
                style,
                false,
                |e, t| e.d.model = t.trim().to_string(),
                window,
                cx,
            );
            if fresh {
                input.update(cx, |i, cx| i.focus(window, cx));
                // Typed in until it's left, or Enter.
                cx.subscribe_in(
                    &input,
                    window,
                    |e, _, ev: &InputEvent, window, cx| match ev {
                        InputEvent::Submit(Submit::Enter) => window.blur(cx),
                        InputEvent::Blurred => {
                            e.custom_model = false;
                            cx.notify();
                        }
                        _ => {}
                    },
                )
                .detach();
            }
            div().w(px(208.)).child(input).into_any_element()
        } else {
            let this = this.clone();
            let mut options = vec![SelectOption::new(
                "",
                match &inherited {
                    Some(m) => format!("Default model ({m})"),
                    None => "Default model".into(),
                },
            )];
            options.extend(
                harnesses::model_options(agent.unwrap_or(Agent::Claude), models)
                    .into_iter()
                    .map(|(id, label)| SelectOption::new(id, label)),
            );
            if !self.d.model.is_empty() && !options.iter().any(|o| o.value == self.d.model.as_str())
            {
                options.push(SelectOption::new(
                    self.d.model.clone(),
                    self.d.model.clone(),
                ));
            }
            options.push(SelectOption::new("__custom", "Specific model…"));
            Select::new("automation-model", self.d.model.clone(), options)
                .title("Model")
                .map(select_style)
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        if v.as_ref() == "__custom" {
                            e.custom_model = true;
                            e.inputs.remove("model");
                        } else {
                            e.d.model = v.to_string();
                        }
                        cx.notify();
                    });
                })
                .into_any_element()
        };
        let effort = {
            let this = this.clone();
            let default_effort = settings
                .as_ref()
                .and_then(|s| s.default_effort.as_ref())
                .map(|e| e.as_str().to_string());
            let mut options = vec![SelectOption::new(
                "",
                match default_effort {
                    Some(e) => format!("Default effort ({e})"),
                    None => "Default effort".into(),
                },
            )];
            let mut efforts = harnesses::effort_options(agent, models, &self.d.model);
            if !self.d.effort.is_empty() && !efforts.contains(&self.d.effort) {
                efforts.push(self.d.effort.clone());
            }
            options.extend(
                efforts
                    .iter()
                    .map(|e| SelectOption::new(e.clone(), format!("{e} effort"))),
            );
            Select::new("automation-effort", self.d.effort.clone(), options)
                .title("Effort")
                .map(select_style)
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        e.d.effort = v.to_string();
                        cx.notify();
                    });
                })
        };
        let labels: Vec<AnyElement> = LABELS
            .iter()
            .map(|l| {
                let on = self.d.labels.contains(l);
                let (this, l) = (this.clone(), *l);
                let mut text = l.to_string();
                text[..1].make_ascii_uppercase();
                div()
                    .id(SharedString::from(format!("label-{l}")))
                    .map(huntaway_widgets::focus::button)
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .rounded(px(6.))
                    .border_1()
                    .px(px(10.))
                    .text_px(12.5)
                    .map(|d| {
                        if on {
                            d.border_color(theme::alpha(theme::accent(), 0.5))
                                .bg(theme::alpha(theme::accent(), 0.1))
                                .text_color(theme::accent())
                        } else {
                            d.border_color(theme::line())
                                .text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                        }
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            let mut now: Vec<&'static str> = e.d.labels.clone();
                            if on {
                                now.retain(|x| *x != l);
                            } else {
                                now.push(l);
                            }
                            e.d.labels =
                                LABELS.iter().copied().filter(|x| now.contains(x)).collect();
                            cx.notify();
                        });
                    })
                    .child(huntaway_a11y::text(text))
                    .into_any_element()
            })
            .collect();
        let start = {
            let this = this.clone();
            Toggle::new(
                "automation-start",
                self.d.start,
                huntaway_a11y::text("Start its agent"),
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.d.start = v;
                    cx.notify();
                });
            })
        };
        let status = (!self.d.start).then(|| {
            let this = this.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(13.)
                .text_color(theme::muted())
                .child(word(window, "Put it in"))
                .child(
                    Select::new(
                        "automation-status",
                        self.d.status,
                        vec![
                            SelectOption::new("todo", "To do"),
                            SelectOption::new("backlog", "Backlog"),
                        ],
                    )
                    .map(select_style)
                    .w(px(128.))
                    .on_change(move |v, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            e.d.status = if v.as_ref() == "backlog" {
                                "backlog"
                            } else {
                                "todo"
                            };
                            cx.notify();
                        });
                    }),
                )
        });
        let half = |el: AnyElement| div().flex_1().min_w_0().child(el);
        let mut out = vec![
            Field::new("Title").child(title).into_any_element(),
            Field::new("Description")
                .hint(self.template_hint())
                .child(under_area(description))
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(half(Field::new("Type").child(type_select).into_any_element()))
                        .child(half(
                            config_field
                                .map(|f| f.into_any_element())
                                .unwrap_or_else(|| div().into_any_element()),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(half(Field::new("Model").child(model).into_any_element()))
                        .child(half(Field::new("Effort").child(effort).into_any_element())),
                )
                .into_any_element(),
            Field::new("Labels")
                .hint(huntaway_a11y::text("Documents its agent makes besides its other work, each published with docs and linked in the thread: a plan it publishes first, for you to agree on, an artifact (a designed page) or a diagram."))
                .child(div().flex().flex_wrap().gap(px(4.)).children(labels))
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(16.))
                .child(start)
                .children(status)
                .into_any_element(),
        ];
        if self.d.start && webhook {
            out.push(
                div()
                    .text_px(12.)
                    .text_color(theme::status(huntaway_widgets::Status::NeedsAttention))
                    .child(huntaway_a11y::text("Its agent runs with the project's permission mode on what the delivery says. Keep that mode asking for approval if anyone outside can trigger it."))
                    .into_any_element(),
            );
        }
        out
    }

    /// G3.7: what a routine tells the assistant, in a fresh thread or its own.
    fn assistant_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let fresh = self.d.mode == "fresh";
        let message = self.input(
            "message",
            &self.d.message.clone(),
            if fresh {
                "Check my inbox for anything that needs a reply today."
            } else {
                "Remind me to call Sam."
            },
            area_style(5),
            true,
            |e, t| e.d.message = t,
            window,
            cx,
        );
        vec![
            div()
                .text_px(12.)
                .text_color(theme::faint())
                .child(if fresh {
                    "The assistant works on it in a thread of its own, with its workspace, memory and tools. Its last message is posted to the assistant's thread as a report, unless it replies NO_REPLY (there's nothing new): then the run is quiet."
                } else {
                    "The message goes straight into the assistant's thread, as if sent there, and it replies there."
                })
                .into_any_element(),
            Field::new(if fresh { "What to do" } else { "Message" })
                .hint(self.template_hint())
                .child(under_area(message))
                .into_any_element(),
        ]
    }

    fn send_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let webhook = self.d.when == "webhook";
        let board = self.client.board().get();
        let this = cx.entity().downgrade();
        let mut tasks: Vec<(String, i64, String, bool)> = board
            .tasks
            .values()
            .filter(|t| {
                *t.host_id == *self.owner.host
                    && t.project_id.as_deref() == Some(self.owner.project_id.as_str())
                    && t.kind == TaskKind::Task
            })
            .map(|t| {
                (
                    t.id.clone(),
                    t.number,
                    t.title.clone(),
                    t.status == Status::Done,
                )
            })
            .collect();
        tasks.sort_by_key(|a| std::cmp::Reverse(a.1));
        let key = self.owner.project_key.clone();
        let mut options = vec![SelectOption::new("", "Pick a task…")];
        options.extend(tasks.into_iter().map(|(id, n, title, done)| {
            SelectOption::new(
                id,
                format!("{key}-{n} {title}{}", if done { " (done)" } else { "" }),
            )
        }));
        let message = self.input(
            "message",
            &self.d.message.clone(),
            if webhook {
                "A new comment on {{body.issue.html_url}}:\n\n{{body.comment.body}}"
            } else {
                "Check on the nightly build and fix what broke."
            },
            area_style(5),
            true,
            |e, t| e.d.message = t,
            window,
            cx,
        );
        vec![
            Field::new("Task")
                .hint(huntaway_a11y::text("One of this project's tasks. Messages to a task whose agent is running go to it as it works."))
                .child(
                    Select::new("automation-task", self.d.task_id.clone(), options)
                        .map(select_style)
                        .on_change(move |v, _, cx| {
                            let _ = this.update(cx, |e, cx| {
                                e.d.task_id = v.to_string();
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
            Field::new("Message")
                .hint(self.template_hint())
                .child(under_area(message))
                .into_any_element(),
        ]
    }

    /// What each run is checked against first (`GuardFields`): its active hours, a precheck and a budget a day.
    fn guard_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let active = {
            let this = this.clone();
            Toggle::new(
                "automation-active",
                self.d.active,
                huntaway_a11y::text("Only in active hours"),
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.d.active = v;
                    cx.notify();
                });
            })
        };
        let hours = if self.d.active {
            let from = self.time_input(
                "active-start",
                &self.d.active_start.clone(),
                128.,
                |e, t| e.d.active_start = t,
                window,
                cx,
            );
            let to = self.time_input(
                "active-end",
                &self.d.active_end.clone(),
                128.,
                |e, t| e.d.active_end = t,
                window,
                cx,
            );
            let wrong = self
                .not_a_time("active-start", &self.d.active_start, NOT_A_TIME, window, cx)
                .or_else(|| {
                    self.not_a_time("active-end", &self.d.active_end, NOT_A_TIME, window, cx)
                });
            let picked = self.d.active_days.clone();
            let days = self.days("active-day", &picked, |d| &mut d.active_days, cx);
            Some(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(4.))
                    .text_px(13.)
                    .child(word(window, "From"))
                    .child(from)
                    .child(word(window, "to"))
                    .child(to)
                    .child(word(window, "on"))
                    .children(days)
                    .children(wrong)
                    .child(note("A scheduled run waits for them; a delivery outside them is skipped. No day picked means every day.").w_full()),
            )
        } else {
            None
        };
        let mut mono = InputStyle::field();
        mono.font_family = theme::MONO.into();
        mono.font_size = px(13.);
        mono.line_height = px(19.5);
        let precheck = self.input(
            "precheck",
            &self.d.precheck.clone(),
            "./new-mail.sh || exit 1",
            mono,
            false,
            |e, t| e.d.precheck = t,
            window,
            cx,
        );
        let budget = self.input(
            "budget",
            &self.d.budget.clone(),
            "no limit",
            InputStyle::field(),
            false,
            |e, t| e.d.budget = t,
            window,
            cx,
        );
        let faint = theme::faint();
        // G3.7: a routine's run is in the assistant's workspace, and costs its thread's (or turn's).
        let routine = self.owner.project_id.is_empty();
        let (folder, costs) = if routine {
            (
                "the assistant's workspace",
                "A run costs what its thread (or the assistant's turn that took its message) costs.",
            )
        } else {
            (
                "the project's folder",
                "A run costs what the agent run it starts costs: a new task's first run, or the run that takes its message in (not the task's later work).",
            )
        };
        section()
            .child(small_label(window, "Before each run"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(active)
                    .children(hours),
            )
            .child(
                Field::new("Precheck")
                    .hint(
                        Rich::new()
                            .sans(&format!("A bash command run first, in {folder}: exit 1 skips the run (nothing new), and what it prints is {{{{precheck}}}}. Any other exit fails the run."), faint)
                            .build(),
                    )
                    .child(precheck),
            )
            .child(
                Field::new("Budget a day (USD)")
                    .hint(huntaway_a11y::text(format!("Once its runs today have cost this much, it's skipped until tomorrow. {costs} Blank for no limit.")))
                    .child(div().w(px(128.)).child(budget)),
            )
            .into_any_element()
    }
}

/// A text area of `rows` lines of the mono at 12px (`rows={n} className="font-mono text-[12px]"`).
fn area_style(rows: usize) -> InputStyle {
    let mut style = InputStyle::textarea();
    style.font_family = theme::MONO.into();
    style.font_size = px(13.);
    style.line_height = px(19.5);
    style.min_lines = rows;
    style.max_height = Some(px(19.5 * rows as f32 + 18.));
    style
}

/// A text area in a field: a textarea is inline-block, and the line it's on in a block box puts the strut's descent
/// (5.65px of the body's 14px text on 1.5) under it.
fn under_area(input: Entity<TextInput>) -> gpui::Div {
    div().pb(px(5.65)).child(input)
}

/// A `datetime-local` value as Chromium's input shows it in en-US: `12/01/2026, 03:26 AM`.
pub fn at_shown(value: &str) -> String {
    let Some((date, time)) = value.split_once('T') else {
        return value.to_string();
    };
    let mut d = date.split('-');
    match (d.next(), d.next(), d.next()) {
        (Some(y), Some(m), Some(day)) => format!("{m}/{day}/{y}, {}", time_shown(time)),
        _ => value.to_string(),
    }
}

/// What's typed in the time-to-run-once input as a `datetime-local` value: `12/01/2026, 03:26 AM` (or without the
/// comma), `2026-12-01 3:26 PM` or `2026-12-01T03:26`; None when it names no time.
pub fn at_typed(text: &str) -> Option<String> {
    let t = text.trim();
    if let Some((date, time)) = t.split_once('T') {
        return input_millis(&format!("{date}T{time}")).map(|_| t.to_string());
    }
    let (date, time) = t.split_once([',', ' '])?;
    let parts: Vec<&str> = date.split(['/', '-']).collect();
    let (y, m, day) = match parts[..] {
        [m, day, y] if date.contains('/') => (y, m, day),
        [y, m, day] => (y, m, day),
        _ => return None,
    };
    // A year half typed isn't one yet.
    if y.len() != 4 {
        return None;
    }
    let (m, day) = (m.parse::<u32>().ok()?, day.parse::<u32>().ok()?);
    let value = format!("{y}-{m:02}-{day:02}T{}", time_typed(time)?);
    input_millis(&value).map(|_| value)
}

impl Render for AutomationEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        // G3.7: a profile's routine wakes the assistant, and makes no tasks.
        let routine = self.owner.project_id.is_empty();
        let what = if routine { "routine" } else { "automation" };
        let title = match &self.saved {
            Some(a) => format!("Edit {}", a.name),
            None => format!("New {what}"),
        };
        let name = self.input(
            "name",
            &self.d.name.clone(),
            if routine {
                "Morning inbox check"
            } else {
                "Weekly dependency update"
            },
            InputStyle::field(),
            false,
            |e, t| e.d.name = t,
            window,
            cx,
        );
        if self.saved.is_none() && !self.inputs.contains_key("name-focused") {
            // A new one's name takes the focus (`autoFocus`).
            let n = name.clone();
            window.defer(cx, move |window, cx| {
                n.update(cx, |i, cx| i.focus(window, cx))
            });
            self.inputs.insert("name-focused".into(), name.clone());
        }
        let on = {
            let this = this.clone();
            Toggle::new(
                "automation-enabled",
                self.d.enabled,
                huntaway_a11y::text("On"),
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.d.enabled = v;
                    cx.notify();
                });
            })
        };
        let when = self.segmented(
            window,
            "automation-when",
            self.d.when,
            &[
                ("daily", "At a time of day"),
                ("interval", "Every…"),
                ("cron", "Cron"),
                ("at", "Once"),
                ("webhook", "From a webhook"),
            ],
            |e, v| e.d.when = v,
            cx,
        );
        let when_fields = self.when_fields(window, cx);
        let does = if routine {
            self.segmented(
                window,
                "automation-mode",
                self.d.mode,
                &[
                    ("fresh", "Run in a fresh thread"),
                    ("thread", "Message the assistant"),
                ],
                |e, v| e.d.mode = v,
                cx,
            )
        } else {
            self.segmented(
                window,
                "automation-does",
                self.d.does,
                &[
                    ("create_task", "Create a task"),
                    ("send_to_task", "Message a task"),
                ],
                |e, v| e.d.does = v,
                cx,
            )
        };
        let do_fields = if self.d.does == "message_assistant" {
            self.assistant_fields(window, cx)
        } else if self.d.does == "send_to_task" {
            self.send_fields(window, cx)
        } else {
            self.create_task_fields(window, cx)
        };
        let guards = self.guard_fields(window, cx);

        let (close, cancel, save, submit) = (this.clone(), this.clone(), this.clone(), this);
        let footer = modal_footer()
            .gap(px(8.))
            .children(self.error.clone().map(|e| {
                div()
                    .text_tw_xs()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .mr_auto()
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("{} to save", submit_keys()))),
                    )
                    .child(
                        Button::new("automation-cancel")
                            .ghost()
                            .label(if self.saved.is_some() && self.initial.is_none() {
                                "Done"
                            } else {
                                "Cancel"
                            })
                            .on_click(move |_, _, cx| {
                                let _ = cancel.update(cx, |e, cx| e.close(cx));
                            }),
                    )
                    .child(
                        Button::new("automation-save")
                            .primary()
                            .disabled(self.busy)
                            .label(if self.saved.is_some() {
                                format!("Save {what}")
                            } else {
                                format!("Add {what}")
                            })
                            .on_click(move |_, _, cx| {
                                let _ = save.update(cx, |e, cx| e.save(cx));
                            }),
                    ),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Field::new("Name").child(name)),
                    )
                    .child(div().flex_none().pb(px(6.)).child(on)),
            )
            .child(
                section()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(small_label(window, "When"))
                            .child(when),
                    )
                    .children(when_fields),
            )
            .child(
                section()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(small_label(window, "Do"))
                            .child(does),
                    )
                    .children(do_fields),
            )
            .child(guards);
        let dirty = self.d != draft_of(self.saved.as_ref(), huntaway_widgets::time::now_ms())
            && !(self.saved.is_none() && self.d.name.is_empty());
        div()
            .child(
                Modal::new(
                    "automation-editor",
                    huntaway_a11y::text(title),
                    move |_, cx| {
                        let _ = close.update(cx, |e, cx| e.close(cx));
                    },
                )
                .max_width(672.)
                .keep_on_backdrop(dirty)
                .on_submit(move |_, cx| {
                    let _ = submit.update(cx, |e, cx| e.save(cx));
                })
                .footer(footer, 16.)
                .child(body),
            )
            .children(self.confirm.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_to_run_once_shows_and_reads_as_chromiums_input() {
        assert_eq!(at_shown("2026-12-01T03:26"), "12/01/2026, 03:26 AM");
        assert_eq!(
            at_typed("12/01/2026, 03:26 PM").as_deref(),
            Some("2026-12-01T15:26")
        );
        assert_eq!(
            at_typed("2026-12-01T15:26").as_deref(),
            Some("2026-12-01T15:26")
        );
        for t in ["12/25/2026 09:00 AM", "12/25/2026, 9 am", "2026-12-25 9:00"] {
            assert_eq!(at_typed(t).as_deref(), Some("2026-12-25T09:00"), "{t}");
        }
        for t in [
            "13/40/2026, 03:26 PM",
            "12/25/26 09:00",
            "12/25/2026",
            "soon",
            "",
        ] {
            assert_eq!(at_typed(t), None, "{t}");
        }
        assert_eq!(
            origin_of("ws://127.0.0.1:4000/api/rpc"),
            "http://127.0.0.1:4000"
        );
        assert_eq!(
            origin_of("wss://board.example.com/api/rpc"),
            "https://board.example.com"
        );
    }
}
