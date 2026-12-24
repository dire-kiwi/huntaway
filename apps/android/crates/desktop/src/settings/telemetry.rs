//! Where a host sends its runs, costs and logs (`HostTelemetry` of apps/web/src/components/settings/HostPage.tsx).

use std::collections::BTreeMap;
use std::time::Duration;

use huntaway_client::logic::board::epoch_ms;
use huntaway_client::logic::kanban::time_ago;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{act, busy, faint, part, refused};
use crate::confirm::{self, Confirm};
use crate::form;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

/// `TelemetryStatus` in packages/contracts/src/rpc/board.ts.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    url: Option<String>,
    database: String,
    user: Option<String>,
    has_password: bool,
    logs: String,
    agents: bool,
    flag_url: Option<String>,
    /// `settings` or `flag`: where the address that is used is from.
    from: Option<String>,
    state: String,
    queued: BTreeMap<String, u64>,
    sent: u64,
    dropped: u64,
    last_ok_at: Option<String>,
    last_error: Option<String>,
    next_attempt_at: Option<String>,
}

/// What is written of it, with the host it is of.
#[derive(Clone, Debug)]
pub struct Form {
    of: String,
    url: TextEdit,
    database: TextEdit,
    user: TextEdit,
    password: TextEdit,
    logs: String,
    agents: bool,
    /// How a test insert went: why it didn't.
    tested: Option<Result<(), String>>,
}

impl Form {
    fn of(host: &str, st: &Status) -> Self {
        let field = |said: &Option<String>| TextEdit::new(said.as_deref().unwrap_or(""));
        Self {
            of: host.to_owned(),
            url: field(&st.url),
            database: TextEdit::new(if st.database.is_empty() { "huntaway" } else { &st.database }),
            user: field(&st.user),
            password: TextEdit::default(),
            logs: st.logs.clone(),
            agents: st.agents,
            tested: None,
        }
    }

    fn patch(&self) -> Value {
        let field = |edit: &TextEdit| Some(edit.text.trim()).filter(|t| !t.is_empty()).map_or(Value::Null, Value::from);
        let mut patch = json!({
            "url": field(&self.url), "database": field(&self.database), "user": field(&self.user), "logs": self.logs, "agents": self.agents,
        });
        if !self.password.text.is_empty() {
            patch["password"] = self.password.text.as_str().into();
        }
        patch
    }

    fn differs(&self, st: &Status) -> bool {
        self.patch() != Self::of(&self.of, st).patch()
    }
}

const READ: &str = "admin.telemetry";
const KEY: &str = "host/telemetry";

fn status(s: &State, host: &str) -> Option<std::rc::Rc<Status>> {
    s.read_as::<Status>(host, READ, Value::Null, Some(Duration::from_secs(15))).is().cloned()
}

/// What is written of `host`'s, begun with what it has.
fn form_of<'a>(s: &'a mut State, host: &str) -> Option<&'a mut Form> {
    if s.settings.telemetry.as_ref().is_none_or(|f| f.of != host) {
        let st = status(s, host)?;
        s.settings.telemetry = Some(Form::of(host, &st));
    }
    let form = s.settings.telemetry.as_mut()?;
    form.tested = None;
    Some(form)
}

/// The host has another now, and what is written is that.
fn saved(s: &mut State) {
    s.settings.telemetry = None;
    s.reread(&[READ]);
}

fn turn_off(s: &mut State, host: &str) {
    let asked = Confirm {
        title: "Turn telemetry off".into(),
        body: "Stop sending this host's telemetry? The rows that haven't been sent yet are deleted. What's already in ClickHouse stays there.".into(),
        does: "Turn off",
        host: host.to_owned(),
        method: "admin.updateTelemetry",
        payload: json!({ "patch": { "url": null } }),
        then: Box::new(|s, _| saved(s)),
    };
    confirm::ask(s, asked);
}

fn save(s: &mut State, host: &str) {
    let Some(st) = status(s, host) else { return };
    let Some(form) = form_of(s, host) else { return };
    if !form.differs(&st) {
        return;
    }
    let patch = form.patch();
    if patch["url"].is_null() && st.url.is_some() && st.from.as_deref() == Some("settings") {
        return turn_off(s, host);
    }
    act(s, KEY, host, "admin.updateTelemetry", json!({ "patch": patch }), |s, answer, _| {
        if answer.is_some() {
            saved(s);
        }
    });
}

fn test(s: &mut State, host: &str) {
    let Some(form) = form_of(s, host) else { return };
    let patch = if form.url.text.trim().is_empty() { json!({}) } else { form.patch() };
    let of = host.to_owned();
    act(s, KEY, host, "admin.testTelemetry", json!({ "patch": patch }), move |s, answer, _| {
        if let (Some(answer), Some(form)) = (answer, form_of(s, &of)) {
            let why = || answer["error"].as_str().unwrap_or("ClickHouse refused it.").to_owned();
            form.tested = Some(if answer["ok"] == true { Ok(()) } else { Err(why()) });
        }
    });
}

fn soon(at: &str, now: i64) -> String {
    match epoch_ms(at).map_or(0, |at| (at - now).max(0) / 1000) {
        s if s < 60 => "in under a minute".into(),
        s if s < 3600 => format!("in {}m", s / 60),
        s => format!("in {}h", s / 3600),
    }
}

