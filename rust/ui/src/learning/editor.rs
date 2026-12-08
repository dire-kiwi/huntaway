//! A code editor in a guide's page, on a real file (apps/web's `components/learning/guide/EditorBlock.tsx` and
//! `MonacoEditor.tsx`; docs/plan/16-learning.md, "Editors and files"): huntaway-editor's [`CodeEditor`] in place of
//! Monaco, on a file of the project's repository or of the subject's thread's folder, with the host's language server
//! for its language ([`super::lsp`]). What is typed is kept as the user's own copy 700 ms after the last key
//! (`learning.saveFile`: never the file itself), and Reset drops it. A definition in another file is shown in the same
//! box, read-only, with a way back. Its toolbar asks about the file (or the lines selected) under the block.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_editor::code::{
    CodeEditor, CodeEvent, Diagnostic, Features, LineMark, Severity, StyledRun,
};
use huntaway_editor::lsp::{offset_of, position_of};
use huntaway_editor::{CompletionItem, Selection};
use huntaway_protocol::contracts::{GUIDE_QUOTE_MAX, GuideFile, GuideRoot};
use huntaway_protocol::domain::learning_guide::{EDITOR_LINES, EditorBlock as Spec, file_ref_text};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::guide::GuideView;
use super::lsp::{self, LspSession, Status};
use super::thread::{Draft, icon_button};

/// How tall a line of an editor is, and the room above and below its lines.
pub const LINE: f32 = 19.;
pub const PADDING: f32 = 6.;
/// How long after the last key what was typed is kept.
const SAVE_AFTER: Duration = Duration::from_millis(700);

/// How many lines an editor shows: what its fence says, else the lines it's about (with one around them), else its
/// file's, within bounds; made taller, its file's up to 40 (EditorBlock.tsx's `rowsOf`).
pub fn rows_of(spec: &Spec, file_lines: usize, tall: bool) -> usize {
    let (min, max, default) = (
        EDITOR_LINES.min as usize,
        EDITOR_LINES.max as usize,
        EDITOR_LINES.default as usize,
    );
    if tall {
        return file_lines.max(default).min(max);
    }
    if let Some(h) = spec.height {
        return h.max(0) as usize;
    }
    let wanted = match &spec.lines {
        None => file_lines,
        Some(l) => (l.end - l.start + 3).max(0) as usize,
    };
    wanted.max(min).min(default)
}

/// The editor's colours: monaco.ts's theme.
fn highlight_for(path: &str) -> Option<huntaway_editor::code::Highlight> {
    let lang = huntaway_markdown::highlight::lang_for_path(path)?;
    Some(Rc::new(move |text: &str| {
        huntaway_markdown::highlight::monaco(&lang, text).map(|lines| {
            lines
                .into_iter()
                .map(|runs| {
                    runs.into_iter()
                        .map(|r| StyledRun {
                            len: r.len,
                            color: r.color,
                            italic: r.italic,
                            bold: r.bold,
                        })
                        .collect()
                })
                .collect()
        })
    }))
}

/// The editor's language server answers, for its file.
struct Served {
    session: Entity<LspSession>,
    uri: String,
    block: WeakEntity<EditorBlock>,
}

impl Features for Served {
    fn hover(&self, text: &str, offset: usize, cx: &mut App) -> Task<Option<AnyView>> {
        let Some(l) = self.session.read(cx).lsp().cloned() else {
            return Task::ready(None);
        };
        let fut = l.hover(&self.uri, position_of(text, offset));
        cx.spawn(async move |cx| {
            let md = fut.await?;
            let width = hover_width(&md);
            let blocks = huntaway_markdown::parse::parse(&md, false).blocks;
            let r: Option<AnyView> = cx.update(|cx| {
                let v: AnyView = cx.new(|_| HoverBox { blocks, width }).into();
                Some(v)
            });
            r
        })
    }

