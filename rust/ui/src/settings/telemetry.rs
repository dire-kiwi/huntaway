//! A host's Telemetry section, on its page (Telemetry.tsx's `HostTelemetry`): the ClickHouse its telemetry goes to
//! (`admin.telemetry`, read every 15 seconds), how sending goes, and its form: Save (`admin.updateTelemetry`), Test
//! (`admin.testTelemetry`) and Turn off, which asks first.

use std::time::Duration;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_client::query::QueryOptions;
use huntaway_editor::{InputEvent, TextInput};
use huntaway_widgets::controls::{Button, Field, Toggle};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Map, Value, json};

use super::SettingsPage;
use super::parts::{Rich, card, dot, time_ago};

const LOGS: [(&str, &str); 3] = [
    ("off", "None"),
    ("warn", "Warnings and errors"),
    ("info", "All of them"),
];

/// The form as typed (`Form`): what's saved, with the password typed (empty keeps the saved one).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TelemetryForm {
    pub url: String,
    pub database: String,
    pub user: String,
    pub password: String,
    pub logs: String,
    pub agents: bool,
}

impl TelemetryForm {
    pub fn of(status: &Value) -> Self {
        let s = |k: &str| status[k].as_str().unwrap_or_default().to_string();
        Self {
            url: s("url"),
            database: Some(s("database"))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "huntaway".into()),
            user: s("user"),
            password: String::new(),
            logs: Some(s("logs"))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| "off".into()),
            agents: status["agents"].as_bool() == Some(true),
        }
    }

    /// What Save and Test send (`change`).
    pub fn patch(&self) -> Map<String, Value> {
        let opt = |s: &str| {
            if s.trim().is_empty() {
                Value::Null
            } else {
                s.trim().into()
            }
        };
        let mut p = Map::new();
        p.insert("url".into(), opt(&self.url));
        p.insert("database".into(), opt(&self.database));
        p.insert("user".into(), opt(&self.user));
        if !self.password.is_empty() {
            p.insert("password".into(), self.password.clone().into());
        }
        p.insert("logs".into(), self.logs.clone().into());
        p.insert("agents".into(), self.agents.into());
        p
    }
}

fn in_time(iso: &str) -> String {
    let s = ((crate::data::parse_time(iso).unwrap_or(0) - huntaway_widgets::time::now_ms()) as f64
        / 1000.)
        .max(0.);
    if s < 60. {
        "in under a minute".into()
    } else if s < 3600. {
        format!("in {}m", (s / 60.).round())
    } else {
        format!("in {}h", (s / 3600.).round())
    }
}

