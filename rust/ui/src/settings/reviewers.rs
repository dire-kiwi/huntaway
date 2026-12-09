//! A project's or a profile's reviewers and summarizers (task/Reviewers.tsx's `ReviewerList`, `SummarizerList`,
//! HE-141): each one's agent config, model and effort; a reviewer's own instructions and skills (`ReviewerOptions`); a
//! summarizer's name, skills and prompt. They edit the `reviewers` or `summarizers` of the form they're in
//! ([`ReviewerForm`]) as they change, saved with it. Rows keep their fields (a skills list being typed can end in a
//! comma) as others come and go.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::query::QueryOptions;
use huntaway_editor::{InputEvent, InputStyle, Submit, TextArea, TextInput};
use huntaway_protocol::domain::{Agent, AgentConfig};
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use super::SettingsPage;
use super::parts::small_select_style;
use crate::harnesses::{self, AgentModel};

/// The most reviewers, and summarizers (the host's limit).
const MAX_ROWS: usize = 6;

/// What a change does to a row: its next value, or none to remove it.
type RowChange = Box<dyn FnOnce(&Value) -> Option<Value>>;

/// The rows' ids by list (`useRowIds`), the instructions a reviewer gets without its own, and which rows have their
/// options, prompt or typed model open.
#[derive(Default)]
struct Rows {
    ids: HashMap<String, (Vec<u64>, u64)>,
    inherited: HashMap<String, String>,
    open: HashSet<String>,
    typing: HashSet<String>,
}

thread_local! {
    static ROWS: RefCell<Rows> = RefCell::new(Rows::default());
}

/// Ids for `n` rows of list `key`: one added at the end gets a new one.
fn row_ids(key: &str, n: usize) -> Vec<u64> {
    ROWS.with(|r| {
        let mut r = r.borrow_mut();
        let (ids, next) = r
            .ids
            .entry(key.to_owned())
            .or_insert_with(|| ((0..n as u64).collect(), n as u64));
        if ids.len() < n {
            let added = (n - ids.len()) as u64;
            ids.extend(*next..*next + added);
            *next += added;
        }
        ids.truncate(n);
        ids.clone()
    })
}

fn removed(key: &str, i: usize) {
    ROWS.with(|r| {
        if let Some((ids, _)) = r.borrow_mut().ids.get_mut(key)
            && i < ids.len()
        {
            ids.remove(i);
        }
    });
}

/// A row of a list for as long as it's there, whichever rows above it go: a field outlives its row's place in the list.
#[derive(Clone)]
pub(super) struct Row {
    host: String,
    scope: String,
    kind: Kind,
    id: u64,
}

impl Row {
    fn list(&self) -> String {
        format!("{}:{}", self.scope, self.kind.field())
    }

    /// What the row's fields and open parts are kept under.
    fn key(&self) -> String {
        format!("{}:{}", self.list(), self.id)
    }

    /// Where it is in the list now.
    fn place(&self) -> Option<usize> {
        ROWS.with(|r| {
            let r = r.borrow();
            let (ids, _) = r.ids.get(&self.list())?;
            ids.iter().position(|id| *id == self.id)
        })
    }
}

fn is_open(k: &str) -> bool {
    ROWS.with(|r| r.borrow().open.contains(k))
}

fn toggle(k: &str) {
    ROWS.with(|r| {
        let mut r = r.borrow_mut();
        if !r.open.remove(k) {
            r.open.insert(k.to_owned());
        }
    });
}

fn typing(k: &str) -> bool {
    ROWS.with(|r| r.borrow().typing.contains(k))
}

fn set_typing(k: &str, on: bool) {
    ROWS.with(|r| {
        let mut r = r.borrow_mut();
        if on {
            r.typing.insert(k.to_owned());
        } else {
            r.typing.remove(k);
        }
    });
}

/// Skill names as typed, separated by commas or spaces, with the `/` or `$` they're called with taken off
/// (`parseSkills`).
pub fn parse_skills(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for k in text.split(|c: char| c.is_whitespace() || c == ',') {
        let k = k.trim_start_matches(['/', '$']);
        if !k.is_empty() && !out.iter().any(|x| x == k) {
            out.push(k.to_owned());
        }
    }
    out
}

