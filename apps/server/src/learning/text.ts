import { fileRefText } from "@huntaway/contracts"
import type { GuideComment } from "@huntaway/contracts"

export interface StartFacts {
  readonly name: string
  readonly scope: string
  readonly guide: string | null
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

export const cid = (c: Pick<GuideComment, "number">): string => `C${c.number}`

const quoted = (text: string): string =>
  text
    .split("\n")
    .map((l) => `> ${l}`)
    .join("\n")

const whereOf = (c: Pick<GuideComment, "page" | "anchor">): string => {
  const { file, start, end } = c.anchor
  if (file === undefined) return `on the page \`${c.page}\``
  const lines = start === undefined ? "" : end === undefined || end === start ? `, line ${start}` : `, lines ${start} to ${end}`
  return `in the editor on \`${fileRefText(file)}\`${lines}, on the page \`${c.page}\``
}

export const editPath = (file: { readonly root: string; readonly path: string }): string => `edits/${file.root}/${file.path}`

export const guideQuestionText = (c: Pick<GuideComment, "number" | "page" | "quote" | "anchor">, text: string, again: boolean, edited: boolean): string =>
  `${again ? "More on" : "A question on"} the guide, ${cid(c)}, ${whereOf(c)}` +
  (c.quote === "" ? ":" : `, about:\n\n${quoted(c.quote)}\n`) +
  `\n${text}\n\n` +
  (edited && c.anchor.file !== undefined ? `Their own copy of the file, as they edited it, is \`${editPath(c.anchor.file)}\` in your folder.\n\n` : "") +
  `Answer with \`guide_answer\` (comment ${cid(c)}): your answer shows under that passage of the guide.`

export type CardAnswer = "hint" | "dont_know" | { readonly answer: string }

export const answeredText = (number: number, given: CardAnswer): string => {
  if (given === "hint") return `Q${number}: a hint, please.`
  if (given === "dont_know") return `Q${number}: I don't know.`
  return given.answer.includes("\n") ? `Q${number}, my answer:\n\n${given.answer}` : `Q${number}, my answer: ${given.answer}`
}

export const MARKED_CARD = { outcome: "cancel", message: "Answered with a message instead" } as const
export const HINTED_CARD = { outcome: "cancel", message: "A hint was given: answer on the card below" } as const
export const REASKED_CARD = { outcome: "cancel", message: "Replaced by a later question" } as const
export const unansweredCard = { outcome: "cancel", message: "Not answered" } as const
