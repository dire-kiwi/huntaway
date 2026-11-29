//! effect 4.1.4's command-line parser (`effect/cli`: `internal/lexer.ts`, `internal/parser.ts`, `Param.ts`'s values,
//! `CliError.ts`'s messages), as `bin.ts`'s commands meet it, so that `huntaway-rs` takes the same command lines as
//! `huntaway` and refuses the others with the same words and exit code (R9.3). What `bin.ts`'s commands don't use
//! (aliases of their own, variadic arguments, inherited flags) isn't here.

use std::collections::HashMap;

/// A flag's or an argument's value type, as the help names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Str,
    Int,
    Bool,
    /// One of these words (`Flag.choice`).
    Choice(&'static [&'static str]),
}

impl Ty {
    /// The help's type column (`string`, `integer`; booleans have none).
    pub fn name(self) -> &'static str {
        match self {
            Ty::Str => "string",
            Ty::Int => "integer",
            Ty::Bool => "boolean",
            Ty::Choice(_) => "choice",
        }
    }
}

/// A flag of a command (`Flag.String("data-dir").pipe(…)`).
#[derive(Debug, Clone)]
pub struct FlagSpec {
    pub name: &'static str,
    pub alias: Option<&'static str>,
    pub ty: Ty,
    pub description: &'static str,
    /// Its `Flag.withFallbackConfig` variable.
    pub env: Option<&'static str>,
    /// Repeatable (`Flag.atLeast(0)`).
    pub many: bool,
    /// Neither optional nor defaulted: missing is `Missing required flag`.
    pub required: bool,
    /// What the help shows in place of the type (`<bash|zsh|…>`).
    pub metavar: Option<&'static str>,
}

impl FlagSpec {
    pub const fn new(name: &'static str, ty: Ty, description: &'static str) -> FlagSpec {
        FlagSpec {
            name,
            alias: None,
            ty,
            description,
            env: None,
            many: false,
            required: false,
            metavar: None,
        }
    }
    pub const fn env(mut self, var: &'static str) -> FlagSpec {
        self.env = Some(var);
        self
    }
    pub const fn many(mut self) -> FlagSpec {
        self.many = true;
        self
    }
    pub const fn required(mut self) -> FlagSpec {
        self.required = true;
        self
    }
    /// The name `--no-<name>` sets a boolean false with.
    fn negation(&self) -> Option<String> {
        (self.ty == Ty::Bool).then(|| format!("no-{}", self.name))
    }
    /// What a missing value expected.
    fn expected(&self) -> String {
        match self.ty {
            Ty::Choice(words) => words.join(" | "),
            t => t.name().into(),
        }
    }
}

/// A positional argument (`Argument.String("method").pipe(Argument.optional)`).
#[derive(Debug, Clone)]
pub struct ArgSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub optional: bool,
}

/// A command: its flags, arguments and subcommands, in `bin.ts`'s order.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub flags: Vec<FlagSpec>,
    pub args: Vec<ArgSpec>,
    pub subcommands: Vec<CommandSpec>,
    /// Left out of the help and of suggestions (Rust's own: `methods`, `seed`).
    pub unlisted: bool,
}

impl CommandSpec {
    pub fn sub(&self, name: &str) -> Option<&CommandSpec> {
        self.subcommands.iter().find(|c| c.name == name)
    }
}

/// effect/cli's built-in global flags (`GlobalFlag.BuiltIns`), in their order.
pub fn global_flags() -> Vec<FlagSpec> {
    const SHELLS: &[&str] = &["bash", "zsh", "fish", "powershell", "sh", "pwsh"];
    const LEVELS: &[&str] = &[
        "all", "trace", "debug", "info", "warn", "warning", "error", "fatal", "none",
    ];
    vec![
        FlagSpec {
            alias: Some("h"),
            ..FlagSpec::new("help", Ty::Bool, "Show help information")
        },
        FlagSpec {
            alias: Some("v"),
            ..FlagSpec::new("version", Ty::Bool, "Show version information")
        },
        FlagSpec::new("wizard", Ty::Bool, "Start wizard mode for a command"),
        FlagSpec {
            metavar: Some("<bash|zsh|fish|powershell|sh|pwsh>"),
            ..FlagSpec::new(
                "completions",
                Ty::Choice(SHELLS),
                "Print shell completion script (choices: bash, zsh, fish, powershell, sh, pwsh)",
            )
        },
        FlagSpec {
            metavar: Some("<all|trace|debug|info|warn|warning|error|fatal|none>"),
            ..FlagSpec::new(
                "log-level",
                Ty::Choice(LEVELS),
                "Sets the minimum log level (choices: all, trace, debug, info, warn, warning, error, fatal, none)",
            )
        },
    ]
}