    fn completions(
        &self,
        text: &str,
        offset: usize,
        trigger: Option<char>,
        cx: &mut App,
    ) -> Task<Vec<CompletionItem>> {
        let Some(l) = self.session.read(cx).lsp().cloned() else {
            return Task::ready(vec![]);
        };
        // The server is sent the text as it is now first.
        self.session.update(cx, |s, _| s.change(&self.uri, text));
        let fut = l.completion(&self.uri, position_of(text, offset), trigger);
        cx.spawn(async move |_| {
            fut.await
                .into_iter()
                .take(200)
                .map(|c| {
                    let mut item = CompletionItem::new(c.label.clone(), "", c.insert);
                    if let Some(d) = c.detail.filter(|d| !d.is_empty()) {
                        item = item.detail(d);
                    }
                    item
                })
                .collect()
        })
    }

    fn trigger_characters(&self) -> Vec<char> {
        vec!['.', '>', ':']
    }

    fn definition(&self, text: &str, offset: usize, window: &mut Window, cx: &mut App) {
        let Some(l) = self.session.read(cx).lsp().cloned() else {
            return;
        };
        let fut = l.definition(&self.uri, position_of(text, offset));
        let (block, session, own) = (self.block.clone(), self.session.clone(), self.uri.clone());
        window
            .spawn(cx, async move |cx| {
                let Some(place) = fut.await.into_iter().next() else {
                    return;
                };
                if place.uri == own {
                    let _ = block.update_in(cx, |b, window, cx| {
                        b.go_to_line(place.line as usize, window, cx)
                    });
                    return;
                }
                let read = cx
                    .update(|_, cx| session.read(cx).read_file(&place.uri, cx))
                    .ok()
                    .flatten();
                let Some(read) = read else { return };
                let Some((file, text)) = read.await else {
                    return;
                };
                let _ = block.update_in(cx, |b, window, cx| {
                    b.show_elsewhere(file.path, text, place.line as usize, window, cx)
                });
            })
            .detach();
    }
}

/// A hover's Markdown as Monaco's hover draws it (`.monaco-hover`): 13px text on lines of 19.5 in its widget's
/// colour, headings no bigger than the text, inline code in the mono on a darker box, lists indented without
/// bullets, rules across the widget, code in the editor's colours; as wide as its longest line wants (Monaco's
/// hover is as wide as its content, up to 500px).
struct HoverBox {
    blocks: Vec<huntaway_markdown::parse::Block>,
    width: f32,
}

const HOVER_FG: u32 = 0xcccccc;
const HOVER_LINE: f32 = 19.5;

fn hover_runs(
    inlines: &[huntaway_markdown::parse::Inline],
    out: &mut (String, Vec<gpui::TextRun>),
) {
    use huntaway_markdown::parse::Inline;
    let sans = gpui::font(theme::SANS);
    let mut mono = gpui::font(theme::MONO);
    mono.weight = gpui::FontWeight::NORMAL;
    let push = |out: &mut (String, Vec<gpui::TextRun>), text: &str, code: bool| {
        if text.is_empty() {
            return;
        }
        out.0.push_str(text);
        out.1.push(gpui::TextRun {
            len: text.len(),
            font: if code { mono.clone() } else { sans.clone() },
            color: gpui::rgb(HOVER_FG).into(),
            background_color: code.then(|| white(0.08)),
            underline: None,
            strikethrough: None,
        });
    };
    for i in inlines {
        match i {
            Inline::Text(t) => push(out, t, false),
            Inline::Code(t) => push(out, t, true),
            Inline::Break => push(out, "\n", false),
            Inline::TaskRef { text, .. } => push(out, text, false),
            Inline::Emph(c)
            | Inline::Strong(c)
            | Inline::Strike(c)
            | Inline::Link { children: c, .. } => {
                let mut inner = (String::new(), vec![]);
                hover_runs(c, &mut inner);
                out.0.push_str(&inner.0);
                out.1.extend(inner.1);
            }
            _ => {}
        }
    }
}

fn hover_text(inlines: &[huntaway_markdown::parse::Inline]) -> gpui::AnyElement {
    let mut runs = (String::new(), vec![]);
    hover_runs(inlines, &mut runs);
    huntaway_a11y::styled(gpui::StyledText::new(runs.0).with_runs(runs.1)).into_any_element()
}