fn state(s: &State, st: &Status) -> El {
    let (ink, label) = match st.state.as_str() {
        "ok" => (theme::green(), "Sending"),
        "retrying" => (theme::amber(), "Retrying"),
        "error" => (theme::red(), "Not sending"),
        _ => (theme::line_strong(), "Off"),
    };
    let mut more = Vec::new();
    if st.state != "off" {
        more.push(format!("{} waiting", st.queued.values().sum::<u64>()));
    }
    more.extend(st.last_ok_at.as_ref().map(|at| format!("last sent {}", time_ago(at, s.now))));
    if st.sent > 0 {
        more.push(format!("{} rows since the server started", st.sent));
    }
    if st.dropped > 0 {
        more.push(format!("{} dropped", st.dropped));
    }
    more.extend(st.flag_url.as_ref().filter(|_| st.from.as_deref() == Some("flag")).map(|url| format!("to {url}, from --telemetry-url")));
    more.extend(st.next_attempt_at.as_ref().filter(|_| st.state != "ok").map(|at| format!("trying again {}", soon(at, s.now))));
    let name = text(label).role("status").font(type_::NAV).color(theme::fg());
    row().key("state").w_full().items_center().gap(8.0).child(ui::dot(7.0, ink)).child(name).child(faint(more.join(" · ")).w(0.0).grow(1.0))
}

pub fn section(s: &State, host: &str) -> Option<El> {
    let st = status(s, host)?;
    let begun = Form::of(host, &st);
    let f = s.settings.telemetry.as_ref().filter(|f| f.of == host).unwrap_or(&begun);
    let field = |key: &str, label: &str, hint: &str, more: Option<&str>, edit: &TextEdit, of: fn(&mut Form) -> &mut TextEdit| {
        let (at, to) = (host.to_owned(), host.to_owned());
        let input = form::input(format!("telemetry/{key}"), label, hint, edit);
        let input = input.on_edit_opt(move |s: &mut State| form_of(s, &at).map(of)).on_submit(move |s: &mut State, _: &mut Tx| save(s, &to));
        let input = if key == "password" { input.secure() } else { input };
        form::field(label, more, input).w(0.0).grow(1.0)
    };
    let over = (st.from.as_deref() == Some("flag")).then_some("Set here, it's used instead of --telemetry-url's.");
    let saved_password = if st.has_password { "Saved (type to change)" } else { "" };
    let pair = |key: &str, a: El, b: El| row().key(key.to_owned()).w_full().items_start().gap(12.0).child(a).child(b);
    let at = host.to_owned();
    let logs = form::select(
        "telemetry/logs",
        "The server's log lines",
        form::lines(&[("off", "None"), ("warn", "Warnings and errors"), ("info", "All of them")]),
        &f.logs,
        move |s, to| {
            if let Some(f) = form_of(s, &at) {
                f.logs = to.to_owned();
            }
        },
    );
    let at = host.to_owned();
    let agents = form::switch("telemetry/agents", "Include the agents' own events", f.agents, true).on_press(move |s: &mut State| {
        if let Some(f) = form_of(s, &at) {
            f.agents = !f.agents;
        }
    });
    let mut body = vec![state(s, &st)];
    body.extend(st.last_error.as_deref().filter(|_| st.state != "ok").map(|why| ui::error_text(why).key("last")));
    body.extend([
        pair(
            "where",
            field("url", "ClickHouse URL", "http://192.168.1.10:8123", over, &f.url, |f| &mut f.url),
            field("database", "Database", "huntaway", None, &f.database, |f| &mut f.database),
        ),
        pair(
            "who",
            field("user", "User", "huntaway_host", Some("A login that can only insert, one for each host."), &f.user, |f| &mut f.user),
            field("password", "Password", saved_password, None, &f.password, |f| &mut f.password),
        ),
        form::field("The server's log lines", None, logs.w(240.0)),
        col()
            .key("events")
            .w_full()
            .gap(4.0)
            .child(agents)
            .child(faint("Claude Code's and Codex's OpenTelemetry events (API requests, tool calls and their times), for the profiles that send, unless a login already sends its own. Without who's logged in, or what tools were given and gave back.")),
    ]);
    body.extend(f.tested.as_ref().map(|how| match how {
        Ok(()) => text("ClickHouse took a test insert.").key("tested").role("status").font(type_::SMALL).color(theme::green()),
        Err(why) => ui::error_text(why).key("tested"),
    }));
    body.extend(refused(s, KEY));
    let busy = busy(s, KEY);
    let press = |key: &str, title: &str, kind, disabled: bool, does: fn(&mut State, &str)| {
        let at = host.to_owned();
        ui::button(format!("telemetry/{key}"), title, kind, Look { disabled: busy || disabled, ..Look::default() }).on_press(move |s: &mut State| does(s, &at))
    };
    let nowhere = f.url.text.trim().is_empty() && st.url.is_none() && st.flag_url.is_none();
    let foot = row()
        .key("foot")
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .children(st.url.is_some().then(|| press("off", "Turn off", Kind::Ghost, false, turn_off)))
        .child(press("test", "Test", Kind::Secondary, nowhere, test))
        .child(press("save", "Save", Kind::Primary, !f.differs(&st), save));
    body.push(foot);
    Some(part(
        "Telemetry",
        "Send this host's runs, costs, agents' events and logs to a ClickHouse of your own, to query across hosts and keep for longer. Only the profiles that say so send their tasks', and never prompts, messages, tool input or output, or diffs. Create the tables first with huntaway telemetry init.",
        Vec::new(),
        vec![form::section("telemetry").children(body)],
    ))
}
