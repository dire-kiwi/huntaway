//! The new task dialog, drawn (layout/NewTaskModal.tsx; newTask/Editor.tsx, OptionsRow.tsx, AlsoIn.tsx, Footer.tsx).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, FontWeight, HighlightStyle, IntoElement, ParentElement, Render,
    SharedString, Styled, StyledText, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::Project;
use huntaway_widgets::controls::{Button, Toggle, submit_keys};
use huntaway_widgets::modal::Modal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};

use super::notes::{Note, notes};
use super::offer::offer;
use super::{ADD_ANOTHER_KEY, ALSO_IN_MAX, NewTask, files, reads};
use crate::composer::model::{ref_items, ref_mentions};
use crate::composer::parts;
use crate::tokens::find_tokens;

const ATTACH_TITLE: &str = "Attach files (or paste or drop them)";

impl Render for NewTask {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(facts) = self.facts(cx) else {
            return div().into_any_element();
        };
        // HE-141: the configs' models read, the draft kept, and a create asked for while they were read made now.
        self.read_models(&facts, cx);
        self.read_branches(&facts, cx);
        if let Some(asked) = self.when_loaded.clone() {
            if self.input.read(cx).text() != asked {
                self.when_loaded = None;
            } else if !facts.models_loading {
                self.when_loaded = None;
                let this = cx.entity().downgrade();
                window.defer(cx, move |_, cx| {
                    this.update(cx, |d, cx| d.submit(cx)).ok();
                });
            }
        }
        let facts = Rc::new(facts);
        {
            let refs = self.extras.upgrade().map_or(vec![], |e| {
                ref_items(&e.read(cx).board, &facts.host_id, &facts.profile_id)
            });
            let mut o = self.offer.borrow_mut();
            let first = o.facts.is_none();
            o.facts = Some(facts.clone());
            o.refs = refs;
            drop(o);
            // The board came in after the text (a page switch's), or a config's models or the project's branches did: what's offered at the caret
            // is asked again.
            let offered = format!(
                "{}|{}|{}",
                facts.model_vocab.join(","),
                facts.effort_list.join(","),
                facts.branches.len()
            );
            let again = !first && self.offered != offered;
            self.offered = offered;
            if first || again {
                let source = self.offer.clone();
                self.input.update(cx, |i, cx| {
                    i.set_completions(
                        Some(Box::new(move |text, caret| {
                            offer(&source.borrow(), text, caret)
                        })),
                        cx,
                    )
                });
            }
        }
        // The description has the keyboard as the dialog opens (`autoFocus`): once it's drawn, after the dialog has
        // taken the focus for itself (which it does when nothing in it had it as it was first drawn).
        if self.refocus {
            self.refocus = false;
            self.input.update(cx, |i, cx| i.focus(window, cx));
        }
        if !self.focused {
            self.focused = true;
            let input = self.input.clone();
            window.on_next_frame(move |window, cx| input.update(cx, |i, cx| i.focus(window, cx)));
        }
        // The tokens marked behind the text (Editor.tsx's `highlighted`): a known one in the accent, one that isn't
        // (`in:XYZ`) in amber. The keys that name a project or task (HA-400) are marked as known ones, and listed with
        // their names under the text.
        let text = self.input.read(cx).text();
        let found = find_tokens(&text);
        let mut mentions = ref_mentions(&text, &self.offer.borrow().refs);
        mentions.retain(|(at, _)| !found.iter().any(|t| at.start < t.end && t.start < at.end));
        let marks: Vec<huntaway_editor::Mark> = {
            let accent = |range| huntaway_editor::Mark {
                range,
                text: Some(gpui::rgb(0xc8c8ff).into()),
                background: Some(theme::alpha(theme::accent(), 0.2)),
                ring: Some(theme::alpha(theme::accent(), 0.3)),
                class: "rounded-[3px] bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30".into(),
                attr: None,
            };
            let named = mentions.iter().map(|(at, item)| huntaway_editor::Mark {
                attr: Some(("data-mention", item.value.clone().into())),
                ..accent(at.clone())
            });
            let mut marks: Vec<_> = found
                .iter()
                .filter_map(|t| {
                    let known = facts.tokens.iter().find(|k| k.start == t.start)?;
                    Some(if known.value.is_some() {
                        accent(t.start..t.end)
                    } else {
                        huntaway_editor::Mark {
                            range: t.start..t.end,
                            text: Some(theme::tw::amber_300().into()),
                            background: Some(theme::alpha(theme::tw::amber_500(), 0.1)),
                            ring: Some(theme::alpha(theme::tw::amber_500(), 0.3)),
                            class: "rounded-[3px] bg-amber-500/10 text-amber-300 ring-1 ring-amber-500/30".into(),
                            attr: None,
                        }
                    })
                })
                .chain(named)
                .collect();
            marks.sort_by_key(|m| m.range.start);
            marks
        };
        self.input.update(cx, |i, cx| i.set_marks(marks, cx));
        self.save_draft(cx);
        let placeholder = facts.placeholder();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input
                .update(cx, |i, cx| i.set_placeholder(placeholder, cx));
        }
        let head = format!("New {}", facts.noun);
        let title_text = format!(
            "{head} {} {}",
            if facts.as_group { "for" } else { "in" },
            reads::place(&facts)
        );
        let title = StyledText::new(title_text.clone()).with_highlights([(
            head.len()..title_text.len(),
            HighlightStyle {
                font_weight: Some(FontWeight::NORMAL),
                color: Some(theme::muted().into()),
                ..Default::default()
            },
        )]);
        let this = cx.entity().downgrade();
        let on = |f: fn(&mut NewTask, &mut Context<NewTask>)| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, f);
            }
        };
        let close = on(|d, cx| d.close(cx));
        let submit = on(|d, cx| d.submit(cx));
        let worktree = facts.worktree(&self.opts);
        let has_content = !facts.text.trim().is_empty() || !self.files.is_empty();

        // The legend: a click types the prefix at the caret.
        let legend_item =
            |id: String, code: String, what: String, prefix: String, title: String| {
                let this = this.clone();
                // As wide as Chromium makes "<code> <what>": GPUI rounds each text's width up, which wraps the row sooner.
                let w = huntaway_widgets::text::text_width(
                    window,
                    &code,
                    theme::MONO,
                    11.5,
                    FontWeight::NORMAL,
                ) + huntaway_widgets::text::text_width(
                    window,
                    &format!(" {what}"),
                    theme::SANS,
                    11.5,
                    FontWeight::NORMAL,
                );
                let text = format!("{code} {what}");
                let run = |len: usize, family: &'static str, color: gpui::Rgba| gpui::TextRun {
                    len,
                    font: gpui::font(family),
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let runs = vec![
                    run(code.len(), theme::MONO, theme::muted()),
                    run(what.len() + 1, theme::SANS, theme::faint()),
                ];
                div()
                    .id(SharedString::from(id))
                    .map(huntaway_widgets::focus::button)
                    .flex_none()
                    .w(w + px(0.001))
                    // The `<button>`'s line: the mono `<code>` in it makes it 18.25px, not 11.5px's 17.25.
                    .h(px(18.25))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .tooltip(huntaway_widgets::tooltip::text(title))
                    .child(huntaway_a11y::styled(StyledText::new(text).with_runs(runs)))
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |d, cx| {
                            d.input.update(cx, |i, cx| {
                                let text = i.text();
                                let caret = i.selection().head.min(text.len());
                                let space =
                                    if caret > 0 && !text[..caret].ends_with(char::is_whitespace) {
                                        " "
                                    } else {
                                        ""
                                    };
                                i.replace(caret..caret, &format!("{space}{prefix}"), cx);
                                i.focus(window, cx);
                            });
                        });
                    })
            };
        let mut legend: Vec<AnyElement> = facts
            .examples()
            .into_iter()
            .map(|(p, what, asks, ex)| {
                legend_item(
                    format!("legend-{}", p.trim()),
                    format!("{p}{ex}"),
                    what.into(),
                    p.into(),
                    format!("Type {} for {asks}", p.trim()),
                )
                .into_any_element()
            })
            .collect();
        legend.push(
            legend_item(
                "legend-at".into(),
                "@".into(),
                "mentions a task".into(),
                "@".into(),
                "Type @ to mention a task or project by its key".into(),
            )
            .into_any_element(),
        );

        let toggle =
            |id: &'static str, checked: bool, label: &'static str, set: fn(&mut NewTask, bool)| {
                let this = this.clone();
                Toggle::new(id, checked, huntaway_a11y::text(label)).on_change(move |v, _, cx| {
                    let _ = this.update(cx, |d, cx| {
                        set(d, v);
                        cx.notify();
                    });
                })
            };
        let show_worktree = facts.project.is_some()
            && facts.code_task
            && !facts.fanout
            && facts.start_from.is_none()
            && facts.merges_into.is_none();
        let ghost = |id: &'static str, ic: Icon, label: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::faint())
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
                .child(match ic {
                    Icon::Paperclip => icon(ic, 14., theme::faint()).into_any_element(),
                    _ => huntaway_widgets::agent::asana_mark(13.).into_any_element(),
                })
                .when(!label.is_empty(), |d| d.child(huntaway_a11y::text(label)))
        };
        let attach_click = {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |d, cx| d.pick_files(cx));
            }
        };
        let start = self.opts.start && facts.host_agents;
        let queue = start && facts.deps && !facts.depends_on.is_empty();
        let label = if queue || start {
            let verb = if queue { "queue" } else { "start" };
            let many = if facts.many {
                format!(" {}", facts.runs.len())
            } else {
                String::new()
            };
            format!("Create & {verb}{many}")
        } else if facts.many {
            format!("Create {} {}s", facts.runs.len(), facts.noun)
        } else {
            format!("Create {}", facts.noun)
        };
        let set_projects = self.set_projects(&facts, cx);
        let also_in = self.also_in(&facts, cx);
        // Cleared once it can't be a set (a `from:`, a scratch task, no worktree), and of a project it can't take, so
        // taking that out again doesn't bring them back.
        if also_in.len() != self.also_in.len() {
            self.also_in = also_in.clone();
        }
        // A set's tasks, branch and pen are named after its title, so it needs one.
        let set_blocked = !also_in.is_empty() && self.set_title.read(cx).text().trim().is_empty();
        let also_open = !set_projects.is_empty() && (self.also_open || !also_in.is_empty());
        let also_group = (also_open && facts.project.is_some()).then(|| {
            let full = also_in.len() >= ALSO_IN_MAX;
            let picked: Vec<&HostItem<Project>> = set_projects
                .iter()
                .filter(|p| also_in.contains(&p.id))
                .collect();
            let here = facts.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
            let names = picked.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
            let pen_words = match &self.pen {
                Some(p) => format!("the {p} pen"),
                None => "a pen named after it".into(),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .px(px(10.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .mr(px(4.))
                                .text_px(12.)
                                .text_color(theme::muted())
                                .child(huntaway_a11y::text("Also in")),
                        )
                        .children(set_projects.iter().map(|p| {
                            let (this, id) = (this.clone(), p.id.clone());
                            crate::project_chip::project_chip(
                                "also",
                                p,
                                also_in.contains(&p.id),
                                full.then(|| format!("A set takes {ALSO_IN_MAX} other projects at most")),
                                move |_, _, cx| {
                                    let id = id.clone();
                                    let _ = this.update(cx, |d, cx| {
                                        if let Some(i) = d.also_in.iter().position(|x| *x == id) {
                                            d.also_in.remove(i);
                                        } else if d.also_in.len() < ALSO_IN_MAX {
                                            d.also_in.push(id);
                                        }
                                        cx.notify();
                                    });
                                },
                            )
                        })),
                )
                .when(!picked.is_empty(), |d| {
                    d.child(self.set_title.clone()).child(
                        div()
                            .text_px(12.)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "Makes a task in {here} and in {names}, with this title and description, all on one branch and in {pen_words}. This one leads: only its agent starts, and it works in all of their worktrees."
                            ))),
                    )
                })
                .a11y(Node::new(Role::Group).name("Also in"))
        });
        let busy = self.busy || !self.uploading.is_empty();
        let has_content = has_content && !set_blocked;
        let submit_click = submit.clone();
        let cancel = close.clone();

        let client = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone());
        let field = div()
            .id("description")
            .relative()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .when(self.input.read(cx).is_focused(window), |d| {
                d.border_color(theme::alpha(theme::accent(), 0.6))
                    .shadow(vec![gpui::BoxShadow {
                        color: theme::alpha(theme::accent(), 0.15),
                        offset: gpui::point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(2.),
                        inset: false,
                    }])
            })
            .child(self.input.clone())
            .child(huntaway_editor::marks_a11y(&self.input))
            .when(!mentions.is_empty(), |d| {
                // `border-t border-line px-2.5 py-1.5`
                let frame = div()
                    .border_t_1()
                    .border_color(theme::line())
                    .px(px(10.))
                    .py(px(6.));
                d.child(parts::mentions(frame, &mentions))
            });
        let field = match &self.dictation {
            Some(d) => crate::dictation::keys(field, d),
            None => field,
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(field)
            .children(files::attached(self, &facts, client.as_ref(), &this))
            .child(reads::row(&facts, &this, window))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(14.))
                    .gap_y(px(4.))
                    .text_px(11.5)
                    // The mono's taller line in Chromium's line box: 19px rows, not 17.25.
                    .line_height(px(19.))
                    .text_color(theme::faint())
                    .children(legend),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(20.))
                    .gap_y(px(12.))
                    .pt(px(4.))
                    .when(show_worktree, |d| {
                        d.child(toggle(
                            "own-worktree",
                            worktree,
                            "Own git worktree",
                            |d, v| d.opts.worktree = Some(v),
                        ))
                    })
                    .when(facts.host_agents, |d| {
                        d.child(toggle(
                            "start-now",
                            start,
                            "Start agent now",
                            NewTask::set_start,
                        ))
                    })
                    // HE-120: a task in other projects too, as a set across repositories.
                    .when(!set_projects.is_empty(), |d| {
                        d.child(toggle(
                            "also-in",
                            also_open,
                            "Also in other projects",
                            |d, v| {
                                d.also_open = v;
                                if !v {
                                    d.also_in.clear();
                                }
                            },
                        ))
                    })
                    .child(
                        div()
                            .my(px(-4.))
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(facts.linking, |d| {
                                let this = this.clone();
                                d.child(
                                    ghost("link-asana", Icon::X, "Link Asana task")
                                        .map(huntaway_widgets::focus::button)
                                        .tooltip(huntaway_widgets::tooltip::text(
                                            "Link the Asana task this is for",
                                        ))
                                        .on_click(move |_, window, cx| {
                                            this.update(cx, |d, cx| d.pick_asana(window, cx)).ok();
                                        })
                                        .a11y(
                                            Node::new(Role::Button)
                                                .title("Link the Asana task this is for"),
                                        ),
                                )
                            })
                            // HE-89: dictating the description, at its caret.
                            .children(self.dictation.clone())
                            // Its file field in with it, so that the row's gap isn't put after the button too.
                            .child(
                                div()
                                    .child(
                                        huntaway_widgets::focus::button(ghost(
                                            "attach",
                                            Icon::Paperclip,
                                            "Attach files",
                                        ))
                                        .tooltip(huntaway_widgets::tooltip::text(ATTACH_TITLE))
                                        .on_click(attach_click)
                                        .a11y(Node::new(Role::Button).title(ATTACH_TITLE)),
                                    )
                                    .child(files::input(&this)),
                            ),
                    ),
            )
            .when(facts.linking && !self.links.is_empty(), |d| {
                let this = this.clone();
                d.child(crate::asana::link_list(
                    &self.links,
                    true,
                    Rc::new(move |i, _, cx| {
                        this.update(cx, |d, cx| {
                            if i < d.links.len() {
                                d.links.remove(i);
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                ))
            })
            .children(also_group)
            .children(
                notes(&facts, &self.opts, self.when_loaded.is_some())
                    .into_iter()
                    .map(|Note(text, warns)| {
                        div()
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(if warns {
                                theme::tw::amber_300()
                            } else {
                                theme::muted()
                            })
                            .child(huntaway_a11y::text(text))
                    }),
            );
        // Its buttons stay at its foot (`ModalFooter`, sticky): a dialog taller than the window scrolls under them.
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when_some(self.err.clone(), |d, e| {
                d.child(
                    div()
                        .text_tw_xs()
                        .text_color(theme::tw::red_400())
                        .child(huntaway_a11y::text(e)),
                )
            })
            .child(
                div()
                    .mx(px(-16.))
                    .px(px(16.))
                    .pt(px(16.))
                    .border_t_1()
                    .border_color(theme::line())
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .mr_auto()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.))
                            .child(toggle(
                                "add-another",
                                self.opts.add_another,
                                "Add another",
                                |d, v| {
                                    d.opts.add_another = v;
                                    if let Some(s) = &d.store {
                                        s.set_raw(ADD_ANOTHER_KEY, Some(if v { "1" } else { "0" }));
                                    }
                                },
                            ))
                            .when_some(self.created.clone(), |d, (key, title)| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_tw_xs()
                                        .text_color(theme::muted())
                                        .id("created")
                                        .tooltip(huntaway_widgets::tooltip::text(title))
                                        .child(huntaway_a11y::text(format!("Created {key}"))),
                                )
                            }),
                    )
                    .child(
                        Button::new("cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(move |_, w, cx| cancel(w, cx)),
                    )
                    .child(
                        Button::new("create")
                            .primary()
                            .a11y_attr("type", "submit")
                            .disabled(busy || !has_content || facts.submit_block.is_some())
                            // Faded by hand while disabled: GPUI's opacity doesn't reach the text on the web.
                            .child(
                                huntaway_widgets::text::sized_text(
                                    window,
                                    label,
                                    theme::SANS,
                                    13.,
                                    FontWeight::NORMAL,
                                )
                                .when(busy || !has_content || facts.submit_block.is_some(), |d| {
                                    d.text_color(gpui::white().opacity(0.5))
                                }),
                            )
                            // The keys, but on a touch screen (`touch:hidden`).
                            .when(!huntaway_widgets::touch(), |b| {
                                b.child(
                                    div()
                                        .text_px(11.)
                                        .line_height(px(16.5))
                                        .text_color(
                                            gpui::white().opacity(if busy || !has_content {
                                                0.3
                                            } else {
                                                0.6
                                            }),
                                        )
                                        .child(submit_keys()),
                                )
                            })
                            .on_click(move |_, w, cx| submit_click(w, cx)),
                    ),
            );

        // Chromium's line of 14px text, which places it in the header's row.
        let title = div()
            .line_height(px(21.))
            .child(huntaway_a11y::styled(title));
        Modal::new("new-task", title, close)
            .max_width(576.)
            .footer(footer, 12.)
            .on_submit(submit)
            .child(body)
            .into_any_element()
    }
}
