//! The "Reads as" row (newTask/ReadsAs.tsx): what the tokens (or the options last picked) make of the task, each a chip.

use std::rc::Rc;

use gpui::{
    AnyElement, Div, FontWeight, IntoElement, ParentElement, SharedString, Stateful, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_protocol::domain::Agent;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon, tooltip};

use super::{Facts, LABELS, NewTask, SCRATCH_HINT, TASK_HINT};
use crate::tokens::{STYLE_PREFIX, Token};

type Remove = Rc<dyn Fn(&mut NewTask, &mut gpui::Context<NewTask>)>;

/// A value of the row (`ReadsChip`): one a token set has an × that takes the token out; a dashed one is the default.
struct Chip {
    icon: Option<Icon>,
    label: String,
    title: Option<String>,
    remove: Option<(String, Remove)>,
    dashed: bool,
}

impl Chip {
    fn new(icon: Icon, label: impl Into<String>) -> Self {
        Self {
            icon: Some(icon),
            label: label.into(),
            title: None,
            remove: None,
            dashed: false,
        }
    }

    fn default(label: impl Into<String>) -> Self {
        Self {
            icon: None,
            label: label.into(),
            title: None,
            remove: None,
            dashed: true,
        }
    }

    fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    fn remove(
        mut self,
        title: impl Into<String>,
        f: impl Fn(&mut NewTask, &mut gpui::Context<NewTask>) + 'static,
    ) -> Self {
        self.remove = Some((title.into(), Rc::new(f)));
        self
    }

    /// Its × takes out the tokens `which` picks, if any are set (`set`).
    fn takes_out(
        self,
        set: bool,
        title: impl Into<String>,
        which: impl Fn(&Token) -> bool + 'static,
    ) -> Self {
        if !set {
            return self;
        }
        self.remove(title, move |d, cx| d.untoken(&which, cx))
    }

    fn render(self, i: usize, this: &WeakEntity<NewTask>, window: &Window) -> Stateful<Div> {
        let node = Node::new(Role::Generic);
        let node = match &self.title {
            Some(t) => node.title(t.clone()),
            None => node,
        };
        let remove = self.remove.map(|(title, f)| {
            let this = this.clone();
            div()
                .id("remove")
                .map(huntaway_widgets::focus::button)
                .flex_none()
                .rounded(px(4.))
                .p(px(2.))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)))
                .tooltip(tooltip::text(title.clone()))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |d, cx| f(d, cx));
                })
                .child(icon(Icon::X, 11., theme::faint()))
                .a11y(Node::new(Role::Button).name(title.clone()).title(title))
        });
        div()
            .id(SharedString::from(format!("reads-{i}-{}", self.label)))
            .child(huntaway_a11y::open(node))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .max_w(px(256.))
            .px(px(6.))
            .rounded(px(6.))
            .border_1()
            .text_px(12.)
            .line_height(px(18.))
            .when(self.dashed, |d| {
                d.border_dashed()
                    .border_color(theme::line_strong())
                    .pr(px(8.))
                    .text_color(theme::faint())
            })
            .when(!self.dashed, |d| {
                d.border_color(theme::line())
                    .bg(theme::panel_2())
                    .text_color(theme::fg())
            })
            .when_some(self.title, |d, t| d.tooltip(tooltip::text(t)))
            .children(self.icon.map(|i| icon(i, 12., theme::accent())))
            // As wide as Chromium makes it (GPUI rounds a text's width up).
            .child(
                huntaway_widgets::text::sized_text(
                    window,
                    self.label,
                    theme::SANS,
                    12.,
                    FontWeight::NORMAL,
                )
                .flex_shrink(1.)
                .min_w_0()
                .truncate(),
            )
            .when_some(remove, |d, r| d.child(div().mr(px(-2.)).child(r)))
    }
}

fn is_label(t: &Token) -> bool {
    t.value
        .as_deref()
        .is_some_and(|v| LABELS.iter().any(|l| l.0 == v))
}