impl SettingsPage {
    #[allow(clippy::too_many_arguments)]
    fn telemetry_input(
        &mut self,
        host: &str,
        field: &'static str,
        value: &str,
        placeholder: &str,
        password: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<TextInput> {
        let key = format!("telemetry-{host}-{field}");
        let fresh = !self.inputs.contains_key(&key);
        let input = self.input(&key, window, cx, |i| {
            i.with_text(value).with_password(password)
        });
        input.update(cx, |i, cx| i.set_placeholder(placeholder.to_string(), cx));
        if fresh {
            cx.subscribe(
                &input,
                move |p: &mut SettingsPage, input, e: &InputEvent, cx| {
                    if *e != InputEvent::Changed {
                        return;
                    }
                    let v = input.read(cx).text();
                    if let Some(f) = p.local.telemetry.as_mut() {
                        match field {
                            "url" => f.url = v,
                            "database" => f.database = v,
                            "user" => f.user = v,
                            _ => f.password = v,
                        }
                        p.local.telemetry_tested = None;
                        cx.notify();
                    }
                },
            )
            .detach();
        }
        input
    }

    /// The host's Telemetry section (`HostTelemetry`); nothing until its status is read.
    pub(super) fn host_telemetry(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self
            .query(
                host,
                "admin.telemetry",
                Value::Null,
                QueryOptions {
                    refresh: Some(Duration::from_secs(15)),
                    ..Default::default()
                },
                cx,
            )
            .value
            .and_then(Result::ok)?;
        // What's being typed stays: only the first status read fills the form.
        if self.local.telemetry.is_none() {
            self.local.telemetry = Some(TelemetryForm::of(&status));
        }
        let form = self.local.telemetry.clone()?;
        let saved = TelemetryForm::of(&status);
        let dirty = form.url.trim() != saved.url
            || form.database.trim() != saved.database
            || form.user.trim() != saved.user
            || !form.password.is_empty()
            || form.logs != saved.logs
            || form.agents != saved.agents;
        let action = self.action("telemetry");
        let (state_color, label): (gpui::Hsla, &str) = match status["state"].as_str() {
            Some("ok") => (tw::emerald_400().into(), "Sending"),
            Some("retrying") => (tw::amber_400().into(), "Retrying"),
            Some("error") => (tw::red_400().into(), "Not sending"),
            _ => (theme::line_strong().into(), "Off"),
        };
        let queued: i64 = status["queued"]
            .as_object()
            .map_or(0, |q| q.values().filter_map(Value::as_i64).sum());
        let mut facts = String::new();
        if status["state"] != "off" {
            facts.push_str(&format!("{queued} waiting"));
        }
        if let Some(t) = status["last_ok_at"].as_str() {
            facts.push_str(&format!(" · last sent {}", time_ago(t)));
        }
        if let Some(n) = status["sent"].as_i64().filter(|n| *n > 0) {
            facts.push_str(&format!(" · {n} rows since the server started"));
        }
        if let Some(n) = status["dropped"].as_i64().filter(|n| *n > 0) {
            facts.push_str(&format!(" · {n} dropped"));
        }
        if status["from"] == "flag"
            && let Some(u) = status["flag_url"].as_str()
        {
            facts.push_str(&format!(" · to {u}, from --telemetry-url"));
        }
        if let Some(t) = status["next_attempt_at"]
            .as_str()
            .filter(|_| status["state"] != "ok")
        {
            facts.push_str(&format!(" · trying again {}", in_time(t)));
        }
        let url = self.telemetry_input(
            host,
            "url",
            &form.url,
            "http://192.168.1.10:8123",
            false,
            window,
            cx,
        );
        let database = self.telemetry_input(
            host,
            "database",
            &form.database,
            "huntaway",
            false,
            window,
            cx,
        );
        let user =
            self.telemetry_input(host, "user", &form.user, "huntaway_host", false, window, cx);
        let password = self.telemetry_input(
            host,
            "password",
            &form.password,
            if status["has_password"].as_bool() == Some(true) {
                "Saved (type to change)"
            } else {
                ""
            },
            true,
            window,
            cx,
        );
        let this = cx.entity().downgrade();
        let set = |f: fn(&mut TelemetryForm, String)| {
            let this = this.clone();
            move |v: String, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    if let Some(form) = p.local.telemetry.as_mut() {
                        f(form, v);
                    }
                    p.local.telemetry_tested = None;
                    cx.notify();
                });
            }
        };
        let (set_logs, set_agents) = (set(|f, v| f.logs = v), set(|f, v| f.agents = v == "1"));
        let host_s = host.to_string();
        let turn_off = {
            let (this, host) = (this.clone(), host_s.clone());
            move |cx: &mut gpui::App| {
                // The form is what the change answers, once it's made; asked and not made, it's as it was typed.
                let _ = this.update(cx, |p, cx| {
                    p.ask_answered(
                        "Turn telemetry off",
                        "Stop sending this host's telemetry? The rows that haven't been sent yet are deleted. What's already in ClickHouse stays there.",
                        "Turn off",
                        true,
                        host.clone(),
                        "admin.updateTelemetry",
                        json!({"patch": {"url": null}}),
                        |p, v, cx| {
                            p.local.telemetry = Some(TelemetryForm::of(&v));
                            p.inputs.retain(|k, _| !k.starts_with("telemetry-"));
                            cx.notify();
                        },
                        cx,
                    )
                });
            }
        };
        let save = {
            let (this, host, turn_off) = (this.clone(), host_s.clone(), turn_off.clone());
            let clearing =
                !saved.url.is_empty() && form.url.trim().is_empty() && status["from"] == "settings";
            let patch = form.patch();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                if clearing {
                    return turn_off(cx);
                }
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        "telemetry",
                        &host,
                        "admin.updateTelemetry",
                        json!({"patch": patch}),
                        |p, r, _| {
                            if let Ok(v) = r {
                                p.local.telemetry = Some(TelemetryForm::of(&v));
                                p.inputs.retain(|k, _| !k.starts_with("telemetry-"));
                            }
                        },
                        cx,
                    )
                });
            }
        };
        let test = {
            let (this, host) = (this.clone(), host_s.clone());
            let patch = if form.url.trim().is_empty() {
                Map::new()
            } else {
                form.patch()
            };
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        "telemetry",
                        &host,
                        "admin.testTelemetry",
                        json!({"patch": patch}),
                        |p, r, _| {
                            if let Ok(v) = r {
                                p.local.telemetry_tested = Some(v);
                            }
                        },
                        cx,
                    )
                });
            }
        };
        let tested = self.local.telemetry_tested.clone();
        let can_test = !(form.url.trim().is_empty()
            && status["url"].is_null()
            && status["flag_url"].is_null());
        let pair = |a: AnyElement, b: AnyElement| {
            div()
                .flex()
                .gap(px(12.))
                .child(div().flex_1().min_w_0().child(a))
                .child(div().flex_1().min_w_0().child(b))
        };
        let url_field = {
            let f = Field::new("ClickHouse URL").child(url);
            if status["from"] == "flag" {
                f.hint("Set here, it's used instead of --telemetry-url's.")
            } else {
                f
            }
        };
        let red_box = |text: String| {
            div()
                .rounded(px(4.))
                .bg(theme::alpha(tw::red_500(), 0.1))
                .p(px(8.))
                .text_px(12.)
                .text_color(tw::red_300())
                .child(huntaway_a11y::text(text))
        };
        Some(
            super::host_page::section_box()
                .child(super::host_page::section_title("Telemetry"))
                .child(
                    div().mb(px(12.)).child(
                        Rich::new()
                            .sans(
                                "Send this host's runs, costs, agents' events and logs to a ClickHouse of your own, to query across hosts and keep for longer. Only the profiles that say so send their tasks', and never prompts, messages, tool input or output, or diffs. Create the tables first with ",
                                theme::muted(),
                            )
                            .mono("huntaway telemetry init", theme::fg())
                            .sans(".", theme::muted())
                            .para(12.5, 18.75),
                    ),
                )
                .child(
                    card()
                        .px(px(16.))
                        .py(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_px(12.5)
                                .child(dot(6., state_color))
                                .child(div().text_color(theme::fg()).child(huntaway_a11y::text(label)))
                                .child(div().text_color(theme::muted()).child(huntaway_a11y::text(facts))),
                        )
                        .children(
                            status["last_error"]
                                .as_str()
                                .filter(|_| status["state"] != "ok")
                                .map(|e| red_box(e.to_string()).mono().text_px(11.5)),
                        )
                        .child(pair(url_field.into_any_element(), Field::new("Database").child(database).into_any_element()))
                        .child(pair(
                            Field::new("User").hint("A login that can only insert, one for each host.").child(user).into_any_element(),
                            Field::new("Password").child(password).into_any_element(),
                        ))
                        .child(
                            Field::new("The server's log lines").child(
                                Select::new(
                                    gpui::SharedString::from(format!("telemetry-logs-{host}")),
                                    form.logs.clone(),
                                    LOGS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect(),
                                )
                                .map(super::parts::select_style)
                                .on_change(move |v, _, cx| set_logs(v.to_string(), cx)),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    Toggle::new(
                                        gpui::SharedString::from(format!("telemetry-agents-{host}")),
                                        form.agents,
                                        "Include the agents' own events",
                                    )
                                    .on_change(move |v, _, cx| set_agents(if v { "1".into() } else { String::new() }, cx)),
                                )
                                .child(div().text_tw_xs().text_color(theme::faint()).child(
                                    huntaway_a11y::text("Claude Code's and Codex's OpenTelemetry events (API requests, tool calls and their times), for the profiles that send, unless a login already sends its own. Without who's logged in, or what tools were given and gave back."),
                                )),
                        )
                        .children(tested.map(|t| {
                            let ok = t["ok"].as_bool() == Some(true);
                            div()
                                .rounded(px(4.))
                                .p(px(8.))
                                .text_px(12.)
                                .map(|d| {
                                    if ok {
                                        d.bg(theme::alpha(tw::emerald_500(), 0.1)).text_color(tw::emerald_300())
                                    } else {
                                        d.bg(theme::alpha(tw::red_500(), 0.1)).text_color(tw::red_300())
                                    }
                                })
                                .child(huntaway_a11y::text(if ok {
                                    "ClickHouse took a test insert.".to_string()
                                } else {
                                    t["error"].as_str().unwrap_or_default().to_string()
                                }))
                        }))
                        .children(action.error.clone().map(red_box))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .when(!status["url"].is_null(), |d| {
                                    let turn_off = turn_off.clone();
                                    d.child(
                                        Button::new("telemetry-off")
                                            .small()
                                            .ghost()
                                            .disabled(action.busy)
                                            .label("Turn off")
                                            .on_click(move |_, _, cx| turn_off(cx)),
                                    )
                                })
                                .child(
                                    Button::new("telemetry-test")
                                        .small()
                                        .disabled(action.busy || !can_test)
                                        .label("Test")
                                        .on_click(test),
                                )
                                .child(
                                    Button::new("telemetry-save")
                                        .small()
                                        .primary()
                                        .disabled(action.busy || !dirty)
                                        .label("Save")
                                        .on_click(save),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_starts_from_the_status_and_sends_blanks_as_none() {
        let f = TelemetryForm::of(
            &json!({"url": null, "database": "", "user": null, "logs": "warn", "agents": true}),
        );
        assert_eq!(f.database, "huntaway");
        assert_eq!(f.logs, "warn");
        let p = f.patch();
        assert_eq!(p["url"], Value::Null);
        assert_eq!(p["database"], "huntaway");
        assert!(!p.contains_key("password"));
    }
}
