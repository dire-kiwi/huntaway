//! What of a task is worth a notification, and what it says (apps/web/src/state/notify.ts).

use serde::{Deserialize, Serialize};

use super::stacks::is_ready_to_check;
use crate::Board;
use crate::model::{Status, Task};

/// How long a task has to stay ready to review: its automatic review may be about to begin.
pub const REVIEW_GRACE: i64 = 5_000;
/// For how long a move that was made here is not news.
pub const MOVED: i64 = 15_000;
const STOPPED: &str = "Stopped by user";
const LONGEST: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    Attention,
    Review,
    Merge,
    Done,
}

impl Event {
    pub const ALL: [Self; 4] = [Self::Attention, Self::Review, Self::Merge, Self::Done];

    pub fn id(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Review => "review",
            Self::Merge => "merge",
            Self::Done => "done",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Attention => "Needs attention",
            Self::Review => "Ready to review",
            Self::Merge => "Ready for merge",
            Self::Done => "Done",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Attention => "Its agent asks a question or for permission, or its run fails",
            Self::Review => "In review, once its automatic review passes (or with none to wait for)",
            Self::Merge => "Moved to Ready for merge",
            Self::Done => "Merged, or moved to Done",
        }
    }

    pub fn status(self) -> Status {
        match self {
            Self::Attention => Status::NeedsAttention,
            Self::Review => Status::InReview,
            Self::Merge => Status::ReadyForMerge,
            Self::Done => Status::Done,
        }
    }

    /// Whether what was said of `t` is still so.
    pub fn applies(self, t: &Task) -> bool {
        if self == Self::Review { is_ready_to_check(t) } else { t.status == self.status() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Off,
    Notify,
    Sound,
    Both,
}

impl Mode {
    pub const ALL: [(&'static str, &'static str, Self); 4] =
        [("off", "Off", Self::Off), ("notify", "Notifications", Self::Notify), ("sound", "Sound", Self::Sound), ("both", "Both", Self::Both)];

    pub fn id(self) -> &'static str {
        Self::ALL.iter().find(|(_, _, m)| *m == self).map_or("off", |(id, ..)| id)
    }

    pub fn named(id: &str) -> Self {
        Self::ALL.iter().find(|(i, ..)| *i == id).map_or(Self::Off, |(_, _, m)| *m)
    }

    pub fn shows(self) -> bool {
        matches!(self, Self::Notify | Self::Both)
    }

    pub fn sounds(self) -> bool {
        matches!(self, Self::Sound | Self::Both)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub attention: bool,
    pub review: bool,
    pub merge: bool,
    pub done: bool,
    /// The tasks that need attention are counted on the window's title and the app's badge.
    pub count: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { mode: Mode::Off, attention: true, review: true, merge: false, done: false, count: true }
    }
}

impl Settings {
    pub fn wants(&self, e: Event) -> bool {
        match e {
            Event::Attention => self.attention,
            Event::Review => self.review,
            Event::Merge => self.merge,
            Event::Done => self.done,
        }
    }

    pub fn turn(&mut self, e: Event) {
        let of = match e {
            Event::Attention => &mut self.attention,
            Event::Review => &mut self.review,
            Event::Merge => &mut self.merge,
            Event::Done => &mut self.done,
        };
        *of = !*of;
    }
}

/// What became of a task between two states of it.
pub fn event(before: &Task, now: &Task) -> Option<Event> {
    let into = |status| now.status == status && before.status != status;
    if now.kind != "task" {
        None
    } else if into(Status::NeedsAttention) {
        (now.attention_reason.as_deref() != Some(STOPPED)).then_some(Event::Attention)
    } else if is_ready_to_check(now) && !is_ready_to_check(before) {
        Some(Event::Review)
    } else if into(Status::ReadyForMerge) {
        Some(Event::Merge)
    } else {
        into(Status::Done).then_some(Event::Done)
    }
}

