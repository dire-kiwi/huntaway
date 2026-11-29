// HE-137: a code editor in a guide's page, on a real file (docs/plan/16-learning.md, "Editors and files"): one of the
// project's repository, or of the subject's thread's folder. The file is read here; the editor itself (Monaco, with
// the host's language server) is a chunk of its own, loaded when the first editor is shown, and the file shows plain
// until it has.
import { useAtomRefresh, useAtomValue } from "@effect/atom-react"
import { query } from "@huntaway/client"
import { EDITOR_LINES, fileRefText, parseEditorFence, type EditorBlock as EditorSpec, type GuideFile } from "@huntaway/contracts"
import { Result } from "effect"
import { FileCode2 } from "lucide-react"
import { lazy, Suspense, useMemo, useState, type ReactNode } from "react"
import { resultError, resultValue } from "../../ui"
import { useGuide } from "./context"

const MonacoEditor = lazy(() => import("./MonacoEditor"))

/** How tall a line of an editor is, and the room above and below its lines, in pixels. */
export const LINE = 19
export const PADDING = 6

/** How many lines an editor shows: what its fence says, else the lines it's about (with one around them), else its file's, within bounds. */
export function rowsOf(spec: Pick<EditorSpec, "height" | "lines">, fileLines: number, tall: boolean): number {
  if (tall) return Math.min(Math.max(fileLines, EDITOR_LINES.default), EDITOR_LINES.max)
  if (spec.height !== null) return spec.height
  const wanted = spec.lines === null ? fileLines : spec.lines.end - spec.lines.start + 3
  return Math.min(Math.max(wanted, EDITOR_LINES.min), EDITOR_LINES.default)
}

/** An editor's box: the file it's on, what can be done with it, and the editor. */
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
  /** Another file shown in it for now (a definition's), by its path. */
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

/** A file's text as it is, while the editor loads: as tall as the editor will be. */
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
  const fileAtom = query("learning.file", at.host, { id: at.subject, file: spec.file })
  const result = useAtomValue(fileAtom)
  const refresh = useAtomRefresh(fileAtom)
  const read = resultValue(result)
  const failed = resultError(result)
  // The file as read when this editor was made (a new read each time: `learning.file` isn't kept once nothing shows it,
  // so an editor never starts from what a file said before). The editor keeps its own text from then on, and a later
  // read (after a save) doesn't swap it.
  const [first, setFirst] = useState<GuideFile | null>(null)
  if (first === null && read !== undefined && read !== null) setFirst(read)
  const file = first ?? read ?? null
  if (file === null)
    return (
      <EditorFrame spec={spec} block={block}>
        <div className="px-3 py-3 text-[12.5px] text-muted">{failed === null ? "Reading the file…" : <span className="text-amber-300">{failed}</span>}</div>
      </EditorFrame>
    )
  const plain = (
    <EditorFrame spec={spec} block={block}>
      <Plain spec={spec} file={file} />
    </EditorFrame>
  )
  return (
    <Suspense fallback={plain}>
      <MonacoEditor spec={spec} file={file} block={block} onSaved={refresh} />
    </Suspense>
  )
}

/** An `editor` fence, as an editor on its file; what follows `editor` on its first line is `meta`. */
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
  // By its file: a guide published again can put another file's editor in this fence's place, which is another editor
  // (its file as first read, its text, what is kept of it), not this one with a new name.
  return <Loaded key={fileRefText(read.success.file)} spec={read.success} block={block} />
}
