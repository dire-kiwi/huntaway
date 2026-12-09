//! A file of the Code tab (apps/web/src/components/code/FileView.tsx's `CodeLines`): its lines numbered and
//! highlighted as the Changes tab's diffs are, the symbol looked up marked where it's used. A click on a name looks it
//! up; a click on a line's number picks the line; its text can be selected (huntaway-markdown's `select`). The lines are a virtual list (`uniform_list`), 20px each, that
//! scrolls sideways as wide as the longest line, the numbers staying where they are.

use std::borrow::Cow;
use std::rc::Rc;

use gpui::{
    App, Context, FontStyle, FontWeight, Hsla, IntoElement, ListHorizontalSizingBehavior,
    MouseButton, ParentElement, Render, ScrollStrategy, SharedString, Styled, StyledText, TextRun,
    UniformListScrollHandle, Window, div, font, prelude::*, px, rgb, uniform_list,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_markdown::highlight::{self, Run};
use huntaway_markdown::select::{Area, Lines};
use huntaway_widgets::popover::Measured;
use huntaway_widgets::theme::{self, alpha, tw};

use super::tree::{pieces, split_lines};

const LINE_H: f32 = 20.;
/// highlight.ts's MAX_FILE_LINES.
const MAX_FILE_LINES: usize = 20_000;

type OnLook = Rc<dyn Fn(&str, &mut Window, &mut App)>;
type OnLine = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The file's text, for selecting it.
struct FileText {
    text: Rc<str>,
    lines: Rc<Vec<(usize, usize)>>,
}

impl Lines for FileText {
    fn count(&self) -> usize {
        self.lines.len()
    }
    fn text(&self, n: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.lines.get(n).map_or("", |&(s, e)| &self.text[s..e]))
    }
}

pub struct CodeLines {
    path: String,
    text: Rc<str>,
    lines: Rc<Vec<(usize, usize)>>,
    runs: Option<Rc<Vec<Vec<Run>>>>,
    selectable: Rc<FileText>,
    highlighting: Option<gpui::Task<()>>,
    /// The line shown (from 1) and the symbol marked.
    pub line: Option<usize>,
    pub mark: Option<String>,
    scrolled_to: Option<usize>,
    longest: usize,
    scroll: UniformListScrollHandle,
    bounds: Measured,
    pub on_look: Option<OnLook>,
    pub on_line: Option<OnLine>,
}

/// The width of one column of the mono at 12.5px.
pub fn ch(window: &Window, size: f32) -> f32 {
    f32::from(huntaway_widgets::text::text_width(
        window,
        "0",
        theme::MONO,
        size,
        FontWeight::NORMAL,
    ))
}

/// How many columns `s` takes, a tab to the next multiple of 4.
fn columns(s: &str) -> usize {
    s.chars()
        .fold(0, |c, ch| if ch == '\t' { c + 4 - c % 4 } else { c + 1 })
}

pub fn color(c: u32) -> Hsla {
    rgb(c).into()
}

/// `text`'s pieces as one line of runs, tabs as spaces to the next stop of 4: highlighted in `runs` (all `plain`
/// without), `mark`'s uses on an amber ground.
pub fn styled_line(
    text: &str,
    runs: Option<&[Run]>,
    mark: Option<&str>,
    plain: Hsla,
) -> (String, Vec<TextRun>) {
    let lens: Vec<usize> = runs
        .map(|r| r.iter().map(|r| r.len).collect())
        .unwrap_or_default();
    let mut out = String::new();
    let mut out_runs = Vec::new();
    let mut col = 0;
    for p in pieces(text, &lens, mark) {
        let start = out.len();
        for ch in text[p.start..p.end].chars() {
            if ch == '\t' {
                let n = 4 - col % 4;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            } else {
                out.push(ch);
                col += 1;
            }
        }
        let r = p.run.and_then(|i| runs.and_then(|r| r.get(i)));
        let mut f = font(theme::MONO);
        if r.is_some_and(|r| r.italic) {
            f.style = FontStyle::Italic;
        }
        if r.is_some_and(|r| r.bold) {
            f.weight = FontWeight::SEMIBOLD;
        }
        out_runs.push(TextRun {
            len: out.len() - start,
            font: f,
            color: r.map_or(plain, |r| color(r.color)),
            background_color: p.mark.then(|| alpha(tw::amber_400(), 0.2)),
            underline: None,
            strikethrough: None,
        });
    }
    (out, out_runs)
}

