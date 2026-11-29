//! The dialogs of Settings → Skills and MCP (R7.2): a skill's `SKILL.md` (agentTools/SkillsSection.tsx's
//! `SkillEditor`), an MCP server's form or JSON (McpSection.tsx's `McpEditor`), and a git repository to add skills
//! from (SkillSources.tsx's `SourceAdder`). Each sends its `agentTools.*` mutation and closes once it is taken; a
//! refusal stays in the dialog, above its buttons.

use gpui::{
    App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity,
    Window, div, prelude::*, px,
};
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_widgets::controls::{Button, Field, submit_keys};
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Map, Value, json};

use super::SettingsPage;
/// A field's hint with `<code>` in it, all in the hint's faint colour.
fn hint_code(parts: &[(bool, &str)]) -> gpui::AnyElement {
    div()
        .child(huntaway_a11y::styled(huntaway_widgets::text::with_code(
            parts,
            theme::faint(),
            theme::faint(),
        )))
        .into_any_element()
}

/// A new skill's `SKILL.md` (`SKILL_TEMPLATE`).
pub const SKILL_TEMPLATE: &str = "---\nname: my-skill\ndescription: What this skill does, and when Claude should use it.\n---\n\n# My skill\n\nInstructions for Claude to follow when it uses this skill.\n";

/// A one-line field, in the mono at 12px when `mono` (`font-mono text-[12px]`).
fn field(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    placeholder: &str,
    mono: bool,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut style = InputStyle::field();
        // `font-mono text-[12px]` over Input's `text-[13px]`: the 13px wins in the stylesheet's order.
        if mono {
            style.font_family = theme::MONO.into();
        }
        TextInput::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_placeholder(placeholder.to_owned())
    })
}

/// A `Textarea` of `rows` rows in the mono (`font-mono text-[12px]`, whose 12px Textarea's `text-[13px]` overrides in
/// the stylesheet's order), `spellCheck={false}`.
fn area(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    placeholder: &str,
    rows: usize,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut style = InputStyle::textarea();
        style.font_family = theme::MONO.into();
        style.min_lines = rows;
        style.max_height = Some(px(19.5 * rows as f32 + 16. + 2.));
        TextArea::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_placeholder(placeholder.to_owned())
    })
}

/// A refusal as the React page words it (`errorText`): an `Invalid`'s reason, a `Conflict`'s detail…
fn why(e: &huntaway_client::wire::CallError) -> String {
    crate::task::model::error_text(e).unwrap_or_else(|| e.to_string())
}

/// The page's dialog closed.
fn close(page: &WeakEntity<SettingsPage>, cx: &mut App) {
    let _ = page.update(cx, |p, cx| {
        p.dialog = None;
        cx.notify();
    });
}

/// Sends `method` to `host`: closes on success, else shows why in the dialog.
fn send<T: 'static>(
    client: &huntaway_client::Client,
    host: &str,
    method: &'static str,
    payload: Value,
    cx: &mut Context<T>,
    done: impl Fn(&mut T, Result<(), String>, &mut Context<T>) + 'static,
) {
    let (client, host) = (client.clone(), host.to_owned());
    cx.spawn(async move |this, cx| {
        let r = client.mutate(&host, method, payload).await;
        let _ = this.update(cx, |f, cx| {
            done(f, r.map(|_| ()).map_err(|e| why(&e)), cx);
            cx.notify();
        });
    })
    .detach();
}

/// The footer of a dialog: the error, then `left` and the Cancel and primary buttons.
fn footer(
    id: &'static str,
    error: Option<String>,
    left: Option<gpui::AnyElement>,
    primary: Button,
    cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    modal_footer().children(error.map(error_box)).child(
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .children(left)
            .child(
                Button::new(SharedString::from(format!("{id}-cancel")))
                    .ghost()
                    .label("Cancel")
                    .on_click(move |_, w, cx| cancel(w, cx)),
            )
            .child(primary),
    )
}

/// `{SUBMIT_KEYS} to …`, faint, on the footer's left.
fn keys_hint(what: &str) -> gpui::AnyElement {
    div()
        .mr_auto()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(format!("{} {what}", submit_keys())))
        .into_any_element()
}

/// Which of Skills and MCP's dialogs.
pub enum ToolDialog {
    /// A skill: the one to change, else a new one.
    Skill(Option<Value>),
    Server(Option<Value>),
    Source,
}

