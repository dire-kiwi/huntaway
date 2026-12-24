//! The keys the app takes, and changing them (`ShortcutsPanel` of apps/web/src/components/settings/panels.tsx).

use huntaway_client::logic::shortcuts::{self, GROUPS, Shortcut};
use rune::{Color, El, Key, KeyEvent, Tx, col, row, text};

use super::{Heading, Tab, boxed, key_cap, panel as page};
use crate::page::Page;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui;

#[derive(Default)]
pub struct Ui {
    picking: Option<Shortcut>,
    problem: Option<String>,
}

fn pick(s: &mut State, of: Option<Shortcut>) {
    s.settings.keys = Ui { picking: of, problem: None };
}

fn change(s: &mut State, of: Shortcut, key: Option<&str>) {
    let mut keys = s.prefs.keys.clone();
    match shortcuts::change(&mut keys, of, key) {
        Ok(()) => {
            s.prefer(|p| p.keys = keys);
            pick(s, None);
        }
        Err(why) => s.settings.keys = Ui { picking: Some(of), problem: Some(why) },
    }
}

/// Takes the key that was asked for, before anything else does.
pub fn on_key(s: &mut State, k: &KeyEvent) -> bool {
    let Some(of) = s.settings.keys.picking.filter(|_| s.page == Page::Settings(Tab::Shortcuts)) else { return false };
    if k.mods.cmd || k.mods.ctrl || k.mods.alt || k.mods.logo {
        return false;
    }
    match &k.key {
        Key::Escape => pick(s, None),
        Key::Text(said) => change(s, of, Some(said)),
        Key::Tab => return false,
        _ => {}
    }
    true
}

fn line(s: &State, of: Shortcut) -> El {
    let ui = &s.settings.keys;
    let key = shortcuts::key_of(&s.prefs.keys, of);
    let picking = ui.picking == Some(of);
    let id = of.id();
    let problem = ui.problem.as_ref().filter(|_| picking).map(|why| text(why.clone()).key("problem").role("alert").font(type_::SMALL).color(theme::red()));
    let own = (key != of.default_key() && !picking).then(|| {
        ui::tap(format!("shortcut/{id}/reset"), format!("Reset {}", of.label()))
            .gap(5.0)
            .child(text("Reset to").font(type_::SMALL).color(theme::faint()))
            .child(key_cap(of.default_key()))
            .on_press(move |s: &mut State| change(s, of, None))
    });
    let shown = if picking { text("Press a key…").font(type_::SMALL).color(theme::accent()) } else { key_cap(key) };
    let change = ui::tap(format!("shortcut/{id}"), format!("{} ({}): {key}. Change", of.label(), of.group()))
        .help("Change")
        .min_h(24.0)
        .px(4.0)
        .radius(5.0)
        .border(1.0, if picking { theme::accent().alpha(0.6) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(shown)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            // A press leaves the focus nowhere, and another one elsewhere is to end this.
            tx.focus(format!("shortcut/{}", of.id()), false);
            pick(s, Some(of));
        })
        .on_focus_change(move |s: &mut State, on: bool, _: &mut Tx| {
            if !on && s.settings.keys.picking == Some(of) {
                pick(s, None);
            }
        });
    let label = text(of.label()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).wrap();
    row().key(id).w_full().min_h(38.0).px(16.0).gap(10.0).items_center().child(label).children(problem).children(own).child(change)
}

fn fixed(what: &str, keys: &str) -> El {
    let label = text(what.to_owned()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).wrap();
    row().key(what.to_owned()).w_full().min_h(38.0).px(16.0).py(6.0).gap(10.0).items_center().child(label).child(row().px(4.0).child(key_cap(keys)))
}

pub fn panel(s: &State) -> El {
    let held = shortcuts::fixed(cfg!(target_os = "macos"));
    let group = |name: &&'static str| {
        let own = Shortcut::ALL.into_iter().filter(|k| k.group() == *name).map(|k| line(s, k));
        let held = held.iter().filter(|(group, ..)| group == name).map(|(_, what, keys)| fixed(what, keys));
        let title = text(*name).font(type_::SMALL).color(theme::muted());
        col().key(*name).w_full().gap(6.0).child(title).child(boxed("keys", own.chain(held).collect()))
    };
    let heading = Heading {
        title: "Keyboard shortcuts",
        about: "The keys the app takes when you're not typing in a field.".into(),
        help: Some("Click one that can change, then press its new key (Esc leaves it as it is). The changes are kept on this computer."),
        ..Heading::default()
    };
    page(heading, GROUPS.iter().map(group).collect())
}
