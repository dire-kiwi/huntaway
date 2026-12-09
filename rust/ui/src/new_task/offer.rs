//! What's offered for each prefix as it's typed, the legend's examples of each, the placeholder (newTask/useCompletion.ts,
//! words.tsx) and the `@` list of projects and tasks (RefCompletion.tsx).

use std::rc::Rc;

use gpui::px;
use huntaway_editor::completion::{CompletionItem, Completions, ref_typed};

use super::{
    DEFAULT_WORD, Facts, GROUP_WORD, LABELS, NONE_WORD, SCRATCH_HINT, Suggestion, TASK_HINT,
    TOKEN_HELP, token_what,
};
use crate::tokens::{STYLE_PREFIX, STYLE_WORD, completion_at, insert_completion, style_text};

impl Facts {
    /// What `prefix` offers as it's typed (`useCompletion`'s `suggestions`).
    pub fn suggestions(&self, prefix: &str) -> Vec<Suggestion> {
        let s = |value: &str, label: &str| Suggestion::new(value, label);
        match prefix {
            "/" => {
                let mut out: Vec<Suggestion> = self
                    .type_tabs
                    .iter()
                    .map(|t| match t {
                        None => s("task", "Task").hint(TASK_HINT),
                        Some(_) => s("scratch", "Scratch").hint(SCRATCH_HINT),
                    })
                    .collect();
                out.extend(
                    LABELS
                        .iter()
                        .map(|l| s(l.0, &format!("{} label", l.1)).hint(l.3)),
                );
                if self.style_ok {
                    out.push(
                        s(STYLE_WORD, "Output style")
                            .hint("How its Claude agent writes its replies"),
                    );
                }
                out
            }
            "in:" => {
                let mut out: Vec<Suggestion> = self
                    .projects
                    .iter()
                    .zip(&self.place_names)
                    .zip(&self.place_hosts)
                    .map(|((p, w), host)| Suggestion {
                        hint: host.clone(),
                        ..s(w, &p.name)
                    })
                    .collect();
                if let Some(group) = &self.group {
                    out.push(
                        s(GROUP_WORD, &format!("Group task ({group})"))
                            .hint("Plans the work across the group's projects"),
                    );
                }
                if let Some(name) = &self.scratch_profile {
                    out.push(
                        s(NONE_WORD, &format!("No project ({name})"))
                            .hint("A scratch task, with no repository"),
                    );
                }
                out
            }
            "!" => self
                .vocab
                .iter()
                .filter(|w| !self.specific.contains(&w.word))
                .map(|w| match &self.inherited {
                    Some(m) if w.word == DEFAULT_WORD && !self.pick_config => {
                        s(&w.word, &format!("Default model ({m})"))
                    }
                    _ => s(&w.word, &w.label),
                })
                .map(|w| match self.named.is_empty() {
                    true => w,
                    false => {
                        w.hint("Another ! makes another task from this prompt, with that model")
                    }
                })
                .collect(),
            "^" => std::iter::once(s(
                DEFAULT_WORD,
                &match &self.default_effort {
                    Some(e) => format!("Default effort ({e})"),
                    None => "Default effort".into(),
                },
            ))
            .chain(
                self.effort_list
                    .iter()
                    .map(|e| s(e, &format!("{e} effort"))),
            )
            .collect(),
            "#" => self
                .dep_tasks
                .iter()
                .map(|t| s(&self.key(t), &t.title))
                .collect(),
            "from:" if self.deps => self
                .from_tasks
                .iter()
                .map(|t| {
                    s(&self.key(t), &t.title)
                        .hint("Stacks it on this task's branch, which its pull request targets")
                })
                // Not the tasks' own branches, which their keys stand for.
                .chain(
                    self.branches
                        .iter()
                        .filter(|b| {
                            !self
                                .from_tasks
                                .iter()
                                .any(|t| t.branch.as_deref() == Some(b.name.as_str()))
                        })
                        .map(|b| s(&b.name, if b.remote { "remote branch" } else { "branch" })),
                )
                .collect(),
            "into:" if self.deps => self
                .into_tasks
                .iter()
                .map(|t| {
                    s(&self.key(t), &t.title).hint(
                        "Its work merges into this task's branch, which its pull request targets",
                    )
                })
                .collect(),
            // Claude Code's built-in styles, and the one it has without one (the project's or profile's), marked.
            STYLE_PREFIX if self.style_ok => {
                let built_in = || {
                    huntaway_shared::output_styles::BUILT_IN_OUTPUT_STYLES
                        .iter()
                        .map(|st| (st.name, st.description))
                };
                let inherited = self.inherited_style.as_ref();
                inherited
                    .map(|(name, _)| (name.as_str(), ""))
                    // Not one the token can't hold (`holdsStyle`).
                    .filter(|(n, _)| !n.contains(['"', '\n']) && !built_in().any(|b| b.0 == *n))
                    .into_iter()
                    .chain(built_in())
                    .map(|(name, about)| {
                        let mark = inherited
                            .filter(|(n, _)| n == name)
                            .map(|(_, from)| format!("The {from}'s"))
                            .unwrap_or_default();
                        let parts = [mark.as_str(), about];
                        let said: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
                        let said = s(name, &said.join(" · "));
                        if about.is_empty() {
                            said
                        } else {
                            said.hint(about)
                        }
                    })
                    .collect()
            }
            _ => vec![],
        }
    }