impl CodeLines {
    pub fn new(path: String, text: Rc<str>, cx: &mut Context<Self>) -> Self {
        // Where each line is in the text (split_lines' slices are of it).
        let lines: Vec<(usize, usize)> = split_lines(&text)
            .into_iter()
            .map(|l| {
                let start = l.as_ptr() as usize - text.as_ptr() as usize;
                (start, start + l.len())
            })
            .collect();
        let longest = lines
            .iter()
            .enumerate()
            .max_by_key(|(_, (s, e))| columns(&text[*s..*e]))
            .map_or(0, |(i, _)| i);
        let lines = Rc::new(lines);
        let mut view = Self {
            path,
            selectable: Rc::new(FileText {
                text: text.clone(),
                lines: lines.clone(),
            }),
            text,
            lines,
            runs: None,
            highlighting: None,
            line: None,
            mark: None,
            scrolled_to: None,
            longest,
            scroll: UniformListScrollHandle::new(),
            bounds: Measured::default(),
            on_look: None,
            on_line: None,
        };
        view.highlight(cx);
        view
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn text(&self) -> &Rc<str> {
        &self.text
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        if self.lines.len() > MAX_FILE_LINES {
            return;
        }
        let Some(lang) = highlight::lang_for_path(&self.path) else {
            return;
        };
        let text = self.text.to_string();
        let work = cx
            .background_executor()
            .spawn(async move { highlight::highlight(&lang, &text) });
        self.highlighting = Some(cx.spawn(async move |this, cx| {
            let runs = work.await;
            this.update(cx, |v, cx| {
                v.runs = runs.map(Rc::new);
                cx.notify();
            })
            .ok();
        }));
    }

    fn line_text(&self, n: usize) -> &str {
        self.lines.get(n).map_or("", |&(s, e)| &self.text[s..e])
    }
}

impl Render for CodeLines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.lines.len();
        let digits = count.to_string().len();
        let ch = ch(window, 12.5);
        let num_w = (digits + 3) as f32 * ch;
        // The line asked for, once: a third of the way down, unless it's in view already (`Center` is near enough).
        if self.line != self.scrolled_to {
            self.scrolled_to = self.line;
            if let Some(l) = self.line {
                self.scroll
                    .scroll_to_item(l.saturating_sub(1), ScrollStrategy::Nearest);
            }
        }
        let scroll_x = self.scroll.0.borrow().base_handle.offset().x;
        let this = cx.entity().downgrade();
        let (text, lines, runs) = (self.text.clone(), self.lines.clone(), self.runs.clone());
        let (mark, on_line_at) = (self.mark.clone(), self.line);
        let on_line = self.on_line.clone();
        let plain: Hsla = if runs.is_some() {
            color(highlight::DEFAULT_FG)
        } else {
            theme::fg().into()
        };
        // A click (not a selection) on a name looks it up.
        let area = Area::new(format!("file:{}", cx.entity_id()), self.selectable.clone())
            .scroller()
            .on_click({
                let (bounds, scroll) = (self.bounds.clone(), self.scroll.clone());
                move |pos, e, window, cx| {
                    let Some(b) = bounds.get() else { return };
                    let offset = scroll.0.borrow().base_handle.offset();
                    let x = f32::from(e.position.x - b.origin.x - offset.x) - num_w;
                    this.update(cx, |v, cx| {
                        let line = v.line_text(pos.block);
                        // On the line's text, or the 24px after it (`pr-6`).
                        if x < 0. || x > columns(line) as f32 * ch + 24. {
                            return;
                        }
                        let word = huntaway_shared::symbols::word_at(line, pos.offset);
                        if let (Some(w), Some(f)) = (word, v.on_look.clone()) {
                            cx.defer_in(window, move |_, window, cx| f(&w.name, window, cx));
                        }
                    })
                    .ok();
                }
            });
        let lines_area = area.clone();
        let list = uniform_list("code-lines", count, move |range, _, _| {
            range
                .map(|n| {
                    let (s, e) = lines[n];
                    let line = &text[s..e];
                    let on = on_line_at == Some(n + 1);
                    let (shown, styled) = if line.is_empty() {
                        (" ".to_string(), vec![])
                    } else {
                        styled_line(
                            line,
                            runs.as_ref().and_then(|r| r.get(n)).map(Vec::as_slice),
                            mark.as_deref(),
                            plain,
                        )
                    };
                    let on_line = on_line.clone();
                    let spans = super::spans::code_spans(
                        line,
                        runs.as_ref().and_then(|r| r.get(n)).map(Vec::as_slice),
                        ch,
                    );
                    div()
                        .id(n)
                        .relative()
                        .flex()
                        .h(px(LINE_H))
                        .whitespace_nowrap()
                        .when(on, |d| d.bg(alpha(theme::accent(), 0.15)))
                        .child(
                            div().flex_none().pl(px(num_w)).pr(px(24.)).child(
                                div()
                                    .relative()
                                    .child(
                                        lines_area
                                            .line(
                                                n,
                                                if styled.is_empty() {
                                                    StyledText::new(shown)
                                                } else {
                                                    StyledText::new(shown).with_runs(styled)
                                                },
                                            )
                                            .silent(),
                                    )
                                    .child(spans)
                                    .a11y(Node::new(Role::Text).attr("data-code", "")),
                            ),
                        )
                        .child(
                            div()
                                .id(("num", n))
                                .absolute()
                                .top_0()
                                .left(-scroll_x)
                                .w(px(num_w))
                                .h(px(LINE_H))
                                .pr(px(2. * ch))
                                .flex()
                                .justify_end()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .when(on, |d| d.bg(rgb(0x1a1a2e)).text_color(theme::muted()))
                                .when(!on, |d| {
                                    d.bg(theme::bg())
                                        .text_color(alpha(theme::faint(), 0.7))
                                        .hover(|s| s.text_color(theme::muted()))
                                })
                                .on_click(move |_, window, cx| {
                                    if let Some(f) = &on_line {
                                        f(n + 1, window, cx)
                                    }
                                })
                                .child(huntaway_a11y::text(SharedString::from(
                                    (n + 1).to_string(),
                                ))),
                        )
                        .a11y(Node::new(Role::Generic).attr("data-n", n.to_string()).attr(
                            "class",
                            if on {
                                "flex h-5 whitespace-pre bg-accent/15"
                            } else {
                                "flex h-5 whitespace-pre"
                            },
                        ))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(Some(self.longest))
        .track_scroll(&self.scroll)
        .size_full()
        .font_family(theme::MONO)
        .text_size(px(12.5))
        .line_height(px(LINE_H));
        div()
            .id("code-lines-box")
            .relative()
            .size_full()
            .py(px(4.))
            .child(self.bounds.measure())
            .child(area.wrap(list))
    }
}
