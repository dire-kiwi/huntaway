//! A diff drawn line by line (apps/web/src/components/changes/git/Patches.tsx).

use huntaway_client::logic::badges::plural;
use huntaway_client::logic::patch::{Change, File, Line, Side};
use rune::tok::TextStyle;
use rune::{Color, El, col, row, spacer, text};

use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

/// A file of more changed lines than this is folded at first, and one of more lines is shown so far until it is asked for.
const FOLDED: usize = 1500;
const SHOWN: usize = 400;
const GUTTER: f32 = 40.0;
const CODE: TextStyle = TextStyle::new(11.5, 400.0).lh(18.0).mono();

pub fn label(f: &File) -> String {
    match (f.change, &f.from) {
        (Change::Added, _) => format!("{} (new)", f.path),
        (Change::Deleted, _) => format!("{} (deleted)", f.path),
        (_, Some(from)) => format!("{from} → {}", f.path),
        _ => f.path.clone(),
    }
}

/// How many lines came and went.
pub fn counts(added: usize, removed: usize) -> El {
    let said = |what: String, ink| text(what).font(type_::KEY).color(ink);
    row().gap(6.0).child(said(format!("+{added}"), theme::green())).child(said(format!("−{removed}"), theme::red()))
}

pub fn line(l: &Line) -> El {
    let (ink, fill) = match l.side {
        Side::New => (theme::green(), theme::green().alpha(0.08)),
        Side::Old => (theme::red(), theme::red().alpha(0.08)),
        Side::Hunk => (theme::accent(), theme::accent().alpha(0.05)),
        Side::Note => (theme::faint(), Color::TRANSPARENT),
        Side::Both => (theme::muted(), Color::TRANSPARENT),
    };
    let number = |n: Option<u32>| text(n.map_or_else(String::new, |n| n.to_string())).font(CODE).color(theme::faint()).w(GUTTER).align(rune::Align::End);
    let said = if l.text.is_empty() { " ".to_owned() } else { l.text.replace('\t', "    ") };
    let sign = match l.side {
        Side::New => "+",
        Side::Old => "−",
        _ => " ",
    };
    let words = text(said).font(CODE).color(ink).w(0.0).grow(1.0).wrap_anywhere().selectable(true);
    let shape = row().w_full().fill(fill).gap(8.0).pr(8.0);
    if l.side == Side::Hunk {
        return shape.pl(8.0).child(words);
    }
    shape.child(number(l.old)).child(number(l.new)).child(text(sign).font(CODE).color(ink).w(8.0)).child(words)
}

/// The files of a diff, each under its name, which folds it. `at` tells this diff from others of the open task.
pub fn view(s: &State, at: &str, files: &[File], empty: &str) -> El {
    if files.is_empty() {
        return text(empty.to_owned()).font(type_::SMALL).color(theme::faint());
    }
    let (added, removed) = files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
    let whole = (files.len() > 1).then(|| {
        let said = text(format!("{} changed", plural(files.len(), "file"))).font(type_::SMALL).color(theme::faint());
        row().key("whole").w_full().items_center().gap(8.0).child(said).child(counts(added, removed))
    });
    col().w_full().gap(8.0).children(whole).children(files.iter().enumerate().map(|(i, f)| one(s, &format!("{at}/{i}"), f)))
}

fn one(s: &State, at: &str, f: &File) -> El {
    let folded = (f.added + f.removed > FOLDED) != s.task.toggled.contains(at);
    let (fold, all) = (at.to_owned(), format!("{at}/all"));
    let head = ui::tap(at.to_owned(), label(f))
        .a11y_selected(!folded)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .fill(theme::panel2())
        .hover(theme::hover())
        .child(ui::icon(if folded { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_DOWN }, 12.0, theme::faint()))
        .child(text(label(f)).font(type_::KEY).color(theme::fg()).shrink().truncate())
        .child(spacer())
        .child(counts(f.added, f.removed))
        .on_press(move |s: &mut State| s.task.toggle(&fold));
    let shape = col().key(format!("file/{at}")).w_full().radius(6.0).clip_rounded(6.0).border(1.0, theme::line()).border_layout().child(head);
    if folded {
        return shape;
    }
    if f.binary {
        return shape.child(text("A binary file").font(type_::SMALL).color(theme::faint()).px(8.0).py(6.0));
    }
    if f.lines.is_empty() {
        return shape.child(text("No lines changed").font(type_::SMALL).color(theme::faint()).px(8.0).py(6.0));
    }
    let room = if s.task.toggled.contains(&all) { f.lines.len() } else { SHOWN };
    let more = (f.lines.len() > room).then(|| {
        let said = format!("Show all {} lines", f.lines.len());
        ui::tap(all.clone(), said.clone())
            .w_full()
            .h(28.0)
            .center()
            .hover(theme::hover())
            .child(text(said).font(type_::SMALL).color(theme::accent()))
            .on_press(move |s: &mut State| s.task.toggle(&all))
    });
    shape.child(col().key("lines").w_full().py(4.0).selection_group(true).children(f.lines.iter().take(room).map(line))).children(more)
}
