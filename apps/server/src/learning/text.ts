// What a learning subject's thread is sent when it's made (HE-127): the subject, which its agent starts on. HE-125's
// task 4 says more, with the thread's real prompt.

export interface StartFacts {
  readonly name: string
  readonly scope: string
  /** Its guide's slug, if it has one already. */
  readonly guide: string | null
}

export const startMessage = (s: StartFacts): string =>
  `Start the subject "${s.name}".` +
  (s.scope === "" ? "" : `\n\nWhat it should cover, and what for: ${s.scope}`) +
  (s.guide === null
    ? "\n\nIt has no guide yet: propose its outline and objectives, then write one."
    : `\n\nIts guide is the Docs document \`${s.guide}\`: read it, then go on to the quiz.`)
