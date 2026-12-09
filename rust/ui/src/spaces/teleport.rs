//! Bring sign-ins into a Space (TeleportDialog.tsx, HE-49): pick a browser profile on the host (`teleport.sources`),
//! tick the sites to send (`teleport.sites`; those that look signed in are ticked until the list is touched, identity
//! providers never are), pick when they're wiped, and send (`teleport.bring`). Nothing is decrypted until then. Under
//! the form, the teleports that landed (`teleport.imports`), each removable (`teleport.remove`).

use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_protocol::contracts::{BrowserSource, Space, TeleportImport, TeleportSites};
use huntaway_widgets::controls::{Button, Checkbox};
use huntaway_widgets::loading::{Loaded, spinner};
use huntaway_widgets::modal::Modal;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::{Close, error_note, line, why};
use crate::code::held::Held;
use crate::settings::parts::{Para, select_style, time_ago};

/// The wipe-afters, as the select offers them (`WIPE_LABELS`).
pub const WIPE_LABELS: [(&str, &str); 3] = [
    ("never", "Don't wipe"),
    ("hour", "Wipe after 1 hour"),
    ("day", "Wipe after 1 day"),
];

/// "N site(s)", "N cookie(s)".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The site picker of one browser profile (`SitePicker`, keyed by it: a new profile starts it again).
struct Picker {
    key: (String, String),
    sites: Held<TeleportSites>,
    /// The sites ticked, once the list has been touched.
    picked: Option<BTreeSet<String>>,
    wipe: String,
    busy: bool,
    error: Option<String>,
}

pub struct BringSignIns {
    client: Client,
    host: String,
    space: Space,
    sources: Held<Vec<BrowserSource>>,
    browser: Option<String>,
    profile: Option<String>,
    picker: Option<Picker>,
    imports: Held<Vec<TeleportImport>>,
    /// The import being removed, and why the last removal failed.
    removing: Option<String>,
    remove_error: Option<String>,
    close: Close,
}

impl BringSignIns {
    pub fn new(
        client: Client,
        host: String,
        space: Space,
        close: Close,
        cx: &mut Context<Self>,
    ) -> Self {
        let sources = Held::new(
            &client,
            &host,
            "teleport.sources",
            serde_json::Value::Null,
            Default::default(),
            cx,
        );
        let imports = Held::new(
            &client,
            &host,
            "teleport.imports",
            json!({"id": space.id}),
            Default::default(),
            cx,
        );
        Self {
            client,
            host,
            space,
            sources,
            browser: None,
            profile: None,
            picker: None,
            imports,
            removing: None,
            remove_error: None,
            close,
        }
    }

    /// The sites ticked: the picked ones, else those that look signed in.
    fn chosen(&self) -> BTreeSet<String> {
        let Some(p) = &self.picker else {
            return BTreeSet::new();
        };
        match &p.picked {
            Some(set) => set.clone(),
            None => p.sites.value().map_or_else(BTreeSet::new, |s| {
                s.sites
                    .iter()
                    .filter(|s| s.signed_in)
                    .map(|s| s.site.clone())
                    .collect()
            }),
        }
    }

    fn toggle(&mut self, site: &str, cx: &mut Context<Self>) {
        let mut next = self.chosen();
        if !next.remove(site) {
            next.insert(site.to_string());
        }
        if let Some(p) = &mut self.picker {
            p.picked = Some(next);
        }
        cx.notify();
    }

