import { clsx } from "clsx"
import { useRef, type ReactNode } from "react"
import type { AttachmentDraft } from "../../task/Attachments"
import { RefChips, RefMenu, useRefCompletion, useRefMentions } from "../../task/RefCompletion"
import type { Completion } from "./useCompletion"
import type { EditorLayout } from "./useEditorLayout"
import type { EditorText } from "./useEditorText"
import type { Tokens } from "./useTokens"
import type { Where } from "./useWhere"
import { STYLE_PREFIX, styleText } from "../taskTokens"
import { TOKEN_HELP, type Suggestion } from "./words"

// The editor's text and the highlighting behind it are laid out alike, so the highlights line up with what's typed.
const EDITOR_TEXT = "m-0 px-2.5 py-2 text-[13px] leading-[1.6] whitespace-pre-wrap break-words"

/** The description, with its tokens highlighted behind it and the completion list for the one being typed. */
export function Editor({
  ed,
  completion,
  layout,
  where: { noProject, asGroup, target },
  tok: { tokens, taskType, docType },
  attach,
  autoFocus = true,
}: {
  ed: EditorText
  completion: Completion
  layout: EditorLayout
  where: Where
  tok: Tokens
  attach: AttachmentDraft
  autoFocus?: boolean | undefined
}) {
  const { description, setDescription, input, caret, setCaret, focused, setFocused, setClosedAt, completing, found, edit } = ed
  // `@` lists projects and tasks to put the key of (HA-303), as the agent of the profile it goes in names them.
  const refs = useRefCompletion({ text: description, caret: focused ? caret : null, owner: target, apply: edit })
  // The keys in it that name a project or task are marked as the tokens are, and listed with their names (HA-400).
  const mentions = useRefMentions(description, target).filter((m) => !found.some((t) => m.start < t.end && t.start < m.end))
  // Whether an option was picked out with the arrows since the last change to the text (see Enter below).
  const arrowed = useRef(false)
  const { matches, listOpen, setHl, lit, tokenHint } = completion
  // A pick may open another list (the styles, after `/output-style`), which isn't arrowed in yet.
  const pick = (s: Suggestion) => {
    arrowed.current = false
    completion.pick(s)
  }
  // The token being completed, while its list is open.
  const open = listOpen && completing ? completing : null
  const { mirror, marker, list, setScrolled } = layout
  const highlighted: ReactNode[] = []
  {
    let at = 0
    const marks = [
      ...found.map((t) => ({ at: t.start, token: t, mention: null })),
      ...mentions.map((m) => ({ at: m.start, token: null, mention: m })),
      ...(open ? [{ at: open.start, token: null, mention: null }] : []),
    ].toSorted((a, b) => a.at - b.at || (a.token || a.mention ? 1 : -1))
    for (const { token: t, mention, at: s } of marks) {
      highlighted.push(description.slice(at, s))
      if (mention) {
        highlighted.push(
          <span key={`m${s}`} data-mention={mention.item.value} className="rounded-[3px] bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30">
            {description.slice(mention.start, mention.end)}
          </span>,
        )
        at = mention.end
        continue
      }
      if (!t) {
        highlighted.push(<span key="caret" ref={marker} />)
        at = s
        continue
      }
      const known = tokens.find((x) => x.start === t.start)
      // The token being typed isn't marked until it's settled.
      const settled = !!known
      highlighted.push(
        <span
          key={t.start}
          className={clsx(
            settled && "rounded-[3px]",
            known?.value !== undefined
              ? "bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30"
              : settled && "bg-amber-500/10 text-amber-300 ring-1 ring-amber-500/30",
          )}
        >
          {description.slice(t.start, t.end)}
        </span>,
      )
      at = t.end
    }
    highlighted.push(description.slice(at))
  }

  return (
    <div
      className={clsx(
        "relative rounded-md border border-line bg-panel focus-within:border-accent/60 focus-within:ring-2 focus-within:ring-accent/15",
        attach.dragging && "border-accent/60 bg-accent/5",
      )}
    >
      <div ref={mirror} aria-hidden className={clsx(EDITOR_TEXT, "pointer-events-none absolute top-0 left-0 overflow-hidden text-fg")}>
        {highlighted}
        {"\n"}
      </div>
      <textarea
        ref={input}
        autoFocus={autoFocus}
        rows={8}
        spellCheck={false}
        aria-label="Description"
        placeholder={`${
          noProject
            ? "Ask anything, or describe what to try out or look into (markdown). Its agent works in its own folder, with no repository, and can use the board."
            : taskType === "scratch"
              ? "Ask anything about the project, or describe what to look into or try out (markdown). Its agent works in its own folder, reads the repository and can use the board."
              : docType === "plan"
                ? "Describe what to plan. Its agent looks into it and publishes a plan with docs that you iterate on together (markdown)."
                : docType === "artifact"
                  ? "Describe the artifact: what it's for and what it should show (markdown). Its agent designs it as a page and publishes it with docs."
                  : docType === "diagram"
                    ? "Describe what to diagram: the flow, structure or sequence to show (markdown). Its agent draws it and publishes it with docs."
                    : asGroup
                      ? "Describe the work. Its agent plans it across the group's projects and creates their tasks (markdown)."
                      : "Describe the task. This becomes the agent's instructions (markdown), and a title is written from it."
        } ${tokenHint}`}
        value={description}
        onChange={(e) => {
          setHl(0)
          arrowed.current = false
          setDescription(e.target.value)
          setCaret(e.target.selectionStart)
          setClosedAt(null)
        }}
        onSelect={(e) => setCaret(e.currentTarget.selectionStart)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onScroll={(e) => {
          if (mirror.current) mirror.current.scrollTop = e.currentTarget.scrollTop
          setScrolled(e.currentTarget.scrollTop)
        }}
        onKeyDown={(e) => {
          // While the `@` list is open, Enter and Tab pick from it.
          if (refs.onKeyDown(e)) return
          if (!open || e.nativeEvent.isComposing) return
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault()
            arrowed.current = true
            setHl((lit + (e.key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length)
          } else if (
            // A word prefix with nothing after it yet (`in:`, `from:`, `into:`) is often just English ("The errors are
            // in:"), so Enter there starts a new line, unless an option was arrowed to; Tab still picks.
            e.key === "Enter" &&
            open.prefix.endsWith(":") &&
            !open.query &&
            !arrowed.current
          ) {
            return
          } else if ((e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey) || (e.key === "Tab" && !e.shiftKey)) {
            e.preventDefault()
            const m = matches[lit]
            if (m) pick(m)
          } else if (e.key === "Escape") {
            // Closes the list, not the dialog.
            e.preventDefault()
            e.stopPropagation()
            setClosedAt(open.start)
          }
        }}
        onPaste={attach.onPaste}
        className={clsx(
          EDITOR_TEXT,
          "relative block w-full resize-y bg-transparent text-transparent caret-fg outline-none selection:bg-accent/30 placeholder:text-faint",
        )}
      />
      <RefMenu refs={refs} input={input} />
      {mentions.length > 0 && <RefChips mentions={mentions} className="border-t border-line px-2.5 py-1.5" />}
      {open && (
        <div
          ref={list}
          role="listbox"
          aria-label={TOKEN_HELP.find((h) => h.prefix === open.prefix)?.what}
          // Wider for the styles, whose `/output-style` takes most of a row.
          className={clsx(
            "fixed z-10 overflow-y-auto rounded-lg border border-line-strong bg-panel-2 p-1 shadow-xl shadow-black/50",
            open.prefix === STYLE_PREFIX ? "w-[26rem]" : "w-72",
          )}
          // Keeps the editor focused, so picking doesn't close the list first.
          onMouseDown={(e) => e.preventDefault()}
        >
          <div className="px-2 pt-1 pb-1 text-[10.5px] font-semibold tracking-wider text-faint uppercase">
            {
              {
                "/": "Type, label or command",
                "in:": "Where it goes",
                "!": "Model",
                "^": "Effort",
                "#": "Depends on",
                "from:": "Starts from",
                "into:": "Merges into",
                [STYLE_PREFIX]: "Output style",
              }[open.prefix]
            }
          </div>
          {matches.map((s, i) => (
            <button
              key={s.value}
              type="button"
              role="option"
              aria-selected={i === lit}
              title={s.hint}
              onMouseEnter={() => setHl(i)}
              onClick={() => pick(s)}
              className={clsx("flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-[12.5px]", i === lit ? "bg-raised text-fg" : "text-muted")}
            >
              <code className="shrink-0 font-mono text-[12px] text-accent">
                {open.prefix}
                {open.prefix === STYLE_PREFIX ? styleText(s.value) : s.value}
              </code>
              <span className="truncate">{s.label}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

/** The prefixes that can set something here, with an example of each: a click types it at the caret. */
export function Legend({ completion: { help, example, typePrefix } }: { completion: Completion }) {
  return (
    <div className="flex flex-wrap gap-x-3.5 gap-y-1 text-[11.5px] text-faint">
      {help.map((h) => (
        <button key={h.prefix} type="button" className="hover:text-muted" title={`Type ${h.prefix.trim()} for ${h.asks}`} onClick={() => typePrefix(h.prefix)}>
          <code className="font-mono text-muted">
            {h.prefix}
            {example[h.prefix]}
          </code>{" "}
          {h.what}
        </button>
      ))}
      {/* Not a token: what's picked is put in as the key of a task or project, for its agent to read (HA-303). */}
      <button type="button" className="hover:text-muted" title="Type @ to mention a task or project by its key" onClick={() => typePrefix("@")}>
        <code className="font-mono text-muted">@</code> mentions a task
      </button>
    </div>
  )
}
