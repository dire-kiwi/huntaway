//! The guide (apps/web's `components/settings/Guide.tsx`, `GuideLink.tsx` and `src/guide.ts`): docs/guide/*.md shown
//! in the app at `/guide/<page>`, a page at a time, with its pages and the open page's sections in a column beside it
//! (a menu in the header in the narrow layout), and the page on GitHub. A link to another place in the guide opens it
//! in the app (and its heading, scrolled to); one out of it opens a new tab: a web address, or the repository's file on
//! GitHub. Inline code that names a page (`hosts.md`) is a link to it.
//!
//! The pages are the repository's own files, built in (`include_str!`), where the React app loads each as a chunk of its
//! own.

use gpui::{
    App, Context, Entity, FontWeight, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Styled, Window, div, point, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::route::{self, Route};
use std::rc::Rc;

use huntaway_markdown::{LinkTarget, Markdown, Options};
use huntaway_widgets::controls::MenuButton;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme;
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};

use crate::app::AppState;

/// The guide's pages in order, with the names the app lists them under (`GUIDE_PAGES`).
pub const PAGES: [(&str, &str); 16] = [
    ("board", "Using the board"),
    ("concepts", "Concepts"),
    ("agents", "Agents"),
    ("github", "Pull requests and checks"),
    ("integrations", "Asana and automations"),
    ("workflows", "Workflows"),
    ("learning", "Learning a project, or anything else"),
    ("assistant", "The personal assistant"),
    ("server", "Running a server"),
    ("hosts", "Hosts"),
    ("spaces", "Spaces"),
    ("browser", "A task's browser"),
    ("images", "Generated images"),
    ("desktop", "The desktop app and releases"),
    ("switching", "Switching from the old server"),
    ("mobile", "Phones"),
];

/// Where the guide's links to the rest of the repository (READMEs, design notes) go.
pub const REPO_URL: &str = "https://github.com/dire-kiwi/huntaway/blob/main/";

/// Page `page`'s Markdown, or none for a page the guide doesn't have.
pub fn source(page: &str) -> Option<&'static str> {
    Some(match page {
        "board" => include_str!("../../../../docs/guide/board.md"),
        "concepts" => include_str!("../../../../docs/guide/concepts.md"),
        "agents" => include_str!("../../../../docs/guide/agents.md"),
        "github" => include_str!("../../../../docs/guide/github.md"),
        "integrations" => include_str!("../../../../docs/guide/integrations.md"),
        "workflows" => include_str!("../../../../docs/guide/workflows.md"),
        "learning" => include_str!("../../../../docs/guide/learning.md"),
        "assistant" => include_str!("../../../../docs/guide/assistant.md"),
        "server" => include_str!("../../../../docs/guide/server.md"),
        "hosts" => include_str!("../../../../docs/guide/hosts.md"),
        "spaces" => include_str!("../../../../docs/guide/spaces.md"),
        "browser" => include_str!("../../../../docs/guide/browser.md"),
        "images" => include_str!("../../../../docs/guide/images.md"),
        "desktop" => include_str!("../../../../docs/guide/desktop.md"),
        "switching" => include_str!("../../../../docs/guide/switching.md"),
        "mobile" => include_str!("../../../../docs/guide/mobile.md"),
        _ => return None,
    })
}

pub fn is_page(page: &str) -> bool {
    PAGES.iter().any(|(p, _)| *p == page)
}

/// A heading's anchor, as GitHub makes it: lower case, punctuation dropped, spaces as dashes.
pub fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '_' || *c == '-')
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// A `##` heading's text (`/^##\s+(.+?)\s*#*\s*$/`), as written.
fn h2(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("##")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let t = rest.trim().trim_end_matches('#').trim_end();
    (!t.is_empty()).then_some(t)
}

