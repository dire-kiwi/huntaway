import { BookOpen } from "lucide-react"
import type { ComponentProps, ReactNode } from "react"
import { navigate } from "../../../state/route"
import { boardDocLink } from "./docLinks"

function plainText(children: ReactNode): string | null {
  const parts = Array.isArray(children) ? children : [children]
  return parts.every((c) => typeof c === "string") ? parts.join("") : null
}

export function DocLink({ href, children, ...rest }: ComponentProps<"a">) {
  const doc = boardDocLink(href)
  if (!doc)
    return (
      <a {...rest} href={href} target="_blank" rel="noreferrer">
        {children}
      </a>
    )
  const text = plainText(children)
  const showsUrl = text !== null && /^(https?:\/\/|www\.|\/docs\/)\S+$/.test(text.trim())
  return (
    <a
      {...rest}
      href={doc.path}
      onClick={(e) => {
        if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
        e.preventDefault()
        navigate(doc.path)
      }}
    >
      {showsUrl ? (
        <>
          <BookOpen size={12} className="mr-1 inline align-[-1px]" />
          {doc.slug}
          {doc.version !== null ? ` (v${doc.version})` : ""}
        </>
      ) : (
        children
      )}
    </a>
  )
}
