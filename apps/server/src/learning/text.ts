import { fileRefText } from "@huntaway/contracts"
import type { GuideComment } from "@huntaway/contracts"

// What a learning subject's thread is sent (HE-127): its start message, the answers given on its question cards
// (HE-128), and the questions asked on its guide (HE-137).

export interface StartFacts {
  readonly name: string
  readonly scope: string
  /** A Docs document it refers to (its slug), if the user gave one. */
  readonly guide: string | null
  /** Whether it's a part of a project. One that isn't (HE-135) is learnt from sources the agent finds, not a repository. */
  readonly project: boolean
}

export const startMessage = (s: StartFacts): string =>
  `Start the subject "${s.name}".` +
  (s.scope === "" ? "" : `\n\nWhat it should cover, and what for: ${s.scope}`) +
  (s.project ? "" : "\n\nIt isn't a part of a project: there is no repository for it. Teach it from sources you find and read.") +
  "\n\nIt has no guide yet: propose its outline and objectives, then write one and publish it with `guide_publish`." +
  (s.guide === null
    ? ""
    : `\n\nThe Docs document \`${s.guide}\` is about it: read it first, and work from it where it's still true${s.project ? " of the code" : ""}.`)

// ---- questions on the guide (HE-137) -------------------------------------------------------------------------------

/** `C3`: a guide's question as the user and the agent say it. */
export const cid = (c: Pick<GuideComment, "number">): string => `C${c.number}`

/** A passage as it's quoted to the agent: each line after `> `. */
const quoted = (text: string): string =>
  text
    .split("\n")
    .map((l) => `> ${l}`)
    .join("\n")

/** Where a question is, in words: the page, and the file and lines of an editor's selection. */
const whereOf = (c: Pick<GuideComment, "page" | "anchor">): string => {
  const { file, start, end } = c.anchor
  if (file === undefined) return `on the page \`${c.page}\``
  const lines = start === undefined ? "" : end === undefined || end === start ? `, line ${start}` : `, lines ${start} to ${end}`
  return `in the editor on \`${fileRefText(file)}\`${lines}, on the page \`${c.page}\``
}

/** Where the user's own copy of a file is, in the thread's folder (`edits/repo/<path>`). */
export const editPath = (file: { readonly root: string; readonly path: string }): string => `edits/${file.root}/${file.path}`

/**
 * The message a question on the guide sends the agent, as the user's. `text` is the question, or what the user said
 * under it since; `edited`: the user has their own copy of the editor's file.
 */
export const guideQuestionText = (c: Pick<GuideComment, "number" | "page" | "quote" | "anchor">, text: string, again: boolean, edited: boolean): string =>
  `${again ? "More on" : "A question on"} the guide, ${cid(c)}, ${whereOf(c)}` +
  (c.quote === "" ? ":" : `, about:\n\n${quoted(c.quote)}\n`) +
  `\n${text}\n\n` +
  (edited && c.anchor.file !== undefined ? `Their own copy of the file, as they edited it, is \`${editPath(c.anchor.file)}\` in your folder.\n\n` : "") +
  `Answer with \`guide_answer\` (comment ${cid(c)}): your answer shows under that passage of the guide.`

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

/** HE-137: how a question's card the conversation moved past is closed when it's opened again under what was said since. */
export const REASKED_CARD = { outcome: "cancel", message: "Replaced by a later question" } as const

/** How a question's card is closed when the sitting ended (or it was marked unanswered) before it was answered. */
export const unansweredCard = { outcome: "cancel", message: "Not answered" } as const
