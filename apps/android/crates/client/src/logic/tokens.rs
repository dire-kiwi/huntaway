//! What is said of a new task in its description: `/plan`, `in:HE`, `!opus`, `^high`, `#HE-12`, `from:main`,
//! `into:HE-3` and `/output-style Concise` (apps/web/src/components/layout/taskTokens.ts).

/// What a word is about, by how it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prefix {
    /// A type or a label.
    Slash,
    In,
    Model,
    Effort,
    After,
    From,
    Into,
    Style,
}

impl Prefix {
    pub const ALL: [Self; 8] = [Self::Slash, Self::In, Self::Model, Self::Effort, Self::After, Self::From, Self::Into, Self::Style];

    pub fn written(self) -> &'static str {
        match self {
            Self::Slash => "/",
            Self::In => "in:",
            Self::Model => "!",
            Self::Effort => "^",
            Self::After => "#",
            Self::From => "from:",
            Self::Into => "into:",
            Self::Style => "/output-style ",
        }
    }
}

/// The word that completes to a style's prefix.
pub const STYLE_WORD: &str = "output-style";
const STYLE: &str = "/output-style";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub prefix: Prefix,
    pub word: String,
    /// Where it is, in bytes.
    pub start: usize,
    pub end: usize,
    /// The word as what it names is called, once that is known.
    pub value: Option<String>,
    pub quoted: bool,
}

/// What the words after a prefix can name.
pub type Vocab<'a> = &'a [(Prefix, Vec<String>)];

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn all(text: &str, of: impl Fn(u8) -> bool) -> bool {
    text.bytes().all(of)
}

fn in_word(c: u8) -> bool {
    is_word(c) || matches!(c, b'.' | b'-')
}

fn in_style(c: u8) -> bool {
    in_word(c) || c == b':'
}

/// How far a word goes that is made of `of` and ends in a letter or a digit with none of `not` after it.
fn word(text: &str, of: impl Fn(u8) -> bool, not: &[u8]) -> Option<usize> {
    let bytes = text.as_bytes();
    let run = bytes.iter().take_while(|c| of(**c)).count();
    (1..=run).rev().find(|end| is_word(bytes[end - 1]) && bytes.get(*end).is_none_or(|next| !is_word(*next) && !not.contains(next)))
}

const NOT: &[u8] = b"/@#^[-";
const NOT_STYLE: &[u8] = b"/@#^[:\"-";

/// The name of a style that starts at `text`, and how long it is written.
fn style(text: &str) -> Option<usize> {
    if ["in:", "into:", "from:"].iter().any(|p| text.starts_with(p)) {
        return None;
    }
    let Some(rest) = text.strip_prefix('"') else { return word(text, in_style, NOT_STYLE) };
    let close = rest.find(['"', '\n']).filter(|at| *at > 0 && rest.as_bytes()[*at] == b'"')?;
    let end = close + 2;
    text.as_bytes().get(end).is_none_or(|next| !is_word(*next) && !NOT_STYLE.contains(next)).then_some(end)
}

fn spaces(text: &str) -> usize {
    text.bytes().take_while(|c| matches!(c, b' ' | b'\t')).count()
}

/// The style command at the start of `text`: where its name starts and how long all of it is.
fn styled(text: &str) -> Option<(usize, usize)> {
    let rest = text.strip_prefix(STYLE)?;
    let gap = spaces(rest);
    let at = STYLE.len() + gap;
    let long = (gap > 0).then(|| style(&text[at..])).flatten()?;
    Some((at, at + long))
}

fn unquote(name: &str) -> &str {
    name.strip_prefix('"').map_or(name, |n| n.strip_suffix('"').unwrap_or(n))
}