impl SettingsPage {
    /// Opens one of Skills and MCP's dialogs over the page, for `host`.
    pub fn open_tool_dialog(
        &mut self,
        host: String,
        which: ToolDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_scoped_tool_dialog(host, None, which, window, cx)
    }

    /// A skill's or server's dialog for `project`'s own (its Skills and MCP tab), or the host's global ones.
    pub fn open_scoped_tool_dialog(
        &mut self,
        host: String,
        project: Option<String>,
        which: ToolDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let client = self.client.clone();
        self.dialog = Some(match which {
            ToolDialog::Skill(item) => super::Dialog::Skill(cx.new(|cx| {
                let mut f = SkillForm::new(client, page, host, item.as_ref(), window, cx);
                f.project_id = project;
                f
            })),
            ToolDialog::Server(item) => super::Dialog::Server(cx.new(|cx| {
                let mut f = ServerForm::new(client, page, host, item.as_ref(), window, cx);
                f.project_id = project;
                f
            })),
            ToolDialog::Source => {
                super::Dialog::Source(cx.new(|cx| SourceForm::new(client, page, host, window, cx)))
            }
        });
        cx.notify();
    }
}

// ---- a skill ----

/// A host's global skill, new or to change (`SkillEditor`).
pub struct SkillForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    /// A project's own skill (its Skills and MCP tab), else the host's global one.
    pub project_id: Option<String>,
    /// The skill's id and name, when it's one to change.
    skill: Option<(String, String)>,
    content: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
}

impl SkillForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        skill: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = skill
            .and_then(|s| s["content"].as_str())
            .unwrap_or(SKILL_TEMPLATE)
            .to_owned();
        let content = area(window, cx, &text, "", 20);
        cx.observe(&content, |_, _, cx| cx.notify()).detach();
        content.update(cx, |i, cx| i.focus(window, cx));
        SkillForm {
            client,
            page,
            host,
            project_id: None,
            skill: skill.map(|s| {
                (
                    s["id"].as_str().unwrap_or_default().to_owned(),
                    s["name"].as_str().unwrap_or_default().to_owned(),
                )
            }),
            content,
            busy: false,
            error: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let content = self.content.read(cx).text();
        let (method, payload) = match &self.skill {
            Some((id, _)) => (
                "agentTools.updateSkill",
                json!({"project_id": self.project_id, "id": id, "skill": {"content": content}}),
            ),
            None => (
                "agentTools.addSkill",
                json!({"project_id": self.project_id, "skill": {"content": content}}),
            ),
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        send(&self.client, &self.host, method, payload, cx, |f, r, cx| {
            f.busy = false;
            match r {
                Ok(()) => close(&f.page, cx),
                Err(e) => f.error = Some(e),
            }
        });
    }
}

impl Render for SkillForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let title = match &self.skill {
            Some((_, name)) => format!("Edit {name}"),
            None => "New skill".into(),
        };
        let (page, submit, save) = (self.page.clone(), this.clone(), this.clone());
        let cancel = self.page.clone();
        Modal::new("skill-form", title, move |_, cx| close(&page, cx))
            .max_width(768.)
            .keep_on_backdrop(true)
            .on_submit(move |_, cx| {
                let _ = submit.update(cx, |f, cx| f.submit(cx));
            })
            .child(
                Field::new("SKILL.md")
                    .hint(hint_code(&[
                        (false, "The frontmatter's "),
                        (true, "name"),
                        (false, " (lowercase letters, numbers and hyphens) names the skill, and Claude reads its "),
                        (true, "description"),
                        (false, " to decide when to use it. Other frontmatter, such as "),
                        (true, "allowed-tools"),
                        (false, ", works as in any skill."),
                    ]))
                    .child(self.content.clone()),
            )
            .footer(
                footer(
                    "skill",
                    self.error.clone(),
                    Some(keys_hint("to save")),
                    Button::new("skill-save")
                        .primary()
                        .disabled(self.busy)
                        .label(if self.skill.is_some() {
                            "Save skill"
                        } else {
                            "Add skill"
                        })
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |f, cx| f.submit(cx));
                        }),
                    move |_, cx| close(&cancel, cx),
                ),
                12.,
            )
    }
}

// ---- an MCP server ----

