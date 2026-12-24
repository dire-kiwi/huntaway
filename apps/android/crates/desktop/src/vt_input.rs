//! What a terminal's program is sent for a key, a paste or the mouse, as xterm sends it.

use alacritty_terminal::term::TermMode;
use rune::{Key, KeyEvent, Mods};

/// Whether Control is held: off macOS that is also the shortcuts' modifier.
fn held(mods: Mods) -> bool {
    mods.ctrl || !cfg!(target_os = "macos") && mods.cmd
}

/// The control character that Ctrl and `c` make.
fn control(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        ' ' | '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// What `e` sends, or nothing when it is no key of a terminal's. `base` is the key's letter without modifiers.
pub fn key(e: &KeyEvent, base: Option<char>, mode: TermMode) -> Option<Vec<u8>> {
    let Mods { shift, alt, .. } = e.mods;
    let ctrl = held(e.mods);
    let with = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let meta = |bytes: &[u8]| if alt { [b"\x1b", bytes].concat() } else { bytes.to_vec() };
    // An arrow and its like: `ESC [ 1 ; <with> A`, or a shorter one without modifiers.
    let arrow = |end: char| {
        let application = mode.contains(TermMode::APP_CURSOR);
        match with {
            1 if application => format!("\x1bO{end}"),
            1 => format!("\x1b[{end}"),
            _ => format!("\x1b[1;{with}{end}"),
        }
        .into_bytes()
    };
    let numbered = |n: u8| if with == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{with}~") }.into_bytes();
    Some(match &e.key {
        Key::Text(text) if ctrl => meta(&[control(text.chars().next()?)?]),
        // Alt and a letter are the letter, whatever the layout makes of the two.
        Key::Text(text) if alt => {
            let letter = base.filter(|_| cfg!(target_os = "macos")).map(|c| if shift { c.to_uppercase().to_string() } else { c.to_string() });
            meta(letter.as_deref().unwrap_or(text).as_bytes())
        }
        Key::Text(text) => text.clone().into_bytes(),
        Key::Command(c) if ctrl => meta(&[control(*c)?]),
        Key::Enter => meta(b"\r"),
        Key::Backspace => meta(if ctrl { b"\x08" } else { b"\x7f" }),
        Key::Tab if shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Escape => meta(b"\x1b"),
        Key::Up => arrow('A'),
        Key::Down => arrow('B'),
        Key::Right => arrow('C'),
        Key::Left => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Insert => numbered(2),
        Key::Delete => numbered(3),
        Key::PageUp => numbered(5),
        Key::PageDown => numbered(6),
        Key::Function(n @ 1..=4) => {
            let end = char::from(b'P' + n - 1);
            if with == 1 { format!("\x1bO{end}") } else { format!("\x1b[1;{with}{end}") }.into_bytes()
        }
        Key::Function(n @ 5..=12) => numbered([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        _ => return None,
    })
}

/// What a paste sends. A program that asked to be told of pastes gets no escape in one, so nothing pasted ends it early.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "\u{241b}")).into_bytes() } else { text.into_bytes() }
}

/// A button of the mouse, or a step of its wheel, by xterm's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left = 0,
    Middle = 1,
    Right = 2,
    /// No button, for a move.
    None = 3,
    WheelUp = 64,
    WheelDown = 65,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    Press,
    Release,
    Move,
}

/// What the mouse sends at a column and a row, when the program asked for it.
pub fn mouse(button: Button, does: Does, (col, row): (u16, u16), mods: Mods, mode: TermMode) -> Option<Vec<u8>> {
    let asked = match does {
        Does::Move if button == Button::None => TermMode::MOUSE_MOTION,
        Does::Move => TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG,
        _ => TermMode::MOUSE_MODE,
    };
    if !mode.intersects(asked) {
        return None;
    }
    let held = 4 * u8::from(mods.shift) + 8 * u8::from(mods.alt) + 16 * u8::from(held(mods));
    let code = button as u8 + held + if does == Does::Move { 32 } else { 0 };
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if does == Does::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    // The old way has no room for more than 223 columns, and doesn't say which button was let go.
    let code = if does == Does::Release { 3 + held } else { code };
    let place = |n: u16| u8::try_from(n + 33).ok();
    Some(vec![0x1b, b'[', b'M', 32 + code, place(col)?, place(row)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(of: Key, mods: Mods, mode: TermMode) -> String {
        let bytes = key(&KeyEvent { key: of, mods }, None, mode).unwrap_or_default();
        String::from_utf8(bytes).unwrap().replace('\x1b', "^")
    }

    #[test]
    fn keys_are_sent_as_xterm_does() {
        let plain = TermMode::default();
        let ctrl = Mods::CMD.union(Mods::CTRL);
        let text = |t: &str| Key::Text(t.into());
        assert_eq!(sent(text("ā"), Mods::NONE, plain), "ā");
        assert_eq!(sent(text("b"), Mods::ALT, plain), "^b");
        assert_eq!((sent(Key::Command('c'), ctrl, plain), sent(text(" "), ctrl, plain)), ("\x03".into(), "\0".into()));
        assert_eq!((sent(Key::Command('['), ctrl, plain), sent(Key::Escape, Mods::NONE, plain)), ("^".into(), "^".into()));
        assert_eq!((sent(Key::Up, Mods::NONE, plain), sent(Key::Up, Mods::NONE, TermMode::APP_CURSOR)), ("^[A".into(), "^OA".into()));
        assert_eq!((sent(Key::Left, ctrl, TermMode::APP_CURSOR), sent(Key::Delete, Mods::SHIFT, plain)), ("^[1;5D".into(), "^[3;2~".into()));
        assert_eq!((sent(Key::Tab, Mods::SHIFT, plain), sent(Key::Backspace, Mods::NONE, plain)), ("^[Z".into(), "\x7f".into()));
        assert_eq!((sent(Key::Function(1), Mods::NONE, plain), sent(Key::Function(12), ctrl, plain)), ("^OP".into(), "^[24;5~".into()));
        assert_eq!(sent(Key::CapsLock, Mods::NONE, plain), "");
    }

    #[test]
    fn a_paste_cant_end_itself() {
        assert_eq!(paste("a\r\nb\n", TermMode::NONE), b"a\rb\r");
        assert_eq!(paste("a\x1b[201~b", TermMode::BRACKETED_PASTE), "\x1b[200~a\u{241b}[201~b\x1b[201~".as_bytes());
    }

    #[test]
    fn the_mouse_is_sent_to_a_program_that_asked() {
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse(Button::Left, Does::Press, (0, 0), Mods::NONE, TermMode::NONE), None);
        assert_eq!(mouse(Button::Left, Does::Press, (299, 4), Mods::NONE, sgr).unwrap(), b"\x1b[<0;300;5M");
        assert_eq!(mouse(Button::Right, Does::Release, (1, 1), Mods::SHIFT, sgr).unwrap(), b"\x1b[<6;2;2m");
        assert_eq!(mouse(Button::Left, Does::Move, (1, 1), Mods::NONE, sgr), None);
        assert_eq!(mouse(Button::Left, Does::Move, (1, 1), Mods::NONE, sgr | TermMode::MOUSE_DRAG).unwrap(), b"\x1b[<32;2;2M");
        assert_eq!(mouse(Button::WheelUp, Does::Press, (1, 2), Mods::NONE, TermMode::MOUSE_REPORT_CLICK).unwrap(), [0x1b, b'[', b'M', 96, 34, 35]);
        assert_eq!(mouse(Button::Left, Does::Press, (299, 1), Mods::NONE, TermMode::MOUSE_REPORT_CLICK), None);
    }
}
