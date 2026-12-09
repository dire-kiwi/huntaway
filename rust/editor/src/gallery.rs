//! A page of the React app's inputs drawn with [`TextInput`], to compare with them (rust/web's `?page=inputs`, against
//! parity/inputs.html, which draws the React components' markup with the web build's stylesheet; parity/compare.mjs
//! screenshots both). Each input is where the HTML page puts it; `state` picks what they show.

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Pixels,
    Render, Styled, Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder, px, rgb,
    size, svg,
};

use crate::completion::{CompletionItem, Completions};
use crate::style::colors;
use crate::{InputStyle, Keys, Selection, TextArea, TextInput};

/// What the page shows (`?state=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    /// Every input empty, showing its placeholder.
    Empty,
    /// Every input with text.
    Text,
    /// With text, input `n` (0 the search box, 1 the title, 2 the password, 3 the description, 4 the composer)
    /// focused with the caret at the end.
    Focus(usize),
    /// With text, input `n` focused with some of it selected.
    Select(usize),
    /// The description focused with a `/` typed and its completion list open.
    Completion,
}

impl PageState {
    pub fn parse(s: &str) -> Self {
        let n = |p: &str| s.strip_prefix(p).and_then(|n| n.parse().ok());
        match s {
            "text" => Self::Text,
            "completion" => Self::Completion,
            _ => {
                if let Some(i) = n("focus-") {
                    Self::Focus(i)
                } else if let Some(i) = n("select-") {
                    Self::Select(i)
                } else {
                    Self::Empty
                }
            }
        }
    }
}

/// The texts, as parity/inputs.html has them.
pub const TEXTS: [&str; 5] = [
    "login",
    "Fix the login redirect",
    "hunter22",
    "The login page sends people back to / after they sign in,\nnot to the page they asked for.\n\nKeep the ?next= parameter through the OAuth round trip.",
    "Looks good. Can you also add a test for the redirect?",
];

/// What `select-n` selects of each.
pub const SELECTED: [(usize, usize); 5] = [(0, 5), (8, 13), (0, 8), (15, 73), (25, 35)];

pub const COMPLETION_TEXT: &str = "Fix the login redirect /";

/// The left, top and width of each input on the page.
const PLACES: [(f32, f32, Option<f32>); 5] = [
    (40., 40., None),
    (40., 96., Some(420.)),
    (480., 96., Some(240.)),
    (40., 152., Some(560.)),
    (40., 360., Some(560.)),
];

pub struct InputsPage {
    inputs: Vec<Entity<TextInput>>,
    drawn: Option<Box<dyn FnOnce()>>,
}

