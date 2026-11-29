//! Site sign-ins (SiteSignIns.tsx, HE-48): a profile's saved logins on a host, which the host's server types into a
//! Space's browser, on the site's own address only. A password goes to the server and never comes back: the list shows
//! sites and usernames, and a password can only be replaced.
//!
//! - [`SiteSignIns`] (`SiteSignInsModal`): a profile's list (`signIns.list`), Add sign-in, each one's Change and
//!   Delete (`signIns.delete`, asked first). Settings → Profiles opens it.
//! - [`SignInForm`]: a new sign-in (`signIns.create`) or a change to one (`signIns.update`: its address only if it
//!   changed, the password only if one is typed).
//! - [`SpaceSignIn`] (`SpaceSignInModal`): signs in to a site in a running Space with one of the host's sign-ins
//!   (`spaces.signIn`), and says how it went.

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::contracts::{SignIn, SignedIn, Space};
use huntaway_widgets::controls::{Button, Field};
use huntaway_widgets::help::Help;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use super::{Close, error_note, line, why};
use crate::code::held::Held;
use crate::settings::SettingsPage;
use crate::settings::parts::{Rich, card, select_style, time_ago};

/// The profile whose sign-ins are shown: its host, id and name.
#[derive(Clone, Debug)]
pub struct ProfileRef {
    pub host_id: String,
    pub id: String,
    pub name: String,
}

pub struct SiteSignIns {
    client: Client,
    page: WeakEntity<SettingsPage>,
    profile: ProfileRef,
    host_name: String,
    list: Held<Vec<SignIn>>,
    form: Option<Entity<SignInForm>>,
    close: Close,
}

impl SiteSignIns {
    pub fn new(
        client: Client,
        page: WeakEntity<SettingsPage>,
        profile: ProfileRef,
        host_name: String,
        close: Close,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = Held::new(
            &client,
            &profile.host_id,
            "signIns.list",
            json!({"profile_id": profile.id}),
            Default::default(),
            cx,
        );
        Self {
            client,
            page,
            profile,
            host_name,
            list,
            form: None,
            close,
        }
    }

    fn edit(&mut self, initial: Option<SignIn>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let close: Close = std::rc::Rc::new(move |cx: &mut App| {
            let _ = this.update(cx, |s, cx| {
                s.form = None;
                cx.notify();
            });
        });
        let (client, profile) = (self.client.clone(), self.profile.clone());
        self.form = Some(cx.new(|cx| SignInForm::new(client, profile, initial, close, window, cx)));
        cx.notify();
    }
}