/// A refusal of the command line, worded as `CliError`'s `message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    UnrecognizedOption {
        option: String,
        command: Vec<String>,
        suggestions: Vec<String>,
    },
    UnknownSubcommand {
        subcommand: String,
        parent: Vec<String>,
        suggestions: Vec<String>,
    },
    MissingOption(String),
    UnexpectedArgument(Vec<String>),
    InvalidValue {
        option: String,
        value: String,
        expected: String,
        argument: bool,
    },
}

impl CliError {
    /// The error's `_tag`, which `formatErrors` groups by.
    pub fn tag(&self) -> &'static str {
        match self {
            CliError::UnrecognizedOption { .. } => "UnrecognizedOption",
            CliError::UnknownSubcommand { .. } => "UnknownSubcommand",
            CliError::MissingOption(_) => "MissingOption",
            CliError::UnexpectedArgument(_) => "UnexpectedArgument",
            CliError::InvalidValue { .. } => "InvalidValue",
        }
    }

    pub fn message(&self) -> String {
        let suggested = |s: &[String]| {
            if s.is_empty() {
                String::new()
            } else {
                format!("\n\n  Did you mean this?\n    {}", s.join("\n    "))
            }
        };
        match self {
            CliError::UnrecognizedOption {
                option,
                command,
                suggestions,
            } => {
                let base = if command.is_empty() {
                    format!("Unrecognized flag: {option}")
                } else {
                    format!(
                        "Unrecognized flag: {option} in command {}",
                        command.join(" ")
                    )
                };
                base + &suggested(suggestions)
            }
            CliError::UnknownSubcommand {
                subcommand,
                parent,
                suggestions,
            } => format!(
                "Unknown subcommand \"{subcommand}\" for \"{}\"{}",
                parent.join(" "),
                suggested(suggestions)
            ),
            CliError::MissingOption(name) => format!("Missing required flag: --{name}"),
            CliError::UnexpectedArgument(args) => format!(
                "Unexpected positional {}: {}",
                if args.len() == 1 {
                    "argument"
                } else {
                    "arguments"
                },
                args.iter()
                    .map(|a| serde_json::to_string(a).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            CliError::InvalidValue {
                option,
                value,
                expected,
                argument,
            } => {
                let expectation =
                    if expected.starts_with("Expected ") || expected.starts_with("Expected:") {
                        expected.clone()
                    } else {
                        format!("Expected: {expected}")
                    };
                if *argument {
                    format!("Invalid value for argument <{option}>: \"{value}\". {expectation}")
                } else if value.is_empty() {
                    format!("Missing value for flag --{option}. {expectation}")
                } else {
                    format!("Invalid value for flag --{option}: \"{value}\". {expectation}")
                }
            }
        }
    }
}

// ---------- the lexer ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Long {
        name: String,
        raw: String,
        value: Option<String>,
    },
    Short {
        flag: String,
        raw: String,
        value: Option<String>,
    },
    Value(String),
}

impl Token {
    fn flag_name(&self) -> Option<&str> {
        match self {
            Token::Long { name, .. } => Some(name),
            Token::Short { flag, .. } => Some(flag),
            Token::Value(_) => None,
        }
    }
    fn inline(&self) -> Option<&str> {
        match self {
            Token::Long { value, .. } | Token::Short { value, .. } => value.as_deref(),
            Token::Value(_) => None,
        }
    }
    fn raw(&self) -> &str {
        match self {
            Token::Long { raw, .. } | Token::Short { raw, .. } => raw,
            Token::Value(v) => v,
        }
    }
}

/// `-3`, `-3.70`, `-1e5`: a value, not flags.
fn negative_number(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
        Some((int, frac)) => {
            (!int.is_empty()
                && int.bytes().all(|b| b.is_ascii_digit())
                && frac.bytes().all(|b| b.is_ascii_digit()))
                || (int.is_empty() && !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()))
        }
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let digits = e.strip_prefix(['+', '-']).unwrap_or(e);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    mantissa_ok && exponent_ok
}

