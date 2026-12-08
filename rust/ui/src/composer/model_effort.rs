//! The thread's model and effort in the composer, beside the permission mode (ModelEffort.tsx): what its next run starts
//! with. A Codex or ACP config's models are the ones it lists (`configs.models`), with the efforts the one picked takes;
//! else Claude's aliases. Between the two pickers, the model that answers instead of the one asked for, if Claude Code
//! fell back (ModelFallback.tsx).

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::query::{Query, QueryOptions};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::domain::thread_permission::model_name;
use huntaway_protocol::domain::{Agent, ModelFallback, ModelFallbackReason, Task};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon, tooltip};
use serde_json::json;

use super::Composer;
use crate::harnesses::{self as hn, AgentModel};
use crate::task::model::{project_of, task_config};

/// The models of the config the thread runs with, while it lists its own: its id, the read and what follows it.
pub(super) struct Listed {
    config: String,
    query: Query,
    _follow: gpui::Task<()>,
}

/// What the "Specific model…" field shows while it's blank (`modelPlaceholder`).
pub(super) fn placeholder(agent: Option<Agent>) -> &'static str {
    match agent {
        Some(Agent::Codex) => "model id, e.g. gpt-6.1-sol",
        Some(Agent::Acp) => "model id, as the agent lists it",
        _ => "model id, e.g. claude-opus-5-5",
    }
}

/// What the fallback's mark says when hovered (`fallbackTitle`).
pub(crate) fn fallback_title(f: &ModelFallback) -> String {
    let (from, to) = (model_name(&f.from), model_name(&f.to));
    let why = match f.reason {
        ModelFallbackReason::Refusal => format!("{from}'s safeguards flagged this session"),
        ModelFallbackReason::Error => format!("{from} failed"),
    };
    let at = crate::automations::text::locale_string(&f.at);
    format!("{why} ({at}), so {to} answers it instead of {from}.")
}

impl Composer {
    /// The agent the thread runs with, none for Claude's default.
    pub(super) fn agent(&self, task: &Task) -> Option<Agent> {
        task_config(&self.board.borrow(), &self.host, task).map(|c| c.agent)
    }

    /// The models the thread's config lists, once they're read (`useAgentModels`); none for a Claude config.
    fn models(&mut self, task: &Task, cx: &mut Context<Self>) -> Option<Vec<AgentModel>> {
        let config = task_config(&self.board.borrow(), &self.host, task)
            .filter(|c| hn::lists_models(c.agent))
            .map(|c| c.id.clone());
        let Some(config) = config else {
            self.listed = None;
            return None;
        };
        if self.listed.as_ref().is_none_or(|l| l.config != config) {
            let query = self.client.query(
                &self.host,
                "configs.models",
                json!({ "id": config }),
                QueryOptions::default(),
            );
            let mut changes = query.state.changes();
            let follow = cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            self.listed = Some(Listed {
                config,
                query,
                _follow: follow,
            });
        }
        let answer = self.listed.as_ref()?.query.state.get().value?.ok()?;
        Some(AgentModel::list(&answer))
    }

    /// The model the thread inherits, as its agent sees it: its project's, its profile's or its host's, else the one a
    /// config that lists its own has as its default; with none, the one its own latest reply came from.
    fn inherited_model(&self, task: &Task, models: Option<&[AgentModel]>) -> Option<String> {
        let board = self.board.borrow();
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *self.host && p.id == task.profile_id);
        hn::inherited_model(
            self.agent(task),
            models,
            &[
                project_of(&board, &self.host, task).and_then(|p| p.model.clone()),
                profile.and_then(|p| p.default_model.clone()),
                board
                    .host_settings
                    .get(&self.host)
                    .and_then(|s| s.default_model.clone()),
            ],
        )
        .or_else(|| {
            let answered = task.context.as_ref().and_then(|x| x.model.clone());
            answered.filter(|_| task.model.is_none())
        })
    }

    /// "Specific model…": the model typed in a field in the picker's place, saved once with the whole id on blur or
    /// Enter (ModelPicker's `commitOnBlur`).
    pub(super) fn edit_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.task();
        let value = task.model.clone().unwrap_or_default();
        let placeholder = placeholder(self.agent(&task));
        let field = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            style.height = Some(px(28.));
            TextInput::new(window, cx)
                .with_style(style)
                .with_text(&value)
                .with_aria_label("Model")
                .with_placeholder(placeholder)
        });
        field.update(cx, |f, cx| f.focus(window, cx));
        let commit = move |this: &mut Self, field: &Entity<TextInput>, cx: &mut Context<Self>| {
            let v = field.read(cx).text().trim().to_string();
            this.custom_model = None;
            if v != value {
                let m = (!v.is_empty()).then_some(v);
                this.update_task(json!({ "model": m }), Some("model"), cx);
            }
            cx.notify();
        };
        self._subs.push(
            cx.subscribe(&field, move |this, field, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Blurred | InputEvent::Submit(_))
                    && this.custom_model.is_some()
                {
                    commit(this, &field, cx);
                }
            }),
        );
        self.custom_model = Some(field);
        cx.notify();
    }
}

/// `pickerClass`: `h-6 min-w-0 max-w-40 shrink rounded-md border border-line px-1 text-[11.5px] text-muted`.
fn picker<S: Styled>(s: S) -> S {
    s.h(px(24.))
        .min_w_0()
        .max_w(px(160.))
        .flex_shrink_1()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .px(px(4.))
        .text_px(11.5)
        .text_color(theme::muted())
}

