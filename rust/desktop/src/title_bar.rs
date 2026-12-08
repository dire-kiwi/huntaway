//! The windows have no title bar (HE-140, apps/desktop/src/main/titleBar.ts): the board's top bars move the window
//! (huntaway-widgets' `window_controls`, whose [`WindowHost`] this is). macOS keeps its traffic lights, over the
//! sidebar's top bar. On Linux GPUI draws nothing of the window's, so its buttons are drawn here, as Electron's window
//! controls overlay is, over the right of the page's top bar (or where the desktop's button layout has them), and its
//! edges resize it. A tiling desktop gets no buttons: it places, sizes and closes windows itself. A window system that
//! draws a title bar whatever it's asked (X11 without a compositor) keeps its own, with nothing drawn here.
//!
//! The app isn't built for Windows, whose hit test GPUI answers from `window_control_area`s rather than these.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, CursorStyle, Decorations, Global, Hsla, IntoElement, MouseButton,
    Pixels, Point, Render, ResizeEdge, TitlebarOptions, Window, WindowButton, WindowButtonLayout,
    WindowControls, WindowDecorations, WindowOptions, div, point, prelude::*, px, rgb, size,
};
use huntaway_widgets::window_controls::{self, Overlay, TOP_BAR, WindowHost};

/// `XDG_CURRENT_DESKTOP`'s names (lower-cased) for desktops that tile their windows.
const TILING: [&str; 13] = [
    "hyprland",
    "sway",
    "niri",
    "i3",
    "river",
    "qtile",
    "bspwm",
    "awesome",
    "dwm",
    "xmonad",
    "herbstluftwm",
    "leftwm",
    "miracle-wm",
];

/// Whether `desktop_env` (`XDG_CURRENT_DESKTOP`, a `:`-separated list) names a tiling desktop.
pub fn is_tiling(desktop_env: Option<&str>) -> bool {
    desktop_env
        .unwrap_or_default()
        .split(':')
        .any(|name| TILING.contains(&name.trim().to_lowercase().as_str()))
}

/// The buttons' colours: the stock theme's background and muted text, as the top bars are on the page's background.
const COLOR: u32 = 0x0b0b0e;
const SYMBOL: u32 = 0x9a9aab;

/// A drawn button's width, and its symbol's size and stroke: Electron's overlay on Linux, measured.
const BUTTON: f32 = 32.;
const SYMBOL_SIZE: f32 = 10.;
const STROKE: f32 = 2.;

/// Where macOS's traffic lights are, and the room they take: Electron's overlay there, `trafficLightPosition` before
/// and after the three (54 wide).
const TRAFFIC_LIGHTS: (f32, f32) = (16., 17.);
const TRAFFIC_LIGHTS_ROOM: f32 = 16. + 54. + 16.;

/// How far in from the window's edge a press resizes it, and from its corners both ways (Chromium's).
const EDGE: f32 = 5.;
const CORNER: f32 = 16.;

/// Who draws the windows' buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Buttons {
    /// macOS, over the page's top left.
    TrafficLights,
    /// This app, where the window system leaves the window's decorations to it.
    Drawn,
    /// A tiling desktop.
    None,
}

/// What a window is like at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub decorations: Decorations,
    pub fullscreen: bool,
    pub maximized: bool,
    pub controls: WindowControls,
}

impl State {
    fn of(window: &Window) -> Self {
        Self {
            decorations: window.window_decorations(),
            fullscreen: window.is_fullscreen(),
            maximized: window.is_maximized(),
            controls: window.window_controls(),
        }
    }
}

/// The windows' title bars, on this platform and desktop.
pub struct TitleBar {
    pub buttons: Buttons,
    /// The desktop's button layout, as it last was.
    layout: Cell<Option<WindowButtonLayout>>,
    /// A screenshot's window, which has no window system to say.
    shown_as: Option<State>,
}

