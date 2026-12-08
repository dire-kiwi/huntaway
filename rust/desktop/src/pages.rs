//! The app's own pages, drawn as the Electron app's are (apps/desktop/src/main/progressPage.ts and errorPage.ts, data:
//! URLs in the board's dark theme): the progress page while there is no board to show yet (the app is starting a
//! server or waiting for one, or stopping it to quit), and the error page when there is none.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, Context, FontWeight, Hsla, IntoElement, MouseButton,
    ParentElement, Pixels, Render, SharedString, Styled, Window, div, prelude::*, px, relative,
    rgb,
};
use huntaway_widgets::theme;
use huntaway_widgets::window_controls;

use crate::progress::BackupFailure;

/// What the progress page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressState {
    /// What the app is doing as a whole: "Starting Huntaway".
    pub heading: String,
    /// The step now: "Backing up the database".
    pub step: String,
    pub detail: Option<String>,
    /// 0 to 1, or none when the step's share isn't known (a bar that only moves).
    pub share: Option<f64>,
    /// The server's last lines of output.
    pub log: Vec<String>,
}

const BG: u32 = 0x0b0b0e;
const FG: u32 = 0xe6e6ec;
const MUTED: u32 = 0x9a9aab;
const ACCENT: u32 = 0x6366f1;
const TRACK: u32 = 0x24242e;
const PRE_BG: u32 = 0x16161d;
const PRE_FG: u32 = 0xc8c8d0;
const ERROR: u32 = 0xf87171;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// A line of `size` px at line-height 1.5, as CSS has it (19.5 px for 13): GPUI snaps where each lands, as Chromium does.
fn line(size: f32) -> Pixels {
    px(size * 1.5)
}

/// The progress page.
pub struct ProgressPage {
    pub state: ProgressState,
    /// The server's output folded out.
    open: bool,
}

impl ProgressPage {
    pub fn new(state: ProgressState) -> Self {
        Self { state, open: false }
    }

    pub fn set(&mut self, state: ProgressState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }

    fn lines_label(&self) -> String {
        match self.state.log.len() {
            0 => "nothing yet".into(),
            1 => "1 line".into(),
            n => format!("{n} lines"),
        }
    }
}

/// The disclosure triangle Chromium draws before a closed `<summary>` (pointing down when open), in `color`.
fn marker(open: bool, size: f32, color: Hsla) -> impl IntoElement {
    // As Chromium draws it at 13 px: a triangle 8.5 px across, and the text 14 px on.
    let w = size * 0.65;
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let h = bounds.size.height;
            let top = o.y + (h - px(w)) / 2.;
            let mut path = gpui::PathBuilder::fill();
            if open {
                path.move_to(gpui::point(o.x, top));
                path.line_to(gpui::point(o.x + px(w), top));
                path.line_to(gpui::point(o.x + px(w / 2.), top + px(w * 0.866)));
            } else {
                path.move_to(gpui::point(o.x, top));
                path.line_to(gpui::point(o.x + px(w * 0.866), top + px(w / 2.)));
                path.line_to(gpui::point(o.x, top + px(w)));
            }
            path.close();
            if let Ok(p) = path.build() {
                window.paint_path(p, color);
            }
        },
    )
    .w(px((size * 1.077).round()))
    .h(line(size))
    .flex_none()
}

/// The bar: filled to `share`, or a third of it moving across while the share isn't known.
fn bar(share: Option<f64>) -> impl IntoElement {
    let track = div()
        .relative()
        .h(px(6.))
        .rounded(px(3.))
        .bg(c(TRACK))
        .overflow_hidden()
        .mt(px(10.))
        .mb(px(18.));
    match share {
        Some(s) => track.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .rounded(px(3.))
                .bg(c(ACCENT))
                .w(relative(((s.clamp(0., 1.) * 100.).round() / 100.) as f32)),
        ),
        None => track.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(relative(0.3))
                .rounded(px(3.))
                .bg(c(ACCENT))
                .with_animation(
                    "moving",
                    Animation::new(Duration::from_millis(1400))
                        .repeat()
                        .with_easing(gpui::ease_in_out),
                    |el, t| el.left(relative(-0.3 + 1.3 * t)),
                ),
        ),
    }
}