/// The chips, in the row's order.
fn chips(f: &Facts) -> Vec<Chip> {
    let set_by = |prefix: &str| {
        f.tokens
            .iter()
            .any(|t| t.prefix == prefix && t.value.is_some())
    };
    let mut out = vec![];
    if f.type_tabs.contains(&f.task_type) {
        let type_set = f
            .tokens
            .iter()
            .any(|t| t.prefix == "/" && t.value.is_some() && !is_label(t));
        let chip = match f.task_type {
            Some(_) => Chip::new(Icon::NotebookPen, "Scratch").title(SCRATCH_HINT),
            None if f.as_group => Chip::new(Icon::Folder, "Group task").title(TASK_HINT),
            None => Chip::new(Icon::FolderGit2, "Task").title(TASK_HINT),
        };
        out.push(chip.takes_out(type_set, "Remove the type", |t| {
            t.prefix == "/" && !is_label(t)
        }));
    }
    for (id, label, icon, hint) in LABELS.iter().filter(|l| f.labels.iter().any(|x| x == l.0)) {
        out.push(Chip::new(*icon, *label).title(*hint).takes_out(
            true,
            "Remove the label",
            move |t| t.prefix == "/" && t.value.as_deref() == Some(id),
        ));
    }
    let place = if f.no_project {
        let name = f.scratch_profile.clone().unwrap_or_default();
        Chip::new(Icon::NotebookPen, format!("No project ({name})"))
    } else if f.as_group {
        Chip::new(Icon::Folder, f.group.clone().unwrap_or_default())
    } else {
        let name = f.place.as_ref().map(|p| p.name.clone());
        Chip::new(Icon::FolderGit2, name.unwrap_or_default())
    };
    out.push(
        place.takes_out(set_by("in:"), "Go back to where it started", |t| {
            t.prefix == "in:"
        }),
    );
    models(f, &mut out);
    let effort_set = set_by("^");
    out.push(match &f.effort {
        Some(e) => {
            let chip = Chip::new(Icon::Gauge, format!("{e} effort"));
            if effort_set {
                chip.takes_out(true, "Remove the effort", |t| t.prefix == "^")
            } else {
                chip.remove("Use the default effort", |d, cx| {
                    d.picks.effort.clear();
                    cx.notify();
                })
            }
        }
        None => Chip::default(match &f.default_effort {
            Some(e) => format!("default effort ({e})"),
            None => "default effort".into(),
        })
        .takes_out(effort_set, "Remove", |t| t.prefix == "^"),
    });
    match (&f.output_style, &f.inherited_style) {
        (Some(st), inherited) => out.push(
            Chip::new(Icon::Feather, format!("{st} style"))
                .title("The output style its Claude agent writes its replies in (Claude Code's /output-style)")
                .takes_out(
                    true,
                    match inherited {
                        Some((_, from)) => format!("Use the {from}'s output style"),
                        None => "Use Claude Code's output style".into(),
                    },
                    |t| t.prefix == STYLE_PREFIX,
                ),
        ),
        (None, Some((style, from))) if f.style_ok => {
            out.push(Chip::default(format!("{style} style (the {from}'s)")))
        }
        _ => {}
    }
    if let Some(from) = f.start_from.as_ref().filter(|_| f.code_task) {
        out.push(
            Chip::new(Icon::GitBranch, format!("from {from}"))
                .title(match &f.from_task {
                    Some(t) => format!(
                        "Its worktree starts from {from}'s branch ({}), which its pull request targets",
                        t.title
                    ),
                    None => format!("Its worktree starts from {from}"),
                })
                .takes_out(true, "Start from the base branch", |t| t.prefix == "from:"),
        );
    }
    if let (Some(into), Some(k)) = (&f.merges_into, &f.into_key) {
        out.push(
            Chip::new(Icon::GitMerge, format!("into {k}"))
                .title(format!(
                    "Its work merges into {k}'s branch ({}), which its pull request targets",
                    into.title
                ))
                .takes_out(true, "Merge into the base branch", |t| t.prefix == "into:"),
        );
    }
    for id in &f.depends_on {
        if let Some(t) = f.dep_tasks.iter().find(|t| &t.id == id) {
            let key = f.key(t);
            out.push(
                Chip::new(Icon::Link2, format!("after {key}"))
                    .title(format!(
                        "Its agent starts once {key} ({}) is merged",
                        t.title
                    ))
                    .takes_out(true, "Remove", move |t| {
                        t.prefix == "#" && t.value.as_deref() == Some(key.as_str())
                    }),
            );
        }
    }
    out
}

/// The models: one chip for each task it makes, with the model it names; else the one last picked, else the default.
fn models(f: &Facts, out: &mut Vec<Chip>) {
    if f.named_any {
        for h in &f.runs {
            // The `!` words that name this one, which its × takes out.
            let words: Vec<String> = f
                .tokens
                .iter()
                .filter(|t| t.prefix == "!" && f.harness_of(t.value.as_deref()) == Some(h))
                .filter_map(|t| t.value.clone())
                .collect();
            let title = if f.fanout {
                "Don't make a task with this model"
            } else {
                "Remove the model"
            };
            out.push(
                Chip::new(Icon::Cpu, f.run_label(h)).takes_out(true, title, move |t| {
                    t.prefix == "!" && t.value.as_ref().is_some_and(|v| words.contains(v))
                }),
            );
        }
        return;
    }
    if f.model.is_empty() {
        out.push(Chip::default(match &f.inherited {
            Some(m) => format!("default model ({m})"),
            None => "default model".into(),
        }));
        return;
    }
    let run = f.runs.first().map_or("", |r| r.model.as_str());
    let shown = if run.is_empty() { &f.model } else { run };
    let config = f
        .harness_configs
        .iter()
        .find(|c| Some(&c.id) == f.config_id.as_ref())
        .or(f.harness_configs.first());
    let label = config
        .and_then(|c| c.models.iter().find(|m| m.0 == shown))
        .map_or(shown.to_owned(), |m| m.1.clone());
    let mut chip = Chip::new(Icon::Cpu, label);
    if run.is_empty() {
        let agent = if config.is_some_and(|c| c.agent == Agent::Codex) {
            "Codex"
        } else {
            "an ACP agent"
        };
        chip = chip.title(format!(
            "A Claude model, which {agent} doesn't run: it uses the default"
        ));
    }
    out.push(chip.remove("Use the default model", |d, cx| {
        d.picks.model.clear();
        cx.notify();
    }));
}

pub(super) fn row(f: &Facts, this: &WeakEntity<NewTask>, window: &Window) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .text_px(12.)
        .line_height(px(18.))
        .text_color(theme::faint())
        .child(div().mr(px(2.)).child(huntaway_a11y::text("Reads as")))
        .children(
            chips(f)
                .into_iter()
                .enumerate()
                .map(|(i, c)| c.render(i, this, window)),
        )
        .a11y(Node::new(Role::Generic).name("Reads as"))
        .into_any_element()
}

/// What the dialog's title says it's in.
pub(super) fn place(f: &Facts) -> String {
    if f.no_project {
        return f.scratch_profile.clone().unwrap_or_default();
    }
    if f.as_group {
        return f.group.clone().unwrap_or_default();
    }
    // With its host's name where the projects offered are on several hosts.
    f.place.as_ref().map_or(String::new(), |p| {
        let elsewhere = f.projects.iter().any(|q| q.host_id != p.host_id);
        if f.hosts > 1 && elsewhere {
            format!("{} ({})", p.name, f.host_name)
        } else {
            p.name.clone()
        }
    })
}
