//! The page the GPUI renderer is compared on (rust/web's `?page=markdown`, examples/page.rs): a fixture of fixtures/
//! drawn as apps/web/dev/markdown.html draws it with the React component, 760px wide with 24px of padding, on a board
//! that knows the tasks the fixtures' keys name.

use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px,
};

use crate::{Markdown, Options, TaskLink};

pub const PROSE: &str = include_str!("../fixtures/prose.md");
pub const CODE: &str = include_str!("../fixtures/code.md");
pub const MORE: &str = include_str!("../fixtures/more.md");

/// The fixture `name` names (`prose`, `code`, `more`), and whether its code is highlighted (the React page's `code`).
pub fn fixture(name: &str) -> (&'static str, bool) {
    match name {
        "code" => (CODE, true),
        "more" => (MORE, false),
        _ => (PROSE, false),
    }
}

/// The dev page's board: HE-12 on this profile, SD-3 on the profile "work".
pub fn options(highlight_code: bool) -> Options {
    Options {
        highlight_code,
        resolve_task: Some(Rc::new(|key: &str, profile: &str| {
            let (id, title, in_profile) = match key.to_uppercase().as_str() {
                "HE-12" => ("t1", "Port the board", "personal"),
                "SD-3" => ("t2", "Ship it", "work"),
                _ => return None,
            };
            Some(TaskLink {
                id: id.into(),
                title: title.into(),
                qualified: !profile.is_empty() && profile.eq_ignore_ascii_case(in_profile),
            })
        })),
        ..Options::default()
    }
}

pub struct DemoPage {
    pub markdown: Entity<Markdown>,
}

impl DemoPage {
    pub fn new(name: &str, cx: &mut Context<Self>) -> Self {
        let (text, code) = fixture(name);
        DemoPage {
            markdown: cx.new(|cx| Markdown::new(text, options(code), cx)),
        }
    }
}

impl Render for DemoPage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(crate::style::hex(0x0b0b0e))
            .child(div().w(px(760.)).p(px(24.)).child(self.markdown.clone()))
    }
}