/// The form's fields (`Form`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFields {
    pub kind: String,
    pub command: String,
    pub args: String,
    pub env: String,
    pub url: String,
    pub headers: String,
}

/// `KEY=value` (or `Name: value`) lines from an object (`toLines`).
pub fn to_lines(o: Option<&Value>, sep: &str) -> String {
    o.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| format!("{k}{sep}{}", v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// An object from `KEY=value` lines (`fromLines`): None when there are none.
pub fn from_lines(text: &str, sep: &str, what: &str) -> Result<Option<Map<String, Value>>, String> {
    let sep = sep.trim();
    let mut out = Map::new();
    for line in text.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
        let i = line.find(sep).filter(|i| *i > 0);
        let Some(i) = i else {
            return Err(format!("Each {what} line needs {sep}: {line}"));
        };
        out.insert(
            line[..i].trim().to_owned(),
            line[i + sep.len()..].trim().into(),
        );
    }
    Ok((!out.is_empty()).then_some(out))
}

/// A config's fields (`toForm`).
pub fn to_form(c: &Value) -> ServerFields {
    let s = |k: &str| c[k].as_str().unwrap_or_default().to_owned();
    let kind = match c["type"].as_str() {
        Some(t) => t.to_owned(),
        None if !s("url").is_empty() => "http".into(),
        None => "stdio".into(),
    };
    ServerFields {
        kind,
        command: s("command"),
        args: c["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
        env: to_lines(c.get("env"), "="),
        url: s("url"),
        headers: to_lines(c.get("headers"), ": "),
    }
}

/// The form's fields over `base`, so settings the form doesn't show (e.g. `timeout`) stay (`fromForm`).
pub fn from_form(f: &ServerFields, base: &Map<String, Value>) -> Result<Value, String> {
    let mut out: Map<String, Value> = base
        .iter()
        .filter(|(k, _)| {
            !["type", "command", "args", "env", "url", "headers"].contains(&k.as_str())
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if f.kind == "stdio" {
        let args: Vec<Value> = f
            .args
            .split('\n')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(Value::from)
            .collect();
        let env = if f.env.trim().is_empty() {
            None
        } else {
            from_lines(&f.env, "=", "environment")?
        };
        out.insert("type".into(), "stdio".into());
        out.insert("command".into(), f.command.trim().into());
        if !args.is_empty() {
            out.insert("args".into(), Value::Array(args));
        }
        if let Some(env) = env {
            out.insert("env".into(), Value::Object(env));
        }
    } else {
        let headers = if f.headers.trim().is_empty() {
            None
        } else {
            from_lines(&f.headers, ": ", "header")?
        };
        out.insert("type".into(), f.kind.clone().into());
        out.insert("url".into(), f.url.trim().into());
        if let Some(h) = headers {
            out.insert("headers".into(), Value::Object(h));
        }
    }
    Ok(Value::Object(out))
}

/// A config typed as JSON: an object (`parseConfig`).
pub fn parse_config(text: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(o)) => Ok(o),
        _ => Err("The config must be a JSON object".into()),
    }
}

/// A host's global MCP server, new or to change (`McpEditor`).
pub struct ServerForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    /// A project's own server, else the host's global one.
    pub project_id: Option<String>,
    server: Option<(String, String)>,
    name: Entity<TextInput>,
    kind: String,
    base: Map<String, Value>,
    command: Entity<TextInput>,
    args: Entity<TextInput>,
    env: Entity<TextInput>,
    url: Entity<TextInput>,
    headers: Entity<TextInput>,
    /// Edited as JSON: its text.
    json: Option<Entity<TextInput>>,
    busy: bool,
    error: Option<String>,
}

impl ServerForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        server: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = server
            .map(|s| s["config"].clone())
            .unwrap_or_else(|| json!({"type": "stdio"}));
        let f = to_form(&config);
        let name = field(
            window,
            cx,
            server.and_then(|s| s["name"].as_str()).unwrap_or(""),
            "github",
            true,
        );
        let mk = |window: &mut Window, cx: &mut Context<Self>, e: Entity<TextInput>| {
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            let _ = window;
            e
        };
        let name = mk(window, cx, name);
        name.update(cx, |i, cx| i.focus(window, cx));
        let command = field(window, cx, &f.command, "npx", true);
        let command = mk(window, cx, command);
        let args = area(
            window,
            cx,
            &f.args,
            "-y\n@modelcontextprotocol/server-github",
            3,
        );
        let env = area(window, cx, &f.env, "GITHUB_TOKEN=…", 3);
        let url = field(window, cx, &f.url, "https://mcp.example.com/mcp", true);
        let headers = area(window, cx, &f.headers, "Authorization: Bearer …", 3);
        ServerForm {
            client,
            page,
            host,
            project_id: None,
            server: server.map(|s| {
                (
                    s["id"].as_str().unwrap_or_default().to_owned(),
                    s["name"].as_str().unwrap_or_default().to_owned(),
                )
            }),
            name,
            kind: f.kind,
            base: server
                .and_then(|s| s["config"].as_object().cloned())
                .unwrap_or_default(),
            command,
            args,
            env,
            url,
            headers,
            json: None,
            busy: false,
            error: None,
        }
    }

    fn fields(&self, cx: &App) -> ServerFields {
        let t = |e: &Entity<TextInput>| e.read(cx).text();
        ServerFields {
            kind: self.kind.clone(),
            command: t(&self.command),
            args: t(&self.args),
            env: t(&self.env),
            url: t(&self.url),
            headers: t(&self.headers),
        }
    }

    fn config(&self, cx: &App) -> Result<Value, String> {
        match &self.json {
            Some(j) => parse_config(&j.read(cx).text()).map(Value::Object),
            None => from_form(&self.fields(cx), &self.base),
        }
    }

    fn switch_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        match self.json.take() {
            None => match from_form(&self.fields(cx), &self.base) {
                Ok(c) => {
                    let text = serde_json::to_string_pretty(&c).unwrap_or_else(|_| "{}".into());
                    let e = area(window, cx, &text, "", 12);
                    cx.observe(&e, |_, _, cx| cx.notify()).detach();
                    self.json = Some(e);
                }
                Err(e) => self.error = Some(e),
            },
            Some(j) => match parse_config(&j.read(cx).text()) {
                Ok(c) => {
                    let f = to_form(&Value::Object(c.clone()));
                    self.base = c;
                    self.kind = f.kind.clone();
                    self.command.update(cx, |i, cx| i.set_text(&f.command, cx));
                    self.args.update(cx, |i, cx| i.set_text(&f.args, cx));
                    self.env.update(cx, |i, cx| i.set_text(&f.env, cx));
                    self.url.update(cx, |i, cx| i.set_text(&f.url, cx));
                    self.headers.update(cx, |i, cx| i.set_text(&f.headers, cx));
                }
                Err(e) => {
                    self.error = Some(e);
                    self.json = Some(j);
                }
            },
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_owned();
        if self.busy || name.is_empty() {
            return;
        }
        self.error = None;
        let config = match self.config(cx) {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let body = json!({"name": name, "config": config});
        let (method, payload) = match &self.server {
            Some((id, _)) => (
                "agentTools.updateServer",
                json!({"project_id": self.project_id, "id": id, "server": body}),
            ),
            None => (
                "agentTools.addServer",
                json!({"project_id": self.project_id, "server": body}),
            ),
        };
        self.busy = true;
        cx.notify();
        send(&self.client, &self.host, method, payload, cx, |f, r, cx| {
            f.busy = false;
            match r {
                Ok(()) => close(&f.page, cx),
                Err(e) => f.error = Some(e),
            }
        });
    }
}