/// The tokens before `--`, and what follows it as it is.
pub fn lex(argv: &[String]) -> (Vec<Token>, Vec<String>) {
    let (before, after) = match argv.iter().position(|a| a == "--") {
        Some(at) => (&argv[..at], argv[at + 1..].to_vec()),
        None => (argv, vec![]),
    };
    let mut tokens = vec![];
    for arg in before {
        if !arg.starts_with('-') || negative_number(arg) {
            tokens.push(Token::Value(arg.clone()));
        } else if let Some(long) = arg.strip_prefix("--") {
            match long.find('=') {
                Some(0) => tokens.push(Token::Value(arg.clone())),
                Some(at) => tokens.push(Token::Long {
                    name: long[..at].to_owned(),
                    raw: arg.clone(),
                    value: Some(long[at + 1..].to_owned()),
                }),
                None => tokens.push(Token::Long {
                    name: long.to_owned(),
                    raw: arg.clone(),
                    value: None,
                }),
            }
        } else if arg.chars().count() > 1 {
            let flags = &arg[1..];
            let (chars, value) = match flags.find('=') {
                Some(at) => (&flags[..at], Some(flags[at + 1..].to_owned())),
                None => (flags, None),
            };
            let all: Vec<char> = chars.chars().collect();
            for (i, ch) in all.iter().enumerate() {
                let last = i + 1 == all.len();
                tokens.push(Token::Short {
                    flag: ch.to_string(),
                    raw: format!("-{ch}"),
                    value: if last { value.clone() } else { None },
                });
            }
            if all.is_empty() {
                // `-=x`: JavaScript's `pop()` of nothing gives an empty flag.
                tokens.push(Token::Short {
                    flag: String::new(),
                    raw: "-".into(),
                    value,
                });
            }
        } else {
            tokens.push(Token::Value(arg.clone()));
        }
    }
    (tokens, after)
}

// ---------- flags ----------

fn true_literal(s: &str) -> bool {
    matches!(s, "true" | "yes" | "on" | "1" | "y")
}

fn false_literal(s: &str) -> bool {
    matches!(s, "false" | "no" | "off" | "0" | "n")
}

/// A flag of `flags` the token names, and whether as its negation.
fn resolve<'a>(token: &Token, flags: &'a [FlagSpec]) -> Option<(&'a FlagSpec, bool)> {
    let name = token.flag_name()?;
    let direct = flags
        .iter()
        .find(|f| f.name == name || f.alias == Some(name));
    if let Some(f) = direct
        && f.name == name
    {
        return Some((f, false));
    }
    if let Token::Long { name, .. } = token
        && let Some(f) = flags.iter().find(|f| f.negation().as_deref() == Some(name))
    {
        return Some((f, true));
    }
    direct.map(|f| (f, false))
}

/// A flag's value from its token and what follows it (`consumeFlagValueWithTokens`), and the tokens it took.
fn consume(
    tokens: &[Token],
    at: &mut usize,
    token: &Token,
    spec: &FlagSpec,
    negated: bool,
) -> Result<String, CliError> {
    let next_literal = |at: &usize| match tokens.get(*at) {
        Some(Token::Value(v)) if true_literal(v) || false_literal(v) => Some(v.clone()),
        _ => None,
    };
    if negated {
        let bad = |value: String| CliError::InvalidValue {
            option: spec.name.into(),
            value,
            expected: format!(
                "omit the value and use {} by itself to set --{} to false",
                token.raw(),
                spec.name
            ),
            argument: false,
        };
        if let Some(v) = token.inline() {
            return Err(bad(v.to_owned()));
        }
        if let Some(v) = next_literal(at) {
            *at += 1;
            return Err(bad(v));
        }
        return Ok("false".into());
    }
    if let Some(v) = token.inline() {
        return Ok(v.to_owned());
    }
    if spec.ty == Ty::Bool {
        if let Some(v) = next_literal(at) {
            *at += 1;
            return Ok(v);
        }
        return Ok("true".into());
    }
    if let Some(Token::Value(v)) = tokens.get(*at) {
        *at += 1;
        return Ok(v.clone());
    }
    Err(CliError::InvalidValue {
        option: spec.name.into(),
        value: String::new(),
        expected: spec.expected(),
        argument: false,
    })
}

fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let old = row[j];
            row[j] = (row[j] + 1)
                .min(row[j - 1] + 1)
                .min(prev + usize::from(a[i - 1] != b[j - 1]));
            prev = old;
        }
    }
    row[b.len()]
}

/// The candidates nearest `input`, at distance 2 at most (`auto-suggest.ts`).
fn suggest(input: &str, candidates: &[String]) -> Vec<String> {
    let mut scored: Vec<(usize, &String)> = candidates
        .iter()
        .map(|c| (levenshtein(input, c), c))
        .filter(|(d, _)| *d <= 2)
        .collect();
    scored.sort_by_key(|(d, _)| *d);
    let Some(&(min, _)) = scored.first() else {
        return vec![];
    };
    scored
        .into_iter()
        .filter(|(d, _)| *d == min)
        .map(|(_, c)| c.clone())
        .collect()
}

// ---------- the parse ----------

/// What the command line gave: the command path below the root, each level's flag values, and the leaf's arguments.
#[derive(Debug, Default, Clone)]
pub struct Parsed {
    /// The subcommands chosen, below the root.
    pub path: Vec<String>,
    /// The chosen command's (the leaf's) flag values by name, as given.
    pub flags: HashMap<String, Vec<String>>,
    pub arguments: Vec<String>,
    /// The global flags' values by name.
    pub globals: HashMap<String, Vec<String>>,
    pub errors: Vec<CliError>,
    /// Errors of the global flags themselves (a missing `--completions` shell).
    pub global_errors: Vec<CliError>,
}

/// The tokens with the global flags taken out (`consumeGlobalFlags`), and their values.
fn take_globals(
    tokens: &[Token],
    root: &CommandSpec,
    globals: &[FlagSpec],
) -> (Vec<Token>, HashMap<String, Vec<String>>, Vec<CliError>) {
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    let mut errors = vec![];
    fn level(
        tokens: &[Token],
        command: &CommandSpec,
        globals: &[FlagSpec],
        found: &mut HashMap<String, Vec<String>>,
        errors: &mut Vec<CliError>,
    ) -> Vec<Token> {
        let mut out = vec![];
        let mut at = 0;
        let mut awaiting_first = true;
        while at < tokens.len() {
            let token = tokens[at].clone();
            at += 1;
            if token.flag_name().is_some() {
                // No command here has a flag of a global's name, so a global is always the global.
                if let Some((global, negated)) = resolve(&token, globals) {
                    match consume(tokens, &mut at, &token, global, negated) {
                        Ok(v) => found.entry(global.name.into()).or_default().push(v),
                        Err(e) => errors.push(e),
                    }
                    continue;
                }
                if let Some((local, negated)) = resolve(&token, &command.flags) {
                    out.push(token.clone());
                    let from = at;
                    let _ = consume(tokens, &mut at, &token, local, negated);
                    out.extend_from_slice(&tokens[from..at]);
                    continue;
                }
                out.push(token);
                continue;
            }
            if let Token::Value(v) = &token
                && awaiting_first
            {
                if let Some(sub) = command.sub(v) {
                    out.push(token.clone());
                    out.extend(level(&tokens[at..], sub, globals, found, errors));
                    return out;
                }
                awaiting_first = false;
            }
            out.push(token);
        }
        out
    }
    let rest = level(tokens, root, globals, &mut found, &mut errors);
    (rest, found, errors)
}