/// The title and the words of the notification.
pub fn words(e: Event, t: &Task) -> (String, String) {
    let said = match e {
        Event::Attention => match t.attention_reason.as_deref().filter(|why| !why.is_empty()) {
            Some(why) => format!("Needs attention: {why}"),
            None => "Needs attention".into(),
        },
        Event::Review if t.review.as_ref().is_some_and(|r| r.state == "passed") => "Ready to review: its review passed".into(),
        Event::Review => "Ready to review".into(),
        Event::Merge => "Ready for merge".into(),
        Event::Done => match t.resolution.as_deref() {
            Some("not_done") => "Closed: not done".into(),
            Some("wont_fix") => "Closed: won't fix".into(),
            _ => "Done".into(),
        },
    };
    let said = if said.chars().count() > LONGEST { said.chars().take(LONGEST - 1).chain(['…']).collect() } else { said };
    (format!("{} {}", t.key, t.title), said)
}

/// How many tasks need attention.
pub fn count(board: &Board) -> usize {
    board.tasks.values().filter(|t| t.kind == "task" && t.status == Status::NeedsAttention).count()
}

/// The two notes of the sound for `e`, as samples `rate` times a second.
pub fn chime(e: Event, rate: u32) -> Vec<f32> {
    let notes: [f32; 2] = if e == Event::Attention { [880.0, 660.0] } else { [660.0, 880.0] };
    let (rate, quiet, loud) = (rate as f32, 0.0001_f32, 0.25_f32);
    let (lead, apart, attack, fades) = (0.02, 0.16, 0.015, 0.45);
    let long = ((lead + apart + 0.5) * rate) as usize;
    let swell = |at: f32| match at {
        at if !(0.0..fades).contains(&at) => 0.0,
        at if at < attack => quiet * (loud / quiet).powf(at / attack),
        at => loud * (quiet / loud).powf((at - attack) / (fades - attack)),
    };
    let sample = |n: usize| {
        let now = n as f32 / rate;
        let note = |(i, hertz): (usize, &f32)| {
            let at = now - lead - i as f32 * apart;
            swell(at) * (std::f32::consts::TAU * hertz * at).sin()
        };
        notes.iter().enumerate().map(note).sum()
    };
    (0..long).map(sample).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Review;

    fn task(status: Status) -> Task {
        Task { kind: "task".into(), key: "HE-1".into(), title: "Fix it".into(), status, ..Task::default() }
    }

    #[test]
    fn a_task_says_when_it_needs_someone() {
        let working = task(Status::InProgress);
        let into = |t: &Task| event(&working, t);
        let asks = Task { attention_reason: Some("Which one?".into()), ..task(Status::NeedsAttention) };
        assert_eq!(into(&asks), Some(Event::Attention));
        assert_eq!(event(&asks, &asks), None, "it asked before");
        assert_eq!(into(&Task { attention_reason: Some("Stopped by user".into()), ..asks.clone() }), None);
        assert_eq!(into(&Task { kind: "review".into(), ..asks.clone() }), None);
        assert_eq!((into(&task(Status::ReadyForMerge)), into(&task(Status::Done))), (Some(Event::Merge), Some(Event::Done)));
        assert_eq!(into(&task(Status::Todo)), None);

        let reviewed = |state: &str| Task { review: Some(Review { state: state.into(), ..Review::default() }), ..task(Status::InReview) };
        assert_eq!((into(&task(Status::InReview)), into(&reviewed("running"))), (Some(Event::Review), None));
        assert_eq!(event(&reviewed("running"), &reviewed("passed")), Some(Event::Review));
        assert!(Event::Review.applies(&reviewed("passed")) && !Event::Review.applies(&reviewed("issues")));
        assert_eq!(words(Event::Review, &reviewed("passed")).1, "Ready to review: its review passed");
        assert_eq!(words(Event::Attention, &asks), ("HE-1 Fix it".into(), "Needs attention: Which one?".into()));
        assert_eq!(words(Event::Done, &Task { resolution: Some("wont_fix".into()), ..task(Status::Done) }).1, "Closed: won't fix");
        let long = words(Event::Attention, &Task { attention_reason: Some("é".repeat(300)), ..asks }).1;
        assert!(long.chars().count() == 200 && long.ends_with('…'));
    }

    #[test]
    fn the_chime_starts_and_ends_quietly() {
        let sound = chime(Event::Attention, 48_000);
        assert_eq!(sound.len(), 32_640);
        assert!(sound[..960].iter().all(|s| *s == 0.0) && sound.last() == Some(&0.0));
        let loudest = sound.iter().fold(0.0_f32, |a, s| a.max(s.abs()));
        assert!((0.2..0.5).contains(&loudest), "{loudest}");
        assert_ne!(sound, chime(Event::Done, 48_000));
    }
}
