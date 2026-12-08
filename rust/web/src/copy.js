// Copying (apps/web's ui/links.tsx, `copyText`), for rust/web's lib.rs.

/** Copy text, also where the async clipboard API is missing (plain HTTP on the LAN). */
export function copy_text(text) {
  if (navigator.clipboard && window.isSecureContext) {
    navigator.clipboard.writeText(text).catch(() => {})
    return
  }
  const ta = document.createElement("textarea")
  ta.value = text
  ta.style.position = "fixed"
  ta.style.opacity = "0"
  const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
  document.body.appendChild(ta)
  ta.select()
  try {
    document.execCommand("copy")
  } catch {
    /* ignore */
  }
  ta.remove()
  focused?.focus()
}
