//! What a shell command runs, read the way bash does: enough to tell whether it runs a program or changes code. In
//! doubt it says that it does.

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Word(String),
    Control,
    Output,
    Input,
    HereDoc(String),
}

const DIGITS: fn(&str) -> bool = |s| s.bytes().all(|b| b.is_ascii_digit());

struct Chars<'a> {
    all: &'a [char],
    i: usize,
}
impl Chars<'_> {
    fn peek(&self) -> Option<char> {
        self.all.get(self.i).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.i += 1;
        c
    }
    fn skip(&mut self, wanted: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&wanted) {
            self.i += 1;
        }
    }
    fn number(&mut self, radix: u32, max: usize, start: Option<u32>) -> Option<u32> {
        let mut n = start;
        for _ in 0..max {
            let Some(d) = self.peek().and_then(|c| c.to_digit(radix)) else { break };
            self.i += 1;
            n = Some(n.unwrap_or(0).wrapping_mul(radix).wrapping_add(d));
        }
        n
    }
    /// The rest of a `$'…'`, whose start was taken.
    fn ansi_c(&mut self) -> String {
        let mut out = String::new();
        while let Some(c) = self.next().filter(|c| *c != '\'') {
            if c != '\\' {
                out.push(c);
                continue;
            }
            let Some(e) = self.next() else { break };
            let code = match e {
                'a' => Some(7),
                'b' => Some(8),
                'e' | 'E' => Some(27),
                'f' => Some(12),
                'n' => Some(10),
                'r' => Some(13),
                't' => Some(9),
                'v' => Some(11),
                '\\' | '\'' | '"' | '?' => Some(e as u32),
                'x' => self.number(16, 2, None),
                'u' => self.number(16, 4, None),
                'U' => self.number(16, 8, None),
                '0'..='7' => self.number(8, 2, e.to_digit(8)),
                'c' => self.next().map(|x| x.to_ascii_uppercase() as u32 & 0x1f),
                _ => None,
            };
            match code {
                Some(code) => out.push(char::from_u32(code).unwrap_or('\u{fffd}')),
                None => out.extend(['\\', e]),
            }
        }
        out.split('\0').next().unwrap_or_default().to_owned()
    }
    fn line(&mut self) -> String {
        let mut line = String::new();
        while let Some(c) = self.next().filter(|c| *c != '\n') {
            line.push(c);
        }
        line
    }
}

/// A word as it is being read.
#[derive(Default)]
struct Word(Option<String>);
impl Word {
    fn push(&mut self, c: char) {
        self.0.get_or_insert_default().push(c);
    }
    fn add(&mut self, s: &str) {
        self.0.get_or_insert_default().push_str(s);
    }
    fn end(&mut self, tokens: &mut Vec<Token>) {
        tokens.extend(self.0.take().map(Token::Word));
    }
}