    fn bring(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        let Some(p) = &mut self.picker else { return };
        if chosen.is_empty() || p.busy {
            return;
        }
        p.busy = true;
        p.error = None;
        let key = p.key.clone();
        let payload = json!({
            "id": self.space.id,
            "browser": p.key.0,
            "profile": p.key.1,
            "sites": chosen.iter().collect::<Vec<_>>(),
            "wipe_after": p.wipe,
        });
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "teleport.bring", payload).await;
            let _ = this.update(cx, |d, cx| {
                // The picker it was asked from, unless another browser or profile was picked since.
                let picker = d.picker.as_mut().filter(|p| p.key == key);
                match r {
                    Ok(_) => (d.close)(cx),
                    Err(e) => {
                        if let Some(p) = picker {
                            p.busy = false;
                            p.error = Some(why(&e));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, import_id: String, cx: &mut Context<Self>) {
        if self.removing.is_some() {
            return;
        }
        self.removing = Some(import_id.clone());
        self.remove_error = None;
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "teleport.remove", json!({"import_id": import_id}))
                .await;
            let _ = this.update(cx, |d, cx| {
                d.removing = None;
                d.remove_error = r.err().map(|e| why(&e));
                cx.notify();
            });
        })
        .detach();
    }

    /// The site picker for `browser`'s `profile`, made again when they change.
    fn picker_for(&mut self, browser: &str, profile: &str, cx: &mut Context<Self>) {
        let key = (browser.to_string(), profile.to_string());
        if self.picker.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let sites = Held::new(
            &self.client,
            &self.host,
            "teleport.sites",
            json!({"browser": browser, "profile": profile}),
            Default::default(),
            cx,
        );
        self.picker = Some(Picker {
            key,
            sites,
            picked: None,
            wipe: "never".into(),
            busy: false,
            error: None,
        });
    }

    fn render_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.chosen();
        let this = cx.entity().downgrade();
        let Some(p) = &self.picker else {
            return div().into_any_element();
        };
        let sites = match p.sites.loaded() {
            Loaded::Failed(e) => return error_note(e).into_any_element(),
            Loaded::Waiting => return line("Reading sites…", theme::faint()).into_any_element(),
            Loaded::Done(s) => s,
        };
        if sites.sites.is_empty() {
            return line("This profile has no cookies to bring.", theme::faint())
                .into_any_element();
        }
        let n = sites.sites.len();
        let rows: Vec<_> = sites.sites.iter().enumerate().map(|(i, s)| {
            let (this, site) = (this.clone(), s.site.clone());
            let toggle = move |_: bool, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |d, cx| d.toggle(&site, cx));
            };
            let on_row = toggle.clone();
            let mut counts = count(s.cookie_count as usize, "cookie");
            if s.storage_count > 0 {
                counts.push_str(&format!(" · {} storage", s.storage_count));
            }
            div()
                .id(SharedString::from(format!("teleport-site-{}", s.site)))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(6.))
                .text_px(12.5)
                .line_height(px(18.75))
                .cursor_pointer()
                .hover(|d| d.bg(theme::panel()))
                .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                .on_click(move |_, w, cx| on_row(true, w, cx))
                .child(
                    Checkbox::new(
                        SharedString::from(format!("teleport-check-{}", s.site)),
                        chosen.contains(&s.site),
                    )
                    .on_change(toggle),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .medium()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(s.site.clone())),
                )
                .when(s.identity_provider, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("teleport-identity-{}", s.site)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .text_px(11.)
                            .text_color(tw::amber_400())
                            .tooltip(huntaway_widgets::tooltip::text(
                                "An identity provider: bringing it can hand over the account it signs you into.",
                            ))
                            .child(icon(Icon::ShieldAlert, 12., tw::amber_400()))
                            .child(huntaway_a11y::text("identity")),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(counts)),
                )
        }).collect();
        let wipe_options = WIPE_LABELS
            .iter()
            .map(|(v, l)| SelectOption::new(*v, *l))
            .collect();
        let (pick_wipe, bring) = (this.clone(), this);
        let busy = p.busy;
        let label = if chosen.is_empty() {
            "Bring".to_string()
        } else {
            format!("Bring {}", count(chosen.len(), "site"))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .id("teleport-sites")
                    .max_h(px(256.))
                    .overflow_y_scroll()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .children(rows),
            )
            .children(p.error.clone().map(error_note))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        Select::new("teleport-wipe", p.wipe.clone(), wipe_options)
                            .map(select_style)
                            .flex_1()
                            .on_change(move |v: &SharedString, _, cx| {
                                let _ = pick_wipe.update(cx, |d, cx| {
                                    if let Some(p) = &mut d.picker {
                                        p.wipe = WIPE_LABELS
                                            .iter()
                                            .find(|w| w.0 == v.as_ref())
                                            .map_or("never", |w| w.0)
                                            .to_string();
                                    }
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("teleport-bring")
                            .disabled(chosen.is_empty() || busy)
                            .when(busy, |b| b.child(spinner(12., theme::fg())))
                            .label(label)
                            .on_click(move |_, _, cx| {
                                let _ = bring.update(cx, |d, cx| d.bring(cx));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_imports(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let imports = self.imports.value()?;
        if imports.is_empty() {
            return None;
        }
        let this = cx.entity().downgrade();
        let n = imports.len();
        let busy = self.removing.clone();
        Some(
            div()
                .mt(px(20.))
                .border_t_1()
                .border_color(theme::line())
                .pt(px(12.))
                .child(caption("Brought in").mb(px(6.)))
                .child(
                    div()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme::line())
                        .children(imports.iter().enumerate().map(|(i, im)| {
                            let (this, id) = (this.clone(), im.import_id.clone());
                            let mut when = format!(
                                "{} · {}",
                                count(im.site_count as usize, "site"),
                                time_ago(&im.created_at)
                            );
                            if let Some(e) = &im.expires_at {
                                when.push_str(&format!(" · wipes {}", time_ago(e)));
                            }
                            let spinning = busy.as_deref() == Some(im.import_id.as_str());
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .py(px(6.))
                                .text_px(12.5)
                                .line_height(px(18.75))
                                .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_color(theme::fg())
                                                .child(huntaway_a11y::text(im.label.clone())),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_px(11.)
                                                .line_height(px(16.5))
                                                .text_color(theme::faint())
                                                .child(huntaway_a11y::text(when)),
                                        ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "teleport-remove-{}",
                                        im.import_id
                                    )))
                                    .small()
                                    .ghost()
                                    .title("Remove these sign-ins from the Space")
                                    .disabled(busy.is_some())
                                    .map(|b| {
                                        if spinning {
                                            b.child(spinner(12., theme::muted()))
                                        } else {
                                            b.icon(Icon::Trash2, 12.)
                                        }
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ =
                                                this.update(cx, |d, cx| d.remove(id.clone(), cx));
                                        },
                                    ),
                                )
                        })),
                )
                .children(
                    self.remove_error
                        .clone()
                        .map(|e| div().mt(px(8.)).child(error_note(e))),
                )
                .into_any_element(),
        )
    }
}