impl Render for SiteSignIns {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let (close, done) = (self.close.clone(), self.close.clone());
        let loaded = self.list.loaded();
        let (list, err) = match loaded {
            huntaway_widgets::loading::Loaded::Done(v) => (Some(v), None),
            huntaway_widgets::loading::Loaded::Failed(e) => (self.list.value(), Some(e)),
            huntaway_widgets::loading::Loaded::Waiting => (None, None),
        };
        let body: gpui::AnyElement = match &list {
            None => line("Loading…", theme::faint()).into_any_element(),
            Some(l) if l.is_empty() => line("None saved yet.", theme::faint()).into_any_element(),
            Some(l) => {
                let n = l.len();
                card()
                    .children(l.iter().enumerate().map(|(i, s)| {
                        let (edit, del) = (this.clone(), self.page.clone());
                        let edit_s = s.clone();
                        let (host, id, origin, username) = (
                            self.profile.host_id.clone(),
                            s.id.clone(),
                            s.origin.clone(),
                            s.username.clone(),
                        );
                        let used = match &s.last_used_at {
                            Some(t) => format!(" · used {}", time_ago(t)),
                            None => " · not used yet".into(),
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(16.))
                            .py(px(10.))
                            .text_px(12.5)
                            .line_height(px(18.75))
                            .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                            .child(div().flex_none().child(icon(Icon::KeyRound, 13., theme::muted())))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        // `font-medium` draws the sans' Regular, as the label's `font-normal` does.
                                        div().truncate().child({
                                            let mut r = Rich::new().sans(&s.login_url, theme::fg());
                                            if let Some(l) = s.label.as_deref().filter(|l| !l.is_empty()) {
                                                r = r.sans(&format!(" · {l}"), theme::muted());
                                            }
                                            r.build()
                                        }),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(theme::muted())
                                            .child(huntaway_a11y::text(format!("{}{used}", s.username))),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!("sign-in-change-{}", s.id)))
                                    .small()
                                    .ghost()
                                    .title("Change")
                                    .icon(Icon::Pencil, 12.)
                                    .on_click(move |_, window, cx| {
                                        let _ = edit.update(cx, |s, cx| {
                                            s.edit(Some(edit_s.clone()), window, cx)
                                        });
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(format!("sign-in-delete-{}", s.id)))
                                    .small()
                                    .ghost()
                                    .title("Delete")
                                    .icon(Icon::Trash2, 12.)
                                    .on_click(move |_, _, cx| {
                                        let _ = del.update(cx, |p, cx| {
                                            p.ask(
                                                format!("Delete the sign-in for {origin}"),
                                                format!(
                                                    "Delete {username}'s sign-in for {origin}? Agents can no longer sign in with it."
                                                ),
                                                "Delete",
                                                true,
                                                host.clone(),
                                                "signIns.delete",
                                                json!({"id": id}),
                                                cx,
                                            )
                                        });
                                    }),
                            )
                            .into_any_element()
                    }))
                    .into_any_element()
            }
        };
        let add = this.clone();
        div()
            .child(
                Modal::new(
                    "site-sign-ins",
                    format!(
                        "Site sign-ins for {} on {}",
                        self.profile.name, self.host_name
                    ),
                    move |_, cx: &mut App| close(cx),
                )
                .max_width(576.)
                .child(
                    div().mb(px(12.)).child(crate::settings::parts::Para::new(
                        "Usernames and passwords for websites. When an agent in a Space asks to sign in to one, you \
                         approve it and the board types it in: the agent never sees the password. Anything you sign \
                         in to in a Space can be used by whatever runs there.",
                        theme::muted(),
                        12.5,
                        18.75,
                    )),
                )
                .child(body)
                .children(err.map(|e| div().mt(px(8.)).child(error_note(e))))
                .footer(
                    modal_footer().child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                Button::new("sign-in-add")
                                    .small()
                                    .icon(Icon::Plus, 13.)
                                    .label("Add sign-in")
                                    .on_click(move |_, window, cx| {
                                        let _ = add.update(cx, |s, cx| s.edit(None, window, cx));
                                    }),
                            )
                            .child(
                                Button::new("sign-ins-done")
                                    .ghost()
                                    .label("Done")
                                    .on_click(move |_, _, cx| done(cx)),
                            ),
                    ),
                    32.,
                ),
            )
            .children(self.form.clone())
    }
}

impl SettingsPage {
    /// Opens `profile`'s site sign-ins over the page (ProfilesPanel.tsx' Site sign-ins).
    pub fn open_site_sign_ins(
        &mut self,
        profile: ProfileRef,
        host_name: String,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let back = page.clone();
        let close: Close = std::rc::Rc::new(move |cx: &mut App| {
            let _ = back.update(cx, |p, cx| {
                p.dialog = None;
                cx.notify();
            });
        });
        let client = self.client.clone();
        let list = cx.new(|cx| SiteSignIns::new(client, page, profile, host_name, close, cx));
        self.dialog = Some(crate::settings::Dialog::SiteSignIns(list));
        cx.notify();
    }
}

/// A field's help, behind its ?.
fn help(id: &str, label: &str, text: &str) -> Help {
    Help::new(SharedString::from(id.to_string()), label.to_string())
        .child(div().child(huntaway_a11y::text(text.to_string())))
}

pub struct SignInForm {
    client: Client,
    profile: ProfileRef,
    initial: Option<SignIn>,
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    label: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    close: Close,
}

impl SignInForm {
    pub fn new(
        client: Client,
        profile: ProfileRef,
        initial: Option<SignIn>,
        close: Close,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |text: &str, placeholder: &str, password: bool| {
            let e = cx.new(|cx| {
                TextInput::new(window, cx)
                    .with_style(InputStyle::field())
                    .with_text(text)
                    .with_placeholder(placeholder.to_string())
                    .with_password(password)
            });
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            e
        };
        let i = initial.as_ref();
        let url = field(
            i.map_or("", |s| s.login_url.as_str()),
            "https://example.com/login",
            false,
        );
        let username = field(i.map_or("", |s| s.username.as_str()), "", false);
        let password = field("", "", true);
        let label = field(
            i.and_then(|s| s.label.as_deref()).unwrap_or(""),
            "Optional, e.g. Test account",
            false,
        );
        let first = if initial.is_none() { &url } else { &username };
        first.update(cx, |f, cx| f.focus(window, cx));
        Self {
            client,
            profile,
            initial,
            url,
            username,
            password,
            label,
            busy: false,
            error: None,
            close,
        }
    }

