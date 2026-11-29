//! Highlighted code, as the web's highlighter colours it (apps/web/src/components/changes/highlight.worker.ts): shiki's
//! TextMate grammars for the same languages (grammars/, from apps/web's shiki by tools/grammars.mjs) and the board's
//! own theme (grammars/theme.json, the worker's THEME), tokenized by irosashi, a port of vscode-textmate (which shiki
//! runs) on a pure Rust Oniguruma. Lines longer than 1,000 bytes are left plain, as the worker leaves them.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use irosashi::{CodeToTokensOptions, Highlighter};

/// The grammars, by name (`typescript.json.deflate`…), and the ones each embeds: JSON, raw-deflated.
static GRAMMARS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/grammars.rs"));
const THEME: &[u8] = include_bytes!("../grammars/theme.json");
/// Monaco's colours (its `vs-dark` theme's token colours, under monaco.ts's editor colours) on shiki's scopes: what a
/// guide's code editor draws with (G4.3), as Monaco's own tokenizers colour the same code.
const MONACO_THEME: &[u8] = include_bytes!("../grammars/monaco-theme.json");
const NAMES: &str = include_str!("../grammars/names.json");
const LIST: &str = include_str!("../grammars/list.json");

/// highlight.worker.ts's MAX_LINE_LENGTH.
const MAX_LINE_LENGTH: usize = 1000;
/// highlight.ts's MAX_FILE_LINES: longer code isn't highlighted.
const MAX_LINES: usize = 20_000;

/// The colour of code no rule colours (the theme's foreground).
pub const DEFAULT_FG: u32 = 0xc9c9d6;

/// A run of a highlighted line: how many bytes, its colour (`0xrrggbb`) and whether it's italic or bold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub len: usize,
    pub color: u32,
    pub italic: bool,
    pub bold: bool,
}

struct Names {
    /// The languages the worker has grammars for.
    langs: Vec<String>,
    by_ext: HashMap<String, String>,
    by_name: HashMap<String, String>,
}

fn names() -> &'static Names {
    static NAMES_: OnceLock<Names> = OnceLock::new();
    NAMES_.get_or_init(|| {
        let names: serde_json::Value = serde_json::from_str(NAMES).expect("names.json");
        let list: serde_json::Value = serde_json::from_str(LIST).expect("list.json");
        let map = |key: &str| {
            names[key]
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default()
        };
        Names {
            langs: list
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default(),
            by_ext: map("byExt"),
            by_name: map("byName"),
        }
    })
}

/// The language a code block's info (`rust`, `ts`, `sh`) is highlighted as, or `None` (highlight.ts's `fenceLang`):
/// a language's own name, or what a file extension or file name maps to.
pub fn fence_lang(info: Option<&str>) -> Option<String> {
    let name = info.unwrap_or("").trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    let n = names();
    // `GRAMMARS` in highlight.ts: the languages the extension and name tables give.
    if n.by_ext
        .values()
        .chain(n.by_name.values())
        .any(|l| *l == name)
    {
        return Some(name);
    }
    n.by_ext
        .get(&name)
        .or_else(|| n.by_name.get(&name))
        .cloned()
}

/// The language a file is highlighted as, by its name (highlight.ts's `langFor`).
pub fn lang_for_path(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or("").to_lowercase();
    let n = names();
    if let Some(l) = n.by_name.get(&name) {
        return Some(l.clone());
    }
    if name.starts_with("dockerfile.") || name.ends_with(".dockerfile") {
        return Some("docker".into());
    }
    if name.starts_with(".env.") {
        return Some("dotenv".into());
    }
    let dot = name.rfind('.')?;
    if dot == 0 {
        return None;
    }
    n.by_ext.get(&name[dot + 1..]).cloned()
}

fn highlighter() -> Option<&'static Highlighter> {
    static H: OnceLock<Option<Highlighter>> = OnceLock::new();
    H.get_or_init(|| {
        let mut b = irosashi::HighlighterBuilder::without_bundled_assets()
            .max_line_length(Some(MAX_LINE_LENGTH));
        for (file, packed) in GRAMMARS {
            let name = file.trim_end_matches(".json.deflate");
            let Ok(json) = miniz_oxide::inflate::decompress_to_vec(packed) else {
                log::error!("the grammar {name} didn't inflate");
                return None;
            };
            b = match b.grammar(name, json) {
                Ok(b) => b,
                Err(e) => {
                    log::error!("the grammar {name} didn't load: {e}");
                    return None;
                }
            };
        }
        let built = b
            .theme("huntaway", THEME)
            .and_then(|b| b.theme("monaco", MONACO_THEME))
            .and_then(|b| b.build());
        built
            .inspect_err(|e| log::error!("the highlighter didn't build: {e}"))
            .ok()
    })
    .as_ref()
}

