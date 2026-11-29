//! Spaces, site sign-ins and teleport in GPUI (HE-141, G5.5 of docs/plan/rust/04-milestones.md): apps/web's
//! components/settings/HostSpaces.tsx, SiteSignIns.tsx and TeleportDialog.tsx.
//!
//! A host's Spaces section ([`SettingsPage::host_spaces`], drawn last on its page by settings/host_page.rs) reads
//! `spaces.status` through [`SettingsPage::query`] (every 15 seconds, every 2 while a Space is being made) and makes
//! its changes (`spaces.start`, `.stop`, `.syncAgents`, `.setAgentTools`, `.view`) itself, one at a time, the one on
//! its way spinning and the others disabled; Delete asks first ([`SettingsPage::ask`]). What it keeps while it shows
//! (the change on its way, why the last one failed, the dialog open) is a [`Local`] in the element's keyed state. Its
//! dialogs are entities of their own:
//!
//! - [`new_space::NewSpace`]: `spaces.create` with a name, the host's Claude Code and Codex configs, Direct link.
//! - [`viewer::SpaceViewer`]: a Space's desktop, spacesd's viewer through the host's relay
//!   (`/api/spaces/v/<ticket>/viewer/#…`) in a frame of the frames layer ([`crate::frames`]) when the host is the
//!   page's own server, with New window and Direct links.
//! - [`sign_ins::SpaceSignIn`]: `spaces.signIn` with one of the host's saved site sign-ins.
//! - [`teleport::BringSignIns`]: teleport's browser, profile and sites (`teleport.sources`, `.sites`), `teleport.bring`
//!   with a wipe-after, and the imports brought in (`teleport.imports`, `.remove`).
//!
//! A profile's site sign-ins ([`sign_ins::SiteSignIns`], `signIns.list`, `.create`, `.update`, `.delete`) open from
//! Settings → Profiles' Site sign-ins (settings/profiles.rs, as `settings::Dialog::SiteSignIns`).

pub mod new_space;
pub mod sign_ins;
pub mod teleport;
pub mod viewer;

use std::time::Duration;

use gpui::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_client::query::QueryOptions;
use huntaway_client::wire::CallError;
use huntaway_protocol::contracts::{Space, SpaceState, SpaceView, SpacesStatus};
use huntaway_protocol::host::Host;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::settings::SettingsPage;
use crate::settings::parts::{Para, card, time_ago};

/// A refusal as the React page words it (`errorText`).
pub fn why(e: &CallError) -> String {
    crate::task::model::error_text(e).unwrap_or_else(|| e.to_string())
}

/// An error under a list (`rounded bg-red-500/10 p-2 text-[12px] whitespace-pre-wrap text-red-300`).
pub fn error_note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .rounded(px(4.))
        .bg(theme::alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .text_px(12.)
        .line_height(px(18.))
        .text_color(tw::red_300())
        .child(text.into())
}

/// A line of 12.5px text (`text-[12.5px]`, on Chromium's 18.75px line).
pub fn line(text: impl Into<SharedString>, color: impl Into<gpui::Hsla>) -> gpui::Div {
    div()
        .text_px(12.5)
        .line_height(px(18.75))
        .text_color(color.into())
        .child(text.into())
}

/// A dialog open over the Spaces section.
pub enum SpaceDialog {
    New(Entity<new_space::NewSpace>),
    Viewer(Entity<viewer::SpaceViewer>),
    SignIn(Entity<sign_ins::SpaceSignIn>),
    Bring(Entity<teleport::BringSignIns>),
}

/// What the section keeps while it shows.
#[derive(Default)]
pub struct Local {
    /// The change on its way (`open:<id>`, `stop:<id>`…), and why the last one failed.
    doing: Option<String>,
    error: Option<String>,
    dialog: Option<SpaceDialog>,
}

impl Local {
    fn close(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }
}

/// What to do with a change's answer once it has run.
type Then = Option<Box<dyn FnOnce(Value, &mut gpui::App)>>;

/// The dialogs' way back: closes the section's dialog.
pub type Close = std::rc::Rc<dyn Fn(&mut gpui::App)>;

fn closer(state: &Entity<Local>) -> Close {
    let weak = state.downgrade();
    std::rc::Rc::new(move |cx: &mut gpui::App| {
        let _ = weak.update(cx, |s, cx| s.close(cx));
    })
}

