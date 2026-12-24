//! Speech into a text field with the phone's own recogniser, ported from apps/mobile/src/{logic,state}/dictation.ts.
//!
//! There is one microphone, so there is one [`Dictation`] in the app's state; each field that dictates is an `owner` with
//! a key of its own. The app's poll calls [`Dictation::poll`] and writes what it gives back.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::{DICTATION, Event, send};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Listening,
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The person is asked for the microphone.
    Asking,
    Starting,
    Listening,
    Stopping,
    /// Given up: nothing more it hears is written.
    Dropped,
}

/// What was heard: the stretches that are finished, and the one still being said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Heard {
    said: String,
    saying: String,
}

type Write<S> = Rc<dyn Fn(&mut S, &str)>;

struct Session<S> {
    owner: String,
    base: String,
    heard: Heard,
    write: Write<S>,
    step: Step,
    on_device: bool,
    /// The phone itself can't listen in this language: try its service when this recogniser ends.
    again: bool,
    /// When to stop waiting for a recogniser that was told to end.
    ends: Option<Instant>,
}

pub struct Dictation<S> {
    available: bool,
    on_device: bool,
    locale: String,
    session: Option<Session<S>>,
    errors: HashMap<String, String>,
}

impl<S> Default for Dictation<S> {
    fn default() -> Self {
        Self { available: false, on_device: false, locale: String::new(), session: None, errors: HashMap::new() }
    }
}

/// What a poll brought: whether a phase or an error changed, and texts to write into the app's state.
pub struct Polled<S> {
    pub changed: bool,
    pub writes: Vec<(Write<S>, String)>,
}

const ENDS_WITHIN: Duration = Duration::from_secs(3);
const REFUSED: &str = "Huntaway may not use the microphone: allow it in the phone's settings.";

impl<S> Dictation<S> {
    /// Whether this phone can recognise speech at all.
    pub fn available(&self) -> bool {
        self.available
    }

    pub fn phase(&self, owner: &str) -> Option<Phase> {
        match self.session.as_ref().filter(|s| s.owner == owner)?.step {
            Step::Asking | Step::Starting => Some(Phase::Starting),
            Step::Listening => Some(Phase::Listening),
            Step::Stopping => Some(Phase::Stopping),
            Step::Dropped => None,
        }
    }

    pub fn error(&self, owner: &str) -> Option<&str> {
        self.errors.get(owner).map(String::as_str)
    }

    /// The field that has the microphone.
    pub fn owner(&self) -> Option<&str> {
        self.session.as_ref().filter(|s| s.step != Step::Dropped).map(|s| s.owner.as_str())
    }

    /// Starts listening after `text`, or stops. `write` is given the field's whole text each time more is heard.
    pub fn toggle(&mut self, owner: &str, text: &str, write: impl Fn(&mut S, &str) + 'static) {
        if let Some(s) = &self.session {
            if s.owner != owner || s.step == Step::Dropped {
                self.errors.insert(owner.to_owned(), "The microphone is still busy: try again in a moment.".into());
            } else if s.step != Step::Stopping {
                self.end(Step::Stopping);
            }
            return;
        }
        self.errors.remove(owner);
        self.session = Some(Session {
            owner: owner.to_owned(),
            base: text.to_owned(),
            heard: Heard::default(),
            write: Rc::new(write),
            step: Step::Asking,
            on_device: false,
            again: false,
            ends: None,
        });
        send("dictation.ask", 0, "");
    }

    /// The person changed the field: what is said next would overwrite it.
    pub fn edited(&mut self, owner: &str, text: &str) {
        if self.session.as_ref().is_some_and(|s| s.owner == owner && text != dictated(&s.base, &s.heard)) {
            self.cancel(owner);
        }
    }

    /// Stops listening for `owner` and writes nothing more.
    pub fn cancel(&mut self, owner: &str) {
        if self.owner() == Some(owner) {
            self.end(Step::Dropped);
        }
    }

    /// Takes what the recogniser said since the last poll.
    pub fn poll(&mut self) -> Polled<S> {
        let events = DICTATION.take();
        self.take(events, Instant::now())
    }

    /// How long until [`Self::poll`] has something to do though nothing came.
    pub fn wakes_in(&self) -> Option<Duration> {
        self.session.as_ref()?.ends.map(|at| at.saturating_duration_since(Instant::now()))
    }

    fn take(&mut self, events: VecDeque<Event>, now: Instant) -> Polled<S> {
        let mut out = Polled { changed: !events.is_empty(), writes: Vec::new() };
        for event in events {
            out.writes.extend(self.hear(&event));
        }
        if self.session.as_ref().is_some_and(|s| s.ends.is_some_and(|at| at <= now)) {
            self.session = None;
            out.changed = true;
        }
        out
    }

