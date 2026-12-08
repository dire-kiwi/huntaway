//! The reader of shell commands (docs/plan/06-server.md, Hook commands): which programs a command runs (`gh-hook`
//! turns away `gh` in Bash) and whether it changes code (a task has something to review). From huntaway's
//! git/changes.ts, itself a port of the Rust server's; the cases are its tests'. The gh hook runs it for every Bash
//! call.
//!
//! This reads commands, not what they did, so it can't see files a script writes from its own code (`python3 -c
//! '...'`, a script file). That's accepted: such a task can still be reviewed with Review now, and treating every
//! script as a change would review most tasks again.
//!
//! Commands are read by character (code point), as the TypeScript reads them (`Array.from`).

/// A shell token: a word (unquoted) or an operator. `Control` is a control operator (`;`, `&&`, `|`, `(`, newline,
/// ...), which ends a simple command. `Output` is an output redirect (`>`, `>>`, `2>`, `&>`): the next word is where it
/// writes. `Input` is an input redirect or here-document (`<`, `<<`, `<<<`): the next word is what it reads (a
/// here-document's delimiter). `HereDoc` is a here-document's body, data for the command it's given to (after the line
/// it starts on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Word(String),
    Control,
    Output,
    Input,
    HereDoc(String),
}

/// The TypeScript's `isWs`, Rust's `char::is_whitespace` as JavaScript has it: its `\s`, but U+FEFF. (So U+0085 isn't
/// whitespace here, as it isn't in the TypeScript, though it is to `char::is_whitespace`.)
fn is_ws(c: char) -> bool {
    c != '\u{FEFF}' && crate::js::is_ws(c)
}

/// The characters of a command and where reading is: `next` stops at the end.
struct Reader<'a> {
    cs: &'a [char],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.cs.get(self.i).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }
}

fn end_word(tokens: &mut Vec<Token>, word: &mut String, in_word: &mut bool) {
    if *in_word {
        tokens.push(Token::Word(std::mem::take(word)));
        *in_word = false;
    }
}

