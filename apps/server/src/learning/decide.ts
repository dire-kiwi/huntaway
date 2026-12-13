import { isApplied, QuestionKind } from "@huntaway/contracts"
import type { Level, LevelCounts, Mark, ObjectiveNeeds } from "@huntaway/contracts"

export const RULE = { correct: 2, kinds: 2, applied: true, apart: 1, rest: 3, placement: { min: 4, max: 5 }, final: true } as const

export type Rule = {
  readonly correct: number
  readonly kinds: number
  readonly applied: boolean
  readonly apart: number
  readonly rest: number
  readonly placement: { readonly min: number; readonly max: number }
  readonly final: boolean
}

export interface RuleObjective<O extends string = string> {
  readonly id: O
  readonly core: boolean
  readonly kinds: ReadonlyArray<QuestionKind>
  readonly retired: boolean
}

export interface RuleQuestion<O extends string = string, Q extends string = string> {
  readonly id: Q
  readonly number: number
  readonly objectives: ReadonlyArray<O>
  readonly kind: QuestionKind
  readonly final: boolean
  readonly mark: Mark | null
  readonly hinted: boolean
}

export interface ObjectiveDecision<Q extends string = string> {
  readonly level: Level
  readonly counting: ReadonlyArray<Q>
  readonly needs: ObjectiveNeeds | null
}

export interface SubjectDecision<O extends string = string, Q extends string = string> {
  readonly objectives: ReadonlyMap<O, ObjectiveDecision<Q>>
  readonly counts: LevelCounts
  readonly missing: ReadonlyArray<O>
  readonly final: Q | null
  readonly known: boolean
}

const KIND_ORDER = QuestionKind.literals
interface Candidate<Q extends string> {
  readonly id: Q
  readonly at: number
  readonly kind: QuestionKind
}

const solidSet = <Q extends string>(candidates: ReadonlyArray<Candidate<Q>>, wantApplied: boolean, rule: Rule): ReadonlyArray<Candidate<Q>> | null => {
  const pick = (from: number, chosen: ReadonlyArray<Candidate<Q>>): ReadonlyArray<Candidate<Q>> | null => {
    if (chosen.length === rule.correct)
      return new Set(chosen.map((c) => c.kind)).size >= rule.kinds && (!wantApplied || chosen.some((c) => isApplied(c.kind))) ? chosen : null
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

const decideObjective = <O extends string, Q extends string>(
  objective: RuleObjective<O>,
  questions: ReadonlyArray<RuleQuestion<O, Q>>,
  rule: Rule,
): ObjectiveDecision<Q> => {
  const wantApplied = rule.applied && objective.kinds.some(isApplied)
  let asked = false
  let since: Array<Candidate<Q>> = []
  questions.forEach((q, at) => {
    if (!q.objectives.includes(objective.id) || q.mark === null || q.mark === "unanswered") return
    asked = true
    if (q.mark === "wrong") since = []
    else if (q.mark === "correct" && !q.hinted) since.push({ id: q.id, at, kind: q.kind })
  })
  const solid = solidSet(since, wantApplied, rule)
  if (solid !== null) return { level: "solid", counting: solid.map((c) => c.id), needs: null }
  const have = new Set(since.map((c) => c.kind))
  const applied = wantApplied && !since.some((c) => isApplied(c.kind))
  return {
    level: asked ? "shaky" : "new",
    counting: since.map((c) => c.id),
    needs: {
      answers: Math.max(1, rule.correct - since.length, rule.kinds - have.size, applied ? 1 : 0),
      other_than: have.size < rule.kinds ? KIND_ORDER.filter((k) => have.has(k)) : [],
      applied,
    },
  }
}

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
