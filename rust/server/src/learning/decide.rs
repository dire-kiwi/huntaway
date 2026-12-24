//! How well each objective is known, worked out from the questions asked: the `learning-quiz` skill's rule.

use std::collections::HashMap;

use crate::contract::types::{Level, LevelCounts, Mark, ObjectiveNeeds, QuestionKind, QuizQuestion};

/// The rule's numbers.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    /// The correct answers that make an objective solid, of how many kinds, and whether one has to be applied.
    pub correct: usize,
    pub kinds: usize,
    pub applied: bool,
    /// The questions between two answers that both count.
    pub apart: usize,
    /// The last questions, whose objectives rest.
    pub rest: usize,
    pub placement: (usize, usize),
    /// Whether the subject is known only once its final task is passed.
    pub r#final: bool,
}
pub const RULE: Rule = Rule { correct: 2, kinds: 2, applied: true, apart: 1, rest: 3, placement: (4, 5), r#final: true };

const KINDS: &[QuestionKind] = QuestionKind::ALL;

pub fn is_applied(kind: QuestionKind) -> bool {
    matches!(kind, QuestionKind::Predict | QuestionKind::Fix | QuestionKind::Write)
}

/// What the rule reads of an objective.
#[derive(Clone, Debug)]
pub struct Objective<'a> {
    pub id: &'a str,
    pub core: bool,
    pub kinds: &'a [QuestionKind],
    pub retired: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub level: Level,
    /// The questions that count towards its level.
    pub counting: Vec<String>,
    pub needs: Option<ObjectiveNeeds>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decision {
    pub objectives: HashMap<String, Standing>,
    pub counts: LevelCounts,
    /// The core objectives that aren't solid.
    pub missing: Vec<String>,
    /// The final task that was passed.
    pub r#final: Option<String>,
    pub known: bool,
}

/// A correct answer that could count: which question's, where it was asked, and of what kind.
#[derive(Clone, Copy, Debug)]
struct Candidate<'a> {
    id: &'a str,
    at: usize,
    kind: QuestionKind,
}
fn kinds_of(chosen: &[Candidate<'_>]) -> Vec<QuestionKind> {
    KINDS.iter().copied().filter(|k| chosen.iter().any(|c| c.kind == *k)).collect()
}

/// The first answers that make an objective solid together, if any do.
fn solid<'a>(all: &[Candidate<'a>], from: usize, chosen: &[Candidate<'a>], applied: bool, rule: &Rule) -> Option<Vec<Candidate<'a>>> {
    if chosen.len() >= rule.correct {
        let fits = kinds_of(chosen).len() >= rule.kinds && (!applied || chosen.iter().any(|c| is_applied(c.kind)));
        return fits.then(|| chosen.to_vec());
    }
    let far = |c: &Candidate<'_>| chosen.iter().all(|d| d.at.abs_diff(c.at) > rule.apart);
    let next = all.iter().enumerate().skip(from).filter(|(_, c)| far(c));
    next.into_iter().find_map(|(i, c)| solid(all, i + 1, &[chosen, &[*c]].concat(), applied, rule))
}

fn standing(objective: &Objective<'_>, questions: &[&QuizQuestion], rule: &Rule) -> Standing {
    let want_applied = rule.applied && objective.kinds.iter().any(|k| is_applied(*k));
    let mut asked = false;
    let mut since: Vec<Candidate<'_>> = vec![];
    for (at, q) in questions.iter().enumerate().filter(|(_, q)| q.objectives.iter().any(|o| o == objective.id)) {
        match q.mark {
            None | Some(Mark::Unanswered) => continue,
            Some(Mark::Wrong) => since.clear(),
            Some(Mark::Correct) if !q.hinted => since.push(Candidate { id: &q.id, at, kind: q.kind }),
            Some(Mark::Correct | Mark::Partly) => {}
        }
        asked = true;
    }
    let ids = |all: &[Candidate<'_>]| all.iter().map(|c| c.id.to_owned()).collect();
    if let Some(counting) = solid(&since, 0, &[], want_applied, rule) {
        return Standing { level: Level::Solid, counting: ids(&counting), needs: None };
    }
    let have = kinds_of(&since);
    let applied = want_applied && !since.iter().any(|c| is_applied(c.kind));
    let answers = rule.correct.saturating_sub(since.len()).max(rule.kinds.saturating_sub(have.len())).max(1);
    Standing {
        level: if asked { Level::Shaky } else { Level::New },
        counting: ids(&since),
        needs: Some(ObjectiveNeeds { answers: answers.try_into().unwrap_or(1), other_than: if have.len() < rule.kinds { have } else { vec![] }, applied }),
    }
}

struct Levels {
    objectives: HashMap<String, Standing>,
    missing: Vec<String>,
    all_solid: bool,
}
fn levels(objectives: &[Objective<'_>], questions: &[&QuizQuestion], rule: &Rule) -> Levels {
    let decided: HashMap<String, Standing> = objectives.iter().map(|o| (o.id.to_owned(), standing(o, questions, rule))).collect();
    let core: Vec<&Objective<'_>> = objectives.iter().filter(|o| o.core && !o.retired).collect();
    let missing: Vec<String> = core.iter().filter(|o| decided[o.id].level != Level::Solid).map(|o| o.id.to_owned()).collect();
    Levels { all_solid: !core.is_empty() && missing.is_empty(), objectives: decided, missing }
}

pub fn decide(objectives: &[Objective<'_>], questions: &[QuizQuestion]) -> Decision {
    by(objectives, questions, &RULE)
}
fn by(objectives: &[Objective<'_>], questions: &[QuizQuestion], rule: &Rule) -> Decision {
    let mut ordered: Vec<&QuizQuestion> = questions.iter().collect();
    ordered.sort_by_key(|q| q.number);
    let now = levels(objectives, &ordered, rule);
    let mut counts = LevelCounts::default();
    for o in objectives.iter().filter(|o| !o.retired) {
        match now.objectives[o.id].level {
            Level::New => counts.new += 1,
            Level::Shaky => counts.shaky += 1,
            Level::Solid => counts.solid += 1,
        }
    }
    let is_pass = |q: &QuizQuestion| q.r#final && q.mark == Some(Mark::Correct) && !q.hinted;
    let passed = ordered.iter().enumerate().find(|(i, q)| is_pass(q) && levels(objectives, &ordered[..*i], rule).all_solid);
    let r#final = passed.map(|(_, q)| q.id.clone());
    Decision { known: now.all_solid && (!rule.r#final || r#final.is_some()), objectives: now.objectives, counts, missing: now.missing, r#final }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Level::{New, Shaky, Solid};
    use Mark::{Correct, Partly, Unanswered, Wrong};
    use QuestionKind::{Explain, Pick, Predict, Read, Write};

    const ALL: &[QuestionKind] = &[Read, Pick, Predict];

    fn o(id: &str) -> Objective<'_> {
        Objective { id, core: true, kinds: ALL, retired: false }
    }
    fn on(kind: QuestionKind, mark: impl Into<Option<Mark>>, objectives: &[&str]) -> QuizQuestion {
        QuizQuestion { kind, mark: mark.into(), objectives: objectives.iter().map(|o| (*o).to_owned()).collect(), ..QuizQuestion::default() }
    }
    fn q(kind: QuestionKind, mark: impl Into<Option<Mark>>) -> QuizQuestion {
        on(kind, mark, &["O1"])
    }
    fn other() -> QuizQuestion {
        on(Pick, Correct, &["O9"])
    }
    fn hinted(q: QuizQuestion) -> QuizQuestion {
        QuizQuestion { hinted: true, ..q }
    }
    fn asked(all: Vec<QuizQuestion>) -> Vec<QuizQuestion> {
        let one = |(i, q): (usize, QuizQuestion)| QuizQuestion { id: format!("Q{}", i + 1), number: i as i64 + 1, ..q };
        all.into_iter().enumerate().map(one).collect()
    }
    fn one(objective: &Objective<'_>, all: Vec<QuizQuestion>) -> Standing {
        decide(std::slice::from_ref(objective), &asked(all)).objectives.remove(objective.id).unwrap()
    }
    fn is(level: Level, counting: &[&str], needs: Option<(i64, &[QuestionKind], bool)>) -> Standing {
        let needs = needs.map(|(answers, other_than, applied)| ObjectiveNeeds { answers, other_than: other_than.to_vec(), applied });
        Standing { level, counting: counting.iter().map(|c| (*c).to_owned()).collect(), needs }
    }

    #[test]
    fn an_objective_is_solid_by_the_rule() {
        let of = |all| one(&o("O1"), all);
        assert_eq!(of(vec![]), is(New, &[], Some((2, &[], true))));
        assert_eq!(of(vec![q(Read, None), q(Pick, Unanswered), other()]).level, New);
        assert_eq!(of(vec![q(Read, Correct)]), is(Shaky, &["Q1"], Some((1, &[Read], true))));
        assert_eq!(of(vec![q(Read, Wrong)]), is(Shaky, &[], Some((2, &[], true))));
        assert_eq!(of(vec![q(Read, Partly)]).level, Shaky);

        let solid = is(Solid, &["Q1", "Q3"], None);
        assert_eq!(of(vec![q(Read, Correct), other(), q(Predict, Correct)]), solid);
        assert_eq!(of(vec![q(Read, Correct), q(Predict, Partly), q(Predict, Correct)]), solid);
        // Of one kind, with a hint, or one straight after the other.
        assert_eq!(of(vec![q(Predict, Correct), other(), q(Predict, Correct)]), is(Shaky, &["Q1", "Q3"], Some((1, &[Predict], false))));
        assert_eq!(of(vec![q(Read, Correct), other(), hinted(q(Predict, Correct))]), is(Shaky, &["Q1"], Some((1, &[Read], true))));
        assert_eq!(of(vec![q(Read, Correct), q(Predict, Correct)]).level, Shaky);
        assert_eq!(of(vec![q(Read, Correct), q(Predict, Correct), q(Predict, Correct)]), solid);
        // An applied answer, where there can be one.
        let plain = vec![q(Read, Correct), other(), q(Pick, Correct)];
        assert_eq!(of(plain.clone()), is(Shaky, &["Q1", "Q3"], Some((1, &[], true))));
        assert_eq!(one(&Objective { kinds: &[Read, Pick, Explain], ..o("O1") }, plain).level, Solid);
    }

    #[test]
    fn a_wrong_answer_starts_it_again() {
        let of = |all| one(&o("O1"), all);
        let solid = [q(Read, Correct), other(), q(Predict, Correct)];
        assert_eq!(of([&solid[..], &[q(Read, Wrong)]].concat()), is(Shaky, &[], Some((2, &[], true))));
        assert_eq!(of([&solid[..], &[q(Pick, Wrong)], &solid[..]].concat()), is(Solid, &["Q5", "Q7"], None));
        let mut turned = asked([&solid[..], &[q(Read, Wrong)]].concat());
        turned.reverse();
        assert_eq!(decide(&[o("O1")], &turned).objectives["O1"].level, Shaky);
        let three = Rule { correct: 3, kinds: 3, ..RULE };
        let more = asked([&solid[..], &[other(), q(Pick, Correct)]].concat());
        assert_eq!(by(&[o("O1")], &more[..3], &three).objectives["O1"].level, Shaky);
        assert_eq!(by(&[o("O1")], &more, &three).objectives["O1"].level, Solid);
    }

    #[test]
    fn a_subject_is_known_after_its_final_task() {
        let extra = Objective { core: false, ..o("O3") };
        let all = [o("O1"), o("O2"), extra.clone(), Objective { retired: true, ..o("O4") }];
        let solid = [on(Read, Correct, &["O1"]), on(Read, Correct, &["O2"]), on(Predict, Correct, &["O1"]), on(Predict, Correct, &["O2"])];
        let task = |mark| QuizQuestion { r#final: true, ..on(Write, mark, &["O1", "O2"]) };
        let of = |more: &[&[QuizQuestion]]| {
            let d = decide(&all, &asked(more.concat()));
            (d.known, d.r#final, d.missing)
        };
        let passed = Some("Q5".to_owned());
        assert_eq!(of(&[&solid, &[task(Correct)]]), (true, passed.clone(), vec![]));
        assert_eq!(decide(&all, &asked(solid.to_vec())).counts, LevelCounts { new: 1, shaky: 0, solid: 2 });
        assert_eq!(of(&[&solid]), (false, None, vec![]));
        assert_eq!(of(&[&solid, &[task(Partly)]]).1, None);
        assert_eq!(of(&[&solid, &[hinted(task(Correct))]]).1, None);
        assert_eq!(of(&[&solid[..2], &[task(Correct)], &solid[2..]]), (false, None, vec![]));
        let own = QuizQuestion { r#final: true, ..on(Write, Correct, &["O1"]) };
        assert_eq!(of(&[&solid[..3], &[own]]), (false, None, vec!["O2".into()]));
        assert_eq!(of(&[&solid, &[task(Correct), on(Read, Wrong, &["O2"])]]), (false, passed, vec!["O2".into()]));
        assert!(!decide(&[extra], &asked(vec![task(Correct)])).known && !decide(&[], &[]).known);
        assert!(by(&all, &asked(solid.to_vec()), &Rule { r#final: false, ..RULE }).known);
    }
}