/// The board's skills offered for the word at the caret of a skills field (the React field's `<datalist>`): those it
/// starts, that the field doesn't list yet.
fn skill_source(skills: Vec<String>) -> huntaway_editor::completion::CompletionSource {
    Box::new(move |text, caret| {
        let before = text.get(..caret)?;
        let start = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace() || *c == ',')
            .map_or(0, |(i, c)| i + c.len_utf8());
        let typed = before[start..].trim_start_matches(['/', '$']);
        let listed = parse_skills(text);
        let items: Vec<huntaway_editor::completion::CompletionItem> = skills
            .iter()
            .filter(|k| k.starts_with(typed) && !listed.contains(k))
            .map(|k| huntaway_editor::completion::CompletionItem::new(k.clone(), "", k.clone()))
            .collect();
        (!items.is_empty()).then(|| huntaway_editor::completion::Completions {
            range: start..caret,
            items,
            title: None,
            width: px(224.),
            caret: None,
            below_line: false,
            name: None,
            enter_breaks: false,
        })
    })
}

/// The task's config with the default model and effort (`DEFAULT_REVIEWER`).
pub fn default_reviewer() -> Value {
    json!({ "claude_config_id": null, "model": null, "effort": null })
}

/// `r` with `key` set to `v`, or without it for none (`withField`).
fn with_field(r: &Value, key: &str, v: Option<Value>) -> Value {
    let mut m: Map<String, Value> = r.as_object().cloned().unwrap_or_default();
    match v {
        Some(v) => {
            m.insert(key.to_owned(), v);
        }
        None => {
            m.remove(key);
        }
    }
    Value::Object(m)
}

fn text_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// What a reviewer's instructions are without its own (`ReviewerExtras`): the board's skills to pick from, and the
/// instructions it gets otherwise.
#[derive(Clone)]
pub struct Extras {
    pub skills: Vec<String>,
    pub inherited: String,
}

/// Which of the lists, and how its rows read.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Reviewers,
    Summarizers,
}

impl Kind {
    fn field(self) -> &'static str {
        match self {
            Kind::Reviewers => "reviewers",
            Kind::Summarizers => "summarizers",
        }
    }
}

/// What a profile's reviewers are given their own of (`useReviewerExtras` without a project): the board's skills that
/// are on (`agentTools.get`), and the host's default instructions (`host.defaultPrompts`). None while they're read.
pub fn board_extras(tools: Option<&Value>, defaults: Option<&Value>) -> Option<Extras> {
    let mut skills: Vec<String> = tools?["skills"]
        .as_array()?
        .iter()
        .filter(|x| x["enabled"] == true)
        .filter_map(|x| text_of(x, "name"))
        .collect();
    skills.sort();
    skills.dedup();
    Some(Extras {
        skills,
        inherited: text_of(defaults?, "review_prompt").unwrap_or_default(),
    })
}

impl ReviewerForm for SettingsPage {
    /// The project's list as the form has it now: its edit, else the project's own.
    fn list_now(&self, host: &str, project_id: &str, field: &str) -> Vec<Value> {
        if let Some(v) = self.local.project.edits.get(field) {
            return v.as_array().cloned().unwrap_or_default();
        }
        self.client.board().with(|b| {
            b.projects
                .iter()
                .find(|p| &*p.host_id == host && p.id == project_id)
                .and_then(|p| serde_json::to_value(&*p.item).ok())
                .and_then(|v| v.get(field).and_then(Value::as_array).cloned())
                .unwrap_or_default()
        })
    }

    fn set_list(&mut self, field: &'static str, list: Vec<Value>, cx: &mut Context<Self>) {
        self.local
            .project
            .edits
            .insert(field.into(), Value::Array(list));
        self.local.project.saved = false;
        cx.notify();
    }

    fn row_inputs(&mut self) -> &mut HashMap<String, Entity<TextInput>> {
        &mut self.inputs
    }

    fn read(
        &mut self,
        host: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.query(host, method, payload, QueryOptions::default(), cx)
            .value
            .and_then(Result::ok)
    }

    fn board_client(&self) -> &huntaway_client::Client {
        &self.client
    }
}