/// Text as it reads: without the marks of code, emphasis and links (`[text](url)` is its text).
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let link = after.find(']').and_then(|close| {
            let tail = &after[close + 1..];
            let end = tail.strip_prefix('(')?.find(')')?;
            Some((close, close + 1 + 1 + end + 1))
        });
        match link {
            Some((close, end)) => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..close]);
                rest = &after[end..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.chars()
        .filter(|c| !matches!(c, '`' | '*' | '_'))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The page's `##` headings (not those in code blocks), for its table of contents: `(text, id)`.
pub fn headings(markdown: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut fenced = false;
    for line in markdown.split('\n') {
        if is_fence(line) {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if let Some(h) = h2(line) {
            let text = plain(h);
            let id = slug(&text);
            out.push((text, id));
        }
    }
    out
}

/// Where a link goes (`GuideLink`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideLink {
    /// Another place in the guide.
    Page { page: String, hash: Option<String> },
    /// A page outside the app: a web address, or a file of the repository on GitHub.
    External(String),
}

/// Where a link on guide page `page` goes (`guideLink`): `workflows.md#column`, `#telegram`, `../threads.md`, a URL.
pub fn guide_link(href: &str, page: &str) -> GuideLink {
    let scheme = href.find(':').is_some_and(|i| {
        let s = &href[..i];
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    if scheme {
        return GuideLink::External(href.into());
    }
    let (path, hash) = match href.find('#') {
        Some(i) => (&href[..i], Some(&href[i + 1..]).filter(|h| !h.is_empty())),
        None => (href, None),
    };
    let hash = hash.map(str::to_owned);
    if path.is_empty() {
        return GuideLink::Page {
            page: page.into(),
            hash,
        };
    }
    let file = resolve(&format!("docs/guide/{page}.md"), path);
    if let Some(p) = file
        .strip_prefix("docs/guide/")
        .and_then(|f| f.strip_suffix(".md"))
        .filter(|p| !p.contains('/') && is_page(p))
    {
        return GuideLink::Page {
            page: p.into(),
            hash,
        };
    }
    GuideLink::External(format!(
        "{REPO_URL}{file}{}",
        hash.map(|h| format!("#{h}")).unwrap_or_default()
    ))
}

/// `decodeURIComponent`, keeping a malformed escape as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (
            b[i],
            s.get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok()),
        ) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// `path` relative to file `from`, both from the top of the repository.
fn resolve(from: &str, path: &str) -> String {
    let mut parts: Vec<&str> = if path.starts_with('/') {
        vec![]
    } else {
        let mut p: Vec<&str> = from.split('/').collect();
        p.pop();
        p
    };
    for part in path.split('/') {
        match part {
            ".." => {
                parts.pop();
            }
            "" | "." => {}
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// The guide page that inline code names as a file (`hosts.md`, `docs/guide/hosts.md`), so it can link there.
pub fn named_page(code: &str) -> Option<&'static str> {
    let c = code.trim();
    let c = c.strip_prefix("docs/guide/").unwrap_or(c);
    let name = c.strip_suffix(".md")?;
    if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_lowercase()) {
        return None;
    }
    PAGES.iter().map(|(p, _)| *p).find(|p| *p == name)
}

/// The page's Markdown with inline code that names a page made a link to it (`GuideCode`: `<a><code>…</code></a>`),
/// outside code blocks and links.
pub fn linked_code(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut fenced = false;
    for (i, line) in markdown.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if is_fence(line) {
            fenced = !fenced;
        }
        if fenced || is_fence(line) || !line.contains('`') {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(open) = rest.find('`') {
            let Some(len) = rest[open + 1..].find('`') else {
                break;
            };
            let code = &rest[open + 1..open + 1 + len];
            let end = open + 1 + len + 1;
            let in_link = rest[..open].ends_with('[');
            out.push_str(&rest[..open]);
            match named_page(code).filter(|_| !in_link && !code.is_empty()) {
                Some(p) => out.push_str(&format!("[`{code}`]({p}.md)")),
                None => out.push_str(&rest[open..end]),
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
    }
    out
}

/// The column of pages (`nav`): each `py-1` on a 13px line, 27.5px, and under the open one its sections, `py-0.5` on
/// 12px lines, 22px, `my-1`; `(gap, height, row)` for a stack placed where Chromium snaps it.
fn nav_rows(
    page: &str,
    sections: &[(String, String)],
    go: &(impl Fn(&str, Option<String>, &mut App) + Clone + 'static),
) -> Vec<(f32, f32, gpui::AnyElement)> {
    let mut rows = vec![];
    for &(p, title) in PAGES.iter() {
        let current = p == page;
        let open = go.clone();
        rows.push((
            0.,
            27.5,
            div()
                .id(SharedString::from(format!("guide-{p}")))
                .size_full()
                .rounded(px(6.))
                .px(px(8.))
                .pt(px(4.))
                .text_px(13.)
                .line_height(px(19.5))
                .cursor_pointer()
                .map(|d| {
                    if current {
                        d.bg(theme::raised()).text_color(theme::fg())
                    } else {
                        d.text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .on_click(move |_, _, cx| open(p, None, cx))
                .child(title)
                .a11y({
                    let n = Node::new(Role::Link)
                        .text(title)
                        .attr("href", format!("/guide/{p}"));
                    if current {
                        n.attr("aria-current", "page")
                    } else {
                        n
                    }
                })
                .into_any_element(),
        ));
        if !current {
            continue;
        }
        for (i, (text, id)) in sections.iter().enumerate() {
            let (open, id, id_attr) = (go.clone(), id.clone(), id.clone());
            rows.push((
                if i == 0 { 4. } else { 0. },
                22.,
                div()
                    .size_full()
                    .ml(px(8.))
                    .border_l_1()
                    .border_color(theme::line())
                    .pl(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(format!("guide-h-{id}")))
                            .rounded(px(4.))
                            .px(px(8.))
                            .pt(px(2.))
                            .text_px(12.)
                            .line_height(px(18.))
                            .truncate()
                            .text_color(theme::faint())
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::fg()))
                            .on_click(move |_, _, cx| open(p, Some(id.clone()), cx))
                            .child(text.clone())
                            .titled(
                                Node::new(Role::Link)
                                    .text(text.clone())
                                    .attr("href", format!("/guide/{p}#{id_attr}")),
                                text.clone(),
                            ),
                    )
                    .into_any_element(),
            ));
        }
        if !sections.is_empty() {
            rows.push((4., 0., div().into_any_element()));
        }
    }
    rows
}

/// The guide's page (`Guide`): kept by the shell while the route is the guide.
pub struct GuidePage {
    app: Entity<AppState>,
    page: String,
    md: Option<Entity<Markdown>>,
    scroll: ScrollHandle,
    /// The heading to scroll to once the page is laid out (a link's `#…`).
    hash: Option<String>,
    /// The address bar's `#…` as last seen: a new one (the page opened at a heading, Back between two headings) is
    /// scrolled to, or the top for none.
    seen_hash: Option<String>,
}

impl GuidePage {
    pub fn new(app: Entity<AppState>, page: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut g = GuidePage {
            app,
            page: String::new(),
            md: None,
            scroll: ScrollHandle::new(),
            hash: None,
            seen_hash: None,
        };
        g.set_page(page, cx);
        g
    }

    /// The route's page (its first when there's none).
    pub fn set_page(&mut self, page: Option<String>, cx: &mut Context<Self>) {
        let page = page
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| PAGES[0].0.to_owned());
        if page == self.page && (self.md.is_some() || !is_page(&page)) {
            return;
        }
        self.page = page.clone();
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.seen_hash = None;
        self.md = source(&page).map(|text| {
            let me = cx.entity().downgrade();
            let from = page.clone();
            cx.new(|cx| {
                let mut md = Markdown::new(
                    linked_code(text),
                    Options {
                        task_refs: false,
                        link_attrs: Some(Rc::new({
                            let from = page.clone();
                            move |target| link_attrs(target, &from)
                        })),
                        ..Options::default()
                    },
                    cx,
                );
                md.on_link(move |target, _, cx| {
                    let LinkTarget::Url(href) = target else {
                        return;
                    };
                    let link = guide_link(href, &from);
                    let _ = me.update(cx, |g, cx| g.open(link, cx));
                });
                md
            })
        });
        cx.notify();
    }

    /// Opens a link: another page of the guide (and its heading), or a page outside it in a new tab (`openGuide`).
    fn open(&mut self, link: GuideLink, cx: &mut Context<Self>) {
        match link {
            GuideLink::External(url) => huntaway_widgets::links::open_url(cx, &url),
            GuideLink::Page { page, hash } => {
                let url = format!(
                    "{}{}",
                    route::href(&Route::Guide {
                        page: Some(page.clone())
                    }),
                    hash.as_ref().map(|h| format!("#{h}")).unwrap_or_default()
                );
                self.hash = hash;
                if page == self.page {
                    // The same page: the URL changes, so Back comes back, and the page scrolls.
                    if self.hash.is_none() {
                        self.scroll.set_offset(point(px(0.), px(0.)));
                    }
                } else {
                    self.set_page(Some(page), cx);
                }
                self.app.read(cx).router.navigate(&url, false);
                self.app.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        }
    }

    /// Scrolls to the heading the last link named, once the page has been laid out (`scrollToHeading`, with the
    /// heading's `scroll-mt-4`).
    fn scroll_to_hash(&mut self, cx: &mut Context<Self>) {
        let (Some(hash), Some(md)) = (self.hash.clone(), self.md.clone()) else {
            return;
        };
        let md = md.read(cx);
        if md.laid_height().is_none() {
            cx.notify();
            return;
        }
        self.hash = None;
        let text = source(&self.page).map(headings).unwrap_or_default();
        let Some((want, _)) = text.into_iter().find(|(_, id)| *id == hash) else {
            return;
        };
        let top = (0..)
            .map_while(|i| md.block(i))
            .find(|(_, t)| t.trim() == want)
            .map(|(b, _)| b.origin.y);
        let Some(top) = top else {
            return;
        };
        let view = self.scroll.bounds();
        let offset = self.scroll.offset();
        let into = top - (view.origin.y + offset.y) - px(16.);
        let max = self.scroll.max_offset().y;
        self.scroll
            .set_offset(point(offset.x, -into.max(px(0.)).min(max)));
        cx.notify();
    }
}

/// A link's attributes on the guide's page (`GuideAnchor`): one in the guide is its address in the app, one out of it
/// opens in a new tab.
fn link_attrs(target: &LinkTarget, page: &str) -> Vec<(SharedString, SharedString)> {
    let LinkTarget::Url(href) = target else {
        return huntaway_markdown::default_link_attrs(target);
    };
    match guide_link(href, page) {
        GuideLink::Page { page, hash } => vec![(
            "href".into(),
            format!(
                "{}{}",
                route::href(&Route::Guide { page: Some(page) }),
                hash.map(|h| format!("#{h}")).unwrap_or_default()
            )
            .into(),
        )],
        GuideLink::External(url) => huntaway_markdown::default_link_attrs(&LinkTarget::Url(url)),
    }
}

impl Render for GuidePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The address bar's heading, when it changes: on opening the page at one, and Back or Forward between them.
        let hash = self.app.read(cx).router.location.with(|l| l.hash.clone());
        if self.seen_hash.as_ref() != Some(&hash) {
            self.seen_hash = Some(hash.clone());
            match hash.strip_prefix('#').filter(|h| !h.is_empty()) {
                Some(h) => self.hash = Some(percent_decode(h)),
                None => {
                    self.hash = None;
                    self.scroll.set_offset(point(px(0.), px(0.)));
                }
            }
        }
        if self.hash.is_some() {
            cx.on_next_frame(window, |g, _, cx| g.scroll_to_hash(cx));
        }
        let narrow = huntaway_widgets::narrow(window);
        let page = self.page.clone();
        let me = cx.entity().downgrade();
        let go = move |to: &str, hash: Option<String>, cx: &mut App| {
            let link = GuideLink::Page {
                page: to.to_owned(),
                hash,
            };
            let _ = me.update(cx, |g, cx| g.open(link, cx));
        };
        let github = format!("{REPO_URL}docs/guide/{page}.md");
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(48.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(if narrow { 12. } else { 20. }))
            .when(narrow, |d| {
                d.child(MenuButton::new(|_, _, cx| crate::app::open_drawer(cx)))
            })
            .child(div().text_px(14.).semibold().child("Guide"))
            .when(narrow, |d| {
                let go = go.clone();
                d.child(
                    div().flex().min_w_0().child(
                        Select::new(
                            "guide-page",
                            SharedString::from(page.clone()),
                            PAGES
                                .iter()
                                .map(|(p, t)| SelectOption::new(*p, *t))
                                .collect(),
                        )
                        .aria_label("Guide page")
                        .min_w_0()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::panel())
                        .px(px(8.))
                        .py(px(4.))
                        .text_px(12.)
                        .line_height(px(18.))
                        .on_change(move |v, _, cx| go(v, None, cx)),
                    ),
                )
            })
            .child(
                div()
                    .id("guide-github")
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::fg()))
                    .on_click({
                        let github = github.clone();
                        move |_, _, cx| huntaway_widgets::links::open_url(cx, &github)
                    })
                    .when(!narrow, |d| {
                        d.child(sized_text(
                            window,
                            "On GitHub",
                            theme::SANS,
                            12.,
                            FontWeight::NORMAL,
                        ))
                        .child(sized_text(
                            window,
                            " ",
                            theme::SANS,
                            12.,
                            FontWeight::NORMAL,
                        ))
                    })
                    .child(icon(Icon::ExternalLink, 12., theme::muted()))
                    .child(window_controls::no_drag())
                    .titled(
                        Node::new(Role::Link)
                            .attr("href", github)
                            .attr("target", "_blank"),
                        "This page on GitHub",
                    ),
            )
            .children(window_controls::bar_end(20.));
        let sections = source(&page).map(headings).unwrap_or_default();
        let nav = (!narrow).then(|| {
            div()
                .id("guide-pages")
                .flex_none()
                .w(px(240.))
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(theme::line())
                .p(px(8.))
                .child(crate::settings::parts::stack_gaps(
                    0.,
                    nav_rows(&page, &sections, &go),
                ))
                .a11y(Node::new(Role::Navigation).name("Guide pages"))
        });
        let body = match &self.md {
            Some(md) => div()
                .mx_auto()
                .w_full()
                .max_w(px(896.))
                .child(md.clone())
                .into_any_element(),
            None => div()
                .text_px(13.)
                .line_height(px(19.5))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "The guide has no page \u{201c}{page}\u{201d}."
                )))
                .into_any_element(),
        };
        huntaway_widgets::text::page(div())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(theme::bg())
            .child(header)
            .child(
                div().flex().flex_1().min_h_0().children(nav).child(
                    div()
                        .id("guide-main")
                        .min_w_0()
                        .flex_1()
                        .h_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .px(px(if narrow { 16. } else { 32. }))
                        .py(px(24.))
                        .child(body)
                        .a11y(Node::new(Role::Main).scroll_handle(&self.scroll)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_built_in() {
        for (p, _) in PAGES {
            assert!(source(p).is_some_and(|s| !s.is_empty()), "{p}");
        }
        assert_eq!(source("nope"), None);
    }

    #[test]
    fn slugs_as_github_makes_them() {
        assert_eq!(slug("A task's browser"), "a-tasks-browser");
        assert_eq!(slug("  Telegram, and more  "), "telegram-and-more");
        assert_eq!(slug("snake_case and dash-es"), "snake_case-and-dash-es");
        assert_eq!(slug("Two  spaces"), "two--spaces");
    }

    #[test]
    fn headings_skip_code_and_lose_their_marks() {
        let md = "# Title\n\n## One `code` *em*\n\n```sh\n## not a heading\n```\n\n### Three\n## [Linked](x.md) ##\n##no";
        assert_eq!(
            headings(md),
            vec![
                ("One code em".to_string(), "one-code-em".to_string()),
                ("Linked".to_string(), "linked".to_string()),
            ]
        );
    }

    #[test]
    fn links_go_in_the_guide_or_out_of_it() {
        let page = |p: &str, h: Option<&str>| GuideLink::Page {
            page: p.into(),
            hash: h.map(str::to_owned),
        };
        assert_eq!(
            guide_link("workflows.md#column", "board"),
            page("workflows", Some("column"))
        );
        assert_eq!(
            guide_link("#telegram", "assistant"),
            page("assistant", Some("telegram"))
        );
        assert_eq!(guide_link("./hosts.md", "board"), page("hosts", None));
        assert_eq!(
            guide_link("../guide/spaces.md", "board"),
            page("spaces", None)
        );
        assert_eq!(
            guide_link("../threads.md", "board"),
            GuideLink::External(format!("{REPO_URL}docs/threads.md"))
        );
        assert_eq!(
            guide_link("../../README.md#install", "board"),
            GuideLink::External(format!("{REPO_URL}README.md#install"))
        );
        assert_eq!(
            guide_link("nope.md", "board"),
            GuideLink::External(format!("{REPO_URL}docs/guide/nope.md"))
        );
        assert_eq!(
            guide_link("https://example.com/a:b", "board"),
            GuideLink::External("https://example.com/a:b".into())
        );
        assert_eq!(
            guide_link("mailto:x@y", "board"),
            GuideLink::External("mailto:x@y".into())
        );
    }

    #[test]
    fn code_that_names_a_page_links_to_it() {
        assert_eq!(named_page("hosts.md"), Some("hosts"));
        assert_eq!(named_page(" docs/guide/spaces.md "), Some("spaces"));
        assert_eq!(named_page("nope.md"), None);
        assert_eq!(named_page("hosts"), None);
        assert_eq!(
            linked_code(
                "See `hosts.md` and `x.md`, [`spaces.md`](spaces.md).\n```\n`hosts.md`\n```"
            ),
            "See [`hosts.md`](hosts.md) and `x.md`, [`spaces.md`](spaces.md).\n```\n`hosts.md`\n```"
        );
    }
}
