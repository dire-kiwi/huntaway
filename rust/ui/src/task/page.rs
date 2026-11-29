//! The page with the route's task open over it whatever the page is (rust/web's `?page=task&task=<id or key>[&side]`),
//! to compare the task view with the React one (tests/parity/ui-cases.json): the shell, live, with its [`TaskPanel`]
//! told to show the route's task over any page.
//!
//! [`TaskPanel`]: super::TaskPanel

use gpui::{App, Entity};
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;

use crate::{AppState, Shell};

/// What the first task view opens with, from the page's query (G3.6's switches for ui-compare: `tab=terminal`,
/// `browser`, `desktop`), where the React page gets there by clicks.
#[derive(Debug, Clone, Default)]
pub struct Opening {
    pub tab: Option<String>,
    pub browser: bool,
    pub desktop: bool,
}

thread_local!(static OPENING: std::cell::RefCell<Option<Opening>> = const { std::cell::RefCell::new(None) });

/// Sets what the next task view opens with.
pub fn set_opening(o: Opening) {
    OPENING.with(|c| *c.borrow_mut() = Some(o));
}

/// What the task view being made opens with, once.
pub(crate) fn take_opening() -> Option<Opening> {
    OPENING.with(|c| c.borrow_mut().take())
}

/// Opens the page's window over `client` and `router`; `on_drawn` once the board and the task are drawn.
pub fn open(
    cx: &mut App,
    client: Client,
    router: Router,
    store: Option<Store>,
    on_drawn: impl FnOnce() + 'static,
) -> Entity<Shell> {
    huntaway_markdown::init(cx);
    if let Err(e) = huntaway_markdown::load_fonts(cx) {
        log::error!("failed to load Markdown's fonts: {e:#}");
    }
    let state = AppState::new(
        router,
        store.unwrap_or_else(Store::memory),
        Store::memory(),
        None,
    );
    let shell = crate::open_app_window(cx, state);
    // Both drawn: the board and the task's panel, in either order.
    let left = std::rc::Rc::new(std::cell::Cell::new(2u8));
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(
        Box::new(on_drawn) as Box<dyn FnOnce()>
    )));
    let one = move || {
        left.set(left.get() - 1);
        if left.get() == 0
            && let Some(f) = done.borrow_mut().take()
        {
            f();
        }
    };
    let other = one.clone();
    shell.update(cx, |s, _| {
        s.any_page_panel = true;
        s.on_panel_drawn(one);
        s.on_drawn(other);
    });
    let app = shell.read(cx).app.clone();
    crate::live::follow(client, app, |_| {}, cx);
    shell
}
