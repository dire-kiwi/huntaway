//! What a key or the mouse sends the program, as xterm.js encodes it (Keyboard.ts's `evaluateKeyboardEvent`,
//! CoreMouseService.ts's encodings), from the key's name as GPUI gives it (`a`, `enter`, `left`, `f5`, `[`).

use crate::term::{MouseEncoding, MouseMode};

/// The modifiers held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// Command, or the Windows key.
    pub meta: bool,
}

impl Mods {
    /// xterm's modifier parameter less one: Shift 1, Alt 2, Control 4, Meta 8.
    fn bits(self) -> u8 {
        self.shift as u8 | (self.alt as u8) << 1 | (self.ctrl as u8) << 2 | (self.meta as u8) << 3
    }
}

/// What a key does in the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Bytes for the program.
    Send(Vec<u8>),
    /// Shift+PageUp and Shift+PageDown scroll the view a page.
    PageUp,
    PageDown,
    /// Not the terminal's: typed text comes as text input, a shortcut is left to the page.
    Ignore,
}

const ESC: &str = "\x1b";

/// `key` (GPUI's name of it) with `mods`, in application cursor mode or not. Alt is Meta on a Mac too
/// (`macOptionIsMeta`, as the React terminal sets it); `mac` only changes Alt+left and right.
pub fn key(key: &str, mods: Mods, app_cursor: bool, mac: bool) -> Key {
    let m = mods.bits();
    let send = |s: String| Key::Send(s.into_bytes());
    let cursor = |letter: char| {
        if mods.meta {
            return Key::Ignore;
        }
        if m != 0 {
            let mut s = format!("{ESC}[1;{}{letter}", m + 1);
            // Alt+arrow is Ctrl+arrow off a Mac (word moves); on one Alt+left and right are Meta-b and Meta-f.
            if s == format!("{ESC}[1;3{letter}") {
                s = match (letter, mac) {
                    ('D', true) => format!("{ESC}b"),
                    ('C', true) => format!("{ESC}f"),
                    ('A' | 'B', true) => s,
                    _ => format!("{ESC}[1;5{letter}"),
                };
            }
            send(s)
        } else if app_cursor {
            send(format!("{ESC}O{letter}"))
        } else {
            send(format!("{ESC}[{letter}"))
        }
    };
    let tilde = |n: u8| {
        if m != 0 {
            send(format!("{ESC}[{n};{}~", m + 1))
        } else {
            send(format!("{ESC}[{n}~"))
        }
    };
    let home_end = |letter: char| {
        if m != 0 {
            send(format!("{ESC}[1;{}{letter}", m + 1))
        } else if app_cursor {
            send(format!("{ESC}O{letter}"))
        } else {
            send(format!("{ESC}[{letter}"))
        }
    };
    match key {
        "backspace" => {
            let k = if mods.ctrl { "\x08" } else { "\x7f" };
            send(if mods.alt {
                format!("{ESC}{k}")
            } else {
                k.into()
            })
        }
        "tab" if mods.shift => send(format!("{ESC}[Z")),
        "tab" => send("\t".into()),
        "enter" => send(if mods.alt {
            format!("{ESC}\r")
        } else {
            "\r".into()
        }),
        "escape" => send(if mods.alt {
            format!("{ESC}{ESC}")
        } else {
            ESC.into()
        }),
        "left" => cursor('D'),
        "right" => cursor('C'),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "insert" if !mods.shift && !mods.ctrl => send(format!("{ESC}[2~")),
        "insert" => Key::Ignore,
        "delete" => tilde(3),
        "home" => home_end('H'),
        "end" => home_end('F'),
        "pageup" if mods.shift => Key::PageUp,
        "pagedown" if mods.shift => Key::PageDown,
        "pageup" if mods.ctrl => send(format!("{ESC}[5;{}~", m + 1)),
        "pagedown" if mods.ctrl => send(format!("{ESC}[6;{}~", m + 1)),
        "pageup" => send(format!("{ESC}[5~")),
        "pagedown" => send(format!("{ESC}[6~")),
        "f1" | "f2" | "f3" | "f4" => {
            let letter = ['P', 'Q', 'R', 'S'][key[1..].parse::<usize>().unwrap_or(1) - 1];
            if m != 0 {
                send(format!("{ESC}[1;{}{letter}", m + 1))
            } else {
                send(format!("{ESC}O{letter}"))
            }
        }
        _ if key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok() => {
            let n: u8 = key[1..].parse().unwrap_or(0);
            match n {
                5 => tilde(15),
                6..=10 => tilde(n + 11),
                11 | 12 => tilde(n + 12),
                _ => Key::Ignore,
            }
        }
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return if key == "space" {
                    space(mods)
                } else {
                    Key::Ignore
                };
            };
            character(c, mods)
        }
    }
}

