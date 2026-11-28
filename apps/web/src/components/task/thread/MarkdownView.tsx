import { memo } from "react"
import ReactMarkdown, { type Components } from "react-markdown"
import remarkGfm from "remark-gfm"
import { remarkTaskRefs, TASK_REF_TAG } from "./taskRefs"
import { DocLink } from "./DocLink"
import { TaskRef } from "./TaskRef"
import { fencedCode, HighlightedCode } from "./HighlightedCode"

// An image is a link to it rather than loaded: an agent's `![](https://…/?k=<secret>)` would send the secret out as
// soon as the text was shown, with nothing to approve (the phone doesn't load them either).
const imageLink = ({ src, alt }: { src?: unknown; alt?: string | undefined }) => {
  const href = typeof src === "string" ? src : undefined
  return (
    <a href={href} target="_blank" rel="noreferrer">
      {alt || href}
    </a>
  )
}

const plugins = [remarkGfm, remarkTaskRefs]
const components: Components = Object.assign(
  {
    // Links to the board's documents open in it and show their title (HA-321, see DocLink.tsx); others open a new tab.
    a: DocLink,
    img: imageLink,
  },
  // Task keys open their task in the side panel (see taskRefs.ts): an element of the plugin's own, which `Components`
  // does not name.
  { [TASK_REF_TAG]: TaskRef },
)

/** HE-130: with code blocks highlighted (the quiz card's prompt). */
const withCode: Components = {
  ...components,
  pre: ({ node, children }) => {
    const code = fencedCode(node)
    return code ? <HighlightedCode text={code.text} lang={code.lang} className="not-prose my-3" /> : <pre>{children}</pre>
  },
}

/** `code`: code blocks highlighted (HE-130). */
export const MarkdownView = memo(function MarkdownView({ text, code = false }: { text: string; code?: boolean | undefined }) {
  return (
    <div className="prose-chat">
      <ReactMarkdown remarkPlugins={plugins} components={code ? withCode : components}>
        {text}
      </ReactMarkdown>
    </div>
  )
})
