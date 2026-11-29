//! Every primitive in its states, on one page: the GPUI half of a pair. apps/web/gallery.html (a dev-only page of the
//! React app, `src/gallery/`) lays out the React primitives the same, to the pixel, so `scripts/ui-compare.mjs` can
//! compare the two. Change one and change the other.
//!
//! [`Open`] picks what's open over the page: nothing, the select's list, a context menu with its submenu, or a dialog.

use gpui::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, Render, SharedString, Subscription,
    Window, div, point, prelude::*, px,
};

use crate::agent::{Agent, agent_mark, asana_mark, github_mark};
use crate::controls::{
    Button, Checkbox, Field, IconButton, Toggle, input, kbd, open_link_bar, textarea, toggle_field,
};
use crate::help::{Help, code};
use crate::links::{BranchIcon, checks_mark, pr_icon, preview_dot};
use crate::loading::{not_yet, spinner};
use crate::menu::{ContextMenu, MenuClosed, MenuItem};
use crate::modal::{Modal, error_box, modal_footer};
use crate::scroll::ScrollArea;
use crate::select::{Select, SelectOption};
use crate::status::{Resolution, Run, resolution_badge, run_state, status_bar, status_icon};
use crate::text::{TextStyles, page};
use crate::theme::{self};
use crate::{Icon, Status, icon};

/// What's open over the gallery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Open {
    #[default]
    Nothing,
    Select,
    Menu,
    Modal,
}

impl Open {
    pub fn parse(s: &str) -> Self {
        match s {
            "select" => Open::Select,
            "menu" => Open::Menu,
            "modal" => Open::Modal,
            _ => Open::Nothing,
        }
    }
}

/// Where the gallery's context menu opens.
pub const MENU_AT: (f32, f32) = (1080., 120.);

pub struct Gallery {
    open: Open,
    model: SharedString,
    notifications: bool,
    sounds: bool,
    auto_merge: bool,
    show_usage: bool,
    restart_window: bool,
    menu: Option<(Entity<ContextMenu>, Subscription)>,
    modal: bool,
    focus: FocusHandle,
}

impl Gallery {
    pub fn new(open: Open, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let mut this = Self {
            open,
            model: "sonnet".into(),
            notifications: true,
            sounds: false,
            auto_merge: true,
            show_usage: true,
            restart_window: false,
            menu: None,
            modal: open == Open::Modal,
            focus,
        };
        if open == Open::Menu {
            this.open_menu(point(px(MENU_AT.0), px(MENU_AT.1)), true, window, cx);
        }
        this
    }

    fn open_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        submenu: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| {
            let mut m = ContextMenu::new(at, Some("TES-12".into()), menu_items(), window, cx);
            if submenu {
                m.open_submenu(0, cx);
            }
            m
        });
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &MenuClosed, window, cx| {
            this.menu = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.menu = Some((menu, sub));
        cx.notify();
    }
}

fn menu_items() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Move to").submenu(vec![
            MenuItem::new("To do"),
            MenuItem::new("In progress").checked(true),
            MenuItem::new("In review"),
            MenuItem::new("Done"),
        ]),
        MenuItem::new("Copy link"),
        MenuItem::new("Rename"),
        MenuItem::new("Archive").divider(),
        MenuItem::new("Delete").danger(),
    ]
}

/// A section: its name over its content.
fn section(name: &str, content: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_tw_xs()
                .medium()
                .text_color(theme::faint())
                .child(SharedString::from(name.to_string())),
        )
        .child(content)
}

fn row() -> gpui::Div {
    div().flex().items_center().gap(px(8.))
}

