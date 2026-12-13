import { useAtom, useAtomSet, useAtomValue } from "@effect/atom-react"
import {
  backgroundIdle,
  dependencyQueued,
  isAssistant,
  isPenThreads,
  isStackThread,
  limitQueued,
  runningAgentSteers,
  sendingAtom,
  sendMessage,
  splitAttachments,
  stopTitle,
  unqueueMessage,
  withAttachments,
  type HostTask as Task,
} from "@huntaway/client"
import { clsx } from "clsx"
import { Cause } from "effect"
import { ArrowUp, Clock, ListEnd, Loader2, MessageSquare, Square, X } from "lucide-react"
import { useEffect, useLayoutEffect, useRef, useState } from "react"
import { useTouch } from "../../../narrow"
import { composerDraftAtom, composerDraftKey, composerUnsavedAtom } from "../../../state/drafts"
import { exitError, useMutation } from "../../../state/mutation"
import { lineRange, removeComments, useReview, withComments, type LineComment } from "../../changes/lineComments"
import { errorText } from "../../ui"
import { AttachButton, AttachmentList, DraftAttachments, useAttachmentDraft } from "../Attachments"
import { Dictation } from "../Dictation"
import { RefChips, RefMenu, useRefCompletion, useRefMentions } from "../RefCompletion"
import { RewindCommand, RewindNote } from "../Rewind"
import { isRewindCommand } from "../rewindCommand"
import { SkillHint, SkillMenu, useSkillMenu } from "../SkillMenu"
import { ModelEffort } from "./ModelEffort"
import { ModeSelect, useModeControl } from "./ModeSelect"
import { threadRef } from "./threadView"

function ComposerComments({ task, comments }: { task: Task; comments: ReadonlyArray<LineComment> }) {
  return (
    <div className="border-b border-line px-4 py-2" data-comments>
      <div className="mb-1.5 flex items-center gap-1.5 text-[11px] text-faint">
        <MessageSquare size={11} className="text-accent" />
        {comments.length === 1 ? "A comment" : `${comments.length} comments`} on the diff, sent with this message
      </div>
      <div className="flex flex-wrap gap-1.5">
        {comments.map((c) => (
          <span
            key={c.id}
            title={`${c.path}, ${lineRange(c)} (${c.source})\n\n${c.note}`}
            className="flex max-w-full min-w-0 items-center gap-1.5 rounded-md border border-line-strong bg-raised py-0.5 pr-0.5 pl-2 text-[11.5px]"
          >
            <span className="shrink-0 font-mono text-muted">
              {c.path.split("/").pop()}:{c.start === c.end ? c.start : `${c.start}–${c.end}`}
            </span>
            <span className="max-w-[28ch] min-w-0 truncate text-fg">{c.note}</span>
            <button
              onClick={() => removeComments(task.host_id, task.id, [c.id])}
              title="Remove the comment"
              className="flex h-4 w-4 shrink-0 items-center justify-center rounded text-faint hover:bg-white/10 hover:text-fg"
            >
              <X size={11} />
            </button>
          </span>
        ))}
      </div>
    </div>
  )
}

function QueuedMessage({ text, hostId }: { text: string; hostId: string }) {
  const { text: body, files } = splitAttachments(text)
  return (
    <>
      {body && <div className="line-clamp-4 text-[13px] whitespace-pre-wrap text-muted">{body}</div>}
      <AttachmentList hostId={hostId} files={files} className="mt-1" />
    </>
  )
}

function fitText(el: HTMLTextAreaElement | null) {
  if (!el) return
  el.style.height = "0px"
  el.style.height = `${Math.min(el.scrollHeight, 260)}px`
}

const failureOf = (result: { readonly _tag: string; readonly cause?: Cause.Cause<unknown> }): string | null =>
  result._tag === "Failure" && result.cause ? errorText(Cause.squash(result.cause)) : null

const roundBtn = "flex h-7 w-7 items-center justify-center rounded-full narrow:h-9 narrow:w-9"