impl TitleBar {
    /// For the platform `os` (`std::env::consts::OS`) under `desktop_env` (`XDG_CURRENT_DESKTOP`).
    pub fn new(os: &str, desktop_env: Option<&str>) -> Self {
        Self {
            buttons: match os {
                "macos" => Buttons::TrafficLights,
                "linux" if is_tiling(desktop_env) => Buttons::None,
                _ => Buttons::Drawn,
            },
            layout: Cell::new(None),
            shown_as: None,
        }
    }

    /// Its windows taken to be as `state` says (for a screenshot).
    pub fn shown_as(mut self, state: State) -> Self {
        self.shown_as = Some(state);
        self
    }

    /// `options` with no title bar of the system's (`titleBarOptions`).
    pub fn options(&self, options: WindowOptions) -> WindowOptions {
        let lights = self.buttons == Buttons::TrafficLights;
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Huntaway".into()),
                appears_transparent: true,
                traffic_light_position: lights
                    .then(|| point(px(TRAFFIC_LIGHTS.0), px(TRAFFIC_LIGHTS.1))),
            }),
            // The bars' own presses move the window (macOS): AppKit would hold a click back to see a double one.
            app_owns_titlebar_drag: true,
            window_decorations: Some(WindowDecorations::Client),
            ..options
        }
    }

    fn state(&self, window: &Window) -> State {
        self.shown_as.unwrap_or_else(|| State::of(window))
    }

    /// The buttons to draw, at the window's left and right, for a window in `state`.
    fn drawn(&self, state: &State) -> (Vec<WindowButton>, Vec<WindowButton>) {
        if self.buttons != Buttons::Drawn
            || state.fullscreen
            || !matches!(state.decorations, Decorations::Client { .. })
        {
            return Default::default();
        }
        let can = |b: &WindowButton| match b {
            WindowButton::Minimize => state.controls.minimize,
            WindowButton::Maximize => state.controls.maximize,
            WindowButton::Close => true,
        };
        let side = |side: &[Option<WindowButton>]| -> Vec<WindowButton> {
            side.iter().flatten().copied().filter(can).collect()
        };
        match self.layout.get() {
            Some(l) => (side(&l.left), side(&l.right)),
            None => {
                use WindowButton::*;
                (vec![], side(&[Some(Minimize), Some(Maximize), Some(Close)]))
            }
        }
    }

    /// What the buttons take of the top of the page in `state`.
    fn room(&self, state: &State) -> Overlay {
        if self.buttons == Buttons::TrafficLights {
            return if state.fullscreen {
                Overlay::default()
            } else {
                Overlay {
                    left: TRAFFIC_LIGHTS_ROOM,
                    right: 0.,
                    height: TOP_BAR,
                }
            };
        }
        let (left, right) = self.drawn(state);
        if left.is_empty() && right.is_empty() {
            return Overlay::default();
        }
        Overlay {
            left: left.len() as f32 * BUTTON,
            right: right.len() as f32 * BUTTON,
            height: TOP_BAR,
        }
    }
}

impl WindowHost for TitleBar {
    fn on(&self, _: &Window) -> bool {
        true
    }
    fn overlay(&self, window: &Window) -> Overlay {
        self.room(&self.state(window))
    }
    fn start_move(&self, window: &mut Window) {
        window.start_window_move();
    }
    fn double_click(&self, window: &mut Window) {
        if self.buttons == Buttons::TrafficLights {
            // What System Settings says a double click does.
            window.titlebar_double_click();
        } else {
            window.zoom_window();
        }
    }
    fn menu(&self, at: Point<Pixels>, window: &mut Window) {
        if self.buttons != Buttons::TrafficLights && self.state(window).controls.window_menu {
            window.show_window_menu(at);
        }
    }
}

struct Current(Rc<TitleBar>);

impl Global for Current {}