/// Where code is in a text of Markdown: between backticks and in fences.
pub fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut fence: Option<(u8, usize, usize)> = None;
    let (mut at, mut plain) = (0, Vec::new());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let bare = body.trim_start_matches(' ');
        let first = bare.bytes().next().filter(|c| matches!(c, b'`' | b'~') && body.len() - bare.len() < 4);
        let long = first.map_or(0, |c| bare.bytes().take_while(|x| *x == c).count());
        match fence {
            Some((mark, width, from)) => {
                if first == Some(mark) && long >= width && bare[long..].trim().is_empty() {
                    found.push((from, at + body.len()));
                    fence = None;
                }
            }
            None if long >= 3 && (first == Some(b'~') || !bare[long..].contains('`')) => fence = first.map(|mark| (mark, long, at)),
            None => plain.push((at, at + line.len())),
        }
        at += line.len();
    }
    found.extend(fence.map(|(_, _, from)| (from, text.len())));
    // A run of backticks is closed by one as long, in the same paragraph.
    let mut paragraph: Option<(usize, usize)> = None;
    let mut inline = |span: Option<(usize, usize)>| {
        let Some((from, to)) = span else { return };
        let bytes = &text.as_bytes()[..to];
        let run = |at: usize| bytes[at..].iter().take_while(|c| **c == b'`').count();
        let mut i = from;
        while i < to {
            let long = run(i);
            if long == 0 {
                i += if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'`') { 2 } else { 1 };
                continue;
            }
            let mut j = i + long;
            while j < to && run(j) != long {
                j += run(j).max(1);
            }
            if j < to {
                found.push((i, j + long));
            }
            i = if j < to { j + long } else { i + long };
        }
    };
    for (from, to) in plain {
        let blank = text[from..to].trim().is_empty();
        if blank || paragraph.is_some_and(|(_, end)| end != from) {
            inline(paragraph.take());
        }
        if !blank {
            paragraph = Some((paragraph.map_or(from, |(start, _)| start), to));
        }
    }
    inline(paragraph);
    found
}

fn within(at: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|(from, to)| (*from..*to).contains(&at))
}

/// Where a token can start: at the start, or after a space.
fn starts(text: &str) -> impl Iterator<Item = usize> {
    let mut before = true;
    text.char_indices().filter_map(move |(i, c)| {
        let here = before && !c.is_whitespace();
        before = c.is_whitespace();
        here.then_some(i)
    })
}

pub fn find_tokens(text: &str) -> Vec<Token> {
    let code = code_ranges(text);
    let mut out = Vec::new();
    let mut past = 0;
    for at in starts(text) {
        if at < past {
            continue;
        }
        let rest = &text[at..];
        if let Some((name, long)) = styled(rest) {
            past = at + long;
            if !within(at, &code) {
                let written = &rest[name..long];
                let quoted = written.starts_with('"');
                out.push(Token { prefix: Prefix::Style, word: unquote(written).into(), start: at, end: past, value: None, quoted });
            }
            continue;
        }
        if within(at, &code) {
            continue;
        }
        let found = [Prefix::From, Prefix::Into, Prefix::In, Prefix::Slash, Prefix::Model, Prefix::Effort, Prefix::After].into_iter().find_map(|p| {
            let said = rest.strip_prefix(p.written())?;
            let long = if p == Prefix::From {
                let run = said.find(|c: char| c.is_whitespace() || "`'\"<>()".contains(c)).unwrap_or(said.len());
                Some(said[..run].trim_end_matches(['.', ',', ';', ':', '!', '?']).len()).filter(|n| *n > 0)
            } else {
                word(said, in_word, NOT)
            };
            long.map(|long| (p, said[..long].to_owned(), p.written().len() + long))
        });
        if let Some((prefix, word, long)) = found {
            out.push(Token { prefix, word, start: at, end: at + long, value: None, quoted: false });
        }
    }
    out
}

/// A project as `in:` could name it.
pub struct Place {
    pub key: String,
    pub host: String,
    pub profile: String,
}

/// `s` in small letters and digits, joined by dashes.
pub fn slug(s: &str, or: &str) -> String {
    let lower = s.to_lowercase();
    let parts: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() { or.to_owned() } else { parts.join("-") }
}

/// What `in:` calls each project: its key, with its host or its profile where another has the key.
pub fn place_words(places: &[Place], reserved: &[&str]) -> Vec<String> {
    let words: Vec<String> = places
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let others = || places.iter().enumerate().filter(move |(j, o)| *j != i && o.key.eq_ignore_ascii_case(&p.key)).map(|(_, o)| o);
            if others().next().is_none() && !reserved.iter().any(|r| r.eq_ignore_ascii_case(&p.key)) {
                return p.key.clone();
            }
            let (host, profile) = (slug(&p.host, "x"), slug(&p.profile, "x"));
            if others().all(|o| slug(&o.host, "x") != host) {
                return format!("{}.{host}", p.key);
            }
            if others().all(|o| slug(&o.profile, "x") != profile) {
                return format!("{}.{profile}", p.key);
            }
            format!("{}.{host}.{profile}", p.key)
        })
        .collect();
    let twice = |i: usize, w: &String| words.iter().enumerate().any(|(j, o)| j != i && o.eq_ignore_ascii_case(w));
    words.iter().enumerate().map(|(i, w)| if twice(i, w) { format!("{w}.{}", i + 1) } else { w.clone() }).collect()
}

