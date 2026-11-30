//! links.tsx: a task's preview dot, branch, pull request and failed checks, as cards and rows show them. Their links
//! open in a new tab ([`open_url`]); a press on one doesn't reach the card it's on.
//!
//! [`open_url`] is how every link of the UI opens: GPUI's `cx.open_url` is a bare `window.open(url)` on the web, which
//! gives the opened page `window.opener` (it could send the board's tab elsewhere) and the board's address as its
//! referrer. The web build sets an opener with `noopener,noreferrer`, as the React app's links have
//! ([`set_url_opener`]); natively `cx.open_url` is the system's browser. Clippy's `disallowed-methods` (clippy.toml)
//! keeps `App::open_url` out of every other place.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, ClipboardItem, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*,
    px,
};

use crate::a11y::A11yExt as _;
use crate::theme::{self, tw};
use crate::{Icon, Status, icon};

struct UrlOpener(Rc<dyn Fn(&str)>);
impl gpui::Global for UrlOpener {}

/// Sets how links open (the web build, at start: a new tab with no `window.opener` and no referrer).
pub fn set_url_opener(cx: &mut App, f: impl Fn(&str) + 'static) {
    cx.set_global(UrlOpener(Rc::new(f)));
}

/// Whether `url` may be opened as a link: not a script (`javascript:`, `vbscript:`) nor a `data:` page, which would run
/// as the board's own page in the new tab (the React app's Markdown drops them; React refuses `javascript:` links). The
/// scheme is read as a browser reads it: leading spaces and controls skipped, tabs and line breaks dropped.
pub fn openable(url: &str) -> bool {
    let url = url.trim_start_matches(|c: char| c <= ' ');
    let Some((scheme, _)) = url.split_once(':') else {
        return true;
    };
    let scheme: String = scheme
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .to_ascii_lowercase();
    !matches!(scheme.as_str(), "javascript" | "vbscript" | "data")
}

/// Opens `url` as a link: the page's own way where the web build set one ([`set_url_opener`]), else GPUI's (the
/// system's browser). A script's or a `data:` URL isn't opened ([`openable`]).
pub fn open_url(cx: &App, url: &str) {
    if !openable(url) {
        log::warn!("not opening {url:?}: not a link to a page");
        return;
    }
    match cx.try_global::<UrlOpener>() {
        Some(o) => (o.0.clone())(url),
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place GPUI's own opener is used: natively, or before the web build sets its own"
        )]
        None => cx.open_url(url),
    }
}

/// "#12" for a GitHub-style pull request URL, else the URL (`prLabel`).
pub fn pr_label(url: &str) -> String {
    url.split("/pull/")
        .nth(1)
        .map(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .filter(|n| !n.is_empty())
        .map_or_else(|| url.to_string(), |n| format!("#{n}"))
}

/// A link that opens `url` in a new tab, without the press reaching what it's on.
fn link(id: impl Into<ElementId>, url: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Link)
        .child(crate::a11y::open(
            crate::a11y::Node::new(crate::a11y::Role::Link)
                .attr("href", url.clone())
                .attr("target", "_blank"),
        ))
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            open_url(cx, &url);
        })
}

/// Green when the preview answers 200 (`up`), amber until then; links to it (`PreviewDot`). `label` adds "preview".
pub fn preview_dot(url: impl Into<SharedString>, up: bool, label: bool) -> impl IntoElement {
    let url = url.into();
    let title: SharedString = if up {
        format!("Preview is up: {url}")
    } else {
        format!("Preview isn't running yet: {url}")
    }
    .into();
    link("preview", url)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .hover(|s| s.text_color(theme::fg()))
        .tooltip(crate::tooltip::text(title))
        .child(div().flex_none().size(px(8.)).rounded_full().bg(if up {
            tw::emerald_400()
        } else {
            tw::amber_400()
        }))
        .when(label, |d| d.child(crate::a11y::text("preview")))
}

