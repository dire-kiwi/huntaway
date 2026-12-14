import { useAtomValue } from "@effect/atom-react"
import { callRpc } from "@huntaway/client"
import {
  EDITOR_LINES,
  fileRefText,
  parseEditorFence,
  type EditorBlock as EditorSpec,
  type GuideComment,
  type GuideFile,
  type GuideFileRef,
  type SubjectId,
} from "@huntaway/contracts"
import { Result } from "effect"
import { Atom } from "effect/reactivity"
import { FileCode2 } from "lucide-react"
import { createContext, lazy, Suspense, useContext, useMemo, useState, type ReactNode } from "react"
import { resultError, resultValue } from "../../ui"

export interface Workspace {
  readonly host: string
  readonly subject: SubjectId
}

export interface Draft {
  readonly block: number | null
  readonly quote: string
  readonly before?: string | undefined
  readonly file?: GuideFileRef | undefined
  readonly start?: number | undefined
  readonly end?: number | undefined
  readonly text?: string | undefined
}

export interface GuideContextValue {
  readonly at: Workspace
  readonly page: string
  readonly comments: ReadonlyArray<GuideComment>
  readonly canAsk: boolean
  readonly draft: Draft | null
  readonly setDraft: (draft: Draft | null) => void
  readonly active: string | null
  readonly setActive: (id: string | null) => void
}

export const GuideContext = createContext<GuideContextValue | null>(null)

export function useGuide(): GuideContextValue {
  const value = useContext(GuideContext)
  if (value === null) throw new Error("a guide's block outside its page")
  return value
}

const MonacoEditor = lazy(() => import("./MonacoEditor"))

export const LINE = 19
export const PADDING = 6

export function rowsOf(spec: Pick<EditorSpec, "height" | "lines">, fileLines: number, tall: boolean): number {
  if (tall) return Math.min(Math.max(fileLines, EDITOR_LINES.default), EDITOR_LINES.max)
  if (spec.height !== null) return spec.height
  const wanted = spec.lines === null ? fileLines : spec.lines.end - spec.lines.start + 3
  return Math.min(Math.max(wanted, EDITOR_LINES.min), EDITOR_LINES.default)
}

export function EditorFrame({
  spec,
  block,
  shown,
  status,
  actions,
  children,
}: {
  spec: EditorSpec
  block: number | null
  shown?: string | null | undefined
  status?: ReactNode
  actions?: ReactNode
  children: ReactNode
}) {
  const name = shown ?? spec.file.path
  return (
    <div
      className="not-prose my-4 overflow-hidden rounded-lg border border-line bg-bg"
      data-no-ask
      data-editor={fileRefText(spec.file)}
      data-block={block ?? undefined}
    >
      <div className="flex min-h-9 items-center gap-2 border-b border-line bg-panel px-2.5 py-1 text-[12px]">
        <FileCode2 size={13} className="shrink-0 text-faint" />
        <span className="min-w-0 truncate font-mono text-[11.5px] text-fg" title={name}>
          {spec.title ?? name}
        </span>
        {spec.title !== null && (
          <span className="min-w-0 shrink truncate font-mono text-[11px] text-faint" title={name}>
            {name}
          </span>
        )}
        {shown == null && (
          <span
            className="shrink-0 rounded bg-white/[0.06] px-1.5 py-0.5 text-[10.5px] text-muted"
            title={
              spec.file.root === "repo"
                ? "A file of the project's repository, as it is now. What you type is kept as your own copy: the repository isn't changed."
                : "A file its agent wrote for this subject, in the subject's own folder. What you type is kept as your own copy."
            }
          >
            {spec.file.root === "repo" ? "repository" : "exercise"}
          </span>
        )}
        <span className="ml-auto flex shrink-0 items-center gap-1">
          {status}
          {actions}
        </span>
      </div>
      {children}
    </div>
  )
}

function Plain({ spec, file }: { spec: EditorSpec; file: GuideFile }) {
  const lines = file.content.split("\n")
  const first = spec.lines?.start ?? 1
  const rows = rowsOf(spec, lines.length, false)
  return (
    <pre
      className="overflow-hidden px-3 font-mono text-[12.5px] text-muted"
      style={{ height: rows * LINE + PADDING * 2, lineHeight: `${LINE}px`, paddingTop: PADDING }}
    >
      {lines.slice(first - 1, first - 1 + rows).join("\n")}
    </pre>
  )
}

function Loaded({ spec, block }: { spec: EditorSpec; block: number | null }) {
  const { at } = useGuide()
  const [fileAtom] = useState(() => Atom.make(callRpc(at.host, "learning.file", { id: at.subject, file: spec.file })))
  const result = useAtomValue(fileAtom)
  const file = resultValue(result) ?? null
  const failed = resultError(result)
  if (file === null)
    return (
      <EditorFrame spec={spec} block={block}>
        <div className="px-3 py-3 text-[12.5px] text-muted">{failed === null ? "Reading the file…" : <span className="text-amber-300">{failed}</span>}</div>
      </EditorFrame>
    )
  return (
    <Suspense
      fallback={
        <EditorFrame spec={spec} block={block}>
          <Plain spec={spec} file={file} />
        </EditorFrame>
      }
    >
      <MonacoEditor spec={spec} file={file} block={block} />
    </Suspense>
  )
}

export function EditorBlock({ meta, block }: { meta: string; block: number | null }) {
  const read = useMemo(() => parseEditorFence(meta), [meta])
  if (Result.isFailure(read))
    return (
      <div
        className="not-prose my-3 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2 text-[12.5px] text-amber-200"
        data-no-ask
        data-block={block ?? undefined}
      >
        This editor can&apos;t be shown: {read.failure}
      </div>
    )
  return <Loaded key={fileRefText(read.success.file)} spec={read.success} block={block} />
}