/// Split a shell command into words and operators, removing quotes and escapes.
pub fn tokenize(command: &str) -> Vec<Token> {
    let cs: Vec<char> = command.chars().collect();
    let mut r = Reader { cs: &cs, i: 0 };
    let mut tokens: Vec<Token> = Vec::new();
    let mut word = String::new();
    // Whether there's a word in progress (it may be empty, as in `''`).
    let mut in_word = false;
    // Here-documents started on the current line: the index of their `Input` token, and whether their body's leading
    // tabs are stripped (`<<-`).
    let mut heredocs: Vec<(usize, bool)> = Vec::new();
    while let Some(c) = r.next() {
        match c {
            '\'' => {
                in_word = true;
                while let Some(d) = r.next() {
                    if d == '\'' {
                        break;
                    }
                    word.push(d);
                }
            }
            '"' => {
                in_word = true;
                while let Some(d) = r.next() {
                    if d == '"' {
                        break;
                    }
                    match r.peek() {
                        Some(n) if d == '\\' && "\"\\$`\n".contains(n) => {
                            r.next();
                            word.push(n);
                        }
                        _ => word.push(d),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(n) = r.next()
                    && n != '\n'
                {
                    word.push(n);
                }
            }
            '#' if !in_word => {
                // A comment, to the end of the line.
                while r.peek().is_some_and(|p| p != '\n') {
                    r.next();
                }
            }
            '>' => {
                // `2>`, `&>`: the digits or `&` before it are the redirect's, not a word.
                if in_word && (word == "&" || word.chars().all(|c| c.is_ascii_digit())) {
                    word.clear();
                    in_word = false;
                }
                end_word(&mut tokens, &mut word, &mut in_word);
                while matches!(r.peek(), Some('>' | '|')) {
                    r.next();
                }
                if r.peek() == Some('&') {
                    // `>&2` duplicates a descriptor rather than writing a file.
                    r.next();
                    while r.peek().is_some_and(|p| p.is_ascii_digit() || p == '-') {
                        r.next();
                    }
                    continue;
                }
                tokens.push(Token::Output);
            }
            '<' => {
                end_word(&mut tokens, &mut word, &mut in_word);
                let mut n = 1;
                while r.peek() == Some('<') {
                    r.next();
                    n += 1;
                }
                if n == 2 {
                    let strip_tabs = r.peek() == Some('-');
                    if strip_tabs {
                        r.next();
                    }
                    heredocs.push((tokens.len(), strip_tabs));
                }
                tokens.push(Token::Input);
            }
            ';' | '&' | '|' | '(' | ')' | '\n' => {
                if c == '&' && r.peek() == Some('>') {
                    end_word(&mut tokens, &mut word, &mut in_word);
                    word.push('&');
                    in_word = true;
                    continue;
                }
                end_word(&mut tokens, &mut word, &mut in_word);
                if c == '\n' {
                    // The bodies of the line's here-documents follow it, each up to its delimiter.
                    for (at, strip_tabs) in std::mem::take(&mut heredocs) {
                        let Some(Token::Word(delimiter)) = tokens.get(at + 1) else {
                            continue;
                        };
                        let delimiter = delimiter.clone();
                        let mut body = String::new();
                        while r.peek().is_some() {
                            let mut line = String::new();
                            while let Some(x) = r.next() {
                                if x == '\n' {
                                    break;
                                }
                                line.push(x);
                            }
                            let line = if strip_tabs {
                                line.trim_start_matches('\t')
                            } else {
                                &line
                            };
                            if line == delimiter {
                                break;
                            }
                            body.push_str(line);
                            body.push('\n');
                        }
                        tokens.push(Token::HereDoc(body));
                    }
                }
                if tokens.last() != Some(&Token::Control) {
                    tokens.push(Token::Control);
                }
            }
            c if is_ws(c) => end_word(&mut tokens, &mut word, &mut in_word),
            '$' if r.peek() == Some('\'') => {
                // `$'…'` is quoted with escapes (ANSI-C quoting), and `$"…"` is quoted like `"…"`.
                in_word = true;
                r.next();
                word.push_str(&ansi_c_quoted(&mut r));
            }
            '$' if r.peek() == Some('"') => in_word = true,
            _ => {
                in_word = true;
                word.push(c);
                // `$$` is a variable, so a quote after it isn't `$'…'` or `$"…"`.
                if c == '$' && r.peek() == Some('$') {
                    r.next();
                    word.push('$');
                }
            }
        }
    }
    end_word(&mut tokens, &mut word, &mut in_word);
    tokens
}

/// The code of a simple escape (`\n`, `\\`) in ANSI-C quoting, if `e` is one.
fn simple_escape(e: char) -> Option<u32> {
    Some(match e {
        'a' => 7,
        'b' => 8,
        'e' | 'E' => 27,
        'f' => 12,
        'n' => 10,
        'r' => 13,
        't' => 9,
        'v' => 11,
        '\\' => 92,
        '\'' => 39,
        '"' => 34,
        '?' => 63,
        _ => return None,
    })
}

/// The text of an ANSI-C quoted string (`$'…'`) after its opening quote, up to its closing one, with its escapes
/// (`\'`, `\x68`, `\150`, `\u0068`, `\n`, `\cA`, …) decoded as bash decodes them. Reads from where `r` is, leaving it
/// after what was read.
fn ansi_c_quoted(r: &mut Reader<'_>) -> String {
    let mut out = String::new();
    while let Some(c) = r.next() {
        if c == '\'' {
            break;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = r.next() else { break };
        let number = |r: &mut Reader<'_>, radix: u32, max: usize, start: Option<u64>| {
            let mut n = start;
            for _ in 0..max {
                let Some(d) = r.peek().and_then(|c| c.to_digit(radix)) else {
                    break;
                };
                r.next();
                n = Some(n.unwrap_or(0) * u64::from(radix) + u64::from(d));
            }
            n
        };
        let code: Option<u64> = if let Some(simple) = simple_escape(e) {
            Some(u64::from(simple))
        } else {
            match e {
                'x' => number(r, 16, 2, None),
                'u' => number(r, 16, 4, None),
                'U' => number(r, 16, 8, None),
                // `\cx`: its letter in upper case (a to z), anything else as it is, as a control character.
                'c' => r.next().map(|x| {
                    u64::from(u32::from(if x.is_ascii_lowercase() {
                        x.to_ascii_uppercase()
                    } else {
                        x
                    })) & 0x1f
                }),
                '0'..='7' => number(r, 8, 2, e.to_digit(8).map(u64::from)),
                _ => None,
            }
        };
        match code {
            // Not a char (a surrogate, or past U+10FFFF): the replacement character.
            Some(code) => out.push(
                u32::try_from(code)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{FFFD}'),
            ),
            // Not an escape (`\q`, `\x` without digits): the backslash stays.
            None => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    // A NUL ends the string's text (bash's strings are C strings), though not its quotes.
    if let Some(nul) = out.find('\0') {
        out.truncate(nul);
    }
    out
}

/// Commands that run the command after them (with their options).
const WRAPPERS: &[&str] = &[
    "sudo", "env", "builtin", "time", "nice", "nohup", "command", "exec", "timeout", "xargs",
    "stdbuf",
];

/// A wrapper's options that take a value (`env -u NAME`, `timeout -s TERM`): its short ones, by letter, and its long
/// ones.
fn value_options(wrapper: &str) -> (&'static str, &'static [&'static str]) {
    match wrapper {
        "sudo" => (
            "ugCDhprtTU",
            &[
                "--user",
                "--group",
                "--close-from",
                "--chdir",
                "--host",
                "--prompt",
                "--role",
                "--type",
                "--command-timeout",
                "--other-user",
            ],
        ),
        "env" => ("uCS", &["--unset", "--chdir", "--split-string"]),
        "time" => ("fo", &["--format", "--output"]),
        "nice" => ("n", &["--adjustment"]),
        "exec" => ("a", &[]),
        "timeout" => ("sk", &["--signal", "--kill-after"]),
        "xargs" => (
            "adEILnPs",
            &[
                "--arg-file",
                "--delimiter",
                "--max-args",
                "--max-procs",
                "--max-chars",
                "--max-lines",
                "--process-slot-var",
            ],
        ),
        "stdbuf" => ("ioe", &["--input", "--output", "--error"]),
        _ => ("", &[]),
    }
}

/// A wrapper's option at `words[i]` (`-u`, `-Eu`, `-uroot`, `--user`, `--user=root`): how many words it takes up (two
/// when its value is the next word), and the option taking a value, with that value, if one does. In a cluster of
/// short options, the first one taking a value takes the rest of the word, or the next word if it's last.
fn wrapper_option(wrapper: &str, words: &[String], i: usize) -> (usize, Option<(String, String)>) {
    let word = words.get(i).map(String::as_str).unwrap_or("");
    let following = words.get(i + 1);
    let (short, long) = value_options(wrapper);
    if word.starts_with("--") {
        if let Some(eq) = word.find('=') {
            let name = &word[..eq];
            return if long.contains(&name) {
                (1, Some((name.to_owned(), word[eq + 1..].to_owned())))
            } else {
                (1, None)
            };
        }
        if long.contains(&word) {
            return (2, following.map(|f| (word.to_owned(), f.clone())));
        }
        return (1, None);
    }
    let cluster = word.get(1..).unwrap_or("");
    for (at, c) in cluster.char_indices() {
        if short.contains(c) {
            let rest = &cluster[at + c.len_utf8()..];
            let option = format!("-{c}");
            return if rest.is_empty() {
                (2, following.map(|f| (option, f.clone())))
            } else {
                (1, Some((option, rest.to_owned())))
            };
        }
    }
    (1, None)
}

/// Git subcommands that change a repository's files or history, or a remote's.
const GIT_CHANGES: &[&str] = &[
    "commit",
    "push",
    "apply",
    "am",
    "cherry-pick",
    "merge",
    "rebase",
    "revert",
    "mv",
    "rm",
];

/// Whether a shell command changes code: a commit, a push, a new pull request, or a write (in-place edits, redirects,
/// copies and the like) anywhere but a scratch place such as /tmp.
pub fn command_changes_code(command: &str) -> bool {
    changes_code(command, 0)
}

/// `command_changes_code`, `depth` limiting how deep `bash -c '...'` is followed.
fn changes_code(command: &str, depth: usize) -> bool {
    let tokens = tokenize(command);
    let mut words: Vec<String> = Vec::new();
    let mut heredocs: Vec<String> = Vec::new();
    let mut k = 0;
    loop {
        let t = tokens.get(k);
        k += 1;
        match t {
            Some(Token::Word(w)) => words.push(w.clone()),
            Some(Token::HereDoc(body)) => heredocs.push(body.clone()),
            Some(Token::Output) => {
                let target = tokens.get(k);
                k += 1;
                if let Some(Token::Word(w)) = target
                    && !scratch(w)
                {
                    return true;
                }
            }
            Some(Token::Input) => {
                if let Some(Token::Word(_)) = tokens.get(k) {
                    k += 1;
                }
            }
            // Control, or the end.
            _ => {
                if simple_command_changes_code(&words, &heredocs, depth) {
                    return true;
                }
                words.clear();
                heredocs.clear();
                if k >= tokens.len() {
                    return false;
                }
            }
        }
    }
}

/// Whether a shell command runs `program` (by name, wherever it's installed) in any of its simple commands, including
/// command substitutions (`$(…)` and backticks, quoted or not), after reserved words (`if`, `!`, `do`, …) and wrappers
/// such as `env`, and in scripts given to a shell.
pub fn runs_program(command: &str, program: &str) -> bool {
    runs(command, program, 0)
}

/// Reserved words that can come before a simple command's program.
const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "while", "until", "do", "!", "{",
];

fn runs(command: &str, program: &str, depth: usize) -> bool {
    let found = substitutions(command);
    // A substitution that never ends is a syntax error to bash, but one it may read differently (where its end is hard
    // to tell): it doesn't pass.
    if found.unclosed
        || (depth < 3
            && found
                .bodies
                .iter()
                .any(|body| runs(body, program, depth + 1)))
    {
        return true;
    }
    let tokens = tokenize(command);
    let mut words: Vec<String> = Vec::new();
    let mut heredocs: Vec<String> = Vec::new();
    let mut k = 0;
    loop {
        let t = tokens.get(k);
        k += 1;
        match t {
            Some(Token::Word(w)) => words.push(w.clone()),
            Some(Token::HereDoc(body)) => heredocs.push(body.clone()),
            Some(Token::Output | Token::Input) => {
                if let Some(Token::Word(_)) = tokens.get(k) {
                    k += 1;
                }
            }
            _ => {
                let mut split: Vec<String> = Vec::new();
                let i = command_index(&words, &mut split);
                if depth < 3 && split.iter().any(|script| runs(script, program, depth + 1)) {
                    return true;
                }
                let name = words.get(i).map(|w| basename(w));
                let args = words.get(i + 1..).unwrap_or(&[]);
                let ran = match name {
                    Some(name) if name == program => true,
                    Some("bash" | "sh" | "zsh") if depth < 3 => shell_scripts(args, &heredocs)
                        .iter()
                        .any(|script| runs(script, program, depth + 1)),
                    // `eval` runs its arguments, joined, as a script.
                    Some("eval") if depth < 3 => runs(&args.join(" "), program, depth + 1),
                    _ => false,
                };
                if ran {
                    return true;
                }
                words.clear();
                heredocs.clear();
                if k >= tokens.len() {
                    return false;
                }
            }
        }
    }
}

/// What `substitutions` finds: the commands in them, and whether one never ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub bodies: Vec<String>,
    pub unclosed: bool,
}

/// The commands in a shell command's substitutions, `$(…)` and `` `…` ``, where bash expands them: outside single
/// quotes (double quotes don't stop them) and comments, and in here-documents whose delimiter isn't quoted. A
/// substitution's own text is read the same way, so its end is the `)` bash would end it at, not one in quotes, a
/// comment or a here-document.
pub fn substitutions(command: &str) -> Found {
    let chars: Vec<char> = command.chars().collect();
    let mut out = Found::default();
    scan_substitutions(&chars, &mut 0, Scan::Script, 0, &mut out);
    out
}

/// What `scan_substitutions` reads: `Script` is shell code, to its end; `Substitution` the inside of a `$(`, up to the
/// `)` that closes it; `HereDoc` an expanded here-document's body, where quotes and `#` are only text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    Script,
    Substitution,
    HereDoc,
}

/// Reserved words and prefixes after which a command can start.
const PREFIXES: &[&str] = &[
    "if", "then", "else", "elif", "while", "until", "do", "!", "{", "time", "coproc",
];

/// How deep substitutions are read. `runs` reads each one's body again, so the time grows with the cube of the depth:
/// a hundred took seconds, and a hook that overflows its stack or runs out of time lets the call through.
const MOST_NESTED: usize = 32;

/// Whether `c` ends a word: whitespace or an operator's character.
fn separator(c: Option<char>) -> bool {
    c.is_some_and(|c| is_ws(c) || ";&|()<>".contains(c))
}

/// Read `chars` from `*pos`, adding the substitutions found to `out`, and leave `*pos` after what was read (after the
/// closing `)` for a `Substitution`). `nested` is how many substitutions and here-documents it is in: past
/// [`MOST_NESTED`] the rest isn't read, and counts as unclosed.
fn scan_substitutions(chars: &[char], pos: &mut usize, scan: Scan, nested: usize, out: &mut Found) {
    if nested > MOST_NESTED {
        out.unclosed = true;
        *pos = chars.len();
        return;
    }
    let mut double = false;
    // Parentheses opened inside a substitution (subshells, `$((…))`), which its `)` isn't.
    let mut depth = 0usize;
    // Whether the next character starts a word (where `#` starts a comment).
    let mut word_start = true;
    // Here-documents started on the current line: their delimiter, whether their body is expanded (the delimiter
    // isn't quoted), and whether their lines' leading tabs are stripped.
    let mut heredocs: Vec<(String, bool, bool)> = Vec::new();
    // The word being read, unquoted (quotes make it no keyword), and whether it's where a command starts, to follow
    // `case … in … esac`: for each case open, whether its `in` has come; and whether a pattern is being read, whose
    // `)` doesn't close anything.
    let mut word = String::new();
    let mut at_command = true;
    let mut cases: Vec<bool> = Vec::new();
    let mut pattern = false;
    // Whether the word being read is a pattern's first (where `esac` is the keyword, not after `|`), and whether the
    // last word was `time` (whose options a command can follow too).
    let mut pattern_first = false;
    let mut after_time = false;
    // As the Rust server's: the position moves on even past the end.
    let next = |pos: &mut usize| {
        let c = chars.get(*pos).copied();
        *pos += 1;
        c
    };
    let at = |k: usize| chars.get(k).copied();
    while let Some(c) = next(pos) {
        let mut starts_word = false;
        if !double && separator(Some(c)) {
            let w = std::mem::take(&mut word);
            if w == "case" && at_command && !pattern {
                cases.push(false);
            } else if w == "in" && cases.last() == Some(&false) {
                cases.pop();
                cases.push(true);
                pattern = true;
                pattern_first = true;
            } else if w == "esac"
                && !cases.is_empty()
                && (if pattern { pattern_first } else { at_command })
            {
                // As an argument, or a pattern's after `|`, it's just a word.
                cases.pop();
                pattern = false;
            }
            if !w.is_empty() {
                // A command can follow a reserved word or prefix only where that word started one: as an argument
                // (`echo do`), it's just a word.
                let prefix = PREFIXES.contains(&w.as_str());
                let time_option = after_time && w.starts_with('-');
                after_time = at_command && (w == "time" || time_option);
                at_command = at_command && (prefix || time_option);
                pattern_first = false;
            }
            // In a pattern, `|` separates its alternatives.
            if c == '\n' || ";&()".contains(c) || (c == '|' && !pattern) {
                at_command = true;
            }
        }
        if c == '\\' {
            word.push(c);
            *pos += 1;
        } else if c == '$' && at(*pos) == Some('$') {
            // `$$` is a variable, not the start of `$(` or `$'`.
            word.push_str("$$");
            *pos += 1;
        } else if c == '$' && at(*pos) == Some('(') {
            word.push(c);
            *pos += 1;
            let start = *pos;
            scan_substitutions(chars, pos, Scan::Substitution, nested + 1, out);
            let end = pos.saturating_sub(1).max(start).min(chars.len());
            let body: String = chars[start.min(end)..end].iter().collect();
            // `case` syntax is the easiest to misread where a substitution ends, so with what may be one in it (`case`
            // and `esac`), the rest of the command is read as part of it too.
            let words: Vec<&str> = body
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .collect();
            if words.contains(&"case") && words.contains(&"esac") {
                out.bodies
                    .push(chars[start.min(chars.len())..].iter().collect());
            }
            out.bodies.push(body);
        } else if c == '`' {
            word.push(c);
            let mut body = String::new();
            let mut closed = false;
            while let Some(d) = next(pos) {
                if d == '`' {
                    closed = true;
                    break;
                }
                if d == '\\' {
                    if let Some(e) = next(pos) {
                        body.push(e);
                    }
                } else {
                    body.push(d);
                }
            }
            out.unclosed |= !closed;
            out.bodies.push(body);
        } else if scan == Scan::HereDoc {
            // Quotes, comments and the rest are only text in a here-document.
        } else if c == '$' && !double && at(*pos) == Some('\'') {
            // `$'…'` may have escaped quotes (`\'`) in it.
            word.push_str("$'");
            *pos += 1;
            ansi_c_at(chars, pos);
        } else if c == '\'' && !double {
            word.push(c);
            while next(pos).is_some_and(|d| d != '\'') {
                // Skipped: single quotes hold no substitutions.
            }
        } else if c == '"' {
            word.push(c);
            double = !double;
        } else if c == '#' && !double && word_start {
            while at(*pos).is_some_and(|n| n != '\n') {
                *pos += 1;
            }
        } else if c == '(' && !double && scan == Scan::Substitution {
            // A pattern may start with `(` too.
            if !pattern {
                depth += 1;
            }
            starts_word = true;
        } else if c == ')' && !double && scan == Scan::Substitution {
            if pattern {
                pattern = false;
            } else if depth == 0 {
                return;
            } else {
                depth -= 1;
            }
            starts_word = true;
        } else if c == '<' && !double && at(*pos) == Some('<') {
            *pos += 1;
            // `<<<` is a here-string, a word like any other.
            if at(*pos) == Some('<') {
                *pos += 1;
            } else {
                let strip_tabs = at(*pos) == Some('-');
                if strip_tabs {
                    *pos += 1;
                }
                while matches!(at(*pos), Some(' ' | '\t')) {
                    *pos += 1;
                }
                // The delimiter is a word, quotes removed: quoted, it may have spaces in it.
                let mut delimiter = String::new();
                let mut quoted = false;
                while let Some(n) = at(*pos).filter(|&n| !separator(Some(n))) {
                    *pos += 1;
                    if n == '$' && at(*pos) == Some('\'') {
                        quoted = true;
                        *pos += 1;
                        delimiter.push_str(&ansi_c_at(chars, pos));
                    } else if n == '$' && at(*pos) == Some('"') {
                        // `$"…"` is quoted like `"…"`.
                    } else if n == '\'' {
                        quoted = true;
                        while let Some(d) = next(pos).filter(|&d| d != '\'') {
                            delimiter.push(d);
                        }
                    } else if n == '"' {
                        quoted = true;
                        while let Some(d) = next(pos).filter(|&d| d != '"') {
                            if d == '\\' {
                                if let Some(e) = next(pos) {
                                    delimiter.push(e);
                                }
                            } else {
                                delimiter.push(d);
                            }
                        }
                    } else if n == '\\' {
                        quoted = true;
                        if let Some(e) = next(pos) {
                            delimiter.push(e);
                        }
                    } else {
                        delimiter.push(n);
                    }
                }
                heredocs.push((delimiter, !quoted, strip_tabs));
            }
        } else if c == '\n' && !double {
            // The bodies of the line's here-documents follow it, each up to its delimiter.
            for (delimiter, expanded, strip_tabs) in std::mem::take(&mut heredocs) {
                let mut body: Vec<char> = Vec::new();
                while *pos < chars.len() {
                    let end = chars[*pos..]
                        .iter()
                        .position(|&x| x == '\n')
                        .map_or(chars.len(), |e| *pos + e);
                    let line: String = chars[*pos..end].iter().collect();
                    *pos = end + 1;
                    let compared = if strip_tabs {
                        line.trim_start_matches('\t')
                    } else {
                        &line
                    };
                    if compared == delimiter {
                        break;
                    }
                    body.extend(line.chars());
                    body.push('\n');
                }
                if expanded {
                    scan_substitutions(&body, &mut 0, Scan::HereDoc, nested + 1, out);
                }
            }
            starts_word = true;
        } else if !double && (is_ws(c) || ";&|".contains(c)) {
            // `;;`, `;&` and `;;&` end a case's command list: a pattern comes next.
            if c == ';' && matches!(at(*pos), Some(';' | '&')) && cases.last() == Some(&true) {
                pattern = true;
                pattern_first = true;
            }
            starts_word = true;
        } else if !double {
            word.push(c);
        }
        word_start = starts_word;
    }
    // The input ended before the substitution's `)`.
    if scan == Scan::Substitution {
        out.unclosed = true;
    }
}

/// `ansi_c_quoted` on `chars` from `*pos`, leaving `*pos` after the closing quote.
fn ansi_c_at(chars: &[char], pos: &mut usize) -> String {
    let mut r = Reader {
        cs: chars,
        i: (*pos).min(chars.len()),
    };
    let text = ansi_c_quoted(&mut r);
    *pos = r.i;
    text
}

/// Where the program is in a simple command's words as bash runs them: after reserved words, pipeline prefixes
/// (`time [-p]`, `!`, `coproc`), variable assignments and wrappers, in any order (`time ! gh`, `env X=1 gh`). See
/// `program_index` for `split`.
fn command_index(words: &[String], split: &mut Vec<String>) -> usize {
    let mut i = 0;
    loop {
        let before = i;
        while let Some(w) = words.get(i) {
            if RESERVED.contains(&w.as_str()) || w == "coproc" {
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
        i += program_index(&words[i.min(words.len())..], split);
        if i == before {
            return i;
        }
    }
}

/// Where the program is in a simple command's words: after variable assignments and wrappers such as `timeout 900`.
/// The commands `env -S` is given to split are added to `split`.
fn program_index(words: &[String], split: &mut Vec<String>) -> usize {
    let mut i = 0;
    while let Some(w) = words.get(i) {
        let assignment = w.find('=').is_some_and(|eq| {
            eq > 0
                && w[..eq]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let wrapper = basename(w);
        if assignment {
            i += 1;
        } else if WRAPPERS.contains(&wrapper) {
            i += 1;
            // Its options (and their values), and the durations, priorities and assignments some take.
            while let Some(o) = words.get(i) {
                if o == "--" {
                    i += 1;
                    break;
                } else if o.starts_with('-') && o.len() > 1 {
                    let (taken, value) = wrapper_option(wrapper, words, i);
                    if wrapper == "env"
                        && let Some((option, command)) = value
                        && (option == "-S" || option == "--split-string")
                    {
                        split.push(format!("env {command}"));
                    }
                    // An option missing its value (`env -u`) takes up what's left.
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

/// Whether one simple command (its words, without redirects, and the here-documents it's given) changes code. A
/// here-document is only read as a script when it's given to a shell.
fn simple_command_changes_code(words: &[String], heredocs: &[String], depth: usize) -> bool {
    let i = program_index(words, &mut Vec::new());
    let Some(at) = words.get(i) else { return false };
    let args = &words[i + 1..];
    let mut operands = args.iter().filter(|a| !a.starts_with('-'));
    match basename(at) {
        "git" => GIT_CHANGES.contains(&git_subcommand(args)),
        "gh" => {
            args.first().is_some_and(|a| a == "pr") && args.get(1).is_some_and(|a| a == "create")
        }
        "sed" | "perl" => args.iter().any(|a| {
            a.starts_with("--in-place")
                || (a.starts_with('-') && !a.starts_with("--") && in_place_flag(a))
        }),
        "patch" => true,
        "tee" | "touch" | "rm" | "rmdir" | "mkdir" | "truncate" => operands.any(|a| !scratch(a)),
        "cp" | "mv" | "install" | "ln" | "rsync" => {
            operands.next_back().is_some_and(|last| !scratch(last))
        }
        "bash" | "sh" | "zsh" => {
            depth < 3
                && shell_scripts(args, heredocs)
                    .iter()
                    .any(|script| changes_code(script, depth + 1))
        }
        _ => false,
    }
}

/// The scripts a shell runs, given its arguments and here-documents: its `-c` script, or else what it reads from a
/// here-document.
fn shell_scripts(args: &[String], heredocs: &[String]) -> Vec<String> {
    match args
        .iter()
        .position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))
    {
        None => heredocs.to_vec(),
        Some(p) => args.get(p + 1).cloned().into_iter().collect(),
    }
}

/// Whether a short-option cluster for sed or perl edits in place: `-i`, `-i.bak`, `-pi`, `-Ei`.
fn in_place_flag(arg: &str) -> bool {
    arg[1..]
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .any(|c| c == 'i')
}

fn basename(word: &str) -> &str {
    word.rfind('/').map_or(word, |k| &word[k + 1..])
}

/// Whether a path is a scratch place whose writes aren't code changes.
fn scratch(path: &str) -> bool {
    ["/dev/", "/tmp/", "/var/tmp/", "$TMPDIR", "${TMPDIR"]
        .iter()
        .any(|p| path.starts_with(p))
        || path == "/tmp"
}

/// The subcommand in a git command's arguments, after its options (such as `-C <dir>`).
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

// huntaway's git/changes/tests.test.ts (the Rust server's git/changes/tests.rs): the commands are its, in the same
// order (packages/shared's shell.test.ts). Its tool-call cases go with `changesCode`, the git area's.
#[cfg(test)]
mod tests {
    use super::*;

    const YES: &[&str] = &[
        "gh pr view",
        "a && gh x",
        "x | gh y",
        "env -i B=1 gh",
        "sudo -E /opt/bin/gh",
        "`gh pr list`",
        "(gh x)",
        "sh <<EOF\ngh pr view\nEOF\n",
        "echo \"$(gh pr view 3)\"",
        "echo `gh pr view 3`",
        "echo \"x `gh pr view 3` y\"",
        "echo $(echo $(gh api user))",
        "if gh pr view 3; then echo yes; fi",
        "if ! gh auth status; then exit 1; fi",
        "while true; do gh run list; done",
        "for p in 1 2; do gh pr view $p; done",
        "{ gh pr view; }",
        "x=$(gh pr view --json url)",
        "env -u GH_TOKEN gh api user",
        "timeout -s TERM 30 gh api user",
        "timeout --signal TERM -k 5 30 gh api user",
        "sudo -u ivan gh pr view",
        "sudo -Eu ivan -- gh pr view",
        "xargs -I {} gh pr view {}",
        "nice -n 5 gh pr list",
        "cat <<EOF\nsee $(gh pr view 3)\nEOF\n",
        "cat <<-EOF\n\t`gh pr view 3`\n\tEOF\n",
        "# list them\necho \"$(gh pr list)\"",
        "sudo -uroot gh api user",
        "sudo -u 用户 gh api user",
        "sudo -u用户 gh api user",
        "env -S 'gh api user'",
        "env -S'gh api user'",
        "env --split-string='-i gh api user'",
        "env -C/tmp/项目 gh api user",
        "echo \"$(printf ')'; gh api user)\"",
        "echo \"$(echo \")\"; gh api user)\"",
        "cat <<'END DOC'\nliteral\nEND DOC\necho \"$(gh api user)\"",
        "cat <<\"END DOC\"\nliteral $(x)\nEND DOC\ngh pr view",
        "echo \"$(echo ok # )\ngh api user)\"",
        "echo \"$(cat <<'EOF'\n)\nEOF\ngh api user)\"",
        "echo \"$( (echo a) ; gh api user)\"",
        "echo \"$(echo $((1 + 2)); gh api user)\"",
        "echo \"$(echo \"$(gh api user)\")\"",
        "echo \"$(case x in x) gh api user;; esac)\"",
        "echo \"$(case x in y) echo esac;; x) gh api user;; esac)\"",
        "echo \"$(case x in x) echo esac;;& *) gh api user;; esac)\"",
        "echo \"$(case x in x|esac) gh api user;; esac)\"",
        "echo \"$(time case x in x) gh api user;; esac)\"",
        "echo \"$(time -p case x in x) echo ok;; esac; gh api user)\"",
        "echo \"$(coproc case x in x) echo ok;; esac; gh api user)\"",
        "echo \"$(echo time case x in x) ' $(gh api user) '\"",
        "echo \"$(echo do case x in x) ' $(gh api user) '\"",
        "echo \"$(echo ! case x in x) ' $(gh api user) '\"",
        "echo \"$(echo if case x in x) ' $(gh api user) '\"",
        "coproc gh api user",
        "time ! gh api user",
        "time -p ! gh api user",
        "! time gh api user",
        "echo \"$(time ! gh api user)\"",
        "echo \"$(echo x\"",
        "echo `echo x",
        "echo \"$(case x in x) echo ok;; esac; gh api user)\"",
        "echo \"$(case x in (x|y) echo ok;; *) echo no;; esac; gh api user)\"",
        "echo \"$(case $(echo x) in\n  x) echo \"$(case y in y) echo;; esac)\" ;;\nesac; gh api user)\"",
        "env -u; gh api user",
        "timeout --signal; gh api user",
        "sudo -u; gh api user",
        "echo $'it\\'s fine'; gh api user",
        "echo $'it\\'s fine' \"$(gh api user)\"",
        "$'gh' api user",
        "$'g\\x68' api user",
        "$'\\147\\150' api user",
        "$'\\u0067h' api user",
        "$'gh\\0junk' api user",
        "$\"gh\" api user",
        "cat <<$'EOF'\nx\nEOF\ngh api user",
        "cat <<$\"EOF\"\nx\nEOF\ngh api user",
        "echo \"$(echo $'a\\')' ; gh api user)\"",
        "builtin command gh api user",
        "builtin exec gh api user",
        "eval gh api user",
        "eval 'gh api user'",
        "eval \"echo x; gh api user\"",
    ];

    const NO: &[&str] = &[
        "ghq get",
        "echo gh",
        "git log --grep gh",
        "cat <<EOF\ngh pr view\nEOF\n",
        "# gh pr view",
        "'echo gh'",
        "echo 'run $(gh pr view) later'",
        "echo \"gh pr view\"",
        "if test -f gh; then echo gh; fi",
        "echo $((1 + 2))",
        "# `gh pr view 3`\necho ok",
        "echo ok # $(gh pr view 3)",
        "cat <<'EOF'\nUse `gh pr view 3` to inspect the PR.\nEOF\n",
        "cat <<\"EOF\" > notes.md\nRun $(gh pr view) later\nEOF\necho done",
        "cat <<\\EOF\n`gh x`\nEOF\n",
        "cat <<'EOF'\nit's $(gh pr view)\nEOF\n",
        "echo a#b",
        "timeout -s TERM 30 cargo test gh",
        "env -C/tmp/项目 pwd",
        "sudo -u 用户 ls gh",
        "env -S 'echo gh'",
        "cat <<'END DOC'\nsee $(gh pr view)\nEND DOC\necho done",
        "echo \"$(echo ok # gh api user\n)\"",
        "echo \"$(cat <<'EOF'\n$(gh api user)\nEOF\n)\"",
        "echo \"$(case x in x) echo gh;; esac)\" 'gh api user'",
        "echo \"$(echo case in x) gh\"",
        "env -u; echo gh",
        "echo $'it\\'s gh api user'",
        "echo $'$(gh api user)'",
        "echo $'`gh api user`'",
        "$'g\\x68x' api user",
        "echo $$'$(gh api user)'",
        "builtin echo gh",
        "eval echo gh",
    ];

    fn bash(command: &str) -> bool {
        command_changes_code(command)
    }

    fn words(c: &str) -> Vec<String> {
        tokenize(c)
            .into_iter()
            .filter_map(|t| match t {
                Token::Word(w) => Some(w),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn substitutions_end_where_bash_ends_them() {
        // Each `$(…)` as bash reads it, whatever the rest of the command would make of it.
        let cases = [
            (
                "echo \"$(case x in y) echo esac;; x) gh;; esac) tail\"",
                "case x in y) echo esac;; x) gh;; esac",
            ),
            (
                "echo \"$(case x in x|esac) gh;; esac)\"",
                "case x in x|esac) gh;; esac",
            ),
            (
                "echo \"$(time -p case x in x) a;; esac; b)\"",
                "time -p case x in x) a;; esac; b",
            ),
            (
                "echo \"$(case x in (x) a;; esac) $(b)\"",
                "case x in (x) a;; esac",
            ),
            ("echo \"$(echo case in x) $(b)\"", "echo case in x"),
            (
                "echo \"$(echo time case x in x) ' $(b) '\"",
                "echo time case x in x",
            ),
            (
                "echo \"$(echo do case x in x) $(b)\"",
                "echo do case x in x",
            ),
        ];
        for (command, body) in cases {
            let found = substitutions(command);
            assert!(
                !found.unclosed && found.bodies.iter().any(|b| b == body),
                "{command}: {found:?}"
            );
        }
    }

    #[test]
    fn turns_away_substitutions_nested_deeper_than_it_reads() {
        let nested = |n: usize, end: &str| format!("ls\n: {}true{end}", "$(".repeat(n));
        let deep = MOST_NESTED;
        assert!(!runs_program(&nested(deep, &")".repeat(deep)), "gh"));
        assert!(runs_program(&nested(deep + 1, &")".repeat(deep + 1)), "gh"));
        // Neither overflows the stack nor takes long, closed or not.
        assert!(runs_program(&nested(100_000, ""), "gh"));
        assert!(runs_program(&nested(100_000, &")".repeat(100_000)), "gh"));
    }

    #[test]
    fn finds_the_programs_a_command_runs() {
        for c in YES {
            assert!(runs_program(c, "gh"), "{c}");
        }
        for c in NO {
            assert!(!runs_program(c, "gh"), "{c}");
        }
    }

    #[test]
    fn commits_pushes_and_new_pull_requests_change_code() {
        // Wrappers' option values can be any text (this used to panic).
        assert!(!bash("env -C/tmp/项目 pwd") && !bash("sudo -u用户 ls"));
        assert!(bash("env -C/tmp/项目 git commit -am fix"));
        assert!(bash(
            "cd ../deploy && git add -A && git commit -m 'Pin images'"
        ));
        assert!(bash("git -C /src/deploy push -u origin x"));
        assert!(bash("git -C '/src/deploy repo' commit -am fix"));
        assert!(bash("git -c user.name='Huntaway' commit -am fix"));
        assert!(bash(
            "git -c \"user.name=Huntaway\" -C /src/x commit -am fix"
        ));
        assert!(bash("timeout 60 git push"));
        assert!(bash("gh pr create --fill"));
        assert!(bash("bash -lc 'cd /src/x && git commit -am fix'"));
        assert!(!bash("git status && git log --oneline -5"));
        assert!(!bash("git log --grep 'git commit'"));
        assert!(!bash("gh pr view 4 --json url"));
        assert!(!bash("echo 'git commit' # git push"));
        // A command that failed may have written first: the git area's `changesCode` asks about it all the same.
        assert!(bash("sed -i 's/old/new/' /src/deploy/src/main.rs && false"));
    }

    #[test]
    fn shell_writes_change_code_except_to_scratch_places() {
        for (command, changes) in [
            ("sed -i 's/old/new/' /src/deploy/src/main.rs", true),
            ("sed -Ei.bak 's/a/b/' x.rs", true),
            ("perl -pi -e 's/a/b/' x.rs", true),
            ("echo hi > /src/deploy/README.md", true),
            ("cat >> notes.md <<'EOF'\nhi\nEOF", true),
            ("printf x | tee src/a.rs", true),
            ("patch -p1 < fix.diff", true),
            ("cp /tmp/a.rs /src/deploy/a.rs", true),
            ("sed -n '1,20p' src/main.rs", false),
            (
                "timeout 900 cargo test > /tmp/test.log 2>&1; tail -30 /tmp/test.log",
                false,
            ),
            ("ls 2>/dev/null || echo none >&2", false),
            ("grep -rn 'a > b' src", false),
            ("cp a.rs /tmp/a.rs && rm -rf /tmp/x", false),
            ("cargo build &>/dev/null", false),
        ] {
            assert_eq!(bash(command), changes, "{command}");
        }
    }

    #[test]
    fn here_documents_are_data_unless_given_to_a_shell() {
        for (command, changes) in [
            (
                "cat <<'EOF'\ngit commit -am x\nrm -rf src\na > b\nEOF",
                false,
            ),
            (
                "gh pr comment 4 --body-file - <<-EOF\n\tgit push\n\tEOF\necho done",
                false,
            ),
            ("cat <<EOF\ngit commit\nEOF\ngit push", true),
            ("cat > /src/deploy/a.yml <<'EOF'\nkey: value\nEOF", true),
            ("bash <<'EOF'\ncd /src/deploy\ngit commit -am x\nEOF", true),
            ("git log --format=%s <<< 'git commit'", false),
        ] {
            assert_eq!(bash(command), changes, "{command}");
        }
    }

    #[test]
    fn quotes_and_escapes_are_removed() {
        assert_eq!(
            words(r#"a 'b c' "d \"e\"" f\ g ''"#),
            ["a", "b c", "d \"e\"", "f g", ""]
        );
        assert_eq!(
            tokenize("a&&b 2>x"),
            [
                Token::Word("a".into()),
                Token::Control,
                Token::Word("b".into()),
                Token::Output,
                Token::Word("x".into())
            ]
        );
    }
}