/// A Space's dot: green running, amber being made, red failed, grey stopped.
fn state_color(s: SpaceState) -> gpui::Hsla {
    match s {
        SpaceState::Running => tw::emerald_400().into(),
        SpaceState::Preparing => tw::amber_400().into(),
        SpaceState::Failed => tw::red_400().into(),
        SpaceState::Stopped => theme::line_strong().into(),
    }
}

impl SettingsPage {
    /// A host's Spaces section (`HostSpaces`): nothing until `spaces.status` has answered.
    pub(crate) fn host_spaces(
        &mut self,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let host_id = host.id.clone();
        let state = window.use_keyed_state(
            SharedString::from(format!("host-spaces-{host_id}")),
            cx,
            |_, _| Local::default(),
        );
        // Read every 2 seconds while a Space is being made, else every 15.
        let fast = window.use_keyed_state(
            SharedString::from(format!("host-spaces-fast-{host_id}")),
            cx,
            |_, _| false,
        );
        let every = if *fast.read(cx) { 2 } else { 15 };
        let read = self.query(
            &host_id,
            "spaces.status",
            Value::Null,
            QueryOptions {
                refresh: Some(Duration::from_secs(every)),
                focus: false,
            },
            cx,
        );
        let (st, failed) = match &read.value {
            Some(Ok(v)) => (serde_json::from_value::<SpacesStatus>(v.clone()).ok(), None),
            Some(Err(e)) => (None, Some(why(e))),
            None => (None, None),
        };
        let st = st?;
        let preparing = st.spaces.iter().any(|s| s.state == SpaceState::Preparing);
        if preparing != *fast.read(cx) {
            fast.update(cx, |f, cx| {
                *f = preparing;
                cx.notify();
            });
        }
        let local = state.read(cx);
        let busy = local.doing.clone();
        let err = local.error.clone().or(failed);
        let this = cx.entity().downgrade();

        // Runs `method` as the change `what`: the section's one change on its way.
        let act = {
            let (state, host_id, this) = (state.clone(), host_id.clone(), this.clone());
            move |what: String,
                  method: &'static str,
                  payload: Value,
                  then: Then,
                  cx: &mut gpui::App| {
                state.update(cx, |s, cx| {
                    s.doing = Some(what);
                    s.error = None;
                    cx.notify();
                });
                let Some(page) = this.upgrade() else { return };
                let client = page.read(cx).client.clone();
                let (state, host_id) = (state.clone(), host_id.clone());
                cx.spawn(async move |cx| {
                    let r = client.mutate(&host_id, method, payload).await;
                    state.update(cx, |s, cx| {
                        s.doing = None;
                        match r {
                            Ok(v) => {
                                if let Some(then) = then {
                                    cx.defer(move |cx| then(v, cx));
                                }
                            }
                            Err(e) => s.error = Some(why(&e)),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        };
        let act = std::rc::Rc::new(act);

        let header = div()
            .mb(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_px(13.)
                    .line_height(px(19.5))
                    .semibold()
                    .child(huntaway_a11y::text("Spaces")),
            )
            .when(st.docker.available, |d| {
                let (state, client, host_id) =
                    (state.clone(), self.client.clone(), host_id.clone());
                d.child(
                    Button::new("new-space")
                        .small()
                        .icon(Icon::Plus, 13.)
                        .label("New Space")
                        .on_click(move |_, window, cx| {
                            let close = closer(&state);
                            let form = cx.new(|cx| {
                                new_space::NewSpace::new(
                                    client.clone(),
                                    host_id.clone(),
                                    close,
                                    window,
                                    cx,
                                )
                            });
                            state.update(cx, |s, cx| {
                                s.dialog = Some(SpaceDialog::New(form));
                                cx.notify();
                            });
                        }),
                )
            });
        let about = div().mb(px(12.)).child(Para::new(
            "Linux desktops in Docker with Cua Driver, Claude Code and Codex, that you watch and use from the board.",
            theme::muted(),
            12.5,
            18.75,
        ));
        let body: AnyElement = if !st.docker.available {
            line(
                match &st.docker.reason {
                    Some(r) => format!("Docker isn't available on this host: {r}"),
                    None => "Docker isn't available on this host.".into(),
                },
                theme::muted(),
            )
            .into_any_element()
        } else if st.spaces.is_empty() {
            line(
                format!(
                    "No Spaces yet. The first one pulls {} (about 1.4 GB) and builds on it.",
                    st.base_image
                ),
                theme::faint(),
            )
            .into_any_element()
        } else {
            let n = st.spaces.len();
            card()
                .children(st.spaces.iter().enumerate().map(|(i, s)| {
                    self.space_row(host, s, i + 1 < n, busy.as_deref(), &state, &act, cx)
                }))
                .into_any_element()
        };
        let toggle = st.docker.available.then(|| {
            let act = act.clone();
            div()
                .mt(px(12.))
                .child(
                    Toggle::new(
                        SharedString::from(format!("space-agent-tools-{host_id}")),
                        st.agent_tools,
                        div().child(huntaway_a11y::text(
                            "Let agents on this host make and use Spaces (from their next run)",
                        )),
                    )
                    .on_change(move |v, _, cx| {
                        act(
                            "agent-tools".into(),
                            "spaces.setAgentTools",
                            json!({"enabled": v}),
                            None,
                            cx,
                        )
                    }),
                )
                .into_any_element()
        });
        let dialog = match &state.read(cx).dialog {
            Some(SpaceDialog::New(e)) => Some(e.clone().into_any_element()),
            Some(SpaceDialog::Viewer(e)) => Some(e.clone().into_any_element()),
            Some(SpaceDialog::SignIn(e)) => Some(e.clone().into_any_element()),
            Some(SpaceDialog::Bring(e)) => Some(e.clone().into_any_element()),
            None => None,
        };
        Some(
            div()
                .child(header)
                .child(about)
                .child(body)
                .children(toggle)
                .children(err.map(|e| div().mt(px(8.)).child(error_note(e))))
                .children(dialog)
                .into_any_element(),
        )
    }

    /// A Space's row: its dot, name and state, and what can be done with it.
    #[allow(clippy::too_many_arguments)]
    fn space_row(
        &mut self,
        host: &Host,
        s: &Space,
        divided: bool,
        busy: Option<&str>,
        state: &Entity<Local>,
        act: &std::rc::Rc<impl Fn(String, &'static str, Value, Then, &mut gpui::App) + 'static>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = s.id.clone();
        let running = s.state == SpaceState::Running;
        let disabled = busy.is_some();
        // A button's title (its tooltip) only while no dialog is over the page: GPUI would keep a tooltip shown under
        // the dialog's backdrop, where the browser's own tooltip goes.
        let covered = state.read(cx).dialog.is_some() || self.confirm.is_some();
        let titled = |b: Button, t: &str| if covered { b } else { b.title(t.to_string()) };
        let spinning = |what: &str| busy == Some(&format!("{what}:{id}"));
        let mut detail = s.detail.clone().unwrap_or_else(|| s.state.as_str().into());
        if s.state != SpaceState::Preparing && !s.created_at.is_empty() {
            detail.push_str(&format!(" · made {}", time_ago(&s.created_at)));
        }
        let detail_color: gpui::Hsla = if s.state == SpaceState::Failed {
            tw::red_300().into()
        } else {
            theme::muted().into()
        };
        // A button with its icon, a spinner while its change is on its way.
        let button = |key: &str, ic: Icon, label: &str, ghost: bool| {
            let b = Button::new(SharedString::from(format!("space-{key}-{id}")))
                .small()
                .disabled(disabled)
                .label(label.to_string());
            let b = if ghost { b.ghost() } else { b };
            if spinning(key) {
                b.child(spinner(12., theme::muted()))
            } else {
                b.icon(ic, 12.)
            }
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        if running {
            {
                let (act, state, host, space, client) = (
                    act.clone(),
                    state.clone(),
                    host.clone(),
                    s.clone(),
                    self.client.clone(),
                );
                buttons.push(
                    button("open", Icon::Monitor, "Open", false)
                        .on_click(move |_, _, cx| {
                            let (state, host, space, client) =
                                (state.clone(), host.clone(), space.clone(), client.clone());
                            act(
                                format!("open:{}", space.id),
                                "spaces.view",
                                json!({"id": space.id}),
                                Some(Box::new(move |v, cx| {
                                    let Ok(view) = serde_json::from_value::<SpaceView>(v) else {
                                        return;
                                    };
                                    let close = closer(&state);
                                    let viewer = cx.new(|cx| {
                                        viewer::SpaceViewer::new(
                                            &client, host, space, view, close, cx,
                                        )
                                    });
                                    state.update(cx, |s, cx| {
                                        s.dialog = Some(SpaceDialog::Viewer(viewer));
                                        cx.notify();
                                    });
                                })),
                                cx,
                            )
                        })
                        .into_any_element(),
                );
            }
            {
                let (state, host_id, space, client) = (
                    state.clone(),
                    host.id.clone(),
                    s.clone(),
                    self.client.clone(),
                );
                buttons.push(
                    titled(
                        button("sign-in", Icon::KeyRound, "Sign in", true),
                        "Sign in to a website in this Space with a saved site sign-in",
                    )
                    .on_click(move |_, window, cx| {
                        let close = closer(&state);
                        let dialog = cx.new(|cx| {
                            sign_ins::SpaceSignIn::new(
                                client.clone(),
                                host_id.clone(),
                                space.clone(),
                                close,
                                window,
                                cx,
                            )
                        });
                        state.update(cx, |s, cx| {
                            s.dialog = Some(SpaceDialog::SignIn(dialog));
                            cx.notify();
                        });
                    })
                    .into_any_element(),
                );
            }
            if s.claude_config_id.is_some() || s.codex_config_id.is_some() {
                let (act, id) = (act.clone(), id.clone());
                buttons.push(
                    titled(button("sync", Icon::RefreshCw, "Sign-ins", true), "Copy the configs' sign-ins in again (they go in without refresh tokens, so they expire)")
                        .on_click(move |_, _, cx| {
                            act(
                                format!("sync:{id}"),
                                "spaces.syncAgents",
                                json!({"id": id}),
                                None,
                                cx,
                            )
                        })
                        .into_any_element(),
                );
            }
            {
                let (state, host_id, space, client) = (
                    state.clone(),
                    host.id.clone(),
                    s.clone(),
                    self.client.clone(),
                );
                buttons.push(
                    titled(
                        button("bring", Icon::Import, "Bring sign-ins", true),
                        "Bring your own sign-ins from a browser on this host into the Space",
                    )
                    .on_click(move |_, _, cx| {
                        let close = closer(&state);
                        let dialog = cx.new(|cx| {
                            teleport::BringSignIns::new(
                                client.clone(),
                                host_id.clone(),
                                space.clone(),
                                close,
                                cx,
                            )
                        });
                        state.update(cx, |s, cx| {
                            s.dialog = Some(SpaceDialog::Bring(dialog));
                            cx.notify();
                        });
                    })
                    .into_any_element(),
                );
            }
        }
        if matches!(s.state, SpaceState::Stopped | SpaceState::Failed) {
            let (act, id) = (act.clone(), id.clone());
            buttons.push(
                button("start", Icon::Play, "Start", true)
                    .on_click(move |_, _, cx| {
                        act(
                            format!("start:{id}"),
                            "spaces.start",
                            json!({"id": id}),
                            None,
                            cx,
                        )
                    })
                    .into_any_element(),
            );
        }
        if running {
            let (act, id) = (act.clone(), id.clone());
            buttons.push(
                button("stop", Icon::Square, "Stop", true)
                    .on_click(move |_, _, cx| {
                        act(
                            format!("stop:{id}"),
                            "spaces.stop",
                            json!({"id": id}),
                            None,
                            cx,
                        )
                    })
                    .into_any_element(),
            );
        }
        {
            let (this, host_id, id, name) = (
                cx.entity().downgrade(),
                host.id.clone(),
                id.clone(),
                s.name.clone(),
            );
            buttons.push(
                titled(Button::new(SharedString::from(format!("space-delete-{id}")))
                    .small()
                    .ghost()
                    .disabled(disabled), "Delete")
                    .map(|b| {
                        if spinning("delete") {
                            b.child(spinner(12., theme::muted()))
                        } else {
                            b.icon(Icon::Trash2, 12.)
                        }
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.ask(
                                format!("Delete {name}"),
                                format!(
                                    "Delete the Space \u{201c}{name}\u{201d} and everything in it? This can't be undone."
                                ),
                                "Delete",
                                true,
                                host_id.clone(),
                                "spaces.delete",
                                json!({"id": id}),
                                cx,
                            )
                        });
                    })
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(10.))
            .text_px(12.5)
            .line_height(px(18.75))
            .when(divided, |d| d.border_b_1().border_color(theme::line()))
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(state_color(s.state)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .medium()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(s.name.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .text_color(detail_color)
                            .when(s.state == SpaceState::Preparing, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .mr(px(4.))
                                        .child(spinner(11., detail_color)),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(huntaway_a11y::text(detail)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .children(buttons),
            )
            .into_any_element()
    }
}

/// `icon` for a link's or a label's run of text.
pub fn small_icon(i: Icon, size: f32, color: impl Into<gpui::Hsla>) -> AnyElement {
    icon(i, size, color).into_any_element()
}
