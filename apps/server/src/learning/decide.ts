import { isApplied, QuestionKind } from "@huntaway/contracts"
import type { Level, LevelCounts, Mark, ObjectiveNeeds } from "@huntaway/contracts"

// The rule for knowing a subject (HE-125's plan, the quiz page; the `learning-quiz` skill's "The rule for knowing a
// subject"), as a pure function of a subject's objectives and questions. The agent judges each answer; this decides what
// the marks add up to, so a subject can't be made known by saying so. Levels are never stored: every read works them out
// again, so a change to `RULE` re-levels every subject at once.

/**
 * The rule's numbers: here, and in the skill's table (skills/learning-quiz/SKILL.md), and nowhere else. A first guess,
 * to be tried on Roadbook.
 */
export const RULE = {
  /** Correct answers without a hint that an objective needs to be solid. */
  correct: 2,
  /** Those answers are of at least this many different kinds. */
  kinds: 2,
  /** One of them is of an applied kind, if the objective lists an applied kind. */
  applied: true,
  /** At least this many other questions came between any two of them (not one straight after the other). */
  apart: 1,
  /** The agent doesn't choose an objective asked in the last this many questions, unless only those are left. */
  rest: 3,
  /** Questions in the placement, at the first sitting. */
  placement: { min: 4, max: 5 },
  /** The subject is known only once the final task is passed too. */
  final: true,
} as const

export type Rule = {
  readonly correct: number
  readonly kinds: number
  readonly applied: boolean
  readonly apart: number
  readonly rest: number
  readonly placement: { readonly min: number; readonly max: number }
  readonly final: boolean
}

/** What the rule reads of an objective. */
export interface RuleObjective<O extends string = string> {
  readonly id: O
  readonly core: boolean
  readonly kinds: ReadonlyArray<QuestionKind>
  readonly retired: boolean
}

/** What the rule reads of a question. */
export interface RuleQuestion<O extends string = string, Q extends string = string> {
  readonly id: Q
  /** Its place in the subject's questions: they're read in this order. */
  readonly number: number
  readonly objectives: ReadonlyArray<O>
  readonly kind: QuestionKind
  readonly final: boolean
  /** Null while it's open. */
  readonly mark: Mark | null
  readonly hinted: boolean
}

export interface ObjectiveDecision<Q extends string = string> {
  readonly level: Level
  /** The answers that count towards it: when solid, those that make it so; else its correct answers since its last wrong one. */
  readonly counting: ReadonlyArray<Q>
  /** What it still needs; null once solid. */
  readonly needs: ObjectiveNeeds | null
}

export interface SubjectDecision<O extends string = string, Q extends string = string> {
  /** Every objective's, retired ones too. */
  readonly objectives: ReadonlyMap<O, ObjectiveDecision<Q>>
  /** Its objectives at each level, the retired left out. */
  readonly counts: LevelCounts
  /** The core objectives (not retired) that aren't solid. */
  readonly missing: ReadonlyArray<O>
  /** The final task that passed: correct without a hint, asked once every core objective was solid. */
  readonly final: Q | null
  /** Every core objective is solid (there is one at least), and the final task passed. */
  readonly known: boolean
}

const KIND_ORDER = QuestionKind.literals

/** A correct answer that may count, with its place among all the subject's questions. */
interface Candidate<Q extends string> {
  readonly id: Q
  readonly at: number
  readonly kind: QuestionKind
}

/**
 * The first `rule.correct` of `candidates` (earliest first) that make an objective solid: of `rule.kinds` kinds at
 * least, each two `rule.apart` questions apart, one applied when `wantApplied`. Null when none do.
 */
const solidSet = <Q extends string>(candidates: ReadonlyArray<Candidate<Q>>, wantApplied: boolean, rule: Rule): ReadonlyArray<Candidate<Q>> | null => {
  const pick = (from: number, chosen: ReadonlyArray<Candidate<Q>>): ReadonlyArray<Candidate<Q>> | null => {
    if (chosen.length === rule.correct) {
      const kinds = new Set(chosen.map((c) => c.kind)).size
      return kinds >= rule.kinds && (!wantApplied || chosen.some((c) => isApplied(c.kind))) ? chosen : null
    }
    for (let i = from; i < candidates.length; i++) {
      const c = candidates[i]
      if (c === undefined || chosen.some((d) => Math.abs(d.at - c.at) - 1 < rule.apart)) continue
      const found = pick(i + 1, [...chosen, c])
      if (found !== null) return found
    }
    return null
  }
  return rule.correct <= 0 ? [] : pick(0, [])
}