/// One command's level of the scan (`scanCommandLevel`): its flags and arguments, or the subcommand chosen.
fn scan(tokens: &[Token], command: &CommandSpec, path: &[String], parsed: &mut Parsed) {
    let mut flags: HashMap<String, Vec<String>> = HashMap::new();
    let mut arguments = vec![];
    let mut awaiting_first = true;
    let mut at = 0;
    while at < tokens.len() {
        let token = tokens[at].clone();
        at += 1;
        if token.flag_name().is_some() {
            let Some((spec, negated)) = resolve(&token, &command.flags) else {
                let printable = match &token {
                    Token::Long { name, .. } => format!("--{name}"),
                    Token::Short { flag, .. } => format!("-{flag}"),
                    Token::Value(_) => unreachable!(),
                };
                let mut valid = vec![];
                for f in &command.flags {
                    valid.push(f.name.to_owned());
                    if let Some(n) = f.negation() {
                        valid.push(n);
                    }
                    if let Some(a) = f.alias {
                        valid.push(a.to_owned());
                    }
                }
                let suggestions = suggest(token.flag_name().unwrap_or(""), &valid)
                    .into_iter()
                    .map(|n| {
                        if n.chars().count() == 1 {
                            format!("-{n}")
                        } else {
                            format!("--{n}")
                        }
                    })
                    .collect();
                parsed.errors.push(CliError::UnrecognizedOption {
                    option: printable,
                    command: path.to_vec(),
                    suggestions,
                });
                continue;
            };
            match consume(tokens, &mut at, &token, spec, negated) {
                Ok(v) => flags.entry(spec.name.into()).or_default().push(v),
                Err(e) => parsed.errors.push(e),
            }
            continue;
        }
        let Token::Value(value) = token else { continue };
        if awaiting_first {
            if let Some(sub) = command.sub(&value) {
                let mut sub_path = path.to_vec();
                sub_path.push(sub.name.into());
                // A command's own flags are not its subcommands'.
                for f in &command.flags {
                    if flags.get(f.name).is_some_and(|v| !v.is_empty()) {
                        parsed.errors.push(CliError::UnrecognizedOption {
                            option: format!("--{}", f.name),
                            command: sub_path.clone(),
                            suggestions: vec![],
                        });
                    }
                }
                parsed.path.push(sub.name.into());
                return scan(&tokens[at..], sub, &sub_path, parsed);
            }
            if command.args.is_empty() && !command.subcommands.is_empty() {
                let visible: Vec<String> = command
                    .subcommands
                    .iter()
                    .filter(|s| !s.unlisted)
                    .map(|s| s.name.to_owned())
                    .collect();
                parsed.errors.push(CliError::UnknownSubcommand {
                    subcommand: value.clone(),
                    parent: path.to_vec(),
                    suggestions: suggest(&value, &visible),
                });
            }
            awaiting_first = false;
        }
        arguments.push(value);
    }
    parsed.flags = flags;
    parsed.arguments = arguments;
}

/// The command line `argv` (without the program) against `root`.
pub fn parse(argv: &[String], root: &CommandSpec) -> Parsed {
    let globals = global_flags();
    let (tokens, trailing) = lex(argv);
    let (rest, found, global_errors) = take_globals(&tokens, root, &globals);
    let mut parsed = Parsed {
        globals: found,
        global_errors,
        ..Parsed::default()
    };
    scan(&rest, root, &[root.name.to_owned()], &mut parsed);
    parsed.arguments.extend(trailing);
    parsed
}

/// The command `parsed.path` chose under `root`.
pub fn chosen<'a>(root: &'a CommandSpec, path: &[String]) -> &'a CommandSpec {
    path.iter().fold(root, |c, name| c.sub(name).unwrap_or(c))
}

// ---------- values ----------

