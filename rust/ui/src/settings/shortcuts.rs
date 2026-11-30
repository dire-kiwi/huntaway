//! Settings → Keyboard shortcuts (Shortcuts.tsx, shortcuts.ts): the page's keys, and a new key for the ones that can
//! have one, kept in this browser under `ia.shortcuts` (only the changed ones).

use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, KeyDownEvent, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_widgets::controls::kbd;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};

use super::SettingsPage;
use super::parts::{card, help_text, panel_heading};
use huntaway_a11y::A11yExt as _;

/// A shortcut that can change: its id, group, label and default key (`SHORTCUTS`).
pub struct Shortcut {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub key: &'static str,
}

pub const SHORTCUTS: [Shortcut; 8] = [
    Shortcut {
        id: "profile.next",
        group: "Anywhere",
        label: "Next profile",
        key: "p",
    },
    Shortcut {
        id: "profile.previous",
        group: "Anywhere",
        label: "Previous profile",
        key: "P",
    },
    Shortcut {
        id: "assistant",
        group: "Anywhere",
        label: "Open the profile's assistant",
        key: "a",
    },
    Shortcut {
        id: "search",
        group: "Board",
        label: "Go to the search field",
        key: "/",
    },
    Shortcut {
        id: "triage.next",
        group: "Triage view",
        label: "Next task",
        key: "j",
    },
    Shortcut {
        id: "triage.previous",
        group: "Triage view",
        label: "Previous task",
        key: "k",
    },
    Shortcut {
        id: "compare.next",
        group: "Compare view, one at a time",
        label: "Next task",
        key: "]",
    },
    Shortcut {
        id: "compare.previous",
        group: "Compare view, one at a time",
        label: "Previous task",
        key: "[",
    },
];

/// The keys that are what they are (`FIXED_SHORTCUTS`): group, label, keys.
fn fixed() -> [(&'static str, &'static str, &'static str); 8] {
    let mac = cfg!(target_os = "macos");
    [
        (
            "Anywhere",
            "Close the open dialog, menu, panel or task",
            "Esc",
        ),
        (
            "Anywhere",
            "Submit a dialog or an editor",
            if mac { "⌘↵" } else { "Ctrl+Enter" },
        ),
        (
            "Anywhere",
            "Pick an answer on the latest question card",
            "1–9",
        ),
        (
            "Anywhere",
            "Dictate into the message field: press to start and again to finish, or hold while you speak",
            if mac { "⌘⇧D" } else { "Ctrl+Shift+D" },
        ),
        ("Triage view", "Open the task's thread", "Enter"),
        (
            "Compare view, one at a time",
            "Next or previous task",
            "→ ←",
        ),
        ("Compare view, one at a time", "Go to a task", "1–9"),
        (
            "Changes tab",
            "Its own keys: press ? there for the list",
            "?",
        ),
    ]
}

const KEY: &str = "ia.shortcuts";

/// A key a shortcut can have: one printable character, not a space.
pub fn is_shortcut_key(key: &str) -> bool {
    key.chars().count() == 1 && !key.trim().is_empty()
}

fn place(id: &str) -> &'static str {
    if id.starts_with("compare.") {
        "compare"
    } else if id.starts_with("profile.") || id == "assistant" {
        "anywhere"
    } else {
        "board"
    }
}

fn together(a: &str, b: &str) -> bool {
    place(a) == place(b) || place(a) == "anywhere" || place(b) == "anywhere"
}

fn default_of(id: &str) -> &'static str {
    SHORTCUTS.iter().find(|s| s.id == id).map_or("", |s| s.key)
}

/// What already has `key` where shortcut `id` works, if anything (`shortcutTaken`).
pub fn shortcut_taken(
    keys: &BTreeMap<&'static str, String>,
    id: &str,
    key: &str,
) -> Option<String> {
    if key.len() == 1 && ('1'..='9').contains(&key.chars().next().unwrap_or(' ')) {
        return Some(if place(id) == "compare" {
            "Go to a task".into()
        } else {
            "Pick an answer on the latest question card".into()
        });
    }
    let group = SHORTCUTS.iter().find(|s| s.id == id).map(|s| s.group);
    SHORTCUTS
        .iter()
        .find(|s| {
            s.id != id && together(s.id, id) && keys.get(s.id).map(String::as_str) == Some(key)
        })
        .map(|o| {
            if Some(o.group) == group {
                o.label.to_string()
            } else {
                format!("{} ({})", o.label, o.group)
            }
        })
}

