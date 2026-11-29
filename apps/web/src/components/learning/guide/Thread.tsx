// HE-137: a question on a guide's page, under the passage it's about (docs/plan/16-learning.md, "Questions on the
// guide"): what was asked, the agent's answer once it has given one, more said under it, and the box a question is
// written in.
import { mutate } from "@huntaway/client"
import { awaitsAnswer, fileRefText, type GuideComment } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { Check, ChevronRight, CornerDownRight, Loader2, MessageCircleQuestion, RotateCcw, Trash2 } from "lucide-react"
import { useState, type KeyboardEvent } from "react"
import { exitError, useAction } from "../../../state/mutation"
import { Markdown } from "../../task/thread/Markdown"
import { Ago, Button, IconButton } from "../../ui"
import { useGuide, type Draft } from "./context"

/** A passage as it's shown over a question: one line of it. */
const brief = (text: string, max = 140): string => {
  const line = text.replace(/\s+/g, " ").trim()
  return line.length > max ? `${line.slice(0, max - 1)}…` : line
}

/** Where a question is, when it's in an editor: its file and lines. */
const placeOf = (anchor: GuideComment["anchor"] | Draft): string | null => {
  if (anchor.file === undefined) return null
  const lines =
    anchor.start === undefined ? "" : anchor.end === undefined || anchor.end === anchor.start ? `:${anchor.start}` : `:${anchor.start}-${anchor.end}`
  return `${fileRefText(anchor.file)}${lines}`
}

function Quote({ quote, place }: { quote: string; place: string | null }) {
  if (quote === "" && place === null) return null
  return (
    <div className="mb-2 border-l-2 border-accent/50 pl-2 text-[12px] text-muted">
      {place !== null && <div className="font-mono text-[11px] text-faint">{place}</div>}
      {quote !== "" && <div className={clsx(place !== null && "font-mono text-[11.5px]")}>{brief(quote)}</div>}
    </div>
  )
}

/** A box to write in: Ctrl+Enter sends, Escape gives up. */
function Box({
  placeholder,
  action,
  start = "",
  busy,
  error,
  onSend,
  onCancel,
}: {
  placeholder: string
  action: string
  start?: string | undefined
  busy: boolean
  error: string | null
  onSend: (text: string) => void
  onCancel: () => void
}) {
  const [text, setText] = useState(start)
  const ready = text.trim() !== "" && !busy
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready) onSend(text)
    else if (e.key === "Escape") onCancel()
  }
  return (
    <div className="space-y-2">
      <textarea
        autoFocus
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={onKey}
        placeholder={placeholder}
        rows={3}
        className="w-full resize-y rounded-md border border-line bg-bg px-2.5 py-2 text-[13px] text-fg outline-none placeholder:text-faint focus:border-accent/60"
      />
      {error !== null && <div className="text-[12px] text-red-400">{error}</div>}
      <div className="flex items-center gap-2">
        <Button size="sm" variant="primary" disabled={!ready} onClick={() => onSend(text)}>
          {busy && <Loader2 size={12} className="animate-spin" />} {action}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <span className="ml-auto text-[11px] text-faint">Ctrl+Enter</span>
      </div>
    </div>
  )
}

/** The box a new question is written in, under the block it's about. */
export function AskBox({ draft }: { draft: Draft }) {
  const { at, page, setDraft } = useGuide()
  const [state, run] = useAction()
  const [error, setError] = useState<string | null>(null)
  const send = (text: string) => {
    setError(null)
    const anchor = {
      ...(draft.before === undefined || draft.before === "" ? {} : { before: draft.before }),
      ...(draft.file === undefined ? {} : { file: draft.file }),
      ...(draft.start === undefined ? {} : { start: draft.start }),
      ...(draft.end === undefined ? {} : { end: draft.end }),
    }
    void run(mutate("learning.ask", at.host, { id: at.subject, question: { page, quote: draft.quote, anchor, text } })).then((exit) => {
      if (Exit.isSuccess(exit)) setDraft(null)
      else setError(exitError(exit) ?? "The question wasn't sent")
    })
  }
  return (
    <div className="not-prose my-3 rounded-lg border border-accent/40 bg-panel p-3" data-no-ask data-testid="guide-ask">
      <div className="mb-2 flex items-center gap-1.5 text-[12px] font-medium text-fg">
        <MessageCircleQuestion size={13} className="text-accent" /> Ask about this
      </div>
      <Quote quote={draft.quote} place={placeOf(draft)} />
      <Box
        placeholder="What do you want explained? The subject's agent answers here."
        action="Ask"
        start={draft.text}
        busy={state.busy}
        error={error}
        onSend={send}
        onCancel={() => setDraft(null)}
      />
    </div>
  )
}