    fn values(&self, cx: &App) -> (String, String, String, String) {
        let t = |e: &Entity<TextInput>| e.read(cx).text().to_string();
        (
            t(&self.url).trim().to_string(),
            t(&self.username),
            t(&self.password),
            t(&self.label),
        )
    }

    fn ready(&self, cx: &App) -> bool {
        let (url, username, password, _) = self.values(cx);
        !username.trim().is_empty()
            && !url.is_empty()
            && (self.initial.is_some() || !password.is_empty())
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) || self.busy {
            return;
        }
        let (url, username, password, label) = self.values(cx);
        let (method, payload) = match &self.initial {
            None => (
                "signIns.create",
                json!({"profile_id": self.profile.id, "url": url, "username": username, "password": password, "label": label}),
            ),
            Some(s) => {
                let mut p = Map::new();
                p.insert("id".into(), s.id.clone().into());
                if url != s.login_url {
                    p.insert("url".into(), url.into());
                }
                p.insert("username".into(), username.into());
                p.insert("label".into(), label.into());
                if !password.is_empty() {
                    p.insert("password".into(), password.into());
                }
                ("signIns.update", Value::Object(p))
            }
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let (client, host) = (self.client.clone(), self.profile.host_id.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(_) => (f.close)(cx),
                    Err(e) => f.error = Some(why(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SignInForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let ready = self.ready(cx) && !self.busy;
        let (close, cancel) = (self.close.clone(), self.close.clone());
        let (submit, save) = (this.clone(), this);
        let changing = self.initial.is_some();
        Modal::new(
            "sign-in-form",
            match &self.initial {
                Some(s) => format!("Change the sign-in for {}", s.origin),
                None => "Add a site sign-in".into(),
            },
            move |_, cx: &mut App| close(cx),
        )
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    Field::new("Sign-in page")
                        .help(help(
                            "help-sign-in-page",
                            "Sign-in page",
                            "The site's sign-in page, e.g. https://github.com/login: the board opens it to sign in. The \
                             password is typed only on that page's site (its origin).",
                        ))
                        .child(self.url.clone()),
                )
                .child(Field::new("Username").child(self.username.clone()))
                .child(
                    Field::new("Password")
                        .help(help(
                            "help-sign-in-password",
                            "Password",
                            if changing {
                                "Leave it empty to keep the saved one. A saved password is never shown again."
                            } else {
                                "Never shown again once saved."
                            },
                        ))
                        .child(self.password.clone()),
                )
                .child(Field::new("Label").child(self.label.clone()))
                .children(self.error.clone().map(error_note)),
        )
        .footer(
            modal_footer().child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("sign-in-form-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(move |_, _, cx| cancel(cx)),
                    )
                    .child(
                        Button::new("sign-in-form-save")
                            .disabled(!ready)
                            .when(self.busy, |b| b.child(spinner(12., theme::fg())))
                            .label(if changing { "Save" } else { "Add" })
                            .on_click(move |_, _, cx| {
                                let _ = save.update(cx, |f, cx| f.submit(cx));
                            }),
                    ),
            ),
            32.,
        )
    }
}

pub struct SpaceSignIn {
    client: Client,
    host: String,
    space: Space,
    list: Held<Vec<SignIn>>,
    picked: String,
    done: Option<SignedIn>,
    busy: bool,
    error: Option<String>,
    close: Close,
}

impl SpaceSignIn {
    pub fn new(
        client: Client,
        host: String,
        space: Space,
        close: Close,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = Held::new(
            &client,
            &host,
            "signIns.list",
            json!({}),
            Default::default(),
            cx,
        );
        Self {
            client,
            host,
            space,
            list,
            picked: String::new(),
            done: None,
            busy: false,
            error: None,
            close,
        }
    }

