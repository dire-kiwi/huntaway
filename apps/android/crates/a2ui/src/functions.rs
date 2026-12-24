//! What the catalogs' functions give. One that can't be run (a wrong argument, a template that can't be read) gives
//! nothing, as a path to nothing does.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::catalog::{self, Function};
use crate::expression;
use crate::value::{Scope, words};

/// Whether the board opens a link of this kind.
pub fn openable(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, rest)| !rest.is_empty() && ["http", "https", "mailto", "tel"].iter().any(|s| s.eq_ignore_ascii_case(scheme)))
}

/// Runs a function on its arguments, which are resolved already.
pub fn run(name: &str, args: &Map<String, Value>, scope: &Scope) -> Option<Value> {
    if name == "@index" {
        let offset = args.get("offset").map_or(Some(0.0), Value::as_f64)?;
        let known = args.keys().all(|k| k == "offset");
        return scope.index().filter(|_| known).map(|i| crate::syntax::number(i as f64 + offset));
    }
    accepts(catalog::of_function(name)?.functions.get(name)?, args)?;
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let numeric = |key: &str| args.get(key).and_then(Value::as_f64);
    let grouped = args.get("grouping").and_then(truth).unwrap_or(true);
    let value = args.get("value");
    Some(match name {
        "required" => {
            let given = match value? {
                Value::Null => false,
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty(),
                _ => true,
            };
            verdict(given, "This field is required.")
        }
        "regex" => verdict(matches(text("pattern")?, text("value")?)?, "Value does not match required pattern."),
        "length" => within(text("value")?.encode_utf16().count() as f64, numeric("min"), numeric("max"), "length"),
        "numeric" => within(numeric("value")?, numeric("min"), numeric("max"), "value"),
        "email" => verdict(is_email(text("value")?), "Please enter a valid email address (e.g. user@example.com)."),
        "and" => json!(both(args)?.iter().all(|v| *v)),
        "or" => json!(both(args)?.iter().any(|v| *v)),
        "not" => json!(!truth(value?)?),
        "formatString" => {
            let parts = expression::template(text("value")?)?;
            json!(parts.iter().map(|p| scope.resolve(p).as_ref().map(words).unwrap_or_default()).collect::<String>())
        }
        "formatNumber" => json!(plain(numeric("value")?, places(numeric("decimals"))?, grouped)),
        "formatCurrency" => {
            let places = places(numeric("decimals").or(Some(2.0)))?;
            json!(money(numeric("value")?, &text("currency")?.to_uppercase(), places, grouped))
        }
        "formatDate" => json!(date(value?, text("format")?)),
        "pluralize" => {
            let count = numeric("value")?;
            let own = [(0.0, "zero"), (1.0, "one"), (2.0, "two")].into_iter().find(|(n, form)| *n == count && args.contains_key(*form));
            let form = own.map_or(if count == 1.0 { "one" } else { "other" }, |(_, form)| form);
            json!(text(form).or(text("other"))?)
        }
        _ => return None,
    })
}

/// A check's answer as yes or no, and a plain one as itself.
fn truth(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| value["valid"].as_bool())
}

fn both(args: &Map<String, Value>) -> Option<Vec<bool>> {
    let values: Option<Vec<bool>> = args.get("values")?.as_array()?.iter().map(truth).collect();
    values.filter(|v| v.len() >= 2)
}

/// Whether the arguments are of the function's parameters, once they are resolved.
fn accepts(function: &Function, args: &Map<String, Value>) -> Option<()> {
    let known = args.keys().all(|k| function.params.contains_key(k));
    let fits = function.params.iter().all(|(name, schema)| {
        let Some(value) = args.get(name) else { return !function.required.contains(name) };
        match (catalog::shared(schema), schema["type"].as_str()) {
            (Some("DynamicString"), _) | (_, Some("string")) => value.is_string(),
            (Some("DynamicNumber"), _) | (_, Some("number")) => value.is_number(),
            (_, Some("integer")) => value.is_i64() || value.is_u64(),
            (Some("DynamicBoolean"), _) => truth(value).is_some(),
            (Some("DynamicValue"), _) => !value.is_null(),
            _ => true,
        }
    });
    (known && fits).then_some(())
}

