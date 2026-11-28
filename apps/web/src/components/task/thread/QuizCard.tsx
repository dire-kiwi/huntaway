// HE-130: a quiz question's card in a learning thread (docs/plan/16-learning.md, The question card). The agent asked it
// with `quiz_ask` (or opened it again with a hint, `quiz_hint`): a board question whose metadata is a `QuizCard`, so the
// open, answered and moved-on rules are a board question's. Its prompt is Markdown with its code highlighted; by its
// kind, its options as chips, a text box, or a monospace box with the starter code in it; Answer, Hint and I don't know.
// Once the agent has marked it, the record (`learning.subject`) gives the mark, the feedback and the answer it expected.
import { useAtom, useAtomValue } from "@effect/atom-react"
import { query, type QueryResult } from "@huntaway/client"
import { QUIZ_DONT_KNOW, QUIZ_HINT, TaskId, type Mark, type QuestionKind, type QuizQuestion } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { GraduationCap, Lightbulb, Send } from "lucide-react"
import { memo, type KeyboardEvent } from "react"
import { flushSync } from "react-dom"
import { quizDraftAtom } from "../../../state/drafts"
import { useMutation } from "../../../state/mutation"
import { Button, Help, isSubmitShortcut, resultValue, SUBMIT_KEYS, Textarea } from "../../ui"
import { HighlightedCode } from "./HighlightedCode"
import { Markdown } from "./Markdown"
import { Frame, Outcome } from "./requestCards"
import type { QuizData } from "./threadModel"

/** Each kind as the card names it. */
export const KIND_LABEL: Readonly<Record<QuestionKind, string>> = {
  pick: "Pick",
  find: "Find",
  read: "Read",
  explain: "Explain",
  predict: "Predict",
  fix: "Fix",
  write: "Write",
}

/** A mark as the card and the subject's page say it, and its tone. */
export const MARK_SAID: Readonly<Record<Mark, { readonly text: string; readonly tone: "good" | "bad" | "plain" | "partly" }>> = {
  correct: { text: "correct", tone: "good" },
  partly: { text: "partly right", tone: "partly" },
  wrong: { text: "wrong", tone: "bad" },
  unanswered: { text: "not answered", tone: "plain" },
}

/** Whether a question is answered in code: a Write or Fix question, or one with starter code. */
export const isCodeQuestion = (q: { readonly kind: QuestionKind; readonly starter: string | null }): boolean =>
  q.starter !== null || q.kind === "write" || q.kind === "fix"

/** What indenting with Tab inserts. */
const INDENT = "  "

/**
 * Tab indents in a code box (the selected lines, or at the caret), Shift+Tab takes an indent off the selected lines.
 * Gives the new text and selection, or null to leave the key be.
 */
export function indented(text: string, start: number, end: number, outdent: boolean): { text: string; start: number; end: number } | null {
  const lineStart = text.lastIndexOf("\n", start - 1) + 1
  if (!outdent && start === end) return { text: text.slice(0, start) + INDENT + text.slice(end), start: start + INDENT.length, end: start + INDENT.length }
  const block = text.slice(lineStart, end)
  const lines = block.split("\n")
  const changed = lines.map((l) => (outdent ? l.replace(/^ {1,2}|^\t/, "") : INDENT + l))
  const first = (changed[0]?.length ?? 0) - (lines[0]?.length ?? 0)
  const next = changed.join("\n")
  return { text: text.slice(0, lineStart) + next + text.slice(end), start: Math.max(lineStart, start + first), end: end + next.length - block.length }
}

/** Read when the card isn't marked yet, so no query is made for it. */
const NOT_READ: Atom.Atom<QueryResult<"learning.subject">> = Atom.make(AsyncResult.initial())

/** The pill a mark shows as. */
export function MarkPill({ mark, hinted }: { mark: Mark; hinted?: boolean | undefined }) {
  const said = MARK_SAID[mark]
  const text = hinted && mark === "correct" ? "correct, with a hint" : said.text
  return said.tone === "partly" ? (
    <span className="ml-auto shrink-0 rounded bg-amber-500/10 px-1.5 py-0.5 text-[11px] text-amber-300">{text}</span>
  ) : (
    <Outcome tone={said.tone}>{text}</Outcome>
  )
}

