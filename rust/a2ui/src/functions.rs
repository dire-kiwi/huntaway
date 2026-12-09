//! The basic catalog's formatting functions (`@a2ui/web_core`'s common/basic_functions.js) and the expressions of its
//! `formatString` (expressions/expression_parser.js), for a surface being drawn. They write en-US wherever the board is
//! (the library's default, "so formatting output is consistent across machines"), and a date in the zone it was written
//! in. `None` is a call that fails there: it draws as nothing.

use serde_json::{Map, Value, json};

/// The most an expression's template may hold, in UTF-16 units, and the most parts it may have.
const MAX_TEMPLATE: usize = 10_000;
const MAX_PARTS: usize = 1_000;
/// How deep expressions may nest.
const MAX_DEPTH: usize = 100;

/// The argument `k` as a number, if there's one: `Err` for another type.
fn number(args: &Value, k: &str) -> Result<Option<f64>, ()> {
    match args.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or(()),
    }
}

fn grouping(args: &Value) -> Option<bool> {
    match args.get("grouping") {
        None => Some(true),
        Some(v) => v.as_bool(),
    }
}

/// How many decimal places `decimals` asks for: `None` for one `Intl` refuses.
fn places(decimals: f64) -> Option<usize> {
    (0. ..101.)
        .contains(&decimals)
        .then_some(decimals.floor() as usize)
}

/// `n` with at least `min` and at most `max` decimal places, rounded as `Intl.NumberFormat` does: half away from zero,
/// of the shortest decimal that is `n`.
fn decimal(n: f64, min: usize, max: usize, grouping: bool) -> String {
    let written = format!("{}", n.abs());
    let (int, frac) = written.split_once('.').unwrap_or((&written, ""));
    let mut digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
    let mut point = int.len();
    if frac.len() > max {
        let up = digits[point + max] >= 5;
        digits.truncate(point + max);
        if up {
            let mut carried = true;
            for d in digits.iter_mut().rev() {
                if *d < 9 {
                    *d += 1;
                    carried = false;
                    break;
                }
                *d = 0;
            }
            if carried {
                digits.insert(0, 1);
                point += 1;
            }
        }
    }
    while digits.len() > point + min && digits.last() == Some(&0) {
        digits.pop();
    }
    digits.resize(digits.len().max(point + min), 0);
    let mut out = String::new();
    for (i, d) in digits.iter().enumerate() {
        if i == point {
            out.push('.');
        } else if grouping && i > 0 && i < point && (point - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push((b'0' + d) as char);
    }
    out
}

fn sign(n: f64) -> &'static str {
    if n.is_sign_negative() { "-" } else { "" }
}

/// "1,234.5": `decimals` places, else up to three.
pub fn format_number(args: &Value) -> Option<String> {
    let n = args.get("value")?.as_f64()?;
    let (min, max) = match number(args, "decimals").ok()? {
        Some(d) => (places(d)?, places(d)?),
        None => (0, 3),
    };
    let grouping = grouping(args)?;
    Some(format!("{}{}", sign(n), decimal(n, min, max, grouping)))
}

/// What en-US writes before an amount of `code`: its symbol, or the code and a no-break space.
fn currency_sign(code: &str) -> String {
    match code {
        "USD" => "$",
        "AUD" => "A$",
        "BRL" => "R$",
        "CAD" => "CA$",
        "CNY" => "CN\u{a5}",
        "EUR" => "\u{20ac}",
        "GBP" => "\u{a3}",
        "HKD" => "HK$",
        "ILS" => "\u{20aa}",
        "INR" => "\u{20b9}",
        "JPY" => "\u{a5}",
        "KRW" => "\u{20a9}",
        "MXN" => "MX$",
        "NZD" => "NZ$",
        "PHP" => "\u{20b1}",
        "TWD" => "NT$",
        "VND" => "\u{20ab}",
        "XAF" => "FCFA\u{a0}",
        "XCD" => "EC$",
        "XCG" => "Cg.\u{a0}",
        "XOF" => "F\u{202f}CFA\u{a0}",
        "XPF" => "CFPF\u{a0}",
        // No currency.
        "XXX" => "\u{a4}",
        other => return format!("{other}\u{a0}"),
    }
    .to_owned()
}