pub fn tokenize(command: &str) -> Vec<Token> {
    let all: Vec<char> = command.chars().collect();
    let mut cs = Chars { all: &all, i: 0 };
    let (mut tokens, mut word) = (vec![], Word::default());
    let mut heredocs: Vec<(usize, bool)> = vec![];
    while let Some(c) = cs.next() {
        match c {
            '\'' => {
                word.add("");
                while let Some(d) = cs.next().filter(|d| *d != '\'') {
                    word.push(d);
                }
            }
            '"' => {
                word.add("");
                while let Some(d) = cs.next().filter(|d| *d != '"') {
                    let escaped = d == '\\' && cs.peek().is_some_and(|n| "\"\\$`\n".contains(n));
                    word.push(if escaped { cs.next().unwrap_or_default() } else { d });
                }
            }
            '\\' => {
                word.add("");
                if let Some(n) = cs.next().filter(|n| *n != '\n') {
                    word.push(n);
                }
            }
            '#' if word.0.is_none() => cs.skip(|c| c != '\n'),
            '>' => {
                if word.0.as_ref().is_some_and(|w| w == "&" || DIGITS(w)) {
                    word.0 = None;
                }
                word.end(&mut tokens);
                cs.skip(|c| c == '>' || c == '|');
                if cs.peek() == Some('&') {
                    cs.i += 1;
                    cs.skip(|c| c.is_ascii_digit() || c == '-');
                    continue;
                }
                tokens.push(Token::Output);
            }
            '<' => {
                word.end(&mut tokens);
                let from = cs.i;
                cs.skip(|c| c == '<');
                if cs.i - from == 1 {
                    let strips = cs.peek() == Some('-');
                    cs.i += usize::from(strips);
                    heredocs.push((tokens.len(), strips));
                }
                tokens.push(Token::Input);
            }
            '&' if cs.peek() == Some('>') => {
                word.end(&mut tokens);
                word.push('&');
            }
            ';' | '&' | '|' | '(' | ')' | '\n' => {
                word.end(&mut tokens);
                for (at, strips) in if c == '\n' { std::mem::take(&mut heredocs) } else { vec![] } {
                    let Some(Token::Word(delimiter)) = tokens.get(at + 1).cloned() else { continue };
                    let mut body = String::new();
                    while cs.peek().is_some() {
                        let line = cs.line();
                        let line = if strips { line.trim_start_matches('\t') } else { &line };
                        if line == delimiter {
                            break;
                        }
                        body += line;
                        body.push('\n');
                    }
                    tokens.push(Token::HereDoc(body));
                }
                if tokens.last() != Some(&Token::Control) {
                    tokens.push(Token::Control);
                }
            }
            c if c.is_whitespace() => word.end(&mut tokens),
            '$' if cs.peek() == Some('\'') => {
                cs.i += 1;
                word.add(&cs.ansi_c());
            }
            '$' if cs.peek() == Some('"') => word.add(""),
            _ => {
                word.push(c);
                if c == '$' && cs.peek() == Some('$') {
                    word.push('$');
                    cs.i += 1;
                }
            }
        }
    }
    word.end(&mut tokens);
    tokens
}