impl Render for ServerForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let title = match &self.server {
            Some((_, name)) => format!("Edit {name}"),
            None => "Add MCP server".into(),
        };
        let named = !self.name.read(cx).text().trim().is_empty();
        let (page, submit, save, mode) =
            (self.page.clone(), this.clone(), this.clone(), this.clone());
        let cancel = self.page.clone();
        let pick = this.clone();
        let transport = Select::new(
            "server-transport",
            self.kind.clone(),
            vec![
                SelectOption::new("stdio", "stdio"),
                SelectOption::new("http", "HTTP"),
                SelectOption::new("sse", "SSE"),
            ],
        )
        .map(super::parts::select_style)
        .on_change(move |v, _, cx| {
            let v = v.to_string();
            let _ = pick.update(cx, |f, cx| {
                f.kind = if v == "http" || v == "sse" {
                    v
                } else {
                    "stdio".into()
                };
                cx.notify();
            });
        });
        let top = div()
            .flex()
            .gap(px(12.))
            .child(
                div().flex_1().min_w_0().child(
                    Field::new("Name")
                        .hint(div().child(huntaway_a11y::text(
                            "Its tools are named mcp__<name>__<tool>.",
                        )))
                        .child(self.name.clone()),
                ),
            )
            .when(self.json.is_none(), |d| {
                d.child(
                    div()
                        .w(px(140.))
                        .flex_none()
                        .child(Field::new("Transport").child(transport)),
                )
            });
        let body = match &self.json {
            Some(j) => div().child(
                Field::new("Config")
                    .hint(hint_code(&[
                        (false, "An entry of "),
                        (true, "mcpServers"),
                        (false, ", as in "),
                        (true, ".mcp.json"),
                        (false, "."),
                    ]))
                    .child(j.clone()),
            ),
            None if self.kind == "stdio" => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    Field::new("Command")
                        .hint(div().child(huntaway_a11y::text(
                            "Run on the project's host, in the agent's working directory.",
                        )))
                        .child(self.command.clone()),
                )
                .child(
                    Field::new("Arguments")
                        .hint(div().child(huntaway_a11y::text("One per line.")))
                        .child(self.args.clone()),
                )
                .child(
                    Field::new("Environment")
                        .hint(div().child(huntaway_a11y::text("KEY=value, one per line.")))
                        .child(self.env.clone()),
                ),
            None => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(Field::new("URL").child(self.url.clone()))
                .child(
                    Field::new("Headers")
                        .hint(div().child(huntaway_a11y::text("Name: value, one per line.")))
                        .child(self.headers.clone()),
                ),
        };
        let switch = Button::new("server-mode")
            .ghost()
            .label(if self.json.is_none() {
                "Edit as JSON"
            } else {
                "Edit as form"
            })
            .on_click(move |_, window, cx| {
                let _ = mode.update(cx, |f, cx| f.switch_mode(window, cx));
            });
        Modal::new("server-form", title, move |_, cx| close(&page, cx))
            .max_width(576.)
            .keep_on_backdrop(true)
            .on_submit(move |_, cx| {
                let _ = submit.update(cx, |f, cx| f.submit(cx));
            })
            .child(div().flex().flex_col().gap(px(16.)).child(top).child(body))
            .footer(
                footer(
                    "server",
                    self.error.clone(),
                    Some(div().mr_auto().child(switch).into_any_element()),
                    Button::new("server-save")
                        .primary()
                        .disabled(self.busy || !named)
                        .label(if self.server.is_some() {
                            "Save server"
                        } else {
                            "Add server"
                        })
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |f, cx| f.submit(cx));
                        }),
                    move |_, cx| close(&cancel, cx),
                ),
                16.,
            )
    }
}