/// "-$1,234.50": two places unless `decimals` says.
pub fn format_currency(args: &Value) -> Option<String> {
    let n = args.get("value")?.as_f64()?;
    let code = args.get("currency")?.as_str()?.to_uppercase();
    let decimals = places(number(args, "decimals").ok()?.unwrap_or(2.))?;
    let amount = decimal(n, decimals, decimals, grouping(args)?);
    Some(format!("{}{}{amount}", sign(n), currency_sign(&code)))
}

/// The form for a count: the one named for 0, 1 or 2, else en-US's (one or other).
pub fn pluralize(args: &Value) -> Option<String> {
    let n = args.get("value")?.as_f64()?;
    let form = |k: &str| args.get(k).and_then(Value::as_str);
    let named = if n == 0. {
        form("zero")
    } else if n == 1. {
        form("one")
    } else if n == 2. {
        form("two")
    } else if n == -1. {
        // en-US's rule takes no notice of the sign.
        form("one")
    } else {
        None
    };
    Some(named.or_else(|| form("other")).unwrap_or("").to_owned())
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// A time as it was written, and its zone's offset.
struct Written {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    ms: i64,
    /// Minutes ahead of UTC.
    offset: i64,
}

/// Days from 1970-01-01 to a date, and back (Howard Hinnant's civil calendar).
fn days_of(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn date_of(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, doy - (153 * mp + 2) / 5 + 1)
}

/// Reads `n` digits off the front of `s`.
fn digits(s: &mut &str, n: usize) -> Option<i64> {
    let head = s
        .get(..n)
        .filter(|h| h.bytes().all(|b| b.is_ascii_digit()))?;
    *s = &s[n..];
    head.parse().ok()
}

fn eat(s: &mut &str, c: char) -> Option<()> {
    *s = s.strip_prefix(c)?;
    Some(())
}

/// An ISO date, or date and time (UTC when it names no zone).
fn written(value: &str) -> Option<Written> {
    let s = &mut &*value;
    let year = digits(s, 4)?;
    eat(s, '-')?;
    let month = digits(s, 2)?;
    eat(s, '-')?;
    let day = digits(s, 2)?;
    let (mut hour, mut minute, mut second, mut ms, mut offset) = (0, 0, 0, 0, 0);
    if eat(s, 'T').or_else(|| eat(s, ' ')).is_some() {
        hour = digits(s, 2)?;
        eat(s, ':')?;
        minute = digits(s, 2)?;
        if eat(s, ':').is_some() {
            second = digits(s, 2)?;
            if eat(s, '.').is_some() {
                let n = s.bytes().take_while(u8::is_ascii_digit).count();
                let frac = s.get(..n).filter(|f| !f.is_empty())?;
                ms = format!("{frac:0<3}")[..3].parse().ok()?;
                *s = &s[n..];
            }
        }
    }
    if let Some(sign) = s.chars().next().filter(|c| matches!(c, '+' | '-')) {
        *s = &s[1..];
        let h = digits(s, 2)?;
        let _ = eat(s, ':');
        offset = (h * 60 + digits(s, 2)?) * if sign == '-' { -1 } else { 1 };
    } else {
        let _ = eat(s, 'Z');
    }
    let real = date_of(days_of(year, month.clamp(1, 12), day)) == (year, month, day);
    (s.is_empty() && real && hour < 24 && minute < 60 && second < 60).then_some(Written {
        year,
        month,
        day,
        hour,
        minute,
        second,
        ms,
        offset,
    })
}

/// A time by a TR35 pattern's tokens (`MMM d, yyyy`), or as an ISO time in UTC (`ISO`); empty for no time.
pub fn format_date(args: &Value) -> Option<String> {
    let value = args.get("value").filter(|v| !v.is_null())?;
    let pattern = args.get("format")?.as_str()?;
    let Some(t) = value.as_str().and_then(written) else {
        return Some(String::new());
    };
    let days = days_of(t.year, t.month, t.day);
    if pattern == "ISO" {
        let minutes = days * 1440 + t.hour * 60 + t.minute - t.offset;
        let (y, m, d) = date_of(minutes.div_euclid(1440));
        let of_day = minutes.rem_euclid(1440);
        let (h, min) = (of_day / 60, of_day % 60);
        return Some(format!(
            "{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{:02}.{:03}Z",
            t.second, t.ms
        ));
    }
    let mut rest = if pattern.is_empty() {
        "yyyy-MM-dd"
    } else {
        pattern
    };
    let month = MONTHS[(t.month - 1) as usize];
    let weekday = DAYS[days.rem_euclid(7) as usize];
    let hour12 = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
    let mut out = String::new();
    // The longest of a letter's tokens first.
    const TOKENS: [&str; 17] = [
        "yyyy", "yy", "MMMM", "MMM", "MM", "M", "EEEE", "E", "dd", "d", "HH", "H", "hh", "h", "mm",
        "ss", "a",
    ];
    while let Some(c) = rest.chars().next() {
        let Some(token) = TOKENS.iter().find(|t| rest.starts_with(**t)) else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        rest = &rest[token.len()..];
        out += &match *token {
            "yyyy" => t.year.to_string(),
            "yy" => format!("{:02}", t.year % 100),
            "MMMM" => month.to_owned(),
            "MMM" => month[..3].to_owned(),
            "MM" => format!("{:02}", t.month),
            "M" => t.month.to_string(),
            "EEEE" => weekday.to_owned(),
            "E" => weekday[..3].to_owned(),
            "dd" => format!("{:02}", t.day),
            "d" => t.day.to_string(),
            "HH" => format!("{:02}", t.hour),
            "H" => t.hour.to_string(),
            "hh" => format!("{hour12:02}"),
            "h" => hour12.to_string(),
            "mm" => format!("{:02}", t.minute),
            "ss" => format!("{:02}", t.second),
            _ => if t.hour < 12 { "AM" } else { "PM" }.to_owned(),
        };
    }
    Some(out)
}

/// A `formatString` template's parts: its text, and what's in each `${…}` (a literal, `{"@path"}` or `{"@call"}`).
pub fn parse_template(template: &str) -> Option<Vec<Value>> {
    if template.encode_utf16().count() > MAX_TEMPLATE {
        return None;
    }
    let mut parts = vec![];
    let mut s = Scanner(template);
    while !s.0.is_empty() {
        if parts.len() >= MAX_PARTS {
            return None;
        }
        if s.eat("${") {
            let inside = s.interpolation()?;
            parts.push(expression(inside, 1)?);
        } else if s.eat("\\${") {
            parts.push(json!("${"));
        } else {
            let end = [s.0.find("${"), s.0.find("\\${")]
                .into_iter()
                .flatten()
                .min();
            parts.push(json!(s.take(end.unwrap_or(s.0.len()))));
        }
    }
    Some(parts)
}

/// One expression, the whole of `text`.
fn expression(text: &str, depth: usize) -> Option<Value> {
    let mut s = Scanner(text.trim());
    if s.0.is_empty() {
        return Some(json!(""));
    }
    let v = s.value(depth)?;
    s.0.is_empty().then_some(v)
}

struct Scanner<'a>(&'a str);

