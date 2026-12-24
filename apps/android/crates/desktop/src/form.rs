//! The parts of a form (`Field`, `Toggle`, `Select` and `Segmented` of apps/web/src/components/ui).

use std::rc::Rc;

use huntaway_client::logic::automations::DAYS;
use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, col, el, row, text};

use crate::pick::{self, Choice, Pick};
use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

pub const MONO: TextStyle = TextStyle::new(12.0, 400.0).lh(20.0).mono();

/// A control under its name, with what there is to know of it below.
pub fn field(label: &str, hint: Option<&str>, control: El) -> El {
    let name = text(label.to_owned()).font(type_::SMALL).color(theme::muted());
    col().key(format!("field/{label}")).w_full().gap(4.0).child(name).child(control).children(hint.map(note))
}

/// What there is to know, small.
pub fn note(said: &str) -> El {
    text(said.to_owned()).font(TextStyle::new(11.5, 400.0).lh(16.0)).color(theme::faint()).w_full().wrap()
}

/// Something that is on or off. Its label can be left to assistive technology, where a line beside it says it.
pub fn switch(key: impl Into<String>, label: &str, on: bool, says: bool) -> El {
    let knob = el().size(12.0, 12.0).radius(6.0).fill(Color::WHITE);
    let track = row().w(28.0).h(16.0).px(2.0).radius(8.0).items_center().fill(if on { theme::accent_strong() } else { theme::line_strong() });
    let track = if on { track.justify_end() } else { track };
    let words = says.then(|| text(label.to_owned()).font(type_::NAV).color(theme::fg()));
    ui::tap(key, label).role("switch").a11y_selected(on).gap(8.0).min_h(24.0).child(track.child(knob)).children(words)
}

/// One of a few, side by side.
pub fn segments<'a>(key: &str, label: &str, all: &[(&'static str, &'a str)], now: &str, pick: fn(&mut State, &'static str)) -> El {
    let one = |(id, said): &(&'static str, &'a str)| {
        let (on, id) = (*id == now, *id);
        ui::tap(format!("{key}/{id}"), (*said).to_owned())
            .role("radio")
            .a11y_selected(on)
            .h(24.0)
            .px(10.0)
            .radius(5.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text((*said).to_owned()).font(TextStyle::new(12.5, 400.0)).color(if on { theme::fg() } else { theme::muted() }))
            .on_press(move |s: &mut State| pick(s, id))
    };
    let all = all.iter().map(one);
    row().key(key.to_owned()).role("radiogroup").label(label).flex_wrap().padding(2.0).gap(1.0).radius(7.0).border(1.0, theme::line()).children(all)
}

/// A button that is on or off, of several that can be.
pub fn chip(key: String, label: &str, on: bool) -> El {
    ui::tap(key, label)
        .a11y_selected(on)
        .center()
        .h(28.0)
        .px(9.0)
        .radius(6.0)
        .fill(if on { theme::accent().alpha(0.15) } else { Color::TRANSPARENT })
        .border(1.0, if on { theme::accent().alpha(0.6) } else { theme::line() })
        .hover(theme::hover())
        .child(text(label.to_owned()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() }))
}

/// The days of the week, each on or off.
pub fn days(key: &str, on: &[String], of: fn(&mut State) -> Option<&mut Vec<String>>) -> El {
    let one = |(id, label): (&'static str, &str)| {
        chip(format!("{key}/{id}"), label, on.iter().any(|d| d == id)).on_press(move |s: &mut State| {
            if let Some(days) = of(s) {
                toggle_day(days, id);
            }
        })
    };
    row().key(key.to_owned()).role("group").label("Days").flex_wrap().gap(4.0).children(DAYS.map(one))
}

/// Adds or takes away a day; they stay in the week's order.
fn toggle_day(days: &mut Vec<String>, id: &str) {
    let on = days.iter().any(|d| d == id);
    *days = DAYS.iter().map(|(d, _)| *d).filter(|d| if *d == id { !on } else { days.iter().any(|x| x == d) }).map(str::to_owned).collect();
}

