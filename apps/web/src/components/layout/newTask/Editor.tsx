import { clsx } from "clsx"
import { Cpu, Feather, Folder, FolderGit2, Gauge, GitBranch, GitMerge, Link2, NotebookPen, X } from "lucide-react"
import { useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { documentInfo, SCRATCH_TYPE } from "../../task/documentInfo"
import { RefChips, RefMenu, useRefCompletion, useRefMentions } from "../../task/RefCompletion"
import { sameHarness } from "../harnesses"
import { STYLE_PREFIX, styleText, type TokenPrefix } from "../taskTokens"
import { isLabelWord, TOKEN_HELP, type NewTaskState, type Suggestion } from "./useNewTask"

const EDITOR_TEXT = "m-0 px-2.5 py-2 text-[13px] leading-[1.6] whitespace-pre-wrap break-words"

export function Editor({ s }: { s: NewTaskState }) {
  const { description, setDescription, input, caret, setCaret, focused, setFocused, setClosedAt, completing, found, edit } = s
  const { matches, listOpen, setHl, lit, tokenHint, tokens, taskType, noProject, asGroup, target, attach, autoOpen } = s
  const refs = useRefCompletion({ text: description, caret: focused ? caret : null, owner: target, apply: edit })
  const mentions = useRefMentions(description, target).filter((m) => !found.some((t) => m.start < t.end && t.start < m.end))
  const arrowed = useRef(false)
  const mirror = useRef<HTMLDivElement>(null)
  const marker = useRef<HTMLSpanElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const [, setScrolled] = useState(0)

  useLayoutEffect(() => {
    const ta = input.current
    const m = mirror.current
    if (!ta || !m) return undefined
    const fit = () => {
      m.style.width = `${ta.clientWidth}px`
      m.style.height = `${ta.clientHeight}px`
      m.scrollTop = ta.scrollTop
    }
    fit()
    const ro = new ResizeObserver(fit)
    ro.observe(ta)
    return () => ro.disconnect()
  }, [input])

  useLayoutEffect(() => {
    if (mirror.current && input.current) mirror.current.scrollTop = input.current.scrollTop
  })

  useLayoutEffect(() => {
    if (!listOpen) return undefined
    const place = (rendered = false) => {
      const k = marker.current
      const ta = input.current
      const l = list.current
      if (!k || !ta || !l) return
      const at = k.getBoundingClientRect()
      const box = ta.getBoundingClientRect()
      const below = window.innerHeight - at.bottom - 10
      const above = at.top - 10
      const up = l.scrollHeight > below && above > below
      l.style.maxHeight = `${Math.max(80, up ? above : below)}px`
      l.style.top = `${up ? Math.max(8, at.top - 2 - l.offsetHeight) : at.bottom + 2}px`
      l.style.left = `${Math.max(box.left, Math.min(at.left, box.left + ta.clientWidth - l.offsetWidth))}px`
      if (!rendered) return
      const active = l.querySelector<HTMLElement>("[aria-selected=true]")
      if (active && active.offsetTop < l.scrollTop) l.scrollTop = active.offsetTop
      else if (active && active.offsetTop + active.offsetHeight > l.scrollTop + l.clientHeight)
        l.scrollTop = active.offsetTop + active.offsetHeight - l.clientHeight
    }
    place(true)
    const move = () => place()
    window.addEventListener("scroll", move, true)
    window.addEventListener("resize", move)
    return () => {
      window.removeEventListener("scroll", move, true)
      window.removeEventListener("resize", move)
    }
  })

  const pick = (item: Suggestion) => {
    arrowed.current = false
    s.pickSuggestion(item)
  }
  const open = listOpen && completing ? completing : null
  const highlighted: ReactNode[] = []
  let at = 0
  const marks = [
    ...found.map((t) => ({ at: t.start, token: t, mention: null })),
    ...mentions.map((m) => ({ at: m.start, token: null, mention: m })),
    ...(open ? [{ at: open.start, token: null, mention: null }] : []),
  ].toSorted((a, b) => a.at - b.at || (a.token || a.mention ? 1 : -1))
  for (const { token: t, mention, at: pos } of marks) {
    highlighted.push(description.slice(at, pos))
    if (mention) {
      highlighted.push(
        <span key={`m${pos}`} data-mention={mention.item.value} className="rounded-[3px] bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30">
          {description.slice(mention.start, mention.end)}
        </span>,
      )
      at = mention.end
    } else if (!t) {
      highlighted.push(<span key="caret" ref={marker} />)
      at = pos
    } else {
      const known = tokens.find((x) => x.start === t.start)
      highlighted.push(
        <span
          key={t.start}
          className={clsx(
            !!known && "rounded-[3px]",
            known?.value !== undefined
              ? "bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30"
              : !!known && "bg-amber-500/10 text-amber-300 ring-1 ring-amber-500/30",
          )}
        >
          {description.slice(t.start, t.end)}
        </span>,
      )
      at = t.end
    }
  }
  highlighted.push(description.slice(at))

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
        autoFocus={!autoOpen}
        rows={8}
        spellCheck={false}
        aria-label="Description"
        placeholder={`${
          noProject
            ? "Ask anything, or describe what to try out or look into (markdown). Its agent works in its own folder, with no repository, and can use the board."
            : taskType === "scratch"
              ? "Ask anything about the project, or describe what to look into or try out (markdown). Its agent works in its own folder, reads the repository and can use the board."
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
          if (refs.onKeyDown(e) || !open || e.nativeEvent.isComposing) return
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault()
            arrowed.current = true
            setHl((lit + (e.key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length)
          } else if (e.key === "Enter" && open.prefix.endsWith(":") && !open.query && !arrowed.current) {
            return
          } else if ((e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey) || (e.key === "Tab" && !e.shiftKey)) {
            e.preventDefault()
            const m = matches[lit]
            if (m) pick(m)
          } else if (e.key === "Escape") {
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
          className={clsx(
            "fixed z-10 overflow-y-auto rounded-lg border border-line-strong bg-panel-2 p-1 shadow-xl shadow-black/50",
            open.prefix === STYLE_PREFIX ? "w-[26rem]" : "w-72",
          )}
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
          {matches.map((m, i) => (
            <button
              key={m.value}
              type="button"
              role="option"
              aria-selected={i === lit}
              title={m.hint}
              onMouseEnter={() => setHl(i)}
              onClick={() => pick(m)}
              className={clsx("flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-[12.5px]", i === lit ? "bg-raised text-fg" : "text-muted")}
            >
              <code className="shrink-0 font-mono text-[12px] text-accent">
                {open.prefix}
                {open.prefix === STYLE_PREFIX ? styleText(m.value) : m.value}
              </code>
              <span className="truncate">{m.label}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

export function Legend({ s: { help, example, typePrefix } }: { s: NewTaskState }) {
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
      <button type="button" className="hover:text-muted" title="Type @ to mention a task or project by its key" onClick={() => typePrefix("@")}>
        <code className="font-mono text-muted">@</code> mentions a task
      </button>
    </div>
  )
}

function ReadsChip({
  icon,
  label,
  title,
  onRemove,
  removeTitle = "Remove",
  dashed,
}: {
  icon?: ReactNode | undefined
  label: ReactNode
  title?: string | undefined
  onRemove?: (() => void) | undefined
  removeTitle?: string | undefined
  dashed?: boolean | undefined
}) {
  return (
    <span
      title={title}
      className={clsx(
        "inline-flex h-6 max-w-64 items-center gap-1 rounded-md border px-1.5 text-[12px]",
        dashed ? "border-dashed border-line-strong pr-2 text-faint" : "border-line bg-panel-2 text-fg",
      )}
    >
      {icon && <span className="shrink-0 text-accent">{icon}</span>}
      <span className="truncate">{label}</span>
      {onRemove && (
        <button
          type="button"
          className="-mr-0.5 shrink-0 rounded p-0.5 text-faint hover:bg-white/5 hover:text-fg"
          title={removeTitle}
          aria-label={removeTitle}
          onClick={onRemove}
        >
          <X size={11} />
        </button>
      )}
    </span>
  )
}

export function ReadsAs({ s }: { s: NewTaskState }) {
  const { scratch, group, typeTabs, noProject, asGroup, project, model, setModel, ownModels, configObj, inherited, setEffort, hostSettings, modelList } = s
  const { tokens, taskType, labels, untoken, named, runLabel, harnessOf, fanout, runs, pickedEffort, dependsOn, depTasks, depKey } = s
  const { startFrom, fromTask, codeTask, mergesInto, intoKey, styleOk, outputStyle, inheritedStyle } = s
  const setBy = (prefix: TokenPrefix) => tokens.some((t) => t.prefix === prefix && t.value !== undefined)
  const removeKind = (prefix: TokenPrefix) => () => untoken((t) => t.prefix === prefix && !(prefix === "/" && isLabelWord(t.value)))
  const typeSet = tokens.some((t) => t.prefix === "/" && t.value !== undefined && !isLabelWord(t.value))
  const typeInfo = typeTabs.find((t) => t.id === taskType)
  const modelLabel = (m: string) => modelList.find((x) => x.id === m)?.label ?? m
  return (
    <div className="flex flex-wrap items-center gap-1.5 text-[12px] text-faint" aria-label="Reads as">
      <span className="mr-0.5">Reads as</span>
      {typeInfo && (
        <ReadsChip
          icon={asGroup ? <Folder size={12} /> : typeInfo.id === "scratch" ? SCRATCH_TYPE.icon : <FolderGit2 size={12} />}
          label={asGroup ? "Group task" : typeInfo.label}
          title={typeInfo.hint}
          onRemove={typeSet ? removeKind("/") : undefined}
          removeTitle="Remove the type"
        />
      )}
      {labels.map((l) => (
        <ReadsChip
          key={l}
          icon={documentInfo(l).icon}
          label={documentInfo(l).label}
          title={documentInfo(l).hint}
          onRemove={() => untoken((t) => t.prefix === "/" && t.value === l)}
          removeTitle="Remove the label"
        />
      ))}
      <ReadsChip
        icon={noProject ? <NotebookPen size={12} /> : asGroup ? <Folder size={12} /> : <FolderGit2 size={12} />}
        label={noProject ? `No project (${scratch?.name})` : asGroup ? group : project?.name}
        onRemove={setBy("in:") ? removeKind("in:") : undefined}
        removeTitle="Go back to where it started"
      />
      {named.length ? (
        named.map((h) => (
          <ReadsChip
            key={`${h.config}/${h.model}`}
            icon={<Cpu size={12} />}
            label={runLabel(h)}
            onRemove={() => untoken((t) => t.prefix === "!" && sameHarness(harnessOf(t.value), h))}
            removeTitle={fanout ? "Don't make a task with this model" : "Remove the model"}
          />
        ))
      ) : model ? (
        <ReadsChip
          icon={<Cpu size={12} />}
          label={modelLabel(runs[0]?.model || model)}
          title={
            ownModels && !runs[0]?.model
              ? `A Claude model, which ${configObj?.agent === "codex" ? "Codex" : "an ACP agent"} doesn't run: it uses the default`
              : undefined
          }
          onRemove={() => setModel("")}
          removeTitle="Use the default model"
        />
      ) : (
        <ReadsChip dashed label={inherited ? `default model (${inherited})` : "default model"} />
      )}
      {pickedEffort ? (
        <ReadsChip
          icon={<Gauge size={12} />}
          label={`${pickedEffort} effort`}
          onRemove={setBy("^") ? removeKind("^") : () => setEffort("")}
          removeTitle={setBy("^") ? "Remove the effort" : "Use the default effort"}
        />
      ) : (
        <ReadsChip
          dashed
          label={hostSettings?.default_effort ? `default effort (${hostSettings.default_effort})` : "default effort"}
          onRemove={setBy("^") ? removeKind("^") : undefined}
        />
      )}
      {outputStyle !== undefined ? (
        <ReadsChip
          icon={<Feather size={12} />}
          label={`${outputStyle} style`}
          title="The output style its Claude agent writes its replies in (Claude Code's /output-style)"
          onRemove={removeKind(STYLE_PREFIX)}
          removeTitle={inheritedStyle ? `Use the ${inheritedStyle.from}'s output style` : "Use Claude Code's output style"}
        />
      ) : (
        styleOk && inheritedStyle && <ReadsChip dashed label={`${inheritedStyle.style} style (the ${inheritedStyle.from}'s)`} />
      )}
      {startFrom !== undefined && codeTask && (
        <ReadsChip
          icon={<GitBranch size={12} />}
          label={`from ${startFrom}`}
          title={
            fromTask
              ? `Its worktree starts from ${startFrom}'s branch (${fromTask.title}), which its pull request targets`
              : `Its worktree starts from ${startFrom}`
          }
          onRemove={removeKind("from:")}
          removeTitle="Start from the base branch"
        />
      )}
      {mergesInto && (
        <ReadsChip
          icon={<GitMerge size={12} />}
          label={`into ${intoKey}`}
          title={`Its work merges into ${intoKey}'s branch (${mergesInto.title}), which its pull request targets`}
          onRemove={removeKind("into:")}
          removeTitle="Merge into the base branch"
        />
      )}
      {dependsOn.map((id) => {
        const t = depTasks.find((x) => x.id === id)
        return t ? (
          <ReadsChip
            key={id}
            icon={<Link2 size={12} />}
            label={`after ${depKey(t)}`}
            title={`Its agent starts once ${depKey(t)} (${t.title}) is merged`}
            onRemove={() => untoken((x) => x.prefix === "#" && x.value === depKey(t))}
          />
        ) : null
      })}
    </div>
  )
}
