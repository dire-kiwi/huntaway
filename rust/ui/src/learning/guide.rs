//! A subject's guide (apps/web's `components/learning/guide/GuideView.tsx` and `GuideMarkdown.tsx`): its pages listed
//! beside the one being read (a menu over it under 760 pixels), the page as Markdown with the board's fences (`editor`:
//! an [`EditorBlock`]; `answer`: folded behind "Show the answer"; `mermaid`: the diagram as an image, its source while
//! it's drawn or when it can't be), and under each of its top-level blocks the questions asked about it. Selecting some
//! of its text offers to ask about it.
//!
//! The page is cut at its top-level blocks ([`huntaway_markdown::parse::top_blocks`]): a run of ordinary blocks is one
//! [`Markdown`] view (in `.guide-prose`'s sizes), each special fence and each block's questions an element between
//! them, with the margins between them collapsed as a browser collapses them. Not done: the passages asked about aren't
//! marked in the text (the CSS Custom Highlight API's `::highlight(guide-asked)`), and clicking one doesn't point at its
//! question.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, ImageSource, IntoElement, ParentElement, Pixels,
    Point, Render, SharedString, Styled, Task, Window, div, img, prelude::*, px, relative,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_markdown::parse::{TopBlock, top_blocks};
use huntaway_markdown::{Markdown, Options};
use huntaway_protocol::contracts::{
    ANSWER_FENCE, EDITOR_FENCE, GUIDE_QUOTE_MAX, GuideComment, GuidePage, LearningGuide,
    LearningSubject,
};
use huntaway_protocol::domain::learning_guide::{awaits_answer, file_ref_text, parse_editor_fence};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::error_box;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::editor::EditorBlock;
use super::text::{Block, docs_route, place};
use super::thread::{AskBox, CommentThread, Draft};
use crate::app::{AppState, error_text};

/// Below this width the list of pages is a menu above the page rather than a column beside it.
const BESIDE: f32 = 760.;
/// How much of what comes before a passage is kept with it.
const BEFORE: usize = 60;

/// guide-prose's body size, and the margins of a block (top, bottom) as `.prose-sm` gives them at that size.
const BODY: f32 = 14.5;

fn em(px: f32, base: f32, size: f32) -> f32 {
    px / base * size
}

/// A block's margins in the page, by what its source starts with (prose-sm's, at the guide's 14.5px; a fence of code
/// is `not-prose my-3`).
fn margins_of(source: &str, fence: bool) -> (f32, f32) {
    if fence {
        return (12., 12.);
    }
    let t = source.trim_start();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with([' ', '\t']) {
        return match hashes {
            1 => (0., 0.6 * BODY * 1.7),
            2 => (1.8 * BODY * 1.3, em(16., 20., BODY * 1.3)),
            3 => (em(28., 18., BODY * 1.1), em(8., 18., BODY * 1.1)),
            4 => (em(20., 14., BODY), em(8., 14., BODY)),
            _ => (0., 0.),
        };
    }
    if t.starts_with('>') {
        return (em(24., 18., BODY), em(24., 18., BODY));
    }
    if t.starts_with("---") || t.starts_with("***") || t.starts_with("___") {
        return (em(40., 14., BODY), em(40., 14., BODY));
    }
    if t.starts_with('|') {
        return (em(24., 14., BODY), em(24., 14., BODY));
    }
    (em(16., 14., BODY), em(16., 14., BODY))
}

/// What a page is drawn as, between its top-level blocks.
enum Seg {
    /// A run of ordinary blocks: its source, and the top-level blocks it covers.
    Md {
        source: String,
        blocks: std::ops::Range<usize>,
    },
    Editor {
        block: usize,
        meta: String,
    },
    Answer {
        block: usize,
        text: String,
    },
    Mermaid {
        source: String,
    },
    /// The questions of a block (`None`: those the page has no place for), and the draft written there.
    Slot(Option<usize>),
}

/// What is selected in the page, to ask about: where the offer goes, and what it would ask of.
struct Pick {
    at: Point<Pixels>,
    block: Option<usize>,
    quote: String,
    before: String,
}

/// A Mermaid diagram as drawn: the image and its width, or why it couldn't be.
enum Drawn {
    Drawing,
    Image(std::sync::Arc<gpui::Image>, f32),
    Failed(String),
}

