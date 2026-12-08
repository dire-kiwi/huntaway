//! The Routines tab of a profile's assistant (`task/Routines.tsx`): its profile's automations that wake it, each with
//! its next run, its last result (quiet, reported, skipped and why), what it has cost, and Run now, pause, edit and
//! delete: G5.3's `automations.*` with the profile as owner, read again on `automations_changed`.

use std::collections::HashSet;

use gpui::{
    AnyElement, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::route::Router;
use huntaway_protocol::contracts::{
    Action, AssistantMode, Automation, AutomationList, AutomationRunStatus, AutomationRuns,
    RunSource, Trigger,
};
use huntaway_protocol::domain::Task;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::modal::ConfirmModal;
use std::rc::Rc;

use crate::automations::Owner;
use crate::automations::editor::AutomationEditor;
use gpui::App;
use huntaway_protocol::contracts::HostTimeZone;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::{Reads, decoded, mutate};
use crate::automations::draft::{hour_after, time_shown, time_typed};
use crate::automations::run_status;
use crate::automations::text::{
    active_text, local_time, locale_string, time_until, trigger_text, usd,
};
use crate::settings::parts::{Para, time_ago};
use gpui::Subscription;
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::contracts::{GoogleStatus, Weekday};
use huntaway_widgets::loading::spinner;

/// What a routine does, as its row says: where it runs, and what its runs are checked against.
pub fn detail(a: &Automation) -> String {
    let mode = match &a.action {
        Action::MessageAssistant { mode, .. } if *mode == AssistantMode::Thread => {
            "in the assistant's thread"
        }
        _ => "in a fresh thread",
    };
    let guards: Vec<String> = [
        a.active_hours
            .as_ref()
            .map(|h| format!("active {}", active_text(h))),
        a.precheck
            .as_ref()
            .filter(|p| !p.is_empty())
            .map(|_| "with a precheck".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    if guards.is_empty() {
        mode.to_owned()
    } else {
        format!("{mode} · {}", guards.join(", "))
    }
}

/// The Routines tab of an assistant (`Routines`).
pub struct RoutinesView {
    client: Client,
    router: Option<Router>,
    reads: Reads,
    host: String,
    profile_id: String,
    error: Option<String>,
    open: HashSet<String>,
    running: HashSet<String>,
    confirm: Option<Entity<ConfirmModal>>,
    /// G5.3's editor, for a routine (an owner with no project).
    editor: Option<Entity<AutomationEditor>>,
    tz: Option<HostTimeZone>,
    /// The check-ins experiment's template, while it's being set up (`CheckInSetup`).
    check_in: Option<CheckInSetup>,
    /// The left-behind routine being deleted on the board's host, and why that failed.
    left_error: Option<String>,
}

/// The check-in routine's name (the server's `checkInText.ts`).
const CHECK_IN: &str = "Check-in";

/// The check-ins template (`CheckInSetup`): its times (`TimesInput`, each with an id that keeps its row), days, and
/// whether Google's mail and calendar are looked at too.
struct CheckInSetup {
    times: Vec<(usize, Entity<TextInput>, String)>,
    next: usize,
    days: Vec<Weekday>,
    google: bool,
    busy: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl RoutinesView {
    /// Opens the editor on `automation`, or on a new routine (`AutomationEditor` with the profile as owner).
    fn open_editor(
        &mut self,
        automation: Option<Automation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = Owner {
            host: self.host.clone(),
            profile_id: self.profile_id.clone(),
            project_id: String::new(),
            project_key: String::new(),
        };
        let (saved, closed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (client, tz) = (self.client.clone(), self.tz.clone());
        let editor = cx.new(|cx| {
            AutomationEditor::new(
                owner,
                client,
                automation,
                tz,
                // A routine saved hides the error of a change before it.
                Rc::new(move |cx: &mut App| {
                    let _ = saved.update(cx, |v, cx| {
                        v.error = None;
                        cx.notify();
                    });
                }),
                Rc::new(move |cx: &mut App| {
                    let _ = closed.update(cx, |v, cx| {
                        v.editor = None;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        self.editor = Some(editor);
        cx.notify();
    }

    pub fn new(
        client: Client,
        router: Option<Router>,
        task: &HostItem<Task>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            reads: Reads::new(client.clone()),
            client,
            router,
            host: task.host_id.to_string(),
            profile_id: task.profile_id.clone(),
            error: None,
            open: HashSet::new(),
            running: HashSet::new(),
            confirm: None,
            editor: None,
            tz: None,
            check_in: None,
            left_error: None,
        }
    }

    fn change(&mut self, method: &'static str, payload: serde_json::Value, cx: &mut Context<Self>) {
        self.error = None;
        let host = self.host.clone();
        mutate(&self.client, &host, method, payload, cx, |v, r, _| {
            if let Err(why) = r {
                v.error = why;
            }
        });
    }

    fn ask_delete(&mut self, a: &Automation, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let (client, host, id) = (self.client.clone(), self.host.clone(), a.id.clone());
        let modal = cx.new(|_| {
            ConfirmModal::new(
                format!("Delete routine {}", a.name),
                vec![
                    format!(
                        "Delete the routine \"{}\"? Its run history goes with it; its reports stay in the thread.",
                        a.name
                    )
                    .into(),
                ],
                "Delete routine",
                move |_, cx| {
                    let (client, host, id) = (client.clone(), host.clone(), id.clone());
                    cx.spawn(async move |_| {
                        client
                            .mutate(&host, "automations.delete", json!({"id": id}))
                            .await
                            .map(|_| ())
                            .map_err(|e| crate::task::model::error_text(&e).unwrap_or_default())
                    })
                },
                move |_, cx| {
                    let _ = me.update(cx, |v, cx| {
                        v.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    /// A routine's row (`RoutineRow` over `AutomationRow`).
    fn row(
        &mut self,
        a: &Automation,
        tz: Option<&huntaway_protocol::contracts::HostTimeZone>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let id = a.id.clone();
        let webhook = matches!(a.trigger, Trigger::Webhook { .. });
        let open = self.open.contains(&id);
        let running = self.running.contains(&id);
        let toggle = {
            let (this, id) = (this.clone(), id.clone());
            Toggle::new(
                SharedString::from(format!("routine-on-{id}")),
                a.enabled,
                div().hidden(),
            )
            .on_change(move |on, _, cx| {
                let id = id.clone();
                this.update(cx, |v, cx| {
                    v.change(
                        "automations.update",
                        json!({"id": id, "patch": {"enabled": on}}),
                        cx,
                    )
                })
            })
        };
        let name_color: Hsla = if a.enabled {
            theme::fg().into()
        } else {
            theme::faint().into()
        };
        let name = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(19.5))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(13.)
                    .text_color(name_color)
                    .child(icon(
                        if webhook { Icon::Webhook } else { Icon::Clock },
                        13.,
                        theme::muted(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .medium()
                            .child(huntaway_a11y::text(a.name.clone())),
                    ),
            )
            .child(
                div()
                    .h(px(17.25))
                    .min_w_0()
                    .truncate()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!(
                        "{} · {}",
                        trigger_text(&a.trigger, tz),
                        detail(a)
                    ))),
            );
        let aside = div()
            .id(SharedString::from(format!("routine-cost-{id}")))
            .flex_none()
            .text_right()
            .text_px(11.5)
            .text_color(theme::faint())
            .tooltip(huntaway_widgets::tooltip::text(
                "What its runs cost today, and all its runs kept",
            ))
            .child(div().child(huntaway_a11y::text(format!(
                "{} today{}",
                usd(a.cost_today_usd),
                a.budget_usd
                    .filter(|b| *b != 0.)
                    .map(|b| format!(" of {}", usd(b)))
                    .unwrap_or_default()
            ))))
            .child(div().child(huntaway_a11y::text(format!("{} in all", usd(a.cost_usd)))));
        let run = {
            let (this, id) = (this.clone(), id.clone());
            Button::new(SharedString::from(format!("routine-run-{id}")))
                .small()
                .ghost()
                .disabled(running)
                .title(if webhook {
                    "Run it now, with an empty delivery"
                } else {
                    "Run it now, whether or not it's on"
                })
                .icon(Icon::Play, 12.)
                .label("Run now")
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    this.update(cx, |v, cx| {
                        v.running.insert(id.clone());
                        v.error = None;
                        let (client, host) = (v.client.clone(), v.host.clone());
                        mutate(
                            &client,
                            &host,
                            "automations.run",
                            json!({"id": id}),
                            cx,
                            move |v, r, _| {
                                v.running.remove(&id);
                                if let Err(why) = r {
                                    v.error = why;
                                }
                            },
                        );
                    })
                })
        };
        let open_edit = {
            let (this, a) = (this.clone(), a.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let a = a.clone();
                this.update(cx, |v, cx| v.open_editor(Some(a), window, cx))
            })
        };
        let name = name
            .id(SharedString::from(format!("routine-name-{id}")))
            .cursor_pointer()
            .on_click({
                let open_edit = open_edit.clone();
                move |_, window, cx| open_edit(window, cx)
            });
        let edit = Button::new(SharedString::from(format!("routine-edit-{id}")))
            .small()
            .ghost()
            .label("Edit")
            .on_click(move |_, window, cx| open_edit(window, cx));
        let delete = {
            let (this, a) = (this.clone(), a.clone());
            Button::new(SharedString::from(format!("routine-delete-{id}")))
                .small()
                .ghost()
                .title("Delete")
                .icon(Icon::Trash2, 13.)
                .on_click(move |_, _, cx| this.update(cx, |v, cx| v.ask_delete(&a, cx)))
        };
        let mut line = div()
            .id(SharedString::from(format!("routine-runs-{id}")))
            .mt(px(4.))
            .h(px(17.25))
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_px(11.5)
            .text_color(theme::faint())
            .hover(|s| s.text_color(theme::muted()))
            .cursor_pointer()
            .on_click({
                let (this, id) = (this.clone(), id.clone());
                move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        if !v.open.remove(&id) {
                            v.open.insert(id.clone());
                        }
                        cx.notify();
                    })
                }
            })
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            ));
        match &a.last_run {
            Some(last) => {
                let (status, color) = run_status(last);
                line = line
                    .child(div().flex_none().child(huntaway_a11y::text(format!(
                        "Last {}:",
                        time_ago(&last.created_at)
                    ))))
                    .child(
                        div()
                            .flex_none()
                            .text_color(color)
                            .child(huntaway_a11y::text(status)),
                    );
                if last.status != AutomationRunStatus::Ok
                    && let Some(d) = &last.detail
                {
                    line = line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(d.trim_start_matches("Skipped: ").to_owned()),
                    );
                }
                if let (Some(t), Some(task_id)) = (&last.task, &last.task_id) {
                    let (router, task_id) = (self.router.clone(), task_id.clone());
                    line = line.child(
                        div()
                            .id(SharedString::from(format!("routine-last-task-{id}")))
                            .min_w_0()
                            .truncate()
                            .mono()
                            .hover(|s| s.text_color(theme::fg()).underline())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                if let Some(r) = &router {
                                    r.open_task(&task_id, None, false);
                                }
                            })
                            .child(huntaway_a11y::text(t.key.clone())),
                    );
                }
            }
            None => {
                line = line.child(div().child(if webhook {
                    "No deliveries yet"
                } else {
                    "Hasn't run yet"
                }))
            }
        }
        if a.enabled
            && let Some(next) = &a.next_run_at
        {
            line = line.child(
                div()
                    .id(SharedString::from(format!("routine-next-{id}")))
                    .ml_auto()
                    .flex_none()
                    .tooltip(huntaway_widgets::tooltip::text(locale_string(next)))
                    .child(huntaway_a11y::text(format!(
                        "Next {} ({})",
                        time_until(next, huntaway_widgets::time::now_ms()),
                        local_time(next)
                    ))),
            );
        }
        if !a.enabled {
            line = line.child(
                div()
                    .ml_auto()
                    .flex_none()
                    .child(huntaway_a11y::text("Paused")),
            );
        }
        let history = open.then(|| self.history(a, cx));
        div()
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .h(px(37.))
                    .items_center()
                    .gap(px(12.))
                    .child(toggle)
                    .child(name)
                    .child(aside)
                    .child(run)
                    .child(edit)
                    .child(delete),
            )
            .child(line)
            .children(history)
            .a11y(Node::new(Role::Generic).attr("data-testid", "routine"))
            .into_any_element()
    }

    /// A routine's latest runs (`RunHistory`).
    fn history(&mut self, a: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let host = self.host.clone();
        let read = self
            .reads
            .get(&host, "automations.runs", json!({"id": a.id}), cx);
        let (runs, err) = decoded::<AutomationRuns>(&read);
        let Some(runs) = runs else {
            return div()
                .mt(px(8.))
                .children(err.map(|e| {
                    div()
                        .text_px(12.)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e))
                }))
                .into_any_element();
        };
        if runs.runs.is_empty() {
            return div()
                .mt(px(8.))
                .pl(px(16.))
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text("Nothing yet."))
                .into_any_element();
        }
        let mut list = div()
            .id(SharedString::from(format!("routine-history-{}", a.id)))
            .mt(px(8.))
            .max_h(px(288.))
            .overflow_y_scroll()
            .pl(px(16.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_px(11.5);
        for r in runs.runs {
            let (status, color) = run_status(&r);
            let source = match r.source {
                RunSource::Schedule => "Schedule",
                RunSource::Webhook => "Webhook",
                RunSource::Manual => "Run now",
            };
            list =
                list.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .w(px(64.))
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(time_ago(&r.created_at)),
                                )
                                .child(
                                    div()
                                        .w(px(64.))
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(source)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(color)
                                        .child(huntaway_a11y::text(status)),
                                )
                                .children(r.task.as_ref().map(|t| {
                                    div().min_w_0().truncate().text_color(theme::muted()).child(
                                        huntaway_a11y::text(format!("{} {}", t.key, t.title)),
                                    )
                                }))
                                .children(r.cost_usd.filter(|c| *c != 0.).map(|c| {
                                    div()
                                        .ml_auto()
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(usd(c))
                                })),
                        )
                        .children(
                            r.detail
                                .clone()
                                .filter(|_| r.status != AutomationRunStatus::Duplicate)
                                .map(|d| {
                                    div()
                                        .pl(px(136.))
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(d))
                                }),
                        ),
                );
        }
        list.into_any_element()
    }
}

