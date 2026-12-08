//! A profile's form (hosts/ProfileForm.tsx, hosts/profileFields.tsx): its name and tint ([`crate::tint`]), agent configs
//! and what its agents run, GitHub and Asana ([`crate::asana_account`]), its reviewers and summarizers
//! ([`super::reviewers`]), and who else may use it. In a dialog, or on the welcome page.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::domain::{AgentConfig, Profile};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox, Field, Toggle, toggle_field};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Map, Value, json};

use huntaway_a11y::A11yExt as _;

use super::SettingsPage;
use super::configs::{ConfigForm, agent_badge, agent_suffix, config_dir};
use super::parts::{can_run_agents, group, help_code, help_text, host_name};
use super::profiles::{default_clone_dir, uses_asana};
use super::reviewers::{self, Kind, ReviewerForm as _};
use crate::asana_account::AsanaAccount;
use crate::tint::TintField;

/// A profile's form in its dialog.
pub struct ProfileForm {
    /// On the welcome page rather than in a dialog (no Cancel).
    pub inline: bool,
    client: Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    initial: Option<Profile>,
    name: Entity<TextInput>,
    dir: Entity<TextInput>,
    model: Entity<TextInput>,
    output_style: Entity<TextInput>,
    clone_dir: Entity<TextInput>,
    config_ids: Vec<String>,
    access: Vec<String>,
    github: String,
    asana: bool,
    limit_wait: bool,
    limit_switch: bool,
    merge_approval: bool,
    pr_approval: bool,
    telemetry: bool,
    telemetry_titles: bool,
    assistant_host: String,
    assistant_config: String,
    threads_config: String,
    tint: Entity<TintField>,
    asana_account: Option<Entity<AsanaAccount>>,
    /// Who reviews its projects' tasks, and who summarizes them (a [`reviewers`] list each).
    reviewers: Vec<Value>,
    summarizers: Vec<Value>,
    /// What their rows' fields are kept under, this form's own.
    rows: String,
    row_inputs: HashMap<String, Entity<TextInput>>,
    /// What it has read of its host, by host, method and payload.
    reads: HashMap<String, Query>,
    /// A new agent config's form over this one (New config…).
    adding: Option<Entity<ConfigForm>>,
    busy: bool,
    error: Option<String>,
}