/// One of `lines` (by id, with what each is called), `now` being the picked one's id.
pub fn select(key: &str, label: &str, lines: Vec<(String, String)>, now: &str, then: impl Fn(&mut State, &str) + 'static) -> El {
    let shown = lines.iter().find(|(id, _)| id == now).map_or_else(|| now.to_owned(), |(_, label)| label.clone());
    let choice = Choice { key: key.to_owned(), lines: Rc::new(lines), now: now.to_owned(), then: Rc::new(then) };
    pick::opener(Pick::Of(choice), label, &shown).h(32.0).radius(8.0)
}

/// `(id, label)` pairs for [`select`].
pub fn lines(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter().map(|(id, label)| ((*id).to_owned(), (*label).to_owned())).collect()
}

/// A field of one line.
pub fn input(key: impl Into<String>, label: &str, hint: &str, edit: &TextEdit) -> El {
    ui::input(key, label, hint, edit).single_line()
}

/// Where something of a form is kept, while the form is open.
pub type At<T> = Rc<dyn Fn(&mut State) -> Option<&mut T>>;

/// Something picked from a list, or written where the list doesn't have it.
#[derive(Clone, Debug, Default)]
pub struct Named {
    pub edit: TextEdit,
    writes: bool,
}

impl Named {
    pub fn of(said: &str) -> Self {
        Self { edit: TextEdit::new(said), writes: false }
    }

    /// It is written in a field, and not picked.
    pub fn is_written(&self) -> bool {
        self.writes
    }

    pub fn said(&self) -> &str {
        self.edit.text.trim()
    }

    pub fn value(&self) -> Option<String> {
        Some(self.said()).filter(|s| !s.is_empty()).map(str::to_owned)
    }
}

/// What a [`Named`] can be picked from.
pub struct Offers<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub lines: Vec<(String, String)>,
    /// What it is when it is nothing.
    pub none: String,
    /// The line that lets it be written, and what its field shows before it is.
    pub other: &'a str,
    pub hint: &'a str,
}

/// The list, or the field once something else is written.
pub fn named(of: Offers<'_>, now: &Named, at: At<Named>) -> El {
    let is = now.said();
    let known = is.is_empty() || of.lines.iter().any(|(id, _)| id == is);
    if now.writes || !known {
        let to = at.clone();
        let label = format!("Pick the {} from the list", of.label.to_lowercase());
        let back = ui::icon_button(format!("{}/back", of.key), &label, &icons::X, 28.0).on_press(move |s: &mut State| {
            if let Some(it) = to(s) {
                *it = Named::default();
            }
        });
        let name = input(format!("{}/name", of.key), of.label, of.hint, &now.edit).font(MONO).on_edit_opt(move |s: &mut State| Some(&mut at(s)?.edit));
        return row().w_full().items_center().gap(4.0).child(name.w(0.0).grow(1.0)).child(back);
    }
    let first = (String::new(), of.none);
    let lines = std::iter::once(first).chain(of.lines).chain([("\0".to_owned(), of.other.to_owned())]).collect();
    select(of.key, of.label, lines, is, move |s, id| {
        if let Some(it) = at(s) {
            *it = if id == "\0" { Named { writes: true, ..Named::default() } } else { Named::of(id) };
        }
    })
    .w_full()
}

/// A part of a form in a box of its own.
pub fn section(key: &str) -> El {
    col().key(key.to_owned()).w_full().padding(12.0).gap(10.0).radius(8.0).border(1.0, theme::line())
}

pub fn section_title(said: &str) -> El {
    text(said.to_owned()).font(TextStyle::new(12.5, 500.0)).color(theme::fg())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_stay_in_the_weeks_order() {
        let mut days = vec!["mon".to_owned(), "fri".to_owned()];
        toggle_day(&mut days, "wed");
        assert_eq!(days, ["mon", "wed", "fri"]);
        toggle_day(&mut days, "mon");
        assert_eq!(days, ["wed", "fri"]);
    }
}