    /// The prefixes that can set something here, with an example of each (`useCompletion`'s `example`).
    pub fn examples(&self) -> Vec<(&'static str, &'static str, &'static str, String)> {
        let ex = |prefix: &str| -> Option<String> {
            match prefix {
                "/" => Some("plan".into()),
                "in:" if !self.at_vocab.is_empty() => Some(
                    self.projects
                        .iter()
                        .position(|p| Some(&p.id) != self.place.as_ref().map(|x| &x.id))
                        .and_then(|i| self.place_names.get(i).cloned())
                        .unwrap_or_else(|| self.at_vocab[0].clone()),
                ),
                "!" => Some(
                    self.harness_configs
                        .iter()
                        .find(|c| Some(&c.id) == self.config_id.as_ref())
                        .or(self.harness_configs.first())
                        .and_then(|c| c.models.first())
                        .map_or(DEFAULT_WORD.into(), |m| m.0.clone()),
                ),
                "^" => Some(
                    self.effort_list
                        .iter()
                        .find(|e| *e == "high")
                        .or(self.effort_list.first())
                        .map_or(DEFAULT_WORD.into(), Clone::clone),
                ),
                "#" if self.deps => Some(
                    self.dep_tasks
                        .first()
                        .map_or(format!("{}-1", self.dep_key), |t| self.key(t)),
                ),
                "from:" if self.deps => Some(
                    self.from_tasks
                        .first()
                        .map_or("feature-x".into(), |t| self.key(t)),
                ),
                "into:" if self.deps && !self.into_tasks.is_empty() => {
                    Some(self.key(&self.into_tasks[0]))
                }
                STYLE_PREFIX if self.style_ok => Some("Explanatory".into()),
                _ => None,
            }
        };
        TOKEN_HELP
            .iter()
            .filter_map(|&(p, what, asks)| ex(p).map(|e| (p, what, asks, e)))
            .collect()
    }

    /// The description's placeholder, with how to type each prefix.
    pub fn placeholder(&self) -> String {
        let base = if self.no_project {
            "Ask anything, or describe what to try out or look into (markdown). Its agent works in its own folder, with no repository, and can use the board."
        } else if self.task_type == Some("scratch") {
            "Ask anything about the project, or describe what to look into or try out (markdown). Its agent works in its own folder, reads the repository and can use the board."
        } else if self.as_group {
            "Describe the work. Its agent plans it across the group's projects and creates their tasks (markdown)."
        } else {
            "Describe the task. This becomes the agent's instructions (markdown), and a title is written from it."
        };
        let help = self.examples();
        let n = help.len();
        let hint = help
            .iter()
            .enumerate()
            .map(|(i, (p, _, asks, _))| {
                format!(
                    "{}{} for {asks}",
                    if i == n - 1 && i > 0 { "or " } else { "" },
                    p.trim()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{base} Type {hint}.")
    }
}

/// What completion offers at the caret, from the facts as last worked out: the token's values, or `@`'s projects and
/// tasks.
pub(super) struct Offer {
    pub(super) facts: Option<Rc<Facts>>,
    pub(super) refs: Vec<crate::composer::model::RefItem>,
}

pub(super) fn offer(o: &Offer, text: &str, caret: usize) -> Option<Completions> {
    if ref_typed(text, caret).is_some() {
        return crate::composer::ref_completions(|| o.refs.clone(), text, caret);
    }
    let facts = o.facts.as_ref()?;
    let c = completion_at(text, caret)?;
    let q = c.query.to_lowercase();
    let all = facts.suggestions(c.prefix);
    let mut matches: Vec<&Suggestion> =
        all.iter().filter(|s| s.value.to_lowercase() == q).collect();
    matches.extend(
        all.iter()
            .filter(|s| s.value.to_lowercase() != q && s.value.to_lowercase().starts_with(&q)),
    );
    if !q.is_empty() && c.prefix != STYLE_PREFIX {
        matches.extend(all.iter().filter(|s| {
            !s.value.to_lowercase().starts_with(&q) && s.label.to_lowercase().contains(&q)
        }));
    }
    matches.truncate(8);
    if matches.is_empty() {
        return None;
    }
    let title = match c.prefix {
        "/" => "Type, label or command",
        "in:" => "Where it goes",
        "!" => "Model",
        "^" => "Effort",
        "#" => "Depends on",
        "from:" => "Starts from",
        "into:" => "Merges into",
        _ => "Output style",
    };
    let items = matches
        .into_iter()
        .map(|s| {
            let (next, caret_at) = insert_completion(text, c.start, c.end, c.prefix, &s.value);
            // What replaces the word: the token and the space after it, as insertCompletion puts them.
            let inserted = next[c.start..caret_at.min(next.len())].to_string();
            let shown = if c.prefix == STYLE_PREFIX {
                style_text(&s.value)
            } else {
                s.value.clone()
            };
            let item =
                CompletionItem::new(format!("{}{shown}", c.prefix), s.label.clone(), inserted);
            match &s.hint {
                Some(h) => item.title(h.clone()),
                None => item,
            }
        })
        .collect();
    Some(Completions {
        range: c.start..c.end,
        items,
        title: Some(title.to_uppercase().into()),
        width: px(if c.prefix == STYLE_PREFIX { 416. } else { 288. }),
        caret: None,
        below_line: false,
        name: Some(token_what(c.prefix).into()),
        enter_breaks: c.prefix.ends_with(':') && c.query.is_empty(),
    })
}