/// Sets the app's windows' title bars (at start).
pub fn install(title_bar: TitleBar, cx: &mut App) {
    // The controls on a bar are the accessibility tree's, which isn't kept natively otherwise.
    huntaway_a11y::set_enabled(true);
    let title_bar = Rc::new(title_bar);
    window_controls::set_host(cx, title_bar.clone());
    cx.set_global(Current(title_bar));
}

/// The edges of a window in `state` that resize it: those that are its own to resize by.
fn edges(state: &State) -> Vec<ResizeEdge> {
    let Decorations::Client { tiling } = state.decorations else {
        return vec![];
    };
    if state.fullscreen || state.maximized {
        return vec![];
    }
    let (top, left, right, bottom) = (!tiling.top, !tiling.left, !tiling.right, !tiling.bottom);
    [
        (ResizeEdge::Top, top),
        (ResizeEdge::Left, left),
        (ResizeEdge::Right, right),
        (ResizeEdge::Bottom, bottom),
        // Over the sides' ends.
        (ResizeEdge::TopLeft, top && left),
        (ResizeEdge::TopRight, top && right),
        (ResizeEdge::BottomLeft, bottom && left),
        (ResizeEdge::BottomRight, bottom && right),
    ]
    .into_iter()
    .filter_map(|(edge, own)| own.then_some(edge))
    .collect()
}

/// The boxes of `edge`: a strip along the side, or an L in the corner, as its middle is the page's.
fn edge_boxes(edge: ResizeEdge) -> Vec<gpui::Div> {
    use ResizeEdge::*;
    let strip = || div().absolute();
    let (e, c) = (px(EDGE), px(CORNER));
    match edge {
        Top => vec![strip().top_0().left_0().right_0().h(e)],
        Bottom => vec![strip().bottom_0().left_0().right_0().h(e)],
        Left => vec![strip().top_0().bottom_0().left_0().w(e)],
        Right => vec![strip().top_0().bottom_0().right_0().w(e)],
        TopLeft => vec![
            strip().top_0().left_0().w(c).h(e),
            strip().top_0().left_0().w(e).h(c),
        ],
        TopRight => vec![
            strip().top_0().right_0().w(c).h(e),
            strip().top_0().right_0().w(e).h(c),
        ],
        BottomLeft => vec![
            strip().bottom_0().left_0().w(c).h(e),
            strip().bottom_0().left_0().w(e).h(c),
        ],
        BottomRight => vec![
            strip().bottom_0().right_0().w(c).h(e),
            strip().bottom_0().right_0().w(e).h(c),
        ],
    }
}