/** One objective's level from the subject's questions (in order), as the rule has it. */
const decideObjective = <O extends string, Q extends string>(
  objective: RuleObjective<O>,
  questions: ReadonlyArray<RuleQuestion<O, Q>>,
  rule: Rule,
): ObjectiveDecision<Q> => {
  const wantApplied = rule.applied && objective.kinds.some(isApplied)
  let asked = false
  // Its correct answers without a hint since its last wrong one: a wrong answer ("I don't know" too) starts it again.
  let since: Array<Candidate<Q>> = []
  questions.forEach((q, at) => {
    if (!q.objectives.includes(objective.id) || q.mark === null || q.mark === "unanswered") return
    asked = true
    if (q.mark === "wrong") since = []
    // A partly right answer, and a right one with a hint, move nothing.
    else if (q.mark === "correct" && !q.hinted) since.push({ id: q.id, at, kind: q.kind })
  })
  const solid = solidSet(since, wantApplied, rule)
  if (solid !== null) return { level: "solid", counting: solid.map((c) => c.id), needs: null }
  const have = new Set(since.map((c) => c.kind))
  const applied = wantApplied && !since.some((c) => isApplied(c.kind))
  const needs: ObjectiveNeeds = {
    answers: Math.max(1, rule.correct - since.length, rule.kinds - have.size, applied ? 1 : 0),
    other_than: have.size < rule.kinds ? KIND_ORDER.filter((k) => have.has(k)) : [],
    applied,
  }
  return { level: asked ? "shaky" : "new", counting: since.map((c) => c.id), needs }
}

/** The levels and whether the subject is known, without the final task. */
const levelsOf = <O extends string, Q extends string>(
  objectives: ReadonlyArray<RuleObjective<O>>,
  questions: ReadonlyArray<RuleQuestion<O, Q>>,
  rule: Rule,
) => {
  const decided = new Map(objectives.map((o) => [o.id, decideObjective(o, questions, rule)] as const))
  const core = objectives.filter((o) => o.core && !o.retired)
  const missing = core.filter((o) => decided.get(o.id)?.level !== "solid").map((o) => o.id)
  return { decided, missing, allSolid: core.length > 0 && missing.length === 0 }
}

/**
 * What a subject's questions add up to (the rule on the plan's quiz page): each objective's level, what it still needs,
 * and whether the subject is known.
 *
 * - **New**: no marked answer on it yet. **Shaky**: asked, not solid.
 * - **Solid**: since its last wrong answer, `correct` right answers without a hint, of `kinds` different kinds, `apart`
 *   questions apart, one of them applied if the objective lists an applied kind (and `applied` says so).
 * - A wrong answer makes it shaky again: only the answers after it count. A partly right answer, a right one with a hint
 *   and an unanswered question move nothing.
 * - A question counts for every objective it was prepared to test.
 * - **Known**: every core objective that isn't retired is solid (and there is one), and a final task was passed (right,
 *   without a hint) that was asked once they all were (unless `final` is off).
 */
export const decide = <O extends string, Q extends string>(
  objectives: ReadonlyArray<RuleObjective<O>>,
  questions: ReadonlyArray<RuleQuestion<O, Q>>,
  rule: Rule = RULE,
): SubjectDecision<O, Q> => {
  const ordered = questions.toSorted((a, b) => a.number - b.number)
  const { decided, missing, allSolid } = levelsOf(objectives, ordered, rule)
  const counts = { new: 0, shaky: 0, solid: 0 }
  for (const o of objectives) {
    const level = decided.get(o.id)?.level
    if (!o.retired && level !== undefined) counts[level] += 1
  }
  const passed = ordered.findIndex((q, i) => q.final && q.mark === "correct" && !q.hinted && levelsOf(objectives, ordered.slice(0, i), rule).allSolid)
  const final = passed < 0 ? null : (ordered[passed]?.id ?? null)
  return { objectives: decided, counts, missing, final, known: allSolid && (!rule.final || final !== null) }
}
