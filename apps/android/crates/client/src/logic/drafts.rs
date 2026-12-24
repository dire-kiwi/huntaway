//! The mail or the event an agent asks to send, as a person reads one (apps/web/src/components/task/thread/drafts.ts).

use serde_json::{Map, Value};

use super::time::day_of;

#[derive(Clone, Debug, PartialEq)]
pub enum Draft {
    Mail(Mail),
    Event(Event),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mail {
    /// It is kept as a draft, not sent.
    pub draft: bool,
    /// To, Cc, Bcc, the subject and the body.
    pub fields: [String; 5],
    pub html: bool,
    pub thread: bool,
    pub forward: bool,
    pub attachments: Vec<String>,
}

/// The names of a [`Mail`]'s fields in the tool's input, and in the card.
pub const MAIL_FIELDS: [(&str, &str); 5] = [("to", "To"), ("cc", "Cc"), ("bcc", "Bcc"), ("subject", "Subject"), ("body", "Body")];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// It is a new one, not a change to one.
    pub creates: bool,
    pub title: String,
    pub when: String,
    pub attendees: Vec<String>,
    pub location: String,
    pub description: String,
    pub meet: bool,
    pub recurrence: Vec<String>,
    pub event: Option<String>,
    pub changes: Vec<&'static str>,
}

const CHANGES: [(&str, &[&str]); 14] = [
    ("the title", &["summary"]),
    ("the time", &["start_time", "end_time"]),
    ("the time zone", &["timezone", "start_timezone", "end_timezone"]),
    ("the attendees", &["attendees"]),
    ("the place", &["location"]),
    ("the description", &["description"]),
    ("the video call", &["add_google_meet", "conference_data", "conference_provider", "conference_uri"]),
    ("how it repeats", &["recurrence"]),
    ("the reminders", &["reminders", "use_default_reminders"]),
    ("the attachments", &["attachments"]),
    ("whether it shows as busy", &["transparency"]),
    ("who can see it", &["visibility"]),
    ("its colour", &["color_id"]),
    ("what guests can do", &["guests_can_modify", "guests_can_invite_others", "guests_can_see_other_guests"]),
];

