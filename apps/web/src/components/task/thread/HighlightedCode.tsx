// HE-130: a code block highlighted as the Code tab's files are (Shiki, in the Changes tab's worker): plain until its
// colours come, and plain for a language the worker has no grammar for. The quiz card's prompt and answers use it.
import { clsx } from "clsx"
import { memo } from "react"
import { fenceLang, runStyle, useCodeHighlight } from "../../changes/highlight"
import { pieces } from "../../code/lines"
import { fieldsOf, listOf, stringOf } from "./fields"

/** A highlighted block of `text` in `lang` (a fence's info: `rust`, `ts`), or plain. */
export const HighlightedCode = memo(function HighlightedCode({ text, lang, className }: { text: string; lang: string | null; className?: string | undefined }) {
  const runs = useCodeHighlight(fenceLang(lang), text)
  // Each line keyed by where it starts in the text.
  const lines = text.split("\n").reduce<Array<{ line: string; at: number; n: number }>>((out, line, n) => {
    const prev = out[out.length - 1]
    out.push({ line, n, at: prev ? prev.at + prev.line.length + 1 : 0 })
    return out
  }, [])
  return (
    <pre
      className={clsx("overflow-x-auto rounded-lg border border-line bg-[#0b0b0e] p-3 font-mono text-[12.5px] leading-[1.5] [tab-size:4]", className)}
      style={runs ? runStyle(0) : undefined}
      data-lang={fenceLang(lang) ?? undefined}
    >
      <code>
        {lines.map(({ line, at, n }) => (
          <span key={at} className="block min-h-[1.5em]">
            {pieces(line, runs?.[n], null).map((p) => (
              <span key={p.at} style={p.style ? runStyle(p.style) : undefined}>
                {p.text}
              </span>
            ))}
          </span>
        ))}
      </code>
    </pre>
  )
})

/** A Markdown `<pre>`'s code: its text and its fence's language, from react-markdown's node (hast), read through fields.ts. */
export function fencedCode(node: unknown): { text: string; lang: string | null } | null {
  const code = fieldsOf(listOf(fieldsOf(node).children)[0])
  if (code.tagName !== "code") return null
  const text = listOf(code.children)
    .map((c) => stringOf(fieldsOf(c).value) ?? "")
    .join("")
    .replace(/\n$/, "")
  const cls = listOf(fieldsOf(code.properties).className).find((c) => typeof c === "string" && c.startsWith("language-"))
  return { text, lang: typeof cls === "string" ? cls.slice("language-".length) : null }
}