fn input(
    window: &mut Window,
    cx: &mut Context<ProfileForm>,
    text: &str,
    placeholder: &str,
    mono: bool,
) -> Entity<TextInput> {
    let e = cx.new(|cx| {
        let mut style = InputStyle::field();
        if mono {
            style.font_family = theme::MONO.into();
        }
        TextInput::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_placeholder(placeholder.to_string())
    });
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

impl ProfileForm {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        _board: &Board,
        client: Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        initial: Option<Profile>,
        preset: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let i = initial.as_ref();
        let name = i
            .map(|p| p.name.clone())
            .or(preset.clone())
            .unwrap_or_default();
        let name_input = input(window, cx, &name, "work / personal", false);
        if preset.is_some() {
            name_input.update(cx, |n, cx| n.set_disabled(true, window, cx));
        }
        let tint = {
            let value = i.and_then(|p| p.tint.clone());
            cx.new(|cx| TintField::new(value, window, cx))
        };
        let asana_account = i.map(|p| {
            let (client, host, id) = (client.clone(), host.clone(), p.id.clone());
            cx.new(|cx| AsanaAccount::new(client, host, id, cx))
        });
        let list = |l: Option<Value>| {
            l.and_then(|v| v.as_array().cloned())
                .filter(|l| !l.is_empty())
                .unwrap_or_default()
        };
        Self {
            inline: false,
            name: name_input,
            dir: input(window, cx, "~/.claude", "", true),
            model: input(
                window,
                cx,
                &i.and_then(|p| p.default_model.clone()).unwrap_or_default(),
                "claude default",
                false,
            ),
            output_style: input(
                window,
                cx,
                &i.and_then(|p| p.default_output_style.clone().flatten())
                    .unwrap_or_default(),
                "Claude Code's settings",
                false,
            ),
            clone_dir: input(
                window,
                cx,
                &i.and_then(|p| p.clone_dir.clone()).unwrap_or_default(),
                "",
                true,
            ),
            config_ids: i.map(|p| p.claude_config_ids.clone()).unwrap_or_default(),
            access: i.map(|p| p.agent_access.clone()).unwrap_or_default(),
            github: i.and_then(|p| p.github_account.clone()).unwrap_or_default(),
            asana: i.is_none_or(uses_asana),
            limit_wait: i.is_some_and(|p| p.limit_wait),
            limit_switch: i.is_some_and(|p| p.limit_switch),
            merge_approval: i.is_some_and(|p| p.merge_approval),
            pr_approval: i.is_some_and(|p| p.require_pr_approval),
            telemetry: i.is_some_and(|p| p.telemetry),
            telemetry_titles: i.is_none_or(|p| p.telemetry_titles),
            assistant_host: i.and_then(|p| p.assistant_host.clone()).unwrap_or_default(),
            assistant_config: i
                .and_then(|p| p.assistant_config_id.clone())
                .unwrap_or_default(),
            threads_config: i
                .and_then(|p| p.threads_config_id.clone())
                .unwrap_or_default(),
            tint,
            asana_account,
            reviewers: list(i.and_then(|p| serde_json::to_value(&p.reviewers).ok())),
            summarizers: {
                let own = list(i.and_then(|p| serde_json::to_value(&p.summarizers).ok()));
                if own.is_empty() {
                    vec![reviewers::default_reviewer()]
                } else {
                    own
                }
            },
            rows: format!("profile-form-{}", cx.entity_id()),
            row_inputs: HashMap::new(),
            reads: HashMap::new(),
            adding: None,
            client,
            page,
            host,
            initial,
            busy: false,
            error: None,
        }
    }

    /// What `method` on `host` answered, or why it didn't: kept read while the form is open.
    fn answer(
        &mut self,
        host: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Option<Result<Value, String>> {
        let client = &self.client;
        let q = self
            .reads
            .entry(format!("{host}\u{0}{method}\u{0}{payload}"))
            .or_insert_with(|| {
                let q = client.query(host, method, payload, QueryOptions::default());
                let state = q.state.clone();
                cx.spawn(async move |this, cx| {
                    use futures::StreamExt;
                    let mut changes = state.changes();
                    while changes.next().await.is_some() {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                })
                .detach();
                q
            });
        q.state.get().value.map(|r| r.map_err(|e| e.to_string()))
    }

    /// New config…: its form over this one, the config it makes picked here.
    fn add_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (board, client, page, host) = (
            self.client.board().get(),
            self.client.clone(),
            self.page.clone(),
            self.host.clone(),
        );
        let this = cx.entity().downgrade();
        self.adding = Some(cx.new(|cx| {
            ConfigForm::new(&board, client, page, host, None, None, window, cx).over(
                move |made, cx| {
                    this.update(cx, |f, cx| {
                        f.adding = None;
                        f.config_ids.extend(made);
                        cx.notify();
                    })
                    .ok();
                },
            )
        }));
        cx.notify();
    }

    fn close(&self, cx: &mut App) {
        let _ = self.page.update(cx, |p, cx| {
            p.dialog = None;
            cx.notify();
        });
    }

    fn host_configs(&self, board: &Board) -> Vec<AgentConfig> {
        board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *self.host)
            .map(|c| (*c.item).clone())
            .collect()
    }

    /// Whether the profile can say where its assistant runs: on this board's own host, with linked hosts to run it.
    fn placing(&self, board: &Board) -> bool {
        let on_board_host = board
            .hosts
            .iter()
            .find(|h| h.id == self.host)
            .is_some_and(|h| h.local);
        let others = board.hosts.iter().any(|h| !h.local && h.connected);
        on_board_host
            && (others
                || self
                    .initial
                    .as_ref()
                    .is_some_and(|p| p.assistant_host.is_some()))
    }

    /// What the form saves: the fields `profiles.create` and `profiles.update` take.
    fn fields(&self, board: &Board, cx: &App) -> Map<String, Value> {
        let text = |e: &Entity<TextInput>| e.read(cx).text();
        let configs = self.host_configs(board);
        let pick = !configs.is_empty();
        let own: Vec<&String> = self
            .config_ids
            .iter()
            .filter(|id| configs.iter().any(|c| &c.id == *id))
            .collect();
        let thread_pick = |id: &str| -> Value {
            if own.iter().any(|o| o.as_str() == id) {
                id.into()
            } else {
                Value::Null
            }
        };
        let opt = |s: String| if s.is_empty() { Value::Null } else { s.into() };
        let mut f = Map::new();
        f.insert("default_model".into(), opt(text(&self.model)));
        f.insert(
            "default_output_style".into(),
            opt(text(&self.output_style).trim().to_string()),
        );
        f.insert("claude_config_ids".into(), json!(self.config_ids));
        f.insert("agent_access".into(), json!(self.access));
        f.insert("github_account".into(), opt(self.github.clone()));
        f.insert(
            "clone_dir".into(),
            opt(text(&self.clone_dir).trim().to_string()),
        );
        f.insert("asana_enabled".into(), self.asana.into());
        f.insert("limit_wait".into(), self.limit_wait.into());
        f.insert("limit_switch".into(), self.limit_switch.into());
        f.insert("reviewers".into(), self.reviewers.clone().into());
        f.insert("summarizers".into(), self.summarizers.clone().into());
        f.insert("merge_approval".into(), self.merge_approval.into());
        f.insert("require_pr_approval".into(), self.pr_approval.into());
        if let Some(t) = self.tint.read(cx).picked() {
            f.insert("tint".into(), t.map_or(Value::Null, Value::from));
        }
        if self.placing(board) {
            f.insert("assistant_host".into(), opt(self.assistant_host.clone()));
        }
        if pick {
            f.insert(
                "assistant_config_id".into(),
                thread_pick(&self.assistant_config),
            );
            f.insert(
                "threads_config_id".into(),
                thread_pick(&self.threads_config),
            );
        }
        f
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if self.busy || name.is_empty() {
            return;
        }
        let board = self.client.board().get();
        let pick = !self.host_configs(&board).is_empty();
        let mut fields = self.fields(&board, cx);
        let dir = self.dir.read(cx).text().trim().to_string();
        let (client, host, initial) =
            (self.client.clone(), self.host.clone(), self.initial.clone());
        let telemetry = (self.telemetry, self.telemetry_titles);
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r: Result<(), String> = async {
                // With no configs on the host, the folder typed becomes its first, named after the profile.
                if !pick {
                    let made = client
                        .mutate(
                            &host,
                            "configs.create",
                            json!({"config": {"name": name, "config_dir": dir}}),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    fields.insert("claude_config_ids".into(), json!([made["id"]]));
                }
                match &initial {
                    Some(p) => {
                        let mut patch = Map::new();
                        patch.insert("name".into(), name.clone().into());
                        patch.extend(fields);
                        patch.insert("telemetry".into(), telemetry.0.into());
                        patch.insert("telemetry_titles".into(), telemetry.1.into());
                        client
                            .mutate(
                                &host,
                                "profiles.update",
                                json!({"id": p.id, "patch": patch}),
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    None => {
                        let mut profile = Map::new();
                        profile.insert("name".into(), name.clone().into());
                        profile.extend(fields);
                        client
                            .mutate(&host, "profiles.create", json!({"profile": profile}))
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                }
                Ok(())
            }
            .await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(()) => f.close(cx),
                    Err(e) => f.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl reviewers::ReviewerForm for ProfileForm {
    fn list_now(&self, _: &str, _: &str, field: &str) -> Vec<Value> {
        if field == "reviewers" {
            self.reviewers.clone()
        } else {
            self.summarizers.clone()
        }
    }

    fn set_list(&mut self, field: &'static str, list: Vec<Value>, cx: &mut Context<Self>) {
        if field == "reviewers" {
            self.reviewers = list;
        } else {
            self.summarizers = list;
        }
        cx.notify();
    }

    fn row_inputs(&mut self) -> &mut HashMap<String, Entity<TextInput>> {
        &mut self.row_inputs
    }

    fn read(
        &mut self,
        host: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.answer(host, method, payload, cx).and_then(Result::ok)
    }

    fn board_client(&self) -> &Client {
        &self.client
    }
}

/// A toggle that sets one of the form's switches.
fn switch(
    this: &WeakEntity<ProfileForm>,
    id: &'static str,
    on: bool,
    label: &'static str,
    help: &'static str,
    set: fn(&mut ProfileForm, bool),
) -> AnyElement {
    let this = this.clone();
    toggle_field(
        Toggle::new(id, on, label).on_change(move |v, _, cx| {
            let _ = this.update(cx, |f, cx| {
                set(f, v);
                cx.notify();
            });
        }),
        Help::new(SharedString::from(format!("help-{id}")), label)
            .child(div().child(huntaway_a11y::text(help))),
    )
    .into_any_element()
}

impl Render for ProfileForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let this = cx.entity().downgrade();
        let hosts: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| can_run_agents(h))
            .cloned()
            .collect();
        let configs = self.host_configs(&board);
        let pick = !configs.is_empty();
        let own: Vec<AgentConfig> = self
            .config_ids
            .iter()
            .filter_map(|id| configs.iter().find(|c| &c.id == id).cloned())
            .collect();
        let name_text = self.name.read(cx).text();
        self.clone_dir.update(cx, |i, cx| {
            i.set_placeholder(default_clone_dir(&name_text), cx)
        });
        let editing = self.initial.is_some();
        let title = match &self.initial {
            Some(_) => format!("Edit profile on {}", host_name(&board, &self.host)),
            None => "Add profile".into(),
        };
        let select_box = |s: Select| super::parts::select_style(s);

        // Host (a new profile, with several hosts to put it on).
        let host_field = (!editing && hosts.len() > 1).then(|| {
            let this = this.clone();
            Field::new("Host").child(select_box(
                Select::new(
                    "profile-host",
                    self.host.clone(),
                    hosts
                        .iter()
                        .map(|h| {
                            SelectOption::new(
                                h.id.clone(),
                                format!("{}{}", h.name, if h.local { " (this host)" } else { "" }),
                            )
                        })
                        .collect(),
                )
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |f, cx| {
                        f.host = v.to_string();
                        f.config_ids.clear();
                        cx.notify();
                    });
                }),
            ))
        });

        // Agents.
        let mut agents: Vec<AnyElement> = Vec::new();
        if pick {
            agents.push(
                Field::new("Agent configs")
                    .help(Help::new("help-agent-configs", "Agent configs").child(div().child(
                        huntaway_a11y::text("The ones its agents can use; projects can pick their own. With more than one, new tasks ask which, starting with the default."),
                    )))
                    .child(config_picker(&this, &configs, &self.config_ids))
                    .into_any_element(),
            );
        } else {
            agents.push(
                Field::new("Claude config directory")
                    .help(Help::new("help-config-dir", "Claude config directory").child(help_code(&[
                        (false, "On that host. Saved as a Claude config named after the profile, and passed as "),
                        (true, "CLAUDE_CONFIG_DIR"),
                        (false, ", so it has its own login, settings and history."),
                    ])))
                    .child(self.dir.clone())
                    .into_any_element(),
            );
        }
        agents.push(
            Field::new("Default model")
                .help(Help::new("help-default-model", "Default model").child(div().child(
                    huntaway_a11y::text("The model its agents run, unless a project or a thread has its own. Blank follows the host's agent defaults."),
                )))
                .child(self.model.clone())
                .into_any_element(),
        );
        agents.push(
            Field::new("Output style")
                .help(Help::new("help-output-style", "Output style").child(help_code(&[
                    (false, "How its Claude agents write their replies (Claude Code's "),
                    (true, "/output-style"),
                    (
                        false,
                        ": Explanatory, Learning, or a style of yours), unless a project has its own or a task picks one with ",
                    ),
                    (true, "/output-style"),
                    (
                        false,
                        ". Review threads keep Claude Code's. Blank follows Claude Code's settings. Codex has no output styles.",
                    ),
                ])))
                // Its `<datalist>` after it: `space-y-1.5` puts 6px under the input.
                .child(div().pb(px(6.)).child(self.output_style.clone()))
                .into_any_element(),
        );
        if pick && !own.is_empty() {
            let label = |c: &AgentConfig| format!("{}{}", c.name, agent_suffix(c));
            let thread_select =
                |id: &'static str, value: &str, set: fn(&mut ProfileForm, String)| {
                    let this = this.clone();
                    let value = if own.iter().any(|c| c.id == value) {
                        value.to_string()
                    } else {
                        String::new()
                    };
                    let mut options = vec![SelectOption::new(
                        "",
                        format!("Default ({})", label(&own[0])),
                    )];
                    options.extend(
                        own.iter()
                            .map(|c| SelectOption::new(c.id.clone(), label(c))),
                    );
                    select_box(Select::new(id, value, options).on_change(move |v, _, cx| {
                        let _ = this.update(cx, |f, cx| {
                            set(f, v.to_string());
                            cx.notify();
                        });
                    }))
                };
            agents.push(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Field::new("Assistant agent")
                                .help(Help::new("help-assistant-agent", "Assistant agent").child(help_code(&[
                                    (
                                        false,
                                        "The config the assistant and its routines start a conversation with. A thread that has started keeps its agent until you send ",
                                    ),
                                    (true, "/new"),
                                    (false, " in it."),
                                ])))
                                .child(thread_select("assistant-config", &self.assistant_config, |f, v| f.assistant_config = v)),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Field::new("Threads agent")
                                .help(Help::new("help-threads-agent", "Threads agent").child(help_code(&[
                                    (
                                        false,
                                        "The config the pens thread and each pen's own thread start a conversation with. A thread that has started keeps its agent until you send ",
                                    ),
                                    (true, "/new"),
                                    (false, " in it."),
                                ])))
                                .child(thread_select("threads-config", &self.threads_config, |f, v| f.threads_config = v)),
                        ),
                    )
                    .into_any_element(),
            );
        }
        agents.push(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_tw_xs().medium().text_color(theme::muted()).child(huntaway_a11y::text("When a config runs out of usage")))
                .child(switch(
                    &this,
                    "limit-wait",
                    self.limit_wait,
                    "Wait for the limit to reset, then carry on",
                    "A task whose agent runs out waits in In progress until the limit resets and then carries on, and a task started on a config that's out waits for it too. Off, it needs your attention, and offers to carry on once the limit resets.",
                    |f, v| f.limit_wait = v,
                ))
                .child(switch(
                    &this,
                    "limit-switch",
                    self.limit_switch,
                    "Start new tasks on the next config with room",
                    "A task that hasn't started yet starts on the next of its configs (of the same agent) that isn't out, instead of its own.",
                    |f, v| f.limit_switch = v,
                ))
                .into_any_element(),
        );

        // GitHub and Asana.
        let host = self.host.clone();
        let accounts = self.answer(&host, "profiles.githubAccounts", Value::Null, cx);
        let list: Vec<Value> = accounts
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(|v| v["accounts"].as_array().cloned())
            .unwrap_or_default();
        let list_err = match &accounts {
            Some(Err(e)) => Some(e.clone()),
            Some(Ok(v)) => v["error"].as_str().map(String::from),
            None => None,
        };
        let active = list
            .iter()
            .find(|a| {
                a["active"].as_bool() == Some(true) && a["host"].as_str() == Some("github.com")
            })
            .or_else(|| list.iter().find(|a| a["active"].as_bool() == Some(true)))
            .and_then(|a| a["account"].as_str())
            .map(String::from);
        let mut gh_options = vec![SelectOption::new(
            "",
            format!(
                "gh's active account{}",
                active.map(|a| format!(" ({a})")).unwrap_or_default()
            ),
        )];
        gh_options.extend(list.iter().map(|a| {
            let account = a["account"].as_str().unwrap_or_default();
            SelectOption::new(
                account.to_string(),
                format!(
                    "{account}{}",
                    if a["ok"].as_bool() == Some(false) {
                        " (login not working)"
                    } else {
                        ""
                    }
                ),
            )
        }));
        let missing = !self.github.is_empty()
            && accounts.is_some()
            && !list
                .iter()
                .any(|a| a["account"].as_str() == Some(&self.github));
        if missing || (!self.github.is_empty() && accounts.is_none()) {
            gh_options.push(SelectOption::new(
                self.github.clone(),
                format!(
                    "{}{}",
                    self.github,
                    if missing {
                        " (not signed in to gh)"
                    } else {
                        ""
                    }
                ),
            ));
        }
        let github = {
            let this = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(select_box(
                    Select::new("github-account", self.github.clone(), gh_options).on_change(
                        move |v, _, cx| {
                            let _ = this.update(cx, |f, cx| {
                                f.github = v.to_string();
                                cx.notify();
                            });
                        },
                    ),
                ))
                .children(list_err.map(|e| {
                    div()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!(
                            "Couldn't list gh's accounts: {e}"
                        )))
                }))
                .when(
                    accounts.as_ref().is_some_and(|r| r.is_ok()) && list.is_empty(),
                    |d| {
                        d.child(div().text_px(11.5).text_color(theme::faint()).child(
                            huntaway_a11y::text(
                                "gh isn't signed in to any accounts on this host (gh auth login).",
                            ),
                        ))
                    },
                )
        };
        let github_group = vec![
            Field::new("GitHub account")
                .help(Help::new("help-github", "GitHub account").child(div().child(
                    huntaway_a11y::text("The account its agents act as on GitHub through their gh tools (pull requests, issues, the API, pushes over HTTPS), from gh's logins on this host. Projects can pick their own."),
                )))
                .child(github)
                .into_any_element(),
            Field::new("Clone folder")
                .help(Help::new("help-clone", "Clone folder").child(div().child(
                    huntaway_a11y::text("Where Add project's GitHub tab clones repositories on this host, each into a folder named after it."),
                )))
                .child(self.clone_dir.clone())
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(switch(
                    &this,
                    "asana",
                    self.asana,
                    "Link tasks to Asana tasks",
                    "Finds the Asana tasks you link tasks to, with a personal access token kept on this host. Off, the board leaves Asana out of this profile's tasks; a token it has is kept for when it's turned on again.",
                    |f, v| f.asana = v,
                ))
                .when(self.asana, |d| d.children(self.asana_account.clone()))
                .when(self.asana && !editing, |d| {
                    d.child(
                        div()
                            .text_tw_xs()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Connect it with a personal access token once the profile is created.")),
                    )
                })
                .into_any_element(),
        ];

        let tools = self.read(&host, "agentTools.get", Value::Null, cx);
        let prompts = self.read(&host, "host.defaultPrompts", Value::Null, cx);
        let extras = reviewers::board_extras(tools.as_ref(), prompts.as_ref());
        let model = Some(self.model.read(cx).text());
        let lists = json!({ "reviewers": self.reviewers, "summarizers": self.summarizers });
        let rows = self.rows.clone();
        let mut list = |kind, extras, window: &mut Window, cx: &mut Context<Self>| {
            self.reviewer_list(
                &host,
                &rows,
                kind,
                &lists,
                &configs,
                model.clone(),
                extras,
                window,
                cx,
            )
        };
        let reviewer_list = list(Kind::Reviewers, extras.clone(), window, cx);
        let summarizer_list = list(Kind::Summarizers, extras, window, cx);
        let review_group = vec![
            Field::new("Reviewers")
                .help(Help::new("help-profile-reviewers", "Reviewers").child(div().child(
                    huntaway_a11y::text("Who reviews the tasks of its projects, each in a thread of its own."),
                )))
                .child(reviewer_list)
                .into_any_element(),
            Field::new("Summarizers")
                .help(Help::new("help-profile-summarizers", "Summarizers").child(div().child(
                    huntaway_a11y::text("Who summarises a task's changes once its review passes, each in a thread of its own. Give them different skills or prompts to compare which summarises best; a quick, cheap model is usually enough."),
                )))
                .child(summarizer_list)
                .into_any_element(),
            switch(
                &this,
                "merge-approval",
                self.merge_approval,
                "Approve each merge first",
                "A task moved to Ready for merge has its agent summarize what will be merged, and merges only once you approve it in its thread. Off, its agent merges without asking you first.",
                |f, v| f.merge_approval = v,
            ),
            switch(
                &this,
                "pr-approval",
                self.pr_approval,
                "Require GitHub approval before Ready for merge",
                "A task can only be moved to Ready for merge once its pull request has an approving review on GitHub.",
                |f, v| f.pr_approval = v,
            ),
        ];

        // Access.
        let mut access_group = vec![
            Field::new("Agents from other profiles")
                .help(Help::new("help-access", "Agents from other profiles").child(div().child(
                    huntaway_a11y::text("Agents in these profiles can list, read, create and change this profile's projects and tasks with their board tools. Tasks they create here run with this profile's agent configs."),
                )))
                .child(access_picker(&this, &board, name_text.trim(), &self.access))
                .into_any_element(),
        ];
        if self.placing(&board) {
            let local = board.hosts.iter().find(|h| h.local);
            let others: Vec<_> = board
                .hosts
                .iter()
                .filter(|h| !h.local && h.connected)
                .collect();
            let mut options = vec![SelectOption::new(
                "",
                format!(
                    "This host{}",
                    local.map(|h| format!(" ({})", h.name)).unwrap_or_default()
                ),
            )];
            options.extend(
                others
                    .iter()
                    .map(|h| SelectOption::new(h.id.clone(), h.name.clone())),
            );
            if !self.assistant_host.is_empty()
                && !others.iter().any(|h| h.id == self.assistant_host)
            {
                let picked = board.hosts.iter().find(|h| h.id == self.assistant_host);
                options.push(SelectOption::new(
                    self.assistant_host.clone(),
                    picked.map_or("A host that's gone".into(), |h| {
                        format!("{} (offline)", h.name)
                    }),
                ));
            }
            let this = this.clone();
            access_group.push(
                Field::new("Assistant host")
                    .help(Help::new("help-assistant-host", "Assistant host").children(help_text(&[
                        "Where the profile's assistant runs: another machine linked over SSH keeps its credentials, and its agents, off this one. That host needs a profile of the same name.",
                        "Let its agents use this board in Settings → Hosts, so it can create and message tasks here. Its routines are that host's too: those made on this one don't run while it's there.",
                    ])))
                    .child(select_box(Select::new("assistant-host", self.assistant_host.clone(), options).on_change(
                        move |v, _, cx| {
                            let _ = this.update(cx, |f, cx| {
                                f.assistant_host = v.to_string();
                                cx.notify();
                            });
                        },
                    )))
                    .into_any_element(),
            );
        }
        if editing {
            let titles = {
                let this = this.clone();
                Toggle::new(
                    "telemetry-titles",
                    self.telemetry_titles,
                    "Include task titles",
                )
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |f, cx| {
                        f.telemetry_titles = v;
                        cx.notify();
                    });
                })
            };
            access_group.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(switch(
                        &this,
                        "telemetry",
                        self.telemetry,
                        "Send this profile's tasks to telemetry",
                        "Its tasks' runs, costs, prompts, reviews and merges go to the ClickHouse set up in the host's Telemetry settings, if it has one: ids, keys, models, tools, counts and times, never prompts, messages, tool input or output, or diffs. Off, nothing about its tasks is sent.",
                        |f, v| f.telemetry = v,
                    ))
                    .when(self.telemetry, |d| d.child(titles))
                    .into_any_element(),
            );
        }

        let named = !name_text.trim().is_empty();
        let (close, submit, cancel, save) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let body = div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .children(host_field)
                .child(Field::new("Name").child(self.name.clone()))
                .child(self.tint.clone())
                .child(group("Agents", None, agents))
                .child(group("GitHub and Asana", None, github_group))
                .child(group(
                    "Review and merging",
                    Some(help_text(&[
                        "What its projects do, unless a project chooses its own in its Review and Pull requests settings.",
                    ])),
                    review_group,
                ))
                .child(group("Access", None, access_group));
        let inline = self.inline;
        let footer = modal_footer()
            .children(self.error.clone().map(error_box))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(!inline, |d| {
                        d.child(
                            Button::new("profile-cancel")
                                .ghost()
                                .label("Cancel")
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |f, cx| f.close(cx));
                                }),
                        )
                    })
                    .child(
                        Button::new("profile-save")
                            .primary()
                            .disabled(!named || self.busy)
                            .when(self.busy, |b| {
                                b.child(huntaway_widgets::loading::spinner(13., theme::fg()))
                            })
                            .label(if editing { "Save" } else { "Create profile" })
                            .on_click(move |_, _, cx| {
                                let _ = save.update(cx, |f, cx| f.submit(cx));
                            }),
                    ),
            );
        // The welcome page's form (Onboarding.tsx) is on the page, not in a dialog.
        if inline {
            return div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(body)
                .child(footer)
                .children(self.adding.clone())
                .into_any_element();
        }
        let form = Modal::new("profile-form", title, move |_, cx| {
            let _ = close.update(cx, |f, cx| f.close(cx));
        })
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(cx));
        })
        .child(body)
        .footer(footer, 20.);
        div()
            .child(form)
            .children(self.adding.clone())
            .into_any_element()
    }
}