export const QuizCard = memo(function QuizCard({
  id,
  data,
  hostId,
  taskId,
  movedOn,
}: {
  id: number
  data: QuizData
  hostId: string
  taskId: string
  movedOn: boolean
}) {
  const { card, prompt, status } = data
  const pending = status === "pending" && !movedOn
  const code = isCodeQuestion(card)
  const options = card.options ?? []
  // What's typed or picked, kept by the question until it's answered (state/drafts.ts `quizDraftAtom`).
  const [draft, setDraft] = useAtom(quizDraftAtom(card.question_id))
  const picked = options.length > 0 && draft !== null && options.includes(draft) ? draft : null
  const setPicked = (o: string | null) => setDraft(o)
  const text = options.length > 0 ? "" : (draft ?? card.starter ?? "")
  const setText = (t: string) => setDraft(t === (card.starter ?? "") ? null : t)
  const [{ busy, error }, answerQuestion] = useMutation("threads.answerQuestion")
  const answered = data.answer
  const askedHint = answered?.choices.includes(QUIZ_HINT) === true
  // The hinted card's record is the card opened again under it: its mark is that one's to show.
  const settled = status === "hinted" || askedHint
  const record = useAtomValue(pending || settled ? NOT_READ : query("learning.subject", hostId, { id: card.subject_id }))
  const question: QuizQuestion | undefined = resultValue(record)?.questions.find((q) => q.id === card.question_id)
  const marked = question?.mark != null && question.mark !== "unanswered" ? question : undefined
  // An answer (or I don't know) ends the draft; asking for a hint keeps it for the card opened again with the hint.
  const send = (choices: ReadonlyArray<string>, typed: string | null) =>
    void answerQuestion(hostId, { task_id: TaskId.make(taskId), request_id: `legacy:${id}`, choices, text: typed }).then((exit) => {
      if (Exit.isSuccess(exit) && !choices.includes(QUIZ_HINT)) setDraft(null)
    })
  const typedAnswer = code ? text : text.trim()
  const canAnswer = !busy && (options.length > 0 ? picked !== null : typedAnswer.trim() !== "" && typedAnswer !== (card.starter ?? ""))
  const answer = () => {
    if (!canAnswer) return
    if (options.length > 0 && picked !== null) send([picked], null)
    else send([], typedAnswer)
  }
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (isSubmitShortcut(e)) {
      e.preventDefault()
      answer()
      return
    }
    if (!code || e.key !== "Tab" || e.altKey || e.ctrlKey || e.metaKey) return
    const box = e.currentTarget
    const next = indented(box.value, box.selectionStart, box.selectionEnd, e.shiftKey)
    if (!next) return
    e.preventDefault()
    // The new text in at once, so the caret is put after the indent before the next key comes.
    flushSync(() => setText(next.text))
    box.setSelectionRange(next.start, next.end)
  }
  const objectives = card.objectives.join(", ")
  return (
    <Frame pending={pending} label={`Question ${card.number}`}>
      <div className="mb-1.5 flex items-center gap-2 text-[12px] text-faint">
        <GraduationCap size={14} className={pending ? "text-st-attention" : "text-faint"} />
        <span className="font-mono text-muted">Q{card.number}</span>
        <span>· {KIND_LABEL[card.kind]}</span>
        {card.final ? (
          <span className="rounded bg-accent/15 px-1.5 py-0.5 text-[11px] text-accent">Final task</span>
        ) : (
          objectives && <span title="The objectives it tests">· {objectives}</span>
        )}
        {marked?.mark ? (
          <MarkPill mark={marked.mark} hinted={marked.hinted} />
        ) : status === "answered" ? (
          <Outcome tone="plain">{askedHint ? "hint asked for" : "waiting for the mark"}</Outcome>
        ) : status === "hinted" ? (
          <Outcome tone="plain">hint given below</Outcome>
        ) : status === "replied" ? (
          <Outcome tone="plain">answered in the thread</Outcome>
        ) : (
          (status === "unanswered" || status === "replaced" || status === "expired" || (status === "pending" && movedOn)) && (
            <Outcome tone="plain">not answered</Outcome>
          )
        )}
      </div>
      <div className={clsx("text-[13.5px]", !pending && "opacity-90")}>
        <Markdown text={prompt} code />
      </div>
      {card.hint !== undefined && (
        <div className="mt-2 flex gap-2 rounded-md border border-amber-500/25 bg-amber-500/[0.06] px-3 py-2 text-[13px]" data-testid="quiz-hint">
          <Lightbulb size={14} className="mt-0.5 shrink-0 text-amber-300" />
          <div className="min-w-0 flex-1">
            <Markdown text={card.hint} code />
          </div>
        </div>
      )}
      {pending && (
        <div className="mt-3 space-y-2.5">
          {options.length > 0 ? (
            <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={`Q${card.number}'s options`}>
              {options.map((o) => (
                <button
                  key={o}
                  type="button"
                  role="radio"
                  aria-checked={picked === o}
                  disabled={busy}
                  onClick={() => setPicked(picked === o ? null : o)}
                  className={clsx(
                    "rounded-full border px-3 py-1 text-left text-[13px] transition-colors",
                    picked === o ? "border-accent bg-accent/15 text-fg" : "border-line bg-raised text-muted hover:border-line-strong hover:text-fg",
                  )}
                >
                  {o}
                </button>
              ))}
            </div>
          ) : (
            <Textarea
              aria-label={code ? "Your code" : "Your answer"}
              value={text}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={onKey}
              disabled={busy}
              spellCheck={!code}
              rows={code ? Math.min(18, Math.max(6, text.split("\n").length + 1)) : 3}
              placeholder={code ? "Your code" : "Your answer"}
              className={clsx(code && "font-mono text-[12.5px] leading-[1.5] [tab-size:4]")}
              data-draft={text !== (card.starter ?? "") ? true : undefined}
            />
          )}
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="primary" disabled={!canAnswer} onClick={answer} title={`Send your answer (${SUBMIT_KEYS})`}>
              <Send size={12} /> Answer
            </Button>
            <Button size="sm" disabled={busy} onClick={() => send([QUIZ_HINT], null)} title="The agent gives a hint; a right answer then counts as hinted">
              <Lightbulb size={12} /> Hint
            </Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => send([QUIZ_DONT_KNOW], null)} title="The agent explains, and asks it again later">
              I don&apos;t know
            </Button>
            <Help label="Answering">
              Your answer goes to the agent as your message, and it marks it against the answer it worked out from the code before asking. A card is answered
              once. Hint: the agent gives one, and a right answer then doesn&apos;t count towards the objective. I don&apos;t know is marked wrong: the agent
              explains, and the question comes back later in another form. You can also reply in the thread instead.
              {code && " Tab indents, Shift+Tab takes an indent off."}
            </Help>
          </div>
        </div>
      )}
      {!pending && answered && !askedHint && <GivenAnswer answer={answered} code={code} language={card.language} />}
      {marked && <MarkedFeedback question={marked} code={code} />}
      {error && <div className="mt-1.5 text-xs text-red-400">{error}</div>}
    </Frame>
  )
})