type Cache = HashMap<(String, String), Option<Vec<Vec<Run>>>>;

/// The colour of code no rule of the Monaco theme colours (monaco.ts's `editor.foreground`, the board's `fg`).
pub const MONACO_FG: u32 = 0xe6e6ec;
const MONACO_COMMENT: u32 = 0x608b4e;
const MONACO_STRING: u32 = 0xce9178;
const MONACO_REGEXP: u32 = 0xb46695;
/// Monaco's bracket pair colours by depth (`editorBracketHighlight.foreground1..3`), and an unmatched closer's.
const BRACKETS: [u32; 3] = [0xffd700, 0xda70d6, 0x179fff];
const UNEXPECTED: u32 = 0xff1212;

/// `text` in `lang` as Monaco colours it in a guide's editor: shiki's grammar under [`MONACO_THEME`], then its bracket
/// pairs coloured by depth (Monaco's `bracketPairColorization`), outside strings and comments. `None` as [`highlight`].
pub fn monaco(lang: &str, text: &str) -> Option<Vec<Vec<Run>>> {
    let lines = cached(lang, text, "monaco")?;
    let mut depth = 0usize;
    Some(
        text.split('\n')
            .zip(lines)
            .map(|(line, runs)| {
                let mut out: Vec<Run> = Vec::with_capacity(runs.len());
                let mut at = 0;
                for r in runs {
                    let piece = &line[at.min(line.len())..(at + r.len).min(line.len())];
                    at += r.len;
                    if matches!(r.color, MONACO_COMMENT | MONACO_STRING | MONACO_REGEXP)
                        || !piece.contains(['(', ')', '[', ']', '{', '}'])
                    {
                        out.push(r);
                        continue;
                    }
                    let mut plain = 0;
                    for (i, c) in piece.char_indices() {
                        let color = match c {
                            '(' | '[' | '{' => {
                                let c = BRACKETS[depth % 3];
                                depth += 1;
                                c
                            }
                            ')' | ']' | '}' => {
                                if depth == 0 {
                                    UNEXPECTED
                                } else {
                                    depth -= 1;
                                    BRACKETS[depth % 3]
                                }
                            }
                            _ => continue,
                        };
                        if i > plain {
                            out.push(Run {
                                len: i - plain,
                                ..r
                            });
                        }
                        out.push(Run { len: 1, color, ..r });
                        plain = i + 1;
                    }
                    if piece.len() > plain {
                        out.push(Run {
                            len: piece.len() - plain,
                            ..r
                        });
                    }
                }
                out
            })
            .collect(),
    )
}

/// `text`'s lines in `lang` (a name [`fence_lang`] gives) as runs, or `None` for a language it has no grammar for, or
/// code too long to highlight. Each line's runs cover it, so a line with none is plain. Remembered for the last few
/// hundred texts, as highlight.ts's cache.
pub fn highlight(lang: &str, text: &str) -> Option<Vec<Vec<Run>>> {
    cached(lang, text, "huntaway")
}

fn cached(lang: &str, text: &str, theme: &str) -> Option<Vec<Vec<Run>>> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    if !names().langs.iter().any(|l| l == lang) || text.split('\n').count() > MAX_LINES {
        return None;
    }
    let cache = CACHE.get_or_init(Default::default);
    let key = (format!("{theme}:{lang}"), text.to_string());
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let runs = tokenize(lang, text, theme);
    if let Ok(mut c) = cache.lock() {
        if c.len() >= 600 {
            c.clear();
        }
        c.insert(key, runs.clone());
    }
    runs
}

fn tokenize(lang: &str, text: &str, theme: &str) -> Option<Vec<Vec<Run>>> {
    let h = highlighter()?;
    let tokens = h
        .code_to_tokens(text, &CodeToTokensOptions::new(lang, theme))
        .inspect_err(|e| log::warn!("couldn't highlight {lang}: {e}"))
        .ok()?;
    let lines = tokens
        .lines
        .iter()
        .map(|line| {
            let mut runs: Vec<Run> = Vec::new();
            for t in &line.tokens {
                let color = t
                    .style
                    .color
                    .and_then(|c| parse_hex(tokens.color(c)))
                    .unwrap_or(if theme == "monaco" {
                        MONACO_FG
                    } else {
                        DEFAULT_FG
                    });
                let run = Run {
                    len: t.end - t.start,
                    color,
                    italic: t.style.font_style.is_italic(),
                    bold: t.style.font_style.contains(irosashi::FontStyle::BOLD),
                };
                // Tokens next to each other in one style as one run, as the worker joins them.
                match runs.last_mut() {
                    Some(last)
                        if (last.color, last.italic, last.bold)
                            == (run.color, run.italic, run.bold) =>
                    {
                        last.len += run.len
                    }
                    _ => runs.push(run),
                }
            }
            runs
        })
        .collect();
    Some(lines)
}