pub struct GuideView {
    app: Entity<AppState>,
    client: Client,
    host: String,
    subject: LearningSubject,
    page: Option<String>,
    on_page: super::OnPage,
    query: Query,
    draft: Option<Draft>,
    active: Option<String>,
    pick: Option<Pick>,
    /// The open page's top-level blocks, as last drawn (for a selection made from the accessibility mirror).
    blocks: Vec<Block>,
    /// The Markdown views of the page's runs, by page and source.
    mds: HashMap<String, Entity<Markdown>>,
    editors: HashMap<String, Entity<EditorBlock>>,
    threads: HashMap<String, Entity<CommentThread>>,
    ask: Option<(Draft, Entity<AskBox>)>,
    answers_open: std::collections::HashSet<String>,
    diagrams: HashMap<String, Drawn>,
    width: huntaway_widgets::popover::Measured,
    article: huntaway_widgets::popover::Measured,
    _follow: Task<()>,
    _observe: gpui::Subscription,
}

impl GuideView {
    pub fn new(
        app: Entity<AppState>,
        client: Client,
        host: String,
        subject: LearningSubject,
        page: Option<String>,
        on_page: super::OnPage,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = client.query(
            &host,
            "learning.guide",
            json!({ "id": subject.id }),
            QueryOptions::default(),
        );
        let state = query.state.clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            client,
            host,
            subject,
            page,
            on_page,
            query,
            draft: None,
            active: None,
            pick: None,
            blocks: Vec::new(),
            mds: HashMap::new(),
            editors: HashMap::new(),
            threads: HashMap::new(),
            ask: None,
            answers_open: Default::default(),
            diagrams: HashMap::new(),
            width: Default::default(),
            article: Default::default(),
            _follow: follow,
            _observe: observe,
        }
    }

    pub fn set_page(&mut self, page: Option<String>, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.draft = None;
            self.pick = None;
            cx.notify();
        }
    }

    pub fn set_subject(&mut self, s: LearningSubject, cx: &mut Context<Self>) {
        if self.subject != s {
            self.subject = s;
            cx.notify();
        }
    }

    pub fn set_draft(&mut self, d: Option<Draft>, cx: &mut Context<Self>) {
        self.draft = d;
        self.pick = None;
        cx.notify();
    }

    pub fn set_active(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.active != id {
            self.active = id;
            cx.notify();
        }
    }

    /// Whether every editor on the page has read its file (for screenshots).
    pub fn settled(&self, cx: &App) -> bool {
        let g = self.query.state.get();
        g.value.is_some() && self.editors.values().all(|e| e.read(cx).read_done)
    }

    fn can_ask(&self) -> bool {
        self.subject.task_id.is_some()
    }

    fn md(&mut self, key: String, source: &str, cx: &mut Context<Self>) -> Entity<Markdown> {
        if let Some(m) = self.mds.get(&key) {
            return m.clone();
        }
        let src = SharedString::from(source.to_owned());
        let guide = cx.entity().downgrade();
        let md = cx.new(|cx| {
            let mut m = Markdown::new(
                src,
                Options {
                    highlight_code: true,
                    guide: true,
                    ..Options::default()
                },
                cx,
            );
            m.on_link(|target, _, cx| {
                if let huntaway_markdown::LinkTarget::Url(u) = target {
                    huntaway_widgets::links::open_url(cx, u)
                }
            });
            // Text selected from the accessibility mirror offers to ask about it, as a mouse's selection does, under
            // the paragraph it's in.
            let (me, guide) = (cx.entity().downgrade(), guide.clone());
            m.on_select(move |_, cx| {
                let at = me
                    .upgrade()
                    .and_then(|m| {
                        let m = m.read(cx);
                        let (a, _) = m.selection_range()?;
                        m.block(a.block).map(|(b, _)| b.bottom_left())
                    })
                    .unwrap_or_default();
                let _ = guide.update(cx, |g, cx| {
                    let blocks = g.blocks.clone();
                    g.read_selection(at, &blocks, cx);
                });
            });
            m
        });
        self.mds.insert(key, md.clone());
        md
    }

    /// The selection in the page's text, read as the mouse is let go: what "Ask about this" would ask of.
    fn read_selection(&mut self, at: Point<Pixels>, blocks: &[Block], cx: &mut Context<Self>) {
        if !self.can_ask() {
            return;
        }
        let selected = self.mds.values().find_map(|m| {
            let m = m.read(cx);
            m.selected_text().map(|t| {
                let before = m
                    .selection_range()
                    .and_then(|(a, b)| {
                        let start = a.min(b);
                        m.block(start.block)
                            .map(|(_, text)| text[..start.offset.min(text.len())].to_string())
                    })
                    .unwrap_or_default();
                (t, before)
            })
        });
        self.pick = selected.and_then(|(quote, before)| {
            let quote = quote.trim().to_owned();
            if quote.is_empty() {
                return None;
            }
            let before: String = {
                let n = before.chars().count();
                before.chars().skip(n.saturating_sub(BEFORE)).collect()
            };
            let probe = GuideComment {
                id: String::new(),
                subject_id: String::new(),
                number: 0,
                page: String::new(),
                quote: quote.clone(),
                anchor: huntaway_protocol::contracts::GuideAnchor {
                    before: Some(before.clone()),
                    file: None,
                    start: None,
                    end: None,
                },
                messages: vec![],
                resolved: false,
                created_at: String::new(),
                updated_at: String::new(),
            };
            Some(Pick {
                at,
                block: super::text::block_of(blocks, &probe),
                quote: quote.chars().take(GUIDE_QUOTE_MAX as usize).collect(),
                before,
            })
        });
        cx.notify();
    }

    fn pages_list(
        &self,
        pages: &[GuidePage],
        current: &str,
        waiting: &HashMap<String, usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut nav = div().flex().flex_col().gap(px(2.));
        for (i, p) in pages.iter().enumerate() {
            let here = p.path == current;
            let path = p.path.clone();
            let on_page = self.on_page.clone();
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("page-{}", p.path)))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .cursor_pointer()
                    .map(|d| {
                        if here {
                            d.bg(theme::raised()).text_color(theme::fg())
                        } else {
                            d.text_color(theme::muted())
                                .hover(|s| s.bg(white(0.03)).text_color(theme::fg()))
                        }
                    })
                    .on_click(move |_, _, cx| on_page(&path, cx))
                    .child(
                        div()
                            .mt(px(1.))
                            .w(px(16.))
                            .flex_none()
                            .text_right()
                            .font_family(theme::MONO)
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text((i + 1).to_string())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(huntaway_a11y::text(p.title.clone())),
                    )
                    .when(waiting.get(&p.path).copied().unwrap_or(0) > 0, |d| {
                        d.child(
                            div()
                                .mt(px(6.))
                                .size(px(6.))
                                .flex_none()
                                .rounded_full()
                                .bg(theme::accent()),
                        )
                    })
                    .a11y({
                        let n = Node::new(Role::Button);
                        if here {
                            n.attr("aria-current", "page")
                        } else {
                            n
                        }
                    }),
            );
        }
        let _ = cx;
        nav.a11y(Node::new(Role::Navigation).name("The guide's pages"))
            .into_any_element()
    }

    /// The answer fence, folded until it's opened.
    fn answer(&mut self, key: String, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.answers_open.contains(&key);
        let md = open.then(|| {
            let k = format!("answer:{key}");
            if !self.mds.contains_key(&k) {
                let src = SharedString::from(text.to_owned());
                let m = cx.new(|cx| {
                    Markdown::new(
                        src,
                        Options {
                            highlight_code: true,
                            ..Options::default()
                        },
                        cx,
                    )
                });
                self.mds.insert(k.clone(), m);
            }
            self.mds[&k].clone()
        });
        let k = key.clone();
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(white(0.02))
            .child(
                div()
                    .id(SharedString::from(format!("answer-{key}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .text_px(13.)
                    .line_height(huntaway_widgets::text::line(1.7))
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |g, _, _, cx| {
                        if !g.answers_open.remove(&k) {
                            g.answers_open.insert(k.clone());
                        }
                        cx.notify();
                    }))
                    .child({
                        let i = icon(Icon::ChevronRight, 13., theme::muted());
                        if open {
                            i.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                                0.25,
                            )))
                        } else {
                            i
                        }
                    })
                    .child(if open {
                        "The answer"
                    } else {
                        "Show the answer"
                    })
                    .a11y(
                        huntaway_a11y::button(if open {
                            "The answer"
                        } else {
                            "Show the answer"
                        })
                        .expanded(open),
                    ),
            )
            .children(md.map(|m| {
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .px(px(12.))
                    .py(px(10.))
                    .text_px(13.5)
                    .child(m)
            }))
            .into_any_element()
    }

    /// A Mermaid diagram: drawn as an image by the page's mermaid.js (the web build), else its source.
    fn diagram(&mut self, source: &str, cx: &mut Context<Self>) -> AnyElement {
        if !self.diagrams.contains_key(source) {
            match super::mermaid() {
                Some(render) => {
                    self.diagrams.insert(source.to_owned(), Drawn::Drawing);
                    let (fut, key) = (render(source.to_owned()), source.to_owned());
                    cx.spawn(async move |this, cx| {
                        let r = fut.await;
                        let _ = this.update(cx, |g, cx| {
                            let d = match r {
                                Ok((png, w, _)) => Drawn::Image(
                                    std::sync::Arc::new(gpui::Image::from_bytes(
                                        gpui::ImageFormat::Png,
                                        png,
                                    )),
                                    w,
                                ),
                                Err(e) => Drawn::Failed(e),
                            };
                            g.diagrams.insert(key, d);
                            cx.notify();
                        });
                    })
                    .detach();
                }
                None => {
                    self.diagrams
                        .insert(source.to_owned(), Drawn::Failed(String::new()));
                }
            }
        }
        let code = self.md(
            format!("mermaid-src:{source}"),
            &format!("```\n{source}\n```"),
            cx,
        );
        match self.diagrams.get(source) {
            Some(Drawn::Image(image, w)) => div()
                .w_full()
                .child(
                    img(ImageSource::Image(image.clone()))
                        .w(relative(1.))
                        .max_w(px(*w)),
                )
                .into_any_element(),
            Some(Drawn::Failed(e)) if !e.is_empty() => div()
                .child(
                    div()
                        .mb(px(4.))
                        .text_px(12.)
                        .text_color(tw::amber_300())
                        .child(huntaway_a11y::text(format!(
                            "The diagram couldn't be drawn: {e}"
                        ))),
                )
                .child(code)
                .into_any_element(),
            _ => code.into_any_element(),
        }
    }

    fn slot(
        &mut self,
        block: Option<usize>,
        comments: &[&GuideComment],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let writing = self.draft.as_ref().is_some_and(|d| d.block == block);
        if comments.is_empty() && !writing {
            return None;
        }
        let mut col = div().flex().flex_col().gap(px(12.));
        if block.is_none() && !comments.is_empty() {
            col = col.child(
                div()
                    .mt(px(20.))
                    .text_px(11.)
                    .line_height(px(16.5))
                    .semibold()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("ASKED ON THIS PAGE")),
            );
        }
        let can_ask = self.can_ask();
        for c in comments {
            let active = self.active.as_deref() == Some(c.id.as_str());
            let t = match self.threads.get(&c.id) {
                Some(t) => {
                    let c2 = (*c).clone();
                    t.update(cx, |t, cx| t.set(c2, can_ask, active, cx));
                    t.clone()
                }
                None => {
                    let (weak, client, host, c2) = (
                        cx.entity().downgrade(),
                        self.client.clone(),
                        self.host.clone(),
                        (*c).clone(),
                    );
                    let app = self.app.clone();
                    let now: Rc<dyn Fn(&App) -> i64> = Rc::new(move |cx: &App| app.read(cx).now());
                    let t = cx.new(|_| CommentThread::new(weak, client, host, c2, can_ask, now));
                    self.threads.insert(c.id.clone(), t.clone());
                    t
                }
            };
            col = col.child(t);
        }
        if writing && let Some(d) = self.draft.clone() {
            let ask = match &self.ask {
                Some((old, a)) if *old == d => a.clone(),
                _ => {
                    let (weak, client, host, subject, page) = (
                        cx.entity().downgrade(),
                        self.client.clone(),
                        self.host.clone(),
                        self.subject.id.clone(),
                        self.page_path(),
                    );
                    let d2 = d.clone();
                    let a =
                        cx.new(|cx| AskBox::new(weak, client, host, subject, page, d2, window, cx));
                    self.ask = Some((d, a.clone()));
                    a
                }
            };
            col = col.child(ask);
        }
        Some(col.into_any_element())
    }

    fn page_path(&self) -> String {
        let pages = self.guide().map(|g| g.pages).unwrap_or_default();
        let at = self
            .page
            .as_ref()
            .and_then(|p| pages.iter().position(|x| &x.path == p))
            .unwrap_or(0);
        pages.get(at).map(|p| p.path.clone()).unwrap_or_default()
    }

    fn guide(&self) -> Option<LearningGuide> {
        self.query
            .state
            .get()
            .value
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// One page: its blocks with their questions, the offer to ask, and its foot.
    fn page_view(
        &mut self,
        page: &GuidePage,
        comments: &[GuideComment],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tops: Vec<TopBlock> = top_blocks(&page.content);
        let blocks: Vec<Block> = tops
            .iter()
            .map(|b| Block {
                text: b.text.clone(),
                file: b
                    .fence
                    .as_ref()
                    .filter(|f| f.lang.as_deref() == Some(EDITOR_FENCE))
                    .and_then(|f| parse_editor_fence(&f.meta).ok())
                    .map(|e| file_ref_text(&e.file)),
            })
            .collect();
        let (by, rest) = place(&blocks, comments);
        let draft_at = self.draft.as_ref().map(|d| d.block);
        // The page cut into segments.
        let mut segs: Vec<Seg> = Vec::new();
        let mut run: Option<std::ops::Range<usize>> = None;
        let close = |run: &mut Option<std::ops::Range<usize>>, segs: &mut Vec<Seg>| {
            if let Some(r) = run.take() {
                let source =
                    page.content[tops[r.start].range.start..tops[r.end - 1].range.end].to_string();
                segs.push(Seg::Md { source, blocks: r });
            }
        };
        for (i, b) in tops.iter().enumerate() {
            let special = b.fence.as_ref().and_then(|f| match f.lang.as_deref() {
                Some(l) if l == EDITOR_FENCE => Some(Seg::Editor {
                    block: i,
                    meta: f.meta.clone(),
                }),
                Some(l) if l == ANSWER_FENCE => Some(Seg::Answer {
                    block: i,
                    text: f.text.clone(),
                }),
                Some("mermaid") => Some(Seg::Mermaid {
                    source: f.text.clone(),
                }),
                _ => None,
            });
            match special {
                Some(s) => {
                    close(&mut run, &mut segs);
                    segs.push(s);
                }
                None => {
                    run = Some(match run.take() {
                        Some(r) => r.start..i + 1,
                        None => i..i + 1,
                    });
                }
            }
            if !by[i].is_empty() || draft_at == Some(Some(i)) {
                close(&mut run, &mut segs);
                segs.push(Seg::Slot(Some(i)));
            }
        }
        close(&mut run, &mut segs);
        if !rest.is_empty() || draft_at == Some(None) {
            segs.push(Seg::Slot(None));
        }
        // Each segment with the margins it shows its neighbours, collapsed as a browser collapses them.
        let mut col = div().flex().flex_col();
        let mut prev_mb: Option<f32> = None;
        let can_ask = self.can_ask();
        let mut used_editors = Vec::new();
        for seg in segs {
            let (mt, mb, el): (f32, f32, AnyElement) = match seg {
                Seg::Md { source, blocks: r } => {
                    let first = &tops[r.start];
                    let last = &tops[r.end - 1];
                    let mt =
                        margins_of(&page.content[first.range.clone()], first.fence.is_some()).0;
                    let mb = margins_of(&page.content[last.range.clone()], last.fence.is_some()).1;
                    let key = format!("{}:{}:{source}", page.path, r.start);
                    let md = self.md(key, &source, cx);
                    // The passages its open questions are about, the pointed-at one stronger (`useAskedMarks`).
                    let active = self.active.clone();
                    md.update(cx, |m, cx| {
                        let marks = comments
                            .iter()
                            .filter(|c| !c.resolved && c.anchor.file.is_none())
                            .filter_map(|c| {
                                let (block, range) =
                                    m.find_passage(&c.quote, c.anchor.before.as_deref())?;
                                let on = active.as_deref() == Some(c.id.as_str());
                                Some(huntaway_markdown::block::PassageMark {
                                    block,
                                    range,
                                    color: alpha(theme::accent(), if on { 0.48 } else { 0.24 }),
                                    name: if on {
                                        "guide-asked-active"
                                    } else {
                                        "guide-asked"
                                    }
                                    .into(),
                                })
                            })
                            .collect();
                        m.set_marks(marks, cx);
                    });
                    (mt, mb, md.into_any_element())
                }
                Seg::Editor { block, meta } => match parse_editor_fence(&meta) {
                    Err(why) => (
                        12.,
                        12.,
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(alpha(tw::amber_500(), 0.3))
                            .bg(alpha(tw::amber_500(), 0.05))
                            .px(px(12.))
                            .py(px(8.))
                            .text_px(12.5)
                            .text_color(tw::amber_200())
                            .child(huntaway_a11y::text(format!(
                                "This editor can't be shown: {why}"
                            )))
                            .into_any_element(),
                    ),
                    Ok(spec) => {
                        // An editor is its file's on this page: published again, the page keeps it; another page's is
                        // made afresh, and reads the file as it is now.
                        let key = format!("{}\n{}", page.path, file_ref_text(&spec.file));
                        used_editors.push(key.clone());
                        let e = match self.editors.get(&key) {
                            Some(e) => {
                                let s2 = spec.clone();
                                e.update(cx, |e, cx| e.update_spec(s2, Some(block), can_ask, cx));
                                e.clone()
                            }
                            None => {
                                let (weak, client, host, subject) = (
                                    cx.entity().downgrade(),
                                    self.client.clone(),
                                    self.host.clone(),
                                    self.subject.id.clone(),
                                );
                                let e = cx.new(|cx| {
                                    EditorBlock::new(
                                        weak,
                                        client,
                                        host,
                                        subject,
                                        spec,
                                        Some(block),
                                        can_ask,
                                        cx,
                                    )
                                });
                                self.editors.insert(key, e.clone());
                                e
                            }
                        };
                        (16., 16., e.into_any_element())
                    }
                },
                Seg::Answer { block, text } => {
                    let el = self.answer(format!("{}:{block}", page.path), &text, cx);
                    (12., 12., el)
                }
                Seg::Mermaid { source, .. } => {
                    let drawn = matches!(self.diagrams.get(&source), Some(Drawn::Image(..)));
                    let el = self.diagram(&source, cx);
                    let m = if drawn { 16. } else { 12. };
                    (m, m, el)
                }
                Seg::Slot(b) => {
                    let list: Vec<&GuideComment> = match b {
                        Some(i) => by[i].clone(),
                        None => rest.clone(),
                    };
                    match self.slot(b, &list, window, cx) {
                        Some(el) => (12., 12., el),
                        None => continue,
                    }
                }
            };
            let gap = match prev_mb {
                None => 0.,
                Some(p) => p.max(mt),
            };
            col = col.child(div().mt(px(gap)).child(el));
            prev_mb = Some(mb);
        }
        // The editors no longer on the page go, keeping what waits to be kept.
        let gone: Vec<String> = self
            .editors
            .keys()
            .filter(|k| !used_editors.contains(k))
            .cloned()
            .collect();
        for k in gone {
            if let Some(e) = self.editors.remove(&k) {
                e.update(cx, |e, cx| e.release(cx));
            }
        }
        let tops_blocks = blocks.clone();
        self.blocks = blocks.clone();
        let now = self.app.read(cx).now();
        let written = crate::model::parse_time(&page.updated_at)
            .map(|t| huntaway_widgets::time::time_ago(t, now))
            .unwrap_or_default();
        let foot = div()
            .mt(px(32.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_t_1()
            .border_color(theme::line())
            .pt(px(16.))
            .text_px(12.)
            .line_height(px(18.))
            .text_color(theme::faint())
            .map(|d| {
                if can_ask {
                    d.child(
                        Button::new("ask-page")
                            .small()
                            .ghost()
                            .icon(Icon::MessageCircleQuestion, 12.)
                            .label("Ask about this page")
                            .on_click(cx.listener(|g, _, _, cx| {
                                g.set_draft(Some(Draft::default()), cx);
                            })),
                    )
                    .child(huntaway_a11y::text(
                        "Or select some of its text to ask about that.",
                    ))
                } else {
                    d.child(huntaway_a11y::text(
                        "Its thread was deleted, so there is no agent to ask.",
                    ))
                }
            })
            .child(
                div()
                    .ml_auto()
                    .child(huntaway_a11y::text(format!("Written {written}"))),
            );
        let pick = self.pick.as_ref().map(|p| {
            let origin = self.article.get().map(|b| b.origin).unwrap_or_default();
            let width = self.article.get().map_or(0., |b| f32::from(b.size.width));
            let x = (f32::from(p.at.x - origin.x)).clamp(0., (width - 150.).max(0.));
            let y = f32::from(p.at.y - origin.y) + 6.;
            div()
                .id("ask-this")
                .absolute()
                .left(px(x))
                .top(px(y))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(theme::accent(), 0.5))
                .bg(theme::raised())
                .px(px(10.))
                .py(px(6.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::fg())
                .hover(|s| s.border_color(theme::accent()))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|g, _, _, cx| {
                    if let Some(p) = g.pick.take() {
                        g.draft = Some(Draft {
                            block: p.block,
                            quote: p.quote,
                            before: Some(p.before),
                            ..Draft::default()
                        });
                        cx.notify();
                    }
                }))
                .child(icon(Icon::MessageCircleQuestion, 13., theme::accent()))
                .child("Ask about this")
                .a11y(huntaway_a11y::button("Ask about this"))
        });
        div()
            .relative()
            .child(self.article.measure())
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(move |g, e: &gpui::MouseUpEvent, _, cx| {
                    g.read_selection(e.position, &tops_blocks, cx);
                }),
            )
            .child(col)
            .child(foot)
            .children(pick)
            .a11y(Node::new(Role::Article).attr("data-testid", "guide-page"))
            .into_any_element()
    }
}