fn edge_cursor(edge: ResizeEdge) -> CursorStyle {
    use ResizeEdge::*;
    match edge {
        Top | Bottom => CursorStyle::ResizeUpDown,
        Left | Right => CursorStyle::ResizeLeftRight,
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// A button's symbol: Electron's, each in a 10 px box.
fn symbol(button: WindowButton, maximized: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let color: Hsla = rgb(SYMBOL).into();
            let o = bounds.origin;
            let mut fill = |x: f32, y: f32, w: f32, h: f32| {
                let at = gpui::Bounds::new(o + point(px(x), px(y)), size(px(w), px(h)));
                window.paint_quad(gpui::fill(at, color));
            };
            let (s, t) = (SYMBOL_SIZE, STROKE);
            match button {
                WindowButton::Minimize => fill(0., s - t, s, t),
                WindowButton::Maximize => {
                    // The window (at the top right, smaller, over another's left and bottom sides when maximized).
                    let (x, w) = if maximized { (3., 7.) } else { (0., s) };
                    fill(x, 0., w, t);
                    fill(x, w - t, w, t);
                    fill(x, t, t, w - 2. * t);
                    fill(s - t, t, t, w - 2. * t);
                    if maximized {
                        fill(0., 2., t, s - 2.);
                        fill(t, s - t, s - 2. - t, t);
                    }
                }
                WindowButton::Close => {
                    let mut path = gpui::PathBuilder::stroke(px(t));
                    let inset = t / 2.;
                    path.move_to(o + point(px(inset), px(inset)));
                    path.line_to(o + point(px(s - inset), px(s - inset)));
                    path.move_to(o + point(px(s - inset), px(inset)));
                    path.line_to(o + point(px(inset), px(s - inset)));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        },
    )
    .size(px(SYMBOL_SIZE))
}

/// What closes the window.
pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

fn button(button: WindowButton, maximized: bool, close: &Close) -> AnyElement {
    let close = close.clone();
    let symbol_color: Hsla = rgb(SYMBOL).into();
    div()
        .id(button.id())
        .debug_selector(|| button.id().to_owned())
        .group("window-button")
        .w(px(BUTTON))
        .h(px(TOP_BAR))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(28.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .group_hover("window-button", |s| s.bg(symbol_color.opacity(0.14)))
                .child(symbol(button, maximized)),
        )
        .on_click(move |_, window, cx| match button {
            WindowButton::Minimize => window.minimize_window(),
            WindowButton::Maximize => window.zoom_window(),
            WindowButton::Close => close(window, cx),
        })
        .into_any_element()
}

/// Over everything the page draws, its dialogs and menus too.
const OVER_PAGE: usize = 1_000_000;

/// `page` as all a window draws: what its top bars need to move it, and over it the window's buttons and edges where
/// this app draws them. `close` is the close button's.
pub fn frame(
    page: impl IntoElement,
    close: Close,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let mut over: Vec<AnyElement> = vec![];
    if let Some(title_bar) = cx.try_global::<Current>().map(|c| c.0.clone()) {
        title_bar.layout.set(cx.button_layout());
        let state = title_bar.state(window);
        let (left, right) = title_bar.drawn(&state);
        let row = |buttons: Vec<WindowButton>| {
            div()
                .absolute()
                .top_0()
                .flex()
                .occlude()
                .bg(rgb(COLOR))
                .children(buttons.iter().map(|b| button(*b, state.maximized, &close)))
        };
        if !left.is_empty() {
            over.push(row(left).left_0().into_any_element());
        }
        if !right.is_empty() {
            over.push(row(right).right_0().into_any_element());
        }
        over.extend(edges(&state).into_iter().flat_map(|edge| {
            edge_boxes(edge).into_iter().map(move |b| {
                b.occlude()
                    .cursor(edge_cursor(edge))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        window.start_window_resize(edge);
                    })
                    .into_any_element()
            })
        }));
    }
    huntaway_ui::window_root(
        div()
            .relative()
            .size_full()
            .child(page)
            .when(!over.is_empty(), |d| {
                d.child(
                    gpui::deferred(div().absolute().inset_0().children(over))
                        .with_priority(OVER_PAGE),
                )
            }),
    )
}

impl State {
    /// `--window`'s: a window with its buttons drawn here (`linux`, `linux-maximized`), or one whose buttons are the
    /// system's or that has none (`macos`, `tiling`).
    pub fn named(name: &str) -> Option<(TitleBar, State)> {
        let (os, desktop_env) = match name {
            "linux" | "linux-maximized" => ("linux", "GNOME"),
            "tiling" => ("linux", "Hyprland"),
            "macos" => ("macos", ""),
            _ => return None,
        };
        let state = State {
            decorations: Decorations::Client {
                tiling: Default::default(),
            },
            fullscreen: false,
            maximized: name == "linux-maximized",
            controls: WindowControls::default(),
        };
        Some((TitleBar::new(os, Some(desktop_env)), state))
    }
}

/// A view as all its window draws ([`frame`]), its close button closing it: the app's own pages in a screenshot.
pub struct Framed(pub AnyView);

impl Render for Framed {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let close: Close = Rc::new(|window, _| window.remove_window());
        frame(self.0.clone(), close, window, cx)
    }
}

#[cfg(test)]
mod tests;
