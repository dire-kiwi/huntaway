//! The rule for knowing a subject (apps/server/src/learning/decide.ts; the `learning-quiz` skill's "The rule for
//! knowing a subject"), as a pure function of a subject's objectives and questions. The agent judges each answer; this
//! decides what the marks add up to, so a subject can't be made known by saying so. Levels are never stored: every
//! read works them out again, so a change to [`RULE`] re-levels every subject at once.

use std::collections::{BTreeMap, HashSet};

use huntaway_protocol::contracts::{Level, LevelCounts, Mark, ObjectiveNeeds, QuestionKind};
use huntaway_protocol::domain::learning::is_applied;

/// The questions in the placement, at the first sitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub min: i64,
    pub max: i64,
}

/// The rule's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// Correct answers without a hint that an objective needs to be solid.
    pub correct: usize,
    /// Those answers are of at least this many different kinds.
    pub kinds: usize,
    /// One of them is of an applied kind, if the objective lists an applied kind.
    pub applied: bool,
    /// At least this many other questions came between any two of them.
    pub apart: usize,
    /// The agent doesn't choose an objective asked in the last this many questions, unless only those are left.
    pub rest: usize,
    pub placement: Placement,
    /// The subject is known only once the final task is passed too.
    pub r#final: bool,
}

/// The rule's numbers: here, and in the skill's table (skills/learning-quiz/SKILL.md), and nowhere else.
pub const RULE: Rule = Rule {
    correct: 2,
    kinds: 2,
    applied: true,
    apart: 1,
    rest: 3,
    placement: Placement { min: 4, max: 5 },
    r#final: true,
};

/// What the rule reads of an objective.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleObjective {
    pub id: String,
    pub core: bool,
    pub kinds: Vec<QuestionKind>,
    pub retired: bool,
}