/// The one of `values` that `word` is, however it is written.
pub fn lookup<'a>(values: &'a [String], word: &str) -> Option<&'a String> {
    let word = word.to_lowercase();
    values.iter().find(|v| v.to_lowercase() == word)
}

pub fn resolve(tokens: &[Token], vocab: Vocab) -> Vec<Token> {
    let one = |t: &Token| {
        let values = vocab.iter().find(|(p, _)| *p == t.prefix).map(|(_, values)| values);
        Token { value: values.and_then(|v| lookup(v, &t.word)).cloned(), ..t.clone() }
    };
    tokens.iter().map(one).collect()
}

pub fn last_value(tokens: &[Token], prefix: Prefix) -> Option<&str> {
    tokens.iter().rev().filter(|t| t.prefix == prefix).find_map(|t| t.value.as_deref())
}

pub fn all_values(tokens: &[Token], prefix: Prefix) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in tokens.iter().filter(|t| t.prefix == prefix).filter_map(|t| t.value.as_ref()) {
        if !out.contains(v) {
            out.push(v.clone());
        }
    }
    out
}

/// `text` without `tokens`, and without the lines they leave empty.
pub fn remove(text: &str, tokens: &[&Token]) -> String {
    if tokens.is_empty() {
        return text.to_owned();
    }
    let mut lines: Vec<(String, bool)> = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let end = at + line.len();
        let mut mine: Vec<&&Token> = tokens.iter().filter(|t| t.start >= at && t.end <= end).collect();
        mine.sort_by_key(|t| std::cmp::Reverse(t.start));
        let mut out = line.to_owned();
        for t in &mine {
            let (mut from, mut to) = (t.start - at, t.end - at);
            let space = |c: Option<&u8>| matches!(c, Some(b' ' | b'\t'));
            if space(out.as_bytes().get(to)) {
                to += 1;
            } else {
                while from > 0 && space(out.as_bytes().get(from - 1)) {
                    from -= 1;
                }
            }
            out.replace_range(from..to, "");
        }
        let emptied = !mine.is_empty() && out.trim().is_empty();
        lines.push((out, emptied));
        at = end + 1;
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut i = 0;
    while let Some((line, emptied)) = lines.get(i) {
        if *emptied {
            let next = lines.get(i + 1).is_some_and(|(next, emptied)| next.trim().is_empty() && !emptied);
            if next && kept.last().is_none_or(|l| l.trim().is_empty()) {
                i += 1;
            }
        } else {
            kept.push(line);
        }
        i += 1;
    }
    let first = kept.iter().position(|l| !l.trim_matches([' ', '\t']).is_empty()).unwrap_or(kept.len().saturating_sub(1));
    kept.get(first..).unwrap_or_default().join("\n").trim_end().to_owned()
}

/// `text` without the tokens that name something.
pub fn strip(text: &str, tokens: &[Token]) -> String {
    remove(text, &tokens.iter().filter(|t| t.value.is_some()).collect::<Vec<_>>())
}

/// A token as it is being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub prefix: Prefix,
    pub query: String,
    pub start: usize,
    pub end: usize,
}

pub fn typed(text: &str, caret: usize) -> Option<Typed> {
    let before = text.get(..caret)?;
    let after = &text[caret..];
    let run = |of: fn(u8) -> bool| after.bytes().take_while(|c| of(*c)).count();
    let last = before.rfind(char::is_whitespace).map_or(0, |i| i + before[i..].chars().next().map_or(0, char::len_utf8));
    let segment = &before[last..];
    let found = if let Some(query) = segment.strip_prefix("from:") {
        let rest = after.find(char::is_whitespace).unwrap_or(after.len());
        Some(Typed { prefix: Prefix::From, query: query.into(), start: last, end: caret + rest })
    } else {
        let style = starts(before).find_map(|at| {
            let rest = before[at..].strip_prefix(STYLE)?;
            let gap = spaces(rest);
            let name = &rest[gap..];
            let other = ["in:", "into:", "from:"].iter().any(|p| name.starts_with(p));
            let whole = name.strip_prefix('"').map_or_else(|| all(name, in_style), |n| !n.contains(['"', '\n']));
            (gap > 0 && !other && whole).then_some((at, name))
        });
        match style {
            Some((at, name)) => {
                let rest = match name.strip_prefix('"') {
                    Some(_) => styled(&text[at..]).map_or(0, |(_, long)| (at + long).saturating_sub(caret)),
                    None if name.is_empty() => 0,
                    None => run(in_style),
                };
                Some(Typed { prefix: Prefix::Style, query: name.trim_start_matches('"').into(), start: at, end: caret + rest })
            }
            None => [Prefix::Into, Prefix::In, Prefix::Slash, Prefix::Model, Prefix::Effort, Prefix::After].into_iter().find_map(|prefix| {
                let query = segment.strip_prefix(prefix.written()).filter(|q| all(q, in_word))?;
                Some(Typed { prefix, query: query.into(), start: last, end: caret + run(in_word) })
            }),
        }
    };
    found.filter(|t| !within(t.start, &code_ranges(text)))
}

