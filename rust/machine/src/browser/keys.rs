//! Keys as CDP's `Input.dispatchKeyEvent` wants them (apps/server/src/browser/keys.ts): the agent names a key the way
//! Playwright does ("Enter", "Control+a", "Shift+Tab"). Modifiers are CDP's bit field.

const SHIFT: i64 = 8;

fn modifier(name: &str) -> Option<i64> {
    Some(match name {
        "Alt" => 1,
        "Control" | "Ctrl" => 2,
        "Meta" | "Command" | "Cmd" => 4,
        "Shift" => SHIFT,
        _ => return None,
    })
}

struct KeyDef {
    key: String,
    code: String,
    key_code: i64,
    text: Option<String>,
}

fn def(key: &str, code: &str, key_code: i64, text: Option<&str>) -> KeyDef {
    KeyDef {
        key: key.into(),
        code: code.into(),
        key_code,
        text: text.map(str::to_owned),
    }
}

fn named(name: &str) -> Option<KeyDef> {
    let name = match name {
        "Esc" => "Escape",
        "Return" => "Enter",
        "Up" => "ArrowUp",
        "Down" => "ArrowDown",
        "Left" => "ArrowLeft",
        "Right" => "ArrowRight",
        " " => "Space",
        n => n,
    };
    Some(match name {
        "Enter" => def("Enter", "Enter", 13, Some("\r")),
        "Tab" => def("Tab", "Tab", 9, None),
        "Escape" => def("Escape", "Escape", 27, None),
        "Backspace" => def("Backspace", "Backspace", 8, None),
        "Delete" => def("Delete", "Delete", 46, None),
        "Space" => def(" ", "Space", 32, Some(" ")),
        "ArrowUp" => def("ArrowUp", "ArrowUp", 38, None),
        "ArrowDown" => def("ArrowDown", "ArrowDown", 40, None),
        "ArrowLeft" => def("ArrowLeft", "ArrowLeft", 37, None),
        "ArrowRight" => def("ArrowRight", "ArrowRight", 39, None),
        "Home" => def("Home", "Home", 36, None),
        "End" => def("End", "End", 35, None),
        "PageUp" => def("PageUp", "PageUp", 33, None),
        "PageDown" => def("PageDown", "PageDown", 34, None),
        "Insert" => def("Insert", "Insert", 45, None),
        f if f.starts_with('F') => {
            let n: i64 = f[1..].parse().ok()?;
            if !(1..=12).contains(&n) || f[1..] != n.to_string() {
                return None;
            }
            def(f, f, 111 + n, None)
        }
        _ => return None,
    })
}

/// A single printable character's key.
fn char_key(c: char) -> KeyDef {
    let s = c.to_string();
    if c.is_ascii_alphabetic() {
        let upper = c.to_ascii_uppercase();
        return def(&s, &format!("Key{upper}"), upper as i64, Some(&s));
    }
    if c.is_ascii_digit() {
        return def(&s, &format!("Digit{c}"), c as i64, Some(&s));
    }
    def(&s, "", 0, Some(&s))
}

/// A key press as CDP's two events (down and up).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    pub key: String,
    pub code: String,
    pub windows_virtual_key_code: i64,
    pub modifiers: i64,
    pub text: Option<String>,
}

/// "Control+Shift+K" as a key press; None when it doesn't name one.
pub fn parse_keys(spec: &str) -> Option<KeyPress> {
    let mut parts: Vec<&str> = if spec == "+" {
        vec!["+"]
    } else {
        spec.split('+').filter(|p| !p.is_empty()).collect()
    };
    let last = parts.pop()?;
    let mut modifiers = 0;
    for m in parts {
        modifiers |= modifier(m)?;
    }
    let mut chars = last.chars();
    let d = match named(last) {
        Some(d) => d,
        None => match (chars.next(), chars.next()) {
            (Some(c), None) => char_key(c),
            _ => return None,
        },
    };
    // A shortcut with Control, Alt or Meta types nothing.
    let typing = modifiers & !SHIFT == 0;
    Some(KeyPress {
        key: d.key,
        code: d.code,
        windows_virtual_key_code: d.key_code,
        modifiers,
        text: if typing { d.text } else { None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_shortcuts_and_characters() {
        let enter = parse_keys("Enter").unwrap();
        assert_eq!(
            (
                enter.key.as_str(),
                enter.windows_virtual_key_code,
                enter.text.as_deref()
            ),
            ("Enter", 13, Some("\r"))
        );
        let ctrl_a = parse_keys("Control+a").unwrap();
        assert_eq!(
            (
                ctrl_a.code.as_str(),
                ctrl_a.windows_virtual_key_code,
                ctrl_a.modifiers,
                ctrl_a.text
            ),
            ("KeyA", 65, 2, None)
        );
        let shift_tab = parse_keys("Shift+Tab").unwrap();
        assert_eq!(shift_tab.modifiers, 8);
        assert_eq!(parse_keys("F5").unwrap().windows_virtual_key_code, 116);
        assert_eq!(parse_keys("+").unwrap().text.as_deref(), Some("+"));
        assert_eq!(parse_keys("Shift+A").unwrap().text.as_deref(), Some("A"));
        assert_eq!(parse_keys("Esc").unwrap().key, "Escape");
        assert_eq!(parse_keys(" ").unwrap().key, " ");
        assert!(parse_keys("NotAKey").is_none());
        assert!(parse_keys("Hyper+q").is_none());
        assert!(parse_keys("").is_none());
        assert!(parse_keys("F13").is_none());
    }
}
