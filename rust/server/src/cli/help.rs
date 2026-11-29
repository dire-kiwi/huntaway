//! effect/cli's help and error output (`CliOutput.defaultFormatter`): the help on stdout, `ERROR` and the message on
//! stderr, coloured only on a terminal without `NO_COLOR`, as `Ansi.detectColors` decides.

use std::io::IsTerminal;

use super::parse::{CliError, CommandSpec, FlagSpec, Ty, global_flags};

struct Colors {
    on: bool,
}

impl Colors {
    fn wrap(&self, code: &str, text: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
    fn bold(&self, t: &str) -> String {
        self.wrap("1", t)
    }
    fn dim(&self, t: &str) -> String {
        self.wrap("2", t)
    }
    fn cyan(&self, t: &str) -> String {
        self.wrap("36", t)
    }
    fn green(&self, t: &str) -> String {
        self.wrap("32", t)
    }
}

/// Whether stdout gets colours.
pub fn colors() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

fn strip(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            for d in chars.by_ref() {
                if d == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn width(text: &str) -> usize {
    strip(text).chars().count()
}

fn table(rows: &[(String, String)], cap: Option<usize>) -> String {
    let max = rows.iter().map(|(l, _)| width(l)).max().unwrap_or(0) + 4;
    let col = cap.map_or(max, |c| max.min(c));
    rows.iter()
        .map(|(left, right)| {
            let w = col.max(width(left) + 1);
            format!("  {left}{}{right}", " ".repeat(w - width(left)))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn flag_rows(flags: &[FlagSpec], c: &Colors) -> Vec<(String, String)> {
    flags
        .iter()
        .map(|f| {
            let mut names = vec![c.green(&format!("--{}", f.name))];
            if let Some(a) = f.alias {
                names.push(c.green(&format!("-{a}")));
            }
            let ty = match (f.metavar, f.ty) {
                (Some(m), _) => format!(" {}", c.dim(m)),
                (None, Ty::Bool) => String::new(),
                (None, t) => format!(" {}", c.dim(t.name())),
            };
            (
                format!("{}{ty}", names.join(", ")),
                f.description.to_owned(),
            )
        })
        .collect()
}

/// The help of `command`, the one `path` names (the root's name first).
pub fn help(command: &CommandSpec, path: &[String], color: bool) -> String {
    let c = Colors { on: color };
    let mut s: Vec<String> = vec![];
    if !command.description.is_empty() {
        s.push(c.bold("DESCRIPTION"));
        s.push(format!("  {}", command.description));
        s.push(String::new());
    }
    let mut usage = path.join(" ");
    if command.subcommands.iter().any(|x| !x.unlisted) {
        usage.push_str(" <subcommand>");
    }
    usage.push_str(" [flags]");
    for a in &command.args {
        usage.push_str(&if a.optional {
            format!(" [<{}>]", a.name)
        } else {
            format!(" <{}>", a.name)
        });
    }
    s.push(c.bold("USAGE"));
    s.push(format!("  {}", c.cyan(&usage)));
    s.push(String::new());
    if !command.args.is_empty() {
        s.push(c.bold("ARGUMENTS"));
        let rows: Vec<(String, String)> = command
            .args
            .iter()
            .map(|a| {
                (
                    format!("{} {}", c.green(a.name), c.dim("string")),
                    format!(
                        "{}{}",
                        a.description,
                        if a.optional {
                            c.dim(" (optional)")
                        } else {
                            String::new()
                        }
                    ),
                )
            })
            .collect();
        s.push(table(&rows, Some(25)));
        s.push(String::new());
    }
    if !command.flags.is_empty() {
        s.push(c.bold("FLAGS"));
        s.push(table(&flag_rows(&command.flags, &c), None));
        s.push(String::new());
    }
    s.push(c.bold("GLOBAL FLAGS"));
    s.push(table(&flag_rows(&global_flags(), &c), None));
    s.push(String::new());
    let listed: Vec<&CommandSpec> = command.subcommands.iter().filter(|x| !x.unlisted).collect();
    if !listed.is_empty() {
        s.push(c.bold("SUBCOMMANDS"));
        let rows: Vec<(String, String)> = listed
            .iter()
            .map(|x| (c.cyan(x.name), x.description.to_owned()))
            .collect();
        s.push(table(&rows, Some(20)));
    }
    if s.last().is_some_and(String::is_empty) {
        s.pop();
    }
    s.join("\n")
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|ch| match ch as u32 {
            0..=8 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f => format!("\\x{:02x}", ch as u32),
            _ => ch.to_string(),
        })
        .collect()
}

/// What goes on stderr after the help for `errors` (`formatErrors`).
pub fn errors(errors: &[CliError], color: bool) -> String {
    let (bold, red, reset) = if color {
        ("\x1b[1m", "\x1b[31m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    match errors {
        [] => String::new(),
        [one] => format!(
            "\n{bold}{red}ERROR{reset}\n  {}{reset}",
            escape(&one.message())
        ),
        many => {
            let mut tags: Vec<&str> = vec![];
            for e in many {
                if !tags.contains(&e.tag()) {
                    tags.push(e.tag());
                }
            }
            let mut out = vec![format!("\n{bold}{red}ERRORS{reset}")];
            for tag in tags {
                for e in many.iter().filter(|e| e.tag() == tag) {
                    out.push(format!("  {}{reset}", escape(&e.message())));
                }
            }
            out.join("\n")
        }
    }
}

/// `huntaway v0.1.0` (`formatVersion`).
pub fn version(name: &str, version: &str, color: bool) -> String {
    let c = Colors { on: color };
    format!("{} {}{}", c.bold(name), c.dim("v"), c.bold(version))
}