export function Composer({ task, placeholder, onSend }: { task: Task; placeholder?: string | undefined; onSend?: (() => void) | undefined }) {
  const draftKey = composerDraftKey(task)
  const draftAtom = composerDraftAtom(draftKey)
  const ref = threadRef(task)
  const [draft, setDraft] = useAtom(draftAtom)
  const text = draft?.text ?? ""
  const setText = (change: string | ((cur: string) => string)) =>
    setDraft((d) => ({ text: typeof change === "function" ? change(d?.text ?? "") : change, files: d?.files ?? [] }))
  const unsaved = useAtomValue(composerUnsavedAtom(draftKey))
  const busy = useAtomValue(sendingAtom(ref)) > 0
  const send$ = useAtomSet(sendMessage(ref))
  const sendErr = failureOf(useAtomValue(sendMessage(ref)))
  const unqueue$ = useAtomSet(unqueueMessage(ref))
  const unqueueErr = failureOf(useAtomValue(unqueueMessage(ref)))
  const [err, setErr] = useState<string | null>(null)
  const [, stop] = useMutation("tasks.stop")
  const textarea = useRef<HTMLTextAreaElement>(null)
  const tabLeaves = useRef(false)
  const modeControl = useModeControl(task)
  const canSteer = runningAgentSteers(task)
  const touch = useTouch()
  const enter = touch ? "" : " (Enter)"
  const working = task.running && !backgroundIdle(task)
  const attach = useAttachmentDraft(task.host_id, draftAtom)
  const [rewinding, setRewinding] = useState(false)
  const rewind = () => {
    setText("")
    setRewinding(true)
  }
  const skills = useSkillMenu(task, text, setText, rewind)
  const [caret, setCaret] = useState<number | null>(null)
  const caretTo = useRef<number | null>(null)
  const placeCaret = (next: string, at: number) => {
    setText(next)
    setCaret(at)
    caretTo.current = at
  }
  const refs = useRefCompletion({ text, caret, owner: task, apply: placeCaret })
  const mentions = useRefMentions(text, task)
  const { comments } = useReview(task.host_id, task.id)
  useLayoutEffect(() => {
    if (caretTo.current == null) return
    textarea.current?.setSelectionRange(caretTo.current, caretTo.current)
    caretTo.current = null
  })
  const fitted = useRef<string | null>(null)
  useLayoutEffect(() => {
    if (fitted.current === text) return
    fitted.current = text
    fitText(textarea.current)
  }, [text])
  useEffect(() => {
    const el = textarea.current
    if (!el) return undefined
    const seen = { width: el.clientWidth }
    const ro = new ResizeObserver(() => {
      if (el.clientWidth === seen.width) return
      seen.width = el.clientWidth
      fitText(el)
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  const send = (queue = false) => {
    if (isRewindCommand(text)) return rewind()
    const files = attach.files
    const body = withAttachments(withComments(text, comments), files)
    if (busy || attach.uploading || (!body && (task.session_id || task.running))) return
    setErr(null)
    const ids = comments.map((c) => c.id)
    send$({ body, sent: text, files, draft: draftAtom, onSent: () => removeComments(task.host_id, task.id, ids), queue })
    onSend?.()
  }

  const shownErr = err ?? sendErr ?? unqueueErr ?? modeControl.err
  const canStartEmpty = task.kind === "task" && !task.session_id && !task.running && !isAssistant(task) && !isPenThreads(task) && !isStackThread(task)
  const hasContent = !!(text.trim() || attach.items.length || comments.length)
  return (
    <div className="shrink-0 px-5 pb-4 narrow:px-2 narrow:pb-2">
      <div className="mx-auto w-full max-w-3xl">
        <RewindNote task={task} />
        {rewinding && <RewindCommand task={task} onClose={() => setRewinding(false)} />}
        {shownErr && <div className="mb-2 text-xs text-red-400">{shownErr}</div>}
        {unsaved && (
          <div className="mb-2 text-xs text-amber-400">
            This browser couldn't save the draft (its storage may be full), so it's only kept until the page is closed or reloaded.
          </div>
        )}
        <div
          {...attach.dropProps}
          data-draft={text.trim() !== "" || attach.items.length > 0 || undefined}
          className={clsx("rounded-2xl border border-line-strong bg-panel-2 focus-within:border-accent/50", attach.dragging && "border-accent! bg-accent/5")}
        >
          {task.steering.map((s) => (
            <div key={s.id} className="flex items-start gap-2 border-b border-line py-2 pr-2 pl-4">
              <Loader2 size={12} className="mt-1 shrink-0 animate-spin text-faint" />
              <div className="min-w-0 flex-1">
                <QueuedMessage text={s.text} hostId={task.host_id} />
                <div className="mt-0.5 text-[11px] text-faint">
                  {s.from_agent ? "From another agent: " : "Sent: "}the agent reads it once it finishes its current step
                </div>
              </div>
            </div>
          ))}
          {task.queued_message && (
            <div className="flex items-start gap-2 border-b border-line py-2 pr-2 pl-4">
              <Clock size={12} className="mt-1 shrink-0 text-faint" />
              <div className="min-w-0 flex-1">
                <QueuedMessage text={task.queued_message} hostId={task.host_id} />
                <div className="mt-0.5 text-[11px] text-faint">
                  {task.running
                    ? "Queued: sends when the agent finishes its turn, or press Stop to send it now"
                    : dependencyQueued(task)
                      ? "Queued: sends when the agent starts, once the tasks it depends on are merged"
                      : limitQueued(task)
                        ? "Queued: sends when the agent carries on, once its usage limit resets"
                        : "Queued: sends with the next message"}
                </div>
              </div>
              <button
                onClick={() => {
                  setErr(null)
                  unqueue$(draftAtom)
                  textarea.current?.focus()
                }}
                title="Unqueue and edit"
                className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-faint hover:bg-white/5 hover:text-fg"
              >
                <X size={13} />
              </button>
            </div>
          )}
          {comments.length > 0 && <ComposerComments task={task} comments={comments} />}
          <SkillMenu menu={skills} />
          {skills.hint && <SkillHint item={skills.hint} />}
          <textarea
            ref={textarea}
            value={text}
            onChange={(e) => {
              setText(e.target.value)
              setCaret(e.target.selectionStart)
            }}
            onSelect={(e) => setCaret(e.currentTarget.selectionStart)}
            onFocus={(e) => setCaret(e.currentTarget.selectionStart)}
            onBlur={() => setCaret(null)}
            onPaste={attach.onPaste}
            onKeyDown={(e) => {
              if (skills.onKeyDown(e) || refs.onKeyDown(e)) return
              const leaving = tabLeaves.current
              tabLeaves.current = e.key === "Escape" || (leaving && e.key === "Shift")
              if (e.key === "Tab" && e.shiftKey && !leaving) {
                e.preventDefault()
                modeControl.cycle()
                return
              }
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && (!touch || e.ctrlKey || e.metaKey)) {
                e.preventDefault()
                send(e.altKey && working && canSteer)
              }
            }}
            rows={1}
            placeholder={
              comments.length > 0
                ? `Add a message to the comment${comments.length === 1 ? "" : "s"}, or press Enter to send ${comments.length === 1 ? "it" : "them"}…`
                : working
                  ? task.queued_message && !canSteer
                    ? "Add to the queued message…"
                    : canSteer
                      ? `Message the agent: it reads it after its current step${touch ? "" : ", or Alt+Enter to queue it for after its turn"}…`
                      : "Queue a message for when the agent finishes…"
                  : dependencyQueued(task) || limitQueued(task)
                    ? "Queue a message for when its agent starts…"
                    : (placeholder ?? (canStartEmpty ? "Add extra instructions, or press Enter to start" : "Reply to the agent…"))
            }
            className="block max-h-[260px] w-full resize-none bg-transparent px-4 pt-3 pb-1 text-[13.5px] text-fg placeholder:text-faint outline-none"
          />
          <RefMenu refs={refs} input={textarea} />
          <RefChips mentions={mentions} className="px-4 pt-1 pb-2" />
          <DraftAttachments draft={attach} hostId={task.host_id} className="px-4 pt-1 pb-2" />
          <div className="flex items-center gap-2 px-3 pb-2">
            <ModeSelect control={modeControl} running={task.running} />
            <ModelEffort task={task} />
            <span className="min-w-0 truncate text-[11px] text-faint narrow:hidden" title={task.session_id ?? undefined}>
              {task.session_id ? `session ${task.session_id.slice(0, 8)}` : "new session"}
            </span>
            <div className="ml-auto flex min-w-0 items-center gap-1.5">
              <Dictation field={textarea} onText={placeCaret} />
              <AttachButton draft={attach} />
              {working && canSteer && hasContent && (
                <button
                  onClick={() => send(true)}
                  disabled={busy || attach.uploading}
                  title={`Queue: send when the agent finishes its turn${touch ? "" : " (Alt+Enter)"}`}
                  className={clsx(roundBtn, "bg-white/10 text-fg hover:bg-white/15 disabled:text-faint")}
                >
                  <ListEnd size={14} />
                </button>
              )}
              {working && hasContent && (
                <button
                  onClick={() => send()}
                  disabled={busy || attach.uploading}
                  title={(canSteer ? "Send to the agent now" : "Queue") + enter}
                  className={clsx(roundBtn, "bg-accent-strong text-white hover:bg-accent disabled:bg-white/10 disabled:text-faint")}
                >
                  {busy ? <Loader2 size={14} className="animate-spin" /> : <ArrowUp size={15} />}
                </button>
              )}
              {working ? (
                <button
                  onClick={() => {
                    setErr(null)
                    void stop(task.host_id, { id: task.id }).then((exit) => {
                      const why = exitError(exit)
                      if (why !== null) setErr(`Couldn't stop the agent: ${why}`)
                    })
                  }}
                  title={stopTitle(task, canSteer)}
                  className={clsx(roundBtn, "bg-white/10 text-fg hover:bg-white/15")}
                >
                  <Square size={11} fill="currentColor" />
                </button>
              ) : (
                <button
                  onClick={() => send()}
                  disabled={busy || attach.uploading || (!hasContent && !canStartEmpty)}
                  title={`Send${enter}`}
                  className={clsx(roundBtn, "bg-accent-strong text-white hover:bg-accent disabled:bg-white/10 disabled:text-faint")}
                >
                  {busy ? <Loader2 size={14} className="animate-spin" /> : <ArrowUp size={15} />}
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}