/// The new task dialog's `/` list, for the completion state.
fn slash_completions(text: &str, caret: usize) -> Option<Completions> {
    let before = &text[..caret];
    let start = before.rfind('/')?;
    if before[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let query = &before[start + 1..];
    if !query.chars().all(|c| c.is_alphanumeric() || c == '-') {
        return None;
    }
    let items = [
        ("task", "Task"),
        ("scratch", "Scratch"),
        ("plan", "Plan"),
        ("bug", "Bug label"),
    ]
    .into_iter()
    .filter(|(v, _)| v.starts_with(query))
    .map(|(v, label)| CompletionItem::new(format!("/{v}"), label, format!("/{v} ")))
    .collect();
    Some(Completions {
        range: start..caret,
        items,
        title: Some("Type, label or command".into()),
        width: px(288.),
        caret: None,
        below_line: false,
        name: Some("Type, label or command".into()),
        enter_breaks: false,
    })
}

impl InputsPage {
    pub fn new(state: PageState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholders = [
            "Search tasks",
            "Title",
            "Password",
            "Describe the task. This becomes the agent's instructions (markdown), and a title is written from it.",
            "Reply to the agent…",
        ];
        let filled = state != PageState::Empty;
        let inputs: Vec<Entity<TextInput>> = (0..5)
            .map(|i| {
                cx.new(|cx| {
                    let input = match i {
                        0 => TextInput::new(window, cx).with_style(InputStyle::search()),
                        1 => TextInput::new(window, cx),
                        2 => TextInput::new(window, cx).with_password(true),
                        3 => TextArea::new(window, cx)
                            .with_style(InputStyle::description())
                            .with_completions(Box::new(slash_completions)),
                        _ => TextArea::new(window, cx)
                            .with_style(InputStyle::composer())
                            .with_keys(Keys::composer()),
                    };
                    let text = match (state, i) {
                        (PageState::Completion, 3) => COMPLETION_TEXT,
                        (PageState::Completion, _) => "",
                        _ if filled => TEXTS[i],
                        _ => "",
                    };
                    input.with_placeholder(placeholders[i]).with_text(text)
                })
            })
            .collect();
        let focus = match state {
            PageState::Focus(i) | PageState::Select(i) => Some(i),
            PageState::Completion => Some(3),
            _ => None,
        };
        if let Some(input) = focus.and_then(|i| inputs.get(i)) {
            input.update(cx, |input, cx| {
                if let PageState::Select(i) = state {
                    let (a, b) = SELECTED[i];
                    input.select(Selection::new(a, b), cx);
                }
                input.focus(window, cx);
            });
        }
        Self {
            inputs,
            drawn: None,
        }
    }

    /// Input `i` (in [`PageState::Focus`]'s order).
    pub fn input(&self, i: usize) -> &Entity<TextInput> {
        &self.inputs[i]
    }

    /// Calls `f` once the page has drawn.
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.drawn = Some(Box::new(f));
    }
}

impl Render for InputsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(f) = self.drawn.take() {
            window.on_next_frame(move |_, _| f());
        }
        let place = |i: usize, child: AnyElement| {
            let (left, top, width) = PLACES[i];
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .when_some(width, |d, w| d.w(px(w)))
                .child(child)
        };
        let [search, title, password, description, composer] =
            [0, 1, 2, 3, 4].map(|i| self.inputs[i].clone());
        let composer_focused = composer.read(cx).is_focused(window);
        // In the accessibility tree's root, for a page with the mirror (rust/web's `page=inputs&a11y=1`).
        huntaway_a11y::root(
            div()
                .size_full()
                .relative()
                .bg(rgb(0x0b0b0e))
                .text_color(colors::fg())
                .text_size(px(14.))
                // The search box: its icon at `left-2`, centred.
                .child(place(
                    0,
                    div()
                        .relative()
                        .child(search)
                        .child(
                            svg()
                                .path("icons/search.svg")
                                .absolute()
                                .left(px(8.))
                                .top(px((28. - 13.) / 2.))
                                .size(px(13.))
                                .text_color(colors::faint()),
                        )
                        .into_any_element(),
                ))
                .child(place(1, title.into_any_element()))
                .child(place(2, password.into_any_element()))
                .child(place(3, description.into_any_element()))
                // The composer's box: `rounded-2xl border border-line-strong bg-panel-2 focus-within:border-accent/50`,
                // its text area, and a row for its controls (`px-3 pb-2`, `h-7`).
                .child(place(
                    4,
                    div()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(if composer_focused {
                            colors::alpha(colors::accent(), 0.5)
                        } else {
                            colors::line_strong().into()
                        })
                        .bg(colors::panel_2())
                        .child(composer)
                        .child(div().px(px(12.)).pb(px(8.)).child(div().h(px(28.))))
                        .into_any_element(),
                )),
        )
    }
}

/// Opens the page in a window of `width` x `height` (on the web, the page's canvas).
pub fn open_inputs_window(
    cx: &mut App,
    state: PageState,
    width: Pixels,
    height: Pixels,
) -> Entity<InputsPage> {
    crate::bind_keys(cx);
    let bounds = Bounds::centered(None, size(width, height), cx);
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| InputsPage::new(state, window, cx)),
        )
        .expect("failed to open the inputs window");
    cx.activate(true);
    window
        .update(cx, |_, _, cx| cx.entity())
        .expect("the window was just opened")
}