/// A field's caption over it (`text-[11px] font-medium tracking-wide text-faint uppercase`).
fn caption(text: &str) -> gpui::Div {
    div()
        .text_px(11.)
        .line_height(px(16.5))
        .text_color(theme::faint())
        .child(text.to_uppercase())
}

impl Render for BringSignIns {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let body: AnyElement = match self.sources.loaded() {
            Loaded::Failed(e) => error_note(e).into_any_element(),
            Loaded::Waiting => line("Looking for browsers…", theme::faint()).into_any_element(),
            Loaded::Done(sources) if sources.is_empty() => line(
                "No Chrome, Chromium or Firefox profile found on this host.",
                theme::faint(),
            )
            .into_any_element(),
            Loaded::Done(sources) => {
                let source = sources
                    .iter()
                    .find(|s| Some(&s.key) == self.browser.as_ref())
                    .or(sources.first())
                    .cloned();
                let profile = source.as_ref().and_then(|s| {
                    s.profiles
                        .iter()
                        .find(|p| Some(&p.id) == self.profile.as_ref())
                        .or(s.profiles.first())
                        .cloned()
                });
                let browsers = sources
                    .iter()
                    .map(|s| SelectOption::new(s.key.clone(), s.label.clone()))
                    .collect();
                let profiles = source
                    .as_ref()
                    .map(|s| {
                        s.profiles
                            .iter()
                            .map(|p| SelectOption::new(p.id.clone(), p.label.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                let picker = match (&source, &profile) {
                    (Some(s), Some(p)) => {
                        self.picker_for(&s.key, &p.id, cx);
                        Some(self.render_picker(cx))
                    }
                    _ => None,
                };
                let (pick_browser, pick_profile) = (this.clone(), this.clone());
                let labelled = |text: &str, select: Select| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(caption(text).mb(px(4.)))
                        .child(select.map(select_style))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(labelled(
                                "Browser",
                                Select::new(
                                    "teleport-browser",
                                    source.as_ref().map(|s| s.key.clone()).unwrap_or_default(),
                                    browsers,
                                )
                                .on_change(
                                    move |v: &SharedString, _, cx| {
                                        let _ = pick_browser.update(cx, |d, cx| {
                                            d.browser = Some(v.to_string());
                                            d.profile = None;
                                            cx.notify();
                                        });
                                    },
                                ),
                            ))
                            .child(labelled(
                                "Profile",
                                Select::new(
                                    "teleport-profile",
                                    profile.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
                                    profiles,
                                )
                                .on_change(
                                    move |v: &SharedString, _, cx| {
                                        let _ = pick_profile.update(cx, |d, cx| {
                                            d.profile = Some(v.to_string());
                                            cx.notify();
                                        });
                                    },
                                ),
                            )),
                    )
                    .children(picker)
                    .into_any_element()
            }
        };
        let imports = self.render_imports(cx);
        let close = self.close.clone();
        Modal::new(
            "bring-sign-ins",
            format!("Bring sign-ins into {}", self.space.name),
            move |_, cx: &mut App| close(cx),
        )
        .child(div().mb(px(12.)).child(Para::new(
            "Copy cookies and local storage for the sites you pick from a browser on this host into the Space, so its \
             browser starts out signed in. Saved passwords aren't moved. Anything that controls the Space can use \
             these sessions.",
            theme::muted(),
            12.5,
            18.75,
        )))
        .child(body)
        .children(imports)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_say_one_or_many() {
        assert_eq!(count(1, "site"), "1 site");
        assert_eq!(count(3, "cookie"), "3 cookies");
        assert_eq!(count(0, "site"), "0 sites");
    }
}