fn buttons(id: &str, small: bool, disabled: bool) -> gpui::Div {
    let b = |name: &str, label: &str| {
        let b = Button::new(SharedString::from(format!("{id}-{name}")))
            .label(SharedString::from(label.to_string()))
            .disabled(disabled);
        if small { b.small() } else { b }
    };
    row()
        .child(b("primary", "Primary").primary())
        .child(b("secondary", "Secondary"))
        .child(b("ghost", "Ghost").ghost())
        .child(b("danger", "Danger").danger())
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let toggle =
            |id: &'static str, on: bool, label: &'static str, set: fn(&mut Gallery, bool)| {
                let this = this.clone();
                Toggle::new(id, on, label).on_change(move |v, _, cx| {
                    this.update(cx, |g, cx| {
                        set(g, v);
                        cx.notify();
                    })
                })
            };
        let check =
            |id: &'static str, on: bool, label: &'static str, set: fn(&mut Gallery, bool)| {
                let this = this.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_px(12.5)
                    .child(Checkbox::new(id, on).on_change(move |v, _, cx| {
                        this.update(cx, |g, cx| {
                            set(g, v);
                            cx.notify();
                        })
                    }))
                    .child(label)
            };
        let model_select = {
            let this = this.clone();
            Select::new(
                "model",
                self.model.clone(),
                vec![
                    SelectOption::new("opus", "Opus"),
                    SelectOption::new("sonnet", "Sonnet"),
                    SelectOption::new("haiku", "Haiku"),
                    SelectOption::new("fable", "Fable (not on this host)").disabled(),
                ],
            )
            .on_change(move |v, _, cx| {
                this.update(cx, |g, cx| {
                    g.model = v.clone();
                    cx.notify();
                })
            })
            .aria_label("Model")
            .h(px(32.))
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .px(px(10.))
            .text_px(13.)
            .text_color(theme::fg())
        };
        let model_select = if self.open == Open::Select {
            model_select.opened()
        } else {
            model_select
        };

        let a = div()
            .flex()
            .items_start()
            .gap(px(32.))
            .child(section(
                "Buttons",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        buttons("md", false, false).child(
                            Button::new("new-task")
                                .primary()
                                .icon(Icon::Plus, 14.)
                                .label("New task"),
                        ),
                    )
                    .child(buttons("sm", true, false))
                    .child(buttons("off", false, true)),
            ))
            .child(section(
                "Icon buttons",
                row()
                    .child(IconButton::new("ib-x", Icon::X, 15.).title("Close"))
                    .child(IconButton::new("ib-settings", Icon::Settings, 15.).title("Settings"))
                    .child(IconButton::new("ib-trash", Icon::Trash2, 15.).title("Delete"))
                    .child(
                        IconButton::new("ib-bell", Icon::Bell, 15.)
                            .title("Notifications")
                            .active(true),
                    )
                    .child(
                        IconButton::new("ib-copy", Icon::Copy, 15.)
                            .title("Copy")
                            .disabled(true),
                    ),
            ))
            .child(section(
                "Keys",
                row()
                    .child(kbd(window, "Ctrl+Enter"))
                    .child(kbd(window, "Esc"))
                    .child(kbd(window, "Shift+Tab")),
            ))
            .child(section(
                "Agents",
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(agent_mark(Agent::Claude, 16., theme::muted()))
                    .child(agent_mark(Agent::Codex, 16., theme::muted()))
                    .child(agent_mark(Agent::Acp, 16., theme::muted()))
                    .child(github_mark(16., theme::muted()))
                    .child(asana_mark(16.)),
            ));

        let b = div()
            .flex()
            .items_start()
            .gap(px(32.))
            .child(section(
                "Fields",
                div()
                    .w(px(288.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(Field::new("Name").child(input("", "A task's title", false)))
                    .child(
                        Field::new("Branch")
                            .hint("Made from the title")
                            .child(input("ia/he-141", "", false)),
                    )
                    .child(
                        Field::new("Token")
                            .help(Help::new("token-help", "Token").child(div().child("The token the server printed.")))
                            .child(input("", "token", self.open == Open::Nothing)),
                    )
                    .child(Field::new("Brief").child(textarea("", "What should it do?", 3, false))),
            ))
            .child(section(
                "Switches",
                div()
                    .w(px(224.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(toggle("notifications", self.notifications, "Notifications", |g, v| g.notifications = v))
                    .child(toggle("sounds", self.sounds, "Sounds", |g, v| g.sounds = v))
                    .child(toggle_field(
                        toggle("auto-merge", self.auto_merge, "Auto-merge", |g, v| g.auto_merge = v),
                        Help::new("auto-merge-help", "Auto-merge").child(div().child("Merges once its checks pass.")),
                    ))
                    .child(check("show-usage", self.show_usage, "Show usage", |g, v| g.show_usage = v))
                    .child(check("restart-window", self.restart_window, "Restart 5h window", |g, v| {
                        g.restart_window = v
                    })),
            ))
            .child(section("Select", div().w(px(224.)).child(model_select)))
            .child(section(
                "Help",
                div()
                    .w(px(360.))
                    .h(px(150.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                crate::text::sized_text(window, "Worktrees", theme::SANS, 12., gpui::FontWeight::NORMAL)
                                    .text_tw_xs()
                                    .medium()
                                    .text_color(theme::muted()),
                            )
                            .child(
                                Help::new("pinned-help", "Worktrees")
                                    .pinned()
                                    .child(div().child("Each task works in a worktree of its own, on a branch named after it."))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .child("Run ")
                                            .child(code("huntaway token"))
                                            .child(" to see it."),
                                    ),
                            ),
                    ),
            ));

        let c = div()
            .flex()
            .items_start()
            .gap(px(32.))
            .child(section(
                "Status",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        row().children(
                            [
                                Status::Backlog,
                                Status::Todo,
                                Status::InProgress,
                                Status::NeedsAttention,
                                Status::InReview,
                                Status::ReadyForMerge,
                                Status::Done,
                            ]
                            .map(|s| status_icon(s, 14)),
                        ),
                    )
                    .child(row().children(status_bar(|s| match s {
                        Status::InProgress => 3,
                        Status::NeedsAttention => 1,
                        Status::InReview => 2,
                        Status::ReadyForMerge => 1,
                        _ => 0,
                    }))),
            ))
            .child(section(
                "Runs",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_px(11.5)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(run_state(window, Run::Working, 11.5))
                            .child(run_state(window, Run::Merging, 11.5))
                            .child(run_state(window, Run::Waiting, 11.5))
                            .child(run_state(window, Run::Idle, 11.5)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(resolution_badge(window, Resolution::Done, 11.5))
                            .child(resolution_badge(window, Resolution::NotDone, 11.5))
                            .child(resolution_badge(window, Resolution::WontFix, 11.5)),
                    ),
            ))
            .child(section(
                "Links",
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(preview_dot("http://127.0.0.1:5173/", true, true))
                    .child(preview_dot("http://127.0.0.1:5174/", false, false))
                    .child(pr_icon(
                        "https://github.com/dire-kiwi/huntaway/pull/141",
                        true,
                        theme::faint(),
                    ))
                    .child(BranchIcon::new("ia/he-141", theme::faint()))
                    .child(checks_mark(
                        "https://github.com/dire-kiwi/huntaway/pull/141",
                        &["test".into(), "lint".into()],
                        0,
                    )),
            ))
            .child(section(
                "Loading",
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(div().pt(px(4.)).child(spinner(13., theme::fg())))
                    .child(error_box("Couldn't reach the server."))
                    .child(not_yet("Analytics")),
            ))
            .child(section(
                "Scrolling",
                ScrollArea::new("scroll-area")
                    .w(px(224.))
                    .h(px(96.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::line())
                    .children((1..=8).map(|n| {
                        div()
                            .px(px(12.))
                            .py(px(4.))
                            .text_px(13.)
                            .child(SharedString::from(format!("Row {n}")))
                    })),
            ));

        let link_bar = section(
            "Link bar",
            div().w(px(640.)).child(open_link_bar(
                "page",
                "https://example.com/a/long/path?with=query",
                |_, _, _| {},
                |_, _, _| {},
            )),
        );

        let icons = section(
            "Icons",
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(Icon::ALL.iter().map(|i| icon(*i, 16., theme::muted()))),
        );

        let menu = self
            .menu
            .as_ref()
            .map(|(m, _)| ContextMenu::overlay(m, cx).into_any_element());
        let modal: Option<AnyElement> = self.modal.then(|| {
            let this = this.clone();
            let close = move |_: &mut Window, cx: &mut gpui::App| {
                this.update(cx, |g, cx| {
                    g.modal = false;
                    cx.notify();
                })
            };
            let cancel = close.clone();
            Modal::new("gallery-modal", "Delete TES-12?", close)
                .max_width(448.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .text_px(13.)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(12.))
                                .text_color(theme::muted())
                                .child(
                                    div().child(
                                        "The task, its thread and its worktree are deleted.",
                                    ),
                                )
                                .child(div().child("This can't be undone.")),
                        )
                        .child(
                            modal_footer()
                                .child(error_box("The server refused: the task is running."))
                                .child(
                                    div()
                                        .flex()
                                        .justify_end()
                                        .gap(px(8.))
                                        .child(
                                            Button::new("modal-cancel")
                                                .ghost()
                                                .label("Cancel")
                                                .on_click(move |_, w, cx| cancel(w, cx)),
                                        )
                                        .child(
                                            Button::new("modal-delete").danger().label("Delete"),
                                        ),
                                ),
                        ),
                )
                .into_any_element()
        });

        let root = div()
            .id("gallery")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme::bg())
            .overflow_hidden()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .flex_none()
                    .h(crate::text::line_box(15., 1.5))
                    .text_px(15.)
                    .semibold()
                    .child("Primitives"),
            )
            .child(a)
            .child(b)
            .child(c)
            .child(link_bar)
            .child(icons)
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                    this.open_menu(e.position, false, window, cx)
                }),
            )
            .children(menu)
            .children(modal);
        crate::focus::tab_navigation(page(root))
    }
}