    fn end(&mut self, step: Step) {
        let Some(s) = &mut self.session else { return };
        if s.step == Step::Asking {
            self.session = None;
            return;
        }
        s.step = step;
        s.ends = Some(Instant::now() + ENDS_WITHIN);
        send(if step == Step::Stopping { "dictation.stop" } else { "dictation.abort" }, 0, "");
    }

    fn begin(&self) {
        if let Some(s) = &self.session {
            send("dictation.start", i64::from(s.on_device), &language_of(&self.locale));
        }
    }

    fn hear(&mut self, Event { what, id, text }: &Event) -> Option<(Write<S>, String)> {
        if what == "dictation.phone" {
            (self.available, self.on_device) = (id & 1 != 0, id & 2 != 0);
            self.locale.clone_from(text);
            return None;
        }
        let s = self.session.as_mut()?;
        match (what.as_str(), s.step) {
            ("dictation.granted", Step::Asking) => {
                if *id == 0 {
                    self.errors.insert(s.owner.clone(), REFUSED.into());
                    self.session = None;
                    return None;
                }
                (s.step, s.on_device) = (Step::Starting, self.on_device);
                self.begin();
            }
            (_, Step::Asking) => {}
            ("dictation.started", Step::Starting) => s.step = Step::Listening,
            ("dictation.heard", step) if step != Step::Dropped => {
                s.heard = hear(&s.heard, text, *id != 0);
                return Some((s.write.clone(), dictated(&s.base, &s.heard)));
            }
            ("dictation.error", step) if step != Step::Dropped => {
                let (code, message) = text.split_once('\n').unwrap_or((text, ""));
                if s.on_device && !s.again && falls_back(code) {
                    s.again = true;
                } else if let Some(message) = error_message(code, message) {
                    self.errors.insert(s.owner.clone(), message);
                }
            }
            ("dictation.ended", step) => {
                if !s.again || matches!(step, Step::Dropped | Step::Stopping) {
                    self.session = None;
                    return None;
                }
                s.heard = hear(&s.heard, &s.heard.saying, true);
                (s.step, s.on_device, s.again) = (Step::Starting, false, false);
                self.begin();
            }
            _ => {}
        }
        None
    }
}

fn after(before: &str, more: &str) -> String {
    let text = more.trim();
    let gap = if text.is_empty() || before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{before}{gap}{text}")
}

fn hear(heard: &Heard, transcript: &str, done: bool) -> Heard {
    if done {
        Heard { said: after(&heard.said, transcript), saying: String::new() }
    } else {
        Heard { said: heard.said.clone(), saying: transcript.trim().to_owned() }
    }
}

fn dictated(base: &str, heard: &Heard) -> String {
    after(&after(base, &heard.said), &heard.saying)
}

fn falls_back(code: &str) -> bool {
    code == "language-not-supported" || code == "service-not-allowed"
}

/// What to tell the person, or nothing when it was only stopped or silent.
fn error_message(code: &str, message: &str) -> Option<String> {
    let said = match code {
        "aborted" | "no-speech" | "speech-timeout" => return None,
        "not-allowed" => REFUSED,
        "service-not-allowed" => "The phone's speech recognition is turned off or missing.",
        "language-not-supported" => "The phone's speech recognition doesn't have this phone's language.",
        "audio-capture" => "The microphone couldn't be used.",
        "network" => "The phone's speech recognition couldn't reach its service.",
        "busy" | "too-many-requests" => "The phone's speech recognition is busy: try again in a moment.",
        _ if message.trim().is_empty() => "The phone's speech recognition failed.",
        _ => message.trim(),
    };
    Some(said.to_owned())
}

