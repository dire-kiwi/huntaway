//! Subjects that an agent teaches: what is known of each, and what the pages about them say (packages/contracts/src
//! learning.ts, and apps/web/src/components/learning/learning.ts).

pub mod editors;
pub mod guide;
pub mod lsp;

use serde::Deserialize;

/// How many of a subject's objectives are at each level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Levels {
    pub new: u32,
    pub shaky: u32,
    pub solid: u32,
}

impl Levels {
    /// The best first, each with its name.
    pub fn all(self) -> [(&'static str, u32); 3] {
        [("solid", self.solid), ("shaky", self.shaky), ("new", self.new)]
    }

    pub fn said(self) -> String {
        let parts: Vec<String> = self.all().iter().filter(|(_, n)| *n > 0).map(|(name, n)| format!("{n} {name}")).collect();
        if parts.is_empty() { "No objectives yet".into() } else { parts.join(" · ") }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Subject {
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub scope: String,
    /// The Docs document it refers to, by its slug.
    pub guide: Option<String>,
    /// When its own guide was published last.
    pub guide_at: Option<String>,
    pub task_id: Option<String>,
    /// `learning`, `paused` or `known`.
    pub status: String,
    pub summary: Option<String>,
    pub build_model: Option<String>,
    pub levels: Levels,
    pub last_asked_at: Option<String>,
}

impl Subject {
    pub fn is_known(&self) -> bool {
        self.status == "known"
    }

    pub fn status_said(&self) -> &'static str {
        match self.status.as_str() {
            "paused" => "Paused",
            "known" => "Known",
            _ => "Learning",
        }
    }
}

/// What an objective still needs before it is solid.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Needs {
    pub answers: u32,
    pub other_than: Vec<String>,
    pub applied: bool,
}

impl Needs {
    pub fn said(&self) -> String {
        let answers = format!("{} more right answer{} without a hint", self.answers, if self.answers == 1 { "" } else { "s" });
        let kinds: Vec<String> = self.other_than.iter().map(|k| kind_said(k)).collect();
        let other = (!kinds.is_empty()).then(|| format!("of a kind other than {}", kinds.join(" or ")));
        let applied = self.applied.then(|| "one of them applied (Predict, Fix or Write)".to_owned());
        [Some(answers), other, applied].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Objective {
    pub id: String,
    pub number: u32,
    pub text: String,
    pub core: bool,
    pub refs: Vec<String>,
    pub retired: bool,
    pub level: String,
    /// The questions that its level counts.
    pub counting: Vec<String>,
    pub needs: Option<Needs>,
}

/// A question as its subject has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Question {
    pub id: String,
    pub number: u32,
    pub objectives: Vec<String>,
    pub kind: String,
    #[serde(rename = "final")]
    pub last: bool,
    pub prompt: String,
    pub starter: Option<String>,
    pub language: Option<String>,
    pub expected: Option<String>,
    pub asked_at: Option<String>,
    pub answer: Option<String>,
    pub mark: Option<String>,
    pub hinted: bool,
    pub feedback: Option<String>,
}

impl Question {
    /// It is answered in code.
    pub fn is_code(&self) -> bool {
        is_code(&self.kind, self.starter.as_deref())
    }
}

/// `learning.subject`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub subject: Subject,
    pub objectives: Vec<Objective>,
    pub questions: Vec<Question>,
}

/// What a kind of question is called: `pick` is "Pick".
pub fn kind_said(kind: &str) -> String {
    let mut said = kind.to_owned();
    said.get_mut(..1).map(str::make_ascii_uppercase);
    said
}

pub fn is_code(kind: &str, starter: Option<&str>) -> bool {
    starter.is_some() || matches!(kind, "write" | "fix")
}

/// The slug of a Docs document: what was given, or what its link has.
pub fn doc_slug(given: &str) -> String {
    let given = given.trim();
    let linked = || {
        let path = given.split_once("/docs/")?.1;
        let (_, slug) = path.split_once("/d/").filter(|(profile, _)| !profile.is_empty() && !profile.contains('/'))?;
        let slug = slug.split(['/', '?', '#']).next().filter(|s| !s.is_empty())?;
        Some(percent_decoded(slug).unwrap_or_else(|| slug.to_owned()))
    };
    linked().unwrap_or_else(|| given.to_owned())
}

pub fn percent_decoded(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        if *first == b'%' {
            let hex = after.get(..2).and_then(|h| std::str::from_utf8(h).ok())?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            out.push(*first);
            rest = after;
        }
    }
    String::from_utf8(out).ok()
}

/// How many projects a subject reads besides its own (`SUBJECT_PROJECTS_MAX`).
pub const READS_MOST: usize = 8;

/// `a, b, and c`, as `Intl.ListFormat` says it.
pub fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_said_the_best_first() {
        assert_eq!(Levels { new: 2, shaky: 0, solid: 1 }.said(), "1 solid · 2 new");
        assert_eq!(Levels::default().said(), "No objectives yet");
    }

    #[test]
    fn what_an_objective_needs_is_said_in_one_sentence() {
        let needs = Needs { answers: 2, other_than: vec!["pick".into(), "find".into()], applied: true };
        assert_eq!(needs.said(), "2 more right answers without a hint, of a kind other than Pick or Find, one of them applied (Predict, Fix or Write)");
        assert_eq!(Needs { answers: 1, ..Needs::default() }.said(), "1 more right answer without a hint");
    }

    #[test]
    fn a_document_is_given_by_its_slug_or_its_link() {
        assert_eq!(doc_slug("  the-language "), "the-language");
        assert_eq!(doc_slug("http://b:1/docs/p-1/d/the%20language?v=2#x"), "the language");
        assert_eq!(doc_slug("https://b/docs/p-1/d/a/page"), "a");
        assert_eq!(doc_slug("https://b/docs/p-1/d/a%zz"), "a%zz");
        assert_eq!(doc_slug("https://b/docs/d/x"), "https://b/docs/d/x");
    }

    #[test]
    fn names_are_listed_as_a_sentence_has_them() {
        assert_eq!([listed(&["a"]), listed(&["a", "b"]), listed(&["a", "b", "c"])], ["a", "a and b", "a, b, and c"]);
    }
}
