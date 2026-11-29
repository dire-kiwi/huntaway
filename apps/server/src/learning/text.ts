// What a learning subject's thread is sent when it's made (HE-127): the subject, which its agent starts on. HE-125's
// task 4 says more, with the thread's real prompt.

export interface StartFacts {
  readonly name: string
  readonly scope: string
  /** Its guide's slug, if it has one already. */
  readonly guide: string | null
  /** Whether it's a part of a project. One that isn't (HE-135) is learnt from sources the agent finds, not a repository. */
  readonly project: boolean
}

export const startMessage = (s: StartFacts): string =>
  `Start the subject "${s.name}".` +
  (s.scope === "" ? "" : `\n\nWhat it should cover, and what for: ${s.scope}`) +
  (s.project ? "" : "\n\nIt isn't a part of a project: there is no repository for it. Teach it from sources you find and read.") +
  (s.guide === null
    ? "\n\nIt has no guide yet: propose its outline and objectives, then write one."
    : `\n\nIts guide is the Docs document \`${s.guide}\`: read it, then go on to the quiz.`)

// ---- the question card (HE-128) ----------------------------------------------------------------------------------

/** What the user did on a question's card. */
export type CardAnswer = "hint" | "dont_know" | { readonly answer: string }

/** The message an answer on a question's card sends the agent, as the user's. */
export const answeredText = (number: number, given: CardAnswer): string => {
  if (given === "hint") return `Q${number}: a hint, please.`
  if (given === "dont_know") return `Q${number}: I don't know.`
  const answer = given.answer
  return answer.includes("\n") ? `Q${number}, my answer:\n\n${answer}` : `Q${number}, my answer: ${answer}`
}

/** How a question's card is closed once it's marked (the user answered in a message instead). */
export const MARKED_CARD = { outcome: "cancel", message: "Answered with a message instead" } as const

/** How a question's card still open is closed when the agent gives a hint: the card opens again with it. */
export const HINTED_CARD = { outcome: "cancel", message: "A hint was given: answer on the card below" } as const

/** How a question's card is closed when the sitting ended (or it was marked unanswered) before it was answered. */
export const unansweredCard = { outcome: "cancel", message: "Not answered" } as const