fn continues_name(c: char) -> bool {
    unicode_ident::is_xid_continue(c)
}

impl<'a> Scanner<'a> {
    fn take(&mut self, n: usize) -> &'a str {
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }

    fn eat(&mut self, what: &str) -> bool {
        match self.0.strip_prefix(what) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.0.chars().next()?;
        self.0 = &self.0[c.len_utf8()..];
        Some(c)
    }

    fn space(&mut self) {
        self.0 = self.0.trim_start();
    }

    /// The run of characters `f` takes.
    fn run(&mut self, f: impl Fn(char) -> bool) -> &'a str {
        let end = self.0.find(|c| !f(c)).unwrap_or(self.0.len());
        self.take(end)
    }

    /// A word that isn't the start of a longer name.
    fn keyword(&mut self, word: &str) -> bool {
        let Some(rest) = self.0.strip_prefix(word) else {
            return false;
        };
        let ends = !rest.chars().next().is_some_and(continues_name);
        if ends {
            self.0 = rest;
        }
        ends
    }

    /// What's up to the `}` that closes the `${` just read, past those in strings and inner ones.
    fn interpolation(&mut self) -> Option<&'a str> {
        let all = self.0;
        let mut open = 1;
        while let Some(c) = self.next() {
            match c {
                '{' => open += 1,
                '}' => open -= 1,
                '\'' | '"' => {
                    while let Some(d) = self.next() {
                        if d == '\\' {
                            self.next();
                        } else if d == c {
                            break;
                        }
                    }
                }
                _ => {}
            }
            if open == 0 {
                return Some(&all[..all.len() - self.0.len() - 1]);
            }
        }
        None
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        if self.0.is_empty() {
            return Some(json!(""));
        }
        if self.eat("${") {
            let inside = self.interpolation()?;
            return expression(inside, depth + 1);
        }
        if self.0.starts_with(['\'', '"']) {
            return self.string().map(Value::String);
        }
        let unsigned = self.0.strip_prefix(['-', '+']).unwrap_or(self.0);
        let first = unsigned.strip_prefix('.').unwrap_or(unsigned);
        if first.starts_with(|c: char| c.is_ascii_digit()) {
            return self.number();
        }
        if self.keyword("true") {
            return Some(json!(true));
        }
        if self.keyword("false") {
            return Some(json!(false));
        }
        if self.keyword("null") {
            return Some(json!(""));
        }
        let name = if self.0.starts_with('@') {
            let rest = &self.0[1..];
            let named = rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
            if !named {
                return None;
            }
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            self.take(end + 1)
        } else {
            self.run(|c| continues_name(c) || matches!(c, '/' | '.' | '-'))
        };
        self.space();
        if self.eat("(") {
            return self.call(name, depth);
        }
        if name.starts_with('@') {
            return None;
        }
        Some(if name.is_empty() {
            json!("")
        } else {
            json!({ "@path": name })
        })
    }

    /// A call's arguments, after its `(`.
    fn call(&mut self, name: &str, depth: usize) -> Option<Value> {
        self.space();
        let mut args = Map::new();
        while !self.0.is_empty() && !self.0.starts_with(')') {
            let arg = self.run(continues_name);
            self.space();
            if !self.eat(":") {
                return None;
            }
            args.insert(arg.to_owned(), self.value(depth + 1)?);
            self.space();
            if self.eat(",") {
                self.space();
            }
        }
        self.eat(")")
            .then(|| json!({ "@call": name, "args": args }))
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.next()?;
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' => out.push(match self.next()? {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                }),
                c if c == quote => return Some(out),
                c => out.push(c),
            }
        }
        None
    }

    fn number(&mut self) -> Option<Value> {
        let all = self.0;
        let _ = self.eat("-") || self.eat("+");
        let mantissa = self.run(|c| c.is_ascii_digit() || c == '.');
        if mantissa.matches('.').count() > 1 {
            return None;
        }
        if self.eat("e") || self.eat("E") {
            let _ = self.eat("-") || self.eat("+");
            if self.run(|c| c.is_ascii_digit()).is_empty() {
                return None;
            }
        }
        let n: f64 = all[..all.len() - self.0.len()].parse().ok()?;
        n.is_finite().then(|| json!(if n == 0. { 0. } else { n }))
    }
}