/// Which of a host's configs a profile uses, in order, the first its default (`ConfigPicker`).
fn config_picker(
    this: &WeakEntity<ProfileForm>,
    configs: &[AgentConfig],
    value: &[String],
) -> AnyElement {
    let picked: Vec<String> = value
        .iter()
        .filter(|id| configs.iter().any(|c| &c.id == *id))
        .cloned()
        .collect();
    let mut rows: Vec<&AgentConfig> = picked
        .iter()
        .filter_map(|id| configs.iter().find(|c| &c.id == id))
        .collect();
    rows.extend(configs.iter().filter(|c| !value.contains(&c.id)));
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .children(rows.into_iter().enumerate().map(|(n, c)| {
            let i = picked.iter().position(|id| *id == c.id);
            let (this, id, picked2) = (this.clone(), c.id.clone(), picked.clone());
            let (this3, id3, picked3) = (this.clone(), c.id.clone(), picked.clone());
            div()
                .id(SharedString::from(format!("config-pick-{}", c.id)))
                .group("config-pick")
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(6.))
                .text_px(12.5)
                .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
                .child(
                    Checkbox::new(
                        SharedString::from(format!("config-check-{}", c.id)),
                        i.is_some(),
                    )
                    .on_change(move |on, _, cx| {
                        let next: Vec<String> = if on {
                            picked2.iter().cloned().chain([id.clone()]).collect()
                        } else {
                            picked2.iter().filter(|x| **x != id).cloned().collect()
                        };
                        let _ = this.update(cx, |f, cx| {
                            f.config_ids = next;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    div()
                        .when(i.is_none(), |d| d.text_color(theme::muted()))
                        .child(huntaway_a11y::text(c.name.clone())),
                )
                .children(agent_badge(c))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .mono()
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(config_dir(c)),
                )
                .when(i == Some(0) && picked.len() > 1, |d| {
                    d.child(
                        div()
                            .text_px(11.)
                            .text_color(theme::accent())
                            .child(huntaway_a11y::text("default")),
                    )
                })
                .when(i.is_some_and(|i| i > 0), |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("make-default-{}", c.id)))
                            .invisible()
                            .group_hover("config-pick", |s| s.visible())
                            .text_px(11.)
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::fg()))
                            .child(huntaway_a11y::text("Make default"))
                            .on_click(move |_, _, cx| {
                                let next: Vec<String> = [id3.clone()]
                                    .into_iter()
                                    .chain(picked3.iter().filter(|x| **x != id3).cloned())
                                    .collect();
                                let _ = this3.update(cx, |f, cx| {
                                    f.config_ids = next;
                                    cx.notify();
                                });
                            }),
                    )
                })
        }))
        .child(
            div()
                .id("new-config")
                .flex()
                .items_center()
                .gap(px(6.))
                .border_t_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(6.))
                .text_px(12.)
                .text_color(theme::faint())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::fg()))
                .child(huntaway_widgets::icon(Icon::Plus, 12., theme::faint()))
                .child("New config…")
                .on_click({
                    let this = this.clone();
                    move |_, window, cx| {
                        this.update(cx, |f, cx| f.add_config(window, cx)).ok();
                    }
                })
                .a11y(huntaway_a11y::button("New config…")),
        )
        .into_any_element()
}