fn verdict(valid: bool, message: &str) -> Value {
    if valid { json!({ "valid": true }) } else { json!({ "valid": false, "message": message }) }
}

fn within(n: f64, least: Option<f64>, most: Option<f64>, what: &str) -> Value {
    let shown = |n: f64| words(&crate::syntax::number(n));
    match (least, most) {
        (Some(least), _) if n < least => verdict(false, &format!("Minimum {what} is {}.", shown(least))),
        (_, Some(most)) if n > most => verdict(false, &format!("Maximum {what} is {}.", shown(most))),
        _ => verdict(true, ""),
    }
}

fn is_email(text: &str) -> bool {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$").expect("a fixed pattern"));
    EMAIL.is_match(text)
}

/// Whether text matches an agent's pattern, which is JavaScript's. What only that has (looking around, a group again)
/// can't be told here: the text passes, and the agent sees what was typed. Nothing for a pattern that is none.
fn matches(pattern: &str, text: &str) -> Option<bool> {
    let (mut out, mut class) = (String::new(), false);
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                'd' => out.push_str("[0-9]"),
                'D' => out.push_str("[^0-9]"),
                'w' => out.push_str("[0-9A-Za-z_]"),
                'W' => out.push_str("[^0-9A-Za-z_]"),
                '1'..='9' | 'k' if !class => return Some(true),
                other => out.extend(['\\', other]),
            },
            '[' if class => out.push_str("\\["),
            '&' | '~' if class => out.extend(['\\', c]),
            '[' => {
                class = true;
                out.push('[');
                // `[]…]` is a class with nothing in it in JavaScript, and `[^]` one with everything.
                if chars.peek() == Some(&'^') {
                    chars.next();
                    out.push('^');
                }
                if chars.peek() == Some(&']') {
                    return Some(true);
                }
            }
            ']' if class => {
                class = false;
                out.push(']');
            }
            '(' if !class => {
                let ahead: String = chars.clone().take(3).collect();
                if ["?=", "?!", "?<=", "?<!"].iter().any(|look| ahead.starts_with(look)) {
                    return Some(true);
                }
                out.push('(');
            }
            c => out.push(c),
        }
    }
    Regex::new(&out).ok().map(|r| r.is_match(text))
}

/// How many decimals are asked for: from 0 to 100, when any are.
fn places(decimals: Option<f64>) -> Option<Option<usize>> {
    match decimals {
        None => Some(None),
        Some(n) if (0.0..=100.0).contains(&n) => Some(Some(n as usize)),
        Some(_) => None,
    }
}

