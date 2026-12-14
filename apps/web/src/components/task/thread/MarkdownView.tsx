import { memo } from "react"
import ReactMarkdown, { type Components } from "react-markdown"
import remarkGfm from "remark-gfm"
import { DocLink } from "./DocLink"
import { fencedCode, HighlightedCode } from "./HighlightedCode"
import { TaskRef } from "./TaskRef"
import { remarkTaskRefs, TASK_REF_TAG } from "./taskRefs"

const imageLink = ({ src, alt }: { src?: unknown; alt?: string | undefined }) => {
  const href = typeof src === "string" ? src : undefined
  return (
    <a href={href} target="_blank" rel="noreferrer">
      {alt || href}
    </a>
  )
}

const plugins = [remarkGfm, remarkTaskRefs]
const components: Components = Object.assign({ a: DocLink, img: imageLink }, { [TASK_REF_TAG]: TaskRef })
const withCode: Components = {
  ...components,
  pre: ({ node, children }) => {
    const code = fencedCode(node)
    return code ? <HighlightedCode text={code.text} lang={code.lang} className="not-prose my-3" /> : <pre>{children}</pre>
  },
}

export const MarkdownView = memo(function MarkdownView({ text, code = false }: { text: string; code?: boolean | undefined }) {
  return (
    <div className="prose-chat">
      <ReactMarkdown remarkPlugins={plugins} components={code ? withCode : components}>
        {text}
      </ReactMarkdown>
    </div>
  )
})