/// The page's column: 640 px wide (less where the window is narrow), 18 % of the window down.
fn column(window: &Window) -> gpui::Div {
    let size = window.viewport_size();
    let width = (size.width - px(64.)).min(px(640.));
    div()
        .w(width)
        .mt(px((f32::from(size.height) * 0.18).round()))
        .flex()
        .flex_col()
}

fn page() -> gpui::Div {
    div()
        .size_full()
        .bg(c(BG))
        .text_color(c(FG))
        .font_family(theme::SANS)
        .text_size(px(14.))
        .line_height(line(14.))
        .flex()
        .justify_center()
}

impl Render for ProgressPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        window.set_window_title(&s.heading);
        let toggle = cx.listener(|this, _, _, cx| {
            this.open = !this.open;
            cx.notify();
        });
        let log = if s.log.is_empty() {
            "Nothing yet.".to_owned()
        } else {
            s.log.join("\n")
        };
        page().relative().child(
            column(window)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(c(MUTED))
                        .text_size(px(13.))
                        // Chromium lays out 19.5 and 19.5 and snaps where each lands; GPUI rounds each
                        // height, so the two take 20 and 19, to land the bar on the same row.
                        .line_height(px(20.))
                        .mb(px(18.))
                        .child(div().size(px(10.)).rounded(px(3.)).bg(c(ACCENT)))
                        .child("Huntaway"),
                )
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(line(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .mb(px(18.))
                        .child(format!("{}\u{2026}", s.heading)),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(s.step.clone())),
                )
                .child(
                    div()
                        .text_color(c(MUTED))
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .min_h(px(19.))
                        .child(SharedString::from(s.detail.clone().unwrap_or_default())),
                )
                .child(bar(s.share))
                .child(
                    div()
                        .text_color(c(MUTED))
                        .text_size(px(13.))
                        .line_height(line(13.))
                        .mb(px(22.))
                        .child(
                            "This can take a minute, longer on a big board. Please wait, and don't reload or close \
                             this window: the board opens here by itself once the server is ready.",
                        ),
                )
                .child(
                    div()
                        .text_color(c(MUTED))
                        .text_size(px(13.))
                        .line_height(line(13.))
                        .child(
                            div()
                                .id("summary")
                                // A line Chromium draws a pixel and a half lower in its box than GPUI after the
                                // two lines above.
                                .pt(px(1.))
                                .flex()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, toggle)
                                .child(marker(self.open, 13., c(MUTED)))
                                .child(format!("The server's output ({})", self.lines_label())),
                        )
                        .when(self.open, |d| {
                            d.child(
                                div()
                                    .id("log")
                                    .mt(px(8.))
                                    .p(px(12.))
                                    .border_1()
                                    .border_color(c(TRACK))
                                    .rounded(px(8.))
                                    .bg(c(PRE_BG))
                                    .text_color(c(PRE_FG))
                                    .font_family(theme::MONO)
                                    .text_size(px(12.))
                                    .line_height(px(12. * 1.45))
                                    .max_h(px(f32::from(window.viewport_size().height) * 0.4))
                                    .overflow_y_scroll()
                                    .child(log),
                            )
                        }),
                ),
        )
        .child(window_controls::strip())
    }
}

/// What the error page offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorAction {
    Retry,
    /// Start without a backup of the database (a backup that failed).
    SkipBackup,
}

/// What the error page does with a button pressed.
type OnAction = Box<dyn Fn(ErrorAction, &mut Window, &mut App)>;

/// The error page: what went wrong, the server's last output, desktop.json's path, and Retry.
pub struct ErrorPage {
    pub title: Option<String>,
    pub message: String,
    pub backup: Option<BackupFailure>,
    pub log: Vec<String>,
    pub config_path: String,
    on_action: Option<OnAction>,
}