fn parse_hex(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    match h.len() {
        6 | 8 => u32::from_str_radix(&h[..6], 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some((r * 0x11) << 16 | (g * 0x11) << 8 | (b * 0x11))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_name_languages_as_the_web_does() {
        assert_eq!(fence_lang(Some("rust")).as_deref(), Some("rust"));
        assert_eq!(fence_lang(Some("ts")).as_deref(), Some("typescript"));
        assert_eq!(fence_lang(Some(" Bash ")).as_deref(), Some("shellscript"));
        assert_eq!(fence_lang(Some("dockerfile")).as_deref(), Some("docker"));
        assert_eq!(fence_lang(Some("mermaid")), None);
        assert_eq!(fence_lang(None), None);
        assert_eq!(lang_for_path("src/a.tsx").as_deref(), Some("tsx"));
        assert_eq!(lang_for_path("Dockerfile").as_deref(), Some("docker"));
        assert_eq!(lang_for_path(".env.local").as_deref(), Some("dotenv"));
        assert_eq!(lang_for_path("README"), None);
    }

    /// Monaco's colours for C, as it draws the guide's editor on the fake guide's `src/add.c` (sampled from its
    /// screenshot): keywords, comments, strings, numbers, and brackets by depth.
    #[test]
    fn monaco_colours() {
        let text = "#include <stdio.h>\n/* Adds. */\nint add(int a) {\n    return f(a[1]);\n}";
        let lines = monaco("c", text).unwrap();
        let colour_of = |line: usize, piece: &str| {
            let l = text.split('\n').nth(line).unwrap();
            let at = l.find(piece).unwrap();
            let mut x = 0;
            lines[line]
                .iter()
                .find(|r| {
                    x += r.len;
                    x > at
                })
                .unwrap()
                .color
        };
        assert_eq!(colour_of(0, "#include"), 0x569cd6);
        assert_eq!(colour_of(0, "stdio"), 0xce9178);
        assert_eq!(colour_of(1, "Adds"), 0x608b4e);
        assert_eq!(colour_of(2, "int"), 0x569cd6);
        assert_eq!(colour_of(2, "add"), MONACO_FG);
        assert_eq!(colour_of(2, "("), 0xffd700);
        assert_eq!(colour_of(2, "{"), 0xffd700);
        assert_eq!(colour_of(3, "return"), 0x569cd6);
        assert_eq!(colour_of(3, "("), 0xda70d6);
        assert_eq!(colour_of(3, "["), 0x179fff);
        assert_eq!(colour_of(3, "1"), 0xb5cea8);
        assert_eq!(colour_of(4, "}"), 0xffd700);
    }

    /// The fixtures' code, as shiki tokenized it with the worker's theme and engine (tools/tokens.mjs): the same text in
    /// the same colours, run by run.
    #[test]
    fn tokens_split_as_shikis() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/tokens.json")).unwrap();
        let mut failures = Vec::new();
        for case in fixture.as_array().unwrap() {
            let lang = case["lang"].as_str().unwrap();
            let text = case["text"].as_str().unwrap();
            let want: Vec<Vec<(String, u32, bool, bool)>> = case["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|line| {
                    line.as_array()
                        .unwrap()
                        .iter()
                        .map(|r| {
                            (
                                r[0].as_str().unwrap().to_string(),
                                parse_hex(r[1].as_str().unwrap()).unwrap(),
                                r[2].as_u64().unwrap() & 1 != 0,
                                r[2].as_u64().unwrap() & 2 != 0,
                            )
                        })
                        .collect()
                })
                .collect();
            let runs = highlight(lang, text).unwrap_or_else(|| panic!("{lang} isn't highlighted"));
            let got: Vec<Vec<(String, u32, bool, bool)>> = text
                .split('\n')
                .zip(&runs)
                .map(|(line, runs)| {
                    let mut at = 0;
                    runs.iter()
                        .map(|r| {
                            let piece = line[at..at + r.len].to_string();
                            at += r.len;
                            (piece, r.color, r.italic, r.bold)
                        })
                        .collect()
                })
                .collect();
            if got != want {
                failures.push(format!("{lang}:\n  want {want:?}\n  got  {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