/// A string as Effect's `NumberFromString` and `Int` take it: a finite decimal number, and a safe integer.
pub fn int(value: &str) -> Result<i64, String> {
    let s = value.strip_prefix(['+', '-']).unwrap_or(value);
    let (mantissa, exponent) = match s.find(['e', 'E']) {
        Some(at) => (&s[..at], Some(&s[at + 1..])),
        None => (s, None),
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        None => digits(mantissa),
        Some((i, f)) => (digits(i) && digits(f)) || (i.is_empty() && digits(f)),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    let finite = "Expected a string representing a finite number".to_owned();
    if !mantissa_ok || !exponent_ok {
        return Err(finite);
    }
    let n: f64 = value.parse().map_err(|_| finite.clone())?;
    if !n.is_finite() {
        return Err(finite);
    }
    if n.fract() != 0.0 || n.abs() > 9_007_199_254_740_991.0 {
        return Err("Expected an integer".into());
    }
    Ok(n as i64)
}

/// A boolean flag's value.
pub fn boolean(value: &str) -> Result<bool, String> {
    if true_literal(value) {
        Ok(true)
    } else if false_literal(value) {
        Ok(false)
    } else {
        Err("Expected \"true\" | \"yes\" | \"on\" | \"1\" | \"y\" | \"false\" | \"no\" | \"off\" | \"0\" | \"n\"".into())
    }
}

/// The values of the chosen command's flags and arguments, read as its handler takes them (`commandImpl.parse`): the
/// first refusal wins, in the command's order.
pub struct Values<'a> {
    pub spec: &'a CommandSpec,
    pub parsed: &'a Parsed,
    /// The environment the flags fall back to.
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

impl Values<'_> {
    fn flag_spec(&self, name: &str) -> &FlagSpec {
        self.spec
            .flags
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{} has no flag --{name}", self.spec.name))
    }

    /// A flag's one value as given (or from its variable), if any.
    fn one(&self, name: &str) -> Result<Option<(String, bool)>, CliError> {
        let spec = self.flag_spec(name);
        let given = self.parsed.flags.get(name).cloned().unwrap_or_default();
        if given.len() > 1 {
            return Err(CliError::InvalidValue {
                option: name.into(),
                value: format!("{} occurrences", given.len()),
                expected: "at most 1 value".into(),
                argument: false,
            });
        }
        if let Some(v) = given.into_iter().next() {
            return Ok(Some((v, false)));
        }
        Ok(spec.env.and_then(|var| (self.env)(var)).map(|v| (v, true)))
    }

    fn invalid(name: &str, value: &str, from_env: bool, why: String) -> CliError {
        CliError::InvalidValue {
            option: name.into(),
            value: if from_env {
                "config".into()
            } else {
                value.into()
            },
            expected: why,
            argument: false,
        }
    }

    pub fn string(&self, name: &str) -> Result<Option<String>, CliError> {
        match self.one(name)? {
            Some((v, _)) => Ok(Some(v)),
            None if self.flag_spec(name).required => Err(CliError::MissingOption(name.into())),
            None => Ok(None),
        }
    }

    pub fn int(&self, name: &str) -> Result<Option<i64>, CliError> {
        match self.one(name)? {
            Some((v, env)) => {
                let text = if env { v.trim().to_owned() } else { v.clone() };
                int(&text)
                    .map(Some)
                    .map_err(|why| Self::invalid(name, &v, env, why))
            }
            None => Ok(None),
        }
    }

    pub fn bool(&self, name: &str) -> Result<bool, CliError> {
        match self.one(name)? {
            Some((v, env)) => {
                let text = if env {
                    v.trim().to_lowercase()
                } else {
                    v.clone()
                };
                boolean(&text).map_err(|why| Self::invalid(name, &v, env, why))
            }
            None => Ok(false),
        }
    }

    pub fn many(&self, name: &str) -> Vec<String> {
        self.parsed.flags.get(name).cloned().unwrap_or_default()
    }

    /// The arguments, in order, and an error for any left over.
    pub fn arguments(&self) -> Result<Vec<Option<String>>, CliError> {
        let given = &self.parsed.arguments;
        let n = self.spec.args.len();
        if given.len() > n {
            return Err(CliError::UnexpectedArgument(given[n..].to_vec()));
        }
        Ok((0..n).map(|i| given.get(i).cloned()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn the_lexer_reads_as_effects_does() {
        let (t, after) = lex(&args(&["--a=1", "-bc", "-3.5", "-", "x", "--", "--y"]));
        assert_eq!(after, vec!["--y"]);
        assert_eq!(t.len(), 6);
        assert!(
            matches!(&t[0], Token::Long { name, value: Some(v), .. } if name == "a" && v == "1")
        );
        assert!(matches!(&t[3], Token::Value(v) if v == "-3.5"));
        assert!(matches!(&t[4], Token::Value(v) if v == "-"));
        assert!(negative_number("-1e5") && !negative_number("-x") && !negative_number("-Infinity"));
    }

    #[test]
    fn numbers_as_number_from_string_takes_them() {
        assert_eq!(int("1e2"), Ok(100));
        assert_eq!(int("+5"), Ok(5));
        assert_eq!(int("-0"), Ok(0));
        for bad in [
            "abc", "Infinity", "NaN", "0x1f", " 7 ", "1_000", "5.", "0o7",
        ] {
            assert_eq!(
                int(bad),
                Err("Expected a string representing a finite number".into()),
                "{bad}"
            );
        }
        for not_int in ["1.5", ".5", "9007199254740993"] {
            assert_eq!(int(not_int), Err("Expected an integer".into()), "{not_int}");
        }
    }

    #[test]
    fn suggestions_are_the_nearest() {
        let c = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            suggest("srve", &c(&["serve", "token", "rpc"])),
            vec!["serve"]
        );
        assert_eq!(suggest("zzzzzz", &c(&["serve"])), Vec::<String>::new());
    }
}