impl Render for HoverBox {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use huntaway_markdown::parse::Block;
        let mut col = div()
            .w(px(self.width))
            .flex()
            .flex_col()
            .text_px(13.)
            .line_height(px(HOVER_LINE))
            .text_color(gpui::rgb(HOVER_FG));
        // Each block's margins (top, bottom), collapsed with the one before; a rule pulls what follows up.
        let mut prev_mb: Option<f32> = None;
        for b in &self.blocks {
            let (mt, mb, el): (f32, f32, gpui::AnyElement) = match b {
                Block::Heading { content, .. } => (6., 8., hover_text(content)),
                Block::Paragraph(i) => (0., 8., hover_text(i)),
                Block::List(l) => (
                    8.,
                    8.,
                    div()
                        .pl(px(26.))
                        .flex()
                        .flex_col()
                        .children(l.items.iter().map(|it| {
                            div().children(it.blocks.iter().filter_map(|b| match b {
                                Block::Paragraph(i) => Some(hover_text(i)),
                                _ => None,
                            }))
                        }))
                        .into_any_element(),
                ),
                Block::Rule => (
                    4.,
                    -4.,
                    div()
                        .mx(px(-8.))
                        .h(px(1.))
                        .bg(theme::line_strong())
                        .into_any_element(),
                ),
                Block::Code { lang, text } => {
                    let lines = lang
                        .as_deref()
                        .and_then(|l| huntaway_markdown::highlight::fence_lang(Some(l)))
                        .and_then(|l| huntaway_markdown::highlight::monaco(&l, text));
                    let mono = gpui::font(theme::MONO);
                    let mut runs = vec![];
                    match lines {
                        Some(lines) => {
                            for (i, line) in lines.iter().enumerate() {
                                for r in line {
                                    // Monaco's hover colours no bracket pairs.
                                    let color = if matches!(r.color, 0xffd700 | 0xda70d6 | 0x179fff)
                                    {
                                        0xdcdcdc
                                    } else {
                                        r.color
                                    };
                                    runs.push(gpui::TextRun {
                                        len: r.len,
                                        font: mono.clone(),
                                        color: gpui::rgb(color).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    });
                                }
                                if i + 1 < lines.len() {
                                    runs.push(gpui::TextRun {
                                        len: 1,
                                        font: mono.clone(),
                                        color: gpui::rgb(HOVER_FG).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    });
                                }
                            }
                        }
                        None => runs.push(gpui::TextRun {
                            len: text.len(),
                            font: mono.clone(),
                            color: gpui::rgb(HOVER_FG).into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }),
                    }
                    (
                        6.,
                        0.,
                        gpui::StyledText::new(text.clone())
                            .with_runs(runs)
                            .into_any_element(),
                    )
                }
                _ => continue,
            };
            let gap = match prev_mb {
                None => mt.max(0.),
                Some(p) if p < 0. || mt < 0. => p.max(mt).max(0.) + p.min(mt).min(0.),
                Some(p) => p.max(mt),
            };
            col = col.child(div().mt(px(gap)).child(el));
            prev_mb = Some(mb);
        }
        col
    }
}

/// How wide a hover's text is, roughly: its longest line, without Markdown's marks, in the editor's mono.
fn hover_width(md: &str) -> f32 {
    let longest = md
        .lines()
        .filter(|l| !l.starts_with("```") && l.trim() != "---")
        .map(|l| {
            l.trim_start_matches(['#', ' ', '-', '*', '>'])
                .replace(['`', '*', '_'], "")
                .chars()
                .count()
        })
        .max()
        .unwrap_or(0);
    (longest as f32 * 8.2 + 8.).clamp(120., 484.)
}

thread_local! {
    /// What was typed in a guide's files and isn't known to be kept yet (monaco.ts's `waiting`), by [`EditorBlock::key`].
    static WAITING: RefCell<HashMap<String, String>> = RefCell::default();
}

