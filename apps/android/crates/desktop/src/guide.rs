//! How the board works: the guide's pages, which come with the app (apps/web/src/components/settings/Guide.tsx).

use huntaway_client::logic::guide::{self, PAGES, REPO, To};
use rune::{Color, El, Tx, col, el, row, spacer, text};

use crate::page::Page;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown};

const LIST: f32 = 240.0;
/// The text of the page that is shown.
const PAGE: &str = "guide/said";

#[derive(Default)]
pub struct Ui {
    /// The part of the page to go to, and how many times it wasn't drawn yet.
    jump: Option<(String, u8)>,
}

fn part_key(id: &str) -> String {
    format!("guide/at/{id}")
}

fn list_key(page: &str) -> String {
    format!("guide/page/{page}")
}

/// Goes to a page of the guide, or to a part of one.
pub fn visit(s: &mut State, page: &str, part: Option<String>) {
    if !matches!(&s.page, Page::Guide(had) if had == page) {
        s.visit(Page::Guide(page.to_owned()));
    }
    s.guide.jump = Some((part.unwrap_or_default(), 0));
}

/// The line of the sidebar.
pub fn entry(s: &State) -> El {
    let on = matches!(s.page, Page::Guide(_));
    let mark = ui::icon(&icons::CIRCLE_QUESTION_MARK, 15.0, if on { theme::fg() } else { theme::muted() });
    crate::sidebar::item("guide".into(), "Guide", on, mark, None).help("How the board works").on_press(|s: &mut State| visit(s, PAGES[0].id, None))
}

/// Words that open a part of the guide.
pub fn link(key: &str, said: &str, page: &'static str, part: &'static str) -> El {
    ui::tap(key.to_owned(), said.to_owned()).role("link").child(text(said.to_owned()).font(type_::SMALL).color(theme::accent())).on_press(
        move |s: &mut State| {
            s.top.clear();
            visit(s, page, (!part.is_empty()).then(|| part.to_owned()));
        },
    )
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Page::Guide(page) = &s.page else {
        s.guide.jump = None;
        return false;
    };
    let Some((part, tries)) = s.guide.jump.take() else { return false };
    let list = list_key(page);
    if part.is_empty() {
        tx.scroll_to_y(list, 0.0);
        return true;
    }
    tx.read_layout(PAGE, move |_: &mut State, page, tx| {
        tx.read_layout(part_key(&part), move |s: &mut State, at, tx| match (page, at) {
            (Some([_, top, ..]), Some([_, at, ..])) => tx.scroll_to_y(list, at - top - 16.0),
            _ if tries < 5 => {
                s.guide.jump.get_or_insert((part, tries + 1));
                (s.wake())();
            }
            // The page has no such part.
            _ => {}
        });
    });
    true
}

fn open(s: &mut State, url: &str, tx: &mut Tx) {
    let Page::Guide(at) = &s.page else { return };
    match guide::link(url, at) {
        To::Page { page, part } => visit(s, &page, part),
        To::Web(url) => drop(tx.open_url(&url)),
    }
}

pub fn view(id: &str, width: f32) -> El {
    let shown = guide::page(id);
    let to = format!("{REPO}docs/guide/{id}.md");
    let look = Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() };
    let web = ui::button("guide/web", "On GitHub", Kind::Ghost, look).help("This page on GitHub");
    let web = web.on_press(move |_: &mut State, tx: &mut Tx| drop(tx.open_url(&to)));
    let title = text("Guide").role("heading").font(type_::TITLE).color(theme::fg());
    let head = row().key("header").w_full().h(48.0).px(20.0).items_center().child(title).child(spacer()).child(web);
    let pages = PAGES.iter().map(|p| {
        let on = p.id == id;
        let line = ui::tap(format!("guide/{}", p.id), p.title)
            .a11y_selected(on)
            .w_full()
            .min_h(28.0)
            .px(8.0)
            .py(4.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text(p.title).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w_full().wrap())
            .on_press(|s: &mut State| visit(s, p.id, None));
        let part = |(said, at): (String, String)| {
            let to = at.clone();
            ui::tap(format!("guide/part/{at}"), said.clone())
                .w_full()
                .h(24.0)
                .px(8.0)
                .radius(4.0)
                .hover(theme::hover())
                .child(text(said).font(type_::SMALL).color(theme::faint()).w_full().truncate())
                .on_press(move |s: &mut State| visit(s, p.id, Some(to.clone())))
        };
        let parts = on.then(|| {
            let parts = col().w(0.0).grow(1.0).children(guide::headings(p.text).into_iter().map(part));
            row().w_full().py(4.0).pl(8.0).gap(8.0).items_stretch().child(el().w(1.0).fill(theme::line())).child(parts)
        });
        col().key(p.id).w_full().child(line).children(parts)
    });
    let nav = ui::scroller("guide/pages").w(LIST).h_full().child(col().role("navigation").label("Guide pages").w(LIST).padding(8.0).children(pages));
    let room = width - LIST - 1.0;
    let wide = (room - 64.0).min(896.0);
    let said = match shown {
        None => col().w(wide).child(text(format!("The guide has no page “{id}”.")).font(type_::BODY).color(theme::muted())),
        Some(p) => {
            let parts = guide::pieces(p.text).into_iter().map(|(at, said)| markdown::page(&guide::linked(said), wide, open).key(part_key(&at)));
            col().w(wide).gap(16.0).children(parts)
        }
    };
    let main = ui::scroller(list_key(id)).w(room).h_full().items_center().child(said.key(PAGE).py(24.0));
    let both = row().w_full().grow(1.0).min_h(0.0).child(nav).child(el().w(1.0).h_full().fill(theme::line())).child(main);
    col().w(width).h_full().fill(theme::bg()).child(head).child(ui::line()).child(both)
}