/// A style's name as it is written after its command.
pub fn style_text(name: &str) -> String {
    if name.bytes().next_back().is_some_and(is_word) && all(name, in_style) { name.to_owned() } else { format!("\"{name}\"") }
}

pub fn holds_style(name: &str) -> bool {
    !name.is_empty() && !name.contains(['"', '\n'])
}

/// The text with `value` in place of what is typed at `at`, and where the caret goes.
pub fn insert(text: &str, at: &Typed, value: &str) -> (String, usize) {
    let token = format!("{}{}", at.prefix.written(), if at.prefix == Prefix::Style { style_text(value) } else { value.to_owned() });
    let after = &text[at.end..];
    let space = if after.starts_with(' ') { "" } else { " " };
    (format!("{}{token}{space}{after}", &text[..at.start]), at.start + token.len() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab(of: &[(Prefix, &[&str])]) -> Vec<(Prefix, Vec<String>)> {
        of.iter().map(|(p, values)| (*p, values.iter().map(|v| (*v).to_owned()).collect())).collect()
    }

    fn names(tokens: &[Token]) -> Vec<(Prefix, &str)> {
        tokens.iter().map(|t| (t.prefix, t.word.as_str())).collect()
    }

    const STYLES: &[&str] = &["default", "Proactive", "Concise", "Explanatory", "Learning"];

    fn styled_as(text: &str) -> (Option<String>, String) {
        let found = find_tokens(text);
        let known = STYLES.iter().map(|s| (*s).to_owned());
        let own = found.iter().filter(|t| t.prefix == Prefix::Style && (t.quoted || t.word.contains(':'))).map(|t| t.word.clone());
        let tokens = resolve(&found, &[(Prefix::Style, known.chain(own).collect())]);
        (last_value(&tokens, Prefix::Style).map(str::to_owned), strip(text, &tokens))
    }

    #[test]
    fn words_after_a_prefix_are_tokens() {
        let text = "Fix it /plan in:HE, !opus. ^high #HE-12 from:feature/x; into:HE-3\n(from:no) a/b in:x/y #a.b/ !";
        assert_eq!(
            names(&find_tokens(text)),
            [
                (Prefix::Slash, "plan"),
                (Prefix::In, "HE"),
                (Prefix::Model, "opus"),
                (Prefix::Effort, "high"),
                (Prefix::After, "HE-12"),
                (Prefix::From, "feature/x"),
                (Prefix::Into, "HE-3"),
                (Prefix::After, "a"),
            ]
        );
    }

    #[test]
    fn code_holds_none() {
        assert_eq!(find_tokens("`/plan` and ``a ` /plan`` \n```sh\n!opus\n```\n~~~\n#x"), []);
        assert_eq!(names(&find_tokens("a ` b /plan\n\n` c")), [(Prefix::Slash, "plan")], "backticks close in their own paragraph");
        assert_eq!(names(&find_tokens("```\nx\n```\n/plan")), [(Prefix::Slash, "plan")]);
    }

    #[test]
    fn a_style_is_one_token_with_its_name() {
        let text = "Fix the login /output-style explanatory /plan";
        let tokens = resolve(&find_tokens(text), &vocab(&[(Prefix::Slash, &["plan"]), (Prefix::Style, STYLES)]));
        assert_eq!(names(&tokens), [(Prefix::Style, "explanatory"), (Prefix::Slash, "plan")]);
        assert_eq!((last_value(&tokens, Prefix::Style), strip(text, &tokens).as_str()), (Some("Explanatory"), "Fix the login"));
        assert_eq!(names(&find_tokens("/output-style\nConcise")), [(Prefix::Slash, "output-style")]);
        assert_eq!(find_tokens("`/output-style Concise`"), []);
    }

    #[test]
    fn a_style_it_doesnt_know_is_one_only_in_quotes_or_of_a_plugin() {
        for (text, name, left) in [
            ("Explain how /output-style works", None, "Explain how /output-style works"),
            ("/output-style explantory fix it", None, "/output-style explantory fix it"),
            ("/output-style \"Terse\" fix it", Some("Terse"), "fix it"),
            ("/output-style concise fix it", Some("Concise"), "fix it"),
            ("Fix the bug /output-style my-plugin:Pirate please", Some("my-plugin:Pirate"), "Fix the bug please"),
            ("/output-style \"Code Review\" fix the login page", Some("Code Review"), "fix the login page"),
            ("/output-style terse: fix it", None, "/output-style terse: fix it"),
            ("/output-style \"Code Review fix it", None, "/output-style \"Code Review fix it"),
        ] {
            assert_eq!(styled_as(text), (name.map(str::to_owned), left.to_owned()), "{text}");
        }
    }

    #[test]
    fn a_token_after_the_command_stays_one() {
        assert_eq!(names(&find_tokens("/output-style in:TES do it")), [(Prefix::Slash, "output-style"), (Prefix::In, "TES")]);
        assert_eq!(names(&find_tokens("/output-style \"see in:TES\" x")), [(Prefix::Style, "see in:TES")]);
    }

    #[test]
    fn what_is_typed_is_completed_in_place() {
        let of = |text: &str, caret: usize| typed(text, caret).map(|t| (t.prefix, t.query, t.start, t.end));
        assert_eq!(of("Do it /output-style Con", 23), Some((Prefix::Style, "Con".into(), 6, 23)));
        assert_eq!(of("/output", 7), Some((Prefix::Slash, "output".into(), 0, 7)));
        assert_eq!(of("/output-style ", 14), Some((Prefix::Style, String::new(), 0, 14)));
        assert_eq!(of("/output-style my-plugin:Pi", 26), Some((Prefix::Style, "my-plugin:Pi".into(), 0, 26)));
        assert_eq!(of("/output-style \"Code R\"", 21), Some((Prefix::Style, "Code R".into(), 0, 22)));
        assert_eq!(of("/output-style in:", 17).map(|t| t.0), Some(Prefix::In));
        assert_eq!(of("fix in:H and", 7), Some((Prefix::In, String::new(), 4, 8)));
        assert_eq!(of("from:fea/tu now", 8), Some((Prefix::From, "fea".into(), 0, 11)));
        assert_eq!((of("a/b", 3), of("`/pl`", 4), of("é", 1)), (None, None, None));
        for (text, caret, end, want) in [
            ("fix /output-style the bug", 18, 18, "fix /output-style Concise the bug"),
            ("/output-style \"fix the login page", 15, 15, "/output-style Concise fix the login page"),
            ("/output-style \"Co fix the login page", 17, 17, "/output-style Concise fix the login page"),
            ("/output-style Co fix", 15, 16, "/output-style Concise fix"),
            ("/output-style \"Fix the \"Save\" button", 15, 15, "/output-style Concise Fix the \"Save\" button"),
            ("/output-style \"Co R\" fix", 17, 20, "/output-style Concise fix"),
        ] {
            let at = typed(text, caret).unwrap();
            assert_eq!((at.end, insert(text, &at, "Concise").0.as_str()), (end, want), "{text}");
        }
        let at = typed("/output-style my", 16).unwrap();
        assert_eq!(insert("/output-style my", &at, "Code Review"), ("/output-style \"Code Review\" ".into(), 28));
    }

    #[test]
    fn a_line_of_tokens_goes_with_them() {
        let text = "/plan in:HE\n\nFix it\n\n!opus\n\nThen rest /plan now";
        let tokens = resolve(&find_tokens(text), &vocab(&[(Prefix::Slash, &["plan"]), (Prefix::In, &["he"]), (Prefix::Model, &["opus"])]));
        assert_eq!(strip(text, &tokens), "Fix it\n\nThen rest now");
        assert_eq!(all_values(&tokens, Prefix::Slash), ["plan"]);
    }

    #[test]
    fn projects_with_one_key_are_told_apart() {
        let place = |key: &str, host: &str, profile: &str| Place { key: key.into(), host: host.into(), profile: profile.into() };
        let all = [place("HE", "Studio", "Work"), place("he", "My laptop", "Work"), place("API", "Studio", "Work"), place("group", "Studio", "Work")];
        assert_eq!(place_words(&all, &["group", "none"]), ["HE.studio", "he.my-laptop", "API", "group.studio"]);
        let same = [place("A", "h", "Work"), place("A", "h", "Home"), place("A", "i", "Work")];
        assert_eq!(place_words(&same, &[]), ["A.h.work", "A.home", "A.i"]);
    }
}