/// A number as it is written in English: three decimals at most, or as many as are asked for.
fn plain(n: f64, places: Option<usize>, grouped: bool) -> String {
    let sign = if n.is_sign_negative() { "-" } else { "" };
    // The shortest way to write it is what is rounded, half up: 1.005 is 1.01, as it reads.
    let shortest = format!("{}", n.abs());
    let (whole, part) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let most = places.unwrap_or(3);
    let mut digits: Vec<u8> = whole.bytes().chain(part.bytes().chain(std::iter::repeat(b'0')).take(most)).collect();
    if part.as_bytes().get(most).is_some_and(|d| *d >= b'5') {
        let nines = digits.iter().rev().take_while(|d| **d == b'9').count();
        let at = digits.len() - nines;
        digits[at..].fill(b'0');
        if at == 0 {
            digits.insert(0, b'1');
        } else {
            digits[at - 1] += 1;
        }
    }
    let digits: String = digits.into_iter().map(char::from).collect();
    let (whole, part) = digits.split_at(digits.len() - most);
    let part = if places.is_none() { part.trim_end_matches('0') } else { part };
    let mut out = String::from(sign);
    for (i, d) in whole.chars().enumerate() {
        if grouped && i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    if !part.is_empty() {
        out.push('.');
        out.push_str(part);
    }
    out
}

const MONEY: [(&str, &str); 22] = [
    ("USD", "$"),
    ("EUR", "€"),
    ("GBP", "£"),
    ("JPY", "¥"),
    ("INR", "₹"),
    ("CNY", "CN¥"),
    ("KRW", "₩"),
    ("NZD", "NZ$"),
    ("AUD", "A$"),
    ("CAD", "CA$"),
    ("HKD", "HK$"),
    ("TWD", "NT$"),
    ("MXN", "MX$"),
    ("BRL", "R$"),
    ("ILS", "₪"),
    ("VND", "₫"),
    ("PHP", "₱"),
    ("XCD", "EC$"),
    ("XAF", "FCFA\u{a0}"),
    ("XOF", "F\u{202f}CFA\u{a0}"),
    ("XPF", "CFPF\u{a0}"),
    ("XCG", "Cg.\u{a0}"),
];

fn money(n: f64, currency: &str, places: Option<usize>, grouped: bool) -> String {
    let written = plain(n, places, grouped);
    let (sign, digits) = written.strip_prefix('-').map_or(("", written.as_str()), |d| ("-", d));
    match MONEY.iter().find(|(code, _)| *code == currency) {
        Some((_, symbol)) => format!("{sign}{symbol}{digits}"),
        None => format!("{sign}{currency}\u{a0}{digits}"),
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];

/// The day of a year, month and day of the month, counted from 1970.
fn day_of(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The year, month and day of the month of a day.
fn date_of(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    (year + era * 400 + i64::from(month <= 2), month, of_year - (153 * shifted + 2) / 5 + 1)
}

/// A date in the words of a pattern, at the hour it is written with. Empty for what is no date.
fn date(value: &Value, pattern: &str) -> String {
    static WRITTEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})(?:[T ]([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?)?(?:(Z)|([+-])([0-9]{2}):?([0-9]{2}))?$")
            .expect("a fixed pattern")
    });
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| Regex::new("yyyy|yy|MMMM|MMM|MM|M|EEEE|E|dd|d|HH|H|hh|h|mm|ss|a").expect("a fixed pattern"));
    let text = words(value);
    let Some(found) = WRITTEN.captures(&text) else { return String::new() };
    let field = |i: usize| found.get(i).and_then(|m| m.as_str().parse::<i64>().ok());
    let [year, month, day, hour, minute, second] = [1, 2, 3, 4, 5, 6].map(|i| field(i).unwrap_or(0));
    let days = day_of(year, month, day);
    if !(1..=12).contains(&month) || date_of(days) != (year, month, day) || hour > 23 || minute > 59 || second > 59 {
        return String::new();
    }
    let pattern = if pattern.is_empty() { "yyyy-MM-dd" } else { pattern };
    if pattern == "ISO" {
        let ahead = (field(10).unwrap_or(0) * 60 + field(11).unwrap_or(0)) * if found.get(9).is_some_and(|s| s.as_str() == "-") { -1 } else { 1 };
        let at = (days * 1440 + hour * 60 + minute - ahead).div_euclid(1440);
        let of_day = (hour * 60 + minute - ahead).rem_euclid(1440);
        let (year, month, day) = date_of(at);
        let part: String = found.get(7).map_or("", |m| m.as_str()).chars().chain("000".chars()).take(3).collect();
        return format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{second:02}.{part}Z", of_day / 60, of_day % 60);
    }
    let (month_name, day_name) = (MONTHS[month as usize - 1], DAYS[days.rem_euclid(7) as usize]);
    let twelve = if hour % 12 == 0 { 12 } else { hour % 12 };
    let said = |found: &regex::Captures| match &found[0] {
        "yyyy" => year.to_string(),
        "yy" => format!("{:02}", year % 100),
        "MMMM" => month_name.to_string(),
        "MMM" => month_name[..3].to_string(),
        "MM" => format!("{month:02}"),
        "M" => month.to_string(),
        "EEEE" => day_name.to_string(),
        "E" => day_name[..3].to_string(),
        "dd" => format!("{day:02}"),
        "d" => day.to_string(),
        "HH" => format!("{hour:02}"),
        "H" => hour.to_string(),
        "hh" => format!("{twelve:02}"),
        "h" => twelve.to_string(),
        "mm" => format!("{minute:02}"),
        "ss" => format!("{second:02}"),
        _ => if hour < 12 { "AM" } else { "PM" }.to_string(),
    };
    TOKENS.replace_all(pattern, said).into_owned()
}