fn language_of(locale: &str) -> String {
    let tag = locale.trim().replace('_', "-");
    let mut parts = tag.split('-');
    let language = parts.next().is_some_and(|l| (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphabetic()));
    if language && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric())) { tag } else { "en-US".into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::SENT;

    fn silence() -> Heard {
        Heard::default()
    }

    #[test]
    fn puts_what_is_heard_after_what_was_typed_a_stretch_at_a_time() {
        let first = hear(&hear(&silence(), "fix the", false), "fix the login", false);
        assert_eq!(dictated("", &first), "fix the login");
        let done = hear(&first, " Fix the login page. ", true);
        assert_eq!(done, Heard { said: "Fix the login page.".into(), saying: String::new() });
        let next = hear(&done, "then run", false);
        assert_eq!(dictated("", &next), "Fix the login page. then run");
        assert_eq!(dictated("Please", &next), "Please Fix the login page. then run");
        assert_eq!(dictated("Please\n", &hear(&next, "Then run the tests.", true)), "Please\nFix the login page. Then run the tests.");
    }

    #[test]
    fn leaves_the_field_as_it_was_while_nothing_is_heard() {
        assert_eq!(dictated("typed ", &silence()), "typed ");
        assert_eq!(dictated("typed", &hear(&silence(), "  ", false)), "typed");
        assert_eq!(hear(&silence(), "", true), silence());
    }

    #[test]
    fn says_why_a_dictation_failed_and_nothing_when_it_was_only_stopped_or_silent() {
        assert_eq!([error_message("aborted", ""), error_message("no-speech", "None"), error_message("speech-timeout", "")], [None, None, None]);
        let says = |code, message| error_message(code, message).unwrap_or_default();
        assert!(says("not-allowed", "x").contains("microphone"));
        assert!(says("network", "x").contains("couldn't reach"));
        assert_eq!(says("client", " Something odd "), "Something odd");
        assert_eq!(says("unknown", ""), "The phone's speech recognition failed.");
    }

    #[test]
    fn listens_for_the_phones_language() {
        assert_eq!(["en-NZ", "en_NZ", "zh-Hans-CN", "", "C.UTF-8"].map(language_of), ["en-NZ", "en-NZ", "zh-Hans-CN", "en-US", "en-US"].map(str::to_owned));
    }

    /// Tells `d` what the phone said, writing into `field`, and gives back what was sent to the phone.
    fn told(d: &mut Dictation<String>, field: &mut String, events: &[(&str, i64, &str)]) -> Vec<String> {
        let events = events.iter().map(|(what, id, text)| Event { what: format!("dictation.{what}"), id: *id, text: (*text).into() }).collect();
        for (write, text) in d.take(events, Instant::now()).writes {
            write(field, &text);
        }
        SENT.take()
    }

    fn phone(on_device: bool) -> (Dictation<String>, String) {
        let (mut d, mut field) = (Dictation::default(), "Please".to_owned());
        told(&mut d, &mut field, &[("phone", if on_device { 3 } else { 1 }, "en_NZ")]);
        d.toggle("a", "Please", |field: &mut String, text| text.clone_into(field));
        (d, field)
    }

    #[test]
    fn asks_listens_writes_and_stops() {
        let (mut d, mut field) = phone(false);
        assert!(d.available());
        assert_eq!(d.phase("a"), Some(Phase::Starting));
        assert_eq!(told(&mut d, &mut field, &[("granted", 1, "")]), ["dictation.ask 0", "dictation.start 0 en-NZ"]);
        told(&mut d, &mut field, &[("started", 0, ""), ("heard", 0, "fix"), ("heard", 1, "Fix it.")]);
        assert_eq!((d.phase("a"), d.phase("b"), field.as_str()), (Some(Phase::Listening), None, "Please Fix it."));
        d.edited("a", "Please Fix it.");
        assert_eq!(d.phase("a"), Some(Phase::Listening));

        d.toggle("b", "", |_, _| {});
        assert_eq!(d.error("b"), Some("The microphone is still busy: try again in a moment."));
        d.toggle("a", &field, |_, _| {});
        assert_eq!(d.phase("a"), Some(Phase::Stopping));
        assert_eq!(told(&mut d, &mut field, &[("heard", 1, "Now."), ("ended", 0, "")]), ["dictation.stop 0"]);
        assert_eq!((d.phase("a"), field.as_str()), (None, "Please Fix it. Now."));
    }

    #[test]
    fn an_edit_or_leaving_drops_it_and_a_silent_recogniser_is_given_up_on() {
        let (mut d, mut field) = phone(false);
        told(&mut d, &mut field, &[("granted", 1, ""), ("started", 0, "")]);
        d.edited("a", "Please do");
        assert_eq!((d.phase("a"), d.owner()), (None, None));
        assert_eq!(told(&mut d, &mut field, &[("heard", 1, "Late.")]), ["dictation.abort 0"]);
        assert_eq!(field, "Please");
        assert!(d.session.is_some());
        d.take(VecDeque::new(), Instant::now() + ENDS_WITHIN);
        assert!(d.session.is_none());
    }

    #[test]
    fn a_refusal_is_said_and_the_service_is_tried_when_the_phone_itself_cant_listen() {
        let (mut d, mut field) = phone(true);
        told(&mut d, &mut field, &[("granted", 0, "")]);
        assert_eq!((d.error("a"), d.phase("a")), (Some(REFUSED), None));

        let (mut d, mut field) = phone(true);
        let sent = told(&mut d, &mut field, &[("granted", 1, ""), ("error", 0, "language-not-supported\nno"), ("ended", 0, "")]);
        assert_eq!(sent, ["dictation.ask 0", "dictation.start 1 en-NZ", "dictation.start 0 en-NZ"]);
        assert_eq!((d.phase("a"), d.error("a")), (Some(Phase::Starting), None));
        told(&mut d, &mut field, &[("error", 0, "language-not-supported\nno"), ("ended", 0, "")]);
        assert_eq!(d.phase("a"), None);
        assert!(d.error("a").is_some_and(|e| e.contains("language")));
    }
}