    /// The sign-in picked, else the first.
    fn chosen(&self) -> String {
        if !self.picked.is_empty() {
            return self.picked.clone();
        }
        self.list
            .value()
            .and_then(|l| l.first().map(|s| s.id.clone()))
            .unwrap_or_default()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        if chosen.is_empty() || self.busy {
            return;
        }
        self.done = None;
        self.busy = true;
        self.error = None;
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        let payload = json!({"id": self.space.id, "sign_in_id": chosen});
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "spaces.signIn", payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(v) => f.done = serde_json::from_value(v).ok(),
                    Err(e) => f.error = Some(why(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// How a sign-in went (`done`'s note).
pub fn signed_in_text(d: &SignedIn) -> String {
    let mut s = format!(
        "{} as {}",
        if d.submitted {
            "Signed in"
        } else {
            "Filled in (no submit button found)"
        },
        d.username_hint
    );
    if !d.page_url.is_empty() {
        s.push_str(&format!(": the tab is at {}", d.page_url));
    }
    s.push_str(". Open the Space to carry on, or to enter a code the site asks for.");
    if d.password_in_address {
        s.push_str(" The site sent the password in the page's address (a form sent by GET), so it may be in the site's logs.");
    }
    s
}

impl Render for SpaceSignIn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let board = self.client.board().get();
        let host = self.host.clone();
        let profile_name = |id: &str| {
            board
                .profiles
                .iter()
                .find(|p| *p.host_id == *host && p.id == id)
                .map_or("?".to_string(), |p| p.name.clone())
        };
        let (list, read_error) = match self.list.loaded() {
            huntaway_widgets::loading::Loaded::Done(v) => (Some(v), None),
            huntaway_widgets::loading::Loaded::Failed(e) => (self.list.value(), Some(e)),
            huntaway_widgets::loading::Loaded::Waiting => (None, None),
        };
        let chosen = self.chosen();
        let body: gpui::AnyElement = match &list {
            None => line("Loading…", theme::faint()).into_any_element(),
            Some(l) if l.is_empty() => line(
                "No site sign-ins are saved on this host: add them in Settings → Profiles → Site sign-ins.",
                theme::muted(),
            )
            .into_any_element(),
            Some(l) => {
                let options = l
                    .iter()
                    .map(|s| {
                        let label = match s.label.as_deref().filter(|l| !l.is_empty()) {
                            Some(lb) => format!(" ({lb})"),
                            None => String::new(),
                        };
                        SelectOption::new(
                            s.id.clone(),
                            format!(
                                "{} · {}{label} · {}",
                                s.origin,
                                s.username,
                                profile_name(&s.profile_id)
                            ),
                        )
                    })
                    .collect();
                let pick = this.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        Field::new("Sign-in")
                            .help(help(
                                "help-space-sign-in",
                                "Sign-in",
                                "The board opens the site in a new Chromium window in the Space and fills in the form there.",
                            ))
                            .child(
                                Select::new("space-sign-in-pick", chosen.clone(), options)
                                    .map(select_style)
                                    .on_change(move |v: &SharedString, _, cx| {
                                        let _ = pick.update(cx, |f, cx| {
                                            f.picked = v.to_string();
                                            cx.notify();
                                        });
                                    }),
                            ),
                    )
                    .children(self.done.as_ref().map(|d| {
                        div()
                            .rounded(px(4.))
                            .bg(theme::alpha(tw::emerald_500(), 0.1))
                            .p(px(8.))
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(tw::emerald_300())
                            .child(signed_in_text(d))
                    }))
                    .into_any_element()
            }
        };
        let err = self.error.clone().or(read_error);
        let (close, cancel) = (self.close.clone(), self.close.clone());
        let (submit, sign) = (this.clone(), this);
        let ready = !chosen.is_empty() && !self.busy;
        Modal::new(
            "space-sign-in",
            format!("Sign in to a site in {}", self.space.name),
            move |_, cx: &mut App| close(cx),
        )
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(cx));
        })
        .child(body)
        .children(err.map(|e| div().mt(px(8.)).child(error_note(e))))
        .footer(
            modal_footer().child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("space-sign-in-cancel")
                            .ghost()
                            .label(if self.done.is_some() {
                                "Done"
                            } else {
                                "Cancel"
                            })
                            .on_click(move |_, _, cx| cancel(cx)),
                    )
                    .child(
                        Button::new("space-sign-in-go")
                            .disabled(!ready)
                            .when(self.busy, |b| b.child(spinner(12., theme::fg())))
                            .label("Sign in")
                            .on_click(move |_, _, cx| {
                                let _ = sign.update(cx, |f, cx| f.submit(cx));
                            }),
                    ),
            ),
            32.,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_says_how_it_went() {
        let d = SignedIn {
            origin: "https://github.com".into(),
            username_hint: "oc…".into(),
            submitted: true,
            page_url: "https://github.com/".into(),
            password_in_address: false,
            session: "s".into(),
            target_id: "t".into(),
            tab_id: "1".into(),
        };
        assert_eq!(
            signed_in_text(&d),
            "Signed in as oc…: the tab is at https://github.com/. Open the Space to carry on, or to enter a code the site asks for."
        );
        let d = SignedIn {
            submitted: false,
            page_url: String::new(),
            password_in_address: true,
            ..d
        };
        assert!(signed_in_text(&d).starts_with("Filled in (no submit button found) as oc…. Open"));
        assert!(signed_in_text(&d).ends_with("so it may be in the site's logs."));
    }
}