/// A task's pull request as an icon (with `label`, also its number) that links to it (`PrIcon`).
pub fn pr_icon(
    url: impl Into<SharedString>,
    label: bool,
    color: impl Into<gpui::Hsla>,
) -> impl IntoElement {
    let url = url.into();
    let color = color.into();
    let name = pr_label(&url);
    link("pr", url.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_color(color)
        .tooltip(crate::tooltip::text(format!("Pull request {name}: {url}")))
        .child(icon(Icon::GitPullRequest, 11., color))
        .when(label, |d| d.child(crate::a11y::text(name)))
}

/// A red mark for a task whose pull request has failed checks, naming them (`ChecksMark`).
pub fn checks_mark(url: &str, failed: &[String], more_failed: usize) -> impl IntoElement {
    let n = failed.len() + more_failed;
    let mut names = failed.join(", ");
    if more_failed > 0 {
        names += &format!(" and {more_failed} more");
    }
    let title = format!(
        "{n} check{} failed on {}: {names}",
        if n == 1 { "" } else { "s" },
        pr_label(url)
    );
    let node = crate::a11y::Node::new(crate::a11y::Role::Text).title(title.clone());
    div()
        .id("checks")
        .flex()
        .flex_none()
        .items_center()
        .tooltip(crate::tooltip::text(title))
        .child(icon(Icon::CircleX, 11., tw::red_400()))
        .a11y(node)
}

/// A task's branch as just an icon: hover shows it, a click copies it, and it shows a tick for a moment
/// (`BranchIcon`).
#[derive(IntoElement)]
pub struct BranchIcon {
    branch: SharedString,
    color: gpui::Hsla,
}

impl BranchIcon {
    pub fn new(branch: impl Into<SharedString>, color: impl Into<gpui::Hsla>) -> Self {
        Self {
            branch: branch.into(),
            color: color.into(),
        }
    }
}

impl RenderOnce for BranchIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let copied = window.use_keyed_state(
            SharedString::from(format!("branch-state-{}", self.branch)),
            cx,
            |_, _| false,
        );
        let is_copied = *copied.read(cx);
        let branch = self.branch.clone();
        let color = if is_copied {
            theme::status(Status::Done).into()
        } else {
            self.color
        };
        let title = if is_copied {
            format!("Copied {branch}")
        } else {
            format!("{branch} (click to copy)")
        };
        div()
            .id(SharedString::from(format!("branch-{}", self.branch)))
            .flex()
            .flex_none()
            .items_center()
            .tooltip(crate::tooltip::text(title))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(branch.to_string()));
                copied.update(cx, |c, cx| {
                    *c = true;
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1200))
                            .await;
                        this.update(cx, |c, cx| {
                            *c = false;
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                });
            })
            .child(icon(
                if is_copied {
                    Icon::Check
                } else {
                    Icon::GitBranch
                },
                11.,
                color,
            ))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[gpui::test]
    fn links_open_the_pages_own_way_where_it_set_one(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| open_url(cx, "https://a.example/"));
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/"));
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        cx.update(|cx| {
            let opened = opened.clone();
            set_url_opener(cx, move |url| opened.borrow_mut().push(url.to_owned()));
            open_url(cx, "https://b.example/");
        });
        assert_eq!(*opened.borrow(), ["https://b.example/"]);
        // Not GPUI's.
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/"));
        cx.update(|cx| open_url(cx, " java\tscript:alert(1)"));
        assert_eq!(opened.borrow().len(), 1);
    }

    #[test]
    fn scripts_and_data_pages_arent_links() {
        for url in [
            "https://github.com/o/r/pull/1",
            "http://localhost:3000/",
            "mailto:a@b.example",
            "file:///tmp/a.html",
            "/t/HE-1",
            "javascript",
        ] {
            assert!(openable(url), "{url}");
        }
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "  javascript:alert(1)",
            "\u{1}javascript:alert(1)",
            "java\nscript:alert(1)",
            "vbscript:x",
            "data:text/html,<b>x</b>",
        ] {
            assert!(!openable(url), "{url}");
        }
    }

    #[test]
    fn pull_request_labels() {
        assert_eq!(pr_label("https://github.com/o/r/pull/12"), "#12");
        assert_eq!(pr_label("https://github.com/o/r/pull/12/files"), "#12");
        assert_eq!(
            pr_label("https://gitlab.example/o/r/-/merge_requests/3"),
            "https://gitlab.example/o/r/-/merge_requests/3"
        );
        assert_eq!(
            pr_label("https://github.com/o/r/pull/"),
            "https://github.com/o/r/pull/"
        );
    }
}