/// A picker as wide as Chromium makes a select of `options`: its widest label (unrounded), the gap and chevron, its
/// padding and border.
fn select_width(window: &Window, options: &[SelectOption]) -> f32 {
    let widest = options
        .iter()
        .map(|o| {
            f32::from(huntaway_widgets::text::text_width(
                window,
                &o.label,
                theme::SANS,
                11.5,
                FontWeight::NORMAL,
            ))
        })
        .fold(0., f32::max);
    (widest + 4. + 13. + 8. + 2.).min(160.)
}

/// The pickers, the fallback's mark between them, and why a change failed (`ModelEffort`).
pub fn model_effort(
    c: &mut Composer,
    task: &Task,
    window: &mut Window,
    cx: &mut Context<Composer>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let agent = c.agent(task);
    let models = c.models(task, cx);
    let value = task.model.clone().unwrap_or_default();
    if let Some(field) = c.custom_model.clone() {
        out.push(
            div()
                .w(px(208.))
                .flex_none()
                .child(field)
                .into_any_element(),
        );
    } else {
        let default = match c.inherited_model(task, models.as_deref()) {
            Some(m) => format!("Default model ({m})"),
            None => "Default model".into(),
        };
        let mut options = vec![SelectOption::new("", default)];
        options.extend(
            hn::model_options(agent.unwrap_or(Agent::Claude), models.as_deref())
                .into_iter()
                .map(|(id, label)| SelectOption::new(id, label)),
        );
        if !value.is_empty() && !options.iter().any(|o| o.value == value.as_str()) {
            options.push(SelectOption::new(value.clone(), value.clone()));
        }
        options.push(SelectOption::new("__custom", "Specific model…"));
        let this = c.me.clone();
        let w = select_width(window, &options);
        out.push(
            picker(
                Select::new("composer-model", value.clone(), options)
                    .w(px(w))
                    .aria_label("Model")
                    .title("Model")
                    .on_change(move |v, window, cx| {
                        let v = v.to_string();
                        let _ = this.update(cx, |c, cx| {
                            if v == "__custom" {
                                c.edit_model(window, cx);
                            } else {
                                let m = (!v.is_empty()).then_some(v);
                                c.update_task(json!({ "model": m }), Some("model"), cx);
                            }
                        });
                    }),
            )
            .into_any_element(),
        );
    }
    if let Some(Some(f)) = &task.model_fallback {
        let title = fallback_title(f);
        out.push(
            div()
                .id("model-fallback")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_px(11.5)
                .text_color(tw::amber_300())
                .tooltip(tooltip::text(title.clone()))
                .child(icon(Icon::ShieldAlert, 11., tw::amber_300()))
                .child(huntaway_a11y::text(model_name(&f.to)))
                .a11y(Node::new(Role::Generic).title(title))
                .into_any_element(),
        );
    }
    let host_effort = c
        .board
        .borrow()
        .host_settings
        .get(&c.host)
        .and_then(|s| s.default_effort.as_ref().map(|e| e.as_str().to_owned()));
    let effort = task
        .effort
        .map(|e| e.as_str().to_owned())
        .unwrap_or_default();
    let mut options = vec![SelectOption::new(
        "",
        match &host_effort {
            Some(e) => format!("Default effort ({e})"),
            None => "Default effort".into(),
        },
    )];
    let mut efforts = hn::effort_options(agent, models.as_deref(), &value);
    if !effort.is_empty() && !efforts.contains(&effort) {
        efforts.push(effort.clone());
    }
    for e in efforts {
        options.push(SelectOption::new(e.clone(), format!("{e} effort")));
    }
    let this = c.me.clone();
    let w = select_width(window, &options);
    out.push(
        picker(
            Select::new("composer-effort", effort, options)
                .w(px(w))
                .aria_label("Effort")
                .title("Effort")
                .on_change(move |v, _, cx| {
                    let e = (!v.is_empty()).then(|| v.to_string());
                    let _ = this.update(cx, |c, cx| {
                        c.update_task(json!({ "effort": e }), Some("effort"), cx)
                    });
                }),
        )
        .into_any_element(),
    );
    if let Some(e) = &c.change_err {
        out.push(
            div()
                .id("change-err")
                .min_w_0()
                .truncate()
                .text_px(11.)
                .text_color(tw::red_400())
                .tooltip(tooltip::text(e.clone()))
                .child(huntaway_a11y::text(e.clone()))
                .into_any_element(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fallback_says_why_and_who_answers() {
        let f = |reason| ModelFallback {
            from: "claude-opus-5-5".into(),
            to: "claude-opus-4-8".into(),
            reason,
            at: "2026-11-01T09:00:00.000Z".into(),
        };
        let refused = fallback_title(&f(ModelFallbackReason::Refusal));
        assert!(
            refused.starts_with("Opus 5.5's safeguards flagged this session ("),
            "{refused}"
        );
        assert!(
            refused.ends_with("), so Opus 4.8 answers it instead of Opus 5.5."),
            "{refused}"
        );
        assert!(fallback_title(&f(ModelFallbackReason::Error)).starts_with("Opus 5.5 failed ("));
    }
}