fn space(mods: Mods) -> Key {
    if mods.ctrl && !mods.shift && !mods.alt && !mods.meta {
        return Key::Send(vec![0]);
    }
    if mods.alt && !mods.meta {
        return Key::Send(if mods.ctrl {
            vec![0x1b, 0]
        } else {
            b"\x1b ".to_vec()
        });
    }
    Key::Ignore
}

/// A key that is a character: Control's codes, Alt's escape before it; typed text otherwise (left to text input).
fn character(c: char, mods: Mods) -> Key {
    if mods.ctrl && !mods.shift && !mods.alt && !mods.meta {
        let b = match c.to_ascii_lowercase() {
            l @ 'a'..='z' => l as u8 - b'a' + 1,
            '2' | '@' => 0,
            d @ '3'..='7' => d as u8 - b'3' + 27,
            '8' => 0x7f,
            '[' => 0x1b,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' => 0x1e,
            '_' => 0x1f,
            _ => return Key::Ignore,
        };
        return Key::Send(vec![b]);
    }
    if mods.ctrl && !mods.alt && !mods.meta {
        // Ctrl with Shift: `^_` and `^@` only.
        return match c {
            '_' => Key::Send(vec![0x1f]),
            '@' => Key::Send(vec![0]),
            _ => Key::Ignore,
        };
    }
    if mods.alt && !mods.meta {
        let c = if mods.ctrl && c.is_ascii_alphabetic() {
            char::from(c.to_ascii_uppercase() as u8 - b'A' + 1)
        } else if mods.shift {
            c.to_ascii_uppercase()
        } else {
            c
        };
        let mut s = String::from(ESC);
        s.push(c);
        return Key::Send(s.into_bytes());
    }
    Key::Ignore
}

/// Pasted text as the program gets it: line breaks as Enter (`\r`), and inside the bracketed paste marks when the
/// program asked for them.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// A mouse button, as the reports number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    /// No button (a move).
    None,
    WheelUp,
    WheelDown,
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Down,
    Up,
    Move,
}

/// The report of a mouse event at the cell (`col`, `row`), from 0, for a program that asked for `mode`, written as
/// `encoding`; None where the mode doesn't report it. `held`: a button is down (for a move in Drag mode).
pub fn mouse(
    mode: MouseMode,
    encoding: MouseEncoding,
    button: Button,
    action: Action,
    held: bool,
    (col, row): (usize, usize),
    mods: Mods,
) -> Option<Vec<u8>> {
    let wheel = matches!(button, Button::WheelUp | Button::WheelDown);
    match mode {
        MouseMode::Off => return None,
        MouseMode::Press if action != Action::Down || wheel => return None,
        MouseMode::Click if action == Action::Move => return None,
        MouseMode::Drag if action == Action::Move && !held => return None,
        _ => {}
    }
    let mut code: u32 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if action == Action::Move {
        code += 32;
    }
    if mode != MouseMode::Press {
        code |= (mods.shift as u32) << 2 | (mods.alt as u32) << 3 | (mods.ctrl as u32) << 4;
    }
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    match encoding {
        MouseEncoding::Sgr => {
            // A release keeps its button and ends in `m`.
            let end = if action == Action::Up { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes())
        }
        MouseEncoding::Default | MouseEncoding::Utf8 => {
            if action == Action::Up {
                code = (code & !3) | 3;
            }
            let mut s = String::from("\x1b[M");
            let utf8 = encoding == MouseEncoding::Utf8;
            for v in [code + 32, x + 32, y + 32] {
                let max = if utf8 { 2047 } else { 255 };
                if v > max {
                    return None;
                }
                if utf8 {
                    s.push(char::from_u32(v)?);
                } else {
                    // One byte each: pushed as Latin-1 then sent byte for byte.
                    s.push(char::from(v as u8));
                }
            }
            if utf8 {
                Some(s.into_bytes())
            } else {
                Some(s.chars().map(|c| c as u32 as u8).collect())
            }
        }
    }
}