const WRAPPERS: [&str; 10] = ["sudo", "env", "builtin", "time", "nice", "nohup", "command", "exec", "timeout", "xargs"];
fn is_wrapper(name: &str) -> bool {
    WRAPPERS.contains(&name) || name == "stdbuf"
}
/// The options of a wrapper that take a value.
fn value_options(wrapper: &str) -> (&'static str, &'static [&'static str]) {
    match wrapper {
        "sudo" => {
            ("ugCDhprtTU", &["--user", "--group", "--close-from", "--chdir", "--host", "--prompt", "--role", "--type", "--command-timeout", "--other-user"])
        }
        "env" => ("uCS", &["--unset", "--chdir", "--split-string"]),
        "time" => ("fo", &["--format", "--output"]),
        "nice" => ("n", &["--adjustment"]),
        "exec" => ("a", &[]),
        "timeout" => ("sk", &["--signal", "--kill-after"]),
        "xargs" => ("adEILnPs", &["--arg-file", "--delimiter", "--max-args", "--max-procs", "--max-chars", "--max-lines", "--process-slot-var"]),
        "stdbuf" => ("ioe", &["--input", "--output", "--error"]),
        _ => ("", &[]),
    }
}
/// How many words a wrapper's option takes, and its name and value if it has one.
fn wrapper_option(wrapper: &str, word: &str, following: Option<&String>) -> (usize, Option<(String, String)>) {
    let (short, long) = value_options(wrapper);
    if word.starts_with("--") {
        return match word.split_once('=') {
            Some((name, value)) => (1, long.contains(&name).then(|| (name.to_owned(), value.to_owned()))),
            None if long.contains(&word) => (2, following.map(|f| (word.to_owned(), f.clone()))),
            None => (1, None),
        };
    }
    if let Some((at, c)) = word.char_indices().skip(1).find(|(_, c)| short.contains(*c)) {
        let rest = &word[at + c.len_utf8()..];
        let name = format!("-{c}");
        return if rest.is_empty() { (2, following.map(|f| (name, f.clone()))) } else { (1, Some((name, rest.to_owned()))) };
    }
    (1, None)
}

#[derive(Default)]
struct Simple {
    words: Vec<String>,
    heredocs: Vec<String>,
    outputs: Vec<String>,
}
fn simples(command: &str, word_only_output: bool) -> Vec<Simple> {
    let mut out = vec![Simple::default()];
    let mut tokens = tokenize(command).into_iter().peekable();
    let word = |t: Option<Token>| if let Some(Token::Word(w)) = t { Some(w) } else { None };
    while let Some(token) = tokens.next() {
        let Some(now) = out.last_mut() else { break };
        match token {
            Token::Word(w) => now.words.push(w),
            Token::HereDoc(body) => now.heredocs.push(body),
            Token::Output if word_only_output => now.outputs.extend(tokens.next_if(|t| matches!(t, Token::Word(_))).and_then(|t| word(Some(t)))),
            Token::Output => now.outputs.extend(word(tokens.next())),
            Token::Input => drop(tokens.next_if(|t| matches!(t, Token::Word(_)))),
            Token::Control => out.push(Simple::default()),
        }
    }
    out
}

fn is_reserved(w: &str) -> bool {
    matches!(w, "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "!" | "{")
}
fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}
fn is_shell(name: &str) -> bool {
    matches!(name, "bash" | "sh" | "zsh")
}

fn program_index(words: &[String], split: &mut Vec<String>) -> usize {
    let mut i = 0;
    while let Some(w) = words.get(i) {
        let assigns = w.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        let wrapper = basename(w);
        if assigns {
            i += 1;
        } else if is_wrapper(wrapper) {
            i += 1;
            while let Some(o) = words.get(i) {
                if o == "--" {
                    i += 1;
                    break;
                }
                if o.starts_with('-') && o.len() > 1 {
                    let (taken, value) = wrapper_option(wrapper, o, words.get(i + 1));
                    if let Some((_, value)) = value.filter(|(name, _)| wrapper == "env" && (name == "-S" || name == "--split-string")) {
                        split.push(format!("env {value}"));
                    }
                    i = (i + taken).min(words.len());
                } else if o.starts_with(|c: char| c.is_ascii_digit()) || o.contains('=') {
                    i += 1;
                } else {
                    break;
                }
            }
        } else {
            break;
        }
    }
    i
}
/// Where the command itself is, after the words that may come before it.
fn command_index(words: &[String], split: &mut Vec<String>) -> usize {
    let mut i = 0;
    loop {
        let before = i;
        while let Some(w) = words.get(i) {
            if is_reserved(w) || w == "coproc" {
                i += 1;
            } else if w == "time" {
                i += 1;
                while words.get(i).is_some_and(|w| w == "-p" || w == "--") {
                    i += 1;
                }
            } else {
                break;
            }
        }
        i += program_index(&words[i..], split);
        if i == before {
            return i;
        }
    }
}
fn shell_scripts(args: &[String], heredocs: &[String]) -> Vec<String> {
    match args.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c')) {
        Some(at) => args.get(at + 1).cloned().into_iter().collect(),
        None => heredocs.to_vec(),
    }
}

fn runs(command: &str, program: &str, depth: usize) -> bool {
    let found = substitutions(command);
    if found.unclosed || (depth < 3 && found.bodies.iter().any(|b| runs(b, program, depth + 1))) {
        return true;
    }
    simples(command, true).iter().any(|s| {
        let mut split = vec![];
        let i = command_index(&s.words, &mut split);
        if depth < 3 && split.iter().any(|script| runs(script, program, depth + 1)) {
            return true;
        }
        let Some(name) = s.words.get(i).map(|w| basename(w)) else { return false };
        let args = &s.words[i + 1..];
        if name == program {
            return true;
        }
        depth < 3
            && ((is_shell(name) && shell_scripts(args, &s.heredocs).iter().any(|x| runs(x, program, depth + 1)))
                || (name == "eval" && runs(&args.join(" "), program, depth + 1)))
    })
}
/// Whether a command runs a program, however it is wrapped.
pub fn runs_program(command: &str, program: &str) -> bool {
    runs(command, program, 0)
}

/// The commands a command has in `$(…)` and backquotes.
#[derive(Debug, Default)]
pub struct Found {
    pub bodies: Vec<String>,
    pub unclosed: bool,
}
pub fn substitutions(command: &str) -> Found {
    let all: Vec<char> = command.chars().collect();
    let mut out = Found::default();
    scan(&mut Chars { all: &all, i: 0 }, Scan::Script, &mut out);
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Scan {
    Script,
    Substitution,
    HereDoc,
}
fn is_separator(c: char) -> bool {
    c.is_whitespace() || ";&|()<>".contains(c)
}

/// Where in a `case` the scan is, for a pattern's `)` closes nothing.
#[derive(Default)]
struct Cases {
    /// The open ones: whether each's `in` was read.
    open: Vec<bool>,
    pattern: bool,
    first: bool,
}

#[allow(clippy::too_many_lines)] // One automaton, whose states are its locals.
fn scan(cs: &mut Chars<'_>, kind: Scan, out: &mut Found) {
    let (mut double, mut depth, mut word_start, mut word) = (false, 0_usize, true, String::new());
    let (mut at_command, mut after_time, mut cases) = (true, false, Cases::default());
    let mut heredocs: Vec<(String, bool, bool)> = vec![];
    while let Some(c) = cs.next() {
        let mut starts_word = false;
        if !double && is_separator(c) {
            let w = std::mem::take(&mut word);
            if w == "case" && at_command && !cases.pattern {
                cases.open.push(false);
            } else if w == "in" && cases.open.last() == Some(&false) {
                *cases.open.last_mut().unwrap_or(&mut false) = true;
                (cases.pattern, cases.first) = (true, true);
            } else if w == "esac" && !cases.open.is_empty() && (if cases.pattern { cases.first } else { at_command }) {
                cases.open.pop();
                cases.pattern = false;
            }
            if !w.is_empty() {
                let time_option = after_time && w.starts_with('-');
                after_time = at_command && (w == "time" || time_option);
                at_command = at_command && (is_reserved(&w) || w == "time" || w == "coproc" || time_option);
                cases.first = false;
            }
            if "\n;&()".contains(c) || (c == '|' && !cases.pattern) {
                at_command = true;
            }
        }
        match c {
            '\\' => {
                word.push(c);
                cs.i += 1;
            }
            '$' if cs.peek() == Some('$') => {
                word += "$$";
                cs.i += 1;
            }
            '$' if cs.peek() == Some('(') => {
                word.push(c);
                cs.i += 1;
                let start = cs.i.min(cs.all.len());
                scan(cs, Scan::Substitution, out);
                let body: String = cs.all[start..cs.i.saturating_sub(1).clamp(start, cs.all.len())].iter().collect();
                let words: Vec<&str> = body.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).collect();
                // A `case` may have closed it early.
                if words.contains(&"case") && words.contains(&"esac") {
                    out.bodies.push(cs.all[start..].iter().collect());
                }
                out.bodies.push(body);
            }
            '`' => {
                word.push(c);
                let (mut body, mut closed) = (String::new(), false);
                while let Some(d) = cs.next() {
                    if d == '`' {
                        closed = true;
                        break;
                    }
                    if d == '\\' { body.extend(cs.next()) } else { body.push(d) }
                }
                out.unclosed |= !closed;
                out.bodies.push(body);
            }
            _ if kind == Scan::HereDoc => {}
            '$' if !double && cs.peek() == Some('\'') => {
                word += "$'";
                cs.i += 1;
                cs.ansi_c();
            }
            '\'' if !double => {
                word.push(c);
                while cs.next().is_some_and(|d| d != '\'') {}
            }
            '"' => {
                word.push(c);
                double = !double;
            }
            '#' if !double && word_start => cs.skip(|c| c != '\n'),
            '(' if !double && kind == Scan::Substitution => {
                depth += usize::from(!cases.pattern);
                starts_word = true;
            }
            ')' if !double && kind == Scan::Substitution => {
                if cases.pattern {
                    cases.pattern = false;
                } else if depth == 0 {
                    return;
                } else {
                    depth -= 1;
                }
                starts_word = true;
            }
            '<' if !double && cs.peek() == Some('<') => {
                cs.i += 1;
                if cs.peek() == Some('<') {
                    cs.i += 1;
                } else {
                    heredocs.push(heredoc(cs));
                }
            }
            '\n' if !double => {
                for (delimiter, expanded, strips) in std::mem::take(&mut heredocs) {
                    let mut body: Vec<char> = vec![];
                    while cs.i < cs.all.len() {
                        let line = cs.line();
                        if (if strips { line.trim_start_matches('\t') } else { &line }) == delimiter {
                            break;
                        }
                        body.extend(line.chars().chain(['\n']));
                    }
                    if expanded {
                        scan(&mut Chars { all: &body, i: 0 }, Scan::HereDoc, out);
                    }
                }
                starts_word = true;
            }
            c if !double && (c.is_whitespace() || ";&|".contains(c)) => {
                if c == ';' && matches!(cs.peek(), Some(';' | '&')) && cases.open.last() == Some(&true) {
                    (cases.pattern, cases.first) = (true, true);
                }
                starts_word = true;
            }
            _ if !double => word.push(c),
            _ => {}
        }
        word_start = starts_word;
    }
    if kind == Scan::Substitution {
        out.unclosed = true;
    }
}
/// A here-document's delimiter, whether what is in it is expanded, and whether it loses its tabs.
fn heredoc(cs: &mut Chars<'_>) -> (String, bool, bool) {
    let strips = cs.peek() == Some('-');
    cs.i += usize::from(strips);
    cs.skip(|c| c == ' ' || c == '\t');
    let (mut delimiter, mut quoted) = (String::new(), false);
    while let Some(n) = cs.peek().filter(|n| !is_separator(*n)) {
        cs.i += 1;
        match n {
            '$' if cs.peek() == Some('\'') => {
                quoted = true;
                cs.i += 1;
                delimiter += &cs.ansi_c();
            }
            '$' if cs.peek() == Some('"') => {}
            '\'' => {
                quoted = true;
                while let Some(d) = cs.next().filter(|d| *d != '\'') {
                    delimiter.push(d);
                }
            }
            '"' => {
                quoted = true;
                while let Some(d) = cs.next().filter(|d| *d != '"') {
                    if d == '\\' { delimiter.extend(cs.next()) } else { delimiter.push(d) }
                }
            }
            '\\' => {
                quoted = true;
                delimiter.extend(cs.next());
            }
            n => delimiter.push(n),
        }
    }
    (delimiter, !quoted, strips)
}

/// Whether a path is where nothing of the work is kept.
fn is_scratch(path: &str) -> bool {
    path == "/tmp" || ["/dev/", "/tmp/", "/var/tmp/", "$TMPDIR", "${TMPDIR"].iter().any(|p| path.starts_with(p))
}
fn git_subcommand(args: &[String]) -> &str {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if ["-C", "-c", "--git-dir", "--work-tree", "--namespace"].contains(&a.as_str()) {
            i += 2;
        } else if a.starts_with('-') {
            i += 1;
        } else {
            return a;
        }
    }
    ""
}
fn simple_changes_code(s: &Simple, depth: usize) -> bool {
    let i = program_index(&s.words, &mut vec![]);
    let Some(name) = s.words.get(i).map(|w| basename(w)) else { return false };
    let args = &s.words[i + 1..];
    let operands = || args.iter().filter(|a| !a.starts_with('-'));
    let in_place = |a: &String| {
        let cluster = || a[1..].chars().take_while(char::is_ascii_alphabetic).any(|c| c == 'i');
        a.starts_with("--in-place") || (a.starts_with('-') && !a.starts_with("--") && cluster())
    };
    match name {
        "git" => {
            matches!(git_subcommand(args), "commit" | "push" | "apply" | "am" | "cherry-pick" | "merge" | "rebase" | "revert" | "mv" | "rm")
        }
        "gh" => args.first().is_some_and(|a| a == "pr") && args.get(1).is_some_and(|a| a == "create"),
        "sed" | "perl" => args.iter().any(in_place),
        "patch" => true,
        "tee" | "touch" | "rm" | "rmdir" | "mkdir" | "truncate" => operands().any(|a| !is_scratch(a)),
        "cp" | "mv" | "install" | "ln" | "rsync" => operands().next_back().is_some_and(|a| !is_scratch(a)),
        name => is_shell(name) && depth < 3 && shell_scripts(args, &s.heredocs).iter().any(|x| changes_code(x, depth + 1)),
    }
}
fn changes_code(command: &str, depth: usize) -> bool {
    simples(command, false).iter().any(|s| s.outputs.iter().any(|o| !is_scratch(o)) || simple_changes_code(s, depth))
}
pub fn command_changes_code(command: &str) -> bool {
    changes_code(command, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_runs_gh_is_seen_however_it_is_written() {
        for yes in [
            "gh pr view",
            "cd x && /usr/bin/gh pr list",
            "sudo -u me env A=1 gh api x",
            "echo $(gh pr view)",
            "echo `gh pr view`",
            "bash -c 'gh pr view'",
            "bash <<E\ngh pr view\nE",
            "if gh pr view; then x; fi",
            "eval gh pr view",
            "xargs -n1 gh pr view",
            "env -S 'gh pr view'",
            "\\gh pr view",
            "'g''h' pr view",
            "$'\\x67h' pr view",
            "time -p gh x",
            "echo \"$(case a in a) gh x;; esac)\"",
            "echo $(unclosed",
            "timeout 5 gh x",
            "cat <<E\n$(gh x)\nE",
        ] {
            assert!(runs_program(yes, "gh"), "{yes}");
        }
        for no in ["echo gh", "git commit -m 'use gh pr view'", "cat <<'E'\n$(gh x)\nE", "ghx a", "# gh pr view", "grep gh file > gh", "echo $((1 + 2))"] {
            assert!(!runs_program(no, "gh"), "{no}");
        }
    }

    #[test]
    fn a_command_that_changes_code() {
        for yes in ["git -C x commit -m a", "echo a > b.txt", "sed -i s/a/b/ f", "rm f", "cp a b", "bash -c 'touch x'", "gh pr create", "git apply p"] {
            assert!(command_changes_code(yes), "{yes}");
        }
        for no in ["git status", "echo a > /dev/null", "ls 2>&1", "rm /tmp/x", "cp a $TMPDIR/b", "sed -n p f", "gh pr view", "cat <<E\nrm x\nE"] {
            assert!(!command_changes_code(no), "{no}");
        }
    }

    #[test]
    fn words_are_read_as_bash_does() {
        let words = |s: &str| tokenize(s).into_iter().filter_map(|t| if let Token::Word(w) = t { Some(w) } else { None }).collect::<Vec<_>>();
        assert_eq!(words(r#"a "b \"c\" \d" 'e f' g\ h"#), ["a", "b \"c\" \\d", "e f", "g h"]);
        assert_eq!(words("$'a\\tb\\u00e9' $\"x\" 2>&1 ''"), ["a\tb\u{e9}", "x", ""]);
    }
}