// ---- a skill source ----

/// A git repository to add skills from (`SourceAdder`).
pub struct SourceForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    url: Entity<TextInput>,
    git_ref: Entity<TextInput>,
    subdir: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
}

impl SourceForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = field(window, cx, "", "danyuchn/asd-ste100-skill", false);
        let git_ref = field(window, cx, "", "main", false);
        let subdir = field(window, cx, "", "skills/en", false);
        for e in [&url, &git_ref, &subdir] {
            cx.observe(e, |_, _, cx| cx.notify()).detach();
        }
        url.update(cx, |i, cx| i.focus(window, cx));
        SourceForm {
            client,
            page,
            host,
            url,
            git_ref,
            subdir,
            busy: false,
            error: None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = |e: &Entity<TextInput>| e.read(cx).text().trim().to_owned();
        let (url, git_ref, subdir) = (t(&self.url), t(&self.git_ref), t(&self.subdir));
        if url.is_empty() || self.busy {
            return;
        }
        let mut payload = Map::new();
        payload.insert("url".into(), url.into());
        if !git_ref.is_empty() {
            payload.insert("ref".into(), git_ref.into());
        }
        if !subdir.is_empty() {
            payload.insert("subdir".into(), subdir.into());
        }
        self.busy = true;
        self.error = None;
        for e in [&self.url, &self.git_ref, &self.subdir] {
            e.update(cx, |i, cx| i.set_disabled(true, window, cx));
        }
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = client
                .mutate(&host, "agentTools.addSource", Value::Object(payload))
                .await;
            let _ = this.update_in(cx, |f, window, cx| {
                f.busy = false;
                for e in [&f.url, &f.git_ref, &f.subdir] {
                    e.update(cx, |i, cx| i.set_disabled(false, window, cx));
                }
                match r {
                    Ok(_) => close(&f.page, cx),
                    Err(e) => f.error = Some(why(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SourceForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let has_url = !self.url.read(cx).text().trim().is_empty();
        let busy = self.busy;
        let (page, submit, add) = (self.page.clone(), this.clone(), this.clone());
        let cancel = self.page.clone();
        Modal::new("source-form", "Add skills from a git repository", move |_, cx| {
            if !busy {
                close(&page, cx)
            }
        })
        .max_width(576.)
        .on_submit(move |window, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(window, cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    Field::new("Repository")
                        .hint(hint_code(&[
                            (false, "A git URL, or "),
                            (true, "owner/repo"),
                            (false, " for GitHub, as in "),
                            (true, "npx skills add"),
                            (false, ". It's cloned on this host with its git setup, so a private repository needs credentials there. Every folder with a "),
                            (true, "SKILL.md"),
                            (false, " in it becomes a skill, off until you switch it on. Skills are instructions (and scripts) your agents follow, so only add repositories you trust."),
                        ]))
                        .child(self.url.clone()),
                )
                .child(
                    Field::new("Branch or tag (optional)")
                        .hint(div().child(huntaway_a11y::text("The repository's default branch if left empty.")))
                        .child(self.git_ref.clone()),
                )
                .child(
                    Field::new("Subfolder (optional)")
                        .hint(div().child(
                            huntaway_a11y::text("Only the skills in this folder of the repository, for one that has several sets, such as a language each. The whole repository if left empty."),
                        ))
                        .child(self.subdir.clone()),
                ),
        )
        .footer(
            footer(
                "source",
                self.error.clone(),
                Some(if busy {
                    div()
                        .mr_auto()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Cloning…"))
                        .into_any_element()
                } else {
                    keys_hint("to add")
                }),
                Button::new("source-add")
                    .primary()
                    .disabled(busy || !has_url)
                    .label(if busy { "Adding…" } else { "Add skills" })
                    .on_click(move |_, window, cx| {
                        let _ = add.update(cx, |f, cx| f.submit(window, cx));
                    }),
                move |_, cx| {
                    if !busy {
                        close(&cancel, cx)
                    }
                },
            ),
            12.,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_form_keeps_what_it_doesnt_show() {
        let c = json!({"type": "stdio", "command": "npx", "args": ["-y", "pkg"], "env": {"B": "2", "A": "1"}, "timeout": 5});
        let f = to_form(&c);
        assert_eq!(f.kind, "stdio");
        assert_eq!(f.args, "-y\npkg");
        assert_eq!(f.env, "B=2\nA=1");
        let base = c.as_object().unwrap().clone();
        assert_eq!(
            from_form(&f, &base).unwrap(),
            json!({"timeout": 5, "type": "stdio", "command": "npx", "args": ["-y", "pkg"], "env": {"B": "2", "A": "1"}})
        );
        let http = ServerFields {
            kind: "http".into(),
            url: " https://x ".into(),
            headers: "Authorization: Bearer t".into(),
            ..f
        };
        assert_eq!(
            from_form(&http, &Map::new()).unwrap(),
            json!({"type": "http", "url": "https://x", "headers": {"Authorization": "Bearer t"}})
        );
        assert_eq!(to_form(&json!({"url": "u"})).kind, "http");
    }

    #[test]
    fn lines_need_their_separator() {
        assert_eq!(
            from_lines("A=1\n\n B = 2 ", "=", "environment").unwrap(),
            Some(json!({"A": "1", "B": "2"}).as_object().unwrap().clone())
        );
        assert_eq!(
            from_lines("nope", "=", "environment"),
            Err("Each environment line needs =: nope".into())
        );
        assert_eq!(
            from_lines("=x", "=", "environment").unwrap_err(),
            "Each environment line needs =: =x"
        );
        assert_eq!(
            parse_config("[1]").unwrap_err(),
            "The config must be a JSON object"
        );
        assert!(parse_config("{\"a\": 1}").is_ok());
    }
}