/// A web address in a line (the web links addon's pattern), as the columns it covers.
pub fn links(chars: &[(usize, char)]) -> Vec<(usize, usize, String)> {
    let text: String = chars.iter().map(|(_, c)| *c).collect();
    let cols: Vec<usize> = chars.iter().map(|(c, _)| *c).collect();
    let mut out = vec![];
    let mut i = 0;
    let idx: Vec<(usize, char)> = text.char_indices().collect();
    while i < idx.len() {
        let rest = &text[idx[i].0..];
        let scheme = ["https://", "http://", "HTTPS://", "HTTP://"]
            .iter()
            .find(|s| rest.starts_with(**s));
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let body: Vec<char> = rest.chars().collect();
        let bad = |c: char| c.is_whitespace() || "\"'!*(){}|\\^<>`".contains(c);
        let mut end = scheme.len();
        while end < body.len() && !bad(body[end]) {
            end += 1;
        }
        // It doesn't end in punctuation.
        let trailing = |c: char| "\"':,.!?{}|\\^~[]`()<>".contains(c);
        while end > scheme.len() && trailing(body[end - 1]) {
            end -= 1;
        }
        if end > scheme.len() {
            let url: String = body[..end].iter().collect();
            out.push((cols[i], cols[i + end - 1], url));
        }
        i += end.max(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(k: Key) -> String {
        match k {
            Key::Send(b) => String::from_utf8_lossy(&b).into_owned(),
            other => format!("{other:?}"),
        }
    }

    const NONE: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
        meta: false,
    };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };

    #[test]
    fn keys_as_xterm_sends_them() {
        assert_eq!(bytes(key("enter", NONE, false, false)), "\r");
        assert_eq!(bytes(key("backspace", NONE, false, false)), "\x7f");
        assert_eq!(bytes(key("backspace", CTRL, false, false)), "\x08");
        assert_eq!(bytes(key("tab", SHIFT, false, false)), "\x1b[Z");
        assert_eq!(bytes(key("up", NONE, false, false)), "\x1b[A");
        assert_eq!(bytes(key("up", NONE, true, false)), "\x1bOA");
        assert_eq!(bytes(key("left", CTRL, true, false)), "\x1b[1;5D");
        assert_eq!(bytes(key("left", ALT, false, false)), "\x1b[1;5D");
        assert_eq!(bytes(key("left", ALT, false, true)), "\x1bb");
        assert_eq!(bytes(key("delete", NONE, false, false)), "\x1b[3~");
        assert_eq!(bytes(key("home", SHIFT, false, false)), "\x1b[1;2H");
        assert_eq!(bytes(key("f1", NONE, false, false)), "\x1bOP");
        assert_eq!(bytes(key("f5", CTRL, false, false)), "\x1b[15;5~");
        assert_eq!(bytes(key("f12", NONE, false, false)), "\x1b[24~");
        assert_eq!(key("pageup", SHIFT, false, false), Key::PageUp);
        assert_eq!(bytes(key("c", CTRL, false, false)), "\x03");
        assert_eq!(bytes(key("space", CTRL, false, false)), "\0");
        assert_eq!(bytes(key("[", CTRL, false, false)), "\x1b");
        assert_eq!(bytes(key("x", ALT, false, false)), "\x1bx");
        assert_eq!(
            bytes(key("x", Mods { shift: true, ..ALT }, false, false)),
            "\x1bX"
        );
        // Typed text is text input's.
        assert_eq!(key("a", NONE, false, false), Key::Ignore);
        assert_eq!(key("a", SHIFT, false, false), Key::Ignore);
        assert_eq!(key("space", NONE, false, false), Key::Ignore);
        assert_eq!(
            key("v", Mods { meta: true, ..NONE }, false, false),
            Key::Ignore
        );
    }

    #[test]
    fn pastes() {
        assert_eq!(paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste("x", true), b"\x1b[200~x\x1b[201~");
    }

    #[test]
    fn mouse_reports() {
        let sgr = |b, a, held| {
            mouse(
                MouseMode::Drag,
                MouseEncoding::Sgr,
                b,
                a,
                held,
                (4, 2),
                NONE,
            )
        };
        assert_eq!(
            sgr(Button::Left, Action::Down, true).unwrap(),
            b"\x1b[<0;5;3M"
        );
        assert_eq!(
            sgr(Button::Left, Action::Up, false).unwrap(),
            b"\x1b[<0;5;3m"
        );
        assert_eq!(
            sgr(Button::Left, Action::Move, true).unwrap(),
            b"\x1b[<32;5;3M"
        );
        assert_eq!(sgr(Button::None, Action::Move, false), None);
        assert_eq!(
            sgr(Button::WheelUp, Action::Down, false).unwrap(),
            b"\x1b[<64;5;3M"
        );
        let x10 = mouse(
            MouseMode::Click,
            MouseEncoding::Default,
            Button::Left,
            Action::Up,
            false,
            (0, 0),
            NONE,
        );
        assert_eq!(x10.unwrap(), b"\x1b[M#!!");
        assert_eq!(
            mouse(
                MouseMode::Off,
                MouseEncoding::Sgr,
                Button::Left,
                Action::Down,
                false,
                (0, 0),
                NONE
            ),
            None
        );
    }

    #[test]
    fn finds_links() {
        let line: Vec<(usize, char)> = "see https://example.com/a?b=1, ok"
            .chars()
            .enumerate()
            .collect();
        assert_eq!(
            links(&line),
            vec![(4, 28, "https://example.com/a?b=1".to_owned())]
        );
    }
}