/// What the rule reads of a question.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleQuestion {
    pub id: String,
    /// Its place in the subject's questions: they're read in this order.
    pub number: i64,
    pub objectives: Vec<String>,
    pub kind: QuestionKind,
    pub r#final: bool,
    /// None while it's open.
    pub mark: Option<Mark>,
    pub hinted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveDecision {
    pub level: Level,
    /// The answers that count towards it: when solid, those that make it so; else its correct answers since its last
    /// wrong one.
    pub counting: Vec<String>,
    /// What it still needs; None once solid.
    pub needs: Option<ObjectiveNeeds>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubjectDecision {
    /// Every objective's, retired ones too.
    pub objectives: BTreeMap<String, ObjectiveDecision>,
    /// Its objectives at each level, the retired left out.
    pub counts: LevelCounts,
    /// The core objectives (not retired) that aren't solid, in the objectives' order.
    pub missing: Vec<String>,
    /// The final task that passed: correct without a hint, asked once every core objective was solid.
    pub r#final: Option<String>,
    /// Every core objective is solid (there is one at least), and the final task passed.
    pub known: bool,
}

/// A correct answer that may count, with its place among all the subject's questions.
#[derive(Debug, Clone)]
struct Candidate {
    id: String,
    at: usize,
    kind: QuestionKind,
}

/// The first `rule.correct` of `candidates` (earliest first) that make an objective solid: of `rule.kinds` kinds at
/// least, each two `rule.apart` questions apart, one applied when `want_applied`. None when none do.
fn solid_set(candidates: &[Candidate], want_applied: bool, rule: &Rule) -> Option<Vec<Candidate>> {
    fn pick(
        candidates: &[Candidate],
        from: usize,
        chosen: &mut Vec<Candidate>,
        want_applied: bool,
        rule: &Rule,
    ) -> bool {
        if chosen.len() == rule.correct {
            let kinds: HashSet<QuestionKind> = chosen.iter().map(|c| c.kind).collect();
            return kinds.len() >= rule.kinds
                && (!want_applied || chosen.iter().any(|c| is_applied(c.kind)));
        }
        for i in from..candidates.len() {
            let c = &candidates[i];
            // `Math.abs(d.at - c.at) - 1 < rule.apart`.
            if chosen
                .iter()
                .any(|d| (d.at.abs_diff(c.at) as i64) - 1 < rule.apart as i64)
            {
                continue;
            }
            chosen.push(c.clone());
            if pick(candidates, i + 1, chosen, want_applied, rule) {
                return true;
            }
            chosen.pop();
        }
        false
    }
    if rule.correct == 0 {
        return Some(vec![]);
    }
    let mut chosen = vec![];
    pick(candidates, 0, &mut chosen, want_applied, rule).then_some(chosen)
}

/// One objective's level from the subject's questions (in order), as the rule has it.
fn decide_objective(
    objective: &RuleObjective,
    questions: &[&RuleQuestion],
    rule: &Rule,
) -> ObjectiveDecision {
    let want_applied = rule.applied && objective.kinds.iter().any(|k| is_applied(*k));
    let mut asked = false;
    // Its correct answers without a hint since its last wrong one: a wrong answer ("I don't know" too) starts it again.
    let mut since: Vec<Candidate> = vec![];
    for (at, q) in questions.iter().enumerate() {
        if !q.objectives.contains(&objective.id) {
            continue;
        }
        let Some(mark) = q.mark else { continue };
        if mark == Mark::Unanswered {
            continue;
        }
        asked = true;
        if mark == Mark::Wrong {
            since.clear();
        } else if mark == Mark::Correct && !q.hinted {
            // A partly right answer, and a right one with a hint, move nothing.
            since.push(Candidate {
                id: q.id.clone(),
                at,
                kind: q.kind,
            });
        }
    }
    if let Some(solid) = solid_set(&since, want_applied, rule) {
        return ObjectiveDecision {
            level: Level::Solid,
            counting: solid.into_iter().map(|c| c.id).collect(),
            needs: None,
        };
    }
    let have: HashSet<QuestionKind> = since.iter().map(|c| c.kind).collect();
    let applied = want_applied && !since.iter().any(|c| is_applied(c.kind));
    let answers = [
        1,
        rule.correct as i64 - since.len() as i64,
        rule.kinds as i64 - have.len() as i64,
        i64::from(applied),
    ]
    .into_iter()
    .max()
    .unwrap_or(1);
    let other_than = if have.len() < rule.kinds {
        QuestionKind::ALL
            .iter()
            .copied()
            .filter(|k| have.contains(k))
            .collect()
    } else {
        vec![]
    };
    ObjectiveDecision {
        level: if asked { Level::Shaky } else { Level::New },
        counting: since.into_iter().map(|c| c.id).collect(),
        needs: Some(ObjectiveNeeds {
            answers,
            other_than,
            applied,
        }),
    }
}

struct Levels {
    decided: BTreeMap<String, ObjectiveDecision>,
    missing: Vec<String>,
    all_solid: bool,
}

/// The levels and whether the subject is known, without the final task.
fn levels_of(objectives: &[RuleObjective], questions: &[&RuleQuestion], rule: &Rule) -> Levels {
    let decided: BTreeMap<String, ObjectiveDecision> = objectives
        .iter()
        .map(|o| (o.id.clone(), decide_objective(o, questions, rule)))
        .collect();
    let core: Vec<&RuleObjective> = objectives.iter().filter(|o| o.core && !o.retired).collect();
    let missing: Vec<String> = core
        .iter()
        .filter(|o| decided.get(&o.id).map(|d| d.level) != Some(Level::Solid))
        .map(|o| o.id.clone())
        .collect();
    let all_solid = !core.is_empty() && missing.is_empty();
    Levels {
        decided,
        missing,
        all_solid,
    }
}

/// What a subject's questions add up to: each objective's level, what it still needs, and whether the subject is
/// known.
///
/// - **New**: no marked answer on it yet. **Shaky**: asked, not solid.
/// - **Solid**: since its last wrong answer, `correct` right answers without a hint, of `kinds` different kinds,
///   `apart` questions apart, one of them applied if the objective lists an applied kind (and `applied` says so).
/// - A wrong answer makes it shaky again: only the answers after it count. A partly right answer, a right one with a
///   hint and an unanswered question move nothing.
/// - A question counts for every objective it was prepared to test.
/// - **Known**: every core objective that isn't retired is solid (and there is one), and a final task was passed
///   (right, without a hint) that was asked once they all were (unless `final` is off).
pub fn decide(
    objectives: &[RuleObjective],
    questions: &[RuleQuestion],
    rule: &Rule,
) -> SubjectDecision {
    let mut ordered: Vec<&RuleQuestion> = questions.iter().collect();
    ordered.sort_by_key(|q| q.number);
    let Levels {
        decided,
        missing,
        all_solid,
    } = levels_of(objectives, &ordered, rule);
    let mut counts = LevelCounts {
        new: 0,
        shaky: 0,
        solid: 0,
    };
    for o in objectives {
        if o.retired {
            continue;
        }
        match decided.get(&o.id).map(|d| d.level) {
            Some(Level::New) => counts.new += 1,
            Some(Level::Shaky) => counts.shaky += 1,
            Some(Level::Solid) => counts.solid += 1,
            None => {}
        }
    }
    let passed = ordered.iter().enumerate().find(|(i, q)| {
        q.r#final
            && q.mark == Some(Mark::Correct)
            && !q.hinted
            && levels_of(objectives, &ordered[..*i], rule).all_solid
    });
    let r#final = passed.map(|(_, q)| q.id.clone());
    let known = all_solid && (!rule.r#final || r#final.is_some());
    SubjectDecision {
        objectives: decided,
        counts,
        missing,
        r#final,
        known,
    }
}

#[cfg(test)]
mod tests {
    //! decide.test.ts, line by line.
    use super::*;
    use QuestionKind as K;

    /// A core objective tested by Read, Pick and Predict (an applied kind).
    fn objective(id: &str) -> RuleObjective {
        RuleObjective {
            id: id.into(),
            core: true,
            kinds: vec![K::Read, K::Pick, K::Predict],
            retired: false,
        }
    }

    #[derive(Clone)]
    struct Asked {
        kind: QuestionKind,
        mark: Option<Mark>,
        on: Vec<&'static str>,
        hinted: bool,
        r#final: bool,
    }

    fn a(kind: QuestionKind, mark: Option<Mark>) -> Asked {
        Asked {
            kind,
            mark,
            on: vec!["O1"],
            hinted: false,
            r#final: false,
        }
    }

    fn on(mut x: Asked, on: &[&'static str]) -> Asked {
        x.on = on.to_vec();
        x
    }

    fn hinted(mut x: Asked) -> Asked {
        x.hinted = true;
        x
    }

    const C: Option<Mark> = Some(Mark::Correct);
    const W: Option<Mark> = Some(Mark::Wrong);
    const P: Option<Mark> = Some(Mark::Partly);

    fn questions(asked: &[Asked]) -> Vec<RuleQuestion> {
        asked
            .iter()
            .enumerate()
            .map(|(i, x)| RuleQuestion {
                id: format!("Q{}", i + 1),
                number: i as i64 + 1,
                objectives: x.on.iter().map(|s| s.to_string()).collect(),
                kind: x.kind,
                r#final: x.r#final,
                mark: x.mark,
                hinted: x.hinted,
            })
            .collect()
    }

    /// Another objective's question, to stand between two of O1's.
    fn other() -> Asked {
        on(a(K::Pick, C), &["O9"])
    }

    fn one_with(qs: &[RuleQuestion], o: RuleObjective) -> ObjectiveDecision {
        decide(std::slice::from_ref(&o), qs, &RULE).objectives[&o.id].clone()
    }

    fn one(qs: &[RuleQuestion]) -> ObjectiveDecision {
        one_with(qs, objective("O1"))
    }

    fn needs(answers: i64, other_than: &[QuestionKind], applied: bool) -> Option<ObjectiveNeeds> {
        Some(ObjectiveNeeds {
            answers,
            other_than: other_than.to_vec(),
            applied,
        })
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_rules_numbers_are_the_skills() {
        assert_eq!(
            (
                RULE.correct,
                RULE.kinds,
                RULE.applied,
                RULE.apart,
                RULE.rest,
                RULE.placement.min,
                RULE.placement.max,
                RULE.r#final
            ),
            (2, 2, true, 1, 3, 4, 5, true)
        );
    }

    #[test]
    fn new_until_an_answer_on_it_is_marked() {
        assert_eq!(
            one(&[]),
            ObjectiveDecision {
                level: Level::New,
                counting: vec![],
                needs: needs(2, &[], true)
            }
        );
        assert_eq!(
            one(&questions(&[
                a(K::Read, None),
                a(K::Pick, Some(Mark::Unanswered))
            ]))
            .level,
            Level::New
        );
        assert_eq!(one(&questions(&[other()])).level, Level::New);
    }

    #[test]
    fn shaky_once_asked_and_not_solid() {
        assert_eq!(
            one(&questions(&[a(K::Read, C)])),
            ObjectiveDecision {
                level: Level::Shaky,
                counting: ids(&["Q1"]),
                needs: needs(1, &[K::Read], true)
            }
        );
        assert_eq!(
            one(&questions(&[a(K::Read, W)])),
            ObjectiveDecision {
                level: Level::Shaky,
                counting: vec![],
                needs: needs(2, &[], true)
            }
        );
        assert_eq!(one(&questions(&[a(K::Read, P)])).level, Level::Shaky);
    }

    #[test]
    fn solid_with_two_correct_of_two_kinds_apart_one_applied() {
        assert_eq!(
            one(&questions(&[a(K::Read, C), other(), a(K::Predict, C)])),
            ObjectiveDecision {
                level: Level::Solid,
                counting: ids(&["Q1", "Q3"]),
                needs: None
            }
        );
    }

    #[test]
    fn not_solid_with_two_of_one_kind() {
        let d = one(&questions(&[a(K::Predict, C), other(), a(K::Predict, C)]));
        assert_eq!(
            (d.level, d.needs),
            (Level::Shaky, needs(1, &[K::Predict], false))
        );
    }

    #[test]
    fn not_solid_one_straight_after_the_other() {
        assert_eq!(
            one(&questions(&[a(K::Read, C), a(K::Predict, C)])).level,
            Level::Shaky
        );
        assert_eq!(
            one(&questions(&[
                a(K::Read, C),
                on(a(K::Pick, P), &["O2"]),
                a(K::Predict, C)
            ]))
            .level,
            Level::Solid
        );
        assert_eq!(
            one(&questions(&[
                a(K::Read, C),
                a(K::Predict, C),
                a(K::Predict, C)
            ]))
            .counting,
            ids(&["Q1", "Q3"])
        );
    }

    #[test]
    fn needs_an_applied_answer_only_when_listed() {
        let d = one(&questions(&[a(K::Read, C), other(), a(K::Pick, C)]));
        assert_eq!((d.level, d.needs), (Level::Shaky, needs(1, &[], true)));
        let mut unapplied = objective("O1");
        unapplied.kinds = vec![K::Read, K::Pick, K::Explain];
        assert_eq!(
            one_with(
                &questions(&[a(K::Read, C), other(), a(K::Pick, C)]),
                unapplied
            )
            .level,
            Level::Solid
        );
    }

    #[test]
    fn no_count_for_a_hinted_answer() {
        let d = one(&questions(&[
            a(K::Read, C),
            other(),
            hinted(a(K::Predict, C)),
        ]));
        assert_eq!((d.level, d.counting), (Level::Shaky, ids(&["Q1"])));
    }

    #[test]
    fn partly_moves_nothing() {
        assert_eq!(
            one(&questions(&[
                a(K::Read, C),
                a(K::Predict, P),
                a(K::Predict, C)
            ])),
            ObjectiveDecision {
                level: Level::Solid,
                counting: ids(&["Q1", "Q3"]),
                needs: None
            }
        );
    }

    #[test]
    fn wrong_starts_it_again() {
        let solid = vec![a(K::Read, C), other(), a(K::Predict, C)];
        let mut qs = solid.clone();
        qs.push(a(K::Read, W));
        let d = one(&questions(&qs));
        assert_eq!((d.level, d.counting), (Level::Shaky, vec![]));
        let mut again = solid.clone();
        again.extend([a(K::Pick, W), a(K::Read, C), other(), a(K::Predict, C)]);
        let d = one(&questions(&again));
        assert_eq!((d.level, d.counting), (Level::Solid, ids(&["Q5", "Q7"])));
        assert_eq!(
            one(&questions(&[
                a(K::Read, C),
                a(K::Read, W),
                other(),
                a(K::Predict, C)
            ]))
            .counting,
            ids(&["Q4"])
        );
    }

    #[test]
    fn counts_for_every_objective_listed() {
        let qs = questions(&[
            on(a(K::Read, C), &["O1", "O2"]),
            other(),
            on(a(K::Predict, C), &["O1", "O2"]),
        ]);
        let d = decide(&[objective("O1"), objective("O2")], &qs, &RULE);
        assert_eq!(
            (d.objectives["O1"].level, d.objectives["O2"].level),
            (Level::Solid, Level::Solid)
        );
    }

    #[test]
    fn reads_the_questions_in_their_order() {
        let mut qs = questions(&[a(K::Read, C), other(), a(K::Predict, C), a(K::Read, W)]);
        qs.reverse();
        assert_eq!(one(&qs).level, Level::Shaky);
    }

    #[test]
    fn follows_the_numbers() {
        let rule = Rule {
            correct: 3,
            kinds: 3,
            ..RULE
        };
        let qs = questions(&[
            a(K::Read, C),
            other(),
            a(K::Predict, C),
            other(),
            a(K::Pick, C),
        ]);
        assert_eq!(
            decide(&[objective("O1")], &qs[..3], &rule).objectives["O1"].level,
            Level::Shaky
        );
        assert_eq!(
            decide(&[objective("O1")], &qs, &rule).objectives["O1"].level,
            Level::Solid
        );
    }

    fn final_task(mark: Option<Mark>, hint: bool) -> Asked {
        Asked {
            kind: K::Write,
            mark,
            on: vec!["O1", "O2"],
            hinted: hint,
            r#final: true,
        }
    }

    fn subject_objectives() -> Vec<RuleObjective> {
        let mut extra = objective("O3");
        extra.core = false;
        vec![objective("O1"), objective("O2"), extra]
    }

    fn solid() -> Vec<Asked> {
        vec![
            on(a(K::Read, C), &["O1"]),
            on(a(K::Read, C), &["O2"]),
            on(a(K::Predict, C), &["O1"]),
            on(a(K::Predict, C), &["O2"]),
        ]
    }

    fn with(mut v: Vec<Asked>, more: &[Asked]) -> Vec<Asked> {
        v.extend_from_slice(more);
        v
    }

    #[test]
    fn known_when_every_core_is_solid_and_the_final_passed_after() {
        let d = decide(
            &subject_objectives(),
            &questions(&with(solid(), &[final_task(C, false)])),
            &RULE,
        );
        assert_eq!(
            (d.known, d.r#final.as_deref(), d.missing.len(), d.counts),
            (
                true,
                Some("Q5"),
                0,
                LevelCounts {
                    new: 1,
                    shaky: 0,
                    solid: 2
                }
            )
        );
    }

    #[test]
    fn not_known_before_the_final_nor_with_it_failed_or_hinted() {
        let d = decide(&subject_objectives(), &questions(&solid()), &RULE);
        assert_eq!((d.known, d.r#final), (false, None));
        assert!(
            !decide(
                &subject_objectives(),
                &questions(&with(solid(), &[final_task(P, false)])),
                &RULE
            )
            .known
        );
        assert!(
            !decide(
                &subject_objectives(),
                &questions(&with(solid(), &[final_task(C, true)])),
                &RULE
            )
            .known
        );
    }

    #[test]
    fn a_final_passed_before_every_core_was_solid_doesnt_count() {
        let s = solid();
        let early = questions(&[
            s[0].clone(),
            s[1].clone(),
            final_task(C, false),
            s[2].clone(),
            s[3].clone(),
        ]);
        let d = decide(&subject_objectives(), &early, &RULE);
        assert_eq!((d.known, d.r#final, d.missing.len()), (false, None, 0));
    }

    #[test]
    fn not_known_while_a_core_isnt_solid() {
        let s = solid();
        let mut f = final_task(C, false);
        f.on = vec!["O1"];
        let d = decide(
            &subject_objectives(),
            &questions(&[s[0].clone(), s[1].clone(), s[2].clone(), f]),
            &RULE,
        );
        assert_eq!((d.known, d.r#final, d.missing), (false, None, ids(&["O2"])));
    }

    #[test]
    fn not_known_once_a_core_goes_back_to_shaky_after_the_final() {
        let d = decide(
            &subject_objectives(),
            &questions(&with(
                solid(),
                &[final_task(C, false), on(a(K::Read, W), &["O2"])],
            )),
            &RULE,
        );
        assert_eq!(
            (d.known, d.r#final.as_deref(), d.missing),
            (false, Some("Q5"), ids(&["O2"]))
        );
    }

    #[test]
    fn retired_objectives_are_left_out() {
        let mut retired = subject_objectives();
        let mut o4 = objective("O4");
        o4.retired = true;
        retired.push(o4);
        let d = decide(
            &retired,
            &questions(&with(solid(), &[final_task(C, false)])),
            &RULE,
        );
        assert_eq!(
            (d.known, d.counts),
            (
                true,
                LevelCounts {
                    new: 1,
                    shaky: 0,
                    solid: 2
                }
            )
        );
        assert_eq!(d.objectives["O4"].level, Level::New);
    }

    #[test]
    fn not_known_with_no_core_objective() {
        let mut extra = objective("O1");
        extra.core = false;
        assert!(
            !decide(
                &[extra],
                &questions(&[
                    a(K::Read, C),
                    other(),
                    a(K::Predict, C),
                    final_task(C, false)
                ]),
                &RULE
            )
            .known
        );
        assert!(!decide(&[], &[], &RULE).known);
    }

    #[test]
    fn known_without_a_final_when_the_rule_doesnt_ask() {
        let rule = Rule {
            r#final: false,
            ..RULE
        };
        assert!(decide(&subject_objectives(), &questions(&solid()), &rule).known);
    }
}