/// Each shortcut's key: the one kept, or its default (`shortcutKeys`), with kept keys that clash put back.
pub fn shortcut_keys(raw: Option<&str>) -> BTreeMap<&'static str, String> {
    let mut keys: BTreeMap<&'static str, String> = SHORTCUTS
        .iter()
        .map(|s| (s.id, s.key.to_string()))
        .collect();
    if let Some(serde_json::Value::Object(saved)) =
        raw.and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
    {
        for s in &SHORTCUTS {
            if let Some(k) = saved.get(s.id).and_then(|v| v.as_str())
                && is_shortcut_key(k)
            {
                keys.insert(s.id, k.to_string());
            }
        }
    }
    loop {
        let clashing: Vec<&Shortcut> = SHORTCUTS
            .iter()
            .filter(|s| keys[s.id] != s.key && shortcut_taken(&keys, s.id, &keys[s.id]).is_some())
            .collect();
        if clashing.is_empty() {
            return keys;
        }
        for s in clashing {
            keys.insert(s.id, s.key.to_string());
        }
    }
}

impl SettingsPage {
    fn shortcut_keys_now(&self) -> BTreeMap<&'static str, String> {
        shortcut_keys(self.store.as_ref().and_then(|s| s.raw(KEY)).as_deref())
    }

    /// Gives `id` the key (its default with None) unless something else has it, which it says instead.
    fn save_shortcut(&mut self, id: &'static str, key: Option<String>, cx: &mut Context<Self>) {
        let mut keys = self.shortcut_keys_now();
        let key = key.unwrap_or_else(|| default_of(id).to_string());
        if let Some(taken) = shortcut_taken(&keys, id, &key) {
            self.local.problem = Some((id, format!("{key} is “{taken}” here")));
            cx.notify();
            return;
        }
        keys.insert(id, key);
        // Only the changed ones are kept, in the shortcuts' order.
        let mut out = serde_json::Map::new();
        for s in &SHORTCUTS {
            if keys[s.id] != s.key {
                out.insert(s.id.to_string(), keys[s.id].clone().into());
            }
        }
        if let Some(store) = &self.store {
            store.set_raw(KEY, Some(&serde_json::Value::Object(out).to_string()));
        }
        self.local.picking = None;
        self.local.problem = None;
        cx.notify();
    }

    /// A key pressed while a shortcut's new key is being picked (the page has the focus then).
    pub(super) fn shortcut_key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(id) = self.local.picking else { return };
        let m = &e.keystroke.modifiers;
        if e.keystroke.key == "tab" || m.control || m.platform || m.alt {
            return;
        }
        cx.stop_propagation();
        if e.keystroke.key == "escape" {
            self.local.picking = None;
            self.local.problem = None;
            cx.notify();
            return;
        }
        let key = e
            .keystroke
            .key_char
            .clone()
            .unwrap_or_else(|| e.keystroke.key.clone());
        if !is_shortcut_key(&key) {
            // Shift alone, and the like.
            if key.chars().count() > 1 {
                return;
            }
            self.local.problem = Some((id, "Press a letter or symbol".into()));
            cx.notify();
            return;
        }
        self.save_shortcut(id, Some(key), cx);
    }

    pub(super) fn render_shortcuts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keys = self.shortcut_keys_now();
        let fixed = fixed();
        let mut groups: Vec<&str> = vec!["Anywhere"];
        for g in SHORTCUTS
            .iter()
            .map(|s| s.group)
            .chain(fixed.iter().map(|f| f.0))
        {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        let this = cx.entity().downgrade();
        let picking = self.local.picking;
        let problem = self.local.problem.clone();
        let row = || div().size_full().flex().items_center().gap(px(8.));
        // Each row as Chromium lays it out: a key's button is 24.75px (its line of 12.5px text, its padding and
        // border), a fixed key's row its least, 24px, or two lines of text where its label wraps; 6px apart, the
        // groups 16px apart. The card's content starts three quarters of a pixel down.
        let text_w = |t: &str, size: f32, family: &'static str| {
            f32::from(huntaway_widgets::text::text_width(
                window,
                t,
                family,
                size,
                FontWeight::NORMAL,
            ))
        };
        // The panel is 616px wide beside the tabs; on a phone, the window less `narrow:p-4`.
        let panel = if huntaway_widgets::narrow(window) {
            f32::from(window.viewport_size().width) - 32.
        } else {
            616.
        };
        let width = (panel - 2. - 32.) - 8.;
        let mut items: Vec<(f32, f32, AnyElement)> = Vec::new();
        for (gi, &group) in groups.iter().enumerate() {
            items.push((
                if gi == 0 { 0. } else { 16. },
                18.,
                div()
                    .text_px(12.)
                    .medium()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(group))
                    .into_any_element(),
            ));
            let mut g: Vec<(f32, AnyElement)> = Vec::new();
            for s in SHORTCUTS.iter().filter(|s| s.group == group) {
                let id = s.id;
                let changed = keys[id] != s.key && picking != Some(id);
                let (pick, reset) = (this.clone(), this.clone());
                g.push((
                    24.75,
                    row()
                        .child(div().min_w_0().flex_1().child(huntaway_a11y::text(s.label)))
                        .children(problem.as_ref().filter(|(p, _)| *p == id).map(|(_, t)| {
                            div()
                                .text_color(tw::amber_200())
                                .child(huntaway_a11y::text(t.clone()))
                        }))
                        .when(changed, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("reset-{id}")))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_color(theme::faint())
                                    .hover(|s| s.text_color(theme::fg()))
                                    .child(huntaway_a11y::text("Reset to"))
                                    .child(kbd(window, s.key))
                                    .on_click(move |_, _, cx| {
                                        let _ =
                                            reset.update(cx, |p, cx| p.save_shortcut(id, None, cx));
                                    })
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .name(format!("Reset {}", s.label)),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("shortcut-{id}")))
                                .tab_index(0)
                                .rounded(px(6.))
                                .border_1()
                                .border_color(if picking == Some(id) {
                                    theme::alpha(theme::accent(), 0.5)
                                } else {
                                    theme::line().into()
                                })
                                .hover(|s| s.border_color(theme::line_strong()))
                                .px(px(6.))
                                .py(px(2.))
                                .child(if picking == Some(id) {
                                    div()
                                        .text_px(11.)
                                        .text_color(theme::fg())
                                        .child(huntaway_a11y::text("Press a key…"))
                                        .into_any_element()
                                } else {
                                    kbd(window, keys[id].clone()).into_any_element()
                                })
                                .on_click(move |_, window, cx| {
                                    let _ = pick.update(cx, |p, cx| {
                                        window.focus(&p.focus, cx);
                                        p.local.picking = Some(id);
                                        p.local.problem = None;
                                        cx.notify();
                                    });
                                })
                                .a11y(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                        .name(format!(
                                            "{} ({group}): {}. Change",
                                            s.label, keys[id]
                                        ))
                                        .title("Change"),
                                ),
                        )
                        .into_any_element(),
                ));
            }
            for (_, label, k) in fixed.iter().filter(|f| f.0 == group) {
                let room = width - (12. + 10. + text_w(k, 10., theme::MONO));
                let lines = (text_w(label, 12.5, theme::SANS) / room).ceil().max(1.);
                g.push((
                    (lines * 18.75).max(24.),
                    row()
                        .child(div().min_w_0().flex_1().child(*label))
                        .child(div().px(px(6.)).child(kbd(window, *k)))
                        .into_any_element(),
                ));
            }
            items.extend(g.into_iter().map(|(h, el)| (6., h, el)));
        }
        let body = card()
            .mt(px(20.))
            .p(px(16.))
            .text_px(12.5)
            .text_color(theme::muted())
            .child(super::parts::stack_gaps(0.75, items));
        div()
            .child(panel_heading(
                "Keyboard shortcuts",
                Some("The keys the board takes when you're not typing in a field.".into()),
                Some(help_text(&[
                    "Click one that can change, then press its new key (Esc leaves it as it is). The changes are \
                     kept in this browser.",
                ])),
                false,
                vec![],
            ))
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_keys_that_clash_go_back_to_their_defaults() {
        let keys = shortcut_keys(Some(r#"{"triage.next":"k","search":"x","assistant":"7"}"#));
        // k is triage.previous's; 7 isn't a key a shortcut takes either.
        assert_eq!(keys["triage.next"], "j");
        assert_eq!(keys["search"], "x");
        assert_eq!(keys["assistant"], "a");
        assert!(shortcut_taken(&keys, "assistant", "7").is_some());
        assert_eq!(
            shortcut_taken(&keys, "search", "p").as_deref(),
            Some("Next profile (Anywhere)")
        );
        assert_eq!(
            shortcut_taken(&keys, "compare.next", "[").as_deref(),
            Some("Previous task")
        );
    }
}