impl RoutinesView {
    fn open_check_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut setup = CheckInSetup {
            times: Vec::new(),
            next: 0,
            days: vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
            ],
            google: false,
            busy: false,
            error: None,
            _subs: Vec::new(),
        };
        for t in ["11:00", "16:30"] {
            self.add_time(&mut setup, t, window, cx);
        }
        self.check_in = Some(setup);
        cx.notify();
    }

    fn add_time(
        &self,
        setup: &mut CheckInSetup,
        time: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = setup.next;
        setup.next += 1;
        let input = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.width = Some(px(112.));
            TextInput::new(window, cx)
                .with_text(&time_shown(time))
                .with_placeholder("--:-- --")
                .with_style(style)
        });
        let sub = cx.subscribe(&input, move |v: &mut Self, input, e: &InputEvent, cx| {
            if *e == InputEvent::Changed {
                let typed = time_typed(&input.read(cx).text()).unwrap_or_default();
                if let Some(s) = &mut v.check_in
                    && let Some(row) = s.times.iter_mut().find(|r| r.0 == id)
                {
                    row.2 = typed;
                }
                cx.notify();
            }
        });
        setup.times.push((id, input, time.to_owned()));
        setup._subs.push(sub);
    }

    fn add_check_ins(&mut self, connected: bool, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.check_in else {
            return;
        };
        if setup.busy {
            return;
        }
        setup.busy = true;
        setup.error = None;
        let times: Vec<String> = setup.times.iter().map(|r| r.2.clone()).collect();
        let payload = json!({
            "profile_id": self.profile_id,
            "times": times,
            "weekdays": setup.days,
            "google": connected && setup.google,
        });
        let host = self.host.clone();
        mutate(
            &self.client,
            &host,
            "assistant.addCheckIn",
            payload,
            cx,
            |v, r, _| {
                if let Some(s) = &mut v.check_in {
                    s.busy = false;
                    if let Err(why) = r {
                        s.error = why;
                    }
                }
            },
        );
        cx.notify();
    }

    /// `CheckInSetup`.
    fn check_in_setup(
        &mut self,
        connected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let setup = self.check_in.as_ref()?;
        let this = cx.entity();
        let several = setup.times.len() > 1;
        let mut times = div().flex().flex_wrap().items_center().gap(px(6.));
        for (i, (id, input, time)) in setup.times.iter().enumerate() {
            let label = if several {
                format!("Time {}", i + 1)
            } else {
                "Time".to_owned()
            };
            input.update(cx, |t, cx| t.set_aria_label(label, cx));
            let id = *id;
            let remove = several.then(|| {
                let this = this.clone();
                div()
                    .id(SharedString::from(format!("check-in-remove-{id}")))
                    .rounded(px(4.))
                    .p(px(2.))
                    .cursor_pointer()
                    .tooltip(huntaway_widgets::tooltip::text("Remove this time"))
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            if let Some(s) = &mut v.check_in {
                                s.times.retain(|r| r.0 != id);
                            }
                            cx.notify();
                        })
                    })
                    .child(icon(Icon::X, 12., theme::faint()))
                    .a11y(
                        Node::new(Role::Button)
                            .name(format!("Remove {time}"))
                            .title("Remove this time"),
                    )
            });
            times = times.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(div().h(px(28.)).child(input.clone()))
                    .children(remove),
            );
        }
        let times = times.child(
            div()
                .id("check-in-add-time")
                .rounded(px(4.))
                .p(px(4.))
                .cursor_pointer()
                .tooltip(huntaway_widgets::tooltip::text("Add a time"))
                .on_click({
                    let this = this.clone();
                    move |_, window, cx| {
                        this.update(cx, |v, cx| {
                            if let Some(mut s) = v.check_in.take() {
                                let last = s.times.last().map(|r| r.2.clone());
                                v.add_time(&mut s, &hour_after(last.as_deref()), window, cx);
                                v.check_in = Some(s);
                            }
                            cx.notify();
                        })
                    }
                })
                .child(icon(Icon::Plus, 13., theme::faint()))
                .a11y(
                    Node::new(Role::Button)
                        .name("Add a time")
                        .title("Add a time"),
                ),
        );
        let mut days = div().flex().items_center().gap(px(4.));
        for d in Weekday::ALL {
            let on = setup.days.contains(&d);
            let this = this.clone();
            days = days.child(
                div()
                    .id(SharedString::from(format!("check-in-day-{}", d.as_str())))
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .text_px(12.)
                    .cursor_pointer()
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
                            if let Some(s) = &mut v.check_in {
                                if s.days.contains(&d) {
                                    s.days.retain(|x| *x != d);
                                } else {
                                    s.days = Weekday::ALL
                                        .into_iter()
                                        .filter(|x| *x == d || s.days.contains(x))
                                        .collect();
                                }
                            }
                            cx.notify();
                        })
                    })
                    .child(huntaway_widgets::text::sized_text(
                        window,
                        crate::automations::text::day_label(d),
                        theme::SANS,
                        12.,
                        gpui::FontWeight::NORMAL,
                    ))
                    .a11y(Node::new(Role::Button).text(d.as_str()).pressed(on)),
            );
        }
        let days = days.a11y(Node::new(Role::Group).name("Days"));
        let google = connected.then(|| {
            let (this, on) = (this.clone(), setup.google);
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(
                    huntaway_widgets::controls::Checkbox::new("check-in-google", on).on_change(
                        move |v, _, cx| {
                            this.update(cx, |r, cx| {
                                if let Some(s) = &mut r.check_in {
                                    s.google = v;
                                }
                                cx.notify();
                            })
                        },
                    ),
                )
                .child(huntaway_a11y::text(
                    "Look at today's mail and calendar too (Google)",
                ))
                .a11y(Node::new(Role::Label))
        });
        let disabled = setup.busy
            || setup.times.is_empty()
            || setup.times.iter().any(|r| r.2.is_empty())
            || setup.days.is_empty();
        let add = {
            let this = this.clone();
            let b = Button::new("check-in-add")
                .small()
                .primary()
                .disabled(disabled);
            if setup.busy {
                b.child(spinner(12., gpui::white()))
            } else {
                b
            }
            .label("Add check-ins")
            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.add_check_ins(connected, cx)))
        };
        let cancel = Button::new("check-in-cancel")
            .small()
            .label("Cancel")
            .on_click({
                let this = this.clone();
                move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.check_in = None;
                        cx.notify();
                    })
                }
            });
        let words = format!(
            "At these times your assistant looks over your boards (what needs you, what's ready to review, your tracked work and routines) and messages you only if something needs you; otherwise it stays quiet. It skips a check-in while you're talking to it (a message in the last 20 minutes). It's a routine called {CHECK_IN}, which you can change like any other."
        );
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme::line())
                .p(px(16.))
                .text_px(13.)
                .child(
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text("Check-ins")),
                )
                .child(Para::new(words, theme::muted(), 12.5, 18.75))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("At"))
                        .child(times)
                        .child(huntaway_a11y::text("on"))
                        .child(days),
                )
                .children(google)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(add)
                        .child(cancel),
                )
                .children(setup.error.clone().map(|e| {
                    div()
                        .text_px(12.)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e))
                }))
                .a11y(Node::new(Role::Generic).attr("data-testid", "check-in-setup"))
                .into_any_element(),
        )
    }

    /// `RoutinesLeftBehind`: the routines the board's own host keeps for this profile, if it sends its assistant to
    /// the assistant's host, each with a Delete for the board's host.
    fn left_behind(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.client.board().get();
        let local = board.hosts.iter().find(|h| h.local)?;
        if *local.id == *self.host {
            return None;
        }
        let name = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.id == self.profile_id)?
            .name
            .clone();
        let profile = board.profiles.iter().find(|p| {
            *p.host_id == *local.id
                && p.name == name
                && p.assistant_host.as_deref() == Some(self.host.as_str())
        })?;
        let (board_host, board_host_name) = (local.id.to_string(), local.name.clone());
        let host_name = board
            .hosts
            .iter()
            .find(|h| *h.id == *self.host)
            .map_or_else(|| self.host.clone(), |h| h.name.clone());
        let read = self.reads.get(
            &board_host,
            "automations.list",
            json!({"profile_id": profile.id}),
            cx,
        );
        let (data, _) = decoded::<AutomationList>(&read);
        let data = data?;
        if data.automations.is_empty() {
            return None;
        }
        let n = data.automations.len();
        let words = format!(
            "{} on {board_host_name}, where your assistant ran before, and {} run while it's on {host_name}. Add the ones you want again here, and delete them there.",
            if n == 1 {
                "This routine stays".to_owned()
            } else {
                format!("These {n} routines stay")
            },
            if n == 1 { "doesn't" } else { "don't" },
        );
        let this = cx.entity();
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(alpha(tw::amber_500(), 0.4))
            .bg(alpha(tw::amber_500(), 0.05))
            .px(px(12.))
            .py(px(8.))
            .child(Para::new(words, theme::muted(), 12., 18.));
        for a in &data.automations {
            let (this, a2, bh, bhn) = (
                this.clone(),
                a.clone(),
                board_host.clone(),
                board_host_name.clone(),
            );
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_px(12.5)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .gap(px(4.))
                            .child(div().medium().child(huntaway_a11y::text(a.name.clone())))
                            .child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                                format!("· {}", trigger_text(&a.trigger, Some(&data.time_zone))),
                            ))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("left-delete-{}", a.id)))
                            .small()
                            .ghost()
                            .title(format!("Delete it on {board_host_name}"))
                            .icon(Icon::Trash2, 13.)
                            .on_click(move |_, _, cx| {
                                let (a, bh, bhn) = (a2.clone(), bh.clone(), bhn.clone());
                                this.update(cx, |v, cx| v.ask_delete_left(&a, bh, bhn, cx))
                            }),
                    )
                    .a11y(Node::new(Role::Generic).attr("data-testid", "routine-left-behind")),
            );
        }
        if let Some(e) = &self.left_error {
            col = col.child(
                div()
                    .text_tw_xs()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e.clone())),
            );
        }
        Some(
            col.a11y(Node::new(Role::Generic).attr("data-testid", "routines-left-behind"))
                .into_any_element(),
        )
    }

    fn ask_delete_left(
        &mut self,
        a: &Automation,
        board_host: String,
        board_host_name: String,
        cx: &mut Context<Self>,
    ) {
        let me = cx.entity().downgrade();
        let me2 = me.clone();
        let (client, id) = (self.client.clone(), a.id.clone());
        let modal = cx.new(|_| {
            ConfirmModal::new(
                format!("Delete routine {}", a.name),
                vec![
                    format!(
                        "Delete the routine \"{}\" on {board_host_name}? Its run history goes with it.",
                        a.name
                    )
                    .into(),
                ],
                "Delete routine",
                move |_, cx| {
                    let (client, host, id, me) =
                        (client.clone(), board_host.clone(), id.clone(), me2.clone());
                    cx.spawn(async move |cx| {
                        let r = client
                            .mutate(&host, "automations.delete", json!({"id": id}))
                            .await;
                        let err = r
                            .err()
                            .map(|e| crate::task::model::error_text(&e).unwrap_or_default());
                        cx.update(|cx| {
                            let _ = me.update(cx, |v, cx| {
                                v.left_error = err;
                                cx.notify();
                            });
                        });
                        Ok(())
                    })
                },
                move |_, cx| {
                    let _ = me.update(cx, |v, cx| {
                        v.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }
}

impl Render for RoutinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let host = self.host.clone();
        let read = self.reads.get(
            &host,
            "automations.list",
            json!({"profile_id": self.profile_id}),
            cx,
        );
        let (data, failed) = decoded::<AutomationList>(&read);
        let tz = data.as_ref().map(|d| d.time_zone.clone());
        if tz.is_some() {
            self.tz = tz.clone();
        }
        let list = data.map(|d| d.automations);
        let rows: Vec<AnyElement> = list
            .iter()
            .flatten()
            .map(|a| self.row(a, tz.as_ref(), cx))
            .collect();
        // The check-ins experiment: its template, until there's a routine of its name.
        let check_ins = self
            .client
            .board()
            .get()
            .experiments()
            .iter()
            .any(|e| e == "check_ins");
        let has_check_in = list
            .as_ref()
            .is_none_or(|l| l.iter().any(|a| a.name == CHECK_IN));
        if !check_ins || has_check_in {
            self.check_in = None;
        }
        let connected = self.check_in.is_some() && {
            let read = self.reads.get(
                &host,
                "assistant.google",
                json!({"profile_id": self.profile_id}),
                cx,
            );
            decoded::<GoogleStatus>(&read)
                .0
                .is_some_and(|g| g.connected)
        };
        let setup = self.check_in_setup(connected, window, cx);
        let left = self.left_behind(cx);
        self.reads.end();
        let add_check_ins = (check_ins && !has_check_in && self.check_in.is_none()).then(|| {
            let this = cx.entity();
            Button::new("check-in-open")
                .small()
                .icon(Icon::Plus, 13.)
                .label("Add check-ins")
                .on_click(move |_, window, cx| this.update(cx, |v, cx| v.open_check_in(window, cx)))
        });
        let new = {
            let this = cx.entity();
            Button::new("routine-new")
                .small()
                .icon(Icon::Plus, 13.)
                .label("New routine")
                .on_click(move |_, window, cx| {
                    this.update(cx, |v, cx| v.open_editor(None, window, cx))
                })
        };
        let mut col = div()
            .mx_auto()
            .max_w(px(768.))
            .px(px(20.))
            .py(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(Para::new(
                        "Routines wake your assistant on a schedule or a webhook. By default each run works in a thread of its own and posts a report here, or stays quiet when there's nothing new. Ask the assistant to set one up, or add one yourself.",
                        theme::muted(),
                        12.5,
                        18.75,
                    )))
                    .children(add_check_ins)
                    .child(new),
            )
            .children(setup);
        if !rows.is_empty() {
            let mut boxed = div()
                .flex()
                .flex_col()
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(theme::line(), 0.7));
            for (i, r) in rows.into_iter().enumerate() {
                boxed = boxed.child(
                    div()
                        .when(i > 0, |d| {
                            d.border_t_1().border_color(alpha(theme::line(), 0.7))
                        })
                        .child(r),
                );
            }
            col = col.child(boxed);
        }
        col = col.children(left);
        if list.as_ref().is_some_and(|l| l.is_empty()) {
            col = col.child(
                div()
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No routines yet. Try asking the assistant: \"Every weekday at 8, check my inbox.\"")),
            );
        }
        if let Some(e) = self.error.clone().or(failed) {
            col = col.child(
                div()
                    .text_tw_xs()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e)),
            );
        }
        div()
            .size_full()
            .child(
                div()
                    .id("routines")
                    .size_full()
                    .overflow_y_scroll()
                    .child(col)
                    .a11y(Node::new(Role::Generic).attr("data-testid", "routines")),
            )
            .children(self.confirm.clone())
            .children(self.editor.clone())
    }
}