/** A question with what was said under it. */
export function CommentThread({ comment }: { comment: GuideComment }) {
  const { at, canAsk, active, setActive } = useGuide()
  const [state, run] = useAction()
  const [open, setOpen] = useState(!comment.resolved)
  const [replying, setReplying] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const waiting = awaitsAnswer(comment)
  const [first] = comment.messages
  const act = <A, E>(effect: Parameters<typeof run<A, E>>[0], then?: () => void) => {
    setError(null)
    void run(effect).then((exit) => {
      if (Exit.isSuccess(exit)) then?.()
      else setError(exitError(exit) ?? "That didn't work")
    })
  }
  // Resolved: one line, until it's opened.
  if (comment.resolved && !open)
    return (
      <button
        type="button"
        onClick={() => setOpen(true)}
        data-no-ask
        className="not-prose my-2 flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left text-[12px] text-faint hover:bg-white/[0.03] hover:text-muted"
      >
        <ChevronRight size={12} className="shrink-0" />
        <Check size={12} className="shrink-0 text-emerald-400" />
        <span className="shrink-0 font-mono">C{comment.number}</span>
        <span className="truncate">{brief(first?.text ?? "", 100)}</span>
      </button>
    )
  return (
    <div
      className={clsx("not-prose my-3 rounded-lg border bg-panel p-3", active === comment.id ? "border-accent/60" : "border-line")}
      data-no-ask
      data-comment={comment.id}
      aria-label={`Question C${comment.number}`}
      onMouseEnter={() => setActive(comment.id)}
      onMouseLeave={() => setActive(null)}
    >
      <div className="mb-2 flex items-center gap-1.5 text-[11.5px] text-faint">
        <MessageCircleQuestion size={13} className="text-accent" />
        <span className="font-mono text-muted">C{comment.number}</span>
        {comment.resolved ? <span className="text-emerald-300">· resolved</span> : waiting ? <span>· waiting for the answer</span> : <span>· answered</span>}
        <span className="ml-auto flex items-center gap-0.5">
          {comment.resolved ? (
            <IconButton className="h-6 w-6" title="Open it again" onClick={() => act(mutate("learning.resolve", at.host, { id: comment.id, resolved: false }))}>
              <RotateCcw size={12} />
            </IconButton>
          ) : (
            <IconButton
              className="h-6 w-6"
              title="Resolve: fold it away"
              onClick={() => act(mutate("learning.resolve", at.host, { id: comment.id, resolved: true }), () => setOpen(false))}
            >
              <Check size={13} />
            </IconButton>
          )}
          <IconButton className="h-6 w-6" title="Delete the question" onClick={() => act(mutate("learning.removeComment", at.host, { id: comment.id }))}>
            <Trash2 size={12} />
          </IconButton>
        </span>
      </div>
      <Quote quote={comment.quote} place={placeOf(comment.anchor)} />
      <div className="space-y-2.5">
        {comment.messages.map((m) =>
          m.by === "user" ? (
            <div key={m.at} className="text-[13px] whitespace-pre-wrap text-fg">
              {m.text}
            </div>
          ) : (
            <div key={m.at} className="flex gap-2 rounded-md bg-white/[0.03] px-2.5 py-2 text-[13px]" data-testid="guide-answer">
              <CornerDownRight size={13} className="mt-1 shrink-0 text-accent" />
              <div className="min-w-0 flex-1">
                <Markdown text={m.text} code />
                <div className="mt-1 text-[11px] text-faint">
                  Answered <Ago at={m.at} />
                </div>
              </div>
            </div>
          ),
        )}
        {waiting && (
          <div className="flex items-center gap-1.5 text-[12px] text-muted">
            <Loader2 size={12} className="animate-spin" /> The subject&apos;s agent is answering…
          </div>
        )}
      </div>
      {error !== null && <div className="mt-2 text-[12px] text-red-400">{error}</div>}
      {canAsk &&
        (replying ? (
          <div className="mt-3">
            <Box
              placeholder="Say more, or ask again"
              action="Reply"
              busy={state.busy}
              error={null}
              onSend={(text) => act(mutate("learning.reply", at.host, { id: comment.id, text }), () => setReplying(false))}
              onCancel={() => setReplying(false)}
            />
          </div>
        ) : (
          <button type="button" className="mt-2 text-[12px] text-faint hover:text-accent" onClick={() => setReplying(true)}>
            Reply…
          </button>
        ))}
    </div>
  )
}