/// An `editor` fence: an editor on its file, once it's read.
pub struct EditorBlock {
    guide: WeakEntity<GuideView>,
    client: Client,
    host: String,
    subject: String,
    pub spec: Spec,
    block: Option<usize>,
    can_ask: bool,
    file: Option<Result<GuideFile, String>>,
    editor: Option<Entity<CodeEditor>>,
    /// Another file shown for now (where a definition led): its name and its editor.
    elsewhere: Option<(String, Entity<CodeEditor>)>,
    session: Option<Entity<LspSession>>,
    edited: bool,
    tall: bool,
    error: Option<String>,
    save: Option<Task<()>>,
    saving: bool,
    /// Typed since the last save began.
    waits: bool,
    pub read_done: bool,
    _subs: Vec<Subscription>,
    _read: Option<Task<()>>,
}

impl EditorBlock {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        guide: WeakEntity<GuideView>,
        client: Client,
        host: String,
        subject: String,
        spec: Spec,
        block: Option<usize>,
        can_ask: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // Its own read of the file, made when this editor is, and once.
        let read = super::call(
            &client,
            &host,
            "learning.file",
            json!({ "id": subject, "file": spec.file }),
        );
        let task = cx.spawn(async move |this, cx| {
            let r = read.await;
            let _ = this.update(cx, |b, cx| {
                b.read_done = true;
                b.file = Some(r.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())));
                cx.notify();
                if let Some(g) = b.guide.upgrade() {
                    g.update(cx, |_, cx| cx.notify());
                }
            });
        });
        cx.on_release(|b, cx| b.release(cx)).detach();
        Self {
            guide,
            client,
            host,
            subject,
            spec,
            block,
            can_ask,
            file: None,
            editor: None,
            elsewhere: None,
            session: None,
            edited: false,
            tall: false,
            error: None,
            save: None,
            saving: false,
            waits: false,
            read_done: false,
            _subs: vec![],
            _read: Some(task),
        }
    }

    /// The fence was published again with other lines or `readonly`, or the thread went: those change, the editor stays.
    pub fn update_spec(
        &mut self,
        spec: Spec,
        block: Option<usize>,
        can_ask: bool,
        cx: &mut Context<Self>,
    ) {
        let marks = spec.lines != self.spec.lines;
        self.spec = spec;
        self.block = block;
        self.can_ask = can_ask;
        if let Some(e) = &self.editor {
            let ro = self.read_only();
            e.update(cx, |e, cx| e.set_read_only(ro, cx));
            if marks {
                self.mark(cx);
            }
        }
        cx.notify();
    }

    /// Without the subject's thread there is nowhere to keep a copy.
    fn read_only(&self) -> bool {
        self.spec.readonly || !self.can_ask
    }

    fn mark(&self, cx: &mut Context<Self>) {
        let Some(e) = &self.editor else { return };
        let marks = self
            .spec
            .lines
            .as_ref()
            .map(|l| {
                vec![LineMark {
                    first: (l.start - 1).max(0) as usize,
                    last: (l.end - 1).max(0) as usize,
                    color: alpha(theme::accent(), 0.1),
                }]
            })
            .unwrap_or_default();
        let first = self.spec.lines.as_ref().map(|l| l.start);
        e.update(cx, |e, cx| {
            e.set_marks(marks, cx);
            if let Some(f) = first {
                e.reveal_line_near_top((f - 2).max(0) as usize, cx);
            }
        });
    }

    fn make_editor(&mut self, file: &GuideFile, window: &mut Window, cx: &mut Context<Self>) {
        let lang = file.language.clone().unwrap_or_default();
        let ro = self.read_only();
        let highlight = highlight_for(&file.path);
        // What was typed in it before this editor was there (on a page left a moment ago) and isn't known to be kept is
        // newer than the file as read, and is kept now.
        let typed = WAITING
            .with(|w| w.borrow().get(&self.key()).cloned())
            .filter(|_| !ro);
        let waits = typed.is_some();
        let content = typed.unwrap_or_else(|| file.content.clone());
        let editor = cx.new(|cx| {
            let mut e = CodeEditor::new(&content, &lang, window, cx).with_read_only(ro);
            if let Some(h) = highlight {
                e = e.with_highlight(h);
            }
            e
        });
        self.edited = file.edited;
        let uri = file.uri.clone();
        self._subs
            .push(cx.subscribe(&editor, |b, e, ev: &CodeEvent, cx| {
                if let CodeEvent::Changed { typed } = ev {
                    let text = e.read(cx).text();
                    if let (Some(s), Some(Ok(f))) = (&b.session, &b.file) {
                        let uri = f.uri.clone();
                        s.update(cx, |s, _| s.change(&uri, &text));
                    }
                    if *typed && !b.read_only() {
                        b.waits = true;
                        WAITING.with(|w| w.borrow_mut().insert(b.key(), text));
                        b.save = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(SAVE_AFTER).await;
                            let _ = this.update(cx, |b, cx| b.keep(cx));
                        }));
                    }
                    cx.notify();
                }
            }));
        // Its language server.
        lsp::enter(&self.host, &self.subject, cx);
        if let Some(s) = lsp::server_of(&self.client, &self.host, &self.subject, &lang, cx) {
            s.update(cx, |s, _| s.open(&uri, &lang, &content));
            self._subs
                .push(cx.observe(&s, |b, s, cx| b.diagnostics(&s, cx)));
            let features: Rc<dyn Features> = Rc::new(Served {
                session: s.clone(),
                uri: uri.clone(),
                block: cx.entity().downgrade(),
            });
            editor.update(cx, |e, _| e.set_features(Some(features)));
            self.session = Some(s);
        }
        self.editor = Some(editor);
        self.mark(cx);
        if waits {
            self.keep(cx);
        }
    }

    /// The server's diagnostics for this file, on its editor.
    fn diagnostics(&mut self, s: &Entity<LspSession>, cx: &mut Context<Self>) {
        let (Some(e), Some(Ok(f))) = (&self.editor, &self.file) else {
            return;
        };
        let list = s
            .read(cx)
            .lsp()
            .map(|l| l.diagnostics(&f.uri))
            .unwrap_or_default();
        let text = e.read(cx).text();
        let ds = list
            .into_iter()
            .map(|d| Diagnostic {
                range: offset_of(&text, d.start)..offset_of(&text, d.end),
                severity: Severity::from_lsp(d.severity),
                message: d.message,
                source: d.source,
            })
            .collect();
        e.update(cx, |e, cx| e.set_diagnostics(ds, cx));
        cx.notify();
    }

    /// Its file, as [`WAITING`] knows it.
    fn key(&self) -> String {
        let f = &self.spec.file;
        format!("{}\n{}\n{:?}\n{}", self.host, self.subject, f.root, f.path)
    }

    /// Sends what's typed to be kept as the user's copy, whether or not the editor is there when it's answered; gives
    /// whether the file is a copy then.
    fn send(&mut self) -> Option<LocalBoxFuture<'static, Result<bool, String>>> {
        self.save = None;
        self.waits = false;
        let key = self.key();
        let content = WAITING.with(|w| w.borrow().get(&key).cloned())?;
        let run = super::call(
            &self.client,
            &self.host,
            "learning.saveFile",
            json!({ "id": self.subject, "file": self.spec.file, "content": content }),
        );
        Some(Box::pin(async move {
            let v = run.await?;
            // Kept, unless more was typed since.
            WAITING.with(|w| {
                let mut w = w.borrow_mut();
                if w.get(&key) == Some(&content) {
                    w.remove(&key);
                }
            });
            Ok(v["edited"].as_bool().unwrap_or(false))
        }))
    }

    /// Keeps what's typed as the user's copy.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.send() else { return };
        self.saving = true;
        cx.spawn(async move |this, cx| {
            let r = run.await;
            let _ = this.update(cx, |b, cx| {
                b.saving = false;
                match r {
                    Ok(edited) => {
                        b.edited = edited;
                        b.error = None;
                    }
                    Err(e) => {
                        b.error = Some(if e.is_empty() {
                            "Your copy wasn't kept".into()
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(f)) = &self.file else { return };
        let run = super::call(
            &self.client,
            &self.host,
            "learning.resetFile",
            json!({ "id": self.subject, "file": { "root": f.root, "path": f.path } }),
        );
        cx.spawn(async move |this, cx| {
            let r = run.await;
            let _ = this.update(cx, |b, cx| {
                match r {
                    Ok(v) => {
                        let content = v["content"].as_str().unwrap_or_default().to_owned();
                        b.save = None;
                        b.waits = false;
                        WAITING.with(|w| w.borrow_mut().remove(&b.key()));
                        if let Some(e) = &b.editor {
                            e.update(cx, |e, cx| e.set_text(&content, cx));
                        }
                        b.edited = false;
                        b.error = None;
                        b.mark(cx);
                    }
                    Err(e) => {
                        b.error = Some(if e.is_empty() {
                            "Your copy wasn't dropped".into()
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = &self.editor {
            e.update(cx, |e, cx| {
                e.move_to_line(line, cx);
                e.focus(window, cx);
            });
        }
    }

    fn show_elsewhere(
        &mut self,
        path: String,
        text: String,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let highlight = highlight_for(&path);
        let lang = huntaway_protocol::domain::learning_guide::language_of(&path)
            .unwrap_or("")
            .to_owned();
        let e = cx.new(|cx| {
            let mut e = CodeEditor::new(&text, &lang, window, cx).with_read_only(true);
            if let Some(h) = highlight {
                e = e.with_highlight(h);
            }
            e.move_to_line(line, cx);
            e.reveal_line_near_top(line.saturating_sub(2), cx);
            e
        });
        self.elsewhere = Some((path, e));
        cx.notify();
    }

    /// Asks about what is selected in it (or the lines it's about), under this block.
    fn ask(&mut self, text: Option<&str>, cx: &mut Context<Self>) {
        let Some(e) = &self.editor else { return };
        let e = e.read(cx);
        let sel: Selection = e.selection();
        let picked = !sel.is_empty();
        let quote: String = if picked {
            e.buffer()
                .slice(sel.range())
                .chars()
                .take(GUIDE_QUOTE_MAX as usize)
                .collect()
        } else {
            String::new()
        };
        let (start, end) = match e.selected_lines() {
            Some((a, b)) => (Some(a as i64), Some(b as i64)),
            None => (
                self.spec.lines.as_ref().map(|l| l.start),
                self.spec.lines.as_ref().map(|l| l.end),
            ),
        };
        let draft = Draft {
            block: self.block,
            quote,
            before: None,
            file: Some(self.spec.file.clone()),
            start,
            end,
            text: text.map(str::to_owned),
        };
        let _ = self.guide.update(cx, |g, cx| g.set_draft(Some(draft), cx));
    }

    fn status(&self, cx: &App) -> Option<AnyElement> {
        let s = self.session.as_ref()?.read(cx).status.clone();
        let small = |d: gpui::Div| {
            d.id("lsp-status")
                .text_px(10.5)
                .line_height(huntaway_widgets::text::line(1.7))
                .text_color(theme::faint())
        };
        Some(match s {
            Status::Ready(name) => small(div())
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().size(px(6.)).rounded_full().bg(tw::emerald_400()))
                .child(huntaway_a11y::text(name.clone()))
                .titled(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                    format!("{name} is running on the host: hover a name, or Ctrl+click it for its definition"),
                )
                .into_any_element(),
            Status::Connecting => small(div())
                .flex()
                .items_center()
                .gap(px(4.))
                .child(icon(Icon::Loader2, 10., theme::faint()))
                .child(huntaway_a11y::text("language server"))
                .titled(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic), "Starting the language server on the host")
                .into_any_element(),
            Status::None(why) => small(div())
                .child(huntaway_a11y::text("no language server"))
                .titled(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic), why)
                .into_any_element(),
            Status::Closed(why) => {
                let session = self.session.clone();
                div()
                    .id("lsp-again")
                    .text_px(10.5)
                    .text_color(tw::amber_300())
                    .hover(|s| s.underline())
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        if let Some(s) = &session {
                            s.update(cx, |s, cx| s.again(cx));
                        }
                    })
                    .child(huntaway_a11y::text("language server stopped"))
                    .titled(huntaway_a11y::Node::new(huntaway_a11y::Role::Button), format!("{why}. Click to start it again."))
                    .into_any_element()
            }
        })
    }
}

impl EditorBlock {
    /// The editor is going (its page, its guide or the subject was left): what waits to be kept is kept now, and its
    /// language server let go of.
    pub fn release(&mut self, cx: &mut App) {
        if (self.save.is_some() || self.waits)
            && let Some(run) = self.send()
        {
            cx.spawn(async move |_| {
                let _ = run.await;
            })
            .detach();
        }
        if let (Some(s), Some(Ok(f))) = (self.session.take(), &self.file) {
            let uri = f.uri.clone();
            s.update(cx, |s, cx| {
                s.close(&uri);
                s.release(cx);
            });
        }
    }
}

/// An editor's box (`EditorFrame`): the file it's on, what can be done with it, and the editor.
fn frame(
    spec: &Spec,
    shown: Option<&str>,
    status: Option<AnyElement>,
    actions: Vec<AnyElement>,
    body: AnyElement,
) -> gpui::Div {
    let name = shown
        .map(str::to_owned)
        .unwrap_or_else(|| spec.file.path.clone());
    let repo = spec.file.root == GuideRoot::Repo;
    div()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::bg())
        // Inside `.guide-prose`, its text is on lines of 1.7.
        .line_height(huntaway_widgets::text::line(1.7))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_h(px(36.))
                .border_b_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .px(px(10.))
                .py(px(4.))
                .text_px(12.)
                .line_height(huntaway_widgets::text::line(1.7))
                .child(icon(Icon::FileCode2, 13., theme::faint()))
                .child(
                    div()
                        .id("name")
                        .min_w_0()
                        .truncate()
                        .font_family(theme::MONO)
                        .text_px(11.5)
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(spec.title.clone().filter(|_| shown.is_none()).unwrap_or_else(|| name.clone())))
                        .titled(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic), name.clone()),
                )
                .when(spec.title.is_some() && shown.is_none(), |d| {
                    d.child(
                        div()
                            .id("path")
                            .min_w_0()
                            .truncate()
                            .font_family(theme::MONO)
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(name.clone()))
                            .titled(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic), name.clone()),
                    )
                })
                .when(shown.is_none(), |d| {
                    d.child(
                        div()
                            .id("root-badge")
                            .flex_none()
                            .rounded(px(4.))
                            .bg(white(0.06))
                            .px(px(6.))
                            .py(px(2.))
                            .text_px(10.5)
                            .line_height(huntaway_widgets::text::line(1.7))
                            .text_color(theme::muted())
                            .tooltip(huntaway_widgets::tooltip::text(if repo {
                                "A file of the project's repository, as it is now. What you type is kept as your own copy: the repository isn't changed."
                            } else {
                                "A file its agent wrote for this subject, in the subject's own folder. What you type is kept as your own copy."
                            }))
                            .child(huntaway_a11y::text(if repo { "repository" } else { "exercise" })),
                    )
                })
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .children(status)
                        .children(actions),
                ),
        )
        .child(body)
}

impl Render for EditorBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.spec.clone();
        let file = match &self.file {
            None => {
                return frame(
                    &spec,
                    None,
                    None,
                    vec![],
                    div()
                        .px(px(12.))
                        .py(px(12.))
                        .text_px(12.5)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("Reading the file…"))
                        .into_any_element(),
                )
                .into_any_element();
            }
            Some(Err(e)) => {
                return frame(
                    &spec,
                    None,
                    None,
                    vec![],
                    div()
                        .px(px(12.))
                        .py(px(12.))
                        .text_px(12.5)
                        .text_color(tw::amber_300())
                        .child(huntaway_a11y::text(e.clone()))
                        .into_any_element(),
                )
                .into_any_element();
            }
            Some(Ok(f)) => f.clone(),
        };
        if self.editor.is_none() {
            self.make_editor(&file, window, cx);
        }
        let Some(editor) = self.editor.clone() else {
            return div().into_any_element();
        };
        let lines = editor.read(cx).line_count();
        let rows = rows_of(&spec, lines, self.tall);
        let height = rows as f32 * LINE + PADDING * 2.;
        let this = cx.entity().downgrade();
        let mut actions: Vec<AnyElement> = vec![];
        let elsewhere = self.elsewhere.as_ref().map(|(p, _)| p.clone());
        if elsewhere.is_some() {
            let t = this.clone();
            let name = spec
                .file
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&spec.file.path)
                .to_owned();
            actions.push(
                div()
                    .id("back")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .px(px(6.))
                    .py(px(2.))
                    .text_px(11.)
                    .text_color(theme::accent())
                    .hover(|s| s.bg(white(0.05)))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = t.update(cx, |b, cx| {
                            b.elsewhere = None;
                            cx.notify();
                        });
                    })
                    .child(icon(Icon::ArrowLeft, 11., theme::accent()))
                    .child(format!("Back to {name}"))
                    .a11y(huntaway_a11y::button(format!("Back to {name}")))
                    .into_any_element(),
            );
        } else if self.edited {
            actions.push(
                div()
                    .id("your-copy")
                    .rounded(px(4.))
                    .bg(alpha(tw::amber_500(), 0.15))
                    .px(px(6.))
                    .py(px(2.))
                    .text_px(10.5)
                    .line_height(huntaway_widgets::text::line(1.7))
                    .text_color(tw::amber_300())
                    .tooltip(huntaway_widgets::tooltip::text("You changed it: your copy is kept for this subject, and the file itself is as it was"))
                    .child(huntaway_a11y::text("your copy"))
                    .into_any_element(),
            );
            let t = this.clone();
            actions.push(icon_button(
                "reset",
                Icon::RotateCcw,
                12.,
                "Reset: drop your copy, and show the file as it is",
                move |_, _, cx| {
                    let _ = t.update(cx, |b, cx| b.reset(cx));
                },
            ));
            if self.can_ask {
                let t = this.clone();
                actions.push(icon_button(
                    "check",
                    Icon::ListChecks,
                    13.,
                    "Ask the subject's agent to check what you changed",
                    move |_, _, cx| {
                        let _ =
                            t.update(cx, |b, cx| b.ask(Some("Check my work on this file."), cx));
                    },
                ));
            }
        }
        if elsewhere.is_none() && self.can_ask {
            let t = this.clone();
            actions.push(icon_button(
                "ask",
                Icon::MessageCircleQuestion,
                13.,
                "Ask about this file, or the lines selected in it",
                move |_, _, cx| {
                    let _ = t.update(cx, |b, cx| b.ask(None, cx));
                },
            ));
        }
        let tall = self.tall;
        let t = this.clone();
        actions.push(icon_button(
            "taller",
            if tall {
                Icon::Minimize2
            } else {
                Icon::Maximize2
            },
            12.,
            if tall { "Smaller" } else { "Taller" },
            move |_, _, cx| {
                let _ = t.update(cx, |b, cx| {
                    b.tall = !b.tall;
                    cx.notify();
                });
            },
        ));
        let shown_editor = self
            .elsewhere
            .as_ref()
            .map_or(editor.clone(), |(_, e)| e.clone());
        let body = div()
            .child(div().w_full().h(px(height)).child(shown_editor))
            .children(self.error.clone().map(|e| {
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
            }))
            .into_any_element();
        let _ = file_ref_text(&spec.file);
        frame(&spec, elsewhere.as_deref(), self.status(cx), actions, body)
            .id(SharedString::from(format!(
                "editor-{}",
                file_ref_text(&spec.file)
            )))
            .a11y(Node::new(Role::Generic).attr("data-editor", file_ref_text(&spec.file)))
            .into_any_element()
    }
}