impl ErrorPage {
    pub fn new(
        title: Option<String>,
        message: String,
        backup: Option<BackupFailure>,
        log: Vec<String>,
        config_path: String,
    ) -> Self {
        Self {
            title,
            message,
            backup,
            log,
            config_path,
            on_action: None,
        }
    }

    pub fn on_action(&mut self, f: impl Fn(ErrorAction, &mut Window, &mut App) + 'static) {
        self.on_action = Some(Box::new(f));
    }

    fn button(
        &self,
        action: ErrorAction,
        label: &'static str,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(label)
            .mt(px(8.))
            .mr(px(8.))
            .px(px(14.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(c(if primary { ACCENT } else { TRACK }))
            .text_color(gpui::white())
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(f) = &this.on_action {
                    f(action, window, cx);
                }
            }))
    }
}

impl Render for ErrorPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title("Huntaway");
        let heading = |text: String| {
            div()
                .text_size(px(21.))
                .font_weight(FontWeight::BOLD)
                .my(px(17.4))
                .child(text)
        };
        let pre = |text: String, color: u32| {
            div()
                .font_family(theme::MONO)
                .text_size(px(13.))
                .text_color(c(color))
                .my(px(13.))
                .child(text)
        };
        let mut body = div().flex().flex_col();
        match &self.backup {
            Some(b) => {
                let fix = match b.reason.as_str() {
                    "space" => format!(
                        "Free some space on that disk (older backups in {} can go), then Retry.",
                        b.dir
                    ),
                    "permissions" => format!("Let Huntaway write to {}, then Retry.", b.dir),
                    _ => "Retry, or start without a backup.".into(),
                };
                body = body
                    .child(heading("Huntaway couldn't back up its database".into()))
                    .child(div().max_w(px(720.)).child(
                        "When its version changes, Huntaway copies the database before the new version opens it, so \
                         that it can go back with its data if the new version is no good. This time it couldn't:",
                    ))
                    .child(pre(b.why.clone(), ERROR))
                    .child(div().max_w(px(720.)).child(format!(
                        "{fix} Start without a backup opens the database as it is: if the new version changes it, \
                         there's no copy from before to go back to."
                    )));
            }
            None => {
                body = body
                    .child(heading(
                        self.title
                            .clone()
                            .unwrap_or_else(|| "Huntaway couldn't start".into()),
                    ))
                    .child(pre(self.message.clone(), ERROR));
            }
        }
        let mut buttons =
            div()
                .flex()
                .my(px(14.))
                .child(self.button(ErrorAction::Retry, "Retry", true, cx));
        if self.backup.is_some() {
            buttons = buttons.child(self.button(
                ErrorAction::SkipBackup,
                "Start without a backup",
                false,
                cx,
            ));
        }
        let log = (!self.log.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mt(px(24.))
                        .text_color(c(MUTED))
                        .child("The server's last output:"),
                )
                .child(
                    div()
                        .id("log")
                        .font_family(theme::MONO)
                        .text_size(px(12.))
                        .text_color(c(PRE_FG))
                        .bg(c(PRE_BG))
                        .border_1()
                        .border_color(c(TRACK))
                        .rounded(px(8.))
                        .p(px(12.))
                        .max_h(px(f32::from(window.viewport_size().height) * 0.5))
                        .overflow_y_scroll()
                        .child(self.log.join("\n")),
                )
        });
        let page = div()
            .id("error")
            .size_full()
            .overflow_y_scroll()
            .bg(c(BG))
            .text_color(c(FG))
            .font_family(theme::SANS)
            .text_size(px(14.))
            .p(px(40.))
            .child(body)
            .child(buttons)
            .children(log)
            .child(
                div()
                    .my(px(14.))
                    .text_color(c(MUTED))
                    .child(format!("Config: {}", self.config_path)),
            );
        // Over the page, not in what scrolls (`DRAG_STRIP`).
        div()
            .relative()
            .size_full()
            .child(page)
            .child(window_controls::strip())
    }
}