fn listed(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

pub fn draft(tool: &str, input: &Value) -> Option<Draft> {
    let name = tool.strip_prefix("mcp__").and_then(|t| t.split_once("__")).map_or(tool, |(_, name)| name);
    // Codex puts a call's input in a message of its own.
    let args = input.get("arguments").filter(|_| input.get("message").is_some_and(Value::is_string)).unwrap_or(input);
    let raw = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let said = |key: &str| raw(key).trim().to_owned();
    if matches!(name, "send_gmail_message" | "draft_gmail_message") {
        let fields = [said("to"), said("cc"), said("bcc"), raw("subject").to_owned(), raw("body").to_owned()];
        let (forward, thread) = (!said("forward_message_id").is_empty(), !said("thread_id").is_empty());
        if fields[0].is_empty() && fields[3].trim().is_empty() && fields[4].trim().is_empty() && !forward && !thread {
            return None;
        }
        let attached = |a: &Value| {
            let of = |key: &str| a.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let name = a.as_str().or_else(|| of("filename")).or_else(|| of("path")?.rsplit('/').next()).or_else(|| of("url"));
            name.unwrap_or("an attachment").to_owned()
        };
        let attachments = listed(args.get("attachments")).iter().map(attached).collect();
        return Some(Draft::Mail(Mail { draft: name == "draft_gmail_message", fields, html: raw("body_format") == "html", thread, forward, attachments }));
    }
    let creates = match name {
        "create_event" => true,
        "modify_event" | "update_event" => false,
        "manage_event" => match said("action").to_lowercase().as_str() {
            "create" => true,
            "update" => false,
            _ => return None,
        },
        _ => return None,
    };
    let has = |key: &&str| args.get(*key).is_some_and(|v| !v.is_null());
    let zones = ["start_timezone", "end_timezone"].map(|k| Some(said(k)).filter(|z| !z.is_empty()).unwrap_or_else(|| said("timezone")));
    let zone = if zones[0] == zones[1] { zones[0].clone() } else { zones.iter().filter(|z| !z.is_empty()).cloned().collect::<Vec<_>>().join(" → ") };
    let attendees = args.get("attendees");
    let people: Vec<String> = match attendees.and_then(Value::as_str) {
        Some(all) => all.split(',').map(str::to_owned).collect(),
        None => listed(attendees).iter().map(|a| a.as_str().or_else(|| a.get("email")?.as_str()).unwrap_or_default().to_owned()).collect(),
    };
    let event = Event {
        creates,
        title: said("summary"),
        when: when(&said("start_time"), &said("end_time"), &zone),
        attendees: people.iter().map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect(),
        location: said("location"),
        description: raw("description").to_owned(),
        meet: args.get("add_google_meet") == Some(&Value::Bool(true)),
        recurrence: listed(args.get("recurrence")).iter().filter_map(|r| r.as_str().filter(|r| !r.is_empty()).map(str::to_owned)).collect(),
        event: Some(said("event_id")).filter(|id| !id.is_empty()),
        changes: CHANGES.iter().filter(|(_, keys)| !creates && keys.iter().any(has)).map(|(label, _)| *label).collect(),
    };
    (!creates || !event.title.is_empty() || !said("start_time").is_empty()).then_some(Draft::Event(event))
}

/// A moment as it is written in an event: its day, its time and how far that is from UTC.
fn moment(said: &str) -> Option<(String, Option<&str>, Option<String>)> {
    let (day, rest) = said.split_at_checked(10)?;
    let day = day_of(day)?;
    if rest.is_empty() {
        return Some((day, None, None));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    let time = rest.get(..5).filter(|t| t.as_bytes()[2] == b':' && t.bytes().enumerate().all(|(i, b)| i == 2 || b.is_ascii_digit()))?;
    let after = rest[5..].trim_start_matches(|c: char| c == ':' || c == '.' || c.is_ascii_digit());
    let off = match after {
        "" => None,
        "Z" => Some("UTC".to_owned()),
        off if off.len() == 5 => Some(format!("UTC{}:{}", &off[..3], &off[3..])),
        off => Some(format!("UTC{off}")),
    };
    Some((day, Some(time), off))
}

fn when(start: &str, end: &str, zone: &str) -> String {
    let (s, e) = (moment(start), moment(end));
    let said: Vec<&str> = [start, end].into_iter().filter(|x| !x.is_empty()).collect();
    if said.is_empty() {
        return String::new();
    }
    if (!start.is_empty() && s.is_none()) || (!end.is_empty() && e.is_none()) {
        return format!("{}{}", said.join(" – "), if zone.is_empty() { String::new() } else { format!(" ({zone})") });
    }
    let off = || s.as_ref().and_then(|s| s.2.clone()).or_else(|| e.as_ref()?.2.clone()).unwrap_or_default();
    let zone = if zone.is_empty() { off() } else { zone.to_owned() };
    let z = if zone.is_empty() { String::new() } else { format!(" ({zone})") };
    match (&s, &e) {
        (Some((a, None, _)), Some((b, None, _))) if a == b => format!("{a}, all day"),
        (Some((a, None, _)), Some((b, None, _))) => format!("{a} – {b} (all day, to the end before)"),
        (Some((a, from, _)), Some((b, to, _))) => {
            let (from, to) = (from.unwrap_or_default(), to.unwrap_or_default());
            if a == b { format!("{a}, {from} – {to}{z}") } else { format!("{a}, {from} – {b}, {to}{z}") }
        }
        (Some((day, time, _)), None) | (None, Some((day, time, _))) => {
            let word = if s.is_some() { "From" } else { "Until" };
            format!("{word} {day}{}{z}", time.map_or_else(String::new, |t| format!(", {t}")))
        }
        (None, None) => String::new(),
    }
}

/// The call's input with the mail as the person wrote it over; nothing when they changed nothing.
pub fn edited(input: &Value, was: &Mail, now: &[String; 5]) -> Option<Value> {
    if was.fields == *now {
        return None;
    }
    let mut next: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    for (i, (key, _)) in MAIL_FIELDS.iter().enumerate().filter(|(i, _)| was.fields[*i] != now[*i]) {
        if now[i].is_empty() && i < 3 {
            next.remove(*key);
        } else {
            next.insert((*key).to_owned(), now[i].clone().into());
        }
    }
    Some(Value::Object(next))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_mail_is_read_and_written_over() {
        let input = json!({ "to": " sam@example.com ", "cc": "kim@example.com", "subject": "Hi", "body": "Hello", "attachments": ["a.pdf", { "path": "/tmp/b.png" }, {}], "user_google_email": "me" });
        let Some(Draft::Mail(m)) = draft("mcp__google__send_gmail_message", &input) else { panic!() };
        assert_eq!((m.fields[0].as_str(), m.draft, m.attachments.join(" ").as_str()), ("sam@example.com", false, "a.pdf b.png an attachment"));
        assert_eq!(edited(&input, &m, &m.fields), None);
        let mut now = m.fields.clone();
        (now[1], now[3]) = (String::new(), "Hello there".into());
        let next = edited(&input, &m, &now).unwrap();
        assert_eq!((next.get("cc"), &next["subject"], &next["user_google_email"]), (None, &json!("Hello there"), &json!("me")));
        assert_eq!(draft("mcp__google__send_gmail_message", &json!({})), None);
        assert_eq!(draft("Bash", &json!({ "to": "x" })), None);
    }

    #[test]
    fn an_event_says_when_it_is() {
        let of = |v: Value| match draft("mcp__google__manage_event", &v) {
            Some(Draft::Event(e)) => e,
            other => panic!("{other:?}"),
        };
        let e = of(
            json!({ "action": "create", "summary": "Lunch", "start_time": "2026-12-24T12:00:00+13:00", "end_time": "2026-12-24T13:30:00+13:00", "attendees": [{ "email": "a@b.c" }, "d@e.f"] }),
        );
        assert_eq!(e.when, "Thu 24 Dec 2026, 12:00 – 13:30 (UTC+13:00)");
        assert_eq!(e.attendees, ["a@b.c", "d@e.f"]);
        let e = of(json!({ "action": "update", "event_id": "x", "start_time": "2026-12-24", "end_time": "2026-12-26", "location": "Home" }));
        assert_eq!((e.when.as_str(), e.changes.as_slice()), ("Thu 24 Dec 2026 – Sat 26 Dec 2026 (all day, to the end before)", &["the time", "the place"][..]));
        assert_eq!(when("tomorrow", "", "NZ"), "tomorrow (NZ)");
        assert_eq!(when("2026-12-24T09:00Z", "", ""), "From Thu 24 Dec 2026, 09:00 (UTC)");
        assert_eq!(draft("manage_event", &json!({ "action": "delete" })), None);
    }
}