impl Render for GuideView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self
            .width
            .get()
            .is_some_and(|b| f32::from(b.size.width) < BESIDE);
        let state = self.query.state.get();
        let failed = state
            .value
            .as_ref()
            .and_then(|v| v.as_ref().err())
            .map(error_text);
        let guide = self.guide();
        let docs = self.subject.guide.clone();
        let pages = guide.as_ref().map(|g| g.pages.clone()).unwrap_or_default();
        let at = self
            .page
            .as_ref()
            .and_then(|p| pages.iter().position(|x| &x.path == p))
            .unwrap_or(0);
        let Some(current) = pages.get(at).cloned() else {
            let profile_id = self.subject.profile_id.clone();
            let app = self.app.clone();
            let inner: Vec<AnyElement> = if let Some(e) = failed {
                vec![error_box(e).into_any_element()]
            } else if guide.is_none() {
                vec![
                    div()
                        .child(huntaway_a11y::text("Loading the guide…"))
                        .into_any_element(),
                ]
            } else {
                let mut v = vec![
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_px(15.)
                        .line_height(px(22.5))
                        .semibold()
                        .text_color(theme::fg())
                        .child(icon(Icon::BookOpen, 16., theme::fg()))
                        .child(huntaway_a11y::text("No guide yet"))
                        .into_any_element(),
                    div()
                        .child(huntaway_a11y::text("The subject's agent writes it first: it proposes an outline and objectives in the thread, you correct them, and it publishes the guide here. It's read on this tab, with the code it explains in editors you can explore and change, and you can ask about anything in it."))
                        .into_any_element(),
                ];
                if let Some(slug) = docs {
                    let r = docs_route(&profile_id, &slug);
                    v.push(
                        div()
                            .flex()
                            .flex_wrap()
                            .child(huntaway_a11y::text("It refers to a Docs document:\u{a0}"))
                            .child(
                                div()
                                    .id("guide-docs")
                                    .text_color(theme::accent())
                                    .hover(|s| s.underline())
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                                    .child(huntaway_a11y::text(slug)),
                            )
                            .into_any_element(),
                    );
                }
                v
            };
            return div()
                .relative()
                .size_full()
                .child(self.width.measure())
                .child(
                    crate::task::section::scroll_column(
                        "guide-empty",
                        window,
                        cx,
                        div()
                            .w_full()
                            .max_w(px(576.))
                            .mx_auto()
                            .p(px(if narrow { 16. } else { 32. }))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .text_px(13.)
                            .line_height(px(19.5))
                            .text_color(theme::muted())
                            .children(inner),
                    )
                    .size_full(),
                )
                .into_any_element();
        };
        let all = guide
            .as_ref()
            .map(|g| g.comments.clone())
            .unwrap_or_default();
        // A page's questions; on the first page, those whose page isn't in the guide too.
        let comments: Vec<GuideComment> = all
            .iter()
            .filter(|c| {
                c.page == current.path || (at == 0 && !pages.iter().any(|p| p.path == c.page))
            })
            .cloned()
            .collect();
        let mut waiting: HashMap<String, usize> = HashMap::new();
        for c in &all {
            if awaits_answer(c) {
                *waiting.entry(c.page.clone()).or_default() += 1;
            }
        }
        let before = at.checked_sub(1).and_then(|i| pages.get(i)).cloned();
        let after = pages.get(at + 1).cloned();
        let side = (!narrow).then(|| {
            let list = self.pages_list(&pages, &current.path, &waiting, cx);
            let docs_link = docs.clone().map(|slug| {
                let r = docs_route(&self.subject.profile_id, &slug);
                let app = self.app.clone();
                div()
                    .id("guide-docs-side")
                    .mt(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::accent()))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                    .child(icon(Icon::BookOpen, 12., theme::faint()))
                    .child(huntaway_a11y::text(format!("Docs: {slug}")))
            });
            crate::task::section::scroll_column(
                "guide-pages",
                window,
                cx,
                div()
                    .p(px(12.))
                    .child(
                        div()
                            .mb(px(8.))
                            .px(px(8.))
                            .text_px(11.)
                            .line_height(px(16.5))
                            .semibold()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("GUIDE")),
                    )
                    .child(list)
                    .children(docs_link),
            )
            .w(px(240.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.4))
        });
        let menu = (narrow && pages.len() > 1).then(|| {
            let on_page = self.on_page.clone();
            Select::new(
                "guide-page-menu",
                current.path.clone(),
                pages
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        SelectOption::new(p.path.clone(), format!("{}. {}", i + 1, p.title))
                    })
                    .collect(),
            )
            .aria_label("The guide's pages")
            .w_full()
            .mb(px(16.))
            .on_change(move |v, _, cx| on_page(v, cx))
        });
        let nav_button = |p: &GuidePage, back: bool, on_page: super::OnPage| {
            let path = p.path.clone();
            div()
                .id(SharedString::from(if back {
                    "guide-prev"
                } else {
                    "guide-next"
                }))
                .flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .gap(px(8.))
                .when(!back, |d| d.justify_end())
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(10.))
                .text_px(12.5)
                .line_height(px(18.75))
                .text_color(theme::muted())
                .hover(|s| s.border_color(theme::line_strong()).text_color(theme::fg()))
                .cursor_pointer()
                .on_click(move |_, _, cx| on_page(&path, cx))
                .when(back, |d| {
                    d.child(icon(Icon::ArrowLeft, 14., theme::muted()))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(p.title.clone())),
                )
                .when(!back, |d| {
                    d.child(icon(Icon::ArrowRight, 14., theme::muted()))
                })
        };
        let on_page = self.on_page.clone();
        let page_el = self.page_view(&current, &comments, window, cx);
        let main = crate::task::section::scroll_column(
            "guide-page",
            window,
            cx,
            div()
                .w_full()
                .max_w(px(880.))
                .mx_auto()
                .px(px(if narrow { 12. } else { 32. }))
                .py(px(if narrow { 16. } else { 32. }))
                .children(menu)
                .child(page_el)
                .child(
                    div()
                        .mt(px(24.))
                        .flex()
                        .items_stretch()
                        .gap(px(12.))
                        .children(
                            before
                                .as_ref()
                                .map(|p| nav_button(p, true, on_page.clone())),
                        )
                        .children(
                            after
                                .as_ref()
                                .map(|p| nav_button(p, false, on_page.clone())),
                        ),
                ),
        )
        .min_w_0()
        .flex_1()
        .h_full();
        div()
            .relative()
            .flex()
            .size_full()
            .min_h_0()
            .child(self.width.measure())
            .children(side)
            .child(main)
            .a11y(Node::new(Role::Generic).attr("data-testid", "guide"))
            .into_any_element()
    }
}