/** What was answered on the card: the option picked, the text, the code, or "I don't know". */
function GivenAnswer({ answer, code, language }: { answer: NonNullable<QuizData["answer"]>; code: boolean; language: string | null }) {
  if (answer.choices.includes(QUIZ_DONT_KNOW)) return <div className="mt-2 text-[13px] text-muted italic">I don&apos;t know.</div>
  const given = [...answer.choices, ...(answer.text === null ? [] : [answer.text])].join("\n")
  if (given === "") return null
  return (
    <div className="mt-2">
      <div className="mb-1 text-[11.5px] text-faint">Your answer</div>
      {code ? (
        <HighlightedCode text={given} lang={language} />
      ) : (
        <div className="rounded-md border-l-2 border-line-strong bg-white/[0.03] px-3 py-1.5 text-[13px] whitespace-pre-wrap text-muted">{given}</div>
      )}
    </div>
  )
}

/** Once marked: the feedback, and the answer the agent expected (sent only once it's marked). */
export function MarkedFeedback({ question, code }: { question: QuizQuestion; code: boolean }) {
  return (
    <div className="mt-2.5 space-y-2 border-t border-line pt-2.5" data-testid="quiz-marked">
      {question.feedback && (
        <div className="text-[13px]">
          <Markdown text={question.feedback} code />
        </div>
      )}
      {question.expected && (
        <details className="text-[12.5px]">
          <summary className="cursor-pointer text-faint hover:text-muted">The answer it expected</summary>
          <div className="mt-1.5">
            {code && !question.expected.includes("```") ? (
              <HighlightedCode text={question.expected} lang={question.language} />
            ) : (
              <Markdown text={question.expected} code />
            )}
          </div>
        </details>
      )}
    </div>
  )
}
