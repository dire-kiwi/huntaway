//! The board with the route's task open over it (rust/web's `?page=task&task=<id or key>[&side]`), to compare the task
//! view with the React one (tests/parity/ui-cases.json) until the board's shell opens tasks from its cards: the
//! profile's board ([`BoardView`], live) and the [`TaskPanel`] over it.

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
};
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_widgets::theme;

use super::TaskPanel;
use crate::BoardView;

pub struct TaskPage {
    pub board: Entity<BoardView>,
    pub panel: Entity<TaskPanel>,
}

impl TaskPage {
    pub fn new(
        client: Client,
        router: Router,
        store: Option<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = cx.new(|_| BoardView::new(None, None));
        crate::live::follow(client.clone(), board.clone(), |_| {}, cx);
        Self {
            board,
            panel: cx.new(|cx| {
                let mut panel = TaskPanel::new(client, router, store, cx);
                panel.any_page = true;
                panel
            }),
        }
    }
}

impl Render for TaskPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let left = if narrow { 0. } else { 240. };
        self.panel.update(cx, |p, cx| p.set_content_left(left, cx));
        huntaway_widgets::text::page(div())
            .relative()
            .size_full()
            .bg(theme::bg())
            .child(div().absolute().inset_0().child(self.board.clone()))
            .child(self.panel.clone())
    }
}

/// Opens the task page's window over `client` and `router`; `on_drawn` once the board and the task are drawn.
pub fn open(
    cx: &mut App,
    client: Client,
    router: Router,
    store: Option<Store>,
    on_drawn: impl FnOnce() + 'static,
) -> Entity<TaskPage> {
    huntaway_editor::bind_keys(cx);
    huntaway_markdown::init(cx);
    if let Err(e) = huntaway_markdown::load_fonts(cx) {
        log::error!("failed to load Markdown's fonts: {e:#}");
    }
    let page = crate::open_window(cx, |_, cx| TaskPage::new(client, router, store, cx));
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
    page.update(cx, |p, cx| {
        p.panel.update(cx, |panel, _| panel.on_drawn(one));
        p.board.update(cx, |board, _| board.on_drawn(other));
    });
    page
}