/// A form with reviewers and summarizers in it: the project settings' Review section, a profile's form. `scope` is what
/// its rows' fields are kept under: the project's id, or a name of the profile form's own.
pub(super) trait ReviewerForm: gpui::Render + Sized + 'static {
    /// The list as the form has it now (empty for the default one).
    fn list_now(&self, host: &str, scope: &str, field: &str) -> Vec<Value>;
    fn set_list(&mut self, field: &'static str, list: Vec<Value>, cx: &mut Context<Self>);
    fn row_inputs(&mut self) -> &mut HashMap<String, Entity<TextInput>>;
    /// What `method` on `host` answered, read while the form asks for it.
    fn read(
        &mut self,
        host: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Option<Value>;
    fn board_client(&self) -> &huntaway_client::Client;

    /// Changes a row of the list (removes it, for none).
    fn change_row(
        &mut self,
        row: &Row,
        f: impl FnOnce(&Value) -> Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let field = row.kind.field();
        let mut list = self.list_now(&row.host, &row.scope, field);
        if list.is_empty() {
            list.push(default_reviewer());
        }
        let Some(i) = row.place().filter(|i| *i < list.len()) else {
            return;
        };
        match f(&list[i]) {
            Some(r) => list[i] = r,
            None => {
                removed(&row.list(), i);
                list.remove(i);
            }
        }
        self.set_list(field, list, cx);
    }

    /// A row's field `name`: following the value unless it's being typed (`follows` says whether what it holds already
    /// says the value), and changing the row as it's typed in: `set` is the reviewer with the text in it.
    #[allow(clippy::too_many_arguments)]
    fn row_input(
        &mut self,
        row: &Row,
        name: &str,
        value: &str,
        follows: impl Fn(&str) -> bool,
        build: impl FnOnce(TextInput) -> TextInput,
        area: bool,
        set: impl Fn(&Value, &str) -> Value + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let key = format!("{}:{name}", row.key());
        if let Some(e) = self.row_inputs().get(&key).cloned() {
            if !follows(&e.read(cx).text()) {
                e.update(cx, |i, cx| i.follow(value, cx));
            }
            return e;
        }
        let v = value.to_owned();
        let e = cx.new(|cx| {
            let mut style = if area {
                InputStyle::textarea()
            } else {
                InputStyle::field()
            };
            // As `Input` and `Textarea` are: the classes the React rows add (`h-7 text-[12.5px]`) lose to their own.
            if area {
                style.min_lines = 4;
            }
            let base = if area {
                TextArea::new(window, cx)
            } else {
                TextInput::new(window, cx)
            };
            let mut input = build(base.with_style(style).with_text(&v));
            input.select(huntaway_editor::Selection::caret(0), cx);
            input
        });
        let row = row.clone();
        cx.subscribe(&e, move |p: &mut Self, input, ev: &InputEvent, cx| {
            if *ev == InputEvent::Changed {
                let text = input.read(cx).text();
                p.change_row(&row, |r| Some(set(r, &text)), cx);
            }
        })
        .detach();
        self.row_inputs().insert(key, e.clone());
        e
    }

    /// `ReviewerList` or `SummarizerList` (`scope`'s, as `form` has it).
    #[allow(clippy::too_many_arguments)]
    fn reviewer_list(
        &mut self,
        host: &str,
        scope: &str,
        kind: Kind,
        form: &Value,
        configs: &[AgentConfig],
        inherited_model: Option<String>,
        extras: Option<Extras>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = kind.field();
        let mut list: Vec<Value> = form[field].as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            list.push(default_reviewer());
        }
        let list_key = format!("{scope}:{field}");
        let ids = row_ids(&list_key, list.len());
        let removable = list.len() > 1;
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(if kind == Kind::Summarizers { 10. } else { 8. }));
        for (r, id) in list.iter().zip(&ids) {
            let at = Row {
                host: host.to_owned(),
                scope: scope.to_owned(),
                kind,
                id: *id,
            };
            let row = self.reviewer_row(
                &at,
                r,
                configs,
                inherited_model.clone(),
                if kind == Kind::Reviewers {
                    extras.clone()
                } else {
                    None
                },
                removable,
                window,
                cx,
            );
            let row = match kind {
                Kind::Reviewers => row,
                Kind::Summarizers => {
                    let offered = extras
                        .as_ref()
                        .map(|x| x.skills.clone())
                        .unwrap_or_default();
                    self.summarizer_row(&at, r, row, offered, window, cx)
                }
            };
            col = col.child(row);
        }
        if list.len() < MAX_ROWS {
            let this = cx.entity().downgrade();
            let (host, pid) = (host.to_owned(), scope.to_owned());
            col = col.child(
                div().flex().child(
                    Button::new(SharedString::from(format!("add-{field}")))
                        .small()
                        .ghost()
                        .icon(Icon::Plus, 12.)
                        .label(match kind {
                            Kind::Reviewers => "Add reviewer",
                            Kind::Summarizers => "Add summarizer",
                        })
                        .on_click(move |_, _, cx| {
                            let (host, pid) = (host.clone(), pid.clone());
                            this.update(cx, |p, cx| {
                                let mut list = p.list_now(&host, &pid, field);
                                if list.is_empty() {
                                    list.push(default_reviewer());
                                }
                                list.push(default_reviewer());
                                p.set_list(field, list, cx);
                            })
                            .ok();
                        }),
                ),
            );
        }
        col.into_any_element()
    }

    /// `ReviewerRow`: its agent config, model and effort, and with `extras` its own instructions and skills.
    #[allow(clippy::too_many_arguments)]
    fn reviewer_row(
        &mut self,
        row: &Row,
        r: &Value,
        configs: &[AgentConfig],
        inherited_model: Option<String>,
        extras: Option<Extras>,
        removable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let (host, row_key) = (row.host.as_str(), &row.key());
        let config_id = text_of(r, "claude_config_id");
        let config = config_id
            .as_ref()
            .and_then(|id| configs.iter().find(|c| &c.id == id));
        let agent = config.map(|c| c.agent);
        // A Codex or ACP config's own models.
        let models: Option<Vec<AgentModel>> = config
            .filter(|c| harnesses::lists_models(c.agent))
            .map(|c| c.id.clone())
            .and_then(|id| self.read(host, "configs.models", json!({ "id": id }), cx))
            .map(|v| AgentModel::list(&v));
        let (default_model, default_effort) = self.board_client().board().with(|b| {
            let s = b.host_settings.get(host);
            (
                s.and_then(|s| s.default_model.clone()),
                s.and_then(|s| s.default_effort.as_ref())
                    .and_then(|e| serde_json::to_value(e).ok())
                    .and_then(|v| v.as_str().map(str::to_owned)),
            )
        });
        let inherited_model =
            harnesses::inherited_model(agent, models.as_deref(), &[inherited_model, default_model]);
        let model = text_of(r, "model").unwrap_or_default();
        let effort = text_of(r, "effort").unwrap_or_default();
        let change = {
            let (this, row) = (this.clone(), row.clone());
            move |f: RowChange, cx: &mut gpui::App| {
                this.update(cx, |p, cx| p.change_row(&row, f, cx)).ok();
            }
        };

        // The agent config.
        let mut config_options = vec![SelectOption::new("", "The task's config")];
        for c in configs {
            config_options.push(SelectOption::new(
                c.id.clone(),
                format!("{}{}", c.name, super::configs::agent_suffix(c)),
            ));
        }
        if let Some(id) = &config_id
            && config.is_none()
        {
            config_options.push(SelectOption::new(
                id.clone(),
                "Deleted config (uses the task's)",
            ));
        }
        let ch = change.clone();
        let config_select = Select::new(
            SharedString::from(format!("{row_key}:config")),
            config_id.clone().unwrap_or_default(),
            config_options,
        )
        .title("Agent config")
        .map(small_select_style)
        .on_change(move |v, _, cx| {
            let v = v.to_string();
            ch(
                Box::new(move |r| {
                    let mut r = r.clone();
                    r["claude_config_id"] = if v.is_empty() { Value::Null } else { json!(v) };
                    r["model"] = Value::Null;
                    r["effort"] = Value::Null;
                    Some(r)
                }),
                cx,
            )
        });

        // The model (`ModelPicker`): the default, Claude's aliases or the config's models, or one typed.
        let model_key = format!("{row_key}:model");
        let model_el: AnyElement = if typing(&model_key) {
            let fresh = !self.row_inputs().contains_key(&model_key);
            let want = model.clone();
            let input = self.row_input(
                row,
                "model",
                &model,
                move |t| t.trim() == want,
                |i| {
                    i.with_label("Model")
                        .with_placeholder(match config.map(|c| c.agent) {
                            Some(Agent::Codex) => "model id, e.g. gpt-6.1-sol",
                            Some(Agent::Acp) => "model id, as the agent lists it",
                            _ => "model id, e.g. claude-opus-5-5",
                        })
                },
                false,
                |r, text| {
                    let t = text.trim();
                    let mut r = r.clone();
                    r["model"] = if t.is_empty() { Value::Null } else { json!(t) };
                    r
                },
                window,
                cx,
            );
            // Typed in until it's left, or Enter. Told by the field, not `on_blur`: a notify as the frame is drawn draws
            // no other.
            if fresh {
                input.update(cx, |i, cx| i.focus(window, cx));
                let mk = model_key.clone();
                cx.subscribe_in(
                    &input,
                    window,
                    move |_, _, e: &InputEvent, window, cx| match e {
                        InputEvent::Submit(Submit::Enter) => window.blur(cx),
                        InputEvent::Blurred => {
                            set_typing(&mk, false);
                            cx.notify();
                        }
                        _ => {}
                    },
                )
                .detach();
            }
            div().w(px(208.)).child(input).into_any_element()
        } else {
            let mut options = vec![SelectOption::new(
                "",
                match &inherited_model {
                    Some(m) => format!("Default model ({m})"),
                    None => "Default model".into(),
                },
            )];
            options.extend(
                harnesses::model_options(agent.unwrap_or(Agent::Claude), models.as_deref())
                    .into_iter()
                    .map(|(id, label)| SelectOption::new(id, label)),
            );
            if !model.is_empty() && !options.iter().any(|o| o.value.as_ref() == model) {
                options.push(SelectOption::new(model.clone(), model.clone()));
            }
            options.push(SelectOption::new("__custom", "Specific model…"));
            let ch = change.clone();
            let (mk, this2) = (model_key.clone(), this.clone());
            Select::new(
                SharedString::from(model_key.clone()),
                model.clone(),
                options,
            )
            .title("Model")
            .map(small_select_style)
            .on_change(move |v, window, cx| {
                if v.as_ref() == "__custom" {
                    set_typing(&mk, true);
                    let mk = mk.clone();
                    this2
                        .update(cx, |p, cx| {
                            if let Some(e) = p.row_inputs().get(&mk).cloned() {
                                e.update(cx, |i, cx| i.focus(window, cx));
                            }
                            cx.notify();
                        })
                        .ok();
                    return;
                }
                let v = v.to_string();
                ch(
                    Box::new(move |r| {
                        let mut r = r.clone();
                        r["model"] = if v.is_empty() { Value::Null } else { json!(v) };
                        Some(r)
                    }),
                    cx,
                )
            })
            .into_any_element()
        };

        // The effort: Claude's, or those the config's model takes.
        let efforts = harnesses::effort_options(agent, models.as_deref(), &model);
        let mut effort_options = vec![SelectOption::new(
            "",
            default_effort.map_or("Default effort".to_string(), |e| {
                format!("Default effort ({e})")
            }),
        )];
        for e in &efforts {
            effort_options.push(SelectOption::new(e.clone(), format!("{e} effort")));
        }
        if !effort.is_empty() && !efforts.contains(&effort) {
            effort_options.push(SelectOption::new(
                effort.clone(),
                format!("{effort} effort"),
            ));
        }
        let ch = change.clone();
        let effort_select = Select::new(
            SharedString::from(format!("{row_key}:effort")),
            effort.clone(),
            effort_options,
        )
        .title("Effort")
        .map(small_select_style)
        .on_change(move |v, _, cx| {
            let v = v.to_string();
            ch(
                Box::new(move |r| {
                    let mut r = r.clone();
                    r["effort"] = if v.is_empty() { Value::Null } else { json!(v) };
                    Some(r)
                }),
                cx,
            )
        });

        let prompt = text_of(r, "prompt").filter(|p| !p.trim().is_empty());
        let skills: Vec<String> = r
            .get("skills")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let custom = prompt.is_some() || !skills.is_empty();
        let open_key = format!("{row_key}:options");
        let open = is_open(&open_key);
        let mut line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(config_select)
            .child(model_el)
            .child(effort_select);
        if extras.is_some() {
            let (k, this) = (open_key.clone(), this.clone());
            let color: gpui::Hsla = if custom {
                theme::accent().into()
            } else {
                theme::muted().into()
            };
            let mut node = Node::new(Role::Button).expanded(open);
            if custom {
                node = node.title("It has instructions or skills of its own");
            }
            line = line.child(
                div()
                    .id(SharedString::from(format!("{row_key}:toggle")))
                    .flex()
                    .h(px(28.))
                    .items_center()
                    .gap(px(2.))
                    .rounded(px(6.))
                    .px(px(6.))
                    .text_px(12.5)
                    .text_color(color)
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::fg()))
                    .on_click(move |_, _, cx| {
                        toggle(&k);
                        this.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .child(icon(
                        if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        13.,
                        color,
                    ))
                    .child("Instructions and skills")
                    .a11y(node.text("Instructions and skills")),
            );
        }
        if removable {
            let ch = change.clone();
            line = line.child(
                IconButton::new(
                    SharedString::from(format!("{row_key}:remove")),
                    Icon::Trash2,
                    13.,
                )
                .title("Remove this reviewer")
                .on_click(move |_, _, cx| ch(Box::new(|_| None), cx)),
            );
        }
        let mut body = div().flex().flex_col().gap(px(6.)).child(line);
        if let (Some(x), true) = (extras, open) {
            body = body.child(self.reviewer_options(row, r, &x, window, cx));
        }
        body.into_any_element()
    }

    /// `ReviewerOptions`: its own instructions, and the skills it uses.
    fn reviewer_options(
        &mut self,
        row: &Row,
        r: &Value,
        extras: &Extras,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt = text_of(r, "prompt");
        let own = prompt.as_ref().is_some_and(|p| !p.trim().is_empty());
        let shown = prompt.clone().unwrap_or_else(|| extras.inherited.clone());
        let list = row.list();
        ROWS.with(|x| {
            let inherited = extras.inherited.clone();
            x.borrow_mut().inherited.insert(list.clone(), inherited)
        });
        let want = shown.clone();
        let prompt_input = self.row_input(
            row,
            "prompt",
            &shown,
            move |t| t == want,
            |i| i.with_label("What it looks for"),
            true,
            move |r, text| {
                // The default as it is now, which can have changed since the field was made.
                let own = ROWS
                    .with(|x| x.borrow().inherited.get(&list).map(String::as_str) != Some(text));
                with_field(r, "prompt", own.then(|| json!(text)))
            },
            window,
            cx,
        );
        let skills: Vec<String> = r
            .get("skills")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let joined = skills.join(",");
        let offered = extras.skills.clone();
        let skills_input = self.row_input(
            row,
            "skills",
            &skills.join(", "),
            move |t| parse_skills(t).join(",") == joined,
            |i| {
                i.with_label("Skills it uses")
                    .with_title("Skills it uses while it reviews, separated by commas")
                    .with_placeholder("e.g. security-review, code-review")
                    .with_completions(skill_source(offered))
            },
            false,
            |r, text| with_field(r, "skills", Some(json!(parse_skills(text)))),
            window,
            cx,
        );
        let (this, at) = (cx.entity().downgrade(), row.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .p(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_tw_xs().medium().text_color(theme::muted()).child(huntaway_a11y::text("What it looks for")))
                            .child(
                                div()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(if own { "Its own" } else { "The default" })),
                            )
                            .when(own, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("{}:reset", row.key())))
                                        .ml_auto()
                                        .text_px(12.)
                                        .text_color(theme::muted())
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(theme::fg()))
                                        .on_click(move |_, _, cx| {
                                            this.update(cx, |p, cx| {
                                                p.change_row(&at, |r| Some(with_field(r, "prompt", None)), cx)
                                            })
                                            .ok();
                                        })
                                        .child("Reset to default")
                                        .a11y(huntaway_a11y::button("Reset to default")),
                                )
                            }),
                    )
                    // Inline, so its line's descent is under it, as in Chromium.
                    .child(div().pb(px(6.)).child(prompt_input)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_tw_xs().medium().text_color(theme::muted()).child(huntaway_a11y::text("Skills it uses")))
                    .child(skills_input)
                    .child(div().text_tw_xs().text_color(theme::faint()).child(huntaway_a11y::text(
                        "The board's skills among them are on in its thread, whether or not they are for the project. Its own change from the next review.",
                    ))),
            )
            .into_any_element()
    }

    /// `SummarizerRow`: the reviewer's row, a name, the skills it uses and a prompt of its own.
    #[allow(clippy::too_many_arguments)]
    fn summarizer_row(
        &mut self,
        row: &Row,
        r: &Value,
        reviewer: AnyElement,
        offered: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_key = row.key();
        let name = text_of(r, "name").unwrap_or_default();
        let want = name.clone();
        let name_input = self.row_input(
            row,
            "name",
            &name,
            move |t| t == want,
            |i| {
                i.with_placeholder("Name")
                    .with_title("What to call this summarizer where its summary is shown")
            },
            false,
            |r, text| with_field(r, "name", (!text.is_empty()).then(|| json!(text))),
            window,
            cx,
        );
        let skills: Vec<String> = r
            .get("skills")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let joined = skills.join(",");
        let skills_input = self.row_input(
            row,
            "skills",
            &skills.join(", "),
            move |t| parse_skills(t).join(",") == joined,
            |i| {
                i.with_placeholder("Skills to use, e.g. tldr, changelog")
                    .with_title("Skills it uses while writing the summary, separated by commas")
                    .with_completions(skill_source(offered))
            },
            false,
            |r, text| with_field(r, "skills", Some(json!(parse_skills(text)))),
            window,
            cx,
        );
        let prompt = text_of(r, "prompt");
        let open_key = format!("{row_key}:prompt-open");
        if prompt.is_some() && !ROWS.with(|x| x.borrow().open.contains(&format!("{open_key}:seen")))
        {
            // Open from the start when it has one (`useState(!!value.prompt)`).
            ROWS.with(|x| {
                let mut x = x.borrow_mut();
                x.open.insert(format!("{open_key}:seen"));
                x.open.insert(open_key.clone());
            });
        }
        ROWS.with(|x| x.borrow_mut().open.insert(format!("{open_key}:seen")));
        let open = is_open(&open_key);
        let this = cx.entity().downgrade();
        let k = open_key.clone();
        let mut el = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .p(px(8.))
            .child(reviewer)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(160.)).child(name_input))
                    .child(div().min_w(px(192.)).flex_1().child(skills_input))
                    .child(
                        Button::new(SharedString::from(format!("{row_key}:prompt-toggle")))
                            .small()
                            .ghost()
                            .label(if open {
                                "Hide prompt"
                            } else if prompt.is_some() {
                                "Prompt"
                            } else {
                                "Add a prompt"
                            })
                            .on_click(move |_, _, cx| {
                                toggle(&k);
                                this.update(cx, |_, cx| cx.notify()).ok();
                            }),
                    ),
            );
        if open {
            let p = prompt.clone().unwrap_or_default();
            let want = p.clone();
            let input = self.row_input(
                row,
                "summary-prompt",
                &p,
                move |t| t == want,
                |i| i.with_placeholder("How to write the summary. Replaces the board's instructions (what to cover, how long, its format); the board still asks it to end with only the summary."),
                true,
                |r, text| with_field(r, "prompt", (!text.is_empty()).then(|| json!(text))),
                window,
                cx,
            );
            el = el.child(div().pb(px(6.)).child(input));
        }
        el.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_are_read_as_typed() {
        assert_eq!(
            parse_skills("audit, /security-review"),
            ["audit", "security-review"]
        );
        assert_eq!(parse_skills("a, "), ["a"]);
        assert_eq!(parse_skills(" $x  x,y"), ["x", "y"]);
    }

    #[test]
    fn a_skill_is_offered_after_any_space() {
        let source = skill_source(vec!["audit".into(), "review".into()]);
        // A space wider than a byte: an ideographic one, and one that doesn't break.
        for text in ["review,au", "review\u{3000}au", "review\u{a0}/au"] {
            let found = source(text, text.len()).expect("the skill");
            assert_eq!(found.items.len(), 1, "{text}");
            assert!(text[found.range.clone()].ends_with("au"), "{text}");
        }
    }
}