/// Which other profiles' agents may use a profile's board: by name, or `*` for all (`AccessPicker`).
fn access_picker(
    this: &WeakEntity<ProfileForm>,
    board: &Board,
    own: &str,
    value: &[String],
) -> AnyElement {
    let all = value.iter().any(|v| v == "*");
    let mut names = huntaway_client::page::profile_names(board);
    for v in value {
        if !names.contains(v) {
            names.push(v.clone());
        }
    }
    names.retain(|n| n != own && n != "*");
    let row = |n: usize| {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(6.))
            .text_px(12.5)
            .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
    };
    let count = names.len();
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .children(names.iter().enumerate().map(|(i, n)| {
            let (this, name, value) = (this.clone(), n.clone(), value.to_vec());
            row(i)
                .when(all, |d| d.opacity(0.5))
                .child(
                    Checkbox::new(
                        SharedString::from(format!("access-{n}")),
                        all || value.contains(n),
                    )
                    .disabled(all)
                    .on_change(move |on, _, cx| {
                        let next: Vec<String> = if on {
                            value.iter().cloned().chain([name.clone()]).collect()
                        } else {
                            value.iter().filter(|x| **x != name).cloned().collect()
                        };
                        let _ = this.update(cx, |f, cx| {
                            f.access = next;
                            cx.notify();
                        });
                    }),
                )
                .child(huntaway_a11y::text(n.clone()))
        }))
        .child({
            let this = this.clone();
            row(count)
                .child(
                    Checkbox::new("access-all", all).on_change(move |on, _, cx| {
                        let _ = this.update(cx, |f, cx| {
                            f.access = if on { vec!["*".into()] } else { vec![] };
                            cx.notify();
                        });
                    }),
                )
                .child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                    "Every profile, including ones added later",
                )))
        })
        .into_any_element()
}
